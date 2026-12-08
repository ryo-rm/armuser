// The compiler to WebAssembly (feature "jit", include/armuser/jit.h; off for an engine until armu_jit_enable): one wasm function per decoded
// page, of the direct region or of the page map, entered from the non-exact run loop at block boundaries. The state stays in CpuState; an
// instruction the compiler does not handle calls armu_jit_step, which runs it through the interpreter's functions. Generated code uses tail
// calls, and with the feature wasm-float a page with a vector FP form of vfp uses fixed-width SIMD (relaxed SIMD only with the feature
// wasm-relaxed-simd, for FMLA and FMLS, after the check of relaxed.rs passed). Everything the
// compiler keeps belongs to an engine (stats.rs, EngineJit; the filter of the code table and the installed modules, engine.rs) but the map
// of the function-table slots and their range, which are the module instance's (engine.rs, slots_take). Compiled code names no slot: it reads the slot of
// a page from the page (E::link).
//
// Ahead of time (feature "aot", which "jit" includes): compiled code does not depend on where its page lies (guest addresses are the base
// of the running page, JitCtx::base, plus a constant), only on the page's words and the entries asked for when it was made. A run can record
// each page's code with the key of its page (key), and a later run, of a build with or without the compiler, installs modules of such code by
// key (armu_aot_install): a decoded page whose words give an installed key, and are the words the host recorded with the code
// (armu_aot_compare), runs that code; any other page is interpreted or, with the compiler on, compiled as before. A page the guest rewrites is a new decoded page (memory.rs, invalidate_pages), which is looked up
// again by its new words.
#[cfg(target_feature = "atomics")]
compile_error!("compiled code tests the filter of the code table without a lock (FILTER), which needs a memory no other thread writes");
#[cfg(not(target_family = "wasm"))]
compile_error!("the features jit and aot are for WebAssembly targets");
// The offset of a field of JitCtx.
#[cfg(feature = "jit")]
macro_rules! ctx {
    ($f:ident) => {
        core::mem::offset_of!(JitCtx, $f) as u32
    };
}

#[cfg(feature = "jit")]
mod container;
mod control;
#[cfg(feature = "jit")]
mod emit;
mod exec;
// WebAssembly's floating-point instructions appear in compiled code with the feature wasm-float only (fp.rs).
#[cfg(all(feature = "jit", feature = "wasm-float"))]
mod fp;
#[cfg(feature = "jit")]
mod int;
mod key;
#[cfg(feature = "jit")]
mod mem;
#[cfg(feature = "wasm-relaxed-simd")]
mod relaxed;
mod stats;
#[cfg(all(armuser_test_entries, feature = "wasm-relaxed-simd"))]
pub(crate) use control::has_installed;
#[cfg(all(armuser_test_entries, feature = "wasm-relaxed-simd"))]
pub(crate) use relaxed::set_skew as relaxed_skew;

use crate::engine::{slots_give, slots_take, Block, Page, RawEngine, Table};
use crate::state::*;
use crate::vmem::Mem;
#[cfg(feature = "jit")]
use container::compile_page;
pub use control::{after_restore, clear, forget_slots, install, slots, stats, AotEntry, JitStats};
#[cfg(feature = "jit")]
pub use control::{disable, enable, record};
pub(crate) use control::{engine_freed, Installed, Module};
#[cfg(feature = "jit")]
use core::sync::atomic::AtomicU32;
use core::sync::atomic::Ordering::Relaxed;
use exec::exec_one;
use key::key;
pub use key::{header, AotHeader};
pub use stats::EngineJit;
use stats::{AOT_LOADS, AOT_LOOKUPS, AOT_MATCHES, AOT_MISMATCHES, ENTRIES, INSNS, LINKS, MISSES, NO_SLOT, REFUSED};

