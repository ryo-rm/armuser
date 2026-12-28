// The page source of a run (linux.h, "Compact snapshot and the page source"): the entry points through which an embedder copies the guest pages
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
use crate::{shared_of, ArmuLinux, Proc, PAGE};
use armuser_core::ffi::{ARMU_ERR_ARG, ARMU_ERR_BUSY, ARMU_ERR_NOMEM, ARMU_ERR_STATE, ARMU_ERR_UNIMPL, ARMU_OK};
use core::ffi::c_void;
use std::cell::{Cell, RefCell};

/// The most pages one call of a page source is asked for (`ARMU_PAGE_SOURCE_COUNT_MAX`).
pub const ARMU_PAGE_SOURCE_COUNT_MAX: u32 = 16;

/// The page source of an embedder (`armu_page_source_fn`): writes the pages `[page, page + count)` of the block to `dst` and returns `ARMU_OK`.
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

/// The place an embedder gives a run to write pages to (`armu_swap_out_fn`): takes the pages `[page, page + count)` of the block from `src`
/// and returns `ARMU_OK`.
pub type ArmuSwapOutFn = unsafe extern "C" fn(user: *mut c_void, block: u32, page: u32, count: u32, src: *const c_void) -> i32;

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
    stuck: Cell<bool>,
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
            stuck: Cell::new(false),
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
    // A run starts from a core file (resume.rs): its pages are those of one block, which the source of the core gives. The box stays with the
    // run, and its address is the user pointer of the function. False if the run has a page source already.
    pub(crate) fn take_core(&self, func: ArmuPageSourceFn, source: Box<crate::resume::CoreSource>) -> bool {
        let Ok(mut core) = self.core.try_borrow_mut() else { return false };
        if self.on() || core.is_some() {
            return false;
        }
        self.user.set(&*source as *const crate::resume::CoreSource as *mut c_void);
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
    pub(crate) fn framed(&self, stored: bool) {
        add(&self.resident, 1);
        self.peak.set(self.peak.get().max(self.resident.get()));
        if stored {
            sub(&self.away, 1);
            add(&self.candidates, 1);
        }
    }
    pub(crate) fn unframed(&self, stored: bool) {
        sub(&self.resident, 1);
        if stored {
            sub(&self.candidates, 1);
            add(&self.away, 1);
        }
    }
    // n pages without a frame are in the source: those of a memory that was just changed, or of the child of a fork.
    pub(crate) fn remembered(&self, n: u64) {
        add(&self.away, n);
    }
    // A page stopped being a page of the source: its bytes were thrown away, or it was found to differ.
    pub(crate) fn forgotten(&self, resident: bool) {
        sub(if resident { &self.candidates } else { &self.away }, 1);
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
    // n pages written out gained (true) or lost (false) their frame, or stopped being written out while they had none.
    pub(crate) fn swap_framed(&self, framed: bool, n: u64) {
        if framed {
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
                slots.len() - 1
            }
        };
        let block = u32::try_from(self.blocks.get().checked_add(i as u64)?).ok()?;
        *slots.get_mut(i)? = true;
        Some(block)
    }
    // The process that held the block ended: its number serves the next process that writes.
    pub(crate) fn give_swap_block(&self, block: u32) {
        let i = (block as u64).wrapping_sub(self.blocks.get());
        if let (Ok(mut slots), Ok(i)) = (self.slots.try_borrow_mut(), usize::try_from(i)) {
            if let Some(s) = slots.get_mut(i) {
                *s = false;
            }
        }
    }
    // One call of the embedder's place to write to; src holds count pages. True once it holds them; a failure is counted and loses nothing.
    // No borrow of the state is held across it, as for the source.
    #[allow(unsafe_code)]
    pub(crate) fn write_out(&self, block: u32, page: u32, count: u32, src: *const u8) -> bool {
        let r = match self.swap_func.get() {
            // The function and its user pointer are those the embedder gave for the life of the run (linux.h).
            Some(f) => unsafe { f(self.swap_user.get(), block, page, count, src as *const c_void) },
            None => ARMU_ERR_ARG,
        };
        if r == ARMU_OK {
            add(&self.swapped_out, count as u64);
            true
        } else {
            add(&self.swap_failures, 1);
            false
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
    // One call of the source: dst has room for count pages. No borrow of the state is held across it, since the source may call
    // armu_linux_notify.
    #[allow(unsafe_code)]
    fn call(&self, block: u32, page: u32, count: u32, dst: *mut u8) -> i32 {
        add(&self.calls, 1);
        match self.func.get() {
            // The function and its user pointer are those the embedder gave for the life of the run (linux.h).
            Some(f) => unsafe { f(self.user.get(), block, page, count, dst as *mut c_void) },
            None => ARMU_ERR_ARG,
        }
    }
    // Asks the source for pages a guest needs. False for any answer but ARMU_OK: with the failure recorded, or, for ARMU_HOST_FETCH_FIRST,
    // with the pages on the list of what the step wants, where the step can be made again (fetch.rs says when it can).
    pub(crate) fn bring(&self, block: u32, page: u32, count: u32, dst: *mut u8) -> bool {
        let r = self.call(block, page, count, dst);
        if r == crate::fetch::ARMU_HOST_FETCH_FIRST {
            if let Some(who) = self.fetch.pages(block, page, count) {
                self.fail(&crate::fetch::not_named(who, block, page, count));
            }
            return false;
        }
        if r != ARMU_OK {
            self.fail(&format!("page source: block {}, page {}, count {} returned {}", block, page, count, r));
            return false;
        }
        add(&self.brought_in, count as u64);
        if self.fetch.keeps.get() {
            if let Ok(mut b) = self.brought_now.try_borrow_mut() {
                b.extend((page..page.saturating_add(count)).map(|p| (block, p)));
            }
        }
        true
    }
    // Asks the source for one page for a core file (dump.rs): its answer as it is, which neither stops the run nor gives the page a frame.
    pub(crate) fn peek(&self, block: u32, page: u32, dst: *mut u8) -> i32 {
        self.call(block, page, 1, dst)
    }
    // Asks the source for pages to compare resident ones with. Any answer but ARMU_OK, ARMU_HOST_FETCH_FIRST too, leaves the pages resident and
    // is no failure of the run: an eviction asks the embedder for nothing (linux.h, "Eviction").
    pub(crate) fn compare(&self, block: u32, page: u32, count: u32, dst: *mut u8) -> bool {
        self.call(block, page, count, dst) == ARMU_OK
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
        let mut buf = self.buffer.try_borrow_mut().map(|mut b| std::mem::take(&mut *b)).unwrap_or_default();
        buf.resize(ARMU_PAGE_SOURCE_COUNT_MAX as usize * (PAGE as usize / 8), 0);
        buf
    }
    pub(crate) fn give_buffer(&self, buf: Vec<u64>) {
        if let Ok(mut b) = self.buffer.try_borrow_mut() {
            *b = buf;
        }
    }
}

// How far above the resident limit, in pages, a step lets the resident pages grow before it evicts: far enough that a page the eviction
// takes and the instruction under way needs does not set off the next one before the instruction has run.
fn headroom(limit: u64) -> u64 {
    (limit / 16).clamp(16, 256)
}

// Whether an eviction inside a step is due, and the floor it was judged against: the limit, or what more was resident when the step began or
// its last eviction ended, as far as it still is. So pages that cannot go, or that a round of "Fetch" brought, do not set off an eviction at
// every turn of the run loop. stuck: an eviction would offer a store that refuses them every page again, so the headroom is what stays above
// the limit, and the calls of the store stay in proportion to the pages.
fn due(resident: u64, limit: u64, floor: u64, stuck: bool) -> (u64, bool) {
    let floor = floor.min(resident).max(limit);
    let room = if stuck { headroom(limit).max(floor - limit) } else { headroom(limit) };
    (floor, resident >= floor.saturating_add(room))
}

impl ArmuLinux {
    // Eviction inside a step (paging.h, "Eviction"), between two stretches. True when a write to swap failed and more pages than the limit
    // are still resident: the step then ends, so that the embedder can make room.
    pub(crate) fn evict_in_step(&mut self, floor: &mut u64) -> bool {
        let st: &State = &self.state.source;
        let limit = st.limit.get();
        if limit == 0 {
            return false;
        }
        let (at, now) = due(st.resident.get(), limit, *floor, st.stuck.get());
        *floor = at;
        if !now {
            return false;
        }
        let failures = st.swap_failures.get();
        self.evict(false);
        let st: &State = &self.state.source;
        *floor = st.resident.get();
        let ends = st.swap_failures.get() != failures && st.over_limit();
        st.just_evicted.set(ends);
        ends
    }
    // The page source could not give a page that a thread or a system call needed: the run stops by name, whatever the call answered.
    pub(crate) fn stop_for_source(&mut self) -> bool {
        match self.state.source.failure() {
            Some((reason, why)) => {
                self.stop(reason, &why);
                true
            }
            None => false,
        }
    }
    // Eviction (linux.h): while more pages are resident than the limit allows, the processes give up pages that hold their stored contents,
    // each from where it stopped the last time, beginning with the process after the one the last eviction ended in. One round over the
    // processes: what is left then cannot go, and the count of evictions above the limit says so. asking: the step under way ended asking
    // for contents (ARMU_LINUX_FETCH), and keeps the pages it needs (Wants::step_pages) and those brought in during this call of
    // armu_linux_step, so that it gets further when it is made again (linux.h, "Fetch", "The round").
    pub(crate) fn evict(&mut self, asking: bool) {
        let st: &State = &self.state.source;
        let limit = st.limit.get();
        if limit == 0 || self.procs.is_empty() || !st.over_limit() {
            st.stuck.set(false);
            return;
        }
        let (evicted, failures) = (st.evicted.get(), st.swap_failures.get());
        let mut keep = Vec::new();
        if asking {
            st.fetch.step_pages_into(&mut keep);
            if let Ok(b) = st.brought_now.try_borrow() {
                keep.extend_from_slice(&b);
            }
            keep.sort_unstable();
            keep.dedup();
        }
        let spare = |block: u32, page: usize| !keep.is_empty() && u32::try_from(page).is_ok_and(|page| keep.binary_search(&(block, page)).is_ok());
        let first = st.hand.get();
        for i in 0..self.procs.len() {
            let st: &State = &self.state.source;
            let over = st.resident.get().saturating_sub(limit);
            if over == 0 || (st.candidates.get() == 0 && !st.swapping()) {
                break;
            }
            let at = (first + i) % self.procs.len();
            st.hand.set(at);
            if let Some(p) = self.procs.get_mut(at) {
                p.mem.evict(over, &spare);
            }
        }
        let st: &State = &self.state.source;
        if st.over_limit() {
            add(&st.above, 1);
        }
        st.stuck.set(st.swap_failures.get() != failures && st.resident.get().saturating_sub(limit) > st.evicted.get().saturating_sub(evicted));
    }
}

// Whether the entry points of the change take the run: it has a program, has not ended, and has no page source yet.
fn takes(k: &ArmuLinux) -> bool {
    k.result == 0 && k.procs.first().is_some_and(|p| p.has_program()) && !k.state.source.on()
}

// The new form of one process, made beside the old one: the memory of frames, the engine over it and a cpu for every thread.
struct Twin {
    machine: Machine,               // declared before mem: the engine goes before the table it reads
    cores: Vec<crate::guest::Core>, // of the current thread, then of the others in the order of Proc::rest
    mem: GuestMem,
}

fn twin_of(p: &Proc, host: crate::host::Host, block: u32) -> Result<Twin, i32> {
    let mut mem = p.mem.frames_twin(host, block).ok_or(ARMU_ERR_NOMEM)?;
    let mut machine =
        crate::arm_only!(p.twin_machine(&mut mem), Machine::new(&mut mem, p.code_chunk_insns, host.state().hostcall_region_size.get()))?;
    let mut cores = vec![crate::jit::made(&mut machine, host.state())?.core()];
    for _ in 0..p.rest.len() {
        cores.push(machine.new_cpu()?);
    }
    Ok(Twin { machine, cores, mem })
}

/// `armu_linux_block_read`: copies pages out of the guest memory of a process, for the store of a compact snapshot.
///
/// # Safety
/// The pointers are as `include/armuser/paging.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_block_read(p: *const ArmuLinux, block: u32, page: u32, count: u32, dst: *mut c_void, pages_out: *mut u32) -> i32 {
    if p.is_null() || dst.is_null() || pages_out.is_null() || count == 0 {
        return ARMU_ERR_ARG;
    }
    if shared_of(p).running.get() {
        return ARMU_ERR_BUSY;
    }
    let k = &*p;
    if !takes(k) {
        return ARMU_ERR_STATE;
    }
    let Some(q) = k.procs.get(block as usize) else { return ARMU_ERR_ARG };
    let pages = q.mem.size() / PAGE;
    if (page as u64).saturating_add(count as u64) > pages || count as u64 > (isize::MAX as u64) / PAGE {
        return ARMU_ERR_ARG;
    }
    let mut held = 0i32;
    for i in 0..count as usize {
        // dst has room for count pages (linux.h), and nothing else points at page i of it during the call.
        let out = core::slice::from_raw_parts_mut((dst as *mut u8).add(i * PAGE as usize), PAGE as usize);
        if q.mem.block_page(page as usize + i, out) {
            held = held.saturating_add(1);
        }
    }
    pages_out.write(held as u32);
    ARMU_OK
}

/// `armu_linux_set_page_source`: gives the run its page source and changes the guest memory of every process to frames.
///
/// # Safety
/// The pointers are as `include/armuser/paging.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_set_page_source(p: *mut ArmuLinux, source: Option<ArmuPageSourceFn>, user: *mut c_void) -> i32 {
    if p.is_null() || source.is_none() {
        return ARMU_ERR_ARG;
    }
    if shared_of(p).running.get() {
        return ARMU_ERR_BUSY;
    }
    let k = &mut *p;
    if !takes(k) {
        return ARMU_ERR_STATE;
    }
    if k.procs.iter().any(|q| q.mem.recording()) {
        return ARMU_ERR_UNIMPL;
    }
    if u32::try_from(k.procs.len()).is_err() {
        return ARMU_ERR_NOMEM;
    }
    // Everything that can fail is made first, beside the run: the tables, the engines and the cpus. Until the loop below the run is as it
    // was, and an error drops what was made.
    let host = k.state.host();
    let mut twins = Vec::new();
    if twins.try_reserve_exact(k.procs.len()).is_err() {
        return ARMU_ERR_NOMEM;
    }
    for (block, q) in k.procs.iter().enumerate() {
        match twin_of(q, host, block as u32) {
            Ok(t) => twins.push(t),
            Err(r) => return if r == ARMU_ERR_BUSY { ARMU_ERR_BUSY } else { ARMU_ERR_NOMEM },
        }
    }
    let st = &k.state.source;
    st.func.set(source);
    st.user.set(user);
    st.blocks.set(k.procs.len() as u64);
    for (q, twin) in k.procs.iter_mut().zip(twins) {
        let Twin { machine, cores, mut mem } = twin;
        // A thread keeps its registers on its new cpu, which has no exclusive monitor, as after a switch of threads.
        let mut cores = cores.into_iter();
        for t in q.each_thread_mut() {
            if let Some(core) = cores.next() {
                core.copy_registers(&t.core);
                t.core = core;
            }
        }
        q.core = q.th.core;
        mem.adopt(&mut q.mem, machine.core().engine());
        // The old engine goes first, with its decoded code, then the block it pointed at.
        drop(std::mem::replace(&mut q.machine, machine));
        drop(std::mem::replace(&mut q.mem, mem));
    }
    GuestMem::forget_spare();
    // The handles a C caller reads are those of the initial process (tests/include/linux/process.h).
    if let Some(first) = k.procs.first() {
        (k.eng, k.cpu, k.st) = first.machine.handles();
    }
    ARMU_OK
}

