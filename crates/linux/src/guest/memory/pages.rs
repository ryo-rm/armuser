use super::*;
// A free page keeps a flat buffer from reaching both kinds of backing.
pub(super) fn lazy_floor(lo: u64, size: u64) -> u64 {
    lo.saturating_add(size).saturating_add(PAGE)
}

// The pages of the block and the lazy areas.
impl GuestMem {
    // The engine whose page map shows the pages of the lazy areas.
    pub(crate) fn attach(&mut self, eng: *mut RawEngine) {
        if let Some(b) = self.book.as_mut() {
            b.eng = eng;
        }
        self.share_alias();
    }
    pub fn lazy_lo(&self) -> u64 {
        if self.paged() {
            self.lo
        } else {
            lazy_floor(self.lo, self.size)
        }
    }
    pub fn lazy_hi(&self) -> u64 {
        crate::arm_only!(self.book.as_ref().map_or(LAZY_HI, |b| b.lazy_hi()), LAZY_HI)
    }
    // The bytes of the block that no page holds, the bytes that are held, and the most that were held at a time.
    pub fn free_bytes(&self) -> u64 {
        self.book.as_ref().map_or(0, |b| b.free.saturating_mul(PAGE))
    }
    pub fn held_bytes(&self) -> u64 {
        match self.book.as_ref().filter(|b| b.record) {
            Some(b) => b.shown_pages.saturating_add(byte_count(b.lent.len())).saturating_mul(PAGE),
            None => self.size.saturating_sub(self.free_bytes()),
        }
    }
    pub fn peak_bytes(&self) -> u64 {
        self.book.as_ref().map_or(0, |b| if b.record { b.peak_held } else { b.peak }.saturating_mul(PAGE))
    }
    // The lazy areas [first, second), sorted by address.
    pub fn lazy_areas(&self) -> Vec<(u64, u64)> {
        self.book.as_ref().map_or_else(Vec::new, |b| b.areas.clone())
    }
    pub fn lazy_bytes(&self) -> u64 {
        self.book.as_ref().map_or(0, |b| b.areas.iter().fold(0u64, |sum, a| sum.saturating_add(a.1.saturating_sub(a.0))))
    }
    // Whether a page of a lazy area needed memory and none was free, since the last call. The process that asked is to be ended.
    pub fn take_short(&mut self) -> bool {
        self.book.as_mut().is_some_and(|b| core::mem::take(&mut b.short))
    }
    // The same, without taking the mark.
    pub fn is_short(&self) -> bool {
        self.book.as_ref().is_some_and(|b| b.short)
    }
    // The page at addr, a multiple of 4096, for a core file (dump.rs): Ok(true) with its bytes in out, Ok(false) for a page that reads as zeros
    // (it has no memory, or is no memory of the guest), Err with an ARMU_ERR_* code when the page source does not give a page it holds. A page
    // in the source is read into out and gets no frame: the core of a run that keeps little resident stays so.
    #[allow(unsafe_code)]
    pub fn dump_page(&self, addr: u64, out: &mut [u8]) -> Result<bool, i32> {
        if out.len() != PAGE_BYTES || !addr.is_multiple_of(PAGE) {
            return Err(armuser_core::ffi::ARMU_ERR_ARG);
        }
        let Some(fr) = self.frames.as_ref() else { return Ok(self.read_raw(addr, out).is_some()) };
        if let Some(shared) = self.share_read(addr, out) {
            return Ok(shared.is_some());
        }
        if self.fr_check(addr, PAGE).is_none() {
            return Ok(false);
        }
        let Some((page, own)) = self.fr_slot(addr / PAGE) else { return Ok(false) };
        let have = fr.at(page, own);
        if !have.is_null() {
            // A frame is a page, and out has the length of one.
            unsafe { core::ptr::copy_nonoverlapping(have, out.as_mut_ptr(), PAGE_BYTES) };
            return Ok(true);
        }
        if !fr.stored(page) {
            return Ok(false);
        }
        match fr.h.state().source.peek(fr.key(page), page_number(page), out) {
            ARMU_OK => Ok(true),
            crate::fetch::ARMU_HOST_FETCH_FIRST => Err(armuser_core::ffi::ARMU_ERR_UNIMPL),
            _ => Err(armuser_core::ffi::ARMU_ERR_HOST),
        }
    }
    // Which of the pages from addr on have memory, a byte of 1 or 0 for each page of out: in the direct region a page that a mapping has taken
    // (a reservation that mprotect has not opened holds none, and neither does a page that a lazy area borrowed), or with recording one that was
    // touched; in a lazy area a page that was touched. Direct padding past EOF occupies memory but has no resident file page. The cost follows
    // the length of out and the pages that have memory, not the size of a lazy area: its touched pages are found in order.
    pub fn resident_into(&self, addr: u64, out: &mut [u8]) {
        out.fill(0);
        let Some(b) = self.book.as_ref() else { return };
        let first = addr / PAGE;
        if addr >= self.lazy_lo() {
            let shared = self.shared_residents(addr, addr.saturating_add(byte_count(out.len()).saturating_mul(PAGE)));
            let lent = b.lent.range(first..first.saturating_add(byte_count(out.len()))).map(|(&v, _)| v);
            for v in lent.chain(shared) {
                if let Some(x) = usize::try_from(v.saturating_sub(first)).ok().and_then(|i| out.get_mut(i)) {
                    *x = 1;
                }
            }
            return;
        }
        let bits = if b.record { &b.shown } else { &b.own };
        for (i, x) in out.iter_mut().enumerate() {
            let Some(off) = byte_count(i).checked_mul(PAGE).and_then(|d| addr.checked_add(d)).and_then(|a| self.offset(a, 1)) else { continue };
            let page = off / PAGE_BYTES;
            *x = u8::from(bits.bit(page) && self.beyond_until(self.lo.saturating_add(byte_count(off))).is_none());
        }
    }