// What compiled code and armu_jit_step share with the run loop. The generated code addresses the fields by offset_of (ctx), so the
// layout follows the pointer width; the offsets given are those of wasm32.
#[repr(C)]
pub struct JitCtx {
    pub used: u64,       // 0: instructions executed in the run
    pub limit: u64,      // 8
    pub dlo: u64,        // 16: the direct view (vmem.rs, View); without one, the layout's base, for LINK
    pub dsize: u64,      // 24
    pub host: usize,     // 32
    pub rd_ok: u32,      // 36
    pub wr_ok: u32,      // 40
    pub attn: usize,     // 44: address of the attention word
    pub mem: usize,      // 48: the Mem of the run, for armu_jit_step
    pub slots: usize,    // 52: the slots of the direct region in the layout of the run (engine.rs, Slot), for links to other pages
    pub nslots: u32,     // 56
    pub links: u64,      // 64: transfers to another page's compiled code without the run loop
    pub near_rd: usize,  // 72: the pages of the page map the run remembers for loads and for stores (vmem.rs, Near)
    pub near_wr: usize,  // 76
    pub nlive: usize,    // 80: address of the engine's count of decoded pages of the page map (compiled stores test the filter instead)
    pub trap: u32,       // 84: the run traps mrs and msr (ARMU_RUN_TRAP_SYSREG)
    pub code: usize,     // 88: the pages of the page map compiled code may continue in (vmem.rs, JitCode)
    pub page: usize,     // 92: the decoded page of the running compiled code, whose records armu_jit_step reads
    pub jit_off: u32,    // 96: where a decoded page holds the table index of its compiled code (engine.rs, JIT_OFF)
    pub code_map: usize, // 100: the filter of the code table (engine.rs, Table::filter; FILTER below)
    // Counted by compiled code only in a build with ARMU_JIT_COUNT set (COUNT): tests of the floating-point guard, the tests that
    // failed, vector FP instructions completed inline, those a lane's class sent to the helper, those a sum on a midpoint sent to it, and
    // fused ones completed inline after the full test of their operands (fused_bad).
    pub fp_tests: u64,    // 104
    pub fp_fails: u64,    // 112
    pub fp_inline: u64,   // 120
    pub fp_fallback: u64, // 128
    pub fp_mid: u64,      // 136
    pub fp_zero: u64,     // 144
    pub base: u64,        // 152: the guest address of the running compiled page
    pub prof: usize,      // 160: unused, 0; kept so that the offsets after it, which compiled code holds, stay
    pub flo: u64,         // 168: the frame view (vmem.rs, FrameView): the region, its table and the clean bit
    pub fsize: u64,       // 176
    pub ftable: usize,    // 184
    pub fclean: usize,    // 188
}
#[cfg(target_pointer_width = "32")]
const _: () = assert!(
    core::mem::offset_of!(JitCtx, slots) == 52
        && core::mem::offset_of!(JitCtx, nslots) == 56
        && core::mem::offset_of!(JitCtx, links) == 64
        && core::mem::offset_of!(JitCtx, near_rd) == 72
        && core::mem::offset_of!(JitCtx, near_wr) == 76
        && core::mem::offset_of!(JitCtx, nlive) == 80
        && core::mem::offset_of!(JitCtx, trap) == 84
        && core::mem::offset_of!(JitCtx, code) == 88
        && core::mem::offset_of!(JitCtx, page) == 92
        && core::mem::offset_of!(JitCtx, jit_off) == 96
        && core::mem::offset_of!(JitCtx, code_map) == 100
        && core::mem::offset_of!(JitCtx, fp_tests) == 104
        && core::mem::offset_of!(JitCtx, fp_fallback) == 128
        && core::mem::offset_of!(JitCtx, fp_mid) == 136
        && core::mem::offset_of!(JitCtx, fp_zero) == 144
        && core::mem::offset_of!(JitCtx, base) == 152
        && core::mem::offset_of!(JitCtx, prof) == 160
        && core::mem::offset_of!(JitCtx, flo) == 168
        && core::mem::offset_of!(JitCtx, fsize) == 176
        && core::mem::offset_of!(JitCtx, ftable) == 184
        && core::mem::offset_of!(JitCtx, fclean) == 188
);
// A page is compiled again, with the words asked for added as entries, after this many entries at words that are not entries, at most
// REDO_MAX times.
#[cfg(feature = "jit")]
const REDO: u32 = 16;
#[cfg(feature = "jit")]
const REDO_MAX: u32 = 8;
// In heat while the page has no compiled code: the page was looked up among the installed pages.
const LOOKED: u32 = 1 << 31;

