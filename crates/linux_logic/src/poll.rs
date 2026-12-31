use crate::args::{int, Args, CUInt};
use crate::errno::Errno;
use crate::io::{byte_count, Fd};

#[derive(Clone, Copy)]
pub struct Mask {
    pub addr: u64,
    pub size: u64,
}

#[derive(Clone, Copy)]
pub struct Poll {
    pub table: u64,
    count: CUInt,
    pub timeout: u64,
    pub mask: Mask,
}

impl Poll {
    pub fn parse([table, n, timeout, addr, size, _]: Args) -> Self {
        Self { table, count: n.into(), timeout, mask: Mask { addr, size } }
    }

    pub fn bytes(self) -> u64 {
        u64::from(self.count.0).saturating_mul(8)
    }

    // The kernel installs the temporary mask before checking the soft descriptor limit.
    pub fn checked_size(self, limit: usize) -> Result<u64, Errno> {
        if u64::from(self.count.0) > byte_count(limit) {
            return Err(Errno::EINVAL);
        }
        Ok(self.bytes())
    }

    pub fn answer(self, i: u64) -> Result<u64, Errno> {
        i.checked_mul(8).and_then(|n| self.table.checked_add(n)).and_then(|a| a.checked_add(6)).ok_or(Errno::EFAULT)
    }
}

pub struct Interest {
    pub fd: Fd,
    pub events: u16,
}

impl Interest {
    // Negative pollfd entries are skipped, even if all their event bits are set.
    pub fn parse([a, b, c, d, e, f, _, _]: [u8; 8]) -> Option<Self> {
        let fd = Fd::parse(u64::from(u32::from_le_bytes([a, b, c, d]))).ok()?;
        Some(Self { fd, events: u16::from_le_bytes([e, f]) })
    }
}

pub fn milliseconds(raw: u64) -> Option<i64> {
    let ms = int(raw);
    (ms >= 0).then(|| i64::from(ms).saturating_mul(1_000_000))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn table_extent_and_return_fields() {
        let large = Poll::parse([0, u64::MAX, 0, 0, 0, 0]);
        assert_eq!(large.checked_size(1024), Err(Errno::EINVAL));
        let q = Poll::parse([u64::MAX - 6, (1 << 32) | 2, 0, 0, u64::MAX, 0]);
        assert_eq!(q.checked_size(1), Err(Errno::EINVAL));
        assert_eq!(q.checked_size(2), Ok(16));
        assert_eq!(q.answer(0), Ok(u64::MAX));
        assert_eq!(q.answer(1), Err(Errno::EFAULT));
        assert_eq!(q.mask.size, u64::MAX);
        assert!(Interest::parse([255; 8]).is_none());
    }

    #[test]
    fn durations_use_the_signed_low_word() {
        assert_eq!(milliseconds(1 << 32 | 7), Some(7_000_000));
        assert_eq!(milliseconds(0xffff_ffff), None);
    }
}
