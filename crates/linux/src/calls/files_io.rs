// The calls that reserve, flush or move bytes of files, and the pipe calls that go with them: fallocate, sync_file_range, readahead, openat2, mknodat, splice,
// tee and vmsplice. The call table has their rows (files.rs); the answers for bad arguments are the ones a Linux kernel gave in tests/e2e/linux/files.c.
use crate::syscall::calls::handles_state::{FALLOC_KEEP_SIZE, FALLOC_PUNCH_HOLE};
use crate::syscall::*;
use crate::ARMU_STOP_HOST;

const E2BIG: i32 = 7;
const ENODEV: i32 = 19;
const EFBIG: i32 = 27;
// The most bytes a call writes as zeros inside a file to punch a hole.
const PUNCH_MAX: i64 = 1 << 20;
const FALLOC_ZERO_RANGE: u64 = 16;
const FALLOC_VALID: u64 = 1 | 2 | 8 | 16 | 32 | 64;
const SPLICE_F_NONBLOCK: u64 = 2;
const SPLICE_F_ALL: u64 = 15;
const S_IFMT: u64 = 0o170000;
const S_IFREG: u64 = 0o100000;
const S_IFDIR: u64 = 0o040000;
// The size of struct open_how, and the most a caller may pass (one page: a larger struct has a tail of fields no kernel knows).
const OPEN_HOW_SIZE: u64 = 24;
// Every open flag of AArch64 Linux that openat2 takes: the access mode, then the bits 6 to 22 (O_CREAT to O_TMPFILE).
const OPEN_VALID: u64 = 3 | (((1 << 23) - 1) & !0x3f);
const RESOLVE_VALID: u64 = 0x3f;

// The pipe a file is an end of.
fn pipe_of(f: &File) -> Option<Rc<Pipe>> {
    f.pipe.clone()
}
fn can_read(f: &File) -> bool {
    f.status.get() & 3 != 1
}
fn can_write(f: &File) -> bool {
    f.status.get() & 3 != 0
}
impl File {
    // A host file with a position that data can be moved at: not a directory, a device or a standard stream.
    pub(crate) fn plain(&self) -> bool {
        self.reopen && !self.dir && !self.chr && self.pipe.is_none() && self.special.is_none()
    }
}

