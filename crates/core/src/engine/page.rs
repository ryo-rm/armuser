use super::*;

// A decoded page of an engine that is kept for 'a (the head of this file): a handle, not a reference, because what lies behind the
// header depends on the form and the header is written when the page is retired.
#[derive(Clone, Copy)]
pub struct PageHead<'a>(pub(super) NonNull<PageBox>, pub(super) PhantomData<&'a PageBox>);
impl<'a> PageHead<'a> {
    #[inline(always)]
    pub(super) fn geo(self) -> Geo {
        // SAFETY: The page is retained and its geometry is immutable after sealing.
        unsafe { (&raw const (*self.0.as_ptr()).geo).read() }
    }
    // Only records with the page's position shift may be read from its body.
    #[inline(always)]
    pub(crate) fn view<I: Record>(self) -> Option<Page<'a, I>> {
        if self.geo().accepts::<I>() {
            Some(Page { head: self, _records: PhantomData })
        } else {
            None
        }
    }
    // The slot of the page's compiled code, its hotness counter and the words the run loop asked to enter at (jit/mod.rs).
    // With shared memory, the slot is that of the worker w (jit/mod.rs, Worker).
    #[cfg(feature = "aot")]
    #[inline(always)]
    pub fn jit(self, w: crate::jit::Worker) -> (&'a AtomicU32, &'a AtomicU32, &'a [AtomicU32; PAGE_WORDS / 32]) {
        // SAFETY: The page keeps all three atomic fields alive for the handle lifetime.
        unsafe { (w.of(&(*self.0.as_ptr()).jit), &(*self.0.as_ptr()).heat, &(*self.0.as_ptr()).want) }
    }
    #[cfg(feature = "aot")]
    #[inline(always)]
    pub fn jit_bytes(self, w: crate::jit::Worker) -> &'a AtomicU32 {
        // SAFETY: The retained page owns the worker charge atomics.
        unsafe { w.of(&(*self.0.as_ptr()).jit_bytes) }
    }
    #[cfg(feature = "aot")]
    pub fn forget_jit_charge(self, w: crate::jit::Worker) -> u32 {
        #[cfg(feature = "jit")]
        {
            self.group_threshold(w).store(0, Relaxed);
            self.rebuild(w).store(0, Relaxed);
            self.rejected(w).store(0, Relaxed);
        }
        self.jit_bytes(w).swap(0, Relaxed)
    }
    #[cfg(feature = "jit")]
    pub fn rebuild(self, w: crate::jit::Worker) -> &'a AtomicU32 {
        // SAFETY: The retained page owns the worker rebuild counters.
        unsafe { w.of(&(*self.0.as_ptr()).rebuild) }
    }
    #[cfg(feature = "jit")]
    pub fn rejected(self, w: crate::jit::Worker) -> &'a AtomicU64 {
        // SAFETY: The retained page owns the worker rejection masks.
        unsafe { w.of(&(*self.0.as_ptr()).rejected) }
    }
    #[cfg(feature = "jit")]
    pub fn group_threshold(self, w: crate::jit::Worker) -> &'a core::sync::atomic::AtomicU8 {
        // SAFETY: The retained page owns the worker thresholds.
        unsafe { w.of(&(*self.0.as_ptr()).group_threshold) }
    }
    #[cfg(all(feature = "aot", not(armuser_shared_memory)))]
    pub fn clear_operands(self) {
        let empty = crate::jit::EMPTY_OPERANDS.as_ptr().cast_mut();
        let p = self.operands().swap(empty, Relaxed);
        if p != empty {
            // SAFETY: Only the single-worker build has banks. A sweep or replacement retires the old code with its bank.
            unsafe { free(p.cast()) };
        }
    }
    #[cfg(all(feature = "aot", not(armuser_shared_memory)))]
    fn operands(self) -> &'a AtomicPtr<crate::jit::OperandSpan> {
        // SAFETY: The retained header owns the atomic bank pointer.
        unsafe { &(*self.0.as_ptr()).operands }
    }
    #[cfg(all(feature = "aot", not(armuser_shared_memory)))]
    pub fn bind_operands(self, slot: u32) {
        // Recompiling with new entries can change both the number and order of sites.
        self.clear_operands();
        let count = index(crate::api::jit_sites(slot, &mut (), &mut crate::jit::JitCtx::default(), u32::MAX));
        if count != 0 && count <= PAGE_WORDS {
            // The first entry holds the generation for the whole bank.
            let p = allocate::<crate::jit::OperandSpan>(count + 1);
            if !p.is_null() {
                self.operands().store(p, Relaxed);
            }
        }
    }
    #[cfg(feature = "aot")]
    pub fn jit_looked(self) -> &'a AtomicU64 {
        // SAFETY: The retained page owns the atomic worker mask.
        unsafe { &(*self.0.as_ptr()).looked }
    }
    // jit/: with shared memory, the page's number among the decoded pages the engine made, by which a cpu counts its entries into the page
    // (jit/heat.rs); a new one when the engine forgets its compiled code (control.rs, sweep). Written under mu.
    #[cfg(all(feature = "jit", armuser_shared_memory))]
    pub fn jit_serial(self) -> &'a AtomicU32 {
        // SAFETY: The retained page owns the atomic serial.
        unsafe { &(*self.0.as_ptr()).serial }
    }
    #[cfg(feature = "aot")]
    pub fn addr(self) -> usize {
        self.0.as_ptr().expose_provenance()
    }
    #[cfg(feature = "aot")]
    pub(crate) fn map_page(self) -> Option<u64> {
        // SAFETY: The map index is atomic and lives with this page.
        unsafe { (*self.0.as_ptr()).mpage.load(Relaxed).checked_sub(1) }
    }
    #[cfg(feature = "aot")]
    pub(crate) fn set_map_page(self, page: u64) {
        // SAFETY: The retained page owns this atomic map index.
        unsafe { (*self.0.as_ptr()).mpage.store(page + 1, Relaxed) }
    }
}

