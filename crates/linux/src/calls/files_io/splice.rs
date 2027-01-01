use crate::answer::{signed_answer, Answer, Halt};
use crate::shared_file::key;
use crate::syscall::{IO_MAX, O_APPEND, O_NONBLOCK, RDEV_NULL, RDEV_RANDOM, RDEV_URANDOM, RDEV_ZERO};
use crate::{File, Pipe, Proc, Special, PAGE};
use alloc::rc::Rc;
use armuser_linux_logic::args::Args;
use armuser_linux_logic::descriptors::files::{Move, Splice, VmSplice};
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::{byte_count, Buffer, Mode};

#[derive(Clone, Copy)]
enum Position {
    Current,
    Explicit { addr: u64, at: i64 },
}

impl Position {
    fn read(p: &Proc, addr: u64) -> Result<Self, Errno> {
        if addr == 0 {
            return Ok(Self::Current);
        }
        let at = i64::try_from(p.mem.read_u64(addr).ok_or(Errno::EFAULT)?).map_err(|_| Errno::EINVAL)?;
        Ok(Self::Explicit { addr, at })
    }
    fn start(self, f: &File) -> i64 {
        match self {
            Self::Current => f.pos.get(),
            Self::Explicit { at, .. } => at,
        }
    }
    fn advance(self, p: &mut Proc, count: u64) -> Result<(), Errno> {
        if let Self::Explicit { addr, at } = self {
            let next = at.cast_unsigned().checked_add(count).ok_or(Errno::EINVAL)?;
            p.put(addr, &next.to_le_bytes()).ok_or(Errno::EFAULT)?;
        }
        Ok(())
    }
}

struct Stream<'a> {
    file: &'a File,
    pos: Position,
    len: usize,
    mode: Mode,
}

impl<'a> Stream<'a> {
    fn new(file: &'a File, pos: Position, q: &Splice) -> Result<Self, Errno> {
        let n = i64::try_from(q.len).map_err(|_| Errno::EINVAL)?;
        pos.start(file).checked_add(n).ok_or(Errno::EINVAL)?;
        let len = usize::try_from(q.len.min(IO_MAX)).map_err(|_| Errno::EINVAL)?;
        Ok(Self { file, pos, len, mode: q.mode })
    }
}

fn blocked(mode: Mode) -> Halt {
    match mode {
        Mode::Blocking => Halt::RETRY,
        Mode::Nonblocking => Errno::EAGAIN.into(),
    }
}

fn idle(pipe: &Pipe, mode: Mode) -> Answer {
    if pipe.writers.get() == 0 {
        Ok(0)
    } else {
        Err(blocked(mode))
    }
}

impl File {
    fn nonblocking_pipe(&self) -> bool {
        self.pipe.is_some() && u64::from(self.status.get()) & O_NONBLOCK != 0
    }

    fn splice_destination(&self) -> bool {
        let stream = !self.reopen && self.special.is_none() && self.hfd.get() >= 0;
        let device = self.chr && matches!(self.rdev, RDEV_NULL | RDEV_ZERO | RDEV_RANDOM | RDEV_URANDOM);
        (stream || device || matches!(self.special, Some(Special::Terminal(_))) || self.plain() || self.memfd().is_some())
            && u64::from(self.status.get()) & O_APPEND == 0
    }
}

impl Proc {
    pub(crate) fn splice(&mut self, args: Args) -> Answer {
        self.move_bytes(args, Move::Splice)
    }
    pub(crate) fn tee(&mut self, args: Args) -> Answer {
        self.move_bytes(args, Move::Tee)
    }

    fn check_splice(&mut self, fin: &File, fout: &File, (q, op): (&Splice, Move)) -> Result<(), Halt> {
        let terminal = |f: &File| matches!(f.special, Some(Special::Terminal(_)));
        if (fin.pipe.is_some() || terminal(fin)) && q.from != 0 || (fout.pipe.is_some() || terminal(fout)) && q.to != 0 {
            return Err(Errno::ESPIPE.into());
        }
        if fin.pipe.is_none() && fout.pipe.is_none() && (terminal(fin) || terminal(fout)) {
            return Err(Errno::EINVAL.into());
        }
        if op == Move::Splice && (fin.socket().is_some() || fout.socket().is_some()) {
            return Err(self.limit_halt("splice", "of a socket", ""));
        }
        Ok(())
    }

