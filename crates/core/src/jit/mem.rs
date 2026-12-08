// Memory instruction forms: loads and stores, and the shared functions that find the host address of an access.

use super::emit::{A, CTX, E, HA, R, READ, SLOW, ST, V, VC, VR, VX, VY, V_OFF, W, WIDE, WRITE};
use super::{JitCtx, CODE_MAP_SIZE};
use crate::decode::{Insn, Op};
use crate::state::*;

impl E<'_> {
    // The body of READ and of WRITE (st, ctx, a, p), p = i | n << 16 | write << 24 | frames << 25, emitted once in every module
    // (container.rs): the host address of the access of n bytes at a by the instruction at the word i of the running compiled page, in the
    // direct region or in the page of the page map that the run remembers for the access (vmem.rs, Near::at), which is 2 or more. Else, for
    // code compiled for an engine with a frame region (frames), what SLOW returns for it; without, armu_jit_step runs the instruction: 0 when
    // it went on, 1 when the run loop goes on. A store misses a remembered page that may have decoded code (CODE_MAP), whose invalidation
    // (Mem::stored) the helper makes.
    pub(super) fn access_body(&mut self, write: bool) {
        const S: u32 = 0;
        const C: u32 = 1;
        const A: u32 = 2;
        const P: u32 = 3;
        const B: u32 = 4;
        const N: u32 = 5;
        const HA: u32 = 6;
        // The locals B and N (i64) and HA (a pointer).
        if WIDE {
            for x in [1, 3, 0x7e] {
                self.byte(x);
            }
        } else {
            for x in [2, 2, 0x7e, 1, 0x7f] {
                self.byte(x);
            }
        }
        self.get(P);
        self.i32c(16);
        self.op(0x76);
        self.i32c(255);
        self.op(0x71);
        self.op(0xad); // i64.extend_i32_u
        self.set(N);
        // The direct region: B = a - dlo
        self.block(0x02);
        self.get(A);
        self.get(C);
        self.mem(0x29, ctx!(dlo));
        self.op(0x7d);
        self.tee(B);
        self.get(C);
        self.mem(0x29, ctx!(dsize));
        self.get(N);
        self.op(0x7d);
        self.op(0x56); // gt_u
        self.get(C);
        self.mem(0x28, if write { ctx!(wr_ok) } else { ctx!(rd_ok) });
        self.op(0x45);
        self.op(0x72);
        self.byte(0x0d);
        self.u(0);
        self.get(C);
        self.pload(ctx!(host));
        self.get(B);
        self.ptr_of_i64();
        self.padd();
        self.byte(0x0f);
        self.end();
        // The remembered page: B = a / PAGE, HA = its entry; a miss when the entry is not for B or the bytes cross the page's end
        self.block(0x02);
        self.get(C);
        self.pload(if write { ctx!(near_wr) } else { ctx!(near_rd) });
        self.get(A);
        self.i64c(12);
        self.op(0x88);
        self.tee(B);
        self.ptr_of_i64();
        self.pconst(crate::vmem::NEAR as i64 - 1);
        self.pand();
        self.pconst(crate::vmem::NEAR_ENTRY.trailing_zeros() as i64);
        self.pshl();
        self.padd();
        self.tee(HA);
        self.mem(0x29, 0);
        self.get(B);
        self.op(0x52); // i64.ne
        self.get(A);
        self.i64c(PAGE as i64 - 1);
        self.op(0x83);
        self.i64c(PAGE as i64);
        self.get(N);
        self.op(0x7d);
        self.op(0x56); // gt_u
        self.op(0x72);
        if write {
            self.get(C);
            self.pload(ctx!(code_map));
            self.get(B);
            self.ptr_of_i64();
            self.pconst(CODE_MAP_SIZE as i64 - 1);
            self.pand();
            self.pconst(2);
            self.pshl();
            self.padd();
            self.mem(0x28, 0);
            self.op(0x72);
        }
        self.byte(0x0d);
        self.u(0);
        self.get(HA);
        self.pload(8);
        self.get(A);
        self.ptr_of_i64();
        self.pconst(PAGE as i64 - 1);
        self.pand();
        self.padd();
        self.byte(0x0f);
        self.end();
        // A miss: SLOW without the bit frames, or armu_jit_step for the word i, at ctx.base + 4 i
        self.get(P);
        self.i32c(1 << 25);
        self.op(0x71);
        self.block(0x04);
        self.get(S);
        self.get(C);
        self.get(A);
        self.get(P);
        self.i32c((1 << 25) - 1);
        self.op(0x71);
        self.byte(0x12); // return_call
        self.u(SLOW as u64);
        self.end();
        self.get(S);
        self.get(C);
        self.get(P);
        self.i32c(0xffff);
        self.op(0x71);
        self.get(C);
        self.mem(0x29, ctx!(base));
        self.get(P);
        self.i32c(0xffff);
        self.op(0x71);
        self.op(0xad); // i64.extend_i32_u
        self.i64c(2);
        self.op(0x86);
        self.op(0x7c);
        self.byte(0x10);
        self.u(0);
        self.i32c(0);
        self.op(0x47); // i32.ne
        self.ptr_of_i32();
        self.byte(0x0b);
    }
    // HA = the host address of the access of n bytes at local A (READ or WRITE); else the helper ran the instruction and the code after this
    // goes to the end of the block this opens, which the caller closes.
    fn access(&mut self, n: u32, write: bool, i: u32) {
        self.block(0x02);
        self.get(ST);
        self.get(CTX);
        self.get(A);
        self.i32c(i as i64 | (n as i64 | if write { 1 << 8 } else { 0 } | if self.frames { 1 << 9 } else { 0 }) << 16);
        self.byte(0x10);
        self.u(if write { WRITE } else { READ } as u64);
        self.tee(HA);
        self.pconst(2);
        self.op(if WIDE { 0x54 } else { 0x49 }); // lt_u: the instruction ran in armu_jit_step
        self.block(0x04);
        self.get(HA);
        self.ptr_test();
        self.block(0x04);
        self.exit_to_interp(i);
        self.end();
        self.byte(0x0c);
        self.u(1);
        self.end();
    }
    // The n = 1, 2, 4, 8 or 16 bytes at HA + off into Vt, the rest of it zero.
    fn vload(&mut self, t: u8, n: u32, off: u32) {
        let at = V_OFF + 16 * (t as u32 & 31);
        self.get(ST);
        self.get(HA);
        self.mem(
            match n {
                1 => 0x31,
                2 => 0x33,
                4 => 0x35,
                _ => 0x29,
            },
            off,
        );
        self.mem(0x37, at);
        self.get(ST);
        if n == 16 {
            self.get(HA);
            self.mem(0x29, off + 8);
        } else {
            self.i64c(0);
        }
        self.mem(0x37, at + 8);
    }
    // The low n = 1, 2, 4, 8 or 16 bytes of Vt to HA + off.
    fn vstore(&mut self, t: u8, n: u32, off: u32) {
        let at = V_OFF + 16 * (t as u32 & 31);
        self.get(HA);
        self.get(ST);
        self.mem(0x29, at);
        self.mem(
            match n {
                1 => 0x3c,
                2 => 0x3d,
                4 => 0x3e,
                _ => 0x37,
            },
            off,
        );
        if n == 16 {
            self.get(HA);
            self.get(ST);
            self.mem(0x29, at + 8);
            self.mem(0x37, off + 8);
        }
    }
    // R = ((R >> sh) & m) | ((R & m) << sh): the fields of sh bits that m selects change places with their upper neighbours.
    pub(super) fn swap(&mut self, sh: i64, m: i64) {
        self.get(R);
        self.i64c(sh);
        self.op(0x88);
        self.i64c(m);
        self.op(0x83);
        self.get(R);
        self.i64c(m);
        self.op(0x83);
        self.i64c(sh);
        self.op(0x86);
        self.op(0x84);
        self.set(R);
    }
    // R = R with its bytes in reverse order.
    pub(super) fn bswap(&mut self) {
        self.swap(8, 0x00ff_00ff_00ff_00ff);
        self.swap(16, 0x0000_ffff_0000_ffff);
        self.get(R);
        self.i64c(32);
        self.op(0x89); // rotl
        self.set(R);
    }
}

