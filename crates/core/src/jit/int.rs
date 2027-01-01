#![forbid(unsafe_code)]
use crate::jit::wasm::*;

// Integer instruction forms: arithmetic, logic, bit fields, conditions, branches and the integer vector forms.

use super::emit::{FlagSource, A, B, BS, CTX, E, F, K, LEAVE, R, ST, START, V, V_OFF};
use super::JitCtx;
use crate::bits::{index, low32, Cond, Reg, Shift, Width};
use crate::branch::{Form, Relative};

use crate::decode::{Insn, Op};
use crate::engine::Page;
use crate::int::arith::{self, AddSub, Arith, CondCompare, Rhs};
use crate::int::logical::{self, Logic, Logical};
use crate::int::{Flags, Reg31};
use crate::simd_operands::Shape;
use crate::state::*;

fn shift_op(shift: Shift) -> u8 {
    match shift {
        Shift::Lsl => I32_SHL,
        Shift::Lsr => I32_SHR_U,
        Shift::Asr => I32_SHR_S,
        Shift::Ror => I32_ROTR,
    }
}

fn logical_inputs(e: &mut E, x: &Insn) -> (Logical, Reg31) {
    let op = Logical::of(x);
    let word = op.width;
    let zero_lhs = op.rn.number() == 31 && matches!(op.logic, Logic::Orr | Logic::Eor);
    let form = if matches!(x.op, logical_immediate_ops!()) {
        if !zero_lhs {
            word.reg(e, op.rn, Reg31::Zero);
        }
        word.constant(e, logical::Immediate::of(x).mask.cast_signed());
        logical::Immediate::RD31
    } else {
        let logical::Shifted { rm, shift, amount, invert, .. } = logical::Shifted::of(x);
        if zero_lhs {
            word.reg(e, rm, Reg31::Zero);
        } else {
            word.pair(e, (op.rn, rm), Reg31::Zero);
        }
        word.shift(e, shift, i64::from(amount));
        if invert {
            word.constant(e, -1);
            word.op(e, I32_XOR);
        }
        logical::Shifted::RD31
    };
    if !zero_lhs {
        word.op(
            e,
            match op.logic {
                Logic::And | Logic::Ands => I32_AND,
                Logic::Orr => I32_OR,
                Logic::Eor => I32_XOR,
            },
        );
    }
    word.result(e);
    (op, form)
}

fn addsub_inputs(e: &mut E, x: &Insn) -> (AddSub, Reg31) {
    if matches!(x.op, add_immediate_ops!()) {
        let arith::Immediate { op, value } = arith::Immediate::of(x);
        let word = op.width;
        word.reg(e, op.rn, arith::Immediate::REG31);
        word.constant(e, value.cast_signed());
        (op, arith::Immediate::REG31)
    } else if x.op == Op::ADDX {
        let arith::Extended { op, rm, extend, left } = arith::Extended::of(x);
        let word = op.width;
        word.pair(e, (op.rn, rm), arith::Extended::REG31);
        word.extended(e, extend.code(), i64::from(left));
        (op, arith::Extended::REG31)
    } else {
        let arith::Shifted { op, rm, shift, amount } = arith::Shifted::of(x);
        let word = op.width;
        word.pair(e, (op.rn, rm), arith::Shifted::REG31);
        word.shift(e, shift, i64::from(amount));
        (op, arith::Shifted::REG31)
    }
}

// These forms always leave their full, zero-extended destination in R.
// Register 31 can name either SP or the zero register.
pub(super) fn result_reg(x: &Insn) -> Option<Reg> {
    let writes = matches!(x.op, add_immediate_ops!() | Op::ADDR | Op::ADDX | logical_immediate_ops!() | Op::LOGR);
    (writes && x.rd != 31).then_some(Reg::new(x.rd))
}

