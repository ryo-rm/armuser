#![forbid(unsafe_code)]
use crate::bits::length;

// The key of a page's compiled code.

use crate::jit::CODE_MAP_SIZE;
use crate::state::*;

// The key of a page's compiled code: a 128-bit hash of its words, of the instruction features the engine turned off (which change how words
// decode) and of what fixes the generated code besides the words: VERSION (below), the pointer width (wasm32 or memory64), the feature
// wasm-float (with it the floating-point forms are WebAssembly's floating-point instructions, fp.rs), the layouts it addresses and whether
// the engine has a frame region (code compiled for one tests the frames where the remembered pages miss,
// E::access). The words alone fix the compiled code but for its entries (entries), and code entered at a word that is not one of them
// returns MISS. A page with a word in the hostcall region has no key (memory.rs, fill_whole). Two pages with the same key run the same
// code: a guest that finds two pages with the same key gets the compiled code of the other page's words, which it could have written
// itself.
pub const VERSION: u64 = 28;
const P1: u64 = 0x9e37_79b9_7f4a_7c15;
const P2: u64 = 0xc2b2_ae3d_27d4_eb4f;
const P3: u64 = 0x1656_67b1_9e37_79f9;
// The layouts generated code addresses; with shared memory also a mark of it, since its modules import a shared memory and a module made
// for the one does not link with the other's, and the workers that get compiled code (engine/slots.rs, WORKERS), so that code made by a build
// with another number is refused.
#[cfg(armuser_shared_memory)]
pub(super) fn layout_fields() -> [u64; 9] {
    layout(length(crate::engine::WORKERS))
}
#[cfg(armuser_shared_memory)]
fn layout(workers: u64) -> [u64; 9] {
    [
        u64::from(crate::engine::JIT_OFF),
        length(core::mem::size_of::<CpuState>()),
        length(core::mem::offset_of!(CpuState, v)),
        length(crate::vmem::JIT_CODE),
        length(crate::vmem::NEAR_ENTRY),
        length(CODE_MAP_SIZE),
        0x5348_4152_4544, // "SHARED"
        workers,
        u64::from(crate::engine::WANT_OFF) - 4 * length(crate::engine::WORKERS) + 4 * workers,
    ]
}
#[cfg(not(armuser_shared_memory))]
pub(super) fn layout_fields() -> [u64; 7] {
    [
        u64::from(crate::engine::JIT_OFF),
        length(core::mem::size_of::<CpuState>()),
        length(core::mem::offset_of!(CpuState, v)),
        length(crate::vmem::JIT_CODE),
        length(crate::vmem::NEAR_ENTRY),
        length(CODE_MAP_SIZE),
        u64::from(crate::engine::WANT_OFF),
    ]
}

/// What the key of a page holds besides its words and the frame region, for an engine that leaves out the features `off` (`armu_aot_header`).
/// The frame region is left to the key: a run maps and unmaps one, so it is a property of the moment, not of the engine. With the feature
/// wasm-relaxed-simd, `features` also has AOT_RELAXED_MADD when the check of this instance passed (relaxed.rs), which the key leaves out: code
/// made with it is the code made without it but for scalar and vector multiply-add, which compute the same results where the check passed.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AotHeader {
    pub pointer_width: u32,
    pub wasm_float: u32,
    pub version: u64,
    pub features: u64,
    pub layout: u64,
}
// The bit of AotHeader::features (ARMU_AOT_RELAXED_MADD, jit.h) that says compiled code computes scalar and vector multiply-add with relaxed SIMD: not a feature.
pub(super) const AOT_RELAXED_MADD: u64 = 1 << 63;
pub fn header(off: u64) -> AotHeader {
    AotHeader {
        pointer_width: u32::try_from(core::mem::size_of::<usize>()).unwrap_or_default(),
        wasm_float: u32::from(cfg!(feature = "wasm-float")),
        version: VERSION,
        features: off | if relaxed_madd() { AOT_RELAXED_MADD } else { 0 },
        layout: mark(layout_fields()),
    }
}
// AotHeader::layout of a layout.
#[inline(always)]
pub(super) fn mark<const N: usize>(layout: [u64; N]) -> u64 {
    let mut x = P1;
    for w in layout {
        x = (x ^ w).wrapping_mul(P3);
        x ^= x >> 31;
    }
    x
}
// For a test entry (api.rs, armu_test_aot_layout): AotHeader::layout of a build of this core with ARMU_JIT_WORKERS workers.
#[cfg(all(armuser_test_entries, armuser_shared_memory))]
pub fn layout_of(workers: u32) -> u64 {
    mark(layout(u64::from(workers)))
}

#[derive(Clone, Copy)]
pub(in crate::jit) struct Frames(pub(in crate::jit) bool);

pub fn key(words: &[u32; PAGE_WORDS], off: u64, frames: Frames) -> (u64, u64) {
    page_key(words, (VERSION, off, mark(layout_fields())), frames)
}

pub(super) fn page_key(words: &[u32; PAGE_WORDS], (version, off, layout): (u64, u64, u64), frames: Frames) -> (u64, u64) {
    let fixed = [version, length(core::mem::size_of::<usize>()), u64::from(cfg!(feature = "wasm-float")), off, layout, u64::from(frames.0)];
    let (mut a, mut b) = (P1, P2);
    let mut mix = |w: u64| {
        a = (a ^ w).wrapping_mul(P1);
        a ^= a >> 29;
        b = (b ^ w.rotate_left(23)).wrapping_mul(P3);
        b ^= b >> 31;
    };
    for &w in fixed.iter() {
        mix(w);
    }
    for [lo, hi] in words.as_chunks::<2>().0 {
        mix(u64::from(*lo) | (u64::from(*hi)) << 32);
    }
    let fin = |mut x: u64| {
        x ^= x >> 33;
        x = x.wrapping_mul(P2);
        x ^= x >> 29;
        x = x.wrapping_mul(P3);
        x ^ x >> 32
    };
    (fin(a ^ b.rotate_left(17)), fin(b ^ a.rotate_left(41)))
}

#[cfg(feature = "wasm-relaxed-simd")]
use crate::jit::relaxed::fused as relaxed_madd;
#[cfg(not(feature = "wasm-relaxed-simd"))]
fn relaxed_madd() -> bool {
    false
}

#[cfg(all(test, feature = "aarch32"))]
#[test]
fn arm_feature_bits() {
    use crate::features::arm;
    let fp = arm::VFP | arm::NEON | arm::FP16 | arm::FP16_SIMD;
    assert_eq!(arm::all(), 1 | arm::TLS | fp | arm::CRC32 | arm::AES | arm::PMULL | arm::SHA1 | arm::SHA256 | arm::DOT | arm::RDM);
}

#[cfg(all(test, target_arch = "wasm32", not(armuser_shared_memory), not(feature = "wasm-float")))]
#[test]
fn a64_page_key() {
    assert_eq!(key(&[0xd503_201f; PAGE_WORDS], 0, Frames(false)), (14_765_170_132_083_915_180, 10_411_909_313_724_869_591));
}

#[cfg(all(test, feature = "aarch32", target_arch = "wasm32", not(armuser_shared_memory), not(feature = "wasm-float")))]
#[test]
fn arm_page_key() {
    use super::arm_key;
    assert_eq!(
        arm_key(&[0xe320_f000; PAGE_WORDS], crate::features::arm::all(), Frames(false)),
        (11_066_578_784_275_560_542, 6_860_556_047_451_417_118)
    );
}
