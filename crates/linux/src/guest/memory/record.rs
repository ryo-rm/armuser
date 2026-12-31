#![forbid(unsafe_code)]

use super::*;

// First touches (linux.h, "First touch"). With recording on, the direct region is not on the page map of the engine: a page of it is shown when the
// guest, or a system call for the guest, first touches it, as a page of a lazy area is lent, and the run learns of it. The pages are the same host
// memory at the same addresses, so nothing moves and what the layer writes before the guest looks stays where the guest will read it.
impl GuestMem {
    // Turns recording on, before the engine is made (Machine::new leaves the direct region off the page map).
    pub fn set_recording(&mut self) {
        if let Some(b) = self.book.as_mut() {
            b.record = true;
        }
    }
    pub fn recording(&self) -> bool {
        self.book.as_ref().is_some_and(|b| b.record)
    }
    // The runs [address, pages) of pages that got memory since the last call, in the order they did.
    pub fn take_touched(&mut self) -> Vec<(u64, u64)> {
        self.book.as_mut().map_or(Vec::new(), |b| core::mem::take(&mut b.touched))
    }
    // Shows the taken pages of the direct region among the n bytes at offset off that are not shown yet, and counts them as touched. None if the page
    // map of the engine refused. The callers have checked that every page is taken.
    #[inline]
    pub(super) fn expose(&mut self, off: usize, n: u64) -> Option<()> {
        if n == 0 || !self.recording() {
            return Some(());
        }
        self.record_exposure(off, n)
    }

    fn record_exposure(&mut self, off: usize, n: u64) -> Option<()> {
        let b = self.book.as_ref()?;
        let first = off / PAGE_BYTES;
        let last = usize::try_from(byte_count(off).checked_add(n.saturating_sub(1))? / PAGE).ok()?;
        let mut runs: Vec<(usize, usize)> = Vec::new();
        for page in first..=last {
            if b.own_bit(page) && !b.shown_bit(page) {
                match runs.last_mut() {
                    Some((f, k)) if f.saturating_add(*k) == page => *k = k.saturating_add(1),
                    _ => runs.push((page, 1)),
                }
            }
        }
        let (eng, lo) = (b.eng, self.lo);
        for (f, k) in runs {
            if !self.show(eng, (lo / PAGE).saturating_add(byte_count(f)), (f, k)) {
                return None;
            }
            let b = self.book.as_mut()?;
            for page in f..f.saturating_add(k) {
                b.set_shown(page, Bit::Set);
            }
            b.shown_pages = b.shown_pages.saturating_add(byte_count(k));
            b.touched.push((lo.saturating_add(byte_count(f).saturating_mul(PAGE)), byte_count(k)));
            b.count();
        }
        Some(())
    }
    pub fn needs_load_mapping(&self) -> bool {
        self.pieced() || self.framed() || self.recording()
    }

    pub fn prepare_load(&mut self, addr: u64, n: u64) -> bool {
        if self.framed() {
            return self.load_frames(addr, n);
        }
        let Some((first, last)) = self.span_pages(addr, n) else { return false };
        let Some(b) = self.book.as_mut() else { return false };
        for i in first / 64..last.div_ceil(64) {
            b.ever.update(i, |w| *w |= word_mask(i, first, last));
        }
        if self.recording() {
            let eng = self.book.as_ref().map_or(core::ptr::null_mut(), |b| b.eng);
            return self.show(eng, addr / PAGE, (first, last.saturating_sub(first)));
        }
        self.materialize_range(first.saturating_mul(PAGE_BYTES), last.saturating_sub(first).saturating_mul(PAGE_BYTES)).is_some()
    }
    pub fn hide_all(&mut self) {
        if let Some(b) = self.book.as_mut().filter(|b| b.record) {
            Self::hide(b.eng, self.lo, self.size);
            b.shown = Bits::default();
            b.shown_pages = 0;
        }
    }
    // The pages of [lo, hi) that have memory: the pages of a lazy area that were touched, and in the direct region the taken pages, or with
    // recording the pages that were touched.
    pub fn held_pages(&self, lo: u64, hi: u64) -> u64 {
        let Some(b) = self.book.as_ref() else { return 0 };
        if lo >= hi {
            return 0;
        }
        if lo >= self.lazy_lo() {
            return byte_count(b.lent.range(lo / PAGE..hi.div_ceil(PAGE)).count().saturating_add(self.shared_residents(lo, hi).len()));
        }
        let (a, z) = (lo.max(self.lo), hi.min(self.lo.saturating_add(self.size)));
        if a >= z {
            return 0;
        }
        let (first, last) = (host_index(a.saturating_sub(self.lo) / PAGE), host_index(z.saturating_sub(self.lo).div_ceil(PAGE)));
        // A page that holds a page of a lazy area (it was free, inside a reservation) is not taken, and is counted with that area. Only a taken
        // page is ever shown.
        let bits = if b.record { &b.shown } else { &b.own };
        (first / 64..last.div_ceil(64)).map(|i| u64::from((bits.word(i) & word_mask(i, first, last)).count_ones())).sum::<u64>()
    }
}
