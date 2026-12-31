#![forbid(unsafe_code)]

use crate::bits::{bit, byte, low32, operand};
use crate::decode::{Insn, Op};
use crate::features::Feat;
use crate::fp::{self, Precision};
use crate::simd_operands::{Registers, Shape};
use crate::state::{fp_done, fp_env, CpuState, Flow};
use crate::vmem::Mem;

pub const REPORTS: &[Feat] = &[];
pub const ENDS_BLOCK: bool = false;
pub const TOP: u32 = super::top(&[0x0e, 0x0f, 0x1e, 0x1f]);

#[cfg(all(feature = "jit", feature = "wasm-float"))]
mod tags {
    pub(crate) const FABD: u8 = 0;
    pub(crate) const FADDP: u8 = 1;
    pub(crate) const FDIV: u8 = 2;
    pub(crate) const FMLA: u8 = 3;
    pub(crate) const FMLS: u8 = 4;

    pub(crate) const FRECPS: u8 = 6;
    pub(crate) const FRSQRTS: u8 = 7;
    pub(crate) const FNMUL: u8 = 8;

    pub(crate) const VECTOR: i64 = 0; // Vd = op(Vn, Vm)
    pub(crate) const SCALAR: i64 = 1; // one lane, the rest of Vd cleared
    pub(crate) const ELEM: i64 = 2; // Vd = op(Vn, Vm[imm])
    pub(crate) const SCALAR_ELEM: i64 = 3;
    pub(crate) const PAIR: i64 = 4; // scalar FADDP: Vn[0] + Vn[1]
}
#[cfg(all(feature = "jit", feature = "wasm-float"))]
pub(crate) use tags::*;

operand!(Kind, 15, Fabd = 0, Faddp = 1, Fdiv = 2, Fmla = 3, Fmls = 4, Fmulx = 5, Frecps = 6, Frsqrts = 7, Fnmul = 8);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    Register,
    Element(u8),
    Pair,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Arithmetic {
    pub(crate) regs: Registers,
    pub(crate) kind: Kind,
    pub(crate) precision: Precision,
    pub(crate) shape: Shape,
    pub(crate) source: Source,
}

fn name(op: Kind) -> &'static str {
    match op {
        Kind::Fabd => "FABD (1D: UNDEFINED)\0",
        Kind::Faddp => "FADDP (1D: UNDEFINED)\0",
        Kind::Fdiv => "FDIV (1D: UNDEFINED)\0",
        Kind::Fmla => "FMLA (by element: UNDEFINED)\0",
        Kind::Fmls => "FMLS (UNDEFINED)\0",
        Kind::Fmulx => "FMULX (UNDEFINED)\0",
        Kind::Frecps => "FRECPS (1D: UNDEFINED)\0",
        Kind::Fnmul => "FNMUL (UNDEFINED)\0",
        Kind::Frsqrts => "FRSQRTS (1D: UNDEFINED)\0",
    }
}

impl Arithmetic {
    fn decode(w: u32) -> Option<Result<Self, &'static str>> {
        let precision = Precision::new(byte(w, 22, 1));
        let vector = Shape::vector(byte(w, 30, 1));
        let (kind, shape, source) = if w & 0xffbf_fc00 == 0x7e30_d800 {
            (Kind::Faddp, Shape::Scalar, Source::Pair)
        } else if w & 0xffa0_fc00 == 0x1e20_8800 {
            (Kind::Fnmul, Shape::Scalar, Source::Register)
        } else if w & 0x9f20_0400 == 0x0e20_0400 || w & 0xdf20_0400 == 0x5e20_0400 {
            let scalar = bit(w, 28);
            let kind = match (bit(w, 29), bit(w, 23), byte(w, 11, 5)) {
                (true, true, 0x1a) => Kind::Fabd,
                (true, false, 0x1a) if !scalar => Kind::Faddp,
                (true, false, 0x1f) if !scalar => Kind::Fdiv,
                (false, true, 0x19) if !scalar => Kind::Fmls,
                (false, false, 0x1b) => Kind::Fmulx,
                (false, false, 0x1f) => Kind::Frecps,
                (false, true, 0x1f) => Kind::Frsqrts,
                _ => return None,
            };
            (kind, if scalar { Shape::Scalar } else { vector }, Source::Register)
        } else if w & 0x9f80_0400 == 0x0f80_0000 || w & 0xdf80_0400 == 0x5f80_0000 {
            let kind = match (bit(w, 29), byte(w, 12, 4)) {
                (false, 1) => Kind::Fmla,
                (false, 5) => Kind::Fmls,
                (true, 9) => Kind::Fmulx,
                _ => return None,
            };
            let hl = (byte(w, 11, 1) << 1) | byte(w, 21, 1);
            if precision == Precision::Double && hl & 1 != 0 {
                return Some(Err(name(kind)));
            }
            (kind, if bit(w, 28) { Shape::Scalar } else { vector }, Source::Element(hl >> precision.code()))
        } else {
            return None;
        };
        if shape == Shape::D64 && precision == Precision::Double {
            return Some(Err(name(kind)));
        }
        Some(Ok(Self { regs: Registers::decode(w), precision, kind, shape, source }))
    }

    fn store(self) -> Insn {
        let scalar = i64::from(self.shape == Shape::Scalar);
        let (imm2, imm) = match self.source {
            Source::Register => (scalar, 0),
            Source::Pair => (4, 0),
            Source::Element(index) => (2 + scalar, i64::from(index)),
        };

        Insn { a: self.kind.code(), b: self.precision.code(), c: u8::from(self.shape == Shape::Q128), imm, imm2, ..self.regs.store(Op::VFPARITH) }
    }

    #[inline]
    pub(crate) fn of(i: &Insn) -> Self {
        let source = match i.imm2 {
            2 | 3 => Source::Element({
                let [index, ..] = i.imm.to_le_bytes();
                index & 3
            }),
            4 => Source::Pair,
            _ => Source::Register,
        };
        let shape = if matches!(i.imm2, 1 | 3 | 4) { Shape::Scalar } else { Shape::vector(i.c) };
        Self { regs: Registers::of(i), kind: Kind::new(i.a), precision: Precision::new(i.b), shape, source }
    }
}
pub fn decode(w: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    Arithmetic::decode(w).map(|r| r.map(Arithmetic::store))
}

