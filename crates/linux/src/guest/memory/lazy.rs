use super::*;
impl GuestMem {
    // Gives the page number v of a lazy area a zeroed page of the block. None, and short is set, if none is free.
    pub(super) fn lend(&mut self, v: u64) -> Option<u32> {
        let b = self.book.as_mut()?;
        let below = v.checked_sub(1).and_then(|w| b.lent.get(&w)).map(|&p| host_index(p).saturating_add(1));
        let near = below.or_else(|| b.lent.get(&v.saturating_add(1)).and_then(|&p| host_index(p).checked_sub(1)));
        let Some(page) = b.find(near, (0, 0)) else {
            b.short = true;
            return None;
        };
        let eng = b.eng;
        // With frames the page has its place in the books now and its frame when it is written or touched (fr_frame_in): until then it
        // reads as zeros.
        if self.frames.is_none() {
            self.wipe(page);
            if !self.show(eng, v, (page, 1)) {
                self.book.as_mut()?.short = true;
                return None;
            }
        }
        let b = self.book.as_mut()?;
        b.set(page, Bit::Set);
        b.free = b.free.saturating_sub(1);
        b.count();
        b.lent.insert(v, page_number(page));
        b.owner.insert(page_number(page), v);
        if b.record {
            b.touched.push((v.saturating_mul(PAGE), 1));
            b.count();
        }
        Some(page_number(page))
    }
    // Whether every page of [addr, addr + n) has memory, and one of them memory that a touch gives (a page of a lazy area, a piece of the
    // region): a cpu that faulted on the range before that touch can run its instruction again. Never for a run with frames, which
    // no worker runs.
    pub(crate) fn touched(&self, addr: u64, n: u64) -> bool {
        let (Some(b), Some(last)) = (self.book.as_ref(), addr.checked_add(n.max(1).saturating_sub(1))) else { return false };
        if self.frames.is_some() {
            return false;
        }
        if b.paged {
            return (addr / PAGE..=last / PAGE).all(|v| Self::visible(b.eng, v.saturating_mul(PAGE)));
        }
        let mut given = false;
        for v in addr / PAGE..=last / PAGE {
            match self.offset(v.saturating_mul(PAGE), 1) {
                Some(_) if !self.pieced() => {}
                Some(off) if self.pointer(off).is_some() => given = true,
                None if b.lent.contains_key(&v) && Self::visible(b.eng, v.saturating_mul(PAGE)) => given = true,
                _ => return false,
            }
        }
        given
    }
    #[allow(unsafe_code)]
    pub(super) fn visible(eng: *mut RawEngine, addr: u64) -> bool {
        let mut ptr = core::ptr::null_mut();
        // The query holds no pointer across a mapping change.
        !eng.is_null() && unsafe { armuser_core::ffi::armu_mem_host_ptr(eng, addr, 1, &mut ptr) == ARMU_OK }
    }
    fn guarded_touch(&self, addr: u64) -> Option<Touch> {
        if addr < self.lazy_lo() || self.permits(addr, 1, PROT_READ) {
            return None;
        }
        let beyond = self.beyond_page(addr, 1).filter(|_| self.shown_prot(addr) != 0);
        Some(beyond.map_or(Touch::Outside, Touch::Beyond))
    }
    // The first access to pages of [addr, addr + n) that lie in a lazy area and have no memory gives them memory.
    pub fn touch(&mut self, addr: u64, n: u64) -> Touch {
        let Some(last) = addr.checked_add(n.max(1).saturating_sub(1)) else { return Touch::Outside };
        let mut did = Touch::Outside;
        for v in addr / PAGE..=last / PAGE {
            let at = v.saturating_mul(PAGE);
            if addr / PAGE != last / PAGE && self.book.as_ref().is_some_and(|b| Self::visible(b.eng, at)) {
                continue;
            }
            match self.guarded_touch(at) {
                Some(Touch::Outside) => continue,
                Some(beyond) => return beyond,
                None => {}
            }
            if let Some(shared) = self.share_touch(at) {
                if shared != Touch::Mapped {
                    return shared;
                }
                if did != Touch::Fetch {
                    did = shared;
                }
                continue;
            }
            let page = if self.framed() { self.touch_frame(v, at) } else { self.touch_block(v, at) };
            match page {
                Touch::Fetch => did = Touch::Fetch,
                Touch::Mapped if did != Touch::Fetch => did = Touch::Mapped,
                Touch::Mapped | Touch::Outside => {}
                Touch::Failed | Touch::Short | Touch::Beyond(_) => return page,
            }
        }
        did
    }

