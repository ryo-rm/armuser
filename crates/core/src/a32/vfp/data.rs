//! Scalar operations select a precision and register bank independently.
//! A conversion can read and write different banks, including halves of S registers.
#![forbid(unsafe_code)]
use super::{Bank, Reg, State, Stop, Word};
use crate::{
    bits::{low16, low32, sign_extend16, sign_extend32, Cond},
    classes::{fp_minmax, frint},
    fp::{
        self,
        scalar::{Binary, MultiplyAdd},
        Format,
    },
    half,
    state::{FPCR_RMODE, FPSR_IOC, FPSR_IXC},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Operation {
    Arithmetic(Binary),
    NegMul,
    Accumulate { negative: bool, subtract: bool },
    Fused(MultiplyAdd),
    Select(Cond),
    Number(u8),
    Move,
    Immediate(u64),
    Abs,
    Neg,
    Sqrt,
    Compare { signal: bool, zero: bool },
    Round { mode: u8, exact: bool },
    Precision,
    Half(HalfConversion),
    FromInt { unsigned: bool },
    FromFixed(Fixed),
    ToInt(Fixed, u8),
    // VMOVX and VINS move the upper or the lower half of a single register.
    HalfMove { insert: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Data {
    op: Operation,
    format: Format,
    dst: Reg,
    n: Reg,
    m: Reg,
}

impl Data {
    pub(super) fn decode(w: Word) -> Option<Result<Self, Stop>> {
        let bank = Bank::decode(w);
        let mut data = Self {
            op: Operation::Move,
            format: match w.reg(8) {
                9 => Format::Half,
                11 => Format::Double,
                _ => Format::Single,
            },
            dst: Reg::field(w, 12, 22, bank),
            n: Reg::field(w, 16, 7, bank),
            m: Reg::field(w, 0, 5, bank),
        };
        data.op = match data.operation(w)? {
            Ok(op) => op,
            Err(stop) => return Some(Err(stop)),
        };
        // Half precision has no register move or conversion to another width.
        if data.half() && matches!(data.op, Operation::Move | Operation::Precision | Operation::Half(_)) {
            return None;
        }
        if matches!(data.op, Operation::HalfMove { .. }) {
            data.format = Format::Half;
        }
        Some(Ok(data))
    }

    fn operation(&mut self, w: Word) -> Option<Result<Operation, Stop>> {
        use Operation::*;
        let major = w.reg(20) & 11;
        let b6 = w.bit(6);
        if w.reg(28) == 15 {
            return self.extension(w, major).map(Ok);
        }
        Some(Ok(match (major, b6) {
            (0 | 1, _) => Accumulate { negative: major == 1, subtract: b6 },
            (2, true) => NegMul,
            (2, false) => Arithmetic(Binary::Mul),
            (3, _) => Arithmetic(if b6 { Binary::Sub } else { Binary::Add }),
            (8, false) => Arithmetic(Binary::Div),
            (9, _) => Fused(if b6 { MultiplyAdd::NegAdd } else { MultiplyAdd::NegSub }),
            (10, _) => Fused(if b6 { MultiplyAdd::Sub } else { MultiplyAdd::Add }),
            (11, false) => {
                let imm = u32::from(w.reg(16) << 4 | w.reg(0));
                if self.half() {
                    // The half-precision constant ignores instruction bits 7 and 5.
                    let bit = imm >> 6 & 1;
                    Immediate(u64::from((imm >> 7) << 15 | (bit ^ 1) << 14 | (bit * 3) << 12 | (imm & 0x3f) << 6))
                } else if w.0 & 0xf0 == 0 {
                    Immediate(crate::bits::vfp_expand(u32::from(self.dst.double), imm))
                } else {
                    return None;
                }
            }
            (11, true) => return self.unary(w),
            _ => return None,
        }))
    }

    fn extension(&mut self, w: Word, major: u8) -> Option<Operation> {
        use Operation::*;
        let minor = w.reg(16);
        let mode = match minor & 3 {
            0 => fp::TIE_AWAY,
            1 => fp::TIE_EVEN,
            2 => fp::UP,
            _ => fp::DOWN,
        };
        let b7 = w.bit(7);
        Some(match (major, w.bit(6)) {
            (0..=3, false) => Select(match major {
                0 => Cond::Eq,
                1 => Cond::Vs,
                2 => Cond::Ge,
                _ => Cond::Gt,
            }),
            (8, b6) => Number(2 + u8::from(b6)),
            (11, true) if (8..12).contains(&minor) && !b7 => Round { mode, exact: false },
            (11, true) if minor >= 12 => {
                self.dst = Reg::field(w, 12, 22, Bank::Single);
                ToInt(Fixed { unsigned: !b7, width: 32, fraction: 0 }, mode)
            }
            (11, true) if minor == 0 && self.format == Format::Single && !w.bit(4) => HalfMove { insert: b7 },
            _ => return None,
        })
    }

    fn unary(&mut self, w: Word) -> Option<Result<Operation, Stop>> {
        use Operation::*;
        let minor = w.reg(16);
        let b7 = w.bit(7);
        Some(Ok(match minor {
            0 if b7 => Abs,
            0 => Move,
            1 if b7 => Sqrt,
            1 => Neg,
            2 | 3 => {
                if minor == 3 {
                    self.dst = Reg::field(w, 12, 22, Bank::Single);
                } else {
                    self.m = Reg::field(w, 0, 5, Bank::Single);
                }
                Half(HalfConversion { narrow: minor == 3, top: b7 })
            }
            4 | 5 if minor == 4 || self.half() || w.0 & 47 == 0 => Compare { signal: b7, zero: minor == 5 },
            6 => Round { mode: if b7 { fp::TOWARD_ZERO } else { fp::CURRENT }, exact: false },
            7 if !b7 => Round { mode: fp::CURRENT, exact: true },
            7 => {
                self.dst = Reg::field(w, 12, 22, Bank::decode(w).other());
                Precision
            }
            8 => {
                self.m = Reg::field(w, 0, 5, Bank::Single);
                FromInt { unsigned: !b7 }
            }
            12 | 13 => {
                self.dst = Reg::field(w, 12, 22, Bank::Single);
                ToInt(Fixed { unsigned: minor == 12, width: 32, fraction: 0 }, if b7 { fp::TOWARD_ZERO } else { fp::CURRENT })
            }
            10 | 11 | 14 | 15 => {
                self.m = self.dst;
                return Some(Self::fixed(w, minor));
            }
            _ => return None,
        }))
    }

    fn fixed(w: Word, minor: u8) -> Result<Operation, Stop> {
        let width: u8 = if w.bit(7) { 32 } else { 16 };
        let imm = w.reg(0) * 2 + u8::from(w.bit(5));
        let fraction = width.checked_sub(imm).ok_or(Stop::Unpredictable)?;
        let unsigned = minor & 1 != 0;
        Ok(if minor < 12 {
            Operation::FromFixed(Fixed { unsigned, width, fraction })
        } else {
            Operation::ToInt(Fixed { unsigned, width, fraction }, fp::TOWARD_ZERO)
        })
    }

    pub(super) fn half(self) -> bool {
        self.format == Format::Half
    }

    #[cfg_attr(not(target_family = "wasm"), inline(always))]
    pub(super) fn execute(&self, s: &mut State) {
        match self.format {
            Format::Half => self.run_half(s),
            Format::Single => self.run::<false>(s),
            Format::Double => self.run::<true>(s),
        }
    }

    #[inline(always)]
    fn run<const D: bool>(&self, s: &mut State) {
        use Operation::*;
        // Conversions can change the banks of the destination and M. N always uses the operation's precision.
        let n = Reg { double: D, ..self.n }.read(s);
        let (a, m) = (self.dst.read(s), self.m.read(s));
        let mut fl = s.fpscr;
        let sign = fp::sign::<D>();
        let result = match self.op {
            Arithmetic(op) => fp::arith::<D>(op.code(), n, m, &mut fl),
            NegMul => fp::arith::<D>(Binary::Mul.code(), n, m, &mut fl) ^ sign,
            Accumulate { negative, subtract } => {
                let product = fp::arith::<D>(Binary::Mul.code(), n, m, &mut fl);
                fp::arith::<D>(Binary::Add.code(), if negative { a ^ sign } else { a }, if subtract { product ^ sign } else { product }, &mut fl)
            }
            Fused(kind) => fp::madd::<D>(kind.code(), n, m, a, &mut fl),
            Number(kind) => fp_minmax::pick::<D>(kind, n, m, &mut fl),
            Select(cond) => select(cond, s, n, m),
            Move => m,
            Immediate(bits) => bits,
            Neg => m ^ sign,
            Abs => m & !sign,
            Sqrt => fp::sqrt::<D>(m, &mut fl),
            Compare { signal, zero } => {
                let flags = fp::cmp_flags::<D>(a, if zero { 0 } else { m }, signal, &mut fl);
                s.fpscr = fl & 0x0fff_ffff | flags;
                return;
            }
            Round { mode, exact } => frint::frint::<D>(m, mode, exact, 0, &mut fl),
            HalfMove { .. } => return,
            Precision if D => fp::cvt_d2s(m, &mut fl),
            Precision => fp::cvt_s2d(m, &mut fl),
            Half(conv) => conv.run::<D>(a, m, &mut fl),
            FromInt { unsigned } => fp::from_int(m, false, unsigned, D, 0, &mut fl),
            FromFixed(fixed) => fixed.float::<D>(m, &mut fl),
            ToInt(fixed, mode) => fixed.integer::<D>(m, mode, &mut fl),
        };
        self.dst.write(s, result);
        s.fpscr = fl;
    }
}

impl Data {
    // Half precision keeps its value in the low half of a single register and clears the upper half.
    fn run_half(&self, s: &mut State) {
        use Operation::*;
        let low = |r: Reg| low16(Reg { double: false, ..r }.read(s));
        let (a, n, m) = (low(self.dst), low(self.n), low(self.m));
        let mut fl = s.fpscr;
        let result = match self.op {
            Arithmetic(op) => half_arithmetic(op, n, m, &mut fl),
            NegMul => half::mul(n, m, &mut fl) ^ half::SIGN,
            Accumulate { negative, subtract } => {
                let product = half::mul(n, m, &mut fl);
                half::add(if negative { a ^ half::SIGN } else { a }, if subtract { product ^ half::SIGN } else { product }, &mut fl)
            }
            Fused(kind) => half_fused(kind, [a, n, m], &mut fl),
            Number(kind) => half::max_min(kind, n, m, &mut fl),
            Select(cond) => select(cond, s, n, m),
            Immediate(bits) => low16(bits),
            Neg => m ^ half::SIGN,
            Abs => m & !half::SIGN,
            Sqrt => half::sqrt(m, &mut fl),
            Compare { signal, zero } => {
                let flags = half::compare(a, if zero { 0 } else { m }, signal, &mut fl);
                s.fpscr = fl & 0x0fff_ffff | flags;
                return;
            }
            Round { mode, exact } => half::round_int(m, mode, exact, &mut fl),
            FromInt { unsigned } => half::from_fixed(Fixed { unsigned, width: 32, fraction: 0 }.extend(self.m.read(s)), 0, unsigned, &mut fl),
            FromFixed(fixed) => fixed.half(self.dst.read(s), &mut fl),
            ToInt(fixed, mode) => {
                let value = fixed.half_integer(m, mode, &mut s.fpscr);
                self.dst.write(s, value);
                return;
            }
            HalfMove { insert } => {
                let source = self.m.read(s);
                self.dst.write(s, if insert { u64::from(a) | source << 16 } else { source >> 16 });
                return;
            }
            Move | Precision | Half(_) => return,
        };
        self.dst.write(s, u64::from(result));
        s.fpscr = fl;
    }
}

fn select<T>(cond: Cond, s: &State, n: T, m: T) -> T {
    if cond.holds(s.apsr) {
        n
    } else {
        m
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct HalfConversion {
    narrow: bool,
    top: bool,
}

impl HalfConversion {
    fn run<const D: bool>(&self, a: u64, m: u64, fl: &mut u32) -> u64 {
        let shift = u32::from(self.top) * 16;
        if self.narrow {
            let h = if D { half::from_double(m, fl) } else { half::from_single(low32(m), fl) };
            a & !(0xffff << shift) | u64::from(h) << shift
        } else {
            let h = low16(m >> shift);
            if D {
                half::to_double(h, fl)
            } else {
                u64::from(half::to_single(h, fl))
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Fixed {
    unsigned: bool,
    width: u8,
    fraction: u8,
}

impl Fixed {
    fn extend(self, raw: u64) -> u64 {
        match (self.width, self.unsigned) {
            (32, true) => u64::from(low32(raw)),
            (32, false) => sign_extend32(raw),
            (_, true) => u64::from(low16(raw)),
            (_, false) => sign_extend16(raw),
        }
    }
    // VFP fixed-point conversions to float always round to nearest, ties to even.
    fn float<const D: bool>(self, m: u64, fl: &mut u32) -> u64 {
        let rounding = *fl & FPCR_RMODE;
        *fl &= !FPCR_RMODE;
        let result = fp::from_int(self.extend(m), false, self.unsigned, D, i32::from(self.fraction), fl);
        *fl |= rounding;
        result
    }
    fn half(self, m: u64, fl: &mut u32) -> u16 {
        let rounding = *fl & FPCR_RMODE;
        *fl &= !FPCR_RMODE;
        let result = half::from_fixed(self.extend(m), u32::from(self.fraction), self.unsigned, fl);
        *fl |= rounding;
        result
    }
    fn half_integer(self, m: u16, mode: u8, fl: &mut u32) -> u64 {
        let raw = half::to_fixed(m, u32::from(self.fraction), fp::mode_of(mode, *fl), self.unsigned, u32::from(self.width), fl);
        self.extend(raw)
    }
    fn integer<const D: bool>(self, m: u64, mode: u8, fl: &mut u32) -> u64 {
        let saved = *fl;
        let raw = fp::to_fixed::<D>(m, i32::from(self.fraction), mode, false, self.unsigned, fl);
        let v = if self.unsigned { raw.cast_signed() } else { i64::from(low32(raw).cast_signed()) };
        let bounded = match (self.width, self.unsigned) {
            (32, _) => v,
            (_, true) => v.clamp(0, 65535),
            (_, false) => v.clamp(-32768, 32767),
        };
        if v != bounded {
            *fl = *fl & !FPSR_IXC | saved & FPSR_IXC | FPSR_IOC;
        }
        bounded.cast_unsigned()
    }
}

fn half_arithmetic(op: Binary, n: u16, m: u16, fl: &mut u32) -> u16 {
    match op {
        Binary::Mul => half::mul(n, m, fl),
        Binary::Div => half::div(n, m, fl),
        Binary::Add => half::add(n, m, fl),
        Binary::Sub => half::sub(n, m, fl),
    }
}

fn half_fused(kind: MultiplyAdd, [a, n, m]: [u16; 3], fl: &mut u32) -> u16 {
    let (neg_n, neg_a) = fp::madd_negations(kind.code());
    let acc = if neg_a { a ^ half::SIGN } else { a };
    let x = if neg_n { n ^ half::SIGN } else { n };
    half::mul_add(acc, x, m, fl)
}
