#![forbid(unsafe_code)]

// System registers, cache maintenance, hints, svc and brk.
use crate::bits::{byte, field, low16, low32, low8, Nzcv, Reg};
use crate::decode::{Insn, Op};
use crate::features::{id_fields, Feat, IdReg};
use crate::memory::code_invalidate_running;
use crate::state::*;
use crate::vmem::Mem;
use core::sync::atomic::{fence, Ordering::SeqCst};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct System {
    pub(crate) op: Op,
    pub(crate) target: Reg,
    pub(crate) immediate: u16,
}

impl System {
    #[inline]
    fn classify(word: u32) -> Result<Op, &'static str> {
        // Waits can complete immediately. BTI and pointer authentication hints have no effect without those features.
        if word & 0xffff_f01f == 0xd503_201f {
            return Ok(Op::NOP);
        }
        match word & 0xffff_f0ff {
            0xd503_305f => return Ok(Op::CLREX),
            // DMB, DSB and ISB are full fences for every option.
            0xd503_30bf | 0xd503_309f | 0xd503_30df => return Ok(Op::FENCE),
            _ => {}
        }
        match word & 0xffff_ffe0 {
            0xd50b_7a20 | 0xd50b_7b20 | 0xd50b_7e20 => return Ok(Op::DCCVAU),
            0xd50b_7520 => return Ok(Op::ICIVAU),
            _ => {}
        }
        match word & 0xffe0_001f {
            0xd440_0000 => Err("HLT (halting debug: UNDEFINED outside debug state)\0"),
            0xd400_0002 => Err("HVC (UNDEFINED at EL0)\0"),
            0xd400_0003 => Err("SMC (UNDEFINED at EL0)\0"),
            _ => Err(rejection(word)),
        }
    }

    fn decode(word: u32) -> Result<Self, &'static str> {
        let immediate = low16(u64::from(field(word, 5, 16)));
        let (op, immediate) = match word & 0xffe0_001f {
            0xd400_0001 => (Op::SVC, immediate),
            0xd420_0000 => (Op::BRK, immediate),
            _ => (Self::classify(word)?, 0),
        };
        Ok(Self { op, target: Reg::new(byte(word, 0, 5)), immediate })
    }

    fn store(self, word: u32) -> Insn {
        Insn { op: self.op, rd: self.target.number(), imm: i64::from(self.immediate), ..Insn::fields(word) }
    }

    #[inline]
    pub(crate) fn of(i: &Insn) -> Self {
        Self { op: i.op, target: Reg::new(i.rd), immediate: low16(i.imm.cast_unsigned()) }
    }
}

fn rejection(word: u32) -> &'static str {
    match word {
        _ if word & 0xffe0_001c == 0xd4a0_0000 => "DCPS (debug state only)\0",
        _ if word & 0xfff8_f01f == 0xd500_401f => "MSR (immediate) to PSTATE (UNDEFINED at EL0)\0",
        _ if word & 0xfff8_0000 == 0xd508_0000 => "SYS (only dc cvac, dc cvau, dc civac, dc cvap, dc cvadp and ic ivau exist at EL0)\0",
        _ if word & 0xfff8_0000 == 0xd528_0000 => "SYSL (no EL0 form)\0",
        0xd69f_03e0 => "ERET (UNDEFINED at EL0)\0",
        0xd6bf_03e0 => "DRPS (UNDEFINED at EL0)\0",
        _ => "branch/system (unclassified)\0",
    }
}

#[inline]
pub(crate) fn decode(word: u32) -> Result<Insn, &'static str> {
    Ok(System::decode(word)?.store(word))
}

// CPU identity. The feature fields of the ID registers come from the feature table (features.rs).
pub const MIDR: u64 = 0x410f_d034; // Cortex-A53 r0p4
pub const CTR: u64 = 0x8444_c004; // declared CTR_EL0: 64 B lines, IDC = DIC = 0, so guests run the dc cvau / ic ivau loops
pub const DCZID: u64 = 0x14; // DZP = 1: dc zva is not implemented, so guests must not use it

