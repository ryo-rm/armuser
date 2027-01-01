use super::*;
impl GuestMem {
    #[allow(unsafe_code)]
    fn with_block_buffer<R>(len: usize, use_buffer: impl FnOnce(&mut [u8]) -> R) -> R {
        let mut bytes = vec![0; len];
        let result = use_buffer(&mut bytes);
        // The embedder can observe freed bytes via linear memory. Volatile stores
        // preserve the scrub even when the allocator is inlined.
        for byte in &mut bytes {
            unsafe { core::ptr::write_volatile(byte, 0) };
        }
        result
    }

    // A host span cannot escape f. Noncontiguous pages are copied.
    pub fn with_span<R>(&self, addr: u64, n: u64, f: impl for<'a> FnOnce(GuestSpan<'a>) -> R) -> Option<R> {
        self.span(self.buffer_range(addr, n)?, f).ok()
    }
    pub(crate) fn span<R>(&self, range: ByteRange, f: impl for<'a> FnOnce(GuestSpan<'a>) -> R) -> Result<R, Errno> {
        self.checked_span(range, f).ok_or(Errno::EFAULT)
    }
    fn checked_span<R>(&self, range: ByteRange, f: impl for<'a> FnOnce(GuestSpan<'a>) -> R) -> Option<R> {
        let (addr, n) = range.parts();
        // Check the complete span before exposing a pointer to the host.
        if !self.permits(addr, n, PROT_READ) {
            return None;
        }
        let framed = crate::arm_only!(self.use_frames(addr, n, 1)?, self.frames.is_some());
        if framed {
            let (ptr, copy) = self.fr_span(addr, n)?;
            let mut copy = copy;
            let ptr = copy.as_mut().map_or(ptr, |c| c.as_mut_ptr());
            return Some(f(GuestSpan { ptr, len: range.size(), _mem: core::marker::PhantomData }));
        }
        let Some(off) = self.direct_offset(addr, n) else {
            if !self.far(addr, n.max(1)) {
                return None;
            }
            if let Some(ptr) = if n == 0 { Some(core::ptr::NonNull::<u8>::dangling().as_ptr()) } else { self.far_run(addr, n) } {
                return Some(f(GuestSpan { ptr, len: range.size(), _mem: core::marker::PhantomData }));
            }
            let mut copy = self.read_vec(addr, n)?;
            return Some(f(GuestSpan { ptr: copy.as_mut_ptr(), len: copy.len(), _mem: core::marker::PhantomData }));
        };
        self.taken(off, n)?;
        let len = range.size();
        if let Some(ptr) = self.pointer(off).filter(|_| self.part_len(off, len) == len) {
            return Some(f(GuestSpan { ptr, len, _mem: core::marker::PhantomData }));
        }
        Some(Self::with_block_buffer(len, |bytes| {
            self.read_block(off, bytes);
            f(GuestSpan { ptr: bytes.as_mut_ptr(), len, _mem: core::marker::PhantomData })
        }))
    }
    fn framed_span_mut<R>(&mut self, range: ByteRange, f: impl for<'a> FnOnce(GuestSpanMut<'a>) -> (R, u64)) -> Option<R> {
        let (addr, n) = range.parts();
        let len = range.size();
        // Inside one page the host writes the frame itself, which the page gets now. A longer range is filled in a copy that is written
        // back without the pages that are still zeros and have no frame, as for a lazy range below.
        if n != 0 && n <= PAGE.saturating_sub(addr % PAGE) && !self.is_shared(addr) {
            self.fr_check(addr, n)?;
            let frame = self.fr_need(addr / PAGE)?;
            return Some(f(GuestSpanMut { ptr: frame.wrapping_add(within_page(addr)), len, _mem: core::marker::PhantomData }).0);
        }
        let (ptr, copy) = self.fr_span(addr, n)?;
        let Some(mut copy) = copy else { return Some(f(GuestSpanMut { ptr, len, _mem: core::marker::PhantomData }).0) };
        let (r, filled) = f(GuestSpanMut { ptr: copy.as_mut_ptr(), len: copy.len(), _mem: core::marker::PhantomData });
        self.fr_write(addr, copy.get(..usize::try_from(filled).unwrap_or(usize::MAX).min(len))?, WriteMode::Sparse)?;
        Some(r)
    }
    // Commit only the prefix that f filled. Other bytes may have changed concurrently.
    // Reserve backing before passing a writable direct span to the host.
    pub fn with_span_mut<R>(&mut self, addr: u64, n: u64, f: impl for<'a> FnOnce(GuestSpanMut<'a>) -> (R, u64)) -> Option<R> {
        self.span_mut(self.buffer_range(addr, n)?, f).ok()
    }
    pub(crate) fn span_mut<R>(&mut self, range: ByteRange, f: impl for<'a> FnOnce(GuestSpanMut<'a>) -> (R, u64)) -> Result<R, Errno> {
        self.checked_span_mut(range, f).ok_or(Errno::EFAULT)
    }
    fn checked_span_mut<R>(&mut self, range: ByteRange, f: impl for<'a> FnOnce(GuestSpanMut<'a>) -> (R, u64)) -> Option<R> {
        let (addr, n) = range.parts();
        // A writable span needs write permission even when the host fills only a prefix.
        if !self.permits(addr, n, PROT_WRITE) {
            return None;
        }
        let framed = crate::arm_only!(self.use_frames(addr, n, 2)?, self.frames.is_some());
        if framed {
            return self.framed_span_mut(range, f);
        }
        let Some(off) = self.direct_offset(addr, n) else {
            if !self.far(addr, n.max(1)) {
                return None;
            }
            if let Some(ptr) = if n == 0 { Some(core::ptr::NonNull::<u8>::dangling().as_ptr()) } else { self.far_run(addr, n) } {
                return Some(f(GuestSpanMut { ptr, len: range.size(), _mem: core::marker::PhantomData }).0);
            }
            let mut copy = self.span_copy(addr, n)?;
            let (r, filled) = f(GuestSpanMut { ptr: copy.as_mut_ptr(), len: copy.len(), _mem: core::marker::PhantomData });
            filled_pieces(addr, &copy, filled, |at, piece| self.far_write(at, piece, WriteMode::Sparse))?;
            return Some(r);
        };
        self.taken(off, n)?;
        self.expose(off, n)?;
        let len = range.size();
        if self.part_len(off, len) == len {
            let ptr = if len == 0 { core::ptr::NonNull::<u8>::dangling().as_ptr() } else { self.materialize(off)? };
            return Some(f(GuestSpanMut { ptr, len, _mem: core::marker::PhantomData }).0);
        }
        self.materialize_range(off, len)?;
        Self::with_block_buffer(len, |bytes| {
            let (r, filled) = f(GuestSpanMut { ptr: bytes.as_mut_ptr(), len, _mem: core::marker::PhantomData });
            self.write_block(off, bytes.get(..host_index(filled.min(n)))?)?;
            Some(r)
        })
    }
}

