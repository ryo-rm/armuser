// Half precision (IEEE 754 binary16) arithmetic. The kernel of every instruction with a half-precision operand or result. A value is its 16 bits in a u16; fl is
// the word of state.rs (fp_env): each function ORs the cumulative flags it raises (IOC, DZC, OFC, UFC, IXC) into its FPSR bits and reads the FPCR controls from it:
//   RMode  as in fp.rs: the rounding step, the result of an overflow and the sign of an exact zero sum.
//   FZ16   the flush-to-zero of half-precision arithmetic: a denormal operand is read as a zero (IDC is not raised for a half), a tiny result is a zero with UFC.
//          The conversions between a half and another format take neither FZ16 nor, on the half side, FZ.
//   DN     every NaN result is the default NaN.
//   AHP    for the conversions to and from a half only (FCVT, FCVTL, FCVTN): the alternative format, which has no infinity and no NaN and whose top exponent
//          holds numbers. A NaN converts to a zero and a value too large to the largest magnitude, both with IOC.
//
// Everything is computed in integers. A finite number is m * 2^e with m below 2^11, so the exact sum, product, quotient (with a remainder), root (with a remainder)
// and fused sum of such numbers fit a u64, and one routine (round_pack) rounds the exact value once and derives the flags from the bits it drops. This is the design of the
// single and double kernel in fp.rs, kept as a separate kernel because a half and its exact results fit machine words here, where fp.rs needs 128-bit values.
// No host floating-point type is used; widening a half to a single or a double goes through the rounding routine of fp.rs, exactly.
//
// NaN rules, as in fp.rs: an operand NaN is picked by Arm priority (a signalling NaN before a quiet one, in operand order) and quieted, with IOC for a signalling one;
// an operation that makes a NaN from numbers (inf - inf, 0 * inf, 0 / 0, the root of a negative number) returns the default NaN with IOC.
// Underflow needs a result that is tiny before rounding and inexact. No path may panic.
// A class calls the part of the kernel that its instructions need.

use crate::classes::vec_fp_unary::{lead, recip_fields, rsqrt_fields};
use crate::fp::{mode_of, overflows_to_inf, rmode, rnd, rounds_up, U128};
use crate::state::{FPCR_AHP, FPCR_DN, FPCR_FZ, FPCR_FZ16, FPSR_DZC, FPSR_IDC, FPSR_IOC, FPSR_IXC, FPSR_OFC, FPSR_UFC};

pub(crate) const SIGN: u16 = 0x8000;
pub(crate) const INF: u16 = 0x7c00; // also the exponent field
pub(crate) const FRAC: u16 = 0x03ff;
pub(crate) const QUIET: u16 = 0x0200;
pub(crate) const DEFAULT_NAN: u16 = 0x7e00;
pub(crate) const ONE: u16 = 0x3c00;
const TWO: u16 = 0x4000;
const ONE_AND_HALF: u16 = 0x3e00;
const THREE: u16 = 0x4200;

// The rounding of an instruction: the argument of round_int and to_fixed.
pub(crate) const NEAREST_EVEN: u8 = 0;
pub(crate) const PLUS_INF: u8 = 1;
pub(crate) const MINUS_INF: u8 = 2;
pub(crate) const TOWARD_ZERO: u8 = 3;
pub(crate) const NEAREST_AWAY: u8 = 4;
pub(crate) const CURRENT: u8 = crate::fp::CURRENT; // the mode of FPCR: FRINTI and FRINTX

#[inline(always)]
pub(crate) fn is_nan(h: u16) -> bool {
    (h & INF) == INF && (h & FRAC) != 0
}
#[inline(always)]
pub(crate) fn is_snan(h: u16) -> bool {
    is_nan(h) && (h & QUIET) == 0
}
#[inline(always)]
pub(crate) fn is_inf(h: u16) -> bool {
    (h & !SIGN) == INF
}
#[inline(always)]
pub(crate) fn is_zero(h: u16) -> bool {
    (h & !SIGN) == 0
}
#[inline(always)]
fn negative(h: u16) -> bool {
    (h & SIGN) != 0
}
#[inline(always)]
fn signed(neg: bool, h: u16) -> u16 {
    if neg {
        h | SIGN
    } else {
        h
    }
}

