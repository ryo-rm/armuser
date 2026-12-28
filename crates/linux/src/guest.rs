use crate::host::Host;
use crate::report::{PROT_READ, PROT_WRITE};
use armuser_core::ffi::{RawEngine, ARMU_OK};
use core::sync::atomic::{AtomicPtr, Ordering};
use std::cell::RefCell;
use std::collections::BTreeMap;

const PAGE: u64 = 4096;
// Lazy areas end here, half way up the 48 address bits of AArch64 Linux: below it is what a program that keeps a pointer in 47 bits can hold, and
// above it is the hostcall region (hostcall.rs).
pub(crate) const LAZY_HI: u64 = 1 << 47;
// A new run of pages for a lazy area starts where this many pages are free in a row, so that the pages of an area touched in order are neighbours
// in the block: the page map of the core keeps one entry for them, and a buffer over them goes to the host without a copy.
const RUN: usize = 16;
// The most lazy areas a process has, and the most ranges each list of mm.rs keeps: what vm.max_map_count is by default on Linux, where the call
// that would pass it fails with ENOMEM. The address space is large enough for a guest to ask for more than the layer could keep count of.
pub(crate) const MAX_AREAS: usize = 65530;
// The most that one call moves through a copy of a lazy range, as mm.rs copies in pieces of this size.
const BOUNCE: u64 = 1 << 20;

const PIECE_BYTES: usize = 1 << 16;
const LIBRARY_WINDOW: usize = 4 << 20;

const PLAIN: bool = cfg!(all(target_family = "wasm", target_os = "unknown"));

pub struct GuestMem {
    pieces: BTreeMap<usize, *mut u8>,
    piece_frames: Option<PieceTable>,
    host: *mut u8,
    lo: u64,
    size: u64,
    owned: bool,
    // Backing for direct or page-source memory. With a page source, host is null and nothing reads it.
    frames: Backing,
    // Who holds each page of the block, and the lazy areas. None for a region alone (GuestMem::new): nothing outside it is memory.
    book: Option<Box<Book>>,
}

// Taken and lent pages both count against the block budget.
struct Book {
    #[cfg(feature = "aarch32")]
    rights: Vec<std::sync::atomic::AtomicU8>,
    pages: usize,
    eng: *mut RawEngine, // the engine whose page map shows the lent pages; null until Machine::new
    used: Bits,
    own: Bits,
    ever: Bits,
    free: u64,                     // pages whose bit is clear
    peak: u64,                     // the most pages that were in use at a time
    first: usize,                  // no word of used below this index has a clear bit
    lent: BTreeMap<u64, u32>,      // the page number (address / 4096) of a page of a lazy area that has memory -> its page of the block
    owner: BTreeMap<u32, u64>,     // the same pairs the other way round
    areas: Vec<(u64, u64)>,        // the lazy areas [first, second), sorted by address, disjoint, neighbours joined
    short: bool,                   // a page of a lazy area needed memory and no page was free
    shares: crate::shared::Shares, // the ranges of the lazy areas that show a shared object (guest/shared.rs)
    guards: guards::Guards,
    #[cfg(armuser_sched_trace)]
    space: u32, // the number of this memory in the record of the shared objects (share_log.rs), 0 before its first record
    fresh: bool,
    // Recording of first touches (linux.h, "First touch"). Off, and then the fields below stay empty and cost nothing.
    record: bool,
    shown: Bits,
    shown_pages: u64,
    peak_held: u64,           // the most pages that had memory (shown or lent) at a time
    touched: Vec<(u64, u64)>, // the runs [address, pages) that got memory since take_touched
}

// What GuestMem::touch did.
#[derive(PartialEq, Eq, Debug)]
pub enum Touch {
    Mapped,      // a page got memory: the access can run again
    Outside,     // no page of the range is a page of a lazy area without memory
    Short,       // a page needs memory and none is free
    Failed,      // a page needs its frame and the page source or the allocator did not give it: the run stops (source.rs)
    Fetch,       // a page needs its frame and the page source answered ARMU_HOST_FETCH_FIRST: the step ends asking for it (fetch.rs)
    Beyond(u64), // the page at this address shows a shared object that ends before it
}

#[cfg(all(target_family = "wasm", target_os = "unknown"))]
#[allow(unsafe_code)]
pub(crate) mod blocks {
    use super::{zero_page, PAGE, PIECE_BYTES};
    use core::sync::atomic::{AtomicUsize, Ordering};

    use std::collections::BTreeMap;
    struct Blocks {
        recycled: BTreeMap<usize, Vec<usize>>,
        fresh: core::ops::Range<usize>,
    }
    struct Spares(core::cell::UnsafeCell<Blocks>);
    unsafe impl Sync for Spares {} // only the stepping thread makes and frees blocks
    static SPARE: Spares = Spares(core::cell::UnsafeCell::new(Blocks { recycled: BTreeMap::new(), fresh: 0..0 }));
    struct Dirty(core::cell::UnsafeCell<Vec<(usize, usize)>>);
    unsafe impl Sync for Dirty {} // same ownership as SPARE
    static DIRTY: Dirty = Dirty(core::cell::UnsafeCell::new(Vec::new()));
    static RUNS: AtomicUsize = AtomicUsize::new(0);

    pub(crate) struct Run;

