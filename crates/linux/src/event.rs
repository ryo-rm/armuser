#![forbid(unsafe_code)]

use crate::workers::{Origin, Quiet};
use crate::{arm_only, ArmuLinux, Proc, ARMU_LINUX_CALL_COST, ARMU_STOP_INTERNAL};
use armuser_core::ffi::{
    RawEvent, ARMU_EV_FAULT, ARMU_EV_HOSTCALL, ARMU_EV_NO_FRAME, ARMU_EV_SYSCALL, ARMU_EV_YIELD, ARMU_FAULT_FETCH, ARMU_FAULT_KIND_MASK,
    ARMU_FAULT_PROT, ARMU_YIELD_BUDGET,
};

const NR_RT_SIGRETURN: u64 = 139;

pub(crate) enum Event<'a> {
    Call(&'a RawEvent),
    Fault(&'a RawEvent),
    SliceEnd,
    StopRequest,
    HostCall { addr: u64 },
    CoreError(i32),
    Unexpected(u32),
}

impl<'a> Event<'a> {
    pub(crate) fn of(ran: &'a Result<RawEvent, i32>) -> Self {
        let ev = match ran {
            Ok(ev) => ev,
            Err(code) => return Self::CoreError(*code),
        };
        match ev.kind {
            ARMU_EV_SYSCALL => Self::Call(ev),
            ARMU_EV_FAULT | ARMU_EV_NO_FRAME => Self::Fault(ev),
            ARMU_EV_YIELD if ev.code == ARMU_YIELD_BUDGET => Self::SliceEnd,
            ARMU_EV_YIELD => Self::StopRequest,
            ARMU_EV_HOSTCALL => Self::HostCall { addr: ev.addr },
            kind => Self::Unexpected(kind),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Entry {
    Svc,
    Trampoline,
    #[cfg(feature = "aarch32")]
    Helper(u32),
}

pub(crate) enum Faulted {
    Continues,
    Refetch,
    Over,
}

pub(crate) enum Delivery {
    Acted,
    Stop(crate::proc::StopSignal),
}

pub(crate) enum CallEnd {
    Signal(Delivery),
    Keep,
    Pass,
    Waiting { count: usize, pass: bool },
    Retry,
    Done,
}

pub(crate) enum Handled {
    Called(CallEnd),
    Faulted(Faulted),
    SliceEnd,
    StopRequest,
    HostCall,
    Stopped,
}

impl Handled {
    pub(crate) const fn cost(&self) -> u64 {
        match self {
            Self::Called(_) | Self::Faulted(_) | Self::HostCall => ARMU_LINUX_CALL_COST,
            Self::SliceEnd | Self::StopRequest | Self::Stopped => 0,
        }
    }
}

impl Proc {
    // A denied trampoline starts at the move before the svc. Both instructions must be retried together.
    pub(crate) fn rewind<const ARM: bool>(&self, entry: Entry) {
        match entry {
            #[cfg(feature = "aarch32")]
            Entry::Helper(pc) => self.core.update_arm(|s| s.r[15] = pc),
            #[cfg(feature = "aarch32")]
            Entry::Svc if ARM => self.rewind_svc(),
            Entry::Svc => self.core.set_pc(self.core.pc().wrapping_sub(4)),
            Entry::Trampoline => self.core.set_pc(self.core.pc().wrapping_sub(8)),
        }
    }
}

impl Quiet<'_> {
    // The signal frame can be on a non-executable stack. Only its own trampoline stands in for a call.
    fn at_signal_return(&self, ev: &RawEvent) -> bool {
        let run = self.run();
        ev.kind == ARMU_EV_FAULT
            && ev.code & (ARMU_FAULT_KIND_MASK | ARMU_FAULT_PROT) == ARMU_FAULT_FETCH | ARMU_FAULT_PROT
            && run.procs.get(run.cur).is_some_and(|p| arm_only!(p.core.native(), true) && p.at_trampoline(p.core.pc()))
    }

    fn handle_fault(self, ev: &RawEvent, from: Origin) -> Handled {
        if self.at_signal_return(ev) {
            let run = self.run();
            let Some(p) = run.procs.get(run.cur) else { return Handled::Stopped };
            p.core.set_x(8, NR_RT_SIGRETURN);
            p.core.set_pc(p.core.pc().wrapping_add(8));
            #[cfg(armuser_sched_trace)]
            run.trace_fault(from, 1);
            return self.signal_return();
        }
        #[cfg(armuser_sched_trace)]
        self.run().trace_fault(from, 4);
        if matches!(from, Origin::Worker) && self.touched_since(ev) {
            if let Some(board) = self.run().board() {
                board.ran_again();
            }
            return Handled::Faulted(Faulted::Continues);
        }
        self.fault(ev)
    }
}

impl ArmuLinux {
    fn unexpected(&mut self, kind: u32, from: Origin) -> Handled {
        let suffix = match from {
            Origin::Here => "",
            Origin::Worker => " on a worker",
        };
        self.stop(ARMU_STOP_INTERNAL, &format!("core: unexpected event {kind}{suffix}"));
        Handled::Stopped
    }

    #[inline(always)]
    pub(crate) fn handle(&mut self, ran: Result<RawEvent, i32>, from: Origin) -> Handled {
        let event = Event::of(&ran);
        #[cfg(armuser_sched_trace)]
        self.trace_event(&ran, &event, from);
        match event {
            Event::Call(ev) => self.prepare_call(from).svc(ev),
            Event::Fault(ev) => self.quiet().handle_fault(ev, from),
            Event::SliceEnd => Handled::SliceEnd,
            Event::StopRequest => Handled::StopRequest,
            // The origin carries no proof that dispatch excluded a run with a host-call region.
            Event::HostCall { .. } if matches!(from, Origin::Worker) => self.unexpected(ARMU_EV_HOSTCALL, from),
            Event::HostCall { addr } => {
                self.enter_hostcall(addr);
                Handled::HostCall
            }
            Event::CoreError(code) => {
                self.stop(ARMU_STOP_INTERNAL, &format!("core: {}", crate::guest::strerror(code)));
                Handled::Stopped
            }
            Event::Unexpected(kind) => self.unexpected(kind, from),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use armuser_core::ffi::ARMU_YIELD_STOP_REQUEST;

    fn raw(kind: u32, code: u32) -> Result<RawEvent, i32> {
        let mut ev = RawEvent::default();
        (ev.kind, ev.code, ev.addr) = (kind, code, 42);
        Ok(ev)
    }

    #[test]
    fn only_a_budget_yield_ends_the_slice() {
        assert!(matches!(Event::of(&raw(ARMU_EV_YIELD, ARMU_YIELD_BUDGET)), Event::SliceEnd));
        assert!(matches!(Event::of(&raw(ARMU_EV_YIELD, ARMU_YIELD_STOP_REQUEST)), Event::StopRequest));
        assert!(matches!(Event::of(&raw(ARMU_EV_YIELD, u32::MAX)), Event::StopRequest));
    }

    #[test]
    fn classification_preserves_the_fault_until_the_workers_stop() {
        let denied = ARMU_FAULT_FETCH | ARMU_FAULT_PROT;
        for kind in [ARMU_EV_FAULT, ARMU_EV_NO_FRAME] {
            assert!(matches!(Event::of(&raw(kind, denied)), Event::Fault(ev) if ev.kind == kind && ev.code == denied && ev.addr == 42));
        }
        assert!(matches!(Event::of(&raw(ARMU_EV_SYSCALL, 1)), Event::Call(_)));
        assert!(matches!(Event::of(&raw(ARMU_EV_HOSTCALL, 0)), Event::HostCall { addr: 42 }));
        assert!(matches!(Event::of(&raw(u32::MAX, 0)), Event::Unexpected(u32::MAX)));
        assert!(matches!(Event::of(&Err(-1)), Event::CoreError(-1)));
    }

    #[test]
    fn retry_starts_at_the_first_instruction_of_the_entry() -> Result<(), i32> {
        let state = crate::host::Shared::new(Default::default());
        let p = Proc::bare(state.host(), crate::ARMU_LINUX_MEMORY_BYTES_MIN, 0, 0, 32)?;
        for (entry, expected) in [(Entry::Svc, 12), (Entry::Trampoline, 8)] {
            p.core.set_pc(16);
            p.rewind::<false>(entry);
            assert_eq!(p.core.pc(), expected);
        }
        Ok(())
    }

    #[test]
    fn faults_and_calls_cost_one_call() {
        for t in [
            Handled::Called(CallEnd::Keep),
            Handled::HostCall,
            Handled::Faulted(Faulted::Continues),
            Handled::Faulted(Faulted::Refetch),
            Handled::Faulted(Faulted::Over),
        ] {
            assert_eq!(t.cost(), ARMU_LINUX_CALL_COST);
        }
        for t in [Handled::SliceEnd, Handled::StopRequest, Handled::Stopped] {
            assert_eq!(t.cost(), 0);
        }
    }
}
