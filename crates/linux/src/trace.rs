use crate::sched_log::{self, Event};
use crate::thread::{Thread, Wait, Worker};
use crate::ArmuLinux;
use std::sync::Mutex;

const CAP: usize = 1 << 20;

const STEP: u32 = 1;
pub(crate) const STEP_END: u32 = 2; // what the step returns
pub(crate) const BEGIN: u32 = 3; // tid, its worker (0 none, 1 running, 2 posted), its wait (wait_code): an iteration of the loop begins
pub(crate) const END: u32 = 4; // the count of waiting turns, result, reason, the wait of the thread of the iteration, what the iteration was charged

// tid, end (end_code), what the slice was given and did not run (armu_event.ran), negative (two's complement) for what it ran past it, 0 for a
// thread that is gone: the stepping thread took what a worker posted, and that much goes to the refund (REFUND)
pub(crate) const POST: u32 = 5;
// call_words, then 1 when a system call is handled beside the workers (alongside in workers.rs) and 0 when the workers are stopped first or the end
// is no system call: the turn of a thread back from a worker handles its end
pub(crate) const ENDED: u32 = 6;

pub(crate) const DISPATCH: u32 = 7; // tid, given: a thread goes to a worker, and the step is charged given
pub(crate) const TURN: u32 = 8; // the first three call_words (end, x8, x1): a stretch on the stepping thread ended
pub(crate) const DELIVER: u32 = 9; // a signal was acted on
pub(crate) const QUIESCE: u32 = 10; // the workers are stopped (ArmuLinux::quiesce)
pub(crate) const QUIESCE_END: u32 = 11;
pub(crate) const NEW: u32 = 12; // tid, 1 for the thread of a new process: clone made a thread
pub(crate) const REFUND: u32 = 13; // what the step was charged goes down by this (not 0, two's complement), the sum of the POST refunds since the last
pub(crate) const SEND: u32 = 14; // pid (resolved), tid, signal: the embedder sent a signal (armu_linux_send_signal)

// What a futex wait, or a FUTEX_WAKE or FUTEX_WAKE_BITSET, named: tid, the kind of its key (0 an address with FUTEX_PRIVATE_FLAG, 1 a word of
// shared memory, 2 an address without the flag), the low and the high word of the address, and the waiters a wake took, or -1 for a wait that
// parks. No other futex operation records one.
pub(crate) const KEY: u32 = 15;

// What ended a run of the core: 1 a system call, 2 the end of its budget, 3 another yield (a stop request), 4 a fault, 5 an error of the core, 6 any other.
pub(crate) fn end_code(result: i32, ev: &armuser_core::ffi::RawEvent) -> u32 {
    use armuser_core::ffi::{ARMU_EV_FAULT, ARMU_EV_NO_FRAME, ARMU_EV_SYSCALL, ARMU_EV_YIELD, ARMU_OK, ARMU_YIELD_BUDGET};
    match ev.kind {
        _ if result != ARMU_OK => 5,
        ARMU_EV_SYSCALL => 1,
        ARMU_EV_YIELD if ev.code == ARMU_YIELD_BUDGET => 2,
        ARMU_EV_YIELD => 3,
        ARMU_EV_FAULT | ARMU_EV_NO_FRAME => 4,
        _ => 6,
    }
}

// An end and the registers of the call it may be: x8, x1, x0 (the low and the high word), x2, x4 (the low and the high word). The futex calls of the
// model are told apart by their word (x0) and count (x2), a clone by its clear-child-tid word (x4).
#[cfg(not(feature = "aarch32"))]
pub(crate) fn call_words(end: u32, core: crate::guest::Core) -> [u32; 8] {
    let (x0, x4) = (core.x(0), core.x(4));
    [end, core.x(8) as u32, core.x(1) as u32, x0 as u32, (x0 >> 32) as u32, core.x(2) as u32, x4 as u32, (x4 >> 32) as u32]
}
#[cfg(feature = "aarch32")]
pub(crate) fn call_words(end: u32, call: Option<crate::entry::Decoded>) -> [u32; 8] {
    let Some(call) = call.filter(|_| end == 1) else { return [end, 0, 0, 0, 0, 0, 0, 0] };
    let [x0, x1, x2, _, x4, _] = call.args;
    [end, call.original as u32, x1 as u32, x0 as u32, (x0 >> 32) as u32, x2 as u32, x4 as u32, (x4 >> 32) as u32]
}

