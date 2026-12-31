#![forbid(unsafe_code)]

use crate::answer::Answer;
use crate::syscall::calls::identity_state;
use crate::{page_up, Proc};
use armuser_linux_logic::args::Args;

impl Proc {
    pub(crate) fn brk(&mut self, [addr, ..]: Args) -> Answer {
        // A refused request returns the unchanged break.
        if addr < self.brk_lo || addr > self.heap_limit() {
            return Ok(self.brk);
        }
        let old = page_up(self.brk);
        let new = page_up(addr);
        if addr > self.brk {
            if !identity_state::address_space(self, addr.abs_diff(self.brk)) || (new > old && !self.extend_heap(old, new)) {
                return Ok(self.brk);
            }
        } else if new < old {
            // A fixed mapping inside the heap leaves with the pages above the new break.
            if self.mem.paged() {
                if !self.mem.lazy_unmap(new, old) {
                    return Ok(self.brk);
                }
            } else {
                self.mem.give(new, old.abs_diff(new));
            }
            self.forget(new, old);
        }
        self.brk = addr;
        Ok(addr)
    }

    fn heap_limit(&self) -> u64 {
        // A hint below the program does not limit the heap above it.
        if self.mem.paged() {
            self.vm.above(page_up(self.brk).saturating_sub(1)).map_or(self.stack_lo, |(start, _)| start.min(self.stack_lo))
        } else {
            self.maps.get(self.maps.partition_point(|m| m.1 <= self.brk_lo)).map_or(self.stack_lo, |m| m.0)
        }
    }

    fn extend_heap(&mut self, old: u64, new: u64) -> bool {
        let mapped =
            if self.mem.paged() { self.mem.lazy_vacant(old, new) && self.mem.lazy_map(old, new) } else { self.mem.take(old, new.abs_diff(old)) };
        if mapped {
            self.mem.guard(old, new, 3);
            #[cfg(feature = "aarch32")]
            self.mem.protect(old, new, 3);
        }
        mapped
    }
}
