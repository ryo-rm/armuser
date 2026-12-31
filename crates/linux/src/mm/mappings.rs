#![forbid(unsafe_code)]
// brk and mmap bookkeeping: the areas of the direct region, and the lazy areas above it (linux.h, "Memory"). The pages are kept by GuestMem.

use crate::guest::MAX_AREAS;
use crate::report::{PROT_EXEC, PROT_READ, PROT_WRITE};
use crate::shared::Object;
use crate::syscall::calls::identity_state;
use crate::{page_up, Proc, GUEST_LO, PAGE};
use alloc::rc::Rc;
use armuser_linux_logic::addr::{PageAddr, PageRange};
use armuser_linux_logic::mm::ranges::free_hint;
pub(crate) use armuser_linux_logic::mm::ranges::Ranges;

#[cfg(test)]
pub(super) use armuser_linux_logic::mm::map::{MAP_ANONYMOUS, MAP_DENYWRITE, MAP_FIXED, MAP_GROWSDOWN, MAP_NORESERVE, MAP_PRIVATE};
pub(crate) use armuser_linux_logic::mm::map::{MAP_FIXED_NOREPLACE, MAP_SHARED};
#[cfg(test)]
pub(super) use armuser_linux_logic::mm::remap::{MREMAP_DONTUNMAP, MREMAP_FIXED, MREMAP_MAYMOVE};
#[cfg(test)]
pub(super) const MADV_DONTNEED: u64 = 4;
// The end of the address space of a process on a kernel with 48 bits of it: no fixed mapping passes it.
pub(super) const TASK_SIZE: u64 = 1 << 48;
// A private anonymous mapping of this many bytes or more is a lazy area: a program maps that much to use a part of it (a heap to grow into, a pool
// of stacks, an arena), and what it does not touch then takes no memory. Below it a mapping is used whole as a rule (a block of malloc, a
// thread stack of musl) and stays in the direct region, the fast path of every access.
pub(super) const LAZY_MIN: u64 = 1 << 20;
// The most mappings a process has (Proc::vm), each a record the layer keeps: the limit of a kernel (MAX_AREAS), which the areas count without the
// pieces of the program and of its interpreter (report.rs, map_image), and room for those.
pub(crate) const MAPPINGS_MOST: usize = MAX_AREAS + 16;
// No mapping that grows down comes within this many bytes of an accessible one below it (the stack guard gap of Linux).
const GUARD_GAP: u64 = 256 * PAGE;
const GROW_ROOM: u64 = 1 << 32;
// A move by mremap may make up to this many mappings more; a kernel refuses one with fewer left below its limit.
pub(super) const MOVE_ROOM: usize = 3;

#[cfg(kani)]
#[kani::proof]
fn placement_in_a_free_range() {
    let (addr, len, top, lo, hi): (u64, u64, u64, u64, u64) = kani::any();
    let limit = crate::guest::LAZY_HI;
    kani::assume(len > 0 && len.is_multiple_of(PAGE) && top.is_multiple_of(PAGE) && GUEST_LO < top && top < limit && lo < hi);
    let placed = free_hint(addr, len, GUEST_LO..limit, |a, b| !(lo < b && a < hi));
    if let Some(at) = placed {
        assert!(at.is_multiple_of(PAGE) && at >= GUEST_LO && at.checked_add(len).is_some_and(|end| end <= limit));
        assert!(at.checked_add(len).is_some_and(|end| end <= lo) || at >= hi);
        kani::cover!(at == addr && at < top);
        kani::cover!(at == addr && at == top);
        kani::cover!(at == addr && at > top);
    }
    let page = addr & !(PAGE - 1);
    let end = u128::from(page).saturating_add(u128::from(len));
    if page >= GUEST_LO && end <= u128::from(limit) && (end <= u128::from(lo) || page >= hi) {
        assert!(placed == Some(page));
    }
}

