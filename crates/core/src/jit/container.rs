// The module of a page: its sections, the functions every page's module shares, and the assembly of the page's function.

use super::emit::{PieceRegion, BS, CACHE_SLOTS, CTX, E, HA, INTERP, K, LEAVE, PTR, PTR_SHIFT, ST, START, VL, VX, WIDE};
use super::key::key;
use super::stats::{COMPILED, NO_SLOT, OVER_BUDGET, REFUSED};
use super::{int, mem, MISS};
use super::{JitCtx, Loading, Worker};
use crate::decode::{Insn, Op};
#[cfg(armuser_jit_trace)]
use crate::engine::trace;
use crate::engine::{slots_give, slots_take, Block, Page, PageHead, RawEngine};
use crate::state::*;
use crate::vmem::Mem;
use core::sync::atomic::Ordering::Relaxed;

pub(super) const MODULE_BYTES: usize = 512 * 1024;
const HEAD: [u8; 8] = [0, 0x61, 0x73, 0x6d, 1, 0, 0, 0];
// type 0 (i32 i32 i32) -> i32, type 1 (i32 i32 i32 i64) -> i32, type 2 (i32 i32 i64 i32) -> i32, type 3 (i32 i32 i32 i32) -> i32;
// imports env.step (type 1), env.mem and env.tab, the function table of the instance; LINK (type 2), STOP (type 3), SLOW, READ and
// WRITE (type 2), then the page's function (type 0), exported as "f". A bundle of code compiled ahead of time keeps LINK, STOP, SLOW, READ
// and WRITE once.
#[cfg_attr(armuser_shared_memory, allow(dead_code))]
const SECTIONS32: [u8; 71] = [
    1, 32, 4, 0x60, 3, 0x7f, 0x7f, 0x7f, 1, 0x7f, 0x60, 4, 0x7f, 0x7f, 0x7f, 0x7e, 1, 0x7f, 0x60, 4, 0x7f, 0x7f, 0x7e, 0x7f, 1, 0x7f, //
    0x60, 4, 0x7f, 0x7f, 0x7f, 0x7f, 1, 0x7f, //
    2, 35, 3, 3, b'e', b'n', b'v', 4, b's', b't', b'e', b'p', 0, 1, 3, b'e', b'n', b'v', 3, b'm', b'e', b'm', 2, 0, 0, //
    3, b'e', b'n', b'v', 3, b't', b'a', b'b', 1, 0x70, 0, 0, //
];
// On memory64 st and ctx are i64, env.mem is a memory64 and env.tab a table indexed by i64 (limits flag 4), and SLOW, READ and WRITE, which
// return a host address, have a type of their own: type 4 (i64 i64 i64 i32) -> i64.
#[cfg_attr(armuser_shared_memory, allow(dead_code))]
const SECTIONS64: [u8; 79] = [
    1, 40, 5, 0x60, 3, 0x7e, 0x7e, 0x7f, 1, 0x7f, 0x60, 4, 0x7e, 0x7e, 0x7f, 0x7e, 1, 0x7f, 0x60, 4, 0x7e, 0x7e, 0x7e, 0x7f, 1, 0x7f, //
    0x60, 4, 0x7e, 0x7e, 0x7f, 0x7f, 1, 0x7f, 0x60, 4, 0x7e, 0x7e, 0x7e, 0x7f, 1, 0x7e, //
    2, 35, 3, 3, b'e', b'n', b'v', 4, b's', b't', b'e', b'p', 0, 1, 3, b'e', b'n', b'v', 3, b'm', b'e', b'm', 2, 4, 0, //
    3, b'e', b'n', b'v', 3, b't', b'a', b'b', 1, 0x70, 4, 0, //
];
// With shared memory env.mem is a shared memory, which an import names as one, with a maximum at or above that of the memory: 65536 pages,
// the most a wasm32 memory has, and on memory64 262144 pages (16 GiB), the most Emscripten gives one and the most V8 lets a module name.
#[cfg(armuser_shared_memory)]
const SECTIONS32_SHARED: [u8; 74] = [
    1, 32, 4, 0x60, 3, 0x7f, 0x7f, 0x7f, 1, 0x7f, 0x60, 4, 0x7f, 0x7f, 0x7f, 0x7e, 1, 0x7f, 0x60, 4, 0x7f, 0x7f, 0x7e, 0x7f, 1, 0x7f, //
    0x60, 4, 0x7f, 0x7f, 0x7f, 0x7f, 1, 0x7f, //
    2, 38, 3, 3, b'e', b'n', b'v', 4, b's', b't', b'e', b'p', 0, 1, 3, b'e', b'n', b'v', 3, b'm', b'e', b'm', 2, 3, 0, 0x80, 0x80, 4, //
    3, b'e', b'n', b'v', 3, b't', b'a', b'b', 1, 0x70, 0, 0, //
];
#[cfg(armuser_shared_memory)]
const SECTIONS64_SHARED: [u8; 82] = [
    1, 40, 5, 0x60, 3, 0x7e, 0x7e, 0x7f, 1, 0x7f, 0x60, 4, 0x7e, 0x7e, 0x7f, 0x7e, 1, 0x7f, 0x60, 4, 0x7e, 0x7e, 0x7e, 0x7f, 1, 0x7f, //
    0x60, 4, 0x7e, 0x7e, 0x7f, 0x7f, 1, 0x7f, 0x60, 4, 0x7e, 0x7e, 0x7e, 0x7f, 1, 0x7e, //
    2, 38, 3, 3, b'e', b'n', b'v', 4, b's', b't', b'e', b'p', 0, 1, 3, b'e', b'n', b'v', 3, b'm', b'e', b'm', 2, 7, 0, 0x80, 0x80, 0x10, //
    3, b'e', b'n', b'v', 3, b't', b'a', b'b', 1, 0x70, 4, 0, //
];
#[cfg(not(armuser_shared_memory))]
const SECTIONS: &[u8] = if WIDE { &SECTIONS64 } else { &SECTIONS32 };
#[cfg(armuser_shared_memory)]
const SECTIONS: &[u8] = if WIDE { &SECTIONS64_SHARED } else { &SECTIONS32_SHARED };

