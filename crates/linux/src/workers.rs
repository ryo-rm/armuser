// Guest threads on host threads (linux.h, armu_linux_worker_run). The scheduler of lib.rs gives a runnable thread to a free worker instead of running
// it, passes over a thread whose cpu a worker has, and handles what ended a worker's slice at the thread's next turn, as it handles the end of a
// stretch it ran itself. Nothing here runs while no worker is attached and no thread is with one.
//
// The budget. A slice is SLICE, or what is left of the step's budget, reserved when it is handed out and charged what it ran (armu_event.ran) when
// it ends, less or more than it was given: the step that ends at its budget lets the slices it handed out end first (Board::drain); any other
// end stops them (Board::stop_all).
//
// proofs/sched models the functions of this file under their names (Dispatches, Dispatch, Ended, the Fix* constants of the workers): a change
// to one changes the operator that names it there, in the same pull request.
use crate::board::Ended;
use crate::guest::Core;
use crate::host::ARMU_HOST_CLOCK_MONOTONIC;
use crate::thread::{Wait, Worker};
use crate::{ArmuLinux, ARMU_LINUX_CALL_COST, ARMU_STOP_INTERNAL, FIRST_STRETCH, SLICE};
use armuser_core::ffi::{ARMU_EV_FAULT, ARMU_EV_NO_FRAME, ARMU_EV_SYSCALL, ARMU_EV_YIELD, ARMU_OK};
use std::time::Duration;

// The longest the stepping thread blocks for a worker before it looks at the run again: a deadline, a timer or the host may have ended a wait.
const LOOK_AGAIN: Duration = Duration::from_millis(1);

// The system calls a thread back from a worker makes while the other workers go on: they change no mapping, no other thread's cpu, no process and
// no guest word that guest code may change at the same time. Every other call of such a thread and every fault stops the workers before it is
// handled. A call that runs again (Wait::Retry, Wait::Poll) is another matter: the stepping thread makes it again beside the workers, whatever
// the call (dispatches), and it writes to guest memory only what a kernel writes for it (GuestMem::with_span_mut, ppoll).
fn alongside(core: Core, mem: &crate::guest::GuestMem) -> bool {
    match core.x(8) {
        // write, nanosleep, clock_gettime, clock_nanosleep, sched_yield, getpid, gettid
        64 | 101 | 113 | 115 | 124 | 172 | 178 => true,
        // futex: the wakes and requeues of a private futex (FUTEX_WAKE, FUTEX_REQUEUE, FUTEX_WAKE_BITSET with FUTEX_PRIVATE_FLAG), which read no
        // word of guest memory (thread.rs), and the waits of a private futex (FUTEX_WAIT, FUTEX_WAIT_BITSET) on a word of the direct region, which they read
        // with an atomic load (GuestMem::load_u32): a wake comes back to the stepping thread as a call, after the store it follows.
        98 => {
            let op = core.x(1);
            op & 128 != 0 && (matches!(op & 127, 1 | 3 | 10) || (matches!(op & 127, 0 | 9) && mem.load_u32(core.x(0)).is_some()))
        }
        _ => false,
    }
}

impl ArmuLinux {
    // Whether the current thread goes to a worker: one is attached, the run is one that workers may run (linux.h), and the thread is not inside a
    // call that runs again (Wait::Retry, Wait::Poll). Such a thread only makes its call again: the stepping thread makes it beside the workers. On
    // a worker, the call of another thread handled with the workers stopped could stop its slice before it reaches its own, and the end of
    // that slice starts the count of waiting turns again: threads that all wait in such calls would turn for ever (Settles in
    // workers_retry.cfg of proofs/sched; FixRetryHome).
    pub(crate) fn dispatches(&self) -> bool {
        self.board().is_some_and(|b| b.attached())
            && self.procs.get(self.cur).is_some_and(|p| !matches!(p.th.wait, Wait::Retry | Wait::Poll))
            && self.procs.len() == 1
            && !self.exact
            && !self.state.source.on()
            && self.state.source.limit.get() == 0
            && self.state.hostcall_region_size.get() == 0
            && self.state.touch.try_borrow().is_ok_and(|t| t.frames == 0)
    }

