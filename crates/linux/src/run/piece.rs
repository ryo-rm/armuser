#![forbid(unsafe_code)]

use super::*;
use crate::guest::{Budget, Core};
use armuser_core::ffi::{RawEvent, ARMU_EV_YIELD, ARMU_YIELD_BUDGET};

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
    Refetch(u64),
    Progress(u64),
    Rest(u64),
}

impl Decision {
    fn new(update: Update) -> Self {
        Self { pass: false, step: None, update, stop: None }
    }
}

// armu_cpu_run can pass an approximate budget by at most one page (cpu.h).
// Leave that much for an exact finish so a compiled checkpoint is never a scheduler event.
fn run_to(core: Core, limit: u64) -> Result<RawEvent, i32> {
    let slack = if arm_only!(core.native(), true) { 1024 } else { 2048 };
    if limit <= slack {
        return core.run_for(Budget::Exact(limit));
    }
    let head = core.run_for(Budget::Approximate(limit.abs_diff(slack)))?;
    if head.kind != ARMU_EV_YIELD || head.code != ARMU_YIELD_BUDGET || head.ran >= limit {
        return Ok(head);
    }
    let mut tail = core.run_for(Budget::Exact(limit.abs_diff(head.ran)))?;
    tail.ran = tail.ran.saturating_add(head.ran);
    Ok(tail)
}

impl Proc {
    // One nanosecond per executed instruction, including svc. Waits and scheduler charges take no CPU time.
    pub(crate) fn account_cpu(&mut self, ran: u64) {
        self.th.cpu_ns = self.th.cpu_ns.saturating_add(ran);
        self.account_process(ran);
    }

    pub(crate) fn account_process(&mut self, ran: u64) {
        self.cpu_ns = self.cpu_ns.saturating_add(ran);
        let total = &self.h.state().ran_ns;
        total.set(total.get().saturating_add(ran));
        self.fire_cpu_timers();
    }
}

pub(crate) enum Piece {
    Here { ran: u64 },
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

    #[inline(always)]
    fn stretch_limit(&self, p: &Proc, budget: u64, used: u64) -> u64 {
        let mut limit = SLICE.saturating_sub(self.turn_ran);
        if budget != 0 {
            limit = limit.min(budget.saturating_sub(used));
        }
        if self.profile {
            limit = limit.min(p.profile_left());
        }
        // CPU timers expire at the same instruction even if a step or sample splits the turn.
        for (at, _) in p.cpu_itimer.iter().flatten() {
            limit = limit.min(at.saturating_sub(p.cpu_ns).max(1));
        }
        limit
    }

    // Run one stretch of the current thread and handle its end. Some means the step returns.
    // Inlining turn, handle, finish_piece, settle and apply together avoids event copies (compiled getppid time ratio 0.961).
    #[inline(always)]
    pub(super) fn turn(&mut self, budget: u64, used: &mut u64) -> Option<u32> {
        if self.dispatches() {
            self.dispatch(budget, used);
            return None;
        }
        self.drop_stale_code();
        let limit = self.stretch_limit(self.procs.get(self.cur)?, budget, *used);
        let p = self.procs.get_mut(self.cur)?;
        p.th.slice_rest = 0;
        // A replay stop inside a stretch must resume it without a second timer poll.
        #[cfg(target_family = "wasm")]
        let (limit, split) = {
            let left = self.state.replay_limit.get().saturating_sub(self.state.ran_ns.get());
            if left == 0 {
                self.continuation = Continuation::Refetch;
                return Some(ARMU_LINUX_YIELD);
            }
            (limit.min(left), left < limit)
        };
        // A refetch resumes before the budget check. Zero would tell the core to run without a limit.
        let ran = run_to(p.core, limit.max(1));
        let count = ran.as_ref().map_or(0, |ev| ev.ran);
        *used = used.saturating_add(count);
        p.account_cpu(count);
        if self.profile && ran.is_ok() {
            p.profile_ran_of(p.th.tid, count);
        }
        let handled = self.handle(ran, Origin::Here);
        #[cfg(target_family = "wasm")]
        if split && matches!(handled, Handled::SliceEnd) {
            self.continuation = Continuation::Refetch;
            self.turn_ran = self.turn_ran.saturating_add(count);
            return Some(ARMU_LINUX_YIELD);
        }
        self.finish_piece(handled, Piece::Here { ran: count }, used)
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
            Handled::Faulted(Faulted::Refetch) => {
                let ran = match piece {
                    Piece::Here { ran } => ran,
                    Piece::Worker { .. } => 0,
                };
                Decision::new(Update::Refetch(ran))
            }
            Handled::Faulted(Faulted::Continues) => match piece {
                Piece::Here { ran } => self.progress(ran.saturating_add(ARMU_LINUX_CALL_COST)),
                Piece::Worker { .. } => Decision::new(Update::Progress(0)),
            },
            Handled::SliceEnd => match piece {
                Piece::Here { ran } => self.progress(ran),
                Piece::Worker { left, ran } => {
                    let rest = left.saturating_sub(ran);
                    Decision { pass: rest == 0, ..Decision::new(Update::Rest(rest)) }
                }
            },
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

    fn progress(&self, ran: u64) -> Decision {
        let total = self.turn_ran.saturating_add(ran);
        Decision { pass: total >= SLICE, ..Decision::new(Update::Progress(total)) }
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
            // Only the faulting instruction runs again when its page arrives.
            Update::Refetch(ran) => {
                self.turn_ran = self.turn_ran.saturating_add(ran);
                self.continuation = Continuation::Refetch;
            }
            Update::Rest(rest) => {
                self.waiting = 0;
                if let Some(p) = self.procs.get_mut(self.cur) {
                    p.th.slice_rest = rest;
                }
            }
            Update::Progress(ran) => {
                self.waiting = 0;
                self.turn_ran = ran;
            }
            Update::Call => {
                self.turn_ran = 0;
                self.waiting = 0;
                self.calls = self.calls.saturating_add(1);
            }
            Update::Waiting(n) => {
                self.turn_ran = 0;
                self.waiting = n;
            }
            Update::Retry => {
                self.turn_ran = 0;
                self.continuation = Continuation::Refetch;
            }
            Update::Reset => self.turn_ran = 0,
        }
    }
}
