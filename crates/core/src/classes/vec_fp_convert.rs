#![forbid(unsafe_code)]

use crate::bits::{bit, byte, low32, ones, operand, Reg};
use crate::decode::{Insn, Op, EMPTY};
use crate::features::Feat;
use crate::fp::{overflows_to_inf, rmode, rounds_up, Format};
use crate::simd_operands::{Rounding, Shape};
use crate::state::*;
use crate::vmem::Mem;

pub const REPORTS: &[Feat] = &[];
pub const ENDS_BLOCK: bool = false;
pub const TOP: u32 = super::top(&[0x0e, 0x0f, 0x1e, 0x1f]);

pub(crate) const TO_INT: u8 = 0;
pub(crate) const FROM_INT: u8 = 1;
#[cfg(all(feature = "jit", feature = "wasm-float"))]
pub(crate) const RZ: u8 = 3;

operand!(Signedness, 1, Signed = 0, Unsigned = 1);

impl Format {
    #[inline]
    fn of(n: i64) -> Self {
        match n {
            1 => Self::Half,
            2 => Self::Single,
            _ => Self::Double,
        }
    }
    fn code(self) -> i64 {
        match self {
            Self::Half => 1,
            Self::Single => 2,
            Self::Double => 3,
        }
    }
    #[inline(always)]
    fn bits(self) -> u32 {
        match self {
            Self::Half => 16,
            Self::Single => 32,
            Self::Double => 64,
        }
    }
    #[inline(always)]
    fn fields(self) -> (u32, u32) {
        match self {
            Self::Half => (5, 10),
            Self::Single => (8, 23),
            Self::Double => (11, 52),
        }
    }
    #[inline(always)]
    fn flushes(self, flags: u32) -> bool {
        flags & if self == Self::Half { FPCR_FZ16 } else { FPCR_FZ } != 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Narrowing {
    Current,
    Odd,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Operation {
    ToInt(Rounding),
    FromInt,
    Widen,
    Narrow(Narrowing),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Conversion {
    pub(crate) rd: Reg,
    pub(crate) rn: Reg,
    pub(crate) shape: Shape,
    pub(crate) format: Format,
    pub(crate) sign: Signedness,
    pub(crate) fraction: u8,
    pub(crate) op: Operation,
}

impl Conversion {
    fn misc(w: u32, shape: Shape) -> Option<Result<(Operation, Format, u8), &'static str>> {
        use Operation::*;
        let sz = bit(w, 22);
        let precision = if sz { Format::Double } else { Format::Single };
        let op = match (byte(w, 12, 5), bit(w, 23), bit(w, 29)) {
            (0x1a, false, _) => ToInt(Rounding::NearestEven),
            (0x1a, true, _) => ToInt(Rounding::PlusInf),
            (0x1b, false, _) => ToInt(Rounding::MinusInf),
            (0x1b, true, _) => ToInt(Rounding::TowardZero),
            (0x1c, false, _) => ToInt(Rounding::NearestAway),
            (0x1d, false, _) => FromInt,
            (0x16, false, false) if shape != Shape::Scalar => Narrow(Narrowing::Current),
            (0x16, false, true) => Narrow(Narrowing::Odd),
            (0x17, false, false) if shape != Shape::Scalar => Widen,
            _ => return None,
        };
        let format = match op {
            Narrow(Narrowing::Odd) if !sz => return Some(Err("FCVTXN (single destination from a single source: UNDEFINED)\0")),
            Narrow(_) => precision,
            Widen => {
                if sz {
                    Format::Single
                } else {
                    Format::Half
                }
            }
            ToInt(_) | FromInt if shape == Shape::D64 && sz => return Some(Err("floating-point conversion of one doubleword lane (UNDEFINED)\0")),
            ToInt(_) | FromInt => precision,
        };
        Some(Ok((op, format, 0)))
    }

    fn fixed(w: u32, shape: Shape) -> Option<Result<(Operation, Format, u8), &'static str>> {
        let op = match byte(w, 11, 5) {
            0x1c => Operation::FromInt,
            0x1f => Operation::ToInt(Rounding::TowardZero),
            _ => return None,
        };
        let imm = byte(w, 16, 7);
        let (format, scale) = match imm {
            0..=7 => return None,
            8..=15 => return Some(Err("fixed-point conversion of byte lanes (UNDEFINED)\0")),
            16..=31 => (Format::Half, 32),
            32..=63 => (Format::Single, 64),
            _ if shape == Shape::D64 => return Some(Err("fixed-point conversion of one doubleword lane (UNDEFINED)\0")),
            _ => (Format::Double, 128),
        };
        Some(Ok((op, format, scale - imm)))
    }

    fn decode(w: u32) -> Option<Result<Self, &'static str>> {
        let shape = if bit(w, 28) { Shape::Scalar } else { Shape::vector(byte(w, 30, 1)) };
        let operands = if w & 0x9f3e_0c00 == 0x0e20_0800 || w & 0xdf3e_0c00 == 0x5e20_0800 {
            Self::misc(w, shape)?
        } else if w & 0x9f80_0400 == 0x0f00_0400 || w & 0xdf80_0400 == 0x5f00_0400 {
            Self::fixed(w, shape)?
        } else {
            return None;
        };
        Some(operands.map(|(op, format, fraction)| Self {
            rd: Reg::new(byte(w, 0, 5)),
            rn: Reg::new(byte(w, 5, 5)),
            sign: Signedness::new(byte(w, 29, 1)),
            shape,
            op,
            format,
            fraction,
        }))
    }
    fn store(self) -> Insn {
        let (a, b) = match self.op {
            Operation::ToInt(r) => (TO_INT, r.code()),
            Operation::FromInt => (FROM_INT, if self.fraction == 0 { 0 } else { Rounding::TowardZero.code() }),
            Operation::Widen => (2, 0),
            Operation::Narrow(Narrowing::Current) => (3, 0),
            Operation::Narrow(Narrowing::Odd) => (4, 0),
        };
        Insn {
            op: Op::VEC_FP_CONVERT,
            rd: self.rd.number(),
            rn: self.rn.number(),
            a,
            b,
            c: self.sign.code() | (u8::from(self.shape == Shape::Scalar) << 1),
            sf: u8::from(self.shape == Shape::Q128),
            imm: self.format.code(),
            imm2: i64::from(self.fraction),
            ..EMPTY
        }
    }
    #[inline]
    pub(crate) fn of(i: &Insn) -> Self {
        let op = match i.a {
            TO_INT => Operation::ToInt(Rounding::new(i.b)),
            FROM_INT => Operation::FromInt,
            2 => Operation::Widen,
            3 => Operation::Narrow(Narrowing::Current),
            _ => Operation::Narrow(Narrowing::Odd),
        };
        let [fraction, ..] = i.imm2.to_le_bytes();
        Self {
            rd: Reg::new(i.rd),
            rn: Reg::new(i.rn),
            op,
            shape: Shape::of(i64::from(i.c & 2), i.sf),
            sign: Signedness::new(i.c),
            format: Format::of(i.imm),
            fraction,
        }
    }
}

pub fn decode(w: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    Conversion::decode(w).map(|r| r.map(Conversion::store))
}

// The integer part, rounding bit and sticky bit of m * 2^e. None means the integer part overflows.
#[inline(always)]
fn integer_part(m: u64, e: i32) -> Option<(u64, bool, bool)> {
    if e >= 0 {
        let shift = e.cast_unsigned();
        return (shift <= m.leading_zeros()).then_some((m.wrapping_shl(shift), false, false));
    }
    let s = e.unsigned_abs();
    if s >= 54 {
        return Some((0, false, true));
    }
    Some((m >> s, m >> (s - 1) & 1 != 0, m & ones(s - 1) != 0))
}

impl Conversion {
    #[inline(always)]
    fn limit(self, bits: u64) -> u64 {
        let n = self.format.bits();
        let sign = 1u64 << (n - 1);
        match (self.sign, bits & sign != 0) {
            (Signedness::Unsigned, true) => 0,
            (Signedness::Unsigned, false) => ones(n),
            (Signedness::Signed, true) => sign,
            (Signedness::Signed, false) => sign - 1,
        }
    }