impl Proc {
    pub(super) fn image_range(&self, addr: u64, end: u64) -> bool {
        self.filed.within(addr, end).any(|(lo, hi)| {
            let (lo, hi) = (addr.max(lo), end.min(hi));
            (lo < page_up(self.image.hi) && (self.image.lo & !(PAGE - 1)) < hi)
                || (lo < self.stack_lo
                    && crate::abi!(self, false, crate::resume::auxv_entry(&self.auxv, crate::AT_BASE).is_some_and(|base| base != 0 && base < hi)))
        })
    }

    pub(super) fn heap_or_stack(&self, addr: u64, end: u64) -> bool {
        let heap = page_up(self.brk_lo);
        (heap < page_up(self.brk) && addr < page_up(self.brk) && heap < end)
            || (self.stack_lo != 0 && addr < GUEST_LO.saturating_add(self.size) && self.stack_lo < end)
    }

    // A new lazy area of len bytes, the highest that keeps the guard gap below every mapping that grows down.
    pub(super) fn place_lazy(&mut self, len: u64) -> Option<u64> {
        let (at, end) = self.lazy_gap(len)?.bounds();
        self.mem.lazy_map(at, end).then_some(at)
    }
    pub(super) fn lazy_gap(&self, len: u64) -> Option<PageRange> {
        let mut limit = u64::MAX;
        loop {
            let at = self.mem.lazy_gap_below(len, limit)?;
            let end = at.saturating_add(len);
            if at < GUEST_LO.saturating_add(self.size) && self.stack_lo < end {
                limit = self.stack_lo;
                continue;
            }
            match self.vm.above(end.saturating_sub(1)).filter(|(start, s)| s.grows && start.abs_diff(end) < GUARD_GAP) {
                Some((start, _)) => limit = start.checked_sub(GUARD_GAP)?,
                None => return PageRange::of_bytes(PageAddr::new(at)?, len).ok(),
            }
        }
    }

    // A lazy area for a mapping that grows down: far from the others, which are placed from the top, so that what it grows into stays free.
    pub(super) fn place_growing(&mut self, len: u64) -> Option<u64> {
        let middle = ((self.mem.lazy_lo() / 2).saturating_add(1 << 46)) & !(GROW_ROOM - 1);
        let free = (0u64..64).find_map(|i| {
            let end = middle.checked_sub(i.saturating_mul(GROW_ROOM))?;
            let at = end.checked_sub(len)?;
            let from = at.checked_sub(GROW_ROOM)?;
            (self.mem.lazy_range(from, end) && self.mem.lazy_vacant(from, end)).then_some(at)
        });
        free.filter(|&at| self.mem.lazy_map(at, at.saturating_add(len))).or_else(|| self.place_lazy(len))
    }

    // Moves the start of the mapping that grows down above addr to the page of addr, within the limit of the stack and the guard gap. False when
    // it cannot.
    pub(crate) fn grow_down(&mut self, addr: u64) -> bool {
        let page = addr & !(PAGE - 1);
        if page < self.mem.lazy_lo() || self.vm.holds(addr) {
            return false;
        }
        if self.vm.below(page).is_some_and(|s| !s.grows && s.prot & 7 != 0 && page.saturating_sub(s.end) < GUARD_GAP) {
            return false;
        }
        // The main stack has no Vm entry. Only the surviving stack immediately above a hole can grow into it.
        let top = GUEST_LO.saturating_add(self.size);
        if self.stack_lo <= page && page < top {
            let Some((start, end)) = self.mem.lazy_areas().into_iter().find(|&(_, hi)| hi > page) else { return false };
            if start <= page || start >= top {
                return false;
            }
            if !self.vm.holds(start) {
                let prot = self.protection_at(start);
                if !self.extend_stack(page, start, end.min(top)) {
                    return false;
                }
                #[cfg(feature = "aarch32")]
                self.mem.protect(page, start, prot);
                self.mem.guard(page, start, prot);
                return true;
            }
        }
        let Some((start, seg)) = self.vm.above(addr).filter(|(_, s)| s.grows && s.name.is_none() && s.object.is_none()) else { return false };
        let seg = seg.clone();
        if !self.extend_stack(page, start, seg.end) {
            return false;
        }
        let prot = seg.prot;
        self.vm.map(page, start, seg);
        self.mem.guard(page, start, prot);
        true
    }

