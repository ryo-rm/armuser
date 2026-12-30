use super::*;
#[cfg(all(target_family = "wasm", target_os = "unknown"))]
pub(crate) mod blocks {
    use super::{zero_page, PAGE_BYTES, PIECE_BYTES};
    use core::sync::atomic::{AtomicUsize, Ordering};

    use alloc::collections::BTreeMap;
    struct Blocks {
        recycled: BTreeMap<usize, Vec<usize>>,
        fresh: core::ops::Range<usize>,
    }
    struct Spares(core::cell::UnsafeCell<Blocks>);
    #[allow(unsafe_code)]
    unsafe impl Sync for Spares {} // only the stepping thread makes and frees blocks
    static SPARE: Spares = Spares(core::cell::UnsafeCell::new(Blocks { recycled: BTreeMap::new(), fresh: 0..0 }));
    struct Dirty(core::cell::UnsafeCell<Vec<(usize, usize)>>);
    #[allow(unsafe_code)]
    unsafe impl Sync for Dirty {} // same ownership as SPARE
    static DIRTY: Dirty = Dirty(core::cell::UnsafeCell::new(Vec::new()));
    static RUNS: AtomicUsize = AtomicUsize::new(0);

    pub(crate) struct Run;

    impl Run {
        #[allow(unsafe_code)]
        pub(crate) fn new() -> Self {
            RUNS.fetch_add(1, Ordering::Relaxed);
            // Only the stepping thread creates runs or returns their blocks. No host call occurs during the scrub.
            unsafe {
                for (addr, size) in (*DIRTY.0.get()).drain(..) {
                    clear(core::ptr::with_exposed_provenance_mut(addr), size);
                    (*SPARE.0.get()).recycled.entry(size).or_default().push(addr);
                }
            }
            Run
        }
    }

    impl Drop for Run {
        fn drop(&mut self) {
            RUNS.fetch_sub(1, Ordering::Relaxed);
        }
    }

    #[allow(unsafe_code)]
    // The caller owns the entire block of whole pages.
    unsafe fn clear(host: *mut u8, size: usize) {
        for offset in (0..size).step_by(PAGE_BYTES) {
            let page = host.add(offset);
            if !zero_page(page) {
                page.write_bytes(0, PAGE_BYTES);
            }
        }
    }

    fn grow(pages: usize) -> usize {
        #[cfg(target_arch = "wasm32")]
        use core::arch::wasm32::memory_grow;
        #[cfg(target_arch = "wasm64")]
        use core::arch::wasm64::memory_grow;
        memory_grow(0, pages)
    }

    #[allow(unsafe_code)]
    // Only the stepping thread may request a nonempty, page-aligned block.
    pub unsafe fn get(size: usize) -> *mut u8 {
        const STEP: usize = 8;
        let spare = &mut *SPARE.0.get();
        if let Some(at) = spare.recycled.get_mut(&size).and_then(Vec::pop) {
            return core::ptr::with_exposed_provenance_mut(at);
        }
        if size == PIECE_BYTES {
            if let Some(page) = spare.fresh.next() {
                return core::ptr::with_exposed_provenance_mut(page.saturating_mul(PIECE_BYTES));
            }
            let page = grow(STEP);
            if page != usize::MAX {
                spare.fresh = page.saturating_add(1)..page.saturating_add(STEP);
                return core::ptr::with_exposed_provenance_mut(page.saturating_mul(PIECE_BYTES));
            }
        }
        match grow(size.div_ceil(PIECE_BYTES)) {
            usize::MAX => core::ptr::null_mut(),
            page => core::ptr::with_exposed_provenance_mut(page.saturating_mul(PIECE_BYTES)),
        }
    }
    #[allow(unsafe_code)]
    // The caller returns exactly one live allocation of get, after detaching every mapping.
    pub unsafe fn put(host: *mut u8, size: usize) {
        if RUNS.load(Ordering::Relaxed) == 0 {
            (*DIRTY.0.get()).push((host.expose_provenance(), size));
        } else {
            clear(host, size);
            (*SPARE.0.get()).recycled.entry(size).or_default().push(host.expose_provenance());
        }
    }
    // The spare blocks are forgotten: a compact snapshot does not hold their memory, so the instance that restores it must not be told of them.
    #[allow(unsafe_code)]
    pub unsafe fn forget() {
        let spare = &mut *SPARE.0.get();
        spare.recycled.clear();
        spare.fresh = 0..0;
    }
}
#[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
pub(super) mod blocks {
    #[allow(unsafe_code)]
    // Only the stepping thread may request a nonempty, page-aligned block.
    pub unsafe fn get(size: usize) -> *mut u8 {
        #[cfg(test)]
        if let Some(left) = super::refused::PIECES.get() {
            super::refused::PIECES.set(left.checked_sub(1));
            if left == 0 {
                return core::ptr::null_mut();
            }
        }
        match alloc::alloc::Layout::from_size_align(size, 4096) {
            Ok(layout) if size != 0 => alloc::alloc::alloc_zeroed(layout),
            _ => core::ptr::null_mut(),
        }
    }
    #[allow(unsafe_code)]
    // The caller returns exactly one live allocation of get, after detaching every mapping.
    pub unsafe fn put(host: *mut u8, size: usize) {
        if let Ok(layout) = alloc::alloc::Layout::from_size_align(size, 4096) {
            alloc::alloc::dealloc(host, layout);
        }
    }
    #[allow(unsafe_code)]
    pub unsafe fn forget() {}
}