impl Width {
    fn constant(self, e: &mut E, n: i64) {
        if self == Width::X64 {
            e.i64c(n);
        } else {
            e.i32c(n);
        }
    }
    fn reg(self, e: &mut E, reg: Reg, role: Reg31) {
        let n = reg.number();
        if n == 31 && role == Reg31::Zero {
            self.constant(e, 0);
        } else if e.r_reg == Some(reg) {
            self.local(e, R);
        } else {
            e.get(ST);
            e.mem(if self == Width::X64 { I64_LOAD } else { I32_LOAD }, 8 * u32::from(n));
        }
    }
    fn temp(self) -> u32 {
        if self == Width::X64 {
            V
        } else {
            K
        }
    }
    fn pair(self, e: &mut E, (n, m): (Reg, Reg), role: Reg31) {
        self.reg(e, n, role);
        if n == m && n.number() != 31 {
            e.tee(self.temp());
            e.get(self.temp());
        } else {
            self.reg(e, m, Reg31::Zero);
        }
    }
    fn local(self, e: &mut E, index: u32) {
        e.get(index);
        if self == Width::W32 {
            e.op(I32_WRAP_I64);
        }
    }
    fn compare(self, e: &mut E, op32: u8) {
        e.op(if self == Width::X64 { op32 + (I64_EQ - I32_EQ) } else { op32 });
    }
    fn shift(self, e: &mut E, ty: Shift, amount: i64) {
        if amount != 0 {
            self.constant(e, amount);
            self.op(e, shift_op(ty));
        }
    }
    fn swap(self, e: &mut E, amount: i64, mask: i64) {
        e.tee(self.temp());
        self.shift(e, Shift::Lsr, amount);
        self.constant(e, mask);
        self.op(e, I32_AND);
        e.get(self.temp());
        self.constant(e, mask);
        self.op(e, I32_AND);
        self.shift(e, Shift::Lsl, amount);
        self.op(e, I32_OR);
    }
    fn extended(self, e: &mut E, opt: u8, amount: i64) {
        if self == Width::X64 {
            e.extend(opt, low32(amount.cast_unsigned()));
        } else {
            match opt {
                0 | 1 => {
                    e.i32c(if opt == 0 { 0xff } else { 0xffff });
                    e.op(I32_AND);
                }
                4 => e.op(I32_EXTEND8_S),
                5 => e.op(I32_EXTEND16_S),
                _ => {}
            }
            self.shift(e, Shift::Lsl, amount);
        }
    }
}

impl E<'_> {
    fn put_result(&mut self, rd: Reg, role: Reg31) {
        match role {
            Reg31::Sp => self.put_xs(rd.number(), R),
            Reg31::Zero => self.put_xz(rd.number(), R),
        }
    }

    pub(super) fn mask_fpsr(&mut self) {
        let off = super::emit::FPSR_OFF;
        self.get(ST);
        self.get(ST);
        self.mem(I32_LOAD, off);
        self.i32c(i64::from(FPSR_BITS));
        self.op(I32_AND);
        self.mem(I32_STORE, off);
    }

    pub(super) fn store_scalar(&mut self, rd: u8) {
        let d = V_OFF + 16 * u32::from(rd & 31);
        self.mem(I64_STORE, d);
        self.get(ST);
        self.i64c(0);
        self.mem(I64_STORE, d + 8);
    }

    // A taken branch of the instruction at index i to the constant target t.
    fn taken_const(&mut self, i: u32, t: u64) {
        let base = self.base;
        let d = t.wrapping_sub(base);
        if d < PAGE && d & 3 == 0 {
            self.acct(i + 1);
            self.in_page(t, d);
        } else {
            self.get(ST);
            self.get(CTX);
            self.addr(t);
            self.since(i + 1);
            self.link();
        }
    }
    pub(super) fn in_page(&mut self, t: u64, d: u64) {
        let j = index(low32(d >> 2));
        self.must_stop();
        self.block(IF);
        self.flush_accumulators();
        self.pc_const(t);
        self.ret(LEAVE);
        self.end();
        self.i32c(i64::try_from(j).unwrap_or_default());
        match self.lvl.get(j) {
            Some(&l) if l != 0 => {
                self.set(START);
                self.byte(BR);
                self.u(u64::from(self.open - l));
            }
            _ => {
                self.tee(K);
                self.set(START);
                self.br_loop();
            }
        }
    }
    // A taken branch to the target in local A.
    fn taken_dyn(&mut self, i: u32) {
        self.get(A);
        self.get(BS);
        self.op(I64_SUB);
        self.tee(B);
        self.i64c((!(PAGE - 1) | 3).cast_signed());
        self.op(I64_AND);
        self.op(I64_EQZ);
        self.block(IF);
        self.acct(i + 1);
        self.must_stop();
        self.block(IF);
        self.pc_local(A);
        self.ret(LEAVE);
        self.end();
        self.get(B);
        self.i64c(2);
        self.op(I64_SHR_U);
        self.op(I32_WRAP_I64);
        self.tee(K);
        self.set(START);
        self.br_loop();
        self.end();
        self.get(ST);
        self.get(CTX);
        self.get(A);
        self.since(i + 1);
        self.link();
    }
    pub(super) fn cond(&mut self, c: u8, previous: Option<&Insn>) {
        if let Some(x) = previous.filter(|x| sets_flags(x)) {
            self.result_cond(c >> 1, x);
        } else {
            self.packed_cond(c >> 1, if previous.is_some_and(|x| x.op == Op::CCMP) { FlagSource::Local } else { FlagSource::State });
        }
        if c & 1 != 0 && c != 15 {
            self.op(I32_EQZ);
        }
    }
    fn result_cond(&mut self, pair: u8, x: &Insn) {
        let logic = matches!(x.op, logical_immediate_ops!() | Op::LOGR);
        let word = if logic { Logical::of(x).width } else { AddSub::of(x).width };
        let sub = !logic && AddSub::of(x).arith == Arith::Sub;
        match pair {
            0 => {
                self.get(R);
                self.op(I64_EQZ);
            }
            1 | 4 if logic => self.i32c(0),
            1 | 4 if sub => {
                self.get(A);
                self.get(B);
                self.op(if pair == 1 { I64_GE_U } else { I64_GT_U }); // unsigned >= or >
            }
            1 | 4 => {
                self.get(R);
                self.get(A);
                self.op(I64_LT_U);
                if pair == 4 {
                    self.get(R);
                    self.op(I64_EQZ);
                    self.op(I32_EQZ);
                    self.op(I32_AND);
                }
            }
            2 => {
                word.local(self, R);
                word.constant(self, 0);
                word.compare(self, I32_LT_S);
            }
            3 if logic => self.i32c(0),
            3 => self.overflow(AddSub::of(x).arith, word),
            5 | 6 => self.signed_cond(pair, word, if logic { None } else { Some(AddSub::of(x).arith) }),
            _ => self.i32c(1),
        }
    }
    fn signed_cond(&mut self, pair: u8, word: Width, arith: Option<Arith>) {
        if arith.is_none() {
            word.local(self, R);
            word.constant(self, 0);
            word.compare(self, if pair == 5 { I32_GE_S } else { I32_GT_S });
            // signed >= 0 or > 0
            return;
        }

        word.local(self, A);
        word.local(self, B);
        if arith == Some(Arith::Sub) {
            word.compare(self, if pair == 5 { I32_GE_S } else { I32_GT_S });
        } else {
            word.constant(self, -1);
            word.op(self, I32_XOR);
            word.compare(self, I32_GT_S);
            if pair == 6 {
                self.get(R);
                self.op(I64_EQZ);
                self.op(I32_EQZ);
                self.op(I32_AND);
            }
        }
    }

    // pstate.NZCV = local F
    pub(super) fn put_flags(&mut self) {
        self.get(ST);
        self.get(ST);
        self.mem(I32_LOAD, super::emit::PSTATE_OFF);
        self.i32c(0x0fff_ffff);
        self.op(I32_AND);
        self.get(F);
        self.op(I32_OR);
        self.mem(I32_STORE, super::emit::PSTATE_OFF);
    }
    // extend_val of the value on the stack
    pub(super) fn extend(&mut self, opt: u8, sh: u32) {
        match opt {
            0 => {
                self.i64c(0xff);
                self.op(I64_AND);
            }
            1 => {
                self.i64c(0xffff);
                self.op(I64_AND);
            }
            2 => self.mask32(Width::W32),
            4 => self.op(I64_EXTEND8_S),
            5 => self.op(I64_EXTEND16_S),
            6 => self.op(I64_EXTEND32_S),
            _ => {}
        }
        if sh != 0 {
            self.i64c(i64::from(sh));
            self.op(I64_SHL);
        }
    }
}

