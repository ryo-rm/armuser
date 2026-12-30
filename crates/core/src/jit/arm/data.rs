#![forbid(unsafe_code)]
use crate::jit::wasm::*;

use super::*;
use crate::bits::{Shift, Width};
use crate::int::arith::Arith;
use crate::int::Flags as Update;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ShiftCount {
    Previous,
    Full,
}

impl Arm<'_, '_> {
    fn arm_flags(&mut self, mask: i64) {
        self.get(ST);
        self.get(ST);
        self.mem(I32_LOAD, APSR_OFFSET);
        self.i32c(mask);
        self.op(I32_AND);
        self.get(F);
        self.op(I32_OR);
        self.mem(I32_STORE, APSR_OFFSET);
    }

    pub(super) fn arm_multiply(&mut self, cond: u8, m: a32::Multiply) {
        use a32::Product;
        self.arm_condition(cond);
        let long = if let Product::Long { low, signed, accumulate } = m.product {
            self.arm_long_multiply(m, (low, signed, accumulate));
            true
        } else {
            if let Product::Subtract(reg) = m.product {
                self.arm_reg(reg);
            }
            self.arm_reg(m.x);
            self.arm_reg(m.y);
            self.op(I32_MUL);
            if let Product::Low { accumulate: Some(reg) } = m.product {
                self.arm_reg(reg);
                self.op(I32_ADD);
            } else if matches!(m.product, Product::Subtract(_)) {
                self.op(I32_SUB);
            }
            self.op(I64_EXTEND_I32_U);
            self.set(R);
            false
        };
        self.get(ST);
        self.get(R);
        if long {
            self.i64c(32);
            self.op(I64_SHR_U);
        }
        self.op(I32_WRAP_I64);
        self.mem(I32_STORE, Self::arm_offset(m.dst));
        if m.flags != Flags::Never {
            self.nz(if long { Width::X64 } else { Width::W32 });
            self.set(F);
            self.arm_flags(0x3fff_ffff);
        }
        if cond < 14 {
            self.end();
        }
    }

    pub(super) fn arm_operand_ok(op: Operand) -> bool {
        !matches!(op, Operand::Register(15) | Operand::Shift { reg: 15, .. } | Operand::Shift { count: Count::Register(15), .. })
    }

    fn arm_carry(&mut self) {
        self.get(ST);
        self.mem(I32_LOAD, APSR_OFFSET);
        self.i32c(29);
        self.op(I32_SHR_U);
        self.i32c(1);
        self.op(I32_AND);
    }

    // Leave the shifted value on the stack and, for flag-setting logical
    // operations, the outgoing carry (0 or 1) in F.
    pub(super) fn arm_operand(&mut self, op: Operand, outgoing: CarryOut) {
        if outgoing == CarryOut::Set {
            self.arm_carry();
            self.set(F);
        }
        match op {
            Operand::Immediate { value, carry: out } => {
                if let Some(c) = out.filter(|_| outgoing == CarryOut::Set) {
                    self.i32c(i64::from(c));
                    self.set(F);
                }
                self.i32c(i64::from(value));
            }
            Operand::Register(r) => self.arm_reg(r),
            Operand::Shift { reg, kind, count } => {
                self.arm_shifted(reg, (Shift::new(kind), count), outgoing);
            }
        }
    }

    fn arm_shift(&mut self, kind: Shift, count: ShiftCount) {
        // Wasm masks counts. Only rotate has this behavior above 31.
        if kind != Shift::Ror {
            if kind == Shift::Asr {
                self.get(HA);
                self.i32c(31);
                self.op(I32_SHR_S);
            } else {
                self.i32c(0);
            }
        }
        self.get(HA);
        self.get(START);
        if count == ShiftCount::Previous {
            self.i32c(1);
            self.op(I32_SUB);
        }
        self.op(match kind {
            Shift::Lsl => I32_SHL,
            Shift::Lsr => I32_SHR_U,
            Shift::Asr => I32_SHR_S,
            Shift::Ror => I32_ROTR,
        });
        if kind != Shift::Ror {
            self.get(START);
            self.i32c(if count == ShiftCount::Previous { 32 } else { 31 });
            self.op(I32_GT_U);
            self.op(SELECT);
        }
    }

