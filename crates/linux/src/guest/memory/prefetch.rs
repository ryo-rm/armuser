#![forbid(unsafe_code)]

use super::*;
impl GuestMem {
    fn stored_direct(&self, first: usize, last: u64, mut visit: impl FnMut(usize)) {
        let (Some(fr), Some(b)) = (self.frames.as_ref(), self.book.as_ref()) else { return };
        // The direct region: the stored bits of the range, a word at a time.
        let end = host_index(((last.saturating_sub(self.lo)).min(self.size.saturating_sub(1))) / PAGE).saturating_add(1);
        let mut page = first;
        while page < end {
            let ahead = fr.stored.get(page / 64).map_or(0, |w| w >> (page % 64));
            if ahead == 0 {
                page = page.saturating_add(64).saturating_sub(page % 64);
                continue;
            }
            page = page.saturating_add(host_index(ahead.trailing_zeros()));
            if page >= end {
                break;
            }
            if b.own_bit(page) {
                visit(page);
            }
            page = page.saturating_add(1);
        }
    }
    // Names the n bytes at addr for a step that has not begun (fetch.rs): the pages of the range that are in the source and have no frame
    // are brought in, neighbours of the block in one call of the source, and those the source answers ARMU_HOST_FETCH_FIRST for go on the list
    // of what the step wants. Nothing else changes: a page that holds zeros gets no frame, an address outside guest memory is passed over,
    // and a failure of the source is recorded as for any access. The cost follows the pages that are in the source, not n.
    pub(crate) fn name(&self, addr: u64, n: u64) {
        self.prefetch(GuestAddr::new(addr), n);
    }
    pub(crate) fn prefetch(&self, start: GuestAddr, n: u64) {
        let addr = start.get();
        self.share_load(addr, n);
        let (Some(fr), Some(b)) = (self.frames.as_ref(), self.book.as_ref()) else { return };
        if n == 0 {
            return;
        }
        let st = &fr.h.state().source;
        let last = addr.saturating_add(n.saturating_sub(1));
        const MOST: usize = PAGE_BATCH;
        // The run of neighbours being gathered, on the stack: naming comes before every system call of a run that has a page source, and
        // most name no page that is in the source.
        let mut run = ([(0usize, Place::Lent, 0u64); MOST], 0usize);
        let flush = |run: &mut Batch| self.flush_pending(st, run);
        let add = |run: &mut Batch, next: Slot| self.queue_page(fr, run, next);
        if let Some(first) = addr.checked_sub(self.lo).filter(|off| *off < self.size).map(|off| host_index(off / PAGE)) {
            self.stored_direct(first, last, |page| {
                st.fetch.step_page(fr.key(page), page_number(page));
                if fr.at(page, Place::Direct).is_null() {
                    add(&mut run, (page, Place::Direct, (self.lo / PAGE).saturating_add(byte_count(page))));
                }
            });
        }
        if addr >= self.lazy_lo() {
            // A lazy area: the pages of the range that have a place in the block.
            for (&v, &page) in b.lent.range(addr / PAGE..=last / PAGE) {
                let page = host_index(page);
                if fr.stored(page) {
                    st.fetch.step_page(fr.key(page), page_number(page));
                    if fr.at(page, Place::Lent).is_null() {
                        add(&mut run, (page, Place::Lent, v));
                    }
                }
            }
        }
        flush(&mut run);
    }
    // The pages of the direct region in [addr, addr + n) that are lent to a lazy area, named at their lazy addresses: a call that may take the
    // range for a mapping (take) moves each to another page of the block with its contents, which it reads from the source.
    pub(crate) fn name_lent(&self, addr: u64, n: u64) {
        self.prefetch_lent(GuestAddr::new(addr), n);
    }
    pub(crate) fn prefetch_lent(&self, start: GuestAddr, n: u64) {
        let addr = start.get();
        let Some(b) = self.book.as_ref().filter(|_| self.frames.is_some()) else { return };
        let Some(off) = addr.checked_sub(self.lo).filter(|&off| off < self.size) else { return };
        let (first, last) = (off / PAGE, off.saturating_add(n).min(self.size).div_ceil(PAGE));
        let lent: Vec<u64> = b.owner.range(page_number(host_index(first))..page_number(host_index(last))).map(|(_, &v)| v).collect();
        for v in lent {
            if self.frames.as_ref().is_some_and(|fr| fr.h.state().source.fetch.full()) {
                return;
            }
            self.prefetch(GuestAddr::new(v.saturating_mul(PAGE)), PAGE);
        }
    }
    // Zeroed frames for the whole pages [addr, addr + n) of the region, whoever holds them: the loader of execve writes through the engine,
    // which needs a frame under every byte it writes. The pages that no mapping has taken afterwards lose theirs again (load_done).
    pub fn load_frames(&mut self, addr: u64, n: u64) -> bool {
        if self.frames.is_none() {
            return true;
        }
        let Some((first, last)) = self.span_pages(addr, n) else { return false };
        (first..last).all(|page| {
            if let Some(b) = self.book.as_mut() {
                b.ever.set(page, Bit::Set);
            }
            let v = (self.lo / PAGE).saturating_add(byte_count(page));
            self.fr_frame_in(page, Place::Direct, v).is_some()
        })
    }
    pub fn load_done(&mut self, addr: u64, n: u64) {
        let Some((first, last)) = self.span_pages(addr, n).filter(|_| self.frames.is_some()) else { return };
        for page in first..last {
            if !self.book.as_ref().is_some_and(|b| b.own_bit(page)) {
                self.fr_wipe(page);
            }
        }
    }
}

type Slot = (usize, Place, u64);
type Batch = ([Slot; PAGE_BATCH], usize);
impl GuestMem {
    fn flush_pending(&self, st: &crate::source::State, run: &mut Batch) {
        if run.1 != 0 && !st.fetch.full() && st.failure().is_none() {
            let _ = self.fr_bring_run(run.0.get(..run.1).unwrap_or_default());
        }
        run.1 = 0;
    }
    fn queue_page(&self, fr: &Frames, run: &mut Batch, next: Slot) {
        if run.1 >= PAGE_BATCH
            || run.1.checked_sub(1).and_then(|i| run.0.get(i)).is_some_and(|l| l.0.checked_add(1) != Some(next.0) || fr.key(l.0) != fr.key(next.0))
        {
            self.flush_pending(&fr.h.state().source, run);
        }
        if let Some(slot) = run.0.get_mut(run.1) {
            *slot = next;
            run.1 = run.1.saturating_add(1);
        }
    }
}
