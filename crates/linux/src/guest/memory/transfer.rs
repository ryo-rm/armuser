use super::*;
impl GuestMem {
    // read in the frame form.
    pub(super) fn fr_read(&self, addr: u64, out: &mut [u8]) -> Option<()> {
        let n = u64::try_from(out.len()).ok()?;
        self.fr_check(addr, n)?;
        self.fr_prefetch(addr, n)?;
        let mut done = 0usize;
        while done < out.len() {
            let (v, within, len) = piece_of(addr, byte_count(done), n);
            let part = out.get_mut(done..done.saturating_add(len))?;
            if let Some(shared) = self.share_read(addr.saturating_add(byte_count(done)), part) {
                shared?;
                done = done.saturating_add(part.len());
                continue;
            }
            match self.input_frame(v)? {
                None => part.fill(0),
                Some(frame) => frame.read(within, part)?,
            }
            done = done.saturating_add(part.len());
        }
        Some(())
    }
    // write in the frame form. With sparse, zeros for a page that reads as zeros and has no frame are left out. A range of a lazy area gets
    // the places it needs in the block first, all of them or (None, short) none, as far_write.
    pub(super) fn fr_write(&mut self, addr: u64, data: &[u8], mode: WriteMode) -> Option<()> {
        let n = u64::try_from(data.len()).ok()?;
        if n == 0 {
            return Some(());
        }
        self.fr_check(addr, n)?;
        if mode == WriteMode::Full && self.direct_offset(addr, n).is_none() {
            self.reserve_lazy(addr, n)?;
        }
        let mut done = 0usize;
        while done < data.len() {
            let (v, within, len) = piece_of(addr, byte_count(done), n);
            let part = data.get(done..done.saturating_add(len))?;
            let at = addr.saturating_add(byte_count(done));
            done = done.saturating_add(part.len());
            if let Some(shared) = self.share_write(at, part, mode) {
                shared?;
                continue;
            }
            let (resident, stored, page) = match (self.frames.as_ref(), self.fr_slot(v)) {
                (Some(fr), Some((page, own))) => (!fr.at(page, own).is_null(), fr.stored(page), page),
                _ => (false, false, 0),
            };
            if !resident && !stored && mode == WriteMode::Sparse && part.iter().all(|&x| x == 0) {
                continue;
            }
            // A page that is written whole is not read from the source first.
            if !resident && stored && part.len() == PAGE_BYTES {
                self.fr_forget(page);
            }
            self.output_frame(v)?.write(within, part)?;
        }
        Some(())
    }
    // fill in the frame form. Zeros for a page that reads as zeros change nothing, and zeros for a whole page that is in the source throw
    // its stored bytes away without reading them.
    pub(super) fn fr_fill(&mut self, addr: u64, n: u64, byte: u8) -> Option<()> {
        self.fr_check(addr, n)?;
        let mut done = 0u64;
        while done < n {
            let (v, within, k) = piece_of(addr, done, n);
            let k = byte_count(k);
            let at = addr.saturating_add(done);
            done = done.saturating_add(k);
            if self.is_shared(at) {
                let part = [byte; PAGE_BYTES];
                self.share_write(at, part.get(..host_index(k))?, if byte == 0 { WriteMode::Sparse } else { WriteMode::Full })??;
                continue;
            }
            let (resident, stored, page) = match (self.frames.as_ref(), self.fr_slot(v)) {
                (Some(fr), Some((page, own))) => (!fr.at(page, own).is_null(), fr.stored(page), page),
                _ => (false, false, 0),
            };
            if byte == 0 && !resident {
                if stored && k == PAGE {
                    self.fr_forget(page);
                }
                if !stored || k == PAGE {
                    continue;
                }
            }
            self.output_frame(v)?.fill(within, host_index(k), byte)?;
        }
        Some(())
    }
    // What a span over [addr, addr + n) points at: the frame, for a range inside one page that has one, or else a copy of the bytes. None if
    // the range is not guest memory.
    pub(super) fn fr_span(&self, addr: u64, n: u64) -> Option<(*mut u8, Option<Vec<u8>>)> {
        if n == 0 {
            // An empty span must still start inside guest memory, as in the block form.
            return self.contains(addr, 0).then_some((core::ptr::NonNull::<u8>::dangling().as_ptr(), None));
        }
        self.fr_check(addr, n)?;
        if n <= PAGE.saturating_sub(addr % PAGE) {
            let frame = self.fr_peek(addr / PAGE).ok()?;
            if !frame.is_null() {
                return Some((frame.wrapping_add(within_page(addr)), None));
            }
        }
        let copy = self.span_copy(addr, n)?;
        Some((core::ptr::null_mut(), Some(copy)))
    }
    // The span has already checked the requested access. Staging a write needs no guest read permission.
    pub(super) fn span_copy(&self, addr: u64, n: u64) -> Option<Vec<u8>> {
        if n > self.size {
            return None;
        }
        let mut copy = vec![0; usize::try_from(n).ok()?];
        self.read_backing(addr, &mut copy)?;
        Some(copy)
    }
    // Throws the bytes of a page of the block away: its frame goes back to the pool, with the decoded code of a taken page, and it is
    // not in the source any more. The frame of a lent page must have left the page map (hide) before.
    #[allow(unsafe_code)]
    pub(super) fn fr_wipe(&mut self, page: usize) {
        let (lo, eng) = (self.lo, self.book.as_ref().map_or(core::ptr::null_mut(), |b| b.eng));
        let Some(fr) = self.frames.as_mut() else { return };
        let h = fr.h;
        let st = &h.state().source;
        let stored = fr.stored(page);
        let own = fr.table.get(page).map_or(core::ptr::null_mut(), |p| bare(p.swap(core::ptr::null_mut(), Ordering::AcqRel)));
        let far = fr.far.get_mut().remove(&page_number(page)).map_or(core::ptr::null_mut(), core::ptr::with_exposed_provenance_mut::<u8>);
        for frame in [own, far] {
            if !frame.is_null() {
                // No cpu runs while the layer changes the memory, and the table and the page map no longer name the frame.
                unsafe { pool::put(frame) };
                st.unframed(if stored { Storage::Stored } else { Storage::Private });
            }
        }
        if !own.is_null() && !eng.is_null() {
            // mem.h: a page whose frame is taken away has its decoded code dropped before the next run.
            unsafe { armuser_core::ffi::armu_code_invalidate(eng, lo.saturating_add(byte_count(page).saturating_mul(PAGE)), PAGE) };
        }
        if stored {
            if fr.unmark(page) && own.is_null() && far.is_null() {
                st.swap_framed(Residency::Resident, 1);
            }
            st.forgotten(Residency::Away);
        }
    }
    // The lent page `page` of the block, which holds the lazy page v, takes the place `to` (take). In the source the page is known by
    // the place it leaves, so it is brought in first and forgets the source. False as fr_frame_in.
    pub(super) fn fr_rename(&mut self, page: usize, to: usize, v: u64) -> bool {
        if self.frames.as_ref().is_some_and(|fr| fr.stored(page)) {
            if self.fr_frame_in(page, Place::Lent, v).is_none() {
                return false;
            }
            self.fr_forget(page);
        }
        if let Some(far) = self.frames.as_mut().map(|fr| fr.far.get_mut()) {
            if let Some(frame) = far.remove(&page_number(page)) {
                far.insert(page_number(to), frame);
            }
        }
        true
    }
}
