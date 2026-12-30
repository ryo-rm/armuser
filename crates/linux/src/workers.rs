#![forbid(unsafe_code)]
// A worker runs a lent cpu and posts its event to the board. The stepping thread takes the post at the guest thread's next turn.
// ArmuLinux::handle and settle act on both kinds of stretch. Only prepare_call decides whether a worker may keep running beside a call.
//
// The budget. A slice is SLICE, or what is left of the step's budget, reserved when it is handed out and charged what it ran (armu_event.ran) when
// it ends, less or more than it was given: the step that ends at its budget lets the slices it handed out end first (Board::drain); any other
// end stops them (Board::stop_all).
//
// proofs/sched models the functions of this file under their names (Dispatches, Dispatch, Ended, the Fix* constants of the workers): a change
// to one changes the operator that names it there, in the same pull request.
#[path = "board.rs"]
pub(crate) mod board;

use crate::guest::Core;
use crate::host::ARMU_HOST_CLOCK_MONOTONIC;
use crate::thread::Worker;
use crate::{ArmuLinux, Piece, ARMU_STOP_INTERNAL, SLICE};
use armuser_core::ffi::{
    ARMU_EV_YIELD, ARMU_FAULT_FETCH, ARMU_FAULT_KIND_MASK, ARMU_FAULT_PROT, ARMU_FAULT_READ, ARMU_FAULT_WRITE, ARMU_OK, ARMU_YIELD_BUDGET,
};
use armuser_linux_logic::args::uint;
use board::Ended;
use core::time::Duration;

enum Pieces {
    Continue,
    Stop,
}

// Only this module can lend a cpu, even through a shared reference to a quiet run.
pub(crate) struct Dispatch(());

/// Holding the run prevents another dispatch until the guard is consumed.
pub(crate) struct Quiet<'a>(&'a mut ArmuLinux);
pub(crate) struct Beside<'a>(&'a mut ArmuLinux);

pub(crate) enum Company<'a> {
    Quiet(Quiet<'a>),
    Beside(Beside<'a>),
}

impl<'a> Quiet<'a> {
    // Whether the fault of a slice is for memory that the pages have by now: workers that run beside each other may fault on a page before the
    // turn of the first of them gives it memory. The instruction changed nothing and runs again. A fault of permission is never one.
    pub(crate) fn touched_since(&self, ev: &armuser_core::ffi::RawEvent) -> bool {
        let kind = ev.code & ARMU_FAULT_KIND_MASK;
        if !matches!(kind, ARMU_FAULT_FETCH | ARMU_FAULT_READ | ARMU_FAULT_WRITE)
            || ev.code & ARMU_FAULT_PROT != 0
            || (kind == ARMU_FAULT_FETCH && ev.size == 0)
        {
            return false;
        }
        // An address with bit 55 clear ignores its top byte (cpu.h).
        let addr = if ev.addr >> 55 & 1 == 0 { ev.addr & 0x00ff_ffff_ffff_ffff } else { ev.addr };
        self.0.procs.get(self.0.cur).is_some_and(|p| p.mem.touched(addr, u64::from(ev.size)))
    }

    pub(crate) fn run(&self) -> &ArmuLinux {
        self.0
    }

    pub(crate) fn into_run(self) -> &'a mut ArmuLinux {
        self.0
    }
}

impl<'a> Company<'a> {
    pub(crate) fn into_run(self) -> &'a mut ArmuLinux {
        match self {
            Self::Quiet(q) => q.into_run(),
            Self::Beside(b) => b.0,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Origin {
    Here,
    Worker,
}

fn since(from: i64, now: i64) -> u64 {
    if from >= 0 && now >= from {
        now.abs_diff(from)
    } else {
        0
    }
}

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
            let op = uint(core.x(1));
            op & 128 != 0 && (matches!(op & 127, 1 | 3 | 10) || (matches!(op & 127, 0 | 9) && mem.load_u32(core.x(0)).is_some()))
        }
        _ => false,
    }
}

impl crate::Proc {
    // A posted call is still pending, but the CPU time up to its post belongs before the stop.
    pub(crate) fn freeze_posts(&mut self) {
        let mut elapsed = 0u64;
        for t in self.each_thread_mut() {
            if let Worker::Posted { ns, .. } = &mut t.worker {
                t.cpu_ns = t.cpu_ns.saturating_add(*ns);
                elapsed = elapsed.saturating_add(core::mem::take(ns));
            }
        }
        self.cpu_ns = self.cpu_ns.saturating_add(elapsed);
        self.h.state().ran_ns.set(self.h.state().ran_ns.get().saturating_add(elapsed));
        self.fire_cpu_timers();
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
            && self.procs.get(self.cur).is_some_and(|p| !p.th.resumed())
            && self.procs.len() == 1
            && !self.procs.get(self.cur).is_some_and(|p| p.mem.writes_files())
            && !self.exact
            && !self.state.source.on()
            && self.state.source.limit.get() == 0
            && self.state.hostcall_region_size.get() == 0
            && self.state.touch.try_borrow().is_ok_and(|t| t.frames == 0)
    }

