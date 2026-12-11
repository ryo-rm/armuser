// With shared memory: what a cpu counts of its entries into decoded pages without compiled code (mod.rs, enter), against the threshold
// (jit.h): a table of PLACES places in the cpu (vmem.rs, Remembered), which only a run of that cpu writes, so that counting an entry is a
// plain load and store of the cpu's own memory. A count in the page itself, as without shared memory, costs a sequentially consistent store
// at every entry (every atomic access of a shared WebAssembly memory is one), which slows every worker that enters the same pages.
//
// A page has the place of its serial (engine.rs, Page::jit_serial) modulo PLACES. Pages decoded one after another have places one after
// another, and a page decoded again (rewritten, or the engine's compiled code forgotten) has a new serial, so a count of a freed page is
// never taken for the page made in its memory. A page whose place another page holds is counted in the page's heat word, by every cpu
// whose place it lacks, and takes the place once that count passes the count of the page that holds it. So two pages that share a place
// both go on to be compiled, and a place held by a page that is gone is taken by the next page that is entered more often.

use core::sync::atomic::AtomicU32;
use core::sync::atomic::Ordering::Relaxed;

// 1024 places of 8 bytes: 8 KiB in each cpu, the count of 1024 pages decoded in a row.
const PLACES: usize = 1024;

#[derive(Clone, Copy)]
struct Place {
    serial: u32, // the page's serial, 0 for none
    n: u32,      // its entries counted here
}

pub struct Heat([Place; PLACES]);

impl Heat {
    pub const EMPTY: Heat = Heat([Place { serial: 0, n: 0 }; PLACES]);

    // An entry of the cpu into the page with the serial s, whose heat word is heat: the entries counted for the page, this one included.
    #[inline(always)]
    pub(super) fn enter(&mut self, s: u32, heat: &AtomicU32) -> u32 {
        let Some(p) = self.0.get_mut(s as usize % PLACES) else { return 0 };
        if p.serial == s {
            p.n = p.n.saturating_add(1);
            return p.n;
        }
        let h = heat.load(Relaxed);
        let n = (h & !super::LOOKED).wrapping_add(1);
        if p.serial == 0 || n > p.n {
            *p = Place { serial: s, n };
        } else {
            heat.store(h.wrapping_add(1), Relaxed);
        }
        n
    }

    // The page with the serial s is counted no more: it got compiled code or was refused. Its place is free.
    #[inline(always)]
    pub(super) fn done(&mut self, s: u32) {
        if let Some(p) = self.0.get_mut(s as usize % PLACES) {
            if p.serial == s {
                *p = Place { serial: 0, n: 0 };
            }
        }
    }
}
