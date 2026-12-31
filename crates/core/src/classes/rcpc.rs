#![forbid(unsafe_code)]

// FEAT_LRCPC and FEAT_LRCPC2: the load-acquire RCpc register (LDAPR, LDAPRH, LDAPRB), the load-acquire with an unscaled signed offset (LDAPUR, LDAPURS) and the
// store-release with an unscaled signed offset (STLUR), byte to doubleword.
// An RCpc access is weaker than the sequentially consistent access of LDAR and STLR, so the host atomic access of the exclusives (mem_ops.rs) is stronger than needed
// and correct. The address, offset included, must be aligned to the access, as on a CPU without FEAT_LSE2; otherwise ARMU_FAULT_ALIGN.
use crate::bits::{byte, field, sign_extend, Reg, Width};
use crate::decode::{Insn, Op, EMPTY};
use crate::features::Feat;
use crate::mem_ops::{aligned, Size};
use crate::state::*;
use crate::vmem::Mem;

pub const REPORTS: &[Feat] = &[Feat::LRCPC, Feat::LRCPC2];
pub const ENDS_BLOCK: bool = true;
pub const TOP: u32 = super::top(&[0x18, 0x19]);

// Keeping sign extension and destination width in the stored bits took 0.96x on wasm32 LDAPURSHW.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Access(u8);

impl Access {
    const STORE: Self = Self(0);
    const LOAD: Self = Self(1);
    const SIGNED_W: Self = Self(3);
    const SIGNED_X: Self = Self(7);

    #[inline]
    fn extend(self, value: u64, bytes: u32) -> u64 {
        if self.0 & 2 == 0 {
            return value;
        }
        Width::new(self.0 >> 2).truncate(sign_extend(value, 8 * bytes).cast_unsigned())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Rcpc {
    pub(crate) access: Access,
    pub(crate) size: Size,
    pub(crate) base: Reg,
    pub(crate) target: Reg,
    pub(crate) offset: i64,
}

impl Rcpc {
    fn decode(word: u32) -> Option<Self> {
        let size = Size::new(byte(word, 30, 2));
        let (access, offset) = if word & 0x3fff_fc00 == 0x38bf_c000 {
            (Access::LOAD, 0)
        } else if word & 0x3f20_0c00 == 0x1900_0000 {
            let access = match field(word, 22, 2) {
                0 => Access::STORE,
                1 => Access::LOAD,
                2 if size != Size::DOUBLE => Access::SIGNED_X,
                3 if matches!(size, Size::BYTE | Size::HALF) => Access::SIGNED_W,
                _ => return None,
            };
            (access, sign_extend(u64::from(field(word, 12, 9)), 9))
        } else {
            return None;
        };
        Some(Self { access, size, base: Reg::new(byte(word, 5, 5)), target: Reg::new(byte(word, 0, 5)), offset })
    }

    fn store(self) -> Insn {
        Insn { op: Op::RCPC, rd: self.target.number(), rn: self.base.number(), a: self.size.code(), b: self.access.0, imm: self.offset, ..EMPTY }
    }

    #[inline]
    pub(crate) fn of(i: &Insn) -> Self {
        let access = Access(i.b);
        Self { access, size: Size::new(i.a & 3), base: Reg::new(i.rn), target: Reg::new(i.rd), offset: i.imm }
    }
}

pub fn decode(w: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    Some(Ok(Rcpc::decode(w)?.store()))
}

#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, m: &mut Mem) -> Flow {
    let Rcpc { access, size, base, target, offset } = Rcpc::of(i);
    let addr = st.x_or_sp(base).wrapping_add_signed(offset);
    if access == Access::STORE {
        let value = st.x_or_zero(target);
        return crate::mem_ops::store_release(m, addr, size, value);
    }
    let n = size.bytes();
    if !aligned(m, addr, n) {
        return Flow::MemFault;
    }
    let Some(t) = m.atom(addr, n, ARMU_PROT_R, 0) else {
        return Flow::MemFault;
    };
    st.set_x_or_zero(target, access.extend(t.load(), n));
    Flow::Next
}

#[test]
fn offsets_and_destination_widths() -> Result<(), &'static str> {
    for (word, offset, access) in [
        (0xf8bf_c3ff, 0, Access::LOAD),
        (0xd910_03ff, -256, Access::STORE),
        (0x598f_f3ff, 255, Access::SIGNED_X),
        (0x19df_f3ff, -1, Access::SIGNED_W),
    ] {
        let op = Rcpc::decode(word).ok_or("RCpc")?;
        assert_eq!((op.offset, op.access), (offset, access));
        assert_eq!(Rcpc::of(&op.store()), op);
    }
    Ok(())
}