impl E<'_> {
    pub(super) fn dispatch(
        &mut self,
        first: usize,
        last: usize,
        has: impl Fn(usize) -> bool,
        level: impl Fn(&mut Self, usize),
        key: impl FnOnce(&mut Self),
        miss: impl FnOnce(&mut Self),
    ) {
        for k in (first..=last).rev() {
            if has(k) {
                self.block(0x02);
                level(self, k);
            }
        }
        self.block(0x02);
        key(self);
        self.byte(0x0e);
        self.u((last - first + 1) as u64);
        let mut rank = 0;
        for k in first..=last {
            if has(k) {
                rank += 1;
                self.u(rank);
            } else {
                self.u(0);
            }
        }
        self.u(0);
        self.end();
        miss(self);
        self.ret(MISS);
    }

    // LINK accounts for pending instructions and polls before looking up the target in the direct region or JitCode.
    // The ISA supplies accounting, exit state, target validation and entry encoding. A missing slot returns to the engine.
    // The destination dispatcher can still return MISS for a valid page with no such entry.
    pub(super) fn link_body(
        &mut self,
        pieces: Option<PieceRegion>,
        count: impl FnOnce(&mut Self, u32),
        leave: impl Fn(&mut Self, u32),
        aligned: impl FnOnce(&mut Self, u32),
        entry: impl FnOnce(&mut Self),
    ) {
        const A: u32 = 2;
        const N: u32 = 3;
        const HA: u32 = 4;
        const F: u32 = 5;
        const B: u32 = 6;
        // The locals HA (a pointer), F (i32) and B (i64).
        if WIDE {
            for x in [3, 1, PTR, 1, 0x7f, 1, 0x7e] {
                self.byte(x);
            }
        } else {
            for x in [2, 2, 0x7f, 1, 0x7e] {
                self.byte(x);
            }
        }
        count(self, N);
        self.must_stop();
        self.block(0x04);
        leave(self, A);
        self.ret(LEAVE);
        self.end();
        aligned(self, A);
        self.block(0x04);
        // HA = the page: B = A - dlo, a slot when B / PAGE < nslots
        self.get(A);
        if let Some(region) = pieces {
            self.i64c(region.lo as i64);
            self.op(0x7d);
            self.tee(B);
            self.i64c(region.size as i64);
        } else {
            self.get(CTX);
            self.mem(0x29, ctx!(dlo));
            self.op(0x7d);
            self.tee(B);
            self.i64c(12);
            self.op(0x88);
            self.get(CTX);
            self.mem(0x28, ctx!(nslots));
            self.op(0xad);
        }
        self.op(0x54); // i64.lt_u
        self.if_ptr();
        if let Some(region) = pieces {
            self.pconst(region.slots as i64);
        } else {
            self.get(CTX);
            self.pload(ctx!(slots));
        }
        self.get(B);
        self.i64c(12);
        self.op(0x88);
        self.ptr_of_i64();
        self.pconst(PTR_SHIFT);
        self.pshl();
        self.padd();
        self.pload(0);
        self.byte(0x05);
        // the entry of page A / PAGE in the table: its page if it holds that page number, else 0
        self.get(CTX);
        self.pload(ctx!(code));
        self.get(A);
        self.i64c(12);
        self.op(0x88);
        self.ptr_of_i64();
        self.pconst(crate::vmem::JIT_CODE as i64 - 1);
        self.pand();
        self.pconst(crate::vmem::NEAR_ENTRY.trailing_zeros() as i64);
        self.pshl();
        self.padd();
        self.tee(HA);
        self.pload(8);
        self.pconst(0);
        self.get(HA);
        self.mem(0x29, 0);
        self.get(A);
        self.i64c(12);
        self.op(0x88);
        self.op(0x51); // i64.eq
        self.op(0x1b); // select
        self.end();
        self.tee(HA);
        self.ptr_test();
        self.block(0x04);
        // F = its compiled code, not 0 (none) or u32::MAX (refused)
        self.get(HA);
        if cfg!(armuser_shared_memory) {
            self.get(CTX);
            self.mem(0x28, ctx!(jit_off));
            self.ptr_of_i32();
            self.padd();
            self.mem(0x28, 0);
        } else {
            self.mem(0x28, crate::engine::JIT_OFF);
        }
        self.tee(F);
        self.i32c(1);
        self.op(0x6a);
        self.i32c(2);
        self.op(0x4f); // i32.ge_u
        self.block(0x04);
        self.get(CTX);
        self.get(CTX);
        self.mem(0x29, ctx!(links));
        self.i64c(1);
        self.op(0x7c);
        self.mem(0x37, ctx!(links));
        self.get(CTX);
        self.get(HA);
        self.pstore(ctx!(page));
        self.get(CTX);
        self.get(A);
        self.i64c(!(PAGE as i64 - 1));
        self.op(0x83);
        self.mem(0x37, ctx!(base));
        self.get(ST);
        self.get(CTX);
        self.get(A);
        entry(self);
        self.get(F);
        self.ptr_of_i32();
        self.byte(0x13); // return_call_indirect type 0, table 0
        self.u(0);
        self.u(0);
        self.end();
        self.end();
        self.end();
        leave(self, A);
        self.ret(LEAVE);
        self.byte(0x0b);
    }
    // The body of STOP (st, ctx, start, i): for the interpreter at the word i of the running compiled page, whose block began at the
    // word start: st.pc at the word, the instructions before it counted, INTERP.
    fn stop_body(&mut self) {
        const START: u32 = 2;
        const I: u32 = 3;
        self.byte(0);
        self.get(ST);
        self.get(CTX);
        self.mem(0x29, ctx!(base));
        self.get(I);
        self.op(0xad);
        self.i64c(2);
        self.op(0x86);
        self.op(0x7c);
        self.mem(0x37, 256);
        self.acct_by(START, |e| e.get(I));
        self.i32c(INTERP);
        self.byte(0x0b);
    }
    // The body of SLOW (st, ctx, a, i | nw << 16), nw = n | 256 for a store: the access of n bytes at a, which missed the direct region
    // and the remembered pages, by the instruction at the word i of the running compiled page. Where the engine has a frame region
    // and a has a frame for the access (vmem.rs, FrameView::at), the host address of the bytes, 2 or more (a frame is not 0 and is
    // aligned past the clean bit); else armu_jit_step runs the instruction: 0 when it went on, 1 when the run loop goes on. For a store
    // the frame is not clean: a store to a frame drops no decoded code, as one to the direct region drops none.
    fn slow_body(&mut self, recording: bool, #[cfg(feature = "aarch32")] arm: bool) {
        const S: u32 = 0;
        const C: u32 = 1;
        const A: u32 = 2;
        const P: u32 = 3;
        const B: u32 = 4;
        const HA: u32 = 5;
        for &byte in if WIDE { &[1, 3, 0x7e][..] } else { &[2, 1, 0x7e, 2, 0x7f] } {
            self.byte(byte);
        }
        self.block(0x02);
        self.get(C);
        self.mem(0x29, ctx!(fsize));
        self.op(0x50); // i64.eqz: no frame region
        self.byte(0x0d);
        self.u(0);
        // B = a - lo; out of the region, or across the end of a page
        self.get(A);
        self.get(C);
        self.mem(0x29, ctx!(flo));
        self.op(0x7d);
        self.tee(B);
        self.get(C);
        self.mem(0x29, ctx!(fsize));
        self.op(0x5a); // i64.ge_u
        self.byte(0x0d);
        self.u(0);
        if !cfg!(armuser_shared_memory) && recording {
            self.remember_operand();
        }
        self.get(A);
        self.op(0xa7);
        self.i32c(PAGE as i64 - 1);
        self.op(0x71);
        self.i32c(PAGE as i64);
        self.get(P);
        self.i32c(16);
        self.op(0x76);
        self.i32c(255);
        self.op(0x71);
        self.op(0x6b);
        self.op(0x4b); // i32.gt_u
        self.byte(0x0d);
        self.u(0);
        self.get(C);
        self.pload(ctx!(ftable));
        self.get(B);
        self.i64c(12);
        self.op(0x88);
        self.ptr_of_i64();
        self.pconst(PTR_SHIFT);
        self.pshl();
        self.padd();
        self.pload(0);
        self.tee(HA);
        self.get(C);
        self.pload(ctx!(fclean));
        self.pand();
        self.ptr_test();
        self.i32c(0);
        self.op(0x47); // i32.ne
        self.get(P);
        self.i32c(24);
        self.op(0x76);
        self.op(0x71);
        self.byte(0x0d); // br_if out: no frame for the access
        self.u(0);
        // the frame without the clean bit, 0 for none
        self.get(HA);
        self.get(C);
        self.pload(ctx!(fclean));
        self.pconst(-1);
        self.op(if WIDE { 0x85 } else { 0x73 }); // xor
        self.pand();
        self.tee(HA);
        self.ptr_test();
        self.op(0x45);
        self.byte(0x0d); // br_if out: no frame for the access
        self.u(0);
        self.get(HA);
        self.get(A);
        self.ptr_of_i64();
        self.pconst(PAGE as i64 - 1);
        self.pand();
        self.padd();
        self.byte(0x0f);
        self.end();
        if !cfg!(armuser_shared_memory) && recording {
            self.get(P);
            self.i32c(i64::from(super::PROBE));
            self.op(0x71);
            self.block(0x04);
            self.get(P);
            self.i32c((1 << 25) - 1);
            self.op(0x71);
            self.set(P);
            self.get(P);
            self.i32c(1 << 24);
            self.op(0x71);
            self.block(0x04);
            for local in [S, C, A, P] {
                self.get(local);
            }
            self.byte(0x12);
            self.u(super::emit::WRITE as u64);
            self.end();
            for local in [S, C, A, P] {
                self.get(local);
            }
            self.byte(0x12);
            self.u(super::emit::READ as u64);
            self.end();
        }
        #[cfg(feature = "aarch32")]
        if arm {
            self.pconst(0);
            self.byte(0x0b);
            return;
        }
        // armu_jit_step for the word i, at ctx.base + 4 i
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

    fn remember_operand(&mut self) {
        const ADDR: u32 = 2;
        const PARAM: u32 = 3;
        const ENTRY: u32 = 5;
        const SITE: u32 = 6;
        let limit = core::mem::offset_of!(super::BoundSpan, limit) as u32;
        let bias = core::mem::offset_of!(super::BoundSpan, bias) as u32;
        self.block(0x02);
        self.get(PARAM);
        self.i32c(i64::from(super::PROBE));
        self.op(0x71);
        self.op(0x45);
        self.byte(0x0d);
        self.u(0);
        self.get(ADDR);
        self.op(0xa7);
        self.i32c(16);
        self.op(0x76);
        self.ptr_of_i32();
        self.get(CTX);
        self.pload(ctx!(span_mask));
        self.pand();
        self.pconst(core::mem::size_of::<super::BoundSpan>() as i64);
        self.op(if WIDE { 0x7e } else { 0x6c });
        self.get(CTX);
        self.pload(ctx!(spans));
        self.padd();
        self.set(ENTRY);
        self.get(ADDR);
        self.get(ENTRY);
        self.mem(0x35, limit);
        self.op(0x5a);
        self.byte(0x0d);
        self.u(0);
        self.get(CTX);
        self.pload(ctx!(page));
        self.pload(crate::engine::OPERAND_OFF);
        self.tee(SITE);
        self.get(CTX);
        self.pload(ctx!(empty_operands));
        self.op(if WIDE { 0x51 } else { 0x46 });
        self.byte(0x0d);
        self.u(0);
        self.get(PARAM);
        self.i32c(26);
        self.op(0x76);
        self.ptr_of_i32();
        self.pconst(core::mem::size_of::<super::OperandSpan>() as i64);
        self.op(if WIDE { 0x7e } else { 0x6c });
        self.get(SITE);
        self.padd();
        self.set(SITE);
        self.get(SITE);
        self.get(ENTRY);
        self.mem(0x35, 0);
        self.mem(0x37, 0);
        self.get(SITE);
        self.get(ENTRY);
        self.mem(0x28, limit);
        self.get(ENTRY);
        self.mem(0x28, 0);
        self.op(0x6b);
        self.mem(0x36, 8);
        self.get(SITE);
        self.get(ENTRY);
        self.pload(bias);
        self.pstore(core::mem::offset_of!(super::OperandSpan, bias) as u32);
        self.get(ENTRY);
        self.pload(bias);
        self.get(ADDR);
        self.ptr_of_i64();
        self.padd();
        self.byte(0x0f);
        self.end();
    }
}

