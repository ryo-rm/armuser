use crate::args::{int, uint, Args};
use crate::errno::Errno;
use crate::flags::flags;
use crate::io::{Buffer, Fd, Mode};
use crate::open::OpenFlags;

pub struct PidOpen {
    pub pid: i64,
    pub flags: u32,
}

impl PidOpen {
    pub fn parse([pid, flags, ..]: Args) -> Result<Self, Errno> {
        let pid = i64::from(int(pid));
        let flags = uint(flags);
        if pid <= 0 || flags & !OpenFlags::NONBLOCK.bits() != 0 {
            return Err(Errno::EINVAL);
        }
        Ok(Self { pid, flags })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Thread,
    Process,
}

pub struct PidSignal {
    pub fd: i32,
    pub signal: Result<(u64, Scope), Errno>,
    pub info: u64,
}

impl PidSignal {
    pub fn parse([fd, sig, info, flags, ..]: Args) -> Result<Self, Errno> {
        // Conflicting or unknown scopes precede the pidfd check. The unsupported process group follows it.
        let scope = match uint(flags) {
            0 | 2 => Ok(Scope::Process),
            1 => Ok(Scope::Thread),
            4 => Err(Errno::EINVAL),
            _ => return Err(Errno::EINVAL),
        };
        let sig = u64::from(uint(sig));
        let signal = scope.and_then(|s| (sig <= 64).then_some((sig, s)).ok_or(Errno::EINVAL));
        Ok(Self { fd: int(fd), signal, info })
    }
}

pub struct PidGet {
    pub fd: i32,
    pub target: i32,
}

impl PidGet {
    pub fn parse([fd, target, flags, ..]: Args) -> Result<Self, Errno> {
        if uint(flags) != 0 {
            return Err(Errno::EINVAL);
        }
        Ok(Self { fd: int(fd), target: int(target) })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lock {
    Shared,
    Exclusive,
    Unlock,
}

pub struct Flock {
    pub fd: Fd,
    pub op: Lock,
    pub mode: Mode,
}

impl Flock {
    pub fn parse([fd, op, ..]: Args) -> Result<Option<Self>, Errno> {
        let op = uint(op);
        // LOCK_MAND succeeds even with an invalid descriptor or command.
        if op & 32 != 0 {
            return Ok(None);
        }
        let mode = if op & 4 == 0 { Mode::Blocking } else { Mode::Nonblocking };
        let op = match op & !4 {
            1 => Lock::Shared,
            2 => Lock::Exclusive,
            8 => Lock::Unlock,
            _ => return Err(Errno::EINVAL),
        };
        Ok(Some(Self { fd: Fd::parse(fd)?, op, mode }))
    }
}

flags! { Seals: u32 {
    SEAL = 1, SHRINK = 2, GROW = 4, WRITE = 8, FUTURE_WRITE = 16, EXEC = 32,
} }

impl Seals {
    pub const AGAINST_WRITING: u32 = Self::WRITE.0 | Self::FUTURE_WRITE.0;
    pub fn adding(arg: u64) -> Result<Self, Errno> {
        Self::parse(u64::from(uint(arg))).ok_or(Errno::EINVAL)
    }

    pub fn for_mode(self, mode: u32) -> Self {
        if self.contains(Self::EXEC) && mode & 0o111 != 0 {
            self.union(Self::SHRINK).union(Self::GROW).union(Self::WRITE).union(Self::FUTURE_WRITE)
        } else {
            self
        }
    }
}

pub struct Create {
    pub name: u64,
    pub cloexec: bool,
    pub huge: bool,
    pub mode: u32,
    pub seals: u32,
}

impl Create {
    pub fn parse([name, flags, ..]: Args) -> Result<Self, Errno> {
        const CLOEXEC: u32 = 1;
        const ALLOW_SEALING: u32 = 2;
        const HUGETLB: u32 = 4;
        const NOEXEC_SEAL: u32 = 8;
        const EXEC: u32 = 16;
        let flags = uint(flags);
        let huge = flags & HUGETLB != 0;
        let known = CLOEXEC | ALLOW_SEALING | HUGETLB | NOEXEC_SEAL | EXEC | if huge { 0x3f << 26 } else { 0 };
        let noexec = flags & NOEXEC_SEAL != 0;
        if flags & !known != 0 || noexec && flags & EXEC != 0 {
            return Err(Errno::EINVAL);
        }
        let seals = if noexec {
            Seals::EXEC.bits()
        } else if flags & ALLOW_SEALING != 0 {
            0
        } else {
            Seals::SEAL.bits()
        };
        Ok(Self { name, cloexec: flags & CLOEXEC != 0, huge, mode: if noexec { 0o666 } else { 0o777 }, seals })
    }
}

#[derive(Clone, Copy)]
pub struct Transfer {
    pub buf: Buffer,
    pub pos: i64,
}

impl Transfer {
    pub fn start(self) -> Result<u64, Errno> {
        self.pos.checked_add_unsigned(self.buf.len).ok_or(Errno::EINVAL)?;
        Ok(self.pos.cast_unsigned())
    }
}

pub fn seek(current: i64, size: u64, offset: i64, whence: u64) -> Option<Result<i64, Errno>> {
    let base = match whence {
        0 => 0,
        1 => current,
        2 => size.cast_signed(),
        _ => return None,
    };
    Some(base.checked_add(offset).filter(|&v| v >= 0).ok_or(Errno::EINVAL))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scope_and_signal_errors_are_separate() {
        assert!(matches!(PidSignal::parse([0, 65, 0, 3, 0, 0]), Err(Errno::EINVAL)));
        for (sig, scope) in [(65, 0), (1, 4), (u64::MAX, 2)] {
            assert_eq!(PidSignal::parse([0, sig, 0, scope, 0, 0]).unwrap().signal, Err(Errno::EINVAL));
        }
        let high = 1 << 32;
        let q = PidSignal::parse([high | 9, high | 64, high, high | 1, 0, 0]).unwrap();
        assert_eq!((q.fd, q.signal, q.info), (9, Ok((64, Scope::Thread)), high));
    }

    #[test]
    fn execution_seal_implies_write_seals_only_on_executable_files() {
        assert_eq!(Seals::EXEC.for_mode(0o777).bits(), 62);
        assert_eq!(Seals::EXEC.for_mode(0o666), Seals::EXEC);
        assert_eq!(Seals::adding(64), Err(Errno::EINVAL));
        assert_eq!(Seals::adding(1 << 32).unwrap().bits(), 0);
    }

    #[test]
    fn creation_flags_and_huge_page_sizes() {
        assert!(Create::parse([0, 1 << 26, 0, 0, 0, 0]).is_err());
        assert!(Create::parse([0, (1 << 26) | 4, 0, 0, 0, 0]).unwrap().huge);
        assert!(Create::parse([0, 24, 0, 0, 0, 0]).is_err());
        let q = Create::parse([0, 10, 0, 0, 0, 0]).unwrap();
        assert_eq!((q.mode, q.seals), (0o666, Seals::EXEC.bits()));
    }

    #[test]
    fn a_transfer_must_end_at_a_signed_offset() {
        let q = Transfer { buf: Buffer { addr: 0, len: 1 }, pos: i64::MAX };
        assert_eq!(q.start(), Err(Errno::EINVAL));
        assert_eq!(seek(1, 0, i64::MAX, 1), Some(Err(Errno::EINVAL)));
        assert_eq!(seek(0, 10, -2, 2), Some(Ok(8)));
    }
}
