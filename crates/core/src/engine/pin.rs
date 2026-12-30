use super::*;

// What keeps a layout alive for a running cpu: the generation it announced in `seen`. A change that frees something waits until every running cpu
// has announced a generation that no longer names it, so a layout loaded while the cpu runs stays until the cpu's next check point, and so does the
// memory it names. A pin borrows the Running it was made from, so the cpu runs for as long as the pin and what it handed out are held.
pub struct Pin<'r> {
    sh: &'r CpuShared,
    eng: &'r RawEngine,
    kept: *mut Kept, // of the cpu that runs, this thread's alone while the Running is borrowed
    cl: *const Node, // the layout of the last check point
    _run: PhantomData<&'r mut CpuShared>,
}

// The decoded page the run loop's cursor is in, for the cpu that runs: the one way a cpu holds a decoded page and the chunks of it.
// A page and a chunk borrow the cursor they came from, and a check point takes the cursor by exclusive reference (Pin::checkpoint):
// code that keeps one of them across the check point that may free the page does not compile.
pub struct Cursor<'r> {
    code: &'r core::cell::Cell<KeptCode>,
    #[cfg(target_arch = "wasm32")]
    mapped: &'r Mapped,
}

// Mapped pages obey the same lifetime and execute-permission checks as the
// current page. The cursor forgets all entries together at a checkpoint,
// on IC IVAU, or when Pin::new cannot reuse the previous run's code.
#[cfg(target_arch = "wasm32")]
pub(super) struct Mapped([core::cell::Cell<CodeEntry>; 256]);

#[cfg(target_arch = "wasm32")]
impl Mapped {
    const NONE: CodeEntry = CodeEntry { page: 0, code: PageRef::NONE };
    pub(super) const fn empty() -> Self {
        Self([const { core::cell::Cell::new(Self::NONE) }; 256])
    }
    fn clear(&self) {
        for entry in &self.0 {
            entry.set(Self::NONE);
        }
    }
    #[inline(always)]
    fn slot(&self, page: u64) -> Option<&core::cell::Cell<CodeEntry>> {
        self.0.get(index(crate::bits::low32(page)) & (self.0.len() - 1))
    }
}

impl<'r> Cursor<'r> {
    // Only pages returned by fetch_slow enter this table. They are held by the
    // same pin as code and can only be borrowed through this cursor.
    #[cfg(target_arch = "wasm32")]
    #[inline(always)]
    pub(crate) fn mapped<I: Record>(&self, pc: u64) -> Option<Page<'_, I>> {
        let entry = self.mapped.slot(pc >> 12)?.get();
        if entry.page != pc >> 12 {
            return None;
        }
        PageHead(NonNull::new(entry.code.0)?, PhantomData).view()
    }
    #[cfg(target_arch = "wasm32")]
    #[inline(always)]
    pub(crate) fn remember(&self, base: u64, head: PageHead<'_>) {
        let page = base >> 12;
        if let Some(entry) = self.mapped.slot(page) {
            entry.set(CodeEntry { page, code: PageRef(head.0.as_ptr()) });
        }
    }

    // The decoded page of the cursor and the guest address of its first word, if the cursor has a page.
    #[inline(always)]
    pub fn page(&self) -> Option<(Page<'_, Insn>, u64)> {
        self.page_of()
    }
    #[inline(always)]
    pub(crate) fn page_of<I: Record>(&self) -> Option<(Page<'_, I>, u64)> {
        // Not null: the page the last run ended in, which Pin::new left in place, or a page this run found since its last check point.
        let k = self.code.get();
        let head = PageHead(NonNull::new(k.page)?, PhantomData);
        let base = k.base;
        head.view().map(|page| (page, base))
    }
    // The cursor is in `page`, based at base, from here on, and `chunk`, a chunk of that page, is what the run loop reads: the chunk
    // as one the cursor keeps. For this crate only: the page is one that the code table or a slot of the cpu's engine held when this
    // cpu, running, read it since its last check point, and so one no collection frees before the next (the head of this file).
    #[inline(always)]
    pub(crate) fn enter<'c, I: Record>(&'c self, page: Page<'_, I>, base: u64, chunk: Chunk<'_, I>) -> Chunk<'c, I> {
        self.code.set(KeptCode { page: page.head.0.as_ptr(), base, ..self.code.get() });
        Chunk { recs: chunk.recs, nmask: chunk.nmask, _p: PhantomData }
    }
    // The cursor is in no page from here on, including remembered pages.
    #[inline(always)]
    pub(crate) fn leave(&self) {
        self.code.set(KeptCode { page: null_mut(), ..self.code.get() });
        #[cfg(target_arch = "wasm32")]
        self.mapped.clear();
    }
}