// The NaN result of an operation on these operands, in the order the instruction gives them: the first signalling NaN (IOC), else the first quiet NaN, quieted.
// None when no operand is a NaN.
pub(crate) fn nans(ops: &[u16], fl: &mut u32) -> Option<u16> {
    let (mut snan, mut qnan) = (None, None);
    for &o in ops {
        if is_snan(o) {
            snan = snan.or(Some(o));
        }
        if is_nan(o) {
            qnan = qnan.or(Some(o));
        }
    }
    if snan.is_some() {
        *fl |= FPSR_IOC;
    }
    if (*fl & FPCR_DN) != 0 {
        return qnan.map(|_| DEFAULT_NAN);
    }
    snan.map(|o| o | QUIET).or(qnan)
}
// FPCR.FZ16: a denormal operand of half-precision arithmetic is read as a zero of its sign.
#[inline(always)]
pub(crate) fn fz(h: u16, fl: &u32) -> u16 {
    if (*fl & FPCR_FZ16) != 0 && (h & INF) == 0 {
        h & SIGN
    } else {
        h
    }
}
// The exact sum zero of two terms of opposite sign: +0, or -0 when FPCR rounds toward minus infinity.
#[inline(always)]
fn zero_sum(fl: &u32) -> u16 {
    if rmode(*fl) == MINUS_INF {
        SIGN
    } else {
        0
    }
}

// The magnitude of a finite non-zero half as m * 2^e, with 0 < m < 2^11 and -24 <= e <= 5.
#[inline(always)]
fn unpack(h: u16) -> (u64, i32) {
    let (ex, fr) = (((h & INF) >> 10) as i32, (h & FRAC) as u64);
    if ex == 0 {
        (fr, -24)
    } else {
        (fr | 0x400, ex - 25)
    }
}

// The half that the exact value (m + t) * 2^e, negated when neg, rounds to in the mode of FPCR.RMode, with its flags: m != 0, and 0 <= t < 1 with t > 0 exactly
// when sticky, which needs m >= 2^12 (the part below 2^e is then below the bit that decides the rounding). A magnitude that rounds above the largest half is
// OFC and IXC, with an infinity or the largest half as the mode says; a rounded value is IXC, with UFC when the exact value is below the smallest normal number.
// Under FPCR.FZ16 a value below the smallest normal number is a zero with UFC alone.
pub(crate) fn round_pack(neg: bool, m: u64, e: i32, sticky: bool, fl: &mut u32) -> u16 {
    let flush = (*fl & FPCR_FZ16) != 0;
    round_to(neg, m, e, sticky, flush, false, fl)
}
// round_pack for a conversion from another format: nothing is flushed, and with alt the result is in the alternative format (AHP), whose largest
// magnitude 0x7fff is what a value beyond it becomes, with IOC.
fn round_to(neg: bool, m: u64, e: i32, sticky: bool, flush: bool, alt: bool, fl: &mut u32) -> u16 {
    if m == 0 {
        return signed(neg, 0);
    }
    let top = e.saturating_add(63 - m.leading_zeros() as i32); // the exponent of the leading bit
    if top > 15 + alt as i32 {
        return overflow(neg, alt, fl);
    }
    // q: the exponent of the last bit the format keeps at this magnitude; s: the number of bits of m below it.
    // (top > -14 is top - 10 > -24 without the subtraction, which overflows for an exponent near i32::MIN; any such value is below the smallest subnormal)
    let q = if top > -14 { top - 10 } else { -24 };
    let s = q.saturating_sub(e);
    if top < -14 && flush {
        *fl |= FPSR_UFC;
        return signed(neg, 0);
    }
    // guard: the first dropped bit; rest: whether anything below it is set
    let (mut mant, guard, rest);
    if s <= 0 {
        // nothing is dropped: m has at most 11 bits here, and the shift is below 11
        mant = m.wrapping_shl((-s) as u32 & 15);
        (guard, rest) = (false, false);
    } else if s >= 64 {
        // all of m is below the smallest subnormal, and reaches its half only as the top bit of a 64-bit m
        mant = 0;
        (guard, rest) = if s == 64 { (m >> 63 != 0, m << 1 != 0 || sticky) } else { (false, true) };
    } else {
        let s = s as u32;
        mant = m >> s;
        let dropped = m & ((1u64 << s) - 1);
        let mid = 1u64 << (s - 1);
        (guard, rest) = (dropped & mid != 0, dropped & (mid - 1) != 0 || sticky);
    }
    if rounds_up(rmode(*fl), neg, (mant & 1) != 0, guard, rest) {
        mant += 1;
    }
    // mant carries the implicit bit of a normal number, so the exponent field is one less than its own; a carry out of the rounding moves it up by itself.
    let bits = (((q + 24) as u64) << 10) + mant;
    if bits >= if alt { 0x8000 } else { INF as u64 } {
        return overflow(neg, alt, fl);
    }
    if guard || rest {
        *fl |= if top < -14 { FPSR_IXC | FPSR_UFC } else { FPSR_IXC };
    }
    signed(neg, bits as u16)
}
// The result of a magnitude beyond the format.
fn overflow(neg: bool, alt: bool, fl: &mut u32) -> u16 {
    if alt {
        *fl |= FPSR_IOC;
        return signed(neg, 0x7fff);
    }
    *fl |= FPSR_OFC | FPSR_IXC;
    signed(neg, if overflows_to_inf(rmode(*fl), neg) { INF } else { INF - 1 })
}

