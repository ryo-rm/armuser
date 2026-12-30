use super::{range::within_page, ByteRange, GuestAddr, WriteMode, PAGE_BYTES};
use crate::host::Host;
use crate::report::{PROT_READ, PROT_WRITE};
use alloc::collections::BTreeMap;
use armuser_core::ffi::{RawEngine, ARMU_OK};
use armuser_linux_logic::{errno::Errno, io::byte_count};
use core::cell::RefCell;
use core::sync::atomic::{AtomicPtr, Ordering};

pub(super) const PAGE: u64 = 4096;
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

// Emscripten allocates pieces through its heap so growth updates the runtime's memory views.
const EM_HEAP: bool = cfg!(all(target_arch = "wasm32", target_os = "emscripten"));
const PIECED: bool = EM_HEAP || cfg!(all(target_family = "wasm", target_os = "unknown"));

pub struct GuestMem {
    pieces: BTreeMap<usize, *mut u8>,
    piece_frames: Option<PieceTable>,
    host: *mut u8,
    lo: u64,
    size: u64,
    owned: bool,
    // Backing for direct or page-source memory. With a page source, host is null and nothing reads it.
    pub(super) frames: Backing,
    // Who holds each page of the block, and the lazy areas. None for a region alone (GuestMem::new): nothing outside it is memory.
    pub(super) book: Option<Box<Book>>,
}

// Taken and lent pages both count against the block budget.
pub(super) struct Book {
    #[cfg(feature = "aarch32")]
    pub(super) rights: Vec<core::sync::atomic::AtomicU8>,
    pages: usize,
    pub(super) eng: *mut RawEngine, // the engine whose page map shows the lent pages; null until Machine::new
    used: Bits,
    own: Bits,
    ever: Bits,
    free: u64,                                // pages whose bit is clear
    peak: u64,                                // the most pages that were in use at a time
    first: usize,                             // no word of used below this index has a clear bit
    pub(super) lent: BTreeMap<u64, u32>,      // the page number (address / 4096) of a page of a lazy area that has memory -> its page of the block
    owner: BTreeMap<u32, u64>,                // the same pairs the other way round
    areas: Vec<(u64, u64)>,                   // the lazy areas [first, second), sorted by address, disjoint, neighbours joined
    pub(super) short: bool,                   // a first touch ran out of guest pages or host memory
    pub(super) shares: crate::shared::Shares, // the ranges of the lazy areas that show a shared object (guest/shared.rs)
    pub(super) guards: guards::Guards,
    #[cfg(armuser_sched_trace)]
    pub(super) space: u32, // the number of this memory in the record of the shared objects (share_log.rs), 0 before its first record
    fresh: bool,
    paged: bool, // every mapping uses the page map
    // Recording of first touches (linux.h, "First touch"). Off, and then the fields below stay empty and cost nothing.
    pub(super) record: bool,
    shown: Bits,
    shown_pages: u64,
    peak_held: u64,                      // the most pages that had memory (shown or lent) at a time
    pub(super) touched: Vec<(u64, u64)>, // the runs [address, pages) that got memory since take_touched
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

#[derive(Clone, Copy, Eq, PartialEq)]
enum Bit {
    Set,
    Clear,
}
#[derive(Clone, Copy, Eq, PartialEq)]
enum Init {
    Zero,
    Overwrite,
}
#[derive(Clone, Copy, Eq, PartialEq)]
enum Place {
    Direct,
    Lent,
}
enum PieceUse<'a> {
    Access,
    Switch(&'a mut Vec<usize>),
}
#[derive(Clone, Copy, Eq, PartialEq)]
enum FrameState {
    Clean,
    Dirty,
}

// Page and block offsets are bounded by the allocation. Guest lengths are checked before indexing.
fn host_index(n: impl TryInto<usize>) -> usize {
    n.try_into().unwrap_or(usize::MAX)
}
// Block construction rejects more than u32::MAX pages.
fn page_number(page: usize) -> u32 {
    u32::try_from(page).unwrap_or(u32::MAX)
}
use crate::source::{PageBatch, Residency, Storage, PAGE_BATCH};
impl Drop for GuestMem {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // The frames go back to the pool. The engine that read the table is gone (Proc keeps the machine before the memory), so nothing is
        // taken off a page map and no decoded code is dropped here.
        if self.frames.is_some() {
            self.fr_free_all();
        }
        self.share_drop();
        // All engines have detached. Return each owned allocation with its original length.
        if self.pieced() {
            for (&start, &host) in &self.pieces {
                unsafe { blocks::put(host, self.piece(start).len()) };
            }
        } else if self.owned {
            unsafe { blocks::put(self.host, host_index(self.size)) };
        }
    }
}