    fn arm_adc(&mut self, arith: Arith, update: Flags) {
        if arith == Arith::Sub {
            self.i32c(-1);
            self.op(I32_XOR);
        }
        self.op(I64_EXTEND_I32_U);
        self.set(B);
        self.op(I64_EXTEND_I32_U);
        self.tee(A);
        self.get(B);
        self.op(I64_ADD);
        self.arm_carry();
        self.op(I64_EXTEND_I32_U);
        self.op(I64_ADD);
        if update != Flags::Never {
            self.tee(R);
            self.i64c(32);
            self.op(I64_SHR_U);
            self.op(I32_WRAP_I64);
            self.i32c(29);
            self.op(I32_SHL);
            self.get(R);
        }
        self.op(I32_WRAP_I64);
        self.op(I64_EXTEND_I32_U);
        self.set(R);
        if update != Flags::Never {
            self.nz(Width::W32);
            self.op(I32_OR);
            self.overflow(Arith::Add, Width::W32);
            self.i32c(28);
            self.op(I32_SHL);
            self.op(I32_OR);
            self.set(F);
        }
    }

    pub(super) fn arm_data_instruction(&mut self, i: a32::Instruction, mode: Mode) -> bool {
        use a32::{classes::Op, control::Control};
        let cond = i.condition;
        let rd = match i.op {
            Ok(Op::Control(Control::Wide { rd, top, imm })) => {
                self.arm_condition(cond);
                self.get(ST);
                self.arm_wide(rd, (top, imm));
                rd
            }
            Ok(Op::Data(Data { op: 13, rhs: Operand::Register(15), dst: Some(Destination::Register(rd)), flags: Flags::Never, .. })) => {
                self.arm_condition(cond);
                self.get(ST);
                self.arm_pc(mode);
                rd
            }
            Ok(Op::Data(Data {
                op: op @ (2 | 4),
                rn: 15,
                rhs: Operand::Immediate { value, .. },
                dst: Some(Destination::Register(rd)),
                flags: Flags::Never,
            })) => {
                self.arm_condition(cond);
                self.get(ST);
                self.arm_pc_relative(mode, op, value);
                rd
            }
            Ok(Op::Data(mut d)) => {
                if self.it != 0 && d.flags == Flags::OutsideIt {
                    d.flags = Flags::Never;
                }
                return self.arm_data(cond, d);
            }
            _ => return false,
        };
        self.mem(I32_STORE, Self::arm_offset(rd));
        if cond < 14 {
            self.end();
        }
        true
    }

    fn arm_pc_relative(&mut self, mode: Mode, op: u8, value: u32) {
        self.arm_pc(mode);
        if mode.thumb() {
            self.i32c(-4);
            self.op(I32_AND);
        }
        self.i32c(i64::from(value));
        self.op(if op == 4 { I32_ADD } else { I32_SUB });
    }

