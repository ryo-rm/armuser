#![forbid(unsafe_code)]

use super::*;
use crate::answer::{signed_answer, Answer, Halt};
use armuser_linux_logic::args::uint;
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::{byte_count, Buffer, Mode};

const SIGPIPE: u64 = 13;

fn transferred(total: u64, error: Errno) -> Answer {
    if total == 0 {
        Err(error.into())
    } else {
        Ok(total)
    }
}

impl Proc {
    pub(crate) fn user_buffer(addr: u64, n: u64) -> bool {
        n == 0 || addr.checked_add(n).is_some_and(|end| end <= USER_END)
    }

    #[inline]
    fn data_range(&self, f: &File, addr: u64, n: u64) -> Result<(), Errno> {
        if matches!(f.special, Some(Special::Epoll(_))) {
            return Err(Errno::EINVAL);
        }
        if !crate::abi!(self, crate::a32::user_buffer(addr, n), Self::user_buffer(addr, n)) {
            return Err(Errno::EFAULT);
        }
        Ok(())
    }

    pub(crate) fn read_data(&mut self, f: &Rc<File>, Buffer { addr, len: n }: Buffer) -> Answer {
        if f.pipe.is_none() && f.special.is_none() && !f.can_read() {
            return Err(Errno::EBADF.into());
        }
        self.data_range(f, addr, n)?;
        if f.dir {
            return Err(Errno::EISDIR.into());
        }
        if let Some(Special::Terminal(end)) = &f.special {
            return end.read(self, f, Buffer { addr, len: n });
        }
        if let Some(kind) = f.special.as_ref().and_then(|s| s.kind()) {
            return kind.read(self, f, Buffer { addr, len: n });
        }
        if n != 0 {
            self.grow_down(addr);
        }
        if let Some(Special::Event(e)) = &f.special {
            return e.read(self, f, (addr, n));
        }
        if n == 0 {
            return Ok(0);
        }
        let len = n.min(IO_MAX);
        if self.mem.room(addr, len) == 0 {
            return if f.special.is_none() && self.at_end(f.handle()) { Ok(0) } else { Err(Errno::EFAULT.into()) };
        }
        let hfd = f.handle();
        if hfd < 0 {
            return Err(Halt::from_error(i64::from(hfd)));
        }
        self.settle_before_io(f)?;
        let want = self.mem.reach_to_write(addr, len);
        if want == 0 {
            return if self.at_end(hfd) { Ok(0) } else { Err(Errno::EFAULT.into()) };
        }
        self.read_host(f, hfd, Buffer { addr, len: want })
    }

    fn at_end(&self, hfd: i32) -> bool {
        let mut s = ArmuHostStat::default();
        hfd >= 0 && self.h.fstat(hfd, &mut s) >= 0 && s.mode & 0o170000 == 0o100000 && {
            let at = self.h.seek(hfd, 0, ARMU_HOST_SEEK_CUR);
            u64::try_from(at).is_ok_and(|at| at >= s.size)
        }
    }

    fn read_host(&mut self, f: &File, hfd: i32, Buffer { addr, len }: Buffer) -> Answer {
        let h = self.h;
        let mut total = 0u64;
        while total < len {
            let at = addr.saturating_add(total);
            let piece = self.mem.transfer_piece(at, len.saturating_sub(total));
            if piece == 0 {
                break;
            }
            let Some(r) = self.mem.with_span_mut(at, piece, |span| {
                let r = h.read_span(hfd, &span);
                (r, u64::try_from(r).unwrap_or(0))
            }) else {
                return transferred(total, Errno::EFAULT);
            };
            if r < 0 && total != 0 {
                break;
            }
            if total == 0 && self.host_waits(f, r) {
                return Ok(0);
            }
            f.read_done(r);
            let bytes = u64::try_from(r).map_err(|_| Halt::from_error(i64::from(r)))?;
            if bytes > 0 {
                // Direct reads bypass the memory writer that invalidates decoded instructions.
                self.core.invalidate(at, bytes);
            }
            total = total.saturating_add(bytes);
            if bytes < piece {
                break;
            }
        }
        Ok(total)
    }

    pub(crate) fn broken_pipe(&mut self) -> Halt {
        self.th.wrote = 0;
        let tid = self.th.tid;
        calls::sigevents_state::post(
            self,
            tid,
            SIGPIPE,
            calls::sigevents_state::Instance { info: [0, uint(self.pid.cast_unsigned()), 0], tail: None },
        );
        Errno::EPIPE.into()
    }

    pub(crate) fn host_write_error(&mut self, f: &File, (r, done): (i32, u64), mode: Mode) -> Answer {
        if r == Errno::EPIPE.get().saturating_neg() {
            self.broken_pipe();
        } else if mode == Mode::Blocking && self.host_waits(f, r) {
            self.th.wrote = done;
            return Ok(0);
        }
        if done == 0 {
            signed_answer(i64::from(r))
        } else {
            Ok(done)
        }
    }

    pub(super) fn write(&mut self, fd: u64, addr: u64, n: u64) -> Answer {
        let f = self.data_file(fd).ok_or(Errno::EBADF)?;
        let written = self.write_bytes(&f, Buffer { addr, len: n })?;
        if written.cast_signed() > 0 {
            self.file_written(&f, written.cast_signed());
        }
        Ok(written)
    }