    impl Run {
        pub(crate) fn new() -> Self {
            RUNS.fetch_add(1, Ordering::Relaxed);
            // Only the stepping thread creates runs or returns their blocks. No host call occurs during the scrub.
            unsafe {
                for (addr, size) in (*DIRTY.0.get()).drain(..) {
                    clear(addr as *mut u8, size);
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

    unsafe fn clear(host: *mut u8, size: usize) {
        for offset in (0..size).step_by(PAGE as usize) {
            let page = host.add(offset);
            if !zero_page(page) {
                page.write_bytes(0, PAGE as usize);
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

    pub unsafe fn get(size: usize) -> *mut u8 {
        const STEP: usize = 8;
        let spare = &mut *SPARE.0.get();
        if let Some(at) = spare.recycled.get_mut(&size).and_then(Vec::pop) {
            return at as *mut u8;
        }
        if size == PIECE_BYTES {
            if let Some(page) = spare.fresh.next() {
                return (page * PIECE_BYTES) as *mut u8;
            }
            let page = grow(STEP);
            if page != usize::MAX {
                spare.fresh = page + 1..page + STEP;
                return (page * PIECE_BYTES) as *mut u8;
            }
        }
        match grow(size.div_ceil(PIECE_BYTES)) {
            usize::MAX => core::ptr::null_mut(),
            page => (page * PIECE_BYTES) as *mut u8,
        }
    }
    pub unsafe fn put(host: *mut u8, size: usize) {
        if RUNS.load(Ordering::Relaxed) == 0 {
            (*DIRTY.0.get()).push((host as usize, size));
        } else {
            clear(host, size);
            (*SPARE.0.get()).recycled.entry(size).or_default().push(host as usize);
        }
    }
    // The spare blocks are forgotten: a compact snapshot does not hold their memory, so the instance that restores it must not be told of them.
    pub unsafe fn forget() {
        let spare = &mut *SPARE.0.get();
        spare.recycled.clear();
        spare.fresh = 0..0;
    }
}
#[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
#[allow(unsafe_code)]
mod blocks {
    pub unsafe fn get(size: usize) -> *mut u8 {
        match std::alloc::Layout::from_size_align(size, 4096) {
            Ok(layout) if size != 0 => std::alloc::alloc_zeroed(layout),
            _ => core::ptr::null_mut(),
        }
    }
    pub unsafe fn put(host: *mut u8, size: usize) {
        if let Ok(layout) = std::alloc::Layout::from_size_align(size, 4096) {
            std::alloc::dealloc(host, layout);
        }
    }
    pub unsafe fn forget() {}
}

struct PieceTable {
    ptr: core::ptr::NonNull<AtomicPtr<u8>>,
    pages: usize,
    bytes: usize,
}
#[allow(unsafe_code)]
impl PieceTable {
    fn new(pages: usize) -> Option<Self> {
        let bytes = pages.checked_mul(core::mem::size_of::<AtomicPtr<u8>>())?.checked_next_multiple_of(PIECE_BYTES)?;
        if bytes == 0 || bytes > isize::MAX as usize {
            return None;
        }
        // blocks::get returns zeroed memory aligned to at least a guest page.
        let ptr = core::ptr::NonNull::new(unsafe { blocks::get(bytes) }.cast())?;
        Some(Self { ptr, pages, bytes })
    }
    fn frames(&self) -> &[AtomicPtr<u8>] {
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
#[allow(unsafe_code)]
mod pool {
    use super::pieces::Pieces;
    const FRAME: usize = 4096;
    const PIECE: usize = 16 * FRAME;
    struct Pool(core::cell::UnsafeCell<Pieces<FRAME, PIECE>>);
    unsafe impl Sync for Pool {} // only the stepping thread: a run with a page source has no workers (workers.rs, dispatches)
    static POOL: Pool = Pool(core::cell::UnsafeCell::new(Pieces::new()));

    // A frame, of zeros when `zeroed`; null when the memory cannot grow.
    pub fn get(zeroed: bool) -> *mut u8 {
        let grow = || {
            #[cfg(target_arch = "wasm32")]
            let grown = core::arch::wasm32::memory_grow(0, PIECE / 65536);
            #[cfg(target_arch = "wasm64")]
            let grown = core::arch::wasm64::memory_grow(0, PIECE / 65536);
            // Memory the module has just grown by is zero, aligned to 64 KiB, and no one else's.
            (grown != usize::MAX).then(|| grown * 65536)
        };
        // The free list holds only frames of put, and grow gives what Pieces::get asks for (above).
        unsafe { (*POOL.0.get()).get(zeroed, grow) }
    }
    // p is a frame of get that nothing points at any more.
    pub unsafe fn put(p: *mut u8) {
        p.write_bytes(0, FRAME);
        (*POOL.0.get()).put(p);
    }
    // The pool is empty again, for the instance that restores a compact snapshot: its memory ends where the kept memory ends.
    pub fn forget() {
        unsafe { *POOL.0.get() = Pieces::new() };
    }
}
// The free list and the fresh piece of the pool of the plain module, apart from the memory they take from, so that the verifier can check them
// (proofs below) on memory of its own.
#[cfg(any(all(target_family = "wasm", target_os = "unknown"), kani))]
#[allow(unsafe_code, dead_code)]
mod pieces {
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
        pub unsafe fn get(&mut self, zeroed: bool, grow: impl FnOnce() -> Option<usize>) -> *mut u8 {
            if self.free != 0 {
                let p = self.free as *mut u8;
                // A free frame is aligned to FRAME and holds the link in its first word (put).
                self.free = (p as *const usize).read();
                if zeroed {
                    core::ptr::write_bytes(p, 0, FRAME);
                }
                return p;
            }
            if self.next == self.end {
                let Some(at) = grow() else { return core::ptr::null_mut() };
                // The piece is zero.
                (self.next, self.end) = (at, at + PIECE);
            }
            let p = self.next as *mut u8;
            self.next += FRAME;
            p
        }
        // Safety: p is a frame of get that nothing points at any more.
        pub unsafe fn put(&mut self, p: *mut u8) {
            (p as *mut usize).write(self.free);
            self.free = p as usize;
        }
    }
}
// Elsewhere a frame is a block of the allocator, which takes it back.
#[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
#[allow(unsafe_code)]
mod pool {
    const FRAME: usize = 4096;
    pub fn get(zeroed: bool) -> *mut u8 {
        match std::alloc::Layout::from_size_align(FRAME, FRAME) {
            Ok(layout) if zeroed => unsafe { std::alloc::alloc_zeroed(layout) },
            Ok(layout) => unsafe { std::alloc::alloc(layout) },
            Err(_) => core::ptr::null_mut(),
        }
    }
    pub unsafe fn put(p: *mut u8) {
        if let Ok(layout) = std::alloc::Layout::from_size_align(FRAME, FRAME) {
            std::alloc::dealloc(p, layout);
        }
    }
    pub fn forget() {}
}

// The failures of memory that a unit test asks for (armu_linux_test_refuse, tests/include/linux/process.h): what the core and the allocator
// answer when they have no memory, at a moment no test could otherwise choose. Both counts are 0 unless a test set them, and then the
// paths below answer as they do for a real refusal: new_frame as pool::get with no memory, hide as an unmap the core refused.
mod refused {
    use std::cell::Cell;
    thread_local! {
        pub static UNMAPS: Cell<u32> = const { Cell::new(0) };
        pub static FRAMES: Cell<u32> = const { Cell::new(0) };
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
fn new_frame(zeroed: bool) -> *mut u8 {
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

impl Drop for GuestMem {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // The frames go back to the pool. The engine that read the table is gone (Proc keeps the machine before the memory), so nothing is
        // taken off a page map and no decoded code is dropped here.
        if self.frames.is_some() {
            self.fr_free_all();
        }
        self.share_drop();
        if self.pieced() {
            for (&start, &host) in &self.pieces {
                unsafe { blocks::put(host, self.piece(start).len()) };
            }
        } else if self.owned {
            unsafe { blocks::put(self.host, self.size as usize) };
        }
    }
}

fn word_mask(i: usize, first: usize, last: usize) -> u64 {
    let base = i * 64;
    (u64::MAX << first.saturating_sub(base)) & (u64::MAX >> (64 - (last - base).min(64)))
}

#[derive(Clone, Default)]
struct Bits(Vec<(usize, [u64; 8])>);

impl Bits {
    fn word(&self, i: usize) -> u64 {
        self.0.binary_search_by_key(&(i / 8), |e| e.0).map_or(0, |at| self.0[at].1[i % 8])
    }
    fn word_mut(&mut self, i: usize) -> &mut u64 {
        let key = i / 8;
        let at = self.0.binary_search_by_key(&key, |e| e.0).unwrap_or_else(|at| {
            self.0.insert(at, (key, [0; 8]));
            at
        });
        &mut self.0[at].1[i % 8]
    }
    fn bit(&self, page: usize) -> bool {
        self.word(page / 64) & (1 << (page % 64)) != 0
    }
    fn set(&mut self, page: usize, on: bool) {
        let mask = 1 << (page % 64);
        if on {
            *self.word_mut(page / 64) |= mask;
        } else if self.bit(page) {
            *self.word_mut(page / 64) &= !mask;
        }
    }
    fn words(&self) -> impl Iterator<Item = (usize, u64)> + '_ {
        self.0.iter().flat_map(|(key, chunk)| chunk.iter().enumerate().filter(|(_, w)| **w != 0).map(move |(j, &w)| (key * 8 + j, w)))
    }
    fn pages(&self) -> impl Iterator<Item = usize> + '_ {
        self.words().flat_map(|(i, mut w)| {
            std::iter::from_fn(move || {
                if w == 0 {
                    return None;
                }
                let bit = w.trailing_zeros() as usize;
                w &= w - 1;
                Some(i * 64 + bit)
            })
        })
    }
}
impl Book {
    fn new(pages: usize) -> Book {
        Book {
            guards: Default::default(),
            #[cfg(feature = "aarch32")]
            rights: Vec::new(),
            pages,
            eng: core::ptr::null_mut(),
            used: Bits::default(),
            own: Bits::default(),
            ever: Bits::default(),
            free: pages as u64,
            peak: 0,
            first: 0,
            lent: BTreeMap::new(),
            owner: BTreeMap::new(),
            areas: Vec::new(),
            short: false,
            shares: Default::default(),
            #[cfg(armuser_sched_trace)]
            space: 0,
            fresh: true,
            record: false,
            shown: Bits::default(),
            shown_pages: 0,
            peak_held: 0,
            touched: Vec::new(),
        }
    }
    fn bit(&self, page: usize) -> bool {
        self.used.bit(page)
    }
    fn set(&mut self, page: usize, on: bool) {
        self.used.set(page, on);
        if on {
            self.ever.set(page, true);
        } else {
            self.first = self.first.min(page / 64);
        }
    }
    // A free page outside [avoid.0, avoid.1): near if that is one, else the first of the lowest RUN free pages in a row, else the lowest.
    fn find(&mut self, near: Option<usize>, avoid: (usize, usize)) -> Option<usize> {
        let outside = |p: usize| p < avoid.0 || p >= avoid.1;
        if let Some(p) = near.filter(|&p| p < self.pages && !self.bit(p) && outside(p)) {
            return Some(p);
        }
        while self.used.word(self.first) == u64::MAX {
            self.first += 1;
        }
        // The search for a run gives up a few thousand pages past the lowest free page, so that a block in small pieces costs no long search.
        let (mut lowest, mut run) = (None, 0usize);
        for i in self.first..self.pages.div_ceil(64) {
            let w = self.used.word(i);
            if lowest.is_some_and(|l: usize| i * 64 > l + 4096) {
                break;
            }
            if w == u64::MAX {
                run = 0;
                continue;
            }
            for b in 0..64.min(self.pages - i * 64) {
                let p = i * 64 + b;
                if w >> b & 1 != 0 || !outside(p) {
                    run = 0;
                    continue;
                }
                lowest = lowest.or(Some(p));
                run += 1;
                if run == RUN {
                    return Some(p + 1 - RUN);
                }
            }
        }
        lowest
    }
    // The area that holds addr. The areas are sorted, so the searches are binary.
    fn area_at(&self, addr: u64) -> Option<(u64, u64)> {
        let above = self.areas.partition_point(|a| a.0 <= addr);
        above.checked_sub(1).and_then(|i| self.areas.get(i)).filter(|a| addr < a.1).copied()
    }
    // Whether [addr, end) lies wholly inside the lazy areas. Neighbours are joined, so one area holds a range that is covered.
    fn covers(&self, addr: u64, end: u64) -> bool {
        addr < end && self.area_at(addr).is_some_and(|a| end <= a.1)
    }
    // The end of the area that holds addr.
    fn area_end(&self, addr: u64) -> Option<u64> {
        self.area_at(addr).map(|a| a.1)
    }
    // Whether no area holds a page of [addr, end).
    fn vacant(&self, addr: u64, end: u64) -> bool {
        self.areas.get(self.areas.partition_point(|a| a.1 <= addr)).is_none_or(|a| a.0 >= end)
    }
    // A new area, which overlaps none. It joins the neighbours it touches.
    fn insert(&mut self, lo: u64, hi: u64) {
        let at = self.areas.partition_point(|a| a.0 < lo);
        let below = at.checked_sub(1).filter(|&i| self.areas.get(i).is_some_and(|a| a.1 == lo));
        let above = self.areas.get(at).is_some_and(|a| a.0 == hi);
        let end = if above { self.areas.remove(at).1 } else { hi };
        match below.and_then(|i| self.areas.get_mut(i)) {
            Some(a) => a.1 = end,
            None => self.areas.insert(at, (lo, end)),
        }
    }
    fn own_bit(&self, page: usize) -> bool {
        self.own.bit(page)
    }
    fn set_own(&mut self, page: usize, on: bool) {
        self.own.set(page, on);
    }
    // The pages from `first` on that are taken, in a row, counted up to `most`. A word of own answers for 64 pages.
    fn own_run(&self, first: usize, most: usize) -> usize {
        let mut n = 0usize;
        while n < most {
            let Some(page) = first.checked_add(n) else { break };
            let w = self.own.word(page / 64);
            // The shift brings zeros in at the top, so the count ends at the end of the word.
            let ones = (!(w >> (page % 64))).trailing_zeros() as usize;
            n += ones;
            if ones < 64 - page % 64 {
                break;
            }
        }
        n.min(most)
    }
    fn count(&mut self) {
        let used = (self.pages as u64).saturating_sub(self.free);
        self.peak = self.peak.max(used);
        if self.record {
            self.peak_held = self.peak_held.max(self.shown_pages + self.lent.len() as u64);
        }
    }
    fn shown_bit(&self, page: usize) -> bool {
        self.shown.bit(page)
    }
    fn set_shown(&mut self, page: usize, on: bool) {
        self.shown.set(page, on);
    }
}

impl GuestMem {
    #[allow(unsafe_code)]
    pub fn alloc(lo: u64, size: u64) -> Option<GuestMem> {
        let bytes = usize::try_from(size).ok().filter(|_| size.is_multiple_of(PAGE) && size != 0)?;
        let pages = bytes / PAGE as usize;
        if u32::try_from(pages).is_err() {
            return None;
        }
        let host = if PLAIN {
            core::ptr::null_mut()
        } else {
            let host = unsafe { blocks::get(bytes) };
            if host.is_null() {
                return None;
            }
            host
        };
        Some(GuestMem {
            pieces: BTreeMap::new(),
            piece_frames: None,
            host,
            lo,
            size,
            owned: true,
            frames: Default::default(),
            book: Some(Box::new(Book::new(pages))),
        })
    }
    fn pieced(&self) -> bool {
        PLAIN && self.owned
    }

    fn library_end(&self) -> usize {
        let size = self.size as usize;
        (size - crate::default_stack_limit(self.size) as usize) & !(PIECE_BYTES - 1)
    }

    fn piece(&self, off: usize) -> std::ops::Range<usize> {
        let end = self.library_end();
        let libraries = end.saturating_sub(LIBRARY_WINDOW)..end;
        if libraries.contains(&off) {
            libraries
        } else {
            let start = off & !(PIECE_BYTES - 1);
            start..start.saturating_add(PIECE_BYTES).min(self.size as usize)
        }
    }

    fn part_len(&self, off: usize, len: usize) -> usize {
        if self.pieced() {
            len.min(self.piece(off).end - off)
        } else {
            len
        }
    }

    fn pointer(&self, off: usize) -> Option<*mut u8> {
        if self.pieced() {
            let start = self.piece(off).start;
            self.pieces.get(&start).map(|p| p.wrapping_add(off - start))
        } else {
            Some(self.host.wrapping_add(off))
        }
    }

    #[allow(unsafe_code)]
    fn materialize(&mut self, off: usize) -> Option<*mut u8> {
        if let Some(p) = self.pointer(off) {
            return Some(p);
        }
        let b = self.book.as_ref()?;
        let piece = self.piece(off);
        let p = unsafe { blocks::get(piece.len()) };
        if p.is_null() {
            return None;
        }
        if !b.record && self.piece_frames.is_none() {
            let addr = self.lo + piece.start as u64;
            let size = piece.len() as u64;
            let mapped = if piece.end == self.library_end() {
                unsafe { armuser_core::ffi::armu_mem_map_direct(b.eng, addr, size, p.cast(), 7) == ARMU_OK }
            } else {
                Self::map_host(b.eng, addr, size, 7, p)
            };
            if !mapped {
                unsafe { blocks::put(p, piece.len()) };
                return None;
            }
        } else if !b.record {
            let first = piece.start / PAGE as usize;
            let count = piece.len() / PAGE as usize;
            let Some(frames) = self.piece_frames.as_ref().and_then(|table| table.frames().get(first..first + count)) else {
                unsafe { blocks::put(p, piece.len()) };
                return None;
            };
            for (i, frame) in frames.iter().enumerate().rev() {
                frame.store(p.wrapping_add(i * PAGE as usize), Ordering::Release);
            }
            unsafe { armuser_core::__private::published_fixed_pieces(b.eng, self.lo + piece.start as u64, piece.len() as u64) };
        }
        self.pieces.insert(piece.start, p);
        Some(p.wrapping_add(off - piece.start))
    }

    #[allow(unsafe_code)]
    fn map_host(eng: *mut RawEngine, addr: u64, size: u64, prot: u32, host: *mut u8) -> bool {
        !eng.is_null() && unsafe { armuser_core::ffi::armu_mem_map(eng, addr, size, prot, host.cast()) == ARMU_OK }
    }

    fn materialize_range(&mut self, mut off: usize, mut len: usize) -> Option<()> {
        while len != 0 {
            self.materialize(off)?;
            let part = self.part_len(off, len);
            off += part;
            len -= part;
        }
        Some(())
    }

    #[allow(unsafe_code)]
    fn read_block(&self, mut off: usize, mut out: &mut [u8]) {
        while !out.is_empty() {
            let (part, rest) = out.split_at_mut(self.part_len(off, out.len()));
            if let Some(p) = self.pointer(off) {
                unsafe { core::ptr::copy_nonoverlapping(p, part.as_mut_ptr(), part.len()) };
            } else {
                part.fill(0);
            }
            off += part.len();
            out = rest;
        }
    }

    #[allow(unsafe_code)]
    fn write_block(&mut self, mut off: usize, mut bytes: &[u8]) -> Option<()> {
        if self.part_len(off, bytes.len()) < bytes.len() {
            self.materialize_range(off, bytes.len())?;
        }
        while !bytes.is_empty() {
            let (part, rest) = bytes.split_at(self.part_len(off, bytes.len()));
            let p = self.materialize(off)?;
            unsafe { core::ptr::copy_nonoverlapping(part.as_ptr(), p, part.len()) };
            off += part.len();
            bytes = rest;
        }
        Some(())
    }
    // host must point to size bytes that stay valid and are not otherwise borrowed for as long as the value is used.
    #[allow(unsafe_code)]
    #[cfg_attr(not(kani), allow(dead_code))] // the proof harnesses below make their regions with it
    pub unsafe fn new(host: *mut u8, lo: u64, size: u64) -> GuestMem {
        GuestMem { pieces: BTreeMap::new(), piece_frames: None, host, lo, size, owned: false, frames: Default::default(), book: None }
    }
    pub fn lo(&self) -> u64 {
        self.lo
    }
    pub fn size(&self) -> u64 {
        self.size
    }
    // The offset of [addr, addr + n) in the region, if it lies wholly inside. No sum wraps.
    fn offset(&self, addr: u64, n: u64) -> Option<usize> {
        let off = addr.checked_sub(self.lo)?;
        let end = off.checked_add(n)?;
        if end > self.size {
            return None;
        }
        usize::try_from(off).ok()
    }
    // Whether a mapping of the direct region has taken every page of the n bytes at offset off, which lie inside the region. A region alone
    // (GuestMem::new) is memory everywhere.
    fn taken(&self, off: usize, n: u64) -> Option<()> {
        let Some(b) = self.book.as_ref().filter(|_| n != 0) else { return Some(()) };
        let first = off / PAGE as usize;
        let last = usize::try_from((off as u64).checked_add(n - 1)? / PAGE).ok()?;
        (b.own_run(first, last - first + 1) == last - first + 1).then_some(())
    }
    // The offset of the n bytes at addr, n > 0, in the direct region when they are memory of the guest there: None for a page nobody has taken, and
    // for a range that does not lie in the region (Some(None): the lazy areas may hold it).
    fn direct(&self, addr: u64, n: u64) -> Option<Option<usize>> {
        match self.offset(addr, n) {
            Some(off) => self.taken(off, n).map(|()| Some(off)),
            None => Some(None),
        }
    }
    // The bytes of guest memory from addr on, counted up to most: 0 if addr is outside it. In the direct region they end at the first page that no
    // mapping has taken: a call that moves what fits stops there. In a lazy area they end with the area and at most BOUNCE away: a call moves
    // no more than that at a time. A lazy range whose pages have no memory goes through a copy on the heap, which a plain module never gives
    // back, so the copy is bounded here and not by what the guest asks for.
    pub fn room(&self, addr: u64, most: u64) -> u64 {
        self.extent(addr, most, BOUNCE, PROT_READ)
    }
    // The same without the cut at BOUNCE: how much memory a call may move in all, by asking room again after each piece it moves. A call that holds
    // the bytes of a piece in a copy (a memory file, a pipe, a socket) asks room; a call that goes on to the next piece asks reach for the count it
    // answers with, so that the count does not depend on where the buffer lies.
    pub fn reach(&self, addr: u64, most: u64) -> u64 {
        self.extent(addr, most, u64::MAX, PROT_READ)
    }
    // The same for a buffer that the call writes: the bytes end at the first page that may not be written.
    pub(crate) fn reach_to_write(&self, addr: u64, most: u64) -> u64 {
        self.extent(addr, most, u64::MAX, PROT_WRITE)
    }
    fn extent(&self, addr: u64, most: u64, bounce: u64, need: u8) -> u64 {
        match addr.checked_sub(self.lo) {
            Some(off) if off < self.size => {
                let Some(b) = self.book.as_ref() else { return (self.size - off).min(most) };
                let most = self.bound(addr, addr.saturating_add(most), need) - addr;
                let within = off % PAGE;
                let pages = most.saturating_add(within).div_ceil(PAGE);
                let run = b.own_run((off / PAGE) as usize, usize::try_from(pages).unwrap_or(usize::MAX)) as u64;
                let bounce = if self.frames.is_some() || self.pieced() { bounce } else { u64::MAX };
                (run * PAGE).saturating_sub(within).min(self.size - off).min(most).min(bounce)
            }
            _ => self
                .book
                .as_ref()
                .and_then(|b| b.area_end(addr))
                .map_or(0, |end| (self.bound(addr, self.share_bound(addr, end), need) - addr).min(self.size).min(bounce).min(most)),
        }
    }
    // Whether [addr, addr + n) lies wholly inside guest memory. Unlike read, write and fill, an empty range must still start inside it.
    pub fn contains(&self, addr: u64, n: u64) -> bool {
        self.offset(addr, n).is_some_and(|off| self.taken(off, n.max(1)).is_some()) || self.far(addr, n.max(1))
    }
    // Whether the n bytes at addr, n > 0, lie in the lazy areas.
    fn far(&self, addr: u64, n: u64) -> bool {
        match (&self.book, addr.checked_add(n)) {
            (Some(b), Some(end)) => b.covers(addr, end),
            _ => false,
        }
    }

    // Copy guest bytes instead of borrowing them across concurrent guest writes.

    // Copies out.len() bytes at addr into out, for the guest. An empty read succeeds at any address.
    pub fn read(&self, addr: u64, out: &mut [u8]) -> Option<()> {
        if !self.permits(addr, out.len() as u64, PROT_READ) {
            return None;
        }
        self.read_raw(addr, out)
    }
    // The same for the layer itself, which the protection does not keep out.
    #[allow(unsafe_code)]
    pub(crate) fn read_raw(&self, addr: u64, out: &mut [u8]) -> Option<()> {
        if out.is_empty() {
            return Some(());
        }
        // The backing selects either the direct copy or a checked access.
        // Empty reads need no backing.
        if crate::arm_only!(self.use_frames(addr, out.len() as u64, 1)?, self.frames.is_some()) {
            return self.fr_read(addr, out);
        }
        let Some(off) = self.direct(addr, u64::try_from(out.len()).ok()?)? else { return self.far_read(addr, out) };
        // The range is inside the region (direct), and out is host memory that cannot overlap the guest's.
        self.read_block(off, out);
        Some(())
    }
    // Copies data to addr. An empty write succeeds at any address, as armu_mem_write does. It does not drop decoded code (Proc::put does).
    #[allow(unsafe_code)]
    pub fn write(&mut self, addr: u64, data: &[u8]) -> Option<()> {
        if data.is_empty() {
            return Some(());
        }
        if self.frames.is_some() {
            return self.fr_write(addr, data, false);
        }
        let Some(off) = self.direct(addr, u64::try_from(data.len()).ok()?)? else { return self.far_write(addr, data, false) };
        self.expose(off, data.len() as u64)?;
        self.write_block(off, data)
    }
    // Sets the n bytes at addr to byte. An empty range succeeds at any address. Zeros for a page of a lazy area that has no memory change nothing.
    #[allow(unsafe_code)]
    pub fn fill(&mut self, addr: u64, n: u64, byte: u8) -> Option<()> {
        if n == 0 {
            return Some(());
        }
        if self.frames.is_some() {
            return self.fr_fill(addr, n, byte);
        }
        let Some(off) = self.direct(addr, n)? else {
            if !self.far(addr, n) {
                return None;
            }
            let chunk = [byte; PAGE as usize];
            let mut at = addr;
            while at - addr < n {
                let k = (PAGE - at % PAGE).min(n - (at - addr));
                self.far_write(at, chunk.get(..k as usize)?, true)?;
                at += k;
            }
            return Some(());
        };
        // A page that has no memory yet reads as zeros, so zeros for it change nothing (see expose).
        if byte != 0 {
            self.expose(off, n)?;
            self.materialize_range(off, n as usize)?;
        }
        let mut off = off;
        let mut left = usize::try_from(n).ok()?;
        while left != 0 {
            let k = self.part_len(off, left);
            if let Some(at) = self.pointer(off) {
                unsafe { core::ptr::write_bytes(at, byte, k) };
            }
            off += k;
            left -= k;
        }
        Some(())
    }
    // Copies n bytes from src at src_addr to this memory at addr. src is another region, so the ranges cannot overlap. Both ranges must lie inside
    // the regions, also when n is 0.
    #[allow(unsafe_code)]
    #[cfg(kani)]
    pub fn copy_from(&mut self, addr: u64, src: &GuestMem, src_addr: u64, n: u64) -> Option<()> {
        let (to, from) = (self.offset(addr, n)?, src.offset(src_addr, n)?);
        self.taken(to, n)?;
        src.taken(from, n)?;
        self.expose(to, n)?;
        let n = usize::try_from(n).ok()?;
        unsafe { core::ptr::copy_nonoverlapping(src.host.add(from), self.host.add(to), n) };
        Some(())
    }
    // The n bytes at addr as an owned buffer. The range is checked before the buffer is allocated, so a huge n is None and not an allocation.
    pub fn read_vec(&self, addr: u64, n: u64) -> Option<Vec<u8>> {
        // A lazy area can be larger than any buffer: a copy of more of it than the block holds is refused.
        if n != 0 && self.offset(addr, n).is_none() && (n > self.size || !self.far(addr, n)) {
            return None;
        }
        let mut v = vec![0u8; usize::try_from(n).ok()?];
        self.read(addr, &mut v)?;
        Some(v)
    }
    // N bytes at addr, a fixed-size structure to decode after one copy.
    pub fn read_array<const N: usize>(&self, addr: u64) -> Option<[u8; N]> {
        let mut a = [0u8; N];
        self.read(addr, &mut a)?;
        Some(a)
    }
    pub fn read_u8(&self, addr: u64) -> Option<u8> {
        Some(self.read_array::<1>(addr)?[0])
    }
    pub fn read_u32(&self, addr: u64) -> Option<u32> {
        Some(u32::from_le_bytes(self.read_array(addr)?))
    }
    // Read an aligned word of the direct region with a host atomic load (acquire).
    // A worker can write this word concurrently. Require a taken, aligned direct address.
    #[allow(unsafe_code)]
    pub fn load_u32(&self, addr: u64) -> Option<u32> {
        if !self.permits(addr, 4, PROT_READ) {
            return None;
        }
        // The frame source cannot supply a stable atomic word.
        let framed = crate::arm_only!(self.use_frames(addr, 4, 1)?, self.frames.is_some());
        if framed || !addr.is_multiple_of(4) {
            return None;
        }
        let off = self.direct(addr, 4)??;
        let Some(at) = self.pointer(off) else { return Some(0) };
        if !(at as usize).is_multiple_of(4) {
            return None;
        }
        // SAFETY: the 4 bytes at off lie in the direct region, which the run's mapping keeps (direct), and are aligned in the host. A cpu on a
        // worker may store to them meanwhile: with an atomic or release store of the word, this load and that store are atomic accesses of one
        // size, which Rust defines; with a plain store, a wider one (str x, stp, a vector store) or an atomic one of another size, the two race,
        // which Rust leaves undefined. Like a racing plain access of the core (armuser_core vmem.rs), this relies on the hosts that run workers
        // (native builds), where the load gives each byte a value the byte held.
        Some(u32::from_le(unsafe { core::sync::atomic::AtomicU32::from_ptr(at as *mut u32) }.load(core::sync::atomic::Ordering::Acquire)))
    }
    pub fn read_u64(&self, addr: u64) -> Option<u64> {
        Some(u64::from_le_bytes(self.read_array(addr)?))
    }
    // The NUL-terminated string at addr, without the NUL, in an owned buffer. A string of max bytes or more is TooLong, and a byte outside guest memory
    // before the NUL is Fault.
    pub fn read_cstr(&self, addr: u64, max: u64) -> Result<Vec<u8>, CStrError> {
        with_cstr_scratch(max, |scratch| self.read_cstr_into(addr, max, scratch))
    }

    fn read_cstr_into(&self, addr: u64, max: u64, scratch: &mut [u8]) -> Result<Vec<u8>, CStrError> {
        let mut out = Vec::new();
        let mut i = 0u64;
        while i < max {
            let at = addr.checked_add(i).ok_or(CStrError::Fault)?;
            // Check one page at a time. Try one byte when room returns zero so that read reports the fault.
            let n = self.room(at, (max - i).min(PAGE - at % PAGE)).max(1) as usize;
            let piece = scratch.get_mut(..n).ok_or(CStrError::Fault)?;
            self.read(at, piece).ok_or(CStrError::Fault)?;
            if let Some(end) = piece.iter().position(|&b| b == 0) {
                out.extend_from_slice(piece.get(..end).unwrap_or_default());
                return Ok(out);
            }
            out.extend_from_slice(piece);
            i += n as u64;
        }
        Err(CStrError::TooLong)
    }

    #[allow(unsafe_code)]
    fn with_block_buffer<R>(len: usize, use_buffer: impl FnOnce(&mut [u8]) -> R) -> R {
        let mut bytes = vec![0; len];
        let result = use_buffer(&mut bytes);
        // The embedder can observe freed bytes via linear memory. Volatile stores
        // preserve the scrub even when the allocator is inlined.
        for byte in &mut bytes {
            unsafe { core::ptr::write_volatile(byte, 0) };
        }
        result
    }

    // A host span cannot escape f. Noncontiguous pages are copied.
    pub fn with_span<R>(&self, addr: u64, n: u64, f: impl for<'a> FnOnce(GuestSpan<'a>) -> R) -> Option<R> {
        // Check the complete span before exposing a pointer to the host.
        if !self.permits(addr, n, PROT_READ) {
            return None;
        }
        let framed = crate::arm_only!(self.use_frames(addr, n, 1)?, self.frames.is_some());
        if framed {
            let (ptr, copy) = self.fr_span(addr, n)?;
            let mut copy = copy;
            let ptr = copy.as_mut().map_or(ptr, |c| c.as_mut_ptr());
            return Some(f(GuestSpan { ptr, len: usize::try_from(n).ok()?, _mem: core::marker::PhantomData }));
        }
        let Some(off) = self.offset(addr, n) else {
            if !self.far(addr, n.max(1)) {
                return None;
            }
            if let Some(ptr) = if n == 0 { Some(core::ptr::NonNull::<u8>::dangling().as_ptr()) } else { self.far_run(addr, n) } {
                return Some(f(GuestSpan { ptr, len: usize::try_from(n).ok()?, _mem: core::marker::PhantomData }));
            }
            let mut copy = self.read_vec(addr, n)?;
            return Some(f(GuestSpan { ptr: copy.as_mut_ptr(), len: copy.len(), _mem: core::marker::PhantomData }));
        };
        self.taken(off, n)?;
        let len = usize::try_from(n).ok()?;
        if let Some(ptr) = self.pointer(off).filter(|_| self.part_len(off, len) == len) {
            return Some(f(GuestSpan { ptr, len, _mem: core::marker::PhantomData }));
        }
        Some(Self::with_block_buffer(len, |bytes| {
            self.read_block(off, bytes);
            f(GuestSpan { ptr: bytes.as_mut_ptr(), len, _mem: core::marker::PhantomData })
        }))
    }
    // Commit only the prefix that f filled. Other bytes may have changed concurrently.
    // Reserve backing before passing a writable direct span to the host.
    pub fn with_span_mut<R>(&mut self, addr: u64, n: u64, f: impl for<'a> FnOnce(GuestSpanMut<'a>) -> (R, u64)) -> Option<R> {
        // A writable span needs write permission even when the host fills only a prefix.
        if !self.permits(addr, n, PROT_WRITE) {
            return None;
        }
        let framed = crate::arm_only!(self.use_frames(addr, n, 2)?, self.frames.is_some());
        if framed {
            let len = usize::try_from(n).ok()?;
            // Inside one page the host writes the frame itself, which the page gets now. A longer range is filled in a copy that is written
            // back without the pages that are still zeros and have no frame, as for a lazy range below.
            if n != 0 && n <= PAGE - addr % PAGE && !self.is_shared(addr) {
                self.fr_check(addr, n)?;
                let frame = self.fr_need(addr / PAGE)?;
                return Some(f(GuestSpanMut { ptr: frame.wrapping_add((addr % PAGE) as usize), len, _mem: core::marker::PhantomData }).0);
            }
            let (ptr, copy) = self.fr_span(addr, n)?;
            let Some(mut copy) = copy else { return Some(f(GuestSpanMut { ptr, len, _mem: core::marker::PhantomData }).0) };
            let (r, filled) = f(GuestSpanMut { ptr: copy.as_mut_ptr(), len: copy.len(), _mem: core::marker::PhantomData });
            self.fr_write(addr, copy.get(..usize::try_from(filled).unwrap_or(usize::MAX).min(len))?, true)?;
            return Some(r);
        }
        let Some(off) = self.offset(addr, n) else {
            if !self.far(addr, n.max(1)) {
                return None;
            }
            if let Some(ptr) = if n == 0 { Some(core::ptr::NonNull::<u8>::dangling().as_ptr()) } else { self.far_run(addr, n) } {
                return Some(f(GuestSpanMut { ptr, len: usize::try_from(n).ok()?, _mem: core::marker::PhantomData }).0);
            }
            let mut copy = self.read_vec(addr, n)?;
            let (r, filled) = f(GuestSpanMut { ptr: copy.as_mut_ptr(), len: copy.len(), _mem: core::marker::PhantomData });
            filled_pieces(addr, &copy, filled, |at, piece| self.far_write(at, piece, true))?;
            return Some(r);
        };
        self.taken(off, n)?;
        self.expose(off, n)?;
        let len = usize::try_from(n).ok()?;
        if self.part_len(off, len) == len {
            let ptr = if len == 0 { core::ptr::NonNull::<u8>::dangling().as_ptr() } else { self.materialize(off)? };
            return Some(f(GuestSpanMut { ptr, len, _mem: core::marker::PhantomData }).0);
        }
        self.materialize_range(off, len)?;
        Self::with_block_buffer(len, |bytes| {
            let (r, filled) = f(GuestSpanMut { ptr: bytes.as_mut_ptr(), len, _mem: core::marker::PhantomData });
            self.write_block(off, bytes.get(..filled.min(n) as usize)?)?;
            Some(r)
        })
    }
}

// The pages of the block and the lazy areas.
impl GuestMem {
    // The engine whose page map shows the pages of the lazy areas: the one that has this memory as its direct region.
    pub(crate) fn attach(&mut self, eng: *mut RawEngine) {
        if let Some(b) = self.book.as_mut() {
            b.eng = eng;
        }
        self.share_alias();
    }
    // The first address a lazy area can have: far above the direct region, so that no access runs from one into the other.
    pub fn lazy_lo(&self) -> u64 {
        crate::arm_only!(self.arm_lazy_lo(), (self.lo.saturating_add(self.size).saturating_add((1 << 30) - 1) & !((1 << 30) - 1)).max(1 << 40))
    }
    // The bytes of the block that no page holds, the bytes that are held, and the most that were held at a time.
    pub fn free_bytes(&self) -> u64 {
        self.book.as_ref().map_or(0, |b| b.free.saturating_mul(PAGE))
    }
    pub fn held_bytes(&self) -> u64 {
        match self.book.as_ref().filter(|b| b.record) {
            Some(b) => (b.shown_pages + b.lent.len() as u64).saturating_mul(PAGE),
            None => self.size.saturating_sub(self.free_bytes()),
        }
    }
    pub fn peak_bytes(&self) -> u64 {
        self.book.as_ref().map_or(0, |b| if b.record { b.peak_held } else { b.peak }.saturating_mul(PAGE))
    }
    // The lazy areas [first, second), sorted by address.
    pub fn lazy_areas(&self) -> Vec<(u64, u64)> {
        self.book.as_ref().map_or_else(Vec::new, |b| b.areas.clone())
    }
    // The bytes of the lazy areas, with and without memory.
    pub fn lazy_bytes(&self) -> u64 {
        self.book.as_ref().map_or(0, |b| b.areas.iter().fold(0u64, |sum, a| sum.saturating_add(a.1 - a.0)))
    }
    // Whether a page of a lazy area needed memory and none was free, since the last call. The process that asked is to be ended.
    pub fn take_short(&mut self) -> bool {
        self.book.as_mut().is_some_and(|b| std::mem::take(&mut b.short))
    }
    // The same, without taking the mark.
    pub fn is_short(&self) -> bool {
        self.book.as_ref().is_some_and(|b| b.short)
    }
    // The page at addr, a multiple of 4096, for a core file (dump.rs): Ok(true) with its bytes in out, Ok(false) for a page that reads as zeros
    // (it has no memory, or is no memory of the guest), Err with an ARMU_ERR_* code when the page source does not give a page it holds. A page
    // in the source is read into out and gets no frame: the core of a run that keeps little resident stays so.
    #[allow(unsafe_code)]
    pub fn dump_page(&self, addr: u64, out: &mut [u8]) -> Result<bool, i32> {
        if out.len() != PAGE as usize || !addr.is_multiple_of(PAGE) {
            return Err(armuser_core::ffi::ARMU_ERR_ARG);
        }
        let Some(fr) = self.frames.as_ref() else { return Ok(self.read_raw(addr, out).is_some()) };
        if let Some(shared) = self.share_read(addr, out) {
            return Ok(shared.is_some());
        }
        if self.fr_check(addr, PAGE).is_none() {
            return Ok(false);
        }
        let Some((page, own)) = self.fr_slot(addr / PAGE) else { return Ok(false) };
        let have = fr.at(page, own);
        if !have.is_null() {
            // A frame is a page, and out has the length of one.
            unsafe { core::ptr::copy_nonoverlapping(have, out.as_mut_ptr(), PAGE as usize) };
            return Ok(true);
        }
        if !fr.stored(page) {
            return Ok(false);
        }
        match fr.h.state().source.peek(fr.key(page), page as u32, out.as_mut_ptr()) {
            ARMU_OK => Ok(true),
            crate::fetch::ARMU_HOST_FETCH_FIRST => Err(armuser_core::ffi::ARMU_ERR_UNIMPL),
            _ => Err(armuser_core::ffi::ARMU_ERR_HOST),
        }
    }
    // Which of the pages from addr on have memory, a byte of 1 or 0 for each page of out: in the direct region a page that a mapping has taken
    // (a reservation that mprotect has not opened holds none, and neither does a page that a lazy area borrowed), or with recording one that was
    // touched; in a lazy area a page that was touched. This is what held_pages counts, so mincore and the memory report agree. The cost follows
    // the length of out and the pages that have memory, not the size of a lazy area: its touched pages are found in order.
    pub fn resident_into(&self, addr: u64, out: &mut [u8]) {
        out.fill(0);
        let Some(b) = self.book.as_ref() else { return };
        let first = addr / PAGE;
        if addr >= self.lazy_lo() {
            let shared = self.shared_residents(addr, addr.saturating_add((out.len() as u64).saturating_mul(PAGE)));
            let lent = b.lent.range(first..first.saturating_add(out.len() as u64)).map(|(&v, _)| v);
            for v in lent.chain(shared) {
                if let Some(x) = usize::try_from(v - first).ok().and_then(|i| out.get_mut(i)) {
                    *x = 1;
                }
            }
            return;
        }
        let bits = if b.record { &b.shown } else { &b.own };
        for (i, x) in out.iter_mut().enumerate() {
            let Some(off) = (i as u64).checked_mul(PAGE).and_then(|d| addr.checked_add(d)).and_then(|a| self.offset(a, 1)) else { continue };
            let page = off / PAGE as usize;
            *x = bits.bit(page) as u8;
        }
    }

    // The pages [first, last) of the block that [addr, addr + n) names, for whole pages inside the region.
    fn span_pages(&self, addr: u64, n: u64) -> Option<(usize, usize)> {
        let off = self.offset(addr, n)?;
        if !(off as u64).is_multiple_of(PAGE) || !n.is_multiple_of(PAGE) {
            return None;
        }
        Some((off / PAGE as usize, off / PAGE as usize + usize::try_from(n / PAGE).ok()?))
    }
    // Makes a page of the block zero. It is read first and written only if it holds something: a page that was never written stays a page the host
    // does not hold.
    #[allow(unsafe_code)]
    fn wipe(&mut self, page: usize) {
        if page as u64 >= self.size / PAGE {
            return;
        }
        // A page without a frame that is not in the source reads as zeros.
        if self.frames.is_some() {
            return self.fr_wipe(page);
        }
        if let Some(at) = self.pointer(page * PAGE as usize) {
            Self::wipe_host(at);
        }
    }

    // Every caller holds the aligned page in its process until the wipe ends.
    #[allow(unsafe_code)]
    fn wipe_host(at: *mut u8) {
        unsafe {
            if !zero_page(at) {
                at.write_bytes(0, PAGE as usize);
            }
        }
    }
    // The source is a full page of this or another block. The destination is a
    // different page.
    #[allow(unsafe_code)]
    fn copy_page(&mut self, to: usize, src: *const u8, zeros: bool) -> Option<()> {
        if zeros && unsafe { zero_page(src) } {
            return Some(());
        }
        let d = self.materialize(to * PAGE as usize)?;
        unsafe { core::ptr::copy_nonoverlapping(src, d, PAGE as usize) };
        Some(())
    }

    fn show(&mut self, eng: *mut RawEngine, v: u64, page: usize, pages: usize) -> bool {
        if eng.is_null() || (page as u64).saturating_add(pages as u64) > self.size / PAGE {
            return false;
        }
        let mut off = page * PAGE as usize;
        let mut addr = v.saturating_mul(PAGE);
        let mut left = pages * PAGE as usize;
        while left != 0 {
            let (prot, until) = self.shown_run(addr);
            let k = self.part_len(off, left).min(usize::try_from(until - addr).unwrap_or(usize::MAX));
            let Some(host) = self.materialize(off) else { return false };
            if !Self::map_host(eng, addr, k as u64, prot, host) {
                return false;
            }
            addr += k as u64;
            off += k;
            left -= k;
        }
        true
    }
    #[allow(unsafe_code)]
    // Whether the range is off the page map. The core builds a new layout for an unmap and can refuse it for want of memory: a frame must be
    // freed only after a true, or the page map would name a frame that another page or process then owns.
    fn hide(eng: *mut RawEngine, addr: u64, n: u64) -> bool {
        if !eng.is_null() && n != 0 && refused::take(&refused::UNMAPS) {
            return false;
        }
        if !eng.is_null() && n != 0 {
            return unsafe { armuser_core::ffi::armu_mem_unmap(eng, addr, n) } == ARMU_OK;
        }
        true
    }
    // Stops the run by name: a frame stays allocated because the page map of the core still names it.
    fn fail_unmap(&self) {
        if let Some(fr) = self.frames.as_ref() {
            fr.h.state().source.fail("page source: the page map of the core has no memory for a page");
        }
    }

    // Whether a page of [addr, addr + n) belongs to a mapping of the direct region: it is taken, and not lent to a lazy area. The other pages of the
    // range are free, or lent, and hold what another owner put there, so nothing may read or write them as the range's own. A range that is not
    // whole pages of the region counts as taken.
    pub fn any_taken(&self, addr: u64, n: u64) -> bool {
        let (Some((first, last)), Some(b)) = (self.span_pages(addr, n), self.book.as_ref()) else { return true };
        (first..last).any(|p| b.own_bit(p))
    }
    // Makes the pages of [addr, addr + n) that a mapping of the direct region has taken zero. A page nobody has taken is left alone: a lazy area
    // may hold it. A range that is not whole pages of the region is set to zero as fill does.
    pub fn wipe_taken(&mut self, addr: u64, n: u64) -> Option<()> {
        let (Some((first, last)), Some(_)) = (self.span_pages(addr, n), self.book.as_ref()) else { return self.fill(addr, n, 0) };
        for page in first..last {
            if self.book.as_ref().is_some_and(|b| b.own_bit(page)) {
                self.wipe(page);
            }
        }
        Some(())
    }
    // As copy_pages, for the pages of the source that a mapping of the direct region has taken: the others are not the source's own, and read as
    // zeros in a kernel, which a target that reads as zeros already keeps.
    pub fn copy_taken(&mut self, to: u64, from: u64, n: u64) -> Option<()> {
        let mut at = 0;
        while at < n {
            let src = from.checked_add(at)?;
            if self.any_taken(src, PAGE) {
                self.copy_pages(to.checked_add(at)?, src, PAGE, true)?;
            }
            at += PAGE;
        }
        Some(())
    }

    // Takes the pages of [addr, addr + n) of the direct region for use at their own addresses, zeroed. They must be whole pages that nothing has
    // taken. A page among them that was lent keeps its contents in another page. False, and no page is taken, if the block has fewer than n bytes
    // free, or the page map of the core has no memory to show a lent page at the page it moves to (the pages that moved before it stay moved).
    pub fn take(&mut self, addr: u64, n: u64) -> bool {
        let Some((first, last)) = self.span_pages(addr, n) else { return false };
        let Some(b) = self.book.as_mut() else { return false };
        let movers: Vec<(u32, u64)> = b.owner.range(first as u32..last as u32).map(|(&p, &v)| (p, v)).collect();
        let set = (first..last).filter(|&p| b.bit(p)).count();
        if set != movers.len() || b.free < (last - first) as u64 {
            return false;
        }
        for (page, v) in movers {
            let Some(b) = self.book.as_mut() else { return false };
            let Some(to) = b.find(None, (first, last)) else { return false };
            let eng = b.eng;
            if self.frames.is_some() {
                // The frame stays where it is, on the page map at the same address: only its place in the books moves.
                if !self.fr_rename(page as usize, to, v) {
                    return false;
                }
            } else {
                let Some(source) = self.pointer(page as usize * PAGE as usize) else { return false };
                if self.copy_page(to, source, false).is_none() {
                    return false;
                }
                if !self.show(eng, v, to, 1) {
                    return false;
                }
            }
            let Some(b) = self.book.as_mut() else { return false };
            b.set(to, true);
            b.set(page as usize, false);
            b.owner.remove(&page);
            b.owner.insert(to as u32, v);
            b.lent.insert(v, to as u32);
        }
        for page in first..last {
            self.wipe(page);
        }
        let Some(b) = self.book.as_mut() else { return false };
        for page in first..last {
            b.set(page, true);
            b.set_own(page, true);
        }
        b.free -= (last - first) as u64;
        b.count();
        true
    }
    // Takes the pages of [addr, addr + n) that no mapping of the direct region has taken yet (a reservation hands out none), all of them or none:
    // false, and no page is taken, if the block has fewer bytes free than they are or take refused a run of them. A page that was lent to a lazy
    // area counts as not taken, as in take.
    pub fn take_open(&mut self, addr: u64, n: u64) -> bool {
        let Some((first, last)) = self.span_pages(addr, n) else { return false };
        let Some(b) = self.book.as_ref() else { return false };
        let mut runs: Vec<(usize, usize)> = Vec::new();
        for page in (first..last).filter(|&p| !b.own_bit(p)) {
            match runs.last_mut() {
                Some(run) if run.1 == page => run.1 += 1,
                _ => runs.push((page, page + 1)),
            }
        }
        if runs.iter().map(|r| (r.1 - r.0) as u64).sum::<u64>() > b.free {
            return false;
        }
        for (i, &(a, z)) in runs.iter().enumerate() {
            if !self.take(self.lo + a as u64 * PAGE, (z - a) as u64 * PAGE) {
                // The runs before this one go back, so that the caller, who fails its call, leaves the reservation as it found it.
                for &(a, z) in runs.get(..i).unwrap_or_default() {
                    self.give(self.lo + a as u64 * PAGE, (z - a) as u64 * PAGE);
                }
                return false;
            }
        }
        true
    }
    pub fn fresh(&self) -> bool {
        self.book.as_ref().is_some_and(|b| b.fresh)
    }
    pub fn started(&mut self) {
        if let Some(b) = self.book.as_mut() {
            b.fresh = false;
        }
    }
    // Marks the free pages of [addr, addr + n) as taken with the contents they have: what the loader wrote, or the zeros of a fresh block. False
    // if the range is not whole pages of the region.
    pub fn hold(&mut self, addr: u64, n: u64) -> bool {
        let Some((first, last)) = self.span_pages(addr, n) else { return false };
        let Some(b) = self.book.as_mut() else { return false };
        for i in first / 64..last.div_ceil(64) {
            let mask = word_mask(i, first, last) & !b.used.word(i);
            if mask != 0 {
                *b.used.word_mut(i) |= mask;
                *b.ever.word_mut(i) |= mask;
                *b.own.word_mut(i) |= mask;
                b.free -= u64::from(mask.count_ones());
            }
        }
        b.count();
        true
    }
    // Gives the taken pages of [addr, addr + n) back. Their contents stay until the pages are taken or lent again.
    pub fn give(&mut self, addr: u64, n: u64) {
        let Some((first, last)) = self.span_pages(addr, n) else { return };
        // A page that no mapping holds has no frame: the guest must not reach it, and its bytes are gone.
        if self.frames.is_some() {
            for page in first..last {
                if self.book.as_ref().is_some_and(|b| b.own_bit(page)) {
                    self.fr_wipe(page);
                }
            }
        }
        let Some(b) = self.book.as_mut() else { return };
        let mut hidden = false;
        for page in first..last {
            if b.own_bit(page) {
                b.set(page, false);
                b.set_own(page, false);
                b.free += 1;
                if b.shown_bit(page) {
                    b.set_shown(page, false);
                    b.shown_pages -= 1;
                    hidden = true;
                }
            }
        }
        if hidden {
            Self::hide(b.eng, addr, n);
        }
    }
    pub fn reset(&mut self, next: u64, n: u64) -> bool {
        // The pages of shared objects leave the page map before their records go.
        if !self.unshare(0, u64::MAX) {
            return false;
        }
        let pages = (self.size / PAGE) as usize;
        // With frames nothing is left to the caller: a page that keeps its frame could be reached before it is taken. The frames of the lazy
        // areas leave the page map before they are freed.
        let framed = self.frames.is_some();
        let (skip_lo, skip_hi) = self.span_pages(next, n).filter(|_| !framed).unwrap_or((0, 0));
        if let Some(b) = self.book.as_ref().filter(|_| framed) {
            // A refused unmap leaves frames on the page map: nothing is freed and the run stops.
            if !b.areas.iter().fold(true, |ok, &(lo, hi)| Self::hide(b.eng, lo, hi - lo) && ok) {
                self.fail_unmap();
                return true;
            }
        }
        let pieced = self.pieced();
        let Some(b) = self.book.as_mut() else { return true };
        let ever = std::mem::take(&mut b.ever);
        if pieced {
            b.fresh = true;
            for (&off, &host) in &self.pieces {
                for delta in (0..self.piece(off).len()).step_by(PAGE as usize) {
                    let page = (off + delta) / PAGE as usize;
                    if ever.bit(page) || (skip_lo..skip_hi).contains(&page) {
                        Self::wipe_host(host.wrapping_add(delta));
                    }
                }
            }
        } else {
            for page in ever.pages() {
                if (skip_lo..skip_hi).contains(&page) {
                    if let Some(b) = self.book.as_mut() {
                        b.ever.set(page, true);
                    }
                } else {
                    self.wipe(page);
                }
            }
        }
        let Some(b) = self.book.as_mut() else { return true };
        for &(lo, hi) in &b.areas {
            Self::hide(b.eng, lo, hi - lo);
        }
        b.areas.clear();
        b.guards.clear();
        b.lent.clear();
        b.owner.clear();
        if b.record {
            Self::hide(b.eng, self.lo, self.size);
            b.shown = Bits::default();
            b.shown_pages = 0;
            b.touched.clear();
        }
        b.used = Bits::default();
        b.own = Bits::default();
        (b.free, b.first, b.short) = (pages as u64, 0, false);
        true
    }

    // Gives the page number v of a lazy area a zeroed page of the block. None, and short is set, if none is free.
    fn lend(&mut self, v: u64) -> Option<u32> {
        let b = self.book.as_mut()?;
        let below = v.checked_sub(1).and_then(|w| b.lent.get(&w)).map(|&p| p as usize + 1);
        let near = below.or_else(|| b.lent.get(&(v + 1)).and_then(|&p| (p as usize).checked_sub(1)));
        let Some(page) = b.find(near, (0, 0)) else {
            b.short = true;
            return None;
        };
        let eng = b.eng;
        // With frames the page has its place in the books now and its frame when it is written or touched (fr_frame_in): until then it
        // reads as zeros.
        if self.frames.is_none() {
            self.wipe(page);
            if !self.show(eng, v, page, 1) {
                self.book.as_mut()?.short = true;
                return None;
            }
        }
        let b = self.book.as_mut()?;
        b.set(page, true);
        b.free = b.free.saturating_sub(1);
        b.count();
        b.lent.insert(v, page as u32);
        b.owner.insert(page as u32, v);
        if b.record {
            b.touched.push((v * PAGE, 1));
            b.count();
        }
        Some(page as u32)
    }
    // Whether every page of [addr, addr + n) has memory, and one of them memory that a touch gives (a page of a lazy area, a piece of the
    // region): a cpu that faulted on the range before that touch can run its instruction again. Never for a run with frames, which
    // no worker runs.
    pub(crate) fn touched(&self, addr: u64, n: u64) -> bool {
        let (Some(b), Some(last)) = (self.book.as_ref(), addr.checked_add(n.max(1) - 1)) else { return false };
        if self.frames.is_some() {
            return false;
        }
        let mut given = false;
        for v in addr / PAGE..=last / PAGE {
            match self.offset(v * PAGE, 1) {
                Some(_) if !self.pieced() => {}
                Some(off) if self.pointer(off).is_some() => given = true,
                None if b.lent.contains_key(&v) => given = true,
                _ => return false,
            }
        }
        given
    }
    fn guarded_touch(&self, addr: u64) -> Option<Touch> {
        if addr < self.lazy_lo() || self.permits(addr, 1, PROT_READ) {
            return None;
        }
        let beyond = self.beyond_page(addr, 1).filter(|_| self.shown_prot(addr) != 0);
        Some(beyond.map_or(Touch::Outside, Touch::Beyond))
    }
    // The first access to pages of [addr, addr + n) that lie in a lazy area and have no memory gives them memory.
    pub fn touch(&mut self, addr: u64, n: u64) -> Touch {
        if self.frames.is_some() {
            return self.fr_touch(addr, n);
        }
        let Some(last) = addr.checked_add(n.max(1) - 1) else { return Touch::Outside };
        let mut did = Touch::Outside;
        for v in addr / PAGE..=last / PAGE {
            match self.guarded_touch(v * PAGE) {
                Some(Touch::Outside) => continue,
                Some(beyond) => return beyond,
                None => {}
            }
            match self.share_touch(v * PAGE) {
                Some(Touch::Mapped) => {
                    did = Touch::Mapped;
                    continue;
                }
                Some(other) => return other,
                None => {}
            }
            let Some(b) = self.book.as_ref() else { return Touch::Outside };
            if self.pieced() && !b.record {
                if let Some(off) = self.offset(v * PAGE, 1) {
                    if self.pointer(off).is_none() {
                        if self.materialize(off).is_none() {
                            return Touch::Short;
                        }
                        did = Touch::Mapped;
                    }
                    continue;
                }
            }
            // A page of the direct region that is taken and not on the page map yet (only when first touches are recorded).
            if let Some(off) = self.offset(v * PAGE, 1).filter(|_| b.record) {
                // A page lent to a lazy area is held there, and has no address of its own.
                if b.own_bit(off / PAGE as usize) && !b.shown_bit(off / PAGE as usize) {
                    if self.expose(off, 1).is_none() {
                        return Touch::Short;
                    }
                    did = Touch::Mapped;
                }
                continue;
            }
            if b.area_end(v * PAGE).is_none() || b.lent.contains_key(&v) {
                continue;
            }
            if self.lend(v).is_none() {
                return Touch::Short;
            }
            did = Touch::Mapped;
        }
        did
    }
    #[allow(unsafe_code)]
    fn far_read(&self, addr: u64, out: &mut [u8]) -> Option<()> {
        let b = self.book.as_ref()?;
        if !b.covers(addr, addr.checked_add(out.len() as u64)?) {
            return None;
        }
        let mut done = 0usize;
        while done < out.len() {
            let at = addr + done as u64;
            let within = (at % PAGE) as usize;
            let part = out.get_mut(done..(done + PAGE as usize - within).min(out.len()))?;
            if let Some(shared) = self.share_read(at, part) {
                shared?;
                done += part.len();
                continue;
            }
            match b.lent.get(&(at / PAGE)).filter(|&&p| (p as u64) < self.size / PAGE) {
                // The page lies in the block and the part ends inside the page.
                Some(&p) => self.read_block(p as usize * PAGE as usize + within, part),
                None => part.fill(0),
            }
            done += part.len();
        }
        Some(())
    }
    // Copies data to a range of the lazy areas. Its pages get memory first, all of them or (None, short) none. With sparse, zeros for a page
    // without memory are left out: the page reads as zeros already.
    #[allow(unsafe_code)]
    fn far_write(&mut self, addr: u64, data: &[u8], sparse: bool) -> Option<()> {
        if data.is_empty() {
            return Some(());
        }
        let b = self.book.as_ref()?;
        if !b.covers(addr, addr.checked_add(data.len() as u64)?) {
            return None;
        }
        let last = addr + (data.len() as u64 - 1);
        if !sparse {
            let missing = (addr / PAGE..=last / PAGE).filter(|v| !b.lent.contains_key(v) && !self.is_shared(v * PAGE)).count() as u64;
            if missing > b.free {
                self.book.as_mut()?.short = true;
                return None;
            }
        }
        let mut done = 0usize;
        while done < data.len() {
            let at = addr + done as u64;
            let within = (at % PAGE) as usize;
            let part = data.get(done..(done + PAGE as usize - within).min(data.len()))?;
            done += part.len();
            if let Some(shared) = self.share_write(at, part, sparse) {
                shared?;
                continue;
            }
            let page = match self.book.as_ref()?.lent.get(&(at / PAGE)) {
                Some(&p) => p,
                None if sparse && part.iter().all(|&x| x == 0) => continue,
                None => self.lend(at / PAGE)?,
            };
            if (page as u64) < self.size / PAGE {
                // The page lies in the block and the part ends inside the page.
                self.write_block(page as usize * PAGE as usize + within, part)?;
            }
        }
        Some(())
    }
    // Where the n bytes at addr of the lazy areas lie in the block, when all their pages have memory and are neighbours there, in order.
    fn far_run(&self, addr: u64, n: u64) -> Option<*mut u8> {
        let b = self.book.as_ref()?;
        let last = addr.checked_add(n.checked_sub(1)?)?;
        let first = *b.lent.get(&(addr / PAGE))?;
        for (i, v) in (addr / PAGE..=last / PAGE).enumerate() {
            if *b.lent.get(&v)? as usize != first as usize + i {
                return None;
            }
        }
        let off = (first as u64 * PAGE).checked_add(addr % PAGE)?;
        if off.checked_add(n)? > self.size {
            return None;
        }
        let off = usize::try_from(off).ok()?;
        self.pointer(off).filter(|_| self.part_len(off, n as usize) == n as usize)
    }

    // A new lazy area of len bytes, first fit from the top. None if the address space has no room.
    #[cfg(all(test, feature = "aarch32"))]
    pub fn lazy_place(&mut self, len: u64) -> Option<u64> {
        let at = self.lazy_gap(len)?;
        self.book.as_mut()?.insert(at, at + len);
        Some(at)
    }
    // Where a new lazy area of len bytes can begin, first fit from the top. None if the address space has no room.
    pub fn lazy_gap(&self, len: u64) -> Option<u64> {
        self.lazy_gap_below(len, u64::MAX)
    }
    // The highest such place that ends at or below limit.
    pub fn lazy_gap_below(&self, len: u64, limit: u64) -> Option<u64> {
        let floor = self.lazy_lo();
        let b = self.book.as_ref()?;
        if len == 0 || !len.is_multiple_of(PAGE) || b.areas.len() >= MAX_AREAS {
            return None;
        }
        let mut hi = crate::arm_only!(b.lazy_hi(), LAZY_HI);
        for i in (0..=b.areas.len()).rev() {
            let below = if i > 0 { b.areas.get(i - 1)?.1 } else { floor };
            let top = hi.min(limit);
            if top >= below && top - below >= len {
                return Some(top - len);
            }
            hi = b.areas.get(i.checked_sub(1)?)?.0;
        }
        None
    }
    // Whether [addr, end) lies where lazy areas can be.
    pub fn lazy_range(&self, addr: u64, end: u64) -> bool {
        self.book.is_some() && addr >= self.lazy_lo() && addr < end && end <= crate::arm_only!(self.lazy_hi(), LAZY_HI)
    }
    // Whether [addr, end) lies wholly inside the lazy areas.
    pub fn lazy_covers(&self, addr: u64, end: u64) -> bool {
        self.book.as_ref().is_some_and(|b| b.covers(addr, end))
    }
    // Whether no lazy area holds a page of [addr, end).
    pub fn lazy_vacant(&self, addr: u64, end: u64) -> bool {
        self.book.as_ref().is_some_and(|b| b.vacant(addr, end))
    }
    // Makes [addr, end) a lazy area whose pages have no memory, in place of what the lazy areas held there. False if it does not lie where lazy
    // areas can be, or the process has MAX_AREAS of them.
    pub fn lazy_map(&mut self, addr: u64, end: u64) -> bool {
        if !self.lazy_range(addr, end) || !(addr | end).is_multiple_of(PAGE) || self.book.as_ref().is_some_and(|b| b.areas.len() >= MAX_AREAS) {
            return false;
        }
        if !self.lazy_unmap(addr, end) {
            return false;
        }
        if let Some(b) = self.book.as_mut() {
            b.insert(addr, end);
        }
        true
    }
    // The pages of [addr, end) give their memory back and read as zeros again. The areas stay.
    pub fn lazy_drop(&mut self, addr: u64, end: u64) {
        let Some(b) = self.book.as_mut() else { return };
        let gone: Vec<(u64, u32)> = b.lent.range(addr / PAGE..end.div_ceil(PAGE)).map(|(&v, &p)| (v, p)).collect();
        // The frames leave the page map before they are freed, and what the pages had in the source is forgotten.
        if self.frames.is_some() {
            let hidden = match (gone.first(), gone.last()) {
                (Some(first), Some(last)) => Self::hide(b.eng, first.0 * PAGE, (last.0 - first.0 + 1) * PAGE),
                _ => true,
            };
            if hidden {
                for &(_, page) in &gone {
                    self.fr_wipe(page as usize);
                }
            } else {
                self.fail_unmap();
            }
        }
        let framed = self.frames.is_some();
        let Some(b) = self.book.as_mut() else { return };
        for &(v, page) in &gone {
            b.lent.remove(&v);
            b.owner.remove(&page);
            b.set(page as usize, false);
            b.free += 1;
        }
        if let (Some(first), Some(last), false) = (gone.first(), gone.last(), framed) {
            Self::hide(b.eng, first.0 * PAGE, (last.0 - first.0 + 1) * PAGE);
        }
    }
    // Whether taking [addr, end) out would cut an area in two with more than MAX_AREAS of them, when the process first gets extra more.
    pub fn lazy_split_refused(&self, addr: u64, end: u64, extra: usize) -> bool {
        self.book.as_ref().is_some_and(|b| b.areas.len() + extra >= MAX_AREAS && b.areas.iter().any(|a| a.0 < addr && end < a.1))
    }
    // Takes [addr, end) out of the lazy areas, with the memory of its pages. False, and nothing changed, if that would cut an area in two when
    // the process has MAX_AREAS of them.
    pub fn lazy_unmap(&mut self, addr: u64, end: u64) -> bool {
        if self.lazy_split_refused(addr, end, 0) || !self.unshare(addr, end) {
            return false;
        }
        self.lazy_drop(addr, end);
        self.unguard(addr, end);
        if let Some(b) = self.book.as_mut().filter(|b| !b.vacant(addr, end)) {
            b.areas = crate::mm::cut(&b.areas, addr, end);
        }
        true
    }
    // The pages of the lazy range [from, from + n) become the pages of [to, to + n), which have none: the memory moves and no byte is copied. The
    // areas are the caller's to change. False if the page map refused.
    pub fn lazy_move(&mut self, from: u64, to: u64, n: u64) -> bool {
        self.guard_copy(from, from.saturating_add(n), to);
        if !self.share_move(from, to, n) {
            return false;
        }
        let Some(b) = self.book.as_mut() else { return false };
        let Some(end) = from.checked_add(n) else { return false };
        let moved: Vec<(u64, u32)> = b.lent.range(from / PAGE..end.div_ceil(PAGE)).map(|(&v, &p)| (v, p)).collect();
        let eng = b.eng;
        // A refused unmap leaves the pages on the page map at the old addresses: shown at the new ones too, a frame would have two, and the unmap
        // of the new range would free it under the old. Nothing has moved, and the caller stops the run.
        if let (Some(first), Some(last)) = (moved.first(), moved.last()) {
            if !Self::hide(eng, first.0 * PAGE, (last.0 - first.0 + 1) * PAGE) {
                return false;
            }
        }
        for &(v, _) in &moved {
            b.lent.remove(&v);
        }
        let mut ok = true;
        for &(v, page) in &moved {
            let w = v - from / PAGE + to / PAGE;
            ok &= match self.frames.as_ref() {
                // A page without a frame is on no page map, at the old address or at the new one.
                Some(fr) => {
                    let frame = fr.at(page as usize, false);
                    frame.is_null() || Self::show_frame(eng, w, self.shown_prot(w * PAGE), frame)
                }
                None => self.show(eng, w, page as usize, 1),
            };
            let Some(b) = self.book.as_mut() else { return false };
            b.lent.insert(w, page);
            b.owner.insert(page, w);
        }
        ok
    }
    // Copies the n bytes at from to the n bytes at to, whole pages of two ranges that do not overlap, page by page. A page of zeros is not
    // copied when zeros says that the target reads as zeros already: it then takes no memory.
    pub fn copy_pages(&mut self, to: u64, from: u64, n: u64, zeros: bool) -> Option<()> {
        let mut page = [0u8; PAGE as usize];
        let mut at = 0;
        while at < n {
            self.read_raw(from.checked_add(at)?, &mut page)?;
            if !zeros || page.iter().any(|&x| x != 0) {
                self.write(to.checked_add(at)?, &page)?;
            }
            at += PAGE;
        }
        Some(())
    }

    // Makes this memory, a new one of the same size whose engine is attached, the copy of src that a fork gives the child: every page that is
    // taken or lent, with its contents, and the lazy areas. A page of zeros is not written: the new block is zero. None if the sizes differ or
    // the page map refused.
    pub fn fork_from(&mut self, src: &GuestMem) -> Option<()> {
        // Before any page is shown: showing one reads its protection here.
        if let (Some(b), Some(from)) = (self.book.as_mut(), src.book.as_ref()) {
            b.guards = from.guards.clone();
        }
        if self.frames.is_some() || src.frames.is_some() {
            return self.fr_fork_from(src);
        }
        let from = src.book.as_ref()?;
        if self.size != src.size || self.book.as_ref()?.free != self.size / PAGE {
            return None;
        }
        if src.pieced() {
            for (&off, &host) in &src.pieces {
                let start = off / PAGE as usize;
                let pages = src.piece(off).len() / PAGE as usize;
                for i in 0..pages {
                    if from.bit(start + i) {
                        self.copy_page(start + i, host.wrapping_add(i * PAGE as usize), true)?;
                    }
                }
            }
        } else {
            for page in from.used.pages() {
                self.copy_page(page, src.host.wrapping_add(page * PAGE as usize), true)?;
            }
        }
        let b = self.book.as_mut()?;
        let eng = b.eng;
        b.used = from.used.clone();
        b.own = from.own.clone();
        for (i, word) in from.used.words() {
            *b.ever.word_mut(i) |= word;
        }
        (b.free, b.first, b.short, b.fresh) = (from.free, from.first, false, false);
        b.count();
        b.lent = from.lent.clone();
        b.owner = from.owner.clone();
        b.areas = from.areas.clone();
        if b.record {
            b.shown = from.shown.clone();
            b.shown_pages = from.shown_pages;
            b.peak_held = from.peak_held;
            b.count();
        }
        // One entry of the page map for each run of pages that are neighbours in both orders.
        let mut run: Option<(u64, u32, usize)> = None;
        let mut ok = true;
        for (&v, &page) in &from.lent {
            run = match run {
                Some((v0, p0, k)) if v0 + k as u64 == v && p0 as usize + k == page as usize => Some((v0, p0, k + 1)),
                other => {
                    if let Some((v0, p0, k)) = other {
                        ok &= self.show(eng, v0, p0 as usize, k);
                    }
                    Some((v, page, 1))
                }
            };
        }
        if let Some((v0, p0, k)) = run {
            ok &= self.show(eng, v0, p0 as usize, k);
        }
        // The pages of the direct region that the parent had touched are on the child's page map too.
        let mut shown: Option<(usize, usize)> = None;
        for page in from.shown.pages().map(Some).chain(std::iter::once(None)) {
            shown = match (shown, page) {
                (Some((first, k)), Some(p)) if first + k == p => Some((first, k + 1)),
                (other, next) => {
                    if let Some((first, k)) = other {
                        ok &= self.show(eng, self.lo / PAGE + first as u64, first, k);
                    }
                    next.map(|p| (p, 1))
                }
            };
        }
        self.share_fork(src);
        ok.then_some(())
    }
}

// First touches (linux.h, "First touch"). With recording on, the direct region is not on the page map of the engine: a page of it is shown when the
// guest, or a system call for the guest, first touches it, as a page of a lazy area is lent, and the run learns of it. The pages are the same host
// memory at the same addresses, so nothing moves and what the layer writes before the guest looks stays where the guest will read it.
impl GuestMem {
    // Turns recording on, before the engine is made (Machine::new leaves the direct region off the page map).
    pub fn set_recording(&mut self) {
        if let Some(b) = self.book.as_mut() {
            b.record = true;
        }
    }
    pub fn recording(&self) -> bool {
        self.book.as_ref().is_some_and(|b| b.record)
    }
    // The runs [address, pages) of pages that got memory since the last call, in the order they did.
    pub fn take_touched(&mut self) -> Vec<(u64, u64)> {
        self.book.as_mut().map_or(Vec::new(), |b| std::mem::take(&mut b.touched))
    }
    // Shows the taken pages of the direct region among the n bytes at offset off that are not shown yet, and counts them as touched. None if the page
    // map of the engine refused. The callers have checked that every page is taken.
    fn expose(&mut self, off: usize, n: u64) -> Option<()> {
        let Some(b) = self.book.as_ref().filter(|b| b.record) else { return Some(()) };
        if n == 0 {
            return Some(());
        }
        let first = off / PAGE as usize;
        let last = usize::try_from((off as u64).checked_add(n - 1)? / PAGE).ok()?;
        let mut runs: Vec<(usize, usize)> = Vec::new();
        for page in first..=last {
            if b.own_bit(page) && !b.shown_bit(page) {
                match runs.last_mut() {
                    Some((f, k)) if *f + *k == page => *k += 1,
                    _ => runs.push((page, 1)),
                }
            }
        }
        let (eng, lo) = (b.eng, self.lo);
        for (f, k) in runs {
            if !self.show(eng, lo / PAGE + f as u64, f, k) {
                return None;
            }
            let b = self.book.as_mut()?;
            for page in f..f + k {
                b.set_shown(page, true);
            }
            b.shown_pages += k as u64;
            b.touched.push((lo + f as u64 * PAGE, k as u64));
            b.count();
        }
        Some(())
    }
    pub fn needs_load_mapping(&self) -> bool {
        self.pieced() || self.framed() || self.recording()
    }

    pub fn prepare_load(&mut self, addr: u64, n: u64) -> bool {
        if self.framed() {
            return self.load_frames(addr, n);
        }
        let Some((first, last)) = self.span_pages(addr, n) else { return false };
        let Some(b) = self.book.as_mut() else { return false };
        for i in first / 64..last.div_ceil(64) {
            *b.ever.word_mut(i) |= word_mask(i, first, last);
        }
        if self.recording() {
            let eng = self.book.as_ref().map_or(core::ptr::null_mut(), |b| b.eng);
            return self.show(eng, addr / PAGE, first, last - first);
        }
        self.materialize_range(first * PAGE as usize, (last - first) * PAGE as usize).is_some()
    }
    pub fn hide_all(&mut self) {
        if let Some(b) = self.book.as_mut().filter(|b| b.record) {
            Self::hide(b.eng, self.lo, self.size);
            b.shown = Bits::default();
            b.shown_pages = 0;
        }
    }
    // The pages of [lo, hi) that have memory: the pages of a lazy area that were touched, and in the direct region the taken pages, or with
    // recording the pages that were touched.
    pub fn held_pages(&self, lo: u64, hi: u64) -> u64 {
        let Some(b) = self.book.as_ref() else { return 0 };
        if lo >= hi {
            return 0;
        }
        if lo >= self.lazy_lo() {
            return (b.lent.range(lo / PAGE..hi.div_ceil(PAGE)).count() + self.shared_residents(lo, hi).len()) as u64;
        }
        let (a, z) = (lo.max(self.lo), hi.min(self.lo.saturating_add(self.size)));
        if a >= z {
            return 0;
        }
        let (first, last) = (((a - self.lo) / PAGE) as usize, (z - self.lo).div_ceil(PAGE) as usize);
        // A page that holds a page of a lazy area (it was free, inside a reservation) is not taken, and is counted with that area. Only a taken
        // page is ever shown.
        let bits = if b.record { &b.shown } else { &b.own };
        (first / 64..last.div_ceil(64)).map(|i| u64::from((bits.word(i) & word_mask(i, first, last)).count_ones())).sum()
    }
}

// The frame form: the memory of a process of a run that has a page source (linux.h, "Compact snapshot and the page source"). The books
// are those of the block form and mean the same: a page of the block is taken, lent or free, and counts against the budget of the process
// as before. What changes is where the bytes are. A page that is taken or lent is in one of three states:
//   resident        it has a frame: for a taken page the pointer of `table`, which is the table the core reads (armu_mem_map_frames),
//                   for a lent page the entry of `far`, a frame that the page map of the core shows at the address of the lazy page;
//   in the source   its bit of `stored` is set and it has no frame: its bytes are what the source gives for (block, page of the block);
//   zeros           neither: it reads as zeros, and gets a frame of zeros when it is written or when an instruction touches it.
// A resident page may have its bit of `stored` set as well: it came from the source and may still equal what the source gives, which is
// what eviction looks for. The bit goes when the page is known to differ or its bytes are thrown away, and never comes back.
// A taken page that the source wrote into its frame is clean: its pointer in `table` carries the clean bit of the core (mem.h,
// ARMU_FRAMES_CLEAN_BIT), which the first store to the page clears, the guest's or the layer's (fr_need). A resident page that is still
// clean holds what the source gave, so eviction takes its frame without asking the source again; one that is not clean has been stored to
// and stays. A lent page is on the page map, which keeps no such bit: eviction compares it with what the source gives, when the source
// has it at hand.
// A page keeps its number of the source only while it keeps its place in the block, so a lent page that take moves elsewhere is brought
// in first and forgets the source.
// Swap (linux.h): with a place to write to, eviction writes a resident page that is not clean, or not in the source, to the block of the
// process (`swap`, taken at its first write) under its page of the block, and sets its bits of `stored` and `written`: a page in the source
// is then read from (swap, page) if its bit of `written` is set and from (block, page) if not. Both bits go together.
// The access functions take &self for a read, as in the block form, and a read may have to bring a page in: the table is atomic pointers
// and `far` a RefCell, and the counts of the run are Cells of source.rs.
struct Frames {
    h: Host,
    block: u32,                         // the block of the source the stored pages are pages of: a child of a fork has its parent's
    table: Vec<AtomicPtr<u8>>,          // one pointer per page of the region: the frame of a taken page, null while it has none
    far: RefCell<BTreeMap<u32, usize>>, // the frames of the lent pages: page of the block -> the address of its frame
    stored: Vec<u64>,                   // one bit per page of the block
    hand: usize,                        // where the last eviction stopped: the next one goes on from there
    written: Vec<u64>,                  // one bit per page of the block, empty until the first page is written out
    swap: Option<u32>,                  // the block the process writes to (Swap)
}

impl Frames {
    fn stored(&self, page: usize) -> bool {
        self.stored.get(page / 64).is_some_and(|w| w >> (page % 64) & 1 != 0)
    }
    fn written(&self, page: usize) -> bool {
        self.written.get(page / 64).is_some_and(|w| w >> (page % 64) & 1 != 0)
    }
    // The block the source gives a stored page from.
    fn key(&self, page: usize) -> u32 {
        match self.swap {
            Some(swap) if self.written(page) => swap,
            _ => self.block,
        }
    }
    // The page is not in the source any more. Returns whether it was written out.
    fn unmark(&mut self, page: usize) -> bool {
        if let Some(w) = self.stored.get_mut(page / 64) {
            *w &= !(1 << (page % 64));
        }
        let was = self.written(page);
        if let Some(w) = self.written.get_mut(page / 64) {
            *w &= !(1 << (page % 64));
        }
        was
    }
    // The page was written out to the block of the process: it is in the source under (swap, page). False if the bits have no room.
    fn mark_written(&mut self, page: usize) -> bool {
        if self.written.is_empty() {
            if self.written.try_reserve_exact(self.stored.len()).is_err() {
                return false;
            }
            self.written.resize(self.stored.len(), 0);
        }
        match (self.stored.get_mut(page / 64), self.written.get_mut(page / 64)) {
            (Some(s), Some(w)) => {
                *s |= 1 << (page % 64);
                *w |= 1 << (page % 64);
                true
            }
            _ => false,
        }
    }
    // The frame of a page of the block, null if it has none. own says where it is kept: a taken page in the table, a lent one in far.
    fn at(&self, page: usize, own: bool) -> *mut u8 {
        if own {
            self.table.get(page).map_or(core::ptr::null_mut(), |p| bare(p.load(Ordering::Acquire)))
        } else {
            self.far.try_borrow().ok().and_then(|far| far.get(&(page as u32)).copied()).map_or(core::ptr::null_mut(), |a| a as *mut u8)
        }
    }
    fn any(&self, page: usize) -> *mut u8 {
        let own = self.at(page, true);
        if own.is_null() {
            self.at(page, false)
        } else {
            own
        }
    }
    // The taken page is stored to: its frame is not clean any more. No cpu runs while the layer changes the memory.
    fn dirty(&self, page: usize) {
        if let Some(p) = self.table.get(page) {
            let frame = p.load(Ordering::Acquire);
            if frame.addr() & CLEAN != 0 {
                p.store(bare(frame), Ordering::Release);
            }
        }
    }
}

// The clean bit of a pointer of the frame table (Frames), and the frame without it.
const CLEAN: usize = 1;
fn bare(frame: *mut u8) -> *mut u8 {
    frame.map_addr(|a| a & !CLEAN)
}

// The piece of [addr, addr + n) that begins `done` bytes in and ends at the end of its page or of the range: its page number, where in the
// page it begins, and its length, at least 1 and at most what is left of the page and of the range, so that a copy of the piece to or from
// a frame stays inside the frame (proofs below). done < n, and addr + n does not pass 2^64 (fr_check).
fn piece_of(addr: u64, done: u64, n: u64) -> (u64, usize, usize) {
    let at = addr.wrapping_add(done);
    let within = at % PAGE;
    let len = (PAGE - within).min(n.wrapping_sub(done));
    (at / PAGE, within as usize, len as usize)
}

// Whether two frames hold the same bytes. Both are aligned to 4096 bytes (pool) or to 8 (the buffer of the comparison is a Vec of u64).
#[allow(unsafe_code)]
unsafe fn same_page(a: *const u8, b: *const u8) -> bool {
    let (a, b) = (a as *const u64, b as *const u64);
    let mut diff = 0u64;
    for i in 0..(PAGE as usize / 8) {
        diff |= a.add(i).read_unaligned() ^ b.add(i).read_unaligned();
    }
    diff == 0
}

// Whether a frame holds zeros only. It is aligned to 4096 bytes (pool).
#[allow(unsafe_code)]
unsafe fn zero_page(a: *const u8) -> bool {
    let a = a as *const u64;
    let mut any = 0u64;
    for i in 0..(PAGE as usize / 8) {
        any |= a.add(i).read();
    }
    any == 0
}

// The first filled bytes of copy, a copy of the guest bytes at addr, cut where a page ends, each piece given to put with its guest address: what
// with_span_mut writes back of a copy of a range of the lazy areas.
fn filled_pieces(addr: u64, copy: &[u8], filled: u64, mut put: impl FnMut(u64, &[u8]) -> Option<()>) -> Option<()> {
    let end = usize::try_from(filled).unwrap_or(usize::MAX).min(copy.len());
    let mut at = 0usize;
    while at < end {
        let k = ((PAGE - addr.wrapping_add(at as u64) % PAGE) as usize).min(end - at);
        put(addr.wrapping_add(at as u64), copy.get(at..at + k)?)?;
        at += k;
    }
    Some(())
}

impl GuestMem {
    // A memory of frames for a new process: every page of the block free, nothing resident, nothing in the source. None if the table
    // cannot be allocated or size is not a multiple of 4 KiB.
    pub fn alloc_frames(lo: u64, size: u64, h: Host) -> Option<GuestMem> {
        let bytes = usize::try_from(size).ok().filter(|_| size.is_multiple_of(PAGE) && size != 0)?;
        let pages = bytes / PAGE as usize;
        if u32::try_from(pages).is_err() {
            return None;
        }
        let frames = Self::new_frames(h, 0, pages, vec![0u64; pages.div_ceil(64)])?;
        let mut book = Book::new(pages);
        book.fresh = false;
        Some(GuestMem {
            pieces: BTreeMap::new(),
            piece_frames: None,
            host: core::ptr::null_mut(),
            lo,
            size,
            owned: false,
            frames: crate::arm_only!(a32::Backing::Frames(frames), Some(frames)),
            book: Some(Box::new(book)),
        })
    }
    fn new_frames(h: Host, block: u32, pages: usize, stored: Vec<u64>) -> Option<Box<Frames>> {
        let mut table = Vec::new();
        table.try_reserve_exact(pages).ok()?;
        table.resize_with(pages, || AtomicPtr::new(core::ptr::null_mut()));
        Some(Box::new(Frames { h, block, table, far: RefCell::new(BTreeMap::new()), stored, hand: 0, written: Vec::new(), swap: None }))
    }
    pub fn framed(&self) -> bool {
        self.frames.is_some()
    }
    // Whether page `page` of the block is all zeros. The block form only.
    #[allow(unsafe_code)]
    fn is_zero(&self, page: usize) -> bool {
        if self.framed() || page as u64 >= self.size / PAGE {
            return true;
        }
        self.pointer(page * PAGE as usize).is_none_or(|p| unsafe { zero_page(p) })
    }
    // Copies page `page` of the block to out, 4096 bytes, if a mapping or a lazy area holds it, and says whether one does: a page that
    // nobody holds is given as zeros, whatever lies there. The block form only (armu_linux_block_read).
    #[allow(unsafe_code)]
    pub(crate) fn block_page(&self, page: usize, out: &mut [u8]) -> bool {
        let held =
            !self.framed() && out.len() == PAGE as usize && (page as u64) < self.size / PAGE && self.book.as_ref().is_some_and(|b| b.bit(page));
        if held {
            // The page lies in the block and out has its length.
            self.read_block(page * PAGE as usize, out);
        } else {
            out.fill(0);
        }
        held
    }
    // The memory of frames that this memory, of the block form, changes into (armu_linux_set_page_source): the same region, no frame, and
    // in the source every page that holds something but zeros, under its number in this block. It has no books until adopt gives it
    // those of this memory, so a change that fails half way leaves this memory as it was. None if the allocator has no memory for the tables,
    // or the memory records first touches.
    pub(crate) fn frames_twin(&self, h: Host, block: u32) -> Option<GuestMem> {
        let b = self.book.as_ref().filter(|b| !b.record && self.frames.is_none())?;
        let pages = (self.size / PAGE) as usize;
        let mut stored = Vec::new();
        stored.try_reserve_exact(pages.div_ceil(64)).ok()?;
        stored.resize(pages.div_ceil(64), 0);
        for (i, used) in b.used.words() {
            let (mut w, mut bits) = (used, 0u64);
            while w != 0 {
                let bit = w.trailing_zeros() as usize;
                // The bits past the last page name no page. A page of zeros needs no place in a store and no call of the source.
                if i * 64 + bit < pages && !self.is_zero(i * 64 + bit) {
                    bits |= 1 << bit;
                }
                w &= w - 1;
            }
            stored[i] = bits;
        }
        let frames = Self::new_frames(h, block, pages, stored)?;
        Some(GuestMem {
            pieces: BTreeMap::new(),
            piece_frames: None,
            host: core::ptr::null_mut(),
            lo: self.lo,
            size: self.size,
            owned: false,
            frames: crate::arm_only!(a32::Backing::Frames(frames), Some(frames)),
            book: None,
        })
    }
    // The second half of the change: this memory, made by frames_twin of old, takes the books of old, and eng is the engine that has it
    // as its frame region. old holds nothing afterwards and gives its block back when it is dropped.
    pub(crate) fn adopt(&mut self, old: &mut GuestMem, eng: *mut RawEngine) {
        self.book = old.book.take();
        if let Some(b) = self.book.as_mut() {
            b.eng = eng;
        }
        self.share_engine_gone();
        self.share_alias();
        if let Some(fr) = self.frames.as_ref() {
            let away: u64 = fr.stored.iter().map(|w| w.count_ones() as u64).sum();
            fr.h.state().source.remembered(away);
        }
    }
    // Nothing of the layer points at memory outside the allocator's any more: the spare blocks and the pool of frames are forgotten. For
    // the moment armu_linux_set_page_source returns (source.rs).
    #[allow(unsafe_code)]
    pub(crate) fn forget_spare() {
        unsafe { blocks::forget() };
        pool::forget();
    }

    // What a core file of armuser keeps of the books (resume.rs): the runs [address, bytes) of the direct region that are taken, and the pages of
    // the lazy areas that have a place in the block, as (page number, page of the block).
    pub(crate) fn taken_runs(&self) -> Vec<(u64, u64)> {
        let Some(b) = self.book.as_ref() else { return Vec::new() };
        let mut runs: Vec<(u64, u64)> = Vec::new();
        for page in b.own.pages() {
            let at = self.lo + page as u64 * PAGE;
            match runs.last_mut() {
                Some(r) if r.0 + r.1 == at => r.1 += PAGE,
                _ => runs.push((at, PAGE)),
            }
        }
        runs
    }
    // A page of the block for the page number v of a lazy area, without a frame: None if none is free or v has one already.
    pub(crate) fn lend_page(&mut self, v: u64) -> Option<u32> {
        if self.frames.is_none() || self.book.as_ref()?.lent.contains_key(&v) {
            return None;
        }
        self.lend(v)
    }
    // The page of the block that the page number v of a lazy area has, if it has one.
    pub(crate) fn lent_at(&self, v: u64) -> Option<u32> {
        self.book.as_ref()?.lent.get(&v).copied()
    }
    // The page of the block of the taken page at addr of the direct region.
    pub(crate) fn taken_page(&self, addr: u64) -> Option<usize> {
        let off = self.offset(addr, 1)?;
        let page = off / PAGE as usize;
        self.book.as_ref().filter(|b| b.own_bit(page)).map(|_| page)
    }
    pub(crate) fn lent_pages(&self) -> Vec<(u64, u32)> {
        self.book.as_ref().map(|b| b.lent.iter().map(|(&v, &p)| (v, p)).collect()).unwrap_or_default()
    }
    // A run started from a core (resume.rs), in the frame form: the page number v of a lazy area gets the page `page` of the block, which must be
    // free, without a frame. False if v lies in no lazy area or has a place already, or the page is not free.
    pub(crate) fn restore_lent(&mut self, v: u64, page: u32) -> bool {
        let lazy = v.checked_mul(PAGE).and_then(|a| Some((a, a.checked_add(PAGE)?))).is_some_and(|(a, end)| self.lazy_covers(a, end));
        let Some(b) = self.book.as_mut().filter(|_| lazy && self.frames.is_some()) else { return false };
        if (page as u64) >= self.size / PAGE || b.bit(page as usize) || b.lent.contains_key(&v) {
            return false;
        }
        b.set(page as usize, true);
        b.free = b.free.saturating_sub(1);
        b.count();
        b.lent.insert(v, page);
        b.owner.insert(page, v);
        true
    }
    // The same: page `page` of the block, taken or lent and without a frame, is in the source. False in the block form or for a page outside it.
    pub(crate) fn mark_stored(&mut self, page: usize) -> bool {
        let held = self.book.as_ref().is_some_and(|b| b.bit(page));
        let Some(fr) = self.frames.as_mut().filter(|_| held) else { return false };
        if !fr.at(page, true).is_null() || !fr.at(page, false).is_null() {
            return false;
        }
        let Some(w) = fr.stored.get_mut(page / 64) else { return false };
        if *w >> (page % 64) & 1 == 0 {
            *w |= 1 << (page % 64);
            fr.h.state().source.remembered(1);
        }
        true
    }

    // The page of the block that holds the page number v (address / 4096), and whether it is a taken page of the region (else a lent
    // one). None for a page of a lazy area that has no place in the block yet. The callers have checked that v is guest memory.
    fn fr_slot(&self, v: u64) -> Option<(usize, bool)> {
        match v.checked_mul(PAGE).and_then(|a| self.offset(a, 1)) {
            Some(off) => Some((off / PAGE as usize, true)),
            None => self.book.as_ref()?.lent.get(&v).map(|&p| (p as usize, false)),
        }
    }
    // Shows a frame at the page number v of the page map.
    #[allow(unsafe_code)]
    fn show_frame(eng: *mut RawEngine, v: u64, prot: u32, frame: *mut u8) -> bool {
        // The frame is 4096 bytes of the pool, which outlive the engine.
        !eng.is_null()
            && unsafe { armuser_core::ffi::armu_mem_map(eng, v.saturating_mul(PAGE), PAGE, prot, frame as *mut core::ffi::c_void) == ARMU_OK }
    }
    // Makes a frame that has its bytes the frame of a page that has none. None, with the run marked to stop, if the page map refused.
    #[allow(unsafe_code)]
    // clean: the source wrote the bytes, so a taken page is clean.
    fn fr_place(&self, page: usize, own: bool, v: u64, frame: *mut u8, clean: bool) -> Option<*mut u8> {
        let fr = self.frames.as_ref()?;
        let st = &fr.h.state().source;
        let placed = if own {
            // First the bytes, then the pointer (mem.h): the core finds the frame at its next access to the page. Frames of the pool are
            // aligned to 4096 bytes, so bit 0 is free for the clean bit.
            let word = if clean { frame.map_addr(|a| a | CLEAN) } else { frame };
            fr.table.get(page).map(|p| p.store(word, Ordering::Release)).is_some()
        } else {
            let eng = self.book.as_ref().map_or(core::ptr::null_mut(), |b| b.eng);
            match fr.far.try_borrow_mut() {
                Ok(mut far) if !far.contains_key(&(page as u32)) && Self::show_frame(eng, v, self.shown_prot(v.saturating_mul(PAGE)), frame) => {
                    far.insert(page as u32, frame as usize);
                    true
                }
                _ => false,
            }
        };
        if !placed {
            unsafe { pool::put(frame) };
            st.fail("page source: the page map of the core has no memory for a page");
            return None;
        }
        st.framed(fr.stored(page));
        if fr.written(page) {
            st.swap_framed(true, 1);
        }
        Some(frame)
    }
    // The frame of a page of the block, which the page gets now if it has none: with its bytes from the source, or of zeros. None, with the
    // run marked to stop (source.rs), if the source failed or the system has no memory for a frame: the layer makes up no page.
    #[allow(unsafe_code)]
    fn fr_frame_in(&self, page: usize, own: bool, v: u64) -> Option<*mut u8> {
        let fr = self.frames.as_ref()?;
        let have = fr.at(page, own);
        if !have.is_null() {
            return Some(have);
        }
        let st = &fr.h.state().source;
        let stored = fr.stored(page);
        let frame = new_frame(!stored);
        if frame.is_null() {
            st.fail_memory("page source: no memory for a frame");
            return None;
        }
        if stored && !st.bring(fr.key(page), page as u32, 1, frame) {
            unsafe { pool::put(frame) };
            return None;
        }
        self.fr_place(page, own, v, frame, stored)
    }
    // Brings in the pages of [addr, addr + n) that are in the source, neighbours of the block in one call of the source, up to
    // ARMU_PAGE_SOURCE_COUNT_MAX at a time: a buffer of a system call costs a call for sixteen pages, not sixteen. None as fr_frame_in.
    fn fr_prefetch(&self, addr: u64, n: u64) -> Option<()> {
        let fr = self.frames.as_ref()?;
        let Some(last) = addr.checked_add(n.max(1) - 1) else { return Some(()) };
        if addr / PAGE == last / PAGE {
            return Some(());
        }
        const MOST: usize = crate::source::ARMU_PAGE_SOURCE_COUNT_MAX as usize;
        let mut run: Vec<(usize, bool, u64)> = Vec::with_capacity(MOST);
        for v in (addr / PAGE..=last / PAGE).map(Some).chain(core::iter::once(None)) {
            let next = v
                .and_then(|v| self.fr_slot(v).map(|(page, own)| (page, own, v)))
                .filter(|&(page, own, _)| fr.stored(page) && fr.at(page, own).is_null());
            if next.is_some_and(|x| run.len() < MOST && run.last().is_none_or(|l| l.0 + 1 == x.0 && fr.key(l.0) == fr.key(x.0))) {
                run.extend(next);
                continue;
            }
            self.fr_bring_run(&run)?;
            run.clear();
            run.extend(next);
        }
        Some(())
    }
    // One call of the source for a run of pages that follow one another in the block, are in the source and have no frame.
    #[allow(unsafe_code)]
    fn fr_bring_run(&self, run: &[(usize, bool, u64)]) -> Option<()> {
        let fr = self.frames.as_ref()?;
        let st = &fr.h.state().source;
        let Some(&(first, own, v)) = run.first() else { return Some(()) };
        if run.len() == 1 {
            return self.fr_frame_in(first, own, v).map(|_| ());
        }
        // The source writes the pages side by side; the frames are not side by side.
        let mut buf = st.take_buffer();
        let ok = st.bring(fr.key(first), first as u32, run.len() as u32, buf.as_mut_ptr() as *mut u8);
        let mut done = ok.then_some(());
        for (i, &(page, own, v)) in run.iter().enumerate().filter(|_| ok) {
            let frame = new_frame(false);
            if frame.is_null() {
                st.fail_memory("page source: no memory for a frame");
                done = None;
                break;
            }
            // Page i of the buffer, which holds ARMU_PAGE_SOURCE_COUNT_MAX pages, to a frame of the pool.
            unsafe { core::ptr::copy_nonoverlapping((buf.as_ptr() as *const u8).add(i * PAGE as usize), frame, PAGE as usize) };
            if self.fr_place(page, own, v, frame, true).is_none() {
                done = None;
                break;
            }
        }
        st.give_buffer(buf);
        done
    }
    // Whether the n > 0 bytes at addr are memory of the guest, as read and write ask in the block form.
    fn fr_check(&self, addr: u64, n: u64) -> Option<()> {
        match self.offset(addr, n) {
            Some(off) => self.taken(off, n),
            None => self.far(addr, n).then_some(()),
        }
    }
    // The frame of the page number v for a read: null for a page that reads as zeros, which gets no frame for being read. Err as fr_frame_in.
    fn fr_peek(&self, v: u64) -> Result<*mut u8, ()> {
        let (Some(fr), Some((page, own))) = (self.frames.as_ref(), self.fr_slot(v)) else { return Ok(core::ptr::null_mut()) };
        // What a step reads while it names (a string, a vector of iovec) is what it reads again when it is made again.
        if fr.stored(page) {
            fr.h.state().source.fetch.step_page(fr.key(page), page as u32);
        }
        let have = fr.at(page, own);
        if !have.is_null() || !fr.stored(page) {
            return Ok(have);
        }
        self.fr_frame_in(page, own, v).ok_or(())
    }
    // The frame of the page number v for a write. A page of a lazy area gets its place in the block first (None, short, if none is free).
    fn fr_need(&mut self, v: u64) -> Option<*mut u8> {
        let (page, own) = match self.fr_slot(v) {
            Some(at) => at,
            None => (self.lend(v)? as usize, false),
        };
        let frame = self.fr_frame_in(page, own, v)?;
        if own {
            self.frames.as_ref()?.dirty(page);
        }
        Some(frame)
    }
    // The page of the block no longer has its bytes in the source: they were thrown away, or the page is known to differ.
    fn fr_forget(&mut self, page: usize) {
        let Some(fr) = self.frames.as_mut() else { return };
        if !fr.stored(page) {
            return;
        }
        let resident = !fr.any(page).is_null();
        let written = fr.unmark(page);
        let h = fr.h;
        h.state().source.forgotten(resident);
        if written && !resident {
            h.state().source.swap_framed(true, 1);
        }
    }
    // read in the frame form.
    #[allow(unsafe_code)]
    fn fr_read(&self, addr: u64, out: &mut [u8]) -> Option<()> {
        let n = u64::try_from(out.len()).ok()?;
        self.fr_check(addr, n)?;
        self.fr_prefetch(addr, n)?;
        let mut done = 0usize;
        while done < out.len() {
            let (v, within, len) = piece_of(addr, done as u64, n);
            let part = out.get_mut(done..done + len)?;
            if let Some(shared) = self.share_read(addr + done as u64, part) {
                shared?;
                done += part.len();
                continue;
            }
            let frame = self.fr_peek(v).ok()?;
            if frame.is_null() {
                part.fill(0);
            } else {
                // The part ends inside the page, and a frame is a page.
                unsafe { core::ptr::copy_nonoverlapping(frame.add(within), part.as_mut_ptr(), part.len()) };
            }
            done += part.len();
        }
        Some(())
    }
    // write in the frame form. With sparse, zeros for a page that reads as zeros and has no frame are left out. A range of a lazy area gets
    // the places it needs in the block first, all of them or (None, short) none, as far_write.
    #[allow(unsafe_code)]
    fn fr_write(&mut self, addr: u64, data: &[u8], sparse: bool) -> Option<()> {
        let n = u64::try_from(data.len()).ok()?;
        if n == 0 {
            return Some(());
        }
        self.fr_check(addr, n)?;
        if !sparse && self.offset(addr, n).is_none() {
            let b = self.book.as_ref()?;
            let missing = (addr / PAGE..=(addr + (n - 1)) / PAGE).filter(|v| !b.lent.contains_key(v) && !self.is_shared(v * PAGE)).count() as u64;
            if missing > b.free {
                self.book.as_mut()?.short = true;
                return None;
            }
        }
        let mut done = 0usize;
        while done < data.len() {
            let (v, within, len) = piece_of(addr, done as u64, n);
            let part = data.get(done..done + len)?;
            let at = addr + done as u64;
            done += part.len();
            if let Some(shared) = self.share_write(at, part, sparse) {
                shared?;
                continue;
            }
            let (resident, stored, page) = match (self.frames.as_ref(), self.fr_slot(v)) {
                (Some(fr), Some((page, own))) => (!fr.at(page, own).is_null(), fr.stored(page), page),
                _ => (false, false, 0),
            };
            if !resident && !stored && sparse && part.iter().all(|&x| x == 0) {
                continue;
            }
            // A page that is written whole is not read from the source first.
            if !resident && stored && part.len() == PAGE as usize {
                self.fr_forget(page);
            }
            let frame = self.fr_need(v)?;
            unsafe { core::ptr::copy_nonoverlapping(part.as_ptr(), frame.add(within), part.len()) };
        }
        Some(())
    }
    // fill in the frame form. Zeros for a page that reads as zeros change nothing, and zeros for a whole page that is in the source throw
    // its stored bytes away without reading them.
    #[allow(unsafe_code)]
    fn fr_fill(&mut self, addr: u64, n: u64, byte: u8) -> Option<()> {
        self.fr_check(addr, n)?;
        let mut done = 0u64;
        while done < n {
            let (v, within, k) = piece_of(addr, done, n);
            let k = k as u64;
            let at = addr + done;
            done += k;
            if self.is_shared(at) {
                let part = [byte; PAGE as usize];
                self.share_write(at, part.get(..k as usize)?, byte == 0)??;
                continue;
            }
            let (resident, stored, page) = match (self.frames.as_ref(), self.fr_slot(v)) {
                (Some(fr), Some((page, own))) => (!fr.at(page, own).is_null(), fr.stored(page), page),
                _ => (false, false, 0),
            };
            if byte == 0 && !resident {
                if stored && k == PAGE {
                    self.fr_forget(page);
                }
                if !stored || k == PAGE {
                    continue;
                }
            }
            let frame = self.fr_need(v)?;
            unsafe { core::ptr::write_bytes(frame.add(within), byte, k as usize) };
        }
        Some(())
    }
    // What a span over [addr, addr + n) points at: the frame, for a range inside one page that has one, or else a copy of the bytes. None if
    // the range is not guest memory.
    fn fr_span(&self, addr: u64, n: u64) -> Option<(*mut u8, Option<Vec<u8>>)> {
        if n == 0 {
            // An empty span must still start inside guest memory, as in the block form.
            return self.contains(addr, 0).then_some((core::ptr::NonNull::<u8>::dangling().as_ptr(), None));
        }
        self.fr_check(addr, n)?;
        if n <= PAGE - addr % PAGE {
            let frame = self.fr_peek(addr / PAGE).ok()?;
            if !frame.is_null() {
                return Some((frame.wrapping_add((addr % PAGE) as usize), None));
            }
        }
        let copy = self.read_vec(addr, n)?;
        Some((core::ptr::null_mut(), Some(copy)))
    }
    // Throws the bytes of a page of the block away: its frame goes back to the pool, with the decoded code of a taken page, and it is
    // not in the source any more. The frame of a lent page must have left the page map (hide) before.
    #[allow(unsafe_code)]
    fn fr_wipe(&mut self, page: usize) {
        let (lo, eng) = (self.lo, self.book.as_ref().map_or(core::ptr::null_mut(), |b| b.eng));
        let Some(fr) = self.frames.as_mut() else { return };
        let h = fr.h;
        let st = &h.state().source;
        let stored = fr.stored(page);
        let own = fr.table.get(page).map_or(core::ptr::null_mut(), |p| bare(p.swap(core::ptr::null_mut(), Ordering::AcqRel)));
        let far = fr.far.get_mut().remove(&(page as u32)).map_or(core::ptr::null_mut(), |a| a as *mut u8);
        for frame in [own, far] {
            if !frame.is_null() {
                // No cpu runs while the layer changes the memory, and the table and the page map no longer name the frame.
                unsafe { pool::put(frame) };
                st.unframed(stored);
            }
        }
        if !own.is_null() && !eng.is_null() {
            // mem.h: a page whose frame is taken away has its decoded code dropped before the next run.
            unsafe { armuser_core::ffi::armu_code_invalidate(eng, lo.saturating_add(page as u64 * PAGE), PAGE) };
        }
        if stored {
            if fr.unmark(page) && own.is_null() && far.is_null() {
                st.swap_framed(true, 1);
            }
            st.forgotten(false);
        }
    }
    // The lent page `page` of the block, which holds the lazy page v, takes the place `to` (take). In the source the page is known by
    // the place it leaves, so it is brought in first and forgets the source. False as fr_frame_in.
    fn fr_rename(&mut self, page: usize, to: usize, v: u64) -> bool {
        if self.frames.as_ref().is_some_and(|fr| fr.stored(page)) {
            if self.fr_frame_in(page, false, v).is_none() {
                return false;
            }
            self.fr_forget(page);
        }
        if let Some(far) = self.frames.as_mut().map(|fr| fr.far.get_mut()) {
            if let Some(frame) = far.remove(&(page as u32)) {
                far.insert(to as u32, frame);
            }
        }
        true
    }
    // touch in the frame form: a page of the region that a mapping has taken, or a page of a lazy area, gets its frame.
    fn fr_touch(&mut self, addr: u64, n: u64) -> Touch {
        let Some(last) = addr.checked_add(n.max(1) - 1) else { return Touch::Outside };
        let mut did = Touch::Outside;
        for v in addr / PAGE..=last / PAGE {
            let at = v.saturating_mul(PAGE);
            match self.guarded_touch(at) {
                Some(Touch::Outside) => continue,
                Some(beyond) => return beyond,
                None => {}
            }
            match self.share_touch(at) {
                Some(Touch::Mapped) => {
                    if did != Touch::Fetch {
                        did = Touch::Mapped;
                    }
                    continue;
                }
                Some(other) => return other,
                None => {}
            }
            let Some(b) = self.book.as_ref() else { return Touch::Outside };
            let known = match self.offset(at, 1) {
                // A page of the region that nobody has taken stays without a frame: the access is the fault of a kernel.
                Some(off) if b.own_bit(off / PAGE as usize) => Some((off / PAGE as usize, true)),
                Some(_) => continue,
                None if b.area_end(at).is_none() => continue,
                None => b.lent.get(&v).map(|&p| (p as usize, false)),
            };
            let (page, own) = match known {
                Some(place) => place,
                None => match self.lend(v) {
                    Some(p) => (p as usize, false),
                    None => return Touch::Short,
                },
            };
            if let Some(fr) = self.frames.as_ref().filter(|fr| fr.stored(page)) {
                fr.h.state().source.fetch.step_page(fr.key(page), page as u32);
            }
            if self.frames.as_ref().is_some_and(|fr| !fr.at(page, own).is_null()) {
                continue;
            }
            if self.fr_frame_in(page, own, v).is_none() {
                // An access in two pages asks for both in one round (linux.h, "Fetch"): the walk goes on while the source only says
                // "fetch first".
                if !self.frames.as_ref().is_some_and(|fr| fr.h.state().source.fetch.wanting() && fr.h.state().source.failure().is_none()) {
                    return Touch::Failed;
                }
                did = Touch::Fetch;
                continue;
            }
            if did != Touch::Fetch {
                did = Touch::Mapped;
            }
        }
        did
    }
    // Names the n bytes at addr for a step that has not begun (fetch.rs): the pages of the range that are in the source and have no frame
    // are brought in, neighbours of the block in one call of the source, and those the source answers ARMU_HOST_FETCH_FIRST for go on the list
    // of what the step wants. Nothing else changes: a page that holds zeros gets no frame, an address outside guest memory is passed over,
    // and a failure of the source is recorded as for any access. The cost follows the pages that are in the source, not n.
    pub(crate) fn name(&self, addr: u64, n: u64) {
        self.share_load(addr, n);
        let (Some(fr), Some(b)) = (self.frames.as_ref(), self.book.as_ref()) else { return };
        if n == 0 {
            return;
        }
        let st = &fr.h.state().source;
        let last = addr.saturating_add(n - 1);
        const MOST: usize = crate::source::ARMU_PAGE_SOURCE_COUNT_MAX as usize;
        // The run of neighbours being gathered, on the stack: naming comes before every system call of a run that has a page source, and
        // most name no page that is in the source.
        let mut run = ([(0usize, false, 0u64); MOST], 0usize);
        let flush = |run: &mut ([(usize, bool, u64); MOST], usize)| {
            if run.1 != 0 && !st.fetch.full() && st.failure().is_none() {
                let _ = self.fr_bring_run(run.0.get(..run.1).unwrap_or_default());
            }
            run.1 = 0;
        };
        let add = |run: &mut ([(usize, bool, u64); MOST], usize), next: (usize, bool, u64)| {
            if run.1 >= MOST || run.1 != 0 && run.0.get(run.1 - 1).is_some_and(|l| l.0 + 1 != next.0 || fr.key(l.0) != fr.key(next.0)) {
                flush(run);
            }
            if let Some(slot) = run.0.get_mut(run.1) {
                *slot = next;
                run.1 += 1;
            }
        };
        if let Some(first) = addr.checked_sub(self.lo).filter(|off| *off < self.size).map(|off| (off / PAGE) as usize) {
            // The direct region: the stored bits of the range, a word at a time.
            let end = (((last - self.lo).min(self.size - 1)) / PAGE) as usize + 1;
            let mut page = first;
            while page < end {
                let ahead = fr.stored.get(page / 64).map_or(0, |w| w >> (page % 64));
                if ahead == 0 {
                    page += 64 - page % 64;
                    continue;
                }
                page += ahead.trailing_zeros() as usize;
                if page >= end {
                    break;
                }
                if b.own_bit(page) {
                    st.fetch.step_page(fr.key(page), page as u32);
                    if fr.at(page, true).is_null() {
                        add(&mut run, (page, true, self.lo / PAGE + page as u64));
                    }
                }
                page += 1;
            }
        } else {
            // A lazy area: the pages of the range that have a place in the block.
            for (&v, &page) in b.lent.range(addr / PAGE..=last / PAGE) {
                let page = page as usize;
                if fr.stored(page) {
                    st.fetch.step_page(fr.key(page), page as u32);
                    if fr.at(page, false).is_null() {
                        add(&mut run, (page, false, v));
                    }
                }
            }
        }
        flush(&mut run);
    }
    // The pages of the direct region in [addr, addr + n) that are lent to a lazy area, named at their lazy addresses: a call that may take the
    // range for a mapping (take) moves each to another page of the block with its contents, which it reads from the source.
    pub(crate) fn name_lent(&self, addr: u64, n: u64) {
        let Some(b) = self.book.as_ref().filter(|_| self.frames.is_some()) else { return };
        let Some(off) = addr.checked_sub(self.lo).filter(|&off| off < self.size) else { return };
        let (first, last) = (off / PAGE, off.saturating_add(n).min(self.size).div_ceil(PAGE));
        let lent: Vec<u64> = b.owner.range(first as u32..last as u32).map(|(_, &v)| v).collect();
        for v in lent {
            if self.frames.as_ref().is_some_and(|fr| fr.h.state().source.fetch.full()) {
                return;
            }
            self.name(v.saturating_mul(PAGE), PAGE);
        }
    }
    // Zeroed frames for the whole pages [addr, addr + n) of the region, whoever holds them: the loader of execve writes through the engine,
    // which needs a frame under every byte it writes. The pages that no mapping has taken afterwards lose theirs again (load_done).
    pub fn load_frames(&mut self, addr: u64, n: u64) -> bool {
        if self.frames.is_none() {
            return true;
        }
        let Some((first, last)) = self.span_pages(addr, n) else { return false };
        (first..last).all(|page| {
            if let Some(b) = self.book.as_mut() {
                b.ever.set(page, true);
            }
            self.fr_frame_in(page, true, self.lo / PAGE + page as u64).is_some()
        })
    }
    pub fn load_done(&mut self, addr: u64, n: u64) {
        let Some((first, last)) = self.span_pages(addr, n).filter(|_| self.frames.is_some()) else { return };
        for page in first..last {
            if !self.book.as_ref().is_some_and(|b| b.own_bit(page)) {
                self.fr_wipe(page);
            }
        }
    }
    // fork_from in the frame form: the books of src, a frame of its own with a copy for every page src has a frame for, and for the pages
    // src has in the source the same block and page numbers. The cost follows the frames and the size of the tables, not what is stored.
    #[allow(unsafe_code)]
    fn fr_fork_from(&mut self, src: &GuestMem) -> Option<()> {
        let (from, sf) = (src.book.as_ref()?, src.frames.as_ref()?);
        if self.size != src.size || self.book.as_ref()?.free != self.size / PAGE {
            return None;
        }
        let b = self.book.as_mut()?;
        let eng = b.eng;
        b.used = from.used.clone();
        b.own = from.own.clone();
        for (i, word) in from.used.words() {
            *b.ever.word_mut(i) |= word;
        }
        (b.free, b.first, b.short, b.fresh) = (from.free, from.first, false, false);
        b.count();
        b.lent = from.lent.clone();
        b.owner = from.owner.clone();
        b.areas = from.areas.clone();
        let fr = self.frames.as_mut()?;
        let h = fr.h;
        let st = &h.state().source;
        fr.block = sf.block;
        fr.stored = sf.stored.clone();
        // A page src has written out is in its block, which src writes over when it writes the page out again: the child takes a copy of
        // its own (below), so here it is not in the source.
        for (s, &w) in fr.stored.iter_mut().zip(&sf.written) {
            *s &= !w;
        }
        // Every stored page counts as in the source until its copy is resident, so that the counts are right wherever this ends.
        st.remembered(fr.stored.iter().map(|w| w.count_ones() as u64).sum());
        let copy = |frame: *mut u8| -> Option<*mut u8> {
            let mine = new_frame(false);
            if mine.is_null() {
                st.fail_memory("page source: no memory for a frame");
                return None;
            }
            // Two frames of the pool, 4096 bytes each.
            unsafe { core::ptr::copy_nonoverlapping(frame as *const u8, mine, PAGE as usize) };
            Some(mine)
        };
        for page in from.ever.pages() {
            let word = sf.table.get(page)?.load(Ordering::Acquire);
            if bare(word).is_null() {
                continue;
            }
            // A copy of a clean frame holds what the source gives too, and is clean, unless the source gives it from the block of src.
            let mine = copy(bare(word))?;
            let clean = if sf.written(page) { 0 } else { word.addr() & CLEAN };
            fr.table.get(page)?.store(mine.map_addr(|a| a | clean), Ordering::Release);
            b.ever.set(page, true);
            st.framed(fr.stored(page));
        }
        let theirs = sf.far.try_borrow().ok()?;
        for (&page, &frame) in theirs.iter() {
            let mine = copy(frame as *mut u8)?;
            let shown = from.owner.get(&page).is_some_and(|&v| Self::show_frame(eng, v, src.shown_prot(v * PAGE), mine));
            if !shown {
                unsafe { pool::put(mine) };
                return None;
            }
            fr.far.get_mut().insert(page, mine as usize);
            st.framed(fr.stored(page as usize));
        }
        // The pages src has written out and has no frame for: each is read from the block of src and written to the block of the child,
        // or, if that write fails, given to the child in a frame. The cost follows the pages written out.
        let mut buf: Option<Vec<u64>> = None;
        let mut done = Some(());
        for (i, &w) in sf.written.iter().enumerate() {
            let mut w = w;
            while w != 0 && done.is_some() {
                let page = i * 64 + w.trailing_zeros() as usize;
                w &= w - 1;
                if !sf.any(page).is_null() {
                    continue;
                }
                let buf = buf.get_or_insert_with(|| st.take_buffer());
                let at = buf.as_mut_ptr() as *mut u8;
                if !st.bring(sf.key(page), page as u32, 1, at) {
                    done = None;
                    break;
                }
                if fr.swap.is_none() {
                    fr.swap = st.take_swap_block();
                }
                if fr.swap.is_some_and(|block| st.write_out(block, page as u32, 1, at)) && fr.mark_written(page) {
                    st.remembered(1);
                    st.swap_framed(false, 1);
                    continue;
                }
                let Some(mine) = copy(at) else {
                    done = None;
                    break;
                };
                let placed = if from.own_bit(page) {
                    fr.table.get(page).map(|p| p.store(mine, Ordering::Release)).is_some()
                } else {
                    from.owner.get(&(page as u32)).is_some_and(|&v| Self::show_frame(eng, v, src.shown_prot(v * PAGE), mine))
                        && fr.far.get_mut().insert(page as u32, mine as usize).is_none()
                };
                if !placed {
                    unsafe { pool::put(mine) };
                    done = None;
                    break;
                }
                st.framed(false);
            }
        }
        if let Some(buf) = buf {
            st.give_buffer(buf);
        }
        if done.is_some() {
            self.share_fork(src);
        }
        done
    }
    // Every frame goes back to the pool and the counts of the run forget this memory (drop). Nothing is taken off a page map.
    #[allow(unsafe_code)]
    fn fr_free_all(&mut self) {
        let (Some(fr), Some(book)) = (self.frames.as_mut(), self.book.as_ref()) else { return };
        let st = &fr.h.state().source;
        for page in book.ever.pages() {
            let Some(p) = fr.table.get_mut(page) else { continue };
            let frame = bare(*p.get_mut());
            if !frame.is_null() {
                unsafe { pool::put(frame) };
                st.unframed(fr.stored(page));
                if fr.written(page) {
                    st.swap_framed(false, 1);
                }
            }
        }
        for (page, frame) in std::mem::take(fr.far.get_mut()) {
            unsafe { pool::put(frame as *mut u8) };
            st.unframed(fr.stored(page as usize));
            if fr.written(page as usize) {
                st.swap_framed(false, 1);
            }
        }
        let mut stored = 0;
        let mut written = 0;
        for (i, _) in book.ever.words() {
            stored += fr.stored.get(i).map_or(0, |w| w.count_ones() as u64);
            written += fr.written.get(i).map_or(0, |w| w.count_ones() as u64);
        }
        st.dropped(stored);
        st.swap_framed(true, written);
        if let Some(block) = fr.swap.take() {
            st.give_swap_block(block);
        }
    }
    // Eviction (linux.h): takes the frames of up to `want` pages that hold what the source gives for them, going on from where the last call
    // stopped and once round the block at most, and passing over the pages for which spare(block, page) is true. A taken page is known by
    // its clean bit (Frames): one that is clean goes without a call of the source, one that is not was stored to and forgets the source. A
    // lent page is read from the source again, neighbours in one call, and compared: one that differs forgets the source, and one whose call
    // fails (ARMU_HOST_FETCH_FIRST too) stays as it is. Returns the pages evicted. No cpu of the process runs: this is called between two steps.
    #[allow(unsafe_code)]
    pub(crate) fn evict(&mut self, want: u64, spare: &dyn Fn(u32, usize) -> bool) -> u64 {
        let (lo, pages) = (self.lo, (self.size / PAGE) as usize);
        let (Some(fr), Some(b)) = (self.frames.as_mut(), self.book.as_ref()) else { return 0 };
        let h = fr.h;
        let st = &h.state().source;
        let eng = b.eng;
        let mut buf: Option<Vec<u64>> = None;
        let swap = st.swapping();
        let (mut page, mut seen, mut evicted) = (fr.hand.min(pages), 0usize, 0u64);
        while seen < pages && evicted < want {
            if page >= pages {
                page = 0;
            }
            // The stored bits, or with swap the pages that are taken or lent, are passed over a word at a time where none is set.
            let word = if swap { b.used.word(page / 64) } else { fr.stored.get(page / 64).copied().unwrap_or(0) };
            let ahead = word >> (page % 64);
            let skip = if ahead == 0 { 64 - page % 64 } else { ahead.trailing_zeros() as usize };
            if skip != 0 {
                let skip = skip.min(pages - page);
                (page, seen) = (page + skip, seen + skip);
                continue;
            }
            if spare(fr.key(page), page) {
                (page, seen) = (page + 1, seen + 1);
                continue;
            }
            if swap {
                if Self::swap_one(fr, b, lo, page) {
                    evicted += 1;
                }
                (page, seen) = (page + 1, seen + 1);
                continue;
            }
            let word = fr.table.get(page).map_or(core::ptr::null_mut(), |p| p.load(Ordering::Acquire));
            if !bare(word).is_null() {
                if word.addr() & CLEAN != 0 {
                    if let Some(p) = fr.table.get(page) {
                        p.store(core::ptr::null_mut(), Ordering::Release);
                    }
                    if !eng.is_null() {
                        unsafe { armuser_core::ffi::armu_code_invalidate(eng, lo.saturating_add(page as u64 * PAGE), PAGE) };
                    }
                    // The table no longer names the frame, and no cpu runs.
                    unsafe { pool::put(bare(word)) };
                    st.unframed(true);
                    st.evicted(1);
                    evicted += 1;
                } else {
                    fr.unmark(page);
                    st.forgotten(true);
                }
                (page, seen) = (page + 1, seen + 1);
                continue;
            }
            // Lent pages: a run of neighbours that are in the source, resident and not spared, compared in one call.
            let most = (crate::source::ARMU_PAGE_SOURCE_COUNT_MAX as u64).min(want - evicted) as usize;
            let mut k = 0usize;
            while k < most && page + k < pages && fr.stored(page + k) && !fr.at(page + k, false).is_null() && (k == 0 || !spare(fr.block, page + k)) {
                // Without swap no page is written out, so every stored page is of fr.block.
                k += 1;
            }
            if k == 0 {
                (page, seen) = (page + 1, seen + 1);
                continue;
            }
            let buf = buf.get_or_insert_with(|| st.take_buffer());
            if st.compare(fr.block, page as u32, k as u32, buf.as_mut_ptr() as *mut u8) {
                for i in 0..k {
                    let at = page + i;
                    let frame = fr.at(at, false);
                    // Page i of the buffer and a frame: 4096 bytes each.
                    if unsafe { same_page(frame, (buf.as_ptr() as *const u8).add(i * PAGE as usize)) } {
                        // The frame of a lazy page leaves the page map, and its decoded code with it.
                        if let Some(&v) = b.owner.get(&(at as u32)) {
                            // Refused: the page stays resident, on the page map, with its frame.
                            if !Self::hide(eng, v.saturating_mul(PAGE), PAGE) {
                                continue;
                            }
                        }
                        fr.far.get_mut().remove(&(at as u32));
                        unsafe { pool::put(frame) };
                        st.unframed(true);
                        st.evicted(1);
                        evicted += 1;
                    } else {
                        fr.unmark(at);
                        st.forgotten(true);
                    }
                }
            }
            (page, seen) = (page + k, seen + k);
        }
        fr.hand = page;
        if let Some(buf) = buf {
            st.give_buffer(buf);
        }
        evicted
    }
    // Eviction with swap (linux.h, "Swap"): the page `page` of the block loses its frame whatever it holds. A clean page that is in the
    // source goes as without swap; any other is written to the block of the process first, unless it is all zeros, which needs no place and
    // reads as zeros afterwards. Returns whether the page lost its frame: not if it has none, the write failed (counted, and the page keeps
    // its bytes) or the page map refused.
    #[allow(unsafe_code)]
    fn swap_one(fr: &mut Frames, b: &Book, lo: u64, page: usize) -> bool {
        let h = fr.h;
        let st = &h.state().source;
        let own = b.own_bit(page);
        let word = if own { fr.table.get(page).map_or(core::ptr::null_mut(), |p| p.load(Ordering::Acquire)) } else { core::ptr::null_mut() };
        let frame = if own { bare(word) } else { fr.at(page, false) };
        if frame.is_null() {
            return false;
        }
        if !(own && word.addr() & CLEAN != 0 && fr.stored(page)) {
            if fr.stored(page) {
                fr.unmark(page);
                st.forgotten(true);
            }
            // The frame is 4096 bytes of the pool, and no cpu runs.
            if !unsafe { zero_page(frame) } {
                if fr.swap.is_none() {
                    fr.swap = st.take_swap_block();
                }
                let Some(block) = fr.swap else { return false };
                if !st.write_out(block, page as u32, 1, frame) || !fr.mark_written(page) {
                    return false;
                }
                st.stored_resident();
            }
        }
        if own {
            if let Some(p) = fr.table.get(page) {
                p.store(core::ptr::null_mut(), Ordering::Release);
            }
            if !b.eng.is_null() {
                // mem.h: a page whose frame is taken away has its decoded code dropped before the next run.
                unsafe { armuser_core::ffi::armu_code_invalidate(b.eng, lo.saturating_add(page as u64 * PAGE), PAGE) };
            }
        } else {
            // The frame of a lazy page leaves the page map, and its decoded code with it. Refused: the page stays resident, and if it was
            // just written out it is in the source too, as a page brought in.
            let shown = b.owner.get(&(page as u32)).is_some_and(|&v| Self::hide(b.eng, v.saturating_mul(PAGE), PAGE));
            if !shown {
                return false;
            }
            fr.far.get_mut().remove(&(page as u32));
        }
        // The table and the page map no longer name the frame.
        unsafe { pool::put(frame) };
        st.unframed(fr.stored(page));
        if fr.written(page) {
            st.swap_framed(false, 1);
        }
        st.evicted(1);
        true
    }
}

fn with_cstr_scratch<T>(max: u64, use_buffer: impl FnOnce(&mut [u8]) -> T) -> T {
    let mut page = [0u8; PAGE as usize];
    use_buffer(&mut page[..max.min(PAGE) as usize])
}

// Why read_cstr failed.
#[derive(Debug, PartialEq, Eq)]
pub enum CStrError {
    Fault,
    TooLong,
}

// A range of guest memory that was checked and that the host reads, for the length of one call of GuestMem::with_span. Only the host-call wrapper can
// turn it into a pointer.
pub struct GuestSpan<'a> {
    ptr: *mut u8,
    len: usize,
    _mem: core::marker::PhantomData<&'a GuestMem>,
}

impl GuestSpan<'_> {
    pub fn len(&self) -> usize {
        self.len
    }
    #[allow(dead_code)] // the pair of len
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    // The pointer and length for a call into the host.
    pub(crate) fn raw(&self) -> (*const u8, usize) {
        (self.ptr, self.len)
    }
    // Copies out.len() bytes from offset off of the span. None if they are not inside it.
    #[allow(unsafe_code)]
    pub fn copy_to(&self, off: usize, out: &mut [u8]) -> Option<()> {
        if off.checked_add(out.len())? > self.len {
            return None;
        }
        unsafe { core::ptr::copy_nonoverlapping(self.ptr.add(off), out.as_mut_ptr(), out.len()) };
        Some(())
    }
}

// A range of guest memory that was checked and that the host fills, for the length of one call of GuestMem::with_span_mut.
pub struct GuestSpanMut<'a> {
    ptr: *mut u8,
    len: usize,
    _mem: core::marker::PhantomData<&'a mut GuestMem>,
}

impl GuestSpanMut<'_> {
    pub fn len(&self) -> usize {
        self.len
    }
    #[allow(dead_code)] // the pair of len
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    pub(crate) fn raw(&self) -> (*mut u8, usize) {
        (self.ptr, self.len)
    }
    // Copies data to offset off of the span. None if it does not fit.
    #[allow(unsafe_code)]
    pub fn copy_from(&self, off: usize, data: &[u8]) -> Option<()> {
        if off.checked_add(data.len())? > self.len {
            return None;
        }
        unsafe { core::ptr::copy_nonoverlapping(data.as_ptr(), self.ptr.add(off), data.len()) };
        Some(())
    }
}

// Harnesses for the Kani verifier (the `rust-proofs` job of `.github/workflows/ci.yml` runs them): no panic and no overflow, no byte read or written outside the region, and a range
// is refused exactly when it does not lie inside. Bound: a region of at most 32 bytes of host memory at any guest address (also one that ends at 2^64),
// buffers of at most 16 bytes, strings of at most 4 bytes. Assumed: usize is 64 bits (the verifier has no other target), and host is valid for size
// bytes, which GuestMem::new asks of its caller.
#[cfg(kani)]
#[allow(unsafe_code)]
mod proofs {
    use super::*;