    fn move_bytes(&mut self, args: Args, op: Move) -> Answer {
        let Some(mut q) = Splice::parse(args, op)? else { return Ok(0) };
        let fin = self.io_file(u64::from(q.input.get())).filter(|f| f.can_read()).ok_or(Errno::EBADF)?;
        let fout = self.data_file(u64::from(q.output.get())).filter(|f| f.can_write()).ok_or(Errno::EBADF)?;
        self.check_splice(&fin, &fout, (&q, op))?;
        if fin.nonblocking_pipe() || fout.nonblocking_pipe() {
            q.mode = Mode::Nonblocking;
        }
        match (&fin.pipe, &fout.pipe) {
            (Some(i), Some(o)) => {
                if Rc::ptr_eq(i, o) {
                    return Err(Errno::EINVAL.into());
                }
                self.pipe_to_pipe(i, o, &q)
            }
            (Some(i), None) if op == Move::Splice => {
                // The output offset is read before checking file type. The input order is reversed.
                let pos = Position::read(self, q.to)?;
                if !fout.splice_destination() {
                    return Err(Errno::EINVAL.into());
                }
                self.pipe_to_file(i, Stream::new(&fout, pos, &q)?)
            }
            (None, Some(o)) if op == Move::Splice => {
                if let Some(Special::Terminal(end)) = &fin.special {
                    return end.splice_to(self, &fin, (o, q.len, q.mode));
                }
                if !fin.plain() && fin.memfd().is_none() {
                    return Err(Errno::EINVAL.into());
                }
                let pos = Position::read(self, q.from)?;
                self.file_to_pipe(o, Stream::new(&fin, pos, &q)?)
            }
            (None, None) | (Some(_), None) | (None, Some(_)) => Err(Errno::EINVAL.into()),
        }
    }

    fn pipe_to_pipe(&mut self, i: &Pipe, o: &Pipe, q: &Splice) -> Answer {
        let mut from = i.buf.try_borrow_mut().map_err(|_| Errno::EIO)?;
        let mut to = o.buf.try_borrow_mut().map_err(|_| Errno::EIO)?;
        if from.is_empty() {
            return idle(i, q.mode);
        }
        if o.readers.get() == 0 {
            drop((from, to));
            return Err(self.broken_pipe());
        }
        let room = o.free_space();
        if room == 0 {
            return Err(blocked(q.mode));
        }
        let k = usize::try_from(q.len.min(IO_MAX)).map_err(|_| Errno::EINVAL)?.min(from.len()).min(room);
        to.extend(from.iter().take(k).copied());
        o.append_pages(k, false);
        if q.op == Move::Splice {
            i.consume(k);
            from.drain(..k);
        }
        Ok(byte_count(k))
    }

    fn pipe_to_file(&mut self, i: &Pipe, dst: Stream<'_>) -> Answer {
        let data: Vec<u8> = {
            let from = i.buf.try_borrow().map_err(|_| Errno::EIO)?;
            if from.is_empty() {
                return idle(i, dst.mode);
            }
            from.iter().take(dst.len).copied().collect()
        };
        if dst.file.memfd().is_some() {
            return Err(self.limit_halt("splice", "of a memfd", ""));
        }
        if self.write_stales("splice", dst.file) {
            return Ok(0);
        }
        let w = self.splice_write(&dst, &data)?;
        if w < 0 {
            return self.host_write_error(dst.file, (w, 0), dst.mode);
        }
        if w == 0 {
            return Err(Halt::host("splice: the host wrote 0 bytes"));
        }
        let count = usize::try_from(w).map_err(|_| Errno::EIO)?;
        // Both ends have transferred the bytes even if copying the offset back faults.
        let mut from = i.buf.try_borrow_mut().map_err(|_| Errno::EIO)?;
        let n = count.min(data.len()).min(from.len());
        i.consume(n);
        from.drain(..n);
        drop(from);
        dst.pos.advance(self, byte_count(count))?;
        Ok(byte_count(count))
    }

    fn splice_write(&mut self, dst: &Stream<'_>, data: &[u8]) -> Result<i32, Halt> {
        let out = dst.file;
        if let Some(Special::Terminal(end)) = &out.special {
            return i32::try_from(end.write_bytes(self, out, data)?).map_err(|_| Errno::EIO.into());
        }
        let hfd = out.io_handle()?;
        match dst.pos {
            Position::Current => {
                let w = self.h.write(hfd, data);
                out.write_done(w);
                self.file_written(out, w.into());
                Ok(w)
            }
            Position::Explicit { at, .. } => {
                let saved = self.seek_for_io(hfd, at)?;
                let w = self.h.write(hfd, data);
                self.restore_after_io(out, saved, "splice")?;
                if w > 0 {
                    let start = at.cast_unsigned();
                    self.file_changed(key(out), start, start.saturating_add(u64::from(w.cast_unsigned())));
                }
                Ok(w)
            }
        }
    }

