#![forbid(unsafe_code)]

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
// and fused sum of such numbers fit a u64, and one routine (Term::round) rounds the exact value once and derives the flags from the bits it drops. This is the design of the
// single and double kernel in fp.rs, kept as a separate kernel because a half and its exact results fit machine words here, where fp.rs needs 128-bit values.
// Widening to a single or a double is exact.
//
// NaN rules, as in fp.rs: an operand NaN is picked by Arm priority (a signalling NaN before a quiet one, in operand order) and quieted, with IOC for a signalling one;
// an operation that makes a NaN from numbers (inf - inf, 0 * inf, 0 / 0, the root of a negative number) returns the default NaN with IOC.
// Underflow needs a result that is tiny before rounding and inexact. No path may panic.
// A class calls the part of the kernel that its instructions need.

use crate::bits::{low16, low32, ones};
use crate::classes::vec_fp_unary::{lead, recip_fields, rsqrt_fields};
use crate::fp::scalar::{Fixed, Inexact, Rounding, Signal, Signedness};
use crate::fp::{mode_of, overflows_to_inf, rmode, rounds_up};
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
    (h & !SIGN) > INF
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

#[derive(Clone, Copy)]
struct Sign(bool);

impl Sign {
    #[inline(always)]
    fn apply(self, h: u16) -> u16 {
        h | (u16::from(self.0) << 15)
    }
}

#[derive(Clone, Copy)]
struct Term {
    neg: bool,
    m: u64,
    e: i32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    Ieee,
    Flush,
    Alternative,
}

