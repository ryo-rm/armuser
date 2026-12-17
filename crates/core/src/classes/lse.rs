// FEAT_LSE: compare and swap (CAS, CASP), swap (SWP) and the atomic load-and-operate instructions (LDADD, LDCLR, LDEOR, LDSET, LDSMAX, LDSMIN, LDUMAX, LDUMIN),
// byte to doubleword, with every acquire and release variant.
// Each instruction is one sequentially consistent host atomic operation on the guest memory, as the exclusives are (mem_ops.rs), so the acquire and release
// variants need nothing more. CASP of two doublewords takes the lock of the exclusive pairs: WebAssembly has no 128-bit atomic, and a plain store of another
// cpu into the pair is not excluded.
// The address must be aligned to the access (to the whole pair for CASP), as on a CPU without FEAT_LSE2; otherwise ARMU_FAULT_ALIGN. The memory must be readable
// and writable whatever the outcome: a compare that fails still faults on read-only memory, as hardware does.
use crate::vmem::{Atom, Mem, Rmw};
use crate::decode::{Insn, Op, EMPTY};
use crate::features::Feat;
use crate::mem_ops::PAIR_LOCK;
use crate::state::*;

pub const REPORTS: &[Feat] = &[Feat::LSE];
pub const ENDS_BLOCK: bool = true;
pub const TOP: u32 = super::top(&[0x08, 0x18]);

// Insn: a = log2 of the size of one register's access, b = the kind below, rm = Rs, rd = Rt.
// 0..7 are the opc field of the load-and-operate instructions: LDADD, LDCLR, LDEOR, LDSET, LDSMAX, LDSMIN, LDUMAX, LDUMIN.
pub(crate) const SWP: u8 = 8;
pub(crate) const CAS: u8 = 9;
pub(crate) const CASP: u8 = 10;

pub fn decode(w: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    let mut i = Insn { op: Op::LSE, rd: (w & 31) as u8, rn: ((w >> 5) & 31) as u8, rm: ((w >> 16) & 31) as u8, a: (w >> 30) as u8, ..EMPTY };
    if (w & 0x3fa07c00) == 0x08a07c00 {
        i.b = CAS;
        return Some(Ok(i));
    }
    if (w & 0xbfa07c00) == 0x08207c00 {
        if (i.rd | i.rm) & 1 != 0 {
            return Some(Err("CASP (odd register: UNDEFINED)\0"));
        }
        i.a = 2 + ((w >> 30) & 1) as u8;
        i.b = CASP;
        return Some(Ok(i));
    }
    if (w & 0x3f200c00) == 0x38200000 {
        let opc = ((w >> 12) & 7) as u8;
        if w & 0x8000 == 0 {
            i.b = opc;
            return Some(Ok(i));
        }
        if opc == 0 {
            i.b = SWP;
            return Some(Ok(i));
        }
    }
    None
}

// The target of an atomic access of n bytes, or None with cx.fault set. val is the register operand of the store, which the memory hook reports.
// The memory must be readable and writable: the hook sees a read, then a write.
#[inline(always)]
fn target<'m>(m: &'m mut Mem, addr: u64, n: u32, val: u64) -> Option<Atom<'m>> {
    if addr & (n as u64 - 1) != 0 {
        m.cx.fault = Fault { code: ARMU_FAULT_ALIGN, addr, size: n };
        return None;
    }
    m.atom_rw(addr, n, val)
}

#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, m: &mut Mem) -> Flow {
    if i.b == CASP {
        return casp(i, st, m);
    }
    // CAS stores Rt where the memory equals Rs and returns the old value in Rs; the others combine the memory with Rs and return the old value in Rt.
    let (operand, result) = if i.b == CAS { (i.rd, i.rm) } else { (i.rm, i.rd) };
    let (v, expect) = (rz(st, operand), rz(st, result));
    let n = 1u32 << (i.a & 3);
    let Some(t) = target(m, rs(st, i.rn), n, v) else { return Flow::MemFault };
    // One atomic operation on an integer of the size: the value the memory held, zero-extended.
    let old = match i.b {
        0 => t.rmw(Rmw::Add, v),
        1 => t.rmw(Rmw::Clr, v),
        2 => t.rmw(Rmw::Eor, v),
        3 => t.rmw(Rmw::Set, v),
        4 => t.rmw(Rmw::Smax, v),
        5 => t.rmw(Rmw::Smin, v),
        6 => t.rmw(Rmw::Umax, v),
        7 => t.rmw(Rmw::Umin, v),
        SWP => t.rmw(Rmw::Swap, v),
        _ => t.cas(expect, v).0,
    };
    m.wrote(rs(st, i.rn), n);
    wz(st, result, old);
    Flow::Next
}

// casp: the pair Rs, Rs + 1 is compared with the pair in memory (Rs at the lower address) and replaced by Rt, Rt + 1; the old pair returns in Rs, Rs + 1.
// A pair of words is one 64-bit access.
fn casp(i: &Insn, st: &mut CpuState, m: &mut Mem) -> Flow {
    let (s, t) = (i.rm, i.rd);
    let (c0, c1, n0, n1) = (rz(st, s), rz(st, s + 1), rz(st, t), rz(st, t + 1));
    let Some(p) = target(m, rs(st, i.rn), 2 << (i.a & 3), n0) else { return Flow::MemFault };
    let (lo, hi) = (p.half(0), p.half(1));
    if i.a == 2 {
        let old = lo.cas((c0 & M32) | (c1 << 32), (n0 & M32) | (n1 << 32)).0;
        m.wrote(rs(st, i.rn), 8);
        wz(st, s, old & M32);
        wz(st, s + 1, old >> 32);
        return Flow::Next;
    }
    let (o0, o1) = {
        let _g = PAIR_LOCK.lock();
        let old = (lo.load(), hi.load());
        if old == (c0, c1) {
            lo.store(n0);
            hi.store(n1);
        }
        old
    };
    m.wrote(rs(st, i.rn), 16);
    wz(st, s, o0);
    wz(st, s + 1, o1);
    Flow::Next
}