    fn write_bytes(&mut self, f: &Rc<File>, Buffer { addr, len: n }: Buffer) -> Answer {
        if f.pipe.is_some() && !f.writes() || f.pipe.is_none() && f.special.is_none() && !f.can_write() {
            return Err(Errno::EBADF.into());
        }
        self.data_range(f, addr, n)?;
        if n != 0 {
            self.grow_down(addr);
        }
        if let Some(Special::Event(e)) = &f.special {
            return e.write(self, f, (addr, n));
        }
        if let Some(kind) = f.special.as_ref().and_then(|s| s.kind()) {
            return kind.write(self, f, Buffer { addr, len: n });
        }
        if n == 0 {
            // A device can fail even an empty write.
            if f.chr {
                let hfd = f.handle();
                return signed_answer(i64::from(if hfd < 0 { hfd } else { self.h.write(hfd, &[]) }));
            }
            return Ok(0);
        }
        if let Some(pipe) = f.out_pipe() {
            let mode = if u64::from(f.status.get()) & O_NONBLOCK != 0 { Mode::Nonblocking } else { Mode::Blocking };
            return self.pipe_write(pipe, mode, &[(addr, n)]);
        }
        let len = self.mem.reach(addr, n.min(IO_MAX));
        if len == 0 {
            return Err(Errno::EFAULT.into());
        }
        if self.write_stales("write", f) {
            return Ok(0);
        }
        let hfd = f.handle();
        if hfd < 0 {
            return Err(Halt::from_error(i64::from(hfd)));
        }
        self.write_host(f, hfd, Buffer { addr, len })
    }

    fn write_host(&mut self, f: &File, hfd: i32, Buffer { addr, len }: Buffer) -> Answer {
        let h = self.h;
        let mut total = core::mem::take(&mut self.th.wrote).min(len);
        while total < len {
            let at = addr.saturating_add(total);
            let piece = self.mem.transfer_piece(at, len.saturating_sub(total));
            if piece == 0 {
                break;
            }
            let Some(r) = self.mem.with_span(at, piece, |span| h.write_span(hfd, &span)) else { return transferred(total, Errno::EFAULT) };
            let Ok(bytes) = u64::try_from(r) else {
                return self.host_write_error(f, (r, total), Mode::Blocking);
            };
            f.write_done(r);
            total = total.saturating_add(bytes);
            if bytes < piece {
                break;
            }
        }
        Ok(total)
    }
}

struct Ranges<'a> {
    parts: &'a [(u64, u64)],
    skip: u64,
}

impl Ranges<'_> {
    fn fill(&mut self, p: &Proc, mut dst: &mut [u8]) -> Result<(), Errno> {
        while !dst.is_empty() {
            let Some((&(base, len), rest)) = self.parts.split_first() else { return Err(Errno::EFAULT) };
            if self.skip >= len {
                self.skip = self.skip.saturating_sub(len);
                self.parts = rest;
                continue;
            }
            let n = len.saturating_sub(self.skip).min(byte_count(dst.len()));
            let at = base.checked_add(self.skip).ok_or(Errno::EFAULT)?;
            p.mem.with_span(at, n, |span| span.copy_to(0, dst.get_mut(..span.len())?)).flatten().ok_or(Errno::EFAULT)?;
            self.skip = self.skip.saturating_add(n);
            dst = dst.get_mut(usize::try_from(n).map_err(|_| Errno::EFAULT)?..).ok_or(Errno::EFAULT)?;
        }
        Ok(())
    }
}

impl Proc {
    // Writes up to PIPE_BUF are atomic. Larger writes resume at the first uncommitted page.
    pub(super) fn pipe_write(&mut self, pipe: &Pipe, mode: Mode, parts: &[(u64, u64)]) -> Answer {
        if pipe.readers.get() == 0 {
            let done = self.th.wrote;
            self.broken_pipe();
            return transferred(done, Errno::EPIPE);
        }
        let total = parts.iter().fold(0u64, |t, p| t.saturating_add(p.1)).min(IO_MAX);
        let mut buf = pipe.buf.try_borrow_mut().map_err(|_| Errno::EIO)?;
        let mut done = self.th.wrote.min(total);
        let size = byte_count(crate::events::PIPE_BUF);
        let remainder = usize::try_from(total.checked_rem(size).unwrap_or(0)).unwrap_or(0);
        let mut merge = done == 0 && remainder != 0 && remainder <= pipe.tail_room.get();
        let mut ranges = Ranges { parts, skip: done };
        let mut page = [0u8; crate::events::PIPE_BUF];
        while done < total && (merge || pipe.free_space() != 0) {
            let n = if merge { remainder } else { usize::try_from(total.saturating_sub(done).min(size)).map_err(|_| Errno::EFAULT)? };
            let chunk = page.get_mut(..n).ok_or(Errno::EFAULT)?;
            if let Err(e) = ranges.fill(self, chunk) {
                self.th.wrote = 0;
                return transferred(done, e);
            }
            buf.extend(chunk.iter().copied());
            if merge {
                if let Some(last) = pipe.slots.borrow_mut().back_mut() {
                    *last = last.saturating_add(n);
                }
                pipe.tail_room.set(pipe.tail_room.get().saturating_sub(n));
                merge = false;
            } else {
                pipe.append_pages(n, true);
            }
            done = done.saturating_add(byte_count(n));
        }
        if done == total || mode == Mode::Nonblocking {
            self.th.wrote = 0;
            return if done == total { Ok(done) } else { transferred(done, Errno::EAGAIN) };
        }
        self.th.wrote = done;
        Err(Halt::RETRY)
    }
}
