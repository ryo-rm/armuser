// The wasm encoder and the helpers every instruction form shares.

use super::JitCtx;
use crate::state::*;

// Locals of the generated function: params st, ctx, k; then start, ha, f (i32) and a, b, r, v, w, bs (i64). bs holds ctx.base, the
// guest address of the page: every guest address the code makes is bs plus a constant (E::addr).
pub(super) const ST: u32 = 0;
pub(super) const CTX: u32 = 1;
pub(super) const K: u32 = 2;
pub(super) const START: u32 = 3;
pub(super) const HA: u32 = 4;
pub(super) const F: u32 = 5;
pub(super) const A: u32 = 6;
pub(super) const B: u32 = 7;
pub(super) const R: u32 = 8;
pub(super) const V: u32 = 9;
pub(super) const W: u32 = 10;
pub(super) const BS: u32 = 11;
// On a page with a vector FP form compiled inline (vfp): G (i32), then the v128 locals of vfp. Those only fp.rs uses exist with the
// feature wasm-float, as fp.rs does; mem.rs uses the others (vldst_il).
#[cfg(feature = "wasm-float")]
pub(super) const G: u32 = 12;
#[cfg(feature = "wasm-float")]
pub(super) const Z: u32 = 13;
pub(super) const VX: u32 = 14;
pub(super) const VY: u32 = 15;
pub(super) const VC: u32 = 16;
pub(super) const VR: u32 = 17;
#[cfg(feature = "wasm-float")]
pub(super) const VS: u32 = 18;
#[cfg(feature = "wasm-float")]
pub(super) const VM: u32 = 19;
pub(super) const VL: u32 = 20;
pub(super) const LEAVE: i64 = 0;
pub(super) const INTERP: i64 = 1;
pub(super) const M32: i64 = 0xffff_ffff;
pub(super) const V_OFF: u32 = core::mem::offset_of!(CpuState, v) as u32;
// On memory64 (wasm64) a pointer is an i64, and so is an index of the function table, which the linker makes an i64 table there; on wasm32
// both are i32. PTR is the value type of a pointer, PTR_SHIFT the shift that scales an index to an array of pointers.
pub(super) const WIDE: bool = cfg!(target_pointer_width = "64");
pub(super) const PTR: u8 = if WIDE { 0x7e } else { 0x7f };
pub(super) const PTR_SHIFT: i64 = core::mem::size_of::<usize>().trailing_zeros() as i64;
// The functions every module of a page has after the import of env.step (container.rs, SECTIONS32): LINK, STOP, SLOW, READ and WRITE.
pub(super) const LINK: u32 = 1;
pub(super) const STOP: u32 = 2;
pub(super) const SLOW: u32 = 3;
pub(super) const READ: u32 = 4;
pub(super) const WRITE: u32 = 5;

#[derive(Clone, Copy)]
pub(super) struct PieceRegion {
    pub lo: u64,
    pub size: u64,
    pub table: usize,
    pub slots: usize,
    pub seed: u64,
    pub bias: usize,
}
pub(super) const PIECE: u64 = 65536;
pub(super) const CACHE_SLOTS: u64 = 64;

