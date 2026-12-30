use crate::args::{int, uint};
use crate::errno::Errno;
use crate::flags::flags;

flags! { OpenFlags: u32 {
    WRONLY = 1, RDWR = 2, CREAT = 0o100, EXCL = 0o200, NOCTTY = 0o400, TRUNC = 0o1000, APPEND = 0o2000,
    NONBLOCK = 0o4000, DSYNC = 0o10000, DIRECTORY = 0o40000, NOFOLLOW = 0o100000,
    DIRECT = 0o200000, LARGEFILE = 0o400000, NOATIME = 0o1000000, CLOEXEC = 0o2000000,
    SYNC = 0o4000000, PATH = 0o10000000, TMPFILE = 0o20000000,
} }

impl OpenFlags {
    #[inline]
    pub fn writes(self) -> bool {
        self.contains(Self::WRONLY) || self.contains(Self::RDWR)
    }

    #[inline]
    pub fn exclusive(self) -> bool {
        self.contains(Self::CREAT.union(Self::EXCL))
    }

    #[inline]
    pub fn follows(self) -> bool {
        !self.contains(Self::NOFOLLOW) && !self.exclusive()
    }

    #[inline]
    pub fn status(self) -> u32 {
        if self.contains(Self::PATH) {
            return self.bits() & Self::PATH.union(Self::DIRECTORY).union(Self::NOFOLLOW).bits();
        }
        let kept = Self::WRONLY
            .union(Self::RDWR)
            .union(Self::DIRECT)
            .union(Self::APPEND)
            .union(Self::NONBLOCK)
            .union(Self::DSYNC)
            .union(Self::SYNC)
            .union(Self::LARGEFILE);
        self.bits() & kept.bits()
    }
}

pub struct Open {
    pub dirfd: i64,
    pub path: u64,
    pub flags: OpenFlags,
    pub mode: u32,
}

impl Open {
    #[inline]
    pub fn parse(dirfd: u64, path: u64, flags: u64, mode: u64) -> Result<Self, Errno> {
        use OpenFlags as F;
        let mut flags = F::from_bits_truncate(uint(flags));
        // O_PATH discards even the access mode before the kernel checks it.
        if flags.contains(F::PATH) {
            let kept = F::PATH.union(F::DIRECTORY).union(F::NOFOLLOW).union(F::CLOEXEC);
            flags = F(flags.bits() & kept.bits());
        }
        if flags.contains(F::CREAT.union(F::DIRECTORY)) {
            return Err(Errno::EINVAL);
        }
        if flags.contains(F::TMPFILE) {
            let err = if flags.contains(F::DIRECTORY) && flags.writes() { Errno::EOPNOTSUPP } else { Errno::EINVAL };
            return Err(err);
        }
        let dirfd = i64::from(int(dirfd));
        Ok(Self { dirfd, path, flags, mode: uint(mode) & 0o7777 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_ignores_invalid_access_and_creation() {
        let flags = OpenFlags::PATH.union(OpenFlags::CREAT).bits() | 3;
        let request = Open::parse(0, 0, u64::from(flags), 0).unwrap();
        assert_eq!(request.flags, OpenFlags::PATH);
    }

    #[test]
    fn noctty_reaches_the_open_but_is_not_a_status_flag() {
        let request = Open::parse(0, 0, 0o402, 0).unwrap();
        assert!(request.flags.contains(OpenFlags::NOCTTY));
        assert_eq!(request.flags.status(), OpenFlags::RDWR.bits());
    }

    #[test]
    fn high_words_do_not_change_flags_or_mode() {
        let request = Open::parse(0, 0, (1 << 45) | 2, (1 << 37) | 0o600).unwrap();
        assert_eq!(request.flags, OpenFlags::RDWR);
        assert_eq!(request.mode, 0o600);
    }
}
