//! SIMD moves, logic, tables, floating-point arithmetic and structure transfers.
//! Decode once and preserve the shared Insn encoding, including unused register bits.
//! Read all source lanes before modifying a destination. V31 is a vector register,
//! integer data uses XZR, and a structure address uses SP.
#![forbid(unsafe_code)]

use crate::bits::{bit, byte, low32, low8, ones, operand, range, sign_extend, vfp_expand, Reg, Width};
use crate::decode::{Insn, Op};
use crate::fp;
use crate::memory::{Quad, Vector};
use crate::simd_int::{self, Length, Mode, Size};
use crate::simd_lanes::{self as lanes, L, W};
use crate::simd_operands::Registers;
use crate::state::{fp_done, fp_env, CpuState, Flow, FAULT_NO_FRAME, FPSR_IOC};
use crate::vmem::Mem;

type Decoded = Result<Insn, &'static str>;

#[inline(always)]
fn reg(first: Reg, offset: u8) -> Reg {
    Reg::new(first.number().wrapping_add(offset))
}

#[inline(always)]
fn vector(len: Length, lo: u64, hi: u64) -> W {
    (lo, if len == Length::Q128 { hi } else { 0 })
}

#[derive(Clone, Copy)]
pub(crate) struct Lane {
    pub(crate) size: Size,
    pub(crate) index: u8,
}

impl Lane {
    #[inline(always)]
    fn offset(self) -> u32 {
        u32::from(self.index) << self.size.code()
    }

    #[inline(always)]
    fn get(self, pair: W) -> u64 {
        lanes::lane_at(pair, self.offset(), L::new(u32::from(self.size.code())))
    }

    #[inline(always)]
    fn put(self, mut pair: W, value: u64) -> W {
        let offset = self.offset();
        let half = if offset & 8 == 0 { &mut pair.0 } else { &mut pair.1 };
        let shift = (offset & 7) * 8;
        let mask = ones(self.size.bits());
        *half = (*half & !(mask << shift)) | ((value & mask) << shift);
        pair
    }

    #[inline(always)]
    fn repeat(self, value: u64, len: Length) -> W {
        let half = lanes::rep(value, L::new(u32::from(self.size.code())));
        vector(len, half, half)
    }
}

operand!(Direction, 1, Store = 0, Load = 1);
operand!(Order, 1, Consecutive = 0, Interleaved = 1);
operand!(Destination, 1, Element = 0, Replicate = 1);

#[derive(Clone, Copy)]
pub(crate) enum Post {
    None,
    Immediate(u8),
    Register(u8),
}

impl Post {
    fn decode(word: u32, bytes: u8) -> Self {
        if !bit(word, 23) {
            Self::None
        } else if byte(word, 16, 5) == 31 {
            Self::Immediate(bytes)
        } else {
            Self::Register(bytes)
        }
    }

    fn store(self) -> i64 {
        match self {
            Self::None => 0,
            Self::Immediate(n) => 1 | (i64::from(n) << 8),
            Self::Register(bytes) => 2 | (i64::from(bytes) << 8),
        }
    }

    #[inline(always)]
    pub(crate) fn of(i: &Insn) -> Self {
        match i.imm2 & 3 {
            0 => Self::None,
            1 => Self::Immediate(low8(i.imm2.cast_unsigned() >> 8)),
            _ => Self::Register(low8(i.imm2.cast_unsigned() >> 8)),
        }
    }

    #[inline(always)]
    fn apply(self, st: &mut CpuState, regs: Registers, addr: u64) {
        let delta = match self {
            Self::None => return,
            Self::Immediate(bytes) => u64::from(bytes),
            Self::Register(_) => st.x_or_zero(regs.rm),
        };
        st.set_x_or_sp(regs.rn, addr.wrapping_add(delta));
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Structure<T> {
    pub(crate) regs: Registers,
    pub(crate) count: u8,
    pub(crate) len: Length,
    pub(crate) direction: Direction,
    pub(crate) post: Post,
    pub(crate) kind: T,
}

#[derive(Clone, Copy)]
pub(crate) struct Multiple {
    pub(crate) size: Size,
    pub(crate) order: Order,
}

#[derive(Clone, Copy)]
pub(crate) struct Single {
    pub(crate) lane: Lane,
    pub(crate) destination: Destination,
}

impl<T> Structure<T> {
    fn decode(word: u32, count: u8, bytes: u8, kind: T) -> Self {
        Self {
            regs: Registers::decode(word),
            count,
            len: Length::new(byte(word, 30, 1)),
            direction: Direction::new(byte(word, 22, 1)),
            post: Post::decode(word, bytes),
            kind,
        }
    }

    fn record(self, op: Op, size: Size, ra: u8) -> Insn {
        Insn { a: self.count, b: size.code(), c: self.len.code(), sf: self.direction.code(), ra, imm2: self.post.store(), ..self.regs.store(op) }
    }

    #[inline(always)]
    fn operands(i: &Insn, kind: T) -> Self {
        Self { regs: Registers::of(i), count: i.a & 7, len: Length::new(i.c), direction: Direction::new(i.sf), post: Post::of(i), kind }
    }
}

pub(crate) fn decode_structure(word: u32) -> Decoded {
    if word & 0xbf20_0000 == 0x0c00_0000 {
        return Structure::<Multiple>::decode_multiple(word).map(Structure::<Multiple>::store);
    }
    if word & 0xbf00_0000 == 0x0d00_0000 {
        return Structure::<Single>::decode_single(word).map(Structure::<Single>::store);
    }
    rej!("load/store (unclassified: atomic/ld1/st2/...)")
}

impl Structure<Multiple> {
    fn decode_multiple(w: u32) -> Result<Self, &'static str> {
        if !bit(w, 23) && byte(w, 16, 5) != 0 {
            rej!("load/store multiple structures (Rm must be 0 without post-index)");
        }
        let (count, order) = match byte(w, 12, 4) {
            0 => (4, Order::Interleaved),
            2 => (4, Order::Consecutive),
            4 => (3, Order::Interleaved),
            6 => (3, Order::Consecutive),
            7 => (1, Order::Consecutive),
            8 => (2, Order::Interleaved),
            10 => (2, Order::Consecutive),
            _ => rej!("load/store multiple structures (reserved opcode)"),
        };
        let size = Size::new(byte(w, 10, 2));
        if order == Order::Interleaved && size == Size::Double && !bit(w, 30) {
            rej!("LD2/LD3/LD4/ST2/ST3/ST4 (1D reserved)");
        }
        let bytes = count * (8 << byte(w, 30, 1));
        Ok(Self::decode(w, count, bytes, Multiple { size, order }))
    }

    fn store(self) -> Insn {
        self.record(Op::VLDST, self.kind.size, self.kind.order.code())
    }

    #[inline(always)]
    pub(crate) fn of(i: &Insn) -> Self {
        Self::operands(i, Multiple { size: Size::new(i.b), order: Order::new(i.ra) })
    }
}

impl Structure<Single> {
    fn decode_single(w: u32) -> Result<Self, &'static str> {
        if !bit(w, 23) && byte(w, 16, 5) != 0 {
            rej!("load/store single structure (Rm must be 0 without post-index)");
        }
        let count = 1 + (byte(w, 13, 1) << 1) + byte(w, 21, 1);
        let selector = byte(w, 14, 2);
        let size = byte(w, 10, 2);
        let index = (byte(w, 30, 1) << 3) | byte(w, 10, 3);
        let (size, index, destination) = match selector {
            3 if !bit(w, 22) || bit(w, 12) => rej!("LDnR (reserved: store, or S set)"),
            3 => (Size::new(size), 0, Destination::Replicate),
            0 => (Size::Byte, index, Destination::Element),
            1 if size & 1 != 0 => rej!("load/store single structure (halfword, reserved size)"),
            1 => (Size::Half, index >> 1, Destination::Element),
            _ if size == 0 => (Size::Word, index >> 2, Destination::Element),
            _ if size == 1 && !bit(w, 12) => (Size::Double, index >> 3, Destination::Element),
            _ => rej!("load/store single structure (reserved size)"),
        };
        let bytes = count << size.code();
        Ok(Self::decode(w, count, bytes, Single { lane: Lane { size, index }, destination }))
    }