// a + b, or a - b when subtract.
fn add_sub(a: u16, b: u16, subtract: bool, fl: &mut u32) -> u16 {
    let (a, b) = (fz(a, fl), fz(b, fl));
    if let Some(n) = nans(&[a, b], fl) {
        return n;
    }
    let b = if subtract { b ^ SIGN } else { b };
    if is_inf(a) || is_inf(b) {
        if is_inf(a) && is_inf(b) && a != b {
            *fl |= FPSR_IOC;
            return DEFAULT_NAN;
        }
        return if is_inf(a) { a } else { b };
    }
    if is_zero(a) || is_zero(b) {
        if is_zero(a) && is_zero(b) {
            return if a == b { a } else { zero_sum(fl) };
        }
        return if is_zero(a) { b } else { a };
    }
    let ((ma, ea), (mb, eb)) = (unpack(a), unpack(b));
    let e = if ea < eb { ea } else { eb };
    // the exponents differ by at most 29, so the aligned magnitudes have at most 40 bits
    let (x, y) = (ma << ((ea - e) as u32 & 31), mb << ((eb - e) as u32 & 31));
    if negative(a) == negative(b) {
        return round_pack(negative(a), x + y, e, false, fl);
    }
    if x == y {
        return zero_sum(fl); // an exact difference of zero
    }
    if x > y {
        round_pack(negative(a), x - y, e, false, fl)
    } else {
        round_pack(negative(b), y - x, e, false, fl)
    }
}

// FADD: a + b.
pub(crate) fn add(a: u16, b: u16, fl: &mut u32) -> u16 {
    add_sub(a, b, false, fl)
}
// FSUB: a - b. FABD is its result without the sign.
pub(crate) fn sub(a: u16, b: u16, fl: &mut u32) -> u16 {
    add_sub(a, b, true, fl)
}

fn product(a: u16, b: u16, extended: bool, fl: &mut u32) -> u16 {
    let (a, b) = (fz(a, fl), fz(b, fl));
    if let Some(n) = nans(&[a, b], fl) {
        return n;
    }
    let neg = negative(a ^ b);
    if is_inf(a) || is_inf(b) {
        if is_zero(a) || is_zero(b) {
            if extended {
                return signed(neg, TWO);
            }
            *fl |= FPSR_IOC;
            return DEFAULT_NAN;
        }
        return signed(neg, INF);
    }
    if is_zero(a) || is_zero(b) {
        return signed(neg, 0);
    }
    let ((ma, ea), (mb, eb)) = (unpack(a), unpack(b));
    round_pack(neg, ma * mb, ea + eb, false, fl)
}

// FMUL: a * b. FNMUL is its result with the sign bit inverted, a NaN result included.
pub(crate) fn mul(a: u16, b: u16, fl: &mut u32) -> u16 {
    product(a, b, false, fl)
}
// FMULX: a * b, except that zero times infinity is 2 with the sign of the product, and raises nothing.
pub(crate) fn mulx(a: u16, b: u16, fl: &mut u32) -> u16 {
    product(a, b, true, fl)
}

