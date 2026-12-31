use super::*;
impl GuestMem {
    fn library_end(&self) -> usize {
        let size = host_index(self.size);
        size.saturating_sub(host_index(crate::default_stack_limit(self.size))) & !(PIECE_BYTES - 1)
    }

    pub(super) fn piece(&self, off: usize) -> core::ops::Range<usize> {
        let end = self.library_end();
        let libraries = end.saturating_sub(LIBRARY_WINDOW)..end;
        if libraries.contains(&off) {
            libraries
        } else {
            let start = off & !(PIECE_BYTES - 1);
            start..start.saturating_add(PIECE_BYTES).min(host_index(self.size))
        }
    }

    pub(super) fn part_len(&self, off: usize, len: usize) -> usize {
        if self.pieced() {
            len.min(self.piece(off).end.saturating_sub(off))
        } else {
            len
        }
    }

    pub(super) fn pointer(&self, off: usize) -> Option<*mut u8> {
        if self.pieced() {
            let start = self.piece(off).start;
            self.pieces.get(&start).map(|p| p.wrapping_add(off.saturating_sub(start)))
        } else {
            Some(self.host.wrapping_add(off))
        }
    }

    pub(in crate::guest) fn materialize(&mut self, off: usize) -> Option<*mut u8> {
        self.materialize_for(off, &mut PieceUse::Access)
    }

    pub(super) fn materialize_for(&mut self, off: usize, usage: &mut PieceUse<'_>) -> Option<*mut u8> {
        self.pointer(off).or_else(|| self.allocate_piece(off, usage))
    }

    pub(super) fn allocate_piece(&mut self, off: usize, usage: &mut PieceUse<'_>) -> Option<*mut u8> {
        match usage {
            PieceUse::Access => {
                let host = self.try_allocate_piece(off);
                if host.is_none() {
                    self.book.as_mut()?.short = true;
                }
                host
            }
            // A refused switch returns ENOMEM to the mapping call. No guest access failed.
            PieceUse::Switch(added) => {
                added.try_reserve(1).ok()?;
                let host = self.try_allocate_piece(off)?;
                added.push(self.piece(off).start);
                Some(host)
            }
        }
    }

    #[allow(unsafe_code)]
    fn try_allocate_piece(&mut self, off: usize) -> Option<*mut u8> {
        let b = self.book.as_ref()?;
        let piece = self.piece(off);
        // SAFETY: a piece spans whole pages. It stays private until mapped or published.
        let p = unsafe { blocks::get(piece.len()) };
        if p.is_null() {
            return None;
        }
        if !b.record && !b.paged && self.piece_frames.is_none() {
            let addr = self.lo.saturating_add(byte_count(piece.start));
            let size = byte_count(piece.len());
            // The engine borrows the entire piece until detached. A refused mapping borrows nothing.
            let mapped = if piece.end == self.library_end() {
                unsafe { armuser_core::ffi::armu_mem_map_direct(b.eng, addr, size, p.cast(), 7) == ARMU_OK }
            } else {
                Self::map_host(b.eng, (addr, size), 7, p)
            };
            if !mapped {
                unsafe { blocks::put(p, piece.len()) };
                return None;
            }
        } else if !b.record && !b.paged {
            let first = piece.start / PAGE_BYTES;
            let count = piece.len() / PAGE_BYTES;
            let Some(frames) = self.piece_frames.as_ref().and_then(|table| table.frames().get(first..first.saturating_add(count))) else {
                unsafe { blocks::put(p, piece.len()) };
                return None;
            };
            for (i, frame) in frames.iter().enumerate().rev() {
                frame.store(p.wrapping_add(i.saturating_mul(PAGE_BYTES)), Ordering::Release);
            }
            // SAFETY: every slot in this exact range was published above, in reverse order.
            unsafe {
                armuser_core::__private::published_fixed_pieces(b.eng, self.lo.saturating_add(byte_count(piece.start)), byte_count(piece.len()))
            };
        }
        self.pieces.insert(piece.start, p);
        Some(p.wrapping_add(off.saturating_sub(piece.start)))
    }

    #[allow(unsafe_code)]
    pub(super) fn discard_pieces(&mut self, added: Vec<usize>) {
        for start in added {
            if let Some(host) = self.pieces.remove(&start) {
                // SAFETY: only the discarded engine borrowed these pieces, and it has been dropped.
                unsafe { blocks::put(host, self.piece(start).len()) };
            }
        }
    }