impl<'r> Pin<'r> {
    // layout.load(SeqCst), then seen.store: sequentially consistent, as the pair with the running flag (the wait of a change for running cpus).
    // Then the attention word, which is returned as it was, and the decision whether the run starts with its cursor in the decoded
    // page the last run of the cpu ended in (KeptCode), without a fetch. A cpu that does not run holds nothing and is not waited for:
    // that page may have been retired and freed since. It stays the cursor's page only if
    //   the layout loaded here is the one the cpu held when the last run ended. This is what stops a run from executing code whose
    //   right to execute was revoked: protect, unmap and region_set_exec(off) (memory.rs) install the new layout before they raise
    //   the bit, so a cpu that enters in between loads the new layout, announces it in seen and loads the word before the raise;
    //   the change does not wait for it (quiesce sees a current seen) and returns while the cpu runs the page it noted before the
    //   change. A protect of the page map retires no page, so the bit does not cover it at all. And
    //   the attention word has no ATTN_CODE. Whatever retires a page raises the bit for every cpu in the hold of mu that retires,
    //   before anything collects (memory.rs, raise_attn), and only a check point of this cpu, which takes the cursor, lowers it.
    //   The cpu claimed `running` before this load, and a collection loads `running` after the raise, all four SeqCst: either this
    //   load sees the bit, or every collection of what was retired finds the cpu running without having passed the stamp and keeps
    //   the page until the cpu's next check point, as it keeps a page under the cursor of a run that did not end.
    // The pin and the cursor borrow the Running exclusively: one pair at a time, and the running flag stays up while either is held.
    // Model: proofs/core/CoreMap.tla, SStop with th[c].kc and th[c].kg; kept_code_unchecked is the start without the look at the word, kept_code_any_layout the start without the
    // comparison of the generation.
    pub fn new(run: &'r mut Running<'_>) -> (Pin<'r>, Cursor<'r>, u32) {
        let cl = run.eng.layout.load(SeqCst);
        // SAFETY: The running claim protects the loaded layout until seen advances.
        let gen = unsafe { (*cl).l.gen };
        run.sh.seen.store(gen, SeqCst);
        let attn = run.sh.attn.load(SeqCst);
        let kept = run.kept;
        // SAFETY: Running exclusively owns the disjoint code and near fields until both borrows end.
        let code = core::cell::Cell::from_mut(unsafe { &mut (*kept).code });
        #[cfg(target_arch = "wasm32")]
        // SAFETY: The running claim keeps mapped private to this CPU and disjoint from code and near.
        let mapped = unsafe { &(*kept).mapped };
        if attn & ATTN_CODE != 0 || code.get().gen != gen {
            #[cfg(target_arch = "wasm32")]
            mapped.clear();
            code.set(KeptCode { page: null_mut(), gen, ..code.get() });
            #[cfg(feature = "aot")]
            // SAFETY: The cursor fields are disjoint from near. No Pin yet borrows near.
            unsafe {
                (*kept).near.forget_code()
            };
        }
        (
            Pin { sh: run.sh, eng: run.eng, kept, cl, _run: PhantomData },
            Cursor {
                code,
                #[cfg(target_arch = "wasm32")]
                mapped,
            },
            attn,
        )
    }
    // A check point: load the layout and announce it. The exclusive borrows end every &Layout this pin handed out before and every
    // page and chunk the cursor handed out, and the cursor is in no page after it: the run loop goes on with the empty chunk.
    // The attention word is taken here and nowhere else, so that ATTN_CODE is never lowered without the cursor being taken; the bits
    // it held are the result. Where it held ATTN_CODE, pages or a slot table were retired, and the cpu passes them, before it loads
    // the layout: the one it held may name a retired table, the one it loads after the pass does not. The pass is this cpu's promise
    // that it holds none of the pages retired so far, which the exclusive borrow of its own cursor shows. With the cursor of another
    // cpu this is no check point: nothing is taken and nothing moves (0).
    pub fn checkpoint(&mut self, cur: &mut Cursor<'_>) -> u32 {
        // SAFETY: The running claim keeps the storage alive. Only its address is needed.
        let k = unsafe { &raw mut (*self.kept).code };
        if !core::ptr::eq(cur.code.as_ptr(), k) {
            return 0;
        }
        #[cfg(armuser_jit_trace)]
        let t = trace::Hold::new();
        let attn = self.sh.attn.swap(0, AcqRel);
        #[cfg(armuser_jit_trace)]
        if attn & ATTN_CODE != 0 {
            t.put(trace::CHECK, &[trace::id(self.eng), trace::id(&self.sh.running)]);
        }
        #[cfg(armuser_jit_trace)]
        drop(t);
        cur.leave();
        if attn & ATTN_CODE != 0 {
            self.eng.pass(self.sh);
        }
        let cl = self.eng.layout.load(Acquire);
        // SAFETY: The previous seen generation pins this layout until publication below.
        let gen = unsafe { (*cl).l.gen };
        debug_assert!(gen >= self.sh.seen.load(Relaxed)); // layouts only move forward: quiesce relies on it
        self.sh.seen.store(gen, SeqCst);
        cur.code.set(KeptCode { gen, ..cur.code.get() });
        self.cl = cl;
        attn
    }
    // The layout of the last check point.
    #[inline(always)]
    pub fn layout(&self) -> &Layout {
        // SAFETY: The pin keeps the announced generation until the next exclusive checkpoint.
        unsafe { &(*self.cl).l }
    }
    // The layout published last: layout.load(Acquire) inside an instruction.
    #[inline(always)]
    pub fn latest(&self) -> &Layout {
        // SAFETY: The running CPU keeps this and every newer layout until its next checkpoint.
        unsafe { &(*self.eng.layout.load(Acquire)).l }
    }
    #[inline(always)]
    pub fn engine(&self) -> &'r RawEngine {
        self.eng
    }
    // The pages of the page map the cpu remembers. For the code of this crate only: what is in them must be what a run of this cpu put there.
    #[inline(always)]
    pub(crate) fn near(&mut self) -> &mut Remembered {
        // SAFETY: Only this pin can borrow the near field during the running claim.
        unsafe { &mut (*self.kept).near }
    }
    // jit/: the address of the attention word, which compiled code polls.
    #[cfg(feature = "aot")]
    pub fn attn_addr(&self) -> usize {
        self.sh.attn.as_ptr().expose_provenance()
    }
    // Whether a check point is due: another thread raised a bit of the attention word.
    #[inline(always)]
    pub fn attention(&self) -> bool {
        self.sh.attn.load(Relaxed) != 0
    }
    // The run answers the stop request it found pending at its start (Pin::new): that bit alone goes.
    pub(crate) fn take_stop(&self) {
        self.sh.attn.fetch_and(!ATTN_STOP, AcqRel);
    }
}
