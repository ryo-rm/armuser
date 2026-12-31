#![forbid(unsafe_code)]

use crate::bits::{byte, field, operand};
use crate::decode::{Insn, Op};
use crate::features::Feat;
use crate::fp::{self, Precision};
use crate::simd_operands::{Registers, Shape};
use crate::state::{fp_done, fp_env, CpuState, Flow, FPSR_IOC};
use crate::vmem::Mem;

pub const REPORTS: &[Feat] = &[];
pub const ENDS_BLOCK: bool = false;
pub const TOP: u32 = super::top(&[0x0e, 0x1e]);

#[cfg(all(feature = "jit", feature = "wasm-float"))]
pub(crate) const EQ: u8 = 0;
#[cfg(all(feature = "jit", feature = "wasm-float"))]
pub(crate) const GE: u8 = 1;
#[cfg(all(feature = "jit", feature = "wasm-float"))]
pub(crate) const GT: u8 = 2;
#[cfg(all(feature = "jit", feature = "wasm-float"))]
pub(crate) const LE: u8 = 5;
#[cfg(all(feature = "jit", feature = "wasm-float"))]
pub(crate) const LT: u8 = 6;
pub(crate) const BSL: u8 = 7;
pub(crate) const BIF: u8 = 8;

operand!(Predicate, 7, Eq = 0, Ge = 1, Gt = 2, AbsGe = 3, AbsGt = 4, Le = 5, Lt = 6);
operand!(Source, 1, Register = 0, Zero = 1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Compare(Predicate),
    Select,
    Insert,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Compare {
    pub(crate) regs: Registers,
    pub(crate) shape: Shape,
    pub(crate) precision: Precision,
    pub(crate) action: Action,
    pub(crate) rhs: Source,
}

impl Compare {
    fn shape(w: u32) -> Option<Shape> {
        Some(match w {
            _ if w & 0xdf00_0000 == 0x5e00_0000 => Shape::Scalar,
            _ if w & 0x9f00_0000 == 0x0e00_0000 => Shape::vector(byte(w, 30, 1)),
            _ => return None,
        })
    }

    fn decode(w: u32) -> Option<Result<Self, &'static str>> {
        use Predicate::*;
        let shape = Self::shape(w)?;
        let (u, size) = (field(w, 29, 1), field(w, 22, 2));
        let mut precision = Precision::new(byte(w, 22, 1));
        let (action, rhs) = if w & 0x0020_0400 == 0x0020_0400 {
            let op = match (field(w, 11, 5), u, size >> 1) {
                (28, 0, 0) => Action::Compare(Eq),
                (28, 1, 0) => Action::Compare(Ge),
                (28, 1, 1) => Action::Compare(Gt),
                (29, 1, 0) => Action::Compare(AbsGe),
                (29, 1, 1) => Action::Compare(AbsGt),
                (3, 1, _) if shape != Shape::Scalar && matches!(size, 1 | 3) => {
                    precision = Precision::Single;
                    if size == 1 {
                        Action::Select
                    } else {
                        Action::Insert
                    }
                }
                _ => return None,
            };
            (op, Source::Register)
        } else if w & 0x003e_0c00 == 0x0020_0800 && size >= 2 {
            let test = match (field(w, 12, 5), u) {
                (12, 0) => Gt,
                (12, 1) => Ge,
                (13, 0) => Eq,
                (13, 1) => Le,
                (14, 0) if shape == Shape::Scalar => Lt,
                _ => return None,
            };
            (Action::Compare(test), Source::Zero)
        } else {
            return None;
        };
        if precision == Precision::Double && shape == Shape::D64 {
            return Some(Err("vector FP compare (2D with Q=0 reserved)\0"));
        }
        Some(Ok(Self { regs: Registers::decode(w), shape, precision, action, rhs }))
    }

    fn store(self) -> Insn {
        let a = match self.action {
            Action::Compare(p) => p.code(),
            Action::Select => BSL,
            Action::Insert => BIF,
        };
        Insn {
            a,
            b: self.precision.code(),
            c: u8::from(self.shape == Shape::Q128),
            imm: i64::from(self.shape == Shape::Scalar),
            imm2: i64::from(self.rhs.code()),
            ..self.regs.store(Op::VEC_FP_COMPARE)
        }
    }

    #[inline]
    pub(crate) fn selection(i: &Insn) -> Option<Self> {
        if i.a < BSL {
            return None;
        }
        let action = if i.a == BSL { Action::Select } else { Action::Insert };
        Some(Self { regs: Registers::of(i), shape: Shape::vector(i.c), precision: Precision::Single, action, rhs: Source::Register })
    }

    #[inline]
    pub(crate) fn comparison(i: &Insn) -> Self {
        Self {
            regs: Registers::of(i),
            shape: Shape::of(i.imm, i.c),
            precision: Precision::new(i.b),
            action: Action::Compare(Predicate::new(i.a)),
            rhs: Source::new(u8::from(i.imm2 != 0)),
        }
    }

    #[inline(always)]
    fn select(self, st: &mut CpuState) {
        let (d0, d1) = st.v_pair(self.regs.rd);
        let (n0, n1) = st.v_pair(self.regs.rn);
        let (m0, m1) = st.v_pair(self.regs.rm);
        let (lo, hi) = if self.action == Action::Select {
            ((d0 & n0) | (!d0 & m0), (d1 & n1) | (!d1 & m1))
        } else {
            ((d0 & m0) | (n0 & !m0), (d1 & m1) | (n1 & !m1))
        };
        st.set_v_pair(self.regs.rd, (lo, if self.shape == Shape::Q128 { hi } else { 0 }));
    }

    // Keeping the operands in the caller took 0.87x on native FACGT.4S.
    #[inline(always)]
    fn execute(self, st: &mut CpuState, p: Predicate) {
        let (n0, n1) = st.v_pair(self.regs.rn);
        let (m0, m1) = match self.rhs {
            Source::Zero => (0, 0),
            Source::Register => st.v_pair(self.regs.rm),
        };
        let mut fl = fp_env(st);
        let result = match self.precision {
            Precision::Double => {
                let lo = p.lane::<true>(n0, m0, &mut fl);
                let hi = if self.shape == Shape::Q128 { p.lane::<true>(n1, m1, &mut fl) } else { 0 };
                (lo, hi)
            }
            Precision::Single => {
                let mut pair = |n: u64, m: u64| {
                    let lo = p.lane::<false>(n & 0xffff_ffff, m & 0xffff_ffff, &mut fl);
                    let hi = if self.shape == Shape::Scalar { 0 } else { p.lane::<false>(n >> 32, m >> 32, &mut fl) };
                    (lo & 0xffff_ffff) | (hi << 32)
                };
                (pair(n0, m0), if self.shape == Shape::Q128 { pair(n1, m1) } else { 0 })
            }
        };
        fp_done(st, fl);
        st.set_v_pair(self.regs.rd, result);
    }
}

