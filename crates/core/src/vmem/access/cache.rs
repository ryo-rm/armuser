#![forbid(unsafe_code)]

use super::*;

use super::span::NearPage;

pub(crate) const NEAR: usize = 64;
// The pages remembered for one kind of access, one slot per page number modulo NEAR.
//
// What makes an entry safe to use is the pin (engine.rs): the memory a layout names stays while a running cpu may hold that layout, which is
// until the cpu's next check point, whichever layout it loaded in between. So Mem fills the table from the layout published last (learn)
// and empties it at every check point (checkpoint). The changes that take a page or a permission away (an unmap, a map over a mapping, a
// protect that removes a right) wait for a check point of every running cpu before they return (memory.rs, edit), so no entry is used
// after such a call has returned; the changes that only add do not wait, and an entry they leave behind names memory and a right that
// the new layout has too.
// The tables belong to the cpu (Remembered, in the Kept of engine.rs) and outlive a run, so that a short run
// does not refill their 2 KiB. A cpu that does not run is not waited for, so a run takes the tables over only if the layout it loads at its
// start (Pin::new, under the running flag) is the one under which they were filled (Remembered::start): no layout was published in
// between, so nothing a table names was freed, and a change published from here on waits for this run as for any other. Any other
// layout empties them, also one that only added: a run does not look at what changed. (The attention word would not do instead: a
// change publishes its layout before it raises the word, and a run that starts in between is not waited for.)
// proofs/core/CoreMap.tla has the tables as th[c].nr and th[c].nw with the generation th[c].ng: SLay keeps or empties them, Check fills
// them, CA2 empties them; the mutations keep_near (tables that survive the check point), kept_any_layout (tables taken over on any
// layout) and near_unwatched (tables taken over by a run with a hook) show what goes wrong otherwise.
#[repr(transparent)]
pub(super) struct Near([NearPage; NEAR]);
impl Near {
    pub(super) const EMPTY: Near = Near([NearPage::EMPTY; NEAR]);
    #[cfg(kani)]
    pub(super) fn empty_at(&self, slot: usize) -> bool {
        self.0.get(slot).is_some_and(|entry| entry.is_empty())
    }

    // The host address of the n <= 16 bytes at a, when the page of a is remembered and the bytes end inside it.
    #[inline(always)]
    pub(super) fn at(&self, a: u64, n: u32) -> Option<Span> {
        let e = self.0.get(offset(a >> 12) & (NEAR - 1))?;
        e.at(a, n)
    }
    // Remember host, PAGE bytes or more, as the page with the number page. A shorter span is not remembered.
    #[inline(always)]
    pub(super) fn put(&mut self, page: u64, host: Span) {
        let Some(value) = NearPage::new(page, host) else { return };
        if let Some(entry) = self.0.get_mut(offset(page) & (NEAR - 1)) {
            *entry = value;
        }
    }
}

// What a cpu remembers of the page map: the pages for loads and for stores, and the generation of the layout its pin held when a page
// was last added (the head of Near). A table that holds a page was filled under the layout the pin holds now: a check point, the one
// place where the pin moves, empties both. used = a table may hold a page.
pub struct Remembered {
    pub(super) rd: Near,
    pub(super) wr: Near,
    pub(super) gen: u64,
    pub(super) used: bool,
    #[cfg(feature = "aot")]
    code: JitCode,
    #[cfg(feature = "aot")]
    code_used: bool,
    // jit/: with shared memory, the cpu's counts of its entries into pages without compiled code (jit/heat.rs). Kept from run to run and
    // across check points.
    #[cfg(all(feature = "jit", armuser_shared_memory))]
    heat: crate::jit::Heat,
}

// jit/: the decoded pages of the page map that compiled code may continue in without the run loop, one slot per page number
// modulo JIT_CODE, an entry of NEAR_ENTRY bytes with the page number at 0 and the address of the decoded page at 8. Only the page the cursor
// of the run loop is in enters it (jit/mod.rs, enter), so it holds pages that the code table held when this cpu read them from it, after the
// test of the right to execute (memory.rs, fetch_slow), since its last check point. It is emptied where the cursor's page is given up:
// at every check point, which takes the attention bits that announce a retired page or a lost right to execute, and at the start of a
// run that does not keep the page its last run ended in (engine.rs, Pin::new). So a page it holds is not freed while it holds it, and
// compiled code, which polls the attention word before each transfer, never continues in a page after the change that dropped it
// or took its right to execute away has been noted.
#[cfg(feature = "aot")]
#[derive(Clone, Copy)]
#[repr(C)]
struct CodePage {
    page: u64,
    pg: usize,
}
#[cfg(feature = "aot")]
const _: () =
    assert!(core::mem::offset_of!(CodePage, page) == 0 && core::mem::offset_of!(CodePage, pg) == 8 && core::mem::size_of::<CodePage>() == NEAR_ENTRY);
#[cfg(feature = "aot")]
pub(crate) const JIT_CODE: usize = 1024;
#[cfg(feature = "aot")]
#[repr(transparent)]
struct JitCode([CodePage; JIT_CODE]);
#[cfg(feature = "aot")]
impl JitCode {
    const EMPTY: JitCode = JitCode([CodePage { page: NO_PAGE, pg: 0 }; JIT_CODE]);
}