#[derive(Clone, Copy)]
pub struct Page<'a, I: Record> {
    pub(crate) head: PageHead<'a>,
    _records: PhantomData<&'a Rec<I>>,
}
impl<'a, I: Record> Page<'a, I> {
    // What lies behind the header: the records of a whole page, the table of a chunked one.
    #[inline(always)]
    fn body(self) -> *mut u8 {
        // SAFETY: Every page allocation includes a body immediately after its aligned header.
        unsafe { self.head.0.as_ptr().add(1).cast() }
    }
    // The entry of the table of a chunked page for the word k. The index is masked to the page, so that it needs no check.
    #[inline(always)]
    pub(super) fn entry(self, g: Geo, k: usize) -> &'a AtomicPtr<Rec<I>> {
        // SAFETY: The checked chunk geometry masks the index to this retained page’s table.
        unsafe { &*self.body().cast::<AtomicPtr<Rec<I>>>().add((k & (g.positions() - 1)) >> g.shift()) }
    }
    // The chunk that holds the word k of the page: of a whole page its records, of a chunked page the chunk if a word of it was decoded.
    #[inline(always)]
    pub fn chunk(self, k: usize) -> Option<Chunk<'a, I>> {
        self.chunk_as(self.head.geo(), k)
    }
    // The same for a caller that knows the form g of the page.
    #[inline(always)]
    pub(super) fn chunk_as(self, g: Geo, k: usize) -> Option<Chunk<'a, I>> {
        if !g.accepts::<I>() {
            return None;
        }
        if g.whole() {
            // The mask of a whole page is a constant here: nothing a reader of the records waits for depends on g.
            return Some(Chunk { recs: self.body().cast(), nmask: Geo::DEFAULT.nmask::<I>(), _p: PhantomData });
        }
        // A chunk in the table is freed with the page (Reclaim::page), which is kept for 'a.
        let c = self.entry(g, k).load(Acquire);
        if c.is_null() {
            return None;
        }
        Some(Chunk { recs: c, nmask: g.nmask::<I>(), _p: PhantomData })
    }
    // jit/: the page at the address that addr gave, which the caller holds as it held that page (jit/: the page of the running
    // compiled code, or one of the table of vmem.rs, JitCode).
    #[cfg(feature = "aot")]
    pub(crate) fn at_addr(p: usize) -> Option<Page<'a, I>> {
        NonNull::new(core::ptr::with_exposed_provenance_mut::<PageBox>(p)).map(|p| PageHead(p, PhantomData)).and_then(PageHead::view)
    }
    // The record of the word k of the page as it is now: empty also where the page has no chunk.
    #[inline(always)]
    pub fn load(self, k: usize) -> Seen<'a, I> {
        match self.chunk(k) {
            Some(c) => c.rec(k).load(),
            None => I::EMPTY_REC.load(),
        }
    }
}

