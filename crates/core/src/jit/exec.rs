use crate::decode::Insn;
use crate::run::arch::{Exec, A64};
use crate::state::*;
use crate::vmem::Mem;

// The arms of the run loop's match (run.rs), for one instruction.
pub(super) fn exec_one(ins: &Insn, st: &mut CpuState, m: &mut Mem, pc: u64, next: &mut u64) -> Flow {
    A64.step::<false>(ins, st, m, pc, next, &mut None)
}