    fn store(self) -> Insn {
        Insn { imm: i64::from(self.kind.lane.index), ..self.record(Op::VLDSTS, self.kind.lane.size, self.kind.destination.code()) }
    }

    #[inline(always)]
    pub(crate) fn of(i: &Insn) -> Self {
        let lane = Lane { size: Size::new(i.b), index: low8(i.imm.cast_unsigned()) };
        Self::operands(i, Single { lane, destination: Destination::new(i.ra) })
    }
}

// Faults describe the entire structure. A missing frame retains the address
// of the first byte on the page whose frame the caller must supply.
#[cold]
fn whole_access(m: &mut Mem, addr: u64, total: u32) -> Flow {
    if m.cx.fault.code & FAULT_NO_FRAME == 0 {
        m.cx.fault.addr = addr;
    }
    m.cx.fault.size = total;
    Flow::MemFault
}

impl Structure<Multiple> {
    // Staging registers until the last read succeeds avoids a scratch array (wasm32 LD1 of four Q registers, 0.71x).
    #[inline(always)]
    fn load_q(self, st: &mut CpuState, m: &mut Mem, addr: u64) -> Option<()> {
        let first = self.regs.rd;
        let a = Quad::load(m, addr)?;
        if self.count >= 2 {
            let b = Quad::load(m, addr.wrapping_add(16))?;
            if self.count >= 3 {
                let c = Quad::load(m, addr.wrapping_add(32))?;
                if self.count == 4 {
                    Quad::load(m, addr.wrapping_add(48))?.write(st, reg(first, 3));
                }
                c.write(st, reg(first, 2));
            }
            b.write(st, reg(first, 1));
        }
        a.write(st, first);
        Some(())
    }

    #[inline(always)]
    fn store_q(self, st: &CpuState, m: &mut Mem, addr: u64) -> bool {
        let read = |n| Quad::read(st, reg(self.regs.rd, n));
        read(0).store(m, addr)
            && (self.count < 2 || read(1).store(m, addr.wrapping_add(16)))
            && (self.count < 3 || read(2).store(m, addr.wrapping_add(32)))
            && (self.count < 4 || read(3).store(m, addr.wrapping_add(48)))
    }

    // Two D registers form one access, including for a hook or a page fault.
    #[inline(always)]
    fn load_d(self, st: &mut CpuState, m: &mut Mem, addr: u64) -> Option<()> {
        let first = self.regs.rd;
        if self.count == 1 {
            u64::load(m, addr)?.write(st, first);
        } else {
            let (a, b) = lanes::split(&Quad::load(m, addr)?);
            if self.count == 4 {
                let (c, d) = lanes::split(&Quad::load(m, addr.wrapping_add(16))?);
                c.write(st, reg(first, 2));
                d.write(st, reg(first, 3));
            } else if self.count == 3 {
                u64::load(m, addr.wrapping_add(16))?.write(st, reg(first, 2));
            }
            a.write(st, first);
            b.write(st, reg(first, 1));
        }
        Some(())
    }

    #[inline(always)]
    fn store_d(self, st: &CpuState, m: &mut Mem, addr: u64) -> bool {
        let read = |n| u64::read(st, reg(self.regs.rd, n));
        if self.count == 1 {
            return read(0).store(m, addr);
        }
        if !lanes::join((read(0), read(1))).store(m, addr) {
            return false;
        }
        let next = addr.wrapping_add(16);
        match self.count {
            4 => lanes::join((read(2), read(3))).store(m, next),
            3 => read(2).store(m, next),
            _ => true,
        }
    }
}

#[inline(never)]
pub fn vldst(i: &Insn, st: &mut CpuState, m: &mut Mem) -> Flow {
    let op = Structure::<Multiple>::of(i);
    let addr = st.x_or_sp(op.regs.rn);
    let total = u32::from(op.count) * (8 << op.len.code());
    let ok = match (op.kind.order, op.len, op.direction) {
        (Order::Interleaved, _, _) => op.interleaved(st, m, addr),
        (_, Length::Q128, Direction::Load) => op.load_q(st, m, addr).is_some(),
        (_, Length::Q128, Direction::Store) => op.store_q(st, m, addr),
        (_, Length::D64, Direction::Load) => op.load_d(st, m, addr).is_some(),
        (_, Length::D64, Direction::Store) => op.store_d(st, m, addr),
    };
    if !ok {
        return whole_access(m, addr, total);
    }
    op.post.apply(st, op.regs, addr);
    Flow::Next
}

