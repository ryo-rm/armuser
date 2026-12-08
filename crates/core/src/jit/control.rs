// The entry points of include/armuser/jit.h behind api.rs and the safe API: the settings of an engine, its installed modules, its counters,
// and the step that forgets all compiled code of the engine (sweep), which each of them takes while no cpu of the engine runs.

use super::stats::*;
use super::{release, CODE_MAP_SIZE};
use crate::engine::{slots_forget, slots_ready, slots_set, Block, MuGuard, RawEngine, Table};
use crate::state::*;
use core::sync::atomic::Ordering::Relaxed;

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

// A module of the index: the first slot of its instance (0 while it has none) and the functions it has (the highest function of its
// entries + 1), which take that many slots from the first.
#[derive(Clone, Copy, Default)]
pub struct Module {
    pub slot: u32,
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
        Some((e.module, e.function, *self.modules.get(e.module as usize)?))
    }
    /// The module has its instance at slot. Its first slot when another entry of the load callback made it already (the host ran a cpu of the
    /// engine from there), in which case slot is not taken and the caller releases it.
    pub(crate) fn loaded(&mut self, module: u32, slot: u32) -> u32 {
        match self.modules.get_mut(module as usize) {
            Some(m) if m.slot == 0 => {
                m.slot = slot;
                slot
            }
            Some(m) => m.slot,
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
}

pub fn stats(e: &RawEngine) -> JitStats {
    let j = &e.jit;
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
    }
}

// The lock of the engine while no cpu of it runs, after the retired pages were freed (none is kept for a cpu that does not run), or ARMU_ERR_BUSY.
fn quiet(e: &RawEngine) -> Result<MuGuard<'_>, i32> {
    let mut g = e.lock();
    if !g.each_cpu(|c| !c.running()) {
        return Err(ARMU_ERR_BUSY);
    }
    g.collect();
    Ok(g)
}

// The filter of the code table (FILTER of mod.rs), made the first time the engine may enter compiled code, from the pages the table holds.
fn filter(e: &RawEngine, t: &mut Table) -> Result<(), i32> {
    if t.filter.is_empty() {
        let mut f = Block::<u32>::zeroed(CODE_MAP_SIZE).ok_or(ARMU_ERR_NOMEM)?;
        for c in t.code.iter().take(t.ncode as usize) {
            if let Some(n) = f.get_mut(c.page as usize & (CODE_MAP_SIZE - 1)) {
                *n += 1;
            }
        }
        e.jit.filter.store(f.as_ptr() as usize, Relaxed);
        t.filter = f;
    }
    Ok(())
}

// No cpu of the engine runs (quiet): every decoded page forgets its compiled code and is looked up and counted again from nothing, the slots
// of the pages' own code are free again, and every cpu starts its next run with an empty table of the pages compiled code continues in
// (engine.rs, Pin::new). tell: the host is told of the slots (armu_jit_release) and they are free again; not after a restore, where the host of the
// instance never had them and the map of the slots goes whole (after_restore).
fn sweep(g: &mut MuGuard<'_>, e: &RawEngine, tell: bool) {
    g.each_page(|p| {
        let (slot, heat, want) = p.jit();
        let idx = slot.swap(0, Relaxed);
        heat.store(0, Relaxed);
        for w in want.iter() {
            w.store(0, Relaxed);
        }
        let bytes = p.jit_bytes().swap(0, Relaxed);
        if bytes != 0 && idx != 0 && idx != u32::MAX {
            if tell {
                release(e, idx, 1);
            }
            e.jit.unhold(bytes as u64);
        }
    });
    g.each_cpu(|c| {
        c.raise(ATTN_CODE);
        true
    });
}

// The instances of the installed modules go (after sweep, so that no page holds one of their slots).
fn drop_modules(e: &RawEngine, inst: &mut Installed, tell: bool) {
    for m in inst.modules.iter_mut() {
        if m.slot != 0 {
            if tell {
                release(e, m.slot, m.count);
            }
            m.slot = 0;
        }
    }
}

// armu_engine_free: the engine's pages are freed, with their own slots (mod.rs, freed); the instances of its modules go here.
pub(crate) fn engine_freed(e: &RawEngine, inst: &mut Installed) {
    drop_modules(e, inst, true);
}

fn on(e: &RawEngine, installed: bool) {
    #[cfg(feature = "jit")]
    let installed = installed || e.jit.compile.load(Relaxed);
    e.jit.on.store(installed, Relaxed);
}

