use super::*;

impl Arm<'_, '_> {
    fn arm_flags(&mut self, mask: i64) {
        self.get(ST);
        self.get(ST);
        self.mem(0x28, APSR_OFFSET);
        self.i32c(mask);
        self.op(0x71);
        self.get(F);
        self.op(0x72);
        self.mem(0x36, APSR_OFFSET);
    }

    pub(super) fn arm_multiply(&mut self, cond: u8, m: a32::Multiply) {
        use a32::{Accumulate, Product};
        self.arm_condition(cond);
        let long = if let Product::Long { low, signed, accumulate } = m.product {
            for reg in [m.x, m.y] {
                self.arm_reg(reg);
                self.op(if signed { 0xac } else { 0xad });
            }
            self.op(0x7e);
            if accumulate != Accumulate::None {
                self.arm_reg(m.dst);
                self.op(0xad);
                if accumulate == Accumulate::Pair {
                    self.i64c(32);
                    self.op(0x86);
                }
                self.op(0x7c);
                self.arm_reg(low);
                self.op(0xad);
                self.op(0x7c);
            }
            self.set(R);
            self.get(ST);
            self.get(R);
            self.op(0xa7);
            self.mem(0x36, Self::arm_offset(low));
            true
        } else {
            if let Product::Subtract(reg) = m.product {
                self.arm_reg(reg);
            }
            self.arm_reg(m.x);
            self.arm_reg(m.y);
            self.op(0x6c);
            if let Product::Low { accumulate: Some(reg) } = m.product {
                self.arm_reg(reg);
                self.op(0x6a);
            } else if matches!(m.product, Product::Subtract(_)) {
                self.op(0x6b);
            }
            self.op(0xad);
            self.set(R);
            false
        };
        self.get(ST);
        self.get(R);
        if long {
            self.i64c(32);
            self.op(0x88);
        }
        self.op(0xa7);
        self.mem(0x36, Self::arm_offset(m.dst));
        if m.flags != Flags::Never {
            self.nz(long);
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
        self.mem(0x28, APSR_OFFSET);
        self.i32c(29);
        self.op(0x76);
        self.i32c(1);
        self.op(0x71);
    }

    // Leave the shifted value on the stack and, for flag-setting logical
    // operations, the outgoing carry (0 or 1) in F.
    pub(super) fn arm_operand(&mut self, op: Operand, carry: bool) {
        if carry {
            self.arm_carry();
            self.set(F);
        }
        match op {
            Operand::Immediate { value, carry: out } => {
                if let Some(c) = out.filter(|_| carry) {
                    self.i32c(i64::from(c));
                    self.set(F);
                }
                self.i32c(i64::from(value));
            }
            Operand::Register(r) => self.arm_reg(r),
            Operand::Shift { reg, kind, count } => {
                self.arm_reg(reg);
                if count == Count::Immediate(0) {
                    if kind == 0 {
                        return;
                    }
                    if kind == 3 {
                        if carry {
                            self.tee(HA);
                            self.i32c(1);
                            self.op(0x71);
                            self.set(F);
                            self.get(HA);
                        }
                        self.i32c(1);
                        self.op(0x76);
                        self.arm_carry();
                        self.i32c(31);
                        self.op(0x74);
                        self.op(0x72);
                        return;
                    }
                }
                self.set(HA);
                match count {
                    Count::Immediate(n) => self.i32c(if n == 0 { 32 } else { i64::from(n) }),
                    Count::Register(r) => {
                        self.arm_reg(r);
                        self.i32c(255);
                        self.op(0x71);
                    }
                }
                self.set(START);
                if carry {
                    self.get(START);
                    self.block(0x04);
                    // Shift by n-1 and take the last bit shifted out.
                    self.arm_shift(kind, true);
                    if kind == 0 {
                        self.i32c(31);
                        self.op(0x76);
                    } else {
                        self.i32c(1);
                        self.op(0x71);
                    }
                    self.set(F);
                    self.end();
                }
                self.arm_shift(kind, false);
            }
        }
    }

    fn arm_shift(&mut self, kind: u8, previous: bool) {
        // Wasm masks counts. Only rotate has this behavior above 31.
        if kind < 3 {
            if kind == 2 {
                self.get(HA);
                self.i32c(31);
                self.op(0x75);
            } else {
                self.i32c(0);
            }
        }
        self.get(HA);
        self.get(START);
        if previous {
            self.i32c(1);
            self.op(0x6b);
        }
        self.op(match kind {
            0 => 0x74,
            1 => 0x76,
            2 => 0x75,
            _ => 0x78,
        });
        if kind < 3 {
            self.get(START);
            self.i32c(if previous { 32 } else { 31 });
            self.op(0x4b);
            self.op(0x1b);
        }
    }

    fn arm_adc(&mut self, sub: bool, flags: bool) {
        if sub {
            self.i32c(-1);
            self.op(0x73);
        }
        self.op(0xad);
        self.set(B);
        self.op(0xad);
        self.tee(A);
        self.get(B);
        self.op(0x7c);
        self.arm_carry();
        self.op(0xad);
        self.op(0x7c);
        if flags {
            self.tee(R);
            self.i64c(32);
            self.op(0x88);
            self.op(0xa7);
            self.i32c(29);
            self.op(0x74);
            self.get(R);
        }
        self.op(0xa7);
        self.op(0xad);
        self.set(R);
        if flags {
            self.nz(false);
            self.op(0x72);
            self.overflow(false, false);
            self.i32c(28);
            self.op(0x74);
            self.op(0x72);
            self.set(F);
        }
    }

    pub(super) fn arm_data_instruction(&mut self, i: a32::Instruction, thumb: bool) -> bool {
        use a32::{classes::Op, control::Control};
        let cond = i.condition;
        let rd = match i.op {
            Ok(Op::Control(Control::Wide { rd, top, imm })) => {
                self.arm_condition(cond);
                self.get(ST);
                if top {
                    self.arm_reg(rd);
                    self.i32c(0xffff);
                    self.op(0x71);
                    self.i32c(i64::from(imm) << 16);
                    self.op(0x72);
                } else {
                    self.i32c(i64::from(imm));
                }
                rd
            }
            Ok(Op::Data(Data { op: 13, rhs: Operand::Register(15), dst: Some(Destination::Register(rd)), flags: Flags::Never, .. })) => {
                self.arm_condition(cond);
                self.get(ST);
                self.arm_pc(thumb);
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
                self.arm_pc(thumb);
                if thumb {
                    self.i32c(-4);
                    self.op(0x71);
                }
                self.i32c(i64::from(value));
                self.op(if op == 4 { 0x6a } else { 0x6b });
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
        self.mem(0x36, Self::arm_offset(rd));
        if cond < 14 {
            self.end();
        }
        true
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
        self.arm_operand(d.rhs, flags && !arithmetic);
        if matches!(d.op, 3 | 7) {
            self.arm_reg(d.rn);
        }
        if matches!(d.op, 5..=7) {
            self.arm_adc(d.op != 5, flags);
        } else if arithmetic {
            self.addsub(matches!(d.op, 2 | 3 | 10), false, flags);
        } else {
            if matches!(d.op, 14..=16) {
                self.i32c(-1);
                self.op(0x73);
            }
            match d.op {
                0 | 8 | 14 => self.op(0x71),
                1 | 9 => self.op(0x73),
                12 | 16 => self.op(0x72),
                _ => {}
            }
            self.op(0xad);
            self.set(R);
            if flags {
                self.nz(false);
                self.get(F);
                self.i32c(29);
                self.op(0x74);
                self.op(0x72);
                self.set(F);
            }
        }
        if flags {
            // Logical operations leave V in APSR. A predicated producer can skip the write to F.
            self.local_flags = arithmetic && cond >= 14 && self.it == 0;
            self.arm_flags(if arithmetic { 0x0fff_ffff } else { 0x1fff_ffff });
        }
        if let Some(Destination::Register(rd)) = d.dst {
            self.get(ST);
            self.get(R);
            self.op(0xa7);
            self.mem(0x36, Self::arm_offset(rd));
        }
        if cond < 14 {
            self.end();
        }
        true
    }
}
