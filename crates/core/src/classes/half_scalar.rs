//! Scalar FP16 operations, including FCVT to a half from a single or double.
//! Arithmetic rounds once in the half kernel. Scalar writes clear all higher lanes.
#![forbid(unsafe_code)]

use crate::bits::{bit, byte, field, low16, low32, operand, Cond, Nzcv, Reg};
use crate::decode::{Insn, Op, EMPTY};
use crate::features::Feat;
use crate::fp::scalar::{CompareWith, Inexact, MultiplyAdd, Rounding, Signal};
use crate::half;
use crate::state::{fp_done, CpuState, Flow};
use crate::vmem::Mem;

pub const REPORTS: &[Feat] = &[Feat::FP16];
pub const ENDS_BLOCK: bool = false;
pub const TOP: u32 = super::top(&[0x1e, 0x1f]);

pub(crate) const ONE: u8 = 0;
pub(crate) const TWO: u8 = 1;
const THREE: u8 = 2;
const COMPARE: u8 = 3;
const CCOMPARE: u8 = 4;
pub(crate) const SELECT: u8 = 5;
pub(crate) const IMMEDIATE: u8 = 6;

operand!(
    Unary,
    31,
    Move = 0,
    Abs = 1,
    Neg = 2,
    Sqrt = 3,
    ToSingle = 4,
    ToDouble = 5,
    RoundEven = 8,
    RoundUp = 9,
    RoundDown = 10,
    RoundZero = 11,
    RoundAway = 12,
    RoundExact = 14,
    RoundCurrent = 15,
    FromSingle = 16,
    FromDouble = 17
);
operand!(Binary, 15, Mul = 0, Div = 1, Add = 2, Sub = 3, Max = 4, Min = 5, MaxNum = 6, MinNum = 7, NegMul = 8);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Operation {
    Unary(Unary),
    Binary(Binary),
    Fused(MultiplyAdd),
    Compare(CompareWith, Signal),
    Conditional { condition: Cond, otherwise: Nzcv, signal: Signal },
    Select(Cond),
    Immediate(u16),
}

