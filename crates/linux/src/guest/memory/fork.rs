use super::*;
impl GuestMem {
    // The pages themselves belong to the child's block. Its ever bitmap starts as a copy of used.
    pub(crate) fn fork_bytes(&self) -> u64 {
        use crate::proc::tree_bytes;
        use core::mem::{size_of, size_of_val};

        let Some(b) = &self.book else { return 0 };
        let bytes = [
            size_of_val(b.areas.as_slice()),
            size_of_val(self.guarded_ranges()),
            size_of_val(b.used.0.as_slice()).saturating_mul(2),
            size_of_val(b.own.0.as_slice()),
            if b.record { size_of_val(b.shown.0.as_slice()) } else { 0 },
            b.shares.iter().count().saturating_mul(size_of::<(u64, crate::shared::Share)>()),
        ]
        .into_iter()
        .map(byte_count)
        .fold(0, u64::saturating_add);
        let backing = if let Some(fr) = self.frames.as_ref() {
            byte_count(size_of_val(fr.stored.as_slice())).saturating_add(tree_bytes::<(u32, usize)>(fr.far.borrow().len()))
        } else {
            tree_bytes::<(usize, *mut u8)>(self.pieces.len())
        };
        bytes.saturating_add(backing).saturating_add(tree_bytes::<(u64, u32)>(b.lent.len())).saturating_add(tree_bytes::<(u32, u64)>(b.owner.len()))
    }

    fn copy_block(&mut self, src: &GuestMem, from: &Book) -> Option<()> {
        if src.pieced() {
            for (&off, &host) in &src.pieces {
                let start = off / PAGE_BYTES;
                let pages = src.piece(off).len() / PAGE_BYTES;
                for i in 0..pages {
                    if from.bit(start.saturating_add(i)) {
                        self.copy_page(start.saturating_add(i), host.wrapping_add(i.saturating_mul(PAGE_BYTES)), WriteMode::Sparse)?;
                    }
                }
            }
        } else {
            for page in from.used.pages() {
                self.copy_page(page, src.host.wrapping_add(page.saturating_mul(PAGE_BYTES)), WriteMode::Sparse)?;
            }
        }
        Some(())
    }