    // A region over host memory of the harness: lo and size are any, the host bytes any too.
    fn region(host: &mut [u8; 32]) -> GuestMem {
        let (lo, size): (u64, u64) = (kani::any(), kani::any());
        kani::assume(size <= 32);
        unsafe { GuestMem::new(host.as_mut_ptr(), lo, size) }
    }
    fn inside(m: &GuestMem, addr: u64, n: u64) -> bool {
        addr >= m.lo && (addr - m.lo) as u128 + n as u128 <= m.size as u128
    }

    // offset, room and contains, for a region of any size at any address (also one whose end would pass 2^64): an offset returned is that of
    // [addr, addr + n) wholly inside the region, a range that is wholly inside is never refused, and room is the distance to the end.
    #[kani::proof]
    fn offset_lies_in_the_region() {
        let (lo, size, addr, n): (u64, u64, u64, u64) = (kani::any(), kani::any(), kani::any(), kani::any());
        let mem = unsafe { GuestMem::new(core::ptr::null_mut(), lo, size) };
        let ins = inside(&mem, addr, n);
        match mem.offset(addr, n) {
            Some(off) => assert!(ins && off as u64 == addr - lo),
            None => assert!(!ins),
        }
        assert!(mem.contains(addr, n) == ins);
        let room = mem.room(addr, u64::MAX);
        assert!(room == if addr >= lo && addr - lo < size { size - (addr - lo) } else { 0 });
        assert!(n == 0 || (n <= room) == ins);
        kani::cover!(mem.offset(addr, n).is_some() && n > 0);
    }

