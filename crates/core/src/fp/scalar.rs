//! Scalar operations share one stored register layout, including unused encoding fields.
//! Dispatch supplies the form so the interpreter can specialize the same operands the emitter reads.
//! General register 31 is always the zero register. A scalar vector write clears the upper lanes.
#![forbid(unsafe_code)]

use super::{arith, compare_flags, cvt_d2s, cvt_s2d, from_integer, integer, madd, sign, sqrt};
use crate::bits::{bit, byte, field, low32, low8, operand, sign_extend32, vfp_expand, Cond, Nzcv, Reg, Width};
use crate::decode::{Insn, Op, EMPTY};
use crate::state::{fp_done, set_nzcv, CpuState, Flow, FPCR_BITS, M32};

operand!(Precision, 1, Single = 0, Double = 1);
operand!(Signedness, 1, Signed = 0, Unsigned = 1);

// The stored code is also the kernel's rounding mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Rounding(u8);

impl Rounding {
    pub(crate) const ZERO: Self = Self(super::TOWARD_ZERO);
    pub(crate) const AWAY: Self = Self(super::TIE_AWAY);

    #[inline]
    pub(crate) fn new(code: u8) -> Self {
        Self(code)
    }

    #[inline]
    pub(crate) fn code(self) -> u8 {
        self.0
    }
}

impl Signedness {
    #[inline]
    pub(crate) fn extend(self, width: Width, value: u64) -> u64 {
        match (self, width) {
            (Self::Signed, Width::W32) => sign_extend32(value),
            (Self::Unsigned, Width::W32) => u64::from(low32(value)),
            (Self::Signed | Self::Unsigned, Width::X64) => value,
        }
    }
}

operand!(MultiplyAdd, 3, Add = 0, Sub = 1, NegAdd = 2, NegSub = 3);
operand!(Signal, 1, SignallingOnly = 0, AllNaNs = 1);
operand!(CompareWith, 1, Register = 0, Zero = 1);