pub(super) struct PieceTable {
    ptr: core::ptr::NonNull<AtomicPtr<u8>>,
    pages: usize,
    bytes: usize,
}
impl PieceTable {
    #[allow(unsafe_code)]
    pub(super) fn new(pages: usize) -> Option<Self> {
        let bytes = pages.checked_mul(core::mem::size_of::<AtomicPtr<u8>>())?.checked_next_multiple_of(PIECE_BYTES)?;
        if bytes == 0 || bytes > isize::MAX.cast_unsigned() {
            return None;
        }
        // blocks::get returns zeroed memory aligned to at least a guest page.
        let ptr = core::ptr::NonNull::new(unsafe { blocks::get(bytes) }.cast())?;
        Some(Self { ptr, pages, bytes })
    }
    #[allow(unsafe_code)]
    pub(super) fn frames(&self) -> &[AtomicPtr<u8>] {
        // The allocation holds pages atomic pointers and stays at this address through Drop.
        unsafe { core::slice::from_raw_parts(self.ptr.as_ptr(), self.pages) }
    }
}
impl Drop for PieceTable {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // Machine is dropped before GuestMem. No engine still reads the index.
        unsafe { blocks::put(self.ptr.as_ptr().cast(), self.bytes) };
    }
}

// The frames of the runs that have a page source: 4096 bytes each. In the plain WebAssembly module they are taken from the linear memory
// sixteen at a time and never given back to it, as the blocks above and for their reason (the module cannot shrink its memory, and a zeroed
// block of the allocator would be written). A frame that is freed waits in a list threaded through the frames themselves, so the pool keeps
// nothing in the memory of the allocator, which is what a compact snapshot stores: at the moment of the snapshot no frame exists, and the
// restored instance begins with an empty pool (forget). Frames that follow one another out of a fresh piece are neighbours in host memory,
// which the page map of the core keeps as one entry when their pages are neighbours too.
#[cfg(all(target_family = "wasm", target_os = "unknown"))]
pub(super) mod pool {
    use super::pieces::Pieces;
    const FRAME: usize = 4096;
    const PIECE: usize = 16 * FRAME;
    struct Pool(core::cell::UnsafeCell<Pieces<FRAME, PIECE>>);
    #[allow(unsafe_code)]
    unsafe impl Sync for Pool {} // only the stepping thread: a run with a page source has no workers (workers.rs, dispatches)
    static POOL: Pool = Pool(core::cell::UnsafeCell::new(Pieces::new()));

