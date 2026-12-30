// The outcome of the check of the feature wasm-relaxed-simd (fp/float.rs, relaxed_fused) in this module instance: whether the engine that runs it computes
// f32x4.relaxed_madd and relaxed_nmadd with one rounding. Compiled code emits them for scalar and vector multiply-add only then (fp.rs, vfp), and the header of every
// engine says so (key.rs, AOT_RELAXED_MADD), so that code made ahead of time with them is installed only where the check passed. The check runs the
// first time the outcome is asked; WebAssembly promises the same results for the whole run of a program, so it runs once. A snapshot of the module's
// memory may be written back into an instance on another engine or another CPU: armu_jit_after_restore and armu_jit_forget_slots forget the outcome, and it
// is asked again.

use core::sync::atomic::AtomicU8;
use core::sync::atomic::Ordering::Relaxed;

const UNKNOWN: u8 = 0;
const FUSED: u8 = 1;
const NOT_FUSED: u8 = 2;
static OUTCOME: AtomicU8 = AtomicU8::new(UNKNOWN);

// Whether compiled code may compute scalar and vector multiply-add with the relaxed instructions.
pub(crate) fn fused() -> bool {
    match OUTCOME.load(Relaxed) {
        FUSED => true,
        NOT_FUSED => false,
        _ => {
            let ok = crate::fp::relaxed_fused(skew());
            OUTCOME.store(if ok { FUSED } else { NOT_FUSED }, Relaxed);
            ok
        }
    }
}

pub(crate) fn forget() {
    OUTCOME.store(UNKNOWN, Relaxed);
}

#[cfg(not(armuser_test_entries))]
fn skew() -> u32 {
    0
}
// A build with the test entries only (Cargo.toml, cfg(armuser_test_entries)): armu_test_jit_relaxed_skew makes the checks that run from then on compare with
// wrong results, so that they fail in an engine that fuses. An outcome already known stays.
#[cfg(armuser_test_entries)]
static SKEW: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
#[cfg(armuser_test_entries)]
fn skew() -> u32 {
    SKEW.load(Relaxed)
}
#[cfg(armuser_test_entries)]
pub(crate) fn set_skew(skew: u32) {
    SKEW.store(skew, Relaxed);
}
