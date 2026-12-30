#![forbid(unsafe_code)]

use crate::bits::{bit, byte, low16, low32, operand, Reg};
use crate::decode::{Insn, Op};
use crate::features::Feat;
use crate::simd_operands::{Registers, Shape};
use crate::state::*;
use crate::vmem::Mem;
use crate::{fp, half};

pub const REPORTS: &[Feat] = &[Feat::FHM];
pub const ENDS_BLOCK: bool = false;
pub const TOP: u32 = super::top(&[0x0e, 0x0f, 0x1e, 0x1f]);

pub(crate) const VECTOR: u8 = 0;
pub(crate) const PAIR: u8 = 4;
pub(crate) const IMMEDIATE: u8 = 6;
#[cfg(all(feature = "jit", feature = "wasm-float"))]
pub(crate) const FADD: u8 = 2;
#[cfg(all(feature = "jit", feature = "wasm-float"))]
pub(crate) const FSUB: u8 = 10;
#[cfg(all(feature = "jit", feature = "wasm-float"))]
pub(crate) const FADDP: u8 = 18;

operand! {
    Kind, 31, Maxnm = 0, Mla = 1, Add = 2, Mulx = 3, Cmeq = 4, Max = 6, Recps = 7, Minnm = 8, Mls = 9, Sub = 10,
    Min = 14, Rsqrts = 15, Maxnmp = 16, Addp = 18, Mul = 19, Cmge = 20, Acge = 21, Maxp = 22, Div = 23, Minnmp = 24,
    Abd = 26, Cmgt = 28, Acgt = 29, Minp = 30
}
operand!(Part, 1, Low = 0, High = 1);
operand!(Mode, 1, Add = 0, Subtract = 1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Form {
    Vector(Kind),
    Scalar(Kind),
    Element(Kind, u8),
    ScalarElement(Kind, u8),
    Pair(Kind),
    Across(Kind),
    Immediate(u16),
    Long(Mode, Part, Option<u8>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct HalfArithmetic {
    pub(crate) regs: Registers,
    pub(crate) shape: Shape,
    pub(crate) form: Form,
}

impl Form {
    fn same(w: u32) -> Option<Self> {
        let code = (byte(w, 29, 1) << 4) | (byte(w, 23, 1) << 3) | byte(w, 11, 3);
        let kind = Kind::new(code);
        if kind.code() != code {
            return None;
        }
        if !bit(w, 28) {
            return Some(Self::Vector(kind));
        }
        use Kind::*;
        matches!(kind, Mulx | Cmeq | Recps | Rsqrts | Cmge | Acge | Abd | Cmgt | Acgt).then_some(Self::Scalar(kind))
    }

    fn reduction(w: u32) -> Option<Self> {
        use Kind::*;
        let key = (byte(w, 12, 5), bit(w, 23));
        if w & 0xbf7e_0c00 == 0x0e30_0800 {
            Some(Self::Across(match key {
                (12, false) => Maxnm,
                (12, true) => Minnm,
                (15, false) => Max,
                (15, true) => Min,
                _ => return None,
            }))
        } else if w & 0xff7e_0c00 == 0x5e30_0800 {
            Some(Self::Pair(match key {
                (12, false) => Maxnmp,
                (12, true) => Minnmp,
                (13, false) => Addp,
                (15, false) => Maxp,
                (15, true) => Minp,
                _ => return None,
            }))
        } else {
            None
        }
    }

    fn decode(w: u32) -> Option<Self> {
        let part = Part::new(byte(w, 29, 1));
        let index = (byte(w, 11, 1) << 2) | byte(w, 20, 2);
        if w & 0x9f60_c400 == 0x0e40_0400 || w & 0xdf60_c400 == 0x5e40_0400 {
            return Self::same(w);
        }
        if w & 0x9fc0_0400 == 0x0f00_0000 || w & 0xdfc0_0400 == 0x5f00_0000 {
            let kind = match (bit(w, 29), byte(w, 12, 4)) {
                (false, 1) => Kind::Mla,
                (false, 5) => Kind::Mls,
                (false, 9) => Kind::Mul,
                (true, 9) => Kind::Mulx,
                _ => return None,
            };
            return Some(if bit(w, 28) { Self::ScalarElement(kind, index) } else { Self::Element(kind, index) });
        }
        if w & 0xbff8_fc00 == 0x0f00_fc00 {
            let imm = u16::from((byte(w, 16, 3) << 5) | byte(w, 5, 5));
            let b = (imm >> 6) & 1;
            return Some(Self::Immediate(((imm >> 7) << 15) | ((b ^ 1) << 14) | ((b * 3) << 12) | ((imm & 63) << 6)));
        }
        if matches!(w & 0xbf60_fc00, 0x0e20_ec00 | 0x2e20_cc00) {
            return Some(Self::Long(Mode::new(byte(w, 23, 1)), part, None));
        }
        if matches!(w & 0xbfc0_f400, 0x0f80_0000 | 0x0f80_4000 | 0x2f80_8000 | 0x2f80_c000) {
            return Some(Self::Long(Mode::new(byte(w, 14, 1)), part, Some(index)));
        }
        Self::reduction(w)
    }
}

impl HalfArithmetic {
    fn decode(w: u32) -> Option<Self> {
        let form = Form::decode(w)?;
        let mut regs = Registers::decode(w);
        if matches!(form, Form::Element(..) | Form::ScalarElement(..) | Form::Long(_, _, Some(_))) {
            regs.rm = Reg::new(byte(w, 16, 4));
        }
        let shape = if bit(w, 28) { Shape::Scalar } else { Shape::vector(byte(w, 30, 1)) };
        Some(Self { regs, shape, form })
    }
    fn store(self) -> Insn {
        use Form::*;
        let (a, b, imm, imm2) = match self.form {
            Vector(k) => (k.code(), VECTOR, 0, 0),
            Scalar(k) => (k.code(), 1, 0, 0),
            Element(k, j) => (k.code(), 2, i64::from(j), 0),
            ScalarElement(k, j) => (k.code(), 3, i64::from(j), 0),
            Pair(k) => (k.code(), PAIR, 0, 0),
            Across(k) => (k.code(), 5, 0, 0),
            Immediate(x) => (0, IMMEDIATE, i64::from(x), 0),
            Long(mode, part, index) => (mode.code(), 7 + u8::from(index.is_some()), i64::from(index.unwrap_or(0)), i64::from(part.code())),
        };
        Insn { a, b, c: u8::from(self.shape == Shape::Q128), imm, imm2, ..self.regs.store(Op::HALF_VEC_ARITH) }
    }
    #[inline]
    pub(crate) fn of(i: &Insn) -> Self {
        let kind = Kind::new(i.a);
        let [index, ..] = i.imm.to_le_bytes();
        let form = match i.b {
            VECTOR => Form::Vector(kind),
            1 => Form::Scalar(kind),
            2 => Form::Element(kind, index & 7),
            3 => Form::ScalarElement(kind, index & 7),
            PAIR => Form::Pair(kind),
            5 => Form::Across(kind),
            IMMEDIATE => Form::Immediate(low16(i.imm.cast_unsigned())),
            _ => Form::Long(Mode::new(i.a), Part::new(u8::from(i.imm2 != 0)), (i.b == 8).then_some(index & 7)),
        };
        let shape = if matches!(i.b, 1 | 3 | PAIR) { Shape::Scalar } else { Shape::vector(i.c) };
        Self { regs: Registers::of(i), shape, form }
    }
}
pub fn decode(w: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    HalfArithmetic::decode(w).map(|op| Ok(op.store()))
}

// One lane. x = Vn, y = Vm or its element, acc = Vd (the accumulator of FMLA and FMLS).
#[inline(always)]
fn lane(kind: Kind, (x, y, acc): (u16, u16, u16), fl: &mut u32) -> u16 {
    use Kind::*;
    let t = |b: bool| if b { 0xffffu16 } else { 0 };
    match kind {
        Maxnm | Maxnmp => half::max_min(2, x, y, fl),
        Minnm | Minnmp => half::max_min(3, x, y, fl),
        Max | Maxp => half::max_min(0, x, y, fl),
        Min | Minp => half::max_min(1, x, y, fl),
        Mla => half::mul_add(acc, x, y, fl),
        Mls => half::mul_add(acc, x ^ half::SIGN, y, fl),
        Add | Addp => half::add(x, y, fl),
        Sub => half::sub(x, y, fl),
        Mul => half::mul(x, y, fl),
        Mulx => half::mulx(x, y, fl),
        Div => half::div(x, y, fl),
        Abd => half::sub(x, y, fl) & !half::SIGN,
        Recps => half::recip_step(x, y, fl),
        Rsqrts => half::rsqrt_step(x, y, fl),
        Cmeq => t(half::eq(x, y, fl)),
        Cmge => t(half::ge(x, y, fl)),
        Cmgt => t(half::gt(x, y, fl)),
        Acge => t(half::ge(x & !half::SIGN, y & !half::SIGN, fl)),
        Acgt => t(half::gt(x & !half::SIGN, y & !half::SIGN, fl)),
    }
}

// The single-precision NaN of a NaN operand: the half widened (its payload shifted up), or the single itself, quieted.
fn quiet_single(x: u32) -> u32 {
    x | 0x0040_0000
}
fn widen_nan(h: u16) -> u32 {
    quiet_single(((u32::from(h) & 0x8000) << 16) | 0x7f80_0000 | ((u32::from(h) & 0x3ff) << 13))
}

// acc + x * y in single precision with one rounding, x and y halves (widened exactly). A NaN operand is chosen in the order acc, x, y: the first signalling one, else the first quiet one.
#[inline(never)]
fn fma_long(acc: u32, x: u16, y: u16, fl: &mut u32) -> u32 {
    // Measured on hardware: the halves take FPCR.FZ16 (no IDC) and never AHP, the single takes FPCR.FZ (IDC, also beside a NaN operand).
    let (acc, x, y) = (low32(fp::fz::<false>(u64::from(acc), fl)), half::fz(x, fl), half::fz(y, fl));
    let snan_s = |s: u32| (s & 0x7fff_ffff) > 0x7f80_0000 && s & 0x0040_0000 == 0;
    let nan_s = |s: u32| (s & 0x7fff_ffff) > 0x7f80_0000;
    // A quiet NaN addend does not hide an invalid product: infinity times zero gives the default NaN.
    let invalid = (half::is_inf(x) && half::is_zero(y)) || (half::is_zero(x) && half::is_inf(y));
    if nan_s(acc) && !snan_s(acc) && invalid {
        *fl |= FPSR_IOC;
        return 0x7fc0_0000;
    }
    let (sa, sx, sy) = (snan_s(acc), half::is_snan(x), half::is_snan(y));
    let (na, nx, ny) = (nan_s(acc), half::is_nan(x), half::is_nan(y));
    if na || nx || ny {
        if sa || sx || sy {
            *fl |= FPSR_IOC;
        }
        let pick = if sa || sx || sy { (sa, sx) } else { (na, nx) };
        if *fl & FPCR_DN != 0 {
            return 0x7fc0_0000;
        }
        return match pick {
            (true, _) => quiet_single(acc),
            (false, true) => widen_nan(x),
            _ => widen_nan(y),
        };
    }
    let mut none = 0u32;
    let (a, b) = (u64::from(half::to_single(x, &mut none)), u64::from(half::to_single(y, &mut none)));
    low32(fp::madd::<false>(0, a, b, u64::from(acc), fl))
}

type Pair = (u64, u64);
#[inline(always)]
fn element((lo, hi): Pair, index: u8) -> u16 {
    low16((if index < 4 { lo } else { hi }) >> (16 * (index & 3)))
}
#[inline(always)]
fn broadcast(x: u16) -> u64 {
    u64::from(x) * 0x0001_0001_0001_0001
}

impl HalfArithmetic {
    #[inline(always)]
    fn wide(self, st: &mut CpuState, (mode, part, index): (Mode, Part, Option<u8>), fl: &mut u32) {
        let lanes = if self.shape == Shape::Q128 { 4 } else { 2 };
        let start = if part == Part::High { lanes } else { 0 };
        let n = st.v_pair(self.regs.rn);
        let m = st.v_pair(self.regs.rm);
        let d = st.v(self.regs.rd);
        let mut out = [0; 16];
        let sign = if mode == Mode::Subtract { half::SIGN } else { 0 };
        for ((dst, &acc), k) in out.as_chunks_mut::<4>().0.iter_mut().zip(d.as_chunks::<4>().0).zip(start..start + lanes) {
            let x = element(n, k) ^ sign;
            let y = element(m, index.unwrap_or(k));
            *dst = fma_long(u32::from_le_bytes(acc), x, y, fl).to_le_bytes();
        }
        st.set_v(self.regs.rd, out);
    }

    #[inline(always)]
    fn vector(self, st: &CpuState, kind: Kind, fl: &mut u32) -> Pair {
        let n = st.v_pair(self.regs.rn);
        let m = st.v_pair(self.regs.rm);
        let d = st.v_pair(self.regs.rd);
        let part = |n: u64, m: u64, d: u64, fl: &mut u32| {
            let mut result = 0;
            for shift in [0, 16, 32, 48] {
                let v = lane(kind, (low16(n >> shift), low16(m >> shift), low16(d >> shift)), fl);
                result |= u64::from(v) << shift;
            }
            result
        };
        let m = if let Form::Element(_, j) = self.form {
            let y = broadcast(element(m, j));
            (y, y)
        } else {
            m
        };
        (part(n.0, m.0, d.0, fl), if self.shape == Shape::Q128 { part(n.1, m.1, d.1, fl) } else { 0 })
    }

    #[inline(always)]
    fn pairwise(self, st: &CpuState, kind: Kind, fl: &mut u32) -> Pair {
        let n = st.v_pair(self.regs.rn);
        let m = st.v_pair(self.regs.rm);
        let mut half = |v: u64| {
            let lo = lane(kind, (low16(v), low16(v >> 16), 0), fl);
            let hi = lane(kind, (low16(v >> 32), low16(v >> 48), 0), fl);
            u64::from(lo) | (u64::from(hi) << 16)
        };
        if self.shape == Shape::Q128 {
            (half(n.0) | (half(n.1) << 32), half(m.0) | (half(m.1) << 32))
        } else {
            (half(n.0) | (half(m.0) << 32), 0)
        }
    }

    // The reduction tree combines neighbours before it combines the two halves.
    #[inline(always)]
    fn across(self, n: Pair, kind: Kind, fl: &mut u32) -> Pair {
        let mut half = |v: u64| {
            let lo = lane(kind, (low16(v), low16(v >> 16), 0), fl);
            let hi = lane(kind, (low16(v >> 32), low16(v >> 48), 0), fl);
            lane(kind, (lo, hi, 0), fl)
        };
        let lo = half(n.0);
        let r = if self.shape == Shape::Q128 {
            let hi = half(n.1);
            lane(kind, (lo, hi, 0), fl)
        } else {
            lo
        };
        (u64::from(r), 0)
    }

    #[inline(always)]
    fn execute(self, st: &mut CpuState) {
        use Form::*;
        let n = st.v_pair(self.regs.rn);
        let mut fl = fp_env(st);
        let out = match self.form {
            Vector(k) if matches!(k, Kind::Maxnmp | Kind::Addp | Kind::Maxp | Kind::Minnmp | Kind::Minp) => self.pairwise(st, k, &mut fl),
            Vector(k) | Element(k, _) => self.vector(st, k, &mut fl),
            Scalar(k) => (u64::from(lane(k, (low16(n.0), low16(st.v_pair(self.regs.rm).0), 0), &mut fl)), 0),
            ScalarElement(k, j) => {
                (u64::from(lane(k, (low16(n.0), element(st.v_pair(self.regs.rm), j), low16(st.v_pair(self.regs.rd).0)), &mut fl)), 0)
            }
            Pair(k) => (u64::from(lane(k, (low16(n.0), low16(n.0 >> 16), 0), &mut fl)), 0),
            Across(k) => self.across(n, k, &mut fl),
            Immediate(x) => {
                let v = broadcast(x);
                st.set_v_pair(self.regs.rd, (v, if self.shape == Shape::Q128 { v } else { 0 }));
                return;
            }
            Long(mode, part, index) => {
                self.wide(st, (mode, part, index), &mut fl);
                fp_done(st, fl);
                return;
            }
        };
        fp_done(st, fl);
        st.set_v_pair(self.regs.rd, out);
    }
}
#[inline(never)]
fn run(i: &Insn, st: &mut CpuState) {
    HalfArithmetic::of(i).execute(st);
}

#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, _m: &mut Mem) -> Flow {
    run(i, st);
    Flow::Next
}

#[test]
fn half_arithmetic_round_trip() -> Result<(), ()> {
    for w in [0x0f02_fc20, 0x0f82_0020, 0x0e42_1420, 0x5e30_d820, 0x5f32_5820, 0x0e30_f820] {
        let op = HalfArithmetic::decode(w).ok_or(())?;
        assert_eq!(op, HalfArithmetic::of(&op.store()));
    }
    Ok(())
}
