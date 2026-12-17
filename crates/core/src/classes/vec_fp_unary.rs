// Floating-point unary instructions on vectors and scalars, in single and double precision: FABS, FNEG, FSQRT, the estimates FRECPE and FRSQRTE (vector and scalar),
// FRECPX (scalar), and the integer estimates URECPE and URSQRTE.
// The estimates are the architected 8-bit (9-bit for the integer forms) approximations (RecipEstimate, RecipSqrtEstimate of Arm DDI 0487). Both come from an integer function of the leading bits, so they are exact
// on every host. A NaN operand is quieted (IOC when it was signalling; the default NaN under FPCR.DN), a zero gives an infinity and DZC, and a reciprocal too
// large for the format overflows (OFC and IXC, an infinity or the largest finite number as FPCR.RMode says). Under FPCR.FZ a denormal operand is a zero (IDC)
// and a reciprocal estimate below the smallest normal number is a zero with UFC. FABS and FNEG only move the sign bit, as the scalar forms do.
use crate::vmem::Mem;
use crate::decode::{Insn, Op, EMPTY};
use crate::features::Feat;
use crate::fp::{bias, dnan, expm, fbits, frac, fz, isinf, isnan, iszero, nan_result, overflows_to_inf, rmode, sign};
use crate::state::*;

pub const REPORTS: &[Feat] = &[];
pub const ENDS_BLOCK: bool = false;
pub const TOP: u32 = super::top(&[0x0e, 0x1e]);

// Insn: a = the kind below, b = 1 for double precision, c = 1 for a 128-bit vector, imm = 1 for the scalar forms, rn and rd.
pub(crate) const FABS: u8 = 0;
pub(crate) const FNEG: u8 = 1;
const FRECPE: u8 = 2;
const FRSQRTE: u8 = 3;
pub(crate) const FSQRT: u8 = 4;
const URECPE: u8 = 5;
const URSQRTE: u8 = 6;
const FRECPX: u8 = 7;

pub fn decode(w: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    let vector = (w & 0x9f3e_0c00) == 0x0e20_0800;
    let scalar = (w & 0xdf3e_0c00) == 0x5e20_0800;
    if !vector && !scalar {
        return None;
    }
    let (u, hi, dbl, opcode) = ((w >> 29) & 1, (w >> 23) & 1, ((w >> 22) & 1) as u8, (w >> 12) & 31);
    let mut i = Insn { op: Op::VEC_FP_UNARY, rd: (w & 31) as u8, rn: ((w >> 5) & 31) as u8, b: dbl, c: ((w >> 30) & 1) as u8, imm: scalar as i64, ..EMPTY };
    let (kind, name) = match (opcode, u, hi) {
        (0x0f, 0, 1) if vector => (FABS, "FABS (vector, 1D reserved)\0"),
        (0x0f, 1, 1) if vector => (FNEG, "FNEG (vector, 1D reserved)\0"),
        (0x1d, 0, 1) => (FRECPE, "FRECPE (1D reserved)\0"),
        (0x1d, 1, 1) => (FRSQRTE, "FRSQRTE (1D reserved)\0"),
        (0x1f, 1, 1) if vector => (FSQRT, "FSQRT (vector, 1D reserved)\0"),
        (0x1f, 0, 1) if scalar => (FRECPX, ""),
        (0x1c, 0, 1) if vector && dbl == 0 => (URECPE, ""),
        (0x1c, 1, 1) if vector && dbl == 0 => (URSQRTE, ""),
        _ => return None,
    };
    i.a = kind;
    // The vector forms of the floating-point kinds have no 1D arrangement; the integer ones have no doubleword.
    if vector && i.c == 0 && dbl == 1 {
        return Some(Err(name));
    }
    if kind == URECPE || kind == URSQRTE {
        i.b = 0;
    }
    Some(Ok(i))
}

// The 8-bit estimate of 1 / x for x in [256, 511] read as 0.5 <= x / 512 < 1: the result lies in [256, 511].
// With a = 2x + 1, twice the midpoint of the interval of inputs that share the estimate (in units of 2^-9), the estimate is 2^19 / a halved and rounded half up.
// That is (2^19 + a) / (2a) in integer division. Every call has x in [256, 511]; a is odd, so neither a nor 2a is zero.
#[inline(always)]
pub(crate) fn recip_estimate(x: u32) -> u32 {
    let a = x.wrapping_mul(2).wrapping_add(1);
    (1u32 << 19).wrapping_add(a).checked_div(a.wrapping_mul(2)).unwrap_or(0)
}