    fn show_child(&mut self, from: &Book, eng: *mut RawEngine) -> bool {
        // One entry of the page map for each run of pages that are neighbours in both orders.
        let mut run: Option<(u64, u32, usize)> = None;
        let mut ok = true;
        for (&v, &page) in &from.lent {
            run = match run {
                Some((v0, p0, k)) if v0.saturating_add(byte_count(k)) == v && host_index(p0).saturating_add(k) == host_index(page) => {
                    Some((v0, p0, k.saturating_add(1)))
                }
                other => {
                    if let Some((v0, p0, k)) = other {
                        ok &= self.show(eng, v0, (host_index(p0), k));
                    }
                    Some((v, page, 1))
                }
            };
        }
        if let Some((v0, p0, k)) = run {
            ok &= self.show(eng, v0, (host_index(p0), k));
        }
        // The pages of the direct region that the parent had touched are on the child's page map too.
        let mut shown: Option<(usize, usize)> = None;
        for page in from.shown.pages().map(Some).chain(core::iter::once(None)) {
            shown = match (shown, page) {
                (Some((first, k)), Some(p)) if first.saturating_add(k) == p => Some((first, k.saturating_add(1))),
                (other, next) => {
                    if let Some((first, k)) = other {
                        ok &= self.show(eng, (self.lo / PAGE).saturating_add(byte_count(first)), (first, k));
                    }
                    next.map(|p| (p, 1))
                }
            };
        }
        ok
    }
    // Makes this memory, a new one of the same size whose engine is attached, the copy of src that a fork gives the child: every page that is
    // taken or lent, with its contents, and the lazy areas. A page of zeros is not written: the new block is zero. None if the sizes differ or
    // the page map refused.
    pub fn fork_from(&mut self, src: &GuestMem) -> Option<()> {
        // Before any page is shown: showing one reads its protection here.
        if let (Some(b), Some(from)) = (self.book.as_mut(), src.book.as_ref()) {
            b.guards = from.guards.clone();
        }
        if self.frames.is_some() || src.frames.is_some() {
            return self.fr_fork_from(src);
        }
        let from = src.book.as_ref()?;
        if self.size != src.size || self.book.as_ref()?.free != self.size / PAGE {
            return None;
        }
        self.copy_block(src, from)?;
        let b = self.book.as_mut()?;
        let eng = b.eng;
        b.used = from.used.clone();
        b.own = from.own.clone();
        for (i, word) in from.used.words() {
            b.ever.update(i, |w| *w |= word);
        }
        (b.free, b.first, b.short, b.fresh) = (from.free, from.first, false, false);
        b.count();
        b.lent = from.lent.clone();
        b.owner = from.owner.clone();
        b.areas = from.areas.clone();
        if b.record {
            b.shown = from.shown.clone();
            b.shown_pages = from.shown_pages;
            b.peak_held = from.peak_held;
            b.count();
        }
        let ok = self.show_child(from, eng);
        self.share_fork(src);
        ok.then_some(())
    }
}
impl GuestMem {
    // fork_from in the frame form: the books of src, a frame of its own with a copy for every page src has a frame for, and for the pages
    // src has in the source the same block and page numbers. The cost follows the frames and the size of the tables, not what is stored.
    fn fr_fork_from(&mut self, src: &GuestMem) -> Option<()> {
        let (from, sf) = (src.book.as_ref()?, src.frames.as_ref()?);
        if self.size != src.size || self.book.as_ref()?.free != self.size / PAGE {
            return None;
        }
        let b = self.book.as_mut()?;
        b.used = from.used.clone();
        b.own = from.own.clone();
        for (i, word) in from.used.words() {
            b.ever.update(i, |w| *w |= word);
        }
        (b.free, b.first, b.short, b.fresh) = (from.free, from.first, false, false);
        b.count();
        b.lent = from.lent.clone();
        b.owner = from.owner.clone();
        b.areas = from.areas.clone();
        let fr = self.frames.as_mut()?;
        let h = fr.h;
        let st = &h.state().source;
        fr.block = sf.block;
        fr.stored = sf.stored.clone();
        // A page src has written out is in its block, which src writes over when it writes the page out again: the child takes a copy of
        // its own (below), so here it is not in the source.
        for (s, &w) in fr.stored.iter_mut().zip(&sf.written) {
            *s &= !w;
        }
        // Every stored page counts as in the source until its copy is resident, so that the counts are right wherever this ends.
        st.remembered(fr.stored.iter().map(|w| u64::from(w.count_ones())).sum());
        self.copy_resident(src)?;
        self.copy_swapped(src)?;
        self.share_fork(src);
        Some(())
    }
    #[allow(unsafe_code)]
    fn duplicate_frame(st: &crate::source::State, frame: *mut u8) -> Option<*mut u8> {
        let mine = new_frame(Init::Overwrite);
        if mine.is_null() {
            st.fail_memory("page source: no memory for a frame");
            return None;
        }
        // Two frames of the pool, 4096 bytes each.
        unsafe { core::ptr::copy_nonoverlapping(frame.cast_const(), mine, PAGE_BYTES) };
        Some(mine)
    }

