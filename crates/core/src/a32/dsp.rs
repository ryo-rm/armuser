#![forbid(unsafe_code)]

// Integer DSP operations shared by ARM and Thumb. For a long product rd
// is the high destination and ra is the low destination.
use super::{
    classes::{Flow, Word},
    Mem, State, Stop,
};
use crate::bits::{byte, high32, low16, low32, ones, sign_extend, Shift, Width};
use crate::int::binary::Sign;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Dsp {
    rd: u8,
    x: u8,
    y: u8,
    ra: u8,
    kind: Kind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Parallel { op: Lanes, mode: Mode },
    Select,
    Pack { top: bool, shift: u8 },
    Sat { unsigned: bool, bits: u8, pair: bool, right: bool, shift: u8 },
    Q { double: bool, sub: bool },
    Half { top_x: bool, top_y: bool, long: bool },
    WordHalf { top: bool },
    Dual { exchange: bool, sub: bool, long: bool },
    High { round: bool, sub: bool },
    Distance,
}
use Kind::*;

impl Dsp {
    fn checked((rd, x, y, ra): (u8, u8, u8, u8), kind: Kind) -> Result<Self, Stop> {
        if [rd, x, y].contains(&15)
            || matches!(kind, Half { long: true, .. } | Dual { long: true, .. }) && (ra == 15 || ra == rd)
            || matches!(kind, High { sub: true, .. }) && ra == 15
        {
            return Err(Stop::Unpredictable);
        }
        Ok(Self { rd, x, y, ra, kind })
    }
    pub(super) fn decode(w: Word) -> Option<Result<Self, Stop>> {
        let b = w.0 & 0x0fff_ffff;
        let (n, d, m) = (w.reg(16), w.reg(12), w.reg(0));
        let shift = byte(b, 7, 5);
        let two = |k| Some(Self::checked((d, n, m, 15), k));
        // For these UNPREDICTABLE encodings follow the recorded Cortex-A76:
        // parallel, SEL, SAT16 and Q ignore bits 11:8. Non-accumulating
        // SMULxy and SMULWy likewise ignore bits 15:12 below.
        if b & 0x0f80_0010 == 0x0600_0010 {
            let mode = w.reg(20) & 7;
            let op = w.reg(5) & 7;
            if mode & 3 != 0 && !matches!(op, 5 | 6) {
                return two(Parallel { mode: Mode::decode(mode - 1)?, op: Lanes::decode(op)? });
            }
        }
        if b & 0x0ff0_00f0 == 0x0680_00b0 {
            return two(Select);
        }
        if b & 0x0ff0_0030 == 0x0680_0010 {
            return two(Pack { top: w.bit(6), shift });
        }
        let pair = b & 0x0fb0_00f0 == 0x06a0_0030;
        if pair || b & 0x0fa0_0030 == 0x06a0_0010 {
            let unsigned = w.bit(22);
            let bits = byte(b, 16, 5) & if pair { 15 } else { 31 };
            return Some(Self::checked((d, m, 0, 15), Sat { unsigned, bits: bits + u8::from(!unsigned), pair, right: w.bit(6), shift }));
        }
        if b & 0x0f90_00f0 == 0x0100_0050 {
            return Some(Self::checked((d, m, n, 15), Q { double: w.bit(22), sub: w.bit(21) }));
        }
        Self::arm_product(w)
    }

    fn arm_product(w: Word) -> Option<Result<Self, Stop>> {
        let b = w.0;
        let (n, d, s, m) = (w.reg(16), w.reg(12), w.reg(8), w.reg(0));
        let mut ra = d;
        let kind = match b & 0x0ff0_00f0 {
            0x07000010 | 0x07000030 | 0x07000050 | 0x07000070 | 0x07400010 | 0x07400030 | 0x07400050 | 0x07400070 => {
                Dual { exchange: w.bit(5), sub: w.bit(6), long: w.bit(22) }
            }
            0x07500010 | 0x07500030 | 0x075000d0 | 0x075000f0 => High { round: w.bit(5), sub: w.bit(6) },
            0x07800010 => Distance,
            _ if b & 0x0f90_0090 == 0x0100_0080 => {
                let word = w.reg(21) & 3;
                if word == 3 || word == 1 && w.bit(5) {
                    ra = 15;
                } else if d == 15 {
                    return Some(Err(Stop::Unpredictable));
                }
                if word == 1 {
                    WordHalf { top: w.bit(6) }
                } else {
                    Half { top_x: w.bit(5), top_y: w.bit(6), long: word == 2 }
                }
            }
            _ => return None,
        };
        Some(Self::checked((n, m, s, ra), kind))
    }
    pub(super) fn thumb(w: Word) -> Option<Result<Self, Stop>> {
        let b = w.0;
        let (x, d, y) = (w.reg(16), w.reg(8), w.reg(0));
        let two = |k| Some(Self::checked((d, x, y, 15), k));
        let shift = byte(b, 12, 3) << 2 | byte(b, 6, 2);
        if b & 0xfff0_8010 == 0xeac0_0000 {
            return two(Pack { top: w.bit(5), shift });
        }
        if b & 0xff50_8020 == 0xf300_0000 {
            let unsigned = w.bit(23);
            let pair = w.bit(21) && shift == 0;
            if pair && w.bit(4) {
                return None;
            }
            return Some(Self::checked((d, x, 0, 15), Sat { unsigned, bits: byte(b, 0, 5) + u8::from(!unsigned), pair, right: w.bit(21), shift }));
        }
        if b & 0xff80_f080 == 0xfa80_f000 && w.reg(4) & 3 != 3 {
            let op = match w.reg(20) {
                9 => 0,
                10 => 1,
                14 => 2,
                13 => 3,
                8 => 4,
                12 => 7,
                _ => return None,
            };
            return two(Parallel { op: Lanes::decode(op)?, mode: Mode::decode(w.reg(4))? });
        }
        if b & 0xfff0_f0f0 == 0xfaa0_f080 {
            return two(Select);
        }
        if b & 0xfff0_f0c0 == 0xfa80_f080 {
            return Some(Self::checked((d, y, x, 15), Q { double: w.bit(4), sub: w.bit(5) }));
        }
        if b >> 24 != 0xfb {
            return None;
        }
        Self::thumb_product(w)
    }

