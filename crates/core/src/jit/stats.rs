#![forbid(unsafe_code)]

// What an engine holds of compiled code besides its decoded pages: the settings (jit.h, armu_jit_enable), the switches, and the counters
// that armu_jit_stats reads.

use super::Worker;
use crate::engine::sync::{count_add as add, count_sub as sub};
#[cfg(armuser_shared_memory)]
use crate::engine::WORKERS;
use core::sync::atomic::AtomicU32;
use core::sync::atomic::Ordering::Relaxed;
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize};

#[cfg(all(feature = "jit", any(feature = "wasm-float", feature = "aarch32")))]
pub(crate) const COUNT: bool = option_env!("ARMU_JIT_COUNT").is_some();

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
pub(super) const WORKER_REFUSALS: usize = 13;
pub(super) const LOAD_FAILURES: usize = 14;
const COUNTS: usize = 15;
static FAILURES: AtomicU64 = AtomicU64::new(0);
// A program that keeps reaching new pages asks for more compiling than the host gets done while it runs, and a page that waits for its code
// is interpreted anyway: the more an engine has compiled, the more likely a page must be to run long enough to repay its compiling.
#[cfg(all(feature = "jit", not(armuser_shared_memory)))]
const HEAT_STEP: u64 = 32;
#[cfg(all(feature = "jit", not(armuser_shared_memory)))]
const HEAT_DOUBLINGS: u64 = 8;
#[cfg(armuser_shared_memory)]
const LINE: usize = 8;

// Of an engine (engine.rs, RawEngine::jit). on: the run loop enters compiled code (compiling is on, or modules are installed); the
// address of the code table's filter (engine.rs, Table::filter), which compiled stores read, 0 before the engine first enters compiled
// code; the emitted bytes of the pages compiled for this engine that hold a slot (with shared memory, and of those a worker is loading), and how
// many they are.
pub struct EngineJit {
    #[cfg(not(armuser_shared_memory))]
    pub(super) spans: AtomicUsize,
    #[cfg(not(armuser_shared_memory))]
    pub(super) span_mask: AtomicUsize,
    #[cfg(not(armuser_shared_memory))]
    pub(crate) operand_epoch: AtomicU64,
    pub(crate) on: AtomicBool,
    #[cfg(feature = "jit")]
    pub(super) compile: AtomicBool,
    #[cfg(feature = "jit")]
    pub(super) groups: AtomicBool,
    pub(super) loading: super::PerWorker<AtomicBool>,
    #[cfg(feature = "jit")]
    pub(super) threshold: AtomicU32,
    #[cfg(feature = "jit")]
    pub(super) max_code_bytes: AtomicU64,
    #[cfg(feature = "jit")]
    pub(super) record: AtomicBool,
    // counts[COMPILED] when the engine last forgot its compiled code: what it compiled before asks for no more entries.
    #[cfg(all(feature = "jit", not(armuser_shared_memory)))]
    forgotten: AtomicU64,
    // With shared memory: the serial of the last decoded page made (engine.rs, PageHead::jit_serial), under mu.
    #[cfg(all(feature = "jit", armuser_shared_memory))]
    pages: AtomicU32,
    pub(super) filter: AtomicUsize,
    pub(super) code_bytes: AtomicU64,
    pub(super) live: AtomicU64,
    pub(super) retry: super::PerWorker<AtomicU32>,
    pub(crate) last_failure: AtomicU64,
    pub(super) counts: [AtomicU64; COUNTS],
    #[cfg(armuser_shared_memory)]
    hot: [AtomicU64; LINE * (WORKERS + 1)],
    // With shared memory: the engine's number among those the instance made, by which a worker tells it from an engine freed before at the
    // same address (jit.h, armu_jit_engine_serial).
    #[cfg(armuser_shared_memory)]
    pub(crate) serial: u64,
}
// With shared memory: the serial of the last engine made.
#[cfg(armuser_shared_memory)]
static SERIALS: AtomicU64 = AtomicU64::new(0);
#[derive(PartialEq, Eq)]
pub(crate) enum Load {
    Loaded,
    Refused,
    Deferred,
}