    #[allow(unsafe_code)]
    fn copy_resident(&mut self, src: &GuestMem) -> Option<()> {
        let (from, sf) = (src.book.as_ref()?, src.frames.as_ref()?);
        let (b, fr) = (self.book.as_mut()?, self.frames.as_mut()?);
        let eng = b.eng;
        let h = fr.h;
        let st = &h.state().source;
        for page in from.ever.pages() {
            let word = sf.table.get(page)?.load(Ordering::Acquire);
            if bare(word).is_null() {
                continue;
            }
            // A copy of a clean frame holds what the source gives too, and is clean, unless the source gives it from the block of src.
            let mine = Self::duplicate_frame(st, bare(word))?;
            let clean = if sf.written(page) { 0 } else { word.addr() & CLEAN };
            fr.table.get(page)?.store(mine.map_addr(|a| a | clean), Ordering::Release);
            b.ever.set(page, Bit::Set);
            st.framed(if fr.stored(page) { Storage::Stored } else { Storage::Private });
        }
        let theirs = sf.far.try_borrow().ok()?;
        for (&page, &frame) in theirs.iter() {
            let mine = Self::duplicate_frame(st, core::ptr::with_exposed_provenance_mut::<u8>(frame))?;
            let shown = from.owner.get(&page).is_some_and(|&v| Self::show_frame(eng, v, src.shown_prot(v.saturating_mul(PAGE)), mine));
            if !shown {
                unsafe { pool::put(mine) };
                return None;
            }
            fr.far.get_mut().insert(page, mine.expose_provenance());
            st.framed(if fr.stored(host_index(page)) { Storage::Stored } else { Storage::Private });
        }
        Some(())
    }
    fn copy_swapped(&mut self, src: &GuestMem) -> Option<()> {
        let sf = src.frames.as_ref()?;
        let h = self.frames.as_ref()?.h;
        let st = &h.state().source;
        // The pages src has written out and has no frame for: each is read from the block of src and written to the block of the child,
        // or, if that write fails, given to the child in a frame. The cost follows the pages written out.
        let mut buf: Option<Vec<u64>> = None;
        let mut done = Some(());
        for (i, &w) in sf.written.iter().enumerate() {
            let mut w = w;
            while w != 0 && done.is_some() {
                let page = i.saturating_mul(64).saturating_add(host_index(w.trailing_zeros()));
                w &= w.saturating_sub(1);
                if !sf.any(page).is_null() {
                    continue;
                }
                let buf = buf.get_or_insert_with(|| st.take_buffer());
                done = self.copy_swapped_page(src, page, buf);
            }
        }
        if let Some(buf) = buf {
            st.give_buffer(buf);
        }
        done
    }
    #[allow(unsafe_code)]
    fn copy_swapped_page(&mut self, src: &GuestMem, page: usize, buf: &mut [u64]) -> Option<()> {
        let (from, sf) = (src.book.as_ref()?, src.frames.as_ref()?);
        let eng = self.book.as_ref()?.eng;
        let fr = self.frames.as_mut()?;
        let h = fr.h;
        let st = &h.state().source;
        if !st.bring(sf.key(page), page_number(page), PageBatch::staging(buf, 1)?) {
            return None;
        }
        if fr.swap.is_none() {
            fr.swap = st.take_swap_block();
        }
        let bytes = crate::source::staging_bytes(buf);
        let at = bytes.as_mut_ptr();
        let page_data = bytes.first_chunk::<PAGE_BYTES>()?;
        if fr.swap.is_some_and(|block| st.write_out(block, page_number(page), page_data)) && fr.mark_written(page) {
            st.remembered(1);
            st.swap_framed(Residency::Away, 1);
            return Some(());
        }
        let mine = Self::duplicate_frame(st, at)?;
        let placed = if from.own_bit(page) {
            fr.table.get(page).map(|p| p.store(mine, Ordering::Release)).is_some()
        } else {
            from.owner.get(&page_number(page)).is_some_and(|&v| Self::show_frame(eng, v, src.shown_prot(v.saturating_mul(PAGE)), mine))
                && fr.far.get_mut().insert(page_number(page), mine.expose_provenance()).is_none()
        };
        if !placed {
            unsafe { pool::put(mine) };
            return None;
        }
        st.framed(Storage::Private);
        Some(())
    }
}