operand!(Inexact, 1, Ignore = 0, Report = 1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Fixed {
    pub(crate) fraction: u32,
    pub(crate) mode: Rounding,
    pub(crate) sign: Signedness,
    pub(crate) width: u32,
}

#[derive(Clone, Copy)]
pub(crate) enum Form {
    Move,
    Immediate,
    ToGeneral,
    FromGeneral,
    InsertHigh,
    ExtractHigh,
    Unary,
    Binary,
    Fused,
    Compare,
    Conditional,
    Select,
    FromInt,
    ToInt,
}
operand!(Unary, 7, Abs = 0, Neg = 1, ToSingle = 2, ToDouble = 3, Sqrt = 6);
operand!(Binary, 3, Mul = 0, Div = 1, Add = 2, Sub = 3);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Move,
    Immediate(u64),
    FromGeneral,
    ToGeneral,
    InsertHigh,
    ExtractHigh,
    Unary(Unary),
    Binary(Binary),
    Fused(MultiplyAdd, Reg),
    Compare(CompareWith, Signal),
    Conditional(Cond, Nzcv, Signal),
    Select(Cond),
    FromInt(Signedness, u32),
    ToInt(Signedness, u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Scalar {
    pub(crate) rd: Reg,
    pub(crate) rn: Reg,
    pub(crate) rm: Reg,
    pub(crate) precision: Precision,
    pub(crate) width: Width,
    pub(crate) action: Action,
}

impl Action {
    fn conversion(word: u32, width: Width) -> Result<Self, &'static str> {
        let fixed = !bit(word, 21);
        let fraction = if fixed { 64 - field(word, 10, 6) } else { 0 };
        if fraction > width.bits() {
            return Err("fixed-point conversion (reserved scale)\0");
        }
        let op = byte(word, 16, 3);
        let sign = Signedness::new(op);
        match (byte(word, 19, 2), op) {
            (0, 2 | 3) => Ok(Self::FromInt(sign, fraction)),
            (3, 0 | 1) => Ok(Self::ToInt(sign, fraction)),
            (0, 6) if !fixed => Ok(Self::ToGeneral),
            (0, 7) if !fixed => Ok(Self::FromGeneral),
            _ if fixed => Err("fixed-point conversion (reserved rmode or opcode)\0"),
            _ => Err("fp<->int conversion (fcvtas/fcvtms/fmov top half/...)\0"),
        }
    }

    fn decode(word: u32, width: Width, precision: Precision) -> Result<Self, &'static str> {
        if !bit(word, 21) || word & 0xfc00 == 0 {
            return Self::conversion(word, width);
        }
        if word & 0x7c00 == 0x4000 {
            return Ok(match byte(word, 15, 6) {
                0 => Self::Move,
                1 => Self::Unary(Unary::Abs),
                2 => Self::Unary(Unary::Neg),
                3 => Self::Unary(Unary::Sqrt),
                4 => Self::Unary(Unary::ToSingle),
                5 => Self::Unary(Unary::ToDouble),
                _ => return Err("FP 1-source (fsqrt/frint*/fcvt half/...)\0"),
            });
        }
        let code = byte(word, 12, 4);
        let signal = Signal::new(byte(word, 4, 1));
        if word & 0x3c00 == 0x2000 {
            return Ok(Self::Compare(CompareWith::new(byte(word, 3, 1)), signal));
        }
        match byte(word, 10, 2) {
            1 => Ok(Self::Conditional(Cond::new(code), Nzcv::new(byte(word, 0, 4)), signal)),
            2 if code < 4 => Ok(Self::Binary(Binary::new(code))),
            2 => Err("FP 2-source (fmax/fmin/fnmul)\0"),
            3 => Ok(Self::Select(Cond::new(code))),
            _ if word & 0x1fe0 == 0x1000 => Ok(Self::Immediate(vfp_expand(u32::from(precision.code()), field(word, 13, 8)))),
            _ => Err("scalar FP (unclassified)\0"),
        }
    }

    fn store(self, i: &mut Insn) {
        (i.op, i.b, i.c, i.imm) = match self {
            Self::Move => (Op::FMOVR, 0, 0, 0),
            Self::FromGeneral => (Op::FMOV_FG, 0, 0, 0),
            Self::ToGeneral => (Op::FMOV_GF, 0, 0, 0),
            Self::InsertHigh => (Op::FMOV_TFG, 0, 0, 0),
            Self::ExtractHigh => (Op::FMOV_TGF, 0, 0, 0),
            Self::Immediate(value) => (Op::FMOVI, 0, 0, value.cast_signed()),
            Self::Unary(kind) => (Op::FUN, kind.code(), 0, 0),
            Self::Binary(kind) => (Op::FARITH, kind.code(), 0, 0),
            Self::Fused(kind, ra) => {
                i.ra = ra.number();
                (Op::FMADD, kind.code(), 0, 0)
            }
            Self::Compare(with, signal) => (Op::FCMP, with.code(), signal.code(), 0),
            Self::Conditional(cond, flags, signal) => (Op::FCCMP, cond.code(), flags.code(), i64::from(signal.code())),
            Self::Select(cond) => (Op::FCSEL, cond.code(), 0, 0),
            Self::FromInt(sign, fraction) => (Op::SCVTF, sign.code(), 0, i64::from(fraction)),
            Self::ToInt(sign, fraction) => (Op::FCVTZ, sign.code(), 0, i64::from(fraction)),
        };
    }

    #[inline(always)]
    fn of(op: Form, i: &Insn) -> Self {
        let imm = i.imm.cast_unsigned();
        match op {
            Form::FromGeneral => Self::FromGeneral,
            Form::ToGeneral => Self::ToGeneral,
            Form::InsertHigh => Self::InsertHigh,
            Form::ExtractHigh => Self::ExtractHigh,
            Form::Immediate => Self::Immediate(imm),
            Form::Unary => Self::Unary(Unary::new(i.b)),
            Form::Binary => Self::Binary(Binary::new(i.b)),
            Form::Fused => Self::Fused(MultiplyAdd::new(i.b), Reg::new(i.ra)),
            Form::Compare => Self::Compare(CompareWith::new(i.b), Signal::new(i.c)),
            Form::Conditional => Self::Conditional(Cond::new(i.b), Nzcv::new(i.c), Signal::new(low8(imm))),
            Form::Select => Self::Select(Cond::new(i.b)),
            Form::FromInt => Self::FromInt(Signedness::new(i.b), low32(imm)),
            Form::ToInt => Self::ToInt(Signedness::new(i.b), low32(imm)),
            Form::Move => Self::Move,
        }
    }
}

