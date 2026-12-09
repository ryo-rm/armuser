// The module of a page: its sections, the functions every page's module shares, and the assembly of the page's function.

use super::emit::{BS, CTX, E, INTERP, K, LEAVE, PTR, PTR_SHIFT, ST, START, VL, VX, WIDE};
use super::key::key;
use super::stats::{COMPILED, NO_SLOT, OVER_BUDGET, REFUSED};
use super::{int, mem, MISS};
use super::{JitCtx, Worker};
use crate::decode::{Insn, Op};
use crate::engine::{slots_give, slots_take, Block, Page};
use crate::state::*;
use crate::vmem::Mem;
use core::sync::atomic::Ordering::Relaxed;

const HEAD: [u8; 8] = [0, 0x61, 0x73, 0x6d, 1, 0, 0, 0];
// type 0 (i32 i32 i32) -> i32, type 1 (i32 i32 i32 i64) -> i32, type 2 (i32 i32 i64 i32) -> i32, type 3 (i32 i32 i32 i32) -> i32;
// imports env.step (type 1), env.mem and env.tab, the function table of the instance; LINK (type 2), STOP (type 3), SLOW, READ and
// WRITE (type 2), then the page's function (type 0), exported as "f". A bundle of code compiled ahead of time keeps LINK, STOP, SLOW, READ
// and WRITE once.
#[cfg_attr(armuser_shared_memory, allow(dead_code))]
const SECTIONS32: [u8; 87] = [
    1, 32, 4, 0x60, 3, 0x7f, 0x7f, 0x7f, 1, 0x7f, 0x60, 4, 0x7f, 0x7f, 0x7f, 0x7e, 1, 0x7f, 0x60, 4, 0x7f, 0x7f, 0x7e, 0x7f, 1, 0x7f, //
    0x60, 4, 0x7f, 0x7f, 0x7f, 0x7f, 1, 0x7f, //
    2, 35, 3, 3, b'e', b'n', b'v', 4, b's', b't', b'e', b'p', 0, 1, 3, b'e', b'n', b'v', 3, b'm', b'e', b'm', 2, 0, 0, //
    3, b'e', b'n', b'v', 3, b't', b'a', b'b', 1, 0x70, 0, 0, //
    3, 7, 6, 2, 3, 2, 2, 2, 0, //
    7, 5, 1, 1, b'f', 0, 6,
];
// On memory64 st and ctx are i64, env.mem is a memory64 and env.tab a table indexed by i64 (limits flag 4), and SLOW, READ and WRITE, which
// return a host address, have a type of their own: type 4 (i64 i64 i64 i32) -> i64.
#[cfg_attr(armuser_shared_memory, allow(dead_code))]
const SECTIONS64: [u8; 95] = [
    1, 40, 5, 0x60, 3, 0x7e, 0x7e, 0x7f, 1, 0x7f, 0x60, 4, 0x7e, 0x7e, 0x7f, 0x7e, 1, 0x7f, 0x60, 4, 0x7e, 0x7e, 0x7e, 0x7f, 1, 0x7f, //
    0x60, 4, 0x7e, 0x7e, 0x7f, 0x7f, 1, 0x7f, 0x60, 4, 0x7e, 0x7e, 0x7e, 0x7f, 1, 0x7e, //
    2, 35, 3, 3, b'e', b'n', b'v', 4, b's', b't', b'e', b'p', 0, 1, 3, b'e', b'n', b'v', 3, b'm', b'e', b'm', 2, 4, 0, //
    3, b'e', b'n', b'v', 3, b't', b'a', b'b', 1, 0x70, 4, 0, //
    3, 7, 6, 2, 3, 4, 4, 4, 0, //
    7, 5, 1, 1, b'f', 0, 6,
];
// With shared memory env.mem is a shared memory, which an import names as one, with a maximum at or above that of the memory: 65536 pages,
// the most a wasm32 memory has, and on memory64 262144 pages (16 GiB), the most Emscripten gives one and the most V8 lets a module name.
#[cfg(armuser_shared_memory)]
const SECTIONS32_SHARED: [u8; 90] = [
    1, 32, 4, 0x60, 3, 0x7f, 0x7f, 0x7f, 1, 0x7f, 0x60, 4, 0x7f, 0x7f, 0x7f, 0x7e, 1, 0x7f, 0x60, 4, 0x7f, 0x7f, 0x7e, 0x7f, 1, 0x7f, //
    0x60, 4, 0x7f, 0x7f, 0x7f, 0x7f, 1, 0x7f, //
    2, 38, 3, 3, b'e', b'n', b'v', 4, b's', b't', b'e', b'p', 0, 1, 3, b'e', b'n', b'v', 3, b'm', b'e', b'm', 2, 3, 0, 0x80, 0x80, 4, //
    3, b'e', b'n', b'v', 3, b't', b'a', b'b', 1, 0x70, 0, 0, //
    3, 7, 6, 2, 3, 2, 2, 2, 0, //
    7, 5, 1, 1, b'f', 0, 6,
];
#[cfg(armuser_shared_memory)]
const SECTIONS64_SHARED: [u8; 98] = [
    1, 40, 5, 0x60, 3, 0x7e, 0x7e, 0x7f, 1, 0x7f, 0x60, 4, 0x7e, 0x7e, 0x7f, 0x7e, 1, 0x7f, 0x60, 4, 0x7e, 0x7e, 0x7e, 0x7f, 1, 0x7f, //
    0x60, 4, 0x7e, 0x7e, 0x7f, 0x7f, 1, 0x7f, 0x60, 4, 0x7e, 0x7e, 0x7e, 0x7f, 1, 0x7e, //
    2, 38, 3, 3, b'e', b'n', b'v', 4, b's', b't', b'e', b'p', 0, 1, 3, b'e', b'n', b'v', 3, b'm', b'e', b'm', 2, 7, 0, 0x80, 0x80, 0x10, //
    3, b'e', b'n', b'v', 3, b't', b'a', b'b', 1, 0x70, 4, 0, //
    3, 7, 6, 2, 3, 4, 4, 4, 0, //
    7, 5, 1, 1, b'f', 0, 6,
];
#[cfg(not(armuser_shared_memory))]
const SECTIONS: &[u8] = if WIDE { &SECTIONS64 } else { &SECTIONS32 };
#[cfg(armuser_shared_memory)]
const SECTIONS: &[u8] = if WIDE { &SECTIONS64_SHARED } else { &SECTIONS32_SHARED };