impl Structure<Multiple> {
    #[inline(never)]
    fn interleaved(self, st: &mut CpuState, m: &mut Mem, addr: u64) -> bool {
        let mut pieces = [[0u8; 16]; 4];
        let total = u32::from(self.count) * (8 << self.len.code());
        if self.direction == Direction::Load {
            for (offset, piece) in (0..total).step_by(16).zip(&mut pieces) {
                let Some(value) = m.read_piece(addr.wrapping_add(u64::from(offset)), (total - offset).min(16)) else { return false };
                *piece = value;
            }
        }
        match self.kind.size {
            Size::Byte => self.transpose::<1>(st, &mut pieces),
            Size::Half => self.transpose::<2>(st, &mut pieces),
            Size::Word => self.transpose::<4>(st, &mut pieces),
            Size::Double => self.transpose::<8>(st, &mut pieces),
        }
        if self.direction == Direction::Store {
            for (offset, piece) in (0..total).step_by(16).zip(&pieces) {
                if !m.write_piece(addr.wrapping_add(u64::from(offset)), piece, (total - offset).min(16)) {
                    return false;
                }
            }
        }
        true
    }

    // Lane e of register r occupies element e * count + r in memory.
    #[inline(always)]
    fn transpose<const N: usize>(self, st: &mut CpuState, pieces: &mut [Quad; 4]) {
        let bytes = 8usize << self.len.code();
        let (memory, _) = pieces.as_flattened_mut().as_chunks_mut::<N>();
        for r in 0..self.count {
            let register = reg(self.regs.rd, r);
            let elements = memory.iter_mut().skip(usize::from(r)).step_by(usize::from(self.count.max(1)));
            match self.direction {
                Direction::Load => {
                    let mut value = [0u8; 16];
                    for (lane, source) in value.as_chunks_mut::<N>().0.iter_mut().take(bytes / N).zip(elements) {
                        *lane = *source;
                    }
                    st.set_v(register, value);
                }
                Direction::Store => {
                    let value = st.v(register);
                    for (lane, target) in value.as_chunks::<N>().0.iter().take(bytes / N).zip(elements) {
                        *target = *lane;
                    }
                }
            }
        }
    }
}

impl Structure<Single> {
    #[inline(always)]
    fn load(self, st: &mut CpuState, m: &mut Mem, addr: u64) -> Option<()> {
        let lane = self.kind.lane;
        let total = u32::from(self.count) << lane.size.code();
        let first = lanes::split(&m.read_piece(addr, total.min(16))?);
        let second = if total > 16 { lanes::split(&m.read_piece(addr.wrapping_add(16), total - 16)?) } else { (0, 0) };
        for r in 0..self.count {
            let register = reg(self.regs.rd, r);
            let source = Lane { index: r, ..lane };
            let e = source.get(if source.offset() < 16 { first } else { second });
            let value = match self.kind.destination {
                Destination::Replicate => lane.repeat(e, self.len),
                Destination::Element => lane.put(st.v_pair(register), e),
            };
            st.set_v_pair(register, value);
        }
        Some(())
    }

    #[inline(always)]
    fn store_lanes(self, st: &CpuState, m: &mut Mem, addr: u64) -> bool {
        let lane = self.kind.lane;
        let total = u32::from(self.count) << lane.size.code();
        let (mut first, mut second) = ((0, 0), (0, 0));
        for r in 0..self.count {
            let e = lane.get(st.v_pair(reg(self.regs.rd, r)));
            let target = Lane { index: r, ..lane };
            let pair = if target.offset() < 16 { &mut first } else { &mut second };
            *pair = target.put(*pair, e);
        }
        m.write_piece(addr, &lanes::join(first), total.min(16))
            && (total <= 16 || m.write_piece(addr.wrapping_add(16), &lanes::join(second), total - 16))
    }
}

#[inline(never)]
pub fn vldsts(i: &Insn, st: &mut CpuState, m: &mut Mem) -> Flow {
    let op = Structure::<Single>::of(i);
    let lane = op.kind.lane;
    let addr = st.x_or_sp(op.regs.rn);
    let ok = match op.direction {
        Direction::Load => op.load(st, m, addr).is_some(),
        Direction::Store => op.store_lanes(st, m, addr),
    };
    if !ok {
        return whole_access(m, addr, u32::from(op.count) << lane.size.code());
    }
    op.post.apply(st, op.regs, addr);
    Flow::Next
}

#[cfg_attr(target_arch = "wasm32", inline(always))]
pub(crate) fn decode(w: u32) -> Decoded {
    if w & 0x9ff8_0400 == 0x0f00_0400 {
        return Immediate::decode(w);
    }
    if w & 0x9f80_0400 == 0x0f00_0400 || w & 0xdf80_0400 == 0x5f00_0400 {
        return simd_int::shift(w);
    }
    if w & 0x9f20_0400 == 0x0e20_0400 || w & 0xdf20_0400 == 0x5e20_0400 {
        return same(w);
    }
    if w & 0x9f3e_0c00 == 0x0e20_0800 {
        return misc(w);
    }
    if w & 0xdf3e_0c00 == 0x5e20_0800 {
        return simd_int::misc(w);
    }
    decode_other(w)
}

fn decode_other(w: u32) -> Decoded {
    if w & 0xffff_fc00 == 0x5ef1_b800 {
        let mut i = Insn::fields(w);
        ok!(i, VADDPS);
    }
    if w & 0xbf20_8c00 == 0x0e00_0800 {
        return lanes::Permute::decode(w).map(lanes::Permute::store);
    }
    if w & 0x9f3e_0c00 == 0x0e30_0800 {
        return simd_int::across(w);
    }
    if w & 0xbf20_8c00 == 0x0e00_0000 {
        return Ok(Table::decode(w).store());
    }
    if w & 0x9f20_0c00 == 0x0e20_0000 {
        return simd_int::different(w);
    }
    if (w & 0x9f00_0400 == 0x0f00_0000 || w & 0xdf00_0400 == 0x5f00_0000) && !matches!(byte(w, 12, 4), 1 | 5 | 9) {
        return simd_int::element(w);
    }
    if w & 0xbfe0_8400 == 0x2e00_0000 {
        return lanes::Extract::decode(w).map(lanes::Extract::store);
    }
    if w & 0xbf00_f400 == 0x0f00_9000 || w & 0xff00_f400 == 0x5f00_9000 {
        return Float::element(w);
    }
    CopyLane::decode(w)
}

