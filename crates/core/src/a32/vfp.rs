// Scalar VFP uses the same coprocessor encoding fields in both instruction sets.
mod data;
#[cfg(test)]
pub(super) mod oracle;
mod transfer;

use super::{
    classes::{Flow, Word},
    Mem, State, Stop,
};
use data::Data;
pub(crate) use transfer::Transfer;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Vfp {
    Data(Data),
    Transfer(Transfer),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Reg {
    pub(crate) index: u8,
    pub(crate) double: bool,
}

impl Reg {
    fn field(w: Word, shift: u32, bit: u32, double: bool) -> Self {
        let low = w.reg(shift);
        let ext = u8::from(w.bit(bit));
        Self { index: if double { ext << 4 | low } else { low << 1 | ext }, double }
    }

    fn read(self, s: &State) -> u64 {
        if self.double {
            s.d[usize::from(self.index & 31)]
        } else {
            s.d[usize::from(self.index >> 1 & 15)] >> ((self.index & 1) * 32) & 0xffff_ffff
        }
    }

    fn write(self, s: &mut State, value: u64) {
        if self.double {
            s.d[usize::from(self.index & 31)] = value;
        } else {
            let shift = (self.index & 1) * 32;
            let slot = &mut s.d[usize::from(self.index >> 1 & 15)];
            *slot = *slot & !(0xffff_ffff << shift) | (value & 0xffff_ffff) << shift;
        }
    }
}

impl Vfp {
    pub(super) fn decode(w: Word) -> Option<Result<Self, Stop>> {
        Self::decode_for_isa(w, false).or_else(|| {
            let cp = w.reg(8);
            if !(9..=11).contains(&cp) || !matches!(w.reg(24), 12..=14) {
                return None;
            }
            // These coprocessor allocations share the Thumb wide encoding after condition normalization.
            let normalized = if w.reg(28) == 15 { w.0 } else { w.0 & 0x0fff_ffff | 0xe000_0000 };
            Some(Err(super::thumb::other(normalized)))
        })
    }

    pub(super) fn decode_for_isa(w: Word, thumb: bool) -> Option<Result<Self, Stop>> {
        let half = w.0 & 0x0c00_0f00 == 0x0c00_0900 && w.0 >> 24 & 15 != 15;
        if w.0 & 0x0c00_0e00 != 0x0c00_0a00 && !half {
            return None;
        }
        if w.0 & 0x0f00_0010 == 0x0e00_0000 {
            return Data::decode(w).map(|op| op.map(Self::Data));
        }
        (w.0 >> 28 != 15).then(|| Transfer::decode(w, thumb)).flatten().map(|op| op.map(Self::Transfer))
    }

    // The features beyond scalar VFP that the instruction needs.
    pub(super) fn features(self) -> u64 {
        match self {
            Self::Data(op) if op.half() => crate::features::arm::FP16,
            Self::Transfer(op) if op.half() => crate::features::arm::FP16,
            _ => 0,
        }
    }

    // Half-precision data operations and VMOV to and from a core register raise SIGILL in an IT block; VLDR and VSTR do not.
    pub(super) fn undefined_in_it(self) -> bool {
        match self {
            Self::Data(op) => op.half(),
            Self::Transfer(op) => op.half_word(),
        }
    }

    pub(super) fn execute(self, m: &mut Mem, s: &mut State) -> Result<Flow, Stop> {
        match self {
            Self::Data(op) => op.execute(s),
            Self::Transfer(op) => op.execute(m, s)?,
        }
        Ok(Flow::Next)
    }
}
