#![forbid(unsafe_code)]

use super::*;
use crate::guest::Budget;

#[derive(Debug, PartialEq)]
pub(super) struct Decision {
    pub(super) pass: bool,
    pub(super) step: Option<u32>,
    pub(super) update: Update,
    pub(super) stop: Option<proc::StopSignal>,
}

#[derive(Debug, PartialEq)]
pub(super) enum Update {
    None,
    Reset,
    Call,
    Waiting(usize),
    Retry,
    Refetch,
    Fault(u64),
    Slice { ran: u64, stretch: u64, left: u64 },
    Rest(u64),
}

impl Decision {
    fn new(update: Update) -> Self {
        Self { pass: false, step: None, update, stop: None }
    }
}

pub(crate) struct Given {
    pub(super) stretch: u64,
    pub(super) slice: u64,
    pub(super) exact: bool,
    pub(super) cut_by_profile: bool,
}

pub(crate) enum Piece {
    Here { given: Given, ran: u64 },
    Worker { left: u64, ran: u64 },
}

impl ArmuLinux {
    // Before a thread of the current process runs: a store through another process's engine drops no decoded code of this one, so what may be
    // executed of its shared memory is decoded again when another process ran since it did.
    pub(crate) fn drop_stale_code(&mut self) {
        let Some(p) = self.procs.get(self.cur) else { return };
        if core::mem::replace(&mut self.ran_pid, p.pid) != p.pid {
            for (addr, n) in p.mem.shared_code() {
                p.core.invalidate(addr, n);
            }
        }
    }

    fn given(&self, budget: u64, used: u64) -> Given {
        let stretch = if self.stretch_left != 0 { self.stretch_left } else { self.stretch.clamp(FIRST_STRETCH, SLICE) };
        let given = if budget != 0 { stretch.min(budget.saturating_sub(used)) } else { stretch };
        let slice = if self.profile { given.min(self.procs.get(self.cur).map_or(u64::MAX, |p| p.profile_left())) } else { given };
        let cut_by_profile = slice < given;
        Given { stretch, slice, exact: self.exact, cut_by_profile }
    }

    // Run one stretch of the current thread and handle its end. Some means the step returns.
    // Inlining turn, handle, finish_piece, settle and apply together avoids event copies (compiled getppid time ratio 0.961).
    #[inline(always)]
    pub(super) fn turn(&mut self, budget: u64, used: &mut u64) -> Option<u32> {
        if self.dispatches() {
            self.dispatch(budget, used);
            return None;
        }
        let core = self.procs.get(self.cur).map(|p| p.core)?;
        self.drop_stale_code();
        if let Some(p) = self.procs.get_mut(self.cur) {
            p.th.slice_rest = 0;
        }
        let given = self.given(budget, *used);
        // Charge host monotonic time inside the core, excluding waits.
        let began = self.procs.get(self.cur).map_or(-1, |p| p.h.clock(host::ARMU_HOST_CLOCK_MONOTONIC));
        let ran = core.run_for(if given.exact { Budget::Exact(given.slice) } else { Budget::Approximate(given.slice) });
        *used = used.saturating_add(given.slice);
        let mut spent = 0;
        if let Some(p) = self.procs.get_mut(self.cur) {
            spent = u64::try_from(p.h.clock(host::ARMU_HOST_CLOCK_MONOTONIC).saturating_sub(began)).unwrap_or(0);
            if began >= 0 {
                p.cpu_ns = p.cpu_ns.saturating_add(spent);
                p.h.state().ran_ns.set(p.h.state().ran_ns.get().saturating_add(spent));
                p.th.cpu_ns = p.th.cpu_ns.saturating_add(spent);
                p.fire_cpu_timers();
            }
        }
        let count = ran.as_ref().map_or(0, |ev| ev.ran);
        if self.profile && ran.is_ok() {
            if let Some(p) = self.procs.get_mut(self.cur) {
                p.profile_ran(count, if began >= 0 { spent } else { 0 });
            }
        }
        let handled = self.handle(ran, Origin::Here);
        self.finish_piece(handled, Piece::Here { given, ran: count }, used)
    }

    #[inline(always)]
    pub(crate) fn finish_piece(&mut self, handled: Handled, piece: Piece, used: &mut u64) -> Option<u32> {
        *used = used.saturating_add(handled.cost());
        let decision = self.settle(handled, piece);
        self.apply(decision)
    }

