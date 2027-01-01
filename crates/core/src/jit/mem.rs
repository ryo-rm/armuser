#![forbid(unsafe_code)]
use crate::bits::length;
use crate::jit::wasm::*;

// Memory instruction forms: loads and stores, and the shared functions that find the host address of an access.

use super::emit::{PieceRegion, A, B, CACHE_SLOTS, CTX, E, F, HA, PIECE, PTR_SHIFT, R, READ, SLOW, ST, V, VC, VR, VX, VY, V_OFF, W, WIDE, WRITE};
use super::{JitCtx, CODE_MAP_SIZE};
use crate::classes::{lor_xs_clrbhb as lor, lse};
use crate::decode::{Insn, Op};
use crate::state::*;

const CHECK_READ: u32 = 6;
const CHECK_WRITE: u32 = 7;
pub(super) const LEAF_PROBE: u32 = 1 << 31;
pub(super) const SITE_SHIFT: i64 = 10;
pub(super) const SITE_MASK: u32 = 0x7ff << SITE_SHIFT;
pub(super) const SIZE_SHIFT: i64 = 21;
pub(super) const WRITE_SHIFT: i64 = 29;

use super::container::{offset, Module};
use super::simd::{vector_offset, Arrangement, Structure, Writeback};
use crate::bits::{Reg, Width};
use crate::classes::rcpc::Rcpc;
use crate::mem_ops::{Direction, Exclusive, Index, Literal, LiteralKind, Monitor, Pair, Scale, Single, Size, Transfer};
use crate::simd_int::{Length, Size as ElementSize};
use crate::simd_operands::Shape;