// The 16 bytes whose byte p is byte src[p] of the sources s (v128 locals, 16 bytes each, at most 4) on the stack; None: any byte.
fn gather(e: &mut E, s: &[u32], src: &[Option<usize>; 16]) {
    let pick = |e: &mut E, g: usize| {
        let mut l = [0u8; 16];
        for (p, b) in l.iter_mut().enumerate() {
            if let Some(v) = src[p] {
                if v / 32 == g {
                    *b = (v % 32) as u8;
                }
            }
        }
        let (a, b) = (s.get(2 * g).copied().unwrap_or(VX), s.get(2 * g + 1).copied().unwrap_or(VX));
        e.get(a);
        e.get(b);
        e.shuffle(l);
    };
    let high = src.iter().any(|v| v.is_some_and(|v| v >= 32));
    let low = src.iter().any(|v| v.is_some_and(|v| v < 32));
    if !high {
        pick(e, 0);
    } else if !low {
        pick(e, 1);
    } else {
        pick(e, 0);
        pick(e, 1);
        let mut l = [0u8; 16];
        for (p, b) in l.iter_mut().enumerate() {
            *b = p as u8 + if src[p].is_some_and(|v| v >= 32) { 16 } else { 0 };
        }
        e.shuffle(l);
    }
}

// LD2, LD3, LD4, ST2, ST3 and ST4 (multiple structures, simd.rs, vldst): one access of the whole, made with v128 loads or stores of
// its 16-byte pieces (a last piece of 8 bytes with load64_zero or store64_lane) and shuffles; the helper makes an access that misses.
fn vldst_il(e: &mut E, x: &Insn, i: u32) {
    // 2 to 4 registers, as insn takes them: the clamp, as the min of pieces, changes nothing but lets the compiler see it.
    let nregs = ((x.a & 7) as usize).clamp(2, 4);
    let eb = 1usize << (x.b & 3);
    let dbytes = if x.c != 0 { 16usize } else { 8 };
    let total = nregs * dbytes;
    let pieces = total.div_ceil(16).min(4); // total is 64 bytes at most
    let load = x.sf != 0;
    let loc = [VX, VY, VC, VR];
    let reg = |r: usize| V_OFF + 16 * ((x.rd as u32).wrapping_add(r as u32) & 31);
    e.xs(x.rn);
    e.set(A);
    e.access(total as u32, !load, i);
    if load {
        for (p, &l) in loc.iter().enumerate().take(pieces) {
            e.get(HA);
            e.vmem(if total - 16 * p >= 16 { 0x00 } else { 0x5d }, 16 * p as u32);
            e.set(l);
        }
        for r in 0..nregs {
            // element k of register r is member r of structure k
            let mut src = [None; 16];
            for (p, v) in src.iter_mut().enumerate().take(dbytes) {
                *v = Some(((p / eb) * nregs + r) * eb + p % eb);
            }
            e.get(ST);
            gather(e, &loc[..pieces], &src);
            if dbytes == 8 {
                e.vconst(u64::MAX, 0);
                e.simd(0x4e);
            }
            e.vmem(0x0b, reg(r));
        }
    } else {
        for (r, &l) in loc.iter().enumerate().take(nregs) {
            e.get(ST);
            e.vmem(0x00, reg(r));
            e.set(l);
        }
        for p in 0..pieces {
            let mut src = [None; 16];
            for (q, v) in src.iter_mut().enumerate() {
                let b = 16 * p + q;
                if b < total {
                    let (k, r, o) = (b / eb / nregs, b / eb % nregs, b % eb);
                    *v = Some(16 * r + k * eb + o);
                }
            }
            e.get(HA);
            gather(e, &loc[..nregs], &src);
            if total - 16 * p >= 16 {
                e.vmem(0x0b, 16 * p as u32);
            } else {
                e.vmem(0x5b, 16 * p as u32); // v128.store64_lane
                e.byte(0);
            }
        }
    }
    match x.imm2 & 3 {
        0 => {}
        mode => {
            e.get(A);
            if mode == 1 {
                e.i64c(x.imm2 >> 8);
            } else {
                e.xz(x.rm);
            }
            e.op(0x7c);
            e.set(W);
            e.put_xs(x.rn, W);
        }
    }
    e.end();
}