fn same(w: u32) -> Decoded {
    let opcode = byte(w, 11, 5);
    if opcode < 24 && opcode != 3 {
        return simd_int::same(w);
    }
    if bit(w, 28) {
        rej!("scalar three-same (floating point)");
    }
    let operands = Binary::decode(w);
    let size = byte(w, 22, 2);
    let u = bit(w, 29);
    if opcode == 3 {
        return match (u, size) {
            (false, _) => Ok(operands.logical(Logic::new(size))),
            (true, 0) => Ok(operands.logical(Logic::Eor)),
            (true, 2) => Ok(Insn { b: 2, ..operands.store(Op::VBIT) }),
            _ => rej!("vector three-same (variant)"),
        };
    }
    if (25..=28).contains(&opcode) && size & 1 != 0 && operands.len == Length::D64 {
        rej!("vector FP three-same (2D with Q=0 reserved)");
    }
    let op = match (u, opcode, size & 2) {
        (true, 27, 0) => Op::VFMUL,
        (false, 26, 0) => Op::VFADD,
        (false, 26, _) => Op::VFSUB,
        (false, 25, 0) => Op::VFMLA,
        _ => rej!("vector three-same (variant)"),
    };
    Ok(Float::vector(operands, fp::Precision::new(size)).store(op))
}

fn misc(w: u32) -> Decoded {
    let opcode = byte(w, 12, 5);
    if matches!(opcode,0..=11|18..=20) {
        return simd_int::misc(w);
    }
    // Other FP conversions and comparisons are registered classes.
    if bit(w, 29) || opcode != 14 || !bit(w, 23) {
        rej!("vector two-reg misc (variant)");
    }
    if bit(w, 22) && !bit(w, 30) {
        rej!("FCMLT0 (2D with Q=0 reserved)");
    }
    Ok(Float::vector(Binary::decode(w), fp::Precision::new(byte(w, 22, 1))).store(Op::VFCMLT0))
}

operand!(Combine, 1, Clear = 0, Set = 1);

#[derive(Clone, Copy)]
pub(crate) struct Immediate {
    pub(crate) regs: Registers,
    pub(crate) len: Length,
    pub(crate) value: u64,
}

impl Immediate {
    fn decode(w: u32) -> Decoded {
        let mode = byte(w, 12, 4);
        let invert = bit(w, 29);
        let imm = (range(w, 18, 16) << 5) | range(w, 9, 5);
        let len = Length::new(byte(w, 30, 1));
        let value = match mode {
            15 if bit(w, 11) => rej!("FMOV vector (half precision)"),
            15 if invert && len == Length::D64 => rej!("FMOV vector 2D (Q=0 reserved)"),
            15 if invert => vfp_expand(1, imm),
            15 => lanes::rep(vfp_expand(0, imm), L::new(2)),
            14 if invert => {
                let mut mask = 0;
                for n in 0..8 {
                    if bit(imm, n) {
                        mask |= 0xff << (8 * n);
                    }
                }
                mask
            }
            14 => lanes::rep(u64::from(imm), L::new(0)),
            12 | 13 => {
                let shift = if mode == 12 { 8 } else { 16 };
                lanes::rep((u64::from(imm) << shift) | ones(shift), L::new(2))
            }
            8..=11 => lanes::rep(u64::from(imm) << (8 * ((mode >> 1) & 1)), L::new(1)),
            _ => lanes::rep(u64::from(imm) << (8 * (mode >> 1)), L::new(2)),
        };
        let op = Self { regs: Registers::decode(w), len, value };
        if mode < 12 && mode & 1 != 0 {
            return Ok(op.store_logic(if invert { Combine::Clear } else { Combine::Set }));
        }
        let value = if mode < 14 && invert { !value } else { value };
        Ok(Self { value, ..op }.store())
    }

    fn store(self) -> Insn {
        Insn { a: self.len.code(), imm: self.value.cast_signed(), ..self.regs.store(Op::VMOVI) }
    }

    pub(crate) fn logic_of(i: &Insn) -> (Self, Combine) {
        (Self::of(i), Combine::new(i.b))
    }

    fn store_logic(self, kind: Combine) -> Insn {
        Insn { op: Op::VLOGI, b: kind.code(), ..self.store() }
    }

    #[inline(always)]
    pub(crate) fn of(i: &Insn) -> Self {
        Self { regs: Registers::of(i), len: Length::new(i.a), value: i.imm.cast_unsigned() }
    }
}

#[inline(always)]
pub fn vmovi(i: &Insn, st: &mut CpuState) -> Flow {
    let Immediate { regs, len, value } = Immediate::of(i);
    st.set_v_pair(regs.rd, vector(len, value, value));
    Flow::Next
}

impl Immediate {
    // Specializing the operation and length took 0.71–0.74x on native ORR and BIC.
    #[cfg_attr(target_arch = "aarch64", inline(never))]
    #[cfg_attr(not(target_arch = "aarch64"), inline(always))]
    fn combine<const Q: bool>(self, st: &mut CpuState, apply: impl Fn(u64, u64) -> u64) {
        let Self { regs, value, .. } = self;
        let (lo, hi) = st.v_pair(regs.rd);
        st.set_v_pair(regs.rd, (apply(lo, value), if Q { apply(hi, value) } else { 0 }));
    }
}

#[inline(always)]
pub fn vlogi(i: &Insn, st: &mut CpuState) -> Flow {
    let clear = |d: u64, v: u64| d & !v;
    let set = |d: u64, v: u64| d | v;
    let (op, kind) = Immediate::logic_of(i);
    match (kind, op.len) {
        (Combine::Clear, Length::D64) => op.combine::<false>(st, clear),
        (Combine::Set, Length::D64) => op.combine::<false>(st, set),
        (Combine::Clear, Length::Q128) => op.combine::<true>(st, clear),
        (Combine::Set, Length::Q128) => op.combine::<true>(st, set),
    }
    Flow::Next
}

#[derive(Clone, Copy)]
enum Move {
    Signed(Width),
    Unsigned(Width),
    Duplicate(Length),
    Broadcast(Length),
    Scalar,
    Insert(u8),
    General,
}

#[derive(Clone, Copy)]
pub(crate) struct CopyLane {
    pub(crate) regs: Registers,
    pub(crate) lane: Lane,
}

