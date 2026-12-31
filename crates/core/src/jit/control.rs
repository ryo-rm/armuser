#![forbid(unsafe_code)]

// The entry points of include/armuser/jit.h behind api.rs and the safe API: the settings of an engine, its installed modules, its counters,
// and the step that forgets all compiled code of the engine (sweep), which each of them takes while no cpu of the engine runs.

use super::stats::*;
use crate::bits::{index as word_index, low32};

#[derive(Clone, Copy, PartialEq)]
enum Slots {
    Release,
    Forget,
}

#[derive(Clone, Copy)]
struct InstalledCode(bool);

use super::{release, PerWorker, Worker, CODE_MAP_SIZE};
#[cfg(armuser_jit_trace)]
use crate::engine::trace;
use crate::engine::{slots_forget, slots_ready, slots_set, Block, MuGuard, RawEngine};
#[cfg(armuser_shared_memory)]
use crate::engine::{Held, PageHead};
use crate::state::*;
use core::sync::atomic::Ordering::Relaxed;
// cfg(armuser_jit_trace): the calls as the events name them (engine/trace.rs, CALL_BEGIN and QEND).
#[cfg(armuser_jit_trace)]
const ENABLE: u32 = 1;
#[cfg(armuser_jit_trace)]
const DISABLE: u32 = 2;
#[cfg(armuser_jit_trace)]
const INSTALL: u32 = 3;
#[cfg(armuser_jit_trace)]
const CLEAR: u32 = 4;

/// An entry of the index of installed modules (`armu_aot_entry`): the key of a page's compiled code, the number of the module that holds the
/// code and the place of its function in the module.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AotEntry {
    pub key0: u64,
    pub key1: u64,
    pub module: u32,
    pub function: u32,
}

// A module of the index: the first slot of its instance (0 while it has none; with shared memory, of each worker's instance) and the functions
// it has (the highest function of its entries + 1), which take that many slots from the first.
#[derive(Clone, Copy)]
pub struct Module {
    pub slot: PerWorker<u32>,
    pub count: u32,
}

// The installed modules of an engine (engine.rs, Shared), under mu: the index in increasing order of key, a copy of the host's, and the modules.
pub struct Installed {
    index: Block<AotEntry>,
    modules: Block<Module>,
}
impl Installed {
    pub const NONE: Installed = Installed { index: Block::empty(), modules: Block::empty() };
    pub(crate) fn is_empty(&self) -> bool {
        self.index.is_empty()
    }
    // The entry of the key, of its lowest module: its module, its function and the module's slots.
    pub(crate) fn find(&self, k0: u64, k1: u64) -> Option<(u32, u32, Module)> {
        let e = self.index.get(self.index.partition_point(|e| (e.key0, e.key1) < (k0, k1)))?;
        if (e.key0, e.key1) != (k0, k1) {
            return None;
        }
        Some((e.module, e.function, *self.modules.get(word_index(e.module))?))
    }
    /// The module has its instance at slot. Its first slot when another entry of the load callback made it already (the host ran a cpu of the
    /// engine from there), in which case slot is not taken and the caller releases it.
    pub(crate) fn loaded(&mut self, module: u32, slot: u32, w: Worker) -> u32 {
        match self.modules.get_mut(word_index(module)) {
            Some(m) if *w.of(&m.slot) == 0 => {
                *w.of_mut(&mut m.slot) = slot;
                slot
            }
            Some(m) => *w.of(&m.slot),
            None => slot,
        }
    }
}

/// The counters of an engine's compiled code (`armu_jit_stats`, jit.h, which says what each counts).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct JitStats {
    pub pages_compiled: u64,
    pub pages_refused: u64,
    pub pages_over_budget: u64,
    pub pages_released: u64,
    pub live_pages: u64,
    pub code_bytes: u64,
    pub entries: u64,
    pub insns: u64,
    pub links: u64,
    pub misses: u64,
    pub aot_lookups: u64,
    pub aot_matches: u64,
    pub aot_loads: u64,
    pub aot_mismatches: u64,
    pub pages_no_slot: u64,
    pub worker_refusals: u64,
    pub load_failures: u64,
    pub last_failure: u64,
    pub failure_serial: u64,
    /// Failed pthread key allocations for the worker cache across all engines in this module.
    pub worker_key_failures: u64,
}

