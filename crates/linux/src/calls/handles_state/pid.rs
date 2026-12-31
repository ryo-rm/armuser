use super::super::hooks::Kind;
use super::super::{identity_state, sigevents_state};
use crate::answer::{Answer, Halt};
use crate::events::POLLIN;
use crate::host::{ArmuHostStat, ARMU_HOST_CLOCK_REALTIME};
use crate::{ArmuLinux, File, Proc, Special, CALLS_PER_TURN};
use alloc::rc::Rc;
use armuser_linux_logic::args::{int, Args};
use armuser_linux_logic::descriptors::handles::{PidGet, PidOpen, PidSignal, Scope};
use armuser_linux_logic::errno::Errno;
use core::cell::Cell;

const POLLRDNORM: u16 = 0x40;
const PIDFS_MAGIC: u64 = 0x5049_4446;

pub(super) struct PidState {
    pid: i64,
    pub(super) status: Cell<Status>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Status {
    Live,
    Exited,
    Reused,
}

pub(crate) struct PidFd {
    state: Rc<PidState>,
}

impl Kind for PidFd {
    fn poll(&self, _f: &File, events: u16, _pending: u64) -> u16 {
        if self.state.status.get() != Status::Live {
            events & (POLLIN | POLLRDNORM)
        } else {
            0
        }
    }

    fn stat(&self, p: &Proc, _f: &File) -> Option<ArmuHostStat> {
        let now = p.h.clock(ARMU_HOST_CLOCK_REALTIME).max(0);
        Some(ArmuHostStat {
            ino: self.state.pid.cast_unsigned(),
            mode: 0o700,
            nlink: 1,
            atime_ns: now,
            mtime_ns: now,
            ctime_ns: now,
            ..ArmuHostStat::default()
        })
    }
    fn fs_magic(&self) -> u64 {
        PIDFS_MAGIC
    }
    fn at(&self, _p: &mut Proc, _f: &File, _is_write: bool, _q: armuser_linux_logic::descriptors::handles::Transfer) -> Answer {
        Err(Errno::EINVAL.into())
    }
    fn truncate(&self, _p: &mut Proc, _f: &File, _length: i64) -> Answer {
        Err(Errno::EOPNOTSUPP.into())
    }
}

pub(super) fn open(k: &mut ArmuLinux, args: Args) -> Answer {
    let q = PidOpen::parse(args)?;
    let live = k.procs.iter().any(|p| p.pid == q.pid);
    let exited = !live && k.zombies.iter().any(|z| z.pid == q.pid);
    if !live && !exited {
        let thread = k.procs.iter().any(|p| p.each_thread().any(|t| t.tid == q.pid));
        return Err(if thread { Errno::ENOENT } else { Errno::ESRCH }.into());
    }
    let status = if exited { Status::Exited } else { Status::Live };
    install(k.procs.get_mut(k.cur).ok_or(Errno::ESRCH)?, q, status)
}

pub(crate) fn open_pidfd(me: &mut Proc, pid: i64) -> i64 {
    install(me, PidOpen { pid, flags: 0 }, Status::Live).map_or_else(|halt| me.halt(halt), u64::cast_signed)
}

fn install(me: &mut Proc, q: PidOpen, status: Status) -> Answer {
    let state = Rc::new(PidState { pid: q.pid, status: Cell::new(status) });
    {
        let mut g = me.h.state().handles.try_borrow_mut().map_err(|_| Halt::internal("pidfd table is in use"))?;
        g.pids.retain(|(_, w)| w.strong_count() > 0);
        g.pids.push((q.pid, Rc::downgrade(&state)));
    }
    let mut f = File::new(me.h, -1, 2 | q.flags);
    f.special = Some(Special::Pid(PidFd { state }));
    me.install(Rc::new(f), true, 0)
}

pub(crate) fn pid_of(p: &Proc, fd: i64) -> Result<i64, Errno> {
    lookup(p, fd, Errno::ECHILD)
}

fn lookup(p: &Proc, fd: i64, gone: Errno) -> Result<i64, Errno> {
    let Some(Special::Pid(pf)) = p.file(fd.cast_unsigned()).and_then(|f| f.special.as_ref()) else {
        return Err(Errno::EBADF);
    };
    if pf.state.status.get() == Status::Reused {
        return Err(gone);
    }
    Ok(pf.state.pid)
}

pub(super) fn send(k: &mut ArmuLinux, args: Args) -> Answer {
    let q = PidSignal::parse(args)?;
    let sender = k.procs.get(k.cur).ok_or(Errno::ESRCH)?;
    let pid = lookup(sender, i64::from(q.fd), Errno::ESRCH)?;
    let (sig, scope) = q.signal?;
    if q.info != 0 {
        return Err(sender.limit_halt("pidfd_send_signal", "with a siginfo", ""));
    }
    let Some(i) = k.procs.iter().position(|p| p.pid == pid) else {
        // An unreaped child still takes signals without effect.
        return k.zombies.iter().any(|z| z.pid == pid).then_some(0).ok_or(Errno::ESRCH.into());
    };
    let uid = identity_state::creds(sender)[0].real;
    if !k.procs.get(i).is_some_and(|t| identity_state::may_signal(sender, t, sig)) {
        return Err(Errno::EPERM.into());
    }
    if sig == 0 {
        return Ok(0);
    }
    let me = int(sender.pid.cast_unsigned()).cast_unsigned();
    let target = k.procs.get_mut(i).ok_or(Errno::ESRCH)?;
    match scope {
        Scope::Thread => {
            if !target.each_thread().any(|t| t.tid == pid) {
                return Err(Errno::ESRCH.into());
            }
            sigevents_state::post(target, pid, sig, sigevents_state::Instance::user(0, me, uid));
        }
        Scope::Process => target.post_user(sig, 0, me, uid),
    }
    if i != k.cur {
        k.calls = CALLS_PER_TURN;
    }
    Ok(0)
}

pub(super) fn get(k: &mut ArmuLinux, args: Args) -> Answer {
    let q = PidGet::parse(args)?;
    let caller = k.procs.get(k.cur).ok_or(Errno::ESRCH)?;
    let pid = lookup(caller, i64::from(q.fd), Errno::ESRCH)?;
    let target = k.procs.iter().find(|p| p.pid == pid).ok_or(Errno::ESRCH)?;
    let same = identity_state::creds(caller)
        .into_iter()
        .zip(identity_state::creds(target))
        .all(|(c, t)| t.real == c.real && t.eff == c.real && t.saved == c.real);
    if !(identity_state::capable(caller, identity_state::CAP_SYS_PTRACE) || caller.pid == pid || same) {
        return Err(Errno::EPERM.into());
    }
    let file = target.file(i64::from(q.target).cast_unsigned()).cloned().ok_or(Errno::EBADF)?;
    let caller = k.procs.get_mut(k.cur).ok_or(Errno::ESRCH)?;
    caller.install(file, true, 0)
}