const MISS: i64 = 2; // like INTERP, at a word that is not an entry

fn set_view(ctx: &mut JitCtx, m: &Mem) {
    let (lo, size, host, prot) = m.direct_view();
    let ok = size >= 32;
    // The slots are indexed from the layout's base. An empty view (a frame region) fails every direct access whatever its lo.
    ctx.dlo = if size == 0 { m.layout().dlo } else { lo };
    ctx.dsize = size;
    ctx.host = host;
    ctx.rd_ok = (ok && prot & ARMU_PROT_R != 0) as u32;
    ctx.wr_ok = (ok && prot & ARMU_PROT_W != 0) as u32;
    (ctx.flo, ctx.fsize, ctx.ftable, ctx.fclean) = m.frame_view();
    let slots = m.layout().slots();
    ctx.slots = slots.as_ptr() as usize;
    ctx.nslots = slots.len() as u32;
}

// The page that holds pc, as the slot of the run's layout holds it now or, on the page map, the table of the pages compiled code may
// continue in (vmem.rs, JitCode), and its base.
#[cfg(feature = "jit")]
fn page_at<'r>(m: &mut Mem<'r>, pc: u64) -> Option<(Page<'r>, u64)> {
    let l = m.layout();
    let off = pc.wrapping_sub(l.dlo);
    if off >= l.dsize {
        return Some((Page::at_addr(m.jit_code_at(pc >> 12))?, pc & !(PAGE - 1)));
    }
    let r = l.slots().get(usize::try_from(off >> 12).ok()?)?.get();
    Some((m.engine().page(r)?, l.dlo + (off & !(PAGE - 1))))
}

// FILTER: for the stores of compiled code to the page map, the decoded pages of the engine's code table counted by their page number modulo
// CODE_MAP_SIZE (engine.rs, Table::filter). A page is counted from before its bytes are read (memory.rs, fetch_slow, as nlive counts it) until
// it is freed (engine.rs, free_page), which is after every cpu was told that it went. A compiled store to a page whose count is 0 needs no
// invalidation (memory.rs, invalidate_pages, would find no decoded page there), so it is made inline; any other goes to the helper, which
// makes it as the interpreter does. The module's memory is not shared (the compile_error above): no other thread decodes between the test
// and the store. The engine has the filter from the first time it may enter compiled code (control.rs, filter), counted then from the code
// table.
const CODE_MAP_SIZE: usize = 1 << 16;

pub(crate) fn code_map_add(t: &mut Table, page: u64) {
    if let Some(c) = t.filter.get_mut(page as usize & (CODE_MAP_SIZE - 1)) {
        *c = c.wrapping_add(1);
    }
}

// A decoded page is freed (engine.rs, free_page), with its slot of compiled code, the emitted bytes of its own code (0 for none or the code of
// an installed module, whose slots live with the module) and, for a page of the code table, its page number + 1: no cpu can enter the code
// any more, so the host releases the slot, and the page leaves the filter.
pub(crate) fn freed(e: &RawEngine, filter: &mut Block<u32>, idx: u32, mpage: u64, bytes: u32) {
    if bytes != 0 && idx != 0 && idx != u32::MAX {
        release(e, idx, 1);
        e.jit.unhold(bytes as u64);
    }
    if mpage != 0 {
        if let Some(c) = filter.get_mut((mpage - 1) as usize & (CODE_MAP_SIZE - 1)) {
            *c = c.saturating_sub(1);
        }
    }
}

// The host releases n slots from slot (jit.h, armu_jit_release), and they are free again.
fn release(e: &RawEngine, slot: u32, n: u32) {
    crate::api::jit_release(e, slot, n);
    slots_give(slot, n);
}

// Whether a page without installed code goes on to be compiled.
#[cfg(feature = "jit")]
fn compiling(e: &RawEngine) -> bool {
    e.jit.compile.load(Relaxed)
}
#[cfg(not(feature = "jit"))]
fn compiling(_e: &RawEngine) -> bool {
    false
}

