#![forbid(unsafe_code)]
use super::*;
use crate::branch::{Predicate, Register};
use crate::classes::{cache_wait, int_misc};
use crate::int::{
    binary::{self, Binary, Sign},
    bitfield, moves,
    product::{self, Factors, Product},
    select::Select,
    unary::{Operation, Unary},
};
use crate::sys;

pub(super) fn emit(e: &mut E, x: &Insn, site: Site) -> bool {
    let Site { i, pc, previous, .. } = site;
    match (x.op, x.b) {
        (Op::NOP, _) => {}
        (Op::CACHE_WAIT, _) if cache_wait::CacheWait::of(x).kind == cache_wait::Kind::Wait => {}
        (Op::MOVI | Op::MOVK, _) => move_value(e, moves::Move::of(x, x.op)),
        (add_immediate_ops!() | Op::ADDR | Op::ADDX, _) => arithmetic(e, x, site),
        (Op::ADC, _) => return adc(e, arith::Carry::of(x), previous),
        (logical_immediate_ops!() | Op::LOGR, _) => logic(e, x, site),
        (Op::BFM, _) => bitfield(e, bitfield::Move::of(x)),
        (Op::EXTR, _) => extract(e, bitfield::Extract::of(x)),
        (Op::CCMP, _) => compare(e, CondCompare::of(x), previous),
        (Op::INT_MISC, _) => return thread_pointer(e, int_misc::Misc::of(x), i, pc),
        (Op::REV | Op::BITS, _) => unary(e, Unary::of(x)),
        (Op::CSEL, _) => select(e, Select::of(x), previous),
        (Op::DIV | Op::SHV, _) => binary(e, Binary::of(x, x.op)),
        (Op::MADD, _) => multiply(e, Product::of(x, x.op)),
        (Op::MULH, _) => {
            let x = Product::of(x, x.op);
            if x.operation != product::Operation::High(Sign::Unsigned) {
                return false;
            }
            umulh(e, x);
        }
        (Op::B | Op::BL, _) => branch(e, Relative::of(x, Form::Direct), site),
        (Op::BCOND, _) => branch(e, Relative::of(x, Form::Flags), site),
        (Op::CBZ, _) => branch(e, Relative::of(x, Form::Compare), site),
        (Op::TBZ, _) => branch(e, Relative::of(x, Form::Test), site),
        (Op::BR | Op::BLR | Op::RET, _) => indirect(e, Register::of(x), site),
        _ => return false,
    }
    true
}

