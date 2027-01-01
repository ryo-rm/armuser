#![forbid(unsafe_code)]

use super::*;
use crate::answer::{signed_answer, Answer, Halt};
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::{byte_count, Mode};

// Bound the time spent copying even when both devices can transfer indefinitely.
const COPY_MAX: u64 = 1 << 20;
const RESTORE: &str = "copy_file_range: the host did not move the file back to its position";

#[derive(Clone, Copy)]
struct HostFile<'a> {
    file: &'a File,
    fd: i32,
}

struct Copy<'a> {
    src: HostFile<'a>,
    dst: HostFile<'a>,
    offsets: [Option<i64>; 2],
    pointers: [u64; 2],
    len: u64,
}

struct Cursor {
    from: i64,
    to: i64,
    total: i64,
}

fn check(raw: i64) -> Result<i64, Halt> {
    if raw < 0 {
        Err(Halt::from_error(raw))
    } else {
        Ok(raw)
    }
}

fn window(len: u64) -> usize {
    usize::try_from(len.min(65536)).unwrap_or(65536)
}

impl Proc {
    pub(super) fn send_range(&mut self, (out_fd, in_fd): (u64, u64), offset_addr: u64, n: u64) -> Answer {
        // The offset is read first but checked only after the input descriptor.
        let offset = self.copy_offset(offset_addr)?;
        let input = self.io_file(in_fd).filter(|f| f.can_read()).ok_or(Errno::EBADF)?;
        if offset.is_some() && (input.pipe.is_some() || matches!(input.special, Some(Special::Terminal(_)))) {
            return Err(Errno::ESPIPE.into());
        }
        let from = offset.unwrap_or_else(|| input.pos.get());
        if from < 0 || from.checked_add_unsigned(n).is_none() {
            return Err(Errno::EINVAL.into());
        }
        if let Some(Special::Terminal(end)) = &input.special {
            let output = self.data_file(out_fd).filter(|f| f.can_write()).ok_or(Errno::EBADF)?;
            let pipe = output.out_pipe().ok_or(Errno::EINVAL)?;
            let mode = if u64::from(output.status.get()) & O_NONBLOCK == 0 { Mode::Blocking } else { Mode::Nonblocking };
            return end.splice_to(self, &input, (pipe, n, mode));
        }
        if input.memfd().is_some() {
            if let Some(output) = self.data_file(out_fd).filter(|f| matches!(f.special, Some(Special::Terminal(_)))) {
                return self.send_memory(&input, &output, (from, offset_addr, n));
            }
        }
        if offset_addr == 0 {
            return self.copy_file(out_fd, &input, n);
        }
        if input.special.is_some() || input.dir {
            return Err(Errno::EINVAL.into());
        }
        let fd = input.handle();
        check(i64::from(fd))?;
        let was = check(self.h.seek(fd, 0, ARMU_HOST_SEEK_CUR))?;
        let at = check(self.h.seek(fd, from, ARMU_HOST_SEEK_SET))?;
        input.seek_done(at);
        // A named stop still leaves the position restored and the offset written back.
        let result = self.copy_file(out_fd, &input, n);
        let raw = self.finish_call(result);
        let end = input.pos.get();
        if self.h.seek(fd, was, ARMU_HOST_SEEK_SET) < 0 {
            return Err(Halt::host("sendfile: the host did not move the file back to its position"));
        }
        input.seek_done(was);
        self.put(offset_addr, &end.to_le_bytes()).ok_or(Errno::EFAULT)?;
        signed_answer(raw)
    }

    fn send_memory(&mut self, input: &File, output: &File, (from, offset_addr, n): (i64, u64, u64)) -> Answer {
        let mem = input.memfd().ok_or(Errno::EINVAL)?;
        let Some(Special::Terminal(end)) = &output.special else { return Err(Errno::EINVAL.into()) };
        if !output.can_write() {
            return Err(Errno::EBADF.into());
        }
        let mut bytes = vec![0; window(n.min(mem.size().saturating_sub(from.cast_unsigned())))];
        mem.read_bytes(from.cast_unsigned(), &mut bytes);
        let sent = end.write_bytes(self, output, &bytes)?;
        let next = from.saturating_add_unsigned(sent);
        if offset_addr == 0 {
            input.pos.set(next);
        } else {
            self.put(offset_addr, &next.to_le_bytes()).ok_or(Errno::EFAULT)?;
        }
        Ok(sent)
    }

