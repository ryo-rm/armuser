#![forbid(unsafe_code)]

use super::placement::Allocation;
use super::{LAZY_MIN, MAPPINGS_MOST, MOVE_ROOM, TASK_SIZE};
use crate::answer::{Answer, Halt};
use crate::report::{Seg, PROT_EXEC};
use crate::syscall::calls::identity_state;
use crate::{Proc, PAGE};
use alloc::rc::Rc;
use armuser_linux_logic::addr::{untagged, PageAddr, PageRange};
use armuser_linux_logic::args::Args;
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::mm::remap::{Place, Remap, Request, Source};

type Tail = (Rc<[u8]>, u64);

struct Plan {
    request: Remap,
    hint: Option<u64>,
    image: bool,
    direct_source: bool,
}

enum Pages {
    Lazy,
    Direct,
    Reserved,
}

impl Proc {
    pub(crate) fn mremap(&mut self, [addr, old, new, flags, target, last]: Args) -> Answer {
        let limit = crate::abi!(self, crate::a32::USER_TOP, TASK_SIZE);
        // The target can alias a mapping of its own, so Linux takes no tag there (tagged-address-abi).
        match Remap::parse([untagged(addr), old, new, flags, target, last], limit)? {
            Request::Duplicate(first) => self.duplicate(first),
            Request::Resize(q) => self.remap(q),
        }
    }

    fn duplicate(&self, first: PageRange) -> Answer {
        let (lo, hi) = first.bounds();
        if !self.mapped(lo, hi) {
            return Err(Errno::EFAULT.into());
        }
        if !self.vm.segments_in(first).any(|s| s.shared) {
            return Err(Errno::EINVAL.into());
        }
        Err(self.limit_halt("mremap", "with an old size of 0", ""))
    }

    fn remap(&mut self, q: Remap) -> Answer {
        let (addr, end) = q.range.bounds();
        let first = q.range.first_end();
        if !self.mapped(addr, first) || !(self.vm.holds(addr) || self.heap_or_stack(addr, first)) {
            return Err(Errno::EFAULT.into());
        }
        if matches!(q.place, Place::At(dest) if dest.lo().get() < self.lo()) {
            return Err(Errno::EPERM.into());
        }
        let old = q.range.len();
        let fixed = matches!(q.place, Place::At(_));
        if !fixed && q.source == Source::Unmap && q.new_len == old {
            return Ok(addr);
        }
        if q.source == Source::Keep && !fixed && !self.mapped(addr, end) {
            return Err(Errno::EFAULT.into());
        }
        // Growth and a fixed shrink require a single mapping over the surviving source.
        if q.new_len > old || fixed && q.new_len < old {
            let until = addr.saturating_add(old.min(q.new_len));
            if !self.mapped(addr, until) || self.vm.first_in(addr, until).is_some_and(|(lo, s)| lo > addr || s.end < until) {
                return Err(Errno::EFAULT.into());
            }
        }
        let plan = self.plan_remap(q)?;
        if q.new_len <= old {
            self.shrink_or_move(plan)
        } else {
            self.expand_or_move(plan)
        }
    }

    fn plan_remap(&mut self, q: Remap) -> Result<Plan, Errno> {
        let (addr, end) = q.range.bounds();
        let grown = addr.checked_add(q.new_len).ok_or(Errno::ENOMEM)?;
        let extra = q.new_len.saturating_sub(q.range.len());
        let keep = q.source == Source::Keep;
        if extra != 0 && q.place == Place::InPlace && (grown > self.mem.lazy_hi() || self.overlaps(end, grown)) {
            return Err(Errno::ENOMEM);
        }
        if (keep || extra != 0) && !identity_state::address_space(self, if keep { q.new_len } else { extra }) {
            return Err(Errno::ENOMEM);
        }
        let boundary = self.mem.lazy_lo();
        let direct_source = addr < boundary;
        let image = self.image_range(addr, end);
        // The last heap page may grow directly above the break. Moving it leaves a hole.
        let direct_growth = || grown <= self.stack_lo && self.mem.free_bytes() >= extra && !self.overlaps(end, grown);
        let low_source =
            direct_source && (matches!(q.place, Place::At(_)) || keep || extra != 0 && (image || self.heap_or_stack(addr, end) && !direct_growth()));
        let hint = match q.place {
            Place::Anywhere { hint } if keep => self.hinted(hint, q.new_len),
            Place::Anywhere { .. } | Place::InPlace | Place::At(_) => None,
        };
        let low_target = matches!(q.place, Place::At(r) if r.lo().get() < boundary) || hint.is_some_and(|at| at < boundary);
        if !self.mem.paged() && (low_source || low_target) {
            self.use_page_map().map_err(|_| Errno::ENOMEM)?;
        }
        Ok(Plan { request: q, hint, image, direct_source })
    }

