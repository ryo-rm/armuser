// What an engine holds of compiled code besides its decoded pages: the settings (jit.h, armu_jit_enable), the switches, and the counters
// that armu_jit_stats reads.

use crate::engine::sync::{count_add as add, count_sub as sub};
#[cfg(feature = "jit")]
use core::sync::atomic::AtomicU32;
use core::sync::atomic::Ordering::Relaxed;
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize};

#[cfg(all(feature = "jit", feature = "wasm-float"))]
pub(super) const COUNT: bool = option_env!("ARMU_JIT_COUNT").is_some();

// The counters, by their place in EngineJit::counts: pages compiled, pages the compiler or the host refused, pages not compiled for
// max_code_bytes, compiled pages whose slot was released, entries from the run loop into compiled code, instructions completed there,
// transfers from one compiled page to another without the run loop, entries at a word that is not an entry of the code, decoded pages
// looked up among the installed modules, those that found their code, the module instances the host made, and the pages whose key was
// installed and whose words were not the recorded ones (mod.rs, installed), and the pages that stayed interpreted because the range of slots
// had no room (engine/slots.rs, Slots::take).
pub(super) const COMPILED: usize = 0;
pub(super) const REFUSED: usize = 1;
pub(super) const OVER_BUDGET: usize = 2;
pub(super) const RELEASED: usize = 3;
pub(super) const ENTRIES: usize = 4;
pub(super) const INSNS: usize = 5;
pub(super) const LINKS: usize = 6;
pub(super) const MISSES: usize = 7;
pub(super) const AOT_LOOKUPS: usize = 8;
pub(super) const AOT_MATCHES: usize = 9;
pub(super) const AOT_LOADS: usize = 10;
pub(super) const AOT_MISMATCHES: usize = 11;
pub(super) const NO_SLOT: usize = 12;
const COUNTS: usize = 13;

// Of an engine (engine.rs, RawEngine::jit). on: the run loop enters compiled code (compiling is on, or modules are installed); the
// address of the code table's filter (engine.rs, Table::filter), which compiled stores read, 0 before the engine first enters compiled
// code; the emitted bytes of the pages compiled for this engine that hold a slot (with shared memory, and of those a worker is loading), and how
// many they are.
pub struct EngineJit {
    pub(crate) on: AtomicBool,
    #[cfg(feature = "jit")]
    pub(super) compile: AtomicBool,
    #[cfg(feature = "jit")]
    pub(super) threshold: AtomicU32,
    #[cfg(feature = "jit")]
    pub(super) max_code_bytes: AtomicU64,
    #[cfg(feature = "jit")]
    pub(super) record: AtomicBool,
    // With shared memory: the serial of the last decoded page made (engine.rs, Page::jit_serial), under mu.
    #[cfg(all(feature = "jit", armuser_shared_memory))]
    pages: AtomicU32,
    pub(super) filter: AtomicUsize,
    pub(super) code_bytes: AtomicU64,
    pub(super) live: AtomicU64,
    pub(super) counts: [AtomicU64; COUNTS],
    // With shared memory: the engine's number among those the instance made, by which a worker tells it from an engine freed before at the
    // same address (jit.h, armu_jit_engine_serial).
    #[cfg(armuser_shared_memory)]
    pub(crate) serial: u64,
}
// With shared memory: the serial of the last engine made.
#[cfg(armuser_shared_memory)]
static SERIALS: AtomicU64 = AtomicU64::new(0);
impl EngineJit {
    pub fn new() -> EngineJit {
        EngineJit {
            on: AtomicBool::new(false),
            #[cfg(feature = "jit")]
            compile: AtomicBool::new(false),
            #[cfg(feature = "jit")]
            threshold: AtomicU32::new(0),
            #[cfg(feature = "jit")]
            max_code_bytes: AtomicU64::new(0),
            #[cfg(feature = "jit")]
            record: AtomicBool::new(false),
            #[cfg(all(feature = "jit", armuser_shared_memory))]
            pages: AtomicU32::new(0),
            filter: AtomicUsize::new(0),
            code_bytes: AtomicU64::new(0),
            live: AtomicU64::new(0),
            counts: [const { AtomicU64::new(0) }; COUNTS],
            #[cfg(armuser_shared_memory)]
            serial: crate::engine::sync::next_serial(&SERIALS),
        }
    }
    // With shared memory: the serial of a decoded page made or counted again from nothing, never 0, which no page has (heat.rs). Under mu,
    // which keeps other writers out: a load and a store.
    #[cfg(all(feature = "jit", armuser_shared_memory))]
    pub(crate) fn page_serial(&self) -> u32 {
        let s = match self.pages.load(Relaxed).wrapping_add(1) {
            0 => 1,
            s => s,
        };
        self.pages.store(s, Relaxed);
        s
    }
    pub(super) fn bump(&self, k: usize, n: u64) {
        if let Some(c) = self.counts.get(k) {
            add(c, n);
        }
    }
    pub(super) fn count(&self, k: usize) -> u64 {
        self.counts.get(k).map_or(0, |c| c.load(Relaxed))
    }
    // A page's compiled code of n bytes got a slot, or gave its slot back. With shared memory the bytes were counted by reserve.
    #[cfg(feature = "jit")]
    pub(super) fn hold(&self, n: u64) {
        #[cfg(not(armuser_shared_memory))]
        add(&self.code_bytes, n);
        #[cfg(armuser_shared_memory)]
        let _ = n;
        add(&self.live, 1);
    }
    // With shared memory: the n bytes of a page about to be compiled are counted unless, with the replacing bytes of the code it replaces gone,
    // they would pass max_code_bytes; unreserve gives them back when the page gets no code.
    #[cfg(all(feature = "jit", armuser_shared_memory))]
    pub(super) fn reserve(&self, n: u64, replacing: u64) -> bool {
        crate::engine::sync::count_add_within(&self.code_bytes, n, replacing, self.max_code_bytes.load(Relaxed))
    }
    #[cfg(all(feature = "jit", armuser_shared_memory))]
    pub(super) fn unreserve(&self, n: u64) {
        sub(&self.code_bytes, n);
    }
    pub(super) fn unhold(&self, n: u64) {
        sub(&self.code_bytes, n);
        sub(&self.live, 1);
        self.bump(RELEASED, 1);
    }
}