impl Proc {
    // fallocate. A file system that has no blocks to reserve does what a tmpfs does: the size grows, and a range is zeroed by punching. The modes that no file
    // system takes are refused here as the VFS refuses them; the others (ZERO_RANGE, COLLAPSE_RANGE, INSERT_RANGE, UNSHARE_RANGE) are for a file system of
    // their own, and stop.
    pub(crate) fn fallocate(&mut self, fd: u64, mode: u64, offset: i64, len: i64) -> i64 {
        let Some(f) = self.data_file(fd) else { return err(ARMU_ERRNO_EBADF) };
        if offset < 0 || len <= 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let punch = mode & FALLOC_PUNCH_HOLE != 0;
        if mode & !FALLOC_VALID != 0 || (punch && mode & FALLOC_ZERO_RANGE != 0) || (punch && mode & FALLOC_KEEP_SIZE == 0) {
            return err(ARMU_ERRNO_EOPNOTSUPP);
        }
        if !can_write(&f) {
            return err(ARMU_ERRNO_EBADF);
        }
        if pipe_of(&f).is_some() {
            return err(ARMU_ERRNO_ESPIPE);
        }
        if f.memfd().is_none() && !f.plain() {
            return err(ENODEV);
        }
        let Some(end) = offset.checked_add(len) else { return err(EFBIG) };
        if let Some(memfd) = f.memfd() {
            return memfd.allocate(self, mode, offset as u64, end as u64);
        }
        if mode > FALLOC_KEEP_SIZE && mode != FALLOC_PUNCH_HOLE | FALLOC_KEEP_SIZE {
            return self.limit("fallocate", "a mode other than 0, KEEP_SIZE and PUNCH_HOLE with KEEP_SIZE", "");
        }
        let hfd = f.handle();
        if hfd < 0 {
            return hfd as i64;
        }
        let mut s = ArmuHostStat::default();
        let r = self.h.fstat(hfd, &mut s);
        if r < 0 {
            return r as i64;
        }
        let size = i64::try_from(s.size).unwrap_or(i64::MAX);
        if mode == 0 {
            if end <= size {
                return 0;
            }
            let r = self.h.ftruncate(hfd, end);
            self.file_changed(crate::shared_file::key(&f), 0, 0);
            return r as i64;
        }
        if mode == FALLOC_KEEP_SIZE || offset >= size {
            return 0;
        }
        // PUNCH_HOLE: the bytes of the range that the file has become zeros, through the position of the host, which the call puts back.
        if f.hflags & ARMU_HOST_O_APPEND != 0 {
            return self.limit("fallocate", "PUNCH_HOLE on a file opened with O_APPEND", "");
        }
        if self.write_stales("fallocate", &f) {
            return 0;
        }
        // The host has no way to punch: a range that reaches the end of the file is cut off and the file grown again, which the host does in no time; a range
        // inside the file is written as zeros, so a long one would hold the step of the run for as long as the host takes (no call does unbounded work).
        if end >= size {
            let cut = self.h.ftruncate(hfd, offset);
            if cut < 0 {
                return cut as i64;
            }
            if self.h.ftruncate(hfd, size) < 0 {
                return self.stop(ARMU_STOP_HOST, "fallocate: the host did not grow the file back to its size");
            }
            // The pages of shared mappings read the hole as the file does.
            self.file_changed(crate::shared_file::key(&f), offset as u64, size as u64);
            return 0;
        }
        if end - offset > PUNCH_MAX {
            return self.limit("fallocate", "PUNCH_HOLE of more than 1 MiB inside a file", "");
        }
        let was = self.h.seek(hfd, 0, ARMU_HOST_SEEK_CUR);
        if was < 0 || self.h.seek(hfd, offset, ARMU_HOST_SEEK_SET) < 0 {
            return if was < 0 { was } else { err(ARMU_ERRNO_EIO) };
        }
        let zeros = [0u8; 4096];
        let mut left = end.min(size) - offset;
        let mut result = 0i64;
        while left > 0 {
            let Some(chunk) = zeros.get(..left.min(4096) as usize) else { break };
            let w = self.h.write(hfd, chunk);
            if w <= 0 {
                result = if w < 0 { w as i64 } else { err(ARMU_ERRNO_EIO) };
                break;
            }
            left -= w as i64;
        }
        self.fetch_at_position(hfd);
        if self.h.seek(hfd, was, ARMU_HOST_SEEK_SET) < 0 {
            return self.stop(ARMU_STOP_HOST, "fallocate: the host did not move the file back to its position");
        }
        f.seek_done(was);
        self.file_changed(crate::shared_file::key(&f), offset as u64, (end.min(size) - left) as u64);
        result
    }

    // sync_file_range: the layer has no cache between a write and the host, so a range is as written as it can be. The kernel answers for what the
    // arguments and the file make of it.
    pub(crate) fn sync_file_range(&mut self, fd: u64, offset: i64, nbytes: i64, flags: u64) -> i64 {
        if flags as u32 & !7 != 0 || offset < 0 || nbytes < 0 || offset.checked_add(nbytes).is_none() {
            return err(ARMU_ERRNO_EINVAL);
        }
        let Some(f) = self.data_file(fd) else { return err(ARMU_ERRNO_EBADF) };
        // Only a file, a directory and a link can be synced: a pipe, a device and the rest are no files for it.
        if f.memfd().is_some() {
            0
        } else if f.dir || f.plain() {
            self.file_settle(&f)
        } else {
            err(ARMU_ERRNO_ESPIPE)
        }
    }

    // readahead: a hint, which a file of the host takes and a descriptor with no pages of a file (a directory, a pipe, a device) refuses.
    pub(crate) fn readahead(&mut self, fd: u64) -> i64 {
        let Some(f) = self.data_file(fd) else { return err(ARMU_ERRNO_EBADF) };
        if !can_read(&f) {
            return err(ARMU_ERRNO_EBADF);
        }
        if f.plain() || f.memfd().is_some() {
            0
        } else {
            err(ARMU_ERRNO_EINVAL)
        }
    }