// enc = bits 20:5 of an mrs or msr word.
pub const fn enc_of_word(w: u32) -> u32 {
    (w >> 5) & 0xffff
}
// Encodings of the registers outside the ID space.
pub const ENC_NZCV: u32 = enc_of_word(0xd53b4200);
pub const ENC_TPIDR_EL0: u32 = enc_of_word(0xd53bd040);
pub const ENC_TPIDRRO_EL0: u32 = enc_of_word(0xd53bd060);
pub const ENC_CTR_EL0: u32 = enc_of_word(0xd53b0020);
pub const ENC_DCZID_EL0: u32 = enc_of_word(0xd53b00e0);
pub const ENC_FPCR: u32 = enc_of_word(0xd53b4400);
pub const ENC_FPSR: u32 = enc_of_word(0xd53b4420);
// DIT (FEAT_DIT): the register is PSTATE.DIT at its bit of pstate. The guest's mrs and msr of it are the class int_misc; the host's are here.
pub const ENC_DIT: u32 = enc_of_word(0xd53b42a0);
pub const PSTATE_DIT: u32 = 1 << 24;

// Every feature-discovery path reports the one feature set of the engine (features.rs). HWCAP_CPUID is set, so mrs of the ID space must work for the registers that the kernel's
// document on the feature registers visible to user space lists (Documentation/arch/arm64/cpu-feature-registers.rst). Which registers answer, which fields
// of them are visible and what the hidden ones hold was observed on a Linux kernel: tests/e2e/linux/idreg.c prints it and tests/e2e/linux/expected/idreg.txt
// is the recording, which the layer must reproduce. The oracle's CPU sets the feature fields, which differ from this core's, so they are cut out of the recording and come from features.rs:
//  - MPIDR_EL1 reads 1 << 31 (only the RES1 bit) and REVIDR_EL1 reads 0. MIDR_EL1 is the identity of this core.
//  - CRm = 2 and 3 (the AArch32 ID registers) read zero. The other registers that answer have CPU-dependent values, cut out of the recording: this core reports no feature in them, zero.
//  - Raise SIGILL (a fault here): CRm = 1, CRm 8 to 15, and op2 1-4 and 7 of CRm = 0.
//  - ID_AA64PFR0_EL1 shows EL0 = EL1 = 1 (AArch64 only) and the feature fields; ID_AA64DFR0_EL1 shows DebugVer = 6 only; ID_AA64MMFR0_EL1 shows its translation
//    granule fields only (TGRAN4 = TGRAN64 = 0xf, not implemented, TGRAN16 = 0, and the three stage 2 fields 1).
// w = an mrs word with o0 = 1, op1 = 0, CRn = 0. set = the feature set of the engine. Which registers answer does not depend on it.
pub fn cpuid_idreg(w: u32, set: u64) -> Option<u64> {
    let (crm, op2) = ((w >> 8) & 15, (w >> 5) & 7);
    if crm == 0 {
        // MIDR, MPIDR, REVIDR
        return match op2 {
            0 => Some(MIDR),
            5 => Some(1 << 31),
            6 => Some(0),
            _ => None,
        };
    }
    if crm == 1 || crm > 7 {
        return None; // CRm 1 and 8-15 fault on the kernel
    }
    // The fields of the reported features (ID_AA64PFR0_EL1, ID_AA64ISAR0_EL1, ID_AA64ISAR1_EL1), then the fields the kernel hides.
    let features = IdReg::of(crm, op2).map_or(0, |reg| id_fields(reg, set));
    Some(match (crm, op2) {
        (4, 0) => features | 0x11,       // ID_AA64PFR0_EL1: EL0 and EL1 = 1
        (5, 0) => 0x6,                   // ID_AA64DFR0_EL1: DebugVer = 6
        (7, 0) => 0x0000_0111_ff00_0000, // ID_AA64MMFR0_EL1: the granule fields
        _ => features, // ID_AA64ISAR0_EL1 and ID_AA64ISAR1_EL1 hold feature fields only. The other registers report no feature: zero
    })
}