// The floating-point forms of fp.rs, in WebAssembly's floating-point instructions: with the feature wasm-float only, under the conditions of
// fp/float.rs. Without it the helper runs them in the integer kernels, and compiled code has no floating-point instruction.
#[cfg(feature = "wasm-float")]
use super::fp::insn as float;
#[cfg(not(feature = "wasm-float"))]
fn float(_: &mut E, _: &Insn, _: u32, _: u64) -> bool {
    false
}
// An instruction that float compiles with the locals of fp.rs.
#[cfg(feature = "wasm-float")]
fn float_locals(x: &Insn) -> bool {
    super::fp::vfp_form(x).is_some() || super::fp::vector_form(x) || x.op == Op::FARITH
}
#[cfg(not(feature = "wasm-float"))]
fn float_locals(_: &Insn) -> bool {
    false
}

pub(super) type WordSet = [u32; PAGE_WORDS / 32];

pub(super) fn insert(set: &mut WordSet, k: usize) -> bool {
    let Some(word) = set.get_mut(k / 32) else { return false };
    let bit = 1 << (k % 32);
    let new = *word & bit == 0;
    *word |= bit;
    new
}

fn direct_target(x: &Insn, base: u64) -> Option<usize> {
    if !matches!(x.op, Op::B | Op::BL | Op::BCOND | Op::CBZ | Op::TBZ) {
        return None;
    }
    let d = (x.imm as u64).wrapping_sub(base);
    (d < PAGE && d & 3 == 0).then_some((d >> 2) as usize)
}

