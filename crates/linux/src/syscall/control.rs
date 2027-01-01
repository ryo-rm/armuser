#![forbid(unsafe_code)]

use super::*;
use crate::answer::{signed_answer, Answer, Halt};
use crate::events::PIPE_CAP;
use armuser_linux_logic::args::{int, uint};
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::flock::{Action, Kind, Origin, Owner, Request};
use armuser_linux_logic::io::byte_count;
use armuser_linux_logic::open::OpenFlags;

const F_DUPFD: u64 = 0;
const F_GETFD: u64 = 1;
const F_SETFD: u64 = 2;
const F_GETFL: u64 = 3;
const F_SETFL: u64 = 4;
const F_DUPFD_CLOEXEC: u64 = 1030;
const F_GETLK: u64 = 5;
const F_SETLK: u64 = 6;
const F_SETLKW: u64 = 7;
const F_OFD_GETLK: u64 = 36;
const F_OFD_SETLK: u64 = 37;
const F_OFD_SETLKW: u64 = 38;
const F_SETLEASE: u64 = 1024;
const F_GETLEASE: u64 = 1025;
const F_UNLCK: i16 = 2;
const F_ADD_SEALS: u64 = 1033;
const F_GET_SEALS: u64 = 1034;
const F_SETSIG: u64 = 10;
const F_GETSIG: u64 = 11;
const F_SETOWN_EX: u64 = 15;
const F_GETOWN_EX: u64 = 16;
// The kinds of struct f_owner_ex: a thread (0), a process and a process group.
const F_OWNER_PID: u32 = 1;
const F_OWNER_PGRP: u32 = 2;
// Whether a kernel would send SIGIO for the file: a pipe, a socket, a character device and a stream of the host.
fn signals(f: &File) -> bool {
    f.pipe.is_some() || f.socket().is_some() || f.chr || (!f.reopen && f.special.is_none())
}
const F_SETPIPE_SZ: u64 = 1031;
const F_GETPIPE_SZ: u64 = 1032;
const O_ASYNC: u64 = 0o20000;
const O_DIRECT: u64 = 0o200000;

impl Proc {
    pub(super) fn control_fd(&mut self, fd: u64, cmd: u64, arg: u64) -> Answer {
        let slot = usize::try_from(fd).map_err(|_| Errno::EBADF)?;
        let f = self.file(fd).cloned().ok_or(Errno::EBADF)?;
        match cmd {
            F_DUPFD | F_DUPFD_CLOEXEC => {
                let arg = u64::from(uint(arg));
                if arg >= byte_count(self.max_fds()) {
                    return Err(Errno::EINVAL.into());
                }
                self.install(f, cmd == F_DUPFD_CLOEXEC, usize::try_from(arg).map_err(|_| Errno::EINVAL)?)
            }
            F_GETFD => Ok(u64::from(self.fds.get(slot).is_some_and(|e| e.cloexec))),
            F_SETFD => {
                self.fds.get_mut(slot).ok_or(Errno::EBADF)?.cloexec = arg & 1 != 0;
                Ok(0)
            }
            F_GETFL => Ok(u64::from(f.status.get())),
            _ if u64::from(f.status.get()) & O_PATH != 0 => Err(Errno::EBADF.into()),
            F_SETFL => self.set_flags(&f, arg),
            F_GETLK | F_SETLK | F_SETLKW | F_OFD_GETLK | F_OFD_SETLK | F_OFD_SETLKW => self.record_lock(&f, cmd, arg),
            F_GETLEASE => Ok(u64::from(F_UNLCK.cast_unsigned())),
            F_SETLEASE if uint(arg) == u32::from(F_UNLCK.cast_unsigned()) && f.reopen => Err(Errno::EAGAIN.into()),
            F_ADD_SEALS | F_GET_SEALS => calls::handles_state::seals(self, &f, cmd, arg),
            F_GETPIPE_SZ | F_SETPIPE_SZ if f.pipe.is_none() => Err(Errno::EBADF.into()),
            F_GETPIPE_SZ => Ok(byte_count(PIPE_CAP)),
            F_SETPIPE_SZ if uint(arg) > 1 << 31 => Err(Errno::EINVAL.into()),
            F_SETPIPE_SZ if u64::from(uint(arg)) <= byte_count(PIPE_CAP) => Ok(byte_count(PIPE_CAP)),
            F_SETPIPE_SZ => Err(Errno::EPERM.into()),
            _ => self.owner_command(&f, cmd, arg),
        }
    }