    // Gives the current thread to a free worker for a slice, held against the budget from here until it ends, and the turn to the next thread. With no free worker the stepping thread
    // waits for one to post, and the thread keeps its turn (Dispatch of proofs/sched; FixSliceBudget, FixHandOut).
    pub(crate) fn dispatch(&mut self, budget: u64, used: &mut u64) {
        let (Some(p), Some(board)) = (self.procs.get(self.cur), self.board()) else { return };
        // The core says what a run executed (armu_event.ran): a slice is a whole SLICE, reserved here and charged what it ran when it ends (collect).
        let given = if budget != 0 { SLICE.min(budget.saturating_sub(*used)) } else { SLICE };
        if given == 0 {
            return;
        }
        let (cpu, tid) = (p.core.lend(), p.th.tid);
        let began = p.h.clock(ARMU_HOST_CLOCK_MONOTONIC);
        if !board.assign(cpu, given, tid) {
            board.wait_posted(LOOK_AGAIN);
            self.collect();
            return;
        }
        #[cfg(armuser_sched_trace)]
        self.trace(crate::trace::DISPATCH, &[tid as u32, given as u32]);
        *used = used.saturating_add(given);
        self.lent += 1;
        if let Some(p) = self.procs.get_mut(self.cur) {
            p.th.worker = Worker::Running { began, given };
        }
        self.waiting = 0;
        self.next();
    }

    // Takes what the workers posted: each end goes to its thread, which handles it at its next turn, and the slot is free. The host's clock is read
    // here, on the stepping thread, for the time the slices took (the posts of WorkerPost of proofs/sched, taken at the top of an iteration).
    pub(crate) fn collect(&mut self) {
        if self.lent == 0 {
            return;
        }
        let mut now = None;
        while let Some((tid, ended)) = self.board().and_then(|b| b.take()) {
            self.lent -= 1;
            let now = *now.get_or_insert_with(|| self.procs.first().map_or(-1, |p| p.h.clock(ARMU_HOST_CLOCK_MONOTONIC)));
            // What the slice gives back: what it was given and did not run, or less than nothing for what it ran past it (the core's slack,
            // armu_cpu_run), which the step is charged too. A thread that ended meanwhile (its process ended) has nothing left to hand the end
            // to, and its slice stays charged whole.
            let mut back = 0i64;
            if let Some(t) = self.procs.iter_mut().flat_map(|p| p.each_thread_mut()).find(|t| t.tid == tid) {
                if let Worker::Running { began, given } = t.worker {
                    back = i64::try_from(given).unwrap_or(i64::MAX).saturating_sub(i64::try_from(ended.ran).unwrap_or(i64::MAX));
                    let ns = if began >= 0 && now >= began { u64::try_from(now - began).unwrap_or(0) } else { 0 };
                    t.worker = Worker::Posted { ended, ns };
                }
            }
            self.refund = self.refund.saturating_add(back);
            #[cfg(armuser_sched_trace)]
            self.trace(crate::trace::POST, &[tid as u32, crate::trace::end_code(ended.result, &ended.event()), back as u32]);
        }
    }

    // Takes what the slices that ended did not run off what the step was charged, and adds what they ran past what they were given (collect).
    pub(crate) fn take_refund(&mut self, used: &mut u64) {
        let back = std::mem::take(&mut self.refund);
        if back == 0 {
            return;
        }
        *used = if back > 0 { used.saturating_sub(back.unsigned_abs()) } else { used.saturating_add(back.unsigned_abs()) };
        #[cfg(armuser_sched_trace)]
        self.trace(crate::trace::REFUND, &[back as u32]);
    }

    // Stops every worker and takes what they posted: no guest code runs from here until a thread is given to a worker again (Quiesce of
    // proofs/sched; FixQuiesce).
    pub(crate) fn quiesce(&mut self) {
        if self.lent == 0 {
            return;
        }
        #[cfg(armuser_sched_trace)]
        self.trace(crate::trace::QUIESCE, &[]);
        if let Some(b) = self.board() {
            b.stop_all();
        }
        self.collect();
        #[cfg(armuser_sched_trace)]
        self.trace(crate::trace::QUIESCE_END, &[]);
    }

    // Lets every slice handed out run out and takes what the workers posted, without asking any to stop: the step that gave them holds what
    // they were given until they end (Ends of proofs/sched; FixDrain).
    pub(crate) fn drain(&mut self) {
        if self.lent == 0 {
            return;
        }
        if let Some(b) = self.board() {
            b.drain();
        }
        self.collect();
    }

