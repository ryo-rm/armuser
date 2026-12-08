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

#[cfg(feature = "wasm-relaxed-simd")]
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
#[cfg(feature = "wasm-relaxed-simd")]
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
    fn v(a: [u32; 4]) -> v128 {
        u32x4(a[0], a[1], a[2], a[3])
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
mod simd {
    use core::arch::wasm32::*;

    // Non-zero lanes where the exponent field of a single, less lo, is above span (unsigned).
    #[inline(always)]
    fn exponent_outside(v: v128, lo: u32, span: u32) -> v128 {
        u32x4_gt(i32x4_sub(v128_and(u32x4_shr(v, 23), u32x4_splat(0xff)), u32x4_splat(lo)), u32x4_splat(span))
    }
    // Non-zero lanes where a single is not a normal number.
    #[inline(always)]
    fn not_normal(v: v128) -> v128 {
        exponent_outside(v, 1, 253)
    }
    // Non-zero lanes where a result is not certainly a normal single: a magnitude of 2^-126 or less, an infinity or a NaN.
    #[inline(always)]
    fn result_outside(r: v128) -> v128 {
        u32x4_ge(i32x4_sub(v128_and(r, u32x4_splat(0x7fff_ffff)), u32x4_splat(0x0080_0001)), u32x4_splat(0x7f80_0000 - 0x0080_0001))
    }
    // The singles of the high half in the low half.
    #[inline(always)]
    fn high(v: v128) -> v128 {
        i64x2_shuffle::<1, 1>(v, v)
    }
    // Lanes 0 and 1 of x * y + acc: the results in lanes 0 and 1 of a vector of singles, and lanes of all ones where a result is inexact.
    #[inline(always)]
    fn fma_pair(x: v128, y: v128, acc: v128) -> (v128, v128) {
        let zero = f64x2_splat(0.0);
        let p = f64x2_mul(f64x2_promote_low_f32x4(x), f64x2_promote_low_f32x4(y));
        let a = f64x2_promote_low_f32x4(acc);
        let s = f64x2_add(p, a);
        let a1 = f64x2_sub(s, p);
        let p1 = f64x2_sub(s, a1);
        let e = f64x2_add(f64x2_sub(a, a1), f64x2_sub(p, p1));
        let lost = f64x2_ne(e, zero);
        let even = i64x2_eq(v128_and(s, i64x2_splat(1)), i64x2_splat(0));
        let away = i64x2_eq(f64x2_gt(e, zero), f64x2_gt(s, zero));
        let step = i64x2_add(v128_and(away, i64x2_splat(2)), i64x2_splat(-1)); // +1 away from zero, -1 toward it
        let r = f32x4_demote_f64x2_zero(i64x2_add(s, v128_and(step, v128_and(lost, even))));
        (r, v128_or(lost, f64x2_ne(f64x2_promote_low_f32x4(r), s)))
    }
    // Lanes 0 and 1 of x * y, as fma_pair.
    #[inline(always)]
    fn mul_pair(x: v128, y: v128) -> (v128, v128) {
        let p = f64x2_mul(f64x2_promote_low_f32x4(x), f64x2_promote_low_f32x4(y));
        let r = f32x4_demote_f64x2_zero(p);
        (r, f64x2_ne(f64x2_promote_low_f32x4(r), p))
    }
    // The results of both pairs as register halves, the lanes q leaves out ignored: None when a lane is outside the class, else the halves (the high one zero
    // without q) and whether a lane is inexact. out has non-zero lanes where an operand is not a normal number.
    #[inline(always)]
    fn join(q: bool, (lo, lost_lo): (v128, v128), (hi, lost_hi): (v128, v128), out: v128) -> Option<(u64, u64, bool)> {
        let r = i64x2_shuffle::<0, 2>(lo, hi);
        let used = if q { u64x2_splat(!0) } else { u64x2(!0, 0) };
        let lost = v128_or(lost_lo, v128_and(lost_hi, u64x2_splat(if q { !0 } else { 0 })));
        if v128_any_true(v128_and(v128_or(out, result_outside(r)), used)) {
            return None;
        }
        Some((u64x2_extract_lane::<0>(r), if q { u64x2_extract_lane::<1>(r) } else { 0 }, v128_any_true(lost)))
    }
    #[target_feature(enable = "simd128")]
    pub(in super::super) fn fma_lanes(q: bool, a: (u64, u64), b: (u64, u64), c: (u64, u64)) -> Option<(u64, u64, bool)> {
        let (x, y, acc) = (u64x2(a.0, a.1), u64x2(b.0, b.1), u64x2(c.0, c.1));
        let out = v128_or(v128_or(not_normal(x), not_normal(y)), not_normal(acc));
        join(q, fma_pair(x, y, acc), fma_pair(high(x), high(y), high(acc)), out)
    }
    #[target_feature(enable = "simd128")]
    pub(in super::super) fn mul_lanes(q: bool, a: (u64, u64), b: (u64, u64)) -> Option<(u64, u64, bool)> {
        let (x, y) = (u64x2(a.0, a.1), u64x2(b.0, b.1));
        join(q, mul_pair(x, y), mul_pair(high(x), high(y)), v128_or(not_normal(x), not_normal(y)))
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod scalar {
    use super::super::{lanes, normal};

    // A single as a double: exact.
    #[inline(always)]
    fn wide(u: u64) -> f64 {
        f32::from_bits(u as u32) as f64
    }
    // Non-zero when a result is not certainly a normal single: a magnitude of 2^-126 or less, an infinity or a NaN.
    #[inline(always)]
    fn outside(r: u64) -> u64 {
        ((r & 0x7fff_ffff).wrapping_sub(0x0080_0001) >= 0x7f80_0000 - 0x0080_0001) as u64
    }
    // A lane as fp.rs fma_lane computes it: the bits, non-zero when outside the class, non-zero when inexact.
    #[inline(always)]
    fn fma_lane(x: u64, y: u64, acc: u64) -> (u64, u64, u64) {
        let out = !(normal::<false>(x) && normal::<false>(y) && normal::<false>(acc)) as u64;
        let (p, a) = (wide(x) * wide(y), wide(acc));
        let s = p + a;
        let a1 = s - p;
        let p1 = s - a1;
        let e = (a - a1) + (p - p1);
        let sb = s.to_bits();
        let step = ((e != 0.0) as u64) & !sb & 1;
        let away = ((e > 0.0) == (s > 0.0)) as u64; // e != 0 makes s != 0
        let r = f64::from_bits(sb.wrapping_add((away * 2).wrapping_sub(1) & step.wrapping_neg())) as f32;
        (r.to_bits() as u64, out | outside(r.to_bits() as u64), (e != 0.0) as u64 | (r as f64 != s) as u64)
    }
    #[inline(always)]
    fn mul_lane(x: u64, y: u64) -> (u64, u64, u64) {
        let out = !(normal::<false>(x) && normal::<false>(y)) as u64;
        let p = wide(x) * wide(y);
        let r = p as f32;
        (r.to_bits() as u64, out | outside(r.to_bits() as u64), (r as f64 != p) as u64)
    }
    #[inline(always)]
    pub(in super::super) fn fma_lanes(q: bool, a: (u64, u64), b: (u64, u64), c: (u64, u64)) -> Option<(u64, u64, bool)> {
        lanes(q, a, b, c, fma_lane)
    }
    #[inline(always)]
    pub(in super::super) fn mul_lanes(q: bool, a: (u64, u64), b: (u64, u64)) -> Option<(u64, u64, bool)> {
        lanes(q, a, b, (0, 0), |x, y, _| mul_lane(x, y))
    }
}