// FDIV: a / b. A finite non-zero number divided by zero is an infinity with DZC.
pub(crate) fn div(a: u16, b: u16, fl: &mut u32) -> u16 {
    let (a, b) = (fz(a, fl), fz(b, fl));
    if let Some(n) = nans(&[a, b], fl) {
        return n;
    }
    let neg = negative(a ^ b);
    if (is_inf(a) && is_inf(b)) || (is_zero(a) && is_zero(b)) {
        *fl |= FPSR_IOC;
        return DEFAULT_NAN;
    }
    if is_inf(a) || is_zero(b) {
        if !is_inf(a) {
            *fl |= FPSR_DZC;
        }
        return signed(neg, INF);
    }
    if is_inf(b) || is_zero(a) {
        return signed(neg, 0);
    }
    let ((ma, ea), (mb, eb)) = (unpack(a), unpack(b));
    // 24 more bits of the dividend give a quotient of at least 13 bits; the remainder is the sticky part
    let n = ma << 24;
    let q = n.checked_div(mb).unwrap_or(0);
    round_pack(neg, q, ea - eb - 24, q * mb != n, fl)
}

// FSQRT. The root of a negative number is the default NaN with IOC; the root of -0 is -0.
pub(crate) fn sqrt(a: u16, fl: &mut u32) -> u16 {
    let a = fz(a, fl);
    if let Some(n) = nans(&[a], fl) {
        return n;
    }
    if is_zero(a) {
        return a;
    }
    if negative(a) {
        *fl |= FPSR_IOC;
        return DEFAULT_NAN;
    }
    if is_inf(a) {
        return a;
    }
    let (mut m, mut e) = unpack(a);
    if (e & 1) != 0 {
        m <<= 1;
        e -= 1;
    }
    // m * 2^30 is below 2^42 and its integer root has at least 15 bits; the remainder is the sticky part
    let x = m << 30;
    let (mut r, mut bit) = (0u64, 1u64 << 21);
    while bit != 0 {
        let t = r | bit;
        if t * t <= x {
            r = t;
        }
        bit >>= 1;
    }
    round_pack(false, r, (e - 30) >> 1, r * r != x, fl)
}

// The exact sum of a product p * 2^ep (p below 2^22, not zero) and an addend c * 2^ec (c below 2^11, not zero), each with its sign, times 2^scale, rounded once.
fn fused(pneg: bool, p: u64, ep: i32, cneg: bool, c: u64, ec: i32, scale: i32, fl: &mut u32) -> u16 {
    let d = ep - ec;
    // big and small: the terms as integers at the exponent e. When the exponents are more than 40 apart, the term with the larger exponent gets 16 more bits
    // (at least 17 in all) and the other, which is below one unit of them, is the sticky part.
    let (big, bneg, small, sneg, e, sticky);
    if d > 40 {
        (big, bneg, small, sneg, e, sticky) = (p << 16, pneg, 0, cneg, ep - 16, true);
    } else if d >= 0 {
        (big, bneg, small, sneg, e, sticky) = (p << (d as u32 & 63), pneg, c, cneg, ec, false);
    } else if d >= -40 {
        (big, bneg, small, sneg, e, sticky) = (c << ((-d) as u32 & 63), cneg, p, pneg, ep, false);
    } else {
        (big, bneg, small, sneg, e, sticky) = (c << 16, cneg, 0, pneg, ec - 16, true);
    }
    let e = e + scale;
    if bneg == sneg {
        return round_pack(bneg, big + small, e, sticky, fl);
    }
    if sticky {
        // big - t = (big - 1) + (1 - t)
        return round_pack(bneg, big - 1, e, true, fl);
    }
    if big == small {
        return zero_sum(fl); // an exact difference of zero
    }
    if big > small {
        round_pack(bneg, big - small, e, false, fl)
    } else {
        round_pack(sneg, small - big, e, false, fl)
    }
}

// FMADD and the vector FMLA: a + n * m with one rounding. The other forms negate operands first, by inverting the sign bit (of a NaN too):
// FMSUB and FMLS negate n; FNMADD negates n and a; FNMSUB negates a.
// A NaN addend comes first in the Arm order; zero times infinity with a quiet NaN addend is the default NaN with IOC.
pub(crate) fn mul_add(a: u16, n: u16, m: u16, fl: &mut u32) -> u16 {
    let (a, n, m) = (fz(a, fl), fz(n, fl), fz(m, fl));
    let zero_inf = (is_inf(n) && is_zero(m)) || (is_zero(n) && is_inf(m));
    if zero_inf && is_nan(a) && !is_snan(a) {
        *fl |= FPSR_IOC;
        return DEFAULT_NAN;
    }
    if let Some(x) = nans(&[a, n, m], fl) {
        return x;
    }
    let pneg = negative(n ^ m);
    if zero_inf || ((is_inf(n) || is_inf(m)) && is_inf(a) && negative(a) != pneg) {
        *fl |= FPSR_IOC;
        return DEFAULT_NAN;
    }
    if is_inf(n) || is_inf(m) {
        return signed(pneg, INF);
    }
    if is_inf(a) {
        return a;
    }
    if is_zero(n) || is_zero(m) {
        if is_zero(a) {
            return if negative(a) == pneg { a } else { zero_sum(fl) };
        }
        return a;
    }
    let ((mn, en), (mm, em)) = (unpack(n), unpack(m));
    if is_zero(a) {
        return round_pack(pneg, mn * mm, en + em, false, fl);
    }
    let (ma, ea) = unpack(a);
    fused(pneg, mn * mm, en + em, negative(a), ma, ea, 0, fl)
}

