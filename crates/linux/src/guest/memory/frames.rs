use super::*;
impl Frames {
    pub(super) fn stored(&self, page: usize) -> bool {
        self.stored.get(page / 64).is_some_and(|w| w >> (page % 64) & 1 != 0)
    }
    pub(super) fn written(&self, page: usize) -> bool {
        self.written.get(page / 64).is_some_and(|w| w >> (page % 64) & 1 != 0)
    }
    // The block the source gives a stored page from.
    pub(super) fn key(&self, page: usize) -> u32 {
        match self.swap {
            Some(swap) if self.written(page) => swap,
            _ => self.block,
        }
    }
    // The page is not in the source any more. Returns whether it was written out.
    pub(super) fn unmark(&mut self, page: usize) -> bool {
        if let Some(w) = self.stored.get_mut(page / 64) {
            *w &= !(1 << (page % 64));
        }
        let was = self.written(page);
        if let Some(w) = self.written.get_mut(page / 64) {
            *w &= !(1 << (page % 64));
        }
        was
    }
    // The page was written out to the block of the process: it is in the source under (swap, page). False if the bits have no room.
    pub(super) fn mark_written(&mut self, page: usize) -> bool {
        if self.written.is_empty() {
            if self.written.try_reserve_exact(self.stored.len()).is_err() {
                return false;
            }
            self.written.resize(self.stored.len(), 0);
        }
        match (self.stored.get_mut(page / 64), self.written.get_mut(page / 64)) {
            (Some(s), Some(w)) => {
                *s |= 1 << (page % 64);
                *w |= 1 << (page % 64);
                true
            }
            _ => false,
        }
    }
    // The frame of a page of the block, null if it has none. own says where it is kept: a taken page in the table, a lent one in far.
    pub(super) fn at(&self, page: usize, own: Place) -> *mut u8 {
        if own == Place::Direct {
            self.table.get(page).map_or(core::ptr::null_mut(), |p| bare(p.load(Ordering::Acquire)))
        } else {
            self.far
                .try_borrow()
                .ok()
                .and_then(|far| far.get(&page_number(page)).copied())
                .map_or(core::ptr::null_mut(), core::ptr::with_exposed_provenance_mut::<u8>)
        }
    }
    pub(super) fn any(&self, page: usize) -> *mut u8 {
        let own = self.at(page, Place::Direct);
        if own.is_null() {
            self.at(page, Place::Lent)
        } else {
            own
        }
    }
    // The taken page is stored to: its frame is not clean any more. No cpu runs while the layer changes the memory.
    pub(super) fn dirty(&self, page: usize) {
        if let Some(p) = self.table.get(page) {
            let frame = p.load(Ordering::Acquire);
            if frame.addr() & CLEAN != 0 {
                p.store(bare(frame), Ordering::Release);
            }
        }
    }
}