impl GuestMem {
    #[allow(unsafe_code)]
    pub fn alloc(lo: u64, size: u64) -> Option<GuestMem> {
        let bytes = usize::try_from(size).ok().filter(|_| size.is_multiple_of(PAGE) && size != 0)?;
        let pages = bytes / PAGE_BYTES;
        if u32::try_from(pages).is_err() {
            return None;
        }
        let pieced = PIECED;
        #[cfg(test)]
        let pieced = pieced || refused::PIECES.get().is_some();
        let host = if pieced {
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
        self.owned && (PIECED || cfg!(test) && self.host.is_null())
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
pub(super) struct Frames {
    h: Host,
    block: u32,                         // the block of the source the stored pages are pages of: a child of a fork has its parent's
    table: Vec<AtomicPtr<u8>>,          // one pointer per page of the region: the frame of a taken page, null while it has none
    far: RefCell<BTreeMap<u32, usize>>, // the frames of the lent pages: page of the block -> the address of its frame
    stored: Vec<u64>,                   // one bit per page of the block
    hand: usize,                        // where the last eviction stopped: the next one goes on from there
    written: Vec<u64>,                  // one bit per page of the block, empty until the first page is written out
    swap: Option<u32>,                  // the block the process writes to (Swap)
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
    let len = PAGE.saturating_sub(within).min(n.wrapping_sub(done));
    (at / PAGE, host_index(within), host_index(len))
}

// Whether two frames hold the same bytes. Both are aligned to 4096 bytes (pool) or to 8 (the buffer of the comparison is a Vec of u64).
#[allow(unsafe_code)]
unsafe fn same_page(a: *const u8, b: *const u8) -> bool {
    let (a, b) = (a.cast::<u64>(), b.cast::<u64>());
    let mut diff = 0u64;
    for i in 0..(PAGE_BYTES / 8) {
        diff |= a.add(i).read_unaligned() ^ b.add(i).read_unaligned();
    }
    diff == 0
}

// Whether a frame holds zeros only. It is aligned to 4096 bytes (pool).
#[allow(unsafe_code)]
unsafe fn zero_page(a: *const u8) -> bool {
    let a = a.cast::<u64>();
    let mut any = 0u64;
    for i in 0..(PAGE_BYTES / 8) {
        any |= a.add(i).read();
    }
    any == 0
}

#[cfg(feature = "aarch32")]
use super::a32::{self, Backing};
use super::{guards, shared};
pub(crate) use shared::Frame;
#[cfg(not(feature = "aarch32"))]
type Backing = Option<Box<Frames>>;

mod access;
mod allocation;
mod block;
mod book;
mod cpu;
mod evict;
mod fork;
mod frame_bytes;
mod frames;
mod lazy;
mod machine;
mod pages;
mod prefetch;
mod record;
mod reserve;
mod resident;
mod span;
mod transfer;

pub use access::CStrError;
#[cfg(all(target_family = "wasm", target_os = "unknown"))]
pub(crate) use allocation::blocks;
#[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
use allocation::blocks;
use allocation::{new_frame, pool, refused, PieceTable};
use book::{word_mask, Bits};
pub use cpu::Core;
#[cfg(feature = "aarch32")]
pub use cpu::FrameRegisters;
pub(crate) use cpu::{Budget, Lent};
#[cfg(test)]
use machine::LayoutMode;
pub use machine::{strerror, Machine};
#[cfg(kani)]
use pages::lazy_floor;
pub use span::{GuestSpan, GuestSpanMut};
#[cfg(kani)]
use {access::with_cstr_scratch, allocation::pieces, span::filled_pieces};
// Harnesses for the Kani verifier (the `rust-proofs` job of `.github/workflows/ci.yml` runs them): no panic and no overflow, no byte read or written outside the region, and a range
// is refused exactly when it does not lie inside. Bound: a region of at most 32 bytes of host memory at any guest address (also one that ends at 2^64),
// buffers of at most 16 bytes, strings of at most 4 bytes. Assumed: usize is 64 bits (the verifier has no other target), and host is valid for size
// bytes, which GuestMem::new asks of its caller.
#[cfg(kani)]
#[allow(unsafe_code)]
mod page_proofs;
#[cfg(kani)]
#[allow(unsafe_code)]
mod proofs;
#[cfg(test)]
mod tests;
