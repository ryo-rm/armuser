#![forbid(unsafe_code)]

use super::*;
use crate::answer::{signed_answer, Answer, Halt};
use armuser_linux_logic::descriptors::control::{Layout, Positioned, VectorAt};
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::{Buffer, Mode};

#[derive(Clone, Copy)]
pub(super) enum Direction {
    Read,
    Write,
}

impl Direction {
    fn permits(self, f: &File) -> bool {
        match self {
            Self::Read => f.can_read(),
            Self::Write => f.can_write(),
        }
    }
    fn writes(self) -> bool {
        matches!(self, Self::Write)
    }
}

struct Transfer {
    direction: Direction,
    layout: Layout,
    fd: u64,
    addr: u64,
    count: u64,
}

impl Transfer {
    fn run(&self, p: &mut Proc) -> i64 {
        let result = match (&self.layout, self.direction) {
            (Layout::Vectors, direction) => p.vector_io(direction, self.fd, (self.addr, self.count)),
            (Layout::Bytes, Direction::Write) => p.write(self.fd, self.addr, self.count),
            (Layout::Bytes, Direction::Read) => return Run(Proc::read_file).invoke(p, [self.fd, self.addr, self.count, 0, 0, 0]),
        };
        // Positioned and vector I/O inspect waits and stops before restoring the cursor or returning a prefix.
        p.finish_call(result)
    }
}

impl Proc {
    pub(super) fn vector_at(&mut self, direction: Direction, request: VectorAt) -> Answer {
        let VectorAt { fd, iov, count, offset, flags } = request;
        let q = Transfer { direction, layout: Layout::Vectors, fd: u64::from(fd.0), addr: iov, count: u64::from(count.0) };
        let flags = u64::from(flags);
        let name = if q.direction.writes() { "pwritev2" } else { "preadv2" };
        if flags & !0x3f != 0 {
            return Err(if self.data_file(q.fd).is_some() { Errno::EOPNOTSUPP } else { Errno::EBADF }.into());
        }
        Self::check_arg(name, "flags", flags)?;
        if flags & 0x20 != 0 && self.io_file(q.fd).is_some_and(|f| u64::from(f.status.get()) & O_APPEND != 0) {
            return Err(self.limit_halt(name, "RWF_NOAPPEND on a file opened with O_APPEND", ""));
        }
        if offset == -1 {
            return signed_answer(q.run(self));
        }
        if self.data_file(q.fd).is_some_and(|f| matches!(f.special, Some(Special::Mem(_)))) {
            return Err(self.limit_halt(name, "of a memfd", ""));
        }
        self.positioned_io(q, offset)
    }

    pub(super) fn at_offset(&mut self, direction: Direction, layout: Layout, q: Positioned) -> Answer {
        let transfer = Transfer { direction, layout, fd: u64::from(q.fd.get()), addr: q.addr, count: q.count };
        self.positioned_io(transfer, q.offset)
    }

    fn positioned_io(&mut self, q: Transfer, offset: i64) -> Answer {
        let f = self.data_file(q.fd).ok_or(Errno::EBADF)?;
        let write = q.direction.writes();
        if f.special.is_none() && f.pipe.is_none() && !q.direction.permits(&f) {
            return Err(Errno::EBADF.into());
        }
        let vectored = matches!(q.layout, Layout::Vectors);
        let (addr, n) = (q.addr, q.count);
        if let Some(kind) = f.special.as_ref().and_then(|s| s.kind()).filter(|_| !vectored) {
            if !crate::abi!(self, crate::a32::user_buffer(addr, n), Self::user_buffer(addr, n)) {
                return Err(Errno::EFAULT.into());
            }
            let request = armuser_linux_logic::descriptors::handles::Transfer { buf: Buffer { addr, len: n }, pos: offset };
            return kind.at(self, &f, write, request);
        }
        if vectored && matches!(f.special, Some(Special::Mem(_))) {
            return Err(self.limit_halt(if write { "pwritev" } else { "preadv" }, "of a memfd", ""));
        }
        if f.pipe.is_some() || f.special.is_some() {
            return Err(Errno::ESPIPE.into());
        }
        if !vectored && (n.cast_signed() < 0 || offset.checked_add(n.cast_signed()).is_none()) {
            return Err(Errno::EINVAL.into());
        }
        if !vectored && !crate::abi!(self, crate::a32::user_buffer(addr, n), Self::user_buffer(addr, n)) {
            return Err(Errno::EFAULT.into());
        }
        if f.dir {
            return Err(if write { Errno::EBADF } else { Errno::EISDIR }.into());
        }
        self.with_position(&f, q, offset)
    }