    // read and write: a non-empty range is served exactly when it lies inside, and then moves exactly its bytes; an empty one is served anywhere.
    #[kani::proof]
    #[kani::unwind(34)]
    fn read_and_write_move_the_range() {
        let mut host: [u8; 32] = kani::any();
        let before = host;
        let mut mem = region(&mut host);
        let (addr, k): (u64, usize) = (kani::any(), kani::any());
        kani::assume(k <= 16);
        let mut buf: [u8; 16] = kani::any();
        let data = buf;
        let off = addr.wrapping_sub(mem.lo) as usize;
        let ins = inside(&mem, addr, k as u64);
        if kani::any() {
            let r = mem.read(addr, &mut buf[..k]);
            assert!(r.is_some() == (k == 0 || ins));
            if r.is_some() && k != 0 {
                for i in 0..k {
                    assert!(buf[i] == before[off + i]);
                }
            }
            drop(r);
        } else {
            let r = mem.write(addr, &data[..k]);
            assert!(r.is_some() == (k == 0 || ins));
            drop(mem);
            for i in 0..32 {
                let written = r.is_some() && k != 0 && i >= off && i < off + k;
                assert!(host[i] == if written { data[i - off] } else { before[i] });
            }
        }
        kani::cover!(ins && k == 16);
        kani::cover!(!ins && k != 0);
    }

