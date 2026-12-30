use super::*;
impl GuestMem {
    // Every frame goes back to the pool and the counts of the run forget this memory (drop). Nothing is taken off a page map.
    #[allow(unsafe_code)]
    pub(super) fn fr_free_all(&mut self) {
        let (Some(fr), Some(book)) = (self.frames.as_mut(), self.book.as_ref()) else { return };
        let st = &fr.h.state().source;
        for page in book.ever.pages() {
            let Some(p) = fr.table.get_mut(page) else { continue };
            let frame = bare(*p.get_mut());
            if !frame.is_null() {
                unsafe { pool::put(frame) };
                st.unframed(if fr.stored(page) { Storage::Stored } else { Storage::Private });
                if fr.written(page) {
                    st.swap_framed(Residency::Away, 1);
                }
            }
        }
        for (page, frame) in core::mem::take(fr.far.get_mut()) {
            unsafe { pool::put(core::ptr::with_exposed_provenance_mut::<u8>(frame)) };
            st.unframed(if fr.stored(host_index(page)) { Storage::Stored } else { Storage::Private });
            if fr.written(host_index(page)) {
                st.swap_framed(Residency::Away, 1);
            }
        }
        let mut stored = 0u64;
        let mut written = 0u64;
        for (i, _) in book.ever.words() {
            stored = stored.saturating_add(fr.stored.get(i).map_or(0, |w| u64::from(w.count_ones())));
            written = written.saturating_add(fr.written.get(i).map_or(0, |w| u64::from(w.count_ones())));
        }
        st.dropped(stored);
        st.swap_framed(Residency::Resident, written);
        if let Some(block) = fr.swap.take() {
            st.give_swap_block(block);
        }
    }
    // Eviction (linux.h): takes the frames of up to `want` pages that hold what the source gives for them, going on from where the last call
    // stopped and once round the block at most, and passing over the pages for which spare(block, page) is true. A taken page is known by
    // its clean bit (Frames): one that is clean goes without a call of the source, one that is not was stored to and forgets the source. A
    // lent page is read from the source again, neighbours in one call, and compared: one that differs forgets the source, and one whose call
    // fails (ARMU_HOST_FETCH_FIRST too) stays as it is. Returns the pages evicted. No cpu of the process runs: this is called between two steps.
    pub(crate) fn evict(&mut self, want: u64, spare: &dyn Fn(u32, usize) -> bool) -> u64 {
        let (lo, pages) = (self.lo, host_index(self.size / PAGE));
        let (Some(fr), Some(b)) = (self.frames.as_mut(), self.book.as_ref()) else { return 0 };
        let h = fr.h;
        let st = &h.state().source;
        let (swap, mut buf) = (st.swapping(), None);
        let (mut page, mut seen, mut evicted) = (fr.hand.min(pages), 0usize, 0u64);
        while seen < pages && evicted < want {
            if page >= pages {
                page = 0;
            }
            let word = if swap { b.used.word(page / 64) } else { fr.stored.get(page / 64).copied().unwrap_or(0) };
            let skip = clear_prefix(word, page);
            if skip != 0 {
                let skip = skip.min(pages.saturating_sub(page));
                (page, seen) = (page.saturating_add(skip), seen.saturating_add(skip));
                continue;
            }
            let (steps, freed) = if spare(fr.key(page), page) {
                (1, 0)
            } else if swap {
                (1, u64::from(Self::swap_one(fr, b, lo, page)))
            } else if let Some(freed) = Self::evict_direct(fr, b, lo, page) {
                (1, u64::from(freed))
            } else {
                let count = fr.lent_run(page..pages, want.saturating_sub(evicted), spare);
                if count == 0 {
                    (1, 0)
                } else {
                    (count, Self::evict_lent(fr, b, (page, count), buf.get_or_insert_with(|| st.take_buffer())))
                }
            };
            page = page.saturating_add(steps);
            seen = seen.saturating_add(steps);
            evicted = evicted.saturating_add(freed);
        }
        fr.hand = page;
        if let Some(buf) = buf {
            st.give_buffer(buf);
        }
        evicted
    }
    #[allow(unsafe_code)]
    fn evict_direct(fr: &mut Frames, b: &Book, lo: u64, page: usize) -> Option<bool> {
        let h = fr.h;
        let st = &h.state().source;
        let eng = b.eng;
        let word = fr.table.get(page).map_or(core::ptr::null_mut(), |p| p.load(Ordering::Acquire));
        if !bare(word).is_null() {
            if word.addr() & CLEAN != 0 {
                if let Some(p) = fr.table.get(page) {
                    p.store(core::ptr::null_mut(), Ordering::Release);
                }
                if !eng.is_null() {
                    unsafe { armuser_core::ffi::armu_code_invalidate(eng, lo.saturating_add(byte_count(page).saturating_mul(PAGE)), PAGE) };
                }
                // The table no longer names the frame, and no cpu runs.
                unsafe { pool::put(bare(word)) };
                st.unframed(Storage::Stored);
                st.evicted(1);
                return Some(true);
            } else {
                fr.unmark(page);
                st.forgotten(Residency::Resident);
            }
            return Some(false);
        }
        None
    }
    #[allow(unsafe_code)]
    fn evict_lent(fr: &mut Frames, b: &Book, (page, k): (usize, usize), buf: &mut [u64]) -> u64 {
        let h = fr.h;
        let st = &h.state().source;
        let eng = b.eng;
        let mut evicted = 0u64;
        if PageBatch::staging(buf, k).is_some_and(|batch| st.compare(fr.block, page_number(page), batch)) {
            for i in 0..k {
                let at = page.saturating_add(i);
                let frame = fr.at(at, Place::Lent);
                // Page i of the buffer and a frame: 4096 bytes each.
                if unsafe { same_page(frame, buf.as_ptr().cast::<u8>().add(i.saturating_mul(PAGE_BYTES))) } {
                    // The frame of a lazy page leaves the page map, and its decoded code with it.
                    if let Some(&v) = b.owner.get(&page_number(at)) {
                        // Refused: the page stays resident, on the page map, with its frame.
                        if !Self::hide(eng, v.saturating_mul(PAGE), PAGE) {
                            continue;
                        }
                    }
                    fr.far.get_mut().remove(&page_number(at));
                    unsafe { pool::put(frame) };
                    st.unframed(Storage::Stored);
                    st.evicted(1);
                    evicted = evicted.saturating_add(1);
                } else {
                    fr.unmark(at);
                    st.forgotten(Residency::Resident);
                }
            }
        }
        evicted
    }
    #[allow(unsafe_code)]
    fn save_frame(fr: &mut Frames, page: usize, frame: *mut u8) -> bool {
        let h = fr.h;
        let st = &h.state().source;
        if fr.stored(page) {
            fr.unmark(page);
            st.forgotten(Residency::Resident);
        }
        // The frame is 4096 bytes of the pool, and no cpu runs.
        if !unsafe { zero_page(frame) } {
            if fr.swap.is_none() {
                fr.swap = st.take_swap_block();
            }
            let Some(block) = fr.swap else { return false };
            // SAFETY: eviction runs with the resident page pinned and all CPUs stopped.
            if !st.write_out(block, page_number(page), unsafe { &*frame.cast() }) || !fr.mark_written(page) {
                return false;
            }
            st.stored_resident();
        }
        true
    }
    // Eviction with swap (linux.h, "Swap"): the page `page` of the block loses its frame whatever it holds. A clean page that is in the
    // source goes as without swap; any other is written to the block of the process first, unless it is all zeros, which needs no place and
    // reads as zeros afterwards. Returns whether the page lost its frame: not if it has none, the write failed (counted, and the page keeps
    // its bytes) or the page map refused.
    #[allow(unsafe_code)]
    fn swap_one(fr: &mut Frames, b: &Book, lo: u64, page: usize) -> bool {
        let h = fr.h;
        let st = &h.state().source;
        let own = if b.own_bit(page) { Place::Direct } else { Place::Lent };
        let word = if own == Place::Direct {
            fr.table.get(page).map_or(core::ptr::null_mut(), |p| p.load(Ordering::Acquire))
        } else {
            core::ptr::null_mut()
        };
        let frame = if own == Place::Direct { bare(word) } else { fr.at(page, Place::Lent) };
        if frame.is_null() {
            return false;
        }
        if !(own == Place::Direct && word.addr() & CLEAN != 0 && fr.stored(page)) && !Self::save_frame(fr, page, frame) {
            return false;
        }
        if own == Place::Direct {
            if let Some(p) = fr.table.get(page) {
                p.store(core::ptr::null_mut(), Ordering::Release);
            }
            if !b.eng.is_null() {
                // mem.h: a page whose frame is taken away has its decoded code dropped before the next run.
                unsafe { armuser_core::ffi::armu_code_invalidate(b.eng, lo.saturating_add(byte_count(page).saturating_mul(PAGE)), PAGE) };
            }
        } else {
            // The frame of a lazy page leaves the page map, and its decoded code with it. Refused: the page stays resident, and if it was
            // just written out it is in the source too, as a page brought in.
            let shown = b.owner.get(&page_number(page)).is_some_and(|&v| Self::hide(b.eng, v.saturating_mul(PAGE), PAGE));
            if !shown {
                return false;
            }
            fr.far.get_mut().remove(&page_number(page));
        }
        // The table and the page map no longer name the frame.
        unsafe { pool::put(frame) };
        st.unframed(if fr.stored(page) { Storage::Stored } else { Storage::Private });
        if fr.written(page) {
            st.swap_framed(Residency::Away, 1);
        }
        st.evicted(1);
        true
    }
}

impl Frames {
    fn lent_run(&self, pages: core::ops::Range<usize>, remaining: u64, spare: &dyn Fn(u32, usize) -> bool) -> usize {
        let page = pages.start;
        let most = host_index(remaining).min(PAGE_BATCH);
        pages.take(most).take_while(|&p| self.stored(p) && !self.at(p, Place::Lent).is_null() && (p == page || !spare(self.block, p))).count()
    }
}

fn clear_prefix(word: u64, page: usize) -> usize {
    let ahead = word >> (page % 64);
    if ahead == 0 {
        64usize.saturating_sub(page % 64)
    } else {
        host_index(ahead.trailing_zeros())
    }
}
