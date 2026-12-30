#![forbid(unsafe_code)]

// On WebAssembly with the feature wasm-float, the lanes of a vector form are those of fp/float.rs instead (fma_lanes and mul_lanes): the same contract,
// computed with the target's floating-point instructions. The scalar fast paths are integer on every target.
#[cfg(all(feature = "wasm-float", target_family = "wasm"))]
mod float;
#[cfg(all(feature = "aot", feature = "wasm-relaxed-simd", target_family = "wasm"))]
pub(crate) use float::relaxed_fused;
#[cfg(all(feature = "wasm-float", target_family = "wasm"))]
use float::{fma_lanes, mul_lanes};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Format {
    Half,
    Single,
    Double,
}

mod arithmetic;
pub(crate) mod scalar;
pub(crate) use arithmetic::*;
pub(crate) use scalar::{decode, Precision};
