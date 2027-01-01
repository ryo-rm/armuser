#![forbid(unsafe_code)]
use crate::jit::wasm::*;

use super::*;

impl Arm<'_, '_> {
    // ST, CTX and the wrapping guest address are on the stack. A miss
    // runs the original instruction before any architectural write.
    pub(super) fn arm_address(&mut self, size: u32, access: Access) -> u32 {
        self.op(I64_EXTEND_I32_U);
        let direction = if access.store() { crate::mem_ops::Direction::Store } else { crate::mem_ops::Direction::Load };
        self.e.access_param(size, direction, 0);
        self.op(CALL);
        self.u(u64::from(if access.store() { WRITE } else { READ }));
        let host = if WIDE { A } else { F };
        self.tee(host);
        self.op(if WIDE { I64_EQZ } else { I32_EQZ });
        self.block(IF);
        self.arm_call(access);
        self.end();
        host
    }

    fn arm_word(&mut self, host: u32, off: u32, (reg, access): (u8, Access)) {
        if !access.store() {
            self.get(ST);
            self.get(host);
            self.mem(I32_LOAD, off);
            self.mem(I32_STORE, Self::arm_offset(reg));
        } else {
            self.get(host);
            self.arm_reg(reg);
            self.mem(I32_STORE, off);
        }
    }

    fn word_alignment(&mut self) {
        self.i32c(3);
        self.op(I32_AND);
        self.block(IF);
        self.arm_helper();
        self.end();
    }

    pub(super) fn arm_dual(&mut self, i: a32::Instruction, mode: Mode) -> bool {
        let Ok(a32::classes::Op::Dual(t)) = i.op else {
            return false;
        };
        if !t.load && cfg!(armuser_shared_memory) {
            return false;
        }
        self.arm_condition(i.condition);
        self.arm_source(t.rn, mode);
        if t.rn == 15 {
            self.i32c(-4);
            self.op(I32_AND);
        }
        self.arm_operand(t.offset, CarryOut::Ignore);
        self.op(if t.up { I32_ADD } else { I32_SUB });
        self.set(START);
        if t.pre {
            self.get(START);
        } else {
            self.arm_reg(t.rn);
        }
        self.tee(F);
        self.word_alignment();
        self.get(ST);
        self.get(CTX);
        self.get(F);
        let host = self.arm_address(8, Access::from(!t.load));
        self.arm_word(host, 0, (t.rt, Access::from(!t.load)));
        self.arm_word(host, 4, (t.rt2, Access::from(!t.load)));
        if t.writeback {
            self.get(ST);
            self.get(START);
            self.mem(I32_STORE, Self::arm_offset(t.rn));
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
        self.word_alignment();
        self.arm_reg(t.rn);
        self.i32c(i64::from(size));
        self.op(if t.up { I32_ADD } else { I32_SUB });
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
            self.op(I32_ADD);
        }
        // Cross-page lists go through the interpreter, preserving partial
        // effects on faults. A hit covers every register in the list.
        let host = self.arm_address(size, Access::from(!t.load));
        self.arm_words(host, t, size);
        if t.writeback {
            self.get(ST);
            self.get(START);
            self.mem(I32_STORE, Self::arm_offset(t.rn));
        }
        if pc {
            self.arm_exchange();
        }
        if cond < 14 {
            self.end();
        }
        true
    }

    pub(super) fn arm_transfer(&mut self, cond: u8, t: Transfer, mode: Mode) -> bool {
        let (reg, write) = match t.direction {
            Direction::Load(Destination::Exchange) if self.it != 0 => (15, false),
            Direction::Load(Destination::Register(r)) => (r, false),
            Direction::Store(r) if r < 15 && !cfg!(armuser_shared_memory) => (r, true),
            Direction::Load(Destination::Exchange | Destination::ThumbPc) | Direction::Store(_) => return false,
        };
        if !Self::arm_operand_ok(t.offset) {
            return false;
        }
        self.arm_condition(cond);
        self.arm_base(t, mode, reg);
        let host = self.arm_address(u32::from(t.size), Access::from(write));
        self.arm_memory(host, t, (reg, Access::from(write)));
        if t.writeback {
            self.get(ST);
            self.get(START);
            self.mem(I32_STORE, Self::arm_offset(t.rn));
        }
        if reg == 15 {
            self.arm_exchange();
        }
        if cond < 14 {
            self.end();
        }
        true
    }
    fn arm_words(&mut self, host: u32, t: a32::Multiple, size: u32) {
        if t.list & 0x8000 != 0 {
            self.get(host);
            self.mem(I32_LOAD, size - 4);
            self.arm_target();
        }
        let mut off = 0;
        for reg in 0..15 {
            if t.list >> reg & 1 == 0 {
                continue;
            }
            self.arm_word(host, off, (reg, Access::from(!t.load)));
            off += 4;
        }
    }
    fn arm_base(&mut self, t: Transfer, mode: Mode, reg: u8) {
        self.arm_source(t.rn, mode);
        if t.rn == 15 && mode.thumb() {
            self.i32c(-4);
            self.op(I32_AND);
        }
        self.arm_operand(t.offset, CarryOut::Ignore);
        // The updated base wraps at 32 bits, before address translation.
        self.op(if t.up { I32_ADD } else { I32_SUB });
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
            self.op(I32_AND);
            self.block(IF);
            self.arm_helper();
            self.end();
            self.get(F);
        }
    }
    fn arm_memory(&mut self, host: u32, t: Transfer, (reg, access): (u8, Access)) {
        if access.store() {
            self.get(host);
            self.arm_reg(reg);
            self.mem(
                match t.size {
                    1 => I32_STORE8,
                    2 => I32_STORE16,
                    _ => I32_STORE,
                },
                0,
            );
        } else if reg == 15 {
            self.get(host);
            self.mem(I32_LOAD, 0);
            self.arm_target();
        } else {
            self.get(ST);
            self.get(host);
            self.mem(
                match (t.size, t.signed) {
                    (1, true) => I32_LOAD8_S,
                    (1, false) => I32_LOAD8_U,
                    (2, true) => I32_LOAD16_S,
                    (2, false) => I32_LOAD16_U,
                    _ => I32_LOAD,
                },
                0,
            );
            self.mem(I32_STORE, Self::arm_offset(reg));
        }
    }
}