    fn with_position(&mut self, f: &File, q: Transfer, offset: i64) -> Answer {
        let hfd = f.handle();
        if hfd < 0 {
            return Err(Halt::from_error(i64::from(hfd)));
        }
        let was = self.h.seek(hfd, 0, ARMU_HOST_SEEK_CUR);
        if was < 0 {
            return Err(Halt::from_error(was));
        }
        let resume = offset.saturating_add(self.th.wrote.cast_signed());
        let at = self.h.seek(hfd, resume, ARMU_HOST_SEEK_SET);
        if at < 0 {
            return Err(Halt::from_error(at));
        }
        // Restore the shared position even on a fault, wait or named stop.
        let r = q.run(self);
        self.fetch_at_position(hfd);
        if self.h.seek(hfd, was, ARMU_HOST_SEEK_SET) < 0 {
            return Err(Halt::host("pread64 or pwrite64: the host did not move the file back to its position"));
        }
        f.seek_done(was);
        signed_answer(r)
    }

    pub(crate) fn fetch_at_position(&self, hfd: i32) {
        self.h.state().source.fetch.position(hfd, || self.h.seek(hfd, 0, ARMU_HOST_SEEK_CUR));
    }
    // Check every iovec before moving data. Cap the total at MAX_RW_COUNT.
    pub(crate) fn read_iovec(&self, iov: u64, cnt: u64) -> Result<Vec<(u64, u64)>, Errno> {
        if cnt > 1024 {
            return Err(Errno::EINVAL);
        }
        let mut parts: Vec<(u64, u64)> = Vec::new();
        let mut left = 0x7fff_f000; // MAX_RW_COUNT, the largest whole number of pages below INT_MAX
        for i in 0..cnt {
            let entry = crate::abi!(
                self,
                self.arm_iovec(iov, i)?,
                iov.checked_add(16u64.saturating_mul(i)).and_then(|a| Some((self.mem.read_u64(a)?, self.mem.read_u64(a.checked_add(8)?)?)))
            );
            let Some((base, len)) = entry else { return Err(Errno::EFAULT) };
            if len.cast_signed() < 0 {
                return Err(Errno::EINVAL);
            }
            if base.checked_add(len).is_none_or(|end| end > crate::abi!(self, 1 << 32, USER_END)) {
                return Err(Errno::EFAULT);
            }
            let len = len.min(left);
            left = left.saturating_sub(len);
            parts.push((base, len));
        }
        Ok(parts)
    }

    pub(super) fn vector_io(&mut self, direction: Direction, fd: u64, (iov, cnt): (u64, u64)) -> Answer {
        let f = self.io_file(fd).ok_or(Errno::EBADF)?;
        if f.special.is_none() && !direction.permits(&f) {
            return Err(Errno::EBADF.into());
        }
        let parts = self.read_iovec(iov, cnt);
        if let Some(wait) = &self.th.stream {
            if wait.changed_vector(parts.as_deref().ok()) {
                return Ok(wait.bytes());
            }
        }
        let parts = parts?;
        match direction {
            Direction::Read => {
                if let Some(socket) = f.socket().filter(|s| s.datagram.is_none()) {
                    if socket.packets() && parts.iter().all(|p| p.1 == 0) {
                        return Ok(0);
                    }
                    return self.socket_receive(&f, socket, &parts);
                }
            }
            Direction::Write => {
                if f.socket().is_some() && parts.iter().all(|p| p.1 == 0) {
                    return Ok(0);
                }
                if let Some(Special::Terminal(end)) = &f.special {
                    return end.write_parts(self, &f, &parts);
                }
                let nonblock = u64::from(f.status.get()) & O_NONBLOCK != 0;
                if let Some(socket) = f.socket() {
                    return self.socket_send(&f, socket, &parts);
                }
                if let Some(pipe) = f.out_pipe() {
                    return self.pipe_write(pipe, if nonblock { Mode::Nonblocking } else { Mode::Blocking }, &parts);
                }
            }
        }
        self.elements(direction, fd, parts)
    }

    fn elements(&mut self, direction: Direction, fd: u64, parts: Vec<(u64, u64)>) -> Answer {
        let mut total = 0u64;
        for (addr, count) in parts {
            if count == 0 {
                continue;
            }
            let r = Transfer { direction, layout: Layout::Bytes, fd, addr, count }.run(self);
            // A later wait cannot hide a completed prefix or leave a deadline behind.
            if total != 0 && !matches!(self.after, After::Return) {
                self.th.wait = Wait::None;
                self.th.deadline = None;
                self.after = After::Return;
                return Ok(total.saturating_add(core::mem::take(&mut self.th.wrote)));
            }
            let Ok(n) = u64::try_from(r) else { return if total != 0 { Ok(total) } else { Err(Halt::from_error(r)) } };
            total = total.saturating_add(n);
            if n < count {
                break;
            }
        }
        Ok(total)
    }
}
