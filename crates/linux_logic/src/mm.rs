pub mod lock;
pub mod map;
pub mod ranges;
pub mod remap;
pub mod shared;
pub mod vm;

use crate::addr::{NoRange, PageAddr, PageRange};
use crate::errno::Errno;
use crate::flags::flags;

flags! { Prot: u8 { READ = 1, WRITE = 2, EXEC = 4 } }

const PROT_GROWSDOWN: u64 = 0x0100_0000;

/// Where protection begins relative to the requested range.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reach {
    AsGiven,
    DownToStart,
}

/// A nonempty mprotect request, before consulting the process's mappings.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Protect {
    pub range: PageRange,
    pub prot: Prot,
    pub reach: Reach,
}

impl Protect {
    /// A zero length succeeds without touching a mapping, after flag and alignment checks.
    #[inline]
    pub fn parse(addr: u64, len: u64, raw: u64) -> Result<Option<Self>, Errno> {
        let prot = Prot::parse(raw & !PROT_GROWSDOWN).ok_or(Errno::EINVAL)?;
        let lo = PageAddr::new(addr).ok_or(Errno::EINVAL)?;
        let range = match PageRange::of_bytes(lo, len) {
            Ok(range) => range,
            Err(NoRange::Empty) => return Ok(None),
            Err(NoRange::Wraps) => return Err(Errno::ENOMEM),
        };
        let reach = if raw & PROT_GROWSDOWN == 0 { Reach::AsGiven } else { Reach::DownToStart };
        Ok(Some(Self { range, prot, reach }))
    }
}

#[inline]
pub fn unmap_range(addr: u64, len: u64, limit: u64) -> Result<PageRange, Errno> {
    let start = PageAddr::new(addr).ok_or(Errno::EINVAL)?;
    let range = PageRange::of_bytes(start, len).map_err(|_| Errno::EINVAL)?;
    if range.hi().get() > limit {
        return Err(Errno::EINVAL);
    }
    Ok(range)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Advice {
    Discard,
    Remove,
    Populate(Prot),
    DontFork,
    DoFork,
    WipeOnFork,
    KeepOnFork,
    Free,
    Hint,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Advise {
    pub range: PageRange,
    pub advice: Advice,
}

impl Advise {
    #[inline]
    pub fn parse(addr: u64, len: u64, raw: u64) -> Result<Option<Self>, Errno> {
        let start = PageAddr::new(addr).ok_or(Errno::EINVAL)?;
        let advice = match crate::args::int(raw) {
            4 => Advice::Discard,
            8 => Advice::Free,
            9 => Advice::Remove,
            10 => Advice::DontFork,
            11 => Advice::DoFork,
            18 => Advice::WipeOnFork,
            19 => Advice::KeepOnFork,
            22 => Advice::Populate(Prot::READ),
            23 => Advice::Populate(Prot::WRITE),
            0..=3 | 12..=17 | 20 | 21 => Advice::Hint,
            24 if len == 0 => return Ok(None),
            _ => return Err(Errno::EINVAL),
        };
        match PageRange::of_bytes(start, len) {
            Ok(range) => Ok(Some(Self { range, advice })),
            Err(NoRange::Empty) => Ok(None),
            Err(NoRange::Wraps) => Err(Errno::EINVAL),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::addr::PAGE;

    #[test]
    fn unmap_checks_the_rounded_end_and_refuses_empty_ranges() {
        assert_eq!(unmap_range(PAGE, 0, PAGE), Err(Errno::EINVAL));
        assert_eq!(unmap_range(0, PAGE + 1, PAGE), Err(Errno::EINVAL));
        assert_eq!(unmap_range(0, 1, PAGE).unwrap().bounds(), (0, PAGE));
    }

    #[test]
    fn empty_advice_still_checks_the_number_and_alignment() {
        assert_eq!(Advise::parse(0, 0, 24), Ok(None));
        for (addr, len, raw) in [(0, 1, 24), (1, 0, 24), (0, 0, 7), (PAGE, u64::MAX, 4)] {
            assert_eq!(Advise::parse(addr, len, raw), Err(Errno::EINVAL));
        }
    }

    #[test]
    fn unknown_bit() {
        assert_eq!(Protect::parse(0, 0, 8), Err(Errno::EINVAL));
        assert_eq!(Protect::parse(PAGE, u64::MAX, 1 << 32), Err(Errno::EINVAL));
    }

    #[test]
    fn unaligned_address() {
        assert_eq!(Protect::parse(1, u64::MAX, 0), Err(Errno::EINVAL));
    }

    #[test]
    fn zero_length_at_bad_address() {
        assert_eq!(Protect::parse(1, 0, 0), Err(Errno::EINVAL));
    }

    #[test]
    fn zero_length() {
        assert_eq!(Protect::parse(0, 0, PROT_GROWSDOWN), Ok(None));
    }

    #[test]
    fn wrap() {
        assert_eq!(Protect::parse(PAGE, u64::MAX, 0), Err(Errno::ENOMEM));
    }

    #[test]
    fn contains_all_requested_bits() {
        let rw = Prot::READ.union(Prot::WRITE);
        assert!(rw.contains(Prot::WRITE));
        assert!(rw.contains(rw));
        assert!(!rw.contains(Prot::EXEC));
        assert!(!Prot::READ.contains(rw));
    }

    #[test]
    fn grows_down() {
        let request = Protect::parse(PAGE, 1, PROT_GROWSDOWN | 3).unwrap().unwrap();
        assert_eq!(request.reach, Reach::DownToStart);
        assert_eq!(request.prot, Prot::READ.union(Prot::WRITE));
        assert_eq!(request.range.lo().get(), PAGE);
        assert_eq!(request.range.len(), PAGE);
    }
}