fn transfer(op: Op) -> bool {
    matches!(op, Op::B | Op::BL | Op::BR | Op::BLR | Op::RET)
}

fn interp_exit(op: Op) -> bool {
    matches!(op, Op::BAD | Op::SVC | Op::BRK | Op::ICIVAU | Op::DCCVAU)
}

struct Entries {
    starts: WordSet,
    fp_locals: bool,
    rows: bool,
    recording: bool,
}

pub(super) fn requested(page: PageHead<'_>, w: Worker) -> WordSet {
    page.jit(w).2.each_ref().map(|word| word.load(Relaxed))
}

fn entries(page: Page<'_, Insn>, base: u64, mut ent: WordSet, recording: bool) -> Entries {
    let needs_fp = |x: &Insn| float_locals(x) || (x.op == Op::VLDST && x.ra != 0);
    let mut fp_locals = false;
    let mut rows = false;
    if recording {
        insert(&mut ent, 0);
        for k in 0..PAGE_WORDS {
            let Some(x) = page.load(k).insn() else { continue };
            fp_locals = fp_locals || needs_fp(x);
            rows |= cfg!(feature = "wasm-float") && x.op == Op::VFPARITH;
            if let Some(target) = direct_target(x, base) {
                insert(&mut ent, target);
            }
            if transfer(x.op) || matches!(x.op, Op::SVC | Op::BRK | Op::ICIVAU | Op::DCCVAU) {
                insert(&mut ent, k + 1);
            }
        }
        return Entries { starts: ent, fp_locals, rows, recording };
    }

    let mut seen = [0; PAGE_WORDS / 32];
    let mut pending = ent;
    while let Some((i, bits)) = pending.iter_mut().enumerate().find(|(_, bits)| **bits != 0) {
        let start = i * 32 + bits.trailing_zeros() as usize;
        *bits &= *bits - 1;
        for k in start..PAGE_WORDS {
            if !insert(&mut seen, k) {
                break;
            }
            let Some(x) = page.load(k).insn() else { break };
            fp_locals = fp_locals || needs_fp(x);
            rows |= cfg!(feature = "wasm-float") && x.op == Op::VFPARITH;
            let mut admit = |target| {
                if insert(&mut ent, target) {
                    insert(&mut pending, target);
                }
            };
            if let Some(target) = direct_target(x, base) {
                admit(target);
            }
            if matches!(x.op, Op::BL | Op::BLR) {
                admit(k + 1);
            }
            if transfer(x.op) || interp_exit(x.op) {
                break;
            }
        }
    }
    Entries { starts: ent, fp_locals, rows, recording }
}