impl EngineJit {
    pub fn new() -> EngineJit {
        EngineJit {
            on: AtomicBool::new(false),
            #[cfg(not(armuser_shared_memory))]
            spans: AtomicUsize::new(0),
            #[cfg(not(armuser_shared_memory))]
            span_mask: AtomicUsize::new(0),
            #[cfg(not(armuser_shared_memory))]
            operand_epoch: AtomicU64::new(0),
            #[cfg(feature = "jit")]
            compile: AtomicBool::new(false),
            #[cfg(feature = "jit")]
            groups: AtomicBool::new(false),
            #[cfg(not(armuser_shared_memory))]
            loading: AtomicBool::new(false),
            #[cfg(armuser_shared_memory)]
            loading: [const { AtomicBool::new(false) }; WORKERS],
            #[cfg(feature = "jit")]
            threshold: AtomicU32::new(0),
            #[cfg(feature = "jit")]
            max_code_bytes: AtomicU64::new(0),
            #[cfg(feature = "jit")]
            record: AtomicBool::new(false),
            #[cfg(all(feature = "jit", not(armuser_shared_memory)))]
            forgotten: AtomicU64::new(0),
            #[cfg(all(feature = "jit", armuser_shared_memory))]
            pages: AtomicU32::new(0),
            filter: AtomicUsize::new(0),
            code_bytes: AtomicU64::new(0),
            live: AtomicU64::new(0),
            #[cfg(not(armuser_shared_memory))]
            retry: AtomicU32::new(0),
            #[cfg(armuser_shared_memory)]
            retry: [const { AtomicU32::new(0) }; WORKERS],
            last_failure: AtomicU64::new(0),
            counts: [const { AtomicU64::new(0) }; COUNTS],
            #[cfg(armuser_shared_memory)]
            hot: [const { AtomicU64::new(0) }; LINE * (WORKERS + 1)],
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
    // The entries a page needs before it is compiled (jit.h, threshold). A recording keeps the threshold, so that what it covers does not
    // depend on how much was compiled before. With shared memory every worker compiles its own copy of a page and each cpu counts its own
    // entries, while the count of pages compiled adds the workers up: the threshold stays (mod.rs, enter).
    #[cfg(all(feature = "jit", not(armuser_shared_memory)))]
    #[inline(always)]
    pub(super) fn heat_needed(&self) -> u32 {
        let threshold = self.threshold.load(Relaxed);
        if self.record.load(Relaxed) {
            return threshold;
        }
        let made = self.counts[COMPILED].load(Relaxed).wrapping_sub(self.forgotten.load(Relaxed));
        threshold.saturating_mul(1 << (made / HEAT_STEP).min(HEAT_DOUBLINGS))
    }
    // The engine forgot its compiled code (control.rs, sweep).
    #[cfg(all(feature = "jit", not(armuser_shared_memory)))]
    pub(super) fn forget_heat(&self) {
        self.forgotten.store(self.counts[COMPILED].load(Relaxed), Relaxed);
    }
    pub(crate) fn try_load(&self, w: Worker, load: impl FnOnce() -> i32) -> Load {
        let retry = w.of(&self.retry);
        let state = retry.load(Relaxed);
        if state & 255 != 0 {
            retry.store(state - 1, Relaxed);
            return Load::Deferred;
        }
        let result = load();
        if !(1..=8).contains(&result) {
            retry.store(0, Relaxed);
            return if result == 0 { Load::Loaded } else { Load::Refused };
        }
        self.failed(u8::try_from(result).unwrap_or_default());
        let streak = ((state >> 8) + 1).min(7);
        retry.store((streak << 8) | ((1 << (streak - 1)) - 1), Relaxed);
        Load::Refused
    }

    pub(crate) fn failed(&self, kind: u8) {
        let serial = FAILURES.fetch_add(256, Relaxed).wrapping_add(256);
        self.last_failure.fetch_max(serial | u64::from(kind), Relaxed);
        self.bump(LOAD_FAILURES, 1);
    }
    pub(super) fn bump(&self, k: usize, n: u64) {
        if let Some(c) = self.counts.get(k) {
            add(c, n);
        }
    }
    #[inline(always)]
    pub(super) fn bump_by(&self, w: Worker, k: usize, n: u64) {
        #[cfg(armuser_shared_memory)]
        if let Some(c) = self.hot(crate::bits::index(w.number()) % WORKERS, k) {
            add(c, n);
            return;
        }
        let _ = w;
        self.bump(k, n);
    }
    pub(super) fn count(&self, k: usize) -> u64 {
        let c = self.counts.get(k).map_or(0, |c| c.load(Relaxed));
        #[cfg(armuser_shared_memory)]
        let c = (0..WORKERS).filter_map(|w| self.hot(w, k)).fold(c, |s, h| s.wrapping_add(h.load(Relaxed)));
        c
    }
    #[cfg(armuser_shared_memory)]
    #[inline(always)]
    fn hot(&self, w: usize, k: usize) -> Option<&AtomicU64> {
        let j = k.wrapping_sub(ENTRIES);
        if j > LINKS - ENTRIES {
            return None;
        }
        let skew = (self.hot.as_ptr().addr() / 8).wrapping_neg() % LINE;
        self.hot.get(skew + LINE * w + j)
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
