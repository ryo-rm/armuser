use crate::args::{int, uint, Args};
use crate::errno::Errno;
use crate::io::{Fd, Mode};
use crate::open::OpenFlags;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    Extend,
    KeepSize,
    Punch,
    Unsupported,
}

pub struct Allocation {
    pub start: i64,
    pub end: Result<i64, Errno>,
    pub action: Action,
}

pub struct Fallocate {
    pub fd: Fd,
    pub range: Result<Allocation, Errno>,
}

impl Fallocate {
    // A bad descriptor precedes an invalid mode. Access and file type precede an overflowing end.
    pub fn parse([fd, mode, offset, len, ..]: Args) -> Result<Self, Errno> {
        Ok(Self { fd: Fd::parse(fd)?, range: Allocation::parse(uint(mode), offset.cast_signed(), len.cast_signed()) })
    }
}

impl Allocation {
    fn parse(mode: u32, start: i64, len: i64) -> Result<Self, Errno> {
        if start < 0 || len <= 0 {
            return Err(Errno::EINVAL);
        }
        let action = match mode {
            0 => Action::Extend,
            1 => Action::KeepSize,
            3 => Action::Punch,
            // PUNCH_HOLE requires KEEP_SIZE and excludes ZERO_RANGE.
            bits if bits & !(1 | 2 | 8 | 16 | 32 | 64) != 0 || bits & 2 != 0 && (bits & 1 == 0 || bits & 16 != 0) => return Err(Errno::EOPNOTSUPP),
            _ => Action::Unsupported,
        };
        Ok(Self { start, end: start.checked_add(len).ok_or(Errno::EFBIG), action })
    }
}

pub struct SyncRange {
    pub fd: Fd,
    pub range: Result<(), Errno>,
}

impl SyncRange {
    pub fn parse([fd, offset, len, flags, ..]: Args) -> Result<Self, Errno> {
        let (offset, len) = (offset.cast_signed(), len.cast_signed());
        let valid = uint(flags) & !7 == 0 && offset >= 0 && len >= 0 && offset.checked_add(len).is_some();
        Ok(Self { fd: Fd::parse(fd)?, range: valid.then_some(()).ok_or(Errno::EINVAL) })
    }
}

pub struct OpenAt2 {
    dir: u64,
    path: u64,
    pub addr: u64,
    pub size: u64,
}

impl OpenAt2 {
    pub const SIZE: u64 = 24;

    pub fn parse([dir, path, addr, size, ..]: Args) -> Result<Self, Errno> {
        if size < Self::SIZE {
            return Err(Errno::EINVAL);
        }
        if size > crate::addr::PAGE {
            return Err(Errno::E2BIG);
        }
        Ok(Self { dir, path, addr, size })
    }

    pub fn open(self, bytes: [u8; 24]) -> Result<Args, Errno> {
        let (flags, rest) = bytes.split_first_chunk::<8>().ok_or(Errno::EFAULT)?;
        let (mode, rest) = rest.split_first_chunk::<8>().ok_or(Errno::EFAULT)?;
        let resolve = u64::from_le_bytes(rest.try_into().map_err(|_| Errno::EFAULT)?);
        let mode = u64::from_le_bytes(*mode);
        let flags = u64::from_le_bytes(*flags);
        // openat2 accepts the access mode and bits 6 through 22. openat ignores unknown bits.
        if flags & !0x7f_ffc3 != 0 || mode & !0o7777 != 0 || resolve & !0x3f != 0 {
            return Err(Errno::EINVAL);
        }
        let tmp = u64::from(OpenFlags::TMPFILE.union(OpenFlags::DIRECTORY).bits());
        if mode != 0 && flags & u64::from(OpenFlags::CREAT.bits()) == 0 && flags & tmp != tmp {
            return Err(Errno::EINVAL);
        }
        let path = OpenFlags::PATH.union(OpenFlags::DIRECTORY).union(OpenFlags::NOFOLLOW).union(OpenFlags::CLOEXEC);
        if flags & u64::from(OpenFlags::PATH.bits()) != 0 && flags & !u64::from(path.bits()) != 0 {
            return Err(Errno::EINVAL);
        }
        if resolve != 0 {
            return Err(Errno::ENOSYS);
        }
        Ok([self.dir, self.path, flags, mode, 0, 0])
    }
}

#[derive(PartialEq, Eq)]
pub enum NodeKind {
    Regular,
    Special,
}

pub struct MakeNode {
    pub dir: i64,
    pub path: u64,
    pub mode: u32,
    pub kind: NodeKind,
}

