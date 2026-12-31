#![forbid(unsafe_code)]
use super::*;

use crate::classes::{half_convert, half_scalar, half_vec_arith, half_vec_misc};
use crate::fp::scalar::{Action, Form, Precision, Scalar, Unary};
use crate::int::binary::Sign;
use crate::jit::simd::{vector_offset, Lane};
use crate::simd_int::Size;
use crate::simd_operands::Registers;

fn lane_load(size: Size, sign: Sign) -> u8 {
    match (size, sign) {
        (Size::Byte, Sign::Signed) => I64_LOAD8_S,
        (Size::Half, Sign::Signed) => I64_LOAD16_S,
        (Size::Word, Sign::Signed) => I64_LOAD32_S,
        (Size::Byte, Sign::Unsigned) => I64_LOAD8_U,
        (Size::Half, Sign::Unsigned) => I64_LOAD16_U,
        (Size::Word, Sign::Unsigned) => I64_LOAD32_U,
        (Size::Double, _) => I64_LOAD,
    }
}

fn lane_store(size: Size) -> u8 {
    match size {
        Size::Byte => I64_STORE8,
        Size::Half => I64_STORE16,
        Size::Word => I64_STORE32,
        Size::Double => I64_STORE,
    }
}

fn float_move(e: &mut E, x: Scalar, previous: Option<&Insn>) {
    let (rd, rn) = (x.rd.number(), x.rn.number());
    let load = if x.precision == Precision::Single { I64_LOAD32_U } else { I64_LOAD };
    e.get(ST);
    match x.action {
        Action::ToGeneral | Action::ExtractHigh => {
            let high = x.action == Action::ExtractHigh;
            e.mem(if high || x.width == Width::X64 { I64_LOAD } else { I64_LOAD32_U }, V_OFF + 16 * u32::from(rn) + 8 * u32::from(high));
            e.set(R);
            e.put_xz(rd, R);
            return;
        }
        Action::InsertHigh => {
            e.xz(rn);
            e.mem(I64_STORE, V_OFF + 16 * u32::from(rd) + 8);
            return;
        }
        Action::FromGeneral => {
            e.xz(rn);
            e.mask32(x.width);
        }
        Action::Immediate(value) => e.i64c(value.cast_signed()),
        Action::Move | Action::Select(_) | Action::Unary(_) => {
            e.get(ST);
            e.mem(load, V_OFF + 16 * u32::from(rn));
            if let Action::Select(cond) = x.action {
                e.get(ST);
                e.mem(load, V_OFF + 16 * u32::from(x.rm.number()));
                e.cond(cond.code(), previous);
                e.op(SELECT);
            } else if let Action::Unary(op) = x.action {
                e.mask_fpsr();
                let sign = if x.precision == Precision::Single { 1 << 31 } else { i64::MIN };
                e.i64c(if op == Unary::Abs { !sign } else { sign });
                e.op(if op == Unary::Abs { I64_AND } else { I64_XOR });
            }
        }
        Action::Binary(_) | Action::Compare(..) | Action::Conditional(..) | Action::Fused(..) | Action::FromInt(..) | Action::ToInt(..) => return,
    }
    e.store_scalar(rd);
}

pub(super) fn emit(e: &mut E, x: &Insn, previous: Option<&Insn>) -> bool {
    match (x.op, x.b) {
        (Op::VSMOV, _) => extract(e, Element::of(x), Sign::Signed, Width::new(x.sf)),
        (Op::VUMOV, _) => extract(e, Element::of(x), Sign::Unsigned, Width::X64),
        (Op::VINSG, _) => insert(e, Element::of(x), Source::General),
        (Op::VINSE, _) => {
            let dst = Element::of(x);
            let src = Lane::new(dst.lane.size, low32(x.imm2.cast_unsigned()));
            insert(e, dst, Source::Element(src));
        }
        (Op::VDUPS, _) => scalar_element(e, Element::of(x)),
        (Op::VDUPE, q) => duplicate_lane(e, Element::of(x), Shape::vector(q)),
        (Op::VDUPG, q) => duplicate_register(e, Registers::of(x), Size::new(x.a), Shape::vector(q)),
        (Op::FMOV_GF, _) => float_move(e, Scalar::of(Form::ToGeneral, x), previous),
        (Op::FMOV_TFG, _) => float_move(e, Scalar::of(Form::InsertHigh, x), previous),
        (Op::FMOV_TGF, _) => float_move(e, Scalar::of(Form::ExtractHigh, x), previous),
        (Op::FMOVI, _) => float_move(e, Scalar::of(Form::Immediate, x), previous),
        (Op::FCSEL, _) => float_move(e, Scalar::of(Form::Select, x), previous),
        (Op::FMOVR, _) => float_move(e, Scalar::of(Form::Move, x), previous),
        (Op::FUN, op) if op <= Unary::Neg.code() => float_move(e, Scalar::of(Form::Unary, x), previous),
        (Op::FMOV_FG, _) => float_move(e, Scalar::of(Form::FromGeneral, x), previous),
        (Op::HALF_CONVERT, _) => return half_move(e, half_convert::Convert::of(x)),
        (Op::HALF_SCALAR, _) => return half_scalar(e, half_scalar::HalfScalar::of(x), previous),
        (Op::HALF_VEC_ARITH, _) => return half_immediate(e, half_vec_arith::HalfArithmetic::of(x)),
        (Op::HALF_VEC_MISC, _) => return half_sign(e, half_vec_misc::HalfMisc::of(x)),
        (Op::VADDPS, _) => pair_add(e, Registers::of(x)),
        _ => return false,
    }
    true
}