    // Whether a thread of the run is with a worker or has an end from one to handle (LentOut of proofs/sched; FixLentOut).
    pub(crate) fn lent_out(&self) -> bool {
        self.lent != 0 || self.procs.iter().flat_map(|p| p.each_thread()).any(|t| t.worker != Worker::None)
    }

    // The turn of the current thread when a worker has its cpu or handed it back. False when the thread is on the stepping thread (the first two
    // branches of LoopTop of proofs/sched).
    pub(crate) fn worker_turn(&mut self, used: &mut u64) -> bool {
        let Some(worker) = self.procs.get(self.cur).map(|p| p.th.worker) else { return false };
        match worker {
            Worker::None => false,
            Worker::Running { .. } => {
                self.pass_running();
                true
            }
            Worker::Posted { ended, ns } => {
                if let Some(p) = self.procs.get_mut(self.cur) {
                    p.th.worker = Worker::None;
                }
                self.ended(ended, ns, used);
                true
            }
        }
    }

    // The thread runs on a worker: its turn passes. When every other thread has passed its turn waiting since anything ran and no end waits to be
    // handled, the stepping thread blocks until a worker posts.
    fn pass_running(&mut self) {
        let threads = self.threads();
        let mut running = 0;
        let mut posted = false;
        for t in self.procs.iter().flat_map(|p| p.each_thread()) {
            match t.worker {
                Worker::Running { .. } => running += 1,
                Worker::Posted { .. } => posted = true,
                Worker::None => {}
            }
        }
        if !posted && self.waiting + running >= threads {
            if let Some(b) = self.board() {
                b.wait_posted(LOOK_AGAIN);
            }
            self.collect();
        }
        self.next();
    }

    // What ended the slice a worker ran, handled as the end of a stretch of the stepping thread (ArmuLinux::turn): a system call, a fault, the end
    // of the slice. The slice itself was charged when it was handed out and given back what it did not run when it was taken (Ended of
    // proofs/sched).
    fn ended(&mut self, ended: Ended, ns: u64, used: &mut u64) {
        let Some(p) = self.procs.get_mut(self.cur) else { return };
        let core = p.core;
        let ev = ended.event();
        let beside = ended.result == ARMU_OK && ev.kind == ARMU_EV_SYSCALL && alongside(core, &p.mem);
        #[cfg(armuser_sched_trace)]
        {
            let w = crate::trace::call_words(crate::trace::end_code(ended.result, &ev), core);
            self.trace(crate::trace::ENDED, &[w[0], w[1], w[2], w[3], w[4], w[5], w[6], w[7], u32::from(beside)]);
        }
        let Some(p) = self.procs.get_mut(self.cur) else { return };
        p.cpu_ns = p.cpu_ns.saturating_add(ns);
        p.h.state().ran_ns.set(p.h.state().ran_ns.get().saturating_add(ns));
        p.th.cpu_ns = p.th.cpu_ns.saturating_add(ns);
        p.fire_cpu_timers();
        if ended.result != ARMU_OK {
            let why = format!("core: {}", crate::guest::strerror(ended.result));
            return self.stop(ARMU_STOP_INTERNAL, &why);
        }
        match ev.kind {
            ARMU_EV_SYSCALL => {
                if !beside {
                    self.quiesce();
                } else if let Some(b) = self.board() {
                    b.handled();
                }
                *used = used.saturating_add(ARMU_LINUX_CALL_COST);
                (self.stretch, self.turn_ran, self.stretch_left) = (FIRST_STRETCH, 0, 0);
                self.syscall();
            }
            // The slice ran out or was stopped: the turn goes to the next thread, and the monitor goes as it does at the end of a slice.
            ARMU_EV_YIELD => {
                self.waiting = 0;
                if self.procs.get(self.cur).is_some_and(|p| p.threads() > 1) {
                    core.clear_exclusive();
                }
                self.next();
            }
            ARMU_EV_FAULT | ARMU_EV_NO_FRAME => {
                self.quiesce();
                *used = used.saturating_add(ARMU_LINUX_CALL_COST);
                (self.stretch, self.turn_ran, self.stretch_left) = (FIRST_STRETCH, 0, 0);
                self.fault(&ev, core);
            }
            k => self.stop(ARMU_STOP_INTERNAL, &format!("core: unexpected event {} on a worker", k)),
        }
    }
}
