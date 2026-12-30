#![forbid(unsafe_code)]
use super::super::Lanes;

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
fn join(q: Lanes, (lo, lost_lo): (v128, v128), (hi, lost_hi): (v128, v128), out: v128) -> Option<(u64, u64, bool)> {
    let r = i64x2_shuffle::<0, 2>(lo, hi);
    let used = if q == Lanes::Four { u64x2_splat(!0) } else { u64x2(!0, 0) };
    let lost = v128_or(lost_lo, v128_and(lost_hi, u64x2_splat(if q == Lanes::Four { !0 } else { 0 })));
    if v128_any_true(v128_and(v128_or(out, result_outside(r)), used)) {
        return None;
    }
    Some((u64x2_extract_lane::<0>(r), if q == Lanes::Four { u64x2_extract_lane::<1>(r) } else { 0 }, v128_any_true(lost)))
}
#[target_feature(enable = "simd128")]
pub(in super::super) fn fma_lanes(q: Lanes, a: (u64, u64), b: (u64, u64), c: (u64, u64)) -> Option<(u64, u64, bool)> {
    let (x, y, acc) = (u64x2(a.0, a.1), u64x2(b.0, b.1), u64x2(c.0, c.1));
    let out = v128_or(v128_or(not_normal(x), not_normal(y)), not_normal(acc));
    join(q, fma_pair(x, y, acc), fma_pair(high(x), high(y), high(acc)), out)
}
#[target_feature(enable = "simd128")]
pub(in super::super) fn mul_lanes(q: Lanes, a: (u64, u64), b: (u64, u64)) -> Option<(u64, u64, bool)> {
    let (x, y) = (u64x2(a.0, a.1), u64x2(b.0, b.1));
    join(q, mul_pair(x, y), mul_pair(high(x), high(y)), v128_or(not_normal(x), not_normal(y)))
}
