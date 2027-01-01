#![forbid(unsafe_code)]
use crate::bits::length;
use crate::jit::wasm::*;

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
// and WRITE once. For single-worker A64, CHECK_READ and CHECK_WRITE precede the page functions too.
#[cfg(not(armuser_shared_memory))]
const SECTIONS32: [u8; 71] = [
    1, 32, 4, FUNC, 3, I32, I32, I32, 1, I32, FUNC, 4, I32, I32, I32, I64, 1, I32, FUNC, 4, I32, I32, I64, I32, 1, I32, //
    FUNC, 4, I32, I32, I32, I32, 1, I32, //
    2, 35, 3, 3, b'e', b'n', b'v', 4, b's', b't', b'e', b'p', 0, 1, 3, b'e', b'n', b'v', 3, b'm', b'e', b'm', 2, 0, 0, //
    3, b'e', b'n', b'v', 3, b't', b'a', b'b', 1, FUNCREF, 0, 0, //
];
// On memory64 st and ctx are i64, env.mem is a memory64 and env.tab a table indexed by i64 (limits flag 4), and SLOW, READ and WRITE, which
// return a host address, have a type of their own: type 4 (i64 i64 i64 i32) -> i64.
#[cfg(not(armuser_shared_memory))]
const SECTIONS64: [u8; 79] = [
    1, 40, 5, FUNC, 3, I64, I64, I32, 1, I32, FUNC, 4, I64, I64, I32, I64, 1, I32, FUNC, 4, I64, I64, I64, I32, 1, I32, //
    FUNC, 4, I64, I64, I32, I32, 1, I32, FUNC, 4, I64, I64, I64, I32, 1, I64, //
    2, 35, 3, 3, b'e', b'n', b'v', 4, b's', b't', b'e', b'p', 0, 1, 3, b'e', b'n', b'v', 3, b'm', b'e', b'm', 2, 4, 0, //
    3, b'e', b'n', b'v', 3, b't', b'a', b'b', 1, FUNCREF, 4, 0, //
];
// With shared memory env.mem is a shared memory, which an import names as one, with a maximum at or above that of the memory: 65536 pages,
// the most a wasm32 memory has, and on memory64 262144 pages (16 GiB), the most Emscripten gives one and the most V8 lets a module name.
#[cfg(armuser_shared_memory)]
const SECTIONS32_SHARED: [u8; 74] = [
    1, 32, 4, FUNC, 3, I32, I32, I32, 1, I32, FUNC, 4, I32, I32, I32, I64, 1, I32, FUNC, 4, I32, I32, I64, I32, 1, I32, //
    FUNC, 4, I32, I32, I32, I32, 1, I32, //
    2, 38, 3, 3, b'e', b'n', b'v', 4, b's', b't', b'e', b'p', 0, 1, 3, b'e', b'n', b'v', 3, b'm', b'e', b'm', 2, 3, 0, 0x80, 0x80, 4, //
    3, b'e', b'n', b'v', 3, b't', b'a', b'b', 1, FUNCREF, 0, 0, //
];
#[cfg(armuser_shared_memory)]
const SECTIONS64_SHARED: [u8; 82] = [
    1, 40, 5, FUNC, 3, I64, I64, I32, 1, I32, FUNC, 4, I64, I64, I32, I64, 1, I32, FUNC, 4, I64, I64, I64, I32, 1, I32, //
    FUNC, 4, I64, I64, I32, I32, 1, I32, FUNC, 4, I64, I64, I64, I32, 1, I64, //
    2, 38, 3, 3, b'e', b'n', b'v', 4, b's', b't', b'e', b'p', 0, 1, 3, b'e', b'n', b'v', 3, b'm', b'e', b'm', 2, 7, 0, 0x80, 0x80, 0x10, //
    3, b'e', b'n', b'v', 3, b't', b'a', b'b', 1, FUNCREF, 4, 0, //
];
#[cfg(not(armuser_shared_memory))]
const SECTIONS: &[u8] = if WIDE { &SECTIONS64 } else { &SECTIONS32 };
#[cfg(armuser_shared_memory)]
const SECTIONS: &[u8] = if WIDE { &SECTIONS64_SHARED } else { &SECTIONS32_SHARED };

use crate::bits::{index, low32};
use crate::jit::key::Frames;
#[derive(Clone, Copy)]
pub(super) enum Target {
    A64,
    #[cfg(feature = "aarch32")]
    Arm,
}
#[derive(Clone, Copy)]
pub(super) struct Recording(pub bool);
#[derive(Clone, Copy)]
pub(super) struct Module {
    pub frames: Frames,
    pub pieces: Option<PieceRegion>,
    pub recording: Recording,
    pub target: Target,
}

impl Module {
    fn checks(self) -> bool {
        !cfg!(armuser_shared_memory) && matches!(self.target, Target::A64)
    }
}