    // fill: the n bytes at addr are set, and no other byte of the region changes.
    #[kani::proof]
    #[kani::unwind(34)]
    fn fill_sets_exactly_the_range() {
        let mut host: [u8; 32] = kani::any();
        let before = host;
        let mut mem = region(&mut host);
        let (addr, n): (u64, u64) = (kani::any(), kani::any());
        let byte: u8 = kani::any();
        let off = addr.wrapping_sub(mem.lo) as usize;
        let ins = inside(&mem, addr, n);
        let r = mem.fill(addr, n, byte);
        assert!(r.is_some() == (n == 0 || ins));
        drop(mem);
        for i in 0..32 {
            let written = r.is_some() && n != 0 && i >= off && (i - off) as u64 <= n - 1;
            assert!(host[i] == if written { byte } else { before[i] });
        }
        kani::cover!(ins && n == 32);
    }

    // copy_from: both ranges must lie inside, also when n is 0; then the bytes of the source arrive at addr and the source is unchanged.
    #[kani::proof]
    #[kani::unwind(34)]
    fn copy_from_checks_both_ranges() {
        let (mut a, mut b): ([u8; 32], [u8; 32]) = (kani::any(), kani::any());
        let (a0, b0) = (a, b);
        let mut dst = region(&mut a);
        let src = region(&mut b);
        let (to, from, n): (u64, u64, u64) = (kani::any(), kani::any(), kani::any());
        let (to_off, from_off) = (to.wrapping_sub(dst.lo) as usize, from.wrapping_sub(src.lo) as usize);
        let ok = inside(&dst, to, n) && inside(&src, from, n);
        let r = dst.copy_from(to, &src, from, n);
        assert!(r.is_some() == ok);
        drop(dst);
        drop(src);
        for i in 0..32 {
            let written = r.is_some() && n != 0 && i >= to_off && (i - to_off) as u64 <= n - 1;
            assert!(a[i] == if written { b0[from_off + (i - to_off)] } else { a0[i] });
            assert!(b[i] == b0[i]);
        }
        kani::cover!(r.is_some() && n == 16);
    }