    // Gives the current thread to a free worker for a slice, held against the budget from here until it ends, and the turn to the next thread. With no free worker the stepping thread
    // waits for one to post, and the thread keeps its turn (Dispatch of proofs/sched; FixSliceBudget, FixHandOut).
    pub(crate) fn dispatch(&mut self, budget: u64, used: &mut u64) {
        self.drop_stale_code();
        let (Some(p), Some(board)) = (self.procs.get(self.cur), self.board()) else { return };
        let slice = if p.th.slice_rest != 0 { p.th.slice_rest } else { SLICE };
        let whole = if budget != 0 { slice.min(budget.saturating_sub(*used)) } else { slice };
        let given = if self.profile { whole.min(p.profile_left()) } else { whole };
        if given == 0 {
            return;
        }
        let (cpu, tid) = (p.core.lend(Dispatch(())), p.th.tid);
        let began = p.h.clock(ARMU_HOST_CLOCK_MONOTONIC);
        if !board.assign(cpu, given, tid) {
            board.wait_posted(LOOK_AGAIN);
            self.collect();
            return;
        }
        #[cfg(armuser_sched_trace)]
        self.trace(crate::trace::DISPATCH, &[uint(tid.cast_unsigned()), uint(whole)]);
        *used = used.saturating_add(whole);
        self.lent = self.lent.saturating_add(1);
        if let Some(p) = self.procs.get_mut(self.cur) {
            p.th.worker = Worker::Running { began, piece: began, given, left: whole };
            p.th.slice_rest = 0;
        }
        self.waiting = 0;
        self.next();
    }

    pub(crate) fn collect(&mut self) -> bool {
        self.collect_ends(Pieces::Continue)
    }

    fn collect_ends(&mut self, pieces: Pieces) -> bool {
        if self.lent == 0 {
            return false;
        }
        let mut now = None;
        let mut again = false;
        while let Some((tid, ended)) = self.board().and_then(|b| b.take()) {
            self.lent = self.lent.saturating_sub(1);
            let now = *now.get_or_insert_with(|| self.procs.first().map_or(-1, |p| p.h.clock(ARMU_HOST_CLOCK_MONOTONIC)));
            let back = self.posted(tid, ended, now);
            if matches!(pieces, Pieces::Continue) && self.next_piece(tid, ended, now) {
                again = true;
                continue;
            }
            self.refund = self.refund.saturating_add(back);
            #[cfg(armuser_sched_trace)]
            self.trace(
                crate::trace::POST,
                &[uint(tid.cast_unsigned()), crate::trace::end_code(ended.result, &ended.event()), uint(back.cast_unsigned())],
            );
        }
        again
    }

    fn posted(&mut self, tid: i64, ended: Ended, now: i64) -> i64 {
        let profile = self.profile;
        let Some(p) = self.procs.iter_mut().find(|p| p.each_thread().any(|t| t.tid == tid)) else { return 0 };
        let Some(t) = p.each_thread_mut().find(|t| t.tid == tid) else { return 0 };
        let Worker::Running { began, piece, given, left } = t.worker else { return 0 };
        t.worker = Worker::Posted { ended, began, ns: since(began, now), given, left };
        if profile && ended.result == ARMU_OK {
            p.profile_ran_of(tid, ended.ran, since(piece, now));
        }
        i64::try_from(left).unwrap_or(i64::MAX).saturating_sub(i64::try_from(ended.ran).unwrap_or(i64::MAX))
    }

    fn next_piece(&mut self, tid: i64, ended: Ended, now: i64) -> bool {
        if !self.profile || ended.result != ARMU_OK || ended.kind != ARMU_EV_YIELD || ended.code != ARMU_YIELD_BUDGET {
            return false;
        }
        let Some(at) = self.procs.iter().position(|p| p.each_thread().any(|t| t.tid == tid)) else { return false };
        let Some(p) = self.procs.get(at).filter(|p| p.job == crate::proc::Job::Running) else { return false };
        let Some(t) = p.each_thread().find(|t| t.tid == tid) else { return false };
        let Worker::Posted { began, left, .. } = t.worker else { return false };
        if ended.ran >= left {
            return false;
        }
        let rest = left.abs_diff(ended.ran);
        let given = rest.min(p.profile_left_of(t));
        let cpu = t.core.lend(Dispatch(()));
        if given == 0 || !self.board().is_some_and(|b| b.assign(cpu, given, tid)) {
            return false;
        }
        self.lent = self.lent.saturating_add(1);
        if let Some(t) = self.procs.get_mut(at).and_then(|p| p.each_thread_mut().find(|t| t.tid == tid)) {
            t.worker = Worker::Running { began, piece: now, given, left: rest };
        }
        true
    }

