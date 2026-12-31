#![forbid(unsafe_code)]

use crate::bits::{byte, field, low32, operand, Reg};
use crate::decode::{Insn, Op, EMPTY};
use crate::features::Feat;
use crate::fp::{bias, dnan, expm, fbits, frac, fz, isinf, isnan, iszero, nan_result, overflows_to_inf, rmode, sign, Precision};
use crate::simd_operands::Shape;
use crate::state::*;
use crate::vmem::Mem;

pub const REPORTS: &[Feat] = &[];
pub const ENDS_BLOCK: bool = false;
pub const TOP: u32 = super::top(&[0x0e, 0x1e]);

#[cfg(feature = "jit")]
pub(crate) const FABS: u8 = 0;
#[cfg(feature = "jit")]
pub(crate) const FNEG: u8 = 1;
#[cfg(all(feature = "jit", feature = "wasm-float"))]
pub(crate) const FSQRT: u8 = 4;

operand!(Kind, 7, Abs = 0, Neg = 1, Recip = 2, Rsqrt = 3, Sqrt = 4, UnsignedRecip = 5, UnsignedRsqrt = 6, Exponent = 7);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Unary {
    pub(crate) rd: Reg,
    pub(crate) rn: Reg,
    pub(crate) shape: Shape,
    pub(crate) precision: Precision,
    pub(crate) kind: Kind,
}
impl Unary {
    fn decode(w: u32) -> Option<Result<Self, &'static str>> {
        let vector = w & 0x9f3e_0c00 == 0x0e20_0800;
        let scalar = w & 0xdf3e_0c00 == 0x5e20_0800;
        if !vector && !scalar {
            return None;
        }
        let precision = Precision::new(byte(w, 22, 1));
        let shape = if scalar { Shape::Scalar } else { Shape::vector(byte(w, 30, 1)) };
        let (u, hi, opcode) = (field(w, 29, 1), field(w, 23, 1), field(w, 12, 5));
        let (kind, name) = match (opcode, u, hi) {
            (0x0f, 0, 1) if vector => (Kind::Abs, "FABS (vector, 1D reserved)\0"),
            (0x0f, 1, 1) if vector => (Kind::Neg, "FNEG (vector, 1D reserved)\0"),
            (0x1d, 0, 1) => (Kind::Recip, "FRECPE (1D reserved)\0"),
            (0x1d, 1, 1) => (Kind::Rsqrt, "FRSQRTE (1D reserved)\0"),
            (0x1f, 1, 1) if vector => (Kind::Sqrt, "FSQRT (vector, 1D reserved)\0"),
            (0x1f, 0, 1) if scalar => (Kind::Exponent, ""),
            (0x1c, 0, 1) if vector && precision == Precision::Single => (Kind::UnsignedRecip, ""),
            (0x1c, 1, 1) if vector && precision == Precision::Single => (Kind::UnsignedRsqrt, ""),
            _ => return None,
        };

        if shape == Shape::D64 && precision == Precision::Double {
            return Some(Err(name));
        }
        Some(Ok(Self { rd: Reg::new(byte(w, 0, 5)), rn: Reg::new(byte(w, 5, 5)), shape, precision, kind }))
    }
    fn store(self) -> Insn {
        Insn {
            op: Op::VEC_FP_UNARY,
            rd: self.rd.number(),
            rn: self.rn.number(),
            a: self.kind.code(),
            b: self.precision.code(),
            c: u8::from(self.shape != Shape::D64),
            imm: i64::from(self.shape == Shape::Scalar),
            ..EMPTY
        }
    }
    #[inline]
    pub(crate) fn of(i: &Insn) -> Self {
        Self { rd: Reg::new(i.rd), rn: Reg::new(i.rn), kind: Kind::new(i.a), precision: Precision::new(i.b), shape: Shape::of(i.imm, i.c) }
    }
}
pub fn decode(w: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    Unary::decode(w).map(|r| r.map(Unary::store))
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
    let mut tail = t.as_mut_slice();
    while let Some((entry, rest)) = tail.split_first_mut() {
        let a = if x < 256 { 2 * x + 1 } else { 2 * (x & !1) + 2 };
        let c = rsqrt_root(a);
        let c = if c < 513 { 513 } else { c };
        let [a, b, ..] = (c / 2).to_le_bytes();
        *entry = u16::from_le_bytes([a, b]);
        tail = rest;
        x += 1;
    }
    t
};