// What waits on Shared::retired: the header of a decoded page and of a slot table.
#[repr(C, align(8))]
pub(super) struct Retired {
    pub(super) next: *mut Retired,
    pub(super) page: bool, // the header of a PageBox: Reclaim::page frees it
    pub(super) stamp: u64, // the epoch of its retirement
}

// A decoded page and what belongs to it. The code table or a slot holds it, or it is retired. Behind it lie the records of the page
// or the table of its chunks (Page::body).
#[repr(C, align(8))]
pub(super) struct PageBox {
    pub(super) link: Retired,
    pub(super) next: *mut PageBox, // Shared::live, while a slot holds the page
    pub(super) prev: *mut PageBox,
    pub(super) at: usize, // the index of that slot
    pub(super) geo: Geo,  // the form of the engine, written before the page is sealed and never again
    // jit/: the table index of the page's compiled code, 0 none, u32::MAX refused; dies with the page. With shared memory one for each worker,
    // whose function table it indexes (jit/mod.rs, Worker).
    #[cfg(feature = "aot")]
    pub(super) jit: crate::jit::PerWorker<AtomicU32>,
    #[cfg(feature = "aot")]
    heat: AtomicU32,
    #[cfg(feature = "aot")]
    want: [AtomicU32; PAGE_WORDS / 32], // jit/: a bit for each word the run loop asked to enter at
    #[cfg(feature = "aot")]
    pub(super) mpage: AtomicU64,
    #[cfg(feature = "aot")]
    pub(super) jit_bytes: crate::jit::PerWorker<AtomicU32>, // PageHead::jit_bytes
    #[cfg(feature = "aot")]
    looked: AtomicU64, // PageHead::jit_looked: a bit for each of up to 64 workers
    #[cfg(all(feature = "aot", not(armuser_shared_memory)))]
    pub(super) operands: AtomicPtr<crate::jit::OperandSpan>,
    #[cfg(all(feature = "jit", armuser_shared_memory))]
    pub(super) serial: AtomicU32, // PageHead::jit_serial
    #[cfg(feature = "jit")]
    group_threshold: crate::jit::PerWorker<core::sync::atomic::AtomicU8>,
    #[cfg(feature = "jit")]
    rebuild: crate::jit::PerWorker<AtomicU32>,
    #[cfg(feature = "jit")]
    rejected: crate::jit::PerWorker<AtomicU64>,
}
#[cfg(feature = "aot")]
const fn page_offset(offset: usize) -> u32 {
    let [a, b, c, d, ..] = offset.to_le_bytes();
    u32::from_le_bytes([a, b, c, d])
}

