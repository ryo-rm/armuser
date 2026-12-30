#![forbid(unsafe_code)]

use super::map::{Contents, Plan};
use super::{cut, LAZY_MIN};
use crate::answer::{Answer, Halt};
use crate::{page_up, Proc, GUEST_LO};
use armuser_linux_logic::addr::{PageAddr, PageRange};
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::mm::map::{Address, MAP_DENYWRITE, MAP_NORESERVE};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Allocation {
    Reserve,
    Take,
}

impl Plan {
    fn allocation(&self) -> Allocation {
        if self.q.prot.bits() == 0 && self.file.is_none() && !self.q.shared && self.contents == Contents::Default {
            Allocation::Reserve
        } else {
            Allocation::Take
        }
    }

    fn guard_pages(&self) -> bool {
        self.allocation() == Allocation::Reserve && self.q.flags & MAP_DENYWRITE == 0
    }

    fn large_anonymous(&self, p: &Proc) -> bool {
        if self.file.is_some() || self.q.len < LAZY_MIN {
            return false;
        }
        let direct = p.h.state().direct_mmap.get()
            && !self.q.shared
            && self.q.raw_prot == 3
            && self.q.flags & MAP_NORESERVE == 0
            && self.contents == Contents::Default
            && !p.mem.recording()
            && !p.mem.framed();
        !direct
    }
}

impl Proc {
    pub(super) fn check_address(&self, address: Address) -> Result<(), Errno> {
        let range = match address {
            Address::Hint(_) => return Ok(()),
            Address::Replace(r) | Address::Vacant(r) => r,
        };
        let (addr, end) = range.bounds();
        if addr < self.lo() {
            return Err(Errno::EPERM);
        }
        if matches!(address, Address::Vacant(_)) && self.overlaps(addr, end) {
            return Err(Errno::EEXIST);
        }
        Ok(())
    }

    pub(super) fn target_range(&self, address: Address, len: u64) -> Result<Option<PageRange>, Errno> {
        let hint = match address {
            Address::Hint(addr) => self.hinted(addr, len),
            Address::Replace(r) | Address::Vacant(r) => return Ok(Some(r)),
        };
        let Some(at) = hint else { return Ok(None) };
        let lo = PageAddr::new(at).ok_or(Errno::EINVAL)?;
        PageRange::of_bytes(lo, len).map(Some).map_err(|_| Errno::ENOMEM)
    }

    pub(super) fn place_map(&mut self, plan: &Plan) -> Answer {
        let len = plan.q.len;
        if let Some(range) = self.target_range(plan.q.address, len)? {
            return self.place_at(plan, range);
        }
        if plan.written && self.mem.lazy_gap(len).is_none() {
            return Err(Errno::ENOMEM.into());
        }
        if plan.q.grows {
            return self.place_growing(len).ok_or(Errno::ENOMEM.into());
        }
        if self.mem.paged() || (plan.object || plan.guard_pages()) && self.mem.lazy_gap(len).is_some() || plan.large_anonymous(self) {
            return self.place_lazy(len).ok_or(Errno::ENOMEM.into());
        }
        match self.place_direct(len, plan.allocation()) {
            Err(Halt::Errno(Errno::ENOMEM)) if self.stopped.is_none() => self.place_lazy(len).ok_or(Errno::ENOMEM.into()),
            other => other,
        }
    }

    fn place_at(&mut self, plan: &Plan, range: PageRange) -> Answer {
        let q = &plan.q;
        let (addr, end) = range.bounds();
        let heap = addr >= self.brk_lo && end <= page_up(self.brk) && plan.file.is_none() && plan.contents == Contents::Default;
        if !heap && self.heap_or_stack(addr, end) && self.overlaps(addr, end) {
            return Err(self.limit_halt("mmap", "over the heap or stack", ""));
        }
        if !self.mem.paged() && addr < self.mem.lazy_lo() && (!heap || q.grows) {
            // Neither aliases nor faults below a growing mapping work in the direct block.
            let large = plan.file.is_none() && q.len >= LAZY_MIN;
            // A loader can replace a reservation with a shorter file. Only the page map can leave the tail unbacked.
            let needs_pages = (matches!(q.address, Address::Hint(_)) || plan.file_end.is_some())
                && plan.allocation() == Allocation::Take
                && self.mem.free_bytes() < q.len;
            if plan.object
                || needs_pages
                || q.grows
                || end > GUEST_LO.saturating_add(self.size)
                || self.image_range(addr, end)
                || (plan.guard_pages() || large) && !self.mapped(addr, end)
            {
                self.use_page_map().map_err(|_| Errno::ENOMEM)?;
            }
        }
        if heap && self.mem.paged() && self.mem.lazy_covers(addr, end) {
            if !self.mem.unshare(addr, end) || !self.mem.lazy_drop(addr, end) {
                return Err(Errno::ENOMEM.into());
            }
            self.forget(addr, end);
            Ok(addr)
        } else if addr >= self.mem.lazy_lo() {
            self.place_lazy_at(range)
        } else {
            self.place_direct_at(range, plan.allocation())
        }
    }

    pub(super) fn place_lazy_at(&mut self, range: PageRange) -> Answer {
        let (addr, end) = range.bounds();
        if self.heap_or_stack(addr, end) && self.overlaps(addr, end) {
            return Err(self.limit_halt("mmap", "over the heap or stack", ""));
        }
        if addr < self.mem.lazy_lo() {
            self.use_page_map().map_err(|_| Errno::ENOMEM)?;
        }
        if !self.mem.lazy_range(addr, end) {
            return Err(self.limit_halt(
                "mmap",
                "at a fixed address outside the direct region and the lazy areas",
                &format!("MAP_FIXED at [0x{addr:x}, 0x{end:x})"),
            ));
        }
        self.unmap(range)?;
        self.mem.lazy_map(addr, end).then_some(addr).ok_or(Errno::ENOMEM.into())
    }

    pub(super) fn place_direct_at(&mut self, range: PageRange, allocation: Allocation) -> Answer {
        let (addr, end) = range.bounds();
        if end > GUEST_LO.saturating_add(self.size) {
            return Err(Errno::ENOMEM.into());
        }
        if addr >= self.brk_lo && end <= page_up(self.brk) {
            self.mem.wipe_taken(addr, range.len()).ok_or(Errno::ENOMEM)?;
            self.forget(addr, end);
            return Ok(addr);
        }
        self.unmap(range)?;
        self.claim_direct(addr, end, allocation)
    }

    pub(super) fn place_direct(&mut self, len: u64, allocation: Allocation) -> Answer {
        if allocation == Allocation::Take && self.mem.free_bytes() < len {
            return Err(Errno::ENOMEM.into());
        }
        let end = self.gap(len).ok_or(Errno::ENOMEM)?;
        let addr = end.checked_sub(len).ok_or(Errno::ENOMEM)?;
        self.claim_direct(addr, end, allocation)
    }

    fn claim_direct(&mut self, addr: u64, end: u64, allocation: Allocation) -> Answer {
        if !self.claim(addr, end) {
            return Err(Errno::ENOMEM.into());
        }
        if allocation == Allocation::Take && !self.mem.take(addr, end.abs_diff(addr)) {
            self.maps = cut(&self.maps, addr, end);
            return Err(Errno::ENOMEM.into());
        }
        Ok(addr)
    }
}