    fn set_flags(&mut self, f: &Rc<File>, arg: u64) -> Answer {
        let now = u64::from(f.status.get());
        if arg & O_DIRECT != 0 && !f.plain() {
            return Err(Errno::EINVAL.into());
        }
        let append = (arg ^ now) & O_APPEND != 0 && f.reopen;
        if append && (f.dir || f.chr) {
            return Err(self.limit_halt("fcntl", APPEND_KIND, ""));
        }
        if append && mapped_through(self.h, f) {
            return Err(self.limit_halt("fcntl", APPEND_MAPPED, ""));
        }
        if arg & !now & O_ASYNC != 0 && signals(f) {
            return Err(self.limit_halt("fcntl", ASYNC_SET, ""));
        }
        if append && !f.reopen_append(OpenFlags::from_bits_truncate(uint(arg))) {
            return Err(self.limit_halt("fcntl", APPEND_NAMELESS, ""));
        }
        let changes = O_NONBLOCK | O_APPEND | O_DIRECT;
        f.status.set(uint((now & !changes) | (arg & changes)));
        Ok(0)
    }

    fn set_owner(&self, f: &File, kind: u32, id: i32) -> Answer {
        if id != 0 && self.task(i64::from(id)).is_none() && !self.processes().any(|p| p.pgid == i64::from(id)) {
            return Err(Errno::ESRCH.into());
        }
        f.owner.set((kind, id));
        Ok(0)
    }

    fn owner_command(&mut self, f: &File, cmd: u64, arg: u64) -> Answer {
        match cmd {
            F_SETOWN => {
                let who = int(arg);
                let id = who.checked_abs().ok_or(Errno::EINVAL)?;
                self.set_owner(f, if who < 0 { F_OWNER_PGRP } else { F_OWNER_PID }, id)
            }
            F_GETOWN => {
                let (kind, id) = f.owner.get();
                signed_answer(i64::from(if kind == F_OWNER_PGRP { id.saturating_neg() } else { id }))
            }
            F_SETOWN_EX => {
                let [a, b, c, d, e, g, h, i] = self.mem.read_array::<8>(arg).ok_or(Errno::EFAULT)?;
                let kind = u32::from_le_bytes([a, b, c, d]);
                if kind > F_OWNER_PGRP {
                    return Err(Errno::EINVAL.into());
                }
                self.set_owner(f, kind, i32::from_le_bytes([e, g, h, i]))
            }
            F_GETOWN_EX => {
                let (kind, id) = f.owner.get();
                let mut raw = [0; 8];
                put_u32(&mut raw, 0, kind);
                put_u32(&mut raw, 4, id.cast_unsigned());
                self.put(arg, &raw).ok_or(Errno::EFAULT)?;
                Ok(0)
            }
            F_SETSIG if uint(arg) <= 64 => {
                f.signum.set(int(arg));
                Ok(0)
            }
            F_GETSIG => Ok(i64::from(f.signum.get()).cast_unsigned()),
            _ => Err(Errno::EINVAL.into()),
        }
    }

    fn lock_command(cmd: u64) -> (Action, Owner) {
        let owner = match cmd {
            F_OFD_GETLK | F_OFD_SETLK | F_OFD_SETLKW => Owner::Description,
            _ => Owner::Process,
        };
        let action = match cmd {
            F_GETLK | F_OFD_GETLK => Action::Query,
            F_SETLK | F_OFD_SETLK => Action::Try,
            _ => Action::Wait,
        };
        (action, owner)
    }

