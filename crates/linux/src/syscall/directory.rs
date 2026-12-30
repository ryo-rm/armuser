#![forbid(unsafe_code)]

use super::*;
use crate::answer::{signed_answer, Answer, Halt};
use armuser_linux_logic::args::{int, uint};
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::{byte_count, Buffer};

struct Records {
    buf: Vec<u8>,
    pos: usize,
    old: bool,
}

impl Proc {
    pub(super) fn directory_records(&mut self, fd: u64, Buffer { addr, len }: Buffer) -> Answer {
        let f = self.data_file(fd).ok_or(Errno::EBADF)?;
        if !f.dir {
            return Err(Errno::ENOTDIR.into());
        }
        if int(len) < 0 {
            return Err(Errno::EINVAL.into());
        }
        let n = len.min(65536);
        let room = self.mem.reach_to_write(addr, n.max(1));
        let old = crate::arm_only!(self.arm_number() == Some(141), false);
        let faults = n >= if old { 16 } else { 24 };
        if !crate::abi!(self, crate::a32::user_buffer(addr, n), Self::user_buffer(addr, n)) {
            return Err(Errno::EFAULT.into());
        }
        if let Some(place) = f.name.as_ref().filter(|_| !matches!(f.special, Some(Special::Proc(_)))) {
            if place.state() != State::Named {
                return Err(Errno::ENOENT.into());
            }
            self.settle_name(place).map_err(Halt::from_error)?;
        }
        let mut records = Records { buf: vec![0; usize::try_from(room.min(n)).map_err(|_| Errno::EFAULT)?], pos: 0, old };
        let result = if let Some(Special::Proc(dir)) = &f.special {
            Ok(dir.dirents(self, &f, &mut records.buf, &mut records.pos, old))
        } else {
            records.host(&f, self.h, &self.added_entries(&f.path()))
        };
        let Records { buf, pos, .. } = records;
        if pos == 0 && room < n && faults && result == Ok(Errno::EINVAL.negated()) {
            return Err(Errno::EFAULT.into());
        }
        // A malformed host record stops the run only after the prefix has been copied.
        if pos > 0 {
            self.put(addr, buf.get(..pos).ok_or(Errno::EFAULT)?).ok_or(Errno::EFAULT)?;
        }
        signed_answer(result.map_err(Halt::host)?)
    }

    fn added_entries(&self, dir: &[u8]) -> Vec<(Vec<u8>, u64, u8)> {
        if dir != b"/dev" {
            return Vec::new();
        }
        crate::procfs::DEV
            .iter()
            .filter_map(|&(name, _)| {
                let node = self.added_node(&[b"/dev/", name].concat())?;
                Some((name.to_vec(), self.ino_of(node), (node.kind() >> 12).to_le_bytes()[0]))
            })
            .collect()
    }
}

impl Records {
    fn emit(&mut self, f: &File, (ino, kind, name): (u64, u8, &[u8])) -> bool {
        record(f, &mut self.buf, &mut self.pos, self.old, ino, kind, name)
    }

    fn count_or(&self, error: i64) -> i64 {
        if self.pos > 0 {
            byte_count(self.pos).cast_signed()
        } else {
            error
        }
    }

    fn dots(&mut self, f: &File, h: Host) -> Result<(), i64> {
        while f.dots.get() < 2 {
            let mut s = ArmuHostStat { ino: f.ino, ..ArmuHostStat::default() };
            if f.dots.get() == 1 {
                let mut dir = f.path();
                let cut = dir.iter().rposition(|&c| c == b'/').filter(|&i| i != 0).unwrap_or(1);
                dir.truncate(cut);
                let r = h.stat(&dir, 0, &mut s);
                if r < 0 {
                    return Err(i64::from(r));
                }
            }
            let name: &[u8] = if f.dots.get() == 0 { b"." } else { b".." };
            if !self.emit(f, (s.ino, 4, name)) {
                return Err(Errno::EINVAL.negated());
            }
            f.dots.set(f.dots.get().saturating_add(1));
        }
        Ok(())
    }

