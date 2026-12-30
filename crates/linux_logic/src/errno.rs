use core::num::NonZeroI32;

/// Private retry result for a host fetch.
pub const AGAIN: i32 = -512;

/// A Linux error number in 1..=4095, excluding the private retry code.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(transparent)]
pub struct Errno(NonZeroI32);

impl Errno {
    pub const EPERM: Self = Self(NonZeroI32::new(1).unwrap());
    pub const ENOENT: Self = Self(NonZeroI32::new(2).unwrap());
    pub const ESRCH: Self = Self(NonZeroI32::new(3).unwrap());
    pub const EINTR: Self = Self(NonZeroI32::new(4).unwrap());
    pub const EIO: Self = Self(NonZeroI32::new(5).unwrap());
    pub const ENXIO: Self = Self(NonZeroI32::new(6).unwrap());
    pub const E2BIG: Self = Self(NonZeroI32::new(7).unwrap());
    pub const ENOEXEC: Self = Self(NonZeroI32::new(8).unwrap());
    pub const EBADF: Self = Self(NonZeroI32::new(9).unwrap());
    pub const ECHILD: Self = Self(NonZeroI32::new(10).unwrap());
    pub const EAGAIN: Self = Self(NonZeroI32::new(11).unwrap());
    pub const ENOMEM: Self = Self(NonZeroI32::new(12).unwrap());
    pub const EACCES: Self = Self(NonZeroI32::new(13).unwrap());
    pub const EFAULT: Self = Self(NonZeroI32::new(14).unwrap());
    pub const EBUSY: Self = Self(NonZeroI32::new(16).unwrap());
    pub const EEXIST: Self = Self(NonZeroI32::new(17).unwrap());
    pub const EXDEV: Self = Self(NonZeroI32::new(18).unwrap());
    pub const ENODEV: Self = Self(NonZeroI32::new(19).unwrap());
    pub const ENOTDIR: Self = Self(NonZeroI32::new(20).unwrap());
    pub const EISDIR: Self = Self(NonZeroI32::new(21).unwrap());
    pub const EINVAL: Self = Self(NonZeroI32::new(22).unwrap());
    pub const ENFILE: Self = Self(NonZeroI32::new(23).unwrap());
    pub const EMFILE: Self = Self(NonZeroI32::new(24).unwrap());
    pub const ENOTTY: Self = Self(NonZeroI32::new(25).unwrap());
    pub const ETXTBSY: Self = Self(NonZeroI32::new(26).unwrap());
    pub const EFBIG: Self = Self(NonZeroI32::new(27).unwrap());
    pub const ENOSPC: Self = Self(NonZeroI32::new(28).unwrap());
    pub const ESPIPE: Self = Self(NonZeroI32::new(29).unwrap());
    pub const EROFS: Self = Self(NonZeroI32::new(30).unwrap());
    pub const EPIPE: Self = Self(NonZeroI32::new(32).unwrap());
    pub const EDOM: Self = Self(NonZeroI32::new(33).unwrap());
    pub const ERANGE: Self = Self(NonZeroI32::new(34).unwrap());
    pub const EDEADLK: Self = Self(NonZeroI32::new(35).unwrap());
    pub const ENAMETOOLONG: Self = Self(NonZeroI32::new(36).unwrap());
    pub const ENOLCK: Self = Self(NonZeroI32::new(37).unwrap());
    pub const ENOSYS: Self = Self(NonZeroI32::new(38).unwrap());
    pub const ENOTEMPTY: Self = Self(NonZeroI32::new(39).unwrap());
    pub const ELOOP: Self = Self(NonZeroI32::new(40).unwrap());
    pub const ENOMSG: Self = Self(NonZeroI32::new(42).unwrap());
    pub const EIDRM: Self = Self(NonZeroI32::new(43).unwrap());
    pub const ENODATA: Self = Self(NonZeroI32::new(61).unwrap());
    pub const EPROTO: Self = Self(NonZeroI32::new(71).unwrap());
    pub const EOVERFLOW: Self = Self(NonZeroI32::new(75).unwrap());
    pub const ENOTSOCK: Self = Self(NonZeroI32::new(88).unwrap());
    pub const EDESTADDRREQ: Self = Self(NonZeroI32::new(89).unwrap());
    pub const EMSGSIZE: Self = Self(NonZeroI32::new(90).unwrap());
    pub const EPROTOTYPE: Self = Self(NonZeroI32::new(91).unwrap());
    pub const ENOPROTOOPT: Self = Self(NonZeroI32::new(92).unwrap());
    pub const EPROTONOSUPPORT: Self = Self(NonZeroI32::new(93).unwrap());
    pub const ESOCKTNOSUPPORT: Self = Self(NonZeroI32::new(94).unwrap());
    pub const EOPNOTSUPP: Self = Self(NonZeroI32::new(95).unwrap());
    pub const EAFNOSUPPORT: Self = Self(NonZeroI32::new(97).unwrap());
    pub const EADDRINUSE: Self = Self(NonZeroI32::new(98).unwrap());
    pub const EADDRNOTAVAIL: Self = Self(NonZeroI32::new(99).unwrap());
    pub const ENETUNREACH: Self = Self(NonZeroI32::new(101).unwrap());
    pub const ECONNABORTED: Self = Self(NonZeroI32::new(103).unwrap());
    pub const ECONNRESET: Self = Self(NonZeroI32::new(104).unwrap());
    pub const ENOBUFS: Self = Self(NonZeroI32::new(105).unwrap());
    pub const EISCONN: Self = Self(NonZeroI32::new(106).unwrap());
    pub const ENOTCONN: Self = Self(NonZeroI32::new(107).unwrap());
    pub const ETOOMANYREFS: Self = Self(NonZeroI32::new(109).unwrap());
    pub const ETIMEDOUT: Self = Self(NonZeroI32::new(110).unwrap());
    pub const ECONNREFUSED: Self = Self(NonZeroI32::new(111).unwrap());
    pub const EALREADY: Self = Self(NonZeroI32::new(114).unwrap());
    pub const EINPROGRESS: Self = Self(NonZeroI32::new(115).unwrap());
    pub const ECANCELED: Self = Self(NonZeroI32::new(125).unwrap());

    #[inline]
    pub const fn get(self) -> i32 {
        self.0.get()
    }

    #[inline]
    pub fn from_negated(raw: i64) -> Option<Self> {
        if !(-4095..0).contains(&raw) || raw == i64::from(AGAIN) {
            return None;
        }
        NonZeroI32::new(i32::try_from(raw).ok()?).map(|code| Self(code.saturating_neg()))
    }

    #[inline]
    pub fn negated(self) -> i64 {
        i64::from(self.get()).wrapping_neg()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fetch_retry_is_not_an_errno() {
        assert_eq!(Errno::from_negated(-512), None);
    }

    #[test]
    fn syscall_error() {
        assert_eq!(Errno::EACCES.negated(), -13);
    }
}

#[cfg(kani)]
#[kani::proof]
fn split_preserves_the_register_and_only_recognizes_linux_errors() {
    let raw: i64 = kani::any();
    match Errno::from_negated(raw) {
        None => assert!(raw >= 0 || raw < -4095 || raw == i64::from(AGAIN)),
        Some(errno) => {
            assert_ne!(raw, i64::from(AGAIN));
            assert!((1..=4095).contains(&errno.get()));
            assert_eq!(errno.negated(), raw);
        }
    }
    kani::cover!(raw == -4095);
    kani::cover!(raw == -4096);
}