pub(super) fn compile_page(m: &mut Mem, page: PageHead<'_>, base: u64, replacing: Option<u32>, w: Worker, st: &CpuState) -> Option<(u32, u32)> {
    let e = m.engine();
    let j = &e.jit;
    let _loading = Loading::begin(e, w);
    let recording = j.record.load(Relaxed);
    #[cfg(not(armuser_shared_memory))]
    if recording && m.layout().dframes.fixed {
        if j.spans.load(Relaxed) == 0 {
            super::control::bind(&mut e.lock(), e);
        }
        if j.spans.load(Relaxed) != 0 {
            page.bind_operands();
        }
    }
    let piece_region = |m: &Mem| {
        if recording || cfg!(armuser_shared_memory) {
            return None;
        }
        let (seed, bias) = m.fixed_piece(st.x[31]).or_else(|| m.fixed_piece(base))?;
        let (lo, size, table, _) = m.frame_view();
        Some(PieceRegion { lo, size, table, slots: m.layout().slots().as_ptr() as usize, seed, bias })
    };
    if j.groups.load(Relaxed) && replacing.is_none() && !recording {
        let pieces = piece_region(m);
        if let Some(group) = compile_group(m, page, base, w, pieces) {
            return Some(group);
        }
    }
    let extending = replacing.is_some();
    let charge = replacing.unwrap_or(0);
    let credit = if charge < crate::engine::GROUP { u64::from(charge) } else { e.lock().jit_parts().0.charges.credit(&[charge]) };
    let records = page.view()?;
    let roots = requested(page, w);
    let frames = m.frame_view().1 != 0;
    let count = if extending { roots.iter().map(|word| word.count_ones()).sum::<u32>() } else { 0 };
    let signature = |holes: u32| u64::from(holes) << 13 | u64::from(count) << 2 | u64::from(recording) << 1 | u64::from(frames);
    if extending {
        let rejected = page.rejected(w).load(Relaxed);
        let size = u64::from(rejected as u32);
        if size != 0 && !fits(e, size, credit) && rejected >> 32 == signature(crate::memory::hostcall_words(m.latest(), base).len() as u32) {
            return None;
        }
    }
    let made = (|| {
        let mut words = [0u32; PAGE_WORDS];
        let filled = crate::memory::fill_whole(e, records, base, recording.then_some(&mut words))?;
        let ent = entries(records, base, roots, recording);
        let mut buf = Block::<u8>::zeroed(MODULE_BYTES).or_else(|| {
            j.failed(6);
            None
        })?;
        let pieces = piece_region(m);
        let (sec, start) = prefix(
            &mut buf,
            frames,
            1,
            pieces,
            recording,
            #[cfg(feature = "aarch32")]
            false,
        )?;
        let body = buf.get_mut(start..)?;
        let mut emit = |inline| emit_body(body, records, base, &ent, m, inline, pieces);
        let n = start + emit(true).or_else(|| emit(false))?;
        patch_size(&mut buf, sec, n)?;
        Some((buf, n, filled, words, ent))
    })();
    let Some((buf, n, (holes, keyed), words, ent)) = made else {
        // With shared memory a store on another worker may retire the page meanwhile: then nothing refused it, and the page went.
        #[cfg(armuser_shared_memory)]
        if !crate::memory::holds(e, page, base) {
            return None;
        }
        j.bump(REFUSED, 1);
        return None;
    };
    let code = buf.get(..n)?;
    let slot = match load(e, code, 1, credit, w) {
        Ok(slot) => slot,
        Err(reason) => {
            if let Some(holes) = holes.filter(|_| extending && reason == OVER_BUDGET) {
                page.rejected(w).store(signature(holes) << 32 | n as u64, Relaxed);
            }
            j.bump(reason, 1);
            return None;
        }
    };
    j.hold(n as u64);
    j.bump(COMPILED, 1);
    if extending {
        page.rejected(w).store(0, Relaxed);
    }
    if recording {
        for (want, bits) in page.jit(w).2.iter().zip(ent.starts) {
            if bits != 0 {
                want.fetch_or(bits, Relaxed);
            }
        }
    }
    if keyed && recording {
        let (k0, k1) = key(&words, e.features_off(), frames);
        crate::api::jit_recorded(e, k0, k1, base, code, &words);
    }
    Some((slot, n as u32))
}

fn fits(e: &RawEngine, size: u64, credit: u64) -> bool {
    let max = e.jit.max_code_bytes.load(Relaxed);
    max == 0 || e.jit.code_bytes.load(Relaxed).saturating_sub(credit).saturating_add(size) <= max
}

pub(super) fn load(e: &RawEngine, code: &[u8], count: u32, credit: u64, w: Worker) -> Result<u32, usize> {
    #[cfg(armuser_shared_memory)]
    let j = &e.jit;
    let n = code.len() as u64;
    #[cfg(not(armuser_shared_memory))]
    if !fits(e, n, credit) {
        return Err(OVER_BUDGET);
    }
    #[cfg(armuser_shared_memory)]
    if !j.reserve(n, credit) {
        return Err(OVER_BUDGET);
    }
    #[cfg(all(armuser_test_entries, armuser_shared_memory))]
    super::test_pause();
    let loaded = slots_take(count, w).ok_or(NO_SLOT).and_then(|slot| {
        if crate::api::jit_load(e, w, slot, count, code, 0) == super::Load::Loaded {
            Ok(slot)
        } else {
            slots_give(slot, count);
            Err(REFUSED)
        }
    });
    #[cfg(armuser_shared_memory)]
    if loaded.is_err() {
        j.unreserve(n);
    }
    loaded
}