impl CopyLane {
    fn decode(w: u32) -> Decoded {
        let imm = byte(w, 16, 5);
        let shift = low8(u64::from(imm.trailing_zeros()));
        let width = Width::new(byte(w, 30, 1));
        let kind = if w & 0xbfe0_fc00 == 0x0e00_2c00 {
            if imm == 0 {
                rej!("SMOV (reserved)");
            }
            if shift > 2 || (shift == 2 && width == Width::W32) {
                rej!("SMOV (reserved size)");
            }
            Move::Signed(width)
        } else if w & 0xffe0_fc00 == 0x5e00_0400 {
            if shift > 3 {
                rej!("DUP scalar (reserved)");
            }
            Move::Scalar
        } else if w & 0xffe0_8400 == 0x6e00_0400 {
            if shift > 3 {
                rej!("INS element (reserved)");
            }
            Move::Insert(byte(w, 11, 4) >> shift)
        } else if w & 0xffe0_fc00 == 0x4e00_1c00 {
            if shift > 3 {
                rej!("INS general (reserved)");
            }
            Move::General
        } else if w & 0xbfe0_fc00 == 0x0e00_3c00 {
            if imm == 0 {
                rej!("UMOV (reserved)");
            }
            if shift > 3 || ((width == Width::X64) != (shift == 3)) {
                rej!("UMOV (reserved size)");
            }
            Move::Unsigned(width)
        } else {
            Self::duplicate(w, imm, shift)?
        };
        let lane = Lane { size: Size::new(shift), index: imm >> (shift + 1) };
        Ok(Self { regs: Registers::decode(w), lane }.store(kind))
    }

    fn duplicate(w: u32, imm: u8, shift: u8) -> Result<Move, &'static str> {
        let len = Length::new(byte(w, 30, 1));
        let kind = if w & 0xbfe0_fc00 == 0x0e00_0c00 {
            if shift > 3 || (shift == 3 && len == Length::D64) {
                rej!("DUP general (reserved)");
            }
            Move::Broadcast(len)
        } else if w & 0xbfe0_8400 == 0x0e00_0400 {
            if byte(w, 11, 4) != 0 || imm == 0 {
                rej!("DUP element/general (variant)");
            }
            if shift > 3 || (shift == 3 && len == Length::D64) {
                rej!("DUP (reserved)");
            }
            Move::Duplicate(len)
        } else {
            rej!("unclassified encoding");
        };
        Ok(kind)
    }

    fn store(self, kind: Move) -> Insn {
        let (op, b, sf, imm2) = match kind {
            Move::Signed(width) => (Op::VSMOV, 0, width.code(), 0),
            Move::Unsigned(width) => (Op::VUMOV, 0, width.code(), 0),
            Move::Broadcast(len) => (Op::VDUPG, len.code(), 0, 0),
            Move::Duplicate(len) => (Op::VDUPE, len.code(), 0, 0),
            Move::Scalar => (Op::VDUPS, 0, 0, 0),
            Move::Insert(source) => (Op::VINSE, 0, 0, i64::from(source)),
            Move::General => (Op::VINSG, 0, 0, 0),
        };
        let imm = if matches!(kind, Move::Broadcast(_)) { 0 } else { i64::from(self.lane.index) };
        Insn { a: self.lane.size.code(), b, sf, imm, imm2, ..self.regs.store(op) }
    }

    #[inline(always)]
    pub(crate) fn of(i: &Insn) -> Self {
        Self { regs: Registers::of(i), lane: Lane { size: Size::new(i.a), index: low8(i.imm.cast_unsigned()) } }
    }

    #[inline(always)]
    pub(crate) fn duplicate_of(i: &Insn) -> (Self, Length) {
        (Self::of(i), Length::new(i.b))
    }

    #[inline(always)]
    pub(crate) fn insert_of(i: &Insn) -> (Self, Lane) {
        let op = Self::of(i);
        (op, Lane { index: low8(i.imm2.cast_unsigned()), ..op.lane })
    }

    #[inline(always)]
    pub(crate) fn signed_of(i: &Insn) -> (Self, Width) {
        (Self::of(i), Width::new(i.sf))
    }

    #[inline(always)]
    fn source(self, st: &CpuState) -> u64 {
        self.lane.get(st.v_pair(self.regs.rn))
    }

    #[inline(always)]
    fn insert(self, st: &mut CpuState, value: u64) -> Flow {
        let rd = self.regs.rd;
        st.set_v_pair(rd, self.lane.put(st.v_pair(rd), value));
        Flow::Next
    }
}

#[inline(always)]
pub fn vdupg(i: &Insn, st: &mut CpuState) -> Flow {
    let (CopyLane { regs, lane }, len) = CopyLane::duplicate_of(i);
    st.set_v_pair(regs.rd, lane.repeat(st.x_or_zero(regs.rn), len));
    Flow::Next
}

#[inline(always)]
pub fn vdupe(i: &Insn, st: &mut CpuState) -> Flow {
    let (op, len) = CopyLane::duplicate_of(i);
    // A fixed multiplier per element size took 0.82x on native DUP by element.
    let source = op.source(st);
    let half = match op.lane.size {
        Size::Byte => source.wrapping_mul(0x0101_0101_0101_0101),
        Size::Half => source.wrapping_mul(0x0001_0001_0001_0001),
        Size::Word => source | (source << 32),
        Size::Double => source,
    };
    st.set_v_pair(op.regs.rd, vector(len, half, half));
    Flow::Next
}

#[inline(always)]
pub fn vdups(i: &Insn, st: &mut CpuState) -> Flow {
    let op = CopyLane::of(i);
    st.set_v_pair(op.regs.rd, (op.source(st), 0));
    Flow::Next
}

#[inline(always)]
pub fn vinse(i: &Insn, st: &mut CpuState) -> Flow {
    let (op, source) = CopyLane::insert_of(i);
    op.insert(st, source.get(st.v_pair(op.regs.rn)))
}

#[inline(always)]
pub fn vinsg(i: &Insn, st: &mut CpuState) -> Flow {
    let op = CopyLane::of(i);
    op.insert(st, st.x_or_zero(op.regs.rn))
}

#[inline(always)]
pub fn vumov(i: &Insn, st: &mut CpuState) -> Flow {
    let op = CopyLane::of(i);
    st.set_x_or_zero(op.regs.rd, op.source(st));
    Flow::Next
}

