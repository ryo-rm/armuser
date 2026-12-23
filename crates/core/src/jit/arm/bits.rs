use super::*;
use a32::{
    classes::Op,
    media::{Kind, Media, Unary},
};

impl Arm<'_, '_> {
    pub(super) fn arm_bits(&mut self, i: a32::Instruction) -> bool {
        let Ok(Op::Media(Media { rd, src, kind })) = i.op else { return false };
        let begin = |e: &mut Self| {
            e.arm_condition(i.condition);
            e.get(ST);
        };
        match kind {
            Kind::Divide { divisor, signed } => {
                begin(self);
                self.arm_reg(divisor);
                self.tee(F);
                self.block(0x04);
                // Widen before division so INT_MIN / -1 wraps on truncation instead of trapping.
                self.arm_reg(src);
                self.op(if signed { 0xac } else { 0xad });
                self.get(F);
                self.op(if signed { 0xac } else { 0xad });
                self.op(if signed { 0x7f } else { 0x80 });
                self.op(0xa7);
                self.set(F);
                self.end();
                self.get(F);
            }
            Kind::Unary(op) => {
                begin(self);
                self.arm_reg(src);
                self.arm_unary(op);
            }
            Kind::Extend { rotate, unsigned, half, pair, add } => {
                begin(self);
                self.arm_extend(src, rotate, unsigned, half, add, 0);
                if pair {
                    self.i32c(65535);
                    self.op(0x71);
                    self.arm_extend(src, rotate, unsigned, half, add, 16);
                    self.i32c(16);
                    self.op(0x74);
                    self.op(0x72);
                }
            }
            Kind::Extract { lsb, width, signed } => {
                begin(self);
                self.arm_reg(src);
                let shift = 32 - width;
                if shift != lsb {
                    self.i32c(i64::from(shift - lsb));
                    self.op(0x74);
                }
                if shift != 0 {
                    self.i32c(i64::from(shift));
                    self.op(if signed { 0x75 } else { 0x76 });
                }
            }
            Kind::Insert { lsb, width } => {
                begin(self);
                let mask = (u32::MAX >> (32 - width)) << lsb;
                self.arm_reg(rd);
                self.i32c(i64::from(!mask));
                self.op(0x71);
                if src != 15 {
                    self.arm_reg(src);
                    self.i32c(i64::from(lsb));
                    self.op(0x74);
                    self.i32c(i64::from(mask));
                    self.op(0x71);
                    self.op(0x72);
                }
            }
        }
        self.mem(0x36, Self::arm_offset(rd));
        if i.condition < 14 {
            self.end();
        }
        true
    }

    fn arm_extend(&mut self, src: u8, rotate: u8, unsigned: bool, half: bool, add: Option<u8>, lane: u8) {
        self.arm_reg(src);
        let rotate = (rotate + lane) & 31;
        if rotate != 0 {
            self.i32c(i64::from(rotate));
            self.op(0x78);
        }
        if unsigned {
            self.i32c(if half { 65535 } else { 255 });
            self.op(0x71);
        } else {
            self.op(if half { 0xc1 } else { 0xc0 });
        }
        if let Some(r) = add {
            self.arm_reg(r);
            if lane != 0 {
                self.i32c(i64::from(lane));
                self.op(0x76);
            }
            self.op(0x6a);
        }
    }

    fn arm_swap(&mut self, shift: i64, mask: i64) {
        self.tee(HA);
        self.i32c(mask);
        self.op(0x71);
        self.i32c(shift);
        self.op(0x74);
        self.get(HA);
        self.i32c(shift);
        self.op(0x76);
        self.i32c(mask);
        self.op(0x71);
        self.op(0x72);
    }

    fn arm_unary(&mut self, op: Unary) {
        if op == Unary::Clz {
            self.op(0x67);
            return;
        }
        if op == Unary::Rbit {
            self.arm_swap(1, 0x5555_5555);
            self.arm_swap(2, 0x3333_3333);
            self.arm_swap(4, 0x0f0f_0f0f);
        }
        self.arm_swap(8, 0x00ff_00ff);
        match op {
            Unary::Rev | Unary::Rbit => {
                self.i32c(16);
                self.op(0x77);
            }
            Unary::Revsh => self.op(0xc1),
            _ => {}
        }
    }
}
