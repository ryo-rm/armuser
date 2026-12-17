// Integer instruction forms: arithmetic, logic, bit fields, conditions, branches and the integer vector forms.

use super::emit::{A, B, BS, CTX, E, F, K, LEAVE, R, ST, START, V, V_OFF};
use super::JitCtx;
use crate::classes::sha512_sha3 as sha;
use crate::decode::{Insn, Op};
use crate::engine::Page;
use crate::state::*;
use crate::{classes, sys};

#[derive(Clone, Copy)]
struct Word {
    wide: bool,
}

impl Word {
    fn constant(self, e: &mut E, n: i64) {
        if self.wide {
            e.i64c(n);
        } else {
            e.i32c(n);
        }
    }
    // i32.clz through i32.rotr have corresponding i64 operators in the same order.
    fn op(self, e: &mut E, op32: u8) {
        e.op(if self.wide { op32 + (0x79 - 0x67) } else { op32 });
    }
    fn reg(self, e: &mut E, n: u8, sp: bool) {
        if n == 31 && !sp {
            self.constant(e, 0);
        } else {
            e.get(ST);
            e.mem(if self.wide { 0x29 } else { 0x28 }, 8 * u32::from(n));
        }
    }
    fn temp(self) -> u32 {
        if self.wide {
            V
        } else {
            K
        }
    }
    fn pair(self, e: &mut E, n: u8, m: u8, sp: bool) {
        self.reg(e, n, sp);
        if n == m && n != 31 {
            e.tee(self.temp());
            e.get(self.temp());
        } else {
            self.reg(e, m, false);
        }
    }
    fn extend(self, e: &mut E) {
        if !self.wide {
            e.op(0xad); // i64.extend_i32_u
        }
    }
    fn result(self, e: &mut E) {
        self.extend(e);
        e.set(R);
    }
    fn local(self, e: &mut E, index: u32) {
        e.get(index);
        if !self.wide {
            e.op(0xa7);
        }
    }
    fn compare(self, e: &mut E, op32: u8) {
        e.op(if self.wide { op32 + (0x51 - 0x46) } else { op32 });
    }
    fn shift(self, e: &mut E, ty: u8, amount: i64) {
        if amount != 0 {
            self.constant(e, amount);
            self.op(e, [0x74, 0x76, 0x75, 0x78][usize::from(ty & 3)]);
        }
    }
    fn swap(self, e: &mut E, amount: i64, mask: i64) {
        e.tee(self.temp());
        self.shift(e, 1, amount);
        self.constant(e, mask);
        self.op(e, 0x71);
        e.get(self.temp());
        self.constant(e, mask);
        self.op(e, 0x71);
        self.shift(e, 0, amount);
        self.op(e, 0x72);
    }
    fn extended(self, e: &mut E, opt: u8, amount: i64) {
        if self.wide {
            e.extend(opt, amount as u32);
        } else {
            match opt {
                0 | 1 => {
                    e.i32c(if opt == 0 { 0xff } else { 0xffff });
                    e.op(0x71);
                }
                4 => e.op(0xc0), // i32.extend8_s
                5 => e.op(0xc1), // i32.extend16_s
                _ => {}
            }
            self.shift(e, 0, amount);
        }
    }
}