// The slot of the installed code of the decoded page at base, or None. The page's words are read once, here, when the run first enters the
// page; the page then keeps what was found (its slot) until it is freed or the engine's compiled code is cleared (control.rs, sweep). A key
// found is not trusted alone: the host compares the words with those recorded for the code (jit.h, armu_aot_compare), which it keeps outside
// the module's memory, and a page whose words differ is not entered there. The instance of the module that holds the code is made the first
// time a page of it is found, into slots the core names.
fn installed(m: &mut Mem, page: Page<'_>, base: u64) -> Option<u32> {
    let e = m.engine();
    if e.lock().jit_parts().1.is_empty() {
        return None;
    }
    let mut words = [0u32; PAGE_WORDS];
    let keyed = crate::memory::fill_whole(e, page, base, &mut words)?;
    e.jit.bump(AOT_LOOKUPS, 1);
    if !keyed {
        return None;
    }
    let (k0, k1) = key(&words, e.features_off(), m.frame_view().1 != 0);
    let (module, function, Module { slot, count }) = e.lock().jit_parts().1.find(k0, k1)?;
    if !crate::api::aot_compare(e, module, function, &words) {
        e.jit.bump(AOT_MISMATCHES, 1);
        return None;
    }
    e.jit.bump(AOT_MATCHES, 1);
    if slot != 0 {
        return Some(slot + function);
    }
    let Some(first) = slots_take(count) else {
        // A page that compiling goes on to try is counted there (container.rs, compile_page), once.
        if !compiling(e) {
            e.jit.bump(NO_SLOT, 1);
        }
        return None;
    };
    if !crate::api::jit_load(e, first, count, &[], module) {
        slots_give(first, count);
        e.jit.bump(REFUSED, 1);
        return None;
    }
    e.jit.bump(AOT_LOADS, 1);
    let at = e.lock().jit_parts().1.loaded(module, first);
    if at != first {
        // A cpu entered a page of the module while the host loaded it: the module has its instance already, and this one goes.
        release(e, first, count);
    }
    Some(at + function)
}

#[cfg(feature = "jit")]
fn mark(want: &[AtomicU32; PAGE_WORDS / 32], k: usize) {
    if let Some(w) = want.get(k / 32) {
        w.store(w.load(Relaxed) | 1 << (k % 32), Relaxed);
    }
}

// The run loop at a block boundary with pc in page (based at base), which the cursor holds. None: not entered. Some(interp): entered; st.pc is
// where the run goes on, and interp says that the instruction there must run in the interpreter first.
#[inline(never)]
pub(crate) fn enter(st: &mut CpuState, m: &mut Mem, page: Page<'_>, base: u64, pc: u64, used: &mut u64, limit: u64) -> Option<bool> {
    let (slot, heat, want) = page.jit();
    let mut idx = slot.load(Relaxed);
    if idx == u32::MAX {
        return None;
    }
    let k = ((pc - base) >> 2) as u32;
    if idx == 0 {
        let h = heat.load(Relaxed);
        if h & LOOKED == 0 {
            heat.store(h | LOOKED, Relaxed);
            if let Some(i) = installed(m, page, base) {
                slot.store(i, Relaxed);
                idx = i;
            }
        }
    }
    if idx == 0 {
        #[cfg(not(feature = "jit"))]
        {
            let _ = want;
            slot.store(u32::MAX, Relaxed);
            return None;
        }
        #[cfg(feature = "jit")]
        {
            let j = &m.engine().jit;
            if !j.compile.load(Relaxed) {
                slot.store(u32::MAX, Relaxed);
                return None;
            }
            mark(want, k as usize);
            let h = heat.load(Relaxed);
            heat.store(h.wrapping_add(1), Relaxed);
            if h & !LOOKED < j.threshold.load(Relaxed) {
                return None;
            }
            heat.store(LOOKED, Relaxed);
            let Some((i, bytes)) = compile_page(m, page, base, 0) else {
                slot.store(u32::MAX, Relaxed);
                return None;
            };
            page.jit_bytes().store(bytes, Relaxed);
            slot.store(i, Relaxed);
            idx = i;
        }
    }
    // A page of the page map: compiled code may continue in it from here to the next check point (vmem.rs, JitCode).
    if base.wrapping_sub(m.layout().dlo) >= m.layout().dsize {
        m.jit_code_put(base >> 12, page.addr());
    }
    let j = &m.engine().jit;
    let mut ctx = JitCtx {
        used: *used,
        limit,
        dlo: 0,
        dsize: 0,
        host: 0,
        rd_ok: 0,
        wr_ok: 0,
        attn: m.attn_addr(),
        mem: 0,
        slots: 0,
        nslots: 0,
        links: 0,
        near_rd: 0,
        near_wr: 0,
        nlive: 0,
        trap: (m.cx.flags & ARMU_RUN_TRAP_SYSREG != 0) as u32,
        code: 0,
        page: page.addr(),
        jit_off: crate::engine::JIT_OFF,
        code_map: j.filter.load(Relaxed),
        fp_tests: 0,
        fp_fails: 0,
        fp_inline: 0,
        fp_fallback: 0,
        fp_mid: 0,
        fp_zero: 0,
        base,
        prof: 0,
        flo: 0,
        fsize: 0,
        ftable: 0,
        fclean: 0,
    };
    (ctx.near_rd, ctx.near_wr, ctx.nlive, ctx.code) = m.near_addrs();
    set_view(&mut ctx, m);
    ctx.mem = m as *mut Mem as usize;
    j.bump(ENTRIES, 1);
    let r = crate::api::jit_call(idx, st, &mut ctx, k);
    j.bump(INSNS, ctx.used.wrapping_sub(*used));
    j.bump(LINKS, ctx.links);
    *used = ctx.used;
    if r as i64 == MISS {
        // st.pc is a word that is not an entry of its page's code, this page's or one a link went to: the interpreter runs from there; with
        // the compiler on, that page is compiled again with it after REDO such.
        j.bump(MISSES, 1);
        #[cfg(feature = "jit")]
        redo(m, st, page, base);
        return Some(true);
    }
    Some(r != 0)
}