    fn shrink_or_move(&mut self, mut plan: Plan) -> Answer {
        let q = &mut plan.request;
        let addr = q.range.lo().get();
        if q.new_len < q.range.len() {
            let kept = q.range.prefix_to(addr.saturating_add(q.new_len)).ok_or(Errno::EFAULT)?;
            let tail = PageRange::between(kept.hi(), q.range.hi()).ok_or(Errno::EFAULT)?;
            self.release_source(tail, Source::Unmap)?;
            q.range = kept;
        }
        if !matches!(q.place, Place::At(_)) && q.source == Source::Unmap {
            return Ok(addr);
        }
        if !self.mapped(addr, q.range.hi().get()) {
            return self.move_parts(*q);
        }
        self.expand_or_move(plan)
    }

    // Holes leave the corresponding parts of the destination untouched.
    fn move_parts(&mut self, q: Remap) -> Answer {
        let Place::At(dest) = q.place else { return Err(Errno::EFAULT.into()) };
        let (addr, end) = q.range.bounds();
        if end > self.mem.lazy_hi() {
            return Err(Errno::EFAULT.into());
        }
        let to = dest.lo().get();
        for (lo, hi) in self.mapped_parts(addr, end).iter() {
            let new_len = hi.abs_diff(lo);
            let start = to.checked_add(lo.abs_diff(addr)).ok_or(Errno::EINVAL)?;
            let range = PageRange::of_bytes(PageAddr::new(lo).ok_or(Errno::EINVAL)?, new_len).map_err(|_| Errno::EINVAL)?;
            let target = PageRange::of_bytes(PageAddr::new(start).ok_or(Errno::EINVAL)?, new_len).map_err(|_| Errno::EINVAL)?;
            let moved = self.remap(Remap { range, new_len, place: Place::At(target), source: q.source })?;
            if self.stopped.is_some() {
                return Ok(moved);
            }
        }
        Ok(to)
    }

    fn image_tail(&self, plan: &Plan) -> Result<Option<Tail>, Halt> {
        let q = plan.request;
        let end = q.range.hi().get();
        if q.new_len <= q.range.len() || !self.filed.overlaps(end.saturating_sub(1), end) {
            return Ok(None);
        }
        let tail = self.vm.slice(end.saturating_sub(PAGE), end).pop().and_then(|(_, _, s)| Some((s.name?, s.offset.checked_add(PAGE)?)));
        if !plan.image && !tail.as_ref().is_some_and(|(name, _)| self.vm.image_file(name).is_some()) {
            return Err(self.limit_halt("mremap", "that grows a mapping of a file", ""));
        }
        Ok(tail)
    }

    fn source_pages(&self, range: PageRange) -> Pages {
        let addr = range.lo().get();
        if addr >= self.mem.lazy_lo() {
            Pages::Lazy
        } else if self.mem.any_taken(addr, range.len()) {
            Pages::Direct
        } else {
            Pages::Reserved
        }
    }

    fn expand_or_move(&mut self, plan: Plan) -> Answer {
        let q = plan.request;
        let (addr, end) = q.range.bounds();
        let tail = self.image_tail(&plan)?;
        let mut shared_copy = false;
        for s in self.vm.segments_in(q.range) {
            if s.dev.is_some() {
                return Err(self.limit_halt("mremap", "that moves a mapping of a device", ""));
            }
            shared_copy |= s.shared && s.object.is_none();
        }
        let pages = self.source_pages(q.range);
        if !matches!(q.place, Place::At(_)) && q.source == Source::Unmap && self.grow_in_place(q, &pages, tail.as_ref())? {
            return Ok(addr);
        }
        if q.place == Place::InPlace
            || self.vm.len().saturating_add(MOVE_ROOM) >= MAPPINGS_MOST
            || (matches!(pages, Pages::Lazy) && q.source == Source::Unmap && self.mem.lazy_split_refused(addr, end, 1))
        {
            return Err(Errno::ENOMEM.into());
        }
        if self.holds_shared_file(addr, end) {
            return Err(self.limit_halt("mremap", "of a shared mapping of a file that moves", ""));
        }
        if shared_copy {
            return Err(self.limit_halt("mremap", "of a shared copy", ""));
        }
        let to = self.move_target(&plan, &pages)?;
        if let Err(e) = self.read_image_pages(to.saturating_add(q.range.len()), to.saturating_add(q.new_len), tail.as_ref()) {
            self.rollback_placement(to, q.new_len);
            return Err(e);
        }
        self.transfer_pages(q, &pages, to)?;
        self.finish_move(plan, to, tail.as_ref())
    }

    fn grow_in_place(&mut self, q: Remap, pages: &Pages, tail: Option<&Tail>) -> Result<bool, Halt> {
        let (addr, end) = q.range.bounds();
        let grown = addr.saturating_add(q.new_len);
        let extra = grown.abs_diff(end);
        match pages {
            Pages::Lazy => {
                if !self.mem.lazy_range(end, grown) || !self.mem.lazy_vacant(end, grown) || !self.mem.lazy_map(end, grown) {
                    return Ok(false);
                }
                self.mem.share_grow(end, grown);
            }
            Pages::Direct | Pages::Reserved => {
                if grown > self.stack_lo || self.overlaps(end, grown) || matches!(pages, Pages::Direct) && !self.mem.take(end, extra) {
                    return Ok(false);
                }
                self.claim(end, grown);
                self.core.invalidate(end, extra);
            }
        }
        self.mem.guard_grown(end, grown);
        if let Err(e) = self.read_image_pages(end, grown, tail) {
            self.rollback_placement(end, extra);
            return Err(e);
        }
        if self.vm.holds(end.saturating_sub(1)) {
            self.vm.extend(addr, end, grown);
        } else {
            let prot = self.protection_at(end.saturating_sub(PAGE));
            self.vm.map(end, grown, Seg::anonymous(prot));
        }
        self.grown(end, grown);
        Ok(true)
    }

