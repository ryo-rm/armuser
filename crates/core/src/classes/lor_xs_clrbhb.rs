// FEAT_LOR: LDLAR and STLLR (byte to doubleword), FEAT_XS: DSB with the nXS qualifier, FEAT_CLRBHB: CLRBHB.
// What EL0 sees of FEAT_LOR is these two instructions and ID_AA64MMFR1_EL1.LO; the limited-ordering regions (LORSA_EL1 and the other registers) are EL1 only and
// UNDEFINED at EL0 (sys.rs). With no region set up every access is outside all regions, and LDLAR and STLLR behave as LDAR and STLR: they need an address aligned to
// the access, as on a CPU without FEAT_LSE2 (an unaligned address is ARMU_FAULT_ALIGN), and the host's atomic access is at least as strong as they ask.
// DSB nXS is a full fence like DSB: the qualifier only lets the hardware skip waiting for the memory accesses that the XS attribute marks, and no cache or
// memory system is modelled here. CLRBHB clears the branch history that an earlier context trained; the core has no predictor, so it is a NOP.
use crate::decode::{Insn, Op, EMPTY};
use crate::features::Feat;
use crate::state::*;
use crate::vmem::Mem;
use core::sync::atomic::{fence, Ordering::SeqCst};

pub const REPORTS: &[Feat] = &[Feat::LOR, Feat::XS, Feat::CLRBHB];
pub const TOP: u32 = super::top(&[0x08, 0x15]);
// LDLAR and STLLR can fault.
pub const ENDS_BLOCK: bool = true;

// Insn: b = the kind below. LDLAR and STLLR: a = log2 of the size, rd = Rt, rn = Rn.
pub(crate) const LOAD: u8 = 0;
pub(crate) const STORE: u8 = 1;
pub(crate) const NOP: u8 = 2;
pub(crate) const FENCE: u8 = 3;

pub fn decode(w: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    let mut i = Insn { op: Op::LOR_XS_CLRBHB, rd: (w & 31) as u8, rn: ((w >> 5) & 31) as u8, a: (w >> 30) as u8, ..EMPTY };
    // ldlar and stllr: size, 001000, o2 = 1, L, o1 = 0, Rs = 11111, o0 = 0, Rt2 = 11111
    match w & 0x3fff_fc00 {
        0x08df_7c00 => i.b = LOAD,
        0x089f_7c00 => i.b = STORE,
        _ => {
            // dsb nXS: CRm = imm2:10, op2 = 001, Rt = 11111; clrbhb: hint #22
            if (w & 0xffff_f3ff) != 0xd503_323f && w != 0xd503_22df {
                return None;
            }
            i.b = if w == 0xd503_22df { NOP } else { FENCE };
        }
    }
    Some(Ok(i))
}

#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, m: &mut Mem) -> Flow {
    if i.b == NOP {
        return Flow::Next;
    }
    if i.b == FENCE {
        // As DSB (sys.rs, fence_op): the stores of this cpu before it are seen by every other cpu's loads after it.
        fence(SeqCst);
        return Flow::Next;
    }
    let n = 1u32 << (i.a & 3);
    let addr = rs(st, i.rn);
    if addr & (n as u64 - 1) != 0 {
        m.cx.fault = Fault { code: ARMU_FAULT_ALIGN, addr, size: n };
        return Flow::MemFault;
    }
    let load = i.b == LOAD;
    let nv = rz(st, i.rd); // the value a store writes, for the hook
    let Some(t) = m.atom(addr, n, if load { ARMU_PROT_R } else { ARMU_PROT_W }, nv) else { return Flow::MemFault };
    if load {
        wz(st, i.rd, t.load());
    } else {
        t.store(nv);
        m.wrote(addr, n);
    }
    Flow::Next
}