#[inline(always)]
pub(crate) fn rsqrt_estimate(x: u32) -> u32 {
    // Callers pass x in [128, 511]; the saturated 0 for anything else cannot be reached.
    match x.checked_sub(128).and_then(|i| RSQRT.get(crate::bits::index(i))) {
        Some(&e) => u32::from(e),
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
    let exp = e.max(1).cast_signed() - bias - fbits.cast_signed() + p.cast_signed();
    let top8 = low32(if p >= 8 { sig >> (p - 8) } else { sig << (8 - p) } & 255);
    Lead { exp, top8 }
}

// The exponent and fraction fields of the estimate of 1 / x, or None when it is too large for the format. With v = x / 2^exp in [1, 2) the estimate is
// (e / 256) / 2 where e in [256, 512) is recip_estimate of the leading bits, so its power of two is -exp - 1. A result below the smallest normal number
// is the same value as a subnormal: the significand with its leading one moves down by the missing powers of two.
#[inline(always)]
pub(crate) fn recip_fields(l: &Lead, fbits: u32, bias: i32) -> Option<u64> {
    let fraction = u64::from(recip_estimate(256 | l.top8) & 255);
    let sig = (1u64 << fbits) | (fraction << (fbits - 8));
    let biased = bias - 1 - l.exp;
    if biased > 2 * bias {
        return None;
    }
    Some(if biased >= 1 { (u64::from(biased.cast_unsigned()) << fbits) | (sig & ((1u64 << fbits) - 1)) } else { sig >> (1 - biased).clamp(0, 63) })
}

// The exponent and fraction fields of the estimate of 1 / sqrt(x). x is scaled by an even power of two into [0.25, 1): [0.5, 1) when exp is odd, [0.25, 0.5)
// when it is even, and the estimate of the scaled value (in [1, 2)) is then halved the exponent's worth: 2^-((exp + 1) / 2) or 2^-((exp + 2) / 2).
// The result is always a normal number.
#[inline(always)]
pub(crate) fn rsqrt_fields(l: &Lead, fbits: u32, bias: i32) -> u64 {
    let odd = l.exp & 1;
    let scaled = if odd == 1 { 256 | l.top8 } else { 128 | (l.top8 >> 1) };
    let fraction = u64::from(rsqrt_estimate(scaled) & 255);
    let biased = bias - ((l.exp + 2 - odd) >> 1);
    (u64::from(biased.cast_unsigned()) << fbits) | (fraction << (fbits - 8))
}

#[inline(always)]
fn exp_of<const D: bool>(u: u64) -> u32 {
    low32((u & expm::<D>()) >> fbits::<D>())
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
    match recip_fields(&lead(exp_of::<D>(u), u & frac::<D>(), fbits::<D>(), bias::<D>()), fbits::<D>(), bias::<D>()) {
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
    rsqrt_fields(&lead(exp_of::<D>(u), u & frac::<D>(), fbits::<D>(), bias::<D>()), fbits::<D>(), bias::<D>())
}

fn frecpx<const D: bool>(u: u64, fl: &mut u32) -> u64 {
    let u = fz::<D>(u, fl);
    if isnan::<D>(u) {
        return quieted::<D>(u, fl);
    }
    let e = u64::from(exp_of::<D>(u));
    let all = expm::<D>() >> fbits::<D>();
    // the exponent inverted; a zero or subnormal operand gives the largest finite exponent
    let re = if e == 0 { all - 1 } else { !e & all };
    (u & sign::<D>()) | (re << fbits::<D>())
}

impl Unary {
    #[inline(always)]
    fn map(self, (lo, hi): (u64, u64), mut op: impl FnMut(u64) -> u64) -> (u64, u64) {
        match self.precision {
            Precision::Double => (op(lo), if self.shape == Shape::Q128 { op(hi) } else { 0 }),
            Precision::Single => {
                let mut half = |v: u64| op(u64::from(low32(v))) | (op(v >> 32) << 32);
                match self.shape {
                    Shape::Q128 => (half(lo), half(hi)),
                    Shape::D64 => (half(lo), 0),
                    Shape::Scalar => (op(u64::from(low32(lo))), 0),
                }
            }
        }
    }

    #[inline(always)]
    fn execute(self, st: &mut CpuState) {
        let input = st.v_pair(self.rn);
        let mut fl = fp_env(st);
        let mask = match self.precision {
            Precision::Single => 0x8000_0000_8000_0000,
            Precision::Double => 1 << 63,
        };
        let sign_op = |remove: u64, toggle: u64| {
            let f = |v| (v & !remove) ^ toggle;
            (f(input.0), if self.shape == Shape::Q128 { f(input.1) } else { 0 })
        };
        let double = self.precision == Precision::Double;
        let result = match self.kind {
            Kind::Abs => sign_op(mask, 0),
            Kind::Neg => sign_op(0, mask),
            Kind::UnsignedRecip => self.map(input, |x| u64::from(if x >> 31 == 0 { u32::MAX } else { recip_estimate(low32(x) >> 23) << 23 })),
            Kind::UnsignedRsqrt => self.map(input, |x| u64::from(if x >> 30 == 0 { u32::MAX } else { rsqrt_estimate(low32(x) >> 23) << 23 })),
            Kind::Recip => self.map(input, |x| if double { frecpe::<true>(x, &mut fl) } else { frecpe::<false>(x, &mut fl) }),
            Kind::Rsqrt => self.map(input, |x| if double { frsqrte::<true>(x, &mut fl) } else { frsqrte::<false>(x, &mut fl) }),
            Kind::Sqrt => self.map(input, |x| if double { crate::fp::sqrt::<true>(x, &mut fl) } else { crate::fp::sqrt::<false>(x, &mut fl) }),
            Kind::Exponent => self.map(input, |x| if double { frecpx::<true>(x, &mut fl) } else { frecpx::<false>(x, &mut fl) }),
        };
        if matches!(self.kind, Kind::Recip | Kind::Rsqrt | Kind::Sqrt | Kind::Exponent) {
            fp_done(st, fl);
        }
        st.set_v_pair(self.rd, result);
    }
}

#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, _m: &mut Mem) -> Flow {
    Unary::of(i).execute(st);
    Flow::Next
}

#[test]
fn unary_operands_round_trip() -> Result<(), &'static str> {
    for w in [0x0ea0_f820, 0x4ee0_f820, 0x5ee1_d820, 0x2ea1_c820, 0x5ee1_f820] {
        let op = Unary::decode(w).ok_or("missing unary")??;
        assert_eq!(Unary::of(&op.store()), op);
    }
    Ok(())
}