/// `armu_linux_set_resident_limit`: the bytes of resident pages above which the layer evicts pages that equal their stored contents.
///
/// # Safety
/// The pointers are as `include/armuser/paging.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_set_resident_limit(p: *mut ArmuLinux, bytes: u64) -> i32 {
    if p.is_null() {
        return ARMU_ERR_ARG;
    }
    if shared_of(p).running.get() {
        return ARMU_ERR_BUSY;
    }
    let k = &mut *p;
    if !bytes.is_multiple_of(PAGE) {
        return ARMU_ERR_ARG;
    }
    if !k.state.source.on() {
        return ARMU_ERR_STATE;
    }
    k.state.source.limit.set(bytes / PAGE);
    k.state.source.fetch.keeps.set(bytes != 0);
    // The source is called as inside a step (to compare the pages of the lazy areas): a function of it that calls the layer on this run
    // finds the run taken.
    shared_of(p).running.set(true);
    k.evict(false);
    shared_of(p).running.set(false);
    ARMU_OK
}

/// `armu_linux_set_swap_out`: gives the run a place to write pages to, so that eviction also takes the pages that were stored to.
///
/// # Safety
/// The pointers are as `include/armuser/paging.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_set_swap_out(p: *mut ArmuLinux, swap_out: Option<ArmuSwapOutFn>, user: *mut c_void) -> i32 {
    if p.is_null() || swap_out.is_none() {
        return ARMU_ERR_ARG;
    }
    if shared_of(p).running.get() {
        return ARMU_ERR_BUSY;
    }
    let k = &*p;
    let st = &k.state.source;
    // The source of a run started from a core serves the core and no store of the embedder's.
    if !st.on() || st.has_core() {
        return ARMU_ERR_STATE;
    }
    st.swap_func.set(swap_out);
    st.swap_user.set(user);
    ARMU_OK
}