// The EL0-visible register table, used by guest MRS/MSR (decode and execution) and by armu_sysreg_*.
// FPCR reads as stored. A write stores the bits the arithmetic implements (FPCR_BITS: RMode, FZ, DN, AHP, FZ16) and leaves every other bit zero: the trap enables
// (IOE, DZE, OFE, UFE, IXE, IDE) are RES0, which is what the architecture gives an implementation that does not trap floating-point exceptions, and a guest that
// asks for a trap finds, by reading the register back, that it has none. FZ16 belongs to FEAT_FP16 and is RES0 in an engine without it.
// set = the feature set of the engine.
// FPSR reads and writes its implemented bits; the others (N, Z, C, V of AArch32 included) are RES0: they read as zero and a write to them is ignored.
// A refusal is None or false here and ARMU_FAULT_SYSREG in a guest run.
// Inlining the table lookup took 0.62x on wasm32 MRS NZCV.
#[cfg_attr(target_arch = "wasm32", inline(always))]
pub fn sysreg_read(st: &CpuState, enc: u32, set: u64) -> Option<u64> {
    match enc {
        ENC_NZCV => return Some(u64::from(st.pstate & 0xf000_0000)),
        ENC_TPIDR_EL0 => return Some(st.tpidr_el0),
        ENC_TPIDRRO_EL0 => return Some(st.tpidrro_el0),
        ENC_CTR_EL0 => return Some(CTR),
        ENC_DCZID_EL0 => return Some(DCZID),
        ENC_FPCR => return Some(u64::from(st.fpcr)),
        ENC_FPSR => return Some(u64::from(st.fpsr)),
        ENC_DIT if set & Feat::DIT.id() != 0 => return Some(u64::from(st.pstate & PSTATE_DIT)),
        _ => {}
    }
    let w = 0xd520_0000 | (enc << 5);
    if (w & 0xffff_f000) == 0xd538_0000 {
        return cpuid_idreg(w, set);
    }
    None
}
pub fn sysreg_write(st: &mut CpuState, enc: u32, v: u64, set: u64) -> bool {
    match enc {
        ENC_NZCV => st.set_flags(Nzcv::new(low8(v >> 28))),
        ENC_TPIDR_EL0 => st.tpidr_el0 = v,
        ENC_FPCR => st.fpcr = low32(v) & FPCR_BITS & if set & Feat::FP16.id() != 0 { !0 } else { !FPCR_FZ16 },
        ENC_FPSR => st.fpsr = low32(v) & FPSR_BITS,
        ENC_DIT if set & Feat::DIT.id() != 0 => st.pstate = (st.pstate & !PSTATE_DIT) | (low32(v) & PSTATE_DIT),
        _ => return false,
    }
    true
}
// What the decoder asks: does the table hold the register for an mrs, and for an msr (of some value).
pub fn sysreg_readable(enc: u32) -> bool {
    let w = 0xd520_0000 | (enc << 5);
    matches!(enc, ENC_NZCV | ENC_TPIDR_EL0 | ENC_TPIDRRO_EL0 | ENC_CTR_EL0 | ENC_DCZID_EL0 | ENC_FPCR | ENC_FPSR)
        || ((w & 0xffff_f000) == 0xd538_0000 && cpuid_idreg(w, 0).is_some())
}
pub fn sysreg_writable(enc: u32) -> bool {
    matches!(enc, ENC_NZCV | ENC_TPIDR_EL0 | ENC_FPCR | ENC_FPSR)
}

#[inline(always)]
fn trapped(m: &Mem) -> bool {
    m.cx.flags & ARMU_RUN_TRAP_SYSREG != 0
}

#[inline(always)]
pub fn nop() -> Flow {
    Flow::Next
}
#[inline(always)]
pub fn fence_op() -> Flow {
    fence(SeqCst);
    Flow::Next
}
#[inline(always)]
pub fn clrex(m: &mut Mem) -> Flow {
    m.cx.mon_ok = false;
    Flow::Next
}
#[inline(always)]
pub fn dccvau(i: &Insn, st: &mut CpuState, m: &mut Mem) -> Flow {
    clean(System::of(i).target, st, m)
}

#[inline]
pub(crate) fn clean(target: Reg, st: &CpuState, m: &mut Mem) -> Flow {
    if trapped(m) {
        return Flow::SysregTrap;
    }
    if !m.probe(st.x_or_zero(target), 1, ARMU_PROT_R) {
        return Flow::MemFault;
    }
    Flow::Next
}
// The guest made code visible: drop the decoded pages (this cpu's cursor included).
#[inline(always)]
pub fn icivau(i: &Insn, st: &mut CpuState, m: &mut Mem) -> Flow {
    if trapped(m) {
        return Flow::SysregTrap;
    }
    let addr = st.x_or_zero(System::of(i).target);
    if !m.probe(addr, 1, ARMU_PROT_R) {
        return Flow::MemFault;
    }
    code_invalidate_running(m.engine(), addr, 4);
    Flow::DropCursor
}

#[test]
fn system_operands() -> Result<(), &'static str> {
    for word in [0xd503_201f, 0xd503_3f5f, 0xd503_3bbf, 0xd50b_7b3f, 0xd50b_7521, 0xd41f_ffe1, 0xd420_0020] {
        let op = System::decode(word)?;
        let i = op.store(word);
        assert!(System::of(&i) == op);
    }
    Ok(())
}
