use super::*;
impl GuestMem {
    // The bytes of guest memory from addr on, counted up to most: 0 if addr is outside it. In the direct region they end at the first page that no
    // mapping has taken: a call that moves what fits stops there. In a lazy area they end with the area and at most BOUNCE away: a call moves
    // no more than that at a time. A lazy range whose pages have no memory goes through a copy on the heap, which a plain module never gives
    // back, so the copy is bounded here and not by what the guest asks for.
    pub fn room(&self, addr: u64, most: u64) -> u64 {
        self.extent((addr, most), BOUNCE, PROT_READ)
    }
    // The same without the cut at BOUNCE: how much memory a call may move in all, by asking room again after each piece it moves. A call that holds
    // the bytes of a piece in a copy (a memory file, a pipe, a socket) asks room; a call that goes on to the next piece asks reach for the count it
    // answers with, so that the count does not depend on where the buffer lies.
    pub fn reach(&self, addr: u64, most: u64) -> u64 {
        self.extent((addr, most), u64::MAX, PROT_READ)
    }
    // reach or reach_to_write already checked the whole prefix. Only larger
    // copies need to distinguish contiguous memory from a bounded bounce buffer.
    pub(crate) fn transfer_piece(&self, addr: u64, len: u64) -> u64 {
        if len <= BOUNCE {
            len
        } else {
            self.room(addr, len)
        }
    }
    // The same for a buffer that the call writes: the bytes end at the first page that may not be written.
    pub(crate) fn reach_to_write(&self, addr: u64, most: u64) -> u64 {
        self.extent((addr, most), u64::MAX, PROT_WRITE)
    }
    fn extent(&self, (addr, most): (u64, u64), bounce: u64, need: u8) -> u64 {
        match addr.checked_sub(self.lo) {
            Some(off) if off < self.size && !self.paged() => {
                let Some(b) = self.book.as_ref() else { return self.size.saturating_sub(off).min(most) };
                let most = self.bound(addr, addr.saturating_add(most), need).saturating_sub(addr);
                let within = off % PAGE;
                let pages = most.saturating_add(within).div_ceil(PAGE);
                let run = byte_count(b.own_run(host_index(off / PAGE), usize::try_from(pages).unwrap_or(usize::MAX)));
                let bounce = if self.frames.is_some() || self.pieced() { bounce } else { u64::MAX };
                run.saturating_mul(PAGE).saturating_sub(within).min(self.size.saturating_sub(off)).min(most).min(bounce)
            }
            _ => self
                .book
                .as_ref()
                .and_then(|b| b.area_end(addr))
                .map_or(0, |end| self.bound(addr, self.share_bound(addr, end), need).saturating_sub(addr).min(self.size).min(bounce).min(most)),
        }
    }
    // Whether [addr, addr + n) lies wholly inside guest memory. Unlike read, write and fill, an empty range must still start inside it.
    pub fn contains(&self, addr: u64, n: u64) -> bool {
        self.direct_offset(addr, n).is_some_and(|off| self.taken(off, n.max(1)).is_some()) || self.far(addr, n.max(1))
    }
    // Whether the n bytes at addr, n > 0, lie in the lazy areas.
    pub(super) fn far(&self, addr: u64, n: u64) -> bool {
        match (&self.book, addr.checked_add(n)) {
            (Some(b), Some(end)) => b.covers(addr, end),
            _ => false,
        }
    }

    // Copy guest bytes instead of borrowing them across concurrent guest writes.

    // Copies out.len() bytes at addr into out, for the guest. An empty read succeeds at any address.
    #[inline]
    pub fn read(&self, addr: u64, out: &mut [u8]) -> Option<()> {
        self.load(GuestAddr::new(addr), out).ok()
    }