#[inline(always)]
pub fn vsmov(i: &Insn, st: &mut CpuState) -> Flow {
    let (op, width) = CopyLane::signed_of(i);
    let value = sign_extend(op.source(st), op.lane.size.bits()).cast_unsigned();
    st.set_x_or_zero(op.regs.rd, width.truncate(value));
    Flow::Next
}

#[inline(always)]
pub fn vaddps(i: &Insn, st: &mut CpuState) -> Flow {
    let regs = Registers::of(i);
    let (lo, hi) = st.v_pair(regs.rn);
    st.set_v_pair(regs.rd, (lo.wrapping_add(hi), 0));
    Flow::Next
}

#[inline(always)]
pub fn vext(i: &Insn, st: &mut CpuState) -> Flow {
    lanes::Extract::of(i).exec(st)
}

#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
pub fn vperm(i: &Insn, st: &mut CpuState) -> Flow {
    lanes::Permute::of(i).exec(st)
}

operand!(Logic, 7, And = 0, Bic = 1, Orr = 2, Orn = 3, Eor = 4);
operand!(Miss, 1, Zero = 0, Keep = 1);

#[derive(Clone, Copy)]
pub(crate) struct Binary {
    pub(crate) regs: Registers,
    pub(crate) len: Length,
}

impl Binary {
    fn decode(word: u32) -> Self {
        Self { regs: Registers::decode(word), len: Length::new(byte(word, 30, 1)) }
    }

    fn store(self, op: Op) -> Insn {
        Insn { c: self.len.code(), ..self.regs.store(op) }
    }

    #[inline(always)]
    pub(crate) fn of(i: &Insn) -> Self {
        Self { regs: Registers::of(i), len: Length::new(i.c) }
    }

    #[inline(always)]
    pub(crate) fn logic_of(i: &Insn) -> (Self, Logic) {
        (Self::of(i), Logic::new(i.a.wrapping_sub(2)))
    }

    fn logical(self, kind: Logic) -> Insn {
        Insn { a: 2 + kind.code(), ..self.store(Op::VBIN) }
    }
}

#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
pub fn vbit(i: &Insn, st: &mut CpuState) -> Flow {
    let Binary { regs, len } = Binary::of(i);
    let d = u128::from_le_bytes(st.v(regs.rd));
    let n = u128::from_le_bytes(st.v(regs.rn));
    let m = u128::from_le_bytes(st.v(regs.rm));
    let result = (d & !m) | (n & m);
    let result = if len == Length::Q128 { result } else { result & u128::from(u64::MAX) };
    st.set_v(regs.rd, result.to_le_bytes());
    Flow::Next
}

#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
pub fn vbin(i: &Insn, st: &mut CpuState) -> Flow {
    let (Binary { regs, len }, logic) = Binary::logic_of(i);
    let (a, b) = st.v_pair(regs.rn);
    let (x, y) = st.v_pair(regs.rm);
    let result = match logic {
        Logic::And => vector(len, a & x, b & y),
        Logic::Bic => vector(len, a & !x, b & !y),
        Logic::Orr => vector(len, a | x, b | y),
        Logic::Orn => vector(len, a | !x, b | !y),
        Logic::Eor => vector(len, a ^ x, b ^ y),
    };
    st.set_v_pair(regs.rd, result);
    Flow::Next
}

#[derive(Clone, Copy)]
pub(crate) struct Table {
    pub(crate) operands: Binary,
    pub(crate) count: u8,
    pub(crate) miss: Miss,
}

impl Table {
    fn decode(w: u32) -> Self {
        Self { operands: Binary::decode(w), count: byte(w, 13, 2) + 1, miss: Miss::new(byte(w, 12, 1)) }
    }

    fn store(self) -> Insn {
        Insn { a: self.count, b: self.miss.code(), ..self.operands.store(Op::VTBL) }
    }

    pub(crate) fn of(i: &Insn) -> Self {
        Self { operands: Binary::of(i), count: i.a, miss: Miss::new(i.b) }
    }
}

#[inline(never)]
pub fn vtbl(i: &Insn, st: &mut CpuState) -> Flow {
    let Table { operands: Binary { regs, len }, count, miss } = Table::of(i);
    let read = |n| st.v(reg(regs.rn, n));
    let table = [read(0), read(1), read(2), read(3)];
    let fallback = if miss == Miss::Keep { st.v_pair(regs.rd) } else { (0, 0) };
    let indices = st.v_pair(regs.rm);
    let limit = u64::from(count & 7) << 4;
    // Testing eight index bytes together took 0.61x on native TBX and 0.71x on wasm32.
    let lookup = |x: u64, old: u64| {
        let mut bytes = [0; 8];
        for (out, k) in bytes.iter_mut().zip(x.to_le_bytes()) {
            *out = table.as_flattened().get(usize::from(k & 63)).copied().unwrap_or_default();
        }
        // Adding 128 - limit to the low seven bits cannot carry between bytes.
        let high = 0x8080_8080_8080_8080;
        let out = x | ((x & !high) + ((128 - limit) * 0x0101_0101_0101_0101));
        let mask = ((out & high) >> 7) * 255;
        (u64::from_le_bytes(bytes) & !mask) | (old & mask)
    };
    let lo = lookup(indices.0, fallback.0);
    let hi = if len == Length::Q128 { lookup(indices.1, fallback.1) } else { 0 };
    st.set_v_pair(regs.rd, (lo, hi));
    Flow::Next
}

#[inline(always)]
pub(crate) fn lane32(b: &[u8; 16], k: usize) -> u64 {
    simd_int::ldn(b, 4 * k, 4)
}

#[inline(always)]
pub(crate) fn put32(b: &mut [u8; 16], k: usize, v: u64) {
    simd_int::stn(b, 4 * k, 4, v)
}

#[derive(Clone, Copy)]
pub(crate) struct Float {
    pub(crate) operands: Binary,
    pub(crate) precision: fp::Precision,
    pub(crate) mode: Mode,
    pub(crate) index: u8,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Arithmetic {
    Add,
    Sub,
    LessZero,
    Multiply,
    Accumulate,
}

impl Float {
    fn vector(operands: Binary, precision: fp::Precision) -> Self {
        Self { operands, precision, mode: Mode::Vector, index: 0 }
    }

