use super::{
    classes::{Flow, Word},
    Mem, State, Stop,
};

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
                rotate: ((w.0 >> 10 & 3) * 8) as u8,
                unsigned: w.bit(22),
                half: w.bit(20),
                pair: !w.bit(21),
                add: (w.reg(16) != 15).then_some(w.reg(16)),
            }
        } else {
            let lsb = (w.0 >> 7 & 31) as u8;
            let field = (w.0 >> 16 & 31) as u8;
            match w.0 & 0x0fe0_0070 {
                0x07c0_0010 if field >= lsb => Kind::Insert { lsb, width: field - lsb + 1 },
                0x07a0_0050 | 0x07e0_0050 if lsb + field < 32 => Kind::Extract { lsb, width: field + 1, signed: !w.bit(22) },
                0x07c0_0010 | 0x07a0_0050 | 0x07e0_0050 => return Some(Err(Stop::Unpredictable)),
                _ => return None,
            }
        };
        if rd == 15 || src == 15 && !matches!(kind, Kind::Insert { .. }) {
            return Some(Err(Stop::Unpredictable));
        }
        Some(Ok(Self { rd, src, kind }))
    }

    pub fn execute(self, _: &mut Mem, s: &mut State) -> Result<Flow, Stop> {
        let x = s.operand(self.src);
        let val = match self.kind {
            Kind::Unary(u) => match u {
                Unary::Rev => x.swap_bytes(),
                Unary::Rev16 => x.swap_bytes().rotate_left(16),
                Unary::Revsh => (x as u16).swap_bytes() as i16 as i32 as u32,
                Unary::Rbit => x.reverse_bits(),
                Unary::Clz => x.leading_zeros(),
            },
            Kind::Divide { signed, divisor } => {
                let y = s.operand(divisor);
                if y == 0 {
                    0
                } else if signed {
                    (x as i32).wrapping_div(y as i32) as u32
                } else {
                    x / y
                }
            }
            Kind::Extend { rotate, unsigned, half, pair, add } => {
                let x = x.rotate_right(u32::from(rotate));
                let base = add.map_or(0, |r| s.operand(r));
                let extend = |v| match (unsigned, half) {
                    (true, true) => v & 65535,
                    (true, false) => v & 255,
                    (false, true) => v as i16 as i32 as u32,
                    (false, false) => v as i8 as i32 as u32,
                };
                let low = extend(x).wrapping_add(base);
                if pair {
                    low & 65535 | extend(x >> 16).wrapping_add(base >> 16) << 16
                } else {
                    low
                }
            }
            Kind::Extract { lsb, width, signed } => {
                let shift = 32 - width;
                let bits = (x >> lsb) << shift;
                if signed {
                    ((bits as i32) >> shift) as u32
                } else {
                    bits >> shift
                }
            }
            Kind::Insert { lsb, width } => {
                let mask = (u32::MAX >> (32 - width)) << lsb;
                let bits = if self.src == 15 { 0 } else { x << lsb };
                s.operand(self.rd) & !mask | bits & mask
            }
        };
        s.set_reg(self.rd, val);
        Ok(Flow::Next)
    }
}