    fn copy_file(&mut self, out_fd: u64, input: &File, n: u64) -> Answer {
        let output = self.data_file(out_fd).filter(|f| f.can_write()).ok_or(Errno::EBADF)?;
        if u64::from(output.status.get()) & O_APPEND != 0 || matches!(input.special, Some(Special::Proc(_))) {
            return Err(Errno::EINVAL.into());
        }
        if matches!(input.special, Some(Special::Mem(_))) || matches!(output.special, Some(Special::Mem(_))) {
            return Err(self.limit_halt("sendfile", "of a memfd", ""));
        }
        if input.pipe.is_some()
            || input.special.is_some()
            || input.dir
            || output.special.is_some() && output.socket().is_none() && !matches!(output.special, Some(Special::Terminal(_)))
        {
            return Err(Errno::EINVAL.into());
        }
        let inf = input.handle();
        check(i64::from(inf))?;
        if let Some(socket) = output.socket() {
            return self.send_file_to_socket(socket, &output, (input, inf, n));
        }
        let src = HostFile { file: input, fd: inf };
        if output.pipe.is_some() {
            return self.copy_to_pipe(src, &output, n);
        }
        if matches!(output.special, Some(Special::Terminal(_))) {
            return self.copy_to_terminal(src, &output, n);
        }
        let outf = output.handle();
        if outf < -1 {
            return Err(Halt::from_error(i64::from(outf)));
        }
        if outf >= 0 && self.write_stales("sendfile", &output) {
            return Ok(0);
        }
        self.settle_before_io(input)?;
        self.copy_files(src, HostFile { file: &output, fd: outf }, n)
    }

    fn copy_to_terminal(&mut self, HostFile { file: input, fd: inf }: HostFile<'_>, output: &File, n: u64) -> Answer {
        let Some(Special::Terminal(end)) = &output.special else { return Err(Errno::EINVAL.into()) };
        if !input.plain() {
            return Err(Errno::EINVAL.into());
        }
        self.settle_before_io(input)?;
        let mut bytes = vec![0; window(n)];
        let got = self.h.read(inf, &mut bytes);
        if got <= 0 {
            return signed_answer(i64::from(got));
        }
        input.read_done(got);
        let count = usize::try_from(got).map_err(|_| Errno::EIO)?;
        let result = end.write_bytes(self, output, bytes.get(..count).ok_or(Errno::EIO)?);
        let sent = result.as_ref().copied().unwrap_or(0);
        if sent < byte_count(count) {
            let at = self.h.seek(inf, sent.cast_signed().saturating_sub(i64::from(got)), ARMU_HOST_SEEK_CUR);
            if at < 0 {
                return Err(Halt::host("sendfile: the host did not rewind the unwritten input"));
            }
            input.seek_done(at);
        }
        result
    }

    fn copy_to_pipe(&mut self, src: HostFile<'_>, output: &File, n: u64) -> Answer {
        let pipe = output.out_pipe().ok_or(Errno::EBADF)?;
        if pipe.readers.get() == 0 {
            return Err(self.broken_pipe());
        }
        let mut queue = pipe.buf.try_borrow_mut().map_err(|_| Errno::EIO)?;
        let room = pipe.free_space().min(window(n));
        if room == 0 && n != 0 {
            if u64::from(output.status.get()) & O_NONBLOCK != 0 {
                return Err(Errno::EAGAIN.into());
            }
            return Err(Halt::RETRY);
        }
        let mut buf = vec![0u8; room];
        let got = self.h.read(src.fd, &mut buf);
        src.file.read_done(got);
        let count = usize::try_from(got).map_err(|_| Halt::from_error(i64::from(got)))?;
        if count != 0 {
            queue.extend(buf.iter().take(count));
            pipe.append_pages(count, false);
        }
        Ok(byte_count(count))
    }