impl Scalar {
    fn decode(word: u32) -> Result<Self, &'static str> {
        let width = Width::new(byte(word, 31, 1));
        let precision = Precision::new(byte(word, 22, 1));
        let action = match word & 0x5f00_0000 {
            0x1f00_0000 if bit(word, 23) => return Err("FP 3-source (half precision)\0"),
            0x1f00_0000 => Self::fused(word),
            0x1e00_0000 if word & 0xfffe_fc00 == 0x9eae_0000 => {
                if bit(word, 16) {
                    Action::InsertHigh
                } else {
                    Action::ExtractHigh
                }
            }
            0x1e00_0000 if bit(word, 23) => return Err("scalar FP (half precision)\0"),
            0x1e00_0000 => Action::decode(word, width, precision)?,
            _ => return Err("unclassified encoding\0"),
        };
        Ok(Self { rd: Reg::new(byte(word, 0, 5)), rn: Reg::new(byte(word, 5, 5)), rm: Reg::new(byte(word, 16, 5)), width, precision, action })
    }

    fn fused(word: u32) -> Action {
        Action::Fused(MultiplyAdd::new(byte(word, 21, 1) << 1 | byte(word, 15, 1)), Reg::new(byte(word, 10, 5)))
    }

    fn store(self) -> Insn {
        let mut i =
            Insn { rd: self.rd.number(), rn: self.rn.number(), rm: self.rm.number(), sf: self.width.code(), a: self.precision.code(), ..EMPTY };
        self.action.store(&mut i);
        i
    }

    #[inline(always)]
    pub(crate) fn of(op: Form, i: &Insn) -> Self {
        Self {
            rd: Reg::new(i.rd),
            rn: Reg::new(i.rn),
            rm: Reg::new(i.rm),
            width: Width::new(i.sf),
            precision: Precision::new(i.a),
            action: Action::of(op, i),
        }
    }

    #[inline(always)]
    fn compare(self, st: &mut CpuState, with: CompareWith, signal: Signal) {
        let mut fl = st.fpcr & FPCR_BITS;
        let a = st.v_pair(self.rn).0;
        let b = if with == CompareWith::Zero { 0 } else { st.v_pair(self.rm).0 };
        let flags = match self.precision {
            Precision::Single => compare_flags::<false>(a & M32, b & M32, signal, &mut fl),
            Precision::Double => compare_flags::<true>(a, b, signal, &mut fl),
        };
        fp_done(st, st.fpsr | fl);
        set_nzcv(st, flags);
    }

    #[inline(always)]
    fn calculate<const D: bool>(self, st: &mut CpuState) {
        let Self { rd, rn, rm, width, action, .. } = self;
        let mut fl = st.fpcr & FPCR_BITS;
        let mask = if D { u64::MAX } else { M32 };
        let read = |reg| st.v_pair(reg).0 & mask;
        let result = match action {
            Action::Move => return st.set_v_pair(rd, (read(rn), 0)),
            Action::Select(cond) => return st.set_v_pair(rd, (read(if cond.holds(st.pstate) { rn } else { rm }), 0)),
            Action::Immediate(value) => return st.set_v_pair(rd, (value, 0)),
            Action::FromGeneral => return st.set_v_pair(rd, (width.truncate(st.x_or_zero(rn)), 0)),
            Action::ToGeneral => return st.set_x_or_zero(rd, width.truncate(st.v_pair(rn).0)),
            Action::InsertHigh => return st.set_v_pair(rd, (st.v_pair(rd).0, st.x_or_zero(rn))),
            Action::ExtractHigh => return st.set_x_or_zero(rd, st.v_pair(rn).1),
            Action::Compare(with, signal) => return self.compare(st, with, signal),
            Action::Conditional(cond, flags, signal) => {
                if cond.holds(st.pstate) {
                    return self.compare(st, CompareWith::Register, signal);
                }
                return st.set_flags(flags);
            }
            Action::Unary(kind) => kind.apply::<D>(st.v_pair(rn).0, &mut fl),
            Action::Binary(kind) => arith::<D>(kind.code(), read(rn), read(rm), &mut fl),
            Action::Fused(kind, ra) => madd::<D>(kind.code(), read(rn), read(rm), read(ra), &mut fl),
            Action::FromInt(sign, fraction) => from_integer::<D>(sign.extend(width, st.x_or_zero(rn)), sign, fraction.cast_signed(), &mut fl),
            Action::ToInt(sign, fraction) => {
                let r = integer::<D>(read(rn), Fixed { fraction, mode: Rounding::ZERO, sign, width: width.bits() }, &mut fl);
                st.set_x_or_zero(rd, r);
                return fp_done(st, st.fpsr | fl);
            }
        };
        st.set_v_pair(rd, (result, 0));
        fp_done(st, st.fpsr | fl);
    }

    #[inline(always)]
    fn execute(self, st: &mut CpuState) {
        match self.precision {
            Precision::Single => self.calculate::<false>(st),
            Precision::Double => self.calculate::<true>(st),
        }
    }
}

impl Unary {
    #[inline(always)]
    fn apply<const D: bool>(self, bits: u64, fl: &mut u32) -> u64 {
        let u = if D { bits } else { bits & M32 };
        match self {
            Self::Abs => u & !sign::<D>(),
            Self::Neg => u ^ sign::<D>(),
            Self::Sqrt => sqrt::<D>(u, fl),
            Self::ToSingle => cvt_d2s(bits, fl),
            Self::ToDouble => cvt_s2d(bits & M32, fl),
        }
    }
}

pub(crate) fn decode(word: u32) -> Result<Insn, &'static str> {
    Scalar::decode(word).map(Scalar::store)
}

