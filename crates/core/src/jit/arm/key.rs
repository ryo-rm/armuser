use super::*;
use crate::jit::JitCtx;

pub(crate) fn arm_header(features: u64) -> AotHeader {
    use crate::{a32::State, features::arm};
    use core::mem::{offset_of, size_of};
    const ARM_VERSION: u64 = 0x4133_3200_0000_000b;
    const _: () = assert!(VERSION < 1 << 56);
    const _: () = assert!(arm::all() & AOT_RELAXED_MADD == 0);
    let layout = mark([
        mark(LAYOUT),
        size_of::<State>() as u64,
        offset_of!(State, r) as u64,
        offset_of!(State, d) as u64,
        crate::a32::APSR_OFFSET as u64,
        crate::a32::THUMB_OFFSET as u64,
        crate::a32::IT_OFFSET as u64,
        offset_of!(JitCtx, arm_event) as u64,
        offset_of!(JitCtx, arm_rights) as u64,
        offset_of!(JitCtx, arm_window) as u64,
        offset_of!(JitCtx, arm_helpers) as u64,
        size_of::<JitCtx>() as u64,
    ]);
    AotHeader {
        pointer_width: size_of::<usize>() as u32,
        wasm_float: cfg!(feature = "wasm-float") as u32,
        version: ARM_VERSION,
        features: arm::all() & !features,
        layout,
    }
}

// One worker slot holds both maps.
pub(in crate::jit) fn arm_key(words: &[u32; PAGE_WORDS], features: u64, frames: bool) -> (u64, u64) {
    let h = arm_header(features);
    page_key(words, h.version, h.features, h.layout, frames)
}