// The wait of a thread: 0 none, 1 Retry, 2 Poll, 3 Futex, 4 Sleep, 5 a host call not held, 6 held, 7 Vfork; 9 for a thread that is gone.
pub(crate) fn wait_code(t: Option<&Thread>) -> u32 {
    match t.map(|t| t.wait) {
        None => 9,
        Some(Wait::None) => 0,
        Some(Wait::Retry) => 1,
        Some(Wait::Poll) => 2,
        Some(Wait::Futex { .. }) => 3,
        Some(Wait::Sleep { .. }) => 4,
        Some(Wait::Hostcall { held: false }) => 5,
        Some(Wait::Hostcall { held: true }) => 6,
        Some(Wait::Vfork { .. }) => 7,
    }
}

struct Run {
    id: usize,
    events: Vec<Event>,
    written: bool,
    dropped: u32,
    // The open iteration: its thread and what the step was charged when it began.
    open: Option<(i64, u64)>,
}

static RUNS: Mutex<Vec<Run>> = Mutex::new(Vec::new());

fn with_run<R>(p: *const ArmuLinux, f: impl FnOnce(&mut Run) -> R) -> R {
    let mut runs = RUNS.lock().unwrap_or_else(|e| e.into_inner());
    let id = p as usize;
    let at = match runs.iter().position(|r| r.id == id) {
        Some(at) => at,
        None => {
            runs.push(Run { id, events: Vec::new(), written: false, dropped: 0, open: None });
            runs.len() - 1
        }
    };
    f(&mut runs[at])
}

fn append(r: &mut Run, kind: u32, v: &[u32]) {
    if r.events.len() >= CAP {
        r.dropped = r.dropped.saturating_add(1);
        return;
    }
    let mut e = Event::default();
    e[0] = kind;
    for (to, from) in e[1..].iter_mut().zip(v) {
        *to = *from;
    }
    r.events.push(e);
}

fn word(v: u64) -> u32 {
    u32::try_from(v).unwrap_or(u32::MAX)
}

impl ArmuLinux {
    pub(crate) fn trace(&self, kind: u32, v: &[u32]) {
        with_run(self, |r| {
            r.written |= kind == NEW && v.get(1) == Some(&1);
            append(r, kind, v);
        });
    }

    fn thread_of(&self, tid: i64) -> Option<&Thread> {
        self.procs.iter().flat_map(|p| p.each_thread()).find(|t| t.tid == tid)
    }

    pub(crate) fn trace_step(&self, budget: u64) {
        let attached = self.board().map_or(0, |b| b.counts().0);
        let tid = self.procs.get(self.cur).map_or(0, |p| p.th.tid);
        with_run(self, |r| {
            r.written |= attached != 0;
            append(r, STEP, &[budget as u32, (budget >> 32) as u32, attached, tid as u32]);
        });
    }

    // An iteration begins: the current thread, its worker and its wait.
    pub(crate) fn trace_begin(&self, used: u64) {
        let Some(t) = self.procs.get(self.cur).map(|p| &*p.th) else { return };
        let worker = match t.worker {
            Worker::None => 0,
            Worker::Running { .. } => 1,
            Worker::Posted { .. } => 2,
        };
        let (tid, wait) = (t.tid, wait_code(Some(t)));
        with_run(self, |r| {
            r.open = Some((tid, used));
            append(r, BEGIN, &[tid as u32, worker, wait]);
        });
    }

    // The open iteration ended: the count of waiting turns, the result, the wait of its thread and its charge.
    pub(crate) fn trace_close(&self, used: u64) {
        let Some((tid, began)) = with_run(self, |r| r.open.take()) else { return };
        let wait = wait_code(self.thread_of(tid));
        let v = [word(self.waiting as u64), self.result, self.reason, wait, word(used.saturating_sub(began))];
        self.trace(END, &v);
    }
}

// armu_linux_free: the events of the run go to the file, and the run's record goes.
pub(crate) fn flush(p: *const ArmuLinux) {
    let run = {
        let mut runs = RUNS.lock().unwrap_or_else(|e| e.into_inner());
        let Some(at) = runs.iter().position(|r| r.id == p as usize) else { return };
        runs.swap_remove(at)
    };
    let Some(to) = std::env::var_os("ARMUSER_SCHED_TRACE") else { return };
    if let Err(e) = sched_log::write(to.as_ref(), &run.events, run.dropped, run.written) {
        eprintln!("armuser: could not write scheduler trace: {e}");
        std::process::exit(1);
    }
}