pub(super) fn patch_size(b: &mut [u8], sec: usize, n: usize) -> Option<()> {
    let size = (n - sec - 5) as u32;
    for (k, byte) in b.get_mut(sec..sec + 5)?.iter_mut().enumerate() {
        *byte = ((size >> (7 * k)) & 127) as u8 | if k < 4 { 128 } else { 0 };
    }
    Some(())
}

fn compile_group(m: &mut Mem, page: PageHead<'_>, base: u64, w: Worker, pieces: Option<PieceRegion>) -> Option<(u32, u32)> {
    const PAGES: usize = super::MAX_RUNTIME_SLOTS as usize;
    const GROUP_BYTES: usize = 256 * 1024;
    let e = m.engine();
    let aligned = base & !(PAGE * PAGES as u64 - 1);
    let mut members = [(page, base); PAGES];
    let mut count = 1;
    let mut grouped = 0;
    let mut refused = 0;
    let mut previous = 0;
    for i in 0..PAGES {
        let addr = aligned + i as u64 * PAGE;
        if addr == base {
            continue;
        }
        let Some(other) = crate::memory::decoded_neighbor(m, addr) else { continue };
        let other = other.head;
        let charge = other.jit_bytes(w).load(Relaxed);
        if charge != 0 {
            previous = previous.max(other.group_threshold(w).load(Relaxed));
            grouped += usize::from(charge >= crate::engine::GROUP);
            *members.get_mut(count)? = (other, addr);
            count += 1;
        } else if other.jit(w).0.load(Relaxed) == u32::MAX {
            refused += 1;
        }
    }
    let threshold = (count + refused) as u8;
    if count == 1 || !threshold.is_power_of_two() || threshold <= previous || grouped > count / 2 {
        return None;
    }
    let members = members.get(..count)?;
    for &(pg, _) in members {
        pg.group_threshold(w).store(threshold, Relaxed);
    }
    let mut charges = [0; PAGES];
    let mut buf = Block::zeroed(16 * 1024).or_else(|| {
        e.jit.failed(6);
        None
    })?;
    let frames = m.frame_view().1 != 0;
    let (sec, mut n) = prefix(
        &mut buf,
        frames,
        count as u8,
        pieces,
        false,
        #[cfg(feature = "aarch32")]
        false,
    )?;
    for ((pg, addr), charge) in members.iter().copied().zip(&mut charges) {
        *charge = pg.jit_bytes(w).load(Relaxed);
        let records = pg.view()?;
        crate::memory::fill_whole(e, records, addr, None)?;
        let ent = entries(records, addr, requested(pg, w), false);
        loop {
            if let Some(body) = emit_body(buf.get_mut(n..)?, records, addr, &ent, m, true, pieces) {
                n += body;
                break;
            }
            if buf.len() == GROUP_BYTES {
                return None;
            }
            let mut grown = Block::zeroed((buf.len() * 2).min(GROUP_BYTES)).or_else(|| {
                e.jit.failed(6);
                None
            })?;
            grown.get_mut(..n)?.copy_from_slice(buf.get(..n)?);
            buf = grown;
        }
    }
    patch_size(&mut buf, sec, n)?;
    let code = buf.get(..n)?;
    let count = count as u32;
    let credit = e.lock().jit_parts().0.charges.credit(charges.get(..count as usize)?);
    let j = &e.jit;
    let first = load(e, code, count, credit, w).ok()?;
    let charge = e.lock().jit_parts().0.charges.group(count, n as u32);
    let Some(charge) = charge else {
        super::release(e, first, count);
        #[cfg(armuser_shared_memory)]
        j.unreserve(n as u64);
        return None;
    };
    for (i, &(pg, _)) in members.iter().enumerate() {
        j.hold(if i == 0 { n as u64 } else { 0 });
        if i != 0 {
            #[cfg(armuser_jit_trace)]
            let t = trace::Hold::new();
            let old = pg.jit(w).0.swap(first + i as u32, Relaxed);
            #[cfg(armuser_jit_trace)]
            {
                t.put(trace::GROUP_SLOT, &[pg.addr() as u32, w.number(), first + i as u32, old]);
                drop(t);
            }
            #[cfg(armuser_jit_trace)]
            let t = trace::Hold::new();
            let previous = pg.jit_bytes(w).swap(charge, Relaxed);
            #[cfg(armuser_jit_trace)]
            {
                t.put(trace::GROUP_BYTES, &[pg.addr() as u32, w.number(), charge, previous]);
                drop(t);
            }
            pg.rebuild(w).store(0, Relaxed);
            pg.rejected(w).store(0, Relaxed);
            super::release(e, old, 1);
            j.unhold(e.lock().jit_parts().0.charges.retire(previous));
        }
    }
    j.bump(COMPILED, u64::from(count));
    Some((first, charge))
}

