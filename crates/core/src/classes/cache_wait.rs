// FEAT_DPB and FEAT_DPB2: DC CVAP and DC CVADP, the clean to the point of persistence and to the point of deep persistence. FEAT_WFxT: WFET and WFIT, the wait for an
// event or interrupt with a time limit in Xt.
// A cache maintenance by address has nothing to clean here, so DC CVAP and DC CVADP act as DC CVAC (sys.rs): the address must be readable, and an unmapped one faults
// as on hardware. WFET and WFIT may complete without waiting, as WFE and WFI do (decode.rs): no other agent is signalled while a cpu runs, so a wait could only
// last until its limit, and the limit is optional.
use crate::decode::{Insn, Op, EMPTY};
use crate::features::Feat;
use crate::state::*;
use crate::sys;
use crate::vmem::Mem;

pub const REPORTS: &[Feat] = &[Feat::DPB, Feat::DPB2, Feat::WFxT];
// DC can fault on its address.
pub const ENDS_BLOCK: bool = true;
pub const TOP: u32 = super::top(&[0x15]);

// Insn: b = the kind below, rd = Xt.
const DC: u8 = 0;
pub(crate) const WAIT: u8 = 1;

pub fn decode(w: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    let mut i = Insn { op: Op::CACHE_WAIT, rd: (w & 31) as u8, ..EMPTY };
    // dc cvap, xt and dc cvadp, xt: sys #3, C7, C12 or C13, #1
    if (w & 0xffff_fee0) == 0xd50b_7c20 {
        i.b = DC;
        return Some(Ok(i));
    }
    // wfet xt and wfit xt
    if (w & 0xffff_ffc0) == 0xd503_1000 {
        i.b = WAIT;
        return Some(Ok(i));
    }
    None
}

#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, m: &mut Mem) -> Flow {
    if i.b == DC {
        return sys::dccvau(i, st, m);
    }
    Flow::Next
}