pub(super) struct E<'b> {
    pub(super) b: &'b mut [u8],
    pub(super) n: usize,
    pub(super) ok: bool,
    pub(super) open: u32,              // open blocks, loops and ifs
    pub(super) lp: u32,                // open when the loop was opened
    pub(super) lvl: [u32; PAGE_WORDS], // for an entry word, open when its block was opened; 0 for another word
    pub(super) g_ok: bool,             // local G holds the FP guard on every path to here (vfp)
    pub(super) base: u64,              // the guest address of the page when it was compiled, which only E::addr uses
    pub(super) pieces: Option<PieceRegion>,
    pub(super) operand_site: u32,
    pub(super) span_local: u32,
    pub(super) portable: bool,
    pub(super) inline_access: bool,
    pub(super) frames: bool, // the engine has a frame region: an access that misses the remembered pages tries it (SLOW) before the helper
}
impl E<'_> {
    pub(super) fn byte(&mut self, x: u8) {
        match self.b.get_mut(self.n) {
            Some(p) => {
                *p = x;
                self.n += 1;
            }
            None => self.ok = false,
        }
    }
    pub(super) fn u(&mut self, mut v: u64) {
        loop {
            let x = (v & 0x7f) as u8;
            v >>= 7;
            if v == 0 {
                self.byte(x);
                break;
            }
            self.byte(x | 0x80);
        }
    }
    fn s(&mut self, mut v: i64) {
        loop {
            let x = (v & 0x7f) as u8;
            v >>= 7;
            if (v == 0 && x & 0x40 == 0) || (v == -1 && x & 0x40 != 0) {
                self.byte(x);
                break;
            }
            self.byte(x | 0x80);
        }
    }
    pub(super) fn op(&mut self, x: u8) {
        self.byte(x);
    }
    pub(super) fn get(&mut self, l: u32) {
        self.byte(0x20);
        self.u(l as u64);
    }
    pub(super) fn set(&mut self, l: u32) {
        self.byte(0x21);
        self.u(l as u64);
    }
    pub(super) fn tee(&mut self, l: u32) {
        self.byte(0x22);
        self.u(l as u64);
    }
    pub(super) fn i32c(&mut self, v: i64) {
        self.byte(0x41);
        self.s(v as i32 as i64);
    }
    pub(super) fn i64c(&mut self, v: i64) {
        self.byte(0x42);
        self.s(v);
    }
    pub(super) fn mem(&mut self, op: u8, off: u32) {
        self.byte(op);
        self.u(0);
        self.u(off as u64);
    }
    // The forms of pointer width (WIDE): a load and a store of a pointer, a constant, add, and, shl.
    #[inline(always)]
    pub(super) fn pload(&mut self, off: u32) {
        self.mem(if WIDE { 0x29 } else { 0x28 }, off);
    }
    #[inline(always)]
    pub(super) fn pstore(&mut self, off: u32) {
        self.mem(if WIDE { 0x37 } else { 0x36 }, off);
    }
    #[inline(always)]
    pub(super) fn pconst(&mut self, v: i64) {
        if WIDE {
            self.i64c(v);
        } else {
            self.i32c(v);
        }
    }
    #[inline(always)]
    pub(super) fn padd(&mut self) {
        self.op(if WIDE { 0x7c } else { 0x6a });
    }
    #[inline(always)]
    pub(super) fn pand(&mut self) {
        self.op(if WIDE { 0x83 } else { 0x71 });
    }
    #[inline(always)]
    pub(super) fn pshl(&mut self) {
        self.op(if WIDE { 0x86 } else { 0x74 });
    }
    // The i64 on the stack as a value of pointer width (wrapped on wasm32), for an offset whose bits above 31 the code masks off or does
    // not need.
    #[inline(always)]
    pub(super) fn ptr_of_i64(&mut self) {
        if !WIDE {
            self.op(0xa7);
        }
    }
    // The u32 on the stack as a value of pointer width: an offset, or an index of the function table.
    #[inline(always)]
    pub(super) fn ptr_of_i32(&mut self) {
        if WIDE {
            self.op(0xad);
        }
    }
    // The value of pointer width on the stack as an i32 that is 0 when it is 0, for a branch.
    #[inline(always)]
    pub(super) fn ptr_test(&mut self) {
        if WIDE {
            self.op(0x50);
            self.op(0x45);
        }
    }
    pub(super) fn block(&mut self, kind: u8) {
        self.byte(kind);
        self.byte(0x40);
        self.open += 1;
    }
    // if with a result of pointer width
    #[inline(always)]
    pub(super) fn if_ptr(&mut self) {
        self.byte(0x04);
        self.byte(PTR);
        self.open += 1;
    }
    pub(super) fn end(&mut self) {
        self.byte(0x0b);
        self.open = self.open.wrapping_sub(1);
    }
    pub(super) fn br_loop(&mut self) {
        self.byte(0x0c);
        self.u((self.open - self.lp) as u64);
    }
    // ---- guest state ----
    // Xn, SP for 31
    pub(super) fn xs(&mut self, n: u8) {
        self.get(ST);
        self.mem(0x29, 8 * (n as u32 & 31));
    }
    // Xn, zero for 31
    pub(super) fn xz(&mut self, n: u8) {
        if n & 31 == 31 {
            self.i64c(0);
        } else {
            self.xs(n);
        }
    }
    pub(super) fn put_xs(&mut self, n: u8, l: u32) {
        self.get(ST);
        self.get(l);
        self.mem(0x37, 8 * (n as u32 & 31));
    }
    pub(super) fn put_xz(&mut self, n: u8, l: u32) {
        if n & 31 != 31 {
            self.put_xs(n, l);
        }
    }
    pub(super) fn mask32(&mut self, sf: bool) {
        if !sf {
            self.i64c(M32);
            self.op(0x83);
        }
    }
    // The guest address v of the page's compiled code as it runs: bs + (v - base).
    pub(super) fn addr(&mut self, v: u64) {
        self.get(BS);
        self.i64c(v.wrapping_sub(self.base) as i64);
        self.op(0x7c);
    }
    pub(super) fn pc_const(&mut self, pc: u64) {
        self.get(ST);
        self.addr(pc);
        self.mem(0x37, 256);
    }
    pub(super) fn pc_local(&mut self, l: u32) {
        self.get(ST);
        self.get(l);
        self.mem(0x37, 256);
    }
    // ctx.used += upto - start
    pub(super) fn acct(&mut self, upto: u32) {
        self.acct_by(START, |e| e.i32c(upto as i64));
    }
    // ctx.used += upto - the local start, upto an i32 that `upto` pushes.
    pub(super) fn acct_by(&mut self, start: u32, upto: impl Fn(&mut Self)) {
        self.add_used(|e| {
            upto(e);
            e.get(start);
            e.op(0x6b);
        });
    }
    #[cfg(feature = "aarch32")]
    pub(super) fn acct_const(&mut self, n: u32) {
        if n != 0 {
            self.add_used(|e| e.i32c(i64::from(n)));
        }
    }
    pub(super) fn add_used(&mut self, n: impl Fn(&mut Self)) {
        self.get(CTX);
        self.get(CTX);
        self.mem(0x29, ctx!(used));
        n(self);
        self.op(0xad);
        self.op(0x7c);
        self.mem(0x37, ctx!(used));
    }
    // The count of the instructions from start to upto, an argument of LINK.
    pub(super) fn since(&mut self, upto: u32) {
        self.i32c(upto as i64);
        self.get(START);
        self.op(0x6b);
    }
    pub(super) fn ret(&mut self, why: i64) {
        self.i32c(why);
        self.op(0x0f);
    }
    // The budget is used or a check point is due.
    pub(super) fn must_stop(&mut self) {
        self.must_stop_at(false);
    }
    // caller: the budget is the caller's (JitCtx::slack), not the activation's.
    pub(super) fn must_stop_at(&mut self, caller: bool) {
        self.get(CTX);
        self.mem(0x29, ctx!(used));
        self.get(CTX);
        self.mem(0x29, ctx!(limit));
        if caller {
            self.get(CTX);
            self.pload(ctx!(slack));
            if !WIDE {
                self.op(0xad); // i64.extend_i32_u
            }
            self.op(0x7c); // i64.add
        }
        self.op(0x5a); // i64.ge_u
        self.get(CTX);
        self.pload(ctx!(attn));
        self.mem(0x28, 0);
        self.op(0x72); // i32.or
    }
    // Leave the page for the target and the count of instructions on the stack after st and ctx: a tail call of the module's LINK.
    pub(super) fn link(&mut self) {
        self.byte(0x12); // return_call
        self.u(LINK as u64);
    }
    // Leave for the interpreter at the instruction i: a tail call of the module's STOP.
    pub(super) fn exit_to_interp(&mut self, i: u32) {
        self.get(ST);
        self.get(CTX);
        self.get(START);
        self.i32c(i as i64);
        self.byte(0x12); // return_call
        self.u(STOP as u64);
    }
    // armu_jit_step for the word i of the page, at pc.
    pub(super) fn helper(&mut self, i: u32, pc: u64) {
        self.get(ST);
        self.get(CTX);
        self.i32c(i as i64);
        self.addr(pc);
        self.byte(0x10);
        self.u(0);
        self.block(0x04);
        self.exit_to_interp(i);
        self.end();
    }
    // ---- vector floating point (vfp) ----
    pub(super) fn simd(&mut self, op: u32) {
        self.byte(0xfd);
        self.u(op as u64);
    }
    pub(super) fn vmem(&mut self, op: u32, off: u32) {
        self.simd(op);
        self.u(0);
        self.u(off as u64);
    }
    pub(super) fn vconst(&mut self, lo: u64, hi: u64) {
        self.simd(0x0c);
        for b in lo.to_le_bytes().iter().chain(hi.to_le_bytes().iter()) {
            self.byte(*b);
        }
    }
    #[cfg(feature = "wasm-float")]
    pub(super) fn splat32(&mut self, v: u32) {
        let w = v as u64 | (v as u64) << 32;
        self.vconst(w, w);
    }

    pub(super) fn splat64(&mut self, v: u64) {
        self.vconst(v, v);
    }
    pub(super) fn shuffle(&mut self, lanes: [u8; 16]) {
        self.simd(0x0d);
        for b in lanes {
            self.byte(b);
        }
    }
    pub(super) fn store_vector(&mut self, rd: u8, q: bool) {
        if !q {
            self.vconst(u64::MAX, 0);
            self.simd(0x4e);
        }
        self.vmem(0x0b, V_OFF + 16 * u32::from(rd & 31));
    }
    pub(super) fn vget(&mut self, n: u8) {
        self.get(ST);
        self.vmem(0x00, V_OFF + 16 * (n as u32 & 31));
    }
}

impl E<'_> {
    pub(super) fn packed_cond(&mut self, pair: u8, local: bool) {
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
    pub(super) fn nz(&mut self, sf: bool) {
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
    pub(super) fn addsub(&mut self, sub: bool, sf: bool, flags: bool) {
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
    pub(super) fn overflow(&mut self, sub: bool, sf: bool) {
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
}

#[derive(Clone, Copy)]
pub(super) struct Word {
    pub(super) wide: bool,
}

impl Word {
    // i32.clz through i32.rotr have corresponding i64 operators in the same order.
    pub(super) fn op(self, e: &mut E, op32: u8) {
        e.op(if self.wide { op32 + (0x79 - 0x67) } else { op32 });
    }
    pub(super) fn extend(self, e: &mut E) {
        if !self.wide {
            e.op(0xad); // i64.extend_i32_u
        }
    }
    pub(super) fn result(self, e: &mut E) {
        self.extend(e);
        e.set(R);
    }
}