    #[inline(always)]
    fn integer(self, bits: u64, round: Rounding, fl: &mut u32) -> u64 {
        let (eb, fr) = self.format.fields();
        let mask = ones(self.format.bits());
        let neg = bits >> (eb + fr) & 1 != 0;
        let ex = low32((bits >> fr) & ones(eb)).cast_signed();
        let f = bits & ones(fr);
        let limit = self.limit(bits);
        if ex == (1i32 << eb) - 1 {
            *fl |= FPSR_IOC;
            return if f != 0 { 0 } else { limit };
        }
        let m = if ex == 0 { f } else { f | (1 << fr) };
        if m == 0 {
            return 0;
        }
        if ex == 0 && self.format.flushes(*fl) {
            if self.format != Format::Half {
                *fl |= FPSR_IDC;
            }
            return 0;
        }
        let bias = (1i32 << (eb - 1)) - 1;
        let e = ex.max(1) - bias - fr.cast_signed() + i32::from(self.fraction);
        let Some((q, half, sticky)) = integer_part(m, e) else {
            *fl |= FPSR_IOC;
            return limit;
        };
        let inc = rounds_up(round.code(), neg, q & 1 != 0, half, sticky);
        let mag = match q.checked_add(u64::from(inc)) {
            Some(v) if v <= limit => v,
            _ => {
                *fl |= FPSR_IOC;
                return limit;
            }
        };
        if half || sticky {
            *fl |= FPSR_IXC;
        }
        (if neg { mag.wrapping_neg() } else { mag }) & mask
    }

