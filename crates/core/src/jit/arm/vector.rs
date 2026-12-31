#![forbid(unsafe_code)]
use crate::jit::wasm::*;

use super::*;
use a32::classes::Op;
use a32::vfp::{Transfer, Vfp};

impl Arm<'_, '_> {
    pub(super) fn arm_vector(&mut self, i: a32::Instruction, mode: Mode, features: u64) -> bool {
        let Ok(Op::Vfp(Vfp::Transfer(Transfer::Memory { load, rn, first, count, offset, pre, writeback }))) = i.op else {
            return false;
        };
        if features & crate::features::arm::VFP == 0 || !load && cfg!(armuser_shared_memory) {
            return false;
        }
        let width = if first.double { 8 } else { 4 };
        let size = u32::from(count) * width;
        let list = !pre || writeback;
        if rn == 15 && (!load || list) || list && u32::from(offset.unsigned_abs()) != size {
            return false;
        }

        self.arm_condition(i.condition);
        self.arm_vector_address(mode, rn, (offset, pre));
        let host = self.arm_address(size, Access::from(!load));
        self.arm_vector_regs(host, first, (count, Access::from(!load)));
        if writeback {
            self.get(ST);
            self.get(START);
            self.mem(I32_STORE, Self::arm_offset(rn));
        }
        if i.condition < 14 {
            self.end();
        }
        true
    }
    fn arm_vector_address(&mut self, mode: Mode, rn: u8, (offset, pre): (i16, bool)) {
        if rn != 15 {
            self.arm_reg(rn);
            self.i32c(3);
            self.op(I32_AND);
            self.block(IF);
            self.arm_helper();
            self.end();
        }
        self.arm_source(rn, mode);
        if rn == 15 {
            self.i32c(-4);
            self.op(I32_AND);
        }
        self.i32c(i64::from(offset));
        self.op(I32_ADD);
        self.set(START);
        self.get(ST);
        self.get(CTX);
        if pre {
            self.get(START);
        } else {
            self.arm_reg(rn);
        }
    }
    fn arm_vector_regs(&mut self, host: u32, first: a32::vfp::Reg, (count, access): (u8, Access)) {
        let width = if first.double { 8 } else { 4 };
        let bank = super::offset(core::mem::offset_of!(a32::State, d)) + u32::from(first.index) * width;
        let (read, write) = if first.double { (I64_LOAD, I64_STORE) } else { (I32_LOAD, I32_STORE) };
        for reg in 0..u32::from(count) {
            let off = reg * width;
            if !access.store() {
                self.get(ST);
                self.get(host);
                self.mem(read, off);
                self.mem(write, bank + off);
            } else {
                self.get(host);
                self.get(ST);
                self.mem(read, bank + off);
                self.mem(write, off);
            }
        }
    }
}
