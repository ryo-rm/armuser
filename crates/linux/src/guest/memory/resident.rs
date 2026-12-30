use super::*;
impl GuestMem {
    // The page of the block that holds the page number v (address / 4096), and whether it is a taken page of the region (else a lent
    // one). None for a page of a lazy area that has no place in the block yet. The callers have checked that v is guest memory.
    pub(super) fn fr_slot(&self, v: u64) -> Option<(usize, Place)> {
        match v.checked_mul(PAGE).and_then(|a| self.direct_offset(a, 1)) {
            Some(off) => Some((off / PAGE_BYTES, Place::Direct)),
            None => self.book.as_ref()?.lent.get(&v).map(|&p| (host_index(p), Place::Lent)),
        }
    }
    // Shows a frame at the page number v of the page map.
    #[allow(unsafe_code)]
    pub(super) fn show_frame(eng: *mut RawEngine, v: u64, prot: u32, frame: *mut u8) -> bool {
        // The frame is 4096 bytes of the pool, which outlive the engine.
        !eng.is_null()
            && unsafe { armuser_core::ffi::armu_mem_map(eng, v.saturating_mul(PAGE), PAGE, prot, frame.cast::<core::ffi::c_void>()) == ARMU_OK }
    }
    // Makes a frame that has its bytes the frame of a page that has none. None, with the run marked to stop, if the page map refused.
    #[allow(unsafe_code)]
    // clean: the source wrote the bytes, so a taken page is clean.
    fn fr_place(&self, (page, own, v): (usize, Place, u64), frame: *mut u8, state: FrameState) -> Option<*mut u8> {
        let fr = self.frames.as_ref()?;
        let st = &fr.h.state().source;
        let placed = if own == Place::Direct {
            // First the bytes, then the pointer (mem.h): the core finds the frame at its next access to the page. Frames of the pool are
            // aligned to 4096 bytes, so bit 0 is free for the clean bit.
            let word = if state == FrameState::Clean { frame.map_addr(|a| a | CLEAN) } else { frame };
            fr.table.get(page).map(|p| p.store(word, Ordering::Release)).is_some()
        } else {
            let eng = self.book.as_ref().map_or(core::ptr::null_mut(), |b| b.eng);
            match fr.far.try_borrow_mut() {
                Ok(mut far) if !far.contains_key(&page_number(page)) && Self::show_frame(eng, v, self.shown_prot(v.saturating_mul(PAGE)), frame) => {
                    far.insert(page_number(page), frame.expose_provenance());
                    true
                }
                _ => false,
            }
        };
        if !placed {
            unsafe { pool::put(frame) };
            st.fail("page source: the page map of the core has no memory for a page");
            return None;
        }
        st.framed(if fr.stored(page) { Storage::Stored } else { Storage::Private });
        if fr.written(page) {
            st.swap_framed(Residency::Resident, 1);
        }
        Some(frame)
    }
    // The frame of a page of the block, which the page gets now if it has none: with its bytes from the source, or of zeros. None, with the
    // run marked to stop (source.rs), if the source failed or the system has no memory for a frame: the layer makes up no page.
    #[allow(unsafe_code)]
    pub(super) fn fr_frame_in(&self, page: usize, own: Place, v: u64) -> Option<*mut u8> {
        let fr = self.frames.as_ref()?;
        let have = fr.at(page, own);
        if !have.is_null() {
            return Some(have);
        }
        let st = &fr.h.state().source;
        let stored = fr.stored(page);
        let frame = new_frame(if stored { Init::Overwrite } else { Init::Zero });
        if frame.is_null() {
            st.fail_memory("page source: no memory for a frame");
            return None;
        }
        // SAFETY: the freshly allocated frame is unpublished and exclusively ours until placement.
        if stored && !st.bring(fr.key(page), page_number(page), PageBatch::frame(unsafe { &mut *frame.cast() })) {
            unsafe { pool::put(frame) };
            return None;
        }
        self.fr_place((page, own, v), frame, if stored { FrameState::Clean } else { FrameState::Dirty })
    }
    // Brings in the pages of [addr, addr + n) that are in the source, neighbours of the block in one call of the source, up to
    // ARMU_PAGE_SOURCE_COUNT_MAX at a time: a buffer of a system call costs a call for sixteen pages, not sixteen. None as fr_frame_in.
    pub(super) fn fr_prefetch(&self, addr: u64, n: u64) -> Option<()> {
        let fr = self.frames.as_ref()?;
        let Some(last) = addr.checked_add(n.max(1).saturating_sub(1)) else { return Some(()) };
        if addr / PAGE == last / PAGE {
            return Some(());
        }
        const MOST: usize = PAGE_BATCH;
        let mut run: Vec<(usize, Place, u64)> = Vec::with_capacity(MOST);
        for v in (addr / PAGE..=last / PAGE).map(Some).chain(core::iter::once(None)) {
            let next = v
                .and_then(|v| self.fr_slot(v).map(|(page, own)| (page, own, v)))
                .filter(|&(page, own, _)| fr.stored(page) && fr.at(page, own).is_null());
            if next.is_some_and(|x| run.len() < MOST && run.last().is_none_or(|l| l.0.saturating_add(1) == x.0 && fr.key(l.0) == fr.key(x.0))) {
                run.extend(next);
                continue;
            }
            self.fr_bring_run(&run)?;
            run.clear();
            run.extend(next);
        }
        Some(())
    }
    // One call of the source for a run of pages that follow one another in the block, are in the source and have no frame.
    #[allow(unsafe_code)]
    pub(super) fn fr_bring_run(&self, run: &[(usize, Place, u64)]) -> Option<()> {
        let fr = self.frames.as_ref()?;
        let st = &fr.h.state().source;
        let Some(&(first, own, v)) = run.first() else { return Some(()) };
        if run.len() == 1 {
            return self.fr_frame_in(first, own, v).map(|_| ());
        }
        // The source writes the pages side by side; the frames are not side by side.
        let mut buf = st.take_buffer();
        let ok = PageBatch::staging(&mut buf, run.len()).is_some_and(|batch| st.bring(fr.key(first), page_number(first), batch));
        let mut done = ok.then_some(());
        for (i, &(page, own, v)) in run.iter().enumerate().filter(|_| ok) {
            let frame = new_frame(Init::Overwrite);
            if frame.is_null() {
                st.fail_memory("page source: no memory for a frame");
                done = None;
                break;
            }
            // Page i of the buffer, which holds ARMU_PAGE_SOURCE_COUNT_MAX pages, to a frame of the pool.
            unsafe { core::ptr::copy_nonoverlapping(buf.as_ptr().cast::<u8>().add(i.saturating_mul(PAGE_BYTES)), frame, PAGE_BYTES) };
            if self.fr_place((page, own, v), frame, FrameState::Clean).is_none() {
                done = None;
                break;
            }
        }
        st.give_buffer(buf);
        done
    }
    // Whether the n > 0 bytes at addr are memory of the guest, as read and write ask in the block form.
    pub(in crate::guest) fn fr_check(&self, addr: u64, n: u64) -> Option<()> {
        match self.direct_offset(addr, n) {
            Some(off) => self.taken(off, n),
            None => self.far(addr, n).then_some(()),
        }
    }
    // The frame of the page number v for a read: null for a page that reads as zeros, which gets no frame for being read. Err as fr_frame_in.
    pub(in crate::guest) fn fr_peek(&self, v: u64) -> Result<*mut u8, ()> {
        let (Some(fr), Some((page, own))) = (self.frames.as_ref(), self.fr_slot(v)) else { return Ok(core::ptr::null_mut()) };
        // What a step reads while it names (a string, a vector of iovec) is what it reads again when it is made again.
        if fr.stored(page) {
            fr.h.state().source.fetch.step_page(fr.key(page), page_number(page));
        }
        let have = fr.at(page, own);
        if !have.is_null() || !fr.stored(page) {
            return Ok(have);
        }
        self.fr_frame_in(page, own, v).ok_or(())
    }
    // The frame of the page number v for a write. A page of a lazy area gets its place in the block first (None, short, if none is free).
    pub(in crate::guest) fn fr_need(&mut self, v: u64) -> Option<*mut u8> {
        let (page, own) = match self.fr_slot(v) {
            Some(at) => at,
            None => (host_index(self.lend(v)?), Place::Lent),
        };
        let frame = self.fr_frame_in(page, own, v)?;
        if own == Place::Direct {
            self.frames.as_ref()?.dirty(page);
        }
        Some(frame)
    }
    // The page of the block no longer has its bytes in the source: they were thrown away, or the page is known to differ.
    pub(super) fn fr_forget(&mut self, page: usize) {
        let Some(fr) = self.frames.as_mut() else { return };
        if !fr.stored(page) {
            return;
        }
        let resident = !fr.any(page).is_null();
        let written = fr.unmark(page);
        let h = fr.h;
        h.state().source.forgotten(if resident { Residency::Resident } else { Residency::Away });
        if written && !resident {
            h.state().source.swap_framed(Residency::Resident, 1);
        }
    }
}
impl GuestMem {
    pub(super) fn touch_frame(&mut self, v: u64, at: u64) -> Touch {
        let Some(b) = self.book.as_ref() else { return Touch::Outside };
        let known = match self.direct_offset(at, 1) {
            // A page of the region that nobody has taken stays without a frame: the access is the fault of a kernel.
            Some(off) if b.own_bit(off / PAGE_BYTES) => Some((off / PAGE_BYTES, Place::Direct)),
            Some(_) => return Touch::Outside,
            None if b.area_end(at).is_none() => return Touch::Outside,
            None => b.lent.get(&v).map(|&p| (host_index(p), Place::Lent)),
        };
        let (page, own) = match known {
            Some(place) => place,
            None => match self.lend(v) {
                Some(p) => (host_index(p), Place::Lent),
                None => return Touch::Short,
            },
        };
        if let Some(fr) = self.frames.as_ref().filter(|fr| fr.stored(page)) {
            fr.h.state().source.fetch.step_page(fr.key(page), page_number(page));
        }
        let resident = self.frames.as_ref().is_some_and(|fr| !fr.at(page, own).is_null());
        let Some(frame) = self.fr_frame_in(page, own, v) else {
            // An access in two pages asks for both in one round (linux.h, "Fetch"): the walk goes on while the source only says
            // "fetch first".
            if !self.frames.as_ref().is_some_and(|fr| fr.h.state().source.fetch.wanting() && fr.h.state().source.failure().is_none()) {
                return Touch::Failed;
            }
            return Touch::Fetch;
        };
        let Some(b) = self.book.as_ref() else { return Touch::Outside };
        if own == Place::Direct && resident {
            return Touch::Outside;
        }
        if own == Place::Lent && resident && !Self::show_frame(b.eng, v, self.shown_prot(at), frame) {
            return Touch::Short;
        }
        Touch::Mapped
    }
}
