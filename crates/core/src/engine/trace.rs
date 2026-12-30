#![deny(unsafe_op_in_unsafe_fn, clippy::undocumented_unsafe_blocks)]

// The record of the steps of compiled code with shared memory that proofs/core/CoreJit.tla has as actions, for the check of runs against the
// model (proofs/core/CoreJitTrace.tla). Built only with cfg(armuser_jit_trace), which the traced build of the thread tests
// sets (cmake/compiled_modules.cmake): no other build has a line of it.
//
// An event is EVENT words: its kind, the thread (the JavaScript worker, below), and up to six values. Every event is appended under one lock of its own, the
// trace lock, at the next index, so the events have one order. A step that is one atomic access outside mu and SLOTS.lock makes the access and
// appends its event in one hold of the trace lock (Hold): the order of the events is the order of those accesses. A step under mu or SLOTS.lock
// appends its event before the lock goes, so the events of one lock are in the order of its holds; where such a step writes a word that a step
// outside the lock reads (the attention words, the running flags), that write too is made in the hold of the trace lock that appends the event.
// Nothing takes another lock while it holds the trace lock. The buffer holds CAP events; the later ones are dropped, and the dump says how many.
use core::sync::atomic::AtomicU32;
use core::sync::atomic::Ordering::{Acquire, Relaxed, Release};

pub const EVENT: usize = 8;
const CAP: usize = 1 << 18;
static BUF: [AtomicU32; CAP * EVENT] = [const { AtomicU32::new(0) }; CAP * EVENT];
static LEN: AtomicU32 = AtomicU32::new(0);
static DROPPED: AtomicU32 = AtomicU32::new(0);
static LOCK: AtomicU32 = AtomicU32::new(0);

// The thread of an event is the JavaScript worker that runs it, which keeps a worker's number and its table of functions across the
// pthreads it runs: the test program gives each worker a number from NEXT the first time it asks (test_threads.cpp).
static NEXT: AtomicU32 = AtomicU32::new(1);
extern "C" {
    fn armu_test_trace_thread(next: *const AtomicU32) -> u32;
}

pub const RUN: u32 = 1; // e, cpu: the running flag of the cpu went from 0 to 1 (Gate::enter)
pub const END: u32 = 2; // e, cpu: the flag went down (Drop for Running)
pub const END_IDLE: u32 = 3; // e: the end of the run found nothing retired
pub const END_COLLECT: u32 = 4; // e: the end of the run collects, under mu
pub const CHECK: u32 = 5; // e, cpu: a check point took the attention word with ATTN_CODE
pub const PASS: u32 = 6; // e, cpu: its pass, under mu
pub const DECODE: u32 = 7; // e, page, guest page: a new decoded page in the table, under mu
pub const RETIRE: u32 = 8; // e, page: a decoded page retired, under mu
pub const RAISE: u32 = 9; // e, kind (0 a running cpu's store, 1 a call outside a run): ATTN_CODE raised for every cpu after pages went
pub const WAIT: u32 = 10; // e: the wait of an unmap or protect ended (quiesce), under mu
pub const ENGINE_NEW: u32 = 11; // e, serial
pub const ENGINE_FREE: u32 = 12; // e
pub const CPU_NEW: u32 = 13; // e, cpu: under mu
pub const CPU_FREE: u32 = 14; // e, cpu: under mu
pub const FREE_PAGE: u32 = 15; // page: freed (Reclaim::page)
pub const WORKER: u32 = 16; // take, number (u32::MAX for none): under SLOTS.lock
pub const TAKE: u32 = 17; // n, who, first (0 for none): under SLOTS.lock
pub const GIVE: u32 = 18; // first, n: under SLOTS.lock
pub const RELEASE: u32 = 19; // first, n, mine: the hold of slots_release that marks the slots of others
pub const DRAIN: u32 = 20; // w, slots emptied
pub const LOAD: u32 = 21; // slot, n, loaded: armu_jit_load returned
pub const ENTER: u32 = 22; // page, w, slot read: the load of the worker's slot of the page (enter)
pub const LOOK: u32 = 23; // page, w, first: the fetch_or of the worker's looked bit
pub const FIND: u32 = 24; // e, found, the module's slot of the worker: installed, under mu
pub const CMP: u32 = 25; // result of armu_aot_compare
pub const LOADED: u32 = 26; // e, slot given, slot kept: Installed::loaded under mu
pub const STORE_SLOT: u32 = 27; // page, w, slot
pub const BYTES: u32 = 28; // page, w, bytes
pub const SWAP_SLOT: u32 = 29; // page, w, new, old
pub const CALL: u32 = 30; // slot: the call of compiled code
pub const MISS: u32 = 31; // page of the redo, redo: a MISS returned
pub const QUIET: u32 = 32; // e, call, busy: quiet found the cpus (not) running, under mu
pub const INSTALL_CMP: u32 = 33;
pub const HOLD: u32 = 34; // e, cpu, won: the compare-exchange of a running flag of hold
pub const FORGET: u32 = 35; // page: the sweep forgets the page's compiled code
pub const SWEEP_RAISE: u32 = 36; // e: the sweep raised ATTN_CODE for every cpu
pub const DROP_MODULES: u32 = 37; // e
pub const QEND: u32 = 38; // e, call: the call is done, before the cpus are let go and mu goes
pub const RESTORE: u32 = 39; // e: armu_jit_after_restore begins
pub const RESTORE_END: u32 = 40; // e
pub const FORGET_SLOTS: u32 = 41;
pub const SLOTS: u32 = 42; // first, count, result
pub const INSTALL_SAME: u32 = 43; // e, w: install with the same index looked again for the calling worker, under mu
pub const CALL_BEGIN: u32 = 44; // e, call (1 enable, 2 disable, 3 install, 4 clear): a call of jit.h begins
pub const COLLECT: u32 = 45; // e: collect read the running flags (under mu)

