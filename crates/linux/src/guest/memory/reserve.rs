#![forbid(unsafe_code)]

use super::*;
impl GuestMem {
    fn show_taken(&mut self, eng: *mut RawEngine, (at, n): (u64, u64), added: &mut Vec<usize>) -> bool {
        let first = host_index(at.saturating_sub(self.lo) / PAGE);
        let count = host_index(n / PAGE);
        if let Some(fr) = self.frames.as_ref() {
            (first..first.saturating_add(count)).all(|page| {
                let f = fr.at(page, Place::Direct);
                let v = (self.lo / PAGE).saturating_add(byte_count(page));
                f.is_null() || Self::show_frame(eng, v, self.shown_prot(v.saturating_mul(PAGE)), f)
            })
        } else {
            self.show_for((eng, at / PAGE), (first, count), PieceUse::Switch(added))
        }
    }
    // Prepare the replacement page map while the old engine and all ownership records
    // are still intact. On refusal the caller must drop the replacement before freeing the returned pieces.
    pub(super) fn page_block(&mut self, eng: *mut RawEngine, maps: &[(u64, u64)]) -> Result<(), Vec<usize>> {
        let runs = self.taken_runs();
        let mut areas = crate::mm::Ranges::default();
        areas.extend(self.lazy_areas());
        areas.extend(maps.iter().copied());
        areas.extend(runs.iter().map(|&(a, n)| (a, a.saturating_add(n))));
        let b = self.book.as_mut().ok_or_else(Vec::new)?;
        if areas.len() > MAX_AREAS {
            return Err(Vec::new());
        }
        b.paged = true;
        let mut show = crate::mm::Ranges::default();
        if b.record {
            for page in b.shown.pages() {
                let at = self.lo.saturating_add(byte_count(page).saturating_mul(PAGE));
                show.push((at, at.saturating_add(PAGE)));
            }
        } else {
            show.extend(runs.iter().map(|&(at, n)| (at, at.saturating_add(n))));
        }
        // Direct padding past EOF must fault once paged. Keep its pages until the replacement engine is ready.
        let padding = self.padding_in(self.lo, self.lo.saturating_add(self.size));
        for &(lo, hi) in &padding {
            show.cut(lo, hi);
        }
        let mut added = Vec::new();
        for (lo, hi) in show.iter() {
            if !self.show_taken(eng, (lo, hi.abs_diff(lo)), &mut added) {
                if let Some(b) = self.book.as_mut() {
                    b.paged = false;
                }
                return Err(added);
            }
        }
        for (lo, hi) in padding {
            self.give(lo, hi.abs_diff(lo));
        }
        self.commit_map(areas).then_some(()).ok_or(added)
    }

    fn commit_map(&mut self, areas: crate::mm::Ranges) -> bool {
        let Some(b) = self.book.as_mut() else { return false };
        for page in core::mem::take(&mut b.own).pages() {
            let v = (self.lo / PAGE).saturating_add(byte_count(page));
            b.lent.insert(v, page_number(page));
            b.owner.insert(page_number(page), v);
            if let Some(fr) = self.frames.as_mut() {
                if let Some(slot) = fr.table.get(page) {
                    let frame = bare(slot.swap(core::ptr::null_mut(), Ordering::AcqRel));
                    if !frame.is_null() {
                        fr.far.get_mut().insert(page_number(page), frame.expose_provenance());
                    }
                }
            }
        }
        b.areas = areas.iter().collect();
        b.shown = Bits::default();
        b.shown_pages = 0;
        b.count();
        true
    }