    #[inline(always)]
    pub(crate) fn load(&self, at: GuestAddr, out: &mut [u8]) -> Result<(), Errno> {
        let addr = at.get();
        if !self.permits(addr, byte_count(out.len()), PROT_READ) {
            return Err(Errno::EFAULT);
        }
        self.read_raw(addr, out).ok_or(Errno::EFAULT)
    }
    #[inline]
    pub(crate) fn read_raw(&self, addr: u64, out: &mut [u8]) -> Option<()> {
        #[cfg(feature = "aarch32")]
        if self.is_arm() {
            self.permit(addr, byte_count(out.len()), PROT_READ)?;
        }
        self.read_backing(addr, out)
    }
    // A remap moves even inaccessible pages. Only the backing and its ownership matter to the copy.
    #[inline(always)]
    pub(super) fn read_backing(&self, addr: u64, out: &mut [u8]) -> Option<()> {
        if out.is_empty() {
            return Some(());
        }
        if self.frames.is_some() {
            return self.fr_read(addr, out);
        }
        let Some(off) = self.direct(addr, u64::try_from(out.len()).ok()?)? else { return self.far_read(addr, out) };
        // The range is inside the region (direct), and out is host memory that cannot overlap the guest's.
        self.read_block(off, out);
        Some(())
    }
    // Copies data to addr. An empty write succeeds at any address, as armu_mem_write does. It does not drop decoded code (Proc::put does).
    #[inline]
    pub fn write(&mut self, addr: u64, data: &[u8]) -> Option<()> {
        self.write_at(GuestAddr::new(addr), data).ok()
    }

    #[inline]
    pub(crate) fn write_at(&mut self, addr: GuestAddr, data: &[u8]) -> Result<(), Errno> {
        self.write_backing(addr, data).ok_or(Errno::EFAULT)
    }

    #[inline]
    fn write_backing(&mut self, at: GuestAddr, data: &[u8]) -> Option<()> {
        let addr = at.get();
        if data.is_empty() {
            return Some(());
        }
        if self.frames.is_some() {
            return self.fr_write(addr, data, WriteMode::Full);
        }
        let Some(off) = self.direct(addr, u64::try_from(data.len()).ok()?)? else { return self.far_write(addr, data, WriteMode::Full) };
        self.expose(off, byte_count(data.len()))?;
        self.write_block(off, data)
    }
    // Sets the n bytes at addr to byte. An empty range succeeds at any address. Zeros for a page of a lazy area that has no memory change nothing.
    pub fn fill(&mut self, addr: u64, n: u64, byte: u8) -> Option<()> {
        self.fill_at(GuestAddr::new(addr), n, byte).ok()
    }
    pub(crate) fn fill_at(&mut self, at: GuestAddr, n: u64, byte: u8) -> Result<(), Errno> {
        self.fill_backing(at.get(), n, byte).ok_or(Errno::EFAULT)
    }

    fn fill_backing(&mut self, addr: u64, n: u64, byte: u8) -> Option<()> {
        if n == 0 {
            return Some(());
        }
        if self.frames.is_some() {
            return self.fr_fill(addr, n, byte);
        }
        let Some(off) = self.direct(addr, n)? else {
            if !self.far(addr, n) {
                return None;
            }
            let chunk = [byte; PAGE_BYTES];
            let mut at = addr;
            while at.saturating_sub(addr) < n {
                let k = PAGE.saturating_sub(at % PAGE).min(n.saturating_sub(at.saturating_sub(addr)));
                self.far_write(at, chunk.get(..host_index(k))?, WriteMode::Sparse)?;
                at = at.saturating_add(k);
            }
            return Some(());
        };
        // A page that has no memory yet reads as zeros, so zeros for it change nothing (see expose).
        if byte != 0 {
            self.expose(off, n)?;
            self.materialize_range(off, host_index(n))?;
        }
        self.fill_block(off, usize::try_from(n).ok()?, byte);
        Some(())
    }

