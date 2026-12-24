// Signals and the descriptors that report events: handlers, masks, delivery between processes and threads, signalfd and inotify.
// The rows of the call table (table.rs) that belong to this group, one each. The state of
// signalfd, rt_sigsuspend and the sigqueue calls is in sigevents_state.rs.
use crate::syscall::*;
use crate::Proc;

pub(crate) const ROWS: &[Call] = &[
    call("rt_sigreturn", "", &[], &[], |p, _| p.rt_sigreturn()),
    call("kill", "", &[], &[], kernel!("kill")),
    call("tkill", "", &[], &[], kernel!("tkill")),
    call("tgkill", "", &[], &[], kernel!("tgkill")),
    call("sigaltstack", "", &[bits("ss_flags", 16, &[("SS_ONSTACK", 1), ("SS_DISABLE", 2)], &[("SS_AUTODISARM", 0x8000_0000)])], &[], |p, a| {
        p.sigaltstack(a[0], a[1])
    }),
    call(
        "rt_sigaction",
        "",
        // rt_sigaction keeps these flags and clears the others. Without SA_RESTORER the frame returns through the layer's own trampoline.
        &[bits(
            "sa_flags",
            16,
            &[
                ("SA_NOCLDSTOP", 1),
                ("SA_NOCLDWAIT", 2),
                ("SA_SIGINFO", 4),
                ("SA_RESTORER", 0x0400_0000),
                ("SA_ONSTACK", 0x0800_0000),
                ("SA_RESTART", 0x1000_0000),
                ("SA_NODEFER", 0x4000_0000),
                ("SA_RESETHAND", 0x8000_0000),
            ],
            &[],
        )],
        &[],
        |p, a| p.rt_sigaction(a[0], a[1], a[2], a[3]),
    ),
    call("rt_sigprocmask", "", &[], &[], |p, a| p.rt_sigprocmask(a[0], a[1], a[2], a[3])),
    call("rt_sigpending", "", &[], &[], |p, a| p.rt_sigpending(a[0], a[1])),
    call("signalfd4", "", &[bits("flags", 8, &[("SFD_NONBLOCK", 0o4000), ("SFD_CLOEXEC", 0o2000000)], &[])], &[], |p, a| {
        super::sigevents_state::signalfd4(p, a[0], a[1], a[2], a[3])
    }),
    call("rt_sigsuspend", "", &[], &[], |p, a| super::sigevents_state::suspend(p, a[0], a[1])),
    call("rt_sigtimedwait", "clock", &[], &[], |p, a| p.rt_sigtimedwait(a[0], a[1], a[2], a[3])),
    // The siginfo is kept as si_code and the 16 bytes at 16 (Proc::post_tail): the others stop the run.
    call(
        "rt_sigqueueinfo",
        "",
        &[],
        &["with an si_errno or bytes of the siginfo past its value", "with a positive si_code on a fault, child or I/O signal"],
        kernel!("rt_sigqueueinfo"),
    ),
    call(
        "rt_tgsigqueueinfo",
        "",
        &[],
        &["with an si_errno or bytes of the siginfo past its value", "with a positive si_code on a fault, child or I/O signal"],
        kernel!("rt_tgsigqueueinfo"),
    ),
    // The layer has no source of file-change events (sigevents_state.rs).
    todo("inotify_init1", ARMU_ERRNO_ENOSYS),
    todo("inotify_add_watch", ARMU_ERRNO_ENOSYS),
    todo("inotify_rm_watch", ARMU_ERRNO_ENOSYS),
];

// SIGKILL and SIGSTOP can be neither blocked nor waited for.
const KILL_AND_STOP: u64 = (1 << 8) | (1 << 18);

impl Proc {
    // rt_sigtimedwait: takes one signal of the set that is pending for this thread or its process, in the order a kernel dequeues in
    // (sigevents_state::take), and returns its number. With none pending the call waits for one until the timeout (none: for ever; zero:
    // not at all) and fails with EAGAIN when the time is out. A signal that is not in the set and has a handler interrupts the wait (EINTR) as it does
    // any wait. The signal is taken before the siginfo is written, so a bad info address fails with EFAULT and the signal is gone, as in a kernel.
    pub(crate) fn rt_sigtimedwait(&mut self, set: u64, info: u64, timeout: u64, setsize: u64) -> i64 {
        if setsize != 8 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let Some(want) = self.mem.read_u64(set).map(|w| w & !KILL_AND_STOP) else { return err(ARMU_ERRNO_EFAULT) };
        let limit = if timeout == 0 {
            None
        } else {
            match self.timespec(timeout) {
                Ok(ns) => Some(ns),
                Err(e) => return e,
            }
        };
        let Some((sig, super::sigevents_state::Instance { info: [code, pid, status], tail })) = super::sigevents_state::take(self, want) else {
            let deadline = limit.map(|span| self.deadline(span));
            return match self.park(deadline) {
                crate::events::Parked::Waiting => 0,
                crate::events::Parked::Expired => err(ARMU_ERRNO_EAGAIN),
            };
        };
        if info != 0 {
            // struct siginfo: si_signo, si_errno, si_code, then si_pid, si_uid and, at 24, si_status of a child signal.
            let mut b = [0u8; 128];
            b[0..4].copy_from_slice(&(sig as u32).to_le_bytes());
            b[8..12].copy_from_slice(&code.to_le_bytes());
            b[16..20].copy_from_slice(&pid.to_le_bytes());
            b[20..24].copy_from_slice(&self.uid.to_le_bytes());
            b[24..28].copy_from_slice(&status.to_le_bytes());
            if let Some(tail) = tail {
                b[16..32].copy_from_slice(&tail); // the sender gave these bytes whole (post_tail in proc.rs)
            }
            if self.put(info, &crate::abi!(self, crate::a32::layout::wait_info(b), b)).is_none() {
                return err(ARMU_ERRNO_EFAULT);
            }
        }
        sig as i64
    }
}