pub fn stats(e: &RawEngine) -> JitStats {
    let j = &e.jit;
    let failure = j.last_failure.load(Relaxed);
    JitStats {
        pages_compiled: j.count(COMPILED),
        pages_refused: j.count(REFUSED),
        pages_over_budget: j.count(OVER_BUDGET),
        pages_released: j.count(RELEASED),
        live_pages: j.live.load(Relaxed),
        code_bytes: j.code_bytes.load(Relaxed),
        entries: j.count(ENTRIES),
        insns: j.count(INSNS),
        links: j.count(LINKS),
        misses: j.count(MISSES),
        aot_lookups: j.count(AOT_LOOKUPS),
        aot_matches: j.count(AOT_MATCHES),
        aot_loads: j.count(AOT_LOADS),
        aot_mismatches: j.count(AOT_MISMATCHES),
        pages_no_slot: j.count(NO_SLOT),
        worker_refusals: j.count(WORKER_REFUSALS),
        load_failures: j.count(LOAD_FAILURES),
        last_failure: failure & 255,
        failure_serial: failure >> 8,
        worker_key_failures: crate::api::worker_key_failures(),
    }
}

// The lock of the engine while no cpu of it runs, after the retired pages were freed (none is kept for a cpu that does not run), or ARMU_ERR_BUSY.
#[cfg(not(armuser_shared_memory))]
fn quiet(e: &RawEngine) -> Result<MuGuard<'_>, i32> {
    let mut g = e.lock();
    if !g.each_cpu(|c| !c.running()) {
        return Err(ARMU_ERR_BUSY);
    }
    g.collect();
    Ok(g)
}
// With shared memory a cpu may start on another thread after the look: every cpu of the engine is held until the caller is done (engine.rs,
// Held), so that no run reads a page's slot while it is emptied, or stores a slot it compiled while the page forgets its code; a run that
// starts meanwhile returns ARMU_ERR_BUSY. The retired pages are freed, as without, before the hold, under which every cpu counts as running.
#[cfg(armuser_shared_memory)]
fn quiet(e: &RawEngine) -> Result<Held<'_>, i32> {
    let mut g = e.lock();
    #[cfg(armuser_jit_trace)]
    let t = trace::Hold::new();
    let busy = !g.each_cpu(|c| !c.running());
    #[cfg(armuser_jit_trace)]
    {
        t.put(trace::QUIET, &[trace::id(e), u32::from(busy)]);
        drop(t);
    }
    if busy {
        return Err(ARMU_ERR_BUSY);
    }
    g.collect();
    let h = g.hold().map_err(|_| ARMU_ERR_BUSY)?;
    #[cfg(armuser_test_entries)]
    super::test_pause();
    Ok(h)
}

fn filter(e: &RawEngine, g: &mut MuGuard) -> Result<(), i32> {
    if g.table().filter.is_empty() {
        let mut f = Block::<u32>::zeroed(CODE_MAP_SIZE).ok_or(ARMU_ERR_NOMEM)?;
        g.each_page(|p, _| {
            if let Some(n) = p.map_page().and_then(|k| f.get_mut(word_index(low32(k)) & (CODE_MAP_SIZE - 1))) {
                *n += 1;
            }
        });
        e.jit.filter.store(f.as_ptr().addr(), Relaxed);
        g.jit_parts().0.filter = f;
    }
    Ok(())
}

