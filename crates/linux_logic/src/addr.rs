pub const PAGE: u64 = 4096;

/// The address that an AArch64 pointer names: with bit 55 clear, the top byte is a tag.
#[inline]
pub fn untagged(addr: u64) -> u64 {
    if addr >> 55 & 1 == 0 {
        addr & 0x00ff_ffff_ffff_ffff
    } else {
        addr
    }
}

/// A guest address aligned to PAGE.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
#[repr(transparent)]
pub struct PageAddr(u64);

impl PageAddr {
    #[inline]
    pub fn new(addr: u64) -> Option<Self> {
        addr.is_multiple_of(PAGE).then_some(Self(addr))
    }

    #[inline]
    pub fn get(self) -> u64 {
        self.0
    }
}

/// A nonempty interval [lo, hi) of whole pages with a representable end.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PageRange {
    lo: PageAddr,
    hi: PageAddr,
}

/// Why a byte count cannot describe a page range.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NoRange {
    Empty,
    Wraps,
}

impl PageRange {
    #[inline]
    pub fn of_bytes(lo: PageAddr, len: u64) -> Result<Self, NoRange> {
        if len == 0 {
            return Err(NoRange::Empty);
        }
        let end = lo.get().checked_add(len).ok_or(NoRange::Wraps)?;
        let hi = PageAddr(end.checked_add(PAGE - 1).ok_or(NoRange::Wraps)? & !(PAGE - 1));
        Ok(Self { lo, hi })
    }

    #[inline]
    pub fn between(lo: PageAddr, hi: PageAddr) -> Option<Self> {
        (lo < hi).then_some(Self { lo, hi })
    }

    #[inline]
    pub fn lo(self) -> PageAddr {
        self.lo
    }

    #[inline]
    pub fn hi(self) -> PageAddr {
        self.hi
    }

    #[inline]
    pub fn with_start(self, start: u64) -> Option<Self> {
        Self::between(PageAddr::new(start)?, self.hi)
    }

    #[inline]
    pub fn prefix_to(self, end: u64) -> Option<Self> {
        Self::between(self.lo, PageAddr::new(end)?).filter(|part| part.hi <= self.hi)
    }

    #[inline]
    pub fn bounds(self) -> (u64, u64) {
        (self.lo.get(), self.hi.get())
    }

    // Even the first page ends no later than the representable high bound.
    #[inline]
    pub fn first_end(self) -> u64 {
        self.lo.get().saturating_add(PAGE)
    }

    #[inline]
    pub fn len(self) -> u64 {
        self.hi.get().abs_diff(self.lo.get())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tag_goes_only_from_an_address_with_bit_55_clear() {
        assert_eq!(untagged(0xff7f_ffff_ffff_ffff), 0x007f_ffff_ffff_ffff);
        assert_eq!(untagged(0xff80_0000_0000_1000), 0xff80_0000_0000_1000);
        assert_eq!(untagged(PAGE), PAGE);
    }

    #[test]
    fn aligned_bounds() {
        assert_eq!(PageAddr::new(PAGE - 1), None);
        let lo = PageAddr::new(PAGE).unwrap();
        let hi = PageAddr::new(3 * PAGE).unwrap();
        assert_eq!(PageRange::between(lo, lo), None);
        assert_eq!(PageRange::between(hi, lo), None);
        let range = PageRange::between(lo, hi).unwrap();
        assert_eq!(range.bounds(), (PAGE, 3 * PAGE));
        assert_eq!(range.first_end(), 2 * PAGE);
        assert_eq!(range.with_start(0).unwrap().bounds(), (0, 3 * PAGE));
        assert_eq!(range.with_start(1), None);
        assert_eq!(range.prefix_to(2 * PAGE).unwrap().bounds(), (PAGE, 2 * PAGE));
        assert_eq!(range.prefix_to(4 * PAGE), None);
    }

    #[test]
    fn pages_touched_by_bytes() {
        let zero = PageAddr::new(0).unwrap();
        let last = PageAddr::new(u64::MAX - PAGE + 1).unwrap();
        assert_eq!(PageRange::of_bytes(zero, 0), Err(NoRange::Empty));
        assert_eq!(PageRange::of_bytes(zero, 1).unwrap().hi().get(), PAGE);
        assert_eq!(PageRange::of_bytes(zero, PAGE).unwrap().len(), PAGE);
        assert_eq!(PageRange::of_bytes(zero, last.get()).unwrap().hi(), last);
        assert_eq!(PageRange::of_bytes(last, 1), Err(NoRange::Wraps));
        assert_eq!(PageRange::of_bytes(last, PAGE), Err(NoRange::Wraps));
    }
}