impl E<'_> {
    pub(super) fn mask_fpsr(&mut self) {
        let off = core::mem::offset_of!(CpuState, fpsr) as u32;
        self.get(ST);
        self.get(ST);
        self.mem(0x28, off);
        self.i32c(FPSR_BITS as i64);
        self.op(0x71);
        self.mem(0x36, off);
    }

    pub(super) fn store_scalar(&mut self, rd: u8) {
        let d = V_OFF + 16 * u32::from(rd & 31);
        self.mem(0x37, d);
        self.get(ST);
        self.i64c(0);
        self.mem(0x37, d + 8);
    }

    // A taken branch of the instruction at index i to the constant target t.
    fn taken_const(&mut self, i: u32, t: u64, base: u64) {
        let d = t.wrapping_sub(base);
        if d < PAGE && d & 3 == 0 {
            self.acct(i + 1);
            self.in_page(i, t, d);
        } else {
            self.get(ST);
            self.get(CTX);
            self.addr(t);
            self.since(i + 1);
            self.link();
        }
    }
    pub(super) fn in_page(&mut self, i: u32, t: u64, d: u64) {
        let j = (d >> 2) as usize;
        self.must_stop();
        self.block(0x04);
        self.pc_const(t);
        self.ret(LEAVE);
        self.end();
        self.i32c(j as i64);
        match self.lvl.get(j) {
            Some(&l) if j > i as usize && l != 0 => {
                self.set(START);
                self.byte(0x0c);
                self.u((self.open - l) as u64);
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
        self.op(0x7d);
        self.tee(B);
        self.i64c((!(PAGE - 1) | 3) as i64);
        self.op(0x83);
        self.op(0x50); // i64.eqz
        self.block(0x04);
        self.acct(i + 1);
        self.must_stop();
        self.block(0x04);
        self.pc_local(A);
        self.ret(LEAVE);
        self.end();
        self.get(B);
        self.i64c(2);
        self.op(0x88);
        self.op(0xa7);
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
            self.packed_cond(c >> 1, previous.is_some_and(|x| x.op == Op::CCMP));
        }
        if c & 1 != 0 && c != 15 {
            self.op(0x45);
        }
    }
    fn packed_cond(&mut self, pair: u8, local: bool) {
        let p = |e: &mut E| {
            if local {
                e.get(F);
            } else {
                e.get(ST);
                e.mem(0x28, 280);
            }
        };
        let bit = |e: &mut E, n: i64| {
            p(e);
            e.i32c(n);
            e.op(0x76);
            e.i32c(1);
            e.op(0x71);
        };
        match pair {
            0 => bit(self, 30),
            1 => bit(self, 29),
            2 => bit(self, 31),
            3 => bit(self, 28),
            4 => {
                p(self);
                self.i32c(29);
                self.op(0x76);
                self.i32c(3);
                self.op(0x71);
                self.i32c(1);
                self.op(0x46);
            }
            5 | 6 => {
                // n == v (and !z)
                p(self);
                self.i32c(31);
                self.op(0x76);
                bit(self, 28);
                self.op(0x73);
                if pair == 6 {
                    bit(self, 30);
                    self.op(0x72);
                }
                self.op(0x45);
            }
            _ => self.i32c(1),
        }
    }
    fn result_cond(&mut self, pair: u8, x: &Insn) {
        let word = Word { wide: x.sf != 0 };
        let logic = matches!(x.op, Op::LOGI | Op::LOGR);
        let sub = !logic && x.a & 1 != 0;
        match pair {
            0 => {
                self.get(R);
                self.op(0x50);
            }
            1 | 4 if logic => self.i32c(0),
            1 | 4 if sub => {
                self.get(A);
                self.get(B);
                self.op(if pair == 1 { 0x5a } else { 0x56 }); // unsigned >= or >
            }
            1 | 4 => {
                self.get(R);
                self.get(A);
                self.op(0x54);
                if pair == 4 {
                    self.get(R);
                    self.op(0x50);
                    self.op(0x45);
                    self.op(0x71);
                }
            }
            2 => {
                word.local(self, R);
                word.constant(self, 0);
                word.compare(self, 0x48);
            }
            3 if logic => self.i32c(0),
            3 => self.overflow(sub, word.wide),
            5 | 6 if logic => {
                word.local(self, R);
                word.constant(self, 0);
                word.compare(self, if pair == 5 { 0x4e } else { 0x4a }); // signed >= 0 or > 0
            }
            5 | 6 => {
                word.local(self, A);
                word.local(self, B);
                if sub {
                    word.compare(self, if pair == 5 { 0x4e } else { 0x4a });
                } else {
                    word.constant(self, -1);
                    word.op(self, 0x73);
                    word.compare(self, 0x4a);
                    if pair == 6 {
                        self.get(R);
                        self.op(0x50);
                        self.op(0x45);
                        self.op(0x71);
                    }
                }
            }
            _ => self.i32c(1),
        }
    }
    // pstate.NZCV = local F
    pub(super) fn put_flags(&mut self) {
        self.get(ST);
        self.get(ST);
        self.mem(0x28, 280);
        self.i32c(0x0fff_ffff);
        self.op(0x71);
        self.get(F);
        self.op(0x72);
        self.mem(0x36, 280);
    }
    fn nz(&mut self, sf: bool) {
        self.get(R);
        if sf {
            self.i64c(32);
            self.op(0x88);
        }
        self.op(0xa7);
        self.i32c(i64::from(i32::MIN));
        self.op(0x71);
        self.get(R);
        self.op(0x50);
        self.i32c(30);
        self.op(0x74);
        self.op(0x72);
    }
    fn addsub(&mut self, sub: bool, sf: bool, flags: bool) {
        let word = Word { wide: sf };
        if !flags {
            word.op(self, if sub { 0x6b } else { 0x6a });
            word.result(self);
            return;
        }
        word.extend(self);
        self.set(B);
        word.extend(self);
        self.tee(A);
        self.get(B);
        self.op(if sub { 0x7d } else { 0x7c });
        if !sf {
            self.op(0xa7);
            self.op(0xad);
        }
        self.set(R);
        self.nz(sf);
        self.get(if sub { A } else { R });
        self.get(if sub { B } else { A });
        self.op(if sub { 0x5a } else { 0x54 });
        self.i32c(29);
        self.op(0x74);
        self.op(0x72);
        self.overflow(sub, sf);
        self.i32c(28);
        self.op(0x74);
        self.op(0x72);
        self.set(F);
    }
    fn overflow(&mut self, sub: bool, sf: bool) {
        self.get(A);
        self.get(R);
        self.op(0x85);
        self.get(B);
        self.get(if sub { A } else { R });
        self.op(0x85);
        self.op(0x83);
        self.i64c(if sf { 63 } else { 31 });
        self.op(0x88);
        self.op(0xa7);
    }
    // extend_val of the value on the stack
    pub(super) fn extend(&mut self, opt: u8, sh: u32) {
        match opt {
            0 => {
                self.i64c(0xff);
                self.op(0x83);
            }
            1 => {
                self.i64c(0xffff);
                self.op(0x83);
            }
            2 => self.mask32(false),
            4 => self.op(0xc2),
            5 => self.op(0xc3),
            6 => self.op(0xc4),
            _ => {}
        }
        if sh != 0 {
            self.i64c(sh as i64);
            self.op(0x86);
        }
    }
}

fn sets_flags(x: &Insn) -> bool {
    match x.op {
        Op::ADDI | Op::ADDR | Op::ADDX => x.a & 2 != 0,
        Op::LOGI | Op::LOGR => x.a == 3,
        _ => false,
    }
}

