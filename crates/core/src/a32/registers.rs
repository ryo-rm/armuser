//! The register snapshot keeps the fetch PC and packed IT state. Operand reads apply the pipeline offset.
#![forbid(unsafe_code)]

use super::operands::{ItBlock, Source};
use super::profile;
use crate::bits::low8;

#[derive(Clone, Default)]
pub struct State {
    /// R15 holds the fetch address. Operand reads go through operand().
    pub r: [u32; 16],
    /// D0-D31. S0-S31 alias the halves of D0-D15.
    pub d: [u64; 32],
    pub tpidruro: u32,
    /// TPIDRURW, the thread register that user mode writes. The snapshot of armu_cpu_aarch32_state does not carry it.
    pub tpidrurw: u32,
    pub(super) fpscr: u32,
    /// N, Z, C, V, Q in bits 31:27, SSBS in bit 23 and GE in bits 19:16.
    pub(super) apsr: u32,
    pub(super) thumb: bool,
    pub(super) it: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
// Internal decode and execution failures. Budget and SVC only appear in
// test expectations. A running CPU reports either through RawEvent.
pub enum Stop {
    #[cfg(test)]
    Budget,
    Undefined,
    Unpredictable,
    Unsupported,
    Breakpoint,
    // A read of the counter or its frequency, which the host answers.
    Counter,
    Fault {
        address: u32,
        access: Access,
        cause: Cause,
    },
    #[cfg(test)]
    Svc(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Fetch,
    Read,
    Write,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    Translation,
    Permission,
    Alignment,
}

impl Stop {
    #[cfg(test)]
    pub(super) fn fault(address: u32, access: Access, cause: Cause) -> Self {
        Self::Fault { address, access, cause }
    }
}

impl State {
    const APSR: u32 = 0xf88f_0000;

    /// User-mode CPSR with IT[1:0] in 26:25 and IT[7:2] in 15:10.
    pub fn cpsr(&self) -> u32 {
        self.apsr | 0x10 | u32::from(self.thumb) << 5 | u32::from(self.it & 3) << 25 | u32::from(self.it & 0xfc) << 8
    }

    pub fn fpscr(&self) -> u32 {
        self.fpscr
    }

    /// Complete the instruction of len bytes at pc that stopped with ARMU_FAULT_SYSREG: move to the next instruction and advance the IT state.
    pub fn step_over(&mut self, len: u32) {
        self.r[15] = self.r[15].wrapping_add(len);
        ItBlock::new(self.it).advance(self);
    }

    /// Restore the VFP regset, refusing unimplemented control bits before changing the bank.
    pub fn restore_vfp(&mut self, d: [u64; 32], fpscr: u32) -> Result<(), Stop> {
        Self::validate(&self.r, self.cpsr(), fpscr)?;
        self.d = d;
        self.fpscr = fpscr;
        Ok(())
    }

    /// Validate the entire general-register snapshot before replacing the integer state.
    pub fn restore(&mut self, r: [u32; 16], cpsr: u32) -> Result<(), Stop> {
        let (thumb, it) = Self::validate(&r, cpsr, self.fpscr)?;
        self.r = r;
        self.apsr = cpsr & Self::APSR;
        self.thumb = thumb;
        self.it = it;
        Ok(())
    }

    pub(crate) fn valid(&self) -> bool {
        Self::validate(&self.r, self.cpsr(), self.fpscr).is_ok()
    }

    fn validate(r: &[u32; 16], cpsr: u32, fpscr: u32) -> Result<(bool, u8), Stop> {
        let thumb = cpsr & 0x20 != 0;
        let it = low8(u64::from(cpsr >> 25 & 3 | cpsr >> 8 & 0xfc));
        let invalid_it = it != 0 && (!thumb || it & 15 == 0 || it >> 4 == 15 || it >> 4 == 14 && !(it & 15).is_power_of_two());
        if fpscr & !profile::PROFILE.fpscr_mask != 0
            || cpsr & !(Self::APSR | 0x0600_fc20) != 0x10
            || invalid_it
            || r[15] & if thumb { 1 } else { 3 } != 0
        {
            return Err(Stop::Unpredictable);
        }
        Ok((thumb, it))
    }

    pub(super) fn set_reg(&mut self, reg: u8, value: u32) {
        if let Some(slot) = self.r.get_mut(usize::from(reg & 15)) {
            *slot = value;
        }
    }
    pub(super) fn operand(&self, reg: u8) -> u32 {
        Source::new(reg).read(self)
    }

    pub(super) fn exchange(&mut self, target: u32) -> Result<u32, Stop> {
        if target & 3 == 2 {
            return Err(Stop::Unpredictable);
        }
        self.thumb = target & 1 != 0;
        Ok(target & !1)
    }
}