impl MakeNode {
    pub fn parse([dir, path, mode, ..]: Args) -> Result<Self, Errno> {
        let mode = uint(mode);
        let kind = match mode & 0o170000 {
            0o100000 | 0 => NodeKind::Regular,
            0o040000 => return Err(Errno::EPERM),
            0o020000 | 0o060000 | 0o010000 | 0o140000 => NodeKind::Special,
            _ => return Err(Errno::EINVAL),
        };
        Ok(Self { dir: i64::from(int(dir)), path, mode: mode & 0o7777, kind })
    }
}

fn mode(flags: u64) -> Result<Mode, Errno> {
    let flags = uint(flags);
    if flags & !15 != 0 {
        return Err(Errno::EINVAL);
    }
    Ok(if flags & 2 == 0 { Mode::Blocking } else { Mode::Nonblocking })
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Move {
    Splice,
    Tee,
}

pub struct Splice {
    pub input: Fd,
    pub from: u64,
    pub output: Fd,
    pub to: u64,
    pub len: u64,
    pub mode: Mode,
    pub op: Move,
}

impl Splice {
    pub fn parse(args: Args, op: Move) -> Result<Option<Self>, Errno> {
        let (input, from, output, to, len, flags) = match op {
            Move::Splice => {
                let [i, from, o, to, len, flags] = args;
                (i, from, o, to, len, flags)
            }
            Move::Tee => {
                let [i, o, len, flags, ..] = args;
                (i, 0, o, 0, len, flags)
            }
        };
        let mode = mode(flags)?;
        if len == 0 {
            return Ok(None);
        }
        Ok(Some(Self { input: Fd::parse(input)?, from, output: Fd::parse(output)?, to, len, mode, op }))
    }
}

pub struct VmSplice {
    pub fd: Fd,
    pub iov: u64,
    pub count: Result<u64, Errno>,
    pub mode: Mode,
}

impl VmSplice {
    pub fn parse([fd, iov, count, flags, ..]: Args) -> Result<Self, Errno> {
        let mode = mode(flags)?;
        let count = u64::from(uint(count));
        Ok(Self { fd: Fd::parse(fd)?, iov, count: (count <= 1024).then_some(count).ok_or(Errno::EINVAL), mode })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_empty_move_checks_only_flags() {
        let bad = u64::MAX;
        assert!(matches!(Splice::parse([bad, 1, bad, 1, 0, 0], Move::Splice), Ok(None)));
        assert!(matches!(Splice::parse([bad, bad, 0, 16, 0, 0], Move::Tee), Err(Errno::EINVAL)));
        assert!(matches!(Splice::parse([bad, bad, 1, 0, 0, 0], Move::Tee), Err(Errno::EBADF)));
    }

    #[test]
    fn sync_defers_range_errors_until_descriptor_lookup() {
        assert!(matches!(SyncRange::parse([u64::MAX, 0, u64::MAX, 0, 0, 0]), Err(Errno::EBADF)));
        assert_eq!(SyncRange::parse([0, 0, 0, 8, 0, 0]).unwrap().range, Err(Errno::EINVAL));
        assert_eq!(SyncRange::parse([0, 1, u64::MAX, 1 << 32, 0, 0]).unwrap().range, Err(Errno::EINVAL));
    }

    #[test]
    fn fallocate_distinguishes_invalid_and_unsupported_modes() {
        for mode in [2, 4, 19, 128] {
            assert!(matches!(Allocation::parse(mode, 0, 1), Err(Errno::EOPNOTSUPP)));
        }
        assert_eq!(Allocation::parse(16, 0, 1).unwrap().action, Action::Unsupported);
        assert_eq!(Allocation::parse(3, i64::MAX, 1).unwrap().end, Err(Errno::EFBIG));
    }

    #[test]
    fn open_how_requires_known_bits_and_a_creation_mode() {
        let parse = |flags: u64, mode: u64, resolve: u64| {
            let q = OpenAt2::parse([0, 0, 0, 24, 0, 0]).unwrap();
            let mut bytes = [0; 24];
            bytes[..8].copy_from_slice(&flags.to_le_bytes());
            bytes[8..16].copy_from_slice(&mode.to_le_bytes());
            bytes[16..].copy_from_slice(&resolve.to_le_bytes());
            q.open(bytes)
        };
        assert_eq!(parse(4, 0, 1), Err(Errno::EINVAL));
        assert_eq!(parse(0, 1, 0), Err(Errno::EINVAL));
        assert_eq!(parse(0, 0, 1), Err(Errno::ENOSYS));
        assert!(parse(0o100, 0o644, 0).is_ok());
    }
}
