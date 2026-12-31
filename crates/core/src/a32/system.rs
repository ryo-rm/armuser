//! The masks follow the Cortex-A76 recordings at EL0 under Linux on the Raspberry Pi 5.
//! The processor ignores should-be-zero bits here, including bit 0 of SETEND (0xf1010001).
#![forbid(unsafe_code)]

use super::{classes::Word, control::Control, Stop};
use crate::bits::byte;

type Decoded = Result<Control, Stop>;

const NOP: Decoded = Ok(Control::Nop);
const UNDEFINED: Decoded = Err(Stop::Undefined);

fn setend(endian: u32) -> Decoded {
    if endian == 0 {
        NOP
    } else {
        Err(Stop::Unsupported)
    }
}

struct Cps {
    imod: u8,
    mode: bool,
    aif: u8,
    wide: bool,
}

impl Cps {
    // EL0 cannot observe the interrupt masks. Only wide Thumb accepts CPSIE without flags or a mode.
    fn decode(self) -> Decoded {
        match self.imod {
            0 if self.mode => NOP,
            2 if self.mode || self.aif != 0 || self.wide => NOP,
            3 if self.aif != 0 => NOP,
            _ => UNDEFINED,
        }
    }
}

/// A32 words of the unconditional space and the conditional traps that the decoders of the other classes leave.
pub(super) fn arm(w: Word) -> Option<Decoded> {
    let b = w.0;
    if b >> 28 == 15 {
        return Some(match b {
            _ if b & 0xfff1_0020 == 0xf100_0000 => Cps { imod: byte(b, 18, 2), mode: w.bit(17), aif: byte(b, 6, 3), wide: false }.decode(),
            _ if b & 0xfff0_00f0 == 0xf110_0000 => NOP,
            _ if b & 0xfff1_00f0 == 0xf101_0000 => setend(b & 512),
            _ if b & 0xff30_f000 == 0xf510_f000 || b & 0xff70_f000 == 0xf450_f000 => NOP,
            _ if b & 0xfe30_f010 == 0xf610_f000 => preload_register(b),
            _ if b == 0xf57f_f070 || b & 0xfe50_ffff == 0xf810_0a00 || b & 0xfe5f_ffe0 == 0xf84d_0500 => UNDEFINED,
            _ => return None,
        });
    }
    Some(match b & 0x0fff_ffff {
        0x012f_ff20..=0x012f_ff2f => Ok(Control::Exchange { reg: w.reg(0), link: false }),
        c if c & 0x0ff0_00f0 == 0x0120_0070 => Err(Stop::Breakpoint),
        c if trap_arm(c) => UNDEFINED,
        _ => return None,
    })
}

/// HLT, HVC, SMC and ERET: they raise SIGILL whatever the condition says.
pub(super) fn trap_arm(b: u32) -> bool {
    let c = b & 0x0fff_ffff;
    c & 0x0ff0_00f0 == 0x0100_0070 || c & 0x0ff0_00f0 == 0x0140_0070 || c & 0x0fff_fff0 == 0x0160_0070 || c == 0x0160_006e
}

/// The 32-bit Thumb words of the refused system instructions, which stay undefined inside an IT block whatever the condition of the slot says.
pub(super) fn trap_wide(b: u32) -> bool {
    b == 0xf3bf_8f70
        || b & 0xffd0_ffff == 0xe810_c000
        || b & 0xffd0_ffff == 0xe990_c000
        || b & 0xffdf_ffe0 == 0xe80d_c000
        || b & 0xffdf_ffe0 == 0xe98d_c000
        || b == 0xf3de_8f00
        || b & 0xfff0_f000 == 0xf7e0_8000
        || b & 0xfff0_ffff == 0xf7f0_8000
}

// PLD, PLDW and PLI with a register offset: a PC offset is refused, and a PC base for PLDW.
fn preload_register(b: u32) -> Decoded {
    if b & 15 == 15 || (b >> 24 & 1 == 1 && b >> 22 & 1 == 0 && b >> 16 & 15 == 15) {
        UNDEFINED
    } else {
        NOP
    }
}

/// The 16-bit encodings of Thumb that are neither data processing nor a branch: CPS, SETPAN, SETEND and the breakpoint space.
pub(super) fn narrow(h: u16) -> Option<Decoded> {
    Some(match h {
        0xb600..=0xb61f => NOP,
        0xb640..=0xb65f => setend(u32::from(h & 8)),
        0xb660..=0xb67f => Cps { imod: 2 + byte(u32::from(h), 4, 1), mode: false, aif: byte(u32::from(h), 0, 3), wide: false }.decode(),
        0xbe00..=0xbeff | 0xde01 => Err(Stop::Breakpoint),
        _ => return None,
    })
}

/// 32-bit Thumb words with the first halfword in the high half: the hint and CPS space, the preloads of the load encodings and the traps.
pub(super) fn wide(w: Word) -> Option<Decoded> {
    let b = w.0;
    Some(match b {
        0xf7f0_a000 => Err(Stop::Breakpoint),
        _ if b & 0xffff_f000 == 0xf3af_8000 => {
            let low = b & 0xf7ff;
            match byte(low, 9, 2) {
                0 if low >> 8 & 1 == 0 => return Some(super::profile::hint(byte(low, 0, 8))),
                imod => Cps { imod, mode: w.bit(8), aif: byte(low, 5, 3), wide: true }.decode(),
            }
        }
        _ if trap_wide(b) => UNDEFINED,
        _ if b & 0xfff0_f020 == 0xf3e0_8000 => match w.reg(8) {
            15 => Err(Stop::Unpredictable),
            rd => Ok(Control::ReadStatus(rd)),
        },
        _ if b & 0xfff0_f020 == 0xf380_8000 => match w.reg(16) {
            15 => Err(Stop::Unpredictable),
            rn => Ok(Control::WriteStatus { mask: w.reg(8), source: super::control::Source::Register(rn) }),
        },
        _ if b & 0xfff0_ffff == 0xf3c0_8f00 => Ok(Control::Exchange { reg: w.reg(16), link: false }),
        _ if b >> 28 == 14 => return Control::coprocessor(b),
        _ => return None,
    })
}
