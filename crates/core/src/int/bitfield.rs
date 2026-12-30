#![forbid(unsafe_code)]

use crate::bits::{byte, field, low32, ones, operand, ror_w, rotate_right, Reg, Width};
use crate::decode::{Insn, Op, EMPTY};
use crate::state::{CpuState, Flow};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Masks {
    pub(crate) write: u64,
    pub(crate) transfer: u64,
}

impl Masks {
    // The highest set bit of N:~imms determines the repeated element size.
    // A logical immediate cannot fill its entire element with ones.
    pub(super) fn immediate(word: u32, width: Width) -> Option<u64> {
        let imms = field(word, 10, 6);
        let pattern = (field(word, 22, 1) << 6) | (!imms & 63);
        let len = 31u32.checked_sub(pattern.leading_zeros())?;
        if len == 0 {
            return None;
        }
        let size = 1u32 << len;
        let run = (imms & (size - 1)) + 1;
        if run == size {
            return None;
        }
        let mut mask = ror_w(ones(run), field(word, 16, 6), size);
        let mut filled = size;
        while filled < width.bits() {
            mask |= mask << filled;
            filled *= 2;
        }
        Some(width.truncate(mask))
    }

    // A bitfield occupies one element. Rotation wraps inside it, the transfer ends at the rotated high bit.
    fn bitfield(width: Width, immr: u8, imms: u8) -> Self {
        let (rotate, end) = (u32::from(immr), u32::from(imms));
        Self { write: rotate_right(width, ones(end + 1), rotate), transfer: ones((end.wrapping_sub(rotate) & (width.bits() - 1)) + 1) }
    }
}

operand!(Kind, 3, Signed = 0, Merge = 1, Unsigned = 2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Move {
    pub(crate) width: Width,
    pub(crate) kind: Kind,
    pub(crate) rd: Reg,
    pub(crate) rn: Reg,
    pub(crate) rotate: u8,
    pub(crate) end: u8,
    pub(crate) masks: Masks,
}

impl Move {
    pub(crate) fn decode(word: u32) -> Result<Self, &'static str> {
        let width = Width::new(byte(word, 31, 1));
        let rotate = byte(word, 16, 6);
        let end = byte(word, 10, 6);
        if width == Width::W32 && (rotate | end) >= 32 {
            return Err("bitfield (reserved immr/imms bit 5)\0");
        }
        Ok(Self {
            width,
            kind: Kind::new(byte(word, 29, 2)),
            rd: Reg::new(byte(word, 0, 5)),
            rn: Reg::new(byte(word, 5, 5)),
            rotate,
            end,
            masks: Masks::bitfield(width, rotate, end),
        })
    }

    pub(crate) fn store(self) -> Insn {
        Insn {
            op: Op::BFM,
            sf: self.width.code(),
            a: self.kind.code(),
            rd: self.rd.number(),
            rn: self.rn.number(),
            rm: self.rotate,
            ra: self.end,
            imm: self.masks.write.cast_signed(),
            imm2: self.masks.transfer.cast_signed(),
            ..EMPTY
        }
    }

    #[inline]
    pub(crate) fn of(i: &Insn) -> Self {
        Self {
            width: Width::new(i.sf),
            kind: Kind::new(i.a),
            rd: Reg::new(i.rd),
            rn: Reg::new(i.rn),
            rotate: i.rm,
            end: i.ra,
            masks: Masks { write: i.imm.cast_unsigned(), transfer: i.imm2.cast_unsigned() },
        }
    }
}

#[inline]
pub fn execute(i: &Insn, st: &mut CpuState) -> Flow {
    let Move { width, kind, rd, rn, rotate, end, masks } = Move::of(i);
    let src = st.x_or_zero(rn);
    let field = rotate_right(width, src, u32::from(rotate)) & masks.write & masks.transfer;
    let value = match kind {
        Kind::Signed if src.wrapping_shr(u32::from(end)) & 1 != 0 => field | width.truncate(!masks.transfer),
        Kind::Signed | Kind::Unsigned => field,
        Kind::Merge => field | (width.truncate(st.x_or_zero(rd)) & !(masks.write & masks.transfer)),
    };
    st.set_x_or_zero(rd, value);
    Flow::Next
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Extract {
    pub(crate) width: Width,
    pub(crate) rd: Reg,
    pub(crate) rn: Reg,
    pub(crate) rm: Reg,
    pub(crate) lsb: u8,
}

impl Extract {
    pub(crate) fn decode(word: u32) -> Self {
        Self {
            width: Width::new(byte(word, 31, 1)),
            rd: Reg::new(byte(word, 0, 5)),
            rn: Reg::new(byte(word, 5, 5)),
            rm: Reg::new(byte(word, 16, 5)),
            lsb: byte(word, 10, 6),
        }
    }

    pub(crate) fn store(self) -> Insn {
        Insn { op: Op::EXTR, sf: self.width.code(), rd: self.rd.number(), rn: self.rn.number(), rm: self.rm.number(), ra: self.lsb, ..EMPTY }
    }

    #[inline]
    pub(crate) fn of(i: &Insn) -> Self {
        Self { width: Width::new(i.sf), rd: Reg::new(i.rd), rn: Reg::new(i.rn), rm: Reg::new(i.rm), lsb: i.ra }
    }
}

#[inline]
pub fn extract(i: &Insn, st: &mut CpuState) -> Flow {
    let Extract { width, rd, rn, rm, lsb } = Extract::of(i);
    let (hi, lo) = (st.x_or_zero(rn), st.x_or_zero(rm));
    let shift = u32::from(lsb);
    let result = match width {
        Width::W32 => u64::from(low32(((hi << 32) | u64::from(low32(lo))).wrapping_shr(shift))),
        Width::X64 if shift == 0 => lo,
        Width::X64 => lo.wrapping_shr(shift) | hi.wrapping_shl(shift.wrapping_neg()),
    };
    st.set_x_or_zero(rd, result);
    Flow::Next
}

#[test]
fn moves_and_extracts() -> Result<(), crate::Error> {
    for (word, value) in [
        (0x9340_0820, !2),
        (0xd340_0820, 5),
        (0xb37f_0820, 10),
        (0x3300_0820, 5),
        (0x9340_0be0, 0),
        (0xd340_083f, 0),
        (0x93c2_0020, 1),
        (0x93c2_0420, 1 << 63),
        (0x1382_0420, 1 << 31),
        (0x93df_0420, 1 << 63),
        (0x93c2_03e0, 1),
        (0x93c2_003f, 0),
    ] {
        super::check_registers(word, value, 0x100, 3)?;
    }
    Ok(())
}

#[test]
fn stored_operands_round_trip() -> Result<(), &'static str> {
    let op = Move::decode(0xb37f_0820)?;
    assert_eq!(Move::of(&op.store()), op);
    let op = Extract::decode(0x93df_fc20);
    assert_eq!(Extract::of(&op.store()), op);
    Ok(())
}
