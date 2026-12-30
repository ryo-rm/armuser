#![forbid(unsafe_code)]

// A controlling terminal is inherited at fork. A process can give it up
// without leaving its session, and a later acquisition does not reattach it.
use super::{capable, creds, End, Pair, Proc, CAP_SYS_ADMIN};
use crate::answer::{Answer, Halt};
use crate::host::*;
use crate::thread::Wait;
use crate::ArmuLinux;
use alloc::rc::Rc;
use armuser_linux_logic::args::uint;
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::terminal::{Claim, Job, ReadAccess, Side};
use core::cell::Cell;

const SIGHUP: u64 = 1;
const SIGCONT: u64 = 18;
const SIGTTIN: u64 = 21;
const SIGTTOU: u64 = 22;
const SI_USER: i32 = 0;
const SI_KERNEL: i32 = 0x80;

pub(super) enum Access {
    Read,
    Write,
    SetGroup,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Attached,
    Released,
    HangingUp,
    HungUp,
}

pub(crate) struct Session {
    sid: i64,
    index: u32,
    foreground: Cell<i64>,
    state: Cell<State>,
}

impl Session {
    pub(crate) fn held_group(&self) -> Option<i64> {
        (self.state.get() != State::Released).then(|| self.foreground.get())
    }

    fn hangup_target(&self, p: &Proc) -> bool {
        p.sid == self.sid && p.pgid == self.foreground.get()
    }

    // Input and resize can still signal a group that left the session. Only hangup can resume a stopped group.
    pub(super) fn can_wake(&self, p: &Proc) -> bool {
        (p.in_rotation() && p.pgid == self.foreground.get()) || self.hangup_target(p)
    }
}

impl Proc {
    fn controlling(&self) -> Option<&Session> {
        self.terminal.as_deref().filter(|s| s.sid == self.sid && s.state.get() == State::Attached)
    }

    pub(crate) fn tty_index(&self) -> Option<u32> {
        self.controlling().map(|s| s.index)
    }

    pub(crate) fn tty_stat(&self) -> (u32, i64) {
        self.controlling().map_or((0, -1), |s| (super::slave_device(s.index), s.foreground.get()))
    }

    // TIOCSPGRP checks the session when setting the group. Delivery still
    // uses that group if the named child has since called setsid.
    fn signal_group(&mut self, group: i64, sig: u64, code: i32) {
        let (pid, uid) = if code == SI_USER { (uint(self.pid.cast_unsigned()), creds(self)[0].real) } else { (0, 0) };
        let peers = self.world.peers.iter_mut().map(Box::as_mut);
        for member in peers.filter(|q| q.pgid == group) {
            member.post_user(sig, code, pid, uid);
        }
        if self.pgid == group {
            self.post_user(sig, code, pid, uid);
        }
    }

    pub(super) fn host_terminal(&self) -> Result<bool, Errno> {
        if self.sid != crate::proc::FIRST_PID || !self.h.state().host_devices.get() {
            return Ok(false);
        }
        let mut stat = ArmuHostStat::default();
        match self.h.stat(b"/dev/tty", 0, &mut stat) {
            0 => Ok(stat.mode & 0o170000 == crate::syscall::S_IFCHR),
            r if r == -ARMU_ERRNO_ENOENT => Ok(false),
            _ => Err(Errno::EIO),
        }
    }
}