    // openat2: openat with the arguments in a struct that has a size, so that it can grow. A struct this layer does not know must be zero past its end, and
    // every flag must be one a kernel has (openat ignores the rest). RESOLVE_* restrict how a path is walked, which the layer does not do.
    pub(crate) fn openat2(&mut self, dirfd: i64, path_addr: u64, how_addr: u64, size: u64) -> i64 {
        if size < OPEN_HOW_SIZE {
            return err(ARMU_ERRNO_EINVAL);
        }
        if size > PAGE {
            return err(E2BIG);
        }
        let Some(raw) = self.mem.read_array::<24>(how_addr) else { return err(ARMU_ERRNO_EFAULT) };
        let word = |at: usize| u64::from_le_bytes(raw.get(at..at + 8).and_then(|b| b.try_into().ok()).unwrap_or([0; 8]));
        let (flags, mode, resolve) = (word(0), word(8), word(16));
        for at in OPEN_HOW_SIZE..size {
            match how_addr.checked_add(at).and_then(|a| self.mem.read_u8(a)) {
                None => return err(ARMU_ERRNO_EFAULT),
                Some(0) => {}
                Some(_) => return err(E2BIG),
            }
        }
        const O_TMPFILE: u64 = 0o20000000 | O_DIRECTORY;
        if flags & !OPEN_VALID != 0 || mode & !0o7777 != 0 || resolve & !RESOLVE_VALID != 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        if mode != 0 && flags & O_CREAT == 0 && flags & O_TMPFILE != O_TMPFILE {
            return err(ARMU_ERRNO_EINVAL);
        }
        if flags & O_PATH != 0 && flags & !(O_PATH | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC) != 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        if resolve != 0 {
            return err(ARMU_ERRNO_ENOSYS);
        }
        self.openat(dirfd, path_addr, flags, mode)
    }

    // mknodat: a regular file is a file created empty. The other kinds (a named pipe, a device, a socket) are EPERM, as on a file system without them.
    pub(crate) fn mknodat(&mut self, dirfd: i64, path_addr: u64, mode: u64) -> i64 {
        let special = match mode & S_IFMT {
            S_IFREG | 0 => false,
            S_IFDIR => return err(ARMU_ERRNO_EPERM),
            0o020000 | 0o060000 | 0o010000 | 0o140000 => true,
            _ => return err(ARMU_ERRNO_EINVAL),
        };
        let (path, tail) = match self.resolve_entry(dirfd, path_addr) {
            Ok(p) => p,
            Err(e) => return e,
        };
        if let Some(e) = self.create_refusal(&path, tail) {
            return e;
        }
        if let Err(e) = self.may_create(&path, false) {
            return e;
        }
        if special {
            let taken = self.h.stat(&path, ARMU_HOST_AT_SYMLINK_NOFOLLOW, &mut ArmuHostStat::default()) >= 0;
            return err(if taken { ARMU_ERRNO_EEXIST } else { ARMU_ERRNO_EPERM });
        }
        let born = self.birth(&path);
        let fd = self.h.open(&path, ARMU_HOST_O_WRONLY | ARMU_HOST_O_CREAT | ARMU_HOST_O_EXCL, (mode as u32) & 0o7777 & !self.umask);
        if fd < 0 {
            return fd as i64;
        }
        let owned = born.plain() || self.own_new_fd(fd, &born);
        self.h.close(fd);
        if owned {
            0
        } else {
            err(ARMU_ERRNO_EIO)
        }
    }

    // The offset a splice names: None for no pointer, or what the pointer holds.
    fn splice_offset(&self, addr: u64) -> Result<Option<i64>, i64> {
        if addr == 0 {
            return Ok(None);
        }
        match self.mem.read_u64(addr) {
            None => Err(err(ARMU_ERRNO_EFAULT)),
            Some(v) if (v as i64) < 0 => Err(err(ARMU_ERRNO_EINVAL)),
            Some(v) => Ok(Some(v as i64)),
        }
    }