    // RLIMIT_STACK counts only the growing segment. A protection split bounds it from above.
    fn extend_stack(&mut self, page: u64, start: u64, end: u64) -> bool {
        end.abs_diff(page) <= identity_state::stack(self)
            && identity_state::address_space(self, start.abs_diff(page))
            && self.mem.lazy_map(page, start)
    }

    pub(super) fn hinted(&self, addr: u64, len: u64) -> Option<u64> {
        free_hint(addr, len, self.lo()..self.mem.lazy_hi(), |at, end| {
            // Holes in the main stack remain available for downward growth.
            (end <= self.stack_lo || at >= GUEST_LO.saturating_add(self.size))
                && !self.overlaps(at, end)
                && !self.vm.above(end.saturating_sub(1)).is_some_and(|(start, s)| s.grows && start.abs_diff(end) < GUARD_GAP)
        })
    }

    // Whether the process holds a shared mapping that can be written and is still mapped: a forked child would have to see the writes of its parent to
    // it. One that cannot be written (anonymous memory read through a shared mapping) is copied like any other memory.
    pub(crate) fn shares_memory(&self) -> bool {
        self.shared.iter().any(|(lo, hi)| self.mapped(lo, hi))
    }

    // The end of the gap where place puts len bytes that have no fixed address: first fit from the top.
    pub(super) fn gap(&self, len: u64) -> Option<u64> {
        let floor = page_up(self.brk);
        // Automatic placements stay below the interpreter, including its alignment holes.
        let mut hi = crate::abi!(
            self,
            self.stack_lo,
            crate::resume::auxv_entry(&self.auxv, crate::AT_BASE)
                .filter(|&a| a >= GUEST_LO && a < self.stack_lo && a.is_multiple_of(PAGE))
                .unwrap_or(self.stack_lo)
        );
        for &(lo, end) in self.maps.iter().rev() {
            if hi.saturating_sub(end.max(floor)) >= len {
                return Some(hi);
            }
            hi = hi.min(lo);
        }
        (hi.saturating_sub(floor) >= len).then_some(hi)
    }

    // Adds [lo, hi), which no area overlaps, to the areas of the direct region. An area that touches another is one with it: the areas say where
    // the process has address space, and what tells two mappings apart is in Vm. A kernel holds neighbours that agree as one mapping too, so a
    // program that maps page after page has one area, and a search of the areas stays short. False, and nothing changed, when the area would be
    // one more than MAX_AREAS (guest.rs: the count a kernel allows).
    pub(super) fn claim(&mut self, lo: u64, hi: u64) -> bool {
        let at = self.maps.partition_point(|m| m.0 < lo);
        let below = at.checked_sub(1).filter(|&i| self.maps.get(i).is_some_and(|m| m.1 == lo));
        let above = self.maps.get(at).is_some_and(|m| m.0 == hi);
        if below.is_none() && !above && self.maps.len() >= MAX_AREAS {
            return false;
        }
        let end = if above { self.maps.remove(at).1 } else { hi };
        match below.and_then(|i| self.maps.get_mut(i)) {
            Some(m) => m.1 = end,
            None => self.maps.insert(at, (lo, end)),
        }
        true
    }

    // The end of the areas of the direct region that hold addr and follow it without a gap: addr itself when no area holds it. The areas are sorted
    // and disjoint, so the search is binary.
    fn area_reach(&self, addr: u64) -> u64 {
        let mut reach = addr;
        while let Some(m) = self.maps.get(self.maps.partition_point(|m| m.1 <= reach)).filter(|m| m.0 <= reach) {
            reach = m.1;
        }
        reach
    }

