// FEAT_LRCPC and FEAT_LRCPC2: the load-acquire RCpc register (LDAPR, LDAPRH, LDAPRB), the load-acquire with an unscaled signed offset (LDAPUR, LDAPURS) and the
// store-release with an unscaled signed offset (STLUR), byte to doubleword.
// An RCpc access is weaker than the sequentially consistent access of LDAR and STLR, so the host atomic access of the exclusives (mem_ops.rs) is stronger than needed
// and correct. The address, offset included, must be aligned to the access, as on a CPU without FEAT_LSE2; otherwise ARMU_FAULT_ALIGN.
use crate::vmem::Mem;
use crate::decode::{Insn, Op, EMPTY};
use crate::features::Feat;
use crate::state::*;

pub const REPORTS: &[Feat] = &[Feat::LRCPC, Feat::LRCPC2];
pub const ENDS_BLOCK: bool = true;
pub const TOP: u32 = super::top(&[0x18, 0x19]);

// Insn: a = log2 of the size of the access, b = flags below, rd = Rt, rn = Rn, imm = the offset.
const LOAD: u8 = 1;
const SIGNED: u8 = 2; // sign-extend the loaded value
const WIDE: u8 = 4; // into an X register (a sign-extended value only; a zero-extended one has zeros above anyway)

pub fn decode(w: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    let mut i = Insn { op: Op::RCPC, rd: (w & 31) as u8, rn: ((w >> 5) & 31) as u8, a: (w >> 30) as u8, b: LOAD, ..EMPTY };
    // LDAPR, LDAPRH, LDAPRB: the size is bits 31:30, Rs is 11111
    if (w & 0x3fff_fc00) == 0x38bf_c000 {
        return Some(Ok(i));
    }
    // LDAPUR*, LDAPURS*, STLUR*: unscaled offset in bits 20:12
    if (w & 0x3f20_0c00) == 0x1900_0000 {
        let (size, opc) = (w >> 30, (w >> 22) & 3);
        i.imm = (((w >> 12) & 0x1ff) as i64) << 55 >> 55;
        match (opc, size) {
            (0, _) => i.b = 0,
            (1, _) => {}
            (2, 3) | (3, 2 | 3) => return None,
            (2, _) => i.b = LOAD | SIGNED | WIDE,
            _ => i.b = LOAD | SIGNED,
        }
        return Some(Ok(i));
    }
    None
}

#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, m: &mut Mem) -> Flow {
    let n = 1u32 << (i.a & 3);
    let addr = rs(st, i.rn).wrapping_add(i.imm as u64);
    if addr & (n as u64 - 1) != 0 {
        m.cx.fault = Fault { code: ARMU_FAULT_ALIGN, addr, size: n };
        return Flow::MemFault;
    }
    let load = i.b & LOAD != 0;
    let nv = rz(st, i.rd); // the value a store writes, for the hook
    let Some(t) = m.atom(addr, n, if load { ARMU_PROT_R } else { ARMU_PROT_W }, nv) else { return Flow::MemFault };
    if !load {
        t.store(nv);
        m.wrote(addr, n);
        return Flow::Next;
    }
    let v = t.load();
    let v = if i.b & SIGNED != 0 {
        let s = (v << (64 - 8 * n)) as i64 >> (64 - 8 * n);
        if i.b & WIDE != 0 {
            s as u64
        } else {
            s as u64 & M32
        }
    } else {
        v
    };
    wz(st, i.rd, v);
    Flow::Next
}