pub(super) fn offset(n: usize) -> u32 {
    u32::try_from(n).unwrap_or_default()
}
impl E<'_> {
    pub(super) fn dispatch(
        &mut self,
        (first, last): (usize, usize),
        (has, level): (impl Fn(usize) -> bool, impl Fn(&mut Self, usize)),
        (key, miss): (impl FnOnce(&mut Self), impl FnOnce(&mut Self)),
    ) {
        for k in (first..=last).rev() {
            if has(k) {
                self.block(BLOCK);
                level(self, k);
            }
        }
        self.block(BLOCK);
        key(self);
        self.byte(BR_TABLE);
        self.u(length(last - first + 1));
        let mut rank = 0;
        for k in first..=last {
            if has(k) {
                rank += 1;
                self.u(rank);
            } else {
                self.u(INNER);
            }
        }
        self.u(INNER);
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
        (count, leave): (impl FnOnce(&mut Self, u32), impl Fn(&mut Self, u32)),
        (aligned, entry): (impl FnOnce(&mut Self, u32), impl FnOnce(&mut Self)),
    ) {
        const A: u32 = 2;
        const N: u32 = 3;
        const F: u32 = 5;
        // The locals HA (a pointer), F (i32) and B (i64).
        self.locals(if WIDE { &[(1, PTR), (1, I32), (1, I64)] } else { &[(2, I32), (1, I64)] });
        count(self, N);
        self.must_stop();
        self.block(IF);
        leave(self, A);
        self.ret(LEAVE);
        self.end();
        aligned(self, A);
        self.block(IF);
        self.link_slot(pieces);
        self.link_mapped();
        self.link_code();
        self.link_context();
        self.get(ST);
        self.get(CTX);
        self.get(A);
        entry(self);
        self.get(F);
        self.ptr_of_i32();
        self.byte(RETURN_CALL_INDIRECT); // return_call_indirect type 0, table 0
        self.u(PAGE_TYPE);
        self.u(FUNCTION_TABLE);
        self.end();
        self.end();
        self.end();
        leave(self, A);
        self.ret(LEAVE);
        self.byte(END);
    }
    fn link_slot(&mut self, pieces: Option<PieceRegion>) {
        const A: u32 = 2;
        const B: u32 = 6;
        // HA = the page: B = A - dlo, a slot when B / PAGE < nslots
        self.get(A);
        if let Some(region) = pieces {
            self.i64c(region.lo.cast_signed());
            self.op(I64_SUB);
            self.tee(B);
            self.i64c(region.size.cast_signed());
        } else {
            self.get(CTX);
            self.mem(I64_LOAD, ctx!(dlo));
            self.op(I64_SUB);
            self.tee(B);
            self.i64c(12);
            self.op(I64_SHR_U);
            self.get(CTX);
            self.mem(I32_LOAD, ctx!(nslots));
            self.op(I64_EXTEND_I32_U);
        }
        self.op(I64_LT_U);
        self.if_ptr();
        if let Some(region) = pieces {
            self.pconst(length(region.slots).cast_signed());
        } else {
            self.get(CTX);
            self.pload(ctx!(slots));
        }
        self.get(B);
        self.i64c(12);
        self.op(I64_SHR_U);
        self.ptr_of_i64();
        self.pconst(PTR_SHIFT);
        self.pshl();
        self.padd();
        self.pload(0);
        self.byte(ELSE);
    }
    fn link_mapped(&mut self) {
        const A: u32 = 2;
        const HA: u32 = 4;
        // the entry of page A / PAGE in the table: its page if it holds that page number, else 0
        self.get(CTX);
        self.pload(ctx!(code));
        self.get(A);
        self.i64c(12);
        self.op(I64_SHR_U);
        self.ptr_of_i64();
        self.pconst(length(crate::vmem::JIT_CODE).cast_signed() - 1);
        self.pand();
        self.pconst(i64::from(crate::vmem::NEAR_ENTRY.trailing_zeros()));
        self.pshl();
        self.padd();
        self.tee(HA);
        self.pload(8);
        self.pconst(0);
        self.get(HA);
        self.mem(I64_LOAD, 0);
        self.get(A);
        self.i64c(12);
        self.op(I64_SHR_U);
        self.op(I64_EQ);
        self.op(SELECT); // select
        self.end();
        self.tee(HA);
        self.ptr_test();
        self.block(IF);
    }
    fn link_code(&mut self) {
        const HA: u32 = 4;
        const F: u32 = 5;
        // F = its compiled code, not 0 (none) or u32::MAX (refused)
        self.get(HA);
        if cfg!(armuser_shared_memory) {
            self.get(CTX);
            self.mem(I32_LOAD, ctx!(jit_off));
            self.ptr_of_i32();
            self.padd();
            self.mem(I32_LOAD, 0);
        } else {
            self.mem(I32_LOAD, crate::engine::JIT_OFF);
        }
        self.tee(F);
        self.i32c(1);
        self.op(I32_ADD);
        self.i32c(2);
        self.op(I32_GE_U);
        self.block(IF);
    }
    fn link_context(&mut self) {
        const A: u32 = 2;
        const HA: u32 = 4;
        self.get(CTX);
        self.get(CTX);
        self.mem(I64_LOAD, ctx!(links));
        self.i64c(1);
        self.op(I64_ADD);
        self.mem(I64_STORE, ctx!(links));
        self.get(CTX);
        self.get(HA);
        self.pstore(ctx!(page));
        self.get(CTX);
        self.get(A);
        self.i64c(!(PAGE.cast_signed() - 1));
        self.op(I64_AND);
        self.mem(I64_STORE, ctx!(base));
    }
    // The body of STOP (st, ctx, start, i): for the interpreter at the word i of the running compiled page, whose block began at the
    // word start: st.pc at the word, the instructions before it counted, INTERP.
    fn stop_body(&mut self) {
        const START: u32 = 2;
        const I: u32 = 3;
        self.locals(&[]);
        self.get(ST);
        self.get(CTX);
        self.mem(I64_LOAD, ctx!(base));
        self.get(I);
        self.op(I64_EXTEND_I32_U);
        self.i64c(2);
        self.op(I64_SHL);
        self.op(I64_ADD);
        self.mem(I64_STORE, 256);
        self.acct_by(START, |e| e.get(I));
        self.i32c(INTERP);
        self.byte(END);
    }
    // SLOW takes the same arguments as READ and WRITE. An access that missed the direct region
    // and the remembered pages, by the instruction at the word i of the running compiled page. Where the engine has a frame region
    // and a has a frame for the access (vmem.rs, FrameView::at), the host address of the bytes, 2 or more (a frame is not 0 and is
    // aligned past the clean bit); else armu_jit_step runs the instruction: 0 when it went on, 1 when the run loop goes on. For a store
    // the frame is not clean: a store to a frame drops no decoded code, as one to the direct region drops none.
    fn slow_body(&mut self, module: Module) {
        self.frame_bounds(module.recording);
        self.frame_lookup();
        self.frame_result();
        if !cfg!(armuser_shared_memory) && module.recording.0 {
            self.slow_probe();
        }
        #[cfg(feature = "aarch32")]
        if matches!(module.target, Target::Arm) {
            self.pconst(0);
            self.byte(END);
            return;
        }
        self.slow_step();
    }
    fn frame_bounds(&mut self, Recording(recording): Recording) {
        const C: u32 = 1;
        const A: u32 = 2;
        const B: u32 = 4;
        const P: u32 = 3;
        self.locals(if WIDE { &[(3, I64)] } else { &[(1, I64), (2, I32)] });
        self.block(BLOCK);
        self.get(C);
        self.mem(I64_LOAD, ctx!(fsize));
        self.op(I64_EQZ); // i64.eqz: no frame region
        self.byte(BR_IF);
        self.u(INNER);
        // B = a - lo; out of the region, or across the end of a page
        self.get(A);
        self.get(C);
        self.mem(I64_LOAD, ctx!(flo));
        self.op(I64_SUB);
        self.tee(B);
        self.get(C);
        self.mem(I64_LOAD, ctx!(fsize));
        self.op(I64_GE_U);
        self.byte(BR_IF);
        self.u(INNER);
        self.get(A);
        self.op(I32_WRAP_I64);
        self.i32c(PAGE.cast_signed() - 1);
        self.op(I32_AND);
        self.i32c(PAGE.cast_signed());
        self.get(P);
        self.i32c(mem::SIZE_SHIFT);
        self.op(I32_SHR_U);
        self.i32c(255);
        self.op(I32_AND);
        self.op(I32_SUB);
        self.op(I32_GT_U);
        self.byte(BR_IF);
        self.u(INNER);
        if !cfg!(armuser_shared_memory) && recording {
            self.remember_operand();
        }
    }
    fn frame_lookup(&mut self) {
        const C: u32 = 1;
        const B: u32 = 4;
        const P: u32 = 3;
        const HA: u32 = 5;
        self.get(C);
        self.pload(ctx!(ftable));
        self.get(B);
        self.i64c(12);
        self.op(I64_SHR_U);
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
        self.op(I32_NE);
        self.get(P);
        self.i32c(mem::WRITE_SHIFT);
        self.op(I32_SHR_U);
        self.op(I32_AND);
        self.byte(BR_IF); // br_if out: no frame for the access
        self.u(INNER);
    }
    fn frame_result(&mut self) {
        const C: u32 = 1;
        const A: u32 = 2;
        const HA: u32 = 5;
        // the frame without the clean bit, 0 for none
        self.get(HA);
        self.get(C);
        self.pload(ctx!(fclean));
        self.pconst(-1);
        self.op(if WIDE { I64_XOR } else { I32_XOR }); // xor
        self.pand();
        self.tee(HA);
        self.ptr_test();
        self.op(I32_EQZ);
        self.byte(BR_IF); // br_if out: no frame for the access
        self.u(INNER);
        self.get(HA);
        self.get(A);
        self.ptr_of_i64();
        self.pconst(PAGE.cast_signed() - 1);
        self.pand();
        self.padd();
        self.byte(RETURN);
        self.end();
    }
    fn slow_probe(&mut self) {
        const S: u32 = 0;
        const C: u32 = 1;
        const A: u32 = 2;
        const P: u32 = 3;
        self.get(P);
        self.i32c(i64::from(super::PROBE));
        self.op(I32_AND);
        self.block(IF);
        self.get(P);
        self.i32c(i64::from(!super::PROBE));
        self.op(I32_AND);
        self.set(P);
        self.get(P);
        self.i32c(1 << mem::WRITE_SHIFT);
        self.op(I32_AND);
        self.block(IF);
        for local in [S, C, A, P] {
            self.get(local);
        }
        self.byte(RETURN_CALL);
        self.u(u64::from(super::emit::WRITE));
        self.end();
        for local in [S, C, A, P] {
            self.get(local);
        }
        self.byte(RETURN_CALL);
        self.u(u64::from(super::emit::READ));
        self.end();
    }
    pub(super) fn slow_step(&mut self) {
        const S: u32 = 0;
        const C: u32 = 1;
        const P: u32 = 3;
        // armu_jit_step for the word i, at ctx.base + 4 i
        self.get(S);
        self.get(C);
        self.get(P);
        self.i32c(length(PAGE_WORDS).cast_signed() - 1);
        self.op(I32_AND);
        self.get(C);
        self.mem(I64_LOAD, ctx!(base));
        self.get(P);
        self.i32c(length(PAGE_WORDS).cast_signed() - 1);
        self.op(I32_AND);
        self.op(I64_EXTEND_I32_U);
        self.i64c(2);
        self.op(I64_SHL);
        self.op(I64_ADD);
        self.byte(CALL);
        self.u(STEP);
        self.i32c(0);
        self.op(I32_NE);
        self.ptr_of_i32();
        self.byte(END);
    }
    fn remember_operand(&mut self) {
        const ADDR: u32 = 2;
        const PARAM: u32 = 3;
        const ENTRY: u32 = 5;
        let limit = offset(core::mem::offset_of!(super::BoundSpan, limit));
        self.block(BLOCK);
        self.get(PARAM);
        self.i32c(i64::from(super::PROBE));
        self.op(I32_AND);
        self.op(I32_EQZ);
        self.byte(BR_IF);
        self.u(INNER);
        self.get(ADDR);
        self.op(I32_WRAP_I64);
        self.i32c(16);
        self.op(I32_SHR_U);
        self.ptr_of_i32();
        self.get(CTX);
        self.pload(ctx!(span_mask));
        self.pand();
        self.pconst(length(core::mem::size_of::<super::BoundSpan>()).cast_signed());
        self.op(if WIDE { I64_MUL } else { I32_MUL });
        self.get(CTX);
        self.pload(ctx!(spans));
        self.padd();
        self.set(ENTRY);
        self.get(ADDR);
        self.get(ENTRY);
        self.mem(I64_LOAD32_U, limit);
        self.op(I64_GE_U);
        self.byte(BR_IF);
        self.u(INNER);
        self.operand_slot(6);
        self.save_span(offset(core::mem::offset_of!(super::BoundSpan, bias)));
        self.end();
    }
    // A zero ordinal means the caller has no slot.
    pub(super) fn operand_slot(&mut self, site: u32) {
        const PARAM: u32 = 3;
        self.get(PARAM);
        self.i32c(i64::from(mem::SITE_MASK));
        self.op(I32_AND);
        self.op(I32_EQZ);
        self.byte(BR_IF);
        self.u(INNER);
        self.get(CTX);
        self.pload(ctx!(page));
        self.pload(crate::engine::OPERAND_OFF);
        self.tee(site);
        self.get(CTX);
        self.pload(ctx!(empty_operands));
        self.op(if WIDE { I64_EQ } else { I32_EQ });
        self.byte(BR_IF);
        self.u(INNER);
        self.get(PARAM);
        self.i32c(i64::from(mem::SITE_MASK));
        self.op(I32_AND);
        self.i32c(mem::SITE_SHIFT);
        self.op(I32_SHR_U);
        self.ptr_of_i32();
        self.pconst(length(core::mem::size_of::<super::OperandSpan>()).cast_signed());
        self.op(if WIDE { I64_MUL } else { I32_MUL });
        self.get(site);
        self.padd();
        self.set(site);
    }
    fn save_span(&mut self, bias: u32) {
        const ENTRY: u32 = 5;
        const SITE: u32 = 6;
        const ADDR: u32 = 2;
        self.get(SITE);
        self.get(ADDR);
        self.i64c(12);
        self.op(I64_SHR_U);
        self.mem(I64_STORE, 0);
        self.get(SITE);
        self.get(ENTRY);
        self.pload(bias);
        self.pstore(offset(core::mem::offset_of!(super::OperandSpan, bias)));
        self.get(ENTRY);
        self.pload(bias);
        self.get(ADDR);
        self.ptr_of_i64();
        self.padd();
        self.byte(RETURN);
    }
}