    fn move_target(&mut self, plan: &Plan, pages: &Pages) -> Answer {
        let q = plan.request;
        if let Place::At(dest) = q.place {
            let (target, end) = dest.bounds();
            if !self.mem.lazy_range(target, end) {
                return Err(self.limit_halt("mremap", "to an address outside the direct region and the lazy areas", ""));
            }
            self.unmap(dest)?;
            return self.mem.lazy_map(target, end).then_some(target).ok_or(Errno::ENOMEM.into());
        }
        if let Some(at) = plan.hint {
            let end = at.saturating_add(q.new_len);
            if self.mem.lazy_vacant(at, end) && self.mem.lazy_map(at, end) {
                return Ok(at);
            }
        }
        if !matches!(pages, Pages::Lazy) && q.new_len < LAZY_MIN {
            if let Ok(at) = self.place_direct(q.new_len, if matches!(pages, Pages::Reserved) { Allocation::Reserve } else { Allocation::Take }) {
                return Ok(at);
            }
        }
        self.place_lazy(q.new_len).ok_or(Errno::ENOMEM.into())
    }

    fn transfer_pages(&mut self, q: Remap, pages: &Pages, to: u64) -> Result<(), Halt> {
        let (addr, end) = q.range.bounds();
        let old = q.range.len();
        if matches!(pages, Pages::Lazy) {
            if !self.mem.lazy_move(addr, to, old) {
                return Err(Halt::memory("mremap: the page map of the core has no memory for the pages that move"));
            }
            self.mem.share_grow(to.saturating_add(old), to.saturating_add(q.new_len));
            if q.source == Source::Keep {
                // Faults at the old address still need the shared object.
                for (a, b, s) in self.vm.slice(addr, end) {
                    if let Some(object) = s.object {
                        self.mem.share(a, b, object, s.prot & PROT_EXEC != 0, !s.read_only);
                    }
                }
            }
        } else {
            if to < self.mem.lazy_lo() {
                self.core.invalidate(to, q.new_len);
            }
            if self.mem.copy_direct(to, addr, old).is_none() {
                self.rollback_placement(to, q.new_len);
                return Err(if self.mem.take_short() { Errno::ENOMEM } else { Errno::EFAULT }.into());
            }
            self.mem.guard_copy(addr, end, to);
        }
        Ok(())
    }

    fn finish_move(&mut self, plan: Plan, to: u64, tail: Option<&Tail>) -> Answer {
        let q = plan.request;
        let (addr, end) = q.range.bounds();
        let start = to.saturating_add(q.range.len());
        let grown = to.saturating_add(q.new_len);
        if tail.is_none() {
            self.mem.guard_grown(start, grown);
        } else {
            self.mem.guard(start, grown, self.protection_at(start.saturating_sub(PAGE)));
        }
        if self.heap_or_stack(addr, end) {
            for (lo, hi) in self.implicit_parts(addr, end).iter() {
                let prot = self.protection_at(lo);
                self.vm.map(to.saturating_add(lo.abs_diff(addr)), to.saturating_add(hi.abs_diff(addr)), Seg::anonymous(prot));
            }
        }
        let carried = self.carried(addr, end, to);
        self.vm.copy_to(q.range, to, |lo, hi| !plan.direct_source && self.mem.held_pages(lo, hi) != 0);
        self.vm.extend(to, start, grown);
        #[cfg(feature = "aarch32")]
        for (a, b, s) in self.vm.slice(to, grown) {
            self.mem.protect(a, b, s.prot);
        }
        if q.source == Source::Keep && plan.image {
            for (lo, hi, s) in self.vm.slice(addr, end) {
                if let Some(name) = s.name {
                    self.read_image_pages(lo, hi, Some(&(name, s.offset)))?;
                }
            }
        } else if let Err(halt) = self.release_source(q.range, q.source) {
            self.rollback_placement(to, q.new_len);
            return Err(halt);
        }
        self.moved(carried);
        self.grown(start, grown);
        Ok(to)
    }

    // A stop on the tail or the old pages still lets this move finish, including its mapping metadata.
    fn release_source(&mut self, range: PageRange, source: Source) -> Result<(), Halt> {
        let (addr, end) = range.bounds();
        let result = match source {
            Source::Unmap => self.unmap(range),
            Source::Keep if self.filed.overlaps(addr, end) => self.discard(range),
            Source::Keep => Ok(()),
        };
        if let Err(stop @ Halt::Stop(_)) = result {
            self.halt(stop);
            return Ok(());
        }
        result
    }
}