impl E<'_> {
    // The body of LINK (st, ctx, a, n): count n instructions, then leave for the target a, on in the compiled code of the target's page when
    // the budget and the attention word allow, a is aligned, the target's page has compiled code, and the page is found without a call: in
    // its slot of the direct region, or, on the page map, in the table of the pages compiled code may continue in (vmem.rs, JitCode); else
    // back to the run loop. A word that is not an entry there returns MISS from that page's code.
    // On the page map the lookup costs the loads of dlo, nslots and the table's address from the context, of the entry's page number and
    // page, of jit_off and of the page's table index, and the store of the page into the context: no call and no lock.
    fn link_body(&mut self) {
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
        self.add_used(|e| e.get(N));
        self.must_stop();
        self.block(0x04);
        self.pc_local(A);
        self.ret(LEAVE);
        self.end();
        self.get(A);
        self.i64c(3);
        self.op(0x83);
        self.op(0x50);
        self.block(0x04);
        // HA = the page: B = A - dlo, a slot when B / PAGE < nslots
        self.get(A);
        self.get(CTX);
        self.mem(0x29, ctx!(dlo));
        self.op(0x7d);
        self.tee(B);
        self.i64c(12);
        self.op(0x88);
        self.get(CTX);
        self.mem(0x28, ctx!(nslots));
        self.op(0xad);
        self.op(0x54); // i64.lt_u
        self.if_ptr();
        self.get(CTX);
        self.pload(ctx!(slots));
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
        self.get(CTX);
        self.mem(0x28, ctx!(jit_off));
        self.ptr_of_i32();
        self.padd();
        self.mem(0x28, 0);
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
        self.i64c(2);
        self.op(0x88);
        self.op(0xa7);
        self.i32c(PAGE_WORDS as i64 - 1);
        self.op(0x71);
        self.get(F);
        self.ptr_of_i32();
        self.byte(0x13); // return_call_indirect type 0, table 0
        self.u(0);
        self.u(0);
        self.end();
        self.end();
        self.end();
        self.pc_local(A);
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
    fn slow_body(&mut self) {
        const S: u32 = 0;
        const C: u32 = 1;
        const A: u32 = 2;
        const P: u32 = 3;
        const B: u32 = 4;
        const HA: u32 = 5;
        // The locals B (i64) and HA (a pointer).
        if WIDE {
            for x in [1, 2, 0x7e] {
                self.byte(x);
            }
        } else {
            for x in [2, 1, 0x7e, 1, 0x7f] {
                self.byte(x);
            }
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
        self.op(0x72);
        // the pointer of page B / PAGE in the table; for a store, its clean bit
        self.get(C);
        self.pload(ctx!(ftable));
        self.get(B);
        self.i64c(12);
        self.op(0x88);
        self.ptr_of_i64();
        self.pconst(PTR_SHIFT);
        self.pshl();
        self.padd();
        self.pconst(0);
        self.get(B);
        self.get(C);
        self.mem(0x29, ctx!(fsize));
        self.op(0x54); // i64.lt_u: the load only inside the table
        self.op(0x1b); // select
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
        self.op(0x72);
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
}

// One instruction. False: not compiled here, the helper runs it.
fn insn(e: &mut E, x: &Insn, i: u32, pc: u64, base: u64) -> bool {
    int::insn(e, x, i, pc, base) || mem::insn(e, x, i) || float(e, x, i, pc)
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
    super::fp::vfp_form(x).is_some() || x.op == Op::FARITH
}
#[cfg(not(feature = "wasm-float"))]
fn float_locals(_: &Insn) -> bool {
    false
}

// The words of the page that can be entered from outside it or by an indirect branch, as a bit set: the first word, the word after an
// instruction that does not fall through (an unconditional branch, the return address after BL and BLR, a word after an instruction that ends
// the run or may drop the cursor), the targets of direct branches in the page, and the words the run loop asked for (want). The word after a
// conditional branch is reached by falling through.
fn entries(page: Page<'_>, base: u64, w: Worker) -> [u32; PAGE_WORDS / 32] {
    let (_, _, want) = page.jit(w);
    let mut ent = [0u32; PAGE_WORDS / 32];
    for (d, w) in ent.iter_mut().zip(want.iter()) {
        *d = w.load(Relaxed);
    }
    let mut set = |k: usize| {
        if let Some(w) = ent.get_mut(k / 32) {
            *w |= 1 << (k % 32);
        }
    };
    set(0);
    for k in 0..PAGE_WORDS {
        let Some(x) = page.load(k).insn() else { continue };
        match x.op {
            Op::B | Op::BL | Op::BCOND | Op::CBZ | Op::TBZ => {
                let d = (x.imm as u64).wrapping_sub(base);
                if d < PAGE && d & 3 == 0 {
                    set((d >> 2) as usize);
                }
                if x.op == Op::B || x.op == Op::BL {
                    set(k + 1);
                }
            }
            Op::BR | Op::BLR | Op::RET | Op::SVC | Op::BRK | Op::ICIVAU | Op::DCCVAU => set(k + 1),
            _ => {}
        }
    }
    ent
}

// The module of the page, which the host instantiates into a slot the core names (jit.h, armu_jit_load): the slot and the emitted bytes,
// or None when the page cannot be compiled, the host refuses it, or it would take the engine's compiled code past max_code_bytes, counting
// the bytes of the code it replaces (replacing) as gone. While recording, the host also gets the module with the page's key.
pub(super) fn compile_page(m: &mut Mem, page: Page<'_>, base: u64, replacing: u32, w: Worker) -> Option<(u32, u32)> {
    let e = m.engine();
    let j = &e.jit;
    let made = (|| {
        let mut words = [0u32; PAGE_WORDS];
        let keyed = crate::memory::fill_whole(e, page, base, &mut words)?;
        let ent = entries(page, base, w);
        let mut buf = Block::<u8>::zeroed(512 * 1024)?;
        let frames = m.frame_view().1 != 0;
        let n = emit(&mut buf[..], page, base, &ent, &words, frames)?;
        Some((buf, n, keyed, words, frames))
    })();
    let Some((buf, n, keyed, words, frames)) = made else {
        // With shared memory a store on another worker may retire the page meanwhile: then nothing refused it, and the page went.
        #[cfg(armuser_shared_memory)]
        if !crate::memory::holds(e, page, base) {
            return None;
        }
        j.bump(REFUSED, 1);
        return None;
    };
    let code = buf.get(..n)?;
    #[cfg(not(armuser_shared_memory))]
    {
        let max = j.max_code_bytes.load(Relaxed);
        if max != 0 && j.code_bytes.load(Relaxed).saturating_sub(replacing as u64).saturating_add(n as u64) > max {
            j.bump(OVER_BUDGET, 1);
            return None;
        }
    }
    // With shared memory the bytes are counted with the test, before the slot is taken, so that workers that compile at once do not pass
    // max_code_bytes together.
    #[cfg(armuser_shared_memory)]
    if !j.reserve(n as u64, replacing as u64) {
        j.bump(OVER_BUDGET, 1);
        return None;
    }
    // A test widens the time from the test against the limit to the load (api.rs, armu_test_jit_pause).
    #[cfg(all(armuser_test_entries, armuser_shared_memory))]
    super::test_pause();
    let Some(slot) = slots_take(1, w) else {
        #[cfg(armuser_shared_memory)]
        j.unreserve(n as u64);
        j.bump(NO_SLOT, 1);
        return None;
    };
    if !crate::api::jit_load(e, slot, 1, code, 0) {
        slots_give(slot, 1);
        #[cfg(armuser_shared_memory)]
        j.unreserve(n as u64);
        j.bump(REFUSED, 1);
        return None;
    }
    j.hold(n as u64);
    j.bump(COMPILED, 1);
    if j.record.load(Relaxed) && keyed {
        let (k0, k1) = key(&words, e.features_off(), frames);
        crate::api::jit_recorded(e, k0, k1, base, code, &words);
    }
    Some((slot, n as u32))
}

// The module of the page into b: its size.
fn emit(b: &mut [u8], page: Page<'_>, base: u64, ent: &[u32; PAGE_WORDS / 32], words: &[u32; PAGE_WORDS], frames: bool) -> Option<usize> {
    let mut e = E { b, n: 0, ok: true, open: 0, lp: 0, lvl: [0; PAGE_WORDS], g_ok: false, base, words, frames };
    for &x in HEAD.iter().chain(SECTIONS.iter()) {
        e.byte(x);
    }
    e.byte(10);
    let sec = e.n;
    e.n += 5;
    e.byte(6);
    let link = e.n;
    e.n += 5;
    e.link_body();
    e.patch5(link, (e.n - link - 5) as u32);
    let stop = e.n;
    e.n += 5;
    e.stop_body();
    e.patch5(stop, (e.n - stop - 5) as u32);
    let slow = e.n;
    e.n += 5;
    e.slow_body();
    e.patch5(slow, (e.n - slow - 5) as u32);
    for write in [false, true] {
        let at = e.n;
        e.n += 5;
        e.access_body(write);
        e.patch5(at, (e.n - at - 5) as u32);
    }
    let body = e.n;
    e.n += 5;
    // The locals of vfp, farith and vldst_il only where they are used: every local is zeroed at each call.
    let fp = (0..PAGE_WORDS).any(|k| page.load(k).insn().is_some_and(|x| float_locals(x) || (x.op == Op::VLDST && x.ra != 0)));
    // START, HA (a pointer) and F, then six i64.
    if WIDE {
        e.byte(if fp { 6 } else { 4 });
        for x in [1, 0x7f, 1, PTR, 1, 0x7f, 6, 0x7e] {
            e.byte(x);
        }
    } else {
        e.byte(if fp { 4 } else { 2 });
        e.byte(3);
        e.byte(0x7f);
        e.byte(6);
        e.byte(0x7e);
    }
    if fp {
        e.byte(2);
        e.byte(0x7f);
        e.byte((VL - VX + 1) as u8);
        e.byte(0x7b);
    }
    e.get(CTX);
    e.mem(0x29, ctx!(base));
    e.set(BS);
    e.get(K);
    e.set(START);
    e.block(0x03);
    e.lp = e.open;
    // A block for each entry, the last outermost, so that the end of an entry's block is where its word's code starts; inside them the
    // block whose end is the arm for a word that is not an entry.
    let is = |k: usize| ent.get(k / 32).is_some_and(|w| w >> (k % 32) & 1 != 0);
    for k in (0..PAGE_WORDS).rev() {
        if is(k) {
            e.block(0x02);
            if let Some(l) = e.lvl.get_mut(k) {
                *l = e.open;
            }
        }
    }
    e.block(0x02);
    let last = (0..PAGE_WORDS).rev().find(|&k| is(k)).unwrap_or(0);
    e.get(K);
    e.byte(0x0e);
    e.u(last as u64 + 1);
    let mut rank = 0u64;
    for k in 0..=last {
        if is(k) {
            rank += 1;
            e.u(rank);
        } else {
            e.u(0);
        }
    }
    e.u(0);
    e.end();
    // Not an entry: st.pc = the word, for the interpreter.
    e.get(ST);
    e.get(BS);
    e.get(K);
    e.op(0xad);
    e.i64c(2);
    e.op(0x86);
    e.op(0x7c);
    e.mem(0x37, 256);
    e.ret(MISS);
    // A word that is not an entry and follows one that always leaves or branches is never reached: it has no code.
    let mut live = true;
    for k in 0..PAGE_WORDS {
        if is(k) {
            e.end();
            live = true;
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
        let inline = insn(&mut e, x, i, pc, base);
        if !inline {
            match x.op {
                Op::BAD | Op::SVC | Op::BRK | Op::ICIVAU | Op::DCCVAU => {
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
            live = !matches!(x.op, Op::B | Op::BL | Op::BR | Op::BLR | Op::RET);
        }
    }
    e.get(ST);
    e.get(CTX);
    e.addr(base + PAGE);
    e.since(PAGE_WORDS as u32);
    e.link();
    e.end();
    e.byte(0x00); // unreachable
    e.byte(0x0b);
    if !e.ok || e.open != 0 {
        return None;
    }
    let n = e.n;
    e.patch5(sec, (n - sec - 5) as u32);
    e.patch5(body, (n - body - 5) as u32);
    Some(n)
}
