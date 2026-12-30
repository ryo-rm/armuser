//! The core of armuser, an AArch64 and AArch32 user-mode emulator: decoder, execution, guest memory and CPU state, without an operating system.
//!
//! It is the interpreter behind the C API of `include/armuser/cpu.h` and `include/armuser/mem.h`, and those headers hold the contract (they are in `include/armuser/` of the armuser repository, not in this package); this crate
//! names the same things in Rust. Start from an [`Engine`] (one guest address space with its decoded code and its feature set), map memory into
//! it, make a [`Cpu`] (one guest thread), set its registers through [`Cpu::state`] and call [`Cpu::run`], which returns an [`Event`]: a system
//! call, a fault, a breakpoint, the end of the budget. Handle the event outside the run and run again.
//!
//! ```
//! use armuser_core::{Engine, Event, Prot, RunFlags};
//!
//! let engine = Engine::new().expect("an engine");
//! engine.map(0x1_0000, 4096, Prot::R | Prot::X).expect("a mapping");
//! // mov x0, #42 ; svc #0
//! let code: Vec<u8> = [0xd280_0540u32, 0xd400_0001].iter().flat_map(|w| w.to_le_bytes()).collect();
//! engine.write(0x1_0000, &code).expect("mapped memory");
//!
//! let mut cpu = engine.new_cpu().expect("a cpu");
//! cpu.state().pc = 0x1_0000;
//! let event = cpu.run(0, RunFlags::NONE).expect("a run");
//! assert!(matches!(event, Event::Syscall { imm: 0, .. }));
//! assert_eq!(cpu.state().x[0], 42);
//! ```
//!
//! # The surface
//!
//! - An [`Engine`] and its [`Config`]; the guest memory of an engine ([`Engine::map`], [`Engine::read`], [`Engine::write`]) and its [`Prot`], its breakpoints, its hostcall region and its
//!   [`MemHook`]; a [`FrameTable`] for an engine whose pages get their memory one by one ([`Engine::map_frames`]).
//! - A [`Cpu`], its [`CpuState`], its [`RunFlags`] and the [`Event`] of a run; [`Cpu::split`] gives the [`StopHandle`] with which another thread stops a run.
//! - [`Error`] and [`ErrorKind`]: why a call failed.
//! - The architecture [`Features`], the levels and the [`Hwcaps`] of an engine: [`feature_count`], [`feature_name`], [`feature_mask`], [`level_features`] and their peers.
//! - [`ffi`]: the C functions on raw handles, the `Raw*` structures and the `ARMU_*` constants of the two headers.
//!
//! A method has the name of its C function without the prefix and without the word of its type, and `mem_` is dropped where the rest says what is done to memory
//! (`armu_cpu_run` is [`Cpu::run`], `armu_mem_map` is [`Engine::map`], `armu_mem_set_hook` is [`Engine::mem_set_hook`]); a call that can fail returns `Result` with an
//! [`Error`]. A call whose C form takes memory of the caller (`armu_mem_map` with a host pointer, `armu_mem_map_direct`) lets the engine allocate here; [`ffi`] has the C functions
//! themselves, on raw handles, for a caller that needs the other form or shares handles with C code. What the documentation does not show (`__private`, hidden methods) is
//! for the crates of the armuser repository, and no release keeps it.
//!
//! # Data races on guest memory
//!
//! The safe API leaves one data race to its caller, as the C API does: guest memory is shared, and it is never borrowed. While a [`Cpu`]
//! runs on one thread, [`Engine::read`] on bytes that the run stores to, or [`Engine::write`] on bytes that the run loads or stores,
//! is a data race in the host, and so are two cpus whose guest code races without the guest's atomics. The methods do not refuse it, since
//! bytes that no running cpu touches may be copied while cpus run; the caller keeps to the rule of `mem.h` (Host access), and a value for a
//! running guest goes through the guest's atomics there.
//!
//! The crate is `no_std` and has no allocator of its own: it calls the `calloc` and `free` the program links, and asks of `calloc` zeroed
//! blocks aligned to 8 bytes, as those of a C library are. With `--cfg armuser_code_allocator` the blocks of decoded code come from
//! `armu_code_calloc` and go back to `armu_code_free` instead, a pair with the same contract that the program defines too. Release builds
//! hold no panicking path.
// Unsafe code lives in three modules and nowhere else: the lint below denies it for the crate and exactly these three declarations allow it again
// (a fourth `allow` would compile, so review keeps the count at three). vmem: guest memory, which is never borrowed; the only code that turns a guest address into a host pointer. engine: the allocator
// and the lifetime of what an engine owns, and in its children (engine/) the slots of compiled code that the workers of an instance share. api: the C entry. Everything else (the decoder, every instruction, the run loop, the layout edits and the
// slow side of guest accesses) is safe Rust over the types those three export.
#![no_std]
#![deny(unsafe_code)]
#![deny(
    clippy::as_conversions,
    clippy::indexing_slicing,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    clippy::too_many_arguments,
    clippy::fn_params_excessive_bools,
    clippy::wildcard_enum_match_arm
)]
// The check of wasm-relaxed-simd (fp/float.rs) needs the SIMD intrinsics of wasm64, which only a nightly toolchain has; memory64 builds use one already.
#![cfg_attr(all(target_arch = "wasm64", feature = "aot", feature = "wasm-relaxed-simd"), feature(simd_wasm64))]