    // read_vec: the range is checked before the buffer is made, so a length that does not fit is None and never an allocation; one that fits is that many bytes.
    #[kani::proof]
    #[kani::unwind(34)]
    fn read_vec_checks_before_it_allocates() {
        let mut host: [u8; 32] = kani::any();
        let mem = region(&mut host);
        let (addr, n): (u64, u64) = (kani::any(), kani::any());
        let ins = inside(&mem, addr, n);
        let off = addr.wrapping_sub(mem.lo) as usize;
        let r = mem.read_vec(addr, n);
        assert!(r.is_some() == (n == 0 || ins));
        if let Some(v) = r {
            assert!(v.len() as u64 == n);
            if n != 0 {
                assert!(v[0] == host[off] && v[n as usize - 1] == host[off + n as usize - 1]);
            }
        }
        kani::cover!(ins && n == 32);
    }

    // read_array and the integer reads: the width asked, from inside, or None.
    #[kani::proof]
    #[kani::unwind(12)]
    fn integer_reads_stay_inside() {
        let mut host: [u8; 32] = kani::any();
        let mem = region(&mut host);
        let addr: u64 = kani::any();
        let off = addr.wrapping_sub(mem.lo) as usize;
        assert!(mem.read_u8(addr).is_some() == inside(&mem, addr, 1));
        assert!(mem.read_u32(addr).is_some() == inside(&mem, addr, 4));
        let r = mem.read_u64(addr);
        assert!(r.is_some() == inside(&mem, addr, 8));
        if let Some(v) = r {
            assert!(
                v.to_le_bytes()
                    == [host[off], host[off + 1], host[off + 2], host[off + 3], host[off + 4], host[off + 5], host[off + 6], host[off + 7]]
            );
        }
        kani::cover!(r.is_some());
    }

