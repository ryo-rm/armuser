use super::*;

pub struct MuGuard<'e> {
    eng: &'e RawEngine,
    _g: Guard<'e>,
}
// The holder of op: the one thread that may change the address space.
pub struct Change<'e> {
    pub(crate) can_wait: bool,
    eng: &'e RawEngine,
    _g: Guard<'e>,
}

// For the core and the crates of this repository: no part of the API.
#[doc(hidden)]
impl RawEngine {
    #[inline(always)]
    pub fn features(&self) -> u64 {
        self.features
    }
    #[inline(always)]
    pub fn features_off(&self) -> u64 {
        self.features_off
    }
    pub fn lock(&self) -> MuGuard<'_> {
        MuGuard { _g: self.mu.lock(), eng: self }
    }
    pub(crate) fn change(&self) -> Option<Change<'_>> {
        #[cfg(feature = "aot")]
        let can_wait = !crate::jit::loading_here(self);
        #[cfg(not(feature = "aot"))]
        let can_wait = true;
        let guard = self.op.lock_for_change(if can_wait { LockMode::Wait } else { LockMode::Try })?;
        Some(Change { _g: guard, eng: self, can_wait })
    }
    // armu_code_cache_bytes.
    pub fn code_cache_bytes(&self) -> u64 {
        length(self.code_cache_bytes.load(Relaxed))
    }
    // The decoded page of a token of this engine that the table or a slot held when the caller read it, under mu or as a running cpu. The page
    // is kept as the head of this file says, which is shorter than the borrow of the engine: a running cpu hands it to its cursor
    // (Cursor::enter) and goes on with what the cursor gives back, which Pin::checkpoint ends.
    #[inline(always)]
    pub(crate) fn page(&self, r: PageRef) -> Option<PageHead<'_>> {
        NonNull::new(r.0).map(|p| PageHead(p, PhantomData))
    }
    #[inline(always)]
    pub(crate) fn page_of<I: Record>(&self, r: PageRef) -> Option<Page<'_, I>> {
        // No reference to the box: its header is written when the page is retired.
        self.page(r).and_then(PageHead::view).filter(|pg| pg.head.geo() == self.geo)
    }
    #[cfg(feature = "jit")]
    pub(crate) fn jit_header(&self, p: usize) -> Option<PageHead<'_>> {
        self.page(PageRef(core::ptr::with_exposed_provenance_mut::<PageBox>(p))).filter(|pg| pg.geo() == self.geo)
    }
    // The form of the decoded pages of the engine.
    pub fn geo(&self) -> Geo {
        self.geo
    }

    // The two places where a run takes mu for the retired pages. Out of line: a run that has nothing to pass or to collect pays a test for each.
    #[cold]
    #[inline(never)]
    pub(super) fn pass(&self, c: &CpuShared) {
        self.lock().pass(c);
    }
    #[cold]
    #[inline(never)]
    pub(super) fn collect_retired(&self) {
        #[cfg(not(armuser_jit_trace))]
        self.lock().collect();
        #[cfg(armuser_jit_trace)]
        {
            let mut g = self.lock();
            trace::put(trace::END_COLLECT, &[trace::id(self)]);
            g.collect();
        }
    }
}

impl<'e> Change<'e> {
    pub fn engine(&self) -> &'e RawEngine {
        self.eng
    }
    // The current layout: only this holder replaces it, and only its sweep frees it.
    pub fn current(&self) -> &Layout {
        // SAFETY: The change lock prevents replacement or reclamation of this layout.
        unsafe { &(*(*self.eng.sh.get()).cur).l }
    }
}