// c - a * b, times 2^scale, with one rounding: the steps of the Newton iterations. Zero times infinity gives the constant itself.
// The hardware negates a first, so a NaN result that comes from a has its sign inverted.
fn step(a: u16, b: u16, c: u16, scale: i32, at_zero_inf: u16, fl: &mut u32) -> u16 {
    let (a, b) = (fz(a, fl) ^ SIGN, fz(b, fl));
    if let Some(n) = nans(&[a, b], fl) {
        return n;
    }
    let pneg = negative(a ^ b);
    if is_inf(a) || is_inf(b) {
        if is_zero(a) || is_zero(b) {
            return at_zero_inf;
        }
        return signed(pneg, INF);
    }
    if is_zero(a) || is_zero(b) {
        return at_zero_inf;
    }
    let ((ma, ea), (mb, eb), (mc, ec)) = (unpack(a), unpack(b), unpack(c));
    fused(pneg, ma * mb, ea + eb, false, mc, ec, scale, fl)
}
// FRECPS: 2 - a * b with one rounding; 2 for zero times infinity. A NaN taken from a has its sign inverted.
pub(crate) fn recip_step(a: u16, b: u16, fl: &mut u32) -> u16 {
    step(a, b, TWO, 0, TWO, fl)
}
// FRSQRTS: (3 - a * b) / 2 with one rounding, the halving included; 1.5 for zero times infinity. A NaN taken from a has its sign inverted.
pub(crate) fn rsqrt_step(a: u16, b: u16, fl: &mut u32) -> u16 {
    step(a, b, THREE, -1, ONE_AND_HALF, fl)
}

// FRECPE: the 8-bit estimate of 1 / a. Zero gives an infinity with DZC; a magnitude below 2^-16, whose reciprocal is out of range, overflows (OFC and IXC, an
// infinity or the largest half as FPCR.RMode says). Under FPCR.FZ16 an estimate below the smallest normal number is a zero with UFC.
pub(crate) fn recip_estimate_half(a: u16, fl: &mut u32) -> u16 {
    let a = fz(a, fl);
    if let Some(n) = nans(&[a], fl) {
        return n;
    }
    let s = a & SIGN;
    if is_inf(a) {
        return s;
    }
    if is_zero(a) {
        *fl |= FPSR_DZC;
        return s | INF;
    }
    match recip_fields(&lead(((a & INF) >> 10) as u32, (a & FRAC) as u64, 10, 15), 10, 15) {
        Some(r) if (r as u16 & INF) == 0 && (*fl & FPCR_FZ16) != 0 => {
            *fl |= FPSR_UFC;
            s
        }
        Some(r) => s | r as u16,
        None => overflow(s != 0, false, fl),
    }
}

// FRSQRTE: the 8-bit estimate of 1 / sqrt(a). Zero gives an infinity with DZC, a negative number the default NaN with IOC.
pub(crate) fn rsqrt_estimate_half(a: u16, fl: &mut u32) -> u16 {
    let a = fz(a, fl);
    if let Some(n) = nans(&[a], fl) {
        return n;
    }
    if is_zero(a) {
        *fl |= FPSR_DZC;
        return (a & SIGN) | INF;
    }
    if negative(a) {
        *fl |= FPSR_IOC;
        return DEFAULT_NAN;
    }
    if is_inf(a) {
        return 0;
    }
    rsqrt_fields(&lead(((a & INF) >> 10) as u32, (a & FRAC) as u64, 10, 15), 10, 15) as u16
}

// FRECPX: the exponent inverted and the fraction cleared; a zero or subnormal operand gives the largest finite exponent.
pub(crate) fn recip_exponent(a: u16, fl: &mut u32) -> u16 {
    let a = fz(a, fl);
    if let Some(n) = nans(&[a], fl) {
        return n;
    }
    let e = a & INF;
    (a & SIGN) | if e == 0 { 0x7800 } else { !e & INF }
}