impl Operation {
    fn decode(word: u32) -> Option<Self> {
        let ty = byte(word, 22, 2);
        if word & 0xff3f_fc00 == 0x1e23_c000 && ty < 2 {
            return Some(Self::Unary(if ty == 0 { Unary::FromSingle } else { Unary::FromDouble }));
        }
        if ty != 3 {
            return None;
        }
        if word & 0xff00_0000 == 0x1f00_0000 {
            return Some(Self::Fused(MultiplyAdd::new(byte(word, 21, 1) << 1 | byte(word, 15, 1))));
        }
        if word & 0xff20_0000 != 0x1e20_0000 {
            return None;
        }
        if word & 0x7c00 == 0x4000 {
            let op = byte(word, 15, 6);
            return matches!(op, 0..=5 | 8..=12 | 14 | 15).then(|| Self::Unary(Unary::new(op)));
        }
        let signal = Signal::new(byte(word, 4, 1));
        if word & 0xfc07 == 0x2000 {
            return Some(Self::Compare(CompareWith::new(byte(word, 3, 1)), signal));
        }
        if word & 0x1fe0 == 0x1000 {
            let sign = u16::from(bit(word, 20)) << 15;
            let exponent = if bit(word, 19) { 0x3000 } else { 0x4000 };
            return Some(Self::Immediate(sign | exponent | u16::from(byte(word, 13, 6)) << 6));
        }
        let op = byte(word, 12, 4);
        match field(word, 10, 2) {
            1 => Some(Self::Conditional { condition: Cond::new(op), otherwise: Nzcv::new(byte(word, 0, 4)), signal }),
            2 if op <= 8 => Some(Self::Binary(Binary::new(op))),
            3 => Some(Self::Select(Cond::new(op))),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct HalfScalar {
    pub(crate) rd: Reg,
    pub(crate) rn: Reg,
    pub(crate) rm: Reg,
    pub(crate) ra: Reg,
    pub(crate) op: Operation,
}

impl HalfScalar {
    fn decode(word: u32) -> Option<Self> {
        Some(Self {
            op: Operation::decode(word)?,
            rd: Reg::new(byte(word, 0, 5)),
            rn: Reg::new(byte(word, 5, 5)),
            rm: Reg::new(byte(word, 16, 5)),
            ra: Reg::new(byte(word, 10, 5)),
        })
    }

    fn store(self) -> Insn {
        let (b, a, c, imm) = match self.op {
            Operation::Unary(op) => (ONE, op.code(), 0, 0),
            Operation::Binary(op) => (TWO, op.code(), 0, 0),
            Operation::Fused(op) => (THREE, op.code(), 0, 0),
            Operation::Compare(rhs, signal) => (COMPARE, rhs.code() | signal.code() << 1, 0, 0),
            Operation::Conditional { condition, otherwise, signal } => (CCOMPARE, condition.code(), otherwise.code(), i64::from(signal.code())),
            Operation::Select(cond) => (SELECT, cond.code(), 0, 0),
            Operation::Immediate(value) => (IMMEDIATE, 0, 0, i64::from(value)),
        };
        Insn { op: Op::HALF_SCALAR, rd: self.rd.number(), rn: self.rn.number(), rm: self.rm.number(), ra: self.ra.number(), a, b, c, imm, ..EMPTY }
    }

    #[inline(always)]
    pub(crate) fn of(i: &Insn) -> Self {
        let op = match i.b {
            ONE => Operation::Unary(Unary::new(i.a)),
            TWO => Operation::Binary(Binary::new(i.a)),
            THREE => Operation::Fused(MultiplyAdd::new(i.a)),
            COMPARE => Operation::Compare(CompareWith::new(i.a), Signal::new(i.a >> 1)),
            CCOMPARE => Operation::Conditional { condition: Cond::new(i.a), otherwise: Nzcv::new(i.c), signal: Signal::new(u8::from(i.imm != 0)) },
            SELECT => Operation::Select(Cond::new(i.a)),
            _ => Operation::Immediate(low16(i.imm.cast_unsigned())),
        };
        Self { op, rd: Reg::new(i.rd), rn: Reg::new(i.rn), rm: Reg::new(i.rm), ra: Reg::new(i.ra) }
    }
}

pub fn decode(word: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    Some(Ok(HalfScalar::decode(word)?.store()))
}

impl Unary {
    // Inlining the operation took 0.82x as long on native FABS H and 0.76x on wasm32 FMOV H.
    #[inline(always)]
    fn apply(self, bits: u64, fl: &mut u32) -> u64 {
        let x = low16(bits);
        u64::from(match self {
            Self::Move => x,
            Self::Abs => x & !half::SIGN,
            Self::Neg => x ^ half::SIGN,
            Self::Sqrt => half::sqrt(x, fl),
            Self::ToSingle => return u64::from(half::to_single(x, fl)),
            Self::ToDouble => return half::to_double(x, fl),
            Self::FromSingle => half::from_single(low32(bits), fl),
            Self::FromDouble => half::from_double(bits, fl),
            Self::RoundEven => half::integral(x, Rounding::new(half::NEAREST_EVEN), Inexact::Ignore, fl),
            Self::RoundUp => half::integral(x, Rounding::new(half::PLUS_INF), Inexact::Ignore, fl),
            Self::RoundDown => half::integral(x, Rounding::new(half::MINUS_INF), Inexact::Ignore, fl),
            Self::RoundZero => half::integral(x, Rounding::new(half::TOWARD_ZERO), Inexact::Ignore, fl),
            Self::RoundAway => half::integral(x, Rounding::new(half::NEAREST_AWAY), Inexact::Ignore, fl),
            Self::RoundExact => half::integral(x, Rounding::new(half::CURRENT), Inexact::Report, fl),
            Self::RoundCurrent => half::integral(x, Rounding::new(half::CURRENT), Inexact::Ignore, fl),
        })
    }
}

impl Binary {
    #[inline(always)]
    fn apply(self, x: u16, y: u16, fl: &mut u32) -> u16 {
        match self {
            Self::Mul => half::mul(x, y, fl),
            Self::Div => half::div(x, y, fl),
            Self::Add => half::add(x, y, fl),
            Self::Sub => half::sub(x, y, fl),
            Self::Max | Self::Min | Self::MaxNum | Self::MinNum => half::max_min(self.code() - 4, x, y, fl),
            Self::NegMul => half::mul(x, y, fl) ^ half::SIGN,
        }
    }
}

#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, _m: &mut Mem) -> Flow {
    let HalfScalar { rd, rn, rm, ra, op } = HalfScalar::of(i);
    // Merge the previous status only at writeback. Native FMOV H took 0.68x as long.
    let mut fl = st.fpcr & crate::state::FPCR_BITS;
    let h = |r| low16(st.v_pair(r).0);
    let result = match op {
        Operation::Unary(unary) => unary.apply(st.v_pair(rn).0, &mut fl),
        Operation::Binary(binary) => u64::from(binary.apply(h(rn), h(rm), &mut fl)),
        Operation::Fused(kind) => {
            let (neg_n, neg_a) = crate::fp::madd_negations(kind.code());
            let n = if neg_n { h(rn) ^ half::SIGN } else { h(rn) };
            let a = if neg_a { h(ra) ^ half::SIGN } else { h(ra) };
            u64::from(half::mul_add(a, n, h(rm), &mut fl))
        }
        Operation::Compare(with, signal) => {
            let rhs = match with {
                CompareWith::Register => h(rm),
                CompareWith::Zero => 0,
            };
            let flags = half::compare_flags(h(rn), rhs, signal, &mut fl);
            crate::state::set_nzcv(st, flags);
            fp_done(st, st.fpsr | fl);
            return Flow::Next;
        }
        Operation::Conditional { condition, otherwise, signal } => {
            if condition.holds(st.pstate) {
                let flags = half::compare_flags(h(rn), h(rm), signal, &mut fl);
                crate::state::set_nzcv(st, flags);
            } else {
                st.set_flags(otherwise);
            }
            fp_done(st, st.fpsr | fl);
            return Flow::Next;
        }
        Operation::Select(cond) => u64::from(h(if cond.holds(st.pstate) { rn } else { rm })),
        Operation::Immediate(value) => u64::from(value),
    };
    st.set_v_pair(rd, (result, 0));
    fp_done(st, st.fpsr | fl);
    Flow::Next
}

#[test]
fn half_scalar_operands() -> Result<(), &'static str> {
    for word in [0x1ee0_43ff, 0x1eff_2bff, 0x1fff_ffff, 0x1ee0_23f8, 0x1eff_17ff, 0x1eff_1fff, 0x1eee_101f, 0x1e63_c3ff] {
        let x = HalfScalar::decode(word).ok_or("half scalar")?;
        assert_eq!(HalfScalar::of(&x.store()), x);
    }
    Ok(())
}