    // Takes what the slices that ended did not run off what the step was charged, and adds what they ran past what they were given (collect).
    pub(crate) fn take_refund(&mut self, used: &mut u64) {
        let back = core::mem::take(&mut self.refund);
        if back == 0 {
            return;
        }
        *used = if back > 0 { used.saturating_sub(back.unsigned_abs()) } else { used.saturating_add(back.unsigned_abs()) };
        #[cfg(armuser_sched_trace)]
        self.trace(crate::trace::REFUND, &[uint(back.cast_unsigned())]);
    }

    // Stops every worker and takes what they posted: no guest code runs from here until a thread is given to a worker again (Quiesce of
    // proofs/sched; FixQuiesce).
    fn quiesce(&mut self) {
        #[cfg(armuser_sched_trace)]
        self.trace(crate::trace::QUIESCE, &[]);
        if let Some(b) = self.board() {
            b.stop_all();
        }
        self.collect_ends(Pieces::Stop);
        #[cfg(armuser_sched_trace)]
        self.trace(crate::trace::QUIESCE_END, &[]);
    }

    #[inline]
    pub(crate) fn quiet(&mut self) -> Quiet<'_> {
        if self.lent != 0 {
            self.quiesce();
        }
        Quiet(self)
    }

    // Only retried calls can reach the stepping thread beside workers. A post must pass alongside first.
    #[inline]
    pub(crate) fn prepare_call(&mut self, from: Origin) -> Company<'_> {
        let beside = match from {
            Origin::Here => self.lent != 0,
            Origin::Worker => {
                let allowed = self.procs.get(self.cur).is_some_and(|p| alongside(p.core, &p.mem));
                #[cfg(armuser_sched_trace)]
                self.trace_ended(1, u32::from(allowed));
                if allowed {
                    if let Some(board) = self.board() {
                        board.handled();
                    }
                }
                allowed
            }
        };
        if beside {
            Company::Beside(Beside(self))
        } else {
            Company::Quiet(self.quiet())
        }
    }

    pub(crate) fn drain(&mut self) {
        while self.lent != 0 {
            if let Some(b) = self.board() {
                b.drain();
            }
            if !self.collect() {
                break;
            }
        }
    }

    // Whether a thread of the run is with a worker or has an end from one to handle (LentOut of proofs/sched; FixLentOut).
    pub(crate) fn lent_out(&self) -> bool {
        self.lent != 0 || self.procs.iter().filter(|p| p.in_rotation()).flat_map(|p| p.each_thread()).any(|t| t.worker != Worker::None)
    }

    // A running worker passes its turn. A posted slice is handled here (LoopTop of proofs/sched).
    pub(crate) fn worker_turn(&mut self, used: &mut u64) {
        let Some(worker) = self.procs.get(self.cur).map(|p| p.th.worker) else { return };
        match worker {
            Worker::None => {}
            Worker::Running { .. } => self.pass_running(),
            Worker::Posted { ended, ns, given, left, .. } => {
                if let Some(p) = self.procs.get_mut(self.cur) {
                    p.th.worker = Worker::None;
                }
                self.ended(ended, (ns, if left > given { left } else { 0 }), used);
            }
        }
    }

    // The thread runs on a worker: its turn passes. When every other thread has passed its turn waiting since anything ran and no end waits to be
    // handled, the stepping thread blocks until a worker posts.
    fn pass_running(&mut self) {
        let threads = self.rotation_size();
        let mut running = 0usize;
        let mut posted = false;
        for t in self.procs.iter().filter(|p| p.in_rotation()).flat_map(|p| p.each_thread()) {
            match t.worker {
                Worker::Running { .. } => running = running.saturating_add(1),
                Worker::Posted { .. } => posted = true,
                Worker::None => {}
            }
        }
        if !posted && self.waiting.saturating_add(running) >= threads {
            if let Some(b) = self.board() {
                b.wait_posted(LOOK_AGAIN);
            }
            self.collect();
        }
        self.next();
    }

    fn ended(&mut self, ended: Ended, (ns, left): (u64, u64), used: &mut u64) {
        let ev = ended.event();
        let Some(p) = self.procs.get_mut(self.cur) else { return };
        p.th.slice_rest = 0;
        p.cpu_ns = p.cpu_ns.saturating_add(ns);
        p.h.state().ran_ns.set(p.h.state().ran_ns.get().saturating_add(ns));
        p.th.cpu_ns = p.th.cpu_ns.saturating_add(ns);
        p.fire_cpu_timers();
        let ran = if ended.result == ARMU_OK { Ok(ev) } else { Err(ended.result) };
        let handled = self.handle(ran, Origin::Worker);
        // Piece and the decision do not encode that a worker can neither enter a host call nor end the step.
        if self.finish_piece(handled, Piece::Worker { left, ran: ended.ran }, used).is_some() {
            self.stop(ARMU_STOP_INTERNAL, "unexpected step return on a worker");
        }
    }
}