impl<'e> MuGuard<'e> {
    #[cfg(armuser_jit_trace)]
    pub(crate) fn trace_engine(&self) -> &'e RawEngine {
        self.eng
    }
    pub(super) fn sh(&self) -> *mut Shared {
        self.eng.sh.get()
    }
    // Plain runtime modules live only in this engine. Its epoch has a stable
    // address and no concurrent writer in a single-threaded instance.
    #[cfg(any(all(feature = "jit", not(armuser_shared_memory)), all(test, not(loom), not(kani))))]
    pub(crate) fn code_epoch(&self) -> (usize, u64) {
        // SAFETY: The guard excludes updates to the epoch.
        unsafe { ((&raw const (*self.sh()).epoch).expose_provenance(), (*self.sh()).epoch) }
    }
    // The current layout, the code table, and the maker and retirer of decoded pages and slot tables.
    pub(crate) fn parts(&mut self) -> (&Layout, &mut Table, Pages<'_>) {
        // SAFETY: The lock pins cur. Pages operates on fields disjoint from table.
        unsafe { (&(*(*self.sh()).cur).l, &mut (*self.sh()).table, Pages(self.sh(), self.eng)) }
    }
    // The cpu c, which holds no decoded page, has passed every page retired so far; then collect.
    fn pass(&mut self, c: &CpuShared) {
        #[cfg(armuser_jit_trace)]
        trace::put(trace::PASS, &[trace::id(self.eng), trace::id(&c.running)]);
        // SAFETY: The guard excludes retirement while copying the epoch.
        c.passed.store(unsafe { (*self.sh()).epoch }, Relaxed);
        self.collect();
    }
    // Free the retired pages and slot tables that no cpu can reach: those whose stamp every running cpu has passed.
    pub(crate) fn collect(&mut self) {
        let Some(safe) = self.passed_epoch() else { return };
        let sh = self.sh();
        // SAFETY: mu excludes other collectors and writers. Only detached blocks up through safe are reclaimed.
        unsafe {
            let mut reclaim = Reclaim {
                slabs: &mut (*sh).slabs,
                #[cfg(feature = "aot")]
                engine: self.eng,
                #[cfg(feature = "aot")]
                filter: &mut (*sh).table.filter,
                #[cfg(feature = "aot")]
                charges: &mut (*sh).table.charges,
            };
            let mut n = self.eng.nretired.load(Relaxed);
            let mut bytes = 0;
            while !(*sh).retired.is_null() && (*(*sh).retired).stamp <= safe {
                let p = (*sh).retired;
                (*sh).retired = (*p).next;
                bytes += reclaim.retired(p);
                n = n.saturating_sub(1);
            }
            self.eng.code_cache_bytes.fetch_sub(bytes, Relaxed);
            if (*sh).retired.is_null() {
                (*sh).retired_tail = null_mut();
            }
            self.eng.nretired.store(n, SeqCst);
        }
    }

    fn passed_epoch(&self) -> Option<u64> {
        // The trace lock orders this scan with changes to the running flags.
        #[cfg(armuser_jit_trace)]
        let t = trace::Hold::new();
        #[cfg(armuser_jit_trace)]
        t.put(trace::COLLECT, &[trace::id(self.eng)]);
        // SAFETY: Only the guard can detach or free the tail.
        let newest = unsafe { (*self.sh()).retired_tail.as_ref()?.stamp };

        let mut safe = u64::MAX; // the lowest epoch a running cpu has passed
        self.each_cpu(|c| {
            let p = c.passed.load(Relaxed);
            if p < newest && c.running() {
                safe = safe.min(p);
            }
            true
        });
        Some(safe)
    }
    pub fn current(&self) -> &Layout {
        // SAFETY: The lock pins the current node.
        unsafe { &(*(*self.sh()).cur).l }
    }
    // How many layouts the engine holds: the current one and those a sweep has yet to free (for the tests of this repository).
    pub fn layouts(&self) -> usize {
        let mut n = 0;
        // SAFETY: Only the lock holder may splice the layout chain.
        let mut p = unsafe { (*self.sh()).cur };
        while !p.is_null() {
            n += 1;
            // SAFETY: Each non-null link remains live under the guard.
            p = unsafe { (*p).prev };
        }
        n
    }
    pub fn table(&self) -> &Table {
        // SAFETY: The guard excludes writers and its borrow prevents mutation.
        unsafe { &(*self.sh()).table }
    }
    pub fn hook(&self) -> Option<MemHook> {
        // SAFETY: The hook pair is read under mu.
        unsafe { (*self.sh()).hook }
    }
    pub(crate) fn set_hook(&mut self, w: Option<MemHook>) {
        // SAFETY: The exclusive guard borrow excludes readers and other setters.
        unsafe { (*self.sh()).hook = w }
    }
    // f for every cpu of the engine, until it returns false. Whether it never did.
    pub fn each_cpu(&self, mut f: impl FnMut(&CpuShared) -> bool) -> bool {
        // SAFETY: CPU registration and removal take this lock. Only the shared atomic fields are borrowed.
        unsafe {
            let mut c = (*self.sh()).cpus;
            while !c.is_null() {
                if !f(&(*c).sh) {
                    return false;
                }
                c = (*c).next;
            }
        }
        true
    }
    // Make nl the current layout and return its generation. host is memory it names that the engine is to own.
    pub(crate) fn install(&mut self, _op: &Change<'e>, mut nl: NewLayout, host: Option<HostAlloc>) -> u64 {
        nl.direct_view = View::of(&nl);
        nl.frame_view = FrameView::of(&nl);
        // SAFETY: Both locks are held. The new node and optional allocation transfer once before publication.
        unsafe {
            let sh = self.sh();
            let n = nl.0;
            core::mem::forget(nl);
            (*sh).gen += 1;
            (*n).l.gen = (*sh).gen;
            (*n).prev = (*sh).cur;
            (*sh).cur = n;
            if let Some(h) = host {
                (*h.a).next = (*sh).allocs;
                (*sh).allocs = h.a;
                core::mem::forget(h);
            }
            self.eng.layout.store(n, SeqCst);
            (*sh).gen
        }
    }
    // No running cpu holds a layout of a generation below `from` (memory.rs: quiesce, where from is the generation of the current
    // layout, or the scan of sweep_behind): free those layouts, all but the current one, and the page-map memory no extent of a
    // layout that stays names. The exclusive borrow of the change ends every &Layout it handed out.
    pub(crate) fn sweep(&mut self, _op: &mut Change<'e>, from: u64) {
        // SAFETY: Both locks and the generation bound protect the retained prefix. Only detached nodes are freed.
        unsafe {
            let sh = self.sh();
            // The list runs from the current layout to older ones: the first node below `from` and everything behind it go.
            let mut last = (*sh).cur;
            while !(*last).prev.is_null() && (*(*last).prev).l.gen >= from {
                last = (*last).prev;
            }
            let mut p = (*last).prev;
            (*last).prev = null_mut();
            while !p.is_null() {
                let n = (*p).prev;
                free_node(p);
                p = n;
            }
            let mut a = (*sh).allocs;
            while !a.is_null() {
                (*a).refs = 0;
                a = (*a).next;
            }
            let mut kept = (*sh).cur;
            while !kept.is_null() {
                for x in (*kept).l.extents() {
                    if !x.own.0.is_null() {
                        (*x.own.0).refs = 1;
                    }
                }
                kept = (*kept).prev;
            }
            let mut pp: *mut *mut Alloc = &raw mut (*sh).allocs;
            while !(*pp).is_null() {
                let a = *pp;
                if (*a).refs != 0 || (*a).keep {
                    pp = &raw mut (*a).next;
                    continue;
                }
                *pp = (*a).next;
                free((*a).p.cast());
                free(a.cast());
            }
        }
    }
}