pub const GROUP_SLOT: u32 = 46;
pub const GROUP_BYTES: u32 = 47;

fn lock() {
    while LOCK.swap(1, Acquire) != 0 {
        core::hint::spin_loop();
    }
}
fn unlock() {
    LOCK.store(0, Release);
}

fn thread_number() -> u32 {
    // SAFETY: NEXT is a permanent atomic counter shared by the traced workers.
    unsafe { armu_test_trace_thread(&NEXT) }
}

fn append(kind: u32, v: &[u32]) {
    let len = LEN.load(Relaxed);
    let at = crate::bits::index(len);
    let Some(slot) = BUF.get(at * EVENT..(at + 1) * EVENT) else {
        DROPPED.fetch_add(1, Relaxed);
        return;
    };
    let mut words = [0u32; EVENT];
    words[0] = kind;
    words[1] = thread_number();
    for (to, from) in words[2..].iter_mut().zip(v) {
        *to = *from;
    }
    for (to, from) in slot.iter().zip(words) {
        to.store(from, Relaxed);
    }
    LEN.store(len + 1, Relaxed);
}

// One event.
pub fn put(kind: u32, v: &[u32]) {
    lock();
    append(kind, v);
    unlock();
}

// The trace lock held across an access and the append of its event.
pub struct Hold(());
impl Hold {
    pub fn new() -> Hold {
        lock();
        Hold(())
    }
    pub fn put(&self, kind: u32, v: &[u32]) {
        append(kind, v);
    }
}
impl Drop for Hold {
    fn drop(&mut self) {
        unlock();
    }
}

// An address as the events hold it: the trace is of wasm32 builds.
pub fn id<T: ?Sized>(p: *const T) -> u32 {
    u32::try_from(p.addr()).unwrap_or_default()
}

// For the test entry armu_test_jit_trace (api.rs): the first word of the buffer, the events in it and those dropped.
pub fn dump() -> (*const u32, u32, u32) {
    lock();
    let r = (BUF.as_ptr().cast::<u32>(), LEN.load(Relaxed), DROPPED.load(Relaxed));
    unlock();
    r
}