    fn element(w: u32) -> Decoded {
        if !bit(w, 23) {
            rej!("FMUL by element (half precision)");
        }
        let precision = fp::Precision::new(byte(w, 22, 1));
        let mut operands = Binary::decode(w);
        let mode = Mode::new(byte(w, 28, 1));
        let h = byte(w, 11, 1);
        let index = match precision {
            fp::Precision::Double if bit(w, 21) => rej!("FMUL by element (reserved L)"),
            fp::Precision::Double if mode == Mode::Vector && operands.len == Length::D64 => rej!("FMUL by element 2D (Q=0 reserved)"),
            fp::Precision::Double => h,
            fp::Precision::Single => (h << 1) | byte(w, 21, 1),
        };
        if mode == Mode::Scalar {
            operands.len = Length::D64;
        }
        Ok(Self { operands, precision, mode, index }.store(Op::VFMULE))
    }

    fn store(self, op: Op) -> Insn {
        Insn { a: self.mode.code(), b: self.precision.code(), imm: i64::from(self.index), ..self.operands.store(op) }
    }

    #[inline(always)]
    pub(crate) fn of(i: &Insn) -> Self {
        Self::vector(Binary::of(i), fp::Precision::new(i.b))
    }

    #[inline(always)]
    pub(crate) fn element_of(i: &Insn) -> Self {
        Self { mode: Mode::new(i.a), index: low8(i.imm.cast_unsigned()), ..Self::of(i) }
    }

    #[inline(always)]
    fn multiplier(self, st: &CpuState) -> W {
        let source = st.v_pair(self.operands.regs.rm);
        match self.precision {
            fp::Precision::Single => fp::every_lane(Lane { size: Size::Word, index: self.index }.get(source)),
            fp::Precision::Double => {
                let value = Length::new(self.index).half(source);
                (value, value)
            }
        }
    }

    // A fixed length in the single-precision kernel took 0.80–0.93x on native FMUL and 0.70–0.79x on wasm32.
    #[inline(always)]
    fn singles<const MUL: bool>(self, st: &mut CpuState, m: W) -> bool {
        let Binary { regs, len } = self.operands;
        if self.precision != fp::Precision::Single {
            return false;
        }
        match len {
            Length::D64 => fp::vector_singles(st, regs.rd.number(), regs.rn.number(), m, 0, false, MUL),
            Length::Q128 => fp::vector_singles(st, regs.rd.number(), regs.rn.number(), m, 0, true, MUL),
        }
    }

    #[inline(always)]
    fn multiply(self, st: &mut CpuState, m: W) -> Flow {
        if self.singles::<true>(st, m) {
            return Flow::Next;
        }
        self.product(st, m)
    }

    #[inline(never)]
    fn product(self, st: &mut CpuState, m: W) -> Flow {
        self.lanes(st, Arithmetic::Multiply, m)
    }

    #[inline(always)]
    fn lanes(self, st: &mut CpuState, op: Arithmetic, m: W) -> Flow {
        let Binary { regs, len } = self.operands;
        let n = st.v_pair(regs.rn);
        let d = if op == Arithmetic::Accumulate { st.v_pair(regs.rd) } else { (0, 0) };
        let mut fl = fp_env(st);
        let mut half = |x: u64, y: u64, z: u64| {
            if self.precision == fp::Precision::Double {
                return op.apply::<true>((x, y, z), &mut fl);
            }
            let lo = op.apply::<false>((u64::from(low32(x)), u64::from(low32(y)), u64::from(low32(z))), &mut fl);
            let hi = op.apply::<false>((x >> 32, y >> 32, z >> 32), &mut fl);
            lo | (hi << 32)
        };
        let lo = half(n.0, m.0, d.0);
        let hi = if len == Length::Q128 { half(n.1, m.1, d.1) } else { 0 };
        fp_done(st, fl);
        st.set_v_pair(regs.rd, (lo, hi));
        Flow::Next
    }
}

impl Arithmetic {
    #[inline(always)]
    fn apply<const D: bool>(self, (x, y, d): (u64, u64, u64), fl: &mut u32) -> u64 {
        match self {
            Self::Multiply => fp::arith::<D>(0, x, y, fl),
            Self::Accumulate => fp::fma::<D>(x, y, d, fl),
            Self::Add | Self::Sub => {
                let x = fp::fz::<D>(x, fl);
                let y = fp::fz::<D>(y, fl);
                fp::arith::<D>(if self == Self::Add { 2 } else { 3 }, x, y, fl)
            }
            Self::LessZero => {
                // FCMLT signals Invalid Operation even for a quiet NaN.
                let x = fp::fz::<D>(x, fl);
                if fp::isnan::<D>(x) {
                    *fl |= FPSR_IOC;
                    0
                } else if fp::cmp::<D>(x, 0) < 0 {
                    if D {
                        u64::MAX
                    } else {
                        u64::from(u32::MAX)
                    }
                } else {
                    0
                }
            }
        }
    }
}

#[inline(never)]
pub fn vfadd(i: &Insn, st: &mut CpuState) -> Flow {
    let op = Float::of(i);
    op.lanes(st, Arithmetic::Add, st.v_pair(op.operands.regs.rm))
}

#[inline(never)]
pub fn vfsub(i: &Insn, st: &mut CpuState) -> Flow {
    let op = Float::of(i);
    op.lanes(st, Arithmetic::Sub, st.v_pair(op.operands.regs.rm))
}

#[inline(never)]
pub fn vfcmlt0(i: &Insn, st: &mut CpuState) -> Flow {
    Float::of(i).lanes(st, Arithmetic::LessZero, (0, 0))
}

#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
pub fn vfmule(i: &Insn, st: &mut CpuState) -> Flow {
    let op = Float::element_of(i);
    if op.mode == Mode::Scalar && op.precision == fp::Precision::Single {
        let regs = op.operands.regs;
        let n = u64::from(low32(st.v_pair(regs.rn).0));
        let m = lane32(&st.v(regs.rm), usize::from(op.index));
        let mut fl = fp_env(st);
        let mut result = [0; 16];
        put32(&mut result, 0, fp::arith::<false>(0, n, m, &mut fl));
        fp_done(st, fl);
        st.set_v(regs.rd, result);
        return Flow::Next;
    }
    op.multiply(st, op.multiplier(st))
}

#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
pub fn vfmul(i: &Insn, st: &mut CpuState) -> Flow {
    let op = Float::of(i);
    op.multiply(st, st.v_pair(op.operands.regs.rm))
}

#[inline(never)]
pub fn vfmla(i: &Insn, st: &mut CpuState) -> Flow {
    let op = Float::of(i);
    let regs = op.operands.regs;
    let m = st.v_pair(regs.rm);
    // With integer arithmetic, lane-wise FMA took 0.75–0.86x the packed path on wasm32.
    if cfg!(feature = "wasm-float") && op.singles::<false>(st, m) {
        return Flow::Next;
    }
    op.lanes(st, Arithmetic::Accumulate, m)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Engine, Error, Event, FaultKind, Prot, RunFlags, YieldReason};