#[derive(Clone, Copy)]
enum Address {
    Literal(u64),
    Immediate(Reg, Index, i64),
    Register(Reg, Reg, (u8, u32)),
}
impl Address {
    fn single(x: Single) -> Self {
        if x.index == Index::Register {
            let left = if x.scale == Scale::Elements { u32::from(x.size.code()) } else { 0 };
            Self::Register(x.base, x.rm, (x.extend.code(), left))
        } else {
            Self::Immediate(x.base, x.index, x.offset)
        }
    }
    fn pair(x: Pair) -> Self {
        Self::Immediate(x.base, x.index, x.offset)
    }
    fn stack(self) -> bool {
        match self {
            Self::Literal(_) => false,
            Self::Immediate(base, ..) | Self::Register(base, ..) => base.number() == 31,
        }
    }
}
#[derive(Clone, Copy)]
enum Range {
    Single,
    Span,
}
struct Refill(bool);
#[derive(Clone, Copy)]
struct Access {
    n: u32,
    direction: Direction,
    i: u32,
}
impl Access {
    fn write(self) -> bool {
        self.direction == Direction::Store
    }
}
fn direction(transfer: Transfer) -> Direction {
    if matches!(transfer, Transfer::STORE | Transfer::STORE_VECTOR) {
        Direction::Store
    } else {
        Direction::Load
    }
}
fn load_op(size: Size) -> u8 {
    match size.code() & 3 {
        0 => I64_LOAD8_U,
        1 => I64_LOAD16_U,
        2 => I64_LOAD32_U,
        _ => I64_LOAD,
    }
}
fn signed_op(size: Size) -> u8 {
    match size.code() & 3 {
        0 => I64_LOAD8_S,
        1 => I64_LOAD16_S,
        2 => I64_LOAD32_S,
        _ => I64_LOAD,
    }
}
fn store_op(size: Size) -> u8 {
    match size.code() & 3 {
        0 => I64_STORE8,
        1 => I64_STORE16,
        2 => I64_STORE32,
        _ => I64_STORE,
    }
}
impl E<'_> {
    // The body of READ and of WRITE (st, ctx, a, p), p = i | site << 10 | n << 21 | write << 29 | frames << 30, emitted once in every module
    // (container.rs): the host address of the access of n bytes at a by the instruction at the word i of the running compiled page, in the
    // direct region or in the page of the page map that the run remembers for the access (vmem.rs, Near::at), which is 2 or more. Else, for
    // code compiled for an engine with a frame region (frames), what SLOW returns for it; without, armu_jit_step runs the instruction: 0 when
    // it went on, 1 when the run loop goes on. A store misses a remembered page that may have decoded code (CODE_MAP), whose invalidation
    // (Mem::stored) the helper makes.
    pub(super) fn access_body(&mut self, direction: Direction, module: Module) {
        self.access_locals();
        #[cfg(feature = "aarch32")]
        if matches!(module.target, super::container::Target::Arm) {
            self.arm_guard(direction);
        }
        if self.pieces.is_none() {
            self.access_direct(direction);
        }
        self.remembered(direction, Refill(false));
        if !cfg!(armuser_shared_memory) {
            self.mapped_address(direction, module);
        }
        self.end();
        self.access_miss(module);
    }
    pub(super) fn access_param(&mut self, n: u32, direction: Direction, word: u32) {
        let flags = n | (u32::from(direction == Direction::Store) << 8) | (u32::from(self.frames) << 9);
        self.i32c(i64::from(word | flags << SIZE_SHIFT));
    }
    fn access_locals(&mut self) {
        const P: u32 = 3;
        const N: u32 = 5;
        // The locals B and N (i64) and HA (a pointer).
        self.locals(if WIDE { &[(4, I64), (3, I32)] } else { &[(2, I64), (5, I32)] });
        self.get(P);
        self.i32c(SIZE_SHIFT);
        self.op(I32_SHR_U);
        self.i32c(255);
        self.op(I32_AND);
        self.op(I64_EXTEND_I32_U);
        self.set(N);
    }
    #[cfg(feature = "aarch32")]
    fn arm_bounds(&mut self) {
        const A: u32 = 2;
        const N: u32 = 5;
        // A single protection byte and a single pair of code filters
        // must cover the entire access, even on a direct hit.
        self.get(A);
        self.i64c(PAGE.cast_signed() - 1);
        self.op(I64_AND);
        self.i64c(PAGE.cast_signed());
        self.get(N);
        self.op(I64_SUB);
        self.op(I64_GT_U);
        self.block(IF);
        self.pconst(0);
        self.op(RETURN);
        self.end();
    }
    #[cfg(feature = "aarch32")]
    fn arm_guard(&mut self, direction: Direction) {
        const C: u32 = 1;
        const A: u32 = 2;
        const B: u32 = 4;
        const HA: u32 = 6;
        let write = direction == Direction::Store;
        self.arm_bounds();
        self.get(A);
        self.i64c(12);
        self.op(I64_SHR_U);
        self.set(B);
        self.get(C);
        self.pload(ctx!(arm_rights));
        self.tee(HA);
        self.ptr_test();
        self.block(IF);
        self.get(HA);
        self.get(B);
        self.ptr_of_i64();
        self.padd();
        self.mem(I32_LOAD8_U, 0);
        self.i32c(i64::from(if direction == Direction::Store { ARMU_PROT_W } else { ARMU_PROT_R }));
        self.op(I32_AND);
        self.op(I32_EQZ);
        self.block(IF);
        self.pconst(0);
        self.op(RETURN);
        self.end();
        self.end();
        if write {
            self.arm_check_store();
        }
    }
    #[cfg(feature = "aarch32")]
    fn arm_check_store(&mut self) {
        const C: u32 = 1;
        const B: u32 = 4;
        self.get(C);
        self.pload(ctx!(mon_ok));
        self.mem(I32_LOAD8_U, 0);
        for delta in [0, -1] {
            self.get(C);
            self.pload(ctx!(code_map));
            self.get(B);
            self.ptr_of_i64();
            self.pconst(delta);
            self.padd();
            self.pconst(length(CODE_MAP_SIZE).cast_signed() - 1);
            self.pand();
            self.pconst(2);
            self.pshl();
            self.padd();
            self.mem(I32_LOAD, 0);
            self.op(I32_OR);
        }
        self.block(IF);
        self.pconst(0);
        self.op(RETURN);
        self.end();
    }
    fn access_direct(&mut self, direction: Direction) {
        const C: u32 = 1;
        const A: u32 = 2;
        const B: u32 = 4;
        const N: u32 = 5;
        let write = direction == Direction::Store;
        self.block(BLOCK);
        self.get(A);
        self.get(C);
        self.mem(I64_LOAD, ctx!(dlo));
        self.op(I64_SUB);
        self.tee(B);
        self.get(C);
        self.mem(I64_LOAD, ctx!(dsize));
        self.get(N);
        self.op(I64_SUB);
        self.op(I64_GT_U); // gt_u
        self.get(C);
        self.mem(I32_LOAD, if write { ctx!(wr_ok) } else { ctx!(rd_ok) });
        self.op(I32_EQZ);
        self.op(I32_OR);
        self.byte(BR_IF);
        self.u(INNER);
        self.get(C);
        self.pload(ctx!(host));
        self.get(B);
        self.ptr_of_i64();
        self.padd();
        self.byte(RETURN);
        self.end();
    }
    fn remembered(&mut self, direction: Direction, Refill(refill): Refill) {
        const A: u32 = 2;
        const B: u32 = 4;
        const N: u32 = 5;
        const HA: u32 = 6;
        let write = direction == Direction::Store;
        // The remembered page: B = a / PAGE, HA = its entry; a miss when the entry is not for B or the bytes cross the page's end
        self.block(BLOCK);
        self.near_entry(A, B, direction);
        self.set(HA);
        self.get(A);
        self.i64c(PAGE.cast_signed() - 1);
        self.op(I64_AND);
        self.i64c(PAGE.cast_signed());
        self.get(N);
        self.op(I64_SUB);
        self.op(I64_GT_U); // gt_u
        if write {
            self.code_count(B);
            self.op(I32_OR);
        }
        self.byte(BR_IF);
        self.u(INNER);
        self.get(HA);
        self.mem(I64_LOAD, 0);
        self.get(B);
        self.op(I64_EQ);
        self.block(IF);
        self.get(HA);
        self.pload(8);
        if refill {
            const HOST: u32 = 7;
            self.tee(HOST);
            self.remember_mapped();
        }
        self.return_mapped();
        self.end();
    }
    fn return_mapped(&mut self) {
        const ADDR: u32 = 2;
        self.get(ADDR);
        self.ptr_of_i64();
        self.pconst(PAGE.cast_signed() - 1);
        self.pand();
        self.padd();
        self.byte(RETURN);
    }
    fn near_entry(&mut self, addr: u32, page: u32, direction: Direction) {
        self.get(CTX);
        self.pload(if direction == Direction::Store { ctx!(near_wr) } else { ctx!(near_rd) });
        self.get(addr);
        self.i64c(12);
        self.op(I64_SHR_U);
        self.tee(page);
        self.ptr_of_i64();
        self.pconst(length(crate::vmem::NEAR).cast_signed() - 1);
        self.pand();
        self.pconst(i64::from(crate::vmem::NEAR_ENTRY.trailing_zeros()));
        self.pshl();
        self.padd();
    }
    fn code_count(&mut self, page: u32) {
        self.get(CTX);
        self.pload(ctx!(code_map));
        self.get(page);
        self.ptr_of_i64();
        self.pconst(length(CODE_MAP_SIZE).cast_signed() - 1);
        self.pand();
        self.pconst(2);
        self.pshl();
        self.padd();
        self.mem(I32_LOAD, 0);
    }
    fn access_miss(&mut self, module: Module) {
        const S: u32 = 0;
        const C: u32 = 1;
        const A: u32 = 2;
        const P: u32 = 3;
        let recording = module.recording.0;
        #[cfg(feature = "aarch32")]
        let arm = matches!(module.target, super::container::Target::Arm);
        if !cfg!(armuser_shared_memory) && !recording {
            self.get(P);
            self.i32c(i64::from(LEAF_PROBE));
            self.op(I32_AND);
            self.block(IF);
            self.pconst(1);
            self.byte(RETURN);
            self.end();
        }
        // A miss: SLOW without the bit frames, or armu_jit_step for the word i, at ctx.base + 4 i
        self.get(P);
        self.i32c(i64::from(super::PROBE));
        self.op(I32_AND);
        self.block(IF);
        self.get(S);
        self.get(C);
        self.get(A);
        self.get(P);
        self.i32c(i64::from(!super::PROBE));
        self.op(I32_AND);
        self.byte(RETURN_CALL); // return_call
        self.u(u64::from(SLOW));
        self.end();
        #[cfg(feature = "aarch32")]
        if arm {
            // The caller knows the instruction bytes and Thumb width.
            self.pconst(0);
            self.byte(END);
            return;
        }
        self.slow_step();
    }
    fn mapped_address(&mut self, direction: Direction, module: Module) {
        let last = if direction == Direction::Store { ctx!(write_extent) } else { ctx!(read_extent) };
        self.cached_extent(last);
        self.find_extent();
        self.extent_access(last, direction, module);
    }
    fn cached_extent(&mut self, last: u32) {
        use crate::memory::Extent;
        const C: u32 = 1;
        const ADDR: u32 = 2;
        const EXT: u32 = 7;
        let lo = offset(core::mem::offset_of!(Extent, lo));
        let end = offset(core::mem::offset_of!(Extent, last));
        self.get(ADDR);
        self.i64c(1 << 55);
        self.op(I64_GE_U); // ge_u
        self.byte(BR_IF);
        self.u(INNER);
        self.block(BLOCK);
        self.get(C);
        self.pload(last);
        self.tee(EXT);
        self.ptr_test();
        self.block(IF);
        self.get(ADDR);
        self.get(EXT);
        self.mem(I64_LOAD, lo);
        self.op(I64_GE_U);
        self.get(ADDR);
        self.get(EXT);
        self.mem(I64_LOAD, end);
        self.op(I64_LE_U);
        self.op(I32_AND);
        self.byte(BR_IF);
        self.u(PARENT);
        self.end();
    }
    fn find_extent(&mut self) {
        use crate::memory::Extent;
        const C: u32 = 1;
        const ADDR: u32 = 2;
        const EXT: u32 = 7;
        const LO: u32 = 8;
        const HI: u32 = 9;
        const MID: u32 = 10;
        let lo = offset(core::mem::offset_of!(Extent, lo));
        let end = offset(core::mem::offset_of!(Extent, last));
        self.get(C);
        self.mem(I32_LOAD, ctx!(nextents));
        self.set(HI);
        self.block(LOOP);
        self.get(LO);
        self.extent_mid();
        self.mem(I64_LOAD, lo);
        self.get(ADDR);
        self.op(I64_GT_U);
        self.block(IF);
        self.get(MID);
        self.set(HI);
        self.byte(ELSE);
        self.get(EXT);
        self.mem(I64_LOAD, end);
        self.get(ADDR);
        self.op(I64_GE_U);
        self.byte(BR_IF);
        self.u(GRANDPARENT);
        self.get(MID);
        self.i32c(1);
        self.op(I32_ADD);
        self.set(LO);
        self.end();
        self.byte(BR);
        self.u(INNER);
        self.end();
        self.end();
    }
    fn extent_mid(&mut self) {
        use crate::memory::Extent;
        const C: u32 = 1;
        const EXT: u32 = 7;
        const LO: u32 = 8;
        const HI: u32 = 9;
        const MID: u32 = 10;
        self.get(HI);
        self.op(I32_GE_U);
        self.byte(BR_IF);
        self.u(GRANDPARENT);
        self.get(HI);
        self.get(LO);
        self.op(I32_SUB);
        self.i32c(1);
        self.op(I32_SHR_U);
        self.get(LO);
        self.op(I32_ADD);
        self.tee(MID);
        self.ptr_of_i32();
        self.pconst(length(core::mem::size_of::<Extent>()).cast_signed());
        self.op(if WIDE { I64_MUL } else { I32_MUL });
        self.get(C);
        self.pload(ctx!(extents));
        self.padd();
        self.tee(EXT);
    }
    fn extent_access(&mut self, last: u32, direction: Direction, module: Module) {
        use crate::memory::Extent;
        const C: u32 = 1;
        const ADDR: u32 = 2;
        const PAGE_NUM: u32 = 4;
        const ENTRY: u32 = 6;
        const EXT: u32 = 7;
        let lo = offset(core::mem::offset_of!(Extent, lo));
        self.get(EXT);
        self.mem(I32_LOAD, offset(core::mem::offset_of!(Extent, prot)));
        self.i32c(i64::from(if direction == Direction::Store { ARMU_PROT_W } else { ARMU_PROT_R }));
        self.op(I32_AND);
        self.block(IF);
        self.get(C);
        self.get(EXT);
        self.pstore(last);
        self.get(ENTRY);
        self.get(PAGE_NUM);
        self.mem(I64_STORE, 0);
        self.get(ENTRY);
        self.get(EXT);
        self.pload(offset(core::mem::offset_of!(Extent, host)) + crate::vmem::Span::POINTER_OFFSET);
        self.get(ADDR);
        self.i64c(-(PAGE.cast_signed()));
        self.op(I64_AND);
        self.get(EXT);
        self.mem(I64_LOAD, lo);
        self.op(I64_SUB);
        self.ptr_of_i64();
        self.padd();
        self.tee(EXT);
        self.pstore(8);
        if matches!(module.target, super::container::Target::A64) {
            self.remember_mapped();
        }
        self.get(EXT);
        self.return_mapped();
        self.end();
    }

    // A Near hit and an extent lookup both cover the whole page and
    // have passed the crossing and decoded-code checks.
    fn remember_mapped(&mut self) {
        const PAGE_NUM: u32 = 4;
        const SLOT: u32 = 6;
        const HOST: u32 = 7;
        self.block(BLOCK);
        self.operand_slot(SLOT);
        self.get(SLOT);
        self.get(PAGE_NUM);
        self.mem(I64_STORE, 0);
        self.get(SLOT);
        self.get(HOST);
        self.get(PAGE_NUM);
        self.i64c(12);
        self.op(I64_SHL);
        self.ptr_of_i64();
        self.op(if WIDE { I64_SUB } else { I32_SUB });
        self.pstore(offset(core::mem::offset_of!(super::OperandSpan, bias)));
        self.end();
    }

    fn address(&mut self, address: Address) {
        match address {
            Address::Literal(target) => self.addr(target),
            Address::Immediate(base, index, offset) => {
                self.xs(base.number());
                if index != Index::Post && offset != 0 {
                    self.i64c(offset);
                    self.op(I64_ADD);
                }
            }
            Address::Register(base, rm, (extend, left)) => {
                self.xs(base.number());
                self.xz(rm.number());
                self.extend(extend, left);
                self.op(I64_ADD);
            }
        }
    }
    fn writeback(&mut self, address: Address) {
        let Address::Immediate(base, index, offset) = address else { return };
        match index {
            Index::Pre => self.put_xs(base.number(), A),
            Index::Post => {
                self.get(ST);
                self.get(A);
                self.i64c(offset);
                self.op(I64_ADD);
                self.mem(I64_STORE, 8 * u32::from(base.number()));
            }
            Index::Offset | Index::Register => {}
        }
    }
    fn piece_address(&mut self, region: PieceRegion, n: u32) {
        self.get(A);
        self.i64c(region.lo.cast_signed());
        self.op(I64_SUB);
        self.tee(B);
        if region.size.is_power_of_two() {
            self.i64c((!(region.size - 1) | (PIECE - 1)).cast_signed());
        } else {
            self.i64c(region.size.cast_signed());
            self.op(I64_GE_U);
            self.byte(BR_IF);
            self.u(INNER);
            self.get(B);
            self.i64c((PIECE - 1).cast_signed());
        }
        self.op(I64_AND);
        self.i64c((PIECE - u64::from(n)).cast_signed());
        self.op(I64_GT_U);
        self.byte(BR_IF);
        self.u(INNER);
        self.piece_base(region);
    }
    fn piece_base(&mut self, region: PieceRegion) {
        self.get(B);
        self.i64c(16);
        self.op(I64_SHR_U);
        self.ptr_of_i64();
        self.pconst(4 + PTR_SHIFT);
        self.pshl();
        if WIDE {
            self.pconst(length(region.table).cast_signed());
            self.padd();
            self.pload(0);
        } else {
            self.pload(offset(region.table));
        }
        self.tee(HA);
        self.ptr_test();
        self.op(I32_EQZ);
        self.byte(BR_IF);
        self.u(INNER);
        self.get(HA);
        self.get(A);
        self.ptr_of_i64();
        self.pconst((PIECE - 1).cast_signed());
        self.pand();
        self.padd();
    }
    fn frame_address(&mut self, access: Access) {
        let n = access.n;
        self.get(A);
        self.get(CTX);
        self.mem(I64_LOAD, ctx!(flo));
        self.op(I64_SUB);
        self.tee(B);
        self.get(CTX);
        self.mem(I64_LOAD, ctx!(fsize));
        self.op(I64_GE_U);
        if n != 1 {
            self.get(A);
            self.op(I32_WRAP_I64);
            self.i32c(PAGE.cast_signed() - 1);
            self.op(I32_AND);
            self.i32c(PAGE.cast_signed() - i64::from(n));
            self.op(I32_GT_U);
            self.op(I32_OR);
        }
        self.byte(BR_IF);
        self.u(INNER);
        self.frame_pointer(access.direction);
    }
    fn frame_pointer(&mut self, direction: Direction) {
        let write = direction == Direction::Store;
        self.get(CTX);
        self.pload(ctx!(ftable));
        self.get(B);
        self.i64c(12);
        self.op(I64_SHR_U);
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
            self.byte(BR_IF);
            self.u(INNER);
            self.get(HA);
        } else {
            self.get(CTX);
            self.pload(ctx!(fclean));
            self.pconst(-1);
            self.op(if WIDE { I64_XOR } else { I32_XOR });
            self.pand();
        }
        self.tee(HA);
        self.ptr_test();
        self.op(I32_EQZ);
        self.byte(BR_IF);
        self.u(INNER);
        self.get(HA);
        self.get(A);
        self.ptr_of_i64();
        self.pconst(PAGE.cast_signed() - 1);
        self.pand();
        self.padd();
    }
    fn cached_piece(&mut self, address: Address, region: PieceRegion, n: u32) {
        let slot = 2 * (u64::from(self.operand_site) % CACHE_SLOTS);
        let stack = address.stack();
        self.operand_site += u32::from(!stack);
        self.get(A);
        if stack {
            self.i64c(region.seed.cast_signed());
        } else {
            self.byte(GLOBAL_GET);
            self.u(slot);
        }
        self.op(I64_SUB);
        self.i64c((PIECE - u64::from(n)).cast_signed());
        self.op(I64_LE_U);
        self.block(IF);
        self.get(A);
        self.ptr_of_i64();
        if stack {
            self.pconst(length(region.bias).cast_signed());
        } else {
            self.byte(GLOBAL_GET);
            self.u(slot + 1);
        }
        self.padd();
        self.set(HA);
        self.byte(BR);
        self.u(GRANDPARENT);
        self.end();
        self.piece_address(region, n);
        self.set(HA);
        if !stack {
            self.keep_piece(slot);
        }
    }
    fn keep_piece(&mut self, slot: u64) {
        self.get(A);
        self.i64c(-(PIECE.cast_signed()));
        self.op(I64_AND);
        self.byte(GLOBAL_SET);
        self.u(slot);
        self.get(HA);
        self.get(A);
        self.ptr_of_i64();
        self.op(if WIDE { I64_SUB } else { I32_SUB });
        self.byte(GLOBAL_SET);
        self.u(slot + 1);
    }
    fn span_address(&mut self, access: Access) {
        let disp = self.sites * offset(core::mem::size_of::<super::OperandSpan>());
        self.get(A);
        self.i64c(12);
        self.op(I64_SHR_U);
        self.tee(B);
        self.get(self.span_local);
        self.mem(I64_LOAD, disp);
        self.op(I64_EQ);
        if access.n > 1 {
            self.get(A);
            self.op(I32_WRAP_I64);
            self.i32c(PAGE.cast_signed() - 1);
            self.op(I32_AND);
            self.i32c(PAGE.cast_signed() + 1 - i64::from(access.n));
            self.op(I32_LT_U);
            self.op(I32_AND);
        }
        if access.write() {
            self.code_count(B);
            self.op(I32_EQZ);
            self.op(I32_AND);
        }
        self.block(IF);
        self.get(self.span_local);
        self.pload(disp + offset(core::mem::offset_of!(super::OperandSpan, bias)));
        self.get(A);
        self.ptr_of_i64();
        self.padd();
        self.set(HA);
        self.byte(BR);
        self.u(PARENT);
        self.end();
    }
    // On a site miss, try Near and the direct region before resolving the address.
    pub(super) fn check_body(&mut self, direction: Direction, super::container::Recording(recording): super::container::Recording) {
        self.access_locals();
        // Bundles share the refill code. Standalone modules would pay for
        // both copies on every page, even pages without memory instructions.
        self.remembered(direction, Refill(recording));
        self.end();
        if self.pieces.is_none() {
            self.access_direct(direction);
        }
        // Recorded page modules share these functions even when some pages
        // have a frame region and others do not.
        if recording {
            self.get(3);
            self.i32c(i64::from(super::PROBE));
            self.op(I32_AND);
            self.block(IF);
            self.forward_access(SLOW);
            self.end();
        }
        self.forward_access(if direction == Direction::Store { WRITE } else { READ });
        self.byte(END);
    }
    fn forward_access(&mut self, callee: u32) {
        for local in 0..4 {
            self.get(local);
        }
        self.byte(RETURN_CALL);
        self.u(u64::from(callee));
    }
    // A direct mapping is at least one page, so dsize - n cannot underflow
    // when the permission bit is set, even for a span of four pairs.
    fn direct(&mut self, n: u32, direction: Direction, range: Range) {
        self.tee(A);
        self.get(CTX);
        self.mem(I64_LOAD, ctx!(dlo));
        self.op(I64_SUB);
        self.tee(B);
        self.get(CTX);
        self.mem(I64_LOAD, ctx!(dsize));
        self.i64c(i64::from(n));
        self.op(I64_SUB);
        self.op(I64_LE_U);
        self.get(CTX);
        self.mem(I32_LOAD, if direction == Direction::Store { ctx!(wr_ok) } else { ctx!(rd_ok) });
        self.op(I32_AND);
        if matches!(range, Range::Span) {
            self.block(IF);
        } else {
            self.if_ptr();
        }
        self.get(CTX);
        self.pload(ctx!(host));
        self.get(B);
        self.ptr_of_i64();
        self.padd();
    }
    fn access(&mut self, address: Address, access: Access) {
        let site = if self.inline_access && !cfg!(armuser_shared_memory) && access.i != LEAF_PROBE {
            self.sites += 1;
            self.sites << SITE_SHIFT
        } else {
            0
        };
        self.access_site(address, access, site);
    }
    fn access_site(&mut self, address: Address, access: Access, site: u32) {
        self.block(BLOCK);
        self.address(address);
        let inline = self.inline_access && !cfg!(armuser_shared_memory);
        if inline {
            self.set(A);
            self.block(BLOCK);
            if site != 0 {
                self.span_address(access);
            }
            if self.frames && !self.portable {
                self.inline_frames(address, access);
            }
        } else if self.inline_access {
            self.direct(access.n, access.direction, Range::Single);
            self.byte(ELSE);
        } else {
            self.set(A);
        }
        self.flush_accumulators();
        self.get(ST);
        self.get(CTX);
        self.get(A);
        self.access_param(access.n, access.direction, access.i | site);
        self.byte(CALL);
        let callee = match (inline, access.write()) {
            (true, true) => CHECK_WRITE,
            (true, false) => CHECK_READ,
            (false, true) => WRITE,
            (false, false) => READ,
        };
        self.u(u64::from(callee));
        if self.inline_access && !inline {
            self.end();
        }
        self.access_result(access.i);
    }
    fn inline_frames(&mut self, address: Address, access: Access) {
        self.block(BLOCK);
        if let Some(region) = self.pieces {
            self.cached_piece(address, region, access.n);
        } else {
            self.frame_address(access);
            self.set(HA);
        }
        self.byte(BR);
        self.u(PARENT);
        self.end();
    }
    fn access_result(&mut self, i: u32) {
        let inline = self.inline_access && !cfg!(armuser_shared_memory);
        self.tee(HA);
        self.pconst(2);
        self.op(if WIDE { I64_LT_U } else { I32_LT_U }); // lt_u: the instruction ran in armu_jit_step
        self.block(IF);
        self.get(HA);
        self.op(if WIDE { I64_EQZ } else { I32_EQZ }); // eqz
        self.byte(BR_IF);
        self.u(if inline { GRANDPARENT } else { PARENT });
        if i == LEAF_PROBE {
            self.byte(BR);
            self.u(if inline { GREAT_GRANDPARENT } else { GRANDPARENT });
        } else {
            self.exit_to_interp(i);
        }
        self.end();
        if inline {
            self.end();
        }
    }

    fn atomic(&mut self, base: u8, size: Size) {
        const BYTE: u8 = 3;
        const HALF: u8 = 4;
        const WORD: u8 = 5;
        const DOUBLE: u8 = 0;
        let align = size.code() & 3;
        self.byte(ATOMIC_PREFIX);
        self.byte(
            base + match align {
                0 => BYTE,
                1 => HALF,
                2 => WORD,
                _ => DOUBLE,
            },
        );
        self.byte(align);
        self.byte(MEMORY_ZERO);
    }
    fn exclusive(&mut self, x: Exclusive, i: u32) {
        let access = Access { n: x.size.bytes(), direction: x.direction, i };
        self.checked_address(Address::Immediate(x.base, Index::Offset, 0), access);
        if x.direction == Direction::Load {
            self.load_exclusive(x.first, x.size, x.monitor);
        } else if x.monitor != Monitor::NONE {
            self.store_exclusive(x);
        } else {
            self.ordered_store(x.first, x.size);
        }
        self.end();
    }
    fn checked_address(&mut self, address: Address, access: Access) {
        self.access(address, access);
        let Access { n, i, .. } = access;
        if n > 1 {
            self.get(A);
            self.ptr_of_i64();
            self.get(HA);
            self.op(if WIDE { I64_OR } else { I32_OR });
            self.pconst(i64::from(n - 1));
            self.pand();
            self.ptr_test();
            self.block(IF);
            self.helper(i, self.base + 4 * u64::from(i));
            self.byte(BR);
            self.u(PARENT);
            self.end();
        }
    }
    fn load_exclusive(&mut self, target: Reg, size: Size, monitor: Monitor) {
        self.get(HA);
        if cfg!(armuser_shared_memory) {
            self.atomic(I64_ATOMIC_LOAD, size);
        } else {
            self.mem(load_op(size), 0);
        }
        self.set(V);
        self.put_xz(target.number(), V);
        if monitor != Monitor::NONE {
            for (field, value) in [(ctx!(mon_addr), A), (ctx!(mon_val), V)] {
                self.get(CTX);
                self.pload(field);
                self.get(value);
                self.mem(I64_STORE, 0);
            }
            self.get(CTX);
            self.pload(ctx!(mon_ok));
            self.i32c(1);
            self.mem(I32_STORE8, 0);
        }
    }
    fn store_exclusive(&mut self, x: Exclusive) {
        let size = x.size;
        let shared = cfg!(armuser_shared_memory);
        self.get(CTX);
        self.pload(ctx!(mon_ok));
        self.mem(I32_LOAD8_U, 0);
        self.get(CTX);
        self.pload(ctx!(mon_addr));
        self.mem(I64_LOAD, 0);
        self.get(A);
        self.op(I64_EQ);
        self.op(I32_AND);
        self.tee(F);
        self.block(IF);
        self.get(CTX);
        self.pload(ctx!(mon_val));
        self.mem(load_op(size), 0);
        self.set(W);
        self.get(HA);
        if shared {
            self.get(W);
            self.xz(x.first.number());
            self.atomic(I64_ATOMIC_RMW_CMPXCHG, size);
        } else {
            self.mem(load_op(size), 0);
        }
        self.get(W);
        self.op(I64_EQ);
        self.set(F);
        if !shared {
            self.get(F);
            self.block(IF);
            self.get(HA);
            self.xz(x.first.number());
            self.mem(store_op(size), 0);
            self.end();
        }
        self.end();
        self.exclusive_status(x.status);
    }
    fn exclusive_status(&mut self, status: Reg) {
        self.get(CTX);
        self.pload(ctx!(mon_ok));
        self.i32c(0);
        self.mem(I32_STORE8, 0);
        self.get(F);
        self.op(I32_EQZ);
        self.op(I64_EXTEND_I32_U);
        self.set(V);
        self.put_xz(status.number(), V);
    }
    fn ordered_store(&mut self, source: Reg, size: Size) {
        self.get(HA);
        self.xz(source.number());
        if cfg!(armuser_shared_memory) {
            self.atomic(I64_ATOMIC_STORE, size);
        } else {
            self.mem(store_op(size), 0);
        }
    }
    fn ordered(&mut self, address: Address, (size, target, direction): (Size, Reg, Direction), i: u32) {
        self.checked_address(address, Access { n: size.bytes(), direction, i });
        if direction == Direction::Load {
            self.load_exclusive(target, size, Monitor::NONE);
        } else {
            self.ordered_store(target, size);
        }
        self.end();
    }
    fn rmw(&mut self, x: lse::Atomic, i: u32) {
        let address = Address::Immediate(x.base, Index::Offset, 0);
        let n = x.size.bytes();
        // A remembered write does not imply permission for the preceding read.
        self.access_site(address, Access { n, direction: Direction::Load, i }, 0);
        self.checked_address(address, Access { n, direction: Direction::Store, i });
        let size = x.size;
        let mask = u64::MAX >> (64 - (8 << size.code()));
        let minmax =
            matches!(x.op, lse::Operation::SignedMax | lse::Operation::SignedMin | lse::Operation::UnsignedMax | lse::Operation::UnsignedMin);
        let cas = x.op == lse::Operation::Compare;
        self.xz(x.rs.number());
        if size.code() != 3 {
            self.i64c(mask.cast_signed());
            self.op(I64_AND);
        }
        if x.op == lse::Operation::Clear {
            self.i64c(-1);
            self.op(I64_XOR);
        }
        self.set(W);
        self.get(HA);

        if cfg!(armuser_shared_memory) && !minmax {
            self.atomic_update(x);
        } else {
            self.retry_update(x, mask);
        }
        self.put_xz(if cas { x.rs.number() } else { x.rt.number() }, V);
        self.end();
        self.end();
    }
    fn atomic_update(&mut self, x: lse::Atomic) {
        let size = x.size;
        let cas = x.op == lse::Operation::Compare;
        self.get(W);
        if cas {
            self.xz(x.rt.number());
        }
        self.atomic(
            match x.op.code() {
                0 => I64_ATOMIC_RMW_ADD,
                1 => I64_ATOMIC_RMW_AND,
                2 => I64_ATOMIC_RMW_XOR,
                3 => I64_ATOMIC_RMW_OR,
                lse::SWP => I64_ATOMIC_RMW_XCHG,
                _ => I64_ATOMIC_RMW_CMPXCHG,
            },
            size,
        );
        self.set(V);
    }
    fn retry_update(&mut self, x: lse::Atomic, mask: u64) {
        let size = x.size;
        let shared = cfg!(armuser_shared_memory);
        let cas = x.op == lse::Operation::Compare;
        // Wasm lacks atomic min/max. Retry against the value returned by cmpxchg.
        if shared {
            self.atomic(I64_ATOMIC_LOAD, size);
        } else {
            self.mem(load_op(size), 0);
        }
        self.set(V);
        if shared {
            self.block(LOOP);
            self.get(V);
            self.set(R);
        }
        if cas {
            self.get(V);
            self.get(W);
            self.op(I64_EQ);
            self.block(IF);
        }
        self.get(HA);
        if shared {
            self.get(V);
        }
        self.update_value(x, mask);
        self.finish_update(x);
    }
    fn finish_update(&mut self, x: lse::Atomic) {
        let size = x.size;
        let cas = x.op == lse::Operation::Compare;
        if cfg!(armuser_shared_memory) {
            self.atomic(I64_ATOMIC_RMW_CMPXCHG, size);
            self.tee(V);
            self.get(R);
            self.op(I64_NE);
            self.byte(BR_IF);
            self.u(INNER);
            self.end();
        } else {
            self.mem(store_op(size), 0);
            if cas {
                self.end();
            }
        }
    }
    fn update_value(&mut self, x: lse::Atomic, mask: u64) {
        use lse::Operation::*;
        match x.op {
            Compare => self.xz(x.rt.number()),
            Swap => self.get(W),
            Add => self.combine(I64_ADD),
            Clear => self.combine(I64_AND),
            Xor => self.combine(I64_XOR),
            Set => self.combine(I64_OR),
            SignedMax | SignedMin | UnsignedMax | UnsignedMin => {
                self.get(V);
                self.get(W);
                for reg in [V, W] {
                    self.get(reg);
                    if matches!(x.op, SignedMax | SignedMin) {
                        self.i64c((mask ^ (mask >> 1)).cast_signed());
                        self.op(I64_XOR);
                    }
                }
                self.op(if matches!(x.op, SignedMax | UnsignedMax) { I64_GT_U } else { I64_LT_U });
                self.op(SELECT);
            }
            Pair => {}
        }
    }
    fn combine(&mut self, op: u8) {
        self.get(V);
        self.get(W);
        self.op(op);
    }
    // The n = 1, 2, 4, 8 or 16 bytes at HA + off into Vt, the rest of it zero.
    fn vload(&mut self, t: u8, n: u32, off: u32) {
        let at = V_OFF + 16 * (u32::from(t) & 31);
        self.get(ST);
        self.get(HA);
        if n == 16 && !cfg!(armuser_shared_memory) {
            self.vmem(V128_LOAD, off);
            self.vmem(V128_STORE, at);
            return;
        }
        self.mem(
            match n {
                1 => I64_LOAD8_U,
                2 => I64_LOAD16_U,
                4 => I64_LOAD32_U,
                _ => I64_LOAD,
            },
            off,
        );
        self.mem(I64_STORE, at);
        self.get(ST);
        if n == 16 {
            self.get(HA);
            self.mem(I64_LOAD, off + 8);
        } else {
            self.i64c(0);
        }
        self.mem(I64_STORE, at + 8);
    }
    // The low n = 1, 2, 4, 8 or 16 bytes of Vt to HA + off.
    fn vstore(&mut self, t: u8, n: u32, off: u32) {
        let at = V_OFF + 16 * (u32::from(t) & 31);
        self.get(HA);
        self.get(ST);
        if n == 16 && !cfg!(armuser_shared_memory) {
            self.vmem(V128_LOAD, at);
            self.vmem(V128_STORE, off);
            return;
        }
        self.mem(I64_LOAD, at);
        self.mem(
            match n {
                1 => I64_STORE8,
                2 => I64_STORE16,
                4 => I64_STORE32,
                _ => I64_STORE,
            },
            off,
        );
        if n == 16 {
            self.get(HA);
            self.get(ST);
            self.mem(I64_LOAD, at + 8);
            self.mem(I64_STORE, off + 8);
        }
    }
    // R = ((R >> sh) & m) | ((R & m) << sh): the fields of sh bits that m selects change places with their upper neighbours.
    pub(super) fn swap(&mut self, sh: i64, m: i64) {
        self.get(R);
        self.i64c(sh);
        self.op(I64_SHR_U);
        self.i64c(m);
        self.op(I64_AND);
        self.get(R);
        self.i64c(m);
        self.op(I64_AND);
        self.i64c(sh);
        self.op(I64_SHL);
        self.op(I64_OR);
        self.set(R);
    }
    // R = R with its bytes in reverse order.
    pub(super) fn bswap(&mut self) {
        self.swap(8, 0x00ff_00ff_00ff_00ff);
        self.swap(16, 0x0000_ffff_0000_ffff);
        self.get(R);
        self.i64c(32);
        self.op(I64_ROTL); // rotl
        self.set(R);
    }
}

