#![forbid(unsafe_code)]

// Loads and stores of the general and SIMD&FP registers, and the exclusive and acquire/release accesses.
// Every access happens before any register is written, so a fault leaves the registers as they were. A pair store that faults on its second
// element has already written the first; a restart writes the same value again.
use crate::bits::{bit, byte, field, low16, low32, low8, operand, sign_extend, sign_extend16, sign_extend32, sign_extend8, Extend, Reg, Width};
use crate::decode::{Insn, Op, EMPTY};
use crate::memory::{Quad, Vector};
use crate::state::*;
use crate::vmem::{Atom, Mem, Scalar};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Size(u8);

impl Size {
    pub(crate) const BYTE: Self = Self(0);
    pub(crate) const HALF: Self = Self(1);
    pub(crate) const WORD: Self = Self(2);
    pub(crate) const DOUBLE: Self = Self(3);
    pub(crate) const QUAD: Self = Self(4);

    #[inline]
    pub(crate) fn new(code: u8) -> Self {
        Self(code)
    }
    #[inline]
    pub(crate) fn code(self) -> u8 {
        self.0
    }
    #[inline]
    pub(crate) fn bytes(self) -> u32 {
        1 << (self.code() & 7)
    }
}

// Two word registers form a single little-endian doubleword for both the hook and the atomic access.
#[inline]
pub(crate) fn pack_words(first: u64, second: u64) -> u64 {
    u64::from(low32(first)) | (second << 32)
}

// Without LSE2 the whole access must be aligned, even for a store with a failed exclusive monitor.
#[inline]
pub(crate) fn aligned(m: &mut Mem, addr: u64, size: u32) -> bool {
    if addr & u64::from(size.wrapping_sub(1)) == 0 {
        return true;
    }
    m.cx.fault = Fault { code: ARMU_FAULT_ALIGN, addr, size };
    false
}

macro_rules! ld {
    ($t:ty, $m:expr, $a:expr) => {
        match $m.ld::<$t>($a) {
            Some(x) => x,
            None => return Flow::MemFault,
        }
    };
}
macro_rules! st {
    ($m:expr, $a:expr, $v:expr) => {
        if !$m.st($a, $v) {
            return Flow::MemFault;
        }
    };
}
#[inline(always)]
fn load_vector<T: Vector>(m: &mut Mem, addr: u64, st: &mut CpuState, reg: Reg) -> Flow {
    let Some(value) = T::load(m, addr) else { return Flow::MemFault };
    value.write(st, reg);
    Flow::Next
}

// Pairs of doublewords (the exclusive pairs and CASP): there is no 128-bit atomic on WebAssembly, so one lock makes the two halves one step against other pairs.
pub static PAIR_LOCK: Lock = Lock::new();

pub(crate) const DOUBLEWORD: u8 = 3;
pub(crate) const LOAD: u8 = 1;
pub(crate) const POST_INDEX: u8 = 2;

operand!(Index, 3, Offset = 0, Pre = 1, Post = 2, Register = 3);
operand!(Direction, 1, Store = 0, Load = 1);
operand!(Scale, 1, Bytes = 0, Elements = 1);

impl Index {
    fn decode(code: u8) -> Self {
        match code {
            1 => Self::Post,
            3 => Self::Pre,
            _ => Self::Offset,
        }
    }