#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
pub(crate) fn execute(op: Form, i: &Insn, st: &mut CpuState) -> Flow {
    Scalar::of(op, i).execute(st);
    Flow::Next
}

#[test]
fn scalar_forms() -> Result<(), &'static str> {
    for (word, form) in [
        (0x1e20_43ff, Form::Move),
        (0x1e6e_1000, Form::Immediate),
        (0x1e26_0020, Form::ToGeneral),
        (0x1e27_0020, Form::FromGeneral),
        (0x9eaf_0020, Form::InsertHigh),
        (0x9eae_0020, Form::ExtractHigh),
        (0x1e21_c020, Form::Unary),
        (0x1e22_1820, Form::Binary),
        (0x1f22_fc3f, Form::Fused),
        (0x1e20_2038, Form::Compare),
        (0x1e22_e435, Form::Conditional),
        (0x1e22_0c20, Form::Select),
        (0x9e43_e020, Form::FromInt),
        (0x1e38_0020, Form::ToInt),
    ] {
        let x = Scalar::decode(word)?;
        let i = x.store();
        assert_eq!(Scalar::of(form, &i), x);
    }
    Ok(())
}

#[test]
fn fmov_high_direction() -> Result<(), crate::Error> {
    use crate::{Engine, Event, Prot, RunFlags, YieldReason};
    let engine = Engine::new()?;
    let pc = 0x10000;
    engine.map(pc, 4096, Prot::R | Prot::X)?;
    engine.write(pc, &0x9eae_0020u32.to_le_bytes())?;
    let mut cpu = engine.new_cpu()?;
    let st = cpu.state();
    st.pc = pc;
    st.x[0] = 13;
    st.set_v_pair(Reg::new(1), (11, 17));
    assert!(matches!(cpu.run(1, RunFlags::EXACT)?, Event::Yield(YieldReason::Budget)));
    assert_eq!(cpu.state().x[0], 17);
    assert_eq!(cpu.state().v_pair(Reg::new(1)), (11, 17));
    Ok(())
}

#[test]
fn move_register_31() -> Result<(), &'static str> {
    let engine = crate::Engine::new().map_err(|_| "engine")?;
    let mut cpu = engine.new_cpu().map_err(|_| "cpu")?;
    let st = cpu.state();
    let last = Reg::new(31);
    st.set_x_or_sp(last, 0x1234);
    st.set_v_pair(last, (13, 17));
    Scalar::decode(0x9eae_03ff)?.execute(st);
    Scalar::decode(0x9eaf_03ff)?.execute(st);
    assert_eq!(st.v_pair(last), (13, 0));
    assert_eq!(st.x_or_sp(last), 0x1234);
    Scalar::decode(0x9e66_03e0)?.execute(st);
    assert_eq!(st.x_or_zero(Reg::new(0)), 13);
    Scalar::decode(0x9e67_03ff)?.execute(st);
    assert_eq!(st.v_pair(last), (0, 0));
    Ok(())
}

#[test]
fn scalar_register_31() -> Result<(), crate::Error> {
    use crate::state::FPSR_IXC;
    use crate::{Engine, Event, Prot, RunFlags};
    let s = 0x3fc0_0000;
    for (word, input, out, nzcv, fpsr) in [
        (0x1f1f_7fffu32, s, 0x4070_0000, 3, 0),
        (0x1fdf_7fff, 0x3e00, 0x4380, 3, 0),
        (0x1e20_03ff, s, s, 3, FPSR_IXC),
        (0x1ee0_03ff, 0x3e00, 0x3e00, 3, FPSR_IXC),
        (0x1e24_43ff, s, 0x4000_0000, 3, 0),
        (0x1e3f_4bff, s, s, 3, 0),
        (0x1e3f_23f0, s, s, 6, 0),
        (0x1e3f_07f5, 0x7f80_0001, 0x7f80_0001, 5, 0),
    ] {
        let engine = Engine::new()?;
        let pc = 0x10000;
        engine.map(pc, 4096, Prot::R | Prot::X)?;
        engine.write(pc, &word.to_le_bytes())?;
        engine.write(pc + 4, &0xd400_0001u32.to_le_bytes())?;
        let mut cpu = engine.new_cpu()?;
        let st = cpu.state();
        let last = Reg::new(31);
        st.pc = pc;
        st.pstate = 0x3000_0000;
        st.set_x_or_sp(last, 0x100);
        st.set_v_pair(last, (input, 0));
        assert!(matches!(cpu.run(0, RunFlags::NONE)?, Event::Syscall { .. }));
        let st = cpu.state();
        assert_eq!((st.v_pair(last), st.x_or_sp(last), st.pstate >> 28, st.fpsr), ((out, 0), 0x100, nzcv, fpsr), "{word:#x}");
    }
    Ok(())
}