// The first filled bytes of copy, a copy of the guest bytes at addr, cut where a page ends, each piece given to put with its guest address: what
// with_span_mut writes back of a copy of a range of the lazy areas.
pub(super) fn filled_pieces(addr: u64, copy: &[u8], filled: u64, mut put: impl FnMut(u64, &[u8]) -> Option<()>) -> Option<()> {
    let end = usize::try_from(filled).unwrap_or(usize::MAX).min(copy.len());
    let mut at = 0usize;
    while at < end {
        let k = host_index(PAGE.saturating_sub(addr.wrapping_add(byte_count(at)) % PAGE)).min(end.saturating_sub(at));
        put(addr.wrapping_add(byte_count(at)), copy.get(at..at.saturating_add(k))?)?;
        at = at.saturating_add(k);
    }
    Some(())
}

// A range of guest memory that was checked and that the host reads, for the length of one call of GuestMem::with_span. Only the host-call wrapper can
// turn it into a pointer.
pub struct GuestSpan<'a> {
    ptr: *mut u8,
    len: usize,
    _mem: core::marker::PhantomData<&'a GuestMem>,
}

impl GuestSpan<'_> {
    pub fn len(&self) -> usize {
        self.len
    }
    #[allow(dead_code)] // the pair of len
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    // The pointer and length for a call into the host.
    pub(crate) fn raw(&self) -> (*const u8, usize) {
        (self.ptr, self.len)
    }
    // Copies out.len() bytes from offset off of the span. None if they are not inside it.
    #[allow(unsafe_code)]
    pub fn copy_to(&self, off: usize, out: &mut [u8]) -> Option<()> {
        if off.checked_add(out.len())? > self.len {
            return None;
        }
        // SAFETY: the span remains live throughout the callback and the checked part is disjoint from the host buffer.
        unsafe { core::ptr::copy_nonoverlapping(self.ptr.add(off), out.as_mut_ptr(), out.len()) };
        Some(())
    }
}

// A range of guest memory that was checked and that the host fills, for the length of one call of GuestMem::with_span_mut.
pub struct GuestSpanMut<'a> {
    ptr: *mut u8,
    len: usize,
    _mem: core::marker::PhantomData<&'a mut GuestMem>,
}

impl GuestSpanMut<'_> {
    pub fn len(&self) -> usize {
        self.len
    }
    #[allow(dead_code)] // the pair of len
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    pub(crate) fn raw(&self) -> (*mut u8, usize) {
        (self.ptr, self.len)
    }
    // Copies data to offset off of the span. None if it does not fit.
    #[allow(unsafe_code)]
    pub fn copy_from(&self, off: usize, data: &[u8]) -> Option<()> {
        if off.checked_add(data.len())? > self.len {
            return None;
        }
        // SAFETY: the span remains live throughout the callback and the checked part is disjoint from the host buffer.
        unsafe { core::ptr::copy_nonoverlapping(data.as_ptr(), self.ptr.add(off), data.len()) };
        Some(())
    }
}
