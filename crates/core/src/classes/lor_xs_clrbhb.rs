#![forbid(unsafe_code)]

// FEAT_LOR: LDLAR and STLLR (byte to doubleword), FEAT_XS: DSB with the nXS qualifier, FEAT_CLRBHB: CLRBHB.
// What EL0 sees of FEAT_LOR is these two instructions and ID_AA64MMFR1_EL1.LO; the limited-ordering regions (LORSA_EL1 and the other registers) are EL1 only and
// UNDEFINED at EL0 (sys.rs). With no region set up every access is outside all regions, and LDLAR and STLLR behave as LDAR and STLR: they need an address aligned to
// the access, as on a CPU without FEAT_LSE2 (an unaligned address is ARMU_FAULT_ALIGN), and the host's atomic access is at least as strong as they ask.
// DSB nXS is a full fence like DSB: the qualifier only lets the hardware skip waiting for the memory accesses that the XS attribute marks, and no cache or
// memory system is modelled here. CLRBHB clears the branch history that an earlier context trained; the core has no predictor, so it is a NOP.
use crate::bits::{byte, Reg};
use crate::decode::{Insn, Op, EMPTY};
use crate::features::Feat;
use crate::mem_ops::{aligned, Size};
use crate::state::*;
use crate::vmem::Mem;

pub const REPORTS: &[Feat] = &[Feat::LOR, Feat::XS, Feat::CLRBHB];
pub const TOP: u32 = super::top(&[0x08, 0x15]);
// LDLAR and STLLR can fault.
pub const ENDS_BLOCK: bool = true;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Kind(u8);

impl Kind {
    pub(crate) const LOAD: Self = Self(0);
    pub(crate) const STORE: Self = Self(1);
    pub(crate) const CLEAR_HISTORY: Self = Self(2);
    pub(crate) const FENCE: Self = Self(3);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Ordered {
    pub(crate) kind: Kind,
    pub(crate) size: Size,
    pub(crate) base: Reg,
    pub(crate) target: Reg,
}

impl Ordered {
    fn decode(word: u32) -> Option<Self> {
        let kind = match word & 0x3fff_fc00 {
            0x08df_7c00 => Kind::LOAD,
            0x089f_7c00 => Kind::STORE,
            _ if word == 0xd503_22df => Kind::CLEAR_HISTORY,
            _ if word & 0xffff_f3ff == 0xd503_323f => Kind::FENCE,
            _ => return None,
        };
        Some(Self { kind, size: Size::new(byte(word, 30, 2)), base: Reg::new(byte(word, 5, 5)), target: Reg::new(byte(word, 0, 5)) })
    }

    fn store(self) -> Insn {
        Insn { op: Op::LOR_XS_CLRBHB, rd: self.target.number(), rn: self.base.number(), a: self.size.code(), b: self.kind.0, ..EMPTY }
    }

    #[inline]
    pub(crate) fn of(i: &Insn) -> Self {
        Self { kind: Kind(i.b), size: Size::new(i.a & 3), base: Reg::new(i.rn), target: Reg::new(i.rd) }
    }
}

pub fn decode(w: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    Some(Ok(Ordered::decode(w)?.store()))
}

#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, m: &mut Mem) -> Flow {
    let Ordered { kind, base, target, size } = Ordered::of(i);
    if kind == Kind::CLEAR_HISTORY {
        return Flow::Next;
    }
    if kind == Kind::FENCE {
        return crate::sys::fence_op();
    }
    let addr = st.x_or_sp(base);
    if kind == Kind::STORE {
        let value = st.x_or_zero(target);
        return crate::mem_ops::store_release(m, addr, size, value);
    }
    let bytes = size.bytes();
    if !aligned(m, addr, bytes) {
        return Flow::MemFault;
    }
    let Some(t) = m.atom(addr, bytes, ARMU_PROT_R, 0) else { return Flow::MemFault };
    st.set_x_or_zero(target, t.load());
    Flow::Next
}

#[test]
fn stored_operands_round_trip() -> Result<(), &'static str> {
    for word in [0xc8df_7fff, 0x089f_7fff, 0xd503_22df, 0xd503_323f] {
        let op = Ordered::decode(word).ok_or("ordered access or barrier")?;
        assert_eq!(Ordered::of(&op.store()), op);
    }
    Ok(())
}
