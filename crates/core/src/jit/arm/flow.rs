#![forbid(unsafe_code)]
use crate::jit::wasm::*;

use super::*;

impl Arm<'_, '_> {
    pub(super) fn arm_flow(&mut self, (isa, bits): (Mode, u32), i: a32::Instruction, flags: FlagSource) -> bool {
        let len = isa.len(bits);
        if self.it != 0 && self.arm_thumb_pc(i) {
            return true;
        }
        if let Some((rn, nonzero, delta)) = i.compare_branch() {
            self.arm_reg(rn);
            if !nonzero {
                self.op(I32_EQZ);
            }
            self.block(IF);
            self.arm_jump(4 + delta, Mode::Thumb);
            self.end();
            return true;
        }
        if let Some((rn, rm, half)) = i.table() {
            self.arm_table(rn, rm, if half { I32_LOAD16_U } else { I32_LOAD8_U });
            return true;
        }
        if let Some((cond, delta, link, mode)) = i.branch() {
            self.arm_branch(isa, (cond, delta, link, mode), flags);
            return true;
        }
        if let Some((cond, reg, link)) = i.exchange() {
            self.arm_condition(cond);
            self.arm_source(reg, isa);
            // Capture the target before a possible write to LR.
            self.arm_target();
            if link {
                self.arm_link(len, isa);
            }
            self.arm_exchange();
            if cond < 14 {
                self.end();
            }
            return true;
        }
        false
    }
    fn arm_link(&mut self, len: usize, isa: Mode) {
        self.get(ST);
        self.arm_addr(offset(len + usize::from(isa.thumb())));
        self.mem(I32_STORE, Self::arm_offset(14));
    }

    pub(super) fn arm_cross(&mut self, step: u32, retired: u32) {
        self.arm_exit(step, retired);
        self.arm_continue();
    }

    fn arm_continue(&mut self) {
        if cfg!(armuser_shared_memory) {
            self.ret(LEAVE);
        } else {
            self.op(BR);
            self.e.u(u64::from(self.e.open - self.e.lp + 1));
        }
    }

    fn arm_jump(&mut self, step: u32, isa: Mode) {
        let target = offset(self.at).wrapping_add(step);
        if target >= 4096 {
            self.arm_cross(step, 1);
        } else {
            self.arm_exit(step, 1);
            self.i32c(i64::from(target | u32::from(isa.thumb())));
            self.set(K);
            self.br_loop();
        }
    }

    pub(super) fn arm_exchange(&mut self) {
        self.get(ST);
        self.get(K);
        self.i32c(1);
        self.op(I32_AND);
        self.mem(I32_STORE8, a32::THUMB_OFFSET);
        self.get(ST);
        self.get(K);
        self.i32c(-2);
        self.op(I32_AND);
        self.mem(I32_STORE, Self::arm_offset(15));
        self.e.acct_const(self.count + 1);
        self.get(CTX);
        self.mem(I32_LOAD, ctx!(base));
        self.get(K);
        self.op(I32_XOR);
        self.i32c(4096);
        self.op(I32_LT_U);
        self.block(IF);
        self.get(K);
        self.i32c(4095);
        self.op(I32_AND);
        self.set(K);
        self.br_loop();
        self.end();
        self.arm_continue();
    }

    pub(super) fn arm_target(&mut self) {
        self.tee(K);
        self.i32c(3);
        self.op(I32_AND);
        self.i32c(2);
        self.op(I32_EQ);
        self.block(IF);
        self.arm_helper();
        self.end();
    }
    fn arm_thumb_pc(&mut self, i: a32::Instruction) -> bool {
        if let Some((_, Data { op: op @ (4 | 13), rhs: Operand::Register(rm), dst: Some(Destination::ThumbPc), flags: Flags::Never, .. })) = i.data()
        {
            self.arm_source(rm, Mode::Thumb);
            if op == 4 {
                self.arm_pc(Mode::Thumb);
                self.op(I32_ADD);
            }
            self.i32c(1);
            self.op(I32_OR);
            self.set(K);
            self.arm_exchange();
            return true;
        }
        false
    }
    fn arm_table(&mut self, rn: u8, rm: u8, load: u8) {
        let half = load == I32_LOAD16_U;
        self.get(ST);
        self.get(CTX);
        self.arm_source(rn, Mode::Thumb);
        self.arm_reg(rm);
        if half {
            self.i32c(1);
            self.op(I32_SHL);
        }
        self.op(I32_ADD);
        let host = self.arm_address(if half { 2 } else { 1 }, Access::Load);
        self.arm_pc(Mode::Thumb);
        self.get(host);
        self.mem(load, 0);
        self.i32c(1);
        self.op(I32_SHL);
        self.op(I32_ADD);
        self.i32c(1);
        self.op(I32_OR);
        self.set(K);
        self.arm_exchange();
    }
    fn arm_branch(&mut self, isa: Mode, (cond, delta, link, mode): (u8, u32, bool, bool), flags: FlagSource) {
        let thumb = isa.thumb();
        let bias = if thumb && !mode {
            4 - (offset(self.at) & 2)
        } else if thumb {
            4
        } else {
            8
        };
        let step = delta.wrapping_add(bias);
        if matches!(flags, FlagSource::Local) && cond < 14 {
            self.arm_local_condition(cond);
        } else {
            self.arm_condition(cond);
        }
        if link {
            self.arm_link(4, isa);
        }
        if mode != thumb {
            self.get(ST);
            self.i32c(i64::from(mode));
            self.mem(I32_STORE8, a32::THUMB_OFFSET);
        }
        self.arm_jump(step, Mode::from(mode));
        if cond < 14 {
            self.end();
        }
    }
}
