#![forbid(unsafe_code)]

use super::*;
pub(super) fn word_mask(i: usize, first: usize, last: usize) -> u64 {
    let base = i.saturating_mul(64);
    (u64::MAX << first.saturating_sub(base)) & (u64::MAX >> 64usize.saturating_sub(last.saturating_sub(base).min(64)))
}

#[derive(Clone, Default)]
pub(super) struct Bits(pub(super) Vec<(usize, [u64; 8])>);

impl Bits {
    #[inline]
    pub(super) fn word(&self, i: usize) -> u64 {
        let key = i / 8;
        let chunk = self.0.binary_search_by_key(&key, |e| e.0).ok().and_then(|at| self.0.get(at));
        chunk.and_then(|e| e.1.get(i % 8)).copied().unwrap_or(0)
    }
    pub(super) fn update(&mut self, i: usize, change: impl FnOnce(&mut u64)) {
        let key = i / 8;
        let at = self.0.binary_search_by_key(&key, |e| e.0).unwrap_or_else(|at| {
            self.0.insert(at, (key, [0; 8]));
            at
        });
        if let Some(word) = self.0.get_mut(at).and_then(|e| e.1.get_mut(i % 8)) {
            change(word);
        }
    }
    pub(super) fn bit(&self, page: usize) -> bool {
        self.word(page / 64) & (1 << (page % 64)) != 0
    }
    pub(super) fn set(&mut self, page: usize, on: Bit) {
        let mask = 1 << (page % 64);
        if on == Bit::Set {
            self.update(page / 64, |w| *w |= mask);
        } else if self.bit(page) {
            self.update(page / 64, |w| *w &= !mask);
        }
    }
    pub(super) fn words(&self) -> impl Iterator<Item = (usize, u64)> + '_ {
        self.0.iter().flat_map(|(key, chunk)| {
            chunk.iter().enumerate().filter(|(_, w)| **w != 0).map(move |(j, &w)| (key.saturating_mul(8).saturating_add(j), w))
        })
    }
    pub(super) fn pages(&self) -> impl Iterator<Item = usize> + '_ {
        self.words().flat_map(|(i, mut w)| {
            core::iter::from_fn(move || {
                if w == 0 {
                    return None;
                }
                let bit = host_index(w.trailing_zeros());
                w &= w.saturating_sub(1);
                Some(i.saturating_mul(64).saturating_add(bit))
            })
        })
    }
}
impl Book {
    pub(super) fn new(pages: usize) -> Book {
        Book {
            guards: Default::default(),
            #[cfg(feature = "aarch32")]
            rights: Vec::new(),
            pages,
            eng: core::ptr::null_mut(),
            used: Bits::default(),
            own: Bits::default(),
            ever: Bits::default(),
            free: byte_count(pages),
            peak: 0,
            first: 0,
            lent: BTreeMap::new(),
            owner: BTreeMap::new(),
            areas: Vec::new(),
            short: false,
            shares: Default::default(),
            #[cfg(armuser_sched_trace)]
            space: 0,
            fresh: true,
            paged: false,
            record: false,
            shown: Bits::default(),
            shown_pages: 0,
            peak_held: 0,
            touched: Vec::new(),
        }
    }
    pub(super) fn bit(&self, page: usize) -> bool {
        self.used.bit(page)
    }
    pub(super) fn set(&mut self, page: usize, on: Bit) {
        self.used.set(page, on);
        if on == Bit::Set {
            self.ever.set(page, Bit::Set);
        } else {
            self.first = self.first.min(page / 64);
        }
    }
    // A free page outside [avoid.0, avoid.1): near if that is one, else the first of the lowest RUN free pages in a row, else the lowest.
    pub(super) fn find(&mut self, near: Option<usize>, avoid: (usize, usize)) -> Option<usize> {
        let outside = |p: usize| p < avoid.0 || p >= avoid.1;
        if let Some(p) = near.filter(|&p| p < self.pages && !self.bit(p) && outside(p)) {
            return Some(p);
        }
        while self.used.word(self.first) == u64::MAX {
            self.first = self.first.saturating_add(1);
        }
        // The search for a run gives up a few thousand pages past the lowest free page, so that a block in small pieces costs no long search.
        let (mut lowest, mut run) = (None, 0usize);
        for i in self.first..self.pages.div_ceil(64) {
            let w = self.used.word(i);
            if lowest.is_some_and(|l: usize| i.saturating_mul(64) > l.saturating_add(4096)) {
                break;
            }
            if w == u64::MAX {
                run = 0;
                continue;
            }
            for b in 0..64.min(self.pages.saturating_sub(i.saturating_mul(64))) {
                let p = i.saturating_mul(64).saturating_add(b);
                if w >> b & 1 != 0 || !outside(p) {
                    run = 0;
                    continue;
                }
                lowest = lowest.or(Some(p));
                run = run.saturating_add(1);
                if run == RUN {
                    return Some(p.saturating_add(1).saturating_sub(RUN));
                }
            }
        }
        lowest
    }
    // The area that holds addr. The areas are sorted, so the searches are binary.
    fn area_at(&self, addr: u64) -> Option<(u64, u64)> {
        let above = self.areas.partition_point(|a| a.0 <= addr);
        above.checked_sub(1).and_then(|i| self.areas.get(i)).filter(|a| addr < a.1).copied()
    }
    // Whether [addr, end) lies wholly inside the lazy areas. Neighbours are joined, so one area holds a range that is covered.
    pub(super) fn covers(&self, addr: u64, end: u64) -> bool {
        addr < end && self.area_at(addr).is_some_and(|a| end <= a.1)
    }
    // The end of the area that holds addr.
    pub(super) fn area_end(&self, addr: u64) -> Option<u64> {
        self.area_at(addr).map(|a| a.1)
    }
    // Whether no area holds a page of [addr, end).
    pub(super) fn vacant(&self, addr: u64, end: u64) -> bool {
        self.areas.get(self.areas.partition_point(|a| a.1 <= addr)).is_none_or(|a| a.0 >= end)
    }
    // A new area, which overlaps none. It joins the neighbours it touches.
    pub(in crate::guest) fn insert(&mut self, lo: u64, hi: u64) {
        let at = self.areas.partition_point(|a| a.0 < lo);
        let below = at.checked_sub(1).filter(|&i| self.areas.get(i).is_some_and(|a| a.1 == lo));
        let above = self.areas.get(at).is_some_and(|a| a.0 == hi);
        let end = if above { self.areas.remove(at).1 } else { hi };
        match below.and_then(|i| self.areas.get_mut(i)) {
            Some(a) => a.1 = end,
            None => self.areas.insert(at, (lo, end)),
        }
    }
    pub(super) fn own_bit(&self, page: usize) -> bool {
        self.own.bit(page)
    }
    pub(super) fn set_own(&mut self, page: usize, on: Bit) {
        self.own.set(page, on);
    }
    // The pages from `first` on that are taken, in a row, counted up to `most`. A word of own answers for 64 pages.
    #[inline]
    pub(super) fn own_run(&self, first: usize, most: usize) -> usize {
        let mut page = first;
        let end = first.saturating_add(most);
        while page < end {
            let shift = page % 64;
            let ones = host_index((self.own.word(page / 64) >> shift).trailing_ones());
            page = page.saturating_add(ones);
            if ones < 64usize.abs_diff(shift) {
                break;
            }
        }
        page.min(end).abs_diff(first)
    }
    pub(super) fn count(&mut self) {
        let used = byte_count(self.pages).saturating_sub(self.free);
        self.peak = self.peak.max(used);
        if self.record {
            self.peak_held = self.peak_held.max(self.shown_pages.saturating_add(byte_count(self.lent.len())));
        }
    }
    pub(super) fn release_own(&mut self, page: usize) {
        self.set_own(page, Bit::Clear);
        if self.shown_bit(page) {
            self.set_shown(page, Bit::Clear);
            self.shown_pages = self.shown_pages.saturating_sub(1);
        }
    }
    pub(super) fn shown_bit(&self, page: usize) -> bool {
        self.shown.bit(page)
    }
    pub(super) fn set_shown(&mut self, page: usize, on: Bit) {
        self.shown.set(page, on);
    }
}
