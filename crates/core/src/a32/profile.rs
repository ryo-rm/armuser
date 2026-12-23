//! ARMv8-A AArch32 EL0 with FP access enabled and 32 D registers. Scalar
//! half conversions are available. The profile excludes FEAT_FP16 and VJCVT.
use super::Stop;

pub(super) struct Profile {
    general_registers: u16,
    pub low_mov_in_it: bool,
    pub stm_unknown_base: bool,
    pub hlt: Stop,
    // NZCV, QC, AHP, DN, FZ, RMode, FZ16 and cumulative exceptions, from the Pi guest VMSR/VMRS pairs.
    pub fpscr_mask: u32,
}

// ARMv8-A permits R13 in general-purpose Thumb operands. Instruction-specific
// restrictions (PC, register lists and writeback aliases) are checked separately.
const ARMV8_A_EL0: Profile =
    Profile { general_registers: 0x7fff, low_mov_in_it: true, stm_unknown_base: true, hlt: Stop::Undefined, fpscr_mask: 0xffc8_009f };

pub(super) const PROFILE: Profile = ARMV8_A_EL0;

impl Profile {
    pub fn general(&self, reg: u8) -> bool {
        self.general_registers & (1 << (reg & 15)) != 0
    }
}

pub(super) fn hint(imm: u8) -> Result<super::control::Control, Stop> {
    use super::control::Control;
    match imm {
        16 => Ok(Control::Esb),
        3 => Err(Stop::Undefined),
        _ => Ok(Control::Nop),
    }
}