// (3 - x * y) / 2, rounded once: the hardware halves the exact value before it rounds, so a sum that overflows the format when it is whole can still be finite.
#[inline(never)]
fn rsqrt_step<const D: bool>(x: u64, y: u64, fl: &mut u32) -> u64 {
    let (sgn, two, three) =
        (fp::sign::<D>(), if D { 0x4000_0000_0000_0000 } else { 0x4000_0000 }, if D { 0x4008_0000_0000_0000 } else { 0x4040_0000 });
    let finite = |u: u64| (u & fp::expm::<D>()) != fp::expm::<D>();
    if !finite(x) || !finite(y) || fp::iszero::<D>(x) || fp::iszero::<D>(y) {
        // a NaN or an infinity decides the result, a zero product leaves 3 / 2: both are exact in the format
        let r = fp::madd::<D>(0, x ^ sgn, y, three, fl);
        return fp::arith::<D>(1, r, two, fl);
    }
    let Some(mut f) = fp::fused::<D>(x ^ sgn, y, three) else { return fp::zero_sum::<D>(*fl) };
    f.g -= 1;
    fp::rnd::<D>(f.neg, f.m, f.g, f.sticky, fl)
}

// The lane operations. x = Vn, y = Vm or its element, acc = Vd (the accumulator of FMLA and FMLS).
#[inline(always)]
fn lane<const D: bool>(op: Kind, (x, y, acc): (u64, u64, u64), fl: &mut u32) -> u64 {
    let (sgn, two) = (fp::sign::<D>(), if D { 0x4000_0000_0000_0000 } else { 0x4000_0000 });
    // Every operation here reads its operands as numbers, so FPCR.FZ applies to them before the special cases are told apart.
    let (x, y) = (fp::fz::<D>(x, fl), fp::fz::<D>(y, fl));
    // 0 * inf with neither a NaN: the steps and FMULX return a constant instead of the default NaN, and raise nothing.
    let zero_inf = || (fp::isinf::<D>(x) && fp::iszero::<D>(y)) || (fp::iszero::<D>(x) && fp::isinf::<D>(y));
    match op {
        Kind::Fabd => fp::arith::<D>(3, x, y, fl) & !sgn,
        Kind::Faddp => fp::arith::<D>(2, x, y, fl),
        Kind::Fdiv => fp::arith::<D>(1, x, y, fl),
        Kind::Fmla => fp::madd::<D>(0, x, y, acc, fl),
        Kind::Fmls => fp::madd::<D>(0, x ^ sgn, y, acc, fl),
        Kind::Fmulx if zero_inf() => two | ((x ^ y) & sgn),
        Kind::Fmulx => fp::arith::<D>(0, x, y, fl),
        Kind::Frecps if zero_inf() => two,
        Kind::Frecps => fp::madd::<D>(0, x ^ sgn, y, two, fl),
        Kind::Frsqrts if zero_inf() => {
            if D {
                0x3ff8_0000_0000_0000
            } else {
                0x3fc0_0000
            }
        }
        Kind::Frsqrts => rsqrt_step::<D>(x, y, fl),
        Kind::Fnmul => fp::arith::<D>(0, x, y, fl) ^ sgn,
    }
}

