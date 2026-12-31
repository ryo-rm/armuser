#![forbid(unsafe_code)]

// The lanes of the single-precision vector forms (fp.rs, the lanes of a vector form) in the target's floating-point arithmetic: compiled on WebAssembly with
// the feature wasm-float only, and the only place in the core where f32 and f64 appear. WebAssembly fixes f32 and f64 addition, subtraction, multiplication,
// comparison, promotion and demotion, scalar and in f64x2 and f32x4 lanes, to IEEE 754 rounding to nearest, ties to even, with no mode to change it, no flag,
// no trap and no flush of denormal numbers; only the bits of a NaN result are left open, and no NaN computed here is ever returned. So these results do not
// depend on the host, as the integer code's do not.
//
// fma_lanes and mul_lanes have the contract of those of fp.rs (the same entry conditions: FPCR.RMode to nearest and AHP clear, which the caller checks, and
// every operand a normal number) and return only what the kernel returns: None wherever a lane's result is not certainly a normal single, and the caller then
// leaves the whole instruction to the kernel, which decides it, flags included. A result is kept only when its magnitude lies above the smallest normal number
// 2^-126 and below infinity: the rounding is then the only event, so FPSR.IXC is the only flag, FPCR.FZ and FPCR.DN change nothing (as for the integer lanes),
// and a result that may have been tiny before its rounding (it rounded up to 2^-126) or that overflowed is the kernel's. IXC is exact: it is derived from an
// error term that is computed exactly, never from a comparison that could miss a lost bit.
//
// A lane of FMUL, x * y: the product of two singles has at most 48 significant bits and a magnitude between 2^-252 and 2^256, so it is exact in a double, its
// demotion is the one rounding, and it is inexact exactly when the single differs from it.
// A lane of FMLA and FMLS, x * y + acc: the product is exact in a double (above), and the sum p + acc cannot overflow one, nor lose a bit below the
// smallest normal double. Rounding that sum to a double and then to a single is a double rounding that can differ from the one rounding the architecture
// asks for: a sum of a 48-bit product and a single is not a sum of two singles, for which a double would be wide enough (Figueroa, When is double rounding
// innocuous?, ACM SIGNUM Newsletter 30(3), 1995). So the sum is rounded to odd at 53 bits first, which then rounds to nearest at 24 bits as the exact sum
// would, because 53 >= 24 + 2 (Boldo and Melquiond, Emulation of a FMA and correctly rounded sums: proved algorithms using rounding to odd, IEEE Transactions
// on Computers 57(4), 2008): the rounding needs no fall-back.
// TwoSum (Moller, Quasi double-precision in floating point addition, BIT 5, 1965; Knuth, TAOCP vol. 2, section 4.2.2) gives s = p + acc rounded to a double
// and its error e, with p + acc = s + e exactly, in six operations under rounding to nearest, without a condition on the operands. Fast2Sum (Dekker, A
// floating-point technique for extending the available precision, Numerische Mathematik 18, 1971) takes three, but only with |p| >= |acc|, which needs
// selects to order the two.
// When e is not zero the exact sum lies strictly between s and its neighbour on the side of e, and rounding to odd replaces s with the one of the two with
// an odd significand: one step of the bits when s is even, away from zero when e has the sign of s, toward zero otherwise (from a power of two toward zero
// the step lands on the largest double of the binade below, which is the neighbour there). The single r then differs from the exact sum exactly when e is
// not zero (the sum is then not even a double) or r differs from s: that is IXC.
//
// On wasm32 the lanes go two at a time through f64x2 (simd below, which makes a module built with the feature need WebAssembly SIMD); on wasm64, whose SIMD
// intrinsics Rust has not stabilised, one at a time (scalar below). tests/unit/classes/fp_fast.cpp compares every form that takes them with the kernel on the
// wasm32 and wasm64 presets (the test unit_wasm_float).

#[cfg(all(feature = "aot", feature = "wasm-relaxed-simd"))]
pub(crate) use relaxed::relaxed_fused;
#[cfg(not(target_arch = "wasm32"))]
pub(super) use scalar::{fma_lanes, mul_lanes};

// The check of the feature wasm-relaxed-simd (jit/relaxed.rs keeps its outcome): WebAssembly lets an engine compute f32x4.relaxed_madd(a, b, c), a * b + c,
// and f32x4.relaxed_nmadd, -(a * b) + c, either with one rounding or with the product rounded first, and promises only that one engine gives the same results
// for the whole run of a program. These are the instructions compiled code emits for FMLA and FMLS (jit/fp.rs), run here in the engine that runs the
// module, on lanes where the two roundings differ: x = 2^i (1 + 2^-12), y = 2^j (1 + 2^-12), whose product 2^(i+j) (1 + 2^-11 + 2^-24) is a tie that
// rounds to 2^(i+j) (1 + 2^-11), and c the negated rounded product (in lane 2 that less 2^-23 of it), so that the fused sum keeps 2^(i+j-24) (lane 2,
// 2^(i+j-23) more) and the other does not. Every expected result is a normal single. The operands pass through black_box, so that neither the compiler nor
// wasm-opt folds the instructions away. With this function in the module, the module validates only in an engine with relaxed SIMD.
#[cfg(all(feature = "aot", feature = "wasm-relaxed-simd"))]
mod relaxed {
    #[cfg(target_arch = "wasm32")]
    use core::arch::wasm32::*;
    #[cfg(target_arch = "wasm64")]
    use core::arch::wasm64::*;
    use core::hint::black_box;