// A finite or infinite half as an integer that orders as the values do; the two zeros are equal.
#[inline(always)]
fn key(h: u16) -> i32 {
    let mag = (h & !SIGN) as i32;
    if negative(h) {
        -mag
    } else {
        mag
    }
}

// FCMP and FCCMP (signal = false), FCMPE and FCCMPE (signal = true): the N, Z, C and V flags in bits 31 to 28. A NaN compares unordered (C and V);
// it raises IOC when it is signalling, or always when signal.
pub(crate) fn compare(a: u16, b: u16, signal: bool, fl: &mut u32) -> u32 {
    let (a, b) = (fz(a, fl), fz(b, fl));
    if is_nan(a) || is_nan(b) {
        if signal || is_snan(a) || is_snan(b) {
            *fl |= FPSR_IOC;
        }
        return 0x3000_0000;
    }
    let (x, y) = (key(a), key(b));
    if x == y {
        0x6000_0000
    } else if x < y {
        0x8000_0000
    } else {
        0x2000_0000
    }
}
// FCMEQ: a == b. False for a NaN operand, with IOC only for a signalling one.
pub(crate) fn eq(a: u16, b: u16, fl: &mut u32) -> bool {
    compare(a, b, false, fl) == 0x6000_0000
}
// FCMGE: a >= b. False for a NaN operand, with IOC for any NaN. FCMLE swaps the operands, FACGE clears their signs first.
pub(crate) fn ge(a: u16, b: u16, fl: &mut u32) -> bool {
    let f = compare(a, b, true, fl);
    f == 0x6000_0000 || f == 0x2000_0000
}
// FCMGT: a > b. False for a NaN operand, with IOC for any NaN. FCMLT swaps the operands, FACGT clears their signs first.
pub(crate) fn gt(a: u16, b: u16, fl: &mut u32) -> bool {
    compare(a, b, true, fl) == 0x2000_0000
}

// FMAX (kind 0), FMIN (1), FMAXNM (2), FMINNM (3). A NaN operand wins by the Arm priority, except that the NM kinds let a number win over a quiet NaN.
// +0 is larger than -0.
pub(crate) fn max_min(kind: u8, a: u16, b: u16, fl: &mut u32) -> u16 {
    let min = kind & 1 != 0;
    let (a, b) = (fz(a, fl), fz(b, fl));
    let (mut x, mut y) = (a, b);
    if kind & 2 != 0 {
        // the quiet NaN becomes the identity of the operation, so the number is the result
        let identity = signed(!min, INF);
        if is_nan(a) && !is_snan(a) && !is_nan(b) {
            x = identity;
        } else if is_nan(b) && !is_snan(b) && !is_nan(a) {
            y = identity;
        }
    }
    if let Some(n) = nans(&[x, y], fl) {
        return n;
    }
    let (kx, ky) = (key(x), key(y));
    if kx == ky {
        // equal values differ only in the sign of a zero
        return if min { x | y } else { x & y };
    }
    if (kx < ky) == min {
        x
    } else {
        y
    }
}

// FRINTN (NEAREST_EVEN), FRINTP (PLUS_INF), FRINTM (MINUS_INF), FRINTZ (TOWARD_ZERO), FRINTA (NEAREST_AWAY), and FRINTI and FRINTX, which round as FPCR says
// (CURRENT). exact is true for FRINTX only: IXC when the result differs from the operand. A zero result keeps the sign of the operand.
pub(crate) fn round_int(a: u16, mode: u8, exact: bool, fl: &mut u32) -> u16 {
    let (a, mode) = (fz(a, fl), mode_of(mode, *fl));
    if let Some(n) = nans(&[a], fl) {
        return n;
    }
    let ex = ((a & INF) >> 10) as i32 - 15;
    if ex >= 10 || is_zero(a) {
        return a; // an integer already, an infinity, or a zero
    }
    let neg = negative(a);
    let toward = match mode {
        PLUS_INF => !neg,
        MINUS_INF => neg,
        _ => false,
    };
    let r = if ex < 0 {
        // Below one: zero, or one when the mode rounds away, or when the magnitude is above one half (or is one half and ties go away).
        let up = toward
            || (ex == -1
                && match mode {
                    NEAREST_EVEN => (a & FRAC) != 0,
                    NEAREST_AWAY => true,
                    _ => false,
                });
        signed(neg, if up { ONE } else { 0 })
    } else {
        let sh = (10 - ex) as u32 & 15; // the fraction bits, 1 to 10
        let mask = (1u16 << sh) - 1;
        let rest = a & mask;
        if rest == 0 {
            return a;
        }
        let half = 1u16 << (sh - 1);
        let odd = ((a >> sh) & 1) != 0 || (ex == 0 && sh == 10);
        let up = match mode {
            NEAREST_EVEN => rest > half || (rest == half && odd),
            NEAREST_AWAY => rest >= half,
            _ => toward,
        };
        // a carry out of the fraction moves into the exponent, which is the next power of two
        (a & !mask).wrapping_add(if up { 1 << sh } else { 0 })
    };
    if exact {
        *fl |= FPSR_IXC;
    }
    r
}