// A MISS at st.pc after an entry of page (based at base): with the compiler on, the page that holds st.pc is compiled again with it as an
// entry after REDO such. The new code takes the place of the old, whose slot, if it was the page's own, is released.
#[cfg(feature = "jit")]
fn redo(m: &mut Mem, st: &CpuState, page: Page<'_>, base: u64) {
    let (page, base) = if st.pc.wrapping_sub(base) < PAGE {
        (page, base)
    } else {
        match page_at(m, st.pc) {
            Some(x) => x,
            None => return,
        }
    };
    let (slot, heat, want) = page.jit();
    mark(want, ((st.pc.wrapping_sub(base) >> 2) & (PAGE_WORDS as u64 - 1)) as usize);
    let h = heat.load(Relaxed).wrapping_add(1);
    heat.store(h, Relaxed);
    let e = m.engine();
    if e.jit.compile.load(Relaxed) && h & 0xffff >= REDO && (h & !LOOKED) >> 16 < REDO_MAX {
        heat.store(LOOKED | (((h & !LOOKED) >> 16) + 1) << 16, Relaxed);
        let old_bytes = page.jit_bytes().load(Relaxed);
        if let Some((n, bytes)) = compile_page(m, page, base, old_bytes) {
            let old = slot.swap(n, Relaxed);
            page.jit_bytes().store(bytes, Relaxed);
            if old_bytes != 0 && old != 0 && old != u32::MAX {
                release(e, old, 1);
                e.jit.unhold(old_bytes as u64);
            }
        }
    }
}

// armu_jit_step: one instruction through the interpreter, the word k of the running code's page. 0 when it went on to pc + 4.
pub(crate) fn step(k: u32, st: &mut CpuState, m: &mut Mem, ctx: &mut JitCtx, pc: u64) -> u32 {
    let mut next = pc.wrapping_add(4);
    // The page is the one the code was made from, which the run holds as it holds the page it entered or continued in.
    let Some(i) = Page::at_addr(ctx.page).and_then(|p| p.load(k as usize & (PAGE_WORDS - 1)).insn()) else {
        return 1;
    };
    let f = exec_one(i, st, m, pc, &mut next);
    set_view(ctx, m);
    (f != Flow::Next) as u32
}
