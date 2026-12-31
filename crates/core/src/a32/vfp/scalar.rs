//! Single registers alias halves of D0 through D15. Double registers use all five bits of the D index.
#![forbid(unsafe_code)]

use super::*;
use crate::a32::operands::ThumbState;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Bank {
    Single,
    Double,
}
impl Bank {
    pub(super) fn decode(w: Word) -> Self {
        if w.reg(8) == 11 {
            Self::Double
        } else {
            Self::Single
        }
    }
    pub(super) fn other(self) -> Self {
        match self {
            Self::Single => Self::Double,
            Self::Double => Self::Single,
        }
    }
}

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
    pub(super) fn field(w: Word, shift: u32, bit: u32, bank: Bank) -> Self {
        let double = bank == Bank::Double;
        let low = w.reg(shift);
        let ext = u8::from(w.bit(bit));
        Self { index: if double { ext << 4 | low } else { low << 1 | ext }, double }
    }

    pub(super) fn read(self, s: &State) -> u64 {
        if self.double {
            s.dreg(self.index)
        } else {
            s.dreg(self.index >> 1 & 15) >> ((self.index & 1) * 32) & 0xffff_ffff
        }
    }

    pub(super) fn write(self, s: &mut State, value: u64) {
        if self.double {
            s.set_dreg(self.index, value);
        } else {
            let shift = (self.index & 1) * 32;
            let reg = self.index >> 1 & 15;
            s.set_dreg(reg, s.dreg(reg) & !(0xffff_ffff << shift) | (value & 0xffff_ffff) << shift);
        }
    }
}

impl Vfp {
    pub(in crate::a32) fn decode(w: Word) -> Option<Result<Self, Stop>> {
        Self::decode_for_isa(w, false).or_else(|| {
            let cp = w.reg(8);
            if !(9..=11).contains(&cp) || !matches!(w.reg(24), 12..=14) {
                return None;
            }
            // These coprocessor allocations share the Thumb wide encoding after condition normalization.
            let normalized = if w.reg(28) == 15 { w.0 } else { w.0 & 0x0fff_ffff | 0xe000_0000 };
            Some(Err(crate::a32::thumb::other(normalized)))
        })
    }

    pub(in crate::a32) fn decode_for_isa(w: Word, thumb: ThumbState) -> Option<Result<Self, Stop>> {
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
    pub(in crate::a32) fn features(self) -> u64 {
        match self {
            Self::Data(op) if op.half() => crate::features::arm::FP16,
            Self::Transfer(op) if op.half() => crate::features::arm::FP16,
            Self::Data(_) | Self::Transfer(_) => 0,
        }
    }

    // Half-precision data operations and VMOV to and from a core register raise SIGILL in an IT block; VLDR and VSTR do not.
    pub(in crate::a32) fn undefined_in_it(self) -> bool {
        match self {
            Self::Data(op) => op.half(),
            Self::Transfer(op) => op.half_word(),
        }
    }

    // Inlining dispatch with borrowed operands took 0.77x on native VMOV.
    #[cfg_attr(not(target_family = "wasm"), inline(always))]
    pub(in crate::a32) fn execute(&self, m: &mut Mem, s: &mut State) -> Result<Flow, Stop> {
        match self {
            Self::Data(op) => op.execute(s),
            Self::Transfer(op) => op.execute(m, s)?,
        }
        Ok(Flow::Next)
    }
}

#[test]
fn halves_share_a_double_register() {
    let mut s = State::default();
    for n in 0..16 {
        let double = Reg { index: n, double: true };
        let low = Reg { index: n * 2, double: false };
        let high = Reg { index: n * 2 + 1, double: false };
        double.write(&mut s, 0x0123_4567_89ab_cdef);
        assert_eq!(high.read(&s), 0x0123_4567);
        assert_eq!(low.read(&s), 0x89ab_cdef);
        high.write(&mut s, u64::MAX);
        assert_eq!(double.read(&s), 0xffff_ffff_89ab_cdef);
        low.write(&mut s, 0);
        assert_eq!(double.read(&s), 0xffff_ffff_0000_0000);
    }
}