    #[allow(unsafe_code)]
    fn fill_block(&mut self, mut off: usize, mut left: usize, byte: u8) {
        while left != 0 {
            let k = self.part_len(off, left);
            if let Some(at) = self.pointer(off) {
                // SAFETY: direct checked the block range and part_len stops at the piece boundary.
                unsafe { core::ptr::write_bytes(at, byte, k) };
            }
            off = off.saturating_add(k);
            left = left.saturating_sub(k);
        }
    }
    // Copies n bytes from src at src_addr to this memory at addr. src is another region, so the ranges cannot overlap. Both ranges must lie inside
    // the regions, also when n is 0.
    #[allow(unsafe_code)]
    #[cfg(kani)]
    pub fn copy_from(&mut self, addr: u64, src: &GuestMem, (src_addr, n): (u64, u64)) -> Option<()> {
        let (to, from) = (self.offset(addr, n)?, src.offset(src_addr, n)?);
        self.taken(to, n)?;
        src.taken(from, n)?;
        self.expose(to, n)?;
        let n = usize::try_from(n).ok()?;
        unsafe { core::ptr::copy_nonoverlapping(src.host.add(from), self.host.add(to), n) };
        Some(())
    }
    pub(super) fn buffer_range(&self, addr: u64, n: u64) -> Option<ByteRange> {
        let at = GuestAddr::new(addr);
        if self.book.is_none() && n != 0 {
            ByteRange::relative(at, self.lo, n).ok()
        } else {
            at.range(n).ok()
        }
    }
    // The n bytes at addr as an owned buffer. The range is checked before the buffer is allocated, so a huge n is None and not an allocation.
    pub fn read_vec(&self, addr: u64, n: u64) -> Option<Vec<u8>> {
        self.bytes_at(self.buffer_range(addr, n)?).ok()
    }
    pub(crate) fn bytes_at(&self, range: ByteRange) -> Result<Vec<u8>, Errno> {
        let (addr, n) = range.parts();
        // A lazy area can be larger than any buffer: a copy of more of it than the block holds is refused.
        if n != 0 && self.direct_offset(addr, n).is_none() && (n > self.size || !self.far(addr, n)) {
            return Err(Errno::EFAULT);
        }
        let mut v = vec![0; range.size()];
        self.load(range.start(), &mut v)?;
        Ok(v)
    }
    // N bytes at addr, a fixed-size structure to decode after one copy.
    pub fn read_array<const N: usize>(&self, addr: u64) -> Option<[u8; N]> {
        self.array(GuestAddr::new(addr)).ok()
    }

    pub(crate) fn array<const N: usize>(&self, at: GuestAddr) -> Result<[u8; N], Errno> {
        let mut a = [0u8; N];
        self.load(at, &mut a)?;
        Ok(a)
    }
    pub fn read_u8(&self, addr: u64) -> Option<u8> {
        Some(self.read_array::<1>(addr)?[0])
    }
    pub fn read_u32(&self, addr: u64) -> Option<u32> {
        Some(u32::from_le_bytes(self.read_array(addr)?))
    }
    // Read an aligned word of the direct region with a host atomic load (acquire).
    // A worker can write this word concurrently. Require a taken, aligned direct address.
    pub fn load_u32(&self, addr: u64) -> Option<u32> {
        self.atomic_load(GuestAddr::new(addr)).ok()
    }