    fn copy_files(&mut self, src: HostFile<'_>, dst: HostFile<'_>, n: u64) -> Answer {
        let n = n.min(COPY_MAX);
        let mut buf = vec![0u8; 65536];
        let mut total = core::mem::take(&mut self.th.wrote).min(n);
        while total < n {
            let Some(chunk) = buf.get_mut(..window(n.saturating_sub(total))) else { break };
            let got = self.h.read(src.fd, chunk);
            src.file.read_done(got);
            let Ok(count) = usize::try_from(got) else {
                return if total != 0 { Ok(total) } else { Err(Halt::from_error(i64::from(got))) };
            };
            if count == 0 {
                break;
            }
            let Some(mut rest) = buf.get(..count) else { break };
            while !rest.is_empty() {
                let w = self.h.write(dst.fd, rest);
                dst.file.write_done(w);
                if w <= 0 {
                    let unwritten = byte_count(rest.len()).cast_signed();
                    let at = self.h.seek(src.fd, unwritten.saturating_neg(), ARMU_HOST_SEEK_CUR);
                    if at < 0 {
                        return Err(Halt::host("copy of a file: the host did not move the input back past what it could not write"));
                    }
                    src.file.seek_done(at);
                    if w == 0 {
                        return Err(Halt::host("copy of a file: the host wrote 0 bytes"));
                    }
                    return self.host_write_error(dst.file, (w, total), Mode::Blocking);
                }
                let wrote = usize::try_from(w).unwrap_or(0);
                total = total.saturating_add(byte_count(wrote));
                rest = rest.get(wrote..).unwrap_or_default();
            }
        }
        self.file_written(dst.file, total.cast_signed());
        Ok(total)
    }

    pub(super) fn copy_between(&mut self, [in_fd, out_fd]: [u64; 2], pointers: [u64; 2], (n, flags): (u64, u32)) -> Answer {
        let (Some(input), Some(output)) = (self.data_file(in_fd), self.data_file(out_fd)) else { return Err(Errno::EBADF.into()) };
        let [src, dst] = pointers;
        let offsets = [self.copy_offset(src)?, self.copy_offset(dst)?];
        if flags != 0 {
            return Err(Errno::EINVAL.into());
        }
        if input.dir || output.dir {
            return Err(Errno::EISDIR.into());
        }
        if !input.can_read() || !output.can_write() || u64::from(output.status.get()) & O_APPEND != 0 {
            return Err(Errno::EBADF.into());
        }
        if matches!(input.special, Some(Special::Proc(_))) {
            return Err(Errno::EXDEV.into());
        }
        if matches!(input.special, Some(Special::Mem(_))) || matches!(output.special, Some(Special::Mem(_))) {
            return Err(self.limit_halt("copy_file_range", "of a memfd", ""));
        }
        if input.pipe.is_some() || output.pipe.is_some() || input.special.is_some() || output.special.is_some() {
            return Err(Errno::EINVAL.into());
        }
        let len = Self::copy_length([&input, &output], offsets, n)?;
        let (inf, outf) = (input.handle(), output.handle());
        check(i64::from(inf))?;
        check(i64::from(outf))?;
        if self.write_stales("copy_file_range", &output) {
            return Ok(0);
        }
        self.settle_before_io(&input)?;
        let mut q = Copy { src: HostFile { file: &input, fd: inf }, dst: HostFile { file: &output, fd: outf }, offsets, pointers, len };
        if same_file(&input, &output) {
            self.check_overlap(&mut q)?;
        }
        let bytes = if inf == outf { self.copy_within(&q)? } else { self.copy_distinct(&q)? };
        self.publish_offsets(&q, bytes)
    }

    fn publish_offsets(&mut self, q: &Copy<'_>, bytes: u64) -> Answer {
        if bytes > 0 {
            for (at, off) in q.pointers.into_iter().zip(q.offsets) {
                if let Some(start) = off {
                    let end = start.cast_unsigned().saturating_add(bytes);
                    self.put(at, &end.to_le_bytes()).ok_or(Errno::EFAULT)?;
                }
            }
        }
        Ok(bytes)
    }

    fn copy_offset(&self, at: u64) -> Result<Option<i64>, Errno> {
        if at == 0 {
            Ok(None)
        } else {
            Ok(Some(self.mem.read_u64(at).ok_or(Errno::EFAULT)?.cast_signed()))
        }
    }

    fn copy_length(files: [&File; 2], offsets: [Option<i64>; 2], n: u64) -> Result<u64, Errno> {
        if offsets.iter().zip(files).any(|(off, f)| off.unwrap_or(f.pos.get()).cast_unsigned().checked_add(n).is_none()) {
            return Err(Errno::EOVERFLOW);
        }
        if offsets.iter().flatten().any(|&off| off < 0) {
            return Err(Errno::EINVAL);
        }
        let mut len = n.min(COPY_MAX);
        for (i, off) in offsets.iter().enumerate() {
            if let Some(off) = off {
                let room = i64::MAX.saturating_sub(*off).cast_unsigned();
                if room == 0 && len != 0 && i == 1 {
                    return Err(Errno::EFBIG);
                }
                len = len.min(room);
            }
        }
        Ok(len)
    }

