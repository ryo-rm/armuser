// The compiler to WebAssembly (feature "jit", include/armuser/jit.h; off for an engine until armu_jit_enable): one wasm function per decoded
// page, of the direct region or of the page map, entered from the non-exact run loop at block boundaries. The state stays in CpuState; an
// instruction the compiler does not handle calls armu_jit_step, which runs it through the interpreter's functions. Generated code uses tail
// calls, and with the feature wasm-float a page with a vector FP form of vfp uses fixed-width SIMD (relaxed SIMD only with the feature
// wasm-relaxed-simd, for FMLA and FMLS, after the check of relaxed.rs passed). Everything the
// compiler keeps belongs to an engine (stats.rs, EngineJit; the filter of the code table and the installed modules, engine.rs) but the map
// of the function-table slots and their range, which are the module instance's (engine/slots.rs). Compiled code names no slot: it reads the slot of
// a page from the page (E::link).
//
// Ahead of time (feature "aot", which "jit" includes): compiled code does not depend on where its page lies (guest addresses are the base
// of the running page, JitCtx::base, plus a constant), only on the page's words and the entries asked for when it was made. A run can record
// each page's code with the key of its page (key), and a later run, of a build with or without the compiler, installs modules of such code by
// key (armu_aot_install): a decoded page whose words give an installed key, and are the words the host recorded with the code
// (armu_aot_compare), runs that code; any other page is interpreted or, with the compiler on, compiled as before. A page the guest rewrites is a new decoded page (memory.rs, invalidate_pages), which is looked up
// again by its new words.
//
// With shared memory (cfg(armuser_shared_memory): several workers run cpus of one engine at once), every worker has a function table of its own, and
// an instance made in one cannot be called from another: compiled code is the worker's (Worker). A decoded page holds a slot for each worker,
// and compiled code reads the one of its worker (JitCtx::jit_off); each worker compiles or installs the code it runs. What makes the code of a
// page stale is what makes the page stale: a page whose words or mapping change is retired and a new one decoded (memory.rs), and every cpu
// is told (ATTN_CODE), which compiled code polls where the interpreter would (E::must_stop); the slots of the old page go when it is freed,
// after every cpu passed a check point. A slot of another worker is emptied by that worker (engine/slots.rs, Slots::release).
#[cfg(not(target_family = "wasm"))]
compile_error!("the features jit and aot are for WebAssembly targets");
#[cfg(all(target_feature = "atomics", not(armuser_shared_memory)))]
compile_error!("with the target feature atomics, set cfg(armuser_shared_memory): compiled code is each worker's (crates/core/Cargo.toml)");
// Recorded pages and the vector min/max emitter must agree on the stored form.
const _: () = {
    use crate::classes::fp_minmax::{Form, VECTOR};
    assert!(matches!(Form::new(VECTOR), Form::Vector));
};

// The offset of a field of JitCtx.
#[cfg(feature = "jit")]
macro_rules! ctx {
    ($f:ident) => {
        u32::try_from(core::mem::offset_of!(JitCtx, $f)).unwrap_or_default()
    };
}

#[cfg(all(feature = "jit", feature = "aarch32"))]
mod arm;
#[cfg(feature = "jit")]
mod container;

pub(crate) const MAX_RUNTIME_SLOTS: u32 = 64;
mod control;
#[cfg(feature = "jit")]
mod emit;
mod exec;
#[cfg(all(feature = "jit", armuser_shared_memory))]
mod heat;
#[cfg(feature = "jit")]
mod wasm;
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
#[cfg(feature = "jit")]
mod simd;
mod stats;
#[cfg(all(armuser_test_entries, feature = "wasm-relaxed-simd"))]
pub(crate) use control::has_installed;
#[cfg(all(armuser_test_entries, feature = "wasm-relaxed-simd"))]
pub(crate) use relaxed::set_skew as relaxed_skew;
#[cfg(all(feature = "jit", feature = "aarch32"))]
pub(crate) use stats::COUNT;

use crate::engine::{slots_give, slots_take, Block, Charges, PageHead, RawEngine, Table};
use crate::state::*;
use crate::vmem::Mem;
#[cfg(all(feature = "jit", not(feature = "aarch32")))]
use container::compile_page;

#[cfg(feature = "jit")]
pub(crate) use control::enable_groups;
#[cfg(not(armuser_shared_memory))]
pub(crate) use control::published;
#[cfg(armuser_shared_memory)]
pub use control::worker_end;
pub use control::{after_restore, clear, forget_slots, install, slots, stats, AotEntry, JitStats};
#[cfg(feature = "jit")]
pub use control::{disable, enable, record};
pub(crate) use control::{engine_freed, Installed, Module};
#[cfg(any(feature = "jit", armuser_shared_memory))]
use core::sync::atomic::AtomicU32;
use core::sync::atomic::{AtomicBool, Ordering::Relaxed};
use exec::exec_one;
#[cfg(all(feature = "jit", armuser_shared_memory))]
pub use heat::Heat;
#[cfg(feature = "aarch32")]
pub(crate) use key::arm_header;
use key::key;
#[cfg(all(armuser_test_entries, armuser_shared_memory))]
pub use key::layout_of;
pub use key::{header, AotHeader};
pub use stats::EngineJit;
pub(crate) use stats::Load;
use stats::{AOT_LOADS, AOT_LOOKUPS, AOT_MATCHES, AOT_MISMATCHES, ENTRIES, INSNS, LINKS, MISSES, NO_SLOT, REFUSED};

mod runtime;
pub use runtime::*;
