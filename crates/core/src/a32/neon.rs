#![forbid(unsafe_code)]

// Advanced SIMD. Normalize the T32 prefix once. Register numbers below always
// name D registers, including the first (even) register of a Q operand.
mod data;
mod float;
mod memory;
mod vector;

use super::{
    classes::{Flow, Word},
    Mem, State, Stop,
};
use crate::{
    bits::{byte, low32, sign_extend},
    classes,
    decode::{self, Op},
    mem_ops::Size,
    simd, simd_int,
    state::*,
};
use memory::Structure;
pub(crate) use vector::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Neon {
    Data(Data),
    Lane(Lane),
    Memory(Structure),
}

impl Neon {
    pub(in crate::a32) fn features(self) -> u64 {
        match self {
            Self::Data(Data { kind: Kind::Gated { feature, .. }, .. }) => 1 << feature,
            Self::Data(Data { kind: Kind::Half(_) | Kind::HalfProduct { .. }, .. }) => crate::features::arm::FP16_SIMD,
            Self::Data(_) | Self::Memory(_) | Self::Lane(_) => 0,
        }
    }
    pub(in crate::a32) fn gated(self) -> bool {
        matches!(self, Self::Data(Data { kind: Kind::Gated { .. } | Kind::Half(_) | Kind::HalfProduct { .. }, .. }))
    }
    pub(in crate::a32) fn thumb(w: Word) -> Option<Result<Self, Stop>> {
        match w.0 >> 24 {
            0xef | 0xff => Self::decode(Word(0xf2000000 | (w.0 >> 4 & 0x01000000) | (w.0 & 0xffffff))),
            0xf9 if !w.bit(20) => Self::decode(Word(0xf4000000 | (w.0 & 0xffffff))),
            0xee | 0xfc | 0xfe => Self::decode(w),
            _ => None,
        }
    }
    pub(in crate::a32) fn decode(w: Word) -> Option<Result<Self, Stop>> {
        if w.0 & 0xffb0_0f00 == 0xfc20_0d00 || w.0 & 0xffb0_0f00 == 0xfe20_0d00 {
            return Some(Data::dot(w).map(Self::Data));
        }
        if w.0 >> 25 == 0x79 {
            return Some(Data::decode(w).map(Self::Data));
        }
        if w.0 & 0xff100000 == 0xf4000000 {
            return Some(Structure::decode(w).map(Self::Memory));
        }
        // The existing scalar VFP word transfer also covers VMOV.32.
        if w.reg(28) == 15 || w.0 & 0x0f000f1f != 0x0e000b10 || w.0 & 0x00c00060 == 0 {
            return None;
        }
        Some(Lane::decode(w).map(Self::Lane))
    }

    // Inlining vector dispatch took 0.67x for Thumb VADD on wasm32.
    #[inline(always)]
    pub(in crate::a32) fn execute(self, m: &mut Mem, s: &mut State) -> Result<Flow, Stop> {
        match self {
            Self::Data(op) => op.execute(m, s)?,
            Self::Memory(op) => op.execute(m, s)?,
            Self::Lane(op) => op.execute(s),
        }
        Ok(Flow::Next)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Lane {
    rt: u8,
    reg: u8,
    size: Size,
    action: LaneAction,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LaneAction {
    Extract { shift: u8, unsigned: bool },
    Insert(u8),
    Duplicate { wide: bool },
}

impl Lane {
    fn decode(w: Word) -> Result<Self, Stop> {
        let reg = n(w);
        let rt = w.reg(12);
        let size = if w.bit(22) {
            Size::BYTE
        } else if w.bit(5) {
            Size::HALF
        } else {
            Size::WORD
        };
        let action = if w.bit(23) && !w.bit(20) {
            if w.bit(6) || w.bit(22) && w.bit(5) || w.bit(21) && reg & 1 != 0 {
                return Err(Stop::Undefined);
            }
            LaneAction::Duplicate { wide: w.bit(21) }
        } else {
            if size == Size::WORD {
                return Err(Stop::Undefined);
            }
            let shift = (byte(w.0, 21, 1) << 5) | (byte(w.0, 6, 1) << 4) | if size == Size::BYTE { byte(w.0, 5, 1) << 3 } else { 0 };
            if w.bit(20) {
                LaneAction::Extract { shift, unsigned: w.bit(23) }
            } else {
                LaneAction::Insert(shift)
            }
        };
        if rt == 15 {
            return Err(Stop::Unpredictable);
        }
        Ok(Self { rt, reg, size, action })
    }

    fn execute(self, s: &mut State) {
        let bits = self.size.bytes() * 8;
        let mask = crate::bits::ones(bits);
        match self.action {
            LaneAction::Extract { shift, unsigned } => {
                let value = (s.dreg(self.reg) >> shift) & mask;
                s.set_reg(self.rt, low32(if unsigned { value } else { sign_extend(value, bits).cast_unsigned() }));
            }
            LaneAction::Insert(shift) => {
                let value = u64::from(s.register(self.rt)) & mask;
                s.set_dreg(self.reg, s.dreg(self.reg) & !(mask << shift) | value << shift);
            }
            LaneAction::Duplicate { wide } => {
                let lanes = crate::simd_lanes::L::new(u32::from(self.size.code()));
                let value = crate::simd_lanes::rep(u64::from(s.register(self.rt)), lanes);
                s.set_dreg(self.reg, value);
                if wide {
                    s.set_dreg(self.reg.wrapping_add(1), value);
                }
            }
        }
    }
}

#[test]
fn lane_sign_and_overlap() -> Result<(), Stop> {
    let mut s = State::default();
    s.set_dreg(3, 0x80);
    Lane::decode(Word(0xee53_1b10))?.execute(&mut s);
    assert_eq!(s.register(1), 0xffff_ff80);
    Lane::decode(Word(0xeed3_1b10))?.execute(&mut s);
    assert_eq!(s.register(1), 0x80);
    Lane::decode(Word(0xeee2_1b10))?.execute(&mut s);
    assert_eq!(s.dreg(2), 0x8080_8080_8080_8080);
    assert_eq!(s.dreg(2), s.dreg(3));
    Ok(())
}
