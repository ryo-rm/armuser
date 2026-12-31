//! ARM and Thumb share the validated fields for byte permutations, division, extension and bitfields.
#![forbid(unsafe_code)]

use super::{
    classes::{Flow, Word},
    Mem, State, Stop,
};
use crate::bits::{byte, field, low16, low32, ones, sign_extend, Extend};
use crate::int::binary::Sign;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unary {
    Rev,
    Rev16,
    Revsh,
    Rbit,
    Clz,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Unary(Unary),
    Extend { rotate: u8, unsigned: bool, half: bool, pair: bool, add: Option<u8> },
    Divide { divisor: u8, signed: bool },
    Extract { lsb: u8, width: u8, signed: bool },
    Insert { lsb: u8, width: u8 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Media {
    pub rd: u8,
    pub src: u8,
    pub kind: Kind,
}

impl Media {
    pub fn decode(w: Word) -> Option<Result<Self, Stop>> {
        let (mut rd, src) = (w.reg(12), w.reg(0));
        let op = w.0 & 0x0fff_0ff0;
        let unary = match op {
            0x016f0f10 => Some(Unary::Clz),
            0x06bf0f30 => Some(Unary::Rev),
            0x06bf0fb0 => Some(Unary::Rev16),
            0x06ff0f30 => Some(Unary::Rbit),
            0x06ff0fb0 => Some(Unary::Revsh),
            _ => None,
        };
        let kind = if let Some(u) = unary {
            Kind::Unary(u)
        } else if w.0 & 0x0fd0_f0f0 == 0x0710_f010 {
            rd = w.reg(16);
            if w.reg(8) == 15 {
                return Some(Err(Stop::Unpredictable));
            }
            Kind::Divide { divisor: w.reg(8), signed: !w.bit(21) }
        } else if w.0 & 0x0f80_03f0 == 0x0680_0070 && w.0 >> 20 & 3 != 1 {
            Kind::Extend {
                rotate: byte(w.0, 10, 2) * 8,
                unsigned: w.bit(22),
                half: w.bit(20),
                pair: !w.bit(21),
                add: (w.reg(16) != 15).then_some(w.reg(16)),
            }
        } else {
            return Some(Self::bitfield(w)?.and_then(|kind| Self::new(rd, src, kind)));
        };
        Some(Self::new(rd, src, kind))
    }

    fn bitfield(w: Word) -> Option<Result<Kind, Stop>> {
        let lsb = byte(w.0, 7, 5);
        let field = byte(w.0, 16, 5);
        Some(Ok(match w.0 & 0x0fe0_0070 {
            0x07c0_0010 if field >= lsb => Kind::Insert { lsb, width: field - lsb + 1 },
            0x07a0_0050 | 0x07e0_0050 if lsb + field < 32 => Kind::Extract { lsb, width: field + 1, signed: !w.bit(22) },
            0x07c0_0010 | 0x07a0_0050 | 0x07e0_0050 => return Some(Err(Stop::Unpredictable)),
            _ => return None,
        }))
    }

    fn new(rd: u8, src: u8, kind: Kind) -> Result<Self, Stop> {
        if rd == 15 || src == 15 && !matches!(kind, Kind::Insert { .. }) {
            return Err(Stop::Unpredictable);
        }
        Ok(Self { rd, src, kind })
    }

    // REV, RBIT and CLZ took 0.80x on wasm32 with the dispatch inlined.
    #[inline(always)]
    pub fn execute(self, _: &mut Mem, s: &mut State) -> Result<Flow, Stop> {
        let x = s.register(self.src);
        let val = match self.kind {
            Kind::Unary(u) => u.apply(x),
            Kind::Divide { signed, divisor } => divide(x, s.register(divisor), Sign::new(u8::from(signed))),
            Kind::Extend { rotate, unsigned, half, pair, add } => {
                let x = x.rotate_right(u32::from(rotate));
                let base = add.map_or(0, |r| s.register(r));
                let kind = match (unsigned, half) {
                    (true, true) => Extend::Uxth,
                    (true, false) => Extend::Uxtb,
                    (false, true) => Extend::Sxth,
                    (false, false) => Extend::Sxtb,
                };
                let extend = |v: u32| low32(kind.apply(u64::from(v), 0));
                let low = extend(x).wrapping_add(base);
                if pair {
                    low & 65535 | extend(x >> 16).wrapping_add(base >> 16) << 16
                } else {
                    low
                }
            }
            Kind::Extract { lsb, width, signed } => {
                let bits = field(x, u32::from(lsb), u32::from(width));
                if signed {
                    low32(sign_extend(u64::from(bits), u32::from(width)).cast_unsigned())
                } else {
                    bits
                }
            }
            Kind::Insert { lsb, width } => {
                let mask = low32(ones(u32::from(width))) << lsb;
                // R15 in the source field denotes BFC.
                let bits = if self.src == 15 { 0 } else { x << lsb };
                s.register(self.rd) & !mask | bits & mask
            }
        };
        s.set_reg(self.rd, val);
        Ok(Flow::Next)
    }
}

impl Unary {
    fn apply(self, x: u32) -> u32 {
        match self {
            Self::Rev => x.swap_bytes(),
            Self::Rev16 => x.swap_bytes().rotate_left(16),
            Self::Revsh => i32::from(low16(u64::from(x)).swap_bytes().cast_signed()).cast_unsigned(),
            Self::Rbit => x.reverse_bits(),
            Self::Clz => x.leading_zeros(),
        }
    }
}

// A zero divisor yields zero, and INT_MIN / -1 wraps to INT_MIN.
fn divide(x: u32, y: u32, sign: Sign) -> u32 {
    if y == 0 {
        return 0;
    }
    match sign {
        Sign::Signed => x.cast_signed().wrapping_div(y.cast_signed()).cast_unsigned(),
        Sign::Unsigned => x / y,
    }
}

#[test]
fn division_edges() {
    assert_eq!(divide(1 << 31, u32::MAX, Sign::Signed), 1 << 31);
    assert_eq!(divide(1 << 31, u32::MAX, Sign::Unsigned), 0);
    for sign in [Sign::Signed, Sign::Unsigned] {
        assert_eq!(divide(123, 0, sign), 0);
    }
}