    // The pages [first, last) of the block that [addr, addr + n) names, for whole pages inside the region.
    pub(super) fn span_pages(&self, addr: u64, n: u64) -> Option<(usize, usize)> {
        let off = self.offset(addr, n)?;
        if !byte_count(off).is_multiple_of(PAGE) || !n.is_multiple_of(PAGE) {
            return None;
        }
        Some((off / PAGE_BYTES, (off / PAGE_BYTES).saturating_add(usize::try_from(n / PAGE).ok()?)))
    }
    // Makes a page of the block zero. It is read first and written only if it holds something: a page that was never written stays a page the host
    // does not hold.
    pub(super) fn wipe(&mut self, page: usize) {
        if byte_count(page) >= self.size / PAGE {
            return;
        }
        // A page without a frame that is not in the source reads as zeros.
        if self.frames.is_some() {
            return self.fr_wipe(page);
        }
        if let Some(at) = self.pointer(page.saturating_mul(PAGE_BYTES)) {
            Self::wipe_host(at);
        }
    }

    // Every caller holds the aligned page in its process until the wipe ends.
    #[allow(unsafe_code)]
    pub(super) fn wipe_host(at: *mut u8) {
        unsafe {
            // On the Emscripten heap the allocator already touched the whole piece.
            if EM_HEAP || !zero_page(at) {
                at.write_bytes(0, PAGE_BYTES);
            }
        }
    }
    // The source is a full page of this or another block. The destination is a
    // different page.
    #[allow(unsafe_code)]
    pub(super) fn copy_page(&mut self, to: usize, src: *const u8, zeros: WriteMode) -> Option<()> {
        if zeros == WriteMode::Sparse && unsafe { zero_page(src) } {
            return Some(());
        }
        let d = self.materialize(to.saturating_mul(PAGE_BYTES))?;
        unsafe { core::ptr::copy_nonoverlapping(src, d, PAGE_BYTES) };
        Some(())
    }