    fn touch_block(&mut self, v: u64, at: u64) -> Touch {
        let Some(b) = self.book.as_ref() else { return Touch::Outside };
        if self.pieced() && !b.record && !b.paged {
            if let Some(off) = self.offset(at, 1) {
                if self.pointer(off).is_none() {
                    if self.materialize(off).is_none() {
                        return Touch::Short;
                    }
                    return Touch::Mapped;
                }
                return Touch::Outside;
            }
        }
        // A page of the direct region that is taken and not on the page map yet (only when first touches are recorded).
        if let Some(off) = self.direct_offset(at, 1).filter(|_| b.record) {
            // A page lent to a lazy area is held there, and has no address of its own.
            let page = off / PAGE_BYTES;
            if b.own_bit(page) {
                // A refused move can leave a previously counted page detached.
                if b.shown_bit(page) {
                    if !self.show(b.eng, v, (page, 1)) {
                        return Touch::Short;
                    }
                } else if self.expose(off, 1).is_none() {
                    return Touch::Short;
                }
                return Touch::Mapped;
            }
            return Touch::Outside;
        }
        if b.area_end(at).is_none() {
            return Touch::Outside;
        }
        if let Some(&page) = b.lent.get(&v) {
            if !self.show(b.eng, v, (host_index(page), 1)) {
                return Touch::Short;
            }
        } else if self.lend(v).is_none() {
            return Touch::Short;
        }
        Touch::Mapped
    }
    pub(super) fn far_read(&self, addr: u64, out: &mut [u8]) -> Option<()> {
        let b = self.book.as_ref()?;
        if !b.covers(addr, addr.checked_add(byte_count(out.len()))?) {
            return None;
        }
        let mut done = 0usize;
        while done < out.len() {
            let at = addr.saturating_add(byte_count(done));
            let within = within_page(at);
            let part = out.get_mut(done..done.saturating_add(PAGE_BYTES).saturating_sub(within).min(out.len()))?;
            if let Some(shared) = self.share_read(at, part) {
                shared?;
                done = done.saturating_add(part.len());
                continue;
            }
            match b.lent.get(&(at / PAGE)).filter(|&&p| u64::from(p) < self.size / PAGE) {
                // The page lies in the block and the part ends inside the page.
                Some(&p) => self.read_block(host_index(p).saturating_mul(PAGE_BYTES).saturating_add(within), part),
                None => part.fill(0),
            }
            done = done.saturating_add(part.len());
        }
        Some(())
    }
    pub(super) fn reserve_lazy(&mut self, addr: u64, n: u64) -> Option<()> {
        let b = self.book.as_ref()?;
        let last = addr.checked_add(n.checked_sub(1)?)?;
        let missing = (addr / PAGE..=last / PAGE).filter(|v| !b.lent.contains_key(v) && !self.is_shared(v.saturating_mul(PAGE))).count();
        if byte_count(missing) > b.free {
            self.book.as_mut()?.short = true;
            return None;
        }
        Some(())
    }
    // Copies data to a range of the lazy areas. Its pages get memory first, all of them or (None, short) none. With sparse, zeros for a page
    // without memory are left out: the page reads as zeros already.
    pub(super) fn far_write(&mut self, addr: u64, data: &[u8], mode: WriteMode) -> Option<()> {
        if data.is_empty() {
            return Some(());
        }
        let b = self.book.as_ref()?;
        if !b.covers(addr, addr.checked_add(byte_count(data.len()))?) {
            return None;
        }
        if mode == WriteMode::Full {
            self.reserve_lazy(addr, byte_count(data.len()))?;
        }
        let mut done = 0usize;
        while done < data.len() {
            let at = addr.saturating_add(byte_count(done));
            let within = within_page(at);
            let part = data.get(done..done.saturating_add(PAGE_BYTES).saturating_sub(within).min(data.len()))?;
            done = done.saturating_add(part.len());
            if let Some(shared) = self.share_write(at, part, mode) {
                shared?;
                continue;
            }
            let page = match self.book.as_ref()?.lent.get(&(at / PAGE)) {
                Some(&p) => p,
                None if mode == WriteMode::Sparse && part.iter().all(|&x| x == 0) => continue,
                None => self.lend(at / PAGE)?,
            };
            if u64::from(page) < self.size / PAGE {
                // The page lies in the block and the part ends inside the page.
                self.write_block(host_index(page).saturating_mul(PAGE_BYTES).saturating_add(within), part)?;
            }
        }
        Some(())
    }
    // Where the n bytes at addr of the lazy areas lie in the block, when all their pages have memory and are neighbours there, in order.
    pub(in crate::guest) fn far_run(&self, addr: u64, n: u64) -> Option<*mut u8> {
        let b = self.book.as_ref()?;
        let last = addr.checked_add(n.checked_sub(1)?)?;
        let first = *b.lent.get(&(addr / PAGE))?;
        for (i, v) in (addr / PAGE..=last / PAGE).enumerate() {
            if host_index(*b.lent.get(&v)?) != host_index(first).saturating_add(i) {
                return None;
            }
        }
        let off = u64::from(first).saturating_mul(PAGE).checked_add(addr % PAGE)?;
        if off.checked_add(n)? > self.size {
            return None;
        }
        let off = usize::try_from(off).ok()?;
        self.pointer(off).filter(|_| self.part_len(off, host_index(n)) == host_index(n))
    }

