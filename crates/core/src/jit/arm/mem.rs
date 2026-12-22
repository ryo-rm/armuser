use super::*;

impl Arm<'_, '_> {
    // ST, CTX and the wrapping guest address are on the stack. A miss
    // runs the original instruction before any architectural write.
    pub(super) fn arm_address(&mut self, size: u32, write: bool) -> u32 {
        self.op(0xad);
        self.e.i32c((i64::from(size) << 16) | (i64::from(write) << 24) | (i64::from(self.e.frames) << 25));
        self.op(0x10);
        self.u(u64::from(if write { WRITE } else { READ }));
        let host = if WIDE { A } else { F };
        self.tee(host);
        self.op(if WIDE { 0x50 } else { 0x45 });
        self.block(0x04);
        self.arm_call(write);
        self.end();
        host
    }

    fn arm_word(&mut self, host: u32, off: u32, reg: u8, load: bool) {
        if load {
            self.get(ST);
            self.get(host);
            self.mem(0x28, off);
            self.mem(0x36, Self::arm_offset(reg));
        } else {
            self.get(host);
            self.arm_reg(reg);
            self.mem(0x36, off);
        }
    }

    pub(super) fn arm_dual(&mut self, i: a32::Instruction, thumb: bool) -> bool {
        let Ok(a32::classes::Op::Dual(t)) = i.op else {
            return false;
        };
        if !t.load && cfg!(armuser_shared_memory) {
            return false;
        }
        self.arm_condition(i.condition);
        self.arm_source(t.rn, thumb);
        if t.rn == 15 {
            self.i32c(-4);
            self.op(0x71);
        }
        self.arm_operand(t.offset, false);
        self.op(if t.up { 0x6a } else { 0x6b });
        self.set(START);
        if t.pre {
            self.get(START);
        } else {
            self.arm_reg(t.rn);
        }
        self.tee(F);
        self.i32c(3);
        self.op(0x71);
        self.block(0x04);
        self.arm_helper();
        self.end();
        self.get(ST);
        self.get(CTX);
        self.get(F);
        let host = self.arm_address(8, !t.load);
        self.arm_word(host, 0, t.rt, t.load);
        self.arm_word(host, 4, t.rt2, t.load);
        if t.writeback {
            self.get(ST);
            self.get(START);
            self.mem(0x36, Self::arm_offset(t.rn));
        }
        if i.condition < 14 {
            self.end();
        }
        true
    }

    pub(super) fn arm_multiple(&mut self, cond: u8, t: a32::Multiple) -> bool {
        let pc = t.list & 0x8000 != 0;
        if !t.load && (pc || cfg!(armuser_shared_memory)) {
            return false;
        }
        let size = t.list.count_ones() * 4;
        self.arm_condition(cond);
        self.arm_reg(t.rn);
        self.i32c(3);
        self.op(0x71);
        self.block(0x04);
        self.arm_helper();
        self.end();
        self.arm_reg(t.rn);
        self.i32c(i64::from(size));
        self.op(if t.up { 0x6a } else { 0x6b });
        self.set(START);
        self.get(ST);
        self.get(CTX);
        if t.up {
            self.arm_reg(t.rn);
        } else {
            self.get(START);
        }
        if t.pre == t.up {
            self.i32c(4);
            self.op(0x6a);
        }
        // Cross-page lists go through the interpreter, preserving partial
        // effects on faults. A hit covers every register in the list.
        let host = self.arm_address(size, !t.load);
        if pc {
            self.get(host);
            self.mem(0x28, size - 4);
            self.arm_target();
        }
        let mut off = 0;
        for reg in 0..15 {
            if t.list >> reg & 1 == 0 {
                continue;
            }
            self.arm_word(host, off, reg, t.load);
            off += 4;
        }
        if t.writeback {
            self.get(ST);
            self.get(START);
            self.mem(0x36, Self::arm_offset(t.rn));
        }
        if pc {
            self.arm_exchange();
        }
        if cond < 14 {
            self.end();
        }
        true
    }

    pub(super) fn arm_transfer(&mut self, cond: u8, t: Transfer, thumb: bool) -> bool {
        let (reg, write) = match t.direction {
            Direction::Load(Destination::Exchange) if self.it != 0 => (15, false),
            Direction::Load(Destination::Register(r)) => (r, false),
            Direction::Store(r) if r < 15 && !cfg!(armuser_shared_memory) => (r, true),
            _ => return false,
        };
        if !Self::arm_operand_ok(t.offset) {
            return false;
        }
        self.arm_condition(cond);
        self.arm_source(t.rn, thumb);
        if t.rn == 15 && thumb {
            self.i32c(-4);
            self.op(0x71);
        }
        self.arm_operand(t.offset, false);
        // The updated base wraps at 32 bits, before address translation.
        self.op(if t.up { 0x6a } else { 0x6b });
        self.set(START);
        self.get(ST);
        self.get(CTX);
        if t.pre {
            self.get(START);
        } else {
            self.arm_reg(t.rn);
        }
        if reg == 15 {
            self.tee(F);
            self.i32c(3);
            self.op(0x71);
            self.block(0x04);
            self.arm_helper();
            self.end();
            self.get(F);
        }
        let host = self.arm_address(u32::from(t.size), write);
        if write {
            self.get(host);
            self.arm_reg(reg);
            self.mem(
                match t.size {
                    1 => 0x3a,
                    2 => 0x3b,
                    _ => 0x36,
                },
                0,
            );
        } else if reg == 15 {
            self.get(host);
            self.mem(0x28, 0);
            self.arm_target();
        } else {
            self.get(ST);
            self.get(host);
            self.mem(
                match (t.size, t.signed) {
                    (1, true) => 0x2c,
                    (1, false) => 0x2d,
                    (2, true) => 0x2e,
                    (2, false) => 0x2f,
                    _ => 0x28,
                },
                0,
            );
            self.mem(0x36, Self::arm_offset(reg));
        }
        if t.writeback {
            self.get(ST);
            self.get(START);
            self.mem(0x36, Self::arm_offset(t.rn));
        }
        if reg == 15 {
            self.arm_exchange();
        }
        if cond < 14 {
            self.end();
        }
        true
    }
}
