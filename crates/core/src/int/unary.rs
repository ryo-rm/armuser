#![forbid(unsafe_code)]

use crate::bits::{byte, field, high32, low32, Reg, Width};
use crate::decode::{Insn, Op};
use crate::state::{CpuState, Flow};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Operation(u8);

impl Operation {
    pub(crate) const RBIT: Self = Self(0);
    pub(crate) const CLZ: Self = Self(1);
    pub(crate) const CLS: Self = Self(2);
    pub(crate) const REV16: Self = Self(16);
    pub(crate) const REV32: Self = Self(32);
    pub(crate) const REV64: Self = Self(64);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Unary {
    pub(crate) width: Width,
    pub(crate) rd: Reg,
    pub(crate) rn: Reg,
    pub(crate) operation: Operation,
}

impl Unary {
    pub(super) fn decode(word: u32) -> Result<Self, &'static str> {
        let width = Width::new(byte(word, 31, 1));
        let operation = match field(word, 10, 6) {
            0 => Operation::RBIT,
            1 => Operation::REV16,
            2 => Operation::REV32,
            3 if width == Width::X64 => Operation::REV64,
            4 => Operation::CLZ,
            5 => Operation::CLS,
            _ => return Err("1-source (reserved)\0"),
        };
        Ok(Self { width, rd: Reg::new(byte(word, 0, 5)), rn: Reg::new(byte(word, 5, 5)), operation })
    }

    pub(super) fn store(self, word: u32) -> Insn {
        let op = if matches!(self.operation, Operation::RBIT | Operation::CLZ | Operation::CLS) { Op::BITS } else { Op::REV };
        let a = self.operation.0;
        Insn { op, rd: self.rd.number(), rn: self.rn.number(), sf: self.width.code(), a, ..Insn::fields(word) }
    }

    #[inline(always)]
    pub(crate) fn of(i: &Insn) -> Self {
        Self { width: Width::new(i.sf), rd: Reg::new(i.rd), rn: Reg::new(i.rn), operation: Operation(i.a) }
    }
}

#[inline(always)]
pub(crate) fn bits(i: &Insn, st: &mut CpuState) -> Flow {
    let op = Unary::of(i);
    let value = st.x_or_zero(op.rn);
    let result = if op.operation == Operation::RBIT {
        match op.width {
            Width::W32 => u64::from(low32(value).reverse_bits()),
            Width::X64 => value.reverse_bits(),
        }
    } else {
        // Count sign copies by comparing adjacent bits. The stop bit excludes the sign itself.
        let bits = if op.operation == Operation::CLS { (value ^ (value << 1)) | 1 } else { value };
        match op.width {
            Width::W32 => u64::from(low32(bits).leading_zeros()),
            Width::X64 => u64::from(bits.leading_zeros()),
        }
    };
    st.set_x_or_zero(op.rd, result);
    Flow::Next
}

#[inline(always)]
pub(crate) fn reverse(i: &Insn, st: &mut CpuState) -> Flow {
    let op = Unary::of(i);
    let value = st.x_or_zero(op.rn);
    let result = match op.operation {
        Operation::REV16 => op.width.truncate(((value & 0x00ff_00ff_00ff_00ff) << 8) | ((value >> 8) & 0x00ff_00ff_00ff_00ff)),
        Operation::REV32 => match op.width {
            Width::W32 => u64::from(low32(value).swap_bytes()),
            Width::X64 => (u64::from(high32(value).swap_bytes()) << 32) | u64::from(low32(value).swap_bytes()),
        },
        _ => value.swap_bytes(),
    };
    st.set_x_or_zero(op.rd, result);
    Flow::Next
}

#[test]
fn unary_registers() -> Result<(), crate::Error> {
    for (word, value) in [
        (0xdac0_0020, 5u64.reverse_bits()),
        (0xdac0_13e0, 64),
        (0x5ac0_1460, 0),
        (0xdac0_1460, 32),
        (0xdac0_07e0, 0),
        (0xdac0_0820, 5 << 24),
        (0xdac0_0c3f, 0),
    ] {
        super::check_registers(word, value, 0x100, 3)?;
    }
    Ok(())
}
