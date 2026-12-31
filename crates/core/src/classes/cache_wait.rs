#![forbid(unsafe_code)]

// FEAT_DPB and FEAT_DPB2: DC CVAP and DC CVADP, the clean to the point of persistence and to the point of deep persistence. FEAT_WFxT: WFET and WFIT, the wait for an
// event or interrupt with a time limit in Xt.
// A cache maintenance by address has nothing to clean here, so DC CVAP and DC CVADP act as DC CVAC (sys.rs): the address must be readable, and an unmapped one faults
// as on hardware. WFET and WFIT may complete without waiting, as WFE and WFI do (decode.rs): no other agent is signalled while a cpu runs, so a wait could only
// last until its limit, and the limit is optional.
use crate::bits::{byte, operand, Reg};
use crate::decode::{Insn, Op, EMPTY};
use crate::features::Feat;
use crate::state::{CpuState, Flow};
use crate::sys;
use crate::vmem::Mem;

pub const REPORTS: &[Feat] = &[Feat::DPB, Feat::DPB2, Feat::WFxT];
// DC can fault on its address.
pub const ENDS_BLOCK: bool = true;
pub const TOP: u32 = super::top(&[0x15]);

operand!(Kind, 1, Clean = 0, Wait = 1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CacheWait {
    pub(crate) kind: Kind,
    pub(crate) target: Reg,
}

impl CacheWait {
    fn decode(word: u32) -> Option<Self> {
        let kind = if word & 0xffff_fee0 == 0xd50b_7c20 {
            Kind::Clean
        } else if word & 0xffff_ffc0 == 0xd503_1000 {
            Kind::Wait
        } else {
            return None;
        };
        Some(Self { kind, target: Reg::new(byte(word, 0, 5)) })
    }

    fn store(self) -> Insn {
        Insn { op: Op::CACHE_WAIT, b: self.kind.code(), rd: self.target.number(), ..EMPTY }
    }

    #[inline]
    pub(crate) fn of(i: &Insn) -> Self {
        Self { kind: Kind::new(i.b), target: Reg::new(i.rd) }
    }
}

pub fn decode(w: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    Some(Ok(CacheWait::decode(w)?.store()))
}

#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, m: &mut Mem) -> Flow {
    let op = CacheWait::of(i);
    match op.kind {
        Kind::Clean => sys::clean(op.target, st, m),
        Kind::Wait => Flow::Next,
    }
}

#[test]
fn cache_and_wait_operands() -> Result<(), &'static str> {
    for word in [0xd50b_7c3f, 0xd50b_7d21, 0xd503_101f, 0xd503_1021] {
        let op = CacheWait::decode(word).ok_or("cache or wait")?;
        assert_eq!(CacheWait::of(&op.store()), op);
    }
    Ok(())
}