// No cpu of the engine runs (quiet): every decoded page forgets its compiled code and is looked up and counted again from nothing (with shared memory,
// a new serial: heat.rs), the slots of the pages' own code are free again, and every cpu starts its next run with an empty table of the pages compiled code
// continues in (engine.rs, Pin::new). tell: the host is told of the slots (armu_jit_release) and they are free again; not after a restore, where the host of the
// instance never had them and the map of the slots goes whole (after_restore).
fn sweep(g: &mut MuGuard<'_>, e: &RawEngine, tell: Slots) {
    Worker::each(|w| w.of(&e.jit.retry).store(0, Relaxed));
    #[cfg(all(feature = "jit", not(armuser_shared_memory)))]
    e.jit.forget_heat();
    #[cfg(armuser_shared_memory)]
    g.each_page(|p, charges| {
        #[cfg(armuser_jit_trace)]
        trace::put(trace::FORGET, &[u32::try_from(p.addr()).unwrap_or_default()]);
        Worker::each(|w| forget((p, w), e, tell, charges));
        p.jit_looked().store(0, Relaxed);
        #[cfg(feature = "jit")]
        p.jit_serial().store(e.jit.page_serial(), Relaxed);
    });
    #[cfg(not(armuser_shared_memory))]
    g.each_page(|p, charges| {
        p.clear_operands();
        let (slot, heat, want) = p.jit(Worker::ONE);
        let idx = slot.swap(0, Relaxed);
        p.jit_looked().store(0, Relaxed);
        heat.store(0, Relaxed);
        for w in want.iter() {
            w.store(0, Relaxed);
        }
        let bytes = p.forget_jit_charge(Worker::ONE);
        if bytes != 0 && idx != 0 && idx != u32::MAX {
            if tell == Slots::Release {
                release(e, idx, 1);
            }
            e.jit.unhold(charges.retire(bytes));
        }
    });
    #[cfg(armuser_jit_trace)]
    let t = trace::Hold::new();
    #[cfg(armuser_jit_trace)]
    t.put(trace::SWEEP_RAISE, &[trace::id(e)]);
    g.each_cpu(|c| {
        c.raise(ATTN_CODE);
        true
    });
}

