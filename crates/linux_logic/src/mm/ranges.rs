use crate::addr::PAGE;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

// Ranges [start, end) by start, disjoint, with the ones that touch joined: the lists this file keeps of the mappings (Proc::filed, shared,
// shared_ro, dontfork, wipefork). A call looks only at the ranges that meet its own range, so its cost does not grow with the number of ranges
// the process has made.
#[derive(Clone, Default)]
pub struct Ranges(BTreeMap<u64, u64>);

impl Ranges {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn clear(&mut self) {
        self.0.clear();
    }
    pub fn iter(&self) -> impl Iterator<Item = (u64, u64)> + '_ {
        self.0.iter().map(|(&a, &b)| (a, b))
    }
    // The ranges that hold a byte of [lo, hi), whole, in address order.
    pub fn within(&self, lo: u64, hi: u64) -> impl Iterator<Item = (u64, u64)> + '_ {
        let first = self.0.range(..lo).next_back().filter(|r| *r.1 > lo).map_or(lo, |r| *r.0);
        self.0.range(first..hi.max(first)).map(|(&a, &b)| (a, b))
    }
    pub fn overlaps(&self, lo: u64, hi: u64) -> bool {
        self.within(lo, hi).next().is_some()
    }
    // Adds [lo, hi), joined with the ranges it overlaps or touches.
    pub fn push(&mut self, (lo, hi): (u64, u64)) {
        if lo >= hi {
            return;
        }
        let first = self.0.range(..lo).next_back().filter(|r| *r.1 >= lo).map_or(lo, |r| *r.0);
        let met: Vec<(u64, u64)> = self.0.range(first..=hi).map(|(&a, &b)| (a, b)).collect();
        let (mut a, mut b) = (lo, hi);
        for (s, e) in met {
            self.0.remove(&s);
            (a, b) = (a.min(s), b.max(e));
        }
        self.0.insert(a, b);
    }
    pub fn extend(&mut self, more: impl IntoIterator<Item = (u64, u64)>) {
        for r in more {
            self.push(r);
        }
    }
    // Takes [lo, hi) out.
    pub fn cut(&mut self, lo: u64, hi: u64) {
        let met: Vec<(u64, u64)> = self.within(lo, hi).collect();
        for (s, e) in met {
            self.0.remove(&s);
            if s < lo {
                self.0.insert(s, lo);
            }
            if e > hi {
                self.0.insert(hi, e);
            }
        }
    }
}

// A hint names its page. A free range may require switching the address space.
pub fn free_hint(addr: u64, len: u64, range: core::ops::Range<u64>, vacant: impl FnOnce(u64, u64) -> bool) -> Option<u64> {
    let page = addr & !(PAGE - 1);
    if page == 0 || len == 0 {
        return None;
    }
    let at = page.max(range.start);
    let end = at.checked_add(len)?;
    (end <= range.end && vacant(at, end)).then_some(at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn join_then_cut_preserves_both_ends() {
        let mut r = Ranges::default();
        r.extend([(1, 2), (3, 5), (2, 3), (10, 12)]);
        assert_eq!(r.iter().collect::<Vec<_>>(), [(1, 5), (10, 12)]);
        r.cut(2, 4);
        assert_eq!(r.iter().collect::<Vec<_>>(), [(1, 2), (4, 5), (10, 12)]);
        assert!(!r.overlaps(2, 4));
        assert_eq!(r.within(3, 11).collect::<Vec<_>>(), [(4, 5), (10, 12)]);
    }

    #[test]
    fn a_hint_names_its_page_and_must_fit() {
        let space = PAGE..3 * PAGE;
        assert_eq!(free_hint(PAGE + 1, PAGE, space.clone(), |_, _| true), Some(PAGE));
        assert_eq!(free_hint(PAGE + 1, PAGE, space.clone(), |_, _| false), None);
        assert_eq!(free_hint(PAGE, u64::MAX, space, |_, _| true), None);
    }
}