    const X: [u32; 4] = [0x3f80_0800, 0xc480_0800, 0x3f80_0800, 0x2b80_0800];
    const Y: [u32; 4] = [0x3f80_0800, 0x3580_0800, 0x4e80_0800, 0xbf80_0800];
    const C_MADD: [u32; 4] = [0xbf80_1000, 0x3a80_1000, 0xce80_0fff, 0x2b80_1000];
    const C_NMADD: [u32; 4] = [0x3f80_1000, 0xba80_1000, 0x4e80_0fff, 0xab80_1000];
    // x * y + c and -(x * y) + c rounded once.
    const MADD: [u32; 4] = [0x3380_0000, 0xae80_0000, 0x4340_0000, 0x9f80_0000];
    const NMADD: [u32; 4] = [0xb380_0000, 0x2e80_0000, 0xc340_0000, 0x1f80_0000];

    #[inline(always)]
    fn v([a, b, c, d]: [u32; 4]) -> v128 {
        u32x4(a, b, c, d)
    }
    // True when both instructions gave the results of one rounding in every lane. skew, 0 but in a test (jit/relaxed.rs), is xored into the expected
    // results, so that the check fails in an engine that fuses.
    #[target_feature(enable = "simd128,relaxed-simd")]
    pub(crate) fn relaxed_fused(skew: u32) -> bool {
        let (x, y) = (black_box(v(X)), black_box(v(Y)));
        let madd = f32x4_relaxed_madd(x, y, black_box(v(C_MADD)));
        let nmadd = f32x4_relaxed_nmadd(x, y, black_box(v(C_NMADD)));
        let s = u32x4_splat(skew);
        i32x4_all_true(v128_and(i32x4_eq(madd, v128_xor(v(MADD), s)), i32x4_eq(nmadd, v128_xor(v(NMADD), s))))
    }
}
#[cfg(target_arch = "wasm32")]
pub(super) use simd::{fma_lanes, mul_lanes};

#[cfg(target_arch = "wasm32")]
mod simd;

#[cfg(not(target_arch = "wasm32"))]
mod scalar {
    use super::super::{lanes, normal, Lanes};
    use crate::bits::low32;

    // Only normal results above the smallest normal can be accepted. Round the 29 discarded bits
    // to nearest even and let outside reject a carry to infinity or a value below the normal range.
    #[inline(always)]
    fn narrow(bits: u64) -> u64 {
        let magnitude = bits & !(1 << 63);
        let biased = magnitude.wrapping_sub(896u64 << 52);
        if !(1u64 << 52..255u64 << 52).contains(&biased) {
            return 0;
        }
        let rounded = biased + ((1 << 28) - 1) + ((biased >> 29) & 1);
        ((bits >> 32) & (1 << 31)) | (rounded >> 29)
    }

    // A single as a double: exact.
    #[inline(always)]
    fn wide(u: u64) -> f64 {
        f64::from(f32::from_bits(low32(u)))
    }
    // Non-zero when a result is not certainly a normal single: a magnitude of 2^-126 or less, an infinity or a NaN.
    #[inline(always)]
    fn outside(r: u64) -> u64 {
        u64::from((r & 0x7fff_ffff).wrapping_sub(0x0080_0001) >= 0x7f80_0000 - 0x0080_0001)
    }
    // A lane as fp.rs fma_lane computes it: the bits, non-zero when outside the class, non-zero when inexact.
    #[inline(always)]
    fn fma_lane(x: u64, y: u64, acc: u64) -> (u64, u64, u64) {
        let out = u64::from(!(normal::<false>(x) && normal::<false>(y) && normal::<false>(acc)));
        let (p, a) = (wide(x) * wide(y), wide(acc));
        let s = p + a;
        let a1 = s - p;
        let p1 = s - a1;
        let e = (a - a1) + (p - p1);
        let sb = s.to_bits();
        let step = u64::from(e != 0.0) & !sb & 1;
        let away = u64::from((e > 0.0) == (s > 0.0)); // e != 0 makes s != 0
        let r = narrow(sb.wrapping_add((away * 2).wrapping_sub(1) & step.wrapping_neg()));
        (r, out | outside(r), u64::from(e != 0.0) | u64::from(wide(r) != s))
    }
    #[inline(always)]
    fn mul_lane(x: u64, y: u64) -> (u64, u64, u64) {
        let out = u64::from(!(normal::<false>(x) && normal::<false>(y)));
        let p = wide(x) * wide(y);
        let r = narrow(p.to_bits());
        (r, out | outside(r), u64::from(wide(r) != p))
    }
    #[inline(always)]
    pub(in super::super) fn fma_lanes(q: Lanes, a: (u64, u64), b: (u64, u64), c: (u64, u64)) -> Option<(u64, u64, bool)> {
        lanes(q, [a, b, c], fma_lane)
    }
    #[inline(always)]
    pub(in super::super) fn mul_lanes(q: Lanes, a: (u64, u64), b: (u64, u64)) -> Option<(u64, u64, bool)> {
        lanes(q, [a, b, (0, 0)], |x, y, _| mul_lane(x, y))
    }
}