impl GuestMem {
    // A memory of frames for a new process: every page of the block free, nothing resident, nothing in the source. None if the table
    // cannot be allocated or size is not a multiple of 4 KiB.
    pub fn alloc_frames(lo: u64, size: u64, h: Host) -> Option<GuestMem> {
        let bytes = usize::try_from(size).ok().filter(|_| size.is_multiple_of(PAGE) && size != 0)?;
        let pages = bytes / PAGE_BYTES;
        if u32::try_from(pages).is_err() {
            return None;
        }
        let frames = Self::new_frames(h, 0, pages, vec![0u64; pages.div_ceil(64)])?;
        let mut book = Book::new(pages);
        book.fresh = false;
        Some(GuestMem {
            pieces: BTreeMap::new(),
            piece_frames: None,
            host: core::ptr::null_mut(),
            lo,
            size,
            owned: false,
            frames: crate::arm_only!(a32::Backing::Frames(frames), Some(frames)),
            book: Some(Box::new(book)),
        })
    }
    fn new_frames(h: Host, block: u32, pages: usize, stored: Vec<u64>) -> Option<Box<Frames>> {
        let mut table = Vec::new();
        table.try_reserve_exact(pages).ok()?;
        table.resize_with(pages, || AtomicPtr::new(core::ptr::null_mut()));
        Some(Box::new(Frames { h, block, table, far: RefCell::new(BTreeMap::new()), stored, hand: 0, written: Vec::new(), swap: None }))
    }
    pub fn framed(&self) -> bool {
        self.frames.is_some()
    }
    // Whether page `page` of the block is all zeros. The block form only.
    #[allow(unsafe_code)]
    fn is_zero(&self, page: usize) -> bool {
        if self.framed() || byte_count(page) >= self.size / PAGE {
            return true;
        }
        self.pointer(page.saturating_mul(PAGE_BYTES)).is_none_or(|p| unsafe { zero_page(p) })
    }
    // Copies page `page` of the block to out, 4096 bytes, if a mapping or a lazy area holds it, and says whether one does: a page that
    // nobody holds is given as zeros, whatever lies there. The block form only (armu_linux_block_read).
    pub(crate) fn block_page(&self, page: usize, out: &mut [u8]) -> bool {
        let held =
            !self.framed() && out.len() == PAGE_BYTES && byte_count(page) < self.size / PAGE && self.book.as_ref().is_some_and(|b| b.bit(page));
        if held {
            // The page lies in the block and out has its length.
            self.read_block(page.saturating_mul(PAGE_BYTES), out);
        } else {
            out.fill(0);
        }
        held
    }
    // The memory of frames that this memory, of the block form, changes into (armu_linux_set_page_source): the same region, no frame, and
    // in the source every page that holds something but zeros, under its number in this block. It has no books until adopt gives it
    // those of this memory, so a change that fails half way leaves this memory as it was. None if the allocator has no memory for the tables,
    // or the memory records first touches.
    pub(crate) fn frames_twin(&self, h: Host, block: u32) -> Option<GuestMem> {
        let b = self.book.as_ref().filter(|b| !b.record && self.frames.is_none())?;
        let pages = host_index(self.size / PAGE);
        let mut stored = Vec::new();
        stored.try_reserve_exact(pages.div_ceil(64)).ok()?;
        stored.resize(pages.div_ceil(64), 0);
        for (i, used) in b.used.words() {
            let (mut w, mut bits) = (used, 0u64);
            while w != 0 {
                let bit = host_index(w.trailing_zeros());
                // The bits past the last page name no page. A page of zeros needs no place in a store and no call of the source.
                if i.saturating_mul(64).saturating_add(bit) < pages && !self.is_zero(i.saturating_mul(64).saturating_add(bit)) {
                    bits |= 1 << bit;
                }
                w &= w.saturating_sub(1);
            }
            *stored.get_mut(i)? = bits;
        }
        let frames = Self::new_frames(h, block, pages, stored)?;
        Some(GuestMem {
            pieces: BTreeMap::new(),
            piece_frames: None,
            host: core::ptr::null_mut(),
            lo: self.lo,
            size: self.size,
            owned: false,
            frames: crate::arm_only!(a32::Backing::Frames(frames), Some(frames)),
            book: b.paged.then(|| {
                let mut book = Book::new(pages);
                book.paged = true;
                Box::new(book)
            }),
        })
    }
    // The second half of the change: this memory, made by frames_twin of old, takes the books of old, and eng is the engine that has it
    // as its frame region. old holds nothing afterwards and gives its block back when it is dropped.
    pub(crate) fn adopt(&mut self, old: &mut GuestMem, eng: *mut RawEngine) {
        self.book = old.book.take();
        if let Some(b) = self.book.as_mut() {
            b.eng = eng;
        }
        self.share_engine_gone();
        self.share_alias();
        if let Some(fr) = self.frames.as_ref() {
            let away: u64 = fr.stored.iter().map(|w| u64::from(w.count_ones())).sum();
            fr.h.state().source.remembered(away);
        }
    }
    // Nothing of the layer points at memory outside the allocator's any more: the spare blocks and the pool of frames are forgotten. For
    // the moment armu_linux_set_page_source returns (source.rs).
    #[allow(unsafe_code)]
    pub(crate) fn forget_spare() {
        unsafe { blocks::forget() };
        pool::forget();
    }