impl Format {
    fn conversion(fl: u32) -> Self {
        if fl & FPCR_AHP != 0 {
            Self::Alternative
        } else {
            Self::Ieee
        }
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

// The magnitude of a finite non-zero half as m * 2^e, with 0 < m < 2^11 and -24 <= e <= 5 (6 for the largest AHP exponent).
#[inline(always)]
fn unpack(h: u16) -> (u64, i32) {
    let (ex, fr) = (i32::from((h & INF) >> 10), u64::from(h & FRAC));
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
impl Term {
    #[inline]
    fn round(self, tail: Tail, fl: &mut u32) -> u16 {
        let format = if *fl & FPCR_FZ16 != 0 { Format::Flush } else { Format::Ieee };
        round_to(self, tail, format, fl)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tail {
    Exact,
    Sticky,
}
impl From<bool> for Tail {
    fn from(sticky: bool) -> Self {
        if sticky {
            Self::Sticky
        } else {
            Self::Exact
        }
    }
}
// Rounding for a conversion from another format: nothing is flushed, and with alt the result is in the alternative format (AHP), whose largest
// magnitude 0x7fff is what a value beyond it becomes, with IOC.
fn round_to(term: Term, tail: Tail, format: Format, fl: &mut u32) -> u16 {
    let Term { neg, m, e } = term;
    let alt = format == Format::Alternative;
    if m == 0 {
        return Sign(neg).apply(0);
    }
    // Exponents come from unpacking a finite operand or aligning its significand.
    let top = e + (63 - m.leading_zeros().cast_signed()); // the exponent of the leading bit
    if top > 15 + i32::from(alt) {
        return overflow(Sign(neg), format, fl);
    }
    // q: the exponent of the last bit the format keeps at this magnitude; s: the number of bits of m below it.
    let q = (top - 10).max(-24);
    let s = q - e;
    if top < -14 && format == Format::Flush {
        *fl |= FPSR_UFC;
        return Sign(neg).apply(0);
    }
    // guard: the first dropped bit; rest: whether anything below it is set
    let (mut mant, guard, rest) = discarded(m, s, tail);
    let packed = u64::from((q + 24).cast_unsigned()) << 10;
    // Exact products need no rounding or exception checks. Native FMUL H took 0.81x as long.
    if !guard && !rest {
        return Sign(neg).apply(low16(packed + mant));
    }
    if rounds_up(rmode(*fl), neg, (mant & 1) != 0, guard, rest) {
        mant += 1;
    }
    // mant carries the implicit bit of a normal number, so the exponent field is one less than its own; a carry out of the rounding moves it up by itself.
    let bits = packed + mant;
    if bits >= if alt { 0x8000 } else { u64::from(INF) } {
        return overflow(Sign(neg), format, fl);
    }
    *fl |= if top < -14 { FPSR_IXC | FPSR_UFC } else { FPSR_IXC };
    Sign(neg).apply(low16(bits))
}
// Kept bits, first dropped bit and whether any lower bit is set.
#[inline]
fn discarded(m: u64, shift: i32, tail: Tail) -> (u64, bool, bool) {
    let sticky = tail == Tail::Sticky;
    match shift {
        ..=0 => (m.wrapping_shl(shift.unsigned_abs()), false, false),
        1..=63 => {
            let shift = shift.cast_unsigned();
            let mid = 1u64 << (shift - 1);
            (m >> shift, m & mid != 0, m & (mid - 1) != 0 || sticky)
        }
        64 => (0, m >> 63 != 0, m << 1 != 0 || sticky),
        _ => (0, false, true),
    }
}

// The result of a magnitude beyond the format.
fn overflow(Sign(neg): Sign, format: Format, fl: &mut u32) -> u16 {
    if format == Format::Alternative {
        *fl |= FPSR_IOC;
        return Sign(neg).apply(0x7fff);
    }
    *fl |= FPSR_OFC | FPSR_IXC;
    Sign(neg).apply(if overflows_to_inf(rmode(*fl), neg) { INF } else { INF - 1 })
}

// Subtraction flips the sign after NaN processing.
fn add_sub(a: u16, b: u16, flip: u16, fl: &mut u32) -> u16 {
    let (a, b) = (fz(a, fl), fz(b, fl));
    if let Some(n) = nans(&[a, b], fl) {
        return n;
    }
    let b = b ^ flip;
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
    let (x, y) = (ma << ((ea - e).cast_unsigned() & 31), mb << ((eb - e).cast_unsigned() & 31));
    if negative(a) == negative(b) {
        return Term { neg: negative(a), m: x + y, e }.round(Tail::Exact, fl);
    }
    if x == y {
        return zero_sum(fl); // an exact difference of zero
    }
    if x > y {
        Term { neg: negative(a), m: x - y, e }.round(Tail::Exact, fl)
    } else {
        Term { neg: negative(b), m: y - x, e }.round(Tail::Exact, fl)
    }
}

// FADD: a + b.
pub(crate) fn add(a: u16, b: u16, fl: &mut u32) -> u16 {
    add_sub(a, b, 0, fl)
}
// FSUB: a - b. FABD is its result without the sign.
pub(crate) fn sub(a: u16, b: u16, fl: &mut u32) -> u16 {
    add_sub(a, b, SIGN, fl)
}

enum Product {
    Standard,
    Extended,
}
fn product(a: u16, b: u16, kind: Product, fl: &mut u32) -> u16 {
    let (a, b) = (fz(a, fl), fz(b, fl));
    if let Some(n) = nans(&[a, b], fl) {
        return n;
    }
    let neg = negative(a ^ b);
    if is_inf(a) || is_inf(b) {
        if is_zero(a) || is_zero(b) {
            if let Product::Extended = kind {
                return Sign(neg).apply(TWO);
            }
            *fl |= FPSR_IOC;
            return DEFAULT_NAN;
        }
        return Sign(neg).apply(INF);
    }
    if is_zero(a) || is_zero(b) {
        return Sign(neg).apply(0);
    }
    let ((ma, ea), (mb, eb)) = (unpack(a), unpack(b));
    Term { neg, m: ma * mb, e: ea + eb }.round(Tail::Exact, fl)
}

// FMUL: a * b. FNMUL is its result with the sign bit inverted, a NaN result included.
pub(crate) fn mul(a: u16, b: u16, fl: &mut u32) -> u16 {
    product(a, b, Product::Standard, fl)
}
// FMULX: a * b, except that zero times infinity is 2 with the sign of the product, and raises nothing.
pub(crate) fn mulx(a: u16, b: u16, fl: &mut u32) -> u16 {
    product(a, b, Product::Extended, fl)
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
        return Sign(neg).apply(INF);
    }
    if is_inf(b) || is_zero(a) {
        return Sign(neg).apply(0);
    }
    let ((ma, ea), (mb, eb)) = (unpack(a), unpack(b));
    // 24 more bits of the dividend give a quotient of at least 13 bits; the remainder is the sticky part
    let n = ma << 24;
    let q = n.checked_div(mb).unwrap_or(0);
    Term { neg, m: q, e: ea - eb - 24 }.round(Tail::from(q * mb != n), fl)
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
    let r = x.isqrt();
    Term { neg: false, m: r, e: (e - 30) >> 1 }.round(Tail::from(r * r != x), fl)
}

// The exact sum of a product p * 2^ep (p below 2^22, not zero) and an addend c * 2^ec (c below 2^11, not zero), each with its sign, times 2^scale, rounded once.
// Inlining the fused operation took 0.85x as long on native FNMSUB H.
#[inline(always)]
fn fused(product: Term, addend: Term, scale: i32, fl: &mut u32) -> u16 {
    let Term { neg: pneg, m: p, e: ep } = product;
    let Term { neg: cneg, m: c, e: ec } = addend;
    let d = ep - ec;
    // big and small: the terms as integers at the exponent e. When the exponents are more than 40 apart, the term with the larger exponent gets 16 more bits
    // (at least 17 in all) and the other, which is below one unit of them, is the sticky part.
    let (big, bneg, small, sneg, e, sticky);
    if d > 40 {
        (big, bneg, small, sneg, e, sticky) = (p << 16, pneg, 0, cneg, ep - 16, true);
    } else if d >= 0 {
        (big, bneg, small, sneg, e, sticky) = (p << (d.cast_unsigned() & 63), pneg, c, cneg, ec, false);
    } else if d >= -40 {
        (big, bneg, small, sneg, e, sticky) = (c << (d.unsigned_abs() & 63), cneg, p, pneg, ep, false);
    } else {
        (big, bneg, small, sneg, e, sticky) = (c << 16, cneg, 0, pneg, ec - 16, true);
    }
    let e = e + scale;
    if bneg == sneg {
        return Term { neg: bneg, m: big + small, e }.round(Tail::from(sticky), fl);
    }
    if sticky {
        // big - t = (big - 1) + (1 - t)
        return Term { neg: bneg, m: big - 1, e }.round(Tail::Sticky, fl);
    }
    if big == small {
        return zero_sum(fl); // an exact difference of zero
    }
    if big > small {
        Term { neg: bneg, m: big - small, e }.round(Tail::Exact, fl)
    } else {
        Term { neg: sneg, m: small - big, e }.round(Tail::Exact, fl)
    }
}

// FMADD and the vector FMLA: a + n * m with one rounding. The other forms negate operands first, by inverting the sign bit (of a NaN too):
// FMSUB and FMLS negate n; FNMADD negates n and a; FNMSUB negates a.
// A NaN addend comes first in the Arm order; zero times infinity with a quiet NaN addend is the default NaN with IOC.
#[inline(always)]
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
        return Sign(pneg).apply(INF);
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
        return Term { neg: pneg, m: mn * mm, e: en + em }.round(Tail::Exact, fl);
    }
    let (ma, ea) = unpack(a);
    fused(Term { neg: pneg, m: mn * mm, e: en + em }, Term { neg: negative(a), m: ma, e: ea }, 0, fl)
}

// c - a * b, times 2^scale, with one rounding: the steps of the Newton iterations. Zero times infinity gives the constant itself.
// The hardware negates a first, so a NaN result that comes from a has its sign inverted.
enum Step {
    Reciprocal,
    ReciprocalSqrt,
}
fn step(a: u16, b: u16, kind: Step, fl: &mut u32) -> u16 {
    let (c, scale, at_zero_inf) = match kind {
        Step::Reciprocal => (TWO, 0, TWO),
        Step::ReciprocalSqrt => (THREE, -1, ONE_AND_HALF),
    };
    let (a, b) = (fz(a, fl) ^ SIGN, fz(b, fl));
    if let Some(n) = nans(&[a, b], fl) {
        return n;
    }
    let pneg = negative(a ^ b);
    if is_inf(a) || is_inf(b) {
        if is_zero(a) || is_zero(b) {
            return at_zero_inf;
        }
        return Sign(pneg).apply(INF);
    }
    if is_zero(a) || is_zero(b) {
        return at_zero_inf;
    }
    let ((ma, ea), (mb, eb), (mc, ec)) = (unpack(a), unpack(b), unpack(c));
    fused(Term { neg: pneg, m: ma * mb, e: ea + eb }, Term { neg: false, m: mc, e: ec }, scale, fl)
}
// FRECPS: 2 - a * b with one rounding; 2 for zero times infinity. A NaN taken from a has its sign inverted.
pub(crate) fn recip_step(a: u16, b: u16, fl: &mut u32) -> u16 {
    step(a, b, Step::Reciprocal, fl)
}
// FRSQRTS: (3 - a * b) / 2 with one rounding, the halving included; 1.5 for zero times infinity. A NaN taken from a has its sign inverted.
pub(crate) fn rsqrt_step(a: u16, b: u16, fl: &mut u32) -> u16 {
    step(a, b, Step::ReciprocalSqrt, fl)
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
    match recip_fields(&lead(u32::from((a & INF) >> 10), u64::from(a & FRAC), 10, 15), 10, 15) {
        Some(r) if (low16(r) & INF) == 0 && (*fl & FPCR_FZ16) != 0 => {
            *fl |= FPSR_UFC;
            s
        }
        Some(r) => s | low16(r),
        None => overflow(Sign(s != 0), Format::Ieee, fl),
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
    low16(rsqrt_fields(&lead(u32::from((a & INF) >> 10), u64::from(a & FRAC), 10, 15), 10, 15))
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
    let mag = i32::from(h & !SIGN);
    if negative(h) {
        -mag
    } else {
        mag
    }
}

// FCMP and FCCMP (signal = false), FCMPE and FCCMPE (signal = true): the N, Z, C and V flags in bits 31 to 28. A NaN compares unordered (C and V);
// it raises IOC when it is signalling, or always when signal.
#[inline(always)]
#[expect(clippy::fn_params_excessive_bools, reason = "Shared AArch32 and vector kernel signature")]
pub(crate) fn compare(a: u16, b: u16, signal: bool, fl: &mut u32) -> u32 {
    compare_flags(a, b, Signal::new(u8::from(signal)), fl)
}

#[inline(always)]
pub(crate) fn compare_flags(a: u16, b: u16, signal: Signal, fl: &mut u32) -> u32 {
    let (a, b) = (fz(a, fl), fz(b, fl));
    if is_nan(a) || is_nan(b) {
        if signal == Signal::AllNaNs || is_snan(a) || is_snan(b) {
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
#[inline(always)]
pub(crate) fn max_min(kind: u8, a: u16, b: u16, fl: &mut u32) -> u16 {
    let min = kind & 1 != 0;
    let (a, b) = (fz(a, fl), fz(b, fl));
    if is_nan(a) || is_nan(b) {
        if kind & 2 != 0 {
            if is_nan(a) && !is_snan(a) && !is_nan(b) {
                return b;
            }
            if is_nan(b) && !is_snan(b) && !is_nan(a) {
                return a;
            }
        }
        return nans(&[a, b], fl).unwrap_or(DEFAULT_NAN);
    }
    // Reversing negative encodings places -0 immediately below +0.
    let ordered = |x| if negative(x) { !x } else { x | SIGN };
    if (ordered(a) < ordered(b)) == min {
        a
    } else {
        b
    }
}

// FRINTN (NEAREST_EVEN), FRINTP (PLUS_INF), FRINTM (MINUS_INF), FRINTZ (TOWARD_ZERO), FRINTA (NEAREST_AWAY), and FRINTI and FRINTX, which round as FPCR says
// (CURRENT). exact is true for FRINTX only: IXC when the result differs from the operand. A zero result keeps the sign of the operand.
#[inline(always)]
#[expect(clippy::fn_params_excessive_bools, reason = "Shared AArch32 and vector kernel signature")]
pub(crate) fn round_int(a: u16, mode: u8, exact: bool, fl: &mut u32) -> u16 {
    integral(a, Rounding::new(mode), Inexact::new(u8::from(exact)), fl)
}

#[inline(always)]
pub(crate) fn integral(a: u16, mode: Rounding, exact: Inexact, fl: &mut u32) -> u16 {
    let a = fz(a, fl);
    if is_nan(a) {
        if is_snan(a) {
            *fl |= FPSR_IOC;
        }
        return if *fl & FPCR_DN != 0 { DEFAULT_NAN } else { a | QUIET };
    }
    let mode = mode_of(mode.code(), *fl);
    let ex = i32::from((a & INF) >> 10) - 15;
    if ex >= 10 || is_zero(a) {
        return a; // an integer already, an infinity, or a zero
    }
    let neg = negative(a);
    let toward = mode == if neg { MINUS_INF } else { PLUS_INF };
    let r = if ex < 0 {
        // Below one: zero, or one when the mode rounds away, or when the magnitude is above one half (or is one half and ties go away).
        let up = toward || (ex == -1 && (mode == NEAREST_AWAY || mode == NEAREST_EVEN && a & FRAC != 0));
        Sign(neg).apply(if up { ONE } else { 0 })
    } else {
        let sh = (10 - ex).cast_unsigned() & 15; // the fraction bits, 1 to 10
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
    if exact == Inexact::Report {
        *fl |= FPSR_IXC;
    }
    r
}

// FCVTZS and FCVTZU (TOWARD_ZERO), FCVTNS/NU (NEAREST_EVEN), FCVTPS/PU (PLUS_INF), FCVTMS/MU (MINUS_INF), FCVTAS/AU (NEAREST_AWAY): a * 2^fbits rounded to an
// integer of width bits (16, 32 or 64), signed unless unsigned; fbits is 0, or the fraction bits of a fixed-point result (at most 64).
// The result is zero-extended to 64 bits. A NaN gives 0 and a value out of range the nearest end of the range, both with IOC and nothing else; a rounded value
// in range is IXC.
#[inline(always)]
#[expect(clippy::fn_params_excessive_bools, clippy::too_many_arguments, reason = "Shared AArch32 and vector kernel signature")]
pub(crate) fn to_fixed(a: u16, fbits: u32, mode: u8, unsigned: bool, width: u32, fl: &mut u32) -> u64 {
    integer(a, Fixed { fraction: fbits, mode: Rounding::new(mode), sign: Signedness::new(u8::from(unsigned)), width }, fl)
}

// Inlining removes the flag spill around the conversion. Native FCVTNS X,H took 0.85x as long.
#[inline(always)]
pub(crate) fn integer(a: u16, fixed: Fixed, fl: &mut u32) -> u64 {
    let Fixed { fraction: fbits, mode, sign, width } = fixed;
    let a = fz(a, fl);
    if is_nan(a) {
        *fl |= FPSR_IOC;
        return 0;
    }
    let neg = negative(a);
    let (m, e) = unpack(a);
    let e = e.wrapping_add(fbits.cast_signed());
    let mask = ones(width);
    if e < 0 {
        // With a fractional part the magnitude rounds to at most 1024, in every signed range.
        let (mag, changed) = round_integer(m, e.unsigned_abs(), mode, Sign(neg));
        if neg && sign == Signedness::Unsigned && mag != 0 {
            *fl |= FPSR_IOC;
            return 0;
        }
        if changed {
            *fl |= FPSR_IXC;
        }
        return if neg { mag.wrapping_neg() & mask } else { mag };
    }
    if m == 0 {
        return 0;
    }
    let limit = match (sign, neg) {
        (Signedness::Unsigned, false) => mask,
        (Signedness::Unsigned, true) => 0,
        (Signedness::Signed, false) => mask >> 1,
        (Signedness::Signed, true) => (mask >> 1) + 1,
    };
    if is_inf(a) || m > limit.unbounded_shr(e.cast_unsigned()) {
        *fl |= FPSR_IOC;
        return limit;
    }
    let mag = m.wrapping_shl(e.cast_unsigned());
    if neg {
        mag.wrapping_neg() & mask
    } else {
        mag
    }
}

// The significand has at most eleven bits and the shift to the right is at most 24.
#[inline(always)]
fn round_integer(m: u64, shift: u32, mode: Rounding, Sign(neg): Sign) -> (u64, bool) {
    let int = m.wrapping_shr(shift);
    let rest = m & (1u64.wrapping_shl(shift) - 1);
    let half = 1u64.wrapping_shl(shift.wrapping_sub(1));
    let up = match mode.code() {
        NEAREST_EVEN => rest > half || (rest == half && int & 1 != 0),
        NEAREST_AWAY => rest >= half,
        PLUS_INF => rest != 0 && !neg,
        MINUS_INF => rest != 0 && neg,
        _ => false,
    };
    (int + u64::from(up), rest != 0)
}

// SCVTF (unsigned = false) and UCVTF (true): the integer v, already sign- or zero-extended to 64 bits by the caller, divided by 2^fbits (0, or the fraction
// bits of a fixed-point operand), rounded once. An integer above the largest half is an infinity with OFC and IXC.
#[expect(clippy::fn_params_excessive_bools, reason = "Shared AArch32 and vector kernel signature")]
pub(crate) fn from_fixed(v: u64, fbits: u32, unsigned: bool, fl: &mut u32) -> u16 {
    from_integer(v, fbits, Signedness::new(u8::from(unsigned)), fl)
}

#[inline]
pub(crate) fn from_integer(v: u64, fbits: u32, sign: Signedness, fl: &mut u32) -> u16 {
    let neg = sign == Signedness::Signed && v.cast_signed() < 0;
    let mag = if neg { v.wrapping_neg() } else { v };
    Term { neg, m: mag, e: -(fbits.cast_signed() & 127) }.round(Tail::Exact, fl)
}

// The half for an infinity or a NaN of a wider format: payload is the top nine bits of the fraction below its quiet bit, signalling whether that bit is clear.
// The alternative format has neither: an infinity is its largest magnitude and a NaN a zero, both with IOC.
fn from_special(Sign(neg): Sign, fraction: u64, shift: u32, fl: &mut u32) -> u16 {
    let nan = fraction != 0;
    let payload = low16(fraction.wrapping_shr(shift));
    let signalling = payload & QUIET == 0;
    if (*fl & FPCR_AHP) != 0 {
        *fl |= FPSR_IOC;
        return Sign(neg).apply(if nan { 0 } else { 0x7fff });
    }
    if !nan {
        return Sign(neg).apply(INF);
    }
    if signalling {
        *fl |= FPSR_IOC;
    }
    if (*fl & FPCR_DN) != 0 {
        return DEFAULT_NAN;
    }
    Sign(neg).apply(DEFAULT_NAN | (payload & 0x1ff))
}
// FCVT from a single: rounded once. A NaN keeps its sign and the top of its payload and is quieted, with IOC when it was signalling.
// FPCR.FZ reads a denormal single as zero (IDC); the half result is never flushed.
#[inline(always)]
pub(crate) fn from_single(s: u32, fl: &mut u32) -> u16 {
    let neg = (s >> 31) != 0;
    let (ex, fr) = (((s >> 23) & 0xff).cast_signed(), u64::from(s & 0x7f_ffff));
    let format = Format::conversion(*fl);
    if ex == 0xff {
        return from_special(Sign(neg), fr, 13, fl);
    }
    if ex == 0 {
        if fr != 0 && (*fl & FPCR_FZ) != 0 {
            *fl |= FPSR_IDC;
            return Sign(neg).apply(0);
        }
        return round_to(Term { neg, m: fr, e: -149 }, Tail::Exact, format, fl);
    }
    round_to(Term { neg, m: fr | 0x80_0000, e: ex - 150 }, Tail::Exact, format, fl)
}
// FCVT from a double: as from_single.
#[inline(always)]
pub(crate) fn from_double(d: u64, fl: &mut u32) -> u16 {
    let neg = (d >> 63) != 0;
    let (ex, fr) = (low32((d >> 52) & 0x7ff).cast_signed(), d & 0xf_ffff_ffff_ffff);
    let format = Format::conversion(*fl);
    if ex == 0x7ff {
        return from_special(Sign(neg), fr, 42, fl);
    }
    if ex == 0 {
        if fr != 0 && (*fl & FPCR_FZ) != 0 {
            *fl |= FPSR_IDC;
            return Sign(neg).apply(0);
        }
        return round_to(Term { neg, m: fr, e: -1074 }, Tail::Exact, format, fl);
    }
    round_to(Term { neg, m: fr | (1 << 52), e: ex - 1075 }, Tail::Exact, format, fl)
}
// Whether a half that is the operand of a conversion is a NaN or an infinity: never in the alternative format.
#[inline(always)]
fn special(a: u16, fl: &u32) -> bool {
    (a & INF) == INF && (*fl & FPCR_AHP) == 0
}
// All finite halves, including AHP values and subnormals, widen exactly to normal values or signed zero.
// A NaN retains its sign and payload unless DN requests the default NaN.
// Direct widening took 0.45x native on FCVT D,H and 0.44x wasm32 on FCVT S,H compared with rounding.
#[inline(always)]
fn widen<const D: bool>(a: u16, fl: &mut u32) -> u64 {
    use crate::fp::{bias, dnan, expm, fbits, frac, sign};
    let s = if negative(a) { sign::<D>() } else { 0 };
    if special(a, fl) {
        if !is_nan(a) {
            return s | expm::<D>();
        }
        if is_snan(a) {
            *fl |= FPSR_IOC;
        }
        if *fl & FPCR_DN != 0 {
            return dnan::<D>();
        }
        return s | dnan::<D>() | (u64::from(a & FRAC) << (fbits::<D>() - 10));
    }
    if is_zero(a) {
        return s;
    }
    let (m, e) = unpack(a);
    let top = 63 - m.leading_zeros();
    let exponent = (e + top.cast_signed() + bias::<D>()).cast_unsigned();
    let mantissa = m.wrapping_shl(fbits::<D>() - top) & frac::<D>();
    s | (u64::from(exponent) << fbits::<D>()) | mantissa
}

#[inline(always)]
pub(crate) fn to_double(a: u16, fl: &mut u32) -> u64 {
    widen::<true>(a, fl)
}

#[inline(always)]
pub(crate) fn to_single(a: u16, fl: &mut u32) -> u32 {
    low32(widen::<false>(a, fl))
}

#[test]
fn every_finite_half_widens_exactly() {
    use crate::fp::{rnd, U128};
    // AHP makes the top exponent finite too.
    for a in 0..=u16::MAX {
        let mut fl = FPCR_AHP;
        let (m, e) = unpack(a);
        let value = U128 { hi: 0, lo: m };
        let s = if negative(a) { 1u64 } else { 0 };
        let single = if m == 0 { s << 31 } else { rnd::<false>(negative(a), value, e, false, &mut 0) };
        let double = if m == 0 { s << 63 } else { rnd::<true>(negative(a), value, e, false, &mut 0) };
        assert_eq!(u64::from(to_single(a, &mut fl)), single);
        assert_eq!(to_double(a, &mut fl), double);
        assert_eq!(fl, FPCR_AHP);
    }
}
