// What the guest may do with its memory, as mmap and mprotect left it. The accesses the layer makes for the guest ask here; those it makes for
// itself or for the host do not.
use super::{GuestAddr, GuestMem, PAGE};
use crate::report::{PROT_EXEC, PROT_READ, PROT_WRITE};
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::byte_count;

const ALL: u8 = PROT_READ | PROT_WRITE | PROT_EXEC;
// The page lies wholly past the end of the file its private mapping copied. Only direct instructions can reach its padding.
const BEYOND: u8 = 8;

// The ranges [start, end) whose bits are not ALL, in address order: disjoint, and neighbours of the same bits are one. A list, which the proofs of
// guest.rs can also walk when it is empty.
#[derive(Clone, Default)]
pub(crate) struct Guards(Vec<(u64, u64, u8)>);

impl Guards {
    fn past(&self, addr: u64) -> usize {
        self.0.partition_point(|r| r.1 <= addr)
    }
    // The bits at addr, and the address where they may end being so.
    fn at(&self, addr: u64) -> (u8, u64) {
        match self.0.get(self.past(addr)) {
            Some(&(start, end, bits)) if start <= addr => (bits, end),
            Some(&(start, ..)) => (ALL, start),
            None => (ALL, u64::MAX),
        }
    }
    // [lo, hi) in pieces of one value each.
    fn pieces(&self, lo: u64, hi: u64) -> impl Iterator<Item = (u64, u64, u8)> + '_ {
        let mut from = lo;
        core::iter::from_fn(move || {
            if from >= hi {
                return None;
            }
            let (bits, until) = self.at(from);
            let piece = (from, until.min(hi), bits);
            from = piece.1;
            Some(piece)
        })
    }
    fn put(&mut self, lo: u64, hi: u64, bits: u8) {
        debug_assert!(self.0.get(self.past(lo)).is_none_or(|r| r.0 >= hi), "the range overlaps another");
        if bits == ALL {
            return;
        }
        // A neighbour of the same bits grows where it is: nothing above it in the list moves.
        let i = self.past(lo);
        let above = self.0.get(i).filter(|r| r.0 == hi && r.2 == bits).map(|r| r.1);
        if let Some(below) = i.checked_sub(1).and_then(|k| self.0.get_mut(k)).filter(|r| r.1 == lo && r.2 == bits) {
            below.1 = above.unwrap_or(hi);
            if above.is_some() {
                self.0.remove(i);
            }
        } else if let Some(next) = self.0.get_mut(i).filter(|_| above.is_some()) {
            next.0 = lo;
        } else {
            self.0.insert(i, (lo, hi, bits));
        }
    }
    fn cut(&mut self, lo: u64, hi: u64) {
        let first = self.past(lo);
        let last = self.0.partition_point(|r| r.0 < hi);
        if first >= last {
            return;
        }
        let head = self.0.get(first).filter(|r| r.0 < lo).map(|r| (r.0, lo, r.2));
        let tail = self.0.get(last.saturating_sub(1)).filter(|r| r.1 > hi).map(|r| (hi, r.1, r.2));
        self.0.splice(first..last, head.into_iter().chain(tail));
    }
    fn update(&mut self, lo: u64, hi: u64, f: impl Fn(u8) -> u8) {
        if lo >= hi {
            return;
        }
        let pieces: Vec<(u64, u64, u8)> = self.pieces(lo, hi).collect();
        self.cut(lo, hi);
        for (a, b, bits) in pieces {
            self.put(a, b, f(bits));
        }
    }
}

// A load needs PROT_READ, which any right gives, as on arm64.
fn gives(bits: u8, need: u8) -> bool {
    bits & BEYOND == 0 && if need == PROT_READ { bits & ALL != 0 } else { bits & need == need }
}

impl GuestMem {
    #[inline]
    pub(crate) fn user_write(&mut self, addr: u64, data: &[u8]) -> Option<()> {
        self.store(GuestAddr::new(addr), data).ok()
    }