// FCVTZS and FCVTZU (TOWARD_ZERO), FCVTNS/NU (NEAREST_EVEN), FCVTPS/PU (PLUS_INF), FCVTMS/MU (MINUS_INF), FCVTAS/AU (NEAREST_AWAY): a * 2^fbits rounded to an
// integer of width bits (16, 32 or 64), signed unless unsigned; fbits is 0, or the fraction bits of a fixed-point result (at most 64).
// The result is zero-extended to 64 bits. A NaN gives 0 and a value out of range the nearest end of the range, both with IOC and nothing else; a rounded value
// in range is IXC.
pub(crate) fn to_fixed(a: u16, fbits: u32, mode: u8, unsigned: bool, width: u32, fl: &mut u32) -> u64 {
    let ones = if width >= 64 { u64::MAX } else { (1u64 << (width & 63)) - 1 };
    let (max, min) = if unsigned { (ones, 0) } else { (ones >> 1, (ones >> 1) + 1) };
    let a = fz(a, fl);
    if is_nan(a) {
        *fl |= FPSR_IOC;
        return 0;
    }
    let neg = negative(a);
    if is_inf(a) {
        *fl |= FPSR_IOC;
        return if neg { min } else { max };
    }
    if is_zero(a) {
        return 0;
    }
    let (m, e) = unpack(a);
    let e = e + fbits as i32; // -24 to 69
                              // int: the magnitude truncated; rest and half: the dropped part and its midpoint, compared in the same unit
    let (int, rest, half);
    if e >= 0 {
        if e as u32 > m.leading_zeros() {
            // 2^64 or more
            *fl |= FPSR_IOC;
            return if neg { min } else { max };
        }
        (int, rest, half) = (m << (e as u32 & 63), 0, 1);
    } else {
        let s = (-e) as u32 & 31; // 1 to 24
        (int, rest, half) = (m >> s, m & ((1u64 << s) - 1), 1u64 << (s - 1));
    }
    let up = match mode {
        NEAREST_EVEN => rest > half || (rest == half && (int & 1) != 0),
        NEAREST_AWAY => rest >= half,
        PLUS_INF => rest != 0 && !neg,
        MINUS_INF => rest != 0 && neg,
        _ => false,
    };
    let int = int.saturating_add(up as u64);
    if neg {
        if int > min {
            *fl |= FPSR_IOC;
            return min;
        }
    } else if int > max {
        *fl |= FPSR_IOC;
        return max;
    }
    if rest != 0 {
        *fl |= FPSR_IXC;
    }
    (if neg { int.wrapping_neg() } else { int }) & ones
}

// SCVTF (unsigned = false) and UCVTF (true): the integer v, already sign- or zero-extended to 64 bits by the caller, divided by 2^fbits (0, or the fraction
// bits of a fixed-point operand), rounded once. An integer above the largest half is an infinity with OFC and IXC.
pub(crate) fn from_fixed(v: u64, fbits: u32, unsigned: bool, fl: &mut u32) -> u16 {
    let neg = !unsigned && (v as i64) < 0;
    let mag = if neg { v.wrapping_neg() } else { v };
    round_pack(neg, mag, -(fbits as i32 & 127), false, fl)
}