// The floating-point forms of fp.rs, in WebAssembly's floating-point instructions: with the feature wasm-float only, under the conditions of
// fp/float.rs. Without it all arithmetic, including the inline scalar multiply-add, uses integers.
#[cfg(feature = "wasm-float")]
use super::fp::insn as float;
#[cfg(not(feature = "wasm-float"))]
fn float(e: &mut E, x: &Insn, i: u32, pc: u64) -> bool {
    use crate::fp::scalar::{Form, Precision, Scalar};
    if x.op != Op::FMADD {
        return false;
    }
    let scalar = Scalar::of(Form::Fused, x);
    scalar.precision == Precision::Single && int::fmadd(e, scalar, i, pc)
}
// An instruction that float compiles with the locals of fp.rs.
#[cfg(feature = "wasm-float")]
fn float_locals(x: &Insn) -> bool {
    super::fp::vfp_form(x).is_some() || super::fp::vector_form(x) || x.op == Op::FARITH || (x.op == Op::FUN && x.b == 6)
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
    let d = (x.imm.cast_unsigned()).wrapping_sub(base);
    (d < PAGE && d & 3 == 0).then_some(index(low32(d >> 2)))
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

fn needs_fp(x: &Insn) -> bool {
    float_locals(x) || (x.op == Op::VLDST && super::simd::Structure::of(x).is_some_and(|op| op.arrangement == super::simd::Arrangement::Interleaved))
}

fn entries(page: Page<'_, Insn>, base: u64, mut ent: WordSet, Recording(recording): Recording) -> Entries {
    let mut fp_locals = false;
    let mut rows = false;
    if recording {
        return recorded_entries(page, base, ent);
    }
    let mut seen = [0; PAGE_WORDS / 32];
    let mut pending = ent;
    while let Some((i, bits)) = pending.iter_mut().enumerate().find(|(_, bits)| **bits != 0) {
        let start = i * 32 + index(bits.trailing_zeros());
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

fn recorded_entries(page: Page<'_, Insn>, base: u64, mut ent: WordSet) -> Entries {
    let mut fp_locals = false;
    let mut rows = false;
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
    Entries { starts: ent, fp_locals, rows, recording: true }
}
pub(super) fn compile_page(m: &mut Mem, (page, base, w): (PageHead<'_>, u64, Worker), replacing: Option<u32>, st: &CpuState) -> Option<(u32, u32)> {
    let e = m.engine();
    let j = &e.jit;
    let _loading = Loading::begin(e, w);
    let recording = j.record.load(Relaxed);
    #[cfg(not(armuser_shared_memory))]
    super::bind_frames(m);
    let pieces = piece_region(m, st, base, Recording(recording));
    if j.groups.load(Relaxed) && replacing.is_none() && !recording {
        if let Some(group) = compile_group(m, (page, base, w), pieces) {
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
        let size = u64::from(low32(rejected));
        if size != 0 && !fits(e, size, credit) && rejected >> 32 == signature(offset(crate::memory::hostcall_words(m.latest(), base).len())) {
            return None;
        }
    }
    let module = Module { frames: Frames(frames), pieces, recording: Recording(recording), target: Target::A64 };
    let made = make_page(m, (records, base), roots, module);
    let Some(made) = made else {
        // With shared memory a store on another worker may retire the page meanwhile: then nothing refused it, and the page went.
        #[cfg(armuser_shared_memory)]
        if !crate::memory::holds(e, page, base) {
            return None;
        }
        j.bump(REFUSED, 1);
        return None;
    };
    install_page(e, (page, base, w), made, Budget { extending, credit, signature: signature(0), frames: module.frames })
}

fn piece_region(m: &Mem, st: &CpuState, base: u64, Recording(recording): Recording) -> Option<PieceRegion> {
    if recording || cfg!(armuser_shared_memory) {
        return None;
    }
    let (seed, bias) = m.fixed_piece(st.x[31]).or_else(|| m.fixed_piece(base))?;
    let (lo, size, table, _) = m.frame_view();
    Some(PieceRegion { lo, size, table, slots: m.layout().slots().as_ptr().expose_provenance(), seed, bias })
}

struct Compiled {
    buf: Block<u8>,
    n: usize,
    filled: (Option<u32>, bool),
    words: [u32; PAGE_WORDS],
    ent: Entries,
}
struct Budget {
    extending: bool,
    credit: u64,
    signature: u64,
    frames: Frames,
}
fn make_page(m: &Mem, (records, base): (Page<'_, Insn>, u64), roots: WordSet, module: Module) -> Option<Compiled> {
    let e = m.engine();
    let j = &e.jit;
    let recording = module.recording.0;
    let mut words = [0u32; PAGE_WORDS];
    let filled = crate::memory::fill_whole(e, records, base, recording.then_some(&mut words))?;
    let ent = entries(records, base, roots, module.recording);
    let mut buf = Block::<u8>::zeroed(MODULE_BYTES).or_else(|| {
        j.failed(6);
        None
    })?;

    let (sec, start) = prefix(&mut buf, 1, module)?;
    let body = buf.get_mut(start..)?;
    let mut emit = |access| emit_body(body, m, (records, base, &ent), (access, module.pieces));
    let n = start + emit(Access::Inline).or_else(|| emit(Access::Helper))?;
    patch_size(&mut buf, sec, n)?;
    Some(Compiled { buf, n, filled, words, ent })
}
fn install_page(e: &RawEngine, (page, base, w): (PageHead<'_>, u64, Worker), made: Compiled, budget: Budget) -> Option<(u32, u32)> {
    let Compiled { buf, n, filled: (holes, keyed), words, ent } = made;
    let Budget { extending, credit, signature, frames } = budget;
    let recording = ent.recording;
    let j = &e.jit;
    let code = buf.get(..n)?;
    let slot = match load(e, code, (1, credit), w) {
        Ok(slot) => slot,
        Err(reason) => {
            if let Some(holes) = holes.filter(|_| extending && reason == OVER_BUDGET) {
                page.rejected(w).store((u64::from(holes) << 13 | signature) << 32 | length(n), Relaxed);
            }
            j.bump(reason, 1);
            return None;
        }
    };
    #[cfg(not(armuser_shared_memory))]
    page.bind_operands(slot);
    j.hold(length(n));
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
    Some((slot, offset(n)))
}

fn fits(e: &RawEngine, size: u64, credit: u64) -> bool {
    let max = e.jit.max_code_bytes.load(Relaxed);
    max == 0 || e.jit.code_bytes.load(Relaxed).saturating_sub(credit).saturating_add(size) <= max
}

pub(super) fn load(e: &RawEngine, code: &[u8], (count, credit): (u32, u64), w: Worker) -> Result<u32, usize> {
    #[cfg(armuser_shared_memory)]
    let j = &e.jit;
    let n = length(code.len());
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
    let size = offset(n.checked_sub(sec + 5)?);
    for (k, byte) in b.get_mut(sec..sec + 5)?.iter_mut().enumerate() {
        *byte = crate::bits::low8(u64::from((size >> (7 * k)) & 127)) | if k < 4 { 128 } else { 0 };
    }
    Some(())
}

const PAGES: usize = 64;
const _: () = assert!(super::MAX_RUNTIME_SLOTS == 64);
fn compile_group(m: &Mem, (page, base, w): (PageHead<'_>, u64, Worker), pieces: Option<PieceRegion>) -> Option<(u32, u32)> {
    let e = m.engine();
    let aligned = base & !(PAGE * length(PAGES) - 1);
    let mut members = [(page, base); PAGES];
    let mut count = 1;
    let mut grouped = 0;
    let mut refused = 0;
    let mut previous = 0;
    for i in 0..PAGES {
        let addr = aligned + length(i) * PAGE;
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
    let threshold = u8::try_from(count + refused).ok()?;
    if count == 1 || !threshold.is_power_of_two() || threshold <= previous || grouped > count / 2 {
        return None;
    }
    let members = members.get(..count)?;
    for &(pg, _) in members {
        pg.group_threshold(w).store(threshold, Relaxed);
    }
    let mut charges = [0; PAGES];
    let (buf, n) = make_group(m, members, w, (&mut charges, pieces))?;
    publish_group(e, (members, w), &charges, buf.get(..n)?)
}
fn make_group(
    m: &Mem,
    members: &[(PageHead<'_>, u64)],
    w: Worker,
    (charges, pieces): (&mut [u32; PAGES], Option<PieceRegion>),
) -> Option<(Block<u8>, usize)> {
    let e = m.engine();
    const GROUP_BYTES: usize = 256 * 1024;
    let mut buf = Block::zeroed(16 * 1024).or_else(|| {
        e.jit.failed(6);
        None
    })?;
    let frames = m.frame_view().1 != 0;
    let module = Module { frames: Frames(frames), pieces, recording: Recording(false), target: Target::A64 };
    let (sec, mut n) = prefix(&mut buf, u8::try_from(members.len()).ok()?, module)?;
    for ((pg, addr), charge) in members.iter().copied().zip(charges) {
        *charge = pg.jit_bytes(w).load(Relaxed);
        let records = pg.view()?;
        crate::memory::fill_whole(e, records, addr, None)?;
        let ent = entries(records, addr, requested(pg, w), Recording(false));
        loop {
            if let Some(body) = emit_body(buf.get_mut(n..)?, m, (records, addr, &ent), (Access::Inline, pieces)) {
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
    Some((buf, n))
}
fn publish_group(e: &RawEngine, (members, w): (&[(PageHead<'_>, u64)], Worker), charges: &[u32], code: &[u8]) -> Option<(u32, u32)> {
    let n = code.len();
    let count = offset(members.len());
    let credit = e.lock().jit_parts().0.charges.credit(charges.get(..index(count))?);
    let j = &e.jit;
    let first = load(e, code, (count, credit), w).ok()?;
    let charge = e.lock().jit_parts().0.charges.group(count, offset(n));
    let Some(charge) = charge else {
        super::release(e, first, count);
        #[cfg(armuser_shared_memory)]
        j.unreserve(length(n));
        return None;
    };
    publish_slots(e, (members, w), (first, charge), n);
    j.bump(COMPILED, u64::from(count));
    Some((first, charge))
}
fn publish_slots(e: &RawEngine, (members, w): (&[(PageHead<'_>, u64)], Worker), (first, charge): (u32, u32), n: usize) {
    let j = &e.jit;
    for (i, &(pg, _)) in members.iter().enumerate() {
        #[cfg(not(armuser_shared_memory))]
        pg.bind_operands(first + offset(i));
        j.hold(if i == 0 { length(n) } else { 0 });
        if i != 0 {
            #[cfg(armuser_jit_trace)]
            let t = trace::Hold::new();
            let old = pg.jit(w).0.swap(first + offset(i), Relaxed);
            #[cfg(armuser_jit_trace)]
            {
                t.put(trace::GROUP_SLOT, &[offset(pg.addr()), w.number(), first + offset(i), old]);
                drop(t);
            }
            #[cfg(armuser_jit_trace)]
            let t = trace::Hold::new();
            let previous = pg.jit_bytes(w).swap(charge, Relaxed);
            #[cfg(armuser_jit_trace)]
            {
                t.put(trace::GROUP_BYTES, &[offset(pg.addr()), w.number(), charge, previous]);
                drop(t);
            }
            pg.rebuild(w).store(0, Relaxed);
            pg.rejected(w).store(0, Relaxed);
            super::release(e, old, 1);
            j.unhold(e.lock().jit_parts().0.charges.retire(previous));
        }
    }
}
fn encoder(b: &mut [u8], Frames(frames): Frames, pieces: Option<PieceRegion>) -> E<'_> {
    E {
        b,
        n: 0,
        ok: true,
        open: 0,
        lp: 0,
        operand_site: 0,
        sites: 0,
        span_local: 0,
        portable: false,
        lvl: [0; PAGE_WORDS],
        g_ok: false,
        acc: 0,
        r_reg: None,
        base: 0,
        frames,
        pieces,
        inline_access: false,
    }
}

pub(super) fn prefix(b: &mut [u8], count: u8, module: Module) -> Option<(usize, usize)> {
    let pieces = module.pieces;
    let mut e = encoder(b, module.frames, pieces);
    let shared = if module.checks() { 7 } else { 5 };
    function_section(&mut e, count, shared);
    global_section(&mut e, pieces)?;
    export_section(&mut e, count, shared);
    let sec = start_code(&mut e, count, module, shared)?;
    helpers(&mut e, module)?;
    e.ok.then_some((sec, e.n))
}
const FUNCTION_SECTION: u8 = 3;
const GLOBAL_SECTION: u8 = 6;
const EXPORT_SECTION: u8 = 7;
const CODE_SECTION: u8 = 10;
const MUTABLE: u8 = 1;
const FUNCTION_EXPORT: u8 = 0;
fn function_section(e: &mut E, count: u8, shared: u8) {
    for &x in HEAD.iter().chain(SECTIONS.iter()) {
        e.byte(x);
    }
    e.byte(FUNCTION_SECTION);
    e.u(1 + u64::from(shared + count));
    e.byte(shared + count);
    const LINK_TYPE: u8 = 2;
    const STOP_TYPE: u8 = 3;
    const ACCESS64_TYPE: u8 = 4;
    let access = if WIDE { ACCESS64_TYPE } else { LINK_TYPE };
    e.byte(LINK_TYPE);
    e.byte(STOP_TYPE);
    for _ in 2..shared {
        e.byte(access);
    }
    for _ in 0..count {
        e.byte(u8::try_from(PAGE_TYPE).unwrap_or_default());
    }
}
fn global_section(e: &mut E, pieces: Option<PieceRegion>) -> Option<()> {
    if let Some(region) = pieces {
        e.byte(GLOBAL_SECTION);
        let size = e.n;
        e.n += 5;
        e.u(2 * CACHE_SLOTS);
        for _ in 0..CACHE_SLOTS {
            e.byte(I64);
            e.byte(MUTABLE);
            e.i64c(region.seed.cast_signed());
            e.byte(END);
            e.byte(PTR);
            e.byte(MUTABLE);
            e.pconst(length(region.bias).cast_signed());
            e.byte(END);
        }
        patch_size(e.b, size, e.n)?;
    }
    Some(())
}
fn export_section(e: &mut E, count: u8, shared: u8) {
    e.byte(EXPORT_SECTION);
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
        e.byte(FUNCTION_EXPORT);
        e.byte(1 + shared + i);
    }
}
fn start_code(e: &mut E, count: u8, module: Module, shared: u8) -> Option<usize> {
    e.byte(CODE_SECTION);
    let sec = e.n;
    e.n += 5;
    e.byte(shared + count);
    let link = e.n;
    e.n += 5;
    match module.target {
        #[cfg(feature = "aarch32")]
        Target::Arm => super::arm::link(e),
        Target::A64 => {
            // A64 passes a pending count and publishes PC on exit. Its entries are word indices.
            e.link_body(
                module.pieces,
                (|e, n| e.add_used(|e| e.get(n)), |e, a| e.pc_local(a)),
                (
                    |e, a| {
                        e.get(a);
                        e.i64c(3);
                        e.op(I64_AND);
                        e.op(I64_EQZ);
                    },
                    |e| {
                        e.i64c(2);
                        e.op(I64_SHR_U);
                        e.op(I32_WRAP_I64);
                        e.i32c(i64::from(super::PUBLISH) - 1);
                        e.op(I32_AND);
                    },
                ),
            );
        }
    }
    patch_size(e.b, link, e.n)?;
    Some(sec)
}
fn helpers(e: &mut E, module: Module) -> Option<()> {
    let stop = e.n;
    e.n += 5;
    e.stop_body();
    patch_size(e.b, stop, e.n)?;
    let slow = e.n;
    e.n += 5;
    e.slow_body(module);
    patch_size(e.b, slow, e.n)?;
    for direction in [crate::mem_ops::Direction::Load, crate::mem_ops::Direction::Store] {
        let at = e.n;
        e.n += 5;
        e.access_body(direction, module);
        patch_size(e.b, at, e.n)?;
    }
    if module.checks() {
        for direction in [crate::mem_ops::Direction::Load, crate::mem_ops::Direction::Store] {
            let at = e.n;
            e.n += 5;
            e.check_body(direction, module.recording);
            patch_size(e.b, at, e.n)?;
        }
    }
    Some(())
}
#[cfg(not(armuser_shared_memory))]
fn short_call(e: &mut E, m: &Mem, page: Page<'_, Insn>, (i, pc, target): (u32, u64, u64)) -> Option<()> {
    if target.wrapping_sub(e.base) < PAGE || i + 1 == super::PUBLISH {
        return None;
    }
    let decoded = |pc: u64| {
        let base = pc & !(PAGE - 1);
        crate::memory::decoded_neighbor(m, base)?.load(index(low32((pc - base) >> 2))).insn()
    };
    let first = decoded(target)?;
    let veneer = first.op == Op::B;
    let dest = if veneer { crate::branch::Relative::of(first, crate::branch::Form::Direct).target } else { target };
    let leaf = decoded(dest).filter(|x| {
        // The inlined return requires both the load and any writeback to preserve LR.
        matches!(x.op, ldst_offset_ops!() | Op::LDRX_POST)
            && !(x.op == Op::LDRX_POST && x.rn == 30)
            && !(x.b == 1 && x.rd == 30)
            && dest & (PAGE - 1) < PAGE - 4
            && decoded(dest.wrapping_add(4)).is_some_and(|r| r.op == Op::RET && r.rn == 30)
    });
    if !veneer && leaf.is_none() {
        return None;
    }
    inline_leaf(e, m, (i, pc, target), (dest, veneer, leaf));
    rebuild_guard(e, page, i, pc);
    Some(())
}
#[cfg(not(armuser_shared_memory))]
fn inline_leaf(e: &mut E, m: &Mem, (i, pc, target): (u32, u64, u64), (dest, veneer, leaf): (u64, bool, Option<&Insn>)) {
    let (addr, epoch) = m.engine().lock().code_epoch();
    e.pconst(length(addr).cast_signed());
    e.mem(I64_LOAD, 0);
    e.i64c(epoch.cast_signed());
    e.op(I64_EQ);
    e.block(IF);
    e.addr(pc.wrapping_add(4));
    e.set(super::emit::R);
    e.put_xs(30, super::emit::R);
    e.acct(i + 1);
    let stop = |e: &mut E, at| {
        e.must_stop();
        e.block(IF);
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
        e.block(BLOCK);
        mem::insn(e, x, mem::LEAF_PROBE);
        e.add_used(|e| e.i32c(2));
        let next = pc.wrapping_add(4);
        e.in_page(next, next.wrapping_sub(e.base));
        e.end();
    }
    e.get(ST);
    e.get(CTX);
    e.addr(dest);
    e.i32c(i64::from(leaf.is_none()));
    e.link();
    e.end();
}
#[cfg(not(armuser_shared_memory))]
fn rebuild_guard(e: &mut E, page: Page<'_, Insn>, i: u32, pc: u64) {
    let rebuild = page.head.rebuild(Worker::ONE);
    if rebuild.load(Relaxed) >> 16 < 2 {
        e.pconst(length(rebuild.as_ptr().expose_provenance()).cast_signed());
        e.mem(I32_LOAD, 0);
        e.i32c(i64::from(super::REFUSED_REDO));
        e.op(I32_AND);
        e.op(I32_EQZ);
        e.block(IF);
        e.acct(i);
        e.pc_const(pc);
        e.ret(super::STALE);
        e.end();
    }
}
#[derive(Clone, Copy)]
enum Access {
    Inline,
    Helper,
}

fn emit_body(
    b: &mut [u8],
    m: &Mem,
    (page, base, ent): (Page<'_, Insn>, u64, &Entries),
    (access, pieces): (Access, Option<PieceRegion>),
) -> Option<usize> {
    let inline_access = matches!(access, Access::Inline);
    let frames = m.frame_view().1 != 0;
    let mut e = encoder(b, Frames(frames), pieces);
    e.base = base;
    e.inline_access = inline_access;
    let body = e.n;
    e.n += 5;
    let (locals, count) = page_locals(&mut e, ent);
    publish(&mut e, ent);
    dispatch_entries(&mut e, ent);
    let mut block = BlockState::new(locals, access);
    block.emit(&mut e, m, (page, ent))?;
    if block.loop_head.is_some() {
        e.end();
    }
    e.get(ST);
    e.get(CTX);
    e.addr(base.wrapping_add(PAGE));
    e.since(super::PUBLISH);
    e.link();
    e.end();
    e.byte(UNREACHABLE); // unreachable
    e.byte(END);
    if !e.ok || e.open != 0 {
        return None;
    }
    let n = e.n;
    if !cfg!(armuser_shared_memory) {
        let [lo, hi] = e.b.get_mut(count..count + 2)? else { return None };
        *lo = crate::bits::low8(u64::from(e.sites & 127)) | 128;
        *hi = u8::try_from(e.sites >> 7).ok()?;
    }
    patch_size(e.b, body, e.n)?;
    Some(n)
}

fn page_locals(e: &mut E, ent: &Entries) -> (usize, usize) {
    // The locals of vfp, farith and vldst_il only where they are used: every local is zeroed at each call.
    let fp = ent.fp_locals;
    e.portable = ent.recording && !cfg!(armuser_shared_memory);
    let bank = !cfg!(armuser_shared_memory) && e.inline_access;
    // Keep the bank pointer past the vector locals that a loop can add in BlockState::entry.
    let last = if ent.rows {
        VL + 11
    } else if bank && !e.frames {
        VL + 4
    } else {
        VL
    };
    e.span_local = if fp { last + 1 } else { BS + 1 };
    // START, HA (a pointer) and F, then six i64.
    let groups = if WIDE { 4 } else { 2 };
    e.byte(groups + 2 * u8::from(fp) + u8::from(bank));
    if WIDE {
        e.local_group(1, I32);
        e.local_group(1, PTR);
        e.local_group(1, I32);
    } else {
        e.local_group(3, I32);
    }
    e.local_group(6, I64);
    if fp {
        e.local_group(2, I32);
    }
    let vector_count = e.n;
    if fp {
        e.local_group(u8::try_from(last - VX + 1).unwrap_or_default(), V128);
    }
    if bank {
        e.local_group(1, PTR);
    }
    (vector_count, page_entry(e))
}
fn page_entry(e: &mut E) -> usize {
    let count = site_count(e);
    if !cfg!(armuser_shared_memory) && e.inline_access {
        operand_bank(e);
    }
    if e.pieces.is_some() {
        e.i64c(e.base.cast_signed());
    } else {
        e.get(CTX);
        e.mem(I64_LOAD, ctx!(base));
    }
    e.set(BS);
    count
}
fn site_count(e: &mut E) -> usize {
    // The installer queries this function once, before publication. The count
    // is known only after emission, including any retry without inline accesses.
    let mut count = 0;
    if !cfg!(armuser_shared_memory) {
        e.byte(I32_CONST);
        count = e.n;
        e.n += 2;
        e.set(super::emit::F);
        e.get(K);
        e.i32c(-1);
        e.op(I32_EQ);
        e.block(IF);
        e.get(super::emit::F);
        e.op(RETURN);
        e.end();
    }
    count
}

fn operand_bank(e: &mut E) {
    e.get(CTX);
    e.pload(ctx!(page));
    e.pload(crate::engine::OPERAND_OFF);
    e.tee(e.span_local);
    e.mem(I64_LOAD, 0);
    e.get(CTX);
    e.mem(I64_LOAD, ctx!(operand_gen));
    e.op(I64_NE);
    e.block(IF);
    e.get(e.span_local);
    e.get(CTX);
    e.pload(ctx!(empty_operands));
    e.op(if WIDE { I64_NE } else { I32_NE });
    e.block(IF);
    // All ones denotes an empty slot as in Near. Linked entries must refresh the bank too.
    let stride = length(core::mem::size_of::<super::OperandSpan>()).cast_signed();
    e.get(e.span_local);
    e.pconst(stride);
    e.padd();
    e.i32c(-1);
    e.get(super::emit::F);
    e.ptr_of_i32();
    e.pconst(stride);
    e.op(if WIDE { I64_MUL } else { I32_MUL });
    e.byte(MISC_PREFIX);
    e.byte(MEMORY_FILL);
    e.byte(MEMORY_ZERO);
    e.get(e.span_local);
    e.get(CTX);
    e.mem(I64_LOAD, ctx!(operand_gen));
    e.mem(I64_STORE, 0);
    e.end();
    e.end();
}

fn publish(e: &mut E, ent: &Entries) {
    if ent.recording {
        e.get(K);
        e.i32c(i64::from(super::PUBLISH));
        e.op(I32_AND);
        e.block(IF);
        e.get(CTX);
        e.pload(ctx!(page));
        e.set(HA);
        for (i, &bits) in ent.starts.iter().enumerate().filter(|(_, bits)| **bits != 0) {
            let offset = crate::engine::WANT_OFF + 4 * offset(i);
            e.get(HA);
            #[cfg(not(armuser_shared_memory))]
            {
                e.get(HA);
                e.mem(I32_LOAD, offset);
                e.i32c(i64::from(bits.cast_signed()));
                e.op(I32_OR);
                e.mem(I32_STORE, offset);
            }
            #[cfg(armuser_shared_memory)]
            {
                e.i32c(i64::from(bits.cast_signed()));
                e.byte(ATOMIC_PREFIX);
                e.u(I32_ATOMIC_RMW_OR); // i32.atomic.rmw.or
                e.u(ALIGN_I32);
                e.u(u64::from(offset));
                e.op(DROP);
            }
        }
        e.get(K);
        e.i32c(i64::from(super::PUBLISH - 1));
        e.op(I32_AND);
        e.set(K);
        e.end();
    }
}
impl Entries {
    fn has(&self, k: usize) -> bool {
        self.starts.get(k / 32).is_some_and(|w| w >> (k % 32) & 1 != 0)
    }
}
fn dispatch_entries(e: &mut E, ent: &Entries) {
    e.get(K);
    e.set(START);
    e.block(LOOP);
    e.lp = e.open;
    let is = |k| ent.has(k);
    let last = (0..PAGE_WORDS).rev().find(|&k| is(k)).unwrap_or(0);
    e.dispatch(
        (0, last),
        (is, |e, k| {
            if let Some(level) = e.lvl.get_mut(k) {
                *level = e.open;
            }
        }),
        (
            |e| e.get(K),
            |e| {
                e.get(ST);
                e.get(BS);
                e.get(K);
                e.op(I64_EXTEND_I32_U);
                e.i64c(2);
                e.op(I64_SHL);
                e.op(I64_ADD);
                e.mem(I64_STORE, 256);
            },
        ),
    );
}
struct BlockState<'p> {
    live: bool,
    previous: Option<&'p Insn>,
    loop_head: Option<usize>,
    madd_budget: usize,
    #[cfg(feature = "wasm-float")]
    rows: super::fp::Rows,
    #[cfg(feature = "wasm-float")]
    vector_count: usize,
}
impl<'p> BlockState<'p> {
    fn new(vector_count: usize, access: Access) -> Self {
        #[cfg(not(feature = "wasm-float"))]
        let _ = vector_count;
        Self {
            live: false,
            previous: None,
            loop_head: None,
            // Leave room for the rest of a page of scalar multiply-adds.
            madd_budget: if matches!(access, Access::Inline) { 8 * 1024 } else { 0 },
            #[cfg(feature = "wasm-float")]
            rows: super::fp::Rows::default(),
            #[cfg(feature = "wasm-float")]
            vector_count,
        }
    }
    fn emit(&mut self, e: &mut E, m: &Mem, (page, ent): (Page<'p, Insn>, &Entries)) -> Option<()> {
        #[cfg(armuser_shared_memory)]
        let _ = m;
        let mut indices = 0..PAGE_WORDS;
        while let Some(k) = indices.next() {
            if ent.has(k) {
                self.entry(e, (page, ent), k)?;
            }
            if !self.live {
                continue;
            }
            let i = offset(k);
            let Some(x) = page.load(k).insn() else {
                e.exit_to_interp(i);
                self.live = false;
                continue;
            };
            e.r_reg = self.previous.and_then(int::result_reg);
            if let Some(n) = self.span(e, (page, ent), (k, x)) {
                indices.nth(n - 2);
                self.previous = page.load(k + n - 1).insn();
                continue;
            }
            let pc = e.base + 4 * length(k);
            #[cfg(not(armuser_shared_memory))]
            if x.op == Op::BL && !ent.recording && e.inline_access {
                short_call(e, m, page, (i, pc, crate::branch::Relative::of(x, crate::branch::Form::Direct).target));
            }
            self.instruction(e, page, (i, pc, x))?;
        }
        Some(())
    }
    fn entry(&mut self, e: &mut E, (page, ent): (Page<'p, Insn>, &Entries), k: usize) -> Option<()> {
        let is = |k| ent.has(k);
        let base = e.base;
        if let Some(head) = self.loop_head.take() {
            e.end();
            *e.lvl.get_mut(head)? = 0;
        }
        e.end();
        // The dispatcher block and its replacement loop have the same depth. Keep the label
        // live only for back edges within this entry, so the dispatcher can still enter every other block.
        let mut body = (k..PAGE_WORDS).take_while(|&n| n == k || !is(n));
        if body.any(|n| page.load(n).insn().and_then(|x| direct_target(x, base)) == Some(k)) {
            #[cfg(feature = "wasm-float")]
            if ent.fp_locals && e.inline_access && !e.frames && !cfg!(armuser_shared_memory) {
                let mask = super::fp::accumulators(page, k, base, is);
                if mask != 0 {
                    if !ent.rows {
                        *e.b.get_mut(self.vector_count)? = u8::try_from(VL + 4 - VX + 1).ok()?;
                    }
                    e.begin_accumulators(mask);
                }
            }
            e.block(LOOP);
            self.loop_head = Some(k);
        } else {
            *e.lvl.get_mut(k)? = 0;
        }
        self.live = true;
        self.previous = None;
        e.g_ok = false;

        Some(())
    }
    fn span(&mut self, e: &mut E, (page, ent): (Page<'p, Insn>, &Entries), (k, x): (usize, &Insn)) -> Option<usize> {
        let is = |k| ent.has(k);
        if let Some(n) = mem::span(e, page, (k, x), is) {
            return Some(n);
        }
        if e.acc == 0 && (self.loop_head.is_some_and(|head| int::loop_branch(e, page, (head, k), x)) || int::flag_pair(e, page, k, x)) {
            return Some(2);
        }
        #[cfg(feature = "wasm-float")]
        if x.op == Op::VFPARITH {
            let n = self.rows.emit(e, (x, k), (page, is));
            if n >= 2 {
                return Some(n);
            }
        }
        None
    }
    fn instruction(&mut self, e: &mut E, page: Page<'p, Insn>, (i, pc, x): (u32, u64, &'p Insn)) -> Option<()> {
        let inline = if x.op == Op::FMADD {
            let start = e.n;
            let emitted = self.madd_budget != 0 && float(e, x, i, pc);
            self.madd_budget = self.madd_budget.saturating_sub(e.n - start);
            emitted
        } else {
            int::insn(e, x, (i, pc), (page, self.previous)) || mem::insn(e, x, i) || float(e, x, i, pc)
        };
        if e.acc != 0 && x.op == Op::BCOND {
            // Only this back edge may skip the reload. Close its label with the cached locals
            // so every later branch to the head goes through the dispatcher and reloads them.
            e.flush_accumulators();
            e.acc = 0;
            e.end();
            *e.lvl.get_mut(self.loop_head.take()?)? = 0;
        }
        self.previous = Some(x);

        if inline {
            self.live = !transfer(x.op);
        } else if interp_exit(x.op) {
            e.exit_to_interp(i);
            self.live = false;
        } else {
            e.helper(i, pc);
            // msr (sys.rs, sysreg_write) is the one instruction that writes the FPCR or clears FPSR.IXC; the others only add flags
            // (state.rs, fp_done).
            if x.op == Op::INT_MISC {
                e.g_ok = false;
            }
        }
        Some(())
    }
}