impl Remembered {
    pub const NONE: Remembered = Remembered {
        rd: Near::EMPTY,
        wr: Near::EMPTY,
        gen: 0,
        used: false,
        #[cfg(feature = "aot")]
        code: JitCode::EMPTY,
        #[cfg(feature = "aot")]
        code_used: false,
        #[cfg(all(feature = "jit", armuser_shared_memory))]
        heat: crate::jit::Heat::EMPTY,
    };
    // jit/: the run gives up the page its cursor was in (Pin::new, and every check point through forget).
    #[cfg(feature = "aot")]
    pub(crate) fn forget_code(&mut self) {
        if self.code_used {
            self.code = JitCode::EMPTY;
            self.code_used = false;
        }
    }
    // A run starts on the layout of generation gen: the tables stay if they were filled under that layout, and a run with a hook
    // starts with none, because the hook is told of every access to the page map.
    #[inline(always)]
    pub(super) fn start(&mut self, gen: u64, hook: Option<crate::api::Hook>) {
        if self.used && (self.gen != gen || hook.is_some()) {
            self.forget();
        }
    }
    // Out of line: rare.
    #[cold]
    #[inline(never)]
    pub(super) fn forget(&mut self) {
        if self.used {
            self.rd = Near::EMPTY;
            self.wr = Near::EMPTY;
            self.used = false;
        }
        #[cfg(feature = "aot")]
        self.forget_code();
    }
}

impl Mem<'_> {
    #[inline(always)]
    pub(super) fn cached(&mut self, a: u64, n: u32, access: Access) -> Option<Span> {
        let kept = self.pin.near();
        if access == Access::Write {
            kept.wr.at(a, n)
        } else {
            kept.rd.at(a, n)
        }
    }
    // The access of n <= 16 bytes at a missed the direct region and the remembered pages: look the page up in the layout published last
    // and remember it, when the access lies in one page of the page map that grants the access. On a miss the slow
    // side makes the access or records the fault. A run with a hook remembers nothing, because the hook is
    // told of every access to the page map.
    #[cold]
    #[inline(never)]
    fn learn(&mut self, a: u64, n: u32, access: Access) -> Option<()> {
        if self.cx.hook.is_some() || (a & (PAGE - 1)) + u64::from(n) > PAGE {
            return None;
        }
        let host = page_at(self.pin.latest(), a, access.permission())?;
        let gen = self.pin.layout().gen();
        let kept = self.pin.near();
        kept.used = true;
        kept.gen = gen;
        let near = if access == Access::Write { &mut kept.wr } else { &mut kept.rd };
        near.put(a >> 12, host);
        Some(())
    }
    // The host address of the n <= 16 bytes at a, an address outside the direct region, in a remembered page or one that can be remembered.
    #[inline(always)]
    pub(super) fn near(&mut self, a: u64, n: u32, access: Access) -> Option<Span> {
        if let Some(hit) = self.cached(a, n, access) {
            return Some(hit);
        }
        self.learn(a, n, access)?;
        self.cached(a, n, access)
    }
    // jit/: the addresses of the remembered pages for loads and for stores, and of the engine's count of decoded pages of the page map,
    // which a store through a remembered page tests (store_page).
    #[cfg(feature = "aot")]
    pub fn near_addrs(&mut self) -> (usize, usize, usize, usize) {
        let nlive = core::ptr::from_ref(&self.pin.engine().nlive).expose_provenance();
        let kept = self.pin.near();
        ((&raw mut kept.rd).expose_provenance(), (&raw mut kept.wr).expose_provenance(), nlive, core::ptr::from_ref(&kept.code).expose_provenance())
    }
    #[cfg(feature = "aot")]
    pub fn jit_extents(&mut self) -> (usize, u32) {
        let ext = self.pin.layout().extents();
        if cfg!(armuser_shared_memory) || self.cx.hook.is_some() || ext.is_empty() {
            return (0, 0);
        }
        let Ok(count) = u32::try_from(ext.len()) else { return (0, 0) };
        let view = (ext.as_ptr().expose_provenance(), count);
        let gen = self.pin.layout().gen();
        let kept = self.pin.near();
        kept.gen = gen;
        kept.used = true;
        view
    }
    // jit/: the page the cursor of the run loop is in now, a page of the page map with the number page, enters the table of
    // Remembered::code. pg is its address (engine.rs, PageHead::addr).
    #[cfg(feature = "aot")]
    pub fn jit_code_put(&mut self, page: u64, pg: usize) {
        let kept = self.pin.near();
        kept.code_used = true;
        if let Some(entry) = kept.code.0.get_mut(offset(page) & (JIT_CODE - 1)) {
            *entry = CodePage { page, pg };
        }
    }
    // jit/: with shared memory, the cpu's counts of its entries into pages (jit/heat.rs).
    #[cfg(all(feature = "jit", armuser_shared_memory))]
    pub fn jit_heat(&mut self) -> &mut crate::jit::Heat {
        &mut self.pin.near().heat
    }
}
