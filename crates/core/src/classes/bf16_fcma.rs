#![forbid(unsafe_code)]

use crate::bits::{byte, low16, low32, ones, operand, Reg};
use crate::decode::{Insn, Op};
use crate::features::Feat;
use crate::fp;
use crate::simd_operands::{Registers, Shape};
use crate::state::*;
use crate::vmem::Mem;

pub const REPORTS: &[Feat] = &[Feat::BF16, Feat::FCMA];
pub const ENDS_BLOCK: bool = false;
pub const TOP: u32 = super::top(&[0x0e, 0x0f, 0x1e]);

operand!(Part, 1, Bottom = 0, Top = 1);
operand!(Rotation, 3, Zero = 0, Quarter = 1, Half = 2, ThreeQuarters = 3);
operand!(Turn, 1, Left = 0, Right = 1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Size {
    Half,
    Single,
    Double,
}
impl Size {
    fn new(code: u8) -> Self {
        match code {
            1 => Self::Half,
            2 => Self::Single,
            _ => Self::Double,
        }
    }
    fn code(self) -> u8 {
        match self {
            Self::Half => 1,
            Self::Single => 2,
            Self::Double => 3,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Add(Turn),
    Multiply(Rotation, Option<u8>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Operation {
    Dot(Option<u8>),
    Long(Part, Option<u8>),
    Matrix,
    Narrow,
    Convert,
    Complex(Size, Action),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BfloatComplex {
    pub(crate) regs: Registers,
    pub(crate) shape: Shape,
    pub(crate) op: Operation,
}

impl Operation {
    fn complex(w: u32, shape: Shape) -> Option<Result<Self, &'static str>> {
        let size = byte(w, 22, 2);
        let reserved = size == 0 || (size == 3 && shape == Shape::D64);
        let action = if w & 0xbf20_ec00 == 0x2e00_e400 {
            if reserved {
                return Some(Err("FCADD (reserved size)\0"));
            }
            Action::Add(Turn::new(byte(w, 12, 1)))
        } else if w & 0xbf20_e400 == 0x2e00_c400 {
            if reserved {
                return Some(Err("FCMLA (reserved size)\0"));
            }
            Action::Multiply(Rotation::new(byte(w, 11, 2)), None)
        } else if w & 0xbf00_9400 == 0x2f00_1000 {
            let (h, l) = (byte(w, 11, 1), byte(w, 21, 1));
            let index = match size {
                1 if shape == Shape::D64 && h == 1 => return Some(Err("FCMLA by element (reserved index)\0")),
                1 => (h << 1) | l,
                2 if shape == Shape::Q128 && l == 0 => h,
                _ => return Some(Err("FCMLA by element (reserved size)\0")),
            };
            Action::Multiply(Rotation::new(byte(w, 13, 2)), Some(index))
        } else {
            return None;
        };
        Some(Ok(Self::Complex(Size::new(size), action)))
    }
}

impl BfloatComplex {
    fn decode(w: u32) -> Option<Result<Self, &'static str>> {
        use Operation::*;
        let q = byte(w, 30, 1);
        let mut shape = Shape::vector(q);
        let mut regs = Registers::decode(w);
        let op = match w {
            _ if w & 0xbfe0_fc00 == 0x2e40_fc00 => Dot(None),
            _ if w & 0xbfe0_fc00 == 0x2ec0_fc00 => Long(Part::new(q), None),
            _ if w & 0xffe0_fc00 == 0x6e40_ec00 => Matrix,
            _ if w & 0xbfff_fc00 == 0x0ea1_6800 => Narrow,
            _ if w & 0xffff_fc00 == 0x1e63_4000 => Convert,
            _ if w & 0xbfc0_f400 == 0x0f40_f000 => Dot(Some((byte(w, 11, 1) << 1) | byte(w, 21, 1))),
            _ if w & 0xbfc0_f400 == 0x0fc0_f000 => {
                regs.rm = Reg::new(byte(w, 16, 4));
                Long(Part::new(q), Some((byte(w, 11, 1) << 2) | byte(w, 20, 2)))
            }
            _ => match Operation::complex(w, shape)? {
                Ok(op) => op,
                Err(e) => return Some(Err(e)),
            },
        };
        if matches!(op, Long(..)) {
            shape = Shape::Q128;
        }
        if op == Convert {
            shape = Shape::Scalar;
        }
        Some(Ok(Self { regs, shape, op }))
    }

    fn store(self) -> Insn {
        use Operation::*;
        let (a, b, imm, imm2) = match self.op {
            Dot(index) => (u8::from(index.is_some()), 0, index.unwrap_or(0), 0),
            Long(part, index) => (2 + u8::from(index.is_some()), part.code(), index.unwrap_or(0), 0),
            Matrix => (4, 0, 0, 0),
            Narrow => (5, 0, 0, 0),
            Convert => (6, 0, 0, 0),
            Complex(size, Action::Add(turn)) => (7, size.code(), turn.code(), 0),
            Complex(size, Action::Multiply(rotation, index)) => (8 + u8::from(index.is_some()), size.code(), rotation.code(), index.unwrap_or(0)),
        };
        Insn { a, b, c: u8::from(self.shape == Shape::Q128), imm: i64::from(imm), imm2: i64::from(imm2), ..self.regs.store(Op::BF16_FCMA) }
    }

    #[inline]
    pub(crate) fn of(i: &Insn) -> Self {
        let [imm, ..] = i.imm.to_le_bytes();
        let [imm2, ..] = i.imm2.to_le_bytes();
        let op = match i.a {
            0 | 1 => Operation::Dot((i.a == 1).then_some(imm & 3)),
            2 | 3 => Operation::Long(Part::new(i.b), (i.a == 3).then_some(imm & 7)),
            4 => Operation::Matrix,
            5 => Operation::Narrow,
            6 => Operation::Convert,
            7 => Operation::Complex(Size::new(i.b), Action::Add(Turn::new(imm))),
            _ => Operation::Complex(Size::new(i.b), Action::Multiply(Rotation::new(imm), (i.a == 9).then_some(imm2 & 3))),
        };
        let shape = if op == Operation::Convert { Shape::Scalar } else { Shape::vector(i.c) };
        Self { regs: Registers::of(i), shape, op }
    }
}
pub fn decode(w: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    BfloatComplex::decode(w).map(|r| r.map(BfloatComplex::store))
}

type Pair = (u64, u64);
#[inline(always)]
fn lane<const B: u32>(pair: Pair, k: u32) -> u64 {
    let shift = k.wrapping_mul(B);
    (if shift < 64 { pair.0 } else { pair.1 }).wrapping_shr(shift) & ones(B)
}
#[inline(always)]
fn put<const B: u32>(pair: &mut Pair, k: u32, value: u64) {
    let shift = k.wrapping_mul(B);
    let dst = if shift < 64 { &mut pair.0 } else { &mut pair.1 };
    *dst |= (value & ones(B)).wrapping_shl(shift);
}

impl BfloatComplex {
    #[inline(always)]
    fn narrow(self, n: Pair, d: Pair, fl: &mut u32) -> Pair {
        let mut half = 0;
        for k in 0..4 {
            half |= u64::from(bfcvt(low32(lane::<32>(n, k)), fl)) << (16 * k);
        }
        if self.shape == Shape::Q128 {
            (d.0, half)
        } else {
            (half, 0)
        }
    }
    #[inline(always)]
    fn execute(self, st: &mut CpuState) {
        let n = st.v_pair(self.regs.rn);
        let m = st.v_pair(self.regs.rm);
        let d = st.v_pair(self.regs.rd);
        let mut flags = fp_env(st);
        let fl = &mut flags;
        let count = if self.shape == Shape::Q128 { 4 } else { 2 };
        let mut out = (0, 0);
        match self.op {
            Operation::Dot(index) => {
                for k in 0..count {
                    let j = index.map_or(k, u32::from);
                    let acc = dotadd(lane::<32>(d, k), lane::<32>(n, k), lane::<32>(m, j));
                    put::<32>(&mut out, k, u64::from(acc));
                }
            }
            Operation::Matrix => out = matrix(n, m, d),
            Operation::Long(part, index) => {
                for k in 0..4 {
                    let j = 2 * k + u32::from(part.code());
                    let x = lane::<16>(n, j) << 16;
                    let y = lane::<16>(m, index.map_or(j, u32::from)) << 16;
                    put::<32>(&mut out, k, fp::fma::<false>(x, y, lane::<32>(d, k), fl));
                }
            }
            Operation::Narrow => out = self.narrow(n, d, fl),
            Operation::Convert => out.0 = u64::from(bfcvt(low32(n.0), fl)),
            Operation::Complex(size, action) => {
                out = match size {
                    Size::Half => action.run::<16>(self.shape, (n, m, d), fl),
                    Size::Single => action.run::<32>(self.shape, (n, m, d), fl),
                    Size::Double => action.run::<64>(self.shape, (n, m, d), fl),
                }
            }
        }
        // BFDOT and BFMMLA round to odd independently of FPCR and leave FPSR untouched.
        if !matches!(self.op, Operation::Dot(_) | Operation::Matrix) {
            fp_done(st, flags);
        }
        st.set_v_pair(self.regs.rd, out);
    }
}
#[inline(always)]
fn matrix(n: Pair, m: Pair, d: Pair) -> Pair {
    let mut out = (0, 0);
    for r in 0..2 {
        for c in 0..2 {
            let k = 2 * r + c;
            let a = dotadd(lane::<32>(d, k), lane::<32>(n, 2 * r), lane::<32>(m, 2 * c));
            let b = dotadd(u64::from(a), lane::<32>(n, 2 * r + 1), lane::<32>(m, 2 * c + 1));
            put::<32>(&mut out, k, u64::from(b));
        }
    }
    out
}
#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, _m: &mut Mem) -> Flow {
    BfloatComplex::of(i).execute(st);
    Flow::Next
}

const DNAN: u32 = 0x7fc0_0000;
const SIGN: u32 = 0x8000_0000;

#[inline(always)]
fn is_nan(x: u32) -> bool {
    x & 0x7fff_ffff > 0x7f80_0000
}
// A denormal single reads and rounds as a zero of its sign.
#[inline(always)]
fn flush(x: u32) -> u32 {
    if x & 0x7f80_0000 == 0 {
        x & SIGN
    } else {
        x
    }
}
// The product of two BFloat16 numbers as a single: exact, unless it overflows or falls below the smallest normal number.
#[inline(always)]
fn bf_mul(a: u16, b: u16) -> u32 {
    let (x, y) = (flush(u32::from(a) << 16), flush(u32::from(b) << 16));
    if is_nan(x) || is_nan(y) {
        return DNAN;
    }
    let r = low32(fp::arith::<false>(0, u64::from(x), u64::from(y), &mut 0));
    if is_nan(r) {
        return DNAN; // infinity times zero
    }
    flush(r)
}
// x + y of two singles that are zeros, infinities, NaNs or normal numbers: rounded to odd, a tiny result flushed to zero, overflow to infinity.
fn rto_add(x: u32, y: u32) -> u32 {
    if is_nan(x) || is_nan(y) {
        return DNAN;
    }
    let (xi, yi) = (x & 0x7fff_ffff == 0x7f80_0000, y & 0x7fff_ffff == 0x7f80_0000);
    if xi || yi {
        if xi && yi && (x ^ y) & SIGN != 0 {
            return DNAN;
        }
        return if xi { x } else { y };
    }
    let (xz, yz) = (x & 0x7fff_ffff == 0, y & 0x7fff_ffff == 0);
    if xz && yz {
        return if x == y { x } else { 0 };
    }
    if xz {
        return y;
    }
    if yz {
        return x;
    }
    finite_sum(x, y)
}
fn finite_sum(x: u32, y: u32) -> u32 {
    let (big, small) = if x & 0x7fff_ffff >= y & 0x7fff_ffff { (x, y) } else { (y, x) };
    let mant = |v: u32| u128::from((v & 0x7f_ffff) | 0x80_0000);
    let (eb, es) = (((big >> 23) & 255).cast_signed(), ((small >> 23) & 255).cast_signed());
    // The larger operand sits at bits 64.., the smaller one is shifted down to it with what falls off kept as a sticky bit 0.
    let a = mant(big) << 64;
    let t = mant(small) << 64;
    let dist = (eb - es).cast_unsigned();
    let b = if dist >= 90 {
        1
    } else {
        let s = t.wrapping_shr(dist);
        s | u128::from(s.wrapping_shl(dist) != t)
    };
    let r = if (big ^ small) & SIGN == 0 { a + b } else { a - b };
    if r == 0 {
        return 0;
    }
    let len = 128 - r.leading_zeros().cast_signed();
    let shift = (len - 24).cast_unsigned();
    let lost = r & (1u128 << shift).wrapping_sub(1) != 0;
    let q = {
        let [a, b, c, d, ..] = (r >> shift).to_le_bytes();
        u32::from_le_bytes([a, b, c, d]) | u32::from(lost)
    };
    let biased = eb + len - 88;
    let sign = big & SIGN;
    if biased >= 255 {
        sign | 0x7f80_0000
    } else if biased <= 0 {
        sign
    } else {
        sign | (biased.cast_unsigned() << 23) | (q & 0x7f_ffff)
    }
}
// addend + (n0 * m0 + n1 * m1)
fn dotadd(addend: u64, n: u64, m: u64) -> u32 {
    let (n0, n1) = (low16(n), low16(n >> 16));
    let (m0, m1) = (low16(m), low16(m >> 16));
    rto_add(flush(low32(addend)), rto_add(bf_mul(n0, m0), bf_mul(n1, m1)))
}
// A single to BFloat16, with the flags of a conversion: a signaling NaN is Invalid Operation, a NaN keeps the top of its payload. Unlike the dot products,
// the conversion takes FPCR as the other conversions do (measured on hardware): it rounds as RMode says, FZ reads a denormal single as zero (IDC) and DN gives
// the default NaN. The magnitudes of both formats order as their bits do, so the rounding is one step on the upper half of the single.
fn bfcvt(x: u32, fl: &mut u32) -> u16 {
    let x = low32(fp::fz::<false>(u64::from(x), fl));
    if is_nan(x) {
        if x & 0x0040_0000 == 0 {
            *fl |= FPSR_IOC;
        }
        return if *fl & FPCR_DN != 0 { 0x7fc0 } else { low16(u64::from(x >> 16)) | 0x0040 };
    }
    let neg = x & SIGN != 0;
    let sign = low16(u64::from(x >> 16)) & 0x8000;
    let mag = x & 0x7fff_ffff;
    if mag == 0x7f80_0000 {
        return sign | 0x7f80;
    }
    let (kept, guard, rest) = (mag >> 16, mag & 0x8000 != 0, mag & 0x7fff != 0);
    let r = kept + u32::from(fp::rounds_up(fp::rmode(*fl), neg, kept & 1 != 0, guard, rest));
    if guard || rest {
        *fl |= if mag < 0x0080_0000 { FPSR_IXC | FPSR_UFC } else { FPSR_IXC };
    }
    if r >= 0x7f80 {
        *fl |= FPSR_OFC | FPSR_IXC;
        return sign | if fp::overflows_to_inf(fp::rmode(*fl), neg) { 0x7f80 } else { 0x7f7f };
    }
    sign | low16(u64::from(r))
}

#[inline(always)]
fn fma<const B: u32>(x: u64, y: u64, acc: u64, fl: &mut u32) -> u64 {
    match B {
        16 => u64::from(crate::half::mul_add(low16(acc), low16(x), low16(y), fl)),
        32 => fp::fma::<false>(x, y, acc, fl),
        _ => fp::fma::<true>(x, y, acc, fl),
    }
}
#[inline(always)]
fn add<const B: u32>(x: u64, y: u64, fl: &mut u32) -> u64 {
    match B {
        16 => u64::from(crate::half::mul_add(low16(x), 0x3c00, low16(y), fl)),
        32 => fp::arith::<false>(2, x, y, fl),
        _ => fp::arith::<true>(2, x, y, fl),
    }
}

impl Action {
    #[inline(always)]
    fn run<const B: u32>(self, shape: Shape, (n, m, d): (Pair, Pair, Pair), fl: &mut u32) -> Pair {
        let count = if shape == Shape::Q128 { 64 / B } else { 32 / B };
        let mut out = (0, 0);
        let neg = |x: u64| x ^ (1 << (B - 1));
        for k in 0..count {
            let i = 2 * k;
            let j = if let Self::Multiply(_, Some(index)) = self { 2 * u32::from(index) } else { i };
            let (nr, ni) = (lane::<B>(n, i), lane::<B>(n, i + 1));
            let (mr, mi) = (lane::<B>(m, j), lane::<B>(m, j + 1));
            let (re, im) = match self {
                Self::Add(Turn::Left) => (add::<B>(nr, neg(mi), fl), add::<B>(ni, mr, fl)),
                Self::Add(Turn::Right) => (add::<B>(nr, mi, fl), add::<B>(ni, neg(mr), fl)),
                Self::Multiply(rotation, _) => {
                    let (x, y, z) = match rotation {
                        Rotation::Zero => (nr, mr, mi),
                        Rotation::Quarter => (ni, neg(mi), mr),
                        Rotation::Half => (nr, neg(mr), neg(mi)),
                        Rotation::ThreeQuarters => (ni, mi, neg(mr)),
                    };
                    (fma::<B>(x, y, lane::<B>(d, i), fl), fma::<B>(x, z, lane::<B>(d, i + 1), fl))
                }
            };
            put::<B>(&mut out, i, re);
            put::<B>(&mut out, i + 1, im);
        }
        out
    }
}

#[test]
fn bfloat_complex_round_trip() -> Result<(), &'static str> {
    for w in [0x2e42_fc20, 0x0ff2_f820, 0x6e42_ec20, 0x4ea1_6820, 0x1e63_4020, 0x6e82_c420, 0x6f82_1820] {
        let op = BfloatComplex::decode(w).ok_or("missing bfloat or complex")??;
        assert_eq!(op, BfloatComplex::of(&op.store()));
    }
    Ok(())
}