// The 16 bytes whose byte p is byte src.get(p).copied().flatten() of the sources s (v128 locals, 16 bytes each, at most 4) on the stack; None: any byte.
fn gather(e: &mut E, s: &[u32], src: &[Option<usize>; 16]) {
    let pick = |e: &mut E, g: usize| {
        let mut l = [0u8; 16];
        for (p, b) in l.iter_mut().enumerate() {
            if let Some(v) = src.get(p).copied().flatten() {
                if v / 32 == g {
                    *b = u8::try_from(v % 32).unwrap_or_default();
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
            *b = u8::try_from(p).unwrap_or_default() + if src.get(p).copied().flatten().is_some_and(|v| v >= 32) { 16 } else { 0 };
        }
        e.shuffle(l);
    }
}

// LD2, LD3, LD4, ST2, ST3 and ST4 (multiple structures, simd.rs, vldst): one access of the whole, made with v128 loads or stores of
// its 16-byte pieces (a last piece of 8 bytes with load64_zero or store64_lane) and shuffles; the helper makes an access that misses.
fn vldst_il(e: &mut E, x: Structure, i: u32) {
    // 2 to 4 registers, as insn takes them: the clamp, as the min of pieces, changes nothing but lets the compiler see it.
    let nregs = usize::from(x.count).clamp(2, 4);
    let eb = 1usize << x.size.code();
    let dbytes = 8usize << x.length.code();
    let total = nregs * dbytes;
    let pieces = total.div_ceil(16).min(4); // total is 64 bytes at most
    let loc = [VX, VY, VC, VR];
    let reg = |r: usize| vector_offset(x.register(u8::try_from(r).unwrap_or_default()));
    let address = Address::Immediate(x.base, Index::Offset, 0);
    e.access(address, Access { n: offset(total), direction: x.direction, i });
    let shape = Interleave { nregs, eb, dbytes, total, pieces };
    if x.direction == Direction::Load {
        shape.load(e, reg, loc);
    } else {
        shape.store(e, reg, loc);
    }
}
struct Interleave {
    nregs: usize,
    eb: usize,
    dbytes: usize,
    total: usize,
    pieces: usize,
}
impl Interleave {
    fn load(self, e: &mut E, reg: impl Fn(usize) -> u32, loc: [u32; 4]) {
        let Self { nregs, eb, dbytes, total, pieces } = self;
        for (p, &l) in loc.iter().enumerate().take(pieces) {
            e.get(HA);
            e.vmem(if total - 16 * p >= 16 { V128_LOAD } else { V128_LOAD64_ZERO }, 16 * offset(p));
            e.set(l);
        }
        for r in 0..nregs {
            // element k of register r is member r of structure k
            let mut src = [None; 16];
            for (p, v) in src.iter_mut().enumerate().take(dbytes) {
                *v = Some(((p / eb) * nregs + r) * eb + p % eb);
            }
            e.get(ST);
            gather(e, loc.get(..pieces).unwrap_or_default(), &src);
            if dbytes == 8 {
                e.vconst(u64::MAX, 0);
                e.simd(V128_AND);
            }
            e.vmem(V128_STORE, reg(r));
        }
    }
    fn store(self, e: &mut E, reg: impl Fn(usize) -> u32, loc: [u32; 4]) {
        let Self { nregs, eb, total, pieces, .. } = self;
        for (r, &l) in loc.iter().enumerate().take(nregs) {
            e.get(ST);
            e.vmem(V128_LOAD, reg(r));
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
            gather(e, loc.get(..nregs).unwrap_or_default(), &src);
            if total - 16 * p >= 16 {
                e.vmem(V128_STORE, 16 * offset(p));
            } else {
                e.vmem(V128_STORE64_LANE, 16 * offset(p));
                e.byte(LOW_LANE);
            }
        }
    }
}
fn structure(e: &mut E, x: Structure, i: u32) {
    if x.arrangement == Arrangement::Interleaved {
        vldst_il(e, x, i);
    } else {
        let address = Address::Immediate(x.base, Index::Offset, 0);
        e.access(address, Access { n: x.bytes() * u32::from(x.count), direction: x.direction, i });
        for r in 0..x.count {
            structure_register(e, x, r);
        }
    }
    match x.writeback {
        Writeback::None => return e.end(),
        Writeback::Immediate(amount) => {
            e.get(A);
            e.i64c(amount);
        }
        Writeback::Register(rm) => {
            e.get(A);
            e.xz(rm.number());
        }
    }
    e.op(I64_ADD);
    e.set(W);
    e.put_xs(x.base.number(), W);
    e.end();
}

fn structure_register(e: &mut E, x: Structure, r: u8) {
    let reg = x.register(r);
    let off = x.bytes() * u32::from(r);
    let load = x.direction == Direction::Load;
    e.get(if load { ST } else { HA });
    e.get(if load { HA } else { ST });
    match x.arrangement {
        Arrangement::Contiguous if load => {
            e.vmem(if x.length == Length::Q128 { V128_LOAD } else { V128_LOAD64_ZERO }, off);
            e.vmem(V128_STORE, vector_offset(reg));
        }
        Arrangement::Contiguous => {
            e.vmem(V128_LOAD, vector_offset(reg));
            if x.length == Length::Q128 {
                e.vmem(V128_STORE, off);
            } else {
                e.vmem(V128_STORE64_LANE, off);
                e.byte(LOW_LANE);
            }
        }
        Arrangement::Replicate => {
            e.vmem(V128_LOAD8_SPLAT + u32::from(x.size.code()), off);
            e.store_vector(reg.number(), Shape::vector(x.length.code()));
        }
        Arrangement::Element(lane) => {
            let (src, dst) = if load { (off, lane.at(reg)) } else { (lane.at(reg), off) };
            let width = Size::new(lane.size.code());
            e.mem(load_op(width), src);
            e.mem(store_op(width), dst);
        }
        Arrangement::Interleaved => {}
    }
}

// One instruction of this kind. False: not compiled here.
pub(super) fn insn(e: &mut E, x: &Insn, i: u32) -> bool {
    match (x.op, x.b) {
        (Op::CLREX, _) => clear(e),
        (Op::EXCL, _) => e.exclusive(Exclusive::of(x, x.op), i),
        (Op::RCPC, 0 | 1) => rcpc(e, Rcpc::of(x), Direction::new(x.b), i),
        (Op::LSE, _) => {
            let atomic = lse::Atomic::of(x);
            if atomic.op == lse::Operation::Pair {
                return false;
            }
            e.rmw(atomic, i);
        }
        (Op::LOR_XS_CLRBHB, _) => ordered(e, lor::Ordered::of(x), i),
        (Op::FENCE, _) => fence(e),
        (Op::LDLIT, _) => literal(e, Literal::of(x), i),
        (Op::LDST | Op::LDRX_PRE | Op::LDRX_POST | Op::STRX_POST | ldst_offset_ops!(), _) if x.b & 2 == 0 || x.a <= 4 => single(e, Single::of(x), i),
        (Op::LDSTP, _) if matches!(x.a, 2 | 3) || (x.b & 2 != 0 && x.a == 4) => pair(e, Pair::of(x), i),
        (Op::VLDST | Op::VLDSTS, _) => {
            let Some(op) = Structure::of(x) else { return false };
            structure(e, op, i);
        }
        _ => return false,
    }
    true
}
fn clear(e: &mut E) {
    e.get(CTX);
    e.pload(ctx!(mon_ok));
    e.i32c(0);
    e.mem(I32_STORE8, 0);
}
fn fence(e: &mut E) {
    if cfg!(armuser_shared_memory) {
        e.byte(ATOMIC_PREFIX);
        e.byte(ATOMIC_FENCE);
        e.byte(MEMORY_ZERO);
    }
}
fn ordered(e: &mut E, x: lor::Ordered, i: u32) {
    let direction = match x.kind {
        lor::Kind::LOAD => Direction::Load,
        lor::Kind::STORE => Direction::Store,
        lor::Kind::CLEAR_HISTORY => return,
        _ => return fence(e),
    };
    e.ordered(Address::Immediate(x.base, Index::Offset, 0), (x.size, x.target, direction), i);
}
fn rcpc(e: &mut E, x: Rcpc, direction: Direction, i: u32) {
    e.ordered(Address::Immediate(x.base, Index::Offset, x.offset), (x.size, x.target, direction), i);
}
fn literal(e: &mut E, x: Literal, i: u32) {
    let (size, scalar) = match x.kind {
        LiteralKind::Integer(Width::W32) => (Size::WORD, Some(I64_LOAD32_U)),
        LiteralKind::Integer(Width::X64) => (Size::DOUBLE, Some(I64_LOAD)),
        LiteralKind::SignedWord => (Size::WORD, Some(I64_LOAD32_S)),
        LiteralKind::Vector(size) => (size, None),
        LiteralKind::Prefetch => return,
    };
    let n = size.bytes();
    e.access(Address::Literal(x.address), Access { n, direction: Direction::Load, i });
    if let Some(op) = scalar {
        e.get(HA);
        e.mem(op, 0);
        e.set(V);
        e.put_xz(x.target.number(), V);
    } else {
        e.vload(x.target.number(), n, 0);
    }
    e.end();
}

fn single(e: &mut E, x: Single, i: u32) {
    let n = x.size.bytes();
    let rd = x.target.number();
    let direction = direction(x.transfer);
    let address = Address::single(x);
    e.access(address, Access { n, direction, i });
    if matches!(x.transfer, Transfer::LOAD_VECTOR | Transfer::STORE_VECTOR) {
        if direction == Direction::Load {
            e.vload(rd, n, 0);
        } else {
            e.vstore(rd, n, 0);
        }
        e.writeback(address);
    } else if direction == Direction::Load {
        e.get(HA);
        let signed = matches!(x.transfer, Transfer::SIGNED | Transfer::SIGNED_X);
        e.mem(if signed { signed_op(x.size) } else { load_op(x.size) }, 0);
        if x.transfer == Transfer::SIGNED {
            e.mask32(Width::W32);
        }
        e.set(V);
        e.writeback(address);
        e.put_xz(rd, V);
    } else {
        e.get(HA);
        e.xz(rd);
        e.mem(store_op(x.size), 0);
        e.writeback(address);
    }
    e.end();
}
fn pair(e: &mut E, x: Pair, i: u32) {
    let bytes = x.size.bytes();
    let direction = direction(x.transfer);
    let address = Address::pair(x);
    e.access(address, Access { n: 2 * bytes, direction, i });
    if matches!(x.transfer, Transfer::LOAD_VECTOR | Transfer::STORE_VECTOR) {
        let transfer = if direction == Direction::Load { E::vload } else { E::vstore };
        transfer(e, x.first.number(), bytes, 0);
        transfer(e, x.second.number(), bytes, bytes);
        e.writeback(address);
    } else if direction == Direction::Load {
        let op = if matches!(x.transfer, Transfer::SIGNED | Transfer::SIGNED_X) { signed_op(x.size) } else { load_op(x.size) };
        e.get(HA);
        e.mem(op, 0);
        e.set(V);
        e.get(HA);
        e.mem(op, bytes);
        e.set(R);
        e.writeback(address);
        e.put_xz(x.first.number(), V);
        e.put_xz(x.second.number(), R);
    } else {
        let op = if bytes == 8 { I64_STORE } else { I64_STORE32 };
        e.get(HA);
        e.xz(x.first.number());
        e.mem(op, 0);
        e.get(HA);
        e.xz(x.second.number());
        e.mem(op, bytes);
        e.writeback(address);
    }
    e.end();
}
// Consecutive transfers of the same shape can use one direct-region translation.
// There is no intervening entry, helper or observable base update. A miss must
// retry the original operations in order, including their individual writebacks.
pub(super) fn span(e: &mut E, page: crate::engine::Page<'_, Insn>, (k, first): (usize, &Insn), entry: impl Fn(usize) -> bool) -> Option<usize> {
    if !e.inline_access || e.frames || cfg!(armuser_shared_memory) {
        return None;
    }
    let initial = SpanItem::of(first)?;
    let mut count = 0;
    let mut ops = [initial; 4];
    for (j, slot) in ops.iter_mut().enumerate() {
        if k + j >= PAGE_WORDS || (j != 0 && entry(k + j)) {
            break;
        }
        let Some(item) = page.load(k + j).insn().and_then(SpanItem::of) else { break };
        if !initial.follows(item, offset(j)) {
            break;
        }
        *slot = item;
        count += 1;
    }
    if count < 2 {
        return None;
    }
    initial.emit(e, ops.get(..count)?, k);
    Some(count)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SpanForm {
    Single(Scale),
    Pair,
    Structure(ElementSize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Span {
    form: SpanForm,
    base: Reg,
    direction: Direction,
    size: Size,
    index: Index,
}

impl Span {
    fn step(self) -> u32 {
        self.size.bytes() << u32::from(self.form == SpanForm::Pair)
    }
}

#[derive(Clone, Copy)]
struct SpanItem<'a> {
    ins: &'a Insn,
    span: Span,
    offset: i64,
    first: Reg,
    second: Option<Reg>,
}

impl<'a> SpanItem<'a> {
    fn of(ins: &'a Insn) -> Option<Self> {
        let (form, base, transfer, size, index, offset, first, second) = match ins {
            Insn { op: Op::LDST, .. } => {
                let x = Single::of(ins);
                (SpanForm::Single(x.scale), x.base, x.transfer, x.size, x.index, x.offset, x.target, None)
            }
            Insn { op: Op::LDSTP, .. } => {
                let x = Pair::of(ins);
                (SpanForm::Pair, x.base, x.transfer, x.size, x.index, x.offset, x.first, Some(x.second))
            }
            Insn { op: Op::VLDST, .. } => {
                let x = Structure::of(ins)?;
                if x.arrangement != Arrangement::Contiguous || x.count != 1 || x.length != Length::Q128 || x.writeback != Writeback::Immediate(16) {
                    return None;
                }
                let span = Span { form: SpanForm::Structure(x.size), base: x.base, direction: x.direction, size: Size::QUAD, index: Index::Post };
                return Some(Self { ins, span, offset: 16, first: x.first, second: None });
            }
            _ => return None,
        };
        if !matches!(index, Index::Offset | Index::Post)
            || !matches!(transfer, Transfer::LOAD_VECTOR | Transfer::STORE_VECTOR)
            || !matches!(size, Size::WORD | Size::DOUBLE | Size::QUAD)
        {
            return None;
        }
        let span = Span { form, base, direction: direction(transfer), size, index };
        Some(Self { ins, span, offset, first, second })
    }

    fn follows(self, item: Self, j: u32) -> bool {
        let step = i64::from(self.span.step());
        let expected = if self.span.index == Index::Post { step } else { self.offset.wrapping_add(i64::from(j) * step) };
        self.span == item.span && item.offset == expected
    }

    fn emit(self, e: &mut E, ops: &[Self], k: usize) {
        let span = self.span;
        let size = span.step() * offset(ops.len());
        e.address(Address::Immediate(span.base, span.index, self.offset));
        e.direct(size, span.direction, Range::Span);
        e.set(HA);
        let transfer = if span.direction == Direction::Load { E::vload } else { E::vstore };
        for (j, x) in ops.iter().enumerate() {
            let off = offset(j) * span.step();
            transfer(e, x.first.number(), span.size.bytes(), off);
            if let Some(second) = x.second {
                transfer(e, second.number(), span.size.bytes(), off + span.size.bytes());
            }
        }
        if span.index == Index::Post {
            e.get(ST);
            e.get(A);
            e.i64c(i64::from(size));
            e.op(I64_ADD);
            e.mem(I64_STORE, 8 * u32::from(span.base.number()));
        }
        e.byte(ELSE);
        e.inline_access = false;
        for (j, x) in ops.iter().enumerate() {
            insn(e, x.ins, offset(k + j));
        }
        e.inline_access = true;
        e.end();
    }
}
