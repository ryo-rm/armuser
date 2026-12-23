// Memory instruction forms: loads and stores, and the shared functions that find the host address of an access.

use super::emit::{PieceRegion, A, B, CACHE_SLOTS, CTX, E, F, HA, PIECE, PTR_SHIFT, R, READ, SLOW, ST, V, VC, VR, VX, VY, V_OFF, W, WIDE, WRITE};
use super::{JitCtx, CODE_MAP_SIZE};
use crate::classes::{lor_xs_clrbhb as lor, lse};
use crate::decode::{Insn, Op};
use crate::state::*;

pub(super) const LEAF_PROBE: u32 = 1 << 26;

impl E<'_> {
    // The body of READ and of WRITE (st, ctx, a, p), p = i | n << 16 | write << 24 | frames << 25, emitted once in every module
    // (container.rs): the host address of the access of n bytes at a by the instruction at the word i of the running compiled page, in the
    // direct region or in the page of the page map that the run remembers for the access (vmem.rs, Near::at), which is 2 or more. Else, for
    // code compiled for an engine with a frame region (frames), what SLOW returns for it; without, armu_jit_step runs the instruction: 0 when
    // it went on, 1 when the run loop goes on. A store misses a remembered page that may have decoded code (CODE_MAP), whose invalidation
    // (Mem::stored) the helper makes.
    pub(super) fn access_body(&mut self, write: bool, recording: bool, #[cfg(feature = "aarch32")] arm: bool) {
        const S: u32 = 0;
        const C: u32 = 1;
        const A: u32 = 2;
        const P: u32 = 3;
        const B: u32 = 4;
        const N: u32 = 5;
        const HA: u32 = 6;
        // The locals B and N (i64) and HA (a pointer).
        if WIDE {
            for x in [2, 4, 0x7e, 3, 0x7f] {
                self.byte(x);
            }
        } else {
            for x in [2, 2, 0x7e, 5, 0x7f] {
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
        #[cfg(feature = "aarch32")]
        if arm {
            // A single protection byte and a single pair of code filters
            // must cover the entire access, even on a direct hit.
            self.get(A);
            self.i64c(PAGE as i64 - 1);
            self.op(0x83);
            self.i64c(PAGE as i64);
            self.get(N);
            self.op(0x7d);
            self.op(0x56);
            self.block(0x04);
            self.pconst(0);
            self.op(0x0f);
            self.end();
            self.get(A);
            self.i64c(12);
            self.op(0x88);
            self.set(B);
            self.get(C);
            self.pload(ctx!(arm_rights));
            self.tee(HA);
            self.ptr_test();
            self.block(0x04);
            self.get(HA);
            self.get(B);
            self.ptr_of_i64();
            self.padd();
            self.mem(0x2d, 0);
            self.i32c(i64::from(if write { ARMU_PROT_W } else { ARMU_PROT_R }));
            self.op(0x71);
            self.op(0x45);
            self.block(0x04);
            self.pconst(0);
            self.op(0x0f);
            self.end();
            self.end();
            if write {
                self.get(C);
                self.pload(ctx!(mon_ok));
                self.mem(0x2d, 0);
                for delta in [0, -1] {
                    self.get(C);
                    self.pload(ctx!(code_map));
                    self.get(B);
                    self.ptr_of_i64();
                    self.pconst(delta);
                    self.padd();
                    self.pconst(CODE_MAP_SIZE as i64 - 1);
                    self.pand();
                    self.pconst(2);
                    self.pshl();
                    self.padd();
                    self.mem(0x28, 0);
                    self.op(0x72);
                }
                self.block(0x04);
                self.pconst(0);
                self.op(0x0f);
                self.end();
            }
        }
        if self.pieces.is_none() {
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
        }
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
        self.set(HA);
        self.get(A);
        self.i64c(PAGE as i64 - 1);
        self.op(0x83);
        self.i64c(PAGE as i64);
        self.get(N);
        self.op(0x7d);
        self.op(0x56); // gt_u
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
        self.mem(0x29, 0);
        self.get(B);
        self.op(0x51);
        self.block(0x04);
        self.get(HA);
        self.pload(8);
        self.get(A);
        self.ptr_of_i64();
        self.pconst(PAGE as i64 - 1);
        self.pand();
        self.padd();
        self.byte(0x0f);
        self.end();
        if !cfg!(armuser_shared_memory) {
            self.mapped_address(write);
        }
        self.end();
        if !cfg!(armuser_shared_memory) && !recording {
            self.get(P);
            self.i32c(LEAF_PROBE as i64);
            self.op(0x71);
            self.block(0x04);
            self.pconst(1);
            self.byte(0x0f);
            self.end();
        }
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
        #[cfg(feature = "aarch32")]
        if arm {
            // The caller knows the instruction bytes and Thumb width.
            self.pconst(0);
            self.byte(0x0b);
            return;
        }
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
    fn mapped_address(&mut self, write: bool) {
        use crate::memory::Extent;
        const C: u32 = 1;
        const ADDR: u32 = 2;
        const PAGE_NUM: u32 = 4;
        const ENTRY: u32 = 6;
        const EXT: u32 = 7;
        const LO: u32 = 8;
        const HI: u32 = 9;
        const MID: u32 = 10;
        let last = if write { ctx!(write_extent) } else { ctx!(read_extent) };
        let lo = core::mem::offset_of!(Extent, lo) as u32;
        let end = core::mem::offset_of!(Extent, last) as u32;
        self.get(ADDR);
        self.i64c(1 << 55);
        self.op(0x5a); // ge_u
        self.byte(0x0d);
        self.u(0);
        self.block(0x02);
        self.get(C);
        self.pload(last);
        self.tee(EXT);
        self.ptr_test();
        self.block(0x04);
        self.get(ADDR);
        self.get(EXT);
        self.mem(0x29, lo);
        self.op(0x5a);
        self.get(ADDR);
        self.get(EXT);
        self.mem(0x29, end);
        self.op(0x58);
        self.op(0x71);
        self.byte(0x0d);
        self.u(1);
        self.end();
        self.get(C);
        self.mem(0x28, ctx!(nextents));
        self.set(HI);
        self.block(0x03);
        self.get(LO);
        self.get(HI);
        self.op(0x4f);
        self.byte(0x0d);
        self.u(2);
        self.get(HI);
        self.get(LO);
        self.op(0x6b);
        self.i32c(1);
        self.op(0x76);
        self.get(LO);
        self.op(0x6a);
        self.tee(MID);
        self.ptr_of_i32();
        self.pconst(core::mem::size_of::<Extent>() as i64);
        self.op(if WIDE { 0x7e } else { 0x6c });
        self.get(C);
        self.pload(ctx!(extents));
        self.padd();
        self.tee(EXT);
        self.mem(0x29, lo);
        self.get(ADDR);
        self.op(0x56);
        self.block(0x04);
        self.get(MID);
        self.set(HI);
        self.byte(0x05);
        self.get(EXT);
        self.mem(0x29, end);
        self.get(ADDR);
        self.op(0x5a);
        self.byte(0x0d);
        self.u(2);
        self.get(MID);
        self.i32c(1);
        self.op(0x6a);
        self.set(LO);
        self.end();
        self.byte(0x0c);
        self.u(0);
        self.end();
        self.end();
        self.get(EXT);
        self.mem(0x28, core::mem::offset_of!(Extent, prot) as u32);
        self.i32c(i64::from(if write { ARMU_PROT_W } else { ARMU_PROT_R }));
        self.op(0x71);
        self.block(0x04);
        self.get(C);
        self.get(EXT);
        self.pstore(last);
        self.get(ENTRY);
        self.get(PAGE_NUM);
        self.mem(0x37, 0);
        self.get(ENTRY);
        self.get(EXT);
        self.pload(core::mem::offset_of!(Extent, host) as u32 + crate::vmem::Span::POINTER_OFFSET);
        self.get(ADDR);
        self.i64c(-(PAGE as i64));
        self.op(0x83);
        self.get(EXT);
        self.mem(0x29, lo);
        self.op(0x7d);
        self.ptr_of_i64();
        self.padd();
        self.tee(EXT);
        self.pstore(8);
        self.get(EXT);
        self.get(ADDR);
        self.ptr_of_i64();
        self.pconst(PAGE as i64 - 1);
        self.pand();
        self.padd();
        self.byte(0x0f);
        self.end();
    }
    fn address(&mut self, x: &Insn) {
        if x.op == Op::LDLIT {
            self.addr(x.imm as u64);
            return;
        }
        self.xs(x.rn);
        if matches!(x.op, Op::VLDST | Op::VLDSTS) || x.c == 2 {
            return;
        }
        if x.c == 3 {
            self.xz(x.rm);
            self.extend(x.ra, if x.sf != 0 { u32::from(x.a) } else { 0 });
            self.op(0x7c);
        } else if x.imm != 0 {
            self.i64c(x.imm);
            self.op(0x7c);
        }
    }
    fn writeback(&mut self, x: &Insn) {
        match x.c {
            1 => self.put_xs(x.rn, A),
            2 => {
                self.get(ST);
                self.get(A);
                self.i64c(x.imm);
                self.op(0x7c);
                self.mem(0x37, 8 * u32::from(x.rn & 31));
            }
            _ => {}
        }
    }
    fn piece_address(&mut self, region: PieceRegion, n: u32) {
        self.get(A);
        self.i64c(region.lo as i64);
        self.op(0x7d);
        self.tee(B);
        if region.size.is_power_of_two() {
            self.i64c((!(region.size - 1) | (PIECE - 1)) as i64);
        } else {
            self.i64c(region.size as i64);
            self.op(0x5a); // i64.ge_u
            self.byte(0x0d);
            self.u(0);
            self.get(B);
            self.i64c((PIECE - 1) as i64);
        }
        self.op(0x83);
        self.i64c((PIECE - u64::from(n)) as i64);
        self.op(0x56); // i64.gt_u
        self.byte(0x0d);
        self.u(0);
        self.get(B);
        self.i64c(16);
        self.op(0x88);
        self.ptr_of_i64();
        self.pconst(4 + PTR_SHIFT);
        self.pshl();
        if WIDE {
            self.pconst(region.table as i64);
            self.padd();
            self.pload(0);
        } else {
            self.pload(region.table as u32);
        }
        self.tee(HA);
        self.ptr_test();
        self.op(0x45);
        self.byte(0x0d);
        self.u(0);
        self.get(HA);
        self.get(A);
        self.ptr_of_i64();
        self.pconst((PIECE - 1) as i64);
        self.pand();
        self.padd();
    }
    fn frame_address(&mut self, n: u32, write: bool) {
        self.get(A);
        self.get(CTX);
        self.mem(0x29, ctx!(flo));
        self.op(0x7d);
        self.tee(B);
        self.get(CTX);
        self.mem(0x29, ctx!(fsize));
        self.op(0x5a); // i64.ge_u
        if n != 1 {
            self.get(A);
            self.op(0xa7);
            self.i32c(PAGE as i64 - 1);
            self.op(0x71);
            self.i32c(PAGE as i64 - i64::from(n));
            self.op(0x4b); // i32.gt_u
            self.op(0x72);
        }
        self.byte(0x0d);
        self.u(0);
        self.get(CTX);
        self.pload(ctx!(ftable));
        self.get(B);
        self.i64c(12);
        self.op(0x88);
        self.ptr_of_i64();
        self.pconst(PTR_SHIFT);
        self.pshl();
        self.padd();
        self.pload(0);
        if write {
            self.tee(HA);
            self.get(CTX);
            self.pload(ctx!(fclean));
            self.pand();
            self.ptr_test();
            self.byte(0x0d);
            self.u(0);
            self.get(HA);
        } else {
            self.get(CTX);
            self.pload(ctx!(fclean));
            self.pconst(-1);
            self.op(if WIDE { 0x85 } else { 0x73 });
            self.pand();
        }
        self.tee(HA);
        self.ptr_test();
        self.op(0x45);
        self.byte(0x0d);
        self.u(0);
        self.get(HA);
        self.get(A);
        self.ptr_of_i64();
        self.pconst(PAGE as i64 - 1);
        self.pand();
        self.padd();
    }
    fn cached_piece(&mut self, x: &Insn, region: PieceRegion, n: u32) {
        let slot = 2 * (u64::from(self.operand_site) % CACHE_SLOTS);
        let stack = x.rn == 31 && x.op != Op::LDLIT;
        self.operand_site += u32::from(!stack);
        self.get(A);
        if stack {
            self.i64c(region.seed as i64);
        } else {
            self.byte(0x23);
            self.u(slot);
        }
        self.op(0x7d);
        self.i64c((PIECE - u64::from(n)) as i64);
        self.op(0x58);
        self.block(0x04);
        self.get(A);
        self.ptr_of_i64();
        if stack {
            self.pconst(region.bias as i64);
        } else {
            self.byte(0x23);
            self.u(slot + 1);
        }
        self.padd();
        self.set(HA);
        self.byte(0x0c);
        self.u(2);
        self.end();
        self.piece_address(region, n);
        self.set(HA);
        if !stack {
            self.get(A);
            self.i64c(-(PIECE as i64));
            self.op(0x83);
            self.byte(0x24);
            self.u(slot);
            self.get(HA);
            self.get(A);
            self.ptr_of_i64();
            self.op(if WIDE { 0x7d } else { 0x6b });
            self.byte(0x24);
            self.u(slot + 1);
        }
    }
    fn span_address(&mut self, x: &Insn, n: u32, write: bool, i: u32) {
        let stack = x.rn == 31 && x.op != Op::LDLIT;
        let slot = if stack { 0 } else { 1 + self.operand_site % 63 };
        let disp = slot * core::mem::size_of::<super::OperandSpan>() as u32;
        self.get(A);
        self.get(self.span_local);
        self.mem(0x29, disp);
        self.op(0x7d);
        self.get(self.span_local);
        self.mem(0x35, disp + 8);
        self.op(0x54);
        self.block(0x04);
        self.get(self.span_local);
        self.pload(disp + core::mem::offset_of!(super::OperandSpan, bias) as u32);
        self.get(A);
        self.ptr_of_i64();
        self.padd();
        self.set(HA);
        self.byte(0x0c);
        self.u(1);
        self.end();
        self.get(A);
        self.get(CTX);
        self.mem(0x29, ctx!(frame_end));
        self.op(0x5a);
        self.if_ptr();
        self.get(ST);
        self.get(CTX);
        self.get(A);
        self.i32c(i64::from(i | (n << 16) | (u32::from(write) << 24)));
        self.byte(0x10);
        self.u(if write { WRITE } else { READ } as u64);
        self.byte(0x05);
        self.get(ST);
        self.get(CTX);
        self.get(A);
        self.i32c(i64::from(super::PROBE | (slot << 26) | i | (n << 16) | (u32::from(write) << 24)));
        self.byte(0x10);
        self.u(SLOW as u64);
        self.end();
        self.operand_site += u32::from(!stack);
    }
    fn access(&mut self, x: &Insn, n: u32, write: bool, i: u32) {
        self.block(0x02);
        self.address(x);
        let inline_frames = self.inline_access && self.frames && !cfg!(armuser_shared_memory);
        if inline_frames {
            self.set(A);
            self.block(0x02);
            if self.portable {
                self.span_address(x, n, write, i);
            } else {
                self.block(0x02);
                if let Some(region) = self.pieces {
                    self.cached_piece(x, region, n);
                } else {
                    self.frame_address(n, write);
                    self.set(HA);
                }
                self.byte(0x0c);
                self.u(1);
                self.end();
            }
        } else if self.inline_access {
            self.tee(A);
            self.get(CTX);
            self.mem(0x29, ctx!(dlo));
            self.op(0x7d);
            self.tee(B);
            self.get(CTX);
            self.mem(0x29, ctx!(dsize));
            self.i64c(i64::from(n));
            self.op(0x7d);
            self.op(0x58); // i64.le_u
            self.get(CTX);
            self.mem(0x28, if write { ctx!(wr_ok) } else { ctx!(rd_ok) });
            self.op(0x71);
            self.if_ptr();
            self.get(CTX);
            self.pload(ctx!(host));
            self.get(B);
            self.ptr_of_i64();
            self.padd();
            self.byte(0x05); // else: miss
        } else {
            self.set(A);
        }
        if !inline_frames || !self.portable {
            self.get(ST);
            self.get(CTX);
            self.get(A);
            self.i32c(i as i64 | (n as i64 | if write { 1 << 8 } else { 0 } | if self.frames { 1 << 9 } else { 0 }) << 16);
            self.byte(0x10);
            self.u(if write { WRITE } else { READ } as u64);
            if self.inline_access && !inline_frames {
                self.end();
            }
        }
        self.tee(HA);
        self.pconst(2);
        self.op(if WIDE { 0x54 } else { 0x49 }); // lt_u: the instruction ran in armu_jit_step
        self.block(0x04);
        self.get(HA);
        self.op(if WIDE { 0x50 } else { 0x45 }); // eqz
        self.byte(0x0d);
        self.u(if inline_frames { 2 } else { 1 });
        if i == LEAF_PROBE {
            self.byte(0x0c);
            self.u(if inline_frames { 3 } else { 2 });
        } else {
            self.exit_to_interp(i);
        }
        self.end();
        if inline_frames {
            self.end();
        }
    }
    fn atomic(&mut self, base: u8, size: usize) {
        self.byte(0xfe);
        self.byte(base + [3, 4, 5, 0][size]);
        self.byte(size as u8);
        self.byte(0);
    }

    fn exclusive(&mut self, x: &Insn, i: u32) {
        let size = usize::from(x.a & 3);
        let n = 1 << size;
        let load = if x.op == Op::LOR_XS_CLRBHB { x.b == lor::LOAD } else { x.op != Op::LSE && x.b & 1 != 0 };
        let monitored = x.op == Op::EXCL && x.b & 2 != 0;
        if x.op == Op::LSE {
            // Both permissions are required, including for a failing compare.
            // A miss executes the entire instruction and skips both accesses.
            self.access(x, n, false, i);
        }
        self.access(x, n, !load, i);
        if n > 1 {
            self.get(A);
            self.ptr_of_i64();
            self.get(HA);
            self.op(if WIDE { 0x84 } else { 0x72 });
            self.pconst(i64::from(n - 1));
            self.pand();
            self.ptr_test();
            self.block(0x04);
            self.helper(i, self.base + 4 * u64::from(i));
            self.byte(0x0c);
            self.u(1);
            self.end();
        }
        let ld = [0x31, 0x33, 0x35, 0x29][size];
        let store = [0x3c, 0x3d, 0x3e, 0x37][size];
        let shared = cfg!(armuser_shared_memory);
        if x.op == Op::LSE {
            self.rmw(x, size, ld, store);
            self.end();
        } else if load {
            self.get(HA);
            if shared {
                self.atomic(0x11, size);
            } else {
                self.mem(ld, 0);
            }
            self.set(V);
            self.put_xz(x.rd, V);
            if monitored {
                for (field, value) in [(ctx!(mon_addr), A), (ctx!(mon_val), V)] {
                    self.get(CTX);
                    self.pload(field);
                    self.get(value);
                    self.mem(0x37, 0);
                }
                self.get(CTX);
                self.pload(ctx!(mon_ok));
                self.i32c(1);
                self.mem(0x3a, 0);
            }
        } else if monitored {
            self.get(CTX);
            self.pload(ctx!(mon_ok));
            self.mem(0x2d, 0);
            self.get(CTX);
            self.pload(ctx!(mon_addr));
            self.mem(0x29, 0);
            self.get(A);
            self.op(0x51);
            self.op(0x71);
            self.tee(F);
            self.block(0x04);
            self.get(CTX);
            self.pload(ctx!(mon_val));
            self.mem(ld, 0);
            self.set(W);
            self.get(HA);
            if shared {
                self.get(W);
                self.xz(x.rd);
                self.atomic(0x49, size);
            } else {
                self.mem(ld, 0);
            }
            self.get(W);
            self.op(0x51);
            self.set(F);
            if !shared {
                self.get(F);
                self.block(0x04);
                self.get(HA);
                self.xz(x.rd);
                self.mem(store, 0);
                self.end();
            }
            self.end();
            self.get(CTX);
            self.pload(ctx!(mon_ok));
            self.i32c(0);
            self.mem(0x3a, 0);
            self.get(F);
            self.op(0x45);
            self.op(0xad);
            self.set(V);
            self.put_xz(x.rm, V);
        } else {
            self.get(HA);
            self.xz(x.rd);
            if shared {
                self.atomic(0x18, size);
            } else {
                self.mem(store, 0);
            }
        }
        self.end();
    }

    fn rmw(&mut self, x: &Insn, size: usize, ld: u8, store: u8) {
        let shared = cfg!(armuser_shared_memory);
        let mask = u64::MAX >> (64 - (8 << size));
        let minmax = (4..=7).contains(&x.b);
        let cas = x.b == lse::CAS;
        self.xz(x.rm);
        if size != 3 {
            self.i64c(mask as i64);
            self.op(0x83);
        }
        if x.b == 1 {
            self.i64c(-1);
            self.op(0x85);
        }
        self.set(W);
        self.get(HA);
        if shared && !minmax {
            self.get(W);
            if cas {
                self.xz(x.rd);
            }
            self.atomic(
                match x.b {
                    0 => 0x1f,
                    1 => 0x2d,
                    2 => 0x3b,
                    3 => 0x34,
                    lse::SWP => 0x42,
                    _ => 0x49,
                },
                size,
            );
            self.set(V);
        } else {
            // Wasm lacks atomic min/max. Retry against the value returned by cmpxchg.
            if shared {
                self.atomic(0x11, size);
            } else {
                self.mem(ld, 0);
            }
            self.set(V);
            if shared {
                self.block(0x03);
                self.get(V);
                self.set(R);
            }
            if cas {
                self.get(V);
                self.get(W);
                self.op(0x51);
                self.block(0x04);
            }
            self.get(HA);
            if shared {
                self.get(V);
            }
            match x.b {
                lse::CAS => self.xz(x.rd),
                lse::SWP => self.get(W),
                0..=3 => {
                    self.get(V);
                    self.get(W);
                    self.op([0x7c, 0x83, 0x85, 0x84][x.b as usize]);
                }
                _ => {
                    self.get(V);
                    self.get(W);
                    for reg in [V, W] {
                        self.get(reg);
                        if x.b < 6 {
                            self.i64c((mask ^ (mask >> 1)) as i64);
                            self.op(0x85);
                        }
                    }
                    self.op(if x.b & 1 == 0 { 0x56 } else { 0x54 });
                    self.op(0x1b);
                }
            }
            if shared {
                self.atomic(0x49, size);
                self.tee(V);
                self.get(R);
                self.op(0x52);
                self.byte(0x0d);
                self.u(0);
                self.end();
            } else {
                self.mem(store, 0);
                if cas {
                    self.end();
                }
            }
        }
        self.put_xz(if cas { x.rm } else { x.rd }, V);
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
    e.access(x, total as u32, !load, i);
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
}

fn structure(e: &mut E, x: &Insn, i: u32) {
    if x.op == Op::VLDST && x.ra != 0 {
        vldst_il(e, x, i);
    } else {
        let single = x.op == Op::VLDSTS;
        let size = u32::from(x.b & 3);
        let bytes = if single {
            1 << size
        } else if x.c == 0 {
            8
        } else {
            16
        };
        e.access(x, bytes * u32::from(x.a), x.sf == 0, i);
        for r in 0..x.a {
            let at = V_OFF + 16 * u32::from(x.rd.wrapping_add(r) & 31);
            let off = bytes * u32::from(r);
            e.get(if x.sf != 0 { ST } else { HA });
            e.get(if x.sf != 0 { HA } else { ST });
            if !single {
                if x.sf != 0 {
                    e.vmem(if bytes == 16 { 0 } else { 0x5d }, off);
                    e.vmem(0x0b, at);
                } else {
                    e.vmem(0, at);
                    if bytes == 16 {
                        e.vmem(0x0b, off);
                    } else {
                        e.vmem(0x5b, off);
                        e.byte(0);
                    }
                }
            } else if x.ra != 0 {
                e.vmem(7 + size, off); // load_splat
                if x.c == 0 {
                    e.vconst(u64::MAX, 0);
                    e.simd(0x4e);
                }
                e.vmem(0x0b, at);
            } else {
                let lane = at + bytes * (x.imm as u32 & (15 >> size));
                let (src, dst) = if x.sf != 0 { (off, lane) } else { (lane, off) };
                e.mem([0x31, 0x33, 0x35, 0x29][size as usize], src);
                e.mem([0x3c, 0x3d, 0x3e, 0x37][size as usize], dst);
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
        Op::CLREX => {
            e.get(CTX);
            e.pload(ctx!(mon_ok));
            e.i32c(0);
            e.mem(0x3a, 0);
        }
        Op::EXCL => e.exclusive(x, i),
        Op::RCPC if x.b <= 1 => e.exclusive(x, i),
        Op::LSE if x.b != lse::CASP => e.exclusive(x, i),
        Op::LOR_XS_CLRBHB if matches!(x.b, lor::LOAD | lor::STORE) => e.exclusive(x, i),
        Op::LOR_XS_CLRBHB if x.b == lor::NOP => {}
        Op::FENCE | Op::LOR_XS_CLRBHB => {
            if cfg!(armuser_shared_memory) {
                e.byte(0xfe);
                e.byte(3);
                e.byte(0);
            }
        }
        Op::LDLIT => {
            let signed = x.b & 4 != 0;
            let n = if signed { 4 } else { 1 << x.a };
            e.access(x, n, false, i);
            if x.b & 2 != 0 {
                e.vload(x.rd, n, 0);
            } else {
                e.get(HA);
                e.mem(
                    if signed {
                        0x34
                    } else if n == 4 {
                        0x35
                    } else {
                        0x29
                    },
                    0,
                );
                e.set(V);
                e.put_xz(x.rd, V);
            }
            e.end();
        }
        Op::LDST | ldst_offset_ops!() if x.b & 2 == 0 || x.a <= 4 => {
            let (size, fl) = (x.a, x.b);
            let load = fl & 1 != 0;
            e.access(x, 1 << size, !load, i);
            if fl & 2 != 0 {
                if load {
                    e.vload(x.rd, 1 << size, 0);
                } else {
                    e.vstore(x.rd, 1 << size, 0);
                }
                e.writeback(x);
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
                e.writeback(x);
                e.put_xz(x.rd, V);
            } else {
                e.xz(x.rd);
                e.mem([0x3c, 0x3d, 0x3e, 0x37][size], 0);
                e.writeback(x);
            }
            e.end();
        }
        Op::LDSTP if (x.a == 2 || x.a == 3) || (x.b & 2 != 0 && x.a == 4) => {
            let bytes = 1u32 << x.a;
            let load = x.b & 1 != 0;
            e.access(x, 2 * bytes, !load, i);
            if x.b & 2 != 0 {
                if load {
                    e.vload(x.rd, bytes, 0);
                    e.vload(x.ra, bytes, bytes);
                } else {
                    e.vstore(x.rd, bytes, 0);
                    e.vstore(x.ra, bytes, bytes);
                }
                e.writeback(x);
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
                e.writeback(x);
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
                e.writeback(x);
            }
            e.end();
        }
        Op::VLDST | Op::VLDSTS if (1..=4).contains(&x.a) => structure(e, x, i),
        _ => return false,
    }
    true
}