type Pair = (u64, u64);
#[inline(always)]
fn unpack<const D: bool>((lo, hi): Pair) -> [u64; 4] {
    if D {
        [lo, hi, 0, 0]
    } else {
        [u64::from(low32(lo)), lo >> 32, u64::from(low32(hi)), hi >> 32]
    }
}

impl Arithmetic {
    #[inline(never)]
    fn run<const D: bool>(self, st: &mut CpuState) {
        let mut fl = fp_env(st);
        let mut op = |x, y, acc| lane::<D>(self.kind, (x, y, acc), &mut fl);
        let [a, b, c, d] = unpack::<D>(st.v_pair(self.regs.rn));
        let (lo, hi) = st.v_pair(self.regs.rm);
        let [e, f, g, h] = unpack::<D>((lo, hi));
        let result = if self.kind == Kind::Faddp {
            let x = op(a, b, 0);
            match self.shape {
                Shape::Scalar => (x, 0),
                Shape::D64 => (x | op(e, f, 0) << 32, 0),
                Shape::Q128 if D => (x, op(e, f, 0)),
                Shape::Q128 => (x | op(c, d, 0) << 32, op(e, f, 0) | op(g, h, 0) << 32),
            }
        } else {
            let [j, k, l, m] = unpack::<D>(st.v_pair(self.regs.rd));
            let [p, q, r, s] = if let Source::Element(index) = self.source {
                let y = if D {
                    if index == 0 {
                        lo
                    } else {
                        hi
                    }
                } else {
                    u64::from(low32((if index < 2 { lo } else { hi }) >> (32 * (index & 1))))
                };
                [y; 4]
            } else {
                [e, f, g, h]
            };
            let x = op(a, p, j);
            match self.shape {
                Shape::Scalar => (x, 0),
                Shape::D64 => (x | op(b, q, k) << 32, 0),
                Shape::Q128 if D => (x, op(b, q, k)),
                Shape::Q128 => (x | op(b, q, k) << 32, op(c, r, l) | op(d, s, m) << 32),
            }
        };
        fp_done(st, fl);
        st.set_v_pair(self.regs.rd, result);
    }
    #[inline]
    // Restricting the tags took 0.92x on native FMLS.2S. The general reader took 0.96x on wasm32 FMLA.4S.
    fn fused(i: &Insn) -> Self {
        let [index, ..] = i.imm.to_le_bytes();
        let source = if i.imm2 == 2 { Source::Element(index & 3) } else { Source::Register };
        let kind = if i.a == 4 { Kind::Fmls } else { Kind::Fmla };
        Self { regs: Registers::of(i), precision: Precision::Single, shape: Shape::vector(i.c), kind, source }
    }

    #[inline]
    fn is_fused(i: &Insn) -> bool {
        i.b == 0 && matches!(i.a, 3 | 4) && matches!(i.imm2, 0 | 2)
    }

    #[inline(never)]
    fn fused_singles(i: &Insn, st: &mut CpuState) -> bool {
        let op = if cfg!(target_arch = "wasm32") { Self::of(i) } else { Self::fused(i) };
        let (lo, hi) = st.v_pair(op.regs.rm);
        let m =
            if let Source::Element(index) = op.source { fp::every_lane((if index < 2 { lo } else { hi }) >> (32 * (index & 1))) } else { (lo, hi) };
        let neg = if op.kind == Kind::Fmls { fp::SIGNS_OF_SINGLES } else { 0 };
        fp::vector_singles(st, op.regs.rd.number(), op.regs.rn.number(), m, neg, op.shape == Shape::Q128, false)
    }
    #[inline]
    fn run_decoded(i: &Insn, st: &mut CpuState) {
        let op = Self::of(i);
        match op.precision {
            Precision::Double => op.run::<true>(st),
            Precision::Single => op.run::<false>(st),
        }
    }
}

#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, _m: &mut Mem) -> Flow {
    if Arithmetic::is_fused(i) && Arithmetic::fused_singles(i, st) {
        return Flow::Next;
    }
    Arithmetic::run_decoded(i, st);
    Flow::Next
}

#[test]
fn arithmetic_operands_round_trip() -> Result<(), &'static str> {
    for w in [0x0fa2_1820, 0x4ea2_cc20, 0x2ea2_d420, 0x7e70_d820, 0x6fa2_9820, 0x7fc2_9820, 0x1e62_8820] {
        let op = Arithmetic::decode(w).ok_or("missing arithmetic")??;
        let i = op.store();
        assert_eq!(Arithmetic::of(&i), op);
        if Arithmetic::is_fused(&i) {
            assert_eq!(Arithmetic::fused(&i), op);
        }
    }
    Ok(())
}