    fn host(&mut self, f: &File, h: Host, added: &[(Vec<u8>, u64, u8)]) -> Result<i64, &'static str> {
        let fd = f.named_handle();
        if fd < 0 {
            return Ok(self.count_or(i64::from(fd)));
        }
        if let Err(e) = self.dots(f, h) {
            return Ok(self.count_or(e));
        }
        loop {
            if f.held.borrow().is_empty() {
                let mut rec = vec![0; 4096];
                let got = h.readdir(fd, &mut rec);
                if got < 0 {
                    return Ok(self.count_or(i64::from(got)));
                }
                if got == 0 {
                    break;
                }
                rec.truncate(usize::try_from(got).unwrap_or(0));
                *f.held.borrow_mut() = rec;
            }
            if !self.consume(f)? {
                return Ok(self.count_or(Errno::EINVAL.negated()));
            }
            if self.pos > 0 {
                return Ok(self.count_or(0));
            }
        }
        for (name, ino, kind) in added.iter().skip(usize::try_from(f.extra.get()).unwrap_or(usize::MAX)) {
            if f.skip.get() > 0 {
                f.skip.set(f.skip.get().saturating_sub(1));
            } else if self.emit(f, (*ino, *kind, name)) {
                f.entries.set(f.entries.get().saturating_add(1));
            } else {
                return Ok(self.count_or(Errno::EINVAL.negated()));
            }
            f.extra.set(f.extra.get().saturating_add(1));
        }
        Ok(self.count_or(0))
    }

    // A short guest buffer leaves the remaining host records for the next call.
    fn consume(&mut self, f: &File) -> Result<bool, &'static str> {
        let mut held = f.held.borrow_mut();
        let mut i = 0usize;
        while let Some(rest) = held.get(i..).filter(|r| !r.is_empty()) {
            let (ino, kind, name) = host_dirent(rest)?;
            if f.skip.get() > 0 {
                f.skip.set(f.skip.get().saturating_sub(1));
            } else if self.emit(f, (ino, kind, name)) {
                f.entries.set(f.entries.get().saturating_add(1));
            } else {
                break;
            }
            i = i.saturating_add(11).saturating_add(name.len());
        }
        held.drain(..i);
        Ok(held.is_empty())
    }
}
impl Proc {
    pub(super) fn move_cursor(&mut self, fd: u64, offset: i64, whence: u64) -> Answer {
        let f = self.data_file(fd).ok_or(Errno::EBADF)?;
        if whence > 4 {
            return Err(Errno::EINVAL.into()); // beyond SEEK_MAX of the kernel
        }
        if f.chr && f.rdev == RDEV_NULL {
            return Ok(0);
        }
        Self::check_arg("lseek", "whence", whence)?;
        // An eventfd has no position and says 0, as a file that cannot seek does when it is not a stream; an epoll descriptor refuses.
        match &f.special {
            Some(Special::Event(_)) => return Ok(0),
            Some(Special::Epoll(_)) => return Err(Errno::ESPIPE.into()),
            Some(other) => {
                if let Some(kind) = other.kind() {
                    return kind.seek(self, &f, offset, whence);
                }
            }
            None => {}
        }
        if f.pipe.is_some() {
            return Err(Errno::ESPIPE.into());
        }
        let hfd = f.handle();
        if hfd < 0 {
            return Err(Halt::from_error(i64::from(hfd)));
        }
        if whence > 2 {
            return self.seek_hole_data(&f, hfd, (offset, whence));
        }
        if f.dir {
            return self.seek_dir(&f, hfd, (offset, whence));
        }
        let r = self.h.seek(hfd, offset, int(whence));
        f.seek_done(r);
        signed_answer(r)
    }

