#![forbid(unsafe_code)]
use crate::bits::length;

use super::*;
use crate::jit::JitCtx;
use crate::state::PAGE_WORDS;

pub(crate) fn arm_header(features: u64) -> AotHeader {
    use crate::{a32::State, features::arm};
    use core::mem::{offset_of, size_of};
    const ARM_VERSION: u64 = 0x4133_3200_0000_000b;
    const _: () = assert!(VERSION < 1 << 56);
    const _: () = assert!(arm::all() & AOT_RELAXED_MADD == 0);
    let layout = mark([
        mark(layout_fields()),
        length(size_of::<State>()),
        length(offset_of!(State, r)),
        length(offset_of!(State, d)),
        u64::from(crate::a32::APSR_OFFSET),
        u64::from(crate::a32::THUMB_OFFSET),
        u64::from(crate::a32::IT_OFFSET),
        length(offset_of!(JitCtx, arm_event)),
        length(offset_of!(JitCtx, arm_rights)),
        length(offset_of!(JitCtx, arm_window)),
        length(offset_of!(JitCtx, arm_helpers)),
        length(size_of::<JitCtx>()),
    ]);
    AotHeader {
        pointer_width: u32::try_from(size_of::<usize>()).unwrap_or_default(),
        wasm_float: u32::from(cfg!(feature = "wasm-float")),
        version: ARM_VERSION,
        features: arm::all() & !features,
        layout,
    }
}

// One worker slot holds both maps.
pub(in crate::jit) fn arm_key(words: &[u32; PAGE_WORDS], features: u64, frames: Frames) -> (u64, u64) {
    let h = arm_header(features);
    page_key(words, (h.version, h.features, h.layout), frames)
}