fn flags_overwritten(e: &E, page: Page<'_>, i: u32) -> bool {
    for k in i as usize + 1..PAGE_WORDS {
        if e.lvl.get(k) != Some(&0) {
            break;
        }
        let Some(next) = page.load(k).insn() else { break };
        if sets_flags(next) || (next.op == Op::CCMP && next.a >= 14) {
            return true;
        }
        match next.op {
            Op::NOP
            | Op::MOVI
            | Op::MOVK
            | Op::ADDI
            | Op::ADDR
            | Op::ADDX
            | Op::LOGI
            | Op::LOGR
            | Op::BFM
            | Op::EXTR
            | Op::REV
            | Op::BITS
            | Op::MADD
            | Op::SHV
            | Op::VMOVI => {}
            Op::VBIN if (2..=6).contains(&next.a) => {}
            Op::V3S if next.a == 8 && next.sf != 0 && next.b & 3 == 3 && (next.ra != 0 || next.c != 0) => {}
            _ => break,
        }
    }
    false
}

pub(super) fn permute_order(kind: u32, part: u32, size: u32, q: bool) -> [u8; 16] {
    use crate::simd_lanes as lanes;
    lanes::join(lanes::permute(kind, part, size, q, FIRST, SECOND))
}

const FIRST: (u64, u64) = (0x0706_0504_0302_0100, 0x0f0e_0d0c_0b0a_0908);
const SECOND: (u64, u64) = (0x1716_1514_1312_1110, 0x1f1e_1d1c_1b1a_1918);

fn vector_or_element(e: &mut E, x: &Insn) {
    if matches!(x.op, Op::VELEM | Op::VELEML) {
        let size = x.b & 3;
        let offset = (x.imm as u32 & (15 >> size)) << size;
        e.get(ST);
        e.vmem(7 + u32::from(size), V_OFF + 16 * u32::from(x.rm & 31) + offset);
    } else {
        e.vget(x.rm);
    }
}

// Widen the low or high half with the source signedness. Each group of
// Wasm integer SIMD operators repeats at intervals of 32 for wider lanes.
fn widen(e: &mut E, x: &Insn) {
    let size = u32::from(x.b & 3);
    let stride = 32 * size;
    let extend = 0x87 + stride + 2 * u32::from(x.sf != 0) + u32::from(x.c != 0);
    e.get(ST);
    if matches!(x.a, 5 | 8 | 10) {
        e.vget(x.rd);
    }
    e.vget(x.rn);
    if !matches!(x.a, 1 | 3) {
        e.simd(extend);
    }
    if matches!(x.op, Op::VSHIFT | Op::V2M) {
        e.i32c(if x.op == Op::V2M { 8 << size } else { x.imm });
        e.simd(0x8b + stride);
    } else {
        vector_or_element(e, x);
        e.simd(extend);
        match x.a {
            0 | 1 => e.simd(0x8e + stride),
            2 | 3 => e.simd(0x91 + stride),
            5 | 7 => {
                e.simd(0x91 + stride);
                e.simd(0x80 + stride);
            }
            _ => e.simd(0x95 + stride),
        }
        if matches!(x.a, 5 | 8 | 10) {
            e.simd(if x.a == 10 { 0x91 } else { 0x8e } + stride);
        }
    }
    e.store_vector(x.rd, true);
}

