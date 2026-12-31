// The page source of a run (linux.h, "Compact snapshot and the page source"): the entry points through which a run copies the guest pages
// out, gives the function that brings them back, bounds what is resident and reads the counts. Off unless armu_linux_set_page_source is called, and
// then nothing here runs and no process has state for it.
//
// What the rest of the layer and the embedder's allocator rely on, beside what linux.h says:
//   - after armu_linux_set_page_source returns ARMU_OK the layer holds no address of memory it took outside the Rust allocator: the blocks of the
//     processes went back and, in the plain WebAssembly module, the list of spare blocks of guest.rs is empty, because that memory is not part of
//     a compact snapshot and a restored instance does not have it;
//   - at that moment no frame exists (every page that holds something is in the source), so the memory frames are taken from begins empty in
//     the restored instance; frames are taken as guest.rs takes blocks, not from the Rust allocator, whose memory is what a compact snapshot keeps;
//   - the engines of the old form are freed inside the call, so that no block of decoded code is alive when it returns.
//
// The pages themselves are kept by guest.rs (Frames). Here are the state of the run, which every memory of frames reaches through the host
// state, the four entry points, and the two places where the run loop looks at the source: a failure, which stops the run, and the resident
// limit, which evicts.
use crate::guest::{GuestMem, Machine};
use crate::inbound::Inbound;
use crate::{shared_of, ArmuLinux, Proc, PAGE};
use armuser_core::ffi::{ARMU_ERR_ARG, ARMU_ERR_BUSY, ARMU_ERR_NOMEM, ARMU_ERR_STATE, ARMU_ERR_UNIMPL, ARMU_OK};
use core::cell::{Cell, RefCell};
use core::ffi::c_void;

use crate::guest::PAGE_BYTES;
use armuser_linux_logic::io::byte_count;
mod eviction;
mod ffi;
mod pages;
pub(crate) use eviction::End;
pub use ffi::*;
pub(crate) use pages::{staging_bytes, PageBatch};
pub(crate) const PAGE_BATCH: usize = 16;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Storage {
    Stored,
    Private,
}
#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Residency {
    Resident,
    Away,
}
/// The most pages one call of a page source is asked for (`ARMU_PAGE_SOURCE_COUNT_MAX`).
pub const ARMU_PAGE_SOURCE_COUNT_MAX: u32 = 16;

/// The page source of a run (`armu_page_source_fn`): writes the pages `[page, page + count)` of the block to `dst` and returns `ARMU_OK`.
pub type ArmuPageSourceFn = unsafe extern "C" fn(user: *mut c_void, block: u32, page: u32, count: u32, dst: *mut c_void) -> i32;

/// What the page source of a run has done (`armu_page_source_totals`).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct ArmuPageSourceTotals {
    /// The blocks the source serves; 0 for a run without a page source, and then every other member is 0.
    pub blocks: u64,
    /// The bytes of the guest pages of all processes that have a frame now.
    pub resident_bytes: u64,
    /// The most `resident_bytes` was at a time.
    pub resident_peak_bytes: u64,
    /// The resident limit of `armu_linux_set_resident_limit`; 0 is none.
    pub resident_limit_bytes: u64,
    /// The bytes of the pages that are in the source now and have no frame.
    pub source_bytes: u64,
    /// The pages the source wrote into a frame for the guest.
    pub pages_brought_in: u64,
    /// The pages whose frame was taken away again.
    pub pages_evicted: u64,
    /// The calls of the source.
    pub source_calls: u64,
    /// The evictions that ended with more pages resident than the limit, because the rest had been stored to or were needed by the step.
    pub evictions_above_limit: u64,
    /// The part of `source_bytes` that the layer wrote out through `armu_swap_out_fn`.
    pub swap_bytes: u64,
    /// The pages `armu_swap_out_fn` took.
    pub pages_swapped_out: u64,
    /// The calls of `armu_swap_out_fn` that failed.
    pub swap_out_failures: u64,
    /// Zero; the place of later counters.
    pub reserved: [u64; 4],
}

const _: () = assert!(core::mem::size_of::<ArmuPageSourceTotals>() == 128);