// One instruction of this kind. False: not compiled here.
pub(super) fn insn(e: &mut E, x: &Insn, i: u32) -> bool {
    match x.op {
        Op::LDST if x.b & 2 == 0 || x.a <= 4 => {
            let (size, fl) = (x.a, x.b);
            let load = fl & 1 != 0;
            let wback = x.c == 1 || x.c == 2;
            e.xs(x.rn);
            match x.c {
                0 => {
                    e.i64c(x.imm);
                    e.op(0x7c);
                    e.set(A);
                }
                1 => {
                    e.i64c(x.imm);
                    e.op(0x7c);
                    e.tee(W);
                    e.set(A);
                }
                2 => {
                    e.tee(A);
                    e.i64c(x.imm);
                    e.op(0x7c);
                    e.set(W);
                }
                _ => {
                    e.xz(x.rm);
                    e.extend(x.ra, if x.sf != 0 { size as u32 } else { 0 });
                    e.op(0x7c);
                    e.set(A);
                }
            }
            e.access(1 << size, !load, i);
            if fl & 2 != 0 {
                if load {
                    e.vload(x.rd, 1 << size, 0);
                } else {
                    e.vstore(x.rd, 1 << size, 0);
                }
                if wback {
                    e.put_xs(x.rn, W);
                }
                e.end();
                return true;
            }
            // A general register's access is of 1 << size bytes, size 0 to 3 (decode.rs).
            let size = size as usize & 3;
            e.get(HA);
            if load {
                let sx = fl & 4 != 0;
                e.mem([[0x31, 0x30], [0x33, 0x32], [0x35, 0x34], [0x29, 0x29]][size][sx as usize], 0);
                if sx && fl & 8 == 0 {
                    e.mask32(false);
                }
                e.set(V);
                if wback {
                    e.put_xs(x.rn, W);
                }
                e.put_xz(x.rd, V);
            } else {
                e.xz(x.rd);
                e.mem([0x3c, 0x3d, 0x3e, 0x37][size], 0);
                if wback {
                    e.put_xs(x.rn, W);
                }
            }
            e.end();
        }
        Op::LDSTP if (x.a == 2 || x.a == 3) || (x.b & 2 != 0 && x.a == 4) => {
            let bytes = 1u32 << x.a;
            let load = x.b & 1 != 0;
            e.xs(x.rn);
            match x.c {
                0 => {
                    e.i64c(x.imm);
                    e.op(0x7c);
                    e.set(A);
                }
                1 => {
                    e.i64c(x.imm);
                    e.op(0x7c);
                    e.tee(W);
                    e.set(A);
                }
                _ => {
                    e.tee(A);
                    e.i64c(x.imm);
                    e.op(0x7c);
                    e.set(W);
                }
            }
            e.access(2 * bytes, !load, i);
            let wback = x.c != 0;
            if x.b & 2 != 0 {
                if load {
                    e.vload(x.rd, bytes, 0);
                    e.vload(x.ra, bytes, bytes);
                } else {
                    e.vstore(x.rd, bytes, 0);
                    e.vstore(x.ra, bytes, bytes);
                }
                if wback {
                    e.put_xs(x.rn, W);
                }
            } else if load {
                let op = if bytes == 8 {
                    0x29
                } else if x.b & 4 != 0 {
                    0x34
                } else {
                    0x35
                };
                e.get(HA);
                e.mem(op, 0);
                e.set(V);
                e.get(HA);
                e.mem(op, bytes);
                e.set(R);
                if wback {
                    e.put_xs(x.rn, W);
                }
                e.put_xz(x.rd, V);
                e.put_xz(x.ra, R);
            } else {
                let op = if bytes == 8 { 0x37 } else { 0x3e };
                e.get(HA);
                e.xz(x.rd);
                e.mem(op, 0);
                e.get(HA);
                e.xz(x.ra);
                e.mem(op, bytes);
                if wback {
                    e.put_xs(x.rn, W);
                }
            }
            e.end();
        }
        // AND, BIC, ORR, ORN, EOR (simd.rs, vbin)
        Op::VLDST if x.ra != 0 && (2..=4).contains(&(x.a & 7)) => vldst_il(e, x, i),
        _ => return false,
    }
    true
}