    // What a core file of armuser keeps of the books (resume.rs): the runs [address, bytes) of the direct region that are taken, and the pages of
    // the lazy areas that have a place in the block, as (page number, page of the block).
    pub(crate) fn taken_runs(&self) -> Vec<(u64, u64)> {
        let Some(b) = self.book.as_ref() else { return Vec::new() };
        let mut runs: Vec<(u64, u64)> = Vec::new();
        for page in b.own.pages() {
            let at = self.lo.saturating_add(byte_count(page).saturating_mul(PAGE));
            match runs.last_mut() {
                Some(r) if r.0.saturating_add(r.1) == at => r.1 = r.1.saturating_add(PAGE),
                _ => runs.push((at, PAGE)),
            }
        }
        runs
    }
    // A page of the block for the page number v of a lazy area, without a frame: None if none is free or v has one already.
    pub(crate) fn lend_page(&mut self, v: u64) -> Option<u32> {
        if self.frames.is_none() || self.book.as_ref()?.lent.contains_key(&v) {
            return None;
        }
        self.lend(v)
    }
    // The page of the block that the page number v of a lazy area has, if it has one.
    pub(crate) fn lent_at(&self, v: u64) -> Option<u32> {
        self.book.as_ref()?.lent.get(&v).copied()
    }
    // The page of the block of the taken page at addr of the direct region.
    pub(crate) fn taken_page(&self, addr: u64) -> Option<usize> {
        let off = self.offset(addr, 1)?;
        let page = off / PAGE_BYTES;
        self.book.as_ref().filter(|b| b.own_bit(page)).map(|_| page)
    }
    pub(crate) fn lent_pages(&self) -> Vec<(u64, u32)> {
        self.book.as_ref().map(|b| b.lent.iter().map(|(&v, &p)| (v, p)).collect()).unwrap_or_default()
    }
    // A run started from a core (resume.rs), in the frame form: the page number v of a lazy area gets the page `page` of the block, which must be
    // free, without a frame. False if v lies in no lazy area or has a place already, or the page is not free.
    pub(crate) fn restore_lent(&mut self, v: u64, page: u32) -> bool {
        let lazy = v.checked_mul(PAGE).and_then(|a| Some((a, a.checked_add(PAGE)?))).is_some_and(|(a, end)| self.lazy_covers(a, end));
        let Some(b) = self.book.as_mut().filter(|_| lazy && self.frames.is_some()) else { return false };
        if u64::from(page) >= self.size / PAGE || b.bit(host_index(page)) || b.lent.contains_key(&v) {
            return false;
        }
        b.set(host_index(page), Bit::Set);
        b.free = b.free.saturating_sub(1);
        b.count();
        b.lent.insert(v, page);
        b.owner.insert(page, v);
        true
    }
    // The same: page `page` of the block, taken or lent and without a frame, is in the source. False in the block form or for a page outside it.
    pub(crate) fn mark_stored(&mut self, page: usize) -> bool {
        let held = self.book.as_ref().is_some_and(|b| b.bit(page));
        let Some(fr) = self.frames.as_mut().filter(|_| held) else { return false };
        if !fr.at(page, Place::Direct).is_null() || !fr.at(page, Place::Lent).is_null() {
            return false;
        }
        let Some(w) = fr.stored.get_mut(page / 64) else { return false };
        if *w >> (page % 64) & 1 == 0 {
            *w |= 1 << (page % 64);
            fr.h.state().source.remembered(1);
        }
        true
    }
}