// With shared memory: the page p forgets the compiled code of the worker w, as sweep does without.
#[cfg(armuser_shared_memory)]
fn forget((p, w): (PageHead<'_>, Worker), e: &RawEngine, tell: Slots, charges: &mut super::Charges) {
    let (slot, heat, want) = p.jit(w);
    let idx = slot.swap(0, Relaxed);
    heat.store(0, Relaxed);
    for w in want.iter() {
        w.store(0, Relaxed);
    }
    let bytes = p.forget_jit_charge(w);
    if bytes != 0 && idx != 0 && idx != u32::MAX {
        if tell == Slots::Release {
            release(e, idx, 1);
        }
        e.jit.unhold(charges.retire(bytes));
    }
}

#[cfg(not(armuser_shared_memory))]
pub(super) fn bind(g: &mut MuGuard<'_>, e: &RawEngine) {
    let (layout, t, _) = g.parts();
    let (lo, size) = (layout.dlo, layout.dsize);
    let Some(end) = lo.checked_add(size) else { return };
    if !t.spans.is_empty() || !layout.dframes.fixed || size == 0 || (lo | size) & 65535 != 0 || end > u64::from(u32::MAX) {
        return;
    }
    let Some(mut spans) = Block::<super::BoundSpan>::zeroed(word_index(low32(end >> 16)).next_power_of_two()) else { return };
    for k in (0..size >> 16).rev() {
        if let Some(frame) = layout.dframes.frame(k << 4) {
            extend(&mut spans, lo + (k << 16), frame.addr());
        }
    }
    normalize(&mut spans, word_index(low32(lo >> 16)), word_index(low32(size >> 16)));
    e.jit.spans.store(spans.as_ptr().addr(), Relaxed);
    e.jit.span_mask.store(spans.len() - 1, Relaxed);
    t.spans = spans;
}

#[cfg(not(armuser_shared_memory))]
fn extend(spans: &mut [super::BoundSpan], lo: u64, host: usize) {
    let k = word_index(low32(lo >> 16));
    let bias = host.wrapping_sub(word_index(low32(lo)));
    let end = low32(lo) + 65536 - 63;
    let limit = spans.get(k + 1).filter(|s| s.limit != 0 && s.bias == bias).map_or(end, |s| s.limit);
    let first = k.checked_sub(1).and_then(|i| spans.get(i)).filter(|s| s.limit != 0 && s.bias == bias).map_or(low32(lo), |s| s.first);
    let span = super::BoundSpan { first, limit, bias };
    for at in [word_index(first) >> 16, k, (word_index(limit) - 1) >> 16] {
        if let Some(entry) = spans.get_mut(at) {
            *entry = span;
        }
    }
}

#[cfg(not(armuser_shared_memory))]
fn normalize(spans: &mut [super::BoundSpan], start: usize, count: usize) {
    for k in start..start.saturating_add(count) {
        let Some(s) = spans.get(k).filter(|s| s.limit != 0) else { continue };
        let Some(left) = spans.get(word_index(s.first) >> 16) else { continue };
        let Some(&full) = spans.get((word_index(left.limit.saturating_sub(1))) >> 16) else { continue };
        if let Some(entry) = spans.get_mut(k) {
            *entry = full;
        }
    }
}
#[cfg(not(armuser_shared_memory))]
pub(crate) fn published(e: &RawEngine, lo: u64, size: u64) {
    if e.jit.spans.load(Relaxed) == 0 {
        return;
    }
    let mut g = e.lock();
    let (layout, t, _) = g.parts();
    let off = lo.wrapping_sub(layout.dlo);
    if layout.dframes.fixed && off < layout.dsize && off & 65535 == 0 && size <= layout.dsize - off {
        for delta in (0..size >> 16).rev() {
            let offset = delta << 16;
            if let Some(frame) = layout.dframes.frame((off + offset) >> 12) {
                extend(&mut t.spans, lo + offset, frame.addr());
            }
        }
        normalize(&mut t.spans, word_index(low32(lo >> 16)), word_index(low32(size >> 16)));
    }
}
#[cfg(not(armuser_shared_memory))]
fn unbind(g: &mut MuGuard<'_>, e: &RawEngine) {
    e.jit.spans.store(0, Relaxed);
    e.jit.span_mask.store(0, Relaxed);
    g.jit_parts().0.spans = Block::empty();
}

// The instances of the installed modules go (after sweep, so that no page holds one of their slots).
fn drop_modules(e: &RawEngine, inst: &mut Installed, tell: Slots) {
    #[cfg(armuser_jit_trace)]
    trace::put(trace::DROP_MODULES, &[trace::id(e)]);
    for m in inst.modules.iter_mut() {
        let count = m.count;
        Worker::each(|w| {
            let slot = w.of_mut(&mut m.slot);
            if *slot != 0 {
                if tell == Slots::Release {
                    release(e, *slot, count);
                }
                *slot = 0;
            }
        });
    }
}

// armu_engine_free: the engine's pages are freed, with their own slots (mod.rs, freed); the instances of its modules go here.
pub(crate) fn engine_freed(e: &RawEngine, inst: &mut Installed) {
    drop_modules(e, inst, Slots::Release);
}

fn on(e: &RawEngine, InstalledCode(installed): InstalledCode) {
    #[cfg(feature = "jit")]
    let installed = installed || e.jit.compile.load(Relaxed);
    e.jit.on.store(installed, Relaxed);
}

/// `armu_jit_enable`.
#[cfg(feature = "jit")]
pub fn enable(e: &RawEngine, threshold: u32, max_code_bytes: u64) -> i32 {
    enable_groups(e, threshold, max_code_bytes, false)
}

#[cfg(feature = "jit")]
#[expect(clippy::fn_params_excessive_bools, reason = "Shared with the C API")]
pub(crate) fn enable_groups(e: &RawEngine, threshold: u32, max_code_bytes: u64, groups: bool) -> i32 {
    #[cfg(feature = "aarch32")]
    if e.aarch32 && groups {
        return ARMU_ERR_UNIMPL;
    }
    if !slots_ready() {
        return ARMU_ERR_STATE;
    }
    #[cfg(armuser_jit_trace)]
    trace::put(trace::CALL_BEGIN, &[trace::id(e), ENABLE]);
    let mut g = match quiet(e) {
        Ok(g) => g,
        Err(code) => return code,
    };
    if let Err(code) = filter(e, &mut g) {
        return code;
    }
    sweep(&mut g, e, Slots::Release);
    #[cfg(not(armuser_shared_memory))]
    bind(&mut g, e);
    e.jit.groups.store(groups, Relaxed);
    e.jit.threshold.store(threshold, Relaxed);
    e.jit.max_code_bytes.store(max_code_bytes, Relaxed);
    e.jit.compile.store(true, Relaxed);
    on(e, InstalledCode(true));
    #[cfg(armuser_jit_trace)]
    trace::put(trace::QEND, &[trace::id(e), ENABLE]);
    ARMU_OK
}

/// `armu_jit_disable`.
#[cfg(feature = "jit")]
pub fn disable(e: &RawEngine) -> i32 {
    #[cfg(armuser_jit_trace)]
    trace::put(trace::CALL_BEGIN, &[trace::id(e), DISABLE]);
    let mut g = match quiet(e) {
        Ok(g) => g,
        Err(code) => return code,
    };
    sweep(&mut g, e, Slots::Release);
    e.jit.compile.store(false, Relaxed);
    let installed = !g.jit_parts().1.is_empty();
    on(e, InstalledCode(installed));
    #[cfg(armuser_jit_trace)]
    trace::put(trace::QEND, &[trace::id(e), DISABLE]);
    ARMU_OK
}

/// `armu_jit_record`.
#[cfg(feature = "jit")]
#[expect(clippy::fn_params_excessive_bools, reason = "Shared with the C API")]
pub fn record(e: &RawEngine, on: bool) {
    e.jit.record.store(on, Relaxed);
}

/// `armu_aot_install`: entries in increasing order of key and module; a module and a function are below the number of entries. A module
/// takes as many slots as its highest function + 1, counted over every entry, those of a key that a lower module also has included.
pub fn install(e: &RawEngine, entries: impl ExactSizeIterator<Item = AotEntry>) -> i32 {
    let n = entries.len();
    if n == 0 {
        return clear(e);
    }
    #[cfg(armuser_jit_trace)]
    trace::put(trace::CALL_BEGIN, &[trace::id(e), INSTALL]);
    if !slots_ready() {
        return ARMU_ERR_STATE;
    }
    let (index, nmod) = match checked_index(entries, n) {
        Ok(v) => v,
        Err(code) => return code,
    };
    #[cfg(armuser_shared_memory)]
    if join_installed(e, &index) {
        return ARMU_OK;
    }
    let Some(mut modules) = Block::<Module>::zeroed(nmod) else { return ARMU_ERR_NOMEM };
    for x in index.iter() {
        if let Some(m) = modules.get_mut(word_index(x.module)) {
            m.count = m.count.max(x.function + 1);
        }
    }
    replace(e, Installed { index, modules })
}

fn checked_index(entries: impl ExactSizeIterator<Item = AotEntry>, n: usize) -> Result<(Block<AotEntry>, usize), i32> {
    let Some(mut index) = Block::<AotEntry>::zeroed(n) else { return Err(ARMU_ERR_NOMEM) };
    let mut nmod = 0usize;
    for (to, from) in index.iter_mut().zip(entries) {
        if word_index(from.module) >= n || word_index(from.function) >= n {
            return Err(ARMU_ERR_ARG);
        }
        nmod = nmod.max(word_index(from.module) + 1);
        *to = from;
    }
    if index.windows(2).any(|w| matches!(w, [a, b] if (a.key0, a.key1, a.module) >= (b.key0, b.key1, b.module))) {
        return Err(ARMU_ERR_ARG);
    }
    Ok((index, nmod))
}
#[cfg(armuser_shared_memory)]
fn join_installed(e: &RawEngine, index: &[AotEntry]) -> bool {
    let mut g = e.lock();
    let inst = g.jit_parts().1;
    let same = inst.index[..] == index[..];
    let w = if same { Worker::known() } else { None };
    let join = same && w.is_none_or(|w| inst.modules.iter().all(|m| *w.of(&m.slot) == 0));
    #[cfg(armuser_jit_trace)]
    trace::put(trace::INSTALL_CMP, &[trace::id(e), u32::from(same), w.map_or(u32::MAX, |w| w.number()), u32::from(join)]);
    if join {
        if let Some(w) = w {
            g.each_page(|p, _| look_again(p, w));
        }
        #[cfg(armuser_jit_trace)]
        trace::put(trace::INSTALL_SAME, &[trace::id(e), w.map_or(u32::MAX, |w| w.number())]);
        return true;
    }
    false
}

fn replace(e: &RawEngine, next: Installed) -> i32 {
    let mut g = match quiet(e) {
        Ok(g) => g,
        Err(code) => return code,
    };
    if let Err(code) = filter(e, &mut g) {
        return code;
    }
    sweep(&mut g, e, Slots::Release);
    #[cfg(not(armuser_shared_memory))]
    {
        unbind(&mut g, e);
        bind(&mut g, e);
    }
    let inst = g.jit_parts().1;
    drop_modules(e, inst, Slots::Release);
    *inst = next;
    on(e, InstalledCode(true));
    #[cfg(armuser_jit_trace)]
    trace::put(trace::QEND, &[trace::id(e), INSTALL]);
    ARMU_OK
}

// With shared memory: the worker w, which runs no cpu now, looks the page up again at its next entry. It may have run a cpu of the engine before
// it installed the modules, without them (mod.rs, installed). No other thread writes w's slot of a page.
#[cfg(armuser_shared_memory)]
fn look_again(p: PageHead<'_>, w: Worker) {
    p.jit_looked().fetch_and(!(1u64 << w.number()), Relaxed);
    let _ = p.jit(w).0.compare_exchange(u32::MAX, 0, Relaxed, Relaxed);
}

/// `armu_aot_clear`.
pub fn clear(e: &RawEngine) -> i32 {
    #[cfg(armuser_jit_trace)]
    trace::put(trace::CALL_BEGIN, &[trace::id(e), CLEAR]);
    let mut g = match quiet(e) {
        Ok(g) => g,
        Err(code) => return code,
    };
    sweep(&mut g, e, Slots::Release);
    #[cfg(not(armuser_shared_memory))]
    unbind(&mut g, e);
    let inst = g.jit_parts().1;
    drop_modules(e, inst, Slots::Release);
    *inst = Installed::NONE;
    on(e, InstalledCode(false));
    #[cfg(armuser_jit_trace)]
    trace::put(trace::QEND, &[trace::id(e), CLEAR]);
    ARMU_OK
}

// For the test entry armu_test_jit_installed (api.rs).
#[cfg(all(armuser_test_entries, feature = "wasm-relaxed-simd"))]
pub fn has_installed(e: &RawEngine) -> bool {
    let mut g = e.lock();
    !g.jit_parts().1.is_empty()
}

/// `armu_jit_after_restore`.
#[cfg(not(armuser_shared_memory))]
pub fn after_restore(e: &RawEngine) -> i32 {
    let mut g = e.lock();
    if !g.each_cpu(|c| !c.running()) {
        return ARMU_ERR_BUSY;
    }
    // The retired pages forget their code before they are freed, so that the host is not told of slots it never had.
    sweep(&mut g, e, Slots::Forget);
    unbind(&mut g, e);
    drop_modules(e, g.jit_parts().1, Slots::Forget);
    g.collect();
    slots_forget();
    // The snapshot carries the writer's outcome and its index, whose bundles may hold relaxed SIMD: the check runs again here, and where it fails the index
    // goes, as armu_aot_clear does it, so that nothing of the writer's runs unfused.
    #[cfg(feature = "wasm-relaxed-simd")]
    {
        super::relaxed::forget();
        if !super::relaxed::fused() {
            *g.jit_parts().1 = Installed::NONE;
            on(e, InstalledCode(false));
        }
    }
    ARMU_OK
}

/// `armu_jit_after_restore` with shared memory: as without, with the cpus held as quiet holds them, and the retired pages freed after.
#[cfg(armuser_shared_memory)]
pub fn after_restore(e: &RawEngine) -> i32 {
    #[cfg(armuser_jit_trace)]
    trace::put(trace::RESTORE, &[trace::id(e)]);
    let Ok(mut g) = e.lock().hold() else { return ARMU_ERR_BUSY };
    sweep(&mut g, e, Slots::Forget);
    drop_modules(e, g.jit_parts().1, Slots::Forget);
    slots_forget();
    #[cfg(feature = "wasm-relaxed-simd")]
    {
        super::relaxed::forget();
        if !super::relaxed::fused() {
            *g.jit_parts().1 = Installed::NONE;
            on(e, InstalledCode(false));
        }
    }
    drop(g);
    e.lock().collect();
    #[cfg(armuser_jit_trace)]
    trace::put(trace::RESTORE_END, &[trace::id(e)]);
    ARMU_OK
}

/// `armu_jit_forget_slots`.
pub fn forget_slots() {
    slots_forget();
    #[cfg(feature = "wasm-relaxed-simd")]
    super::relaxed::forget();
}

/// `armu_jit_worker_end`.
#[cfg(armuser_shared_memory)]
pub fn worker_end() {
    crate::engine::slots_give_back(|w| crate::engine::each_engine(|e| forget_worker(e, w)));
}

// With shared memory: the engine e forgets the compiled code of the worker w, which calls and runs no cpu: the slot and the bytes of w in every
// page, w's look of each, and w's instances of the installed modules, each slot released in w's table. Under mu, as every write of a cell of w by
// another thread is (sweep, freed); heat and want are every worker's, and stay. Nothing when the caller no longer has the number: a restore
// beside the end (armu_jit_forget_slots) took it, and armu_jit_after_restore of e, which waits for mu, forgets every cell before a cpu of e
// runs on a worker that took the number since, whose cells this must not touch while it compiles.
#[cfg(armuser_shared_memory)]
fn forget_worker(e: &RawEngine, w: Worker) {
    let Some(mut g) = crate::engine::slots_still_held(w, e.lock()) else { return };
    g.each_page(|p, charges| {
        let idx = p.jit(w).0.swap(0, Relaxed);
        let bytes = p.forget_jit_charge(w);
        if bytes != 0 && idx != 0 && idx != u32::MAX {
            release(e, idx, 1);
            e.jit.unhold(charges.retire(bytes));
        }
        p.jit_looked().fetch_and(!(1u64 << w.number()), Relaxed);
    });
    for m in g.jit_parts().1.modules.iter_mut() {
        let slot = w.of_mut(&mut m.slot);
        if *slot != 0 {
            release(e, *slot, m.count);
            *slot = 0;
        }
    }
}

/// `armu_jit_slots`.
pub fn slots(first: u32, count: u32) -> i32 {
    let r = slots_set(first, count);
    #[cfg(armuser_jit_trace)]
    trace::put(trace::SLOTS, &[first, count, r.cast_unsigned()]);
    r
}