pub(super) fn prefix(
    b: &mut [u8],
    frames: bool,
    count: u8,
    pieces: Option<PieceRegion>,
    recording: bool,
    #[cfg(feature = "aarch32")] arm: bool,
) -> Option<(usize, usize)> {
    let mut e = E {
        b,
        n: 0,
        ok: true,
        open: 0,
        lp: 0,
        operand_site: 0,
        span_local: 0,
        portable: false,
        lvl: [0; PAGE_WORDS],
        g_ok: false,
        base: 0,
        frames,
        pieces,
        inline_access: false,
    };
    for &x in HEAD.iter().chain(SECTIONS.iter()) {
        e.byte(x);
    }
    e.byte(3);
    e.u(6 + u64::from(count));
    e.byte(5 + count);
    let access = if WIDE { 4 } else { 2 };
    for t in [2, 3, access, access, access] {
        e.byte(t);
    }
    for _ in 0..count {
        e.byte(0);
    }
    if let Some(region) = pieces {
        e.byte(6);
        let size = e.n;
        e.n += 5;
        e.u(2 * CACHE_SLOTS);
        for _ in 0..CACHE_SLOTS {
            e.byte(0x7e);
            e.byte(1);
            e.i64c(region.seed as i64);
            e.byte(0x0b);
            e.byte(PTR);
            e.byte(1);
            e.pconst(region.bias as i64);
            e.byte(0x0b);
        }
        patch_size(e.b, size, e.n)?;
    }
    e.byte(7);
    let name_len = if count == 1 { 1 } else { 3 };
    e.u(1 + u64::from(count) * (3 + u64::from(name_len)));
    e.byte(count);
    for i in 0..count {
        e.byte(name_len);
        e.byte(b'f');
        if count > 1 {
            let digit = |n: u8| if n < 10 { b'0' + n } else { b'a' + n - 10 };
            e.byte(digit(i >> 4));
            e.byte(digit(i & 15));
        }
        e.byte(0);
        e.byte(6 + i);
    }
    e.byte(10);
    let sec = e.n;
    e.n += 5;
    e.byte(5 + count);
    let link = e.n;
    e.n += 5;
    #[cfg(not(feature = "aarch32"))]
    let arm = false;
    if arm {
        #[cfg(feature = "aarch32")]
        super::arm::link(&mut e);
    } else {
        // A64 passes a pending count and publishes PC on exit. Its entries are word indices.
        e.link_body(
            pieces,
            |e, n| e.add_used(|e| e.get(n)),
            |e, a| e.pc_local(a),
            |e, a| {
                e.get(a);
                e.i64c(3);
                e.op(0x83);
                e.op(0x50);
            },
            |e| {
                e.i64c(2);
                e.op(0x88);
                e.op(0xa7);
                e.i32c(PAGE_WORDS as i64 - 1);
                e.op(0x71);
            },
        );
    }
    patch_size(e.b, link, e.n)?;
    let stop = e.n;
    e.n += 5;
    e.stop_body();
    patch_size(e.b, stop, e.n)?;
    let slow = e.n;
    e.n += 5;
    e.slow_body(
        recording,
        #[cfg(feature = "aarch32")]
        arm,
    );
    patch_size(e.b, slow, e.n)?;
    for write in [false, true] {
        let at = e.n;
        e.n += 5;
        e.access_body(
            write,
            recording,
            #[cfg(feature = "aarch32")]
            arm,
        );
        patch_size(e.b, at, e.n)?;
    }
    e.ok.then_some((sec, e.n))
}

#[cfg(not(armuser_shared_memory))]
fn short_call(e: &mut E, m: &Mem, page: Page<'_, Insn>, i: u32, pc: u64, target: u64) -> Option<()> {
    if target.wrapping_sub(e.base) < PAGE || i + 1 == PAGE_WORDS as u32 {
        return None;
    }
    let decoded = |pc: u64| {
        let base = pc & !(PAGE - 1);
        crate::memory::decoded_neighbor(m, base)?.load(((pc - base) >> 2) as usize).insn()
    };
    let first = decoded(target)?;
    let veneer = first.op == Op::B;
    let dest = if veneer { first.imm as u64 } else { target };
    let leaf = decoded(dest).filter(|x| {
        matches!(x.op, ldst_offset_ops!())
            && !(x.b == 1 && x.rd == 30)
            && dest & (PAGE - 1) < PAGE - 4
            && decoded(dest.wrapping_add(4)).is_some_and(|r| r.op == Op::RET && r.rn == 30)
    });
    if !veneer && leaf.is_none() {
        return None;
    }
    let (addr, epoch) = m.engine().lock().code_epoch();
    e.pconst(addr as i64);
    e.mem(0x29, 0);
    e.i64c(epoch as i64);
    e.op(0x51);
    e.block(0x04);
    e.addr(pc.wrapping_add(4));
    e.set(super::emit::R);
    e.put_xs(30, super::emit::R);
    e.acct(i + 1);
    let stop = |e: &mut E, at| {
        e.must_stop();
        e.block(0x04);
        e.pc_const(at);
        e.ret(LEAVE);
        e.end();
    };
    stop(e, target);
    if let Some(x) = leaf {
        if veneer {
            e.add_used(|e| e.i32c(1));
            stop(e, dest);
        }
        e.block(0x02);
        mem::insn(e, x, mem::LEAF_PROBE);
        e.add_used(|e| e.i32c(2));
        let next = pc.wrapping_add(4);
        e.in_page(i, next, next.wrapping_sub(e.base));
        e.end();
    }
    e.get(ST);
    e.get(CTX);
    e.addr(dest);
    e.i32c(i64::from(leaf.is_none()));
    e.link();
    e.end();
    let rebuild = page.head.rebuild(Worker::ONE);
    if rebuild.load(Relaxed) >> 16 < 2 {
        e.pconst(rebuild.as_ptr() as i64);
        e.mem(0x28, 0);
        e.i32c(super::REFUSED_REDO as i64);
        e.op(0x71);
        e.op(0x45);
        e.block(0x04);
        e.acct(i);
        e.pc_const(pc);
        e.ret(super::STALE);
        e.end();
    }
    Some(())
}

