//! Operands of the move and structure forms stored by simd.rs.
//! A lane is a byte offset within one vector. A structure wraps from V31 to V0.
#![forbid(unsafe_code)]

use super::emit::V_OFF;
use crate::bits::{low32, Reg};
use crate::decode::{Insn, Op};
use crate::mem_ops::Direction;
use crate::simd_int::{Length, Size};
use crate::simd_operands::Registers;

pub(super) fn vector_offset(reg: Reg) -> u32 {
    V_OFF + 16 * u32::from(reg.number())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Lane {
    pub size: Size,
    pub offset: u32,
}

impl Lane {
    pub fn new(size: Size, index: u32) -> Self {
        Self { size, offset: (index << size.code()) & 15 }
    }

    pub fn at(self, reg: Reg) -> u32 {
        vector_offset(reg) + self.offset
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Arrangement {
    Contiguous,
    Interleaved,
    Element(Lane),
    Replicate,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Writeback {
    None,
    Immediate(i64),
    Register(Reg),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Structure {
    pub base: Reg,
    pub first: Reg,
    pub count: u8,
    pub direction: Direction,
    pub arrangement: Arrangement,
    pub length: Length,
    pub size: Size,
    pub writeback: Writeback,
}

impl Structure {
    pub fn of(i: &Insn) -> Option<Self> {
        if !(1..=4).contains(&i.a) {
            return None;
        }
        let Registers { rd, rn, rm } = Registers::of(i);
        let size = Size::new(i.b);
        let arrangement = match (i.op, i.ra) {
            (Op::VLDST, 0) => Arrangement::Contiguous,
            (Op::VLDST, _) => Arrangement::Interleaved,
            (Op::VLDSTS, 0) => Arrangement::Element(Lane::new(size, low32(i.imm.cast_unsigned()))),
            (Op::VLDSTS, _) => Arrangement::Replicate,
            _ => return None,
        };
        let writeback = match i.imm2 & 3 {
            0 => Writeback::None,
            1 => Writeback::Immediate(i.imm2 >> 8),
            _ => Writeback::Register(rm),
        };
        Some(Self { base: rn, first: rd, count: i.a, direction: Direction::new(i.sf), arrangement, length: Length::new(i.c), size, writeback })
    }

    pub fn register(self, index: u8) -> Reg {
        Reg::new(self.first.number().wrapping_add(index))
    }

    pub fn bytes(self) -> u32 {
        match self.arrangement {
            Arrangement::Element(_) | Arrangement::Replicate => 1 << self.size.code(),
            Arrangement::Contiguous | Arrangement::Interleaved => 8 << self.length.code(),
        }
    }
}