#[rustfmt::skip]
mod generated {
    pub mod a64_encodings;
}
// The class list generates both the operation tags and the dispatch arms.
#[macro_use]
mod classes;
#[macro_use]
mod decode;
#[macro_use]
mod dispatch;
#[cfg(feature = "aarch32")]
mod a32;
#[allow(unsafe_code)]
mod api;
pub(crate) mod arch;
mod bits;
mod branch;
mod chain;
#[cfg(test)]
mod decode_exhaustive;
#[allow(unsafe_code)]
mod engine;
mod features;
mod fp;
mod half;
mod int;
#[cfg(feature = "aot")]
mod jit;
mod load_post;
mod mem_ops;
mod memory;
mod run;
mod safe;
mod simd;
mod simd_int;
mod simd_lanes;
mod simd_operands;
mod state;
mod sys;
#[allow(unsafe_code)]
mod vmem;

// ---- the safe API ----

pub use api::{strerror, MemHook, MemHookFn};
pub use engine::Config;
#[cfg(feature = "jit")]
pub use engine::JitConfig;
pub use engine::{Cpu, CpuRunner, Engine, EngineWithFrames, FrameTable, StopHandle};
#[cfg(feature = "aot")]
pub use jit::{AotEntry, AotHeader, JitStats};
pub use safe::{Error, ErrorKind, Event, FaultKind, Features, Hwcaps, Prot, RunFlags, YieldReason};
pub use state::CpuState;

use api::without_nul;
use features::{FEATURES, LEVELS};

/// `armu_feature_count`: the number of architecture features the core lists, reported or not.
pub fn feature_count() -> u32 {
    u32::try_from(FEATURES.len()).unwrap_or_default()
}
/// `armu_feature_name`: the Arm name of feature `k` (`"FEAT_LSE"`), or `None` from [`feature_count`] on.
pub fn feature_name(k: u32) -> Option<&'static str> {
    FEATURES.get(bits::index(k)).map(|f| without_nul(f.name))
}
/// `armu_feature_mask`: the set of feature `k` alone, or `None` from [`feature_count`] on.
pub fn feature_mask(k: u32) -> Option<Features> {
    FEATURES.get(bits::index(k)).map(|f| Features::of(1 << f.bit))
}
/// `armu_feature_requires`: the features that feature `k` cannot be reported without, as a set, or `None` from [`feature_count`] on.
pub fn feature_requires(k: u32) -> Option<Features> {
    FEATURES.get(bits::index(k))?;
    Some(Features::of(features::requires(bits::index(k))))
}
/// `armu_features_default`: the set of every feature the core reports, which an engine has when its [`Config`] names none.
pub fn features_default() -> Features {
    Features::of(features::all())
}
/// `armu_features_base`: the set of the features no engine is without.
pub fn features_base() -> Features {
    Features::of(features::floor())
}
/// `armu_level_count`: the number of architecture levels an embedder can name.
pub fn level_count() -> u32 {
    u32::try_from(LEVELS.len()).unwrap_or_default()
}
/// `armu_level_name`: the name of level `k` (`"v8.2"`), or `None` from [`level_count`] on.
pub fn level_name(k: u32) -> Option<&'static str> {
    LEVELS.get(bits::index(k)).map(|l| without_nul(l.name))
}
/// `armu_level_features`: the features of the core that the level makes mandatory, with the base, as a set; `None` for a name of no level.
pub fn level_features(name: &str) -> Option<Features> {
    LEVELS.iter().find(|l| without_nul(l.name) == name).map(|l| Features::of(features::level_set(l)))
}
/// `armu_version`: the version of this crate as the C API reports it.
pub fn version() -> u32 {
    state::ARMU_VERSION
}
/// `armu_level_missing`: the name of the `i`-th feature that the level makes mandatory and that no engine of this core has, or `None`.
pub fn level_missing(name: &str, i: u32) -> Option<&'static str> {
    let l = LEVELS.iter().find(|l| without_nul(l.name) == name)?;
    features::level_missing(l, bits::index(i)).map(without_nul)
}