    // Directory positions track the next entry, including after a rewind.
    fn seek_dir(&mut self, f: &File, hfd: i32, (offset, whence): (i64, u64)) -> Answer {
        let target = match whence {
            0 => Some(offset),
            1 => i64::try_from(f.cookie.get()).ok().and_then(|at| at.checked_add(offset)),
            _ => None,
        };
        let Some(k) = target.filter(|&k| k >= 0) else { return Err(Errno::EINVAL.into()) };
        let r = self.h.seek(hfd, 0, ARMU_HOST_SEEK_SET);
        if r < 0 {
            return Err(Halt::from_error(r));
        }
        f.seek_done(0);
        let past = k.cast_unsigned().saturating_sub(2);
        f.dots.set(uint(k.min(2).cast_unsigned()));
        f.cookie.set(k.cast_unsigned());
        f.entries.set(past);
        f.skip.set(past);
        f.extra.set(0);
        Ok(k.cast_unsigned())
    }

    // Treat the whole file as data followed by a hole at EOF.
    fn seek_hole_data(&mut self, f: &File, hfd: i32, (offset, whence): (i64, u64)) -> Answer {
        if f.dir {
            return Err(Errno::EINVAL.into());
        }
        let mut s = ArmuHostStat::default();
        let r = self.h.fstat(hfd, &mut s);
        if r < 0 {
            return Err(Halt::from_error(i64::from(r)));
        }
        if s.mode & 0o170000 != 0o100000 {
            return Err(self.limit_halt("lseek", "SEEK_DATA or SEEK_HOLE of a file that is not a regular file", ""));
        }
        let size = i64::try_from(s.size).unwrap_or(i64::MAX);
        if offset < 0 || offset >= size {
            return Err(Errno::ENXIO.into());
        }
        let r = self.h.seek(hfd, if whence == 3 { offset } else { size }, ARMU_HOST_SEEK_SET);
        f.seek_done(r);
        signed_answer(r)
    }
}
// The first record returned by armu_host.readdir.
pub(crate) fn host_dirent(bytes: &[u8]) -> Result<(u64, u8, &[u8]), &'static str> {
    const BAD: &str = "getdents64: the host returned a bad directory record";
    let Some((ino, [lo, hi, kind, rest @ ..])) = bytes.split_first_chunk::<8>() else { return Err(BAD) };
    let len = usize::from(u16::from_le_bytes([*lo, *hi]));
    let name = rest.get(..len).filter(|n| n.len() <= 255).ok_or(BAD)?;
    Ok((u64::from_le_bytes(*ino), *kind, name))
}

// One record of getdents64 at out[*pos..]: linux_dirent64 (d_ino (8), d_off (8), d_reclen (2), d_type (1), d_name with its NUL, padded to a multiple
// of 8), or with old linux_dirent (d_ino (4), d_off (4), d_reclen (2), d_name with its NUL, and d_type in the last byte, padded to a multiple of 4).
// False when it does not fit.
#[expect(clippy::too_many_arguments, clippy::fn_params_excessive_bools, reason = "adapter for procfs directory records")]
pub(crate) fn record(f: &File, out: &mut [u8], pos: &mut usize, old: bool, ino: u64, kind: u8, name: &[u8]) -> bool {
    let reclen = if old { name.len().saturating_add(15) & !3 } else { name.len().saturating_add(27) & !7 };
    let Ok(record_size) = u16::try_from(reclen) else { return false };
    let Some(rec) = pos.checked_add(reclen).and_then(|e| out.get_mut(*pos..e)) else { return false };
    let cookie = f.cookie.get().wrapping_add(1);
    f.cookie.set(cookie);
    rec.fill(0);
    let mut put = |at: usize, d: &[u8]| {
        if let Some(x) = rec.get_mut(at..at.saturating_add(d.len())) {
            x.copy_from_slice(d);
        }
    };
    if old {
        put(0, &uint(ino).to_le_bytes());
        put(4, &uint(cookie).to_le_bytes());
        put(8, &record_size.to_le_bytes());
        put(10, name);
        put(reclen.saturating_sub(1), &[kind]);
    } else {
        put(0, &ino.to_le_bytes());
        put(8, &cookie.to_le_bytes());
        put(16, &record_size.to_le_bytes());
        put(18, &[kind]);
        put(19, name);
    }
    *pos = pos.saturating_add(reclen);
    true
}