    // Forget both mapping metadata and execution permissions.
    pub(super) fn forget(&mut self, addr: u64, end: u64) {
        for list in [&mut self.shared, &mut self.shared_ro, &mut self.filed, &mut self.dontfork, &mut self.wipefork] {
            list.cut(addr, end);
        }
        self.h.state().shared_maps.borrow_mut().cut(self.pid, addr, end);
        #[cfg(feature = "aarch32")]
        self.mem.protect(addr, end, 0);
        self.vm.cut(addr, end);
        self.mem.unguard(addr, end);
    }
    pub(super) fn grown(&mut self, end: u64, grown: u64) {
        for list in [&mut self.shared, &mut self.shared_ro, &mut self.filed, &mut self.dontfork, &mut self.wipefork] {
            // One range with the one it grows, which push joins: a range per growth would let a guest that grows a page at a time fill the list.
            if list.overlaps(end.saturating_sub(1), end) {
                list.push((end, grown));
            }
        }
    }

    // The parts of each list of this file inside [addr, end), as ranges at `to`: what goes with a mapping that mremap moves there. The order is
    // that of the lists in `moved`.
    pub(super) fn carried(&self, addr: u64, end: u64, to: u64) -> [Vec<(u64, u64)>; 5] {
        [&self.shared, &self.shared_ro, &self.filed, &self.dontfork, &self.wipefork].map(|list| {
            list.within(addr, end)
                .map(|(lo, hi)| (to.saturating_add(lo.max(addr).abs_diff(addr)), to.saturating_add(hi.min(end).abs_diff(addr))))
                .collect()
        })
    }
    pub(super) fn moved(&mut self, carried: [Vec<(u64, u64)>; 5]) {
        for (list, more) in [&mut self.shared, &mut self.shared_ro, &mut self.filed, &mut self.dontfork, &mut self.wipefork].into_iter().zip(carried)
        {
            list.extend(more);
        }
    }

    // Whether every page of [addr, end) belongs to the image, the heap, an mmap area or the stack, or to the lazy areas.
    pub(crate) fn mapped(&self, addr: u64, end: u64) -> bool {
        if addr >= self.mem.lazy_lo() {
            return crate::arm_only!(self.mem.lazy_range(addr, end), true) && self.mem.lazy_covers(addr, end);
        }
        // In address order: the image with the heap, the areas, the stack. One pass, so the cost does not grow with the number of areas.
        let (heap_end, top) = (page_up(self.brk), GUEST_LO.saturating_add(self.size));
        let heap = page_up(self.brk_lo);
        let mut reach = self.vm.reach(addr, end.min(heap));
        if heap <= reach && reach < heap_end {
            reach = heap_end;
        }
        reach = self.area_reach(reach);
        if self.stack_lo <= reach && reach < top {
            reach = top;
        }
        reach >= end
    }

    // The mapped parts of a range [addr, end) that is not mapped whole, in address order.
    pub(crate) fn mapped_parts(&self, addr: u64, end: u64) -> Ranges {
        let mut parts = Ranges::default();
        if self.mem.paged() {
            parts.extend(self.mem.lazy_areas().into_iter().map(|(lo, hi)| (lo.max(addr), hi.min(end))));
            return parts;
        }
        let whole = [(page_up(self.brk_lo), page_up(self.brk)), (self.stack_lo, GUEST_LO.saturating_add(self.size))];
        parts.extend(self.vm.slice(addr, end).into_iter().map(|(lo, hi, _)| (lo, hi)));
        parts.extend(whole.map(|(lo, hi)| (lo.max(addr), hi.min(end))));
        parts
    }

