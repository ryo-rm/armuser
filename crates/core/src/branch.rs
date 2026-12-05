// Branches. A taken branch writes its target to `next` and ends a block: the run loop checks the budget and the attention word there.
use crate::decode::{Insn, Op};
use crate::state::*;

// b, b.cond, cbz/cbnz, tbz/tbnz
#[inline(always)]
pub fn cond(op: Op, i: &Insn, st: &mut CpuState, next: &mut u64) -> Flow {
    let taken = match op {
        Op::B => true,
        Op::BCOND => cond_holds(st.pstate, i.a),
        Op::CBZ => {
            let v = rz(st, i.rd);
            let v = if i.sf != 0 { v } else { v & M32 };
            (v == 0) != (i.a != 0)
        }
        _ => (((rz(st, i.rd) >> (i.a & 63)) & 1) != 0) == (i.b != 0),
    };
    if !taken {
        return Flow::Next;
    }
    *next = i.imm as u64;
    Flow::Taken
}
// bl, blr, br
#[inline(always)]
pub fn link(op: Op, i: &Insn, st: &mut CpuState, pc: u64, next: &mut u64) -> Flow {
    let t = if op == Op::BL { i.imm as u64 } else { rz(st, i.rn) };
    if op != Op::BR {
        st.x[30] = pc.wrapping_add(4);
    }
    *next = t;
    Flow::Taken
}
// ret Xn: the register field, x30 when written as plain ret
#[inline(always)]
pub fn ret(i: &Insn, st: &mut CpuState, next: &mut u64) -> Flow {
    *next = rz(st, i.rn);
    Flow::Taken
}