    fn record_lock(&mut self, f: &File, cmd: u64, addr: u64) -> Answer {
        let (action, owner) = Self::lock_command(cmd);
        let raw = crate::abi!(self, self.read_flock(addr), self.mem.read_array::<32>(addr)).ok_or(Errno::EFAULT)?;
        let request = Request::parse(&raw, action, owner)?;
        let base = self.lock_origin(f, request.origin)?;
        let (start, end) = request.range(base)?;
        let kind = request.kind;
        if action != Action::Query && ((kind == Kind::Read && !f.can_read()) || (kind == Kind::Write && !f.can_write())) {
            return Err(Errno::EBADF.into());
        }
        let named = f.reopen && !f.path().is_empty();
        let key = lock_key(f);
        let state = self.h.state();
        if owner == Owner::Description && action != Action::Query && f.ofd.get() == 0 {
            let next = state.ofd_holders.get().saturating_sub(1);
            state.ofd_holders.set(next);
            f.ofd.set(next);
        }
        let pid = if owner == Owner::Description { f.ofd.get() } else { self.pid };
        let record = lock::Record { key, pid, kind, start, end };
        if action == Action::Query {
            let locks = state.locks.borrow();
            let found = if !named {
                None
            } else if kind == Kind::Unlock {
                locks.own(&record)
            } else {
                locks.conflict(&record)
            };
            drop(locks);
            return self.report_lock(addr, raw, found);
        }
        if !named {
            return Ok(0);
        }
        self.set_lock(record, action)
    }

    fn lock_origin(&self, f: &File, origin: Origin) -> Result<i64, Errno> {
        match origin {
            Origin::Start => Ok(0),
            Origin::Current => Ok(f.pos.get()),
            Origin::End if f.reopen && !f.dir => {
                let hfd = f.handle();
                let mut st = ArmuHostStat::default();
                if hfd < 0 || self.h.fstat(hfd, &mut st) < 0 {
                    return Err(Errno::EIO);
                }
                Ok(i64::try_from(st.size).unwrap_or(i64::MAX))
            }
            Origin::End => Ok(0),
        }
    }

    fn report_lock(&mut self, addr: u64, mut out: [u8; 32], found: Option<lock::Record>) -> Answer {
        if let Some(r) = found {
            put_u32(&mut out, 0, u32::from(r.kind == Kind::Write));
            put_u64(&mut out, 8, r.start);
            let length = if r.end == u64::MAX { 0 } else { r.end.saturating_sub(r.start).saturating_add(1) };
            put_u64(&mut out, 16, length);
            put_u32(&mut out, 24, if r.pid < 0 { u32::MAX } else { uint(r.pid.cast_unsigned()) });
        } else {
            let [a, b, ..] = &mut out;
            [*a, *b] = F_UNLCK.to_le_bytes();
        }
        crate::abi!(self, return self.put_flock(addr, &out), self.put(addr, &out)).ok_or(Errno::EFAULT)?;
        Ok(0)
    }

    fn set_lock(&mut self, r: lock::Record, action: Action) -> Answer {
        let state = self.h.state();
        let tid = self.th.tid;
        state.locks.borrow_mut().wait_ends(tid);
        let unlock = r.kind == Kind::Unlock;
        let holder = if unlock { None } else { state.locks.borrow().conflict(&r).map(|l| l.pid) };
        if let Some(holder) = holder {
            if action == Action::Try {
                return Err(Errno::EAGAIN.into());
            }
            // Only waits between processes participate in deadlock detection.
            if r.pid > 0 {
                if state.locks.borrow().deadlock(r.pid, holder) {
                    return Err(Errno::EDEADLK.into());
                }
                state.locks.borrow_mut().wait_begins(tid, r);
            }
            return Err(Halt::RETRY);
        }
        let worst = r.worst_growth();
        if !self.charge(worst) {
            return Err(Errno::ENOLCK.into());
        }
        let grown = state.locks.borrow_mut().set(&r);
        state.release(worst.cast_signed().saturating_sub(grown).max(0).cast_unsigned());
        Ok(0)
    }

