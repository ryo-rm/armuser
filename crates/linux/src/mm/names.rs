#![forbid(unsafe_code)]

use super::LAZY_MIN;
use crate::{page_up, Proc};
use armuser_linux_logic::addr::untagged;
use armuser_linux_logic::args::Args;
use armuser_linux_logic::mm::map::{MAP_ANONYMOUS, MAP_FIXED, MAP_FIXED_NOREPLACE, MAP_SHARED, USER_SPACE};
use armuser_linux_logic::mm::remap::{MREMAP_DONTUNMAP, MREMAP_FIXED};

// Taking direct pages displaces any lazy pages borrowing them. Name their bytes before dispatch.
impl Proc {
    pub(crate) fn name_brk(&self, &[addr, ..]: &Args) {
        if !self.mem.paged() && addr > self.brk {
            let start = page_up(self.brk);
            self.mem.name_lent(start, page_up(addr).saturating_sub(start));
        }
    }

    pub(crate) fn name_mmap(&self, &[addr, len, prot, flags, ..]: &Args) {
        if self.mem.paged() {
            return;
        }
        let len = page_up(len.min(USER_SPACE));
        if flags & (MAP_FIXED | MAP_FIXED_NOREPLACE) != 0 {
            if addr < self.mem.lazy_lo() {
                self.mem.name_lent(addr, len);
            }
            return;
        }
        let kind = flags & (MAP_SHARED | MAP_ANONYMOUS);
        if prot & 7 == 0 && kind == MAP_ANONYMOUS {
            return;
        }
        let at = self.hinted(addr, len).or_else(|| {
            let shared = kind == MAP_SHARED | MAP_ANONYMOUS;
            if (shared && self.mem.lazy_gap(len).is_some()) || (len >= LAZY_MIN && flags & MAP_ANONYMOUS != 0) {
                return None;
            }
            self.gap(len)?.checked_sub(len)
        });
        if let Some(at) = at.filter(|&at| at < self.mem.lazy_lo()) {
            self.mem.name_lent(at, len);
        }
    }

    pub(crate) fn name_mprotect(&self, &[addr, len, prot, ..]: &Args) {
        let addr = untagged(addr);
        if !self.mem.paged() && prot & 7 != 0 && addr < self.mem.lazy_lo() {
            self.mem.name_lent(addr, page_up(len.min(USER_SPACE)));
        }
    }

    pub(crate) fn name_mremap(&self, &[addr, old, new, flags, target, _]: &Args) {
        let addr = untagged(addr);
        if self.mem.paged() {
            return;
        }
        let new = page_up(new.min(USER_SPACE));
        if flags & MREMAP_FIXED != 0 {
            if target < self.mem.lazy_lo() && self.filed.overlaps(addr, addr.saturating_add(old)) {
                self.mem.name_lent(target, new);
            }
        } else if addr < self.mem.lazy_lo() {
            let old = page_up(old.min(USER_SPACE));
            if new > old || flags & MREMAP_DONTUNMAP != 0 {
                self.mem.name_lent(addr.saturating_add(old), new.saturating_sub(old));
                if new < LAZY_MIN {
                    if let Some(hi) = self.gap(new) {
                        self.mem.name_lent(hi.abs_diff(new), new);
                    }
                }
            }
        }
    }
}