    // A kernel refuses a transfer whose end is no file offset. Without an offset pointer it starts at the position of the file.
    fn splice_range(file: &File, off: Option<i64>, len: u64) -> Result<(), i64> {
        let start = off.unwrap_or_else(|| file.pos.get());
        match i64::try_from(len).ok().and_then(|len| start.checked_add(len)) {
            Some(_) => Ok(()),
            None => Err(err(ARMU_ERRNO_EINVAL)),
        }
    }

    // What a splice or a tee does when the pipe it takes from has nothing: the end of the data when no writer is left, else a wait or EAGAIN.
    fn pipe_idle(&mut self, nonblock: bool, writers: u32) -> i64 {
        if writers == 0 {
            0
        } else if nonblock {
            err(ARMU_ERRNO_EAGAIN)
        } else {
            self.wait_for(Wait::Retry, None)
        }
    }

    pub(crate) fn splice(&mut self, a: [u64; 6]) -> i64 {
        let (len, flags) = (a[4], a[5]);
        if flags & !SPLICE_F_ALL != 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        // An empty request is done before the descriptors are looked at.
        if len == 0 {
            return 0;
        }
        let (Some(fin), Some(fout)) = (self.data_file(a[0]), self.data_file(a[2])) else { return err(ARMU_ERRNO_EBADF) };
        if !can_read(&fin) || !can_write(&fout) {
            return err(ARMU_ERRNO_EBADF);
        }
        // A kernel moves the bytes between a pipe and a socket; the layer has no such path, and EINVAL would be an answer it does not give.
        if fin.socket().is_some() || fout.socket().is_some() {
            return self.limit("splice", "of a socket", "");
        }
        let (ip, op) = (pipe_of(&fin), pipe_of(&fout));
        let nonblock = flags & SPLICE_F_NONBLOCK != 0
            || (ip.is_some() && fin.status.get() as u64 & O_NONBLOCK != 0)
            || (op.is_some() && fout.status.get() as u64 & O_NONBLOCK != 0);
        match (ip, op) {
            (Some(i), Some(o)) => {
                if a[1] != 0 || a[3] != 0 {
                    return err(ARMU_ERRNO_ESPIPE);
                }
                if Rc::ptr_eq(&i, &o) {
                    return err(ARMU_ERRNO_EINVAL);
                }
                self.pipe_to_pipe(&i, &o, len, nonblock, false)
            }
            (Some(i), None) => {
                if a[1] != 0 {
                    return err(ARMU_ERRNO_ESPIPE);
                }
                // A kernel reads the offset before it looks at the file.
                let off = match self.splice_offset(a[3]) {
                    Ok(o) => o,
                    Err(e) => return e,
                };
                let stream = !fout.reopen && fout.special.is_none() && fout.hfd.get() >= 0;
                if (!stream && !fout.plain() && fout.memfd().is_none()) || fout.status.get() as u64 & O_APPEND != 0 {
                    return err(ARMU_ERRNO_EINVAL);
                }
                if let Err(e) = Self::splice_range(&fout, off, len) {
                    return e;
                }
                self.pipe_to_file(&i, &fout, off, a[3], len, nonblock)
            }
            (None, Some(o)) => {
                if a[3] != 0 {
                    return err(ARMU_ERRNO_ESPIPE);
                }
                if !fin.plain() && fin.memfd().is_none() {
                    return err(ARMU_ERRNO_EINVAL);
                }
                let off = match self.splice_offset(a[1]) {
                    Ok(o) => o,
                    Err(e) => return e,
                };
                if let Err(e) = Self::splice_range(&fin, off, len) {
                    return e;
                }
                self.file_to_pipe(&fin, off, a[1], &o, len, nonblock)
            }
            (None, None) => err(ARMU_ERRNO_EINVAL),
        }
    }