// ---- compiled code ----

// With shared memory (jit/control.rs, quiet): mu, and every cpu of the engine held by its running flag (sync.rs, HELD), so that none runs until
// this goes: a run that starts meanwhile finds the cpu held and returns ARMU_ERR_BUSY (run.rs, enter), and the calls of cpu.h that hold a cpu wait
// until this goes (Gate::enter_call).
// cpu_new and cpu_free take mu, so the cpus held are the cpus of the engine throughout. A held cpu counts as running to a collection, which keeps
// what it would have freed: none runs under mu meanwhile but the holder's.
#[cfg(all(feature = "aot", armuser_shared_memory))]
pub(crate) struct Held<'e>(MuGuard<'e>);
#[cfg(all(feature = "aot", armuser_shared_memory))]
impl<'e> MuGuard<'e> {
    // Every cpu held, or the guard back when one runs (then none is held).
    pub(crate) fn hold(self) -> Result<Held<'e>, MuGuard<'e>> {
        if sync::hold(|f| self.each_cpu(|c| f(&c.running))) {
            Ok(Held(self))
        } else {
            Err(self)
        }
    }
}
#[cfg(all(feature = "aot", armuser_shared_memory))]
impl Drop for Held<'_> {
    fn drop(&mut self) {
        sync::unhold(|f| self.0.each_cpu(|c| f(&c.running)));
    }
}
#[cfg(all(feature = "aot", armuser_shared_memory))]
impl<'e> Deref for Held<'e> {
    type Target = MuGuard<'e>;
    fn deref(&self) -> &MuGuard<'e> {
        &self.0
    }
}
#[cfg(all(feature = "aot", armuser_shared_memory))]
impl<'e> DerefMut for Held<'e> {
    fn deref_mut(&mut self) -> &mut MuGuard<'e> {
        &mut self.0
    }
}

// For the compiler (jit/): the code table with its filter and the installed modules, and every decoded page, under mu.
#[cfg(feature = "aot")]
impl MuGuard<'_> {
    pub(crate) fn jit_parts(&mut self) -> (&mut Table, &mut crate::jit::Installed) {
        // SAFETY: The exclusive guard borrow owns both disjoint fields.
        unsafe { (&mut (*self.sh()).table, &mut (*self.sh()).installed) }
    }
    // f for every decoded page of the engine: those the slots of the current layout hold, those of the code table, and the retired ones,
    // whose records no cpu reads any more but whose slot of compiled code the page still owns until it is freed.
    pub(crate) fn each_page(&mut self, mut f: impl FnMut(PageHead<'_>, &mut Charges)) {
        // SAFETY: The guard keeps all three lists stable. Only the independent charges field is lent mutably.
        unsafe {
            let sh = self.sh();
            let mut p = (*sh).live;
            while let Some(pg) = NonNull::new(p) {
                f(PageHead(pg, PhantomData), &mut (*sh).table.charges);
                p = (*p).next;
            }
            for c in (*sh).table.code.iter().take(index((*sh).table.ncode)) {
                if let Some(pg) = NonNull::new(c.code.0) {
                    f(PageHead(pg, PhantomData), &mut (*sh).table.charges);
                }
            }
            let mut r = (*sh).retired;
            while !r.is_null() {
                if (*r).page {
                    if let Some(pg) = NonNull::new(r.cast::<PageBox>()) {
                        f(PageHead(pg, PhantomData), &mut (*sh).table.charges);
                    }
                }
                r = (*r).next;
            }
        }
    }
}