    #[inline(always)]
    fn floating(self, v: u64, fl: &mut u32) -> u64 {
        // Testing zero before sign extraction with inlined dispatch took 0.80x on wasm32 scalar SCVTF.H.
        if v == 0 {
            return 0;
        }
        let n = self.format.bits();
        let neg = self.sign == Signedness::Signed && v >> (n - 1) & 1 != 0;
        let mag = if neg { v.wrapping_neg() & ones(n) } else { v };

        let result = Target { format: self.format, round: Narrowing::Current, flush: self.format.flushes(*fl), alternative: false };
        result.round_fp(Value { neg, mag, fraction: i32::from(self.fraction) }, fl)
    }
}

struct Value {
    neg: bool,
    mag: u64,
    fraction: i32,
}
struct Target {
    format: Format,
    round: Narrowing,
    flush: bool,
    alternative: bool,
}

// Keep the rounding bit and the sticky bit separate at the full-width boundary.
#[inline(always)]
fn scaled(mag: u64, k: i32) -> (u64, bool, bool) {
    match k {
        ..=0 => (mag.wrapping_shl(k.unsigned_abs()), false, false),
        65..=i32::MAX => (0, false, true),
        64 => (0, mag >> 63 != 0, mag << 1 != 0),
        _ => {
            let k = k.cast_unsigned();
            (mag >> k, (mag >> (k - 1)) & 1 != 0, mag & ones(k - 1) != 0)
        }
    }
}
impl Target {
    #[inline(always)]
    fn overflow(&self, sg: u64, fl: &mut u32) -> u64 {
        if self.alternative {
            *fl |= FPSR_IOC;
            return sg | 0x7fff;
        }
        let (eb, fr) = self.format.fields();
        *fl |= FPSR_OFC | FPSR_IXC;
        let inf = ones(eb) << fr;
        if self.round == Narrowing::Odd || !overflows_to_inf(rmode(*fl), sg != 0) {
            sg | (inf - 1)
        } else {
            sg | inf
        }
    }

