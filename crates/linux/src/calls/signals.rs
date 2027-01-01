#![forbid(unsafe_code)]

use super::sigevents_state;
use crate::answer::Answer;
use crate::fetch::{
    Named::{By, Bytes, Sized},
    TIMESPEC,
};
use crate::syscall::*;
use crate::Proc;
use armuser_linux_logic::args::Args;
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::signals::info::{EXTRA_BYTES, OWN_LAYOUT};
use armuser_linux_logic::signals::{Action, Mask, MaskChange, Pending, TimedWait, ACTION_FLAGS};

const QUEUE_LIMITS: &[&str] = &[EXTRA_BYTES, OWN_LAYOUT];

pub(crate) const ROWS: &[Call] = &[
    typed("rt_sigreturn", "", &[], &[], &[By(|p, _| p.name_sigreturn())], |p, _| {
        p.rt_sigreturn();
        Ok(0)
    }),
    typed("kill", "kill", &[], &[], &[], kernel!("kill")),
    typed("tkill", "kill", &[], &[], &[], kernel!("tkill")),
    typed("tgkill", "kill", &[], &[], &[], kernel!("tgkill")),
    typed(
        "sigaltstack",
        "",
        &[bits("ss_flags", 16, &[("SS_ONSTACK", 1), ("SS_DISABLE", 2), ("SS_AUTODISARM", 0x8000_0000)], &[])],
        &[],
        &[Bytes(0, 24), Bytes(1, 24)],
        |p, [new, old, ..]| p.sigaltstack(new, old),
    ),
    typed("rt_sigaction", "", &[bits("sa_flags", 16, ACTION_FLAGS, &[])], &[], &[Bytes(1, 32), Bytes(2, 32)], Proc::rt_sigaction),
    typed("rt_sigprocmask", "", &[], &[], &[Sized(1, 3, 1), Sized(2, 3, 1)], Proc::rt_sigprocmask),
    typed("rt_sigpending", "", &[], &[], &[Sized(0, 1, 1)], Proc::rt_sigpending),
    typed(
        "signalfd4",
        "",
        &[bits("flags", 8, &[("SFD_NONBLOCK", 0o4000), ("SFD_CLOEXEC", 0o2000000)], &[])],
        &[],
        &[Sized(1, 2, 1)],
        Proc::signalfd4,
    ),
    typed("rt_sigsuspend", "", &[], &[], &[Sized(0, 1, 1)], Proc::rt_sigsuspend),
    typed("rt_sigtimedwait", "clock", &[], &[], &[Sized(0, 3, 1), Bytes(1, 128), Bytes(2, TIMESPEC)], Proc::rt_sigtimedwait),
    typed("rt_sigqueueinfo", "", &[], QUEUE_LIMITS, &[Bytes(2, 128)], kernel!("rt_sigqueueinfo")),
    typed("rt_tgsigqueueinfo", "", &[], QUEUE_LIMITS, &[Bytes(3, 128)], kernel!("rt_tgsigqueueinfo")),
    // The layer has no source of file-change events.
    todo("inotify_init1", Errno::ENOSYS.get()),
    todo("inotify_add_watch", Errno::ENOSYS.get()),
    todo("inotify_rm_watch", Errno::ENOSYS.get()),
];

impl Proc {
    fn rt_sigaction(&mut self, args: Args) -> Answer {
        let q = Action::parse(args)?;
        let next = if q.new == 0 {
            None
        } else {
            let raw =
                crate::wire!(self, SignalAction, self.mem.read_array(q.new).map(crate::a32::layout::widen_action), self.mem.read_array::<32>(q.new));
            Some(q.checked(raw.ok_or(Errno::EFAULT)?)?)
        };
        let slot = q.sig.index();
        if q.old != 0 {
            let cur = self.sigactions.get(slot).copied().ok_or(Errno::EINVAL)?;
            crate::wire!(self, SignalAction, self.put(q.old, &crate::a32::layout::sigaction(&cur)), self.put(q.old, &cur)).ok_or(Errno::EFAULT)?;
        }
        if let Some(action) = next {
            *self.sigactions.get_mut(slot).ok_or(Errno::EINVAL)? = action;
            if matches!(self.arrives(q.sig.number()), crate::proc::Arrival::Ignored) {
                sigevents_state::discard(self, q.sig.number());
            }
        }
        Ok(0)
    }

