use crate::addr::{PageAddr, PageRange, PAGE};
use crate::args::{int, Args};
use crate::errno::Errno;

const MLOCK_ONFAULT: i32 = 1;
const MCL_CURRENT: i32 = 1;
const MCL_FUTURE: i32 = 2;
const MCL_ONFAULT: i32 = 4;
const MS_ASYNC: i32 = 1;
const MS_INVALIDATE: i32 = 2;
const MS_SYNC: i32 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    Lock,
    Lock2,
    Unlock,
}

/// Lock limits precede the range end check. Rounding the byte count wraps in the recorded ABI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lock {
    start: PageAddr,
    pub bytes: u64,
}

impl Lock {
    pub fn parse([addr, len, flags, ..]: Args, op: Operation) -> Result<Option<Self>, Errno> {
        if op == Operation::Lock2 && int(flags) & !MLOCK_ONFAULT != 0 {
            return Err(Errno::EINVAL);
        }
        let start = PageAddr::new(addr & !(PAGE - 1)).ok_or(Errno::EINVAL)?;
        let bytes = len.wrapping_add(addr & (PAGE - 1)).wrapping_add(PAGE - 1) & !(PAGE - 1);
        Ok((bytes != 0).then_some(Self { start, bytes }))
    }

    pub fn range(&self) -> Result<PageRange, Errno> {
        PageRange::of_bytes(self.start, self.bytes).map_err(|_| Errno::EINVAL)
    }
}

pub fn lock_all(flags: u64) -> Result<(), Errno> {
    let flags = int(flags);
    if flags & !(MCL_CURRENT | MCL_FUTURE | MCL_ONFAULT) != 0 || flags & (MCL_CURRENT | MCL_FUTURE) == 0 {
        return Err(Errno::EINVAL);
    }
    Ok(())
}

pub fn sync_range([addr, len, flags, ..]: Args) -> Result<Option<PageRange>, Errno> {
    let flags = int(flags);
    if flags & !(MS_ASYNC | MS_INVALIDATE | MS_SYNC) != 0 || flags & MS_ASYNC != 0 && flags & MS_SYNC != 0 {
        return Err(Errno::EINVAL);
    }
    let lo = PageAddr::new(addr).ok_or(Errno::EINVAL)?;
    let bytes = len.wrapping_add(PAGE - 1) & !(PAGE - 1);
    if bytes == 0 {
        return Ok(None);
    }
    PageRange::of_bytes(lo, bytes).map(Some).map_err(|_| Errno::ENOMEM)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapping_lengths_and_int_flags() {
        let args = [0, u64::MAX, 1 << 32, 0, 0, 0];
        assert_eq!(Lock::parse(args, Operation::Lock2), Ok(None));
        assert_eq!(sync_range(args), Ok(None));
        assert_eq!(sync_range([0, 0, 5, 0, 0, 0]), Err(Errno::EINVAL));
        assert_eq!(lock_all(4), Err(Errno::EINVAL));
        assert_eq!(lock_all((1 << 32) | 5), Ok(()));
    }

    #[test]
    fn end_overflow_depends_on_operation() {
        let args = [!(PAGE - 1), PAGE, 0, 0, 0, 0];
        let lock = Lock::parse(args, Operation::Lock).unwrap().unwrap();
        assert_eq!(lock.range(), Err(Errno::EINVAL));
        assert_eq!(sync_range(args), Err(Errno::ENOMEM));
    }
}