    // A new lazy area of len bytes, first fit from the top. None if the address space has no room.
    #[cfg(all(test, feature = "aarch32"))]
    pub fn lazy_place(&mut self, len: u64) -> Option<u64> {
        let at = self.lazy_gap(len)?;
        self.book.as_mut()?.insert(at, at.checked_add(len)?);
        Some(at)
    }
    // Where a new lazy area of len bytes can begin, first fit from the top. None if the address space has no room.
    pub fn lazy_gap(&self, len: u64) -> Option<u64> {
        self.lazy_gap_below(len, u64::MAX)
    }
    // The highest such place that ends at or below limit.
    pub fn lazy_gap_below(&self, len: u64, limit: u64) -> Option<u64> {
        let floor = self.lazy_lo();
        let b = self.book.as_ref()?;
        if len == 0 || !len.is_multiple_of(PAGE) || b.areas.len() >= MAX_AREAS {
            return None;
        }
        let mut hi = crate::arm_only!(b.lazy_hi(), LAZY_HI);
        for i in (0..=b.areas.len()).rev() {
            let below = if i > 0 { b.areas.get(i.saturating_sub(1))?.1.max(floor) } else { floor };
            let top = hi.min(limit);
            if top >= below && top.saturating_sub(below) >= len {
                return Some(top.saturating_sub(len));
            }
            hi = b.areas.get(i.checked_sub(1)?)?.0;
        }
        None
    }
    // Whether [addr, end) lies where lazy areas can be.
    pub fn lazy_range(&self, addr: u64, end: u64) -> bool {
        self.book.is_some() && addr >= self.lazy_lo() && addr < end && end <= self.lazy_hi()
    }
    // Whether [addr, end) lies wholly inside the lazy areas.
    pub fn lazy_covers(&self, addr: u64, end: u64) -> bool {
        self.book.as_ref().is_some_and(|b| b.covers(addr, end))
    }
    // Whether no lazy area holds a page of [addr, end).
    pub fn lazy_vacant(&self, addr: u64, end: u64) -> bool {
        self.book.as_ref().is_some_and(|b| b.vacant(addr, end))
    }
    // Makes [addr, end) a lazy area whose pages have no memory, in place of what the lazy areas held there. False if it does not lie where lazy
    // areas can be, or the process has MAX_AREAS of them.
    pub fn lazy_map(&mut self, addr: u64, end: u64) -> bool {
        if !self.lazy_range(addr, end) || !(addr | end).is_multiple_of(PAGE) || self.book.as_ref().is_some_and(|b| b.areas.len() >= MAX_AREAS) {
            return false;
        }
        if !self.lazy_vacant(addr, end) && !self.lazy_unmap(addr, end) {
            return false;
        }
        if let Some(b) = self.book.as_mut() {
            b.insert(addr, end);
        }
        true
    }
    // The pages of [addr, end) give their memory back and read as zeros again. The areas stay.
    pub fn lazy_drop(&mut self, addr: u64, end: u64) -> bool {
        let Some(b) = self.book.as_ref() else { return false };
        let gone: Vec<(u64, u32)> = b.lent.range(addr / PAGE..end.div_ceil(PAGE)).map(|(&v, &p)| (v, p)).collect();
        // Do not return a page to the pool while the engine can still reach it.
        if let (Some(first), Some(last)) = (gone.first(), gone.last()) {
            if !Self::hide(b.eng, first.0.saturating_mul(PAGE), last.0.saturating_sub(first.0).saturating_add(1).saturating_mul(PAGE)) {
                if let Some(fr) = self.frames.as_ref() {
                    fr.h.state().source.fail("page source: the page map of the core has no memory for a page");
                }
                return false;
            }
        }
        if self.frames.is_some() {
            for &(_, page) in &gone {
                self.fr_wipe(host_index(page));
            }
        }
        let Some(b) = self.book.as_mut() else { return false };
        for &(v, page) in &gone {
            b.lent.remove(&v);
            b.owner.remove(&page);
            b.set(host_index(page), Bit::Clear);
            b.free = b.free.saturating_add(1);
        }
        true
    }
    // Whether taking [addr, end) out would cut an area in two with more than MAX_AREAS of them, when the process first gets extra more.
    pub fn lazy_split_refused(&self, addr: u64, end: u64, extra: usize) -> bool {
        self.book.as_ref().is_some_and(|b| b.areas.len().saturating_add(extra) >= MAX_AREAS && b.areas.iter().any(|a| a.0 < addr && end < a.1))
    }
    // Takes [addr, end) out of the lazy areas, with the memory of its pages. False, and nothing changed, if that would cut an area in two when
    // the process has MAX_AREAS of them.
    pub fn lazy_unmap(&mut self, addr: u64, end: u64) -> bool {
        if self.lazy_split_refused(addr, end, 0) || !self.unshare(addr, end) {
            return false;
        }
        if !self.lazy_drop(addr, end) {
            return false;
        }
        self.unguard(addr, end);
        if let Some(b) = self.book.as_mut().filter(|b| !b.vacant(addr, end)) {
            b.areas = crate::mm::cut(&b.areas, addr, end);
        }
        true
    }
    // The pages of the lazy range [from, from + n) become the pages of [to, to + n), which have none: the memory moves and no byte is copied. The
    // areas are the caller's to change. False if the page map refused.
    pub fn lazy_move(&mut self, from: u64, to: u64, n: u64) -> bool {
        self.guard_copy(from, from.saturating_add(n), to);
        if !self.share_move(from, to, n) {
            return false;
        }
        let Some(b) = self.book.as_mut() else { return false };
        let Some(end) = from.checked_add(n) else { return false };
        let moved: Vec<(u64, u32)> = b.lent.range(from / PAGE..end.div_ceil(PAGE)).map(|(&v, &p)| (v, p)).collect();
        let eng = b.eng;
        // A refused unmap leaves the pages on the page map at the old addresses: shown at the new ones too, a frame would have two, and the unmap
        // of the new range would free it under the old. Nothing has moved, and the caller stops the run.
        if let (Some(first), Some(last)) = (moved.first(), moved.last()) {
            if !Self::hide(eng, first.0.saturating_mul(PAGE), last.0.saturating_sub(first.0).saturating_add(1).saturating_mul(PAGE)) {
                return false;
            }
        }
        for &(v, _) in &moved {
            b.lent.remove(&v);
        }
        let mut ok = true;
        for &(v, page) in &moved {
            let w = v.saturating_sub(from / PAGE).saturating_add(to / PAGE);
            ok &= match self.frames.as_ref() {
                // A page without a frame is on no page map, at the old address or at the new one.
                Some(fr) => {
                    let frame = fr.at(host_index(page), Place::Lent);
                    frame.is_null() || Self::show_frame(eng, w, self.shown_prot(w.saturating_mul(PAGE)), frame)
                }
                None => self.show(eng, w, (host_index(page), 1)),
            };
            let Some(b) = self.book.as_mut() else { return false };
            b.lent.insert(w, page);
            b.owner.insert(page, w);
        }
        ok
    }
}