impl Pair {
    fn controlling<'a>(&self, p: &'a Proc) -> Option<&'a Session> {
        p.controlling().filter(|s| s.index == self.index)
    }

    fn release(&mut self, state: State) -> Option<Rc<Session>> {
        let session = self.session.take()?;
        session.state.set(state);
        Some(session)
    }

    pub(super) fn acquire(&mut self, p: &mut Proc, access: ReadAccess, claim: Claim) -> Answer {
        if p.pid != p.sid {
            return Err(Errno::EPERM.into());
        }
        if self.controlling(p).is_some() {
            return Ok(0);
        }
        if p.controlling().is_some() || p.host_terminal().unwrap_or(false) || (access == ReadAccess::Denied && !capable(p, CAP_SYS_ADMIN)) {
            return Err(Errno::EPERM.into());
        }
        if self.session.is_some() {
            if claim != Claim::Steal || !capable(p, CAP_SYS_ADMIN) {
                return Err(Errno::EPERM.into());
            }
            self.release(State::Released);
        }
        self.attach(p);
        Ok(0)
    }

    pub(super) fn attach(&mut self, p: &mut Proc) {
        let session = Rc::new(Session { sid: p.sid, index: self.index, foreground: Cell::new(p.pgid), state: Cell::new(State::Attached) });
        self.session = Some(session.clone());
        p.terminal = Some(session);
    }

    pub(super) fn foreground(&self) -> Option<i64> {
        self.session.as_ref().map(|s| s.foreground.get())
    }

    pub(super) fn disconnect(&mut self, p: Option<&mut Proc>) {
        if let (Some(session), Some(p)) = (self.release(State::Released), p) {
            let group = session.foreground.get();
            if p.processes().any(|q| session.hangup_target(q)) {
                p.signal_group(group, SIGHUP, SI_KERNEL);
                p.signal_group(group, SIGCONT, SI_KERNEL);
            }
        }
    }

    pub(super) fn foreground_signal(&self, p: &mut Proc, sig: u64) {
        if let Some(group) = self.foreground() {
            p.signal_group(group, sig, SI_KERNEL);
        }
    }

    pub(super) fn background(&self, p: &mut Proc, access: Access) -> Option<Answer> {
        let session = self.controlling(p)?;
        if p.pgid == session.foreground.get() {
            return None;
        }
        let read = matches!(access, Access::Read);
        let (sig, bit) = if read { (SIGTTIN, 1 << (SIGTTIN - 1)) } else { (SIGTTOU, 1 << (SIGTTOU - 1)) };
        if p.th.sigmask & bit != 0 || p.sigaction(sig)[0] == 1 {
            return read.then_some(Err(Errno::EIO.into()));
        }
        if p.orphaned(&p.world.peers) {
            return Some(Err(if matches!(access, Access::SetGroup) { Errno::ENOTTY } else { Errno::EIO }.into()));
        }
        p.signal_group(p.pgid, sig, SI_KERNEL);
        // A stopped read keeps its pinned file, termios and original deadline across bg.
        if read && matches!(p.th.wait, Wait::TerminalRead(_)) {
            p.after = crate::After::Block;
            return Some(Ok(0));
        }
        Some(Err(Halt::RETRY))
    }

    fn set_foreground(&self, p: &mut Proc, arg: u64) -> Answer {
        let group = i64::from(p.mem.read_u32(arg).ok_or(Errno::EFAULT)?.cast_signed());
        if group < 0 {
            return Err(Errno::EINVAL.into());
        }
        let session = self.controlling(p).ok_or(Errno::ENOTTY)?;
        // Linux also accepts a process id that can name a group, even
        // before that process or its parent calls setpgid.
        let sid = p
            .processes()
            .find(|q| q.pgid == group || q.pid == group)
            .map(|q| q.sid)
            .or_else(|| p.world.zombies.iter().find(|q| q.pgid == group || q.pid == group).map(|q| q.sid));
        if sid.ok_or(Errno::ESRCH)? != p.sid {
            return Err(Errno::EPERM.into());
        }
        session.foreground.set(group);
        Ok(0)
    }

    pub(super) fn job_control(&mut self, p: &mut Proc, end: &End, job: Job) -> Answer {
        let ours = self.controlling(p).is_some();
        let master = end.side == Side::Master;
        let put = |p: &mut Proc, arg, id: i64| {
            p.put(arg, &uint(id.cast_unsigned()).to_le_bytes()).ok_or(Errno::EFAULT)?;
            Ok(0)
        };
        match job {
            Job::Acquire(claim) => self.acquire(p, end.access, claim),
            Job::Release if master || !ours => Err(Errno::ENOTTY.into()),
            Job::Release => {
                p.terminal = None;
                if p.pid == p.sid {
                    if let Some(session) = self.release(State::Released) {
                        p.signal_group(session.foreground.get(), SIGHUP, SI_USER);
                        p.signal_group(session.foreground.get(), SIGCONT, SI_USER);
                    }
                }
                Ok(0)
            }
            Job::GetGroup(_) | Job::GetSession(_) if !master && !ours => Err(Errno::ENOTTY.into()),
            Job::GetGroup(arg) => put(p, arg, self.foreground().unwrap_or(0)),
            Job::GetSession(arg) => put(p, arg, self.session.as_ref().ok_or(Errno::ENOTTY)?.sid),
            Job::SetGroup(arg) => self.background(p, Access::SetGroup).unwrap_or_else(|| self.set_foreground(p, arg)),
        }
    }

    // close runs in File::drop without access to the process list. Keep
    // the last foreground group for the session leader's eventual exit.
    pub(super) fn hang_up(&mut self, host: &HostState) {
        if self.release(State::HangingUp).is_some() {
            host.terminals.borrow_mut().hangups = true;
        }
    }
}

impl ArmuLinux {
    pub(crate) fn terminal_hangups(&mut self) {
        if !core::mem::take(&mut self.state.terminals.borrow_mut().hangups) {
            return;
        }
        for p in &mut self.procs {
            let Some(session) = &p.terminal else { continue };
            if p.pid == session.sid && session.state.get() == State::HangingUp {
                session.state.set(State::HungUp);
                p.post_user(SIGHUP, SI_KERNEL, 0, 0);
                p.post_user(SIGCONT, SI_KERNEL, 0, 0);
            }
        }
    }

    pub(crate) fn terminal_exit(&mut self, gone: &Proc) {
        let Some(session) = gone.terminal.as_ref().filter(|s| s.sid == gone.pid) else { return };
        let hung = match session.state.get() {
            State::Attached => {
                if let Some(pair) = self.state.terminals.borrow().pairs.get(&session.index) {
                    pair.borrow_mut().release(State::Released);
                }
                false
            }
            State::Released => return,
            State::HangingUp | State::HungUp => true,
        };
        // Only a group saved at master hangup gets CONT as well on exit.
        for member in self.procs.iter_mut().filter(|q| q.pgid == session.foreground.get()) {
            member.post_user(SIGHUP, SI_KERNEL, 0, 0);
            if hung {
                member.post_user(SIGCONT, SI_KERNEL, 0, 0);
            }
        }
    }
}