    fn move_lent(&mut self, page: u32, v: u64, avoid: (usize, usize)) -> bool {
        let Some(b) = self.book.as_mut() else { return false };
        let Some(to) = b.find(None, avoid) else { return false };
        let eng = b.eng;
        if self.frames.is_some() {
            // The frame stays where it is, on the page map at the same address: only its place in the books moves.
            if !self.fr_rename(host_index(page), to, v) {
                return false;
            }
        } else {
            if let Some(source) = self.pointer(host_index(page).saturating_mul(PAGE_BYTES)) {
                if self.copy_page(to, source, WriteMode::Full).is_none() {
                    return false;
                }
            } else {
                self.wipe(to);
            }
            if !self.show(eng, v, (to, 1)) {
                return false;
            }
        }
        let Some(b) = self.book.as_mut() else { return false };
        b.set(to, Bit::Set);
        b.set(host_index(page), Bit::Clear);
        b.owner.remove(&page);
        b.owner.insert(page_number(to), v);
        b.lent.insert(v, page_number(to));
        true
    }
    // Takes the pages of [addr, addr + n) of the direct region for use at their own addresses, zeroed. They must be whole pages that nothing has
    // taken. A page among them that was lent keeps its contents in another page. False, and no page is taken, if the block has fewer than n bytes
    // free, or the page map of the core has no memory to show a lent page at the page it moves to (the pages that moved before it stay moved).
    pub fn take(&mut self, addr: u64, n: u64) -> bool {
        let Some((first, last)) = self.span_pages(addr, n) else { return false };
        let Some(b) = self.book.as_mut() else { return false };
        let movers: Vec<(u32, u64)> = b.owner.range(page_number(first)..page_number(last)).map(|(&p, &v)| (p, v)).collect();
        let set = (first..last).filter(|&p| b.bit(p)).count();
        if set != movers.len() || b.free < byte_count(last.saturating_sub(first)) {
            return false;
        }
        for (page, v) in movers {
            if !self.move_lent(page, v, (first, last)) {
                return false;
            }
        }
        for page in first..last {
            self.wipe(page);
        }
        let Some(b) = self.book.as_mut() else { return false };
        for page in first..last {
            b.set(page, Bit::Set);
            b.set_own(page, Bit::Set);
        }
        b.free = b.free.saturating_sub(byte_count(last.saturating_sub(first)));
        b.count();
        true
    }
    // Takes the pages of [addr, addr + n) that no mapping of the direct region has taken yet (a reservation hands out none), all of them or none:
    // false, and no page is taken, if the block has fewer bytes free than they are or take refused a run of them. A page that was lent to a lazy
    // area counts as not taken, as in take.
    pub fn take_open(&mut self, addr: u64, n: u64) -> bool {
        let Some((first, last)) = self.span_pages(addr, n) else { return false };
        let Some(b) = self.book.as_ref() else { return false };
        let mut runs: Vec<(usize, usize)> = Vec::new();
        for page in (first..last).filter(|&p| !b.own_bit(p)) {
            match runs.last_mut() {
                Some(run) if run.1 == page => run.1 = run.1.saturating_add(1),
                _ => runs.push((page, page.saturating_add(1))),
            }
        }
        if runs.iter().map(|r| byte_count(r.1.saturating_sub(r.0))).sum::<u64>() > b.free {
            return false;
        }
        for (i, &(a, z)) in runs.iter().enumerate() {
            if !self.take(self.lo.saturating_add(byte_count(a).saturating_mul(PAGE)), byte_count(z.saturating_sub(a)).saturating_mul(PAGE)) {
                // The runs before this one go back, so that the caller, who fails its call, leaves the reservation as it found it.
                for &(a, z) in runs.get(..i).unwrap_or_default() {
                    self.give(self.lo.saturating_add(byte_count(a).saturating_mul(PAGE)), byte_count(z.saturating_sub(a)).saturating_mul(PAGE));
                }
                return false;
            }
        }
        true
    }
    pub fn fresh(&self) -> bool {
        self.book.as_ref().is_some_and(|b| b.fresh)
    }
    pub fn started(&mut self) {
        if let Some(b) = self.book.as_mut() {
            b.fresh = false;
        }
    }
    // Marks the free pages of [addr, addr + n) as taken with the contents they have: what the loader wrote, or the zeros of a fresh block. False
    // if the range is not whole pages of the region.
    pub fn hold(&mut self, addr: u64, n: u64) -> bool {
        let Some((first, last)) = self.span_pages(addr, n) else { return false };
        let Some(b) = self.book.as_mut() else { return false };
        for i in first / 64..last.div_ceil(64) {
            let mask = word_mask(i, first, last) & !b.used.word(i);
            if mask != 0 {
                b.used.update(i, |w| *w |= mask);
                b.ever.update(i, |w| *w |= mask);
                b.own.update(i, |w| *w |= mask);
                b.free = b.free.saturating_sub(u64::from(mask.count_ones()));
            }
        }
        b.count();
        true
    }
    // Gives the taken pages of [addr, addr + n) back. Their contents stay until the pages are taken or lent again.
    pub fn give(&mut self, addr: u64, n: u64) {
        let Some((first, last)) = self.span_pages(addr, n) else { return };
        // A page that no mapping holds has no frame: the guest must not reach it, and its bytes are gone.
        if self.frames.is_some() {
            for page in first..last {
                if self.book.as_ref().is_some_and(|b| b.own_bit(page)) {
                    self.fr_wipe(page);
                }
            }
        }
        let Some(b) = self.book.as_mut() else { return };
        let mut hidden = false;
        for page in first..last {
            if b.own_bit(page) {
                b.set(page, Bit::Clear);
                hidden |= b.shown_bit(page);
                b.release_own(page);
                b.free = b.free.saturating_add(1);
            }
        }
        if hidden {
            Self::hide(b.eng, addr, n);
        }
    }
    fn reset_pages(&mut self, skip_lo: usize, skip_hi: usize) {
        let pieced = self.pieced();
        let Some(b) = self.book.as_mut() else { return };
        let ever = core::mem::take(&mut b.ever);
        if pieced {
            b.fresh = true;
            for (&off, &host) in &self.pieces {
                for delta in (0..self.piece(off).len()).step_by(PAGE_BYTES) {
                    let page = (off.saturating_add(delta)) / PAGE_BYTES;
                    if ever.bit(page) || (skip_lo..skip_hi).contains(&page) {
                        Self::wipe_host(host.wrapping_add(delta));
                    }
                }
            }
        } else {
            for page in ever.pages() {
                if (skip_lo..skip_hi).contains(&page) {
                    if let Some(b) = self.book.as_mut() {
                        b.ever.set(page, Bit::Set);
                    }
                } else {
                    self.wipe(page);
                }
            }
        }
    }
    pub fn reset(&mut self, next: u64, n: u64) -> bool {
        // The pages of shared objects leave the page map before their records go.
        if !self.unshare(0, u64::MAX) {
            return false;
        }
        let pages = host_index(self.size / PAGE);
        // With frames nothing is left to the caller: a page that keeps its frame could be reached before it is taken. The frames of the lazy
        // areas leave the page map before they are freed.
        let framed = self.frames.is_some();
        let (skip_lo, skip_hi) = self.span_pages(next, n).filter(|_| !framed).unwrap_or((0, 0));
        if let Some(b) = self.book.as_ref().filter(|_| framed) {
            // A refused unmap leaves frames on the page map: nothing is freed and the run stops.
            if !b.areas.iter().all(|&(lo, hi)| Self::hide(b.eng, lo, hi.saturating_sub(lo))) {
                self.fail_unmap();
                return true;
            }
        }
        self.reset_pages(skip_lo, skip_hi);
        let Some(b) = self.book.as_mut() else { return true };
        for &(lo, hi) in &b.areas {
            Self::hide(b.eng, lo, hi.saturating_sub(lo));
        }
        // Exec releases the fork charge for these vectors.
        b.areas = Vec::new();
        b.guards = guards::Guards::default();
        b.lent.clear();
        b.owner.clear();
        if b.record {
            Self::hide(b.eng, self.lo, self.size);
            b.shown = Bits::default();
            b.shown_pages = 0;
            b.touched.clear();
        }
        b.used = Bits::default();
        b.own = Bits::default();
        (b.free, b.first, b.short) = (byte_count(pages), 0, false);
        true
    }
}
