// Integer DSP operations shared by ARM and Thumb. For a long product rd
// is the high destination and ra is the low destination.
use super::{
    classes::{Flow, Word},
    Mem, State, Stop,
};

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
    Parallel { op: u8, mode: u8 },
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
    fn checked(rd: u8, x: u8, y: u8, ra: u8, kind: Kind) -> Result<Self, Stop> {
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
        let (n, d, s, m) = (w.reg(16), w.reg(12), w.reg(8), w.reg(0));
        let shift = (b >> 7 & 31) as u8;
        let two = |k| Some(Self::checked(d, n, m, 15, k));
        // For these UNPREDICTABLE encodings follow the recorded Cortex-A76:
        // parallel, SEL, SAT16 and Q ignore bits 11:8. Non-accumulating
        // SMULxy and SMULWy likewise ignore bits 15:12 below.
        if b & 0x0f80_0010 == 0x0600_0010 {
            let mode = w.reg(20) & 7;
            let op = w.reg(5) & 7;
            if mode & 3 != 0 && !matches!(op, 5 | 6) {
                return two(Parallel { mode: mode - 1, op });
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
            let bits = (b >> 16 & 31) as u8 & if pair { 15 } else { 31 };
            return Some(Self::checked(d, m, 0, 15, Sat { unsigned, bits: bits + u8::from(!unsigned), pair, right: w.bit(6), shift }));
        }
        if b & 0x0f90_00f0 == 0x0100_0050 {
            return Some(Self::checked(d, m, n, 15, Q { double: w.bit(22), sub: w.bit(21) }));
        }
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
        Some(Self::checked(n, m, s, ra, kind))
    }
    pub(super) fn thumb(w: Word) -> Option<Result<Self, Stop>> {
        let b = w.0;
        let (x, d, a, y) = (w.reg(16), w.reg(8), w.reg(12), w.reg(0));
        let two = |k| Some(Self::checked(d, x, y, 15, k));
        let shift = ((b >> 10 & 28) | (b >> 6 & 3)) as u8;
        if b & 0xfff0_8010 == 0xeac0_0000 {
            return two(Pack { top: w.bit(5), shift });
        }
        if b & 0xff50_8020 == 0xf300_0000 {
            let unsigned = w.bit(23);
            let pair = w.bit(21) && shift == 0;
            if pair && w.bit(4) {
                return None;
            }
            return Some(Self::checked(d, x, 0, 15, Sat { unsigned, bits: (b & 31) as u8 + u8::from(!unsigned), pair, right: w.bit(21), shift }));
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
            return two(Parallel { op, mode: w.reg(4) });
        }
        if b & 0xfff0_f0f0 == 0xfaa0_f080 {
            return two(Select);
        }
        if b & 0xfff0_f0c0 == 0xfa80_f080 {
            return Some(Self::checked(d, y, x, 15, Q { double: w.bit(4), sub: w.bit(5) }));
        }
        let kind = match (w.reg(20), w.reg(4)) {
            (1, 0..=3) | (12, 8..=11) => Half { top_x: w.bit(5), top_y: w.bit(4), long: w.bit(23) },
            (3, 0 | 1) => WordHalf { top: w.bit(4) },
            (2 | 4, 0 | 1) | (12 | 13, 12 | 13) => Dual { exchange: w.bit(4), sub: matches!(w.reg(20), 4 | 13), long: w.bit(23) },
            (5 | 6, 0 | 1) => High { round: w.bit(4), sub: w.bit(21) },
            (7, 0) => Distance,
            _ => return None,
        };
        if b >> 24 != 0xfb {
            return None;
        }
        Some(Self::checked(d, x, y, a, kind))
    }
}

fn shifted(v: u32, right: bool, count: u8) -> u32 {
    if !right {
        v << count
    } else {
        ((v as i32) >> if count == 0 { 31 } else { count }) as u32
    }
}

fn clamp(v: i64, unsigned: bool, bits: u8) -> i64 {
    let limit = 1i64 << (bits - u8::from(!unsigned));
    v.clamp(if unsigned { 0 } else { -limit }, limit - 1)
}

fn saturate(s: &mut State, v: i64, unsigned: bool, bits: u8) -> i64 {
    let result = clamp(v, unsigned, bits);
    if result != v {
        s.apsr |= 1 << 27
    }
    result
}