    // The string harness admits at most four bytes. Give the same sized, initialized slice to the original reader.
    fn bounded_cstr_scratch<T>(max: u64, use_buffer: impl FnOnce(&mut [u8]) -> T) -> T {
        assert!(max <= 4);
        let mut short = [0u8; 4];
        use_buffer(&mut short[..max as usize])
    }

    #[kani::proof]
    #[kani::unwind(6)]
    fn cstr_scratch_providers_match_for_bounded_strings() {
        let max: u64 = kani::any();
        kani::assume(max <= 4);
        let answer: u64 = kani::any();
        let replacement: [u8; 4] = kani::any();
        let visits = std::cell::Cell::new(0);
        let mut contract = |buf: &mut [u8]| {
            visits.set(visits.get() + 1);
            assert!(buf.len() == max as usize);
            for i in 0..4 {
                if i < buf.len() {
                    assert!(buf[i] == 0);
                    buf[i] = replacement[i];
                }
            }
            for i in 0..4 {
                if i < buf.len() {
                    assert!(buf[i] == replacement[i]);
                }
            }
            answer
        };
        assert!(with_cstr_scratch(max, &mut contract) == answer);
        assert!(visits.get() == 1);
        assert!(bounded_cstr_scratch(max, &mut contract) == answer);
        assert!(visits.get() == 2);
        kani::cover!(max == 0);
        kani::cover!(max == 4);
    }

    // read_cstr: a string it returns ends at a NUL inside the region, is shorter than max and holds no NUL; TooLong only when max bytes passed without a NUL
    // inside the region; Fault only when a byte before the NUL is outside it (or the address passes 2^64).
    #[kani::proof]
    #[kani::unwind(6)]
    // On a large-memory machine, RUSTFLAGS="--cfg armuser_kani_page_scratch" checks the same harness with the production allocation.
    #[cfg_attr(not(armuser_kani_page_scratch), kani::stub(with_cstr_scratch, bounded_cstr_scratch))]
    fn cstr_ends_inside_the_region() {
        let mut host: [u8; 32] = kani::any();
        let mem = region(&mut host);
        let (addr, max): (u64, u64) = (kani::any(), kani::any());
        kani::assume(max <= 4);
        let off = addr.wrapping_sub(mem.lo) as usize;
        match mem.read_cstr(addr, max) {
            Ok(v) => {
                assert!((v.len() as u64) < max && inside(&mem, addr, v.len() as u64 + 1));
                for i in 0..v.len() {
                    assert!(v[i] != 0 && v[i] == host[off + i]);
                }
                assert!(host[off + v.len()] == 0);
                kani::cover!();
            }
            Err(CStrError::TooLong) => {
                assert!(max == 0 || inside(&mem, addr, max));
                for i in 0..max as usize {
                    assert!(host[off + i] != 0);
                }
            }
            Err(CStrError::Fault) => {
                // The window is not wholly readable, because it leaves the region or the address space (a region may claim bytes past 2^64), and every
                // byte before that point is non-zero: a NUL inside the region would have ended the string first.
                let r = mem.room(addr, u64::MAX);
                assert!(max != 0 && (r < max || addr.checked_add(max - 1).is_none()));
                for i in 0..core::cmp::min(r, max) {
                    if addr.checked_add(i).is_some() {
                        assert!(host[off + i as usize] != 0);
                    }
                }
            }
        }
    }

    // with_span and with_span_mut: the span handed to the closure is the n bytes at addr, inside the region, and its copies stay inside the span.
    #[kani::proof]
    #[kani::unwind(34)]
    fn spans_lie_in_the_region() {
        let mut host: [u8; 32] = kani::any();
        let base = host.as_mut_ptr();
        let mut mem = region(&mut host);
        let (addr, n): (u64, u64) = (kani::any(), kani::any());
        let o: usize = kani::any();
        kani::assume(o <= 20);
        let ins = inside(&mem, addr, n);
        let r = mem.with_span(addr, n, |s| {
            let (p, len) = s.raw();
            assert!(len as u64 == n && p == unsafe { base.add(addr.wrapping_sub(mem.lo) as usize) } as *const u8);
            if len != 0 {
                let _ = unsafe { p.read() };
                let _ = unsafe { p.add(len - 1).read() };
            }
            let mut out = [0u8; 8];
            s.copy_to(o, &mut out).is_some() == (o + 8 <= len)
        });
        assert!(r.is_some() == ins);
        let w = mem.with_span_mut(addr, n, |s| {
            let (p, len) = s.raw();
            assert!(len as u64 == n);
            if len != 0 {
                unsafe { p.write(1) };
                unsafe { p.add(len - 1).write(2) };
            }
            (s.copy_from(o, &[0u8; 8]).is_some() == (o + 8 <= len), n)
        });
        assert!(w.is_some() == ins);
        assert!(r.unwrap_or(true) && w.unwrap_or(true));
        kani::cover!(ins && n == 32);
    }

    // filled_pieces, which with_span_mut writes back of a copy of the lazy areas: the pieces are the first filled bytes of the copy (all of it
    // when filled passes its end), in order, each inside one page and at the guest address of its first byte. Bound: a copy of 8 bytes, which
    // may cross one end of a page, so at most two pieces.
    #[kani::proof]
    #[kani::unwind(10)]
    fn a_write_back_is_the_bytes_filled_page_by_page() {
        let copy: [u8; 8] = kani::any();
        let (addr, len, filled): (u64, usize, u64) = (kani::any(), kani::any(), kani::any());
        kani::assume(len <= 8 && addr.checked_add(len as u64).is_some());
        let mut next = 0usize;
        let r = filled_pieces(addr, &copy[..len], filled, |at, piece| {
            assert!(!piece.is_empty() && at == addr + next as u64);
            assert!(at / PAGE == (at + piece.len() as u64 - 1) / PAGE);
            for i in 0..piece.len() {
                assert!(piece[i] == copy[next + i]);
            }
            next += piece.len();
            Some(())
        });
        assert!(r.is_some() && next as u64 == filled.min(len as u64));
        kani::cover!(filled < len as u64 && filled > 0 && addr % PAGE > PAGE - 4);
    }

    #[kani::proof]
    #[kani::unwind(4)]
    fn two_words_share_one_bitmap_chunk() {
        let words: [u64; 2] = kani::any();
        let mut bits = Bits::default();
        for (i, word) in words.into_iter().enumerate() {
            *bits.word_mut(i) = word;
        }
        assert!(bits.0.len() == 1);
        assert!(matches!(bits.0[0], (0, [a, b, 0, 0, 0, 0, 0, 0]) if a == words[0] && b == words[1]));
        kani::cover!(words[0] == u64::MAX && words[1] == 1);
    }

    // Only an unmasked run starting in the first word can need a third lookup, of the first zero word.
    const PAGES: usize = 66;
    const SIZE: u64 = PAGES as u64 * PAGE;
    fn booked(own: [u64; 2]) -> core::mem::ManuallyDrop<GuestMem> {
        let mut book = Book::new(PAGES);
        book.own = Bits(vec![(0, [own[0], own[1], 0, 0, 0, 0, 0, 0])]);
        core::mem::ManuallyDrop::new(GuestMem {
            pieces: BTreeMap::new(),
            piece_frames: None,
            host: core::ptr::null_mut(),
            lo: 0,
            size: SIZE,
            owned: false,
            frames: Default::default(),
            book: Some(Box::new(book)),
        })
    }
    // The bits of the last word that name a page of the block.
    const TAIL: u64 = (1u64 << (PAGES - 64)) - 1;

    // The own bitmap on a block of 66 pages, any bits set: taken holds exactly when every page of the range has its bit, and room is the length of
    // the run of taken pages from addr, cut at most and at the end of the block. Bound: 66 pages. Assumes a range that lies in the block (offset
    // has checked it) of at least one byte.
    #[kani::proof]
    #[kani::unwind(3)]
    fn own_bitmap_decides_taken_and_room() {
        let words = [kani::any(), kani::any::<u64>() & TAIL];
        let bits = u128::from(words[0]) | (u128::from(words[1]) << 64);
        let mem = booked(words);
        let b = mem.book.as_ref().unwrap();
        let (off, n, most): (u64, u64, u64) = (kani::any(), kani::any(), kani::any());
        kani::assume(off < SIZE && n >= 1 && n <= SIZE - off);
        let (fp, lp) = ((off / PAGE) as usize, ((off + n - 1) / PAGE) as usize);
        let mask = (1u128 << (lp + 1)) - (1u128 << fp);
        let all = bits & mask == mask;
        assert!(mem.taken(off as usize, n).is_some() == all);
        let room = mem.room(off, most);
        assert!(room <= most && room <= SIZE - off);
        if room > 0 {
            assert!(mem.taken(off as usize, room).is_some());
        }
        // The run stops only at the cut, the end of the block or a page nobody took.
        if room < most && off + room < SIZE {
            assert!(!b.own_bit(((off + room) / PAGE) as usize));
        }
        kani::cover!(all);
        kani::cover!(!all);
    }

    #[kani::proof]
    #[kani::unwind(4)]
    fn own_run_counts_the_set_bits_in_a_row() {
        let words = [kani::any(), kani::any()];
        let bits = u128::from(words[0]) | (u128::from(words[1]) << 64);
        let mem = booked(words);
        let b = mem.book.as_ref().unwrap();
        let (first, most): (usize, usize) = (kani::any(), kani::any());
        let ones = if first < 128 { (bits >> first).trailing_ones() as usize } else { 0 };
        let run = b.own_run(first, most);
        assert!(run == most.min(ones));
        kani::cover!(first < 64 && run > 64 - first, "a run that crosses from one word into the next");
        kani::cover!(first == 63 && run == 1, "a run that ends with the last bit of a word");
        kani::cover!(first == 64 && run == 64, "a whole word from its first bit");
        kani::cover!(most == 0);
        kani::cover!(first >= 128);
    }

    // A length of zero names no page: taken holds at any offset, also on a page nobody took and at the end of the block, so read, write and fill,
    // which ask direct, serve an empty range there; room with most = 0 is 0. contains is the one that asks for the page an empty range starts on
    // (its contract). Bound: 66 pages, any bits. No assumption beyond an offset inside the block or at its end.
    #[kani::proof]
    #[kani::unwind(3)]
    fn a_zero_length_names_no_page() {
        let mem = booked([kani::any(), kani::any::<u64>() & TAIL]);
        let off: u64 = kani::any();
        kani::assume(off <= SIZE);
        assert!(mem.taken(off as usize, 0).is_some());
        assert!(mem.contains(off, 0) == (off < SIZE && mem.book.as_ref().unwrap().own_bit((off / PAGE) as usize)));
        assert!(mem.direct(off, 0) == Some(Some(off as usize)));
        assert!(mem.room(off, 0) == 0);
        kani::cover!(off < SIZE && !mem.book.as_ref().unwrap().own_bit((off / PAGE) as usize), "on a page nobody took");
    }