    fn arm_data(&mut self, cond: u8, d: Data) -> bool {
        let flags = d.flags != Flags::Never;
        if (d.rn == 15 && !matches!(d.op, 13 | 15))
            || !matches!(d.dst, None | Some(Destination::Register(_)))
            || d.op > 16
            || !Self::arm_operand_ok(d.rhs)
        {
            return false;
        }
        let arithmetic = matches!(d.op, 2..=7 | 10 | 11);
        self.arm_condition(cond);
        if !matches!(d.op, 3 | 7 | 13 | 15) {
            self.arm_reg(d.rn);
        }
        self.arm_operand(d.rhs, if flags && !arithmetic { CarryOut::Set } else { CarryOut::Ignore });
        if matches!(d.op, 3 | 7) {
            self.arm_reg(d.rn);
        }
        if matches!(d.op, 5..=7) {
            self.arm_adc(if d.op == 5 { Arith::Add } else { Arith::Sub }, d.flags);
        } else if arithmetic {
            self.addsub(if matches!(d.op, 2 | 3 | 10) { Arith::Sub } else { Arith::Add }, Width::W32, if flags { Update::Set } else { Update::Keep });
        } else {
            self.arm_logic(d);
        }
        if flags {
            // Logical operations leave V in APSR. A predicated producer can skip the write to F.
            self.local_flags = arithmetic && cond >= 14 && self.it == 0;
            self.arm_flags(if arithmetic { 0x0fff_ffff } else { 0x1fff_ffff });
        }
        if let Some(Destination::Register(rd)) = d.dst {
            self.get(ST);
            self.get(R);
            self.op(I32_WRAP_I64);
            self.mem(I32_STORE, Self::arm_offset(rd));
        }
        if cond < 14 {
            self.end();
        }
        true
    }
    fn arm_long_multiply(&mut self, m: a32::Multiply, (low, signed, accumulate): (u8, bool, a32::Accumulate)) {
        use a32::Accumulate;
        for reg in [m.x, m.y] {
            self.arm_reg(reg);
            self.op(if signed { I64_EXTEND_I32_S } else { I64_EXTEND_I32_U });
        }
        self.op(I64_MUL);
        if accumulate != Accumulate::None {
            self.arm_reg(m.dst);
            self.op(I64_EXTEND_I32_U);
            if accumulate == Accumulate::Pair {
                self.i64c(32);
                self.op(I64_SHL);
            }
            self.op(I64_ADD);
            self.arm_reg(low);
            self.op(I64_EXTEND_I32_U);
            self.op(I64_ADD);
        }
        self.set(R);
        self.get(ST);
        self.get(R);
        self.op(I32_WRAP_I64);
        self.mem(I32_STORE, Self::arm_offset(low));
    }
    fn arm_rrx(&mut self, outgoing: CarryOut) {
        if outgoing == CarryOut::Set {
            self.tee(HA);
            self.i32c(1);
            self.op(I32_AND);
            self.set(F);
            self.get(HA);
        }
        self.i32c(1);
        self.op(I32_SHR_U);
        self.arm_carry();
        self.i32c(31);
        self.op(I32_SHL);
        self.op(I32_OR);
    }
    fn arm_shifted(&mut self, reg: u8, (kind, count): (Shift, Count), outgoing: CarryOut) {
        self.arm_reg(reg);
        if count == Count::Immediate(0) {
            if kind == Shift::Lsl {
                return;
            }
            if kind == Shift::Ror {
                self.arm_rrx(outgoing);
                return;
            }
        }
        self.set(HA);
        match count {
            Count::Immediate(n) => self.i32c(if n == 0 { 32 } else { i64::from(n) }),
            Count::Register(r) => {
                self.arm_reg(r);
                self.i32c(255);
                self.op(I32_AND);
            }
        }
        self.set(START);
        if outgoing == CarryOut::Set {
            self.get(START);
            self.block(IF);
            // Shift by n-1 and take the last bit shifted out.
            self.arm_shift(kind, ShiftCount::Previous);
            if kind == Shift::Lsl {
                self.i32c(31);
                self.op(I32_SHR_U);
            } else {
                self.i32c(1);
                self.op(I32_AND);
            }
            self.set(F);
            self.end();
        }
        self.arm_shift(kind, ShiftCount::Full);
    }
    fn arm_logic(&mut self, d: Data) {
        if matches!(d.op, 14..=16) {
            self.i32c(-1);
            self.op(I32_XOR);
        }
        match d.op {
            0 | 8 | 14 => self.op(I32_AND),
            1 | 9 => self.op(I32_XOR),
            12 | 16 => self.op(I32_OR),
            _ => {}
        }
        self.op(I64_EXTEND_I32_U);
        self.set(R);
        if d.flags != Flags::Never {
            self.nz(Width::W32);
            self.get(F);
            self.i32c(29);
            self.op(I32_SHL);
            self.op(I32_OR);
            self.set(F);
        }
    }
    fn arm_wide(&mut self, rd: u8, (top, imm): (bool, u16)) {
        if top {
            self.arm_reg(rd);
            self.i32c(0xffff);
            self.op(I32_AND);
            self.i32c(i64::from(imm) << 16);
            self.op(I32_OR);
        } else {
            self.i32c(i64::from(imm));
        }
    }
}