/// `armu_jit_enable`.
#[cfg(feature = "jit")]
pub fn enable(e: &RawEngine, threshold: u32, max_code_bytes: u64) -> i32 {
    if !slots_ready() {
        return ARMU_ERR_STATE;
    }
    let mut g = match quiet(e) {
        Ok(g) => g,
        Err(code) => return code,
    };
    if let Err(code) = filter(e, g.jit_parts().0) {
        return code;
    }
    sweep(&mut g, e, true);
    e.jit.threshold.store(threshold, Relaxed);
    e.jit.max_code_bytes.store(max_code_bytes, Relaxed);
    e.jit.compile.store(true, Relaxed);
    on(e, true);
    ARMU_OK
}

/// `armu_jit_disable`.
#[cfg(feature = "jit")]
pub fn disable(e: &RawEngine) -> i32 {
    let mut g = match quiet(e) {
        Ok(g) => g,
        Err(code) => return code,
    };
    sweep(&mut g, e, true);
    e.jit.compile.store(false, Relaxed);
    let installed = !g.jit_parts().1.is_empty();
    on(e, installed);
    ARMU_OK
}

/// `armu_jit_record`.
#[cfg(feature = "jit")]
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
    if !slots_ready() {
        return ARMU_ERR_STATE;
    }
    let Some(mut index) = Block::<AotEntry>::zeroed(n) else { return ARMU_ERR_NOMEM };
    let mut nmod = 0usize;
    for (to, from) in index.iter_mut().zip(entries) {
        if from.module as usize >= n || from.function as usize >= n {
            return ARMU_ERR_ARG;
        }
        nmod = nmod.max(from.module as usize + 1);
        *to = from;
    }
    if index.windows(2).any(|w| matches!(w, [a, b] if (a.key0, a.key1, a.module) >= (b.key0, b.key1, b.module))) {
        return ARMU_ERR_ARG;
    }
    let Some(mut modules) = Block::<Module>::zeroed(nmod) else { return ARMU_ERR_NOMEM };
    for x in index.iter() {
        if let Some(m) = modules.get_mut(x.module as usize) {
            m.count = m.count.max(x.function + 1);
        }
    }
    let mut g = match quiet(e) {
        Ok(g) => g,
        Err(code) => return code,
    };
    if let Err(code) = filter(e, g.jit_parts().0) {
        return code;
    }
    sweep(&mut g, e, true);
    let inst = g.jit_parts().1;
    drop_modules(e, inst, true);
    *inst = Installed { index, modules };
    on(e, true);
    ARMU_OK
}

/// `armu_aot_clear`.
pub fn clear(e: &RawEngine) -> i32 {
    let mut g = match quiet(e) {
        Ok(g) => g,
        Err(code) => return code,
    };
    sweep(&mut g, e, true);
    let inst = g.jit_parts().1;
    drop_modules(e, inst, true);
    *inst = Installed::NONE;
    on(e, false);
    ARMU_OK
}

// For the test entry armu_test_jit_installed (api.rs).
#[cfg(all(armuser_test_entries, feature = "wasm-relaxed-simd"))]
pub fn has_installed(e: &RawEngine) -> bool {
    let mut g = e.lock();
    !g.jit_parts().1.is_empty()
}

/// `armu_jit_after_restore`.
pub fn after_restore(e: &RawEngine) -> i32 {
    let mut g = e.lock();
    if !g.each_cpu(|c| !c.running()) {
        return ARMU_ERR_BUSY;
    }
    // The retired pages forget their code before they are freed, so that the host is not told of slots it never had.
    sweep(&mut g, e, false);
    drop_modules(e, g.jit_parts().1, false);
    g.collect();
    slots_forget();
    // The snapshot carries the writer's outcome and its index, whose bundles may hold relaxed SIMD: the check runs again here, and where it fails the index
    // goes, as armu_aot_clear does it, so that nothing of the writer's runs unfused.
    #[cfg(feature = "wasm-relaxed-simd")]
    {
        super::relaxed::forget();
        if !super::relaxed::fused() {
            *g.jit_parts().1 = Installed::NONE;
            on(e, false);
        }
    }
    ARMU_OK
}

/// `armu_jit_forget_slots`.
pub fn forget_slots() {
    slots_forget();
    #[cfg(feature = "wasm-relaxed-simd")]
    super::relaxed::forget();
}

/// `armu_jit_slots`.
pub fn slots(first: u32, count: u32) -> i32 {
    slots_set(first, count)
}