    #[inline]
    pub(crate) fn store(&mut self, at: GuestAddr, data: &[u8]) -> Result<(), Errno> {
        if !self.permits(at.get(), byte_count(data.len()), PROT_WRITE) {
            return Err(Errno::EFAULT);
        }
        self.embedder_write(at.get(), data).ok_or(Errno::EFAULT)
    }
    // The AArch64 protection does not apply; the rights of a 32-bit guest do.
    #[inline]
    pub(crate) fn embedder_write(&mut self, addr: u64, data: &[u8]) -> Option<()> {
        #[cfg(feature = "aarch32")]
        if self.is_arm() {
            self.permit(addr, byte_count(data.len()), PROT_WRITE)?;
        }
        self.write(addr, data)
    }
    // The ranges [start, end) with their bits, for the note of a core file.
    pub(crate) fn guarded_ranges(&self) -> &[(u64, u64, u8)] {
        self.guards().map_or(&[], |g| &g.0)
    }
    // Whether bits can be those of a range of guarded_ranges.
    pub(crate) fn guard_bits(bits: u64) -> bool {
        bits < u64::from(BEYOND | ALL) && bits != u64::from(ALL) || bits == u64::from(BEYOND | ALL)
    }
    // Gives a range of guarded_ranges its bits again. A lazy page past the end of its file must get no memory afterwards.
    pub(crate) fn restore_guard(&mut self, lo: u64, hi: u64, bits: u8) {
        if bits & BEYOND != 0 {
            self.guard_beyond(lo, hi);
        }
        self.guard(lo, hi, bits & ALL);
    }
    // Whether every page of [lo, hi) has the right need itself, the end of a file aside: what MADV_POPULATE_READ and WRITE of a kernel ask.
    pub(crate) fn protection_holds(&self, lo: u64, hi: u64, need: u8) -> bool {
        self.guards().is_none_or(|g| g.pieces(lo, hi).all(|p| p.2 & need == need))
    }
    fn guards(&self) -> Option<&Guards> {
        self.book.as_ref().map(|b| &b.guards).filter(|g| !g.0.is_empty())
    }
    fn update_guards(&mut self, lo: u64, hi: u64, f: impl Fn(u8) -> u8) {
        if let Some(b) = self.book.as_mut() {
            b.guards.update(lo, hi, f);
        }
    }
    pub(crate) fn guard(&mut self, lo: u64, hi: u64, prot: u8) {
        self.update_guards(lo, hi, |bits| bits & BEYOND | prot & ALL);
        self.reprotect(lo, hi);
    }
    pub(crate) fn unguard(&mut self, lo: u64, hi: u64) {
        self.update_guards(lo, hi, |_| ALL);
    }
    // Lazy pages in [lo, hi) must have no memory. Direct padding stays allocated until the switch to paged.
    pub(crate) fn guard_beyond(&mut self, lo: u64, hi: u64) {
        self.update_guards(lo, hi, |bits| bits | BEYOND);
    }
    // The pages of [lo, hi) are inside their file again.
    pub(crate) fn unguard_beyond(&mut self, lo: u64, hi: u64) {
        self.update_guards(lo, hi, |bits| bits & !BEYOND);
        self.reprotect(lo, hi);
    }
    pub(crate) fn guard_copy(&mut self, from: u64, end: u64, to: u64) {
        self.copy_hidden_guards(from, end, to);
        self.reprotect(to, to.saturating_add(end.saturating_sub(from)));
    }
    pub(crate) fn copy_hidden_guards(&mut self, from: u64, end: u64, to: u64) {
        let Some(g) = self.guards() else { return };
        let pieces: Vec<(u64, u64, u8)> = g.pieces(from, end).collect();
        for (a, b, bits) in pieces {
            self.update_guards(a.saturating_sub(from).saturating_add(to), b.saturating_sub(from).saturating_add(to), |_| bits);
        }
    }
    pub(crate) fn guard_grown(&mut self, end: u64, grown: u64) {
        let Some(g) = self.guards() else { return };
        let (bits, _) = g.at(end.saturating_sub(PAGE));
        self.update_guards(end, grown, |_| bits);
        self.reprotect(end, grown);
    }
    #[inline]
    pub(crate) fn permits(&self, addr: u64, n: u64, need: u8) -> bool {
        if n == 0 {
            return true;
        }
        self.bound(addr, addr.saturating_add(n), need) == addr.saturating_add(n)
    }
    pub(crate) fn permits_some(&self, lo: u64, hi: u64, need: u8) -> bool {
        self.guards().is_none_or(|g| g.pieces(lo, hi).any(|p| gives(p.2, need)))
    }
    // Where the bytes from addr on that take an access that needs `need` end, at most at end.
    pub(crate) fn bound(&self, addr: u64, end: u64, need: u8) -> u64 {
        let Some(g) = self.guards() else { return end };
        g.pieces(addr, end).find(|p| !gives(p.2, need)).map_or(end, |p| p.0)
    }
    // Whether the protection of the page at addr gives the access of a fault of this kind, the end of a file aside.
    pub(crate) fn shown_allows(&self, addr: u64, kind: u32) -> bool {
        let need = match kind {
            armuser_core::ffi::ARMU_FAULT_WRITE => PROT_WRITE,
            armuser_core::ffi::ARMU_FAULT_FETCH => PROT_EXEC,
            _ => PROT_READ,
        };
        self.guards().is_none_or(|g| gives(g.at(addr).0 & ALL, need))
    }
    pub(super) fn padding_in(&self, lo: u64, hi: u64) -> Vec<(u64, u64)> {
        let Some(g) = self.guards() else { return Vec::new() };
        g.pieces(lo, hi).filter(|p| p.2 & BEYOND != 0).map(|(a, b, _)| (a, b)).collect()
    }
    // Where the pages past the end of a file that begin with the one at addr may end; None when that page is none.
    pub(crate) fn beyond_until(&self, addr: u64) -> Option<u64> {
        let (bits, until) = self.guards()?.at(addr);
        (bits & BEYOND != 0).then_some(until)
    }
    pub(crate) fn beyond_page(&self, addr: u64, n: u64) -> Option<u64> {
        let g = self.guards()?;
        let lo = addr & !(PAGE - 1);
        g.pieces(lo, addr.saturating_add(n.max(1))).find(|p| p.2 & BEYOND != 0).map(|p| p.0)
    }
    // The protection the page map of the engine shows the page at addr with, and where it may end being so.
    pub(super) fn shown_run(&self, addr: u64) -> (u32, u64) {
        let Some(g) = self.guards().filter(|_| addr >= self.lazy_lo()) else {
            return (u32::from(ALL), u64::MAX);
        };
        let (bits, until) = g.at(addr);
        // Memory that may be written or executed may be read.
        let prot = if bits & ALL == 0 { 0 } else { bits & ALL | PROT_READ };
        (u32::from(prot), until)
    }
    pub(super) fn shown_prot(&self, addr: u64) -> u32 {
        self.shown_run(addr).0
    }
    fn reprotect(&mut self, lo: u64, hi: u64) {
        if lo < self.lazy_lo() {
            return;
        }
        let Some(b) = self.book.as_ref().filter(|b| !b.eng.is_null()) else { return };

        // Runs of neighbours with one protection, so that the core is asked once for each.
        let mut runs: Vec<(u64, u64, u32)> = Vec::new();
        for (&v, _) in b.lent.range(lo / PAGE..hi.div_ceil(PAGE)) {
            let prot = self.shown_prot(v.saturating_mul(PAGE));
            match runs.last_mut() {
                Some((first, n, p)) if first.saturating_add(*n) == v && *p == prot => *n = n.saturating_add(1),
                _ => runs.push((v, 1, prot)),
            }
        }
        let mut refused = false;
        for (first, n, prot) in runs {
            if b.protect_run(first, n, prot) == armuser_core::ffi::ARMU_OK {
                continue;
            }
            // A page of a run with frames that has none is on no page map, and the core then changes nothing of the run.
            for v in first..first.saturating_add(n) {
                let r = b.protect_run(v, 1, prot);
                refused |= r != armuser_core::ffi::ARMU_OK && r != armuser_core::ffi::ARMU_ERR_UNMAPPED;
            }
        }
        if refused {
            if let Some(b) = self.book.as_mut() {
                b.short = true;
            }
        }
        self.share_reprotect(lo, hi);
    }
}

impl super::Book {
    #[allow(unsafe_code)]
    fn protect_run(&self, first: u64, pages: u64, prot: u32) -> i32 {
        // SAFETY: the attached engine belongs to this book and is idle while protections change.
        unsafe { armuser_core::ffi::armu_mem_protect(self.eng, first.saturating_mul(PAGE), pages.saturating_mul(PAGE), prot) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn denied_tail_leaves_the_first_page_untouched() {
        let lo = crate::GUEST_LO;
        let mut mem = GuestMem::alloc(lo, 2 * PAGE).unwrap();
        assert!(mem.take(lo, 2 * PAGE));
        let last = GuestAddr::new(lo + PAGE - 1);
        mem.guard(lo + PAGE, lo + 2 * PAGE, PROT_READ);
        assert_eq!(mem.store(last, &[7, 8]), Err(Errno::EFAULT));
        assert_eq!(mem.read_u8(last.get()), Some(0));
        assert_eq!(mem.store(GuestAddr::new(u64::MAX), &[]), Ok(()));
    }
}