    #[inline(always)]
    pub(super) fn settle(&self, handled: Handled, piece: Piece) -> Decision {
        match handled {
            Handled::Called(CallEnd::Keep) => Decision::new(Update::Call),
            Handled::Called(CallEnd::Pass) => Decision { pass: true, ..Decision::new(Update::Call) },
            Handled::Called(CallEnd::Waiting { count, pass }) => Decision { pass, ..Decision::new(Update::Waiting(count)) },
            Handled::Called(CallEnd::Signal(delivery)) => self.settle_signal(delivery, Update::Reset),
            Handled::Called(CallEnd::Retry) => Decision::new(Update::Retry),
            Handled::Called(CallEnd::Done) | Handled::Faulted(Faulted::Over) => Decision::new(Update::Reset),
            Handled::HostCall => Decision { pass: self.call_limit(), step: Some(ARMU_LINUX_HOSTCALL), ..Decision::new(Update::Call) },
            Handled::Faulted(Faulted::Refetch) => Decision::new(Update::Refetch),
            Handled::Faulted(Faulted::Continues) => {
                // A worker already had a whole turn. Here, count faults so a thread that keeps faulting cannot starve a peer.
                let Piece::Here { given, .. } = piece else { return Decision::new(Update::Fault(0)) };
                let charged = if given.exact { given.stretch } else { given.slice };
                let ran = self.turn_ran.saturating_add(charged).saturating_add(ARMU_LINUX_CALL_COST);
                Decision { pass: ran >= SLICE, ..Decision::new(Update::Fault(ran)) }
            }
            Handled::SliceEnd => self.slice_end(piece),
            Handled::StopRequest => {
                // The layer requests a worker stop itself. Only a stop of the stepping thread ends the step.
                let step = matches!(piece, Piece::Here { .. }).then_some(ARMU_LINUX_YIELD);
                Decision { pass: true, step, ..Decision::new(Update::Rest(0)) }
            }
            Handled::Stopped => Decision::new(Update::None),
        }
    }

    // Stopping a job leaves the accounting of the event that delivered the signal intact.
    fn settle_signal(&self, delivery: Delivery, update: Update) -> Decision {
        let stop = match delivery {
            Delivery::Stop(stop) if self.can_stop_job(stop) => Some(stop),
            Delivery::Stop(_) | Delivery::Acted => None,
        };
        Decision { stop, ..Decision::new(update) }
    }

    // Between stretches a signal has no slice to charge or reset.
    pub(crate) fn handle_signal(&mut self, delivery: Delivery) {
        self.apply(self.settle_signal(delivery, Update::None));
    }

    pub(super) fn call_limit(&self) -> bool {
        self.calls.saturating_add(1) >= CALLS_PER_TURN && self.rotation_size() > 1
    }

    fn slice_end(&self, piece: Piece) -> Decision {
        let (given, ran) = match piece {
            Piece::Here { given, ran } => (given, ran),
            Piece::Worker { left, ran } => {
                let rest = left.saturating_sub(ran);
                return Decision { pass: rest == 0, ..Decision::new(Update::Rest(rest)) };
            }
        };
        let Given { stretch, slice, exact, cut_by_profile } = given;
        // Exact steps complete a cut stretch before passing the turn. A profile sample can also split an inexact stretch.
        let ran = if !exact && cut_by_profile { ran.min(stretch) } else { slice };
        let total = self.turn_ran.saturating_add(ran);
        let left = if exact || cut_by_profile { stretch.saturating_sub(ran) } else { 0 };
        let stretch = if ran == stretch { self.stretch.clamp(FIRST_STRETCH, SLICE).saturating_mul(2) } else { self.stretch };
        Decision { pass: left == 0 && total >= SLICE, ..Decision::new(Update::Slice { ran: total, stretch, left }) }
    }

    #[inline(always)]
    pub(super) fn apply(&mut self, decision: Decision) -> Option<u32> {
        self.update(decision.update);
        if let Some(stop) = decision.stop {
            self.stop_job(stop);
        }
        if decision.pass {
            // A switch invalidates the monitor even if a peer stores the same value back.
            if let Some(p) = self.procs.get(self.cur).filter(|p| decision.step == Some(ARMU_LINUX_HOSTCALL) || p.threads() > 1) {
                p.core.clear_exclusive();
            }
            self.next();
        }
        decision.step
    }

    #[inline]
    fn update(&mut self, update: Update) {
        match update {
            Update::None => {}
            // A worker retries in a fresh slice. The stepping thread retains its unfinished stretch.
            Update::Refetch => self.continuation = Continuation::Refetch,
            Update::Rest(rest) => {
                self.waiting = 0;
                if let Some(p) = self.procs.get_mut(self.cur) {
                    p.th.slice_rest = rest;
                }
            }
            Update::Slice { ran, stretch, left } => {
                self.waiting = 0;
                (self.turn_ran, self.stretch, self.stretch_left) = (ran, stretch, left);
            }
            Update::Call => {
                self.reset_stretch(0);
                self.waiting = 0;
                self.calls = self.calls.saturating_add(1);
            }
            Update::Waiting(n) => {
                self.reset_stretch(0);
                self.waiting = n;
            }
            Update::Retry => {
                self.reset_stretch(0);
                self.continuation = Continuation::Refetch;
            }
            Update::Fault(ran) => {
                self.reset_stretch(ran);
                self.waiting = 0;
            }
            Update::Reset => self.reset_stretch(0),
        }
    }

    fn reset_stretch(&mut self, ran: u64) {
        (self.stretch, self.turn_ran, self.stretch_left) = (FIRST_STRETCH, ran, 0);
    }
}
