//! Decode operands once into a typed value shared by the interpreter and emitter.
//! Register the Op in decode.rs (all_ops!) and decode the word in int/other.rs.
//! Dispatch in dispatch.rs (a64_arms!) and emit in jit/int.rs (insn and addsub_inputs).
//! Register new instruction classes in classes.rs (classes!).
//! Compute flags only on demand. Resolve Rd 31 through Reg31::destination.
//! Test register 31 in each operand position against fixed register and flag values.
#![forbid(unsafe_code)]

use super::{Flags, Reg31};
use crate::bits::{bit, byte, field, low32, operand, sum, Cond, Extend, Nzcv, Reg, Shift, Sum, Width};
use crate::decode::{Insn, Op, EMPTY};
use crate::state::{CpuState, Flow};

operand!(Arith, 1, Add = 0, Sub = 1);

impl Arith {
    #[inline]
    fn rhs(self, b: u64) -> u64 {
        match self {
            Self::Add => b,
            Self::Sub => !b,
        }
    }

    #[inline]
    fn apply(self, width: Width, a: u64, b: u64) -> Sum {
        // Subtraction adds the complement with carry set. SBC takes that carry from PSTATE instead.
        match self {
            Self::Add => sum(width, a, b, false),
            Self::Sub => sum(width, a, self.rhs(b), true),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AddSub {
    pub(crate) width: Width,
    pub(crate) arith: Arith,
    pub(crate) flags: Flags,
    pub(crate) rd: Reg,
    pub(crate) rn: Reg,
}

impl AddSub {
    fn decode(word: u32) -> Self {
        Self {
            width: Width::new(byte(word, 31, 1)),
            arith: Arith::new(byte(word, 30, 1)),
            flags: Flags::new(byte(word, 29, 1)),
            rd: Reg::new(byte(word, 0, 5)),
            rn: Reg::new(byte(word, 5, 5)),
        }
    }

    #[inline]
    pub(crate) fn destination(self, form: Reg31) -> Reg31 {
        form.destination(self.flags)
    }

    #[inline]
    fn write(self, st: &mut CpuState, form: Reg31, result: Sum) {
        if self.flags == Flags::Set {
            st.set_flags(result.flags());
        }
        self.destination(form).write(st, self.rd, result.value);
    }

    // Without forced inlining, shifted SUB took 1.12x as long on wasm32.
    #[inline(always)]
    fn execute(self, st: &mut CpuState, form: Reg31, rhs: u64) -> Flow {
        let lhs = form.read(st, self.rn);
        self.width.specialize(|width| self.write(st, form, self.arith.apply(width, lhs, rhs)));
        Flow::Next
    }

    fn store(self, op: Op, rm: u8) -> Insn {
        Insn { op, sf: self.width.code(), a: self.arith.code(), b: self.flags.code(), rd: self.rd.number(), rn: self.rn.number(), rm, ..EMPTY }
    }

    #[inline]
    pub(crate) fn of(i: &Insn) -> Self {
        Self { width: Width::new(i.sf), arith: Arith::new(i.a), flags: Flags::new(i.b), rd: Reg::new(i.rd), rn: Reg::new(i.rn) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Immediate {
    pub(crate) op: AddSub,
    pub(crate) value: u64,
}

impl Immediate {
    pub(crate) const REG31: Reg31 = Reg31::Sp;

    pub(crate) fn decode(word: u32) -> Self {
        let value = u64::from(field(word, 10, 12)) << if bit(word, 22) { 12 } else { 0 };
        Self { op: AddSub::decode(word), value }
    }

    pub(crate) fn dispatch(self) -> Op {
        match (self.op.width, self.op.flags, self.op.arith) {
            (_, Flags::Set, Arith::Sub) if self.op.rd.number() == 31 => Op::CMP_IMM,
            (Width::X64, Flags::Keep, Arith::Add) => Op::ADD_IMM_X,
            (Width::X64, Flags::Keep, Arith::Sub) => Op::SUB_IMM_X,
            (Width::W32, _, _) | (_, Flags::Set, _) => Op::ADDI,
        }
    }

    pub(crate) fn store(self) -> Insn {
        Insn { imm: self.value.cast_signed(), ..self.op.store(Op::ADDI, 0) }
    }

    #[inline]
    pub(crate) fn of(i: &Insn) -> Self {
        Self { op: AddSub::of(i), value: i.imm.cast_unsigned() }
    }
}

#[inline]
pub fn immediate(i: &Insn, st: &mut CpuState) -> Flow {
    let Immediate { op, value } = Immediate::of(i);
    op.execute(st, Immediate::REG31, value)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Shifted {
    pub(crate) op: AddSub,
    pub(crate) rm: Reg,
    pub(crate) shift: Shift,
    pub(crate) amount: u32,
}

impl Shifted {
    pub(crate) const REG31: Reg31 = Reg31::Zero;

    pub(crate) fn decode(word: u32) -> Result<Self, &'static str> {
        let op = AddSub::decode(word);
        let shift = Shift::new(byte(word, 22, 2));
        let amount = field(word, 10, 6);
        if shift == Shift::Ror {
            return Err("ADD/SUB shifted (ROR reserved)\0");
        }
        if amount >= op.width.bits() {
            return Err("ADD/SUB shifted (reserved amount)\0");
        }
        Ok(Self { op, rm: Reg::new(byte(word, 16, 5)), shift, amount })
    }

    pub(crate) fn store(self) -> Insn {
        Insn { c: self.shift.code(), imm: i64::from(self.amount), ..self.op.store(Op::ADDR, self.rm.number()) }
    }

    #[inline]
    pub(crate) fn of(i: &Insn) -> Self {
        Self { op: AddSub::of(i), rm: Reg::new(i.rm), shift: Shift::new(i.c), amount: low32(i.imm.cast_unsigned()) }
    }
}

// Without forced inlining, wasm32 SUB took 1.60x as long.
#[inline(always)]
pub fn shifted(i: &Insn, st: &mut CpuState) -> Flow {
    let Shifted { op, rm, shift, amount } = Shifted::of(i);
    let b = shift.immediate(op.width, st.x_or_zero(rm), amount);
    op.execute(st, Shifted::REG31, b)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Extended {
    pub(crate) op: AddSub,
    pub(crate) rm: Reg,
    pub(crate) extend: Extend,
    pub(crate) left: u32,
}

impl Extended {
    pub(crate) const REG31: Reg31 = Reg31::Sp;

    pub(crate) fn decode(word: u32) -> Result<Self, &'static str> {
        let left = field(word, 10, 3);
        if left > 4 {
            return Err("ADD/SUB extended (shift > 4)\0");
        }
        Ok(Self { op: AddSub::decode(word), rm: Reg::new(byte(word, 16, 5)), extend: Extend::new(byte(word, 13, 3)), left })
    }

    pub(crate) fn store(self) -> Insn {
        Insn { c: self.extend.code(), imm: i64::from(self.left), ..self.op.store(Op::ADDX, self.rm.number()) }
    }

    #[inline]
    pub(crate) fn of(i: &Insn) -> Self {
        Self { op: AddSub::of(i), rm: Reg::new(i.rm), extend: Extend::new(i.c), left: low32(i.imm.cast_unsigned()) }
    }
}

// Without forced inlining, native ADD with SXTW took 1.34x as long.
#[inline(always)]
pub fn extended(i: &Insn, st: &mut CpuState) -> Flow {
    let Extended { op, rm, extend, left } = Extended::of(i);
    let b = extend.apply(st.x_or_zero(rm), left);
    op.execute(st, Extended::REG31, b)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Carry {
    pub(crate) op: AddSub,
    pub(crate) rm: Reg,
}

impl Carry {
    pub(crate) fn decode(word: u32) -> Result<Self, &'static str> {
        if field(word, 10, 6) != 0 {
            return Err("ADC/SBC\0");
        }
        Ok(Self { op: AddSub::decode(word), rm: Reg::new(byte(word, 16, 5)) })
    }

    pub(crate) fn store(self) -> Insn {
        self.op.store(Op::ADC, self.rm.number())
    }

    #[inline]
    pub(crate) fn of(i: &Insn) -> Self {
        Self { op: AddSub::of(i), rm: Reg::new(i.rm) }
    }
}

// Without forced inlining, wasm32 ADC took 1.15x as long.
#[inline(always)]
pub fn carry(i: &Insn, st: &mut CpuState) -> Flow {
    let Carry { op, rm } = Carry::of(i);
    let b = st.x_or_zero(rm);
    let rhs = op.arith.rhs(b);
    let a = st.x_or_zero(op.rn);
    op.width.specialize(|width| op.write(st, Reg31::Zero, sum(width, a, rhs, st.carry())));
    Flow::Next
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Rhs {
    Register(Reg),
    Immediate(u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CondCompare {
    pub(crate) width: Width,
    pub(crate) arith: Arith,
    pub(crate) rn: Reg,
    pub(crate) rhs: Rhs,
    pub(crate) cond: Cond,
    pub(crate) otherwise: Nzcv,
}

impl CondCompare {
    const IMMEDIATE: u8 = 1;

    pub(crate) fn decode(word: u32) -> Self {
        let operand = byte(word, 16, 5);
        Self {
            width: Width::new(byte(word, 31, 1)),
            arith: Arith::new(byte(word, 30, 1)),
            rn: Reg::new(byte(word, 5, 5)),
            rhs: if bit(word, 11) { Rhs::Immediate(u64::from(operand)) } else { Rhs::Register(Reg::new(operand)) },
            cond: Cond::new(byte(word, 12, 4)),
            otherwise: Nzcv::new(byte(word, 0, 4)),
        }
    }

    pub(crate) fn store(self) -> Insn {
        let i = Insn {
            op: Op::CCMP,
            sf: self.width.code(),
            rn: self.rn.number(),
            a: self.arith.code(),
            b: self.cond.code(),
            c: self.otherwise.code(),
            ..EMPTY
        };
        match self.rhs {
            Rhs::Register(r) => Insn { rm: r.number(), ..i },
            Rhs::Immediate(value) => Insn { ra: Self::IMMEDIATE, imm: value.cast_signed(), ..i },
        }
    }

    #[inline]
    pub(crate) fn of(i: &Insn) -> Self {
        Self {
            width: Width::new(i.sf),
            arith: Arith::new(i.a),
            rn: Reg::new(i.rn),
            rhs: if i.ra == Self::IMMEDIATE { Rhs::Immediate(i.imm.cast_unsigned()) } else { Rhs::Register(Reg::new(i.rm)) },
            cond: Cond::new(i.b),
            otherwise: Nzcv::new(i.c),
        }
    }
}

// Without forced inlining, native CCMP took 1.40x as long.
#[inline(always)]
pub fn cond_compare(i: &Insn, st: &mut CpuState) -> Flow {
    let x = CondCompare::of(i);
    if x.cond.holds(st.pstate) {
        let a = st.x_or_zero(x.rn);
        let b = match x.rhs {
            Rhs::Register(r) => st.x_or_zero(r),
            Rhs::Immediate(value) => value,
        };
        x.width.specialize(|width| st.set_flags(x.arith.apply(width, a, b).flags()));
    } else {
        st.set_flags(x.otherwise);
    }
    Flow::Next
}

// The generic immediate path took 1.35x as long for CMP on wasm32.
#[inline]
pub fn compare(i: &Insn, st: &mut CpuState) -> Flow {
    let Immediate { op, value } = Immediate::of(i);
    let cmp = AddSub { arith: Arith::Sub, flags: Flags::Set, rd: Reg::new(31), ..op };
    cmp.execute(st, Immediate::REG31, value)
}

// The generic immediate path took 1.61x as long for 64-bit ADD on native.
#[inline]
pub fn update(i: &Insn, st: &mut CpuState, arith: Arith) -> Flow {
    let Immediate { op, value } = Immediate::of(i);
    let update = AddSub { width: Width::X64, arith, flags: Flags::Keep, ..op };
    update.execute(st, Immediate::REG31, value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bits::{ones, plain_sum};

    #[test]
    fn stored_operands_round_trip() -> Result<(), &'static str> {
        let immediate = Immediate::decode(0xf17f_ffff);
        let shifted = Shifted::decode(0x8b82_fc1f)?;
        let extended = Extended::decode(0x6b22_d3e4)?;
        let carry = Carry::decode(0xfa02_0023)?;
        assert_eq!(immediate, Immediate::of(&immediate.store()));
        assert_eq!(shifted, Shifted::of(&shifted.store()));
        assert_eq!(extended, Extended::of(&extended.store()));
        assert_eq!(carry, Carry::of(&carry.store()));
        for word in [0xfa42_1024, 0x3a5f_e80f] {
            let compare = CondCompare::decode(word);
            assert_eq!(compare, CondCompare::of(&compare.store()));
        }
        Ok(())
    }

    #[test]
    fn edge_flags() {
        for width in [Width::W32, Width::X64] {
            let max = ones(width.bits());
            let min = 1 << (width.bits() - 1);
            let cases = [
                (Arith::Add.apply(width, 0, 0), plain_sum(width, 0, 0, false)),
                (Arith::Add.apply(width, max, 1), plain_sum(width, max, 1, false)),
                (Arith::Sub.apply(width, min, 1), plain_sum(width, min, !1, true)),
                (sum(width, max, 0, true), plain_sum(width, max, 0, true)),
            ];
            for (result, expected) in cases {
                assert_eq!((result.value, result.flags()), expected);
            }
        }
    }
}

#[cfg(any(test, kani))]
fn check_subtraction(width: Width, a: u64, b: u64) {
    let result = Arith::Sub.apply(width, a, b);
    let (a, b) = (width.truncate(a), width.truncate(b));
    let value = width.truncate(a.wrapping_sub(b));
    let signed = |v| i128::from(crate::bits::sign_extend(v, width.bits()));
    let overflow = signed(a) - signed(b) != signed(value);
    let flags = 8 * u8::from(signed(value) < 0) + 4 * u8::from(value == 0) + 2 * u8::from(a >= b) + u8::from(overflow);
    assert!(result.value == value && result.flags() == Nzcv::new(flags));
}

#[test]
fn subtraction_edges() {
    for width in [Width::W32, Width::X64] {
        let min = 1 << (width.bits() - 1);
        for a in [0, 1, min - 1, min, u64::MAX] {
            for b in [0, 1, min - 1, min, u64::MAX] {
                check_subtraction(width, a, b);
            }
        }
    }
}

#[cfg(kani)]
#[kani::proof]
fn subtraction_matches_reference() {
    let (a, b) = kani::any();
    let width = Width::new(kani::any());
    check_subtraction(width, a, b);
    kani::cover!(a == 1 << 63 && b == 1 && width == Width::X64);
}

#[test]
fn register_31() -> Result<(), crate::Error> {
    for (word, x0, sp, flags) in [
        (0x1100_07e0, 0x101, 0x100, 3), // add w0, wsp, #1
        (0x1100_043f, 0, 6, 3),         // add wsp, w1, #1
        (0xd100_07e0, 0xff, 0x100, 3),  // sub x0, sp, #1
        (0xd100_043f, 0, 4, 3),         // sub sp, x1, #1
        (0x9100_07e0, 0x101, 0x100, 3), // add x0, sp, #1
        (0x9100_043f, 0, 6, 3),         // add sp, x1, #1
        (0xb100_043f, 0, 0x100, 0),     // adds xzr, x1, #1
        (0xf100_07ff, 0, 0x100, 2),     // cmp sp, #1
        (0x7104_03ff, 0, 0x100, 6),     // cmp wsp, #0x100
        (0x8b22_63e0, 0x101, 0x100, 3), // add x0, sp, x2, uxtx
        (0x8b22_603f, 0, 6, 3),         // add sp, x1, x2, uxtx
        (0xab22_603f, 0, 0x100, 0),     // adds xzr, x1, x2, uxtx
        (0x8b3f_6020, 5, 0x100, 3),     // add x0, x1, xzr, uxtx
        (0x8b02_03e0, 1, 0x100, 3),     // add x0, xzr, x2
        (0x8b02_003f, 0, 0x100, 3),     // add xzr, x1, x2
        (0x8b1f_0020, 5, 0x100, 3),     // add x0, x1, xzr
        (0x9a02_03e0, 2, 0x100, 3),     // adc x0, xzr, x2
        (0x9a02_003f, 0, 0x100, 3),     // adc xzr, x1, x2
        (0x9a1f_0020, 6, 0x100, 3),     // adc x0, x1, xzr
        (0xfa42_e3e0, 0, 0x100, 8),     // ccmp xzr, x2, #0, al
        (0xfa5f_e020, 0, 0x100, 2),     // ccmp x1, xzr, #0, al
        (0xfa41_ebe0, 0, 0x100, 8),     // ccmp xzr, #1, #0, al
    ] {
        super::check_registers(word, x0, sp, flags)?;
    }
    Ok(())
}