    fn thumb_product(w: Word) -> Option<Result<Self, Stop>> {
        let (x, d, a, y) = (w.reg(16), w.reg(8), w.reg(12), w.reg(0));
        let kind = match (w.reg(20), w.reg(4)) {
            (1, 0..=3) | (12, 8..=11) => Half { top_x: w.bit(5), top_y: w.bit(4), long: w.bit(23) },
            (3, 0 | 1) => WordHalf { top: w.bit(4) },
            (2 | 4, 0 | 1) | (12 | 13, 12 | 13) => Dual { exchange: w.bit(4), sub: matches!(w.reg(20), 4 | 13), long: w.bit(23) },
            (5 | 6, 0 | 1) => High { round: w.bit(4), sub: w.bit(21) },
            (7, 0) => Distance,
            _ => return None,
        };

        Some(Self::checked((d, x, y, a), kind))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lanes {
    Add16,
    Asx,
    Sax,
    Sub16,
    Add8,
    Sub8,
}

impl Lanes {
    fn decode(op: u8) -> Option<Self> {
        Some(match op {
            0 => Self::Add16,
            1 => Self::Asx,
            2 => Self::Sax,
            3 => Self::Sub16,
            4 => Self::Add8,
            7 => Self::Sub8,
            _ => return None,
        })
    }

    fn subtract(self, lane: u8) -> bool {
        match self {
            Self::Asx => lane == 0,
            Self::Sax => lane == 1,
            Self::Sub8 | Self::Sub16 => true,
            Self::Add8 | Self::Add16 => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Arithmetic {
    Ordinary,
    Saturating,
    Halving,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Mode {
    sign: Sign,
    arithmetic: Arithmetic,
}

impl Mode {
    fn decode(code: u8) -> Option<Self> {
        let arithmetic = match code & 3 {
            0 => Arithmetic::Ordinary,
            1 => Arithmetic::Saturating,
            2 => Arithmetic::Halving,
            _ => return None,
        };
        Some(Self { sign: if code & 4 == 0 { Sign::Signed } else { Sign::Unsigned }, arithmetic })
    }
}

fn shifted(v: u32, shift: Shift, count: u8) -> u32 {
    let n = if count == 0 && shift == Shift::Asr { 31 } else { count };
    low32(shift.apply(Width::W32, u64::from(v), u32::from(n)))
}

fn clamp(v: i64, sign: Sign, bits: u8) -> i64 {
    let limit = 1i64 << (bits - u8::from(sign == Sign::Signed));
    v.clamp(if sign == Sign::Unsigned { 0 } else { -limit }, limit - 1)
}

fn saturate(s: &mut State, v: i64, sign: Sign, bits: u8) -> i64 {
    let result = clamp(v, sign, bits);
    if result != v {
        s.apsr |= 1 << 27;
    }
    result
}

// Only ordinary operations replace GE. Lane saturation never sets Q.
impl Mode {
    fn parallel(self, s: &mut State, op: Lanes, (x, y): (u32, u32)) -> u32 {
        let width = if matches!(op, Lanes::Add8 | Lanes::Sub8) { 8u8 } else { 16 };
        let mask = low32(ones(u32::from(width)));
        let lane = |v: u32| match self.sign {
            Sign::Unsigned => i64::from(v & mask),
            Sign::Signed => sign_extend(u64::from(v), u32::from(width)),
        };
        let y = if matches!(op, Lanes::Asx | Lanes::Sax) { y.rotate_left(16) } else { y };
        let mut result = 0;
        let mut ge = 0;
        for i in 0..32 / width {
            let pos = i * width;
            let (a, b) = (lane(x >> pos), lane(y >> pos));
            let sub = op.subtract(i);
            let v = if sub { a - b } else { a + b };
            let value = match self.arithmetic {
                Arithmetic::Saturating => clamp(v, self.sign, width),
                Arithmetic::Halving => v >> 1,
                Arithmetic::Ordinary => {
                    let set = if self.sign == Sign::Unsigned && !sub { v > i64::from(mask) } else { v >= 0 };
                    if set {
                        ge |= if width == 8 { 1 << i } else { 3 << (2 * i) };
                    }
                    v
                }
            };
            result |= (low32(value.cast_unsigned()) & mask) << pos;
        }
        if self.arithmetic == Arithmetic::Ordinary {
            s.apsr = s.apsr & !0xf0000 | ge << 16;
        }
        result
    }
}

fn select(ge: u32, x: u32, y: u32) -> u32 {
    let mut mask = 0;
    for i in 0..4 {
        if ge & (1 << i) != 0 {
            mask |= 255 << (8 * i);
        }
    }
    x & mask | y & !mask
}

fn distance(acc: u32, x: u32, y: u32) -> u32 {
    x.to_le_bytes().into_iter().zip(y.to_le_bytes()).fold(acc, |sum, (a, b)| sum.wrapping_add(u32::from(a.abs_diff(b))))
}

fn saturated(s: &mut State, x: u32, kind: (Sign, u8), shift: Option<(Shift, u8)>) -> u32 {
    let (sign, bits) = kind;
    if let Some((direction, count)) = shift {
        let v = i64::from(shifted(x, direction, count).cast_signed());
        low32(saturate(s, v, sign, bits).cast_unsigned())
    } else {
        let half = |v: u32| i64::from(low16(u64::from(v)).cast_signed());
        let lo = low16(saturate(s, half(x), sign, bits).cast_unsigned());
        let hi = low16(saturate(s, half(x >> 16), sign, bits).cast_unsigned());
        u32::from(lo) | u32::from(hi) << 16
    }
}

impl Dsp {
    // Inlining the dispatch took 0.81x for DSP multiplies on wasm32.
    #[inline(always)]
    pub(super) fn execute(self, _: &mut Mem, s: &mut State) -> Result<Flow, Stop> {
        let (x, y) = (s.register(self.x), s.register(self.y));
        let acc = if self.ra == 15 { 0 } else { s.register(self.ra) };
        let signed = |v: u32| i64::from(v.cast_signed());
        let half = |v: u32, top: bool| i64::from(low16(u64::from(if top { v >> 16 } else { v })).cast_signed());
        let value = match self.kind {
            Parallel { op, mode } => mode.parallel(s, op, (x, y)),
            Select => select(s.apsr >> 16, x, y),
            Pack { top, shift } => {
                let mask = if top { 0xffff0000 } else { 65535 };
                x & mask | shifted(y, if top { Shift::Asr } else { Shift::Lsl }, shift) & !mask
            }
            Sat { unsigned, bits, pair, right, shift } => {
                let sign = if unsigned { Sign::Unsigned } else { Sign::Signed };
                let direction = if right { Shift::Asr } else { Shift::Lsl };
                saturated(s, x, (sign, bits), (!pair).then_some((direction, shift)))
            }
            Q { double, sub } => {
                let b = if double { saturate(s, signed(y) * 2, Sign::Signed, 32) } else { signed(y) };
                low32(saturate(s, if sub { signed(x) - b } else { signed(x) + b }, Sign::Signed, 32).cast_unsigned())
            }
            Distance => distance(acc, x, y),
            High { round, sub } => {
                let product = signed(x) * signed(y);
                let base = signed(acc) << 32;
                let v = if sub { base.wrapping_sub(product) } else { base.wrapping_add(product) };
                high32(v.wrapping_add(if round { 1 << 31 } else { 0 }).cast_unsigned())
            }
            Half { top_x, top_y, .. } => self.accumulate(s, acc, half(x, top_x) * half(y, top_y)),
            WordHalf { top } => self.accumulate(s, acc, (signed(x) * half(y, top)) >> 16),
            Dual { exchange, sub, .. } => {
                let a = half(x, false) * half(y, exchange);
                let b = half(x, true) * half(y, !exchange);
                self.accumulate(s, acc, if sub { a - b } else { a + b })
            }
        };
        s.set_reg(self.rd, value);
        Ok(Flow::Next)
    }

    fn accumulate(self, s: &mut State, acc: u32, product: i64) -> u32 {
        if matches!(self.kind, Half { long: true, .. } | Dual { long: true, .. }) {
            let base = u64::from(s.register(self.rd)) << 32 | u64::from(acc);
            let sum = base.wrapping_add(product.cast_unsigned());
            s.set_reg(self.ra, low32(sum));
            high32(sum)
        } else {
            let sum = product + i64::from(acc.cast_signed());
            if i32::try_from(sum).is_err() {
                s.apsr |= 1 << 27
            }
            low32(sum.cast_unsigned())
        }
    }
}