// The half for an infinity or a NaN of a wider format: payload is the top nine bits of the fraction below its quiet bit, signalling whether that bit is clear.
// The alternative format has neither: an infinity is its largest magnitude and a NaN a zero, both with IOC.
fn from_special(neg: bool, nan: bool, signalling: bool, payload: u16, fl: &mut u32) -> u16 {
    if (*fl & FPCR_AHP) != 0 {
        *fl |= FPSR_IOC;
        return signed(neg, if nan { 0 } else { 0x7fff });
    }
    if !nan {
        return signed(neg, INF);
    }
    if signalling {
        *fl |= FPSR_IOC;
    }
    if (*fl & FPCR_DN) != 0 {
        return DEFAULT_NAN;
    }
    signed(neg, DEFAULT_NAN | (payload & 0x1ff))
}
// FCVT from a single: rounded once. A NaN keeps its sign and the top of its payload and is quieted, with IOC when it was signalling.
// FPCR.FZ reads a denormal single as zero (IDC); the half result is never flushed.
pub(crate) fn from_single(s: u32, fl: &mut u32) -> u16 {
    let neg = (s >> 31) != 0;
    let (ex, fr) = (((s >> 23) & 0xff) as i32, (s & 0x7f_ffff) as u64);
    let alt = (*fl & FPCR_AHP) != 0;
    if ex == 0xff {
        return from_special(neg, fr != 0, fr & 0x40_0000 == 0, (fr >> 13) as u16, fl);
    }
    if ex == 0 {
        if fr != 0 && (*fl & FPCR_FZ) != 0 {
            *fl |= FPSR_IDC;
            return signed(neg, 0);
        }
        return round_to(neg, fr, -149, false, false, alt, fl);
    }
    round_to(neg, fr | 0x80_0000, ex - 150, false, false, alt, fl)
}
// FCVT from a double: as from_single.
pub(crate) fn from_double(d: u64, fl: &mut u32) -> u16 {
    let neg = (d >> 63) != 0;
    let (ex, fr) = (((d >> 52) & 0x7ff) as i32, d & 0xf_ffff_ffff_ffff);
    let alt = (*fl & FPCR_AHP) != 0;
    if ex == 0x7ff {
        return from_special(neg, fr != 0, fr & (1 << 51) == 0, (fr >> 42) as u16, fl);
    }
    if ex == 0 {
        if fr != 0 && (*fl & FPCR_FZ) != 0 {
            *fl |= FPSR_IDC;
            return signed(neg, 0);
        }
        return round_to(neg, fr, -1074, false, false, alt, fl);
    }
    round_to(neg, fr | (1 << 52), ex - 1075, false, false, alt, fl)
}
// Whether a half that is the operand of a conversion is a NaN or an infinity: never in the alternative format.
#[inline(always)]
fn special(a: u16, fl: &u32) -> bool {
    (a & INF) == INF && (*fl & FPCR_AHP) == 0
}
// FCVT to a double, the bits: exact. A NaN keeps its sign and its payload at the top of the fraction and is quieted, with IOC when it was signalling.
pub(crate) fn to_double(a: u16, fl: &mut u32) -> u64 {
    let s = ((a >> 15) as u64) << 63;
    if special(a, fl) && is_nan(a) {
        if is_snan(a) {
            *fl |= FPSR_IOC;
        }
        if (*fl & FPCR_DN) != 0 {
            return 0x7ff8_0000_0000_0000;
        }
        return s | 0x7ff8_0000_0000_0000 | (((a & 0x1ff) as u64) << 42);
    }
    if special(a, fl) {
        return s | 0x7ff0_0000_0000_0000;
    }
    if is_zero(a) {
        return s;
    }
    let (m, e) = unpack(a);
    // exact: an integer below 2^12 times a power of two inside the range of a double
    s | rnd::<true>(false, U128 { hi: 0, lo: m }, e, false, &mut 0)
}
// FCVT to a single, the bits: as to_double.
pub(crate) fn to_single(a: u16, fl: &mut u32) -> u32 {
    let s = ((a >> 15) as u32) << 31;
    if special(a, fl) && is_nan(a) {
        if is_snan(a) {
            *fl |= FPSR_IOC;
        }
        if (*fl & FPCR_DN) != 0 {
            return 0x7fc0_0000;
        }
        return s | 0x7fc0_0000 | (((a & 0x1ff) as u32) << 13);
    }
    if special(a, fl) {
        return s | 0x7f80_0000;
    }
    if is_zero(a) {
        return s;
    }
    let (m, e) = unpack(a);
    // exact, as in to_double: 11 bits and an exponent of -24 to 5 fit a single
    s | rnd::<false>(false, U128 { hi: 0, lo: m }, e, false, &mut 0) as u32
}