fn sets_flags(x: &Insn) -> bool {
    (matches!(x.op, add_immediate_ops!() | Op::ADDR | Op::ADDX) && AddSub::of(x).flags == Flags::Set)
        || (matches!(x.op, logical_immediate_ops!() | Op::LOGR) && Logical::of(x).flags() == Flags::Set)
}

fn unconditional_compare(x: &Insn) -> bool {
    x.op == Op::CCMP && matches!(CondCompare::of(x).cond, Cond::Al | Cond::Nv)
}

fn flags_overwritten(e: &E, page: Page<'_, Insn>, start: usize) -> bool {
    for k in start..PAGE_WORDS {
        if k != start && e.lvl.get(k) != Some(&0) {
            break;
        }
        let Some(next) = page.load(k).insn() else { break };
        if sets_flags(next) || unconditional_compare(next) {
            return true;
        }
        if !matches!(
            next.op,
            Op::NOP
                | Op::MOVI
                | Op::MOVK
                | add_immediate_ops!()
                | Op::ADDR
                | Op::ADDX
                | logical_immediate_ops!()
                | Op::LOGR
                | Op::BFM
                | Op::EXTR
                | Op::REV
                | Op::BITS
                | Op::MADD
                | Op::SHV
                | Op::VMOVI
        ) && !vector::preserves_flags(next)
        {
            break;
        }
    }
    false
}

fn addsub_for_condition(e: &mut E, x: &Insn) -> AddSub {
    let (op, form) = addsub_inputs(e, x);
    e.addsub_result(op.arith, op.width);
    e.put_result(op.rd, op.destination(form));
    op
}