fn emit_body(
    b: &mut [u8],
    page: Page<'_, Insn>,
    base: u64,
    ent: &Entries,
    m: &Mem,
    inline_access: bool,
    pieces: Option<PieceRegion>,
) -> Option<usize> {
    let frames = m.frame_view().1 != 0;
    let mut e = E {
        b,
        n: 0,
        ok: true,
        open: 0,
        lp: 0,
        operand_site: 0,
        span_local: 0,
        portable: false,
        lvl: [0; PAGE_WORDS],
        g_ok: false,
        base,
        frames,
        pieces,
        inline_access,
    };
    let body = e.n;
    e.n += 5;
    // The locals of vfp, farith and vldst_il only where they are used: every local is zeroed at each call.
    let fp = ent.fp_locals;
    e.portable = ent.recording && !cfg!(armuser_shared_memory);
    let bank = e.portable && frames && inline_access;
    let last = if ent.rows { VL + 11 } else { VL };
    e.span_local = if fp { last + 1 } else { BS + 1 };
    // START, HA (a pointer) and F, then six i64.
    if WIDE {
        e.byte(if fp { 6 } else { 4 } + u8::from(bank));
        for x in [1, 0x7f, 1, PTR, 1, 0x7f, 6, 0x7e] {
            e.byte(x);
        }
    } else {
        e.byte(if fp { 4 } else { 2 } + u8::from(bank));
        e.byte(3);
        e.byte(0x7f);
        e.byte(6);
        e.byte(0x7e);
    }
    if fp {
        e.byte(2);
        e.byte(0x7f);
        e.byte((last - VX + 1) as u8);
        e.byte(0x7b);
    }
    if bank {
        e.byte(1);
        e.byte(PTR);
        e.get(CTX);
        e.pload(ctx!(page));
        e.pload(crate::engine::OPERAND_OFF);
        e.set(e.span_local);
    }
    if pieces.is_some() {
        e.i64c(base as i64);
    } else {
        e.get(CTX);
        e.mem(0x29, ctx!(base));
    }
    e.set(BS);
    if ent.recording {
        e.get(K);
        e.i32c(i64::from(super::PUBLISH));
        e.op(0x71); // i32.and
        e.block(0x04);
        e.get(CTX);
        e.pload(ctx!(page));
        e.set(HA);
        for (i, &bits) in ent.starts.iter().enumerate().filter(|(_, bits)| **bits != 0) {
            let offset = crate::engine::WANT_OFF + 4 * i as u32;
            e.get(HA);
            #[cfg(not(armuser_shared_memory))]
            {
                e.get(HA);
                e.mem(0x28, offset);
                e.i32c(i64::from(bits as i32));
                e.op(0x72);
                e.mem(0x36, offset);
            }
            #[cfg(armuser_shared_memory)]
            {
                e.i32c(i64::from(bits as i32));
                e.byte(0xfe);
                e.u(0x33); // i32.atomic.rmw.or
                e.u(2);
                e.u(u64::from(offset));
                e.op(0x1a);
            }
        }
        e.get(K);
        e.i32c((PAGE_WORDS - 1) as i64);
        e.op(0x71);
        e.set(K);
        e.end();
    }
    e.get(K);
    e.set(START);
    e.block(0x03);
    e.lp = e.open;
    let is = |k: usize| ent.starts.get(k / 32).is_some_and(|w| w >> (k % 32) & 1 != 0);
    let last = (0..PAGE_WORDS).rev().find(|&k| is(k)).unwrap_or(0);
    e.dispatch(
        0,
        last,
        is,
        |e, k| {
            if let Some(level) = e.lvl.get_mut(k) {
                *level = e.open;
            }
        },
        |e| e.get(K),
        |e| {
            e.get(ST);
            e.get(BS);
            e.get(K);
            e.op(0xad);
            e.i64c(2);
            e.op(0x86);
            e.op(0x7c);
            e.mem(0x37, 256);
        },
    );
    // A word that is not an entry and follows one that always leaves or branches is never reached: it has no code.
    let mut live = false;
    let mut previous = None;
    #[cfg(feature = "wasm-float")]
    let mut rows = super::fp::Rows::default();
    let mut indices = 0..PAGE_WORDS;
    while let Some(k) = indices.next() {
        if is(k) {
            e.end();
            live = true;
            previous = None;
            e.g_ok = false;
        }
        if !live {
            continue;
        }
        let i = k as u32;
        let pc = base + 4 * k as u64;
        let Some(x) = page.load(k).insn() else {
            e.exit_to_interp(i);
            live = false;
            continue;
        };
        #[cfg(feature = "wasm-float")]
        if x.op == Op::VFPARITH {
            let n = rows.emit(&mut e, x, page, k, is);
            if n >= 2 {
                indices.nth(n - 2);
                previous = None;
                continue;
            }
        }
        #[cfg(not(armuser_shared_memory))]
        if x.op == Op::BL && !ent.recording && inline_access {
            short_call(&mut e, m, page, i, pc, x.imm as u64);
        }
        let inline = int::insn(&mut e, x, i, pc, page, previous) || mem::insn(&mut e, x, i) || float(&mut e, x, i, pc);
        previous = Some(x);
        if !inline {
            match x.op {
                op if interp_exit(op) => {
                    e.exit_to_interp(i);
                    live = false;
                }
                _ => {
                    e.helper(i, pc);
                    // msr (sys.rs, sysreg_write) is the one instruction that writes the FPCR or clears FPSR.IXC; the others only add flags
                    // (state.rs, fp_done).
                    if x.op == Op::INT_MISC {
                        e.g_ok = false;
                    }
                }
            }
        } else {
            live = !transfer(x.op);
        }
    }
    e.get(ST);
    e.get(CTX);
    e.addr(base.wrapping_add(PAGE));
    e.since(PAGE_WORDS as u32);
    e.link();
    e.end();
    e.byte(0x00); // unreachable
    e.byte(0x0b);
    if !e.ok || e.open != 0 {
        return None;
    }
    let n = e.n;
    patch_size(e.b, body, e.n)?;
    Some(n)
}