    // A magnitude times 2^-fraction is rounded once. Alternative half overflow raises IOC alone.
    #[inline(always)]
    fn round_fp(self, Value { neg, mag, fraction }: Value, fl: &mut u32) -> u64 {
        let (eb, fr) = self.format.fields();
        let p = fr.cast_signed() + 1;
        let bias = (1i32 << (eb - 1)) - 1;
        let emin = 1 - bias;
        let sg = u64::from(neg) << (eb + fr);
        let len = 64 - mag.leading_zeros().cast_signed();
        let k = (len - p).max(emin - p + 1 + fraction);
        let tiny = len - 1 - fraction < emin;
        if self.flush && tiny {
            *fl |= FPSR_UFC;
            return sg;
        }
        let (mut q, half, sticky) = scaled(mag, k);
        let inexact = half || sticky;
        if self.round == Narrowing::Odd {
            q |= u64::from(inexact);
        } else if rounds_up(rmode(*fl), neg, q & 1 != 0, half, sticky) {
            q += 1;
        }
        let mut x = k - fraction;
        if q >> p != 0 {
            q >>= 1;
            x += 1;
        }
        let top = 1u64 << fr;
        let biased = x + p - 1 + bias;
        if q >= top && biased >= (1i32 << eb) - 1 + i32::from(self.alternative) {
            return self.overflow(sg, fl);
        }
        if inexact {
            *fl |= if tiny { FPSR_IXC | FPSR_UFC } else { FPSR_IXC };
        }
        if q < top {
            sg | q
        } else {
            sg | (u64::from(biased.cast_unsigned()) << fr) | (q - top)
        }
    }
}
// Whether a NaN is signalling, and its fraction made quiet.
#[inline(always)]
fn quiet_frac(f: u64, fr: u32) -> (u64, bool) {
    let q = 1u64 << (fr - 1);
    (f | q, f & q == 0)
}

// FCVTL: exact. A NaN keeps its sign and the top of its fraction, quiet. A half in the alternative format has numbers where the NaNs and infinities are.
fn widen(src: u64, from: Format, fl: &mut u32) -> u64 {
    let to = if from == Format::Half { Format::Single } else { Format::Double };
    let ((eb1, fr1), (eb2, fr2)) = (from.fields(), to.fields());
    let sg = ((src >> (eb1 + fr1)) & 1) << (eb2 + fr2);
    let ex = low32((src >> fr1) & ones(eb1)).cast_signed();
    let f = src & ((1u64 << fr1) - 1);
    let (bias1, bias2) = ((1i32 << (eb1 - 1)) - 1, (1i32 << (eb2 - 1)) - 1);
    let alt = from == Format::Half && *fl & FPCR_AHP != 0;
    if ex == (1i32 << eb1) - 1 && !alt {
        if f == 0 {
            return sg | (((1u64 << eb2) - 1) << fr2);
        }
        let (q, signalling) = quiet_frac(f, fr1);
        if signalling {
            *fl |= FPSR_IOC;
        }
        if *fl & FPCR_DN != 0 {
            return (((1u64 << eb2) - 1) << fr2) | (1u64 << (fr2 - 1));
        }
        return sg | (((1u64 << eb2) - 1) << fr2) | (q << (fr2 - fr1));
    }
    if ex == 0 && f != 0 && from != Format::Half && *fl & FPCR_FZ != 0 {
        *fl |= FPSR_IDC;
        return sg;
    }
    if ex != 0 {
        return sg | (u64::from((ex - bias1 + bias2).cast_unsigned()) << fr2) | (f << (fr2 - fr1));
    }
    if f == 0 {
        return sg;
    }
    // a subnormal number: normalise it
    let l = 64 - f.leading_zeros().cast_signed();
    let biased = (1 - bias1 - fr1.cast_signed()) + (l - 1) + bias2;
    let sh = (fr2.cast_signed() - l + 1).cast_unsigned();
    sg | (u64::from(biased.cast_unsigned()) << fr2) | ((f << (sh & 63)) & ((1u64 << fr2) - 1))
}

// FCVTN uses FPCR rounding and FCVTXN rounds to odd. Both halve the lane width.
fn narrow(src: u64, from: Format, round: Narrowing, fl: &mut u32) -> u64 {
    let to = if from == Format::Double { Format::Single } else { Format::Half };
    let ((eb1, fr1), (eb2, fr2)) = (from.fields(), to.fields());
    let neg = (src >> (eb1 + fr1)) & 1 != 0;
    let sg = u64::from(neg) << (eb2 + fr2);
    let ex = low32((src >> fr1) & ones(eb1)).cast_signed();
    let f = src & ((1u64 << fr1) - 1);
    let alt = to == Format::Half && *fl & FPCR_AHP != 0;
    if ex == (1i32 << eb1) - 1 {
        if alt {
            // no infinity and no NaN in the alternative format
            *fl |= FPSR_IOC;
            return if f == 0 { sg | 0x7fff } else { sg };
        }
        if f == 0 {
            return sg | (((1u64 << eb2) - 1) << fr2);
        }
        let (q, signalling) = quiet_frac(f, fr1);
        if signalling {
            *fl |= FPSR_IOC;
        }
        if *fl & FPCR_DN != 0 {
            return (((1u64 << eb2) - 1) << fr2) | (1u64 << (fr2 - 1));
        }
        return sg | (((1u64 << eb2) - 1) << fr2) | (q >> (fr1 - fr2));
    }
    let m = if ex == 0 { f } else { f | (1u64 << fr1) };
    if m == 0 {
        return sg;
    }
    if ex == 0 && *fl & FPCR_FZ != 0 {
        *fl |= FPSR_IDC;
        return sg;
    }
    let bias1 = (1i32 << (eb1 - 1)) - 1;
    // a half result is never flushed
    let target = Target { format: to, round, flush: to != Format::Half && *fl & FPCR_FZ != 0, alternative: alt };
    target.round_fp(Value { neg, mag: m, fraction: fr1.cast_signed() - (ex.max(1) - bias1) }, fl)
}

type Pair = (u64, u64);
impl Conversion {
    #[inline(always)]
    fn same<const B: u32>(self, (lo, hi): Pair, mut lane: impl FnMut(u64) -> u64) -> Pair {
        let mut part = |x: u64| {
            let mut out = 0;
            for k in 0..64 / B {
                out |= lane((x >> (k * B)) & ones(B)) << (k * B);
            }
            out
        };
        match self.shape {
            Shape::Scalar => (lane(lo & ones(B)), 0),
            Shape::D64 => (part(lo), 0),
            // FPSR flags are cumulative. Reusing the low half when both halves match took 0.55x on wasm32 FCVTZU.8H.
            Shape::Q128 if B == 16 && lo == hi => {
                let result = part(lo);
                (result, result)
            }
            Shape::Q128 => (part(lo), part(hi)),
        }
    }