impl Predicate {
    #[inline]
    fn lane<const D: bool>(self, x: u64, y: u64, fl: &mut u32) -> u64 {
        let (x, y) = (fp::fz::<D>(x, fl), fp::fz::<D>(y, fl));
        if fp::isnan::<D>(x) || fp::isnan::<D>(y) {
            // Only equality accepts quiet NaNs without raising Invalid Operation.
            if self != Self::Eq || fp::issnan::<D>(x) || fp::issnan::<D>(y) {
                *fl |= FPSR_IOC;
            }
            return 0;
        }
        let cmp = || fp::cmp::<D>(x, y);
        let yes = match self {
            Self::Eq => cmp() == 0,
            Self::Ge => cmp() >= 0,
            Self::Gt => cmp() > 0,
            Self::Le => cmp() <= 0,
            Self::Lt => cmp() < 0,
            Self::AbsGe => (x & !fp::sign::<D>()) >= (y & !fp::sign::<D>()),
            Self::AbsGt => (x & !fp::sign::<D>()) > (y & !fp::sign::<D>()),
        };
        if yes {
            u64::MAX
        } else {
            0
        }
    }
}

pub fn decode(w: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    Some(Compare::decode(w)?.map(Compare::store))
}

#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, _m: &mut Mem) -> Flow {
    // Separating selects before reading the FP fields took 0.72x on wasm32 BIF.8B.
    if let Some(op) = Compare::selection(i) {
        op.select(st);
    } else {
        let op = Compare::comparison(i);
        if let Action::Compare(p) = op.action {
            op.execute(st, p);
        }
    }
    Flow::Next
}

#[test]
fn compare_operands_round_trip() -> Result<(), &'static str> {
    assert!(matches!(Compare::decode(0x0e62_e420), Some(Err(_))));
    for word in [0x4e3f_e7ff, 0x5ee0_dbff, 0x6e7f_1fff, 0x2eff_1fff] {
        let op = Compare::decode(word).ok_or("compare or select")??;
        let i = op.store();
        assert_eq!(op, Compare::selection(&i).unwrap_or_else(|| Compare::comparison(&i)));
    }
    Ok(())
}