/// `armu_linux_page_source_totals`: what the page source of the run has done.
///
/// # Safety
/// The pointers are as `include/armuser/paging.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_page_source_totals(p: *const ArmuLinux, out: *mut ArmuPageSourceTotals) -> i32 {
    if p.is_null() || out.is_null() {
        return ARMU_ERR_ARG;
    }
    // The counts are Cells of the state the run shares with its host: reading them takes nothing of the run.
    let st = &shared_of(p).source;
    let bytes = |pages: &Cell<u64>| pages.get().saturating_mul(PAGE);
    out.write(ArmuPageSourceTotals {
        blocks: st.blocks.get(),
        resident_bytes: bytes(&st.resident),
        resident_peak_bytes: bytes(&st.peak),
        resident_limit_bytes: bytes(&st.limit),
        source_bytes: bytes(&st.away),
        pages_brought_in: st.brought_in.get(),
        pages_evicted: st.evicted.get(),
        source_calls: st.calls.get(),
        evictions_above_limit: st.above.get(),
        swap_bytes: bytes(&st.swap_away),
        pages_swapped_out: st.swapped_out.get(),
        swap_out_failures: st.swap_failures.get(),
        reserved: [0; 4],
    });
    ARMU_OK
}

#[cfg(kani)]
mod proofs {
    use super::{due, headroom};

    #[kani::proof]
    fn an_eviction_inside_a_step_is_due_a_headroom_above_the_floor() {
        let (resident, limit, before, stuck): (u64, u64, u64, bool) = (kani::any(), kani::any(), kani::any(), kani::any());
        kani::assume(limit != 0 && limit <= u64::MAX / 4096 && resident <= u64::MAX / 4096);
        let h = headroom(limit);
        assert!((16..=256).contains(&h));
        let (floor, now) = due(resident, limit, before, stuck);
        assert!(floor >= limit);
        let room = if stuck && floor - limit > h { floor - limit } else { h };
        assert!(now == (resident >= floor + room));
        assert!(!now || resident >= limit + 16);
        kani::cover!(now && floor > limit);
        kani::cover!(!now && resident > limit);
        kani::cover!(now && stuck && room > h);
    }
}
