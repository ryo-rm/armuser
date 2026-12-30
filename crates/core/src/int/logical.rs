#![forbid(unsafe_code)]

use super::{bitfield::Masks, Flags, Reg31};
use crate::bits::{bit, byte, field, low32, nz, operand, Reg, Shift, Width};
use crate::decode::{Insn, Op, EMPTY};
use crate::state::{CpuState, Flow};

operand!(Logic, 3, And = 0, Orr = 1, Eor = 2, Ands = 3);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Logical {
    pub(crate) width: Width,
    pub(crate) logic: Logic,
    pub(crate) rn: Reg,
    pub(crate) rd: Reg,
}

impl Logical {
    fn decode(word: u32) -> Self {
        Self {
            width: Width::new(byte(word, 31, 1)),
            logic: Logic::new(byte(word, 29, 2)),
            rn: Reg::new(byte(word, 5, 5)),
            rd: Reg::new(byte(word, 0, 5)),
        }
    }

    fn store(self, op: Op) -> Insn {
        Insn { op, sf: self.width.code(), a: self.logic.code(), rn: self.rn.number(), rd: self.rd.number(), ..EMPTY }
    }

    #[inline]
    pub(crate) fn of(i: &Insn) -> Self {
        Self { width: Width::new(i.sf), logic: Logic::new(i.a), rn: Reg::new(i.rn), rd: Reg::new(i.rd) }
    }

    #[inline]
    pub(crate) fn flags(self) -> Flags {
        match self.logic {
            Logic::And | Logic::Orr | Logic::Eor => Flags::Keep,
            Logic::Ands => Flags::Set,
        }
    }

    #[inline]
    pub(crate) fn destination(self, form: Reg31) -> Reg31 {
        form.destination(self.flags())
    }

    #[inline]
    fn apply(self, st: &mut CpuState, rhs: u64, form: Reg31) -> Flow {
        let lhs = st.x_or_zero(self.rn);
        let target = self.destination(form);
        self.width.specialize(|width| {
            let value = width.truncate(match self.logic {
                Logic::And | Logic::Ands => lhs & rhs,
                Logic::Orr => lhs | rhs,
                Logic::Eor => lhs ^ rhs,
            });
            if self.flags() == Flags::Set {
                st.set_flags(nz(width, value));
            }
            target.write(st, self.rd, value);
        });
        Flow::Next
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Immediate {
    pub(crate) op: Logical,
    pub(crate) mask: u64,
}

impl Immediate {
    pub(crate) const RD31: Reg31 = Reg31::Sp;

    pub(crate) fn decode(word: u32) -> Result<Self, &'static str> {
        let op = Logical::decode(word);
        let mask = Masks::immediate(word, op.width).ok_or("logical immediate (reserved)\0")?;
        Ok(Self { op, mask })
    }

    pub(crate) fn dispatch(self) -> Op {
        match self.op.logic {
            Logic::And => Op::AND_IMM,
            Logic::Orr => Op::ORR_IMM,
            Logic::Eor => Op::EOR_IMM,
            Logic::Ands => Op::ANDS_IMM,
        }
    }

    pub(crate) fn store(self) -> Insn {
        Insn { imm: self.mask.cast_signed(), ..self.op.store(Op::LOGI) }
    }

    #[inline]
    pub(crate) fn of(i: &Insn) -> Self {
        Self { op: Logical::of(i), mask: i.imm.cast_unsigned() }
    }
}

#[inline]
pub fn specialized(i: &Insn, st: &mut CpuState, logic: Logic) -> Flow {
    let Immediate { op, mask } = Immediate::of(i);
    Logical { logic, ..op }.apply(st, mask, Immediate::RD31)
}

#[inline]
pub fn immediate(i: &Insn, st: &mut CpuState) -> Flow {
    let Immediate { op, mask } = Immediate::of(i);
    op.apply(st, mask, Immediate::RD31)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Shifted {
    pub(crate) op: Logical,
    pub(crate) rm: Reg,
    pub(crate) shift: Shift,
    pub(crate) amount: u32,
    pub(crate) invert: bool,
}

impl Shifted {
    pub(crate) const RD31: Reg31 = Reg31::Zero;

    pub(crate) fn decode(word: u32) -> Result<Self, &'static str> {
        let op = Logical::decode(word);
        let amount = field(word, 10, 6);
        if amount >= op.width.bits() {
            return Err("logical shifted register (reserved amount)\0");
        }
        Ok(Self { op, rm: Reg::new(byte(word, 16, 5)), shift: Shift::new(byte(word, 22, 2)), amount, invert: bit(word, 21) })
    }

    pub(crate) fn store(self) -> Insn {
        Insn { rm: self.rm.number(), b: u8::from(self.invert), c: self.shift.code(), imm: i64::from(self.amount), ..self.op.store(Op::LOGR) }
    }

    #[inline]
    pub(crate) fn of(i: &Insn) -> Self {
        Self { op: Logical::of(i), rm: Reg::new(i.rm), shift: Shift::new(i.c), amount: low32(i.imm.cast_unsigned()), invert: i.b != 0 }
    }
}

// Without forced inlining, shifted AND took 1.50x as long on wasm32.
#[inline(always)]
pub fn shifted(i: &Insn, st: &mut CpuState) -> Flow {
    let Shifted { op, rm, shift, amount, invert } = Shifted::of(i);
    let rhs = shift.immediate(op.width, st.x_or_zero(rm), amount);
    op.apply(st, if invert { !rhs } else { rhs }, Shifted::RD31)
}

#[test]
fn register_31_and_flags() -> Result<(), crate::Error> {
    for (word, x0, sp, flags) in [
        (0xb240_03e0, 1, 0x100, 3),           // orr x0, xzr, #1
        (0x9240_003f, 0, 1, 3),               // and sp, x1, #1
        (0x7201_0060, 0x8000_0000, 0x100, 8), // ands w0, w3, #0x80000000
        (0xf240_03ff, 0, 0x100, 4),           // tst xzr, #1
        (0xf240_003f, 0, 0x100, 0),           // tst x1, #1
        (0xd240_0020, 4, 0x100, 3),           // eor x0, x1, #1
        (0x8a02_003f, 0, 0x100, 3),           // and xzr, x1, x2
        (0xaa02_03e0, 1, 0x100, 3),           // orr x0, xzr, x2
        (0xca1f_0020, 5, 0x100, 3),           // eor x0, x1, xzr
        (0xea02_043f, 0, 0x100, 4),           // tst x1, x2, lsl #1
        (0x8a22_0020, 4, 0x100, 3),           // bic x0, x1, x2
        (0x6a3f_0060, 0x8000_0000, 0x100, 8), // bics w0, w3, wzr
        (0xea22_003f, 0, 0x100, 0),           // bics xzr, x1, x2
        (0x2a3f_03e0, 0xffff_ffff, 0x100, 3), // orn w0, wzr, wzr
        (0xca22_0020, !4, 0x100, 3),          // eon x0, x1, x2
        (0x6ae2_0040, 0, 0x100, 4),           // bics w0, w2, w2, ror #0
    ] {
        super::check_registers(word, x0, sp, flags)?;
    }
    Ok(())
}

#[test]
fn stored_operands_round_trip() -> Result<(), &'static str> {
    let immediate = Immediate::decode(0xf241_003f)?;
    let shifted = Shifted::decode(0xeae2_fc3f)?;
    assert_eq!(immediate, Immediate::of(&immediate.store()));
    assert_eq!(shifted, Shifted::of(&shifted.store()));
    Ok(())
}
