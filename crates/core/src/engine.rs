//! Engine ownership and lifetime boundaries. A guard or a running CPU pins layout
//! and decode storage. Only the lock holder publishes records and retires pages.
//! Keep raw allocation in block, publication in record and reclamation in slab.
#![deny(unsafe_op_in_unsafe_fn, clippy::undocumented_unsafe_blocks)]

use crate::api::MemHook;
use crate::bits::{index, length};
use crate::decode::{Insn, Op, EMPTY};
#[cfg(feature = "aot")]
use crate::jit::{AotEntry, JitStats};
use crate::memory::{CodeEntry, Extent};
use crate::safe::{Error, Event, Features, Hwcaps, Prot, RunFlags};
use crate::state::*;
use crate::vmem::{FrameView, Frames, Remembered, Span, View, Vol};
use core::cell::UnsafeCell;
use core::ffi::c_void;
use core::marker::PhantomData;
use core::ops::{Deref, DerefMut};
use core::ptr::{null, null_mut, NonNull};
use core::sync::atomic::Ordering::*;
use core::sync::atomic::{AtomicPtr, AtomicU16, AtomicU32, AtomicU64, AtomicUsize};
mod sealed {
    pub trait Sealed: Sized {
        fn publish(self, r: super::Open<'_, Self>)
        where
            Self: super::Record;
    }
}
#[cfg(feature = "aarch32")]
#[path = "engine/a32.rs"]
mod a32;
#[cfg(feature = "aarch32")]
pub use a32::{ArmEngine, GuestCpu};

// The slots of compiled code and the numbers of workers (slots.rs), and the atomics, the lock and the counters of compiled code (sync.rs).
#[cfg(any(feature = "aot", loom))]
mod slots;
#[cfg(any(feature = "aot", loom))]
pub(crate) mod sync;
#[cfg(armuser_jit_trace)]
pub(crate) mod trace;
#[cfg(feature = "aot")]
pub(crate) use slots::*;

#[cfg(test)]
mod charge_tests;
#[cfg(any(feature = "jit", test))]
mod charges;
#[cfg(all(test, loom))]
#[path = "jit/heat.rs"]
mod heat;
#[cfg(all(test, loom))]
#[path = "engine/slots/loom_tests.rs"]
mod loom_tests;
#[cfg(feature = "jit")]
pub(crate) use charges::{Charges, GROUP};
#[cfg(all(test, not(loom), not(kani)))]
mod epoch_tests;

mod block;
pub use block::*;
mod change;
pub use change::*;
mod cpu;
pub use cpu::*;
mod geometry;
pub use geometry::*;
mod handles;
pub use handles::*;
mod layout;
pub use layout::*;
mod page;
pub use page::*;
mod pages;
pub use pages::*;
mod pin;
pub use pin::*;
mod record;
pub use record::*;
#[cfg(feature = "aot")]
mod registry;
#[cfg(all(feature = "aot", not(armuser_shared_memory)))]
pub use registry::armu_private_jit_bound;
#[cfg(feature = "aot")]
pub(crate) use registry::*;
mod runner;
pub use runner::*;
mod slab;
use slab::*;
mod storage;
pub use storage::*;

// Lifetimes of storage lent by the engine.
//   &Layout from a Pin        until the cpu's next check point: a change frees a layout once every running cpu has announced a later
//                             one, for which it waits (memory.rs, quiesce) or looks once (sweep_behind)
//   &Layout from a MuGuard    while mu is held: sweep frees layouts under mu
//   &Layout from a Change     while op is held and until the holder sweeps
//   PageHead from RawEngine::page    while mu is held (for this crate only)
//   Page from a Cursor        while the cursor is borrowed: until that cpu's next call of Pin::checkpoint, which takes the cursor by
//                             exclusive reference, or the end of its run (pages.rs). The compiler refuses a
//                             page or a chunk that is kept across either (tests/compile_fail/src/bin/page_past_checkpoint.rs)
//   Chunk from Page::chunk    as the page it is in: a page keeps a chunk it has until the page is freed (record.rs)
//   &Rec from Chunk::at       as the chunk it is in, or for good (the one empty record)
//   &Insn from Seen::insn     as the record: a record that holds an instruction is never written again
//   &mut CpuState from Regs   until the next call of a method of the Regs: the memory hook reads the registers of the cpu that runs (Regs)
// A PageRef, a SlotsRef and an Owner are tokens only this module makes; they must go back to the engine they came from. What builds and publishes
// a layout is open to this crate only (pub(crate)), so the Spans and tokens of one engine cannot reach another through the public API.
// Which host memory a layout may name is decided by the safe code that edits layouts (memory.rs, build), which the C++ unit tests and Miri test.
// The table of the decoded pages of the page map, sorted by page number. memory.rs searches and edits it under mu.
pub struct Table {
    pub code: Block<CodeEntry>,
    pub ncode: u32,
    // Recently stored pages with no decoded instructions. Publication evicts the matching slot under mu.
    #[cfg(target_arch = "wasm32")]
    pub(crate) data_pages: [u64; 64],
    // With the compiler: the decoded pages of the table counted by page number (jit/mod.rs, FILTER_SIZE), for the stores of compiled code;
    // empty until the engine first enters compiled code.
    #[cfg(feature = "aot")]
    pub filter: Block<u32>,
    #[cfg(all(feature = "aot", not(armuser_shared_memory)))]
    pub(crate) spans: Block<crate::jit::BoundSpan>,
    #[cfg(feature = "aot")]
    pub(crate) charges: Charges,
}

// What mu guards.
pub struct Shared {
    cur: *mut Node, // the published layout; replaced under op and mu, so op alone may read it
    gen: u64,
    cpus: *mut RawCpu,
    live: *mut PageBox, // the decoded pages that the slots of the current layout hold
    nlive: usize,       // how many
    allocs: *mut Alloc,
    table: Table,
    hook: Option<MemHook>,
    epoch: u64,            // the stamp of the page retired last
    retired: *mut Retired, // the retired pages and slot tables, oldest first
    retired_tail: *mut Retired,
    slabs: *mut Slab, // the slabs of chunks that have a free chunk
    #[cfg(feature = "aot")]
    installed: crate::jit::Installed, // the modules made ahead of time (jit.h, armu_aot_install)
}

/// The C object behind an [`Engine`] (`armu_engine`): the functions of [`crate::ffi`] take its address.
// armu_engine.
pub struct RawEngine {
    #[cfg(feature = "aarch32")]
    pub(crate) aarch32: bool,
    #[cfg(feature = "aarch32")]
    pub(crate) arm_features: u64,
    #[cfg(feature = "aarch32")]
    arm_rights: *const a32::Rights,
    mu: Lock, // short: the published layout, the cpu list, the code table, owned, the hook
    op: Lock, // serializes changes of the address space; held across the wait for running cpus
    sh: UnsafeCell<Shared>,
    layout: AtomicPtr<Node>,
    pub(crate) nlive: AtomicU32, // Table::ncode, readable without mu: raised before a page is decoded, lowered after the cpus were told that pages went
    nretired: AtomicU32,         // the length of Shared::retired, readable without mu by a run that ends
    code_cache_bytes: AtomicUsize, // what the decoded pages take from the allocator, the retired ones too; written under mu
    // The addresses whose decoded code the guest's ic ivau drops whatever address it names, [lo, hi), empty when hi <= lo: where one physical
    // byte may be executed at several addresses, which only the layer that mapped them knows (armu_code_alias).
    pub(crate) alias_lo: AtomicU64,
    pub(crate) alias_hi: AtomicU64,
    geo: Geo,          // the form of the decoded pages, fixed at creation
    features: u64,     // the feature set of the engine (features.rs), fixed at creation
    features_off: u64, // the features the core reports and this engine leaves out: what its decoder refuses. 0 for the default set
    #[cfg(feature = "aot")]
    pub(crate) jit: crate::jit::EngineJit, // the settings and counters of compiled code (jit.h)
    #[cfg(all(feature = "aot", armuser_shared_memory))]
    next: AtomicPtr<RawEngine>, // the next of ENGINES, under its lock
}
// SAFETY: Everything behind the shared reference is atomic, or reached under one of the two locks.
unsafe impl Sync for RawEngine {}
// SAFETY: The engine owns its lists. Moving the owner does not move any of their allocations.
unsafe impl Send for RawEngine {}
