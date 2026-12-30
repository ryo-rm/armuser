use crate::addr::PAGE;
use core::ops::Range;

// The pages [first, end) that the len bytes at addr touch, as addresses. None when the range wraps past 2^64 or ends in the last page.
#[inline]
pub fn span(addr: u64, len: u64) -> Option<(u64, u64)> {
    let end = addr.checked_add(len)?.checked_add(PAGE - 1)? & !(PAGE - 1);
    Some((addr & !(PAGE - 1), end))
}

// How much of a write of n bytes at pos goes into a file of size bytes that may not grow: all of it when it ends inside. A kernel writes such a file
// page by page and stops before the first page that does not end inside it.
#[inline]
pub fn inside(size: u64, pos: u64, n: u64) -> u64 {
    if pos.saturating_add(n) <= size {
        n
    } else {
        n.min((size & !(PAGE - 1)).saturating_sub(pos))
    }
}
// The page of an object and the byte in it that the address addr shows, where a mapping that starts at start shows the object from offset on.
// None for an address below the mapping and for a position past 2^64.
#[inline]
pub fn position(addr: u64, start: u64, offset: u64) -> Option<(u64, usize)> {
    let at = addr.checked_sub(start)?.checked_add(offset)?;
    Some((at / PAGE, usize::try_from(at % PAGE).ok()?))
}

// The byte of an object that addr shows, in a mapping at start of the object from offset on. None as for position.
#[inline]
pub fn object_offset(addr: u64, start: u64, offset: u64) -> Option<u64> {
    addr.checked_sub(start)?.checked_add(offset)
}

// The offset of the page index in a file of size bytes, and how many bytes of the page the file has.
#[inline]
pub fn extent(size: u64, index: u64) -> (u64, usize) {
    let at = index.saturating_mul(PAGE);
    (at, usize::try_from(size.saturating_sub(at).min(PAGE)).unwrap_or_default())
}

// The bytes of the page index that lie in [lo, hi): where they begin in the page and how many there are. None when there are none.
#[inline]
pub fn window(lo: u64, hi: u64, index: u64) -> Option<(usize, usize)> {
    let at = index.checked_mul(PAGE)?;
    let first = lo.max(at);
    let end = hi.min(at.saturating_add(PAGE));
    if first >= end {
        return None;
    }
    Some((usize::try_from(first.abs_diff(at)).ok()?, usize::try_from(end.abs_diff(first)).ok()?))
}

// The pages of a file that a growth from old to new bytes brought inside it, of those a mapping of len bytes from offset on has.
#[inline]
pub fn newly_inside(offset: u64, len: u64, old: u64, new: u64) -> Range<u64> {
    let first = old.div_ceil(PAGE).max(offset / PAGE);
    first..new.div_ceil(PAGE).min(offset.saturating_add(len) / PAGE).max(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_growth_brings_in_only_the_pages_from_the_old_end_to_the_new_one() {
        let old = 48 * 256 * PAGE;
        assert_eq!(newly_inside(0, 49 * 256 * PAGE, old, old + 1), 48 * 256..48 * 256 + 1);
        assert!(newly_inside(0, 49 * 256 * PAGE, old - PAGE + 1, old).is_empty());
        // The mapping begins at the second page of the file and has two.
        assert_eq!(newly_inside(PAGE, 2 * PAGE, 0, 9 * PAGE), 1..3);
        assert!(newly_inside(PAGE, 2 * PAGE, 3 * PAGE, 9 * PAGE).is_empty());
    }
}