    #[allow(unsafe_code)]
    pub(crate) fn atomic_load(&self, at: GuestAddr) -> Result<u32, Errno> {
        let addr = at.get();
        if !self.permits(addr, 4, PROT_READ) {
            return Err(Errno::EFAULT);
        }
        // The frame source cannot supply a stable atomic word.
        let framed = crate::arm_only!(self.use_frames(addr, 4, 1).ok_or(Errno::EFAULT)?, self.frames.is_some());
        if framed || !addr.is_multiple_of(4) {
            return Err(Errno::EFAULT);
        }
        let off = self.direct(addr, 4).flatten().ok_or(Errno::EFAULT)?;
        let Some(at) = self.pointer(off) else { return Ok(0) };
        if !at.expose_provenance().is_multiple_of(4) {
            return Err(Errno::EFAULT);
        }
        // SAFETY: the 4 bytes at off lie in the direct region, which the run's mapping keeps (direct), and are aligned in the host. A cpu on a
        // worker may store to them meanwhile: with an atomic or release store of the word, this load and that store are atomic accesses of one
        // size, which Rust defines; with a plain store, a wider one (str x, stp, a vector store) or an atomic one of another size, the two race,
        // which Rust leaves undefined. Like a racing plain access of the core (armuser_core vmem.rs), this relies on the hosts that run workers
        // (native builds), where the load gives each byte a value the byte held.
        Ok(u32::from_le(unsafe { core::sync::atomic::AtomicU32::from_ptr(at.cast::<u32>()) }.load(core::sync::atomic::Ordering::Acquire)))
    }
    pub fn read_u64(&self, addr: u64) -> Option<u64> {
        Some(u64::from_le_bytes(self.read_array(addr)?))
    }
    // The NUL-terminated string at addr, without the NUL, in an owned buffer. A string of max bytes or more is TooLong, and a byte outside guest memory
    // before the NUL is Fault.
    #[inline]
    pub fn read_cstr(&self, addr: u64, max: u64) -> Result<Vec<u8>, CStrError> {
        self.string(GuestAddr::new(addr), max).map_err(|error| if error == Errno::ENAMETOOLONG { CStrError::TooLong } else { CStrError::Fault })
    }

    #[inline]
    pub(crate) fn string(&self, start: GuestAddr, max: u64) -> Result<Vec<u8>, Errno> {
        with_cstr_scratch(max, |scratch| self.read_cstr_into(start, max, scratch))
    }

    fn read_cstr_into(&self, start: GuestAddr, max: u64, scratch: &mut [u8]) -> Result<Vec<u8>, Errno> {
        let mut out = Vec::new();
        let mut i = 0u64;
        while i < max {
            let at = start.advance(i)?;
            // Check one page at a time. Try one byte when room returns zero so that read reports the fault.
            let n = host_index(self.room(at.get(), max.saturating_sub(i).min(PAGE.saturating_sub(at.get() % PAGE))).max(1));
            // A 128-byte direct prefix took 0.588 native and 0.665 wasm32 times a page probe for a 64-byte string.
            let n = if i == 0 && n > 128 && !self.framed() && self.direct_offset(at.get(), byte_count(n)).is_some() { 128 } else { n };
            let piece = scratch.get_mut(..n).ok_or(Errno::EFAULT)?;
            self.load(at, piece)?;
            if let Some(end) = nul(piece) {
                out.extend_from_slice(piece.get(..end).unwrap_or_default());
                return Ok(out);
            }
            out.extend_from_slice(piece);
            i = i.saturating_add(byte_count(n));
        }
        Err(Errno::ENAMETOOLONG)
    }
}
pub(super) fn with_cstr_scratch<T>(max: u64, use_buffer: impl FnOnce(&mut [u8]) -> T) -> T {
    let mut page = [0u8; PAGE_BYTES];
    use_buffer(page.get_mut(..host_index(max.min(PAGE))).unwrap_or_default())
}

// Why read_cstr failed.
#[derive(Debug, PartialEq, Eq)]
pub enum CStrError {
    Fault,
    TooLong,
}

// Scanning eight bytes per word took 0.910 native and 0.929 wasm32 times the byte scan for a 64-byte string.
fn nul(mut bytes: &[u8]) -> Option<usize> {
    let len = bytes.len();
    while let Some((chunk, rest)) = bytes.split_first_chunk::<8>() {
        // A borrow may also mark a following 1. The lowest marked byte is always the first zero.
        let word = u64::from_le_bytes(*chunk);
        let zeros = word.wrapping_sub(0x0101_0101_0101_0101) & !word & 0x8080_8080_8080_8080;
        if zeros != 0 {
            return len.abs_diff(bytes.len()).checked_add(host_index(zeros.trailing_zeros() / 8));
        }
        bytes = rest;
    }
    len.abs_diff(bytes.len()).checked_add(bytes.iter().position(|&b| b == 0)?)
}