    pub(super) fn show(&mut self, eng: *mut RawEngine, v: u64, run: (usize, usize)) -> bool {
        self.show_for((eng, v), run, PieceUse::Access)
    }

    pub(super) fn show_for(&mut self, (eng, v): (*mut RawEngine, u64), (page, pages): (usize, usize), mut usage: PieceUse<'_>) -> bool {
        if eng.is_null() || byte_count(page).saturating_add(byte_count(pages)) > self.size / PAGE {
            return false;
        }
        let mut off = page.saturating_mul(PAGE_BYTES);
        let mut addr = v.saturating_mul(PAGE);
        let mut left = pages.saturating_mul(PAGE_BYTES);
        while left != 0 {
            let (prot, until) = self.shown_run(addr);
            let k = self.part_len(off, left).min(usize::try_from(until.saturating_sub(addr)).unwrap_or(usize::MAX));
            let Some(host) = self.materialize_for(off, &mut usage) else { return false };
            if !Self::map_host(eng, (addr, byte_count(k)), prot, host) {
                return false;
            }
            addr = addr.saturating_add(byte_count(k));
            off = off.saturating_add(k);
            left = left.saturating_sub(k);
        }
        true
    }
    #[allow(unsafe_code)]
    // Whether the range is off the page map. The core builds a new layout for an unmap and can refuse it for want of memory: a frame must be
    // freed only after a true, or the page map would name a frame that another page or process then owns.
    pub(in crate::guest) fn hide(eng: *mut RawEngine, addr: u64, n: u64) -> bool {
        if !eng.is_null() && n != 0 && refused::take(&refused::UNMAPS) {
            return false;
        }
        if !eng.is_null() && n != 0 {
            return unsafe { armuser_core::ffi::armu_mem_unmap(eng, addr, n) } == ARMU_OK;
        }
        true
    }
    // Stops the run by name: a frame stays allocated because the page map of the core still names it.
    pub(super) fn fail_unmap(&self) {
        if let Some(fr) = self.frames.as_ref() {
            fr.h.state().source.fail("page source: the page map of the core has no memory for a page");
        }
    }

    // Whether a page of [addr, addr + n) belongs to a mapping of the direct region: it is taken, and not lent to a lazy area. The other pages of the
    // range are free, or lent, and hold what another owner put there, so nothing may read or write them as the range's own. A range that is not
    // whole pages of the region counts as taken.
    pub fn any_taken(&self, addr: u64, n: u64) -> bool {
        let (Some((first, last)), Some(b)) = (self.span_pages(addr, n), self.book.as_ref()) else { return true };
        (first..last).any(|p| b.own_bit(p))
    }
    // Makes the pages of [addr, addr + n) that a mapping of the direct region has taken zero. A page nobody has taken is left alone: a lazy area
    // may hold it. A range that is not whole pages of the region is set to zero as fill does.
    pub fn wipe_taken(&mut self, addr: u64, n: u64) -> Option<()> {
        let (Some((first, last)), Some(_)) = (self.span_pages(addr, n), self.book.as_ref()) else { return self.fill(addr, n, 0) };
        for page in first..last {
            if self.book.as_ref().is_some_and(|b| b.own_bit(page)) {
                self.wipe(page);
            }
        }
        Some(())
    }
    // Only ordinary growth of a flat mapping copies bytes. An unopened reservation has no contents.
    pub fn copy_direct(&mut self, to: u64, from: u64, n: u64) -> Option<()> {
        let (first, last) = self.span_pages(from, n)?;
        let mut page = [0u8; PAGE_BYTES];
        for i in first..last {
            if !self.book.as_ref()?.own_bit(i) {
                continue;
            }
            let delta = byte_count(i.saturating_sub(first)).saturating_mul(PAGE);
            self.read_backing(from.checked_add(delta)?, &mut page)?;
            if page.iter().any(|&x| x != 0) {
                self.write(to.checked_add(delta)?, &page)?;
            }
        }
        Some(())
    }
}