// The low two mode bits select ordinary, saturating or halving arithmetic.
// Only ordinary operations replace GE. Lane saturation never sets Q.
fn parallel(s: &mut State, x: u32, y: u32, op: u8, mode: u8) -> u32 {
    let unsigned = mode & 4 != 0;
    let width = if op >= 4 { 8 } else { 16 };
    let mask = (1u32 << width) - 1;
    let lane = |v: u32| if unsigned { i64::from(v & mask) } else { i64::from(((v << (32 - width)) as i32) >> (32 - width)) };
    let y = if matches!(op, 1 | 2) { y.rotate_left(16) } else { y };
    let mut result = 0;
    let mut ge = 0;
    for i in 0..32 / width {
        let pos = i * width;
        let (a, b) = (lane(x >> pos), lane(y >> pos));
        let sub = match op {
            1 => i == 0,
            2 => i == 1,
            3 | 7 => true,
            _ => false,
        };
        let v = if sub { a - b } else { a + b };
        let carry_or_nonnegative = if unsigned && !sub { v > i64::from(mask) } else { v >= 0 };
        if carry_or_nonnegative {
            ge |= if width == 8 { 1 << i } else { 3 << (2 * i) }
        }
        let value = match mode & 3 {
            1 => clamp(v, unsigned, width),
            2 => v >> 1,
            _ => v,
        };
        result |= (value as u32 & mask) << pos;
    }
    if mode & 3 == 0 {
        s.apsr = s.apsr & !0xf0000 | ge << 16
    }
    result
}

impl Dsp {
    pub(super) fn execute(self, _: &mut Mem, s: &mut State) -> Result<Flow, Stop> {
        let (x, y) = (s.operand(self.x), s.operand(self.y));
        let acc = if self.ra == 15 { 0 } else { s.operand(self.ra) };
        let signed = |v: u32| i64::from(v as i32);
        let half = |v: u32, top: bool| i64::from((if top { v >> 16 } else { v }) as i16);
        let value = match self.kind {
            Parallel { op, mode } => parallel(s, x, y, op, mode),
            Select => {
                let mut mask = 0;
                for i in 0..4 {
                    if s.apsr & (1 << (16 + i)) != 0 {
                        mask |= 255 << (8 * i)
                    }
                }
                x & mask | y & !mask
            }
            Pack { top, shift } => {
                let mask = if top { 0xffff0000 } else { 65535 };
                x & mask | shifted(y, top, shift) & !mask
            }
            Sat { unsigned, bits, pair, right, shift } => {
                if pair {
                    let lo = saturate(s, half(x, false), unsigned, bits) as u32;
                    let hi = saturate(s, half(x, true), unsigned, bits) as u32;
                    lo & 65535 | hi << 16
                } else {
                    saturate(s, signed(shifted(x, right, shift)), unsigned, bits) as u32
                }
            }
            Q { double, sub } => {
                let b = if double { saturate(s, signed(y) * 2, false, 32) } else { signed(y) };
                saturate(s, if sub { signed(x) - b } else { signed(x) + b }, false, 32) as u32
            }
            Distance => {
                let mut sum = acc;
                for shift in [0, 8, 16, 24] {
                    sum = sum.wrapping_add(((x >> shift) & 255u32).abs_diff((y >> shift) & 255))
                }
                sum
            }
            High { round, sub } => {
                let product = signed(x) * signed(y);
                let base = signed(acc) << 32;
                let v = if sub { base.wrapping_sub(product) } else { base.wrapping_add(product) };
                (v.wrapping_add(if round { 1 << 31 } else { 0 }) >> 32) as u32
            }
            Half { top_x, top_y, long } => self.accumulate(s, acc, half(x, top_x) * half(y, top_y), long),
            WordHalf { top } => self.accumulate(s, acc, (signed(x) * half(y, top)) >> 16, false),
            Dual { exchange, sub, long } => {
                let a = half(x, false) * half(y, exchange);
                let b = half(x, true) * half(y, !exchange);
                self.accumulate(s, acc, if sub { a - b } else { a + b }, long)
            }
        };
        s.set_reg(self.rd, value);
        Ok(Flow::Next)
    }

    fn accumulate(self, s: &mut State, acc: u32, product: i64, long: bool) -> u32 {
        if long {
            let base = u64::from(s.operand(self.rd)) << 32 | u64::from(acc);
            let sum = base.wrapping_add(product as u64);
            s.set_reg(self.ra, sum as u32);
            (sum >> 32) as u32
        } else {
            let sum = product + i64::from(acc as i32);
            if i32::try_from(sum).is_err() {
                s.apsr |= 1 << 27
            }
            sum as u32
        }
    }
}
