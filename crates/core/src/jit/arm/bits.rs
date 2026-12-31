#![forbid(unsafe_code)]
use crate::jit::wasm::*;

use super::*;
use a32::{
    classes::Op,
    media::{Kind, Media, Unary},
};

impl Arm<'_, '_> {
    pub(super) fn arm_bits(&mut self, i: a32::Instruction) -> bool {
        let Ok(Op::Media(Media { rd, src, kind })) = i.op else { return false };

        self.arm_condition(i.condition);
        self.get(ST);
        match kind {
            Kind::Divide { divisor, signed } => self.arm_divide(src, divisor, if signed { I64_EXTEND_I32_S } else { I64_EXTEND_I32_U }),
            Kind::Unary(op) => {
                self.arm_reg(src);
                self.arm_unary(op);
            }
            Kind::Extend { pair, .. } => {
                self.arm_extend(src, kind, 0);
                if pair {
                    self.i32c(65535);
                    self.op(I32_AND);
                    self.arm_extend(src, kind, 16);
                    self.i32c(16);
                    self.op(I32_SHL);
                    self.op(I32_OR);
                }
            }
            Kind::Extract { lsb, width, signed } => self.arm_extract(src, (lsb, width), if signed { I32_SHR_S } else { I32_SHR_U }),
            Kind::Insert { lsb, width } => self.arm_insert(src, rd, (lsb, width)),
        }
        self.mem(I32_STORE, Self::arm_offset(rd));
        if i.condition < 14 {
            self.end();
        }
        true
    }

    fn arm_extend(&mut self, src: u8, kind: Kind, lane: u8) {
        let Kind::Extend { rotate, unsigned, half, add, .. } = kind else { return };
        self.arm_reg(src);
        let rotate = (rotate + lane) & 31;
        if rotate != 0 {
            self.i32c(i64::from(rotate));
            self.op(I32_ROTR);
        }
        if unsigned {
            self.i32c(if half { 65535 } else { 255 });
            self.op(I32_AND);
        } else {
            self.op(if half { I32_EXTEND16_S } else { I32_EXTEND8_S });
        }
        if let Some(r) = add {
            self.arm_reg(r);
            if lane != 0 {
                self.i32c(i64::from(lane));
                self.op(I32_SHR_U);
            }
            self.op(I32_ADD);
        }
    }

    fn arm_swap(&mut self, shift: i64, mask: i64) {
        self.tee(HA);
        self.i32c(mask);
        self.op(I32_AND);
        self.i32c(shift);
        self.op(I32_SHL);
        self.get(HA);
        self.i32c(shift);
        self.op(I32_SHR_U);
        self.i32c(mask);
        self.op(I32_AND);
        self.op(I32_OR);
    }

    fn arm_unary(&mut self, op: Unary) {
        if op == Unary::Clz {
            self.op(I32_CLZ);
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
                self.op(I32_ROTL);
            }
            Unary::Revsh => self.op(I32_EXTEND16_S),
            Unary::Rev16 | Unary::Clz => {}
        }
    }
    fn arm_divide(&mut self, src: u8, divisor: u8, extend: u8) {
        self.arm_reg(divisor);
        self.tee(F);
        self.block(IF);
        // Widen before division so INT_MIN / -1 wraps on truncation instead of trapping.
        self.arm_reg(src);
        self.op(extend);
        self.get(F);
        self.op(extend);
        self.op(if extend == I64_EXTEND_I32_S { I64_DIV_S } else { I64_DIV_U });
        self.op(I32_WRAP_I64);
        self.set(F);
        self.end();
        self.get(F);
    }
    fn arm_extract(&mut self, src: u8, range: (u8, u8), shift_op: u8) {
        let (lsb, width) = range;

        self.arm_reg(src);
        let shift = 32 - width;
        if shift != lsb {
            self.i32c(i64::from(shift - lsb));
            self.op(I32_SHL);
        }
        if shift != 0 {
            self.i32c(i64::from(shift));
            self.op(shift_op);
        }
    }
    fn arm_insert(&mut self, src: u8, rd: u8, range: (u8, u8)) {
        let (lsb, width) = range;

        let mask = (u32::MAX >> (32 - width)) << lsb;
        self.arm_reg(rd);
        self.i32c(i64::from(!mask));
        self.op(I32_AND);
        if src != 15 {
            self.arm_reg(src);
            self.i32c(i64::from(lsb));
            self.op(I32_SHL);
            self.i32c(i64::from(mask));
            self.op(I32_AND);
            self.op(I32_OR);
        }
    }
}