// The adjacent reader uses the operands and result in A, B and R.
// A taken branch still needs architectural NZCV at its stop check or page exit.
pub(super) fn flag_pair(e: &mut E, page: Page<'_, Insn>, k: usize, x: &Insn) -> bool {
    if !sets_flags(x) || e.lvl.get(k + 1) != Some(&0) {
        return false;
    }
    let Some(reader) = page.load(k + 1).insn() else { return false };
    let last_use = if reader.op == Op::CCMP {
        !unconditional_compare(reader)
    } else {
        matches!(reader.op, Op::CSEL | Op::FCSEL | Op::BCOND) && e.lvl.get(k + 2) == Some(&0) && flags_overwritten(e, page, k + 2)
    };
    if !last_use {
        return false;
    }
    let logic = matches!(x.op, logical_immediate_ops!() | Op::LOGR);
    if logic {
        let (op, form) = logical_inputs(e, x);
        e.put_result(op.rd, op.destination(form));
    } else {
        addsub_for_condition(e, x);
    }
    let i = u32::try_from(k + 1).unwrap_or_default();
    if reader.op != Op::BCOND {
        e.r_reg = result_reg(x);
        return insn(e, reader, (i, e.base + 4 * u64::from(i)), (page, Some(x)));
    }
    let branch = Relative::of(reader, Form::Flags);
    let crate::branch::Predicate::Flags(cond) = branch.predicate else { return false };
    e.cond(cond.code(), Some(x));
    e.block(IF);
    if logic {
        e.nz(Logical::of(x).width);
        e.set(F);
    } else {
        let op = AddSub::of(x);
        e.addsub_flags(op.arith, op.width);
    }
    e.put_flags();
    e.taken_const(i, branch.target);
    e.end();
    true
}

// A taken back edge can discard NZCV only if the next iteration overwrites it before
// any flag read, helper or exit. Both fall-through and a stop at the target need the flags.
pub(super) fn loop_branch(e: &mut E, page: Page<'_, Insn>, (head, i): (usize, usize), x: &Insn) -> bool {
    if !matches!(x.op, add_immediate_ops!() | Op::ADDR | Op::ADDX) || !sets_flags(x) || e.lvl.get(i + 1) != Some(&0) {
        return false;
    }
    let Some(branch) = page.load(i + 1).insn() else { return false };
    let target = e.base + 4 * u64::try_from(head).unwrap_or_default();
    if branch.op != Op::BCOND || branch.imm.cast_unsigned() != target || !flags_overwritten(e, page, head) {
        return false;
    }
    let op = addsub_for_condition(e, x);
    let crate::branch::Predicate::Flags(cond) = Relative::of(branch, Form::Flags).predicate else { return false };
    e.cond(cond.code(), Some(x));
    e.tee(K);
    e.block(IF);
    e.acct(u32::try_from(i).unwrap_or_default() + 2);
    e.i32c(i64::try_from(head).unwrap_or_default());
    e.set(START);
    e.must_stop();
    e.op(I32_EQZ);
    e.byte(BR_IF);
    e.u(PARENT);
    e.end();
    e.addsub_flags(op.arith, op.width);
    e.put_flags();
    e.get(K);
    e.block(IF);
    e.pc_const(target);
    e.ret(LEAVE);
    e.end();
    true
}

#[cfg(not(feature = "wasm-float"))]
mod fused;
mod lanes;
mod scalar;
mod vector;
#[cfg(not(feature = "wasm-float"))]
pub(super) use fused::fmadd;
#[cfg(feature = "wasm-float")]
pub(super) use vector::permute_order;

#[derive(Clone, Copy)]
struct Site<'a> {
    i: u32,
    pc: u64,
    previous: Option<&'a Insn>,
    flags: Flags,
    store: bool,
}
pub(super) fn insn(e: &mut E, x: &Insn, (i, pc): (u32, u64), (page, previous): (Page<'_, Insn>, Option<&Insn>)) -> bool {
    let next = index(i) + 1;
    let dead = (sets_flags(x) || x.op == Op::CCMP) && e.lvl.get(next) == Some(&0) && flags_overwritten(e, page, next);
    if dead && (x.op == Op::CCMP || x.rd == 31) {
        return true;
    }
    // The next operation reads R before replacing it. An alternate entry must read the state instead.
    let overwritten = result_reg(x).is_some_and(|rd| e.lvl.get(next) == Some(&0) && page.load(next).insn().and_then(result_reg) == Some(rd));
    let site = Site { i, pc, previous, flags: if dead { Flags::Keep } else { Flags::Set }, store: !overwritten };
    scalar::emit(e, x, site) || lanes::emit(e, x, previous) || vector::emit(e, x)
}