    // The bytes of the pipe i go to the pipe o: moved by splice, copied by tee (which leaves them in i).
    fn pipe_to_pipe(&mut self, i: &Rc<Pipe>, o: &Rc<Pipe>, len: u64, nonblock: bool, copy: bool) -> i64 {
        if len == 0 {
            return 0;
        }
        let (Ok(mut from), Ok(mut to)) = (i.buf.try_borrow_mut(), o.buf.try_borrow_mut()) else { return err(ARMU_ERRNO_EIO) };
        if from.is_empty() {
            return self.pipe_idle(nonblock, i.writers.get());
        }
        if o.readers.get() == 0 {
            drop((from, to));
            return self.broken_pipe();
        }
        let room = PIPE_CAP.saturating_sub(to.len());
        if room == 0 {
            return if nonblock { err(ARMU_ERRNO_EAGAIN) } else { self.wait_for(Wait::Retry, None) };
        }
        let k = (len.min(IO_MAX) as usize).min(from.len()).min(room);
        to.extend(from.iter().take(k).copied().collect::<Vec<u8>>());
        if !copy {
            from.drain(..k);
        }
        k as i64
    }

    fn pipe_to_file(&mut self, i: &Rc<Pipe>, out: &File, off: Option<i64>, off_addr: u64, len: u64, nonblock: bool) -> i64 {
        if len == 0 {
            return 0;
        }
        let data: Vec<u8> = {
            let Ok(from) = i.buf.try_borrow() else { return err(ARMU_ERRNO_EIO) };
            if from.is_empty() {
                return self.pipe_idle(nonblock, i.writers.get());
            }
            from.iter().take(len.min(IO_MAX) as usize).copied().collect()
        };
        if out.memfd().is_some() {
            return self.limit("splice", "of a memfd", "");
        }
        if self.write_stales("splice", out) {
            return 0;
        }
        let hfd = out.handle();
        if hfd < 0 {
            return hfd as i64;
        }
        let w = match off {
            None => {
                let w = self.h.write(hfd, &data);
                out.write_done(w);
                self.file_written(out, w.into());
                w
            }
            Some(at) => {
                let was = self.h.seek(hfd, 0, ARMU_HOST_SEEK_CUR);
                if was < 0 || self.h.seek(hfd, at, ARMU_HOST_SEEK_SET) < 0 {
                    return if was < 0 { was } else { err(ARMU_ERRNO_EIO) };
                }
                let w = self.h.write(hfd, &data);
                self.fetch_at_position(hfd);
                if self.h.seek(hfd, was, ARMU_HOST_SEEK_SET) < 0 {
                    return self.stop(ARMU_STOP_HOST, "splice: the host did not move the file back to its position");
                }
                out.seek_done(was);
                if w > 0 {
                    self.file_changed(crate::shared_file::key(out), at as u64, (at as u64).saturating_add(w as u64));
                }
                w
            }
        };
        if w < 0 {
            return self.host_write_error(out, w, 0, nonblock);
        }
        if w == 0 {
            return self.stop(ARMU_STOP_HOST, "splice: the host wrote 0 bytes");
        }
        if let (Some(at), true) = (off, w > 0) {
            if self.put(off_addr, &(at as u64 + w as u64).to_le_bytes()).is_none() {
                return err(ARMU_ERRNO_EFAULT);
            }
        }
        if let Ok(mut from) = i.buf.try_borrow_mut() {
            from.drain(..(w as usize).min(data.len()));
        }
        w as i64
    }

