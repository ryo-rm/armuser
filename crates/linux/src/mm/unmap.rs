#![forbid(unsafe_code)]

use super::TASK_SIZE;
use crate::answer::{Answer, Halt};
use crate::guest::MAX_AREAS;
use crate::{Proc, GUEST_LO};
use armuser_linux_logic::addr::{untagged, PageRange};
use armuser_linux_logic::args::Args;
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::mm::unmap_range;

impl Proc {
    pub(crate) fn munmap(&mut self, [addr, len, ..]: Args) -> Answer {
        let limit = crate::abi!(self, crate::a32::USER_TOP, TASK_SIZE);
        self.unmap(unmap_range(untagged(addr), len, limit)?)?;
        Ok(0)
    }

    // Undo a placement after a failed copy. Keep the original error if the removal also fails.
    pub(super) fn rollback_placement(&mut self, addr: u64, len: u64) {
        let limit = crate::abi!(self, crate::a32::USER_TOP, TASK_SIZE);
        if let Ok(range) = unmap_range(addr, len, limit) {
            if let Err(stop @ Halt::Stop(_)) = self.unmap(range) {
                self.halt(stop);
            }
        }
    }

    pub(super) fn unmap(&mut self, range: PageRange) -> Result<(), Halt> {
        let (addr, end) = range.bounds();
        if !self.mem.paged() && (self.heap_or_stack(addr, end) || self.image_range(addr, end)) {
            self.use_page_map().map_err(|_| Errno::ENOMEM)?;
        }
        // Skip the free page above the direct block.
        let floor = if addr >= GUEST_LO.saturating_add(self.size) { self.mem.lazy_lo() } else { self.lo() };
        let addr = addr.max(floor);
        if end <= addr {
            return Ok(());
        }
        if self.mem.lazy_range(addr, end) {
            return self.unmap_lazy(addr, end);
        }
        if end > self.mem.lazy_hi() || end > self.stack_lo {
            return Err(self.limit_halt("munmap", "outside the mmap areas", &format!("of [0x{addr:x}, 0x{end:x})")));
        }
        Ok(self.unmap_direct(addr, end)?)
    }

    fn unmap_lazy(&mut self, addr: u64, end: u64) -> Result<(), Halt> {
        if self.mem.lazy_vacant(addr, end) {
            return Ok(());
        }
        let gone = self.mem.objects_in(addr, end);
        if !self.mem.lazy_unmap(addr, end) {
            return Err(Errno::ENOMEM.into());
        }
        self.forget(addr, end);
        if !gone.is_empty() {
            let now = self.h.clock(crate::host::ARMU_HOST_CLOCK_REALTIME).max(0) / 1_000_000_000;
            let mut ipc = self.h.state().ipc.borrow_mut();
            ipc.stamp_segments(&gone, self.pid, now, false);
            ipc.sweep_segments();
        }
        Ok(())
    }

    fn unmap_direct(&mut self, addr: u64, end: u64) -> Result<(), Errno> {
        let first = self.maps.partition_point(|m| m.1 <= addr);
        let last = self.maps.partition_point(|m| m.0 < end);
        let Some(hit) = self.maps.get(first..last).filter(|s| !s.is_empty()) else { return Ok(()) };
        // Only a cut strictly inside one area can increase the number of areas.
        if self.maps.len() >= MAX_AREAS && hit.first().is_some_and(|m| m.0 < addr && end < m.1) {
            return Err(Errno::ENOMEM);
        }
        let left = hit.first().filter(|m| m.0 < addr).map(|m| (m.0, addr));
        let right = hit.last().filter(|m| m.1 > end).map(|m| (end, m.1));
        for &(lo, hi) in hit {
            let start = lo.max(addr);
            self.mem.give(start, hi.min(end).abs_diff(start));
        }
        self.maps.splice(first..last, left.into_iter().chain(right));
        self.forget(addr, end);
        Ok(())
    }
}
