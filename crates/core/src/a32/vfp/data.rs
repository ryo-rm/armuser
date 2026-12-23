use super::{Reg, State, Stop, Word};
use crate::{
    classes::{fp_minmax, frint},
    fp, half,
    state::{FPCR_RMODE, FPSR_IOC, FPSR_IXC},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Operation {
    Arithmetic(u8),
    NegMul,
    Accumulate { negative: bool, subtract: bool },
    Fused(u8),
    Select(u8),
    Number(u8),
    Move,
    Immediate(u64),
    Abs,
    Neg,
    Sqrt,
    Compare { signal: bool, zero: bool },
    Round { mode: u8, exact: bool },
    Precision,
    Half { narrow: bool, top: bool },
    FromInt { unsigned: bool },
    FromFixed { unsigned: bool, width: u8, fraction: u8 },
    ToInt { unsigned: bool, width: u8, fraction: u8, mode: u8 },
    // VMOVX and VINS move the upper or the lower half of a single register.
    HalfMove { insert: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Data {
    op: Operation,
    double: bool,
    half: bool,
    dst: Reg,
    n: Reg,
    m: Reg,
}

impl Data {
    pub(super) fn decode(w: Word) -> Option<Result<Self, Stop>> {
        use Operation::*;
        let half = w.reg(8) == 9;
        let double = !half && w.bit(8);
        let ext = w.0 >> 28 == 15;
        let major = w.reg(20) & 11;
        let minor = w.reg(16);
        let b6 = w.bit(6);
        let b7 = w.bit(7);
        let d = |dbl| Reg::field(w, 12, 22, dbl);
        let src = |dbl| Reg::field(w, 0, 5, dbl);
        let (mut dst, mut m) = (d(double), src(double));
        let n = Reg::field(w, 16, 7, double);
        let mode = [fp::TIE_AWAY, fp::TIE_EVEN, fp::UP, fp::DOWN][usize::from(minor & 3)];
        let op = match (ext, major, b6) {
            (true, 0..=3, false) => Select([0, 6, 10, 12][usize::from(major & 3)]),
            (true, 8, _) => Number(2 + u8::from(b6)),
            (true, 11, true) if (8..12).contains(&minor) && !b7 => Round { mode, exact: false },
            (true, 11, true) if minor >= 12 => {
                dst = d(false);
                ToInt { unsigned: !b7, width: 32, fraction: 0, mode }
            }
            (true, 11, true) if minor == 0 && !half && !double && !w.bit(4) => {
                dst = d(false);
                m = src(false);
                HalfMove { insert: b7 }
            }
            (true, _, _) => return None,
            (false, 0 | 1, _) => Accumulate { negative: major == 1, subtract: b6 },
            (false, 2, true) => NegMul,
            (false, 2, false) => Arithmetic(0),
            (false, 3, _) => Arithmetic(2 + u8::from(b6)),
            (false, 8, false) => Arithmetic(1),
            (false, 9, _) => Fused(if b6 { 2 } else { 3 }),
            (false, 10, _) => Fused(u8::from(b6)),
            // The hardware ignores bits 7 and 5 of the half-precision constant.
            (false, 11, false) if half => {
                let imm = u32::from(minor << 4 | w.reg(0));
                let b6 = imm >> 6 & 1;
                Immediate(u64::from((imm >> 7) << 15 | (b6 ^ 1) << 14 | (b6 * 3) << 12 | (imm & 0x3f) << 6))
            }
            (false, 11, false) if w.0 & 0xf0 == 0 => Immediate(crate::decode::vfp_expand(u32::from(double), u32::from(minor << 4 | w.reg(0)))),
            (false, 11, true) => match minor {
                0 => {
                    if b7 {
                        Abs
                    } else {
                        Move
                    }
                }
                1 => {
                    if b7 {
                        Sqrt
                    } else {
                        Neg
                    }
                }
                2 | 3 => {
                    if minor == 3 {
                        dst = d(false);
                    } else {
                        m = src(false);
                    }
                    Half { narrow: minor == 3, top: b7 }
                }
                4 | 5 if minor == 4 || half || w.0 & 47 == 0 => Compare { signal: b7, zero: minor == 5 },
                6 => Round { mode: if b7 { fp::TOWARD_ZERO } else { fp::CURRENT }, exact: false },
                7 if !b7 => Round { mode: fp::CURRENT, exact: true },
                7 => {
                    dst = d(!double);
                    Precision
                }
                8 => {
                    m = src(false);
                    FromInt { unsigned: !b7 }
                }
                12 | 13 => {
                    dst = d(false);
                    ToInt { unsigned: minor == 12, width: 32, fraction: 0, mode: if b7 { fp::TOWARD_ZERO } else { fp::CURRENT } }
                }
                10 | 11 | 14 | 15 => {
                    let width: u8 = if b7 { 32 } else { 16 };
                    let imm = w.reg(0) * 2 + u8::from(w.bit(5));
                    let Some(fraction) = width.checked_sub(imm) else {
                        return Some(Err(Stop::Unpredictable));
                    };
                    let unsigned = minor & 1 != 0;
                    m = dst;
                    if minor < 12 {
                        FromFixed { unsigned, width, fraction }
                    } else {
                        ToInt { unsigned, width, fraction, mode: fp::TOWARD_ZERO }
                    }
                }
                _ => return None,
            },
            _ => return None,
        };
        // Half precision has no register move, no conversion to another width and no root of a register pair.
        if half && matches!(op, Move | Precision | Half { .. }) {
            return None;
        }
        Some(Ok(Self { op, double, half: half || matches!(op, HalfMove { .. }), dst, n, m }))
    }

    pub(super) fn half(self) -> bool {
        self.half
    }

    pub(super) fn execute(self, s: &mut State) {
        if self.half {
            self.run_half(s)
        } else if self.double {
            self.run::<true>(s)
        } else {
            self.run::<false>(s)
        }
    }

    fn run<const D: bool>(self, s: &mut State) {
        use Operation::*;
        let (a, n, m) = (self.dst.read(s), self.n.read(s), self.m.read(s));
        let mut fl = s.fpscr;
        let sign = fp::sign::<D>();
        let result = match self.op {
            Arithmetic(op) => fp::arith::<D>(op, n, m, &mut fl),
            NegMul => fp::arith::<D>(0, n, m, &mut fl) ^ sign,
            Accumulate { negative, subtract } => {
                let product = fp::arith::<D>(0, n, m, &mut fl);
                fp::arith::<D>(2, if negative { a ^ sign } else { a }, if subtract { product ^ sign } else { product }, &mut fl)
            }
            Fused(kind) => fp::madd::<D>(kind, n, m, a, &mut fl),
            Number(kind) => fp_minmax::pick::<D>(kind, n, m, &mut fl),
            Select(cond) => {
                if s.condition(cond) {
                    n
                } else {
                    m
                }
            }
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
            Precision => {
                if D {
                    fp::cvt_d2s(m, &mut fl)
                } else {
                    fp::cvt_s2d(m, &mut fl)
                }
            }
            Half { narrow, top } => {
                let shift = u32::from(top) * 16;
                if narrow {
                    let h = if D { half::from_double(m, &mut fl) } else { half::from_single(m as u32, &mut fl) };
                    a & !(0xffff << shift) | u64::from(h) << shift
                } else {
                    let h = (m >> shift) as u16;
                    if D {
                        half::to_double(h, &mut fl)
                    } else {
                        u64::from(half::to_single(h, &mut fl))
                    }
                }
            }
            FromInt { unsigned } => fp::from_int(m, false, unsigned, D, 0, &mut fl),
            FromFixed { unsigned, width, fraction } => {
                let value = if width == 32 {
                    m
                } else if unsigned {
                    m & 65535
                } else {
                    m as i16 as i64 as u64
                };
                // The VFP fixed-point encoding always rounds to nearest, ties to even.
                fl &= !FPCR_RMODE;
                let result = fp::from_int(value, false, unsigned, D, i32::from(fraction), &mut fl);
                fl |= s.fpscr & FPCR_RMODE;
                result
            }
            HalfMove { .. } => return,
            ToInt { unsigned, width, fraction, mode } => {
                let saved = fl;
                let raw = fp::to_fixed::<D>(m, i32::from(fraction), mode, false, unsigned, &mut fl);
                let v = if unsigned { raw as i64 } else { i64::from(raw as i32) };
                let bounded = if width == 32 {
                    v
                } else if unsigned {
                    v.clamp(0, 65535)
                } else {
                    v.clamp(-32768, 32767)
                };
                if v != bounded {
                    fl = fl & !FPSR_IXC | (saved & FPSR_IXC) | FPSR_IOC;
                }
                bounded as u64
            }
        };
        self.dst.write(s, result);
        s.fpscr = fl;
    }
}

impl Data {
    // Half precision keeps its value in the low half of a single register and clears the upper half.
    fn run_half(self, s: &mut State) {
        use Operation::*;
        let low = |r: Reg| r.read(s) as u16;
        let (a, n, m) = (low(self.dst), low(self.n), low(self.m));
        let mut fl = s.fpscr;
        let sign = half::SIGN;
        let result = match self.op {
            Arithmetic(0) => half::mul(n, m, &mut fl),
            Arithmetic(1) => half::div(n, m, &mut fl),
            Arithmetic(2) => half::add(n, m, &mut fl),
            Arithmetic(_) => half::sub(n, m, &mut fl),
            NegMul => half::mul(n, m, &mut fl) ^ sign,
            Accumulate { negative, subtract } => {
                let product = half::mul(n, m, &mut fl);
                half::add(if negative { a ^ sign } else { a }, if subtract { product ^ sign } else { product }, &mut fl)
            }
            Fused(kind) => half::mul_add(if kind >= 2 { a ^ sign } else { a }, if kind == 1 || kind == 2 { n ^ sign } else { n }, m, &mut fl),
            Number(kind) => half::max_min(kind, n, m, &mut fl),
            Select(cond) => {
                if s.condition(cond) {
                    n
                } else {
                    m
                }
            }
            Immediate(bits) => bits as u16,
            Neg => m ^ sign,
            Abs => m & !sign,
            Sqrt => half::sqrt(m, &mut fl),
            Compare { signal, zero } => {
                let flags = half::compare(a, if zero { 0 } else { m }, signal, &mut fl);
                s.fpscr = fl & 0x0fff_ffff | flags;
                return;
            }
            Round { mode, exact } => half::round_int(m, mode, exact, &mut fl),
            FromInt { unsigned } => {
                let value = self.m.read(s) as u32;
                half::from_fixed(if unsigned { u64::from(value) } else { value as i32 as i64 as u64 }, 0, unsigned, &mut fl)
            }
            FromFixed { unsigned, width, fraction } => {
                let raw = self.dst.read(s) as u32;
                let value = match (width, unsigned) {
                    (32, true) => u64::from(raw),
                    (32, false) => raw as i32 as i64 as u64,
                    (_, true) => u64::from(raw & 0xffff),
                    (_, false) => raw as u16 as i16 as i64 as u64,
                };
                fl &= !FPCR_RMODE;
                let result = half::from_fixed(value, u32::from(fraction), unsigned, &mut fl);
                fl |= s.fpscr & FPCR_RMODE;
                result
            }
            ToInt { unsigned, width, fraction, mode } => {
                let raw = half::to_fixed(m, u32::from(fraction), fp::mode_of(mode, fl), unsigned, u32::from(width), &mut fl);
                let extended = match (width, unsigned) {
                    (16, false) => raw as u16 as i16 as i32 as u32,
                    _ => raw as u32,
                };
                self.dst.write(s, u64::from(extended));
                s.fpscr = fl;
                return;
            }
            HalfMove { insert } => {
                let (source, old) = (self.m.read(s) as u32, self.dst.read(s) as u32);
                let value = if insert { old & 0xffff | source << 16 } else { source >> 16 };
                self.dst.write(s, u64::from(value));
                return;
            }
            Move | Precision | Half { .. } => return,
        };
        self.dst.write(s, u64::from(result));
        s.fpscr = fl;
    }
}