/// The place a run gives a run to write pages to (`armu_swap_out_fn`): takes the pages `[page, page + count)` of the block from `src`
/// and returns `ARMU_OK`.
pub type ArmuSwapOutFn = unsafe extern "C" fn(user: *mut c_void, block: u32, page: u32, count: u32, src: *const c_void) -> i32;

pub(crate) enum Callback<'a> {
    Pages { block: u32, page: u32, count: u32, dst: &'a mut [core::mem::MaybeUninit<u8>] },
    SwapOut { block: u32, page: u32, count: u32, src: &'a [u8] },
    Program { read: crate::program::ArmuProgramReadFn, user: *mut c_void, offset: u64, dst: &'a mut [u8] },
    CoreFile { file: &'a mut armuser_elf::CFile, offset: u64, dst: &'a mut [u8] },
}

// The page source of a run and its counts. All of it is state of the run: it lies in the memory a snapshot stores, so a restore goes on
// with the function, the limit and the counts of its snapshot. Counted in pages.
pub(crate) struct State {
    func: Cell<Option<ArmuPageSourceFn>>,
    user: Cell<*mut c_void>,
    blocks: Cell<u64>,
    resident: Cell<u64>, // pages that have a frame
    peak: Cell<u64>,
    away: Cell<u64>,       // pages that are in the source and have no frame
    candidates: Cell<u64>, // pages that have a frame and may still equal what the source gives: what an eviction has to look at
    brought_in: Cell<u64>,
    evicted: Cell<u64>,
    calls: Cell<u64>,
    pub(crate) limit: Cell<u64>, // the resident limit in pages, 0 for none
    hand: Cell<usize>,           // the process the next eviction begins with
    above: Cell<u64>,            // evictions that ended above the limit
    // The last eviction had writes to swap fail and left more pages above the limit than it took: the next one inside a step waits for longer.
    stuck: Cell<eviction::Progress>,
    // The step under way ends right after an eviction, with no guest code in between: none is made at its return.
    pub(crate) just_evicted: Cell<bool>,
    // With a resident limit: the pages (block, page) the source wrote into a frame during the call of armu_linux_step under way, which an
    // eviction at its return of ARMU_LINUX_FETCH keeps (ArmuLinux::evict).
    brought_now: RefCell<Vec<(u32, u32)>>,
    // The source or the allocator failed where a page was needed: the reason the run stops with, when the run loop comes by.
    failed: Cell<bool>,
    reason: Cell<u32>, // ARMU_STOP_* of the failure that `failed` marks
    why: RefCell<String>,
    // Where the source writes several pages side by side: ARMU_PAGE_SOURCE_COUNT_MAX pages, in words so that a page of it is aligned.
    buffer: RefCell<Vec<u64>>,
    // What the run asks its embedder for when the source answers ARMU_HOST_FETCH_FIRST (fetch.rs).
    pub(crate) fetch: crate::fetch::Wants,
    // Swap (linux.h): the embedder's place to write pages to, the blocks above those of the source that processes hold (slot i is block
    // blocks + i), and the counts.
    swap_func: Cell<Option<ArmuSwapOutFn>>,
    swap_user: Cell<*mut c_void>,
    slots: RefCell<Vec<bool>>,
    swap_away: Cell<u64>, // pages written out that have no frame
    swapped_out: Cell<u64>,
    swap_failures: Cell<u64>,
    // A run started from a core file (resume.rs): the source that reads the core, which the function and its user pointer above name.
    core: RefCell<Option<Box<crate::resume::CoreSource>>>,
}

impl Default for State {
    fn default() -> State {
        State {
            func: Cell::new(None),
            user: Cell::new(core::ptr::null_mut()),
            blocks: Cell::new(0),
            resident: Cell::new(0),
            peak: Cell::new(0),
            away: Cell::new(0),
            candidates: Cell::new(0),
            brought_in: Cell::new(0),
            evicted: Cell::new(0),
            calls: Cell::new(0),
            limit: Cell::new(0),
            hand: Cell::new(0),
            above: Cell::new(0),
            stuck: Cell::new(eviction::Progress::Moving),
            just_evicted: Cell::new(false),
            brought_now: RefCell::new(Vec::new()),
            failed: Cell::new(false),
            reason: Cell::new(0),
            why: RefCell::new(String::new()),
            buffer: RefCell::new(Vec::new()),
            fetch: crate::fetch::Wants::default(),
            swap_func: Cell::new(None),
            swap_user: Cell::new(core::ptr::null_mut()),
            slots: RefCell::new(Vec::new()),
            swap_away: Cell::new(0),
            swapped_out: Cell::new(0),
            swap_failures: Cell::new(0),
            core: RefCell::new(None),
        }
    }
}

fn add(c: &Cell<u64>, n: u64) {
    c.set(c.get().saturating_add(n));
}
fn sub(c: &Cell<u64>, n: u64) {
    c.set(c.get().saturating_sub(n));
}

impl State {
    /// # Safety
    /// Each page buffer must cover count whole pages.
    /// A program reader must accept its user pointer and fill the requested bytes on success.
    #[allow(unsafe_code)]
    pub(crate) unsafe fn callback(&self, q: Callback<'_>) -> i32 {
        use armuser_elf::CoreFile;
        // The page functions and their user pointers live with the run. A fresh frame need not be initialized until the source succeeds.
        match q {
            Callback::Pages { block, page, count, dst } => {
                self.func.get().map_or(ARMU_ERR_ARG, |f| f(self.user.get(), block, page, count, dst.as_mut_ptr().cast()))
            }
            Callback::SwapOut { block, page, count, src } => {
                self.swap_func.get().map_or(ARMU_ERR_ARG, |f| f(self.swap_user.get(), block, page, count, src.as_ptr().cast()))
            }
            Callback::Program { read, user, offset, dst } => read(user, offset, dst.as_mut_ptr().cast(), dst.len()),
            Callback::CoreFile { file, offset, dst } => file.read(offset, dst).err().unwrap_or(ARMU_OK),
        }
    }

    // A run starts from a core file (resume.rs): its pages are those of one block, which the source of the core gives. The box stays with the
    // run, and its address is the user pointer of the function. False if the run has a page source already.
    pub(crate) fn take_core(&self, func: ArmuPageSourceFn, source: Box<crate::resume::CoreSource>) -> bool {
        let Ok(mut core) = self.core.try_borrow_mut() else { return false };
        if self.on() || core.is_some() {
            return false;
        }
        self.user.set(core::ptr::from_ref(&*source).cast_mut().cast());
        *core = Some(source);
        self.func.set(Some(func));
        self.blocks.set(1);
        true
    }
    // Takes the source of a core back off a run whose start failed: the run has no page source again.
    pub(crate) fn drop_core(&self) {
        if let Ok(mut core) = self.core.try_borrow_mut() {
            *core = None;
        }
        self.func.set(None);
        self.user.set(core::ptr::null_mut());
        self.blocks.set(0);
        self.away.set(0);
    }
    // Whether the run started from a core file.
    pub(crate) fn has_core(&self) -> bool {
        self.core.try_borrow().is_ok_and(|c| c.is_some())
    }
    // The source of the core, to finish while the run is made.
    pub(crate) fn with_core<R>(&self, f: impl FnOnce(&mut crate::resume::CoreSource) -> R) -> Option<R> {
        self.core.try_borrow_mut().ok()?.as_deref_mut().map(f)
    }
    // Whether the run has a page source: the memory of a new process is then one of frames.
    pub(crate) fn on(&self) -> bool {
        self.func.get().is_some()
    }
    // A page got a frame; stored says that its bytes came from the source or may still equal them.
    pub(crate) fn framed(&self, storage: Storage) {
        add(&self.resident, 1);
        self.peak.set(self.peak.get().max(self.resident.get()));
        if storage == Storage::Stored {
            sub(&self.away, 1);
            add(&self.candidates, 1);
        }
    }
    pub(crate) fn unframed(&self, storage: Storage) {
        sub(&self.resident, 1);
        if storage == Storage::Stored {
            sub(&self.candidates, 1);
            add(&self.away, 1);
        }
    }
    // n pages without a frame are in the source: those of a memory that was just changed, or of the child of a fork.
    pub(crate) fn remembered(&self, n: u64) {
        add(&self.away, n);
    }
    // A page stopped being a page of the source: its bytes were thrown away, or it was found to differ.
    pub(crate) fn forgotten(&self, state: Residency) {
        sub(if state == Residency::Resident { &self.candidates } else { &self.away }, 1);
    }
    // n pages that were in the source went with their process.
    pub(crate) fn dropped(&self, n: u64) {
        sub(&self.away, n);
    }
    pub(crate) fn evicted(&self, n: u64) {
        add(&self.evicted, n);
    }
    // A resident page that was not in the source now is: it was just written out.
    pub(crate) fn stored_resident(&self) {
        add(&self.candidates, 1);
    }
    // n pages written out gained or lost their frame, or stopped being written out while they had none.
    pub(crate) fn swap_framed(&self, state: Residency, n: u64) {
        if state == Residency::Resident {
            sub(&self.swap_away, n)
        } else {
            add(&self.swap_away, n)
        }
    }
    // Whether the embedder gave a place to write pages to.
    pub(crate) fn swapping(&self) -> bool {
        self.swap_func.get().is_some()
    }
    // A block of its own for a process that writes pages out: the lowest that no living process holds. None if the numbers run out.
    pub(crate) fn take_swap_block(&self) -> Option<u32> {
        let mut slots = self.slots.try_borrow_mut().ok()?;
        let i = match slots.iter().position(|&taken| !taken) {
            Some(i) => i,
            None => {
                slots.try_reserve(1).ok()?;
                slots.push(false);
                slots.len().saturating_sub(1)
            }
        };
        let block = u32::try_from(self.blocks.get().checked_add(byte_count(i))?).ok()?;
        *slots.get_mut(i)? = true;
        Some(block)
    }
    // The process that held the block ended: its number serves the next process that writes.
    pub(crate) fn give_swap_block(&self, block: u32) {
        let i = u64::from(block).wrapping_sub(self.blocks.get());
        if let (Ok(mut slots), Ok(i)) = (self.slots.try_borrow_mut(), usize::try_from(i)) {
            if let Some(s) = slots.get_mut(i) {
                *s = false;
            }
        }
    }
    // The first failure is the reason the run stops with.
    pub(crate) fn fail(&self, why: &str) {
        self.fail_for(crate::ARMU_STOP_HOST, why);
    }
    // The system has no memory for a frame: the stop is named for the memory, not for the source.
    pub(crate) fn fail_memory(&self, why: &str) {
        self.fail_for(crate::ARMU_STOP_MEMORY, why);
    }
    fn fail_for(&self, reason: u32, why: &str) {
        if !self.failed.replace(true) {
            self.reason.set(reason);
            if let Ok(mut text) = self.why.try_borrow_mut() {
                *text = why.to_string();
            }
        }
    }
    // The reason, if a page could not be given: the run loop stops the run with it before a thread runs again.
    pub(crate) fn failure(&self) -> Option<(u32, String)> {
        self.failed.get().then(|| (self.reason.get(), self.why.try_borrow().map(|w| w.clone()).unwrap_or_default()))
    }
    // A call of armu_linux_step begins: nothing was brought in it yet.
    pub(crate) fn begin_run(&self) {
        if let Ok(mut b) = self.brought_now.try_borrow_mut() {
            b.clear();
        }
    }
    pub(crate) fn resident_pages(&self) -> u64 {
        self.resident.get()
    }
    // Whether more pages are resident than the limit allows.
    pub(crate) fn over_limit(&self) -> bool {
        self.limit.get() != 0 && self.resident.get() > self.limit.get()
    }
    pub(crate) fn take_buffer(&self) -> Vec<u64> {
        let mut buf = self.buffer.try_borrow_mut().map(|mut b| core::mem::take(&mut *b)).unwrap_or_default();
        buf.resize(PAGE_BATCH.saturating_mul(PAGE_BYTES / 8), 0);
        buf
    }
    pub(crate) fn give_buffer(&self, buf: Vec<u64>) {
        if let Ok(mut b) = self.buffer.try_borrow_mut() {
            *b = buf;
        }
    }
}