/// The C API of `include/armuser/cpu.h` and `include/armuser/mem.h` as this crate defines it: unsafe functions on raw handles.
///
/// The headers hold the contract of every function. [`Engine::as_raw`] and [`Cpu::as_raw`] give the handles of the safe types.
///
/// A structure is built from its `Default` and assignment: a later version adds members where the C structure does.
pub mod ffi {
    pub use crate::api::RawMemHookFn;
    #[cfg(feature = "aot")]
    pub use crate::api::{
        armu_aot_clear, armu_aot_header, armu_aot_install, armu_jit_after_restore, armu_jit_forget_slots, armu_jit_slots, armu_jit_stats, RawJitStats,
    };
    pub use crate::api::{
        armu_code_alias, armu_code_cache_bytes, armu_code_invalidate, armu_cpu_call_chain, armu_cpu_clear_exclusive, armu_cpu_free, armu_cpu_new,
        armu_cpu_request_stop, armu_cpu_run, armu_cpu_state_ptr,
    };
    pub use crate::api::{
        armu_engine_features, armu_engine_free, armu_engine_hwcaps, armu_engine_new, armu_engine_set_breakpoints, armu_engine_set_hostcall_region,
        armu_event_text,
    };
    pub use crate::api::{
        armu_feature_bit, armu_feature_count, armu_feature_mask, armu_feature_name, armu_feature_requires, armu_feature_words, armu_features_base,
        armu_features_default,
    };
    #[cfg(feature = "jit")]
    pub use crate::api::{armu_jit_disable, armu_jit_enable, armu_jit_record, RawJitConfig, RawJitGroupConfig, JIT_CONFIG_MEMBER_ENDS};
    pub use crate::api::{
        armu_level_count, armu_level_features, armu_level_missing, armu_level_name, armu_strerror, armu_sysreg_read, armu_sysreg_write, armu_version,
    };
    pub use crate::api::{
        armu_mem_host_ptr, armu_mem_map, armu_mem_map_direct, armu_mem_map_frames, armu_mem_protect, armu_mem_read, armu_mem_region_set_exec,
        armu_mem_set_hook, armu_mem_unmap, armu_mem_write,
    };
    pub use crate::engine::{RawCpu, RawEngine};
    pub use crate::state::{RawConfig, RawEvent};
    pub use crate::state::{
        ARMU_ERR_ARG, ARMU_ERR_BUSY, ARMU_ERR_FORMAT, ARMU_ERR_HOST, ARMU_ERR_NOMEM, ARMU_ERR_NO_FRAME, ARMU_ERR_SIZE, ARMU_ERR_STATE,
        ARMU_ERR_UNIMPL, ARMU_ERR_UNMAPPED, ARMU_OK, ARMU_VERSION,
    };
    pub use crate::state::{
        ARMU_EV_BLOCK, ARMU_EV_BREAKPOINT, ARMU_EV_FAULT, ARMU_EV_HOSTCALL, ARMU_EV_NO_FRAME, ARMU_EV_SYSCALL, ARMU_EV_YIELD, ARMU_YIELD_BUDGET,
        ARMU_YIELD_STOP_REQUEST,
    };
    pub use crate::state::{
        ARMU_FAULT_ALIGN, ARMU_FAULT_BRK, ARMU_FAULT_FETCH, ARMU_FAULT_KIND_MASK, ARMU_FAULT_PROT, ARMU_FAULT_READ, ARMU_FAULT_SYSREG,
        ARMU_FAULT_UNDEFINED, ARMU_FAULT_WRITE,
    };
    pub use crate::state::{
        ARMU_FRAMES_CLEAN_BIT, ARMU_MEM_HOOK_READ, ARMU_MEM_HOOK_WRITE, ARMU_PROT_R, ARMU_PROT_W, ARMU_PROT_X, ARMU_RUN_BLOCK_EVENTS, ARMU_RUN_EXACT,
        ARMU_RUN_MEM_HOOK, ARMU_RUN_TRAP_SYSREG,
    };
}

// Not an API: what the other crates of this repository (the loader, the Linux layer) and its tests take from inside the core. Nothing here is kept
// from one release to the next, which is why those crates name the exact version of this one.
#[doc(hidden)]
pub mod __private {
    #[cfg(feature = "aarch32")]
    pub mod a32 {
        pub use crate::a32::*;
    }
    #[cfg(feature = "aot")]
    pub use crate::api::worker_key_failures;
    pub use crate::api::{abort, map_fixed_frames, published_fixed_pieces};
    pub use crate::bits::index;
    pub mod chain {
        pub use crate::chain::*;
    }
    pub mod decode {
        pub use crate::decode::*;
    }
    pub mod engine {
        pub use crate::engine::*;
    }
    pub mod memory {
        pub use crate::memory::*;
    }
    pub mod run {
        pub use crate::run::*;
    }
    pub mod state {
        pub use crate::state::*;
    }
    pub mod vmem {
        pub use crate::vmem::*;
    }
}