// One instruction of this kind. False: not compiled here.
pub(super) fn insn(e: &mut E, x: &Insn, i: u32, pc: u64, page: Page<'_>, previous: Option<&Insn>) -> bool {
    let sf = x.sf != 0;
    let word = Word { wide: sf };
    let base = e.base;
    let dead = (sets_flags(x) || x.op == Op::CCMP) && flags_overwritten(e, page, i);
    if dead && (x.op == Op::CCMP || x.rd == 31) {
        return true;
    }
    match x.op {
        Op::NOP => {}
        Op::CACHE_WAIT if x.b == classes::cache_wait::WAIT => {}
        Op::SHA512_SHA3 if matches!(x.b, sha::EOR3 | sha::BCAX) => {
            e.get(ST);
            e.vget(x.rn);
            e.vget(x.rm);
            e.vget(x.ra);
            e.simd(if x.b == sha::EOR3 { 0x51 } else { 0x4f });
            e.simd(0x51);
            e.store_vector(x.rd, true);
        }
        Op::SHA512_SHA3 if matches!(x.b, sha::RAX1 | sha::XAR) => {
            for offset in [0, 8] {
                e.get(ST);
                for r in [x.rn, x.rm] {
                    e.get(ST);
                    e.mem(0x29, V_OFF + 16 * u32::from(r & 31) + offset);
                }
                if x.b == sha::RAX1 {
                    e.i64c(1);
                    e.op(0x89); // rotl
                    e.op(0x85);
                } else {
                    e.op(0x85);
                    e.i64c(x.imm);
                    e.op(0x8a); // rotr
                }
                e.mem(0x37, V_OFF + 16 * u32::from(x.rd & 31) + offset);
            }
        }
        Op::MOVI => {
            if x.rd & 31 != 31 {
                // ADR and ADRP decode to MOVI of an address of the page or near it (decode.rs).
                if x.a != 0 {
                    e.addr(x.imm as u64);
                } else {
                    e.i64c(x.imm);
                }
                e.set(R);
                e.put_xs(x.rd, R);
            }
        }
        Op::MOVK => {
            let sh = (x.a & 63) as u32;
            word.reg(e, x.rd, false);
            word.constant(e, !(0xffffi64 << sh));
            word.op(e, 0x71);
            word.constant(e, x.imm << sh);
            word.op(e, 0x72);
            word.result(e);
            e.put_xz(x.rd, R);
        }
        Op::ADDI | Op::ADDR | Op::ADDX => {
            let sp = x.op != Op::ADDR;
            if x.op == Op::ADDI {
                word.reg(e, x.rn, true);
                word.constant(e, x.imm);
            } else {
                word.pair(e, x.rn, x.rm, sp);
                if x.op == Op::ADDX {
                    word.extended(e, x.b, x.imm);
                } else {
                    word.shift(e, x.c, x.imm);
                }
            }
            let flags = x.a & 2 != 0;
            e.addsub(x.a & 1 != 0, sf, flags && !dead);
            if flags && !dead {
                e.put_flags();
            }
            if sp && !flags {
                e.put_xs(x.rd, R);
            } else {
                e.put_xz(x.rd, R);
            }
        }
        Op::LOGI | Op::LOGR => {
            let zero_lhs = x.rn == 31 && matches!(x.a, 1 | 2);
            if x.op == Op::LOGI {
                if !zero_lhs {
                    word.reg(e, x.rn, false);
                }
                word.constant(e, x.imm);
            } else {
                if zero_lhs {
                    word.reg(e, x.rm, false);
                } else {
                    word.pair(e, x.rn, x.rm, false);
                }
                word.shift(e, x.c, x.imm);
                if x.b != 0 {
                    word.constant(e, -1);
                    word.op(e, 0x73);
                }
            }
            if !zero_lhs {
                word.op(
                    e,
                    match x.a {
                        1 => 0x72,
                        2 => 0x73,
                        _ => 0x71,
                    },
                );
            }
            word.result(e);
            if x.a == 3 && !dead {
                e.nz(sf);
                e.set(F);
                e.put_flags();
            }
            if x.op == Op::LOGI && x.a != 3 {
                e.put_xs(x.rd, R);
            } else {
                e.put_xz(x.rd, R);
            }
        }
        Op::BFM => {
            let mask = x.imm & x.imm2;
            word.reg(e, x.rn, false);
            if x.a == 0 || (x.a == 1 && x.rn == x.rd) {
                e.tee(word.temp());
            }
            word.shift(e, 3, i64::from(x.rm));
            word.constant(e, mask);
            word.op(e, 0x71);
            match x.a {
                0 => {
                    let top = if sf { 63 } else { 31 };
                    e.get(word.temp());
                    word.shift(e, 0, top - i64::from(x.ra));
                    word.shift(e, 2, top);
                    word.constant(e, !x.imm2);
                    word.op(e, 0x71);
                    word.op(e, 0x72);
                }
                1 => {
                    if x.rn == x.rd {
                        e.get(word.temp());
                    } else {
                        word.reg(e, x.rd, false);
                    }
                    word.constant(e, !mask);
                    word.op(e, 0x71);
                    word.op(e, 0x72);
                }
                _ => {}
            }
            word.result(e);
            e.put_xz(x.rd, R);
        }
        Op::EXTR => {
            let lsb = i64::from(x.ra);
            word.reg(e, x.rm, false);
            if x.rm == x.rn {
                word.shift(e, 3, lsb);
            } else if lsb != 0 {
                word.shift(e, 1, lsb);
                word.reg(e, x.rn, false);
                word.shift(e, 0, (if sf { 64 } else { 32 }) - lsb);
                word.op(e, 0x72);
            }
            word.result(e);
            e.put_xz(x.rd, R);
        }
        Op::CCMP => {
            e.cond(x.a, previous);
            e.block(0x04);
            if x.c & 2 != 0 {
                word.reg(e, x.rn, false);
                word.constant(e, x.imm);
            } else {
                word.pair(e, x.rn, x.rm, false);
            }
            e.addsub(x.c & 1 != 0, sf, true);
            e.byte(0x05);
            e.i32c(((x.b as u32) << 28) as i64);
            e.set(F);
            e.end();
            e.put_flags();
        }
        // mrs of the thread pointers (sys.rs, sysreg_read)
        Op::INT_MISC if x.b == classes::int_misc::MRS && (x.imm as u32 == sys::ENC_TPIDR_EL0 || x.imm as u32 == sys::ENC_TPIDRRO_EL0) => {
            e.get(CTX);
            e.mem(0x28, ctx!(trap));
            e.block(0x04);
            e.helper(i, pc);
            e.byte(0x05);
            e.get(ST);
            let off = if x.imm as u32 == sys::ENC_TPIDR_EL0 {
                core::mem::offset_of!(CpuState, tpidr_el0)
            } else {
                core::mem::offset_of!(CpuState, tpidrro_el0)
            };
            e.mem(0x29, off as u32);
            e.set(R);
            e.put_xz(x.rd, R);
            e.end();
        }
        Op::REV | Op::BITS => {
            word.reg(e, x.rn, false);
            if x.op == Op::REV || x.a == 0 {
                let group = if x.op == Op::BITS {
                    word.swap(e, 1, 0x5555_5555_5555_5555);
                    word.swap(e, 2, 0x3333_3333_3333_3333);
                    word.swap(e, 4, 0x0f0f_0f0f_0f0f_0f0f);
                    if sf {
                        64
                    } else {
                        32
                    }
                } else {
                    x.a
                };
                if group == 64 {
                    e.set(R);
                    e.bswap();
                    e.get(R);
                } else {
                    word.swap(e, 8, 0x00ff_00ff_00ff_00ff);
                    if group == 32 {
                        if sf {
                            word.swap(e, 16, 0x0000_ffff_0000_ffff);
                        } else {
                            word.shift(e, 3, 16);
                        }
                    }
                }
            } else {
                if x.a != 1 {
                    e.tee(word.temp());
                    e.get(word.temp());
                    word.shift(e, 2, if sf { 63 } else { 31 });
                    word.op(e, 0x73);
                    word.shift(e, 0, 1);
                    word.constant(e, 1);
                    word.op(e, 0x72);
                }
                word.op(e, 0x67); // clz
            }
            word.result(e);
            e.put_xz(x.rd, R);
        }
        Op::CSEL => {
            word.pair(e, x.rn, x.rm, false);
            if x.b != 0 {
                word.constant(e, -1);
                word.op(e, 0x73);
            }
            if x.c != 0 {
                word.constant(e, 1);
                word.op(e, 0x6a);
            }
            e.cond(x.a, previous);
            e.op(0x1b); // select
            word.result(e);
            e.put_xz(x.rd, R);
        }
        Op::DIV => {
            // W division fits in i64 even for INT_MIN / -1. Handle the X signed overflow
            // by negating for every divisor of -1, which wraps as AArch64 requires.
            let signed = x.a != 0;
            for (reg, local) in [(x.rn, A), (x.rm, B)] {
                e.xz(reg);
                if !sf && signed {
                    e.op(0xc4); // i64.extend32_s
                } else {
                    e.mask32(sf);
                }
                e.set(local);
            }
            e.i64c(0);
            e.set(R);
            e.block(0x02);
            e.get(B);
            e.op(0x50);
            e.byte(0x0d);
            e.u(0);
            if sf && signed {
                e.get(B);
                e.i64c(-1);
                e.op(0x51);
                e.block(0x04);
                e.i64c(0);
                e.get(A);
                e.op(0x7d);
                e.set(R);
                e.byte(0x0c);
                e.u(1);
                e.end();
            }
            e.get(A);
            e.get(B);
            e.op(if signed { 0x7f } else { 0x80 });
            e.mask32(sf);
            e.set(R);
            e.end();
            e.put_xz(x.rd, R);
        }
        Op::MADD => {
            let word = Word { wide: sf || x.b != 0 };
            word.reg(e, x.ra, false);
            if x.ra == x.rn || x.ra == x.rm {
                e.tee(word.temp());
            }
            for (i, n) in [x.rn, x.rm].into_iter().enumerate() {
                if n == x.ra || (i == 1 && n == x.rn) {
                    e.get(word.temp());
                } else {
                    word.reg(e, n, false);
                    if i == 0 && n == x.rm {
                        e.tee(word.temp());
                    }
                }
                match x.b {
                    1 => e.op(0xc4), // i64.extend32_s
                    2 => e.mask32(false),
                    _ => {}
                }
            }
            word.op(e, 0x6c);
            word.op(e, if x.a != 0 { 0x6b } else { 0x6a });
            word.result(e);
            e.put_xz(x.rd, R);
        }
        Op::SHV => {
            word.pair(e, x.rn, x.rm, false);
            word.op(e, [0x74, 0x76, 0x75, 0x78][usize::from(x.a & 3)]);
            word.result(e);
            e.put_xz(x.rd, R);
        }
        Op::B => e.taken_const(i, x.imm as u64, base),
        Op::BL => {
            e.addr(pc.wrapping_add(4));
            e.set(R);
            e.put_xs(30, R);
            e.taken_const(i, x.imm as u64, base);
        }
        Op::BCOND | Op::CBZ | Op::TBZ => {
            match x.op {
                Op::BCOND => e.cond(x.a, previous),
                Op::CBZ => {
                    word.reg(e, x.rd, false);
                    e.op(if sf { 0x50 } else { 0x45 });
                    if x.a != 0 {
                        e.op(0x45);
                    }
                }
                _ => {
                    e.xz(x.rd);
                    e.i64c((x.a & 63) as i64);
                    e.op(0x88);
                    e.i64c(1);
                    e.op(0x83);
                    e.op(0xa7);
                    if x.b == 0 {
                        e.op(0x45);
                    }
                }
            }
            e.block(0x04);
            e.taken_const(i, x.imm as u64, base);
            e.end();
        }
        Op::BR | Op::BLR | Op::RET => {
            e.xz(x.rn);
            e.set(A);
            if x.op == Op::BLR {
                e.addr(pc.wrapping_add(4));
                e.set(R);
                e.put_xs(30, R);
            }
            e.taken_dyn(i);
        }
        Op::VSMOV => {
            let size = x.a & 3;
            e.get(ST);
            e.mem([0x30, 0x32, 0x34, 0x29][size as usize], V_OFF + 16 * u32::from(x.rn & 31) + ((x.imm as u32) << size));
            e.mask32(sf);
            e.set(R);
            e.put_xz(x.rd, R);
        }
        Op::FMOV_GF | Op::VUMOV => {
            let size = if x.op == Op::VUMOV {
                x.a & 3
            } else if sf {
                3
            } else {
                2
            };
            let lane = if x.op == Op::VUMOV { x.imm as u32 } else { 0 };
            e.get(ST);
            e.mem([0x31, 0x33, 0x35, 0x29][size as usize], V_OFF + 16 * u32::from(x.rn & 31) + (lane << size));
            e.set(R);
            e.put_xz(x.rd, R);
        }
        Op::FMOV_TFG => {
            e.get(ST);
            e.xz(x.rn);
            e.mem(0x37, V_OFF + 16 * u32::from(x.rd & 31) + 8);
        }
        Op::FMOV_TGF => {
            e.get(ST);
            e.mem(0x29, V_OFF + 16 * u32::from(x.rn & 31) + 8);
            e.set(R);
            e.put_xz(x.rd, R);
        }
        Op::FMOVI => {
            e.get(ST);
            e.i64c(x.imm);
            e.store_scalar(x.rd);
        }
        Op::FCSEL | Op::FMOVR | Op::FUN if x.op != Op::FUN || x.b <= 1 => {
            let load = |e: &mut E, n: u8| {
                e.get(ST);
                e.mem(if x.a == 0 { 0x35 } else { 0x29 }, V_OFF + 16 * u32::from(n & 31));
            };
            e.get(ST);
            load(e, x.rn);
            if x.op == Op::FCSEL {
                load(e, x.rm);
                e.cond(x.b, previous);
                e.op(0x1b);
            } else if x.op == Op::FUN {
                e.mask_fpsr();
                let sign = if x.a == 0 { 1 << 31 } else { i64::MIN };
                e.i64c(if x.b == 0 { !sign } else { sign });
                e.op(if x.b == 0 { 0x83 } else { 0x85 });
            }
            e.store_scalar(x.rd);
        }
        Op::FMOV_FG => {
            e.get(ST);
            e.xz(x.rn);
            e.mask32(sf);
            e.store_scalar(x.rd);
        }
        Op::V3S if x.a == 16 && x.b == 3 && x.ra != 0 && x.sf == 0 => {
            // ADD Dd, Dn, Dm
            e.get(ST);
            e.get(ST);
            e.mem(0x29, V_OFF + 16 * u32::from(x.rn & 31));
            e.get(ST);
            e.mem(0x29, V_OFF + 16 * u32::from(x.rm & 31));
            e.op(0x7c);
            e.store_scalar(x.rd);
        }
        Op::HALF_CONVERT if x.a == classes::half_convert::FMOV_TO => {
            e.mask_fpsr();
            e.get(ST);
            e.mem(0x33, V_OFF + 16 * u32::from(x.rn & 31));
            e.set(R);
            e.put_xz(x.rd, R);
        }
        Op::HALF_CONVERT if x.a == classes::half_convert::FMOV_FROM => {
            e.mask_fpsr();
            e.get(ST);
            e.xz(x.rn);
            e.i64c(0xffff);
            e.op(0x83);
            e.store_scalar(x.rd);
        }
        Op::VINSG | Op::VINSE | Op::VDUPS | Op::VDUPE => {
            let size = x.a & 3;
            let lane = |r: u8, k: i64| V_OFF + 16 * u32::from(r & 31) + ((k as u32 & (15 >> size)) << size);
            e.get(ST);
            if x.op == Op::VINSG {
                e.xz(x.rn);
            } else {
                e.get(ST);
                let src = lane(x.rn, if x.op == Op::VINSE { x.imm2 } else { x.imm });
                if x.op == Op::VDUPE {
                    e.vmem(7 + u32::from(size), src);
                    if x.b == 0 {
                        e.vconst(u64::MAX, 0);
                        e.simd(0x4e);
                    }
                    e.vmem(0x0b, lane(x.rd, 0));
                    return true;
                }
                e.mem([0x31, 0x33, 0x35, 0x29][size as usize], src);
            }
            if x.op == Op::VDUPS {
                e.store_scalar(x.rd);
            } else {
                e.mem([0x3c, 0x3d, 0x3e, 0x37][size as usize], lane(x.rd, x.imm));
            }
        }
        Op::VDUPG => {
            e.get(ST);
            e.xz(x.rn);
            if x.a != 3 {
                e.op(0xa7);
            }
            e.simd(0x0f + u32::from(x.a & 3)); // i8x16 .. i64x2.splat
            if x.b == 0 {
                e.vconst(u64::MAX, 0);
                e.simd(0x4e);
            }
            e.vmem(0x0b, V_OFF + 16 * u32::from(x.rd & 31));
        }
        Op::HALF_SCALAR
            if matches!(x.b, classes::half_scalar::SELECT | classes::half_scalar::IMMEDIATE) || (x.b == classes::half_scalar::ONE && x.a <= 2) =>
        {
            use classes::half_scalar as half;
            e.mask_fpsr();
            e.get(ST);
            let load = |e: &mut E, n: u8| {
                e.get(ST);
                e.mem(0x33, V_OFF + 16 * u32::from(n & 31));
            };
            if x.b == half::IMMEDIATE {
                e.i64c(x.imm);
            } else {
                load(e, x.rn);
                if x.b == half::SELECT {
                    load(e, x.rm);
                    e.cond(x.a, previous);
                    e.op(0x1b);
                } else if x.a != 0 {
                    e.i64c(if x.a == 1 { 0x7fff } else { 0x8000 });
                    e.op(if x.a == 1 { 0x83 } else { 0x85 });
                }
            }
            e.store_scalar(x.rd);
        }
        Op::HALF_VEC_ARITH if x.b == classes::half_vec_arith::IMMEDIATE => {
            e.mask_fpsr();
            e.get(ST);
            e.splat64((x.imm as u16 as u64) * 0x0001_0001_0001_0001);
            e.store_vector(x.rd, x.c != 0);
        }
        Op::HALF_VEC_MISC if matches!(x.a, classes::half_vec_misc::FABS | classes::half_vec_misc::FNEG) => {
            e.mask_fpsr();
            e.get(ST);
            e.vget(x.rn);
            e.splat64(0x8000_8000_8000_8000);
            e.simd(if x.a == classes::half_vec_misc::FABS { 0x4f } else { 0x51 });
            e.store_vector(x.rd, x.c != 0);
        }
        Op::VADDPS => {
            let at = V_OFF + 16 * u32::from(x.rn & 31);
            e.get(ST);
            for offset in [at, at + 8] {
                e.get(ST);
                e.mem(0x29, offset);
            }
            e.op(0x7c);
            e.store_scalar(x.rd);
        }
        Op::VLOGI => {
            e.get(ST);
            e.vget(x.rd);
            e.splat64(x.imm as u64);
            e.simd(if x.b != 0 { 0x50 } else { 0x4f });
            e.store_vector(x.rd, x.a != 0);
        }
        Op::V2M if x.a == 5 && x.imm != 0 => {
            e.get(ST);
            for offset in [0, 8] {
                e.get(ST);
                e.mem(0x29, V_OFF + 16 * u32::from(x.rn & 31) + offset);
                let wide = Word { wide: true };
                wide.swap(e, 1, 0x5555_5555_5555_5555);
                wide.swap(e, 2, 0x3333_3333_3333_3333);
                wide.swap(e, 4, 0x0f0f_0f0f_0f0f_0f0f);
                if offset == 0 {
                    e.simd(0x12); // i64x2.splat
                } else {
                    e.simd(0x1e); // i64x2.replace_lane
                    e.byte(1);
                }
            }
            e.store_vector(x.rd, x.c != 0);
        }
        Op::V2M if x.a == 11 => {
            e.get(ST);
            e.vget(x.rn);
            e.simd(0x60 + 32 * u32::from(x.b & 3) + u32::from(sf)); // abs or neg
            e.store_vector(x.rd, x.c != 0);
        }
        Op::V2M if x.a == 5 => {
            e.get(ST);
            e.vget(x.rn);
            e.simd(if sf { 0x4d } else { 0x62 }); // NOT or CNT
            e.store_vector(x.rd, x.c != 0);
        }
        Op::VSHIFT if matches!(x.a, 0 | 1 | 5) => {
            let size = u32::from(x.b & 3);
            let width = 8 << size;
            e.get(ST);
            if x.a == 1 {
                e.vget(x.rd);
            }
            // Wasm reduces shift counts modulo width. A full right shift
            // instead produces zero or copies the sign to every bit.
            if sf && x.imm == width {
                e.vconst(0, 0);
            } else {
                e.vget(x.rn);
                e.i32c(x.imm.min(width - 1));
                e.simd(0x6b + 32 * size + if x.a == 5 { 0 } else { 1 + u32::from(sf) });
            }
            if x.a == 1 {
                e.simd(0x6e + 32 * size);
            }
            e.store_vector(x.rd, x.c != 0);
        }
        Op::VSHIFT if x.a == 13 => widen(e, x),
        Op::V2M if x.a == 19 => widen(e, x),
        Op::VDIFF | Op::VELEML if matches!(x.a, 0..=3 | 5 | 7 | 8 | 10 | 12) => widen(e, x),
        Op::V3S | Op::VELEM if matches!(x.a, 18 | 19) && x.b != 0 => {
            let stride = 32 * u32::from(x.b & 3);
            e.get(ST);
            if x.a == 18 {
                e.vget(x.rd);
            }
            e.vget(x.rn);
            vector_or_element(e, x);
            e.simd(0x75 + stride); // mul
            if x.a == 18 {
                e.simd(if sf { 0x71 } else { 0x6e } + stride);
            }
            e.store_vector(x.rd, x.c != 0);
        }
        Op::V3S | Op::V2M if (x.op == Op::V3S && matches!(x.a, 6 | 7 | 17)) || (x.op == Op::V2M && matches!(x.a, 8..=10)) => {
            let size = u32::from(x.b & 3);
            let eq = if size == 3 { 0xd6 } else { 0x23 + 10 * size };
            e.get(ST);
            // i64x2 has signed comparisons only. Bias both unsigned
            // operands by the sign bit before comparing them.
            for (second, reg) in [(false, x.rn), (true, x.rm)] {
                if second && x.op == Op::V2M {
                    e.vconst(0, 0);
                } else {
                    e.vget(reg);
                    if size == 3 && sf && x.a <= 7 {
                        e.splat64(1 << 63);
                        e.simd(0x51);
                    }
                }
            }
            let step = if size == 3 { 1 } else { 2 };
            let op = match x.a {
                6 | 7 => 2 + (if x.a == 6 { 1 } else { 3 }) * step + u32::from(sf && size != 3),
                8 => 2 + (if sf { 3 } else { 1 }) * step,
                9 if sf => 2 + 2 * step,
                10 => 2,
                17 if !sf => {
                    e.simd(0x4e);
                    e.vconst(0, 0);
                    1
                }
                _ => 0,
            };
            e.simd(eq + op);
            e.store_vector(x.rd, x.c != 0);
        }
        Op::V3S if matches!(x.a, 12 | 13 | 16 | 20 | 21 | 23) => {
            e.get(ST);
            let size = x.b & 3;
            let q = x.c != 0;
            if x.a >= 20 {
                for odd in [0, 1] {
                    e.vget(x.rn);
                    e.vget(x.rm);
                    e.shuffle(permute_order(1, odd, u32::from(size), q));
                }
            } else {
                e.vget(x.rn);
                e.vget(x.rm);
            }
            let op = match x.a {
                12 | 20 => 0x78 + u32::from(sf), // max
                13 | 21 => 0x76 + u32::from(sf), // min
                16 if sf => 0x71,                // sub
                _ => 0x6e,                       // add
            };
            e.simd(op + 32 * u32::from(size));
            e.store_vector(x.rd, q);
        }
        Op::VEXT | Op::VPERM | Op::V2M if x.op != Op::V2M || x.a <= 1 || (x.a == 18 && !sf && x.ra == 0) => {
            use crate::simd_lanes as lanes;
            let q = if x.op == Op::VEXT { x.b } else { x.c } != 0;
            let order = match x.op {
                Op::VEXT => lanes::join(lanes::ext(x.imm as u32, q, FIRST, SECOND)),
                Op::VPERM => permute_order(u32::from(x.a & 3), u32::from(x.a >> 2), u32::from(x.b), q),
                _ => {
                    let Some((order, _)) = lanes::two_reg(x, FIRST, SECOND) else { return false };
                    lanes::join(order)
                }
            };
            e.get(ST);
            e.vget(x.rn);
            e.vget(if x.op == Op::V2M { x.rd } else { x.rm });
            e.shuffle(order);
            e.store_vector(x.rd, q);
        }
        Op::VEC_FP_UNARY if matches!(x.a, classes::vec_fp_unary::FABS | classes::vec_fp_unary::FNEG) => {
            e.get(ST);
            e.vget(x.rn);
            e.mask_fpsr();
            e.splat64(if x.b == 0 { 0x8000_0000_8000_0000 } else { 1 << 63 });
            e.simd(if x.a == classes::vec_fp_unary::FABS { 0x4f } else { 0x51 });
            e.store_vector(x.rd, x.c != 0);
        }
        Op::VBIT | Op::VEC_FP_COMPARE if x.op == Op::VBIT || matches!(x.a, classes::vec_fp_compare::BSL | classes::vec_fp_compare::BIF) => {
            let regs = if x.op == Op::VBIT {
                [x.rn, x.rd, x.rm]
            } else if x.a == classes::vec_fp_compare::BSL {
                [x.rn, x.rm, x.rd]
            } else {
                [x.rd, x.rn, x.rm]
            };
            e.get(ST);
            for r in regs {
                e.vget(r);
            }
            e.simd(0x52); // v128.bitselect
            e.store_vector(x.rd, x.c != 0);
        }
        Op::VBIN if (2..=6).contains(&x.a) => {
            e.get(ST);
            e.vget(x.rn);
            e.vget(x.rm);
            if x.a == 5 {
                e.simd(0x4d); // v128.not
            }
            e.simd(match x.a {
                2 => 0x4e,
                3 => 0x4f, // v128.andnot
                4 | 5 => 0x50,
                _ => 0x51,
            });
            e.store_vector(x.rd, x.c != 0);
        }
        // MOVI, MVNI and FMOV (vector, immediate): the pattern of 64 bits in imm (simd.rs, vmovi)
        Op::VMOVI => {
            let at = V_OFF + 16 * (x.rd as u32 & 31);
            e.get(ST);
            e.i64c(x.imm);
            e.mem(0x37, at);
            e.get(ST);
            e.i64c(if x.a != 0 { x.imm } else { 0 });
            e.mem(0x37, at + 8);
        }
        // USHL of doublewords, vector 2D or scalar (simd_int.rs, three_same_lanes): the low byte of each lane of Vm, signed, shifts left
        // when positive and right when negative; by 64 or more the lane is 0.
        Op::V3S if x.a == 8 && x.sf != 0 && x.b & 3 == 3 && (x.ra != 0 || x.c != 0) => {
            let (n, m, d) = (V_OFF + 16 * (x.rn as u32 & 31), V_OFF + 16 * (x.rm as u32 & 31), V_OFF + 16 * (x.rd as u32 & 31));
            let lanes = if x.ra != 0 { 1 } else { 2 };
            for l in 0..lanes {
                e.get(ST);
                e.mem(0x29, n + 8 * l);
                e.set(A);
                e.get(ST);
                e.mem(0x30, m + 8 * l); // i64.load8_s
                e.set(B);
                e.get(ST);
                e.get(A);
                e.get(B);
                e.op(0x86);
                e.i64c(0);
                e.get(B);
                e.i64c(64);
                e.op(0x54);
                e.op(0x1b);
                e.get(A);
                e.i64c(0);
                e.get(B);
                e.op(0x7d);
                e.tee(B);
                e.op(0x88);
                e.i64c(0);
                e.get(B);
                e.i64c(64);
                e.op(0x54);
                e.op(0x1b);
                // B is the negated amount here: a left shift when it is at most 0
                e.get(B);
                e.i64c(0);
                e.op(0x57); // i64.le_s
                e.op(0x1b);
                e.mem(0x37, d + 8 * l);
            }
            if lanes == 1 {
                e.get(ST);
                e.i64c(0);
                e.mem(0x37, d + 8);
            }
        }
        _ => return false,
    }
    true
}