    #[inline]
    fn write_back(self, st: &mut CpuState, base: Reg, value: u64) {
        if matches!(self, Self::Pre | Self::Post) {
            st.set_x_or_sp(base, value);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Transfer(u8);

impl Transfer {
    pub(crate) const STORE: Self = Self(0);
    pub(crate) const LOAD: Self = Self(1);
    pub(crate) const STORE_VECTOR: Self = Self(2);
    pub(crate) const LOAD_VECTOR: Self = Self(3);
    pub(crate) const SIGNED: Self = Self(5);
    pub(crate) const SIGNED_X: Self = Self(13);

    #[inline]
    fn is_vector(self) -> bool {
        self.0 & 2 != 0
    }
    #[inline]
    fn is_load(self) -> bool {
        self.0 & 1 != 0
    }
    #[inline]
    fn is_signed(self) -> bool {
        self.0 & 4 != 0
    }

    fn vector(word: u32) -> Self {
        if bit(word, 22) {
            Self::LOAD_VECTOR
        } else {
            Self::STORE_VECTOR
        }
    }
}

#[cfg_attr(target_arch = "wasm32", inline(always))]
pub(crate) fn decode(word: u32, pc: u64) -> Result<Insn, &'static str> {
    if word & 0x3b00_0000 == 0x1800_0000 {
        return Ok(Literal::decode(word, pc).store(word));
    }
    if word & 0x3a00_0000 == 0x2800_0000 {
        return Ok(Pair::decode(word).store(word));
    }
    if word & 0xffe0_0c00 == 0xf840_0400 {
        return Ok(crate::load_post::LoadPost::decode(word).store());
    }
    if word & 0x3b00_0000 == 0x3900_0000 || word & 0x3b20_0000 == 0x3800_0000 || word & 0x3b20_0c00 == 0x3820_0800 {
        return Ok(Single::decode(word)?.store());
    }
    if word & 0x3f00_0000 == 0x0800_0000 {
        return Ok(Exclusive::decode(word).store(word));
    }
    Err("load/store (unclassified: atomic/ld1/st2/...)\0")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LiteralKind {
    Integer(Width),
    SignedWord,
    Vector(Size),
    Prefetch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Literal {
    pub(crate) kind: LiteralKind,
    pub(crate) target: Reg,
    pub(crate) address: u64,
}

impl Literal {
    fn decode(word: u32, pc: u64) -> Self {
        let opc = byte(word, 30, 2);
        let kind = if bit(word, 26) {
            LiteralKind::Vector(Size::new(2 + opc))
        } else {
            match opc {
                0 | 1 => LiteralKind::Integer(Width::new(opc)),
                2 => LiteralKind::SignedWord,
                _ => LiteralKind::Prefetch,
            }
        };
        let offset = sign_extend(u64::from(field(word, 5, 19)), 19) << 2;
        Self { kind, target: Reg::new(byte(word, 0, 5)), address: pc.wrapping_add_signed(offset) }
    }

    fn store(self, word: u32) -> Insn {
        let (size, b) = match self.kind {
            LiteralKind::Prefetch => return Insn { op: Op::NOP, ..Insn::fields(word) },
            LiteralKind::Vector(size) => (size, 2),
            LiteralKind::Integer(Width::W32) => (Size::WORD, 0),
            LiteralKind::Integer(Width::X64) => (Size::DOUBLE, 0),
            // The stored LDRSW size describes the destination. Its access is always a word.
            LiteralKind::SignedWord => (Size::DOUBLE, 4),
        };
        Insn { op: Op::LDLIT, rd: self.target.number(), a: size.code(), b, imm: self.address.cast_signed(), ..Insn::fields(word) }
    }

    #[inline(always)]
    pub(crate) fn of(i: &Insn) -> Self {
        let kind = match i.b {
            0 => LiteralKind::Integer(Width::new(i.a)),
            2 => LiteralKind::Vector(Size::new(i.a)),
            _ => LiteralKind::SignedWord,
        };
        Self { kind, target: Reg::new(i.rd), address: i.imm.cast_unsigned() }
    }
}

#[inline(always)]
pub fn ldlit(i: &Insn, st: &mut CpuState, m: &mut Mem) -> Flow {
    let Literal { target, kind, address } = Literal::of(i);
    match kind {
        LiteralKind::Integer(Width::W32) => st.set_x_or_zero(target, u64::from(ld!(u32, m, address))),
        LiteralKind::Integer(Width::X64) => st.set_x_or_zero(target, ld!(u64, m, address)),
        LiteralKind::SignedWord => st.set_x_or_zero(target, i64::from(ld!(i32, m, address)).cast_unsigned()),
        LiteralKind::Vector(size) => return literal_vector(st, m, address, (target, size)),
        LiteralKind::Prefetch => {}
    }
    Flow::Next
}

#[inline(always)]
fn literal_vector(st: &mut CpuState, m: &mut Mem, addr: u64, (target, size): (Reg, Size)) -> Flow {
    match size {
        Size::WORD => load_vector::<u32>(m, addr, st, target),
        Size::DOUBLE => load_vector::<u64>(m, addr, st, target),
        _ => load_vector::<Quad>(m, addr, st, target),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Single {
    pub(crate) target: Reg,
    pub(crate) base: Reg,
    pub(crate) rm: Reg,
    pub(crate) extend: Extend,
    pub(crate) scale: Scale,
    pub(crate) size: Size,
    pub(crate) transfer: Transfer,
    pub(crate) index: Index,
    pub(crate) offset: i64,
}

impl Single {
    fn access(word: u32) -> (Size, Transfer) {
        let size = Size::new(byte(word, 30, 2));
        let opc = field(word, 22, 2);
        if bit(word, 26) {
            let size = if size == Size::BYTE && opc >= 2 { Size::QUAD } else { size };
            return (size, Transfer::vector(word));
        }
        let transfer = match opc {
            0 => Transfer::STORE,
            1 => Transfer::LOAD,
            2 => Transfer::SIGNED_X,
            _ => Transfer::SIGNED,
        };
        (size, transfer)
    }

    fn decode(word: u32) -> Result<Self, &'static str> {
        let (size, transfer) = Self::access(word);
        let (index, offset) = if bit(word, 24) {
            (Index::Offset, i64::from(field(word, 10, 12)) << size.code())
        } else if !bit(word, 21) {
            (Index::decode(byte(word, 10, 2)), sign_extend(u64::from(field(word, 12, 9)), 9))
        } else {
            if !bit(word, 14) {
                return Err("LDR/STR register offset (bad option)\0");
            }
            (Index::Register, 0)
        };
        // The record carries the top bit in sf except for register offsets.
        let (extend, scale) = if index == Index::Register {
            (Extend::new(byte(word, 13, 3)), Scale::new(byte(word, 12, 1)))
        } else {
            (Extend::Uxtb, Scale::new(byte(word, 31, 1)))
        };
        Ok(Self {
            target: Reg::new(byte(word, 0, 5)),
            base: Reg::new(byte(word, 5, 5)),
            rm: Reg::new(byte(word, 16, 5)),
            extend,
            scale,
            size,
            transfer,
            index,
            offset,
        })
    }

    fn store(self) -> Insn {
        // PRFM and PRFUM cannot fault, even for an unmapped address.
        let op = if self.size == Size::DOUBLE && self.transfer == Transfer::SIGNED_X { Op::NOP } else { Op::LDST };
        Insn {
            op,
            rd: self.target.number(),
            rn: self.base.number(),
            rm: self.rm.number(),
            ra: self.extend.code(),
            sf: self.scale.code(),
            a: self.size.code(),
            b: self.transfer.0,
            c: self.index.code(),
            imm: self.offset,
            ..EMPTY
        }
    }

    #[inline(always)]
    pub(crate) fn of(i: &Insn) -> Self {
        Self {
            target: Reg::new(i.rd),
            base: Reg::new(i.rn),
            rm: Reg::new(i.rm),
            extend: Extend::new(i.ra),
            scale: Scale::new(i.sf),
            size: Size::new(i.a),
            transfer: Transfer(i.b),
            index: Index::new(i.c),
            offset: i.imm,
        }
    }

    #[inline(always)]
    fn address(self, st: &CpuState, base: u64, updated: u64) -> u64 {
        match self.index {
            Index::Offset | Index::Pre => updated,
            Index::Post => base,
            Index::Register if self.rm.number() == 31 => base,
            Index::Register => {
                let value = st.x_or_zero(self.rm);
                // Decode requires option bit 1, so bit 0 distinguishes Wm from Xm.
                let shift = if self.scale == Scale::Bytes { 0 } else { u32::from(self.size.code()) };
                let offset =
                    if Width::new(self.extend.code()) == Width::X64 { value.wrapping_shl(shift) } else { word_offset(self.extend, value, shift) };
                base.wrapping_add(offset)
            }
        }
    }
}

// Keeping Wm extension off the Xm path took 0.93x on native b_mem.
#[cfg_attr(target_arch = "aarch64", inline(never))]
#[cfg_attr(not(target_arch = "aarch64"), inline(always))]
fn word_offset(extend: Extend, value: u64, shift: u32) -> u64 {
    let word = if extend == Extend::Sxtw { sign_extend32(value) } else { u64::from(low32(value)) };
    word.wrapping_shl(shift)
}

#[inline]
pub(crate) fn dispatch(i: &Insn) -> Op {
    let op = Single::of(i);
    match (op.index, op.transfer, op.size) {
        (Index::Pre, Transfer::LOAD, Size::DOUBLE) => Op::LDRX_PRE,
        (Index::Post, Transfer::STORE, Size::DOUBLE) => Op::STRX_POST,
        (Index::Offset, Transfer::LOAD, Size::BYTE) => Op::LDRB_OFF,
        (Index::Offset, Transfer::LOAD, Size::HALF) => Op::LDRH_OFF,
        (Index::Offset, Transfer::LOAD, Size::WORD) => Op::LDRW_OFF,
        (Index::Offset, Transfer::LOAD, Size::DOUBLE) => Op::LDRX_OFF,
        (Index::Offset, Transfer::STORE, Size::BYTE) => Op::STRB_OFF,
        (Index::Offset, Transfer::STORE, Size::HALF) => Op::STRH_OFF,
        (Index::Offset, Transfer::STORE, Size::WORD) => Op::STRW_OFF,
        (Index::Offset, Transfer::STORE, Size::DOUBLE) => Op::STRX_OFF,
        _ => Op::LDST,
    }
}

#[inline(always)]
pub fn load_offset<T: Scalar>(i: &Insn, st: &mut CpuState, m: &mut Mem) -> Flow {
    let op = Single::of(i);
    let addr = st.x_or_sp(op.base).wrapping_add_signed(op.offset);
    let value = ld!(T, m, addr);
    st.set_x_or_zero(op.target, value.to_u64());
    Flow::Next
}

#[inline(always)]
pub fn store_offset<T: Scalar>(i: &Insn, st: &mut CpuState, m: &mut Mem) -> Flow {
    let op = Single::of(i);
    let addr = st.x_or_sp(op.base).wrapping_add_signed(op.offset);
    st!(m, addr, T::from_u64(st.x_or_zero(op.target)));
    Flow::Next
}

#[inline(always)]
pub fn store_post(i: &Insn, st: &mut CpuState, m: &mut Mem) -> Flow {
    let op = Single::of(i);
    let addr = st.x_or_sp(op.base);
    st!(m, addr, st.x_or_zero(op.target));
    st.set_x_or_sp(op.base, addr.wrapping_add_signed(op.offset));
    Flow::Next
}

#[inline(always)]
pub fn load_pre(i: &Insn, st: &mut CpuState, m: &mut Mem) -> Flow {
    let op = Single::of(i);
    let addr = st.x_or_sp(op.base).wrapping_add_signed(op.offset);
    let value = ld!(u64, m, addr);
    st.set_x_or_sp(op.base, addr);
    st.set_x_or_zero(op.target, value);
    Flow::Next
}

impl Single {
    // Passing the instruction to outlined vector transfers avoids spilling scalar operands (0.86x native LDRSB, 0.85x wasm32 LDP Q).
    #[inline(never)]
    fn vectors(i: &Insn, st: &mut CpuState, m: &mut Mem, addr: u64) -> Flow {
        let op = Self::of(i);
        match op.size {
            Size::QUAD => op.vector::<Quad>(st, m, addr),
            Size::DOUBLE => op.vector::<u64>(st, m, addr),
            Size::WORD => op.vector::<u32>(st, m, addr),
            Size::HALF => op.vector::<u16>(st, m, addr),
            _ => op.vector::<u8>(st, m, addr),
        }
    }

    #[inline(always)]
    fn vector<T: Vector>(self, st: &mut CpuState, m: &mut Mem, addr: u64) -> Flow {
        if self.transfer.is_load() {
            load_vector::<T>(m, addr, st, self.target)
        } else if T::read(st, self.target).store(m, addr) {
            Flow::Next
        } else {
            Flow::MemFault
        }
    }

    // Dispatching by width before sign extension shares the typed load (0.87–0.89x native LDRSH, LDRSW and LDRSB).
    #[inline(always)]
    fn load(self, m: &mut Mem, addr: u64) -> Option<u64> {
        let signed = self.transfer.is_signed();
        let value = match self.size {
            Size::BYTE => {
                let v = u64::from(m.ld::<u8>(addr)?);
                if signed {
                    sign_extend8(v)
                } else {
                    v
                }
            }
            Size::HALF => {
                let v = u64::from(m.ld::<u16>(addr)?);
                if signed {
                    sign_extend16(v)
                } else {
                    v
                }
            }
            _ if signed || self.size == Size::WORD => {
                let v = u64::from(m.ld::<u32>(addr)?);
                if signed {
                    sign_extend32(v)
                } else {
                    v
                }
            }
            _ => m.ld::<u64>(addr)?,
        };
        Some(if self.transfer == Transfer::SIGNED { u64::from(low32(value)) } else { value })
    }
}

#[inline(always)]
pub fn ldst(i: &Insn, st: &mut CpuState, m: &mut Mem) -> Flow {
    let op = Single::of(i);
    let base = st.x_or_sp(op.base);
    let updated = base.wrapping_add_signed(op.offset);
    let addr = op.address(st, base, updated);
    if op.transfer.is_vector() {
        let result = Single::vectors(i, st, m, addr);
        if result != Flow::Next {
            return result;
        }
        op.index.write_back(st, op.base, updated);
    } else if op.transfer.is_load() {
        let Some(value) = op.load(m, addr) else { return Flow::MemFault };
        op.index.write_back(st, op.base, updated);
        st.set_x_or_zero(op.target, value);
    } else {
        let value = st.x_or_zero(op.target);
        let ok = match op.size {
            Size::BYTE => m.st(addr, low8(value)),
            Size::HALF => m.st(addr, low16(value)),
            Size::WORD => m.st(addr, low32(value)),
            _ => m.st(addr, value),
        };
        if !ok {
            return Flow::MemFault;
        }
        op.index.write_back(st, op.base, updated);
    }
    Flow::Next
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Pair {
    pub(crate) base: Reg,
    pub(crate) first: Reg,
    pub(crate) second: Reg,
    pub(crate) size: Size,
    pub(crate) transfer: Transfer,
    pub(crate) index: Index,
    pub(crate) offset: i64,
}

impl Pair {
    fn decode(word: u32) -> Self {
        let opc = byte(word, 30, 2);
        let (size, transfer) = if bit(word, 26) {
            (Size::new(2 + opc), Transfer::vector(word))
        } else if opc == 1 {
            (Size::WORD, Transfer::SIGNED)
        } else {
            let size = if opc == 0 { Size::WORD } else { Size::DOUBLE };
            (size, if bit(word, 22) { Transfer::LOAD } else { Transfer::STORE })
        };
        let offset = sign_extend(u64::from(field(word, 15, 7)), 7) << size.code();
        Self {
            base: Reg::new(byte(word, 5, 5)),
            first: Reg::new(byte(word, 0, 5)),
            second: Reg::new(byte(word, 10, 5)),
            size,
            transfer,
            index: Index::decode(byte(word, 23, 2)),
            offset,
        }
    }

    fn store(self, word: u32) -> Insn {
        let b = self.transfer.0;
        Insn {
            op: Op::LDSTP,
            rn: self.base.number(),
            rd: self.first.number(),
            ra: self.second.number(),
            a: self.size.code(),
            b,
            c: self.index.code(),
            imm: self.offset,
            ..Insn::fields(word)
        }
    }

    #[inline(always)]
    pub(crate) fn of(i: &Insn) -> Self {
        let transfer = Transfer(i.b);
        Self {
            base: Reg::new(i.rn),
            first: Reg::new(i.rd),
            second: Reg::new(i.ra),
            size: Size::new(i.a),
            transfer,
            index: Index::new(i.c),
            offset: i.imm,
        }
    }

    #[inline(never)]
    fn vectors(i: &Insn, st: &mut CpuState, m: &mut Mem, addr: u64) -> Flow {
        let op = Self::of(i);
        match op.size {
            Size::QUAD => op.vector_pair::<Quad>(st, m, addr),
            Size::WORD => op.vector_pair::<u32>(st, m, addr),
            _ => op.vector_pair::<u64>(st, m, addr),
        }
    }

    #[inline(always)]
    fn vector_pair<T: Vector>(self, st: &mut CpuState, m: &mut Mem, addr: u64) -> Flow {
        if self.transfer.is_load() {
            let Some((a, b)) = T::load_pair(m, addr) else { return Flow::MemFault };
            a.write(st, self.first);
            b.write(st, self.second);
        } else if !T::store_pair(m, addr, T::read(st, self.first), T::read(st, self.second)) {
            return Flow::MemFault;
        }
        Flow::Next
    }
}

#[inline(always)]
pub fn ldstp(i: &Insn, st: &mut CpuState, m: &mut Mem) -> Flow {
    let op = Pair::of(i);
    let base = st.x_or_sp(op.base);
    let updated = base.wrapping_add_signed(op.offset);
    let addr = if op.index == Index::Post { base } else { updated };
    if op.transfer.is_vector() {
        let result = Pair::vectors(i, st, m, addr);
        if result != Flow::Next {
            return Flow::MemFault;
        }
        op.index.write_back(st, op.base, updated);
        return Flow::Next;
    }
    match (op.size, op.transfer) {
        (Size::DOUBLE, _) => pair::<u64>(op, st, m, (addr, updated)),
        (_, Transfer::SIGNED) => pair::<i32>(op, st, m, (addr, updated)),
        _ => pair::<u32>(op, st, m, (addr, updated)),
    }
}

#[inline(always)]
fn pair<T: Scalar>(op: Pair, st: &mut CpuState, m: &mut Mem, (addr, updated): (u64, u64)) -> Flow {
    if op.transfer.is_load() {
        let Some((a, b)) = m.ld2::<T>(addr) else { return Flow::MemFault };
        op.index.write_back(st, op.base, updated);
        st.set_x_or_zero(op.first, a.to_u64());
        st.set_x_or_zero(op.second, b.to_u64());
    } else {
        let (a, b) = (st.x_or_zero(op.first), st.x_or_zero(op.second));
        if !m.st2(addr, T::from_u64(a), T::from_u64(b)) {
            return Flow::MemFault;
        }
        op.index.write_back(st, op.base, updated);
    }
    Flow::Next
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Monitor(u8);

impl Monitor {
    pub(crate) const NONE: Self = Self(0);
    pub(crate) const EXCLUSIVE: Self = Self(1);
    pub(crate) const ORDERED: Self = Self(3);
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Exclusive {
    pub(crate) base: Reg,
    pub(crate) first: Reg,
    pub(crate) second: Reg,
    pub(crate) status: Reg,
    pub(crate) size: Size,
    pub(crate) direction: Direction,
    pub(crate) monitor: Monitor,
    pub(crate) op: Op,
}

impl Exclusive {
    fn decode(word: u32) -> Self {
        let (op, monitor, size, second) = if bit(word, 21) {
            (Op::EXCLP, Monitor::EXCLUSIVE, Size::new(2 + byte(word, 30, 1)), Reg::new(byte(word, 10, 5)))
        } else {
            let monitor = if bit(word, 23) {
                Monitor::NONE
            } else if bit(word, 15) {
                Monitor::ORDERED
            } else {
                Monitor::EXCLUSIVE
            };
            (Op::EXCL, monitor, Size::new(byte(word, 30, 2)), Reg::new(0))
        };
        Self {
            op,
            base: Reg::new(byte(word, 5, 5)),
            first: Reg::new(byte(word, 0, 5)),
            second,
            status: Reg::new(byte(word, 16, 5)),
            size,
            direction: Direction::new(byte(word, 22, 1)),
            monitor,
        }
    }

    fn store(self, word: u32) -> Insn {
        let (a, b) = if self.op == Op::EXCLP {
            (self.size.code() & 1, self.direction.code())
        } else {
            (self.size.code(), self.direction.code() | (self.monitor.0 << 1))
        };
        Insn {
            op: self.op,
            rd: self.first.number(),
            ra: self.second.number(),
            rn: self.base.number(),
            rm: self.status.number(),
            a,
            b,
            ..Insn::fields(word)
        }
    }

    #[inline(always)]
    pub(crate) fn of(i: &Insn, op: Op) -> Self {
        let (size, monitor) = if op == Op::EXCLP { (Size::new(2 + (i.a & 1)), Monitor::EXCLUSIVE) } else { (Size::new(i.a & 3), Monitor(i.b >> 1)) };
        Self {
            op,
            base: Reg::new(i.rn),
            first: Reg::new(i.rd),
            second: Reg::new(i.ra),
            status: Reg::new(i.rm),
            size,
            direction: Direction::new(i.b),
            monitor,
        }
    }

    #[inline]
    fn store_halves(self, st: &CpuState) -> (u64, u64) {
        let (first, second) = (st.x_or_zero(self.first), st.x_or_zero(self.second));
        if self.size == Size::WORD {
            (pack_words(first, second), 0)
        } else {
            (first, second)
        }
    }

    // A failed exclusive store still checks permissions, but the memory hook sees no write.
    #[inline(always)]
    fn missed(self, st: &mut CpuState, m: &mut Mem, addr: u64) -> Flow {
        let bytes = if self.op == Op::EXCLP { 2 * self.size.bytes() } else { self.size.bytes() };
        if !m.atom_unused(addr, bytes, ARMU_PROT_W) {
            return Flow::MemFault;
        }
        m.cx.mon_ok = false;
        st.set_x_or_zero(self.status, 1);
        Flow::Next
    }
}

// Sharing the alignment, store and invalidation path out of line took 0.90x on native STLLR and 0.95x on STLUR.
#[cfg_attr(target_arch = "aarch64", inline(never))]
#[cfg_attr(not(target_arch = "aarch64"), inline(always))]
pub(crate) fn store_release(m: &mut Mem, addr: u64, size: Size, value: u64) -> Flow {
    let bytes = size.bytes();
    if !aligned(m, addr, bytes) {
        return Flow::MemFault;
    }
    let Some(t) = m.atom(addr, bytes, ARMU_PROT_W, value) else { return Flow::MemFault };
    t.store(value);
    m.wrote(addr, bytes);
    Flow::Next
}

#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
pub fn excl(i: &Insn, st: &mut CpuState, m: &mut Mem) -> Flow {
    let op = Exclusive::of(i, Op::EXCL);
    let addr = st.x_or_sp(op.base);
    let bytes = op.size.bytes();
    if !aligned(m, addr, bytes) {
        return Flow::MemFault;
    }
    if op.direction == Direction::Store {
        let value = st.x_or_zero(op.first);
        if op.monitor == Monitor::NONE {
            let Some(t) = m.atom(addr, bytes, ARMU_PROT_W, value) else { return Flow::MemFault };
            t.store(value);
            m.wrote(addr, bytes);
            return Flow::Next;
        }
        if !(m.cx.mon_ok && m.cx.mon_addr == addr) {
            return op.missed(st, m, addr);
        }
        let expected = m.cx.mon_val;
        let Some(t) = m.atom(addr, bytes, ARMU_PROT_W, value) else { return Flow::MemFault };
        let success = t.cas(expected, value).1;
        m.wrote(addr, bytes);
        m.cx.mon_ok = false;
        st.set_x_or_zero(op.status, u64::from(!success));
    } else {
        let Some(loaded) = m.load_acquire(addr, bytes) else { return Flow::MemFault };
        if op.monitor != Monitor::NONE {
            m.cx.mon_addr = addr;
            m.cx.mon_val = loaded;
            m.cx.mon_ok = true;
        }
        st.set_x_or_zero(op.first, loaded);
    }
    Flow::Next
}

// Two words share one 64-bit atomic. Doublewords take the same lock as CASP.
#[inline(always)]
fn store_pair(t: &Atom<'_>, size: Size, expected: (u64, u64), values: (u64, u64)) -> bool {
    let lo = t.half(0);
    if size == Size::WORD {
        return lo.cas(expected.0, values.0).1;
    }
    let hi = t.half(1);
    let _guard = PAIR_LOCK.lock();
    let success = lo.load() == expected.0 && hi.load() == expected.1;
    if success {
        lo.store(values.0);
        hi.store(values.1);
    }
    success
}

#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
pub fn exclp(i: &Insn, st: &mut CpuState, m: &mut Mem) -> Flow {
    let op = Exclusive::of(i, Op::EXCLP);
    let addr = st.x_or_sp(op.base);
    let bytes = 2 * op.size.bytes();
    if !aligned(m, addr, bytes) {
        return Flow::MemFault;
    }
    let (permission, halves) = match op.direction {
        Direction::Store if !(m.cx.mon_ok && m.cx.mon_addr == addr) => return op.missed(st, m, addr),
        Direction::Store => (ARMU_PROT_W, op.store_halves(st)),
        Direction::Load => (ARMU_PROT_R, (0, 0)),
    };
    let expected = (m.cx.mon_val, m.cx.mon_val2);
    let Some(t) = m.atom(addr, bytes, permission, halves.0) else { return Flow::MemFault };
    if op.direction == Direction::Store {
        let success = store_pair(&t, op.size, expected, halves);
        m.wrote(addr, bytes);
        m.cx.mon_ok = false;
        st.set_x_or_zero(op.status, u64::from(!success));
        return Flow::Next;
    }
    let lo = t.half(0);
    let (first, second) = if op.size == Size::WORD {
        let packed = lo.load();
        m.cx.mon_val = packed;
        (u64::from(low32(packed)), packed >> 32)
    } else {
        let hi = t.half(1);
        let (a, b) = {
            let _guard = PAIR_LOCK.lock();
            (lo.load(), hi.load())
        };
        m.cx.mon_val = a;
        m.cx.mon_val2 = b;
        (a, b)
    };
    m.cx.mon_addr = addr;
    m.cx.mon_ok = true;
    st.set_x_or_zero(op.first, first);
    st.set_x_or_zero(op.second, second);
    Flow::Next
}

#[test]
fn access_operands() -> Result<(), &'static str> {
    for word in [0xf940_07ff, 0xb89f_c7ff, 0x3dc0_07ff, 0xf87f_6bff, 0xf83f_dbff, 0xf980_0bff] {
        let op = Single::decode(word)?;
        assert_eq!(Single::of(&op.store()), op);
    }
    for word in [0xa9bf_7fff, 0x6940_7fff, 0xacc1_7fff] {
        let op = Pair::decode(word);
        assert_eq!(Pair::of(&op.store(word)), op);
    }
    for word in [0xc85f_7fff, 0xc81f_ffff, 0xc87f_7fff, 0xc83f_ffff] {
        let op = Exclusive::decode(word);
        assert!(Exclusive::of(&op.store(word), op.op) == op);
    }
    for word in [0x5800_003f, 0x98ff_ffff, 0x9c00_003f] {
        let op = Literal::decode(word, u64::MAX);
        assert_eq!(Literal::of(&op.store(word)), op);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::bits::Reg;
    use crate::{Engine, Error, Event, Prot, RunFlags, YieldReason};

    #[test]
    fn literal_signed_word_at_page_end() -> Result<(), Error> {
        let engine = Engine::new()?;
        engine.map(0x10000, 4096, Prot::R | Prot::X)?;
        let pc = 0x10ff8;
        engine.write(pc, &0x9800_0020u32.to_le_bytes())?;
        engine.write(pc + 4, &0x8000_0001u32.to_le_bytes())?;
        let mut cpu = engine.new_cpu()?;
        cpu.state().pc = pc;
        assert_eq!(cpu.run(1, RunFlags::EXACT)?, Event::Yield(YieldReason::Budget));
        assert_eq!(cpu.state().x_or_zero(Reg::new(0)), 0xffff_ffff_8000_0001);
        Ok(())
    }

    #[test]
    fn remembered_pair_store_invalidates_decoded_code() -> Result<(), Error> {
        let engine = Engine::new()?;
        let pc = 0x10000;
        let target = 0x20000;
        engine.map(pc, 4096, Prot::R | Prot::X)?;
        engine.map(target, 4096, Prot::R | Prot::W | Prot::X)?;
        engine.write(pc, &0xa900_0d42u32.to_le_bytes())?; // STP X2, X3, [X10]
        let mut cpu = engine.new_cpu()?;
        cpu.state().set_x_or_sp(Reg::new(10), target);
        for value in [1, 2] {
            cpu.state().pc = pc;
            cpu.state().set_x_or_zero(Reg::new(3), 0xd280_0000 | (value << 5)); // MOVZ X0, #value
            assert_eq!(cpu.run(1, RunFlags::EXACT)?, Event::Yield(YieldReason::Budget));
            cpu.state().pc = target + 8;
            assert_eq!(cpu.run(1, RunFlags::EXACT)?, Event::Yield(YieldReason::Budget));
            assert_eq!(cpu.state().x_or_zero(Reg::new(0)), value);
        }
        Ok(())
    }

    #[test]
    fn remembered_pair_store_stops_at_page_end() -> Result<(), Error> {
        let engine = Engine::new()?;
        let pc = 0x10000;
        let base = Reg::new(10);
        let insn = 0xa981_0d42u32; // STP X2, X3, [X10, #16]!
        engine.map(pc, 4096, Prot::R | Prot::X)?;
        engine.map(0x20000, 4096, Prot::R | Prot::W)?;
        engine.write(pc, &insn.to_le_bytes())?;
        let mut cpu = engine.new_cpu()?;
        for offset in [0x20fc8, 0x20fd8, 0x20fe8] {
            cpu.state().pc = pc;
            cpu.state().set_x_or_sp(base, offset);
            cpu.state().set_x_or_zero(Reg::new(2), offset);
            cpu.state().set_x_or_zero(Reg::new(3), !offset);
            let event = cpu.run(1, RunFlags::EXACT)?;
            let mut word = [0; 8];
            engine.read(offset + 16, &mut word)?;
            assert_eq!(u64::from_le_bytes(word), offset);
            if offset == 0x20fe8 {
                assert_eq!(event, Event::Fault { fault: crate::FaultKind::Write, protection: false, addr: 0x21000, size: 8, insn });
                assert_eq!(cpu.state().x_or_sp(base), offset);
            } else {
                assert_eq!(event, Event::Yield(YieldReason::Budget));
                assert_eq!(cpu.state().x_or_sp(base), offset + 16);
                engine.read(offset + 24, &mut word)?;
                assert_eq!(u64::from_le_bytes(word), !offset);
            }
        }
        Ok(())
    }

    #[test]
    fn vector_access_uses_sp_and_v31() -> Result<(), Error> {
        let engine = Engine::new()?;
        let pc = 0x10000;
        let data = 0x20003;
        let last = Reg::new(31);
        engine.map(pc, 4096, Prot::R | Prot::X)?;
        engine.map(0x20000, 4096, Prot::R | Prot::W)?;
        for (load, bytes) in [(0x3d40_03ffu32, 1), (0x7d40_03ff, 2), (0xbd40_03ff, 4), (0xfd40_03ff, 8), (0x3dc0_03ff, 16)] {
            engine.write(pc, &load.to_le_bytes())?;
            engine.write(pc + 4, &(load & !(1 << 22)).to_le_bytes())?;
            engine.write(data, &[0xa5; 16])?;
            let mut cpu = engine.new_cpu()?;
            cpu.state().pc = pc;
            cpu.state().set_x_or_sp(last, data);
            cpu.state().set_v(last, [0xff; 16]);
            assert_eq!(cpu.run(1, RunFlags::EXACT)?, Event::Yield(YieldReason::Budget));
            assert_eq!(cpu.state().v(last), core::array::from_fn(|i| if i < bytes { 0xa5 } else { 0 }));
            cpu.state().set_v(last, [0x5a; 16]);
            assert_eq!(cpu.run(1, RunFlags::EXACT)?, Event::Yield(YieldReason::Budget));
            let mut stored = [0; 16];
            engine.read(data, &mut stored)?;
            assert_eq!(stored, core::array::from_fn(|i| if i < bytes { 0x5a } else { 0xa5 }));
        }
        Ok(())
    }
}