#[cfg(all(feature = "jit", not(armuser_shared_memory)))]
pub(crate) const OPERAND_OFF: u32 = page_offset(core::mem::offset_of!(PageBox, operands));
#[cfg(all(feature = "jit", armuser_shared_memory))]
pub(crate) const OPERAND_OFF: u32 = 0;
// jit/: where compiled code reads the table index of a page's compiled code, from the page a slot holds (jit/emit.rs, E::link).
#[cfg(feature = "aot")]
pub(crate) const JIT_OFF: u32 = page_offset(core::mem::offset_of!(PageBox, jit));
#[cfg(feature = "aot")]
pub(crate) const WANT_OFF: u32 = page_offset(core::mem::offset_of!(PageBox, want));
const _: () = assert!(
    core::mem::align_of::<PageBox>() >= core::mem::align_of::<Rec>() && core::mem::align_of::<PageBox>() >= core::mem::align_of::<AtomicPtr<Rec>>()
);
const _: () =
    assert!(core::mem::align_of::<Slab>() >= core::mem::align_of::<Rec>() && core::mem::size_of::<*mut Slab>() <= core::mem::size_of::<u64>());
// ALLOCATED: what is placed at the start of a block of calloc needs no more than the 8 bytes calloc aligns to. (A cpu, which wants a
// cache line, aligns itself inside a larger block: cpu_new.)
const _: () = {
    use core::mem::align_of;
    assert!(
        align_of::<Slab>() <= 8
            && align_of::<Retired>() <= 8
            && align_of::<PageBox>() <= 8
            && align_of::<Node>() <= 8
            && align_of::<Alloc>() <= 8
            && align_of::<RawEngine>() <= 8
    );
};

// A decoded page of an engine, or none. RawEngine::page of the engine it came from turns it into the page. The code table or the slot that holds
// it owns the page; what takes it out hands it to Pages::retire, once.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PageRef(pub(super) *mut PageBox);
impl PageRef {
    pub const NONE: PageRef = PageRef(null_mut());
    pub fn is_none(self) -> bool {
        self.0.is_null()
    }
}

// A new decoded page without a decoded word, that nothing holds yet. seal hands it to the table or the slot that will hold it. Dropped
// unsealed, it is freed.
pub struct PageBuf<'g>(pub(super) *mut PageBox, pub(super) &'g AtomicUsize);
impl PageBuf<'_> {
    pub fn seal(self) -> PageRef {
        let p = self.0;
        core::mem::forget(self);
        PageRef(p)
    }
}
impl Drop for PageBuf<'_> {
    fn drop(&mut self) {
        // SAFETY: An unsealed buffer owns its initialized header.
        let bytes = unsafe { (*self.0).geo.page_bytes() };
        // SAFETY: No chunk or reader can refer to an unpublished page.
        unsafe { armu_code_free(self.0.cast()) };
        self.1.fetch_sub(bytes, Relaxed);
    }
}

// The decoded page of one 4 KiB page of the direct region: none until the first fetch, none again after an invalidation. A cpu reads it
// without the lock, with SeqCst as the stores that clear it (the note on reclaiming above). A slot holds a page only while the current
// layout makes its page executable: page_install fills it under mu after that test, and the change that takes the right away clears it
// in the hold of mu that publishes the layout (memory.rs, region_set_exec), so a cpu that finds a page in a slot needs no test of its own.
#[repr(transparent)]
pub struct Slot(AtomicPtr<PageBox>);
impl Slot {
    #[inline(always)]
    pub(crate) fn get(&self) -> PageRef {
        PageRef(self.0.load(SeqCst))
    }
    // An empty slot gets its page. Under mu.
    pub(super) fn set(&self, p: *mut PageBox) {
        self.0.store(p, SeqCst)
    }
    // The page leaves the slot. Under mu.
    pub(super) fn take(&self) -> *mut PageBox {
        self.0.swap(null_mut(), SeqCst)
    }
}

// The slot table of a direct region of n pages: p points behind the Retired header of its block.
#[derive(Clone, Copy)]
pub struct SlotsRef {
    pub(super) p: *const Slot,
    pub(super) n: usize,
}
