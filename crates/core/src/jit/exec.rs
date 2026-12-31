#![forbid(unsafe_code)]

use crate::decode::Insn;
use crate::run::arch::{Exec, Machine, Step, A64};
use crate::state::*;
use crate::vmem::Mem;

// The arms of the run loop's match (run.rs), for one instruction.
pub(super) fn exec_one(ins: &Insn, st: &mut CpuState, m: &mut Mem, (pc, next): (u64, &mut u64)) -> Flow {
    A64.step::<false>(ins, Machine { st, m }, Step { pc, next, shown: None })
}