struct Element {
    regs: Registers,
    lane: Lane,
}

impl Element {
    fn of(i: &Insn) -> Self {
        Self { regs: Registers::of(i), lane: Lane::new(Size::new(i.a), low32(i.imm.cast_unsigned())) }
    }
}

fn extract(e: &mut E, x: Element, sign: Sign, width: Width) {
    e.get(ST);
    e.mem(lane_load(x.lane.size, sign), x.lane.at(x.regs.rn));
    e.mask32(width);
    e.set(R);
    e.put_xz(x.regs.rd.number(), R);
}

enum Source {
    General,
    Element(Lane),
}

fn insert(e: &mut E, x: Element, source: Source) {
    e.get(ST);
    match source {
        Source::General => e.xz(x.regs.rn.number()),
        Source::Element(src) => {
            e.get(ST);
            e.mem(lane_load(src.size, Sign::Unsigned), src.at(x.regs.rn));
        }
    }
    e.mem(lane_store(x.lane.size), x.lane.at(x.regs.rd));
}

fn scalar_element(e: &mut E, x: Element) {
    e.get(ST);
    e.get(ST);
    e.mem(lane_load(x.lane.size, Sign::Unsigned), x.lane.at(x.regs.rn));
    e.store_scalar(x.regs.rd.number());
}

fn duplicate_lane(e: &mut E, x: Element, shape: Shape) {
    e.get(ST);
    e.get(ST);
    e.vmem(V128_LOAD8_SPLAT + u32::from(x.lane.size.code()), x.lane.at(x.regs.rn));
    e.store_vector(x.regs.rd.number(), shape);
}

fn duplicate_register(e: &mut E, regs: Registers, size: Size, shape: Shape) {
    e.get(ST);
    e.xz(regs.rn.number());
    if size != Size::Double {
        e.op(I32_WRAP_I64);
    }
    e.simd(I8X16_SPLAT + u32::from(size.code()));
    e.store_vector(regs.rd.number(), shape);
}

fn half_move(e: &mut E, x: half_convert::Convert) -> bool {
    use half_convert::Transfer;
    match x.transfer {
        Transfer::MoveToInt => {
            e.mask_fpsr();
            e.get(ST);
            e.mem(I64_LOAD16_U, vector_offset(x.rn));
            e.set(R);
            e.put_xz(x.rd.number(), R);
        }
        Transfer::MoveToHalf => {
            e.mask_fpsr();
            e.get(ST);
            e.xz(x.rn.number());
            e.i64c(0xffff);
            e.op(I64_AND);
            e.store_scalar(x.rd.number());
        }
        Transfer::ToInt(_) | Transfer::ToHalf => return false,
    }
    true
}

fn half_scalar(e: &mut E, x: half_scalar::HalfScalar, previous: Option<&Insn>) -> bool {
    use half_scalar::{Operation, Unary};
    let load = |e: &mut E, reg: Reg| {
        e.get(ST);
        e.mem(I64_LOAD16_U, vector_offset(reg));
    };
    match x.op {
        Operation::Immediate(value) => {
            e.mask_fpsr();
            e.get(ST);
            e.i64c(i64::from(value));
        }
        Operation::Select(cond) => {
            e.mask_fpsr();
            e.get(ST);
            load(e, x.rn);
            load(e, x.rm);
            e.cond(cond.code(), previous);
            e.op(SELECT);
        }
        Operation::Unary(op @ (Unary::Move | Unary::Abs | Unary::Neg)) => {
            e.mask_fpsr();
            e.get(ST);
            load(e, x.rn);
            if op != Unary::Move {
                e.i64c(if op == Unary::Abs { 0x7fff } else { 0x8000 });
                e.op(if op == Unary::Abs { I64_AND } else { I64_XOR });
            }
        }
        Operation::Unary(_) | Operation::Binary(_) | Operation::Fused(_) | Operation::Compare(..) | Operation::Conditional { .. } => return false,
    }
    e.store_scalar(x.rd.number());
    true
}

fn half_immediate(e: &mut E, x: half_vec_arith::HalfArithmetic) -> bool {
    let half_vec_arith::Form::Immediate(value) = x.form else { return false };
    e.mask_fpsr();
    e.get(ST);
    e.splat64(u64::from(value) * 0x0001_0001_0001_0001);
    e.store_vector(x.regs.rd.number(), x.shape);
    true
}

fn half_sign(e: &mut E, x: half_vec_misc::HalfMisc) -> bool {
    let op = match x.kind.code() {
        half_vec_misc::FABS => V128_ANDNOT,
        half_vec_misc::FNEG => V128_XOR,
        _ => return false,
    };
    e.mask_fpsr();
    e.get(ST);
    e.vget(x.rn.number());
    e.splat64(0x8000_8000_8000_8000);
    e.simd(op);
    e.store_vector(x.rd.number(), x.shape);
    true
}

fn pair_add(e: &mut E, regs: Registers) {
    let at = vector_offset(regs.rn);
    e.get(ST);
    for offset in [at, at + 8] {
        e.get(ST);
        e.mem(I64_LOAD, offset);
    }
    e.op(I64_ADD);
    e.store_scalar(regs.rd.number());
}