// The least c with a * c^2 >= 2^28, by bisection: c = ceil(2^14 / sqrt(a)). Needs 257 <= a <= 1023 so that the answer lies in (0, 1024].
const fn rsqrt_root(a: u32) -> u32 {
    let (mut lo, mut hi) = (1u32, 1024u32);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if a * mid * mid >= 1 << 28 {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    lo
}

// The estimate of 1 / sqrt(x) for x in [128, 511], computed at compile time. The argument below 256 stands for [0.25, 0.5), the rest for [0.5, 1).
// a is twice the midpoint of the interval of inputs that share the estimate (in units of 2^-9 below 256 and of 2^-10 from 256 on); the estimate is
// about 2^13 / sqrt(a): half of c = ceil(2^14 / sqrt(a)), with c held to [513, 1024] so that the result lies in [256, 512).
const RSQRT: [u16; 384] = {
    let mut t = [0u16; 384];
    let mut x = 128u32;
    while x < 512 {
        let a = if x < 256 { 2 * x + 1 } else { 2 * (x & !1) + 2 };
        let c = rsqrt_root(a);
        let c = if c < 513 { 513 } else { c };
        t[(x - 128) as usize] = (c / 2) as u16;
        x += 1;
    }
    t
};

#[inline(always)]
pub(crate) fn rsqrt_estimate(x: u32) -> u32 {
    // Callers pass x in [128, 511]; the saturated 0 for anything else cannot be reached.
    match x.checked_sub(128).and_then(|i| RSQRT.get(i as usize)) {
        Some(&e) => e as u32,
        None => 0,
    }
}

// A positive finite operand of any width, as the power of two below it and the eight fraction bits after its leading one: value = (1 + top8 / 256 + ...) * 2^exp.
// e and f are its exponent and fraction fields, fbits the width of f and bias the exponent bias, so the same code serves half, single and double precision.
// A subnormal operand has its leading one found by counting, not by shifting it up one place at a time. sig must not be zero.
pub(crate) struct Lead {
    pub exp: i32,
    pub top8: u32,
}
#[inline(always)]
pub(crate) fn lead(e: u32, f: u64, fbits: u32, bias: i32) -> Lead {
    let sig = f | if e == 0 { 0 } else { 1u64 << fbits };
    let p = 63u32.saturating_sub(sig.leading_zeros()); // place of the leading one
    // The unit of f is 2^(1 - bias - fbits) for a subnormal and for the smallest normal exponent alike.
    let exp = e.max(1) as i32 - bias - fbits as i32 + p as i32;
    let top8 = (if p >= 8 { sig >> (p - 8) } else { sig << (8 - p) } & 255) as u32;
    Lead { exp, top8 }
}

// The exponent and fraction fields of the estimate of 1 / x, or None when it is too large for the format. With v = x / 2^exp in [1, 2) the estimate is
// (e / 256) / 2 where e in [256, 512) is recip_estimate of the leading bits, so its power of two is -exp - 1. A result below the smallest normal number
// is the same value as a subnormal: the significand with its leading one moves down by the missing powers of two.
#[inline(always)]
pub(crate) fn recip_fields(l: &Lead, fbits: u32, bias: i32) -> Option<u64> {
    let fraction = (recip_estimate(256 | l.top8) & 255) as u64;
    let sig = (1u64 << fbits) | (fraction << (fbits - 8));
    let biased = bias - 1 - l.exp;
    if biased > 2 * bias {
        return None;
    }
    Some(if biased >= 1 { ((biased as u64) << fbits) | (sig & ((1u64 << fbits) - 1)) } else { sig >> (1 - biased).clamp(0, 63) })
}

// The exponent and fraction fields of the estimate of 1 / sqrt(x). x is scaled by an even power of two into [0.25, 1): [0.5, 1) when exp is odd, [0.25, 0.5)
// when it is even, and the estimate of the scaled value (in [1, 2)) is then halved the exponent's worth: 2^-((exp + 1) / 2) or 2^-((exp + 2) / 2).
// The result is always a normal number.
#[inline(always)]
pub(crate) fn rsqrt_fields(l: &Lead, fbits: u32, bias: i32) -> u64 {
    let odd = l.exp & 1;
    let scaled = if odd == 1 { 256 | l.top8 } else { 128 | (l.top8 >> 1) };
    let fraction = (rsqrt_estimate(scaled) & 255) as u64;
    let biased = bias - ((l.exp + 2 - odd) >> 1);
    ((biased as u64) << fbits) | (fraction << (fbits - 8))
}

#[inline(always)]
fn exp_of<const D: bool>(u: u64) -> i32 {
    ((u & expm::<D>()) >> fbits::<D>()) as i32
}

// The NaN result for a NaN operand.
#[inline(always)]
fn quieted<const D: bool>(u: u64, fl: &mut u32) -> u64 {
    nan_result::<D>(u, fl)
}

fn frecpe<const D: bool>(u: u64, fl: &mut u32) -> u64 {
    let u = fz::<D>(u, fl);
    let s = u & sign::<D>();
    if isnan::<D>(u) {
        return quieted::<D>(u, fl);
    }
    if isinf::<D>(u) {
        return s;
    }
    if iszero::<D>(u) {
        *fl |= FPSR_DZC;
        return s | expm::<D>();
    }
    match recip_fields(&lead(exp_of::<D>(u) as u32, u & frac::<D>(), fbits::<D>(), bias::<D>()), fbits::<D>(), bias::<D>()) {
        Some(r) if (r & expm::<D>()) == 0 && (*fl & FPCR_FZ) != 0 => {
            *fl |= FPSR_UFC;
            s
        }
        Some(r) => s | r,
        None => {
            // Below 2^-128 (2^-1024) the reciprocal is out of range.
            *fl |= FPSR_OFC | FPSR_IXC;
            s | if overflows_to_inf(rmode(*fl), s != 0) { expm::<D>() } else { expm::<D>() - 1 }
        }
    }
}

fn frsqrte<const D: bool>(u: u64, fl: &mut u32) -> u64 {
    let u = fz::<D>(u, fl);
    let s = u & sign::<D>();
    if isnan::<D>(u) {
        return quieted::<D>(u, fl);
    }
    if iszero::<D>(u) {
        *fl |= FPSR_DZC;
        return s | expm::<D>();
    }
    if s != 0 {
        *fl |= FPSR_IOC;
        return dnan::<D>();
    }
    if isinf::<D>(u) {
        return 0;
    }
    rsqrt_fields(&lead(exp_of::<D>(u) as u32, u & frac::<D>(), fbits::<D>(), bias::<D>()), fbits::<D>(), bias::<D>())
}

fn frecpx<const D: bool>(u: u64, fl: &mut u32) -> u64 {
    let u = fz::<D>(u, fl);
    if isnan::<D>(u) {
        return quieted::<D>(u, fl);
    }
    let e = exp_of::<D>(u) as u64;
    let all = expm::<D>() >> fbits::<D>();
    // the exponent inverted; a zero or subnormal operand gives the largest finite exponent
    let re = if e == 0 { all - 1 } else { !e & all };
    (u & sign::<D>()) | (re << fbits::<D>())
}

// One element of a floating-point kind.
#[inline(always)]
fn element<const D: bool>(kind: u8, u: u64, fl: &mut u32) -> u64 {
    match kind {
        FABS => u & !sign::<D>(),
        FNEG => u ^ sign::<D>(),
        FRECPE => frecpe::<D>(u, fl),
        FRSQRTE => frsqrte::<D>(u, fl),
        FSQRT => crate::fp::sqrt::<D>(u, fl),
        _ => frecpx::<D>(u, fl),
    }
}

fn integer_element(kind: u8, x: u64) -> u64 {
    let x = x as u32;
    let r = if kind == URECPE {
        if x >> 31 == 0 {
            u32::MAX
        } else {
            recip_estimate(x >> 23) << 23
        }
    } else if x >> 30 == 0 {
        u32::MAX
    } else {
        rsqrt_estimate(x >> 23) << 23
    };
    r as u64
}

#[inline(never)]
fn run(i: &Insn, st: &mut CpuState) -> Flow {
    let q = u128::from_le_bytes(vr(st, i.rn));
    let d = i.b != 0;
    let width = if d { 64 } else { 32 };
    let lanes = if i.imm != 0 { 1 } else { (if i.c != 0 { 128 } else { 64 }) / width };
    let mask = if d { u64::MAX } else { 0xffff_ffff };
    let (mut out, mut fl) = (0u128, fp_env(st));
    for k in 0..lanes {
        let x = ((q >> (k * width)) as u64) & mask;
        let r = if i.a == URECPE || i.a == URSQRTE {
            integer_element(i.a, x)
        } else if d {
            element::<true>(i.a, x, &mut fl)
        } else {
            element::<false>(i.a, x, &mut fl)
        };
        out |= ((r & mask) as u128) << (k * width);
    }
    fp_done(st, fl);
    vw(st, i.rd, out.to_le_bytes());
    Flow::Next
}

#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, _m: &mut Mem) -> Flow {
    run(i, st)
}
