#![forbid(unsafe_code)]

use crate::bits::{bit, byte, field, sign_extend, Reg, Width};
use crate::decode::{Insn, Op};
use crate::state::{CpuState, Flow};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Update {
    Replace,
    Address,
    Insert(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Move {
    pub(crate) rd: Reg,
    pub(crate) width: Width,
    pub(crate) update: Update,
    pub(crate) value: u64,
}

impl Move {
    pub(super) fn decode(word: u32, pc: u64) -> Self {
        let rd = Reg::new(byte(word, 0, 5));
        if !bit(word, 25) {
            let offset = sign_extend(u64::from((field(word, 5, 19) << 2) | field(word, 29, 2)), 21);
            let value = if bit(word, 31) { (pc & !0xfff).wrapping_add_signed(offset << 12) } else { pc.wrapping_add_signed(offset) };
            return Self { rd, width: Width::X64, update: Update::Address, value };
        }
        let width = Width::new(byte(word, 31, 1));
        let shift = byte(word, 21, 2) * 16;
        let immediate = u64::from(field(word, 5, 16));
        let (update, value) = match field(word, 29, 2) {
            0 => (Update::Replace, width.truncate(!(immediate << shift))),
            2 => (Update::Replace, immediate << shift),
            _ => (Update::Insert(shift), immediate),
        };
        Self { rd, width, update, value }
    }

    pub(super) fn store(self, word: u32) -> Insn {
        let (op, a) = match self.update {
            Update::Replace => (Op::MOVI, 0),
            Update::Address => (Op::MOVI, 1),
            Update::Insert(shift) => (Op::MOVK, shift),
        };
        Insn { op, a, rd: self.rd.number(), imm: self.value.cast_signed(), ..Insn::fields(word) }
    }

    #[inline(always)]
    pub(crate) fn of(i: &Insn, tag: Op) -> Self {
        let update = if tag == Op::MOVK {
            Update::Insert(i.a)
        } else if i.a == 1 {
            Update::Address
        } else {
            Update::Replace
        };
        let width = if update == Update::Address { Width::X64 } else { Width::new(i.sf) };
        Self { rd: Reg::new(i.rd), width, update, value: i.imm.cast_unsigned() }
    }
}

#[inline(always)]
pub(crate) fn write(st: &mut CpuState, rd: Reg, value: u64) {
    // Restoring SP discards writes to ZR without a shared store branch (native MOVI 0.76x, MOVK 0.81x).
    #[cfg(target_arch = "aarch64")]
    {
        let sp = st.sp();
        st.set_x_or_sp(rd, value);
        st.set_sp(sp);
    }
    #[cfg(not(target_arch = "aarch64"))]
    st.set_x_or_zero(rd, value);
}

#[inline(always)]
pub(crate) fn replace(i: &Insn, st: &mut CpuState) -> Flow {
    let op = Move::of(i, Op::MOVI);
    write(st, op.rd, op.value);
    Flow::Next
}

#[inline(always)]
pub(crate) fn insert(i: &Insn, st: &mut CpuState) -> Flow {
    let op = Move::of(i, Op::MOVK);
    let Update::Insert(shift) = op.update else { return Flow::Undefined };
    let shift = u32::from(shift);
    let kept = st.x_or_sp(op.rd) & !0xffffu64.wrapping_shl(shift);
    write(st, op.rd, op.width.truncate(kept | op.value.wrapping_shl(shift)));
    Flow::Next
}

#[test]
fn move_registers() -> Result<(), crate::Error> {
    let adr = Move::decode(0x1000_0040, 1 << 32);
    assert_eq!((adr.width, adr.value), (Width::X64, (1 << 32) + 8));
    for (word, value) in
        [(0x1000_0040, 0x10008), (0x9000_0000, 0x10000), (0x1280_0020, 0xffff_fffe), (0xd280_003f, 0), (0xf2a0_0020, 0x10000), (0xf2a0_003f, 0)]
    {
        let op = Move::decode(word, 0x10000);
        let stored = op.store(word);
        assert_eq!(Move::of(&stored, stored.op), op);
        super::check_registers(word, value, 0x100, 3)?;
    }
    Ok(())
}
