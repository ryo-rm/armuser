// Integer instruction forms: arithmetic, logic, bit fields, conditions, branches and the integer vector forms.

use super::emit::{A, B, BS, CTX, E, F, K, LEAVE, M32, R, ST, START, V, V_OFF};
use super::JitCtx;
use crate::decode::{Insn, Op};
use crate::state::*;
use crate::{classes, sys};

impl E<'_> {
    // A taken branch of the instruction at index i to the constant target t.
    fn taken_const(&mut self, i: u32, t: u64, base: u64) {
        let d = t.wrapping_sub(base);
        if d < PAGE && d & 3 == 0 {
            self.acct(i + 1);
            let j = (d >> 2) as usize;
            self.must_stop();
            self.block(0x04);
            self.pc_const(t);
            self.ret(LEAVE);
            self.end();
            self.i32c(j as i64);
            match self.lvl.get(j) {
                // A word ahead whose block is still open: straight to it.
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
        } else {
            self.get(ST);
            self.get(CTX);
            self.addr(t);
            self.since(i + 1);
            self.link();
        }
    }
    // A taken branch to the target in local A.
    fn taken_dyn(&mut self, i: u32) {
        self.get(A);
        self.get(BS);
        self.op(0x7d);
        self.tee(B);
        self.i64c(PAGE as i64);
        self.op(0x54); // i64.lt_u
        self.get(B);
        self.i64c(3);
        self.op(0x83);
        self.op(0x50); // i64.eqz
        self.op(0x71); // i32.and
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
    // The condition c of the flags, as an i32 0 or 1.
    fn cond(&mut self, c: u8) {
        let p = |e: &mut E| {
            e.get(ST);
            e.mem(0x28, 280);
        };
        let bit = |e: &mut E, n: i64| {
            p(e);
            e.i32c(n);
            e.op(0x76);
            e.i32c(1);
            e.op(0x71);
        };
        match c >> 1 {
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
                if c >> 1 == 6 {
                    bit(self, 30);
                    self.op(0x72);
                }
                self.op(0x45);
            }
            _ => self.i32c(1),
        }
        if c & 1 != 0 && c != 15 {
            self.op(0x45);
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
    // F = N and Z of local R (C and V 0)
    fn nz_flags(&mut self, sf: bool) {
        let w = if sf { 63 } else { 31 };
        self.get(R);
        self.i64c(w);
        self.op(0x88);
        self.op(0xa7);
        self.i32c(31);
        self.op(0x74);
        self.get(R);
        self.op(0x50);
        self.i32c(30);
        self.op(0x74);
        self.op(0x72);
        self.set(F);
    }
    // R = A + B or A - B (locals), with F the flags when `flags`.
    fn addsub(&mut self, sub: bool, sf: bool, flags: bool) {
        if !sf {
            for l in [A, B] {
                self.get(l);
                self.mask32(false);
                self.set(l);
            }
        }
        self.get(A);
        self.get(B);
        self.op(if sub { 0x7d } else { 0x7c });
        self.set(R);
        if !flags {
            self.get(R);
            self.mask32(sf);
            self.set(R);
            return;
        }
        // C into F
        if sub {
            self.get(A);
            self.get(B);
            self.op(0x5a); // ge_u
        } else if sf {
            self.get(R);
            self.get(A);
            self.op(0x54); // lt_u
        } else {
            self.get(R);
            self.i64c(32);
            self.op(0x88);
            self.op(0xa7);
        }
        self.i32c(29);
        self.op(0x74);
        self.set(F);
        self.get(R);
        self.mask32(sf);
        self.set(R);
        let w = if sf { 63 } else { 31 };
        // V: ((a ^ b) [^ -1 for add]) & (a ^ r), top bit
        self.get(A);
        self.get(B);
        self.op(0x85);
        if !sub {
            self.i64c(-1);
            self.op(0x85);
        }
        self.get(A);
        self.get(R);
        self.op(0x85);
        self.op(0x83);
        self.i64c(w);
        self.op(0x88);
        self.i64c(1);
        self.op(0x83);
        self.op(0xa7);
        self.i32c(28);
        self.op(0x74);
        self.get(F);
        self.op(0x72);
        // N, Z
        self.get(R);
        self.i64c(w);
        self.op(0x88);
        self.op(0xa7);
        self.i32c(31);
        self.op(0x74);
        self.op(0x72);
        self.get(R);
        self.op(0x50);
        self.i32c(30);
        self.op(0x74);
        self.op(0x72);
        self.set(F);
    }
    // shift_val of the value on the stack by a constant
    fn shift_const(&mut self, ty: u8, amt: u32, sf: bool) {
        self.mask32(sf);
        if amt != 0 {
            match (ty, sf) {
                (0, _) => {
                    self.i64c(amt as i64);
                    self.op(0x86);
                }
                (1, _) => {
                    self.i64c(amt as i64);
                    self.op(0x88);
                }
                (2, true) => {
                    self.i64c(amt as i64);
                    self.op(0x87);
                }
                (3, true) => {
                    self.i64c(amt as i64);
                    self.op(0x8a);
                }
                (t, false) => {
                    self.op(0xa7);
                    self.i32c(amt as i64);
                    self.op(if t == 2 { 0x75 } else { 0x78 });
                    self.op(0xad);
                }
                _ => {}
            }
            self.mask32(sf);
        }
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

// One instruction of this kind. False: not compiled here.
pub(super) fn insn(e: &mut E, x: &Insn, i: u32, pc: u64, base: u64) -> bool {
    let sf = x.sf != 0;
    match x.op {
        Op::NOP => {}
        Op::MOVI => {
            if x.rd & 31 != 31 {
                // ADR and ADRP decode to MOVI of an address of the page or near it (decode.rs).
                if e.words.get(i as usize).is_some_and(|&w| w & 0x1f00_0000 == 0x1000_0000) {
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
            e.xz(x.rd);
            e.i64c(!(0xffffi64 << sh));
            e.op(0x83);
            e.i64c(x.imm << sh);
            e.op(0x84);
            e.mask32(sf);
            e.set(R);
            e.put_xz(x.rd, R);
        }
        Op::ADDI => {
            e.xs(x.rn);
            e.set(A);
            e.i64c(x.imm);
            e.set(B);
            let fl = x.a & 2 != 0;
            e.addsub(x.a & 1 != 0, sf, fl);
            if fl {
                e.put_flags();
                e.put_xz(x.rd, R);
            } else {
                e.put_xs(x.rd, R);
            }
        }
        Op::ADDR => {
            e.xz(x.rn);
            e.set(A);
            e.xz(x.rm);
            e.shift_const(x.c, x.imm as u32, sf);
            e.set(B);
            let fl = x.a & 2 != 0;
            e.addsub(x.a & 1 != 0, sf, fl);
            if fl {
                e.put_flags();
            }
            e.put_xz(x.rd, R);
        }
        Op::ADDX => {
            e.xs(x.rn);
            e.set(A);
            e.xz(x.rm);
            e.extend(x.b, x.imm as u32);
            e.set(B);
            let fl = x.a & 2 != 0;
            e.addsub(x.a & 1 != 0, sf, fl);
            if fl {
                e.put_flags();
                e.put_xz(x.rd, R);
            } else {
                e.put_xs(x.rd, R);
            }
        }
        Op::LOGI | Op::LOGR => {
            e.xz(x.rn);
            e.mask32(sf);
            if x.op == Op::LOGI {
                e.i64c(x.imm);
            } else {
                e.xz(x.rm);
                e.shift_const(x.c, x.imm as u32, sf);
                if x.b != 0 {
                    e.i64c(-1);
                    e.op(0x85);
                }
            }
            e.mask32(sf);
            e.op(match x.a {
                1 => 0x84,
                2 => 0x85,
                _ => 0x83,
            });
            e.set(R);
            if x.a == 3 {
                e.nz_flags(sf);
                e.put_flags();
                e.put_xz(x.rd, R);
            } else if x.op == Op::LOGI {
                e.put_xs(x.rd, R);
            } else {
                e.put_xz(x.rd, R);
            }
        }
        Op::BFM => {
            let (immr, imms) = (x.rm as u32, x.ra as u32);
            let ones: i64 = if sf { -1 } else { M32 };
            e.xz(x.rn);
            e.mask32(sf);
            e.set(A); // src
            if x.a == 1 {
                e.xz(x.rd);
                e.mask32(sf);
            } else {
                e.i64c(0);
            }
            e.set(V); // dst
                      // bot = (dst & !wm) | (ror(src) & wm)
            e.get(V);
            e.i64c(!x.imm);
            e.op(0x83);
            e.get(A);
            if sf {
                e.i64c(immr as i64);
                e.op(0x8a);
            } else {
                e.op(0xa7);
                e.i32c(immr as i64);
                e.op(0x78);
                e.op(0xad);
            }
            e.i64c(x.imm);
            e.op(0x83);
            e.op(0x84);
            e.set(B);
            // top
            match x.a {
                0 => {
                    e.get(A);
                    e.i64c(63 - (imms & 63) as i64);
                    e.op(0x86);
                    e.i64c(63);
                    e.op(0x87);
                    e.i64c(ones);
                    e.op(0x83);
                }
                1 => e.get(V),
                _ => e.i64c(0),
            }
            e.i64c(!x.imm2);
            e.op(0x83);
            e.get(B);
            e.i64c(x.imm2);
            e.op(0x83);
            e.op(0x84);
            e.mask32(sf);
            e.set(R);
            e.put_xz(x.rd, R);
        }
        Op::EXTR => {
            let lsb = x.ra as u32;
            e.xz(x.rm);
            e.mask32(sf);
            if lsb != 0 {
                e.i64c(lsb as i64);
                e.op(0x88);
                e.xz(x.rn);
                e.mask32(sf);
                e.i64c(if sf { 64 - lsb as i64 } else { 32 - lsb as i64 } & 63);
                e.op(0x86);
                e.op(0x84);
                e.mask32(sf);
            }
            e.set(R);
            e.put_xz(x.rd, R);
        }
        Op::CCMP => {
            e.cond(x.a);
            e.block(0x04);
            e.xz(x.rn);
            e.set(A);
            if x.c & 2 != 0 {
                e.i64c(x.imm);
            } else {
                e.xz(x.rm);
            }
            e.set(B);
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
        Op::REV => {
            e.xz(x.rn);
            e.mask32(sf);
            e.set(R);
            match x.a {
                16 => e.swap(8, 0x00ff_00ff_00ff_00ff),
                32 => {
                    e.swap(8, 0x00ff_00ff_00ff_00ff);
                    e.swap(16, 0x0000_ffff_0000_ffff);
                }
                _ => e.bswap(),
            }
            e.put_xz(x.rd, R);
        }
        Op::BITS => {
            e.xz(x.rn);
            e.mask32(sf);
            e.set(R);
            match (x.a, sf) {
                (0, _) => {
                    e.swap(1, 0x5555_5555_5555_5555);
                    e.swap(2, 0x3333_3333_3333_3333);
                    e.swap(4, 0x0f0f_0f0f_0f0f_0f0f);
                    e.bswap();
                    if !sf {
                        e.get(R);
                        e.i64c(32);
                        e.op(0x88);
                        e.set(R);
                    }
                }
                (1, true) => {
                    e.get(R);
                    e.op(0x79); // i64.clz
                    e.set(R);
                }
                (1, false) => {
                    e.get(R);
                    e.op(0xa7);
                    e.op(0x67); // i32.clz
                    e.op(0xad);
                    e.set(R);
                }
                // cls: clz of ((x ^ sign) << 1) | 1
                (_, true) => {
                    e.get(R);
                    e.get(R);
                    e.i64c(63);
                    e.op(0x87);
                    e.op(0x85);
                    e.i64c(1);
                    e.op(0x86);
                    e.i64c(1);
                    e.op(0x84);
                    e.op(0x79);
                    e.set(R);
                }
                (_, false) => {
                    e.get(R);
                    e.op(0xa7);
                    e.get(R);
                    e.op(0xa7);
                    e.i32c(31);
                    e.op(0x75);
                    e.op(0x73);
                    e.i32c(1);
                    e.op(0x74);
                    e.i32c(1);
                    e.op(0x72);
                    e.op(0x67);
                    e.op(0xad);
                    e.set(R);
                }
            }
            e.put_xz(x.rd, R);
        }
        Op::CSEL => {
            e.xz(x.rn);
            e.xz(x.rm);
            if x.b != 0 {
                e.i64c(-1);
                e.op(0x85);
            }
            if x.c != 0 {
                e.i64c(1);
                e.op(0x7c);
            }
            e.cond(x.a);
            e.op(0x1b); // select
            e.mask32(sf);
            e.set(R);
            e.put_xz(x.rd, R);
        }
        Op::MADD => {
            e.xz(x.ra);
            match x.b {
                0 => {
                    e.xz(x.rn);
                    e.xz(x.rm);
                }
                1 => {
                    e.xz(x.rn);
                    e.op(0xc4);
                    e.xz(x.rm);
                    e.op(0xc4);
                }
                _ => {
                    e.xz(x.rn);
                    e.mask32(false);
                    e.xz(x.rm);
                    e.mask32(false);
                }
            }
            e.op(0x7e);
            e.op(if x.a != 0 { 0x7d } else { 0x7c });
            if x.b == 0 {
                e.mask32(sf);
            }
            e.set(R);
            e.put_xz(x.rd, R);
        }
        Op::SHV => {
            if sf {
                e.xz(x.rn);
                e.xz(x.rm);
                e.op([0x86, 0x88, 0x87, 0x8a][(x.a & 3) as usize]);
            } else {
                e.xz(x.rn);
                e.op(0xa7);
                e.xz(x.rm);
                e.op(0xa7);
                e.op([0x74, 0x76, 0x75, 0x78][(x.a & 3) as usize]);
                e.op(0xad);
            }
            e.set(R);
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
                Op::BCOND => e.cond(x.a),
                Op::CBZ => {
                    e.xz(x.rd);
                    e.mask32(sf);
                    e.op(0x50);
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
            if x.c == 0 {
                e.vconst(u64::MAX, 0);
                e.simd(0x4e);
            }
            e.vmem(0x0b, V_OFF + 16 * (x.rd as u32 & 31));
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