    fn check_overlap(&self, q: &mut Copy<'_>) -> Result<(), Halt> {
        let a = q.offsets[0].unwrap_or(q.src.file.pos.get()).cast_unsigned();
        let b = q.offsets[1].unwrap_or(q.dst.file.pos.get()).cast_unsigned();
        let mut st = ArmuHostStat::default();
        check(i64::from(self.h.fstat(q.src.fd, &mut st)))?;
        q.len = q.len.min(st.size.saturating_sub(a));
        if a < b.saturating_add(q.len) && b < a.saturating_add(q.len) {
            return Err(Errno::EINVAL.into());
        }
        Ok(())
    }

    fn copy_within(&mut self, q: &Copy<'_>) -> Answer {
        let fd = q.src.fd;
        let was = check(self.h.seek(fd, 0, ARMU_HOST_SEEK_CUR))?;
        let total = core::mem::take(&mut self.th.wrote).min(q.len).cast_signed();
        let [from, to] = q.offsets.map(|off| off.unwrap_or(was).saturating_add(total));
        let mut cursor = Cursor { from, to, total };
        self.move_chunks(q, &mut cursor);
        let total = cursor.total;
        let end = if q.offsets.contains(&None) && total > 0 { was.saturating_add(total) } else { was };
        self.fetch_at_position(fd);
        if self.h.seek(fd, end, ARMU_HOST_SEEK_SET) < 0 {
            return Err(Halt::host(RESTORE));
        }
        q.src.file.seek_done(end);
        if total > 0 {
            self.file_changed(crate::shared_file::key(q.dst.file), cursor.to.saturating_sub(total).cast_unsigned(), cursor.to.cast_unsigned());
        }
        signed_answer(total)
    }

    fn move_chunks(&mut self, q: &Copy<'_>, c: &mut Cursor) {
        let mut buf = vec![0u8; 65536];
        let fd = q.src.fd;
        while c.total.cast_unsigned() < q.len {
            let Some(chunk) = buf.get_mut(..window(q.len.saturating_sub(c.total.cast_unsigned()))) else { break };
            if self.h.seek(fd, c.from, ARMU_HOST_SEEK_SET) < 0 {
                break;
            }
            let got = self.h.read(fd, chunk);
            if got <= 0 {
                if c.total == 0 && got < 0 {
                    c.total = i64::from(got);
                }
                break;
            }
            let Some(chunk) = buf.get(..usize::try_from(got).unwrap_or(0)) else { break };
            if self.h.seek(fd, c.to, ARMU_HOST_SEEK_SET) < 0 {
                break;
            }
            let w = self.h.write(fd, chunk);
            if w <= 0 {
                if w < 0 {
                    let result = self.host_write_error(q.dst.file, (w, c.total.cast_unsigned()), Mode::Blocking);
                    c.total = self.finish_call(result);
                }
                break;
            }
            c.from = c.from.saturating_add(i64::from(w));
            c.to = c.to.saturating_add(i64::from(w));
            c.total = c.total.saturating_add(i64::from(w));
        }
    }

    fn copy_distinct(&mut self, q: &Copy<'_>) -> Answer {
        let mut saved = [None; 2];
        let ends = [q.src, q.dst];
        // A failed second seek must still restore the first cursor.
        let result = (|| {
            for ((slot, f), off) in saved.iter_mut().zip(ends).zip(q.offsets) {
                if let Some(at) = off {
                    let was = check(self.h.seek(f.fd, 0, ARMU_HOST_SEEK_CUR))?;
                    let resume = at.saturating_add(self.th.wrote.min(q.len).cast_signed());
                    if self.h.seek(f.fd, resume, ARMU_HOST_SEEK_SET) < 0 {
                        return Err(Errno::EIO.into());
                    }
                    *slot = Some(was);
                }
            }
            self.copy_files(q.src, q.dst, q.len)
        })();
        // Record a stop before cleanup. A failed restore has the last word.
        let raw = self.finish_call(result);
        for (position, f) in saved.into_iter().zip(ends) {
            if let Some(was) = position {
                self.fetch_at_position(f.fd);
                if self.h.seek(f.fd, was, ARMU_HOST_SEEK_SET) < 0 {
                    return Err(Halt::host(RESTORE));
                }
                f.file.seek_done(was);
            }
        }
        signed_answer(raw)
    }
}
// Whether two host files are one file: the same inode, or without one the same path. A stream the host redirected has neither, and is no other file's twin.
fn same_file(a: &File, b: &File) -> bool {
    if a.ino != 0 && b.ino != 0 {
        return a.ino == b.ino;
    }
    a.reopen && b.reopen && a.path() == b.path()
}