    fn rt_sigprocmask(&mut self, args: Args) -> Answer {
        let q = MaskChange::parse(args)?;
        let set = if q.set == 0 { None } else { Some(self.mem.read_u64(q.set).ok_or(Errno::EFAULT)?) };
        let current = self.th.sigmask;
        let next = set.map(|word| q.update(current, word)).transpose()?;
        if q.old != 0 {
            self.put(q.old, &current.to_le_bytes()).ok_or(Errno::EFAULT)?;
        }
        if let Some(mask) = next {
            self.th.sigmask = mask.bits();
        }
        Ok(0)
    }

    fn rt_sigpending(&mut self, args: Args) -> Answer {
        let q = Pending::parse(args)?;
        let waiting = (self.th.pending | self.pending) & self.th.sigmask;
        self.put(q.set, waiting.to_le_bytes().get(..q.len).ok_or(Errno::EINVAL)?).ok_or(Errno::EFAULT)?;
        Ok(0)
    }

    fn rt_sigtimedwait(&mut self, args: Args) -> Answer {
        let q = TimedWait::parse(args)?;
        let want = Mask::new(self.mem.read_u64(q.set).ok_or(Errno::EFAULT)?);
        let limit = if q.timeout == 0 { None } else { Some(self.read_timespec(q.timeout)?) };
        let Some((sig, instance)) = sigevents_state::dequeue(self, want.bits()) else {
            return self.wait_for_set(want, limit);
        };
        // A fault writing siginfo still consumes the signal.
        if q.info != 0 {
            let b = instance.wait_info(sig, self.uid);
            crate::abi!(self, self.put(q.info, &crate::a32::layout::wait_info(b)), self.put(q.info, &b)).ok_or(Errno::EFAULT)?;
        }
        Ok(sig.number())
    }

    fn wait_for_set(&mut self, want: Mask, limit: Option<i64>) -> Answer {
        let deadline = limit.map(|span| self.deadline(span));
        match self.park(deadline) {
            crate::events::Parked::Waiting => {
                self.th.timer_wait.signals = want.bits();
                Ok(0)
            }
            crate::events::Parked::Expired => Err(Errno::EAGAIN.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::Shared;
    use crate::{GUEST_LO, PAGE};

    fn process(test: impl FnOnce(&mut Proc)) {
        let host = Shared::new(Default::default());
        let mut p = Proc::bare(host.host(), 16 << 20, 0, 0, 32).unwrap();
        assert!(p.mem.take(GUEST_LO, PAGE));
        test(&mut p);
    }

    #[test]
    fn invalid_action_output_keeps_pending_signal_and_handler() {
        process(|p| {
            p.pending = 512;
            p.put(GUEST_LO, &1u64.to_le_bytes()).unwrap();
            assert_eq!(p.test_call(134, [9, 1, 0, 8, 0, 0]), Errno::EFAULT.negated());
            assert_eq!(p.test_call(134, [9, GUEST_LO, 0, 8, 0, 0]), Errno::EINVAL.negated());
            assert_eq!(p.test_call(134, [10, GUEST_LO, 1, 8, 0, 0]), Errno::EFAULT.negated());
            assert_eq!(p.pending, 512);
            assert_eq!(p.sigaction(10)[0], 0);
            assert_eq!(p.test_call(134, [10, GUEST_LO, 0, 8, 0, 0]), 0);
            assert_eq!(p.pending, 0);
        });
    }

    #[test]
    fn mask_checks_set_then_operation_then_old_mask() {
        process(|p| {
            p.th.sigmask = 42;
            assert_eq!(p.test_call(135, [9, 1, 1, 7, 0, 0]), Errno::EINVAL.negated());
            assert_eq!(p.test_call(135, [9, 1, 1, 8, 0, 0]), Errno::EFAULT.negated());
            assert_eq!(p.test_call(135, [9, GUEST_LO, 1, 8, 0, 0]), Errno::EINVAL.negated());
            assert_eq!(p.test_call(135, [2, GUEST_LO, 1, 8, 0, 0]), Errno::EFAULT.negated());
            assert_eq!(p.test_call(135, [9, 0, GUEST_LO, 8, 0, 0]), 0);
            assert_eq!(p.mem.read_u64(GUEST_LO), Some(42));
            assert_eq!(p.th.sigmask, 42);
        });
    }

    #[test]
    fn wait_reads_timeout_before_dequeue_and_writes_info_after() {
        process(|p| {
            p.pending = 512;
            p.put(GUEST_LO, &512u64.to_le_bytes()).unwrap();
            assert_eq!(p.test_call(137, [GUEST_LO, 1, 1, 8, 0, 0]), Errno::EFAULT.negated());
            assert_eq!(p.pending, 512);
            assert_eq!(p.test_call(137, [GUEST_LO, 1, 0, 8, 0, 0]), Errno::EFAULT.negated());
            assert_eq!(p.pending, 0);
        });
    }
}
