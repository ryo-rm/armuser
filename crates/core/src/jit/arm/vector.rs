use super::*;
use a32::classes::Op;
use a32::vfp::{Transfer, Vfp};

impl Arm<'_, '_> {
    pub(super) fn arm_vector(&mut self, i: a32::Instruction, thumb: bool, features: u64) -> bool {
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
        if rn != 15 {
            self.arm_reg(rn);
            self.i32c(3);
            self.op(0x71);
            self.block(0x04);
            self.arm_helper();
            self.end();
        }
        self.arm_source(rn, thumb);
        if rn == 15 {
            self.i32c(-4);
            self.op(0x71);
        }
        self.i32c(i64::from(offset));
        self.op(0x6a);
        self.set(START);
        self.get(ST);
        self.get(CTX);
        if pre {
            self.get(START);
        } else {
            self.arm_reg(rn);
        }
        let host = self.arm_address(size, !load);
        let bank = core::mem::offset_of!(a32::State, d) as u32 + u32::from(first.index) * width;
        let (read, write) = if first.double { (0x29, 0x37) } else { (0x28, 0x36) };
        for reg in 0..u32::from(count) {
            let off = reg * width;
            if load {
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
        if writeback {
            self.get(ST);
            self.get(START);
            self.mem(0x36, Self::arm_offset(rn));
        }
        if i.condition < 14 {
            self.end();
        }
        true
    }
}
