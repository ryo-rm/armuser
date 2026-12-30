#![forbid(unsafe_code)]

use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::byte_count;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct GuestAddr(u64);

/// A host buffer length that also fits in a guest byte count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Length(usize);

/// A byte range with a representable last offset from its region base. An empty range may start anywhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ByteRange {
    start: GuestAddr,
    size: Length,
}

impl GuestAddr {
    pub(crate) const fn new(addr: u64) -> Self {
        Self(addr)
    }
    pub(crate) const fn get(self) -> u64 {
        self.0
    }
    pub(crate) fn advance(self, bytes: u64) -> Result<Self, Errno> {
        self.0.checked_add(bytes).map(Self).ok_or(Errno::EFAULT)
    }
    pub(crate) fn range(self, len: u64) -> Result<ByteRange, Errno> {
        self.bytes(usize::try_from(len).map_err(|_| Errno::EFAULT)?)
    }
    pub(crate) fn bytes(self, len: usize) -> Result<ByteRange, Errno> {
        self.advance(byte_count(len).saturating_sub(1))?;
        Ok(ByteRange { start: self, size: Length(len) })
    }
}

impl ByteRange {
    // A bare region can extend beyond the address space. Its offsets, not guest pointers,
    // identify the trailing bytes of a single transfer.
    pub(super) fn relative(start: GuestAddr, base: u64, n: u64) -> Result<Self, Errno> {
        let offset = start.get().checked_sub(base).ok_or(Errno::EFAULT)?;
        offset.checked_add(n).ok_or(Errno::EFAULT)?;
        Ok(Self { start, size: Length(usize::try_from(n).map_err(|_| Errno::EFAULT)?) })
    }

    pub(crate) fn start(self) -> GuestAddr {
        self.start
    }
    pub(crate) fn size(self) -> usize {
        self.size.0
    }
    pub(crate) fn parts(self) -> (u64, u64) {
        (self.start.get(), self.len())
    }

    pub(crate) fn len(self) -> u64 {
        byte_count(self.size.0)
    }
}

// Any offset in one page fits in a host index.
pub(super) fn within_page(addr: u64) -> usize {
    usize::try_from(addr % super::PAGE).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn last_byte_must_fit() {
        let last = GuestAddr::new(u64::MAX);
        assert_eq!(last.bytes(0).unwrap().len(), 0);
        assert_eq!(last.bytes(1).unwrap().len(), 1);
        assert_eq!(last.bytes(2), Err(Errno::EFAULT));
        assert_eq!(GuestAddr::new(2).advance(u64::MAX), Err(Errno::EFAULT));
    }
}