    // A frame, of zeros when `zeroed`; null when the memory cannot grow.
    #[allow(unsafe_code)]
    pub fn get(zeroed: super::Init) -> *mut u8 {
        let grow = || {
            #[cfg(target_arch = "wasm32")]
            let grown = core::arch::wasm32::memory_grow(0, PIECE / 65536);
            #[cfg(target_arch = "wasm64")]
            let grown = core::arch::wasm64::memory_grow(0, PIECE / 65536);
            // Memory the module has just grown by is zero, aligned to 64 KiB, and no one else's.
            (grown != usize::MAX).then(|| grown.saturating_mul(65536))
        };
        // The free list holds only frames of put, and grow gives what Pieces::get asks for (above).
        unsafe { (*POOL.0.get()).get(zeroed, grow) }
    }
    // p is a frame of get that nothing points at any more.
    #[allow(unsafe_code)]
    pub unsafe fn put(p: *mut u8) {
        p.write_bytes(0, FRAME);
        (*POOL.0.get()).put(p);
    }
    // The pool is empty again, for the instance that restores a compact snapshot: its memory ends where the kept memory ends.
    #[allow(unsafe_code)]
    pub fn forget() {
        unsafe { *POOL.0.get() = Pieces::new() };
    }
}
// The free list and the fresh piece of the pool of the plain module, apart from the memory they take from, so that the verifier can check them
// (proofs below) on memory of its own.
#[cfg(any(all(target_family = "wasm", target_os = "unknown"), kani))]
#[allow(dead_code)]
pub(super) mod pieces {
    // Frames of FRAME bytes, taken PIECE bytes at a time.
    pub struct Pieces<const FRAME: usize, const PIECE: usize> {
        free: usize, // the first frame of the list, 0 for none: each free frame holds the address of the next in its first word
        next: usize, // the fresh frames of the last piece are [next, end)
        end: usize,
    }
    impl<const FRAME: usize, const PIECE: usize> Pieces<FRAME, PIECE> {
        pub const fn new() -> Self {
            Pieces { free: 0, next: 0, end: 0 }
        }
        // A frame, of zeros when `zeroed`; null when the list is empty and grow has no piece.
        // Safety: every frame on the list came from put; grow gives the address of PIECE bytes of zeros that nothing else uses, not 0, aligned
        // to FRAME, which is a multiple of the size of a word, as PIECE is of FRAME.
        #[allow(unsafe_code)]
        pub unsafe fn get(&mut self, zeroed: super::Init, grow: impl FnOnce() -> Option<usize>) -> *mut u8 {
            if self.free != 0 {
                let p: *mut u8 = core::ptr::with_exposed_provenance_mut(self.free);
                // A free frame is aligned to FRAME and holds the link in its first word (put).
                self.free = p.cast::<usize>().read();
                if zeroed == super::Init::Zero {
                    core::ptr::write_bytes(p, 0, FRAME);
                }
                return p;
            }
            if self.next == self.end {
                let Some(at) = grow() else { return core::ptr::null_mut() };
                // The piece is zero.
                (self.next, self.end) = (at, at.saturating_add(PIECE));
            }
            let p = core::ptr::with_exposed_provenance_mut(self.next);
            self.next = self.next.saturating_add(FRAME);
            p
        }
        // Safety: p is a frame of get that nothing points at any more.
        #[allow(unsafe_code)]
        pub unsafe fn put(&mut self, p: *mut u8) {
            p.cast::<usize>().write(self.free);
            self.free = p.expose_provenance();
        }
    }
}
// Elsewhere a frame is a block of the allocator, which takes it back.
#[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
pub(super) mod pool {
    const FRAME: usize = 4096;
    #[allow(unsafe_code)]
    pub fn get(zeroed: super::Init) -> *mut u8 {
        match alloc::alloc::Layout::from_size_align(FRAME, FRAME) {
            Ok(layout) if zeroed == super::Init::Zero => unsafe { alloc::alloc::alloc_zeroed(layout) },
            Ok(layout) => unsafe { alloc::alloc::alloc(layout) },
            Err(_) => core::ptr::null_mut(),
        }
    }
    #[allow(unsafe_code)]
    // No mapping or live borrow of this frame of get remains.
    pub unsafe fn put(p: *mut u8) {
        if let Ok(layout) = alloc::alloc::Layout::from_size_align(FRAME, FRAME) {
            alloc::alloc::dealloc(p, layout);
        }
    }
    pub fn forget() {}
}

// The failures of memory that a unit test asks for (armu_linux_test_refuse, tests/include/linux/process.h): what the core and the allocator
// answer when they have no memory, at a moment no test could otherwise choose. Both counts are 0 unless a test set them, and then the
// paths below answer as they do for a real refusal: new_frame as pool::get with no memory, hide as an unmap the core refused.
pub(super) mod refused {
    use core::cell::Cell;
    thread_local! {
        pub static UNMAPS: Cell<u32> = const { Cell::new(0) };
        pub static FRAMES: Cell<u32> = const { Cell::new(0) };
        // Native tests can use the WebAssembly layout and refuse one block after this many successes.
        #[cfg(test)]
        pub static PIECES: Cell<Option<usize>> = const { Cell::new(None) };
    }
    // Whether the next operation of this kind is refused, counting it.
    pub fn take(which: &'static std::thread::LocalKey<Cell<u32>>) -> bool {
        which.with(|c| {
            let n = c.get();
            c.set(n.saturating_sub(1));
            n != 0
        })
    }
}
// A frame of the pool, or null as when the pool has no memory.
pub(super) fn new_frame(zeroed: Init) -> *mut u8 {
    if refused::take(&refused::FRAMES) {
        return core::ptr::null_mut();
    }
    pool::get(zeroed)
}

/// `armu_linux_test_refuse`: for the unit tests of this repository only, declared in `tests/include/linux/process.h` and in no public header;
/// no API, and any release may change it.
#[doc(hidden)]
#[no_mangle]
#[allow(unsafe_code)]
pub extern "C" fn armu_linux_test_refuse(unmaps: u32, frames: u32) {
    refused::UNMAPS.with(|c| c.set(unmaps));
    refused::FRAMES.with(|c| c.set(frames));
}
