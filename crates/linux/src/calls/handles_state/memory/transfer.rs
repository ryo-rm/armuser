use super::{inside, File, MemFd, OpenFlags, Proc, Seals, Transfer, F_SEALS_AGAINST_WRITING};
use crate::syscall::IO_MAX;
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::byte_count;

const PIECE: u64 = 1 << 16;

fn fault(done: u64) -> Result<u64, Errno> {
    if done == 0 {
        Err(Errno::EFAULT)
    } else {
        Ok(done)
    }
}

impl MemFd {
    pub(super) fn advance(f: &File, pos: i64, result: Result<u64, Errno>) -> crate::answer::Answer {
        if let Ok(n) = result {
            if n > 0 {
                f.pos.set(pos.saturating_add_unsigned(n));
            }
        }
        result.map_err(Into::into)
    }

    pub(super) fn read_from(&self, p: &mut Proc, f: &File, q: Transfer) -> Result<u64, Errno> {
        if f.writes() {
            return Err(Errno::EBADF);
        }
        if q.buf.len == 0 {
            return Ok(0);
        }
        let pos = q.start()?;
        let object = &self.data.object;
        if pos >= object.size() {
            return Ok(0);
        }
        let n = p.mem.reach_to_write(q.buf.addr, q.buf.len.min(IO_MAX).min(object.size().abs_diff(pos)));
        if n == 0 {
            return Err(Errno::EFAULT);
        }
        let mut done = 0u64;
        let mut piece = vec![0u8; usize::try_from(n.min(PIECE)).map_err(|_| Errno::EFAULT)?];
        while done < n {
            let take = usize::try_from(n.abs_diff(done).min(PIECE)).map_err(|_| Errno::EFAULT)?;
            let Some(buf) = piece.get_mut(..take) else { break };
            object.copy_out(pos.saturating_add(done), buf);
            if q.buf.addr.checked_add(done).and_then(|addr| p.put(addr, buf)).is_none() {
                return fault(done);
            }
            done = done.saturating_add(byte_count(take));
        }
        Ok(done)
    }

    // O_APPEND applies to pwrite64 too.
    pub(super) fn write_at(&self, f: &File, pos: i64) -> i64 {
        if f.status.get() & OpenFlags::APPEND.bits() != 0 {
            i64::try_from(self.size()).unwrap_or(i64::MAX)
        } else {
            pos
        }
    }

    pub(super) fn write_to(&self, p: &mut Proc, f: &File, q: Transfer) -> Result<u64, Errno> {
        if f.status.get() & 3 == 0 {
            return Err(Errno::EBADF);
        }
        if q.buf.len == 0 {
            return Ok(0);
        }
        let pos = q.start()?;
        let seals = self.data.object.seals.get();
        if seals & F_SEALS_AGAINST_WRITING != 0 {
            return Err(Errno::EPERM);
        }
        let mut n = q.buf.len.min(IO_MAX);
        if seals & Seals::GROW.bits() != 0 {
            n = inside(self.size(), pos, n);
            if n == 0 {
                return Err(Errno::EPERM);
            }
        }
        let n = p.mem.reach(q.buf.addr, n);
        if n == 0 {
            return Err(Errno::EFAULT);
        }
        self.copy_from_guest(p, q, n)
    }

    fn copy_from_guest(&self, p: &mut Proc, q: Transfer, n: u64) -> Result<u64, Errno> {
        let object = &self.data.object;
        let size = object.size();
        let pos = q.pos.cast_unsigned();
        let mut done = 0u64;
        while done < n {
            let take = n.abs_diff(done).min(PIECE);
            let Some(bytes) = q.buf.addr.checked_add(done).and_then(|at| p.mem.read_vec(at, take)) else {
                if done == 0 {
                    return Err(Errno::EFAULT);
                }
                break;
            };
            let wrote = byte_count(object.copy_in(pos.saturating_add(done), &bytes));
            done = done.saturating_add(wrote);
            if wrote > 0 {
                object.extend_to(pos.saturating_add(done));
            }
            if wrote < take {
                if done == 0 {
                    return Err(Errno::ENOSPC);
                }
                break;
            }
        }
        p.uncover(object, size);
        self.changed(p);
        Ok(done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::{ArmuHost, HostState, Shared};
    use crate::{GUEST_LO, PAGE};
    use armuser_linux_logic::io::Buffer;

    extern "C" fn clock(_: *mut core::ffi::c_void, _: i32) -> i64 {
        42
    }

    #[test]
    fn a_fault_after_one_piece_exposes_the_new_pages_and_updates_mtime() {
        let host = Shared::new(HostState { table: ArmuHost { clock: Some(clock), ..Default::default() }, ..Default::default() });
        let mut p = Proc::bare(host.host(), 16 << 20, 0, 0, 32).unwrap();
        assert!(p.mem.take(GUEST_LO, PIECE));
        let fd = p.test_call(279, [GUEST_LO, 0, 0, 0, 0, 0]).cast_unsigned();
        let file = p.file(fd).unwrap().clone();
        let mem = file.memfd().unwrap();
        let at = 1 << 36;
        assert_eq!(p.test_call(222, [at, PIECE, 1, 0x12, fd, 0]), at.cast_signed());
        assert_eq!(p.mem.read_u8(at), None);
        p.put(GUEST_LO, b"x").unwrap();
        // The second piece is unavailable when copied, after the initial range check.
        let buf = Buffer { addr: GUEST_LO, len: PIECE + PAGE };
        assert_eq!(mem.copy_from_guest(&mut p, Transfer { buf, pos: 0 }, buf.len), Ok(PIECE));
        assert_eq!(mem.size(), PIECE);
        assert_eq!(p.mem.read_u8(at), Some(b'x'));
        assert_eq!(mem.data.mtime.get(), 42);
    }
}