    pub(super) fn control_int(&mut self, fd: u64, request: u64, addr: u64) -> Answer {
        let f = self.data_file(fd).ok_or(Errno::EBADF)?;
        if request == FIONBIO {
            let on = self.mem.read_u32(addr).ok_or(Errno::EFAULT)?;
            let now = f.status.get();
            let bit = uint(O_NONBLOCK);
            f.status.set(if on != 0 { now | bit } else { now & !bit });
            return Ok(0);
        }
        let count = if request == TIOCOUTQ {
            let socket = f.socket().ok_or(Errno::ENOTTY)?;
            if socket.listening() && !socket.local() {
                return Err(Errno::EINVAL.into());
            }
            if socket.leaves_the_run(self.h.state()) {
                return Err(Errno::ENOTTY.into());
            }
            socket.unsent().cast_signed()
        } else if let Some(pipe) = &f.pipe {
            byte_count(pipe.buf.borrow().len()).cast_signed()
        } else if let Some(socket) = f.socket().filter(|s| s.datagram.is_some()).cloned() {
            match self.datagram_pending(&socket) {
                Ok(length) => length,
                Err(answer) => return signed_answer(answer),
            }
        } else if let Some(socket) = f.socket() {
            if socket.listening() {
                return Err(Errno::EINVAL.into());
            }
            if socket.carried(self.h.state()) {
                return Err(Errno::ENOTTY.into());
            }
            byte_count(socket.held()).cast_signed()
        } else {
            self.file_remaining(&f)?
        };
        self.put(addr, &int(count.cast_unsigned()).to_le_bytes()).ok_or(Errno::EFAULT)?;
        Ok(0)
    }

    fn file_remaining(&self, f: &File) -> Result<i64, Halt> {
        if matches!(f.special, Some(Special::Epoll(_))) {
            return Err(Errno::EINVAL.into());
        }
        if f.dir {
            return Err(Errno::ENOTTY.into());
        }
        if let Some(memfd) = f.memfd() {
            return Ok(memfd.size().cast_signed().saturating_sub(f.pos.get()));
        }
        if !f.reopen {
            return Err(Errno::ENOTTY.into());
        }
        let fd = f.handle();
        if fd < 0 {
            return Err(Halt::from_error(i64::from(fd)));
        }
        let mut st = ArmuHostStat::default();
        let r = self.h.fstat(fd, &mut st);
        if r < 0 {
            return Err(Halt::from_error(i64::from(r)));
        }
        Ok(i64::try_from(st.size).unwrap_or(i64::MAX).saturating_sub(f.pos.get()))
    }
    pub(crate) fn release_open_locks(f: &File) {
        if f.ofd.get() == 0 {
            return;
        }
        let state = f.host.state();
        let Ok(mut locks) = state.locks.try_borrow_mut() else { return };
        let freed = locks.release_file(&lock_key(f), f.ofd.get());
        state.release(freed);
    }

    // The locks of a file go when the process closes any descriptor of it (see lock.rs).
    pub(crate) fn release_locks(&self, f: &File) {
        if f.reopen && !f.path().is_empty() {
            let freed = self.h.state().locks.borrow_mut().release_file(&lock_key(f), self.pid);
            self.h.state().release(freed);
        }
    }

    // FIOASYNC: a file has no way to signal, so only the state it is in succeeds, and what a kernel would signal for stops the run.
    pub(super) fn async_flag(&mut self, f: &File, addr: u64) -> Answer {
        let on = self.mem.read_u32(addr).ok_or(Errno::EFAULT)?;
        let now = u64::from(f.status.get());
        let want = if on != 0 { O_ASYNC } else { 0 };
        if want & !now != 0 && signals(f) {
            return Err(self.limit_halt("ioctl", ASYNC_REQUEST, ""));
        }
        if now & O_ASYNC != want && !signals(f) {
            return Err(Errno::ENOTTY.into());
        }
        f.status.set(uint((now & !O_ASYNC) | want));
        Ok(0)
    }
}
// What names a file for the record locks: its inode number, or without one its path (lock.rs).
fn lock_key(f: &File) -> Key {
    if f.ino != 0 {
        (f.ino, Vec::new())
    } else {
        (0, f.path())
    }
}