    #[allow(unsafe_code)]
    pub(super) fn map_host(eng: *mut RawEngine, (addr, size): (u64, u64), prot: u32, host: *mut u8) -> bool {
        // SAFETY: the owning block holds host for size bytes through the lifetime of this mapping.
        !eng.is_null() && unsafe { armuser_core::ffi::armu_mem_map(eng, addr, size, prot, host.cast()) == ARMU_OK }
    }

    pub(super) fn materialize_range(&mut self, mut off: usize, mut len: usize) -> Option<()> {
        while len != 0 {
            self.materialize(off)?;
            let part = self.part_len(off, len);
            off = off.saturating_add(part);
            len = len.saturating_sub(part);
        }
        Some(())
    }

    #[allow(unsafe_code)]
    pub(super) fn read_block(&self, mut off: usize, mut out: &mut [u8]) {
        while !out.is_empty() {
            let (part, rest) = out.split_at_mut(self.part_len(off, out.len()));
            if let Some(p) = self.pointer(off) {
                // SAFETY: the checked block range is split at piece boundaries. The host buffer is disjoint.
                unsafe { core::ptr::copy_nonoverlapping(p, part.as_mut_ptr(), part.len()) };
            } else {
                part.fill(0);
            }
            off = off.saturating_add(part.len());
            out = rest;
        }
    }

    #[allow(unsafe_code)]
    pub(super) fn write_block(&mut self, mut off: usize, mut bytes: &[u8]) -> Option<()> {
        if self.part_len(off, bytes.len()) < bytes.len() {
            self.materialize_range(off, bytes.len())?;
        }
        while !bytes.is_empty() {
            let (part, rest) = bytes.split_at(self.part_len(off, bytes.len()));
            let p = self.materialize(off)?;
            // SAFETY: this whole part belongs to the materialized piece, separate from the input.
            unsafe { core::ptr::copy_nonoverlapping(part.as_ptr(), p, part.len()) };
            off = off.saturating_add(part.len());
            bytes = rest;
        }
        Some(())
    }
    // host must point to size bytes that stay valid and are not otherwise borrowed for as long as the value is used.
    #[allow(unsafe_code)]
    #[cfg_attr(not(kani), allow(dead_code))] // the proof harnesses below make their regions with it
    pub unsafe fn new(host: *mut u8, lo: u64, size: u64) -> GuestMem {
        GuestMem { pieces: BTreeMap::new(), piece_frames: None, host, lo, size, owned: false, frames: Default::default(), book: None }
    }
    pub fn lo(&self) -> u64 {
        self.lo
    }
    pub fn size(&self) -> u64 {
        self.size
    }
    // The offset of [addr, addr + n) in the region, if it lies wholly inside. No sum wraps.
    pub(super) fn offset(&self, addr: u64, n: u64) -> Option<usize> {
        let off = addr.checked_sub(self.lo)?;
        let end = off.checked_add(n)?;
        if end > self.size {
            return None;
        }
        usize::try_from(off).ok()
    }
    pub(crate) fn paged(&self) -> bool {
        self.book.as_ref().is_some_and(|b| b.paged)
    }

    pub(super) fn direct_offset(&self, addr: u64, n: u64) -> Option<usize> {
        self.offset(addr, n).filter(|_| !self.paged())
    }

    // Whether a mapping of the direct region has taken every page of the n bytes at offset off, which lie inside the region. A region alone
    // (GuestMem::new) is memory everywhere.
    #[inline(always)]
    pub(super) fn taken(&self, off: usize, n: u64) -> Option<()> {
        let Some(b) = self.book.as_ref().filter(|_| n != 0) else { return Some(()) };
        let first = off / PAGE_BYTES;
        let count = byte_count(off % PAGE_BYTES).checked_add(n)?.div_ceil(PAGE);
        let count = usize::try_from(count).ok()?;
        (b.own_run(first, count) == count).then_some(())
    }
    // The offset of the n bytes at addr, n > 0, in the direct region when they are memory of the guest there: None for a page nobody has taken, and
    // for a range that does not lie in the region (Some(None): the lazy areas may hold it).
    #[inline(always)]
    pub(in crate::guest) fn direct(&self, addr: u64, n: u64) -> Option<Option<usize>> {
        match self.direct_offset(addr, n) {
            Some(off) => self.taken(off, n).map(|()| Some(off)),
            None => Some(None),
        }
    }
}
