use super::*;

impl Arm<'_, '_> {
    pub(super) fn arm_flow(&mut self, thumb: bool, bits: u32, i: a32::Instruction, local_flags: bool) -> bool {
        let len = if thumb && (bits as u16) < 0xe800 { 2 } else { 4 };
        if self.it != 0 {
            if let Some((_, Data { op: op @ (4 | 13), rhs: Operand::Register(rm), dst: Some(Destination::ThumbPc), flags: Flags::Never, .. })) =
                i.data()
            {
                self.arm_source(rm, true);
                if op == 4 {
                    self.arm_pc(true);
                    self.op(0x6a);
                }
                self.i32c(1);
                self.op(0x72);
                self.set(K);
                self.arm_exchange();
                return true;
            }
        }
        if let Some((rn, nonzero, delta)) = i.compare_branch() {
            self.arm_reg(rn);
            if !nonzero {
                self.op(0x45);
            }
            self.block(0x04);
            self.arm_jump(4 + delta, true);
            self.end();
            return true;
        }
        if let Some((rn, rm, half)) = i.table() {
            self.get(ST);
            self.get(CTX);
            self.arm_source(rn, true);
            self.arm_reg(rm);
            if half {
                self.i32c(1);
                self.op(0x74);
            }
            self.op(0x6a);
            let host = self.arm_address(if half { 2 } else { 1 }, false);
            self.arm_pc(true);
            self.get(host);
            self.mem(if half { 0x2f } else { 0x2d }, 0);
            self.i32c(1);
            self.op(0x74);
            self.op(0x6a);
            self.i32c(1);
            self.op(0x72);
            self.set(K);
            self.arm_exchange();
            return true;
        }
        if let Some((cond, delta, link, mode)) = i.branch() {
            let bias = if thumb && !mode {
                4 - (self.at as u32 & 2)
            } else if thumb {
                4
            } else {
                8
            };
            let step = delta.wrapping_add(bias);
            if local_flags && cond < 14 {
                self.arm_local_condition(cond);
            } else {
                self.arm_condition(cond);
            }
            if link {
                self.arm_link(4, thumb);
            }
            if mode != thumb {
                self.get(ST);
                self.i32c(i64::from(mode));
                self.mem(0x3a, a32::THUMB_OFFSET);
            }
            self.arm_jump(step, mode);
            if cond < 14 {
                self.end();
            }
            return true;
        }
        if let Some((cond, reg, link)) = i.exchange() {
            self.arm_condition(cond);
            self.arm_source(reg, thumb);
            // Capture the target before a possible write to LR.
            self.arm_target();
            if link {
                self.arm_link(len, thumb);
            }
            self.arm_exchange();
            if cond < 14 {
                self.end();
            }
            return true;
        }
        false
    }
    fn arm_link(&mut self, len: usize, thumb: bool) {
        self.get(ST);
        self.arm_addr((len + usize::from(thumb)) as u32);
        self.mem(0x36, Self::arm_offset(14));
    }

    pub(super) fn arm_cross(&mut self, step: u32, retired: u32) {
        self.arm_exit(step, retired);
        self.arm_continue();
    }

    fn arm_continue(&mut self) {
        if cfg!(armuser_shared_memory) {
            self.ret(LEAVE);
        } else {
            self.op(0x0c);
            self.e.u((self.e.open - self.e.lp + 1) as u64);
        }
    }

    fn arm_jump(&mut self, step: u32, thumb: bool) {
        let target = (self.at as u32).wrapping_add(step);
        if target >= 4096 {
            self.arm_cross(step, 1);
        } else {
            self.arm_exit(step, 1);
            self.i32c(i64::from(target | u32::from(thumb)));
            self.set(K);
            self.br_loop();
        }
    }

    pub(super) fn arm_exchange(&mut self) {
        self.get(ST);
        self.get(K);
        self.i32c(1);
        self.op(0x71);
        self.mem(0x3a, a32::THUMB_OFFSET);
        self.get(ST);
        self.get(K);
        self.i32c(-2);
        self.op(0x71);
        self.mem(0x36, Self::arm_offset(15));
        self.e.acct_const(self.count + 1);
        self.get(CTX);
        self.mem(0x28, ctx!(base));
        self.get(K);
        self.op(0x73);
        self.i32c(4096);
        self.op(0x49);
        self.block(0x04);
        self.get(K);
        self.i32c(4095);
        self.op(0x71);
        self.set(K);
        self.br_loop();
        self.end();
        self.arm_continue();
    }

    pub(super) fn arm_target(&mut self) {
        self.tee(K);
        self.i32c(3);
        self.op(0x71);
        self.i32c(2);
        self.op(0x46);
        self.block(0x04);
        self.arm_helper();
        self.end();
    }
}