    // A range that begins on a taken page and reaches the next page, which nobody took, is refused whole (taken, contains, direct), and room ends at
    // the end of the taken page; from the untaken page room is 0 and one byte is refused. The page is any of the block but its last, so the pair also
    // lies on the two sides of a word of the bitmap (pages 63 and 64). Bound: 66 pages, any other bits. Assumes the two bits as said.
    #[kani::proof]
    #[kani::unwind(3)]
    fn a_range_that_leaves_the_taken_pages_is_refused() {
        let mem = booked([kani::any(), kani::any::<u64>() & TAIL]);
        let b = mem.book.as_ref().unwrap();
        let page: usize = kani::any();
        kani::assume(page < PAGES - 1 && b.own_bit(page) && !b.own_bit(page + 1));
        let (within, n, most): (u64, u64, u64) = (kani::any(), kani::any(), kani::any());
        kani::assume(within < PAGE);
        let off = page as u64 * PAGE + within;
        let left = PAGE - within;
        kani::assume(n > left && n <= SIZE - off);
        assert!(mem.taken(off as usize, n).is_none());
        assert!(!mem.contains(off, n));
        assert!(mem.direct(off, n).is_none());
        assert!(mem.taken(off as usize, left).is_some());
        assert!(mem.room(off, most) == left.min(most));
        let next = (page as u64 + 1) * PAGE + within;
        assert!(mem.room(next, most) == 0);
        assert!(mem.taken(next as usize, 1).is_none() && !mem.contains(next, 1));
        kani::cover!(page == 63, "the taken page is the last of a word, the untaken one the first of the next");
        kani::cover!(page == 0 && within == 0);
        kani::cover!(within == PAGE - 1 && n == 2, "two bytes on the two sides of the page boundary");
    }

    // The last page of the block: a range in it is served exactly when the page is taken, and room from it ends at the end of the block, never
    // past it, also when the bits of the word past the last page are set (they name no page). A range from the page before it to the last byte of
    // the block needs both pages, and room from there ends with the block or with the first of the two that nobody took. Bound: 66 pages, any
    // bits in both words. Assumes a range of at least one byte that starts in one of the last two pages and lies in the block.
    #[kani::proof]
    #[kani::unwind(3)]
    fn the_last_page_ends_the_block() {
        let mem = booked([kani::any(), kani::any()]);
        let b = mem.book.as_ref().unwrap();
        let (within, n, most): (u64, u64, u64) = (kani::any(), kani::any(), kani::any());
        kani::assume(within < PAGE);
        let (before, last) = (b.own_bit(PAGES - 2), b.own_bit(PAGES - 1));
        let off = (PAGES as u64 - 1) * PAGE + within;
        kani::assume(n >= 1 && n <= SIZE - off);
        assert!(mem.taken(off as usize, n).is_some() == last);
        assert!(mem.contains(off, n) == last);
        assert!(mem.room(off, most) == if last { (SIZE - off).min(most) } else { 0 });
        let off = (PAGES as u64 - 2) * PAGE + within;
        assert!(mem.taken(off as usize, SIZE - off).is_some() == (before && last));
        assert!(
            mem.room(off, most)
                == if before && last {
                    (SIZE - off).min(most)
                } else if before {
                    (PAGE - within).min(most)
                } else {
                    0
                }
        );
        kani::cover!(last && b.own_bit(PAGES), "the bit past the last page is set");
        kani::cover!(within == PAGE - 1 && n == 1 && last, "the last byte of the block");
    }

    // piece_of, which bounds every copy between guest memory and a frame (fr_read, fr_write, fr_fill): for any range that does not pass 2^64
    // and any point in it, the piece is not empty, stays inside its page and inside the range, and is the page of that point.
    #[kani::proof]
    fn a_piece_stays_inside_its_page_and_its_range() {
        let (addr, n, done): (u64, u64, u64) = (kani::any(), kani::any(), kani::any());
        kani::assume(addr.checked_add(n).is_some() && done < n);
        let (v, within, len) = piece_of(addr, done, n);
        assert!(len >= 1 && within as u64 + len as u64 <= PAGE && done + len as u64 <= n);
        assert!(v == (addr + done) / PAGE && within as u64 == (addr + done) % PAGE);
        // The piece ends at the end of its page or at the end of the range.
        assert!(within as u64 + len as u64 == PAGE || done + len as u64 == n);
        kani::cover!(within as u64 + len as u64 == PAGE && done + (len as u64) < n, "a piece that ends at its page");
        kani::cover!(addr + n == u64::MAX, "a range at the top of the address space");
    }

    // same_page reads the 4096 bytes of each frame and no more, and answers whether they are equal. Assumed: both point at 4096 readable bytes,
    // which a frame of the pool and a page of the buffer of a comparison are.
    #[kani::proof]
    #[kani::unwind(513)]
    fn same_page_compares_the_whole_page() {
        let a: [u8; 4096] = kani::any();
        let mut b = a;
        let (at, byte): (usize, u8) = (kani::any(), kani::any());
        kani::assume(at < 4096);
        b[at] = byte;
        assert!(unsafe { same_page(a.as_ptr(), b.as_ptr()) } == (a[at] == byte));
        kani::cover!(a[at] != byte);
    }

    // The pool of the plain module (pieces::Pieces), at a scale the verifier walks: frames of 16 bytes, pieces of two frames, and memory for
    // two pieces, which grow gives one at a time and then no more. Bound: six operations, each a get, of zeros or not, or a put of a frame the
    // guest holds. Then: a frame is handed out to one holder at a time, inside the memory, aligned; a frame of zeros is zeros whatever was
    // written to it before; and get answers null only when every frame is held, so that no frame is lost. Assumed: what grow gives is zeros
    // nothing else uses, aligned to a frame, as memory_grow gives it.
    #[kani::proof]
    #[kani::unwind(17)]
    fn the_pool_hands_out_each_frame_to_one_holder() {
        const FRAME: usize = 16;
        const PIECE: usize = 32;
        #[repr(align(16))]
        struct Memory([u8; 64]);
        let mut memory = Memory([0; 64]);
        let base = memory.0.as_mut_ptr();
        let mut grown = 0usize;
        let mut pool = pieces::Pieces::<FRAME, PIECE>::new();
        let mut held = [0usize; 4]; // the frames the guest holds, 0 for none
        for _ in 0..6 {
            if kani::any() {
                let zeroed: bool = kani::any();
                let grow = || {
                    (grown < 2).then(|| {
                        grown += 1;
                        base as usize + (grown - 1) * PIECE
                    })
                };
                let p = unsafe { pool.get(zeroed, grow) } as usize;
                if p == 0 {
                    assert!(held.iter().all(|&h| h != 0));
                    continue;
                }
                assert!(p >= base as usize && p + FRAME <= base as usize + 64 && (p - base as usize) % FRAME == 0);
                assert!(held.iter().all(|&h| h != p));
                for i in 0..FRAME {
                    let x = unsafe { base.add(p - base as usize + i).read() };
                    assert!(!zeroed || x == 0);
                }
                // The holder writes what it likes.
                unsafe { core::ptr::write_bytes(p as *mut u8, kani::any(), FRAME) };
                let Some(slot) = held.iter().position(|&h| h == 0) else { panic!("more frames held than there are") };
                held[slot] = p;
            } else {
                let slot: usize = kani::any();
                kani::assume(slot < 4 && held[slot] != 0);
                unsafe { pool.put(held[slot] as *mut u8) };
                held[slot] = 0;
            }
        }
        kani::cover!(held.iter().all(|&h| h != 0), "every frame held");
    }
}

// The core engine, one cpu and its register file, behind safe methods. eng, cpu and st come from armu_engine_new, armu_cpu_new and armu_cpu_state_ptr and stay
// valid until the owner frees them.
// A cpu that a worker of the board runs (board.rs, armu_linux_worker_run). The board gives it to one worker at a time and asks it to stop only while
// that worker has it; the process frees it only after the board has stopped every worker (ArmuLinux::exit, workers.rs).
#[derive(Clone, Copy)]
pub(crate) struct Lent(*mut armuser_core::ffi::RawCpu);

// SAFETY: cpu.h lets any thread run a cpu, one thread at a time, and any thread ask it to stop; the board hands the cpu to one worker at a time.
#[allow(unsafe_code)]
unsafe impl Send for Lent {}

#[allow(unsafe_code)]
impl crate::board::Cpu for Lent {
    fn run(&self, budget: u64) -> crate::board::Ended {
        let mut ev = armuser_core::ffi::RawEvent::default();
        // SAFETY: a live cpu of the run (Lent), which the board lets this thread alone run.
        let r = unsafe { armuser_core::ffi::armu_cpu_run(self.0, budget, 0, &mut ev) };
        crate::board::Ended::of(r, &ev)
    }
    fn request_stop(&self) {
        // SAFETY: a live cpu of the run (Lent); the call may come from any thread (cpu.h).
        unsafe { armuser_core::ffi::armu_cpu_request_stop(self.0) };
    }
}

#[derive(Clone, Copy)]
pub struct Core {
    eng: *mut armuser_core::ffi::RawEngine,
    cpu: *mut armuser_core::ffi::RawCpu,
    st: *mut armuser_core::CpuState,
}

#[allow(unsafe_code)]
impl Core {
    pub unsafe fn new(eng: *mut armuser_core::ffi::RawEngine, cpu: *mut armuser_core::ffi::RawCpu, st: *mut armuser_core::CpuState) -> Core {
        Core { eng, cpu, st }
    }
    // AT_HWCAP and AT_HWCAP2 for the features of the engine: armu_engine_hwcaps, the one source of them.
    pub fn hwcaps(&self) -> (u64, u64) {
        let mut words = [0u64; 2];
        unsafe { armuser_core::ffi::armu_engine_hwcaps(self.eng, words.as_mut_ptr(), words.len()) };
        (words[0], words[1])
    }
    // The loader's write access to the engine's memory.
    pub fn elf_mem(&self) -> armuser_elf::EngineMem {
        unsafe { armuser_elf::EngineMem::new(self.eng) }
    }
    // The register file itself, for the embedder that answers a host call of the thread in place (linux.h, armu_linux_hostcall_state_ptr).
    pub fn state_ptr(&self) -> *mut armuser_core::CpuState {
        self.st
    }
    // The registers, to read while the cpu does not run, which is whenever the layer looks at them: between two steps.
    #[allow(unsafe_code)]
    pub fn state(&self) -> &armuser_core::CpuState {
        unsafe { &*self.st }
    }
    pub fn x(&self, i: usize) -> u64 {
        unsafe { (*self.st).x.get(i).copied().unwrap_or(0) }
    }
    pub fn set_x(&self, i: usize, v: u64) {
        unsafe {
            if let Some(r) = (*self.st).x.get_mut(i) {
                *r = v;
            }
        }
    }
    pub fn pc(&self) -> u64 {
        #[cfg(feature = "aarch32")]
        if let Some(s) = self.arm() {
            return s.r[15].into();
        }
        unsafe { (*self.st).pc }
    }
    pub fn set_pc(&self, v: u64) {
        unsafe { (*self.st).pc = v }
    }
    pub fn set_sp(&self, v: u64) {
        self.set_x(31, v)
    }
    // TPIDR_EL0, the thread pointer.
    pub fn set_tpidr(&self, v: u64) {
        unsafe { (*self.st).tpidr_el0 = v }
    }
    // The engine of the cpu, for the memory that shows its pages on the page map of that engine.
    pub(crate) fn engine(&self) -> *mut armuser_core::ffi::RawEngine {
        self.eng
    }
    // The cpu, for a worker to run (board.rs): the stepping thread reads and writes nothing of it until the worker hands it back.
    pub(crate) fn lend(&self) -> Lent {
        Lent(self.cpu)
    }
    // Whether both name the same cpu.
    pub fn same(&self, other: &Core) -> bool {
        self.cpu == other.cpu
    }
    // Run for about budget instructions, or for exactly that many with ARMU_RUN_EXACT. Err is the ARMU_ERR_* code.
    pub fn run(&self, budget: u64, exact: bool) -> Result<armuser_core::ffi::RawEvent, i32> {
        let mut ev = armuser_core::ffi::RawEvent::default();
        let flags = if exact { armuser_core::ffi::ARMU_RUN_EXACT } else { 0 };
        let r = unsafe { armuser_core::ffi::armu_cpu_run(self.cpu, budget, flags, &mut ev) };
        if r == armuser_core::ffi::ARMU_OK {
            Ok(ev)
        } else {
            Err(r)
        }
    }
    pub fn event_text(&self) -> String {
        let mut buf = [0u8; 128];
        unsafe { armuser_core::ffi::armu_event_text(self.cpu, buf.as_mut_ptr(), buf.len()) };
        let n = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        String::from_utf8_lossy(buf.get(..n).unwrap_or(&[])).into_owned()
    }
    pub fn invalidate(&self, addr: u64, n: u64) {
        unsafe { armuser_core::ffi::armu_code_invalidate(self.eng, addr, n) };
    }
    // The bytes the engine holds for decoded code (armu_code_cache_bytes of mem.h).
    pub fn code_cache_bytes(&self) -> u64 {
        unsafe { armuser_core::ffi::armu_code_cache_bytes(self.eng) }
    }
    // Forgets the exclusive monitor, as a kernel does when another thread gets the cpu.
    pub fn clear_exclusive(&self) {
        unsafe { armuser_core::ffi::armu_cpu_clear_exclusive(self.cpu) };
    }
    // The register file as a new program finds it: every register zero, and no exclusive monitor.
    pub fn reset(&self) {
        #[cfg(feature = "aarch32")]
        if self.st.is_null() {
            self.restore_arm(Default::default());
            return;
        }
        unsafe {
            core::ptr::write_bytes(self.st, 0, 1);
            armuser_core::ffi::armu_cpu_clear_exclusive(self.cpu);
        }
    }
    // The registers a signal frame keeps: x0 to x30 and sp, pc, the flags, and the floating-point registers with their status and control.
    pub fn frame_registers(&self) -> FrameRegisters {
        unsafe {
            FrameRegisters {
                xs: (*self.st).x,
                pc: (*self.st).pc,
                pstate: (*self.st).pstate,
                fpsr: (*self.st).fpsr,
                fpcr: (*self.st).fpcr,
                v: (*self.st).v,
            }
        }
    }
    pub fn set_frame_registers(&self, r: &FrameRegisters) {
        unsafe {
            (*self.st).x = r.xs;
            (*self.st).pc = r.pc;
            (*self.st).pstate = r.pstate;
            (*self.st).fpsr = r.fpsr;
            (*self.st).fpcr = r.fpcr;
            (*self.st).v = r.v;
            armuser_core::ffi::armu_cpu_clear_exclusive(self.cpu);
        }
    }
    // Whether a cpu of the engine can hold the registers, as a run asks before it starts (cpu.h).
    pub fn holds(&self, st: &armuser_core::CpuState) -> bool {
        let mut features = 0u64;
        let r = unsafe { armuser_core::ffi::armu_engine_features(self.eng, &mut features, 1) };
        r == armuser_core::ffi::ARMU_OK && armuser_core::__private::run::state_defined(features, st)
    }
    // Sets every register, as a run started from a core file does (resume.rs), and clears the exclusive monitor.
    pub fn set_state(&self, from: &armuser_core::CpuState) {
        unsafe {
            core::ptr::copy_nonoverlapping(from, self.st, 1);
            armuser_core::ffi::armu_cpu_clear_exclusive(self.cpu);
        }
    }
    // Copies the whole register file of from. The exclusive monitor is not part of it and stays clear.
    pub fn copy_registers(&self, from: &Core) {
        #[cfg(feature = "aarch32")]
        if let Some(s) = from.arm() {
            self.restore_arm(s);
            return;
        }
        unsafe {
            if self.st != from.st {
                core::ptr::copy_nonoverlapping(from.st, self.st, 1);
            }
            armuser_core::ffi::armu_cpu_clear_exclusive(self.cpu);
        }
    }
}

pub struct FrameRegisters {
    pub xs: [u64; 32], // xs[31] is sp
    pub pc: u64,
    pub pstate: u32,
    pub fpsr: u32,
    pub fpcr: u32,
    pub v: [[u8; 16]; 32],
}

// An engine over one guest memory as its direct region, with the cpus of its threads, which it owns and frees; its owner keeps the memory longer.
pub struct Machine {
    core: Core,
    extra: Vec<Core>,                // the cpus of new_cpu that free_cpu has not taken back
    pub(crate) jit: crate::jit::Tie, // the run whose counters of compiled code get those of the engine when it goes (jit.rs)
}

#[allow(unsafe_code)]
impl Machine {
    // hostcall_region_size is armu_linux_config.hostcall_region_size: the region lies where the lazy areas end, so no page of the memory is in it.
    // Err is the ARMU_ERR_* code.
    pub fn new(
        mem: &mut GuestMem,
        code_chunk_insns: u32,
        hostcall_region_size: u64,
        #[cfg(feature = "aarch32")] original: Option<&GuestMem>,
    ) -> Result<Machine, i32> {
        use armuser_core::ffi::RawConfig as Config;
        use armuser_core::ffi::{ARMU_FRAMES_CLEAN_BIT, ARMU_OK, ARMU_PROT_R, ARMU_PROT_W, ARMU_PROT_X};
        let mut eng: *mut armuser_core::ffi::RawEngine = core::ptr::null_mut();
        let mut cpu: *mut armuser_core::ffi::RawCpu = core::ptr::null_mut();
        let mut cc = Config::default();
        cc.code_chunk_insns = code_chunk_insns;
        unsafe {
            let mut r = crate::arm_only!(original.unwrap_or(mem).create_engine(&cc, &mut eng), armuser_core::ffi::armu_engine_new(&cc, &mut eng));
            // With first touches recorded the pages go on the page map one by one when they are touched (GuestMem::expose), so there is no direct region.
            // A memory of frames has a frame region in its place: the table is the memory's and lives longer than the engine.
            if let Some(fr) = mem.frames.as_ref().filter(|_| r == ARMU_OK) {
                r = armuser_core::ffi::armu_mem_map_frames(
                    eng,
                    mem.lo,
                    mem.size,
                    fr.table.as_ptr() as *const *mut core::ffi::c_void,
                    ARMU_PROT_R | ARMU_PROT_W | ARMU_PROT_X | ARMU_FRAMES_CLEAN_BIT,
                );
            } else if r == ARMU_OK && !mem.recording() && mem.pieced() && mem.size <= u64::from(u32::MAX) {
                let pages = mem.size as usize / PAGE as usize;
                if mem.piece_frames.is_none() {
                    mem.piece_frames = PieceTable::new(pages);
                }
                if let Some(table) = &mem.piece_frames {
                    r = armuser_core::__private::map_fixed_frames(eng, mem.lo, mem.size, table.frames());
                    if r == armuser_core::ffi::ARMU_ERR_NOMEM {
                        mem.piece_frames = None;
                        r = ARMU_OK;
                    }
                }
            } else if r == ARMU_OK && !mem.recording() && !mem.pieced() {
                r = armuser_core::ffi::armu_mem_map_direct(
                    eng,
                    mem.lo,
                    mem.size,
                    mem.host as *mut core::ffi::c_void,
                    ARMU_PROT_R | ARMU_PROT_W | ARMU_PROT_X,
                );
            }
            if r == ARMU_OK && hostcall_region_size != 0 {
                let lo = crate::arm_only!(if original.unwrap_or(mem).is_arm() { crate::a32::HOSTCALL_LO } else { LAZY_HI }, LAZY_HI);
                r = armuser_core::ffi::armu_engine_set_hostcall_region(eng, lo, hostcall_region_size);
            }
            if r == ARMU_OK {
                r = armuser_core::ffi::armu_cpu_new(eng, &mut cpu);
            }
            if r != ARMU_OK {
                if !eng.is_null() {
                    armuser_core::ffi::armu_engine_free(eng);
                }
                return Err(r);
            }
            mem.attach(eng);
            Ok(Machine { core: Core::new(eng, cpu, armuser_core::ffi::armu_cpu_state_ptr(cpu)), extra: Vec::new(), jit: crate::jit::Tie::NONE })
        }
    }
    // One more cpu on the engine, for a thread: zeroed registers, the same memory and decoded code. Err is the ARMU_ERR_* code.
    pub fn new_cpu(&mut self) -> Result<Core, i32> {
        let mut cpu: *mut armuser_core::ffi::RawCpu = core::ptr::null_mut();
        unsafe {
            let r = armuser_core::ffi::armu_cpu_new(self.core.eng, &mut cpu);
            if r != armuser_core::ffi::ARMU_OK {
                return Err(r);
            }
            let core = Core::new(self.core.eng, cpu, armuser_core::ffi::armu_cpu_state_ptr(cpu));
            self.extra.push(core);
            Ok(core)
        }
    }
    // Frees a cpu of new_cpu. The first cpu stays until the machine goes, and a cpu this machine did not make is left alone.
    pub fn free_cpu(&mut self, core: Core) {
        if let Some(at) = self.extra.iter().position(|c| c.same(&core)) {
            self.extra.swap_remove(at);
            unsafe { armuser_core::ffi::armu_cpu_free(core.cpu) };
        }
    }
    pub fn core(&self) -> Core {
        self.core
    }
    // The handles a C caller reads from armu_linux.
    pub fn handles(&self) -> (*mut armuser_core::ffi::RawEngine, *mut armuser_core::ffi::RawCpu, *mut armuser_core::CpuState) {
        (self.core.eng, self.core.cpu, self.core.st)
    }
}

impl Drop for Machine {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        unsafe {
            for c in self.extra.drain(..) {
                armuser_core::ffi::armu_cpu_free(c.cpu);
            }
            armuser_core::ffi::armu_cpu_free(self.core.cpu);
            armuser_core::ffi::armu_engine_free(crate::jit::gone(self.core.eng, self.jit));
        }
    }
}

pub fn strerror(code: i32) -> String {
    let p = armuser_core::ffi::armu_strerror(code);
    #[allow(unsafe_code)]
    unsafe {
        std::ffi::CStr::from_ptr(p as *const std::ffi::c_char).to_string_lossy().into_owned()
    }
}

#[cfg(feature = "aarch32")]
mod a32;
mod guards;
mod shared;
#[cfg(feature = "aarch32")]
use a32::Backing;
pub(crate) use shared::Frame;
#[cfg(not(feature = "aarch32"))]
type Backing = Option<Box<Frames>>;

#[cfg(test)]
mod book_tests {
    use super::*;

    #[test]
    fn untouched_words_need_no_storage() {
        let pages = (1536 << 20) / PAGE as usize;
        let mut book = Book::new(pages);
        assert!(book.own.0.is_empty());
        book.set_own(pages - 1, true);
        assert_eq!(book.own.0.len(), 1);
        assert!(book.own_bit(pages - 1));
        assert!(!book.own_bit(0));
    }
}