    fn file_to_pipe(&mut self, inp: &File, off: Option<i64>, off_addr: u64, o: &Rc<Pipe>, len: u64, nonblock: bool) -> i64 {
        if len == 0 {
            return 0;
        }
        if o.readers.get() == 0 {
            return self.broken_pipe();
        }
        let room = PIPE_CAP.saturating_sub(o.buf.try_borrow().map_or(PIPE_CAP, |b| b.len()));
        if room == 0 {
            return if nonblock { err(ARMU_ERRNO_EAGAIN) } else { self.wait_for(Wait::Retry, None) };
        }
        if let Some(memfd) = inp.memfd() {
            return if off.unwrap_or(inp.pos.get()) as u64 >= memfd.size() { 0 } else { self.limit("splice", "of a memfd", "") };
        }
        let hfd = inp.handle();
        if hfd < 0 {
            return hfd as i64;
        }
        let settled = self.file_settle(inp);
        if settled < 0 {
            return settled;
        }
        let mut data = vec![0u8; (len.min(IO_MAX) as usize).min(room)];
        let r = match off {
            None => {
                let r = self.h.read(hfd, &mut data);
                inp.read_done(r);
                r
            }
            Some(at) => {
                let was = self.h.seek(hfd, 0, ARMU_HOST_SEEK_CUR);
                if was < 0 || self.h.seek(hfd, at, ARMU_HOST_SEEK_SET) < 0 {
                    return if was < 0 { was } else { err(ARMU_ERRNO_EIO) };
                }
                let r = self.h.read(hfd, &mut data);
                self.fetch_at_position(hfd);
                if self.h.seek(hfd, was, ARMU_HOST_SEEK_SET) < 0 {
                    return self.stop(ARMU_STOP_HOST, "splice: the host did not move the file back to its position");
                }
                inp.seek_done(was);
                r
            }
        };
        if r <= 0 {
            return r as i64;
        }
        if let Some(at) = off {
            if self.put(off_addr, &(at as u64 + r as u64).to_le_bytes()).is_none() {
                return err(ARMU_ERRNO_EFAULT);
            }
        }
        let Ok(mut q) = o.buf.try_borrow_mut() else { return err(ARMU_ERRNO_EIO) };
        q.extend(data.iter().take(r as usize));
        r as i64
    }

    pub(crate) fn tee(&mut self, fd_in: u64, fd_out: u64, len: u64, flags: u64) -> i64 {
        if flags & !SPLICE_F_ALL != 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        if len == 0 {
            return 0;
        }
        let (Some(fin), Some(fout)) = (self.data_file(fd_in), self.data_file(fd_out)) else { return err(ARMU_ERRNO_EBADF) };
        if !can_read(&fin) || !can_write(&fout) {
            return err(ARMU_ERRNO_EBADF);
        }
        let (Some(i), Some(o)) = (pipe_of(&fin), pipe_of(&fout)) else { return err(ARMU_ERRNO_EINVAL) };
        if Rc::ptr_eq(&i, &o) {
            return err(ARMU_ERRNO_EINVAL);
        }
        let nonblock = flags & SPLICE_F_NONBLOCK != 0 || fin.status.get() as u64 & O_NONBLOCK != 0 || fout.status.get() as u64 & O_NONBLOCK != 0;
        self.pipe_to_pipe(&i, &o, len, nonblock, true)
    }

    // vmsplice: the pieces of the guest's memory go into a pipe (its write end) or come out of it (its read end), as a write or a read of the pipe does.
    pub(crate) fn vmsplice(&mut self, fd: u64, iov: u64, count: u64, flags: u64) -> i64 {
        if flags & !SPLICE_F_ALL != 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let Some(f) = self.data_file(fd) else { return err(ARMU_ERRNO_EBADF) };
        let Some(pipe) = pipe_of(&f) else { return err(ARMU_ERRNO_EBADF) };
        let parts = match self.read_iovec(iov, count) {
            Ok(p) => p,
            Err(e) => return e,
        };
        let nonblock = flags & SPLICE_F_NONBLOCK != 0 || f.status.get() as u64 & O_NONBLOCK != 0;
        if f.writes() {
            return self.pipe_write(&pipe, nonblock, &parts);
        }
        // From the pipe: the first piece waits for data, the next ones take what is there.
        let mut total = 0i64;
        for (base, n) in parts {
            if n == 0 {
                continue;
            }
            if total != 0 && pipe.buf.try_borrow().map_or(true, |b| b.is_empty()) {
                break;
            }
            let k = self.mem.room(base, n.min(IO_MAX));
            if k == 0 {
                return if total != 0 { total } else { err(ARMU_ERRNO_EFAULT) };
            }
            let r = self.pipe_read(&pipe, nonblock, base, k);
            if r < 0 || !matches!(self.after, After::Return) {
                return if total != 0 { total } else { r };
            }
            total += r;
            if (r as u64) < n {
                break;
            }
        }
        total
    }
}