    // Heap and stack pages have no Vm entry until they move out of their original ranges.
    pub(crate) fn implicit_parts(&self, addr: u64, end: u64) -> Ranges {
        let mut parts = self.mapped_parts(addr, end);
        for (lo, hi, _) in self.vm.slice(addr, end) {
            parts.cut(lo, hi);
        }
        parts
    }

    pub(crate) fn protection_at(&self, addr: u64) -> u8 {
        [PROT_READ, PROT_WRITE, PROT_EXEC].into_iter().filter(|&bit| self.mem.protection_holds(addr, addr.saturating_add(PAGE), bit)).sum()
    }

    // Whether a page of [addr, end) belongs to the image, the heap, an mmap area or the stack, or to the lazy areas.
    pub(crate) fn overlaps(&self, addr: u64, end: u64) -> bool {
        if addr >= self.mem.lazy_lo() {
            return !self.mem.lazy_vacant(addr, end);
        }
        let top = GUEST_LO.saturating_add(self.size);
        if end > top && !self.mem.lazy_vacant(addr, end) {
            return true;
        }
        (addr < page_up(self.brk_lo) && self.vm.first_in(addr, end.min(page_up(self.brk_lo))).is_some())
            || self.heap_or_stack(addr, end)
            || self.maps.get(self.maps.partition_point(|m| m.1 <= addr)).is_some_and(|m| m.0 < end)
    }

    // The bytes changed beside the cpu. Another process drops its own decoded code when it next runs.
    pub(crate) fn shared_bytes_changed(&mut self, object: &Rc<Object>) {
        if self.mem.shows(object) {
            for (at, n) in self.mem.shared_code() {
                self.core.invalidate(at, n);
            }
        }
    }

    pub(crate) fn may_map_writably(&self, object: &Rc<Object>) -> bool {
        let shows = |p: &Proc| p.vm.iter().any(|s| s.shared && !s.read_only && s.object.as_ref().is_some_and(|o| Rc::ptr_eq(&o.object, object)));
        shows(self) || self.world.peers.iter().any(|p| shows(p)) || self.lent.iter().any(|p| shows(p))
    }

    // Whether the access of n bytes at addr is a first store to pages of files (guest/shared.rs): every page of it may be written.
    pub(crate) fn first_store(&mut self, addr: u64, n: u64) -> bool {
        let Some(end) = addr.checked_add(n.max(1)) else { return false };
        let (lo, hi) = (addr & !(PAGE - 1), page_up(end));
        self.mapped(lo, hi) && self.vm.slice(lo, hi).iter().all(|s| s.2.prot & PROT_WRITE != 0) && self.mem.first_store(addr, n)
    }

    // Whether [lo, hi) holds a shared mapping of a file.
    pub(crate) fn holds_shared_file(&self, lo: u64, hi: u64) -> bool {
        self.shared_ro.within(lo, hi).chain(self.shared.within(lo, hi)).any(|(a, b)| {
            let (a, b) = (a.max(lo), b.min(hi));
            a < b && self.filed.overlaps(a, b)
        })
    }

    // A write to a file that a shared mapping holds would not show in the mapping, which is a copy: the run stops there. The family of calls that
    // write is named by "write" (a kernel shows the write in the mapping).
    pub(crate) fn write_stales(&mut self, call: &str, f: &crate::File) -> bool {
        if f.reopen && self.h.state().shared_maps.borrow().holds_file(f) {
            self.limit(call, "a write to a file that a shared mapping holds", "");
            return true;
        }
        false
    }
}

// The ranges of areas without [addr, end).
pub(crate) fn cut(areas: &[(u64, u64)], addr: u64, end: u64) -> Vec<(u64, u64)> {
    let mut kept = Vec::with_capacity(areas.len().saturating_add(1));
    for &(first, second) in areas {
        if second <= addr || first >= end {
            kept.push((first, second));
            continue;
        }
        if first < addr {
            kept.push((first, addr));
        }
        if second > end {
            kept.push((end, second));
        }
    }
    kept
}