fn move_value(e: &mut E, x: moves::Move) {
    let word = x.width;
    match x.update {
        moves::Update::Insert(amount) => {
            let sh = u32::from(amount & 63);

            word.reg(e, x.rd, Reg31::Zero);
            word.constant(e, !(0xffffi64 << sh));
            word.op(e, I32_AND);
            word.constant(e, x.value.cast_signed() << sh);
            word.op(e, I32_OR);
            word.result(e);
            e.put_xz(x.rd.number(), R);
        }
        moves::Update::Address | moves::Update::Replace => {
            if x.rd.number() != 31 {
                if x.update == moves::Update::Address {
                    e.addr(x.value)
                } else {
                    e.i64c(x.value.cast_signed())
                }
                e.set(R);
                e.put_xs(x.rd.number(), R);
            }
        }
    }
}
fn arithmetic(e: &mut E, x: &Insn, site: Site) {
    let (op, form) = addsub_inputs(e, x);
    let flags = if site.flags == Flags::Set { op.flags } else { Flags::Keep };
    e.addsub(op.arith, op.width, flags);
    if flags == Flags::Set {
        e.put_flags();
    }
    if site.store {
        e.put_result(op.rd, op.destination(form));
    }
}
fn adc(e: &mut E, arith::Carry { op, rm }: arith::Carry, previous: Option<&Insn>) -> bool {
    if op.arith != Arith::Add || op.flags != Flags::Keep {
        return false;
    }
    e.xz(op.rn.number());
    e.xz(rm.number());
    e.op(I64_ADD);
    e.cond(Cond::Cs.code(), previous);
    e.op(I64_EXTEND_I32_U);
    e.op(I64_ADD);
    e.mask32(op.width);
    e.set(R);
    e.put_xz(op.rd.number(), R);
    true
}
fn logic(e: &mut E, x: &Insn, site: Site) {
    let (op, form) = logical_inputs(e, x);
    if op.flags() == Flags::Set && site.flags == Flags::Set {
        e.nz(op.width);
        e.set(F);
        e.put_flags();
    }
    if site.store {
        e.put_result(op.rd, op.destination(form));
    }
}
fn bitfield(e: &mut E, x: bitfield::Move) {
    let word = x.width;
    let mask = (x.masks.write & x.masks.transfer).cast_signed();
    word.reg(e, x.rn, Reg31::Zero);
    if x.kind == bitfield::Kind::Signed || (x.kind == bitfield::Kind::Merge && x.rn == x.rd) {
        e.tee(word.temp());
    }
    word.shift(e, Shift::Ror, i64::from(x.rotate));
    word.constant(e, mask);
    word.op(e, I32_AND);
    match x.kind {
        bitfield::Kind::Signed => {
            let top = i64::from(word.bits() - 1);
            e.get(word.temp());
            word.shift(e, Shift::Lsl, top - i64::from(x.end));
            word.shift(e, Shift::Asr, top);
            word.constant(e, !x.masks.transfer.cast_signed());
            word.op(e, I32_AND);
            word.op(e, I32_OR);
        }
        bitfield::Kind::Merge => {
            if x.rn == x.rd {
                e.get(word.temp());
            } else {
                word.reg(e, x.rd, Reg31::Zero);
            }
            word.constant(e, !mask);
            word.op(e, I32_AND);
            word.op(e, I32_OR);
        }
        bitfield::Kind::Unsigned => {}
    }
    word.result(e);
    e.put_xz(x.rd.number(), R);
}
fn extract(e: &mut E, x: bitfield::Extract) {
    let word = x.width;
    let lsb = i64::from(x.lsb);
    word.reg(e, x.rm, Reg31::Zero);
    if x.rm == x.rn {
        word.shift(e, Shift::Ror, lsb);
    } else if lsb != 0 {
        word.shift(e, Shift::Lsr, lsb);
        word.reg(e, x.rn, Reg31::Zero);
        word.shift(e, Shift::Lsl, i64::from(word.bits()) - lsb);
        word.op(e, I32_OR);
    }
    word.result(e);
    e.put_xz(x.rd.number(), R);
}
fn compare(e: &mut E, op: CondCompare, previous: Option<&Insn>) {
    let word = op.width;
    e.cond(op.cond.code(), previous);
    e.block(IF);
    match op.rhs {
        Rhs::Immediate(value) => {
            word.reg(e, op.rn, Reg31::Zero);
            word.constant(e, value.cast_signed());
        }
        Rhs::Register(rm) => word.pair(e, (op.rn, rm), Reg31::Zero),
    }
    e.addsub(op.arith, word, Flags::Set);
    e.byte(ELSE);
    e.i32c(i64::from(op.otherwise.get()));
    e.set(F);
    e.end();
    e.put_flags();
}
fn thread_pointer(e: &mut E, x: int_misc::Misc, i: u32, pc: u64) -> bool {
    let int_misc::Action::Read(enc @ (sys::ENC_TPIDR_EL0 | sys::ENC_TPIDRRO_EL0)) = x.action else { return false };
    e.get(CTX);
    e.mem(I32_LOAD, ctx!(trap));
    e.block(IF);
    e.helper(i, pc);
    e.byte(ELSE);
    e.get(ST);
    let off = if enc == sys::ENC_TPIDR_EL0 { core::mem::offset_of!(CpuState, tpidr_el0) } else { core::mem::offset_of!(CpuState, tpidrro_el0) };
    e.mem(I64_LOAD, u32::try_from(off).unwrap_or_default());
    e.set(R);
    e.put_xz(x.rd.number(), R);
    e.end();
    true
}
fn unary(e: &mut E, x: Unary) {
    let word = x.width;
    word.reg(e, x.rn, Reg31::Zero);
    match x.operation {
        Operation::CLZ => word.op(e, I32_CLZ),
        Operation::CLS => {
            e.tee(word.temp());
            e.get(word.temp());
            word.shift(e, Shift::Asr, i64::from(word.bits() - 1));
            word.op(e, I32_XOR);
            word.shift(e, Shift::Lsl, 1);
            word.constant(e, 1);
            word.op(e, I32_OR);
            word.op(e, I32_CLZ);
        }
        op => reverse(e, word, op),
    }
    word.result(e);
    e.put_xz(x.rd.number(), R);
}
fn reverse(e: &mut E, word: Width, mut op: Operation) {
    if op == Operation::RBIT {
        word.swap(e, 1, 0x5555_5555_5555_5555);
        word.swap(e, 2, 0x3333_3333_3333_3333);
        word.swap(e, 4, 0x0f0f_0f0f_0f0f_0f0f);
        op = if word == Width::X64 { Operation::REV64 } else { Operation::REV32 };
    }
    if op == Operation::REV64 {
        e.set(R);
        e.bswap();
        e.get(R);
    } else {
        word.swap(e, 8, 0x00ff_00ff_00ff_00ff);
        if op == Operation::REV32 {
            if word == Width::X64 {
                word.swap(e, 16, 0x0000_ffff_0000_ffff);
            } else {
                word.shift(e, Shift::Ror, 16);
            }
        }
    }
}
fn select(e: &mut E, x: Select, previous: Option<&Insn>) {
    let word = x.width;
    word.pair(e, (x.rn, x.rm), Reg31::Zero);
    if x.invert {
        word.constant(e, -1);
        word.op(e, I32_XOR);
    }
    if x.increment != 0 {
        word.constant(e, 1);
        word.op(e, I32_ADD);
    }
    e.cond(x.cond.code(), previous);
    e.op(SELECT); // select
    word.result(e);
    e.put_xz(x.rd.number(), R);
}
fn binary(e: &mut E, x: Binary) {
    match x.operation {
        binary::Operation::Divide(sign) => divide(e, x, sign),
        binary::Operation::Shift(shift) => {
            x.width.pair(e, (x.rn, x.rm), Reg31::Zero);
            x.width.op(e, shift_op(shift));
            x.width.result(e);
            e.put_xz(x.rd.number(), R);
        }
    }
}
fn divide(e: &mut E, x: Binary, sign: Sign) {
    // W division fits in i64 even for INT_MIN / -1. Handle the X signed overflow
    // by negating for every divisor of -1, which wraps as AArch64 requires.
    let signed = sign == Sign::Signed;
    let sf = x.width == Width::X64;
    for (reg, local) in [(x.rn, A), (x.rm, B)] {
        e.xz(reg.number());
        if !sf && signed {
            e.op(I64_EXTEND32_S);
        } else {
            e.mask32(x.width);
        }
        e.set(local);
    }
    e.i64c(0);
    e.set(R);
    e.block(BLOCK);
    e.get(B);
    e.op(I64_EQZ);
    e.byte(BR_IF);
    e.u(INNER);
    if sf && signed {
        e.get(B);
        e.i64c(-1);
        e.op(I64_EQ);
        e.block(IF);
        e.i64c(0);
        e.get(A);
        e.op(I64_SUB);
        e.set(R);
        e.byte(BR);
        e.u(PARENT);
        e.end();
    }
    e.get(A);
    e.get(B);
    e.op(if signed { I64_DIV_S } else { I64_DIV_U });
    e.mask32(x.width);
    e.set(R);
    e.end();
    e.put_xz(x.rd.number(), R);
}
fn umulh(e: &mut E, x: Product) {
    // Adding the cross products separately keeps each carry in 64 bits.
    let product = |e: &mut E, a, b| {
        for (reg, offset) in [(x.rn, a), (x.rm, b)] {
            if reg.number() == 31 {
                e.i64c(0);
            } else {
                e.get(ST);
                e.mem(I64_LOAD32_U, 8 * u32::from(reg.number()) + offset);
            }
        }
        e.op(I64_MUL);
    };
    product(e, 0, 0);
    Width::X64.shift(e, Shift::Lsr, 32);
    product(e, 4, 0);
    e.op(I64_ADD);
    e.tee(V);
    Width::X64.shift(e, Shift::Lsr, 32);
    e.get(V);
    e.mask32(Width::W32);
    product(e, 0, 4);
    e.op(I64_ADD);
    Width::X64.shift(e, Shift::Lsr, 32);
    e.op(I64_ADD);
    product(e, 4, 4);
    e.op(I64_ADD);
    e.set(R);
    e.put_xz(x.rd.number(), R);
}
fn multiply(e: &mut E, x: Product) {
    let product::Operation::Accumulate(op, factors) = x.operation else { return };
    let word = if x.width == Width::X64 || factors != Factors::FULL { Width::X64 } else { Width::W32 };
    word.reg(e, x.ra, Reg31::Zero);
    if x.ra == x.rn || x.ra == x.rm {
        e.tee(word.temp());
    }
    for (i, n) in [x.rn, x.rm].into_iter().enumerate() {
        if n == x.ra || (i == 1 && n == x.rn) {
            e.get(word.temp());
        } else {
            word.reg(e, n, Reg31::Zero);
            if i == 0 && n == x.rm {
                e.tee(word.temp());
            }
        }
        match factors {
            Factors::SIGNED => e.op(I64_EXTEND32_S),
            Factors::UNSIGNED => e.mask32(Width::W32),
            _ => {}
        }
    }
    word.op(e, I32_MUL);
    word.op(e, if op == Arith::Sub { I32_SUB } else { I32_ADD });
    word.result(e);
    e.put_xz(x.rd.number(), R);
}
fn link(e: &mut E, pc: u64) {
    e.addr(pc.wrapping_add(4));
    e.set(R);
    e.put_xs(30, R);
}
fn branch(e: &mut E, x: Relative, site: Site) {
    match x.predicate {
        Predicate::Always => {
            if x.link {
                link(e, site.pc);
            }
            e.taken_const(site.i, x.target);
            return;
        }
        Predicate::Flags(c) => e.cond(c.code(), site.previous),
        Predicate::Compare { width, reg, nonzero } => {
            width.reg(e, reg, Reg31::Zero);
            e.op(if width == Width::X64 { I64_EQZ } else { I32_EQZ });
            if nonzero {
                e.op(I32_EQZ);
            }
        }
        Predicate::Test { reg, position, nonzero } => {
            e.xz(reg.number());
            e.i64c(i64::from(position & 63));
            e.op(I64_SHR_U);
            e.i64c(1);
            e.op(I64_AND);
            e.op(I32_WRAP_I64);
            if !nonzero {
                e.op(I32_EQZ);
            }
        }
    }
    e.block(IF);
    e.taken_const(site.i, x.target);
    e.end();
}
fn indirect(e: &mut E, x: Register, site: Site) {
    e.xz(x.rn.number());
    e.set(A);
    if x.op == Op::BLR {
        link(e, site.pc);
    }
    e.taken_dyn(site.i);
}