    #[inline(always)]
    fn map(self, src: Pair, f: impl FnMut(u64) -> u64) -> Pair {
        match self.format {
            Format::Half => self.same::<16>(src, f),
            Format::Single => self.same::<32>(src, f),
            Format::Double => self.same::<64>(src, f),
        }
    }

    #[inline(always)]
    fn execute(self, st: &mut CpuState) {
        let mut fl = fp_env(st);
        let src = st.v_pair(self.rn);
        let out = match self.op {
            Operation::ToInt(round) => self.map(src, |x| self.integer(x, round, &mut fl)),
            Operation::FromInt => self.map(src, |x| self.floating(x, &mut fl)),
            Operation::Widen => {
                let x = if self.shape == Shape::Q128 { src.1 } else { src.0 };
                let mut op = |v| widen(v, self.format, &mut fl);
                if self.format == Format::Half {
                    let mut pair = |x: u64| op(x & 0xffff) | (op((x >> 16) & 0xffff) << 32);
                    (pair(x), pair(x >> 32))
                } else {
                    (op(x & 0xffff_ffff), op(x >> 32))
                }
            }
            Operation::Narrow(round) => {
                let mut op = |x| narrow(x, self.format, round, &mut fl);
                let v = if self.format == Format::Single {
                    let mut pair = |x: u64| op(x & 0xffff_ffff) | (op(x >> 32) << 16);
                    pair(src.0) | (pair(src.1) << 32)
                } else if self.shape == Shape::Scalar {
                    op(src.0)
                } else {
                    op(src.0) | (op(src.1) << 32)
                };
                if self.shape == Shape::Q128 {
                    (st.v_pair(self.rd).0, v)
                } else {
                    (v, 0)
                }
            }
        };
        st.set_v_pair(self.rd, out);
        fp_done(st, fl);
    }
}

#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, _m: &mut Mem) -> Flow {
    Conversion::of(i).execute(st);
    Flow::Next
}
#[test]
fn conversion_operands_round_trip() -> Result<(), &'static str> {
    for word in [0x0e21_a820, 0x7e61_a820, 0x4f40_e420, 0x5f10_fc20, 0x0e21_7820, 0x4e61_6820, 0x7e61_6820] {
        let op = Conversion::decode(word).ok_or("missing conversion")??;
        assert_eq!(op, Conversion::of(&op.store()));
    }
    Ok(())
}

#[test]
fn repeated_half_conversions_match_four_lanes() -> Result<(), &'static str> {
    let engine = crate::Engine::new().map_err(|_| "engine")?;
    let mut cpu = engine.new_cpu().map_err(|_| "cpu")?;
    let st = cpu.state();
    for w in [0x4f1f_fc20, 0x6f1f_fc20, 0x4f1f_e420, 0x6f1f_e420] {
        let op = Conversion::decode(w).ok_or("fixed-point conversion")??;
        let four = Conversion { shape: Shape::D64, ..op };
        for x in 0..=u16::MAX {
            let input = u64::from(x) | (u64::from(!x) << 16) | 0x8000_3c00_0000_0000;
            st.set_v_pair(op.rn, (input, input));
            st.fpsr = FPSR_IXC;
            four.execute(st);
            let expected = st.v_pair(op.rd).0;
            let flags = st.fpsr;
            st.fpsr = FPSR_IXC;
            op.execute(st);
            assert_eq!(st.v_pair(op.rd), (expected, expected));
            assert_eq!(st.fpsr, flags);
        }
    }
    Ok(())
}