    fn file_to_pipe(&mut self, o: &Pipe, src: Stream<'_>) -> Answer {
        if o.readers.get() == 0 {
            return Err(self.broken_pipe());
        }
        let room = o.free_space();
        if room == 0 {
            return Err(blocked(src.mode));
        }
        let inp = src.file;
        if let Some(memfd) = inp.memfd() {
            if src.pos.start(inp).cast_unsigned() >= memfd.size() {
                return Ok(0);
            }
            return Err(self.limit_halt("splice", "of a memfd", ""));
        }
        let hfd = inp.io_handle()?;
        self.settle_before_io(inp)?;
        let mut data = vec![0u8; src.len.min(room)];
        let r = match src.pos {
            Position::Current => {
                let r = self.h.read(hfd, &mut data);
                inp.read_done(r);
                r
            }
            Position::Explicit { at, .. } => {
                let saved = self.seek_for_io(hfd, at)?;
                let r = self.h.read(hfd, &mut data);
                self.restore_after_io(inp, saved, "splice")?;
                r
            }
        };
        if r <= 0 {
            return signed_answer(i64::from(r));
        }
        let count = usize::try_from(r).map_err(|_| Errno::EIO)?;
        let mut buf = o.buf.try_borrow_mut().map_err(|_| Errno::EIO)?;
        buf.extend(data.iter().take(count));
        o.append_pages(count, false);
        drop(buf);
        src.pos.advance(self, byte_count(count))?;
        Ok(byte_count(count))
    }

    pub(crate) fn vmsplice(&mut self, args: Args) -> Answer {
        let q = VmSplice::parse(args)?;
        let f = self.data_file(u64::from(q.fd.get())).ok_or(Errno::EBADF)?;
        let pipe = f.pipe.as_ref().ok_or(Errno::EBADF)?;
        let parts = self.read_iovec(q.iov, q.count?)?;
        let mode = if f.nonblocking_pipe() { Mode::Nonblocking } else { q.mode };
        if f.writes() {
            return self.vmsplice_into(pipe, &parts, mode);
        }
        let mut total = 0u64;
        for (addr, n) in parts {
            if n == 0 {
                continue;
            }
            if total != 0 && pipe.buf.try_borrow().map_or(true, |b| b.is_empty()) {
                break;
            }
            let len = self.mem.room(addr, n.min(IO_MAX));
            if len == 0 {
                return partial(total);
            }
            let r = match self.vmsplice_read(pipe, mode, Buffer { addr, len }) {
                Ok(n) => n,
                Err(halt) if total != 0 => {
                    // A later error cannot replace the count. A named stop or wait still takes effect.
                    self.halt(halt);
                    break;
                }
                Err(halt) => return Err(halt),
            };
            total = total.saturating_add(r);
            if r < n {
                break;
            }
        }
        Ok(total)
    }

    // Each page fragment uses a slot. Only the first can wait for the reader.
    fn vmsplice_into(&mut self, pipe: &Pipe, parts: &[(u64, u64)], mode: Mode) -> Answer {
        if parts.iter().all(|&(_, len)| len == 0) {
            return Ok(0);
        }
        if pipe.readers.get() == 0 {
            return Err(self.broken_pipe());
        }
        if pipe.free_space() == 0 {
            return Err(blocked(mode));
        }
        let mut buf = pipe.buf.try_borrow_mut().map_err(|_| Errno::EIO)?;
        let mut total = 0u64;
        for &(mut base, mut len) in parts {
            while len != 0 {
                let n = len.min(PAGE.abs_diff(base % PAGE));
                let Some(bytes) = self.mem.read_vec(base, n) else { return partial(total) };
                let size = bytes.len();
                buf.extend(bytes);
                pipe.append_pages(size, false);
                total = total.saturating_add(n);
                if pipe.free_space() == 0 {
                    return Ok(total);
                }
                base = base.saturating_add(n);
                len = len.saturating_sub(n);
            }
        }
        Ok(total)
    }
}

fn partial(total: u64) -> Answer {
    if total == 0 {
        Err(Errno::EFAULT.into())
    } else {
        Ok(total)
    }
}
