#![forbid(unsafe_code)]
use crate::jit::wasm::*;

// The wasm encoder and the helpers every instruction form shares.

use super::JitCtx;
use crate::bits::{low32, low8, Width};
use crate::int::{arith::Arith, Flags};
use crate::simd_operands::Shape;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Budget {
    Activation,
    #[cfg(feature = "aarch32")]
    Caller,
}
#[derive(Clone, Copy)]
pub(super) enum FlagSource {
    State,
    Local,
}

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
// These offsets are asserted against CpuState in state.rs.
pub(super) const PC_OFF: u32 = 256;
pub(super) const PSTATE_OFF: u32 = 280;
pub(super) const FPCR_OFF: u32 = 284;
pub(super) const FPSR_OFF: u32 = 288;
pub(super) const V_OFF: u32 = 304;
// On memory64 (wasm64) a pointer is an i64, and so is an index of the function table, which the linker makes an i64 table there; on wasm32
// both are i32. PTR is the value type of a pointer, PTR_SHIFT the shift that scales an index to an array of pointers.
pub(super) const WIDE: bool = cfg!(target_pointer_width = "64");
pub(super) const PTR: u8 = if WIDE { I64 } else { I32 };
pub(super) const PTR_SHIFT: i64 = if WIDE { 3 } else { 2 };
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
    pub(super) lvl: [u32; PAGE_WORDS], // depth of an open entry block or loop, 0 otherwise
    pub(super) acc: u32,
    pub(super) r_reg: Option<crate::bits::Reg>, // A64 register held in R on entry to this instruction
    pub(super) g_ok: bool,                      // local G holds the FP guard on every path to here (vfp)
    pub(super) base: u64,                       // the guest address of the page when it was compiled, which only E::addr uses
    pub(super) pieces: Option<PieceRegion>,
    pub(super) operand_site: u32,
    pub(super) sites: u32,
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
    pub(super) fn locals(&mut self, groups: &[(u8, u8)]) {
        self.u(u64::try_from(groups.len()).unwrap_or_default());
        for &(count, ty) in groups {
            self.local_group(count, ty);
        }
    }
    pub(super) fn local_group(&mut self, count: u8, ty: u8) {
        self.u(u64::from(count));
        self.byte(ty);
    }
    pub(super) fn u(&mut self, mut v: u64) {
        loop {
            let x = low8(v) & 0x7f;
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
            let x = low8(v.cast_unsigned()) & 0x7f;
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
        self.byte(LOCAL_GET);
        self.u(u64::from(l));
    }
    pub(super) fn set(&mut self, l: u32) {
        self.byte(LOCAL_SET);
        self.u(u64::from(l));
    }
    pub(super) fn tee(&mut self, l: u32) {
        self.byte(LOCAL_TEE);
        self.u(u64::from(l));
    }
    pub(super) fn i32c(&mut self, v: i64) {
        self.byte(I32_CONST);
        self.s(i64::from(low32(v.cast_unsigned()).cast_signed()));
    }
    pub(super) fn i64c(&mut self, v: i64) {
        self.byte(I64_CONST);
        self.s(v);
    }
    pub(super) fn mem(&mut self, op: u8, off: u32) {
        self.byte(op);
        self.u(UNALIGNED);
        self.u(u64::from(off));
    }
    // The forms of pointer width (WIDE): a load and a store of a pointer, a constant, add, and, shl.
    #[inline(always)]
    pub(super) fn pload(&mut self, off: u32) {
        self.mem(if WIDE { I64_LOAD } else { I32_LOAD }, off);
    }
    #[inline(always)]
    pub(super) fn pstore(&mut self, off: u32) {
        self.mem(if WIDE { I64_STORE } else { I32_STORE }, off);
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
        self.op(if WIDE { I64_ADD } else { I32_ADD });
    }
    #[inline(always)]
    pub(super) fn pand(&mut self) {
        self.op(if WIDE { I64_AND } else { I32_AND });
    }
    #[inline(always)]
    pub(super) fn pshl(&mut self) {
        self.op(if WIDE { I64_SHL } else { I32_SHL });
    }
    // The i64 on the stack as a value of pointer width (wrapped on wasm32), for an offset whose bits above 31 the code masks off or does
    // not need.
    #[inline(always)]
    pub(super) fn ptr_of_i64(&mut self) {
        if !WIDE {
            self.op(I32_WRAP_I64);
        }
    }
    // The u32 on the stack as a value of pointer width: an offset, or an index of the function table.
    #[inline(always)]
    pub(super) fn ptr_of_i32(&mut self) {
        if WIDE {
            self.op(I64_EXTEND_I32_U);
        }
    }
    // The value of pointer width on the stack as an i32 that is 0 when it is 0, for a branch.
    #[inline(always)]
    pub(super) fn ptr_test(&mut self) {
        if WIDE {
            self.op(I64_EQZ);
            self.op(I32_EQZ);
        }
    }
    pub(super) fn block(&mut self, kind: u8) {
        self.byte(kind);
        self.byte(EMPTY_BLOCK);
        self.open += 1;
    }
    // if with a result of pointer width
    #[inline(always)]
    pub(super) fn if_ptr(&mut self) {
        self.byte(IF);
        self.byte(PTR);
        self.open += 1;
    }
    pub(super) fn end(&mut self) {
        self.byte(END);
        self.open = self.open.wrapping_sub(1);
    }
    pub(super) fn br_loop(&mut self) {
        self.byte(BR);
        self.u(u64::from(self.open - self.lp));
    }
    // ---- guest state ----
    // Xn, SP for 31
    pub(super) fn xs(&mut self, n: u8) {
        self.get(ST);
        self.mem(I64_LOAD, 8 * (u32::from(n) & 31));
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
        self.mem(I64_STORE, 8 * (u32::from(n) & 31));
    }
    pub(super) fn put_xz(&mut self, n: u8, l: u32) {
        if n & 31 != 31 {
            self.put_xs(n, l);
        }
    }
    pub(super) fn mask32(&mut self, width: Width) {
        if width == Width::W32 {
            self.i64c(M32);
            self.op(I64_AND);
        }
    }
    // The guest address v of the page's compiled code as it runs: bs + (v - base).
    pub(super) fn addr(&mut self, v: u64) {
        self.get(BS);
        self.i64c(v.wrapping_sub(self.base).cast_signed());
        self.op(I64_ADD);
    }
    pub(super) fn pc_const(&mut self, pc: u64) {
        self.get(ST);
        self.addr(pc);
        self.mem(I64_STORE, PC_OFF);
    }
    pub(super) fn pc_local(&mut self, l: u32) {
        self.get(ST);
        self.get(l);
        self.mem(I64_STORE, PC_OFF);
    }
    // ctx.used += upto - start
    pub(super) fn acct(&mut self, upto: u32) {
        self.acct_by(START, |e| e.i32c(i64::from(upto)));
    }
    // ctx.used += upto - the local start, upto an i32 that `upto` pushes.
    pub(super) fn acct_by(&mut self, start: u32, upto: impl Fn(&mut Self)) {
        self.add_used(|e| {
            upto(e);
            e.get(start);
            e.op(I32_SUB);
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
        self.mem(I64_LOAD, ctx!(used));
        n(self);
        self.op(I64_EXTEND_I32_U);
        self.op(I64_ADD);
        self.mem(I64_STORE, ctx!(used));
    }
    // The count of the instructions from start to upto, an argument of LINK.
    pub(super) fn since(&mut self, upto: u32) {
        self.i32c(i64::from(upto));
        self.get(START);
        self.op(I32_SUB);
    }
    pub(super) fn ret(&mut self, why: i64) {
        self.i32c(why);
        self.op(RETURN);
    }
    // The budget is used or a check point is due.
    pub(super) fn must_stop(&mut self) {
        self.must_stop_at(Budget::Activation);
    }
    pub(super) fn must_stop_at(&mut self, budget: Budget) {
        self.get(CTX);
        self.mem(I64_LOAD, ctx!(used));
        self.get(CTX);
        self.mem(I64_LOAD, ctx!(limit));
        if budget != Budget::Activation {
            self.get(CTX);
            self.pload(ctx!(slack));
            if !WIDE {
                self.op(I64_EXTEND_I32_U);
            }
            self.op(I64_ADD);
        }
        self.op(I64_GE_U);
        self.get(CTX);
        self.pload(ctx!(attn));
        self.mem(I32_LOAD, 0);
        self.op(I32_OR);
    }
    // Leave the page for the target and the count of instructions on the stack after st and ctx: a tail call of the module's LINK.
    pub(super) fn link(&mut self) {
        self.byte(RETURN_CALL); // return_call
        self.u(u64::from(LINK));
    }
    // Leave for the interpreter at the instruction i: a tail call of the module's STOP.
    pub(super) fn exit_to_interp(&mut self, i: u32) {
        self.get(ST);
        self.get(CTX);
        self.get(START);
        self.i32c(i64::from(i));
        self.byte(RETURN_CALL); // return_call
        self.u(u64::from(STOP));
    }
    // armu_jit_step for the word i of the page, at pc.
    pub(super) fn helper(&mut self, i: u32, pc: u64) {
        self.get(ST);
        self.get(CTX);
        self.i32c(i64::from(i));
        self.addr(pc);
        self.byte(CALL);
        self.u(STEP);
        self.block(IF);
        self.exit_to_interp(i);
        self.end();
    }
    // ---- vector floating point (vfp) ----
    pub(super) fn simd(&mut self, op: u32) {
        self.byte(SIMD_PREFIX);
        self.u(u64::from(op));
    }
    pub(super) fn vmem(&mut self, op: u32, off: u32) {
        self.simd(op);
        self.u(UNALIGNED);
        self.u(u64::from(off));
    }
    pub(super) fn vconst(&mut self, lo: u64, hi: u64) {
        self.simd(V128_CONST);
        for b in lo.to_le_bytes().iter().chain(hi.to_le_bytes().iter()) {
            self.byte(*b);
        }
    }
    #[cfg(feature = "wasm-float")]
    pub(super) fn splat32(&mut self, v: u32) {
        let w = u64::from(v) | (u64::from(v)) << 32;
        self.vconst(w, w);
    }

    pub(super) fn splat64(&mut self, v: u64) {
        self.vconst(v, v);
    }
    pub(super) fn shuffle(&mut self, lanes: [u8; 16]) {
        self.simd(I8X16_SHUFFLE);
        for b in lanes {
            self.byte(b);
        }
    }
    pub(super) fn store_vector(&mut self, rd: u8, shape: Shape) {
        if shape != Shape::Q128 {
            self.vconst(u64::MAX, 0);
            self.simd(V128_AND);
        }
        self.vmem(V128_STORE, V_OFF + 16 * u32::from(rd & 31));
    }
    // VL+1 through VL+4 are otherwise used only by Rows, which cannot
    // occur in a loop accepted by accumulators. A back edge skips these loads.
    #[cfg(feature = "wasm-float")]
    pub(super) fn begin_accumulators(&mut self, mask: u32) {
        let mut bits = mask;
        let mut l = VL + 1;
        while bits != 0 {
            self.vget(low8(u64::from(bits.trailing_zeros())));
            self.set(l);
            l += 1;
            bits &= bits - 1;
        }
        self.acc = mask;
    }
    pub(super) fn accumulator(&self, n: u8) -> Option<u32> {
        let bit = 1u32 << (n & 31);
        (self.acc & bit != 0).then_some(VL + 1 + (self.acc & (bit - 1)).count_ones())
    }
    pub(super) fn flush_accumulators(&mut self) {
        let mut bits = self.acc;
        while bits != 0 {
            let n = bits.trailing_zeros();
            self.get(ST);
            self.vget(low8(u64::from(n)));
            self.vmem(V128_STORE, V_OFF + 16 * n);
            bits &= bits - 1;
        }
    }
    pub(super) fn vget(&mut self, n: u8) {
        if let Some(l) = self.accumulator(n) {
            self.get(l);
            return;
        }
        self.get(ST);
        self.vmem(V128_LOAD, V_OFF + 16 * (u32::from(n) & 31));
    }
}

impl E<'_> {
    fn pstate(&mut self, source: FlagSource) {
        if matches!(source, FlagSource::Local) {
            self.get(F);
        } else {
            self.get(ST);
            self.mem(I32_LOAD, PSTATE_OFF);
        }
    }
    pub(super) fn packed_cond(&mut self, pair: u8, source: FlagSource) {
        let p = |e: &mut E| e.pstate(source);
        let bit = |e: &mut E, n: i64| {
            p(e);
            e.i32c(n);
            e.op(I32_SHR_U);
            e.i32c(1);
            e.op(I32_AND);
        };
        match pair {
            0 => bit(self, 30),
            1 => bit(self, 29),
            2 => bit(self, 31),
            3 => bit(self, 28),
            4 => {
                p(self);
                self.i32c(29);
                self.op(I32_SHR_U);
                self.i32c(3);
                self.op(I32_AND);
                self.i32c(1);
                self.op(I32_EQ);
            }
            5 | 6 => {
                // n == v (and !z)
                p(self);
                self.i32c(31);
                self.op(I32_SHR_U);
                bit(self, 28);
                self.op(I32_XOR);
                if pair == 6 {
                    bit(self, 30);
                    self.op(I32_OR);
                }
                self.op(I32_EQZ);
            }
            _ => self.i32c(1),
        }
    }
    pub(super) fn nz(&mut self, width: Width) {
        self.get(R);
        if width == Width::X64 {
            self.i64c(32);
            self.op(I64_SHR_U);
        }
        self.op(I32_WRAP_I64);
        self.i32c(i64::from(i32::MIN));
        self.op(I32_AND);
        self.get(R);
        self.op(I64_EQZ);
        self.i32c(30);
        self.op(I32_SHL);
        self.op(I32_OR);
    }
    pub(super) fn addsub(&mut self, arith: Arith, width: Width, flags: Flags) {
        if flags == Flags::Keep {
            width.op(self, if arith == Arith::Sub { I32_SUB } else { I32_ADD });
            width.result(self);
            return;
        }
        self.addsub_result(arith, width);
        self.addsub_flags(arith, width);
    }
    pub(super) fn addsub_result(&mut self, arith: Arith, width: Width) {
        width.extend(self);
        self.set(B);
        width.extend(self);
        self.tee(A);
        self.get(B);
        self.op(if arith == Arith::Sub { I64_SUB } else { I64_ADD });
        if width == Width::W32 {
            self.op(I32_WRAP_I64);
            self.op(I64_EXTEND_I32_U);
        }
        self.set(R);
    }
    pub(super) fn addsub_flags(&mut self, arith: Arith, width: Width) {
        self.nz(width);
        self.get(if arith == Arith::Sub { A } else { R });
        self.get(if arith == Arith::Sub { B } else { A });
        self.op(if arith == Arith::Sub { I64_GE_U } else { I64_LT_U });
        self.i32c(29);
        self.op(I32_SHL);
        self.op(I32_OR);
        self.overflow(arith, width);
        self.i32c(28);
        self.op(I32_SHL);
        self.op(I32_OR);
        self.set(F);
    }
    pub(super) fn overflow(&mut self, arith: Arith, width: Width) {
        self.get(A);
        self.get(R);
        self.op(I64_XOR);
        self.get(B);
        self.get(if arith == Arith::Sub { A } else { R });
        self.op(I64_XOR);
        self.op(I64_AND);
        self.i64c(if width == Width::X64 { 63 } else { 31 });
        self.op(I64_SHR_U);
        self.op(I32_WRAP_I64);
    }
}

impl Width {
    // i32.clz through i32.rotr have corresponding i64 operators in the same order.
    pub(super) fn op(self, e: &mut E, op32: u8) {
        e.op(if self == Width::X64 { op32 + (I64_CLZ - I32_CLZ) } else { op32 });
    }
    pub(super) fn extend(self, e: &mut E) {
        if self == Width::W32 {
            e.op(I64_EXTEND_I32_U);
        }
    }
    pub(super) fn result(self, e: &mut E) {
        self.extend(e);
        e.set(R);
    }
}