    #[test]
    fn four_register_load_commits_only_after_last_piece() -> Result<(), Error> {
        let engine = Engine::new()?;
        let pc = 0x10000;
        let addr = 0x20fd0;
        let last = Reg::new(31);
        let insn = 0x4cdf_23ffu32; // LD1 {V31.16B-V2.16B}, [SP], #64
        engine.map(pc, 4096, Prot::R | Prot::X)?;
        engine.map(0x20000, 4096, Prot::R | Prot::W)?;
        engine.write(pc, &insn.to_le_bytes())?;
        let mut cpu = engine.new_cpu()?;
        cpu.state().pc = pc;
        cpu.state().set_x_or_sp(last, addr);
        for n in 0..4 {
            cpu.state().set_v(reg(last, n), [n + 1; 16]);
        }
        let fault = Event::Fault { fault: FaultKind::Read, protection: false, addr, size: 64, insn };
        assert_eq!(cpu.run(1, RunFlags::EXACT)?, fault);
        assert_eq!(cpu.state().x_or_sp(last), addr);
        for n in 0..4 {
            assert_eq!(cpu.state().v(reg(last, n)), [n + 1; 16]);
        }
        engine.map(0x21000, 4096, Prot::R | Prot::W)?;
        for n in 0..4u8 {
            engine.write(addr + u64::from(n) * 16, &[n + 5; 16])?;
        }
        assert_eq!(cpu.run(1, RunFlags::EXACT)?, Event::Yield(YieldReason::Budget));
        assert_eq!(cpu.state().x_or_sp(last), addr + 64);
        for n in 0..4 {
            assert_eq!(cpu.state().v(reg(last, n)), [n + 5; 16]);
        }
        Ok(())
    }

    #[test]
    fn three_lane_store_checks_the_whole_span() -> Result<(), Error> {
        let engine = Engine::new()?;
        let pc = 0x10000;
        let last = Reg::new(31);
        engine.map(pc, 4096, Prot::R | Prot::X)?;
        engine.map(0x20000, 4096, Prot::R | Prot::W)?;
        engine.map(0x21000, 4096, Prot::R)?;
        for (insn, bytes) in [(0x0d00_23ffu32, 3), (0x0d00_63ff, 6), (0x0d00_a3ff, 12)] {
            engine.write(pc, &insn.to_le_bytes())?;
            let mut cpu = engine.new_cpu()?;
            let addr = 0x21001 - u64::from(bytes);
            cpu.state().pc = pc;
            cpu.state().set_x_or_sp(last, addr);
            for n in 0..3 {
                cpu.state().set_v(reg(last, n), [n + 1; 16]);
            }
            let fault = Event::Fault { fault: FaultKind::Write, protection: true, addr, size: bytes, insn };
            assert_eq!(cpu.run(1, RunFlags::EXACT)?, fault);
            let mut memory = [0; 12];
            engine.read(addr, &mut memory)?;
            assert_eq!(memory, [0; 12]);
        }
        Ok(())
    }

    #[test]
    fn permute_selects_source_lanes() -> Result<(), Error> {
        use lanes::Shuffle::{Transpose, Unzip, Zip};
        let engine = Engine::new()?;
        let mut cpu = engine.new_cpu()?;
        let st = cpu.state();
        let regs = Registers::decode(0x4e02_283f);
        st.set_v(regs.rn, core::array::from_fn(|i| u8::try_from(i).unwrap_or_default()));
        st.set_v(regs.rm, core::array::from_fn(|i| 16 + u8::try_from(i).unwrap_or_default()));
        for (length, bytes) in [(Length::D64, 8u8), (Length::Q128, 16)] {
            for size in 0..=length.code() + 2 {
                let width = 1 << size;
                let half = bytes / width / 2;
                for part in [0, 1] {
                    for kind in [Unzip, Transpose, Zip] {
                        let op = lanes::Permute { regs, kind, length, size: Size::new(size), part: lanes::Part::new(part) };
                        let mut expected = [0; 16];
                        for (i, byte) in (0..bytes).zip(&mut expected) {
                            let lane = i / width;
                            let (source, index) = match kind {
                                Unzip => (lane / half, 2 * (lane % half) + part),
                                Transpose => (lane % 2, (lane & !1) + part),
                                Zip | lanes::Shuffle::Reserved => (lane % 2, lane / 2 + part * half),
                            };
                            *byte = source * 16 + index * width + i % width;
                        }
                        st.set_v(regs.rd, [0xff; 16]);
                        vperm(&op.store(), st);
                        assert_eq!(st.v(regs.rd), expected, "{op:?}");
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn table_misses_and_register_wrap() -> Result<(), Error> {
        let engine = Engine::new()?;
        let mut cpu = engine.new_cpu()?;
        let st = cpu.state();
        let regs = Registers { rd: Reg::new(4), rn: Reg::new(31), rm: Reg::new(5) };
        let plain: [u8; 64] = core::array::from_fn(|k| u8::try_from(k + 1).unwrap_or_default());
        for (n, bytes) in (0..4).zip(plain.as_chunks::<16>().0) {
            st.set_v(reg(regs.rn, n), *bytes);
        }
        for len in [Length::D64, Length::Q128] {
            for miss in [Miss::Keep, Miss::Zero] {
                for count in 1..=4 {
                    let i = Table { operands: Binary { regs, len }, count, miss }.store();
                    for block in 0..16u8 {
                        let indices = core::array::from_fn(|k| block * 16 + u8::try_from(k).unwrap_or_default());
                        st.set_v(regs.rm, indices);
                        st.set_v(regs.rd, [0xfe; 16]);
                        vtbl(&i, st);
                        let mut expected = [0; 16];
                        for (dst, k) in expected.iter_mut().take(8 << len.code()).zip(indices) {
                            *dst = if k < 16 * count {
                                k + 1
                            } else if miss == Miss::Keep {
                                0xfe
                            } else {
                                0
                            };
                        }
                        assert_eq!(st.v(regs.rd), expected);
                    }
                }
            }
        }
        Ok(())
    }
}
