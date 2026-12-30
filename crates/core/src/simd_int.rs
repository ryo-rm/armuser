//! Advanced SIMD integer operations. The byte layout is shared with AArch32
//! and the emitter. Saturation sets the sticky FPSR.QC bit only on overflow.
#![forbid(unsafe_code)]

use crate::bits::{bit, byte, low32, low8, ones, operand, sign_extend, Reg};
use crate::decode::{Insn, Op};
use crate::simd_lanes::{self, split, W};
use crate::simd_operands::Registers;
use crate::state::{CpuState, Flow, FPSR_QC};

operand!(Size, 3, Byte = 0, Half = 1, Word = 2, Double = 3);
operand!(Length, 1, D64 = 0, Q128 = 1);
operand!(Mode, 1, Vector = 0, Scalar = 1);
// The U field selects signedness, rounding or a second operation by opcode.
operand!(Variant, 1, Base = 0, Alternate = 1);

impl Size {
    #[inline(always)]
    pub(crate) fn bits(self) -> u32 {
        8 << self.code()
    }
}

impl Length {
    #[inline(always)]
    pub(crate) fn half(self, input: W) -> u64 {
        match self {
            Self::D64 => input.0,
            Self::Q128 => input.1,
        }
    }
    #[inline(always)]
    pub(crate) fn narrow(self, d: W, result: u64) -> W {
        match self {
            Self::D64 => (result, 0),
            Self::Q128 => (d.0, result),
        }
    }
}

// Preserving sparse codes avoids a second lookup. Native SHLL took 0.80x, ADDP 0.83x and SADDLV 0.92x.
macro_rules! sparse_opcode {
    ($name:ident, $($kind:ident=$value:literal),+) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub(crate) struct $name(u8);

        impl $name {
            $(pub(crate) const $kind: Self = Self($value);)+
            #[inline(always)]
            pub(crate) const fn new(code: u8) -> Self { Self(code) }
            #[inline(always)]
            pub(crate) const fn code(self) -> u8 { self.0 }
        }
    };
}

sparse_opcode! {
    Same,
    HALVE_ADD = 0, SAT_ADD = 1, ROUND_HALVE_ADD = 2, HALVE_SUB = 4, SAT_SUB = 5, GREATER = 6, GREATER_EQUAL = 7, SHIFT = 8,
    SAT_SHIFT = 9, ROUND_SHIFT = 10, SAT_ROUND_SHIFT = 11, MAX = 12, MIN = 13, ABS_DIFF = 14, ACCUMULATE_DIFF = 15,
    ADD_SUB = 16, TEST_EQUAL = 17, ACCUMULATE_PRODUCT = 18, MULTIPLY = 19, PAIR_MAX = 20, PAIR_MIN = 21, DOUBLE_HIGH = 22,
    PAIR_ADD = 23
}
sparse_opcode! {
    Misc,
    REVERSE = 0, REVERSE16 = 1, PAIR_ADD_LONG = 2, SAT_MIXED_ADD = 3, COUNT_LEADING = 4, COUNT_BITS = 5, PAIR_ACCUMULATE = 6,
    SAT_ABS_NEG = 7, GREATER_ZERO = 8, EQUAL_ZERO = 9, LESS_ZERO = 10, ABS_NEG = 11, NARROW = 18, SHIFT_LONG = 19,
    SAT_NARROW = 20
}
operand! {
    Different, 15,
    AddLong = 0, AddWide = 1, SubLong = 2, SubWide = 3, AddHigh = 4, AccumulateDiff = 5, SubHigh = 6, AbsDiff = 7,
    MultiplyAdd = 8, DoubleAdd = 9, MultiplySub = 10, DoubleSub = 11, Multiply = 12, Double = 13, Polynomial = 14
}
operand! {
    Shift, 15,
    Right = 0, Accumulate = 1, RoundRight = 2, RoundAccumulate = 3, InsertRight = 4, Left = 5, InsertLeft = 6, SatLeft = 7,
    SatUnsigned = 8, Narrow = 9, RoundNarrow = 10, SatNarrow = 11, SatRoundNarrow = 12, Long = 13
}
sparse_opcode! {
    Reduction,
    ADD = 0, ADD_LONG = 3, MAX = 10, MIN = 26
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Integer<K> {
    pub(crate) regs: Registers,
    pub(crate) kind: K,
    pub(crate) size: Size,
    pub(crate) length: Length,
    pub(crate) mode: Mode,
    pub(crate) variant: Variant,
    pub(crate) immediate: u32,
}

impl<K> Integer<K> {
    fn decode(word: u32, kind: K) -> Self {
        let mode = Mode::new(byte(word, 28, 1));
        let length = match mode {
            Mode::Vector => Length::new(byte(word, 30, 1)),
            Mode::Scalar => Length::D64,
        };
        Self {
            regs: Registers::decode(word),
            kind,
            size: Size::new(byte(word, 22, 2)),
            length,
            mode,
            variant: Variant::new(byte(word, 29, 1)),
            immediate: 0,
        }
    }

    #[inline(always)]
    pub(crate) fn of(i: &Insn, kind: impl FnOnce(u8) -> K) -> Self {
        Self {
            regs: Registers::of(i),
            kind: kind(i.a),
            size: Size::new(i.b),
            length: if i.c == 0 { Length::D64 } else { Length::Q128 },
            mode: if i.ra == 0 { Mode::Vector } else { Mode::Scalar },
            variant: if i.sf == 0 { Variant::Base } else { Variant::Alternate },
            immediate: low32(i.imm.cast_unsigned()),
        }
    }

    fn store(self, op: Op, code: impl FnOnce(K) -> u8) -> Insn {
        let mut i = self.regs.store(op);
        i.a = code(self.kind);
        i.b = self.size.code();
        i.c = self.length.code();
        i.ra = self.mode.code();
        i.sf = self.variant.code();
        i.imm = i64::from(self.immediate);
        i
    }

    #[inline(always)]
    fn write(self, st: &mut CpuState, (out, saturated): (W, bool)) -> Flow {
        if saturated {
            st.fpsr |= FPSR_QC;
        }
        st.set_v_pair(self.regs.rd, out);
        Flow::Next
    }
}

type Decoded = Result<Insn, &'static str>;

fn scalar_same(x: Integer<Same>) -> Decoded {
    let double = x.size == Size::Double;
    match x.kind {
        Same::GREATER | Same::GREATER_EQUAL | Same::SHIFT | Same::ROUND_SHIFT | Same::ADD_SUB | Same::TEST_EQUAL if !double => {
            return Err("scalar three-same (needs a doubleword)\0")
        }
        Same::DOUBLE_HIGH if matches!(x.size, Size::Byte | Size::Double) => return Err("SQDMULH scalar (reserved size)\0"),
        Same::SAT_ADD
        | Same::SAT_SUB
        | Same::SAT_SHIFT
        | Same::SAT_ROUND_SHIFT
        | Same::GREATER
        | Same::GREATER_EQUAL
        | Same::SHIFT
        | Same::ROUND_SHIFT
        | Same::ADD_SUB
        | Same::TEST_EQUAL
        | Same::DOUBLE_HIGH => {}
        _ => return Err("scalar three-same (no scalar form)\0"),
    }

    Ok(x.store(Op::V3S, Same::code))
}

pub(crate) fn same(word: u32) -> Decoded {
    let x = Integer::decode(word, Same::new(byte(word, 11, 5)));
    let double = x.size == Size::Double;
    if x.mode == Mode::Scalar {
        return scalar_same(x);
    }

    if double && x.length == Length::D64 {
        return Err("three-same (1D reserved)\0");
    }
    if double
        && (matches!(
            x.kind,
            Same::HALVE_ADD
                | Same::ROUND_HALVE_ADD
                | Same::HALVE_SUB
                | Same::MAX
                | Same::MIN
                | Same::ABS_DIFF
                | Same::ACCUMULATE_DIFF
                | Same::ACCUMULATE_PRODUCT
                | Same::PAIR_MAX
                | Same::PAIR_MIN
        ) || x.kind == Same::MULTIPLY && x.variant == Variant::Base)
    {
        return Err("three-same (doubleword reserved)\0");
    }
    if x.kind == Same::MULTIPLY && x.variant == Variant::Alternate && x.size != Size::Byte {
        return Err("PMUL (only bytes)\0");
    }
    if x.kind == Same::DOUBLE_HIGH && matches!(x.size, Size::Byte | Size::Double) {
        return Err("SQDMULH (reserved size)\0");
    }
    if x.kind == Same::PAIR_ADD && x.variant == Variant::Alternate {
        return Err("three-same (reserved)\0");
    }
    Ok(x.store(Op::V3S, Same::code))
}

fn scalar_misc(x: Integer<Misc>, code: u8) -> Decoded {
    let u = x.variant == Variant::Alternate;
    let double = x.size == Size::Double;
    if !matches!(code, 3 | 7 | 18 | 20) && !(matches!(code, 8..=11) && double) {
        return Err("scalar two-reg misc (variant)\0");
    }
    if x.kind == Misc::LESS_ZERO && u {
        return Err("scalar two-reg misc (CMLT has no U form)\0");
    }
    if x.kind == Misc::NARROW && !u || matches!(x.kind, Misc::NARROW | Misc::SAT_NARROW) && double {
        return Err("scalar two-reg misc (reserved)\0");
    }
    Ok(x.store(Op::V2M, Misc::code))
}

impl Misc {
    fn narrow_only(self) -> bool {
        matches!(
            self,
            Misc::REVERSE
                | Misc::REVERSE16
                | Misc::PAIR_ADD_LONG
                | Misc::COUNT_LEADING
                | Misc::COUNT_BITS
                | Misc::PAIR_ACCUMULATE
                | Misc::NARROW
                | Misc::SHIFT_LONG
                | Misc::SAT_NARROW
        )
    }
}
pub(crate) fn misc(word: u32) -> Decoded {
    let code = byte(word, 12, 5);
    let mut x = Integer::decode(word, Misc::new(code));
    let u = x.variant == Variant::Alternate;
    let double = x.size == Size::Double;
    if x.mode == Mode::Scalar {
        return scalar_misc(x, code);
    }
    if double && x.length == Length::D64 {
        return Err("two-reg misc (1D reserved)\0");
    }
    if double && x.kind.narrow_only() {
        return Err("two-reg misc (doubleword reserved)\0");
    }
    if x.kind == Misc::REVERSE && u && x.size == Size::Word {
        return Err("REV32 (reserved size)\0");
    }
    if x.kind == Misc::REVERSE16 && (u || x.size != Size::Byte) {
        return Err("REV16 (reserved)\0");
    }
    if x.kind == Misc::COUNT_BITS && x.size != Size::Byte {
        if !u || x.size != Size::Half {
            return Err("CNT/NOT/RBIT (reserved size)\0");
        }
        // RBIT encodes its operation in the size field and acts on bytes.
        x.size = Size::Byte;
        x.immediate = 1;
    }
    if x.kind == Misc::LESS_ZERO && u {
        return Err("two-reg misc (CMLT has no U form)\0");
    }
    if x.kind == Misc::SHIFT_LONG && !u {
        return Err("two-reg misc (SHLL needs U)\0");
    }
    Ok(x.store(Op::V2M, Misc::code))
}

pub(crate) fn across(word: u32) -> Decoded {
    let kind = match byte(word, 12, 5) {
        3 => Reduction::ADD_LONG,
        10 => Reduction::MAX,
        26 => Reduction::MIN,
        27 if bit(word, 29) => return Err("across lanes (reserved)\0"),
        27 => Reduction::ADD,
        _ => return Err("across lanes (floating point)\0"),
    };
    let x = Integer::decode(word, kind);
    if x.size == Size::Double || x.size == Size::Word && x.length == Length::D64 {
        return Err("across lanes (reserved size)\0");
    }
    Ok(x.store(Op::VACROSS, Reduction::code))
}

pub(crate) fn different(word: u32) -> Decoded {
    let code = byte(word, 12, 4);
    let x = Integer::decode(word, Different::new(code));
    let u = x.variant == Variant::Alternate;
    if x.size == Size::Double {
        return Err(if x.kind == Different::Polynomial && !u {
            "PMULL of 64-bit elements (FEAT_PMULL)\0"
        } else {
            "three different (reserved size)\0"
        });
    }
    if matches!(x.kind, Different::DoubleAdd | Different::DoubleSub | Different::Double) && (u || x.size == Size::Byte) {
        return Err("SQDMLAL/SQDMLSL/SQDMULL (reserved)\0");
    }
    if x.kind == Different::Polynomial {
        return Err("PMULL (only bytes)\0");
    }
    if code == 15 {
        return Err("three different (reserved opcode)\0");
    }
    Ok(x.store(Op::VDIFF, Different::code))
}

fn shift_kind(word: u32, size: Size) -> Result<Shift, &'static str> {
    let u = bit(word, 29);
    Ok(match byte(word, 11, 5) {
        op @ (0 | 2 | 4 | 6) => Shift::new(op >> 1),
        8 if !u => return Err("shift by immediate (SRI needs U)\0"),
        8 => Shift::InsertRight,
        10 if u => Shift::InsertLeft,
        10 => Shift::Left,
        12 if !u => return Err("shift by immediate (SQSHLU needs U)\0"),
        12 => Shift::SatUnsigned,
        14 => Shift::SatLeft,
        16..=19 if size == Size::Double => return Err("shift by immediate (narrowing, immh = 1xxx reserved)\0"),
        op @ 16..=19 => Shift::new(op.wrapping_sub(7)),
        20 if bit(word, 28) => return Err("shift by immediate (scalar SSHLL)\0"),
        20 if size == Size::Double => return Err("shift by immediate (SSHLL reserved)\0"),
        20 => Shift::Long,
        _ => return Err("shift by immediate (variant: fixed-point conversion)\0"),
    })
}

pub(crate) fn shift(word: u32) -> Decoded {
    let high = byte(word, 19, 4);
    if high == 0 {
        return Err("shift by immediate (immh=0)\0");
    }
    let size = Size::new(low8(u64::from(7u32.wrapping_sub(high.leading_zeros()))));
    let kind = shift_kind(word, size)?;
    let mut x = Integer::decode(word, kind);
    x.size = size;
    let amount = u32::from(byte(word, 16, 7));
    x.immediate = match kind {
        Shift::Left | Shift::InsertLeft | Shift::SatLeft | Shift::SatUnsigned | Shift::Long => amount.wrapping_sub(size.bits()),
        Shift::Right
        | Shift::Accumulate
        | Shift::RoundRight
        | Shift::RoundAccumulate
        | Shift::InsertRight
        | Shift::Narrow
        | Shift::RoundNarrow
        | Shift::SatNarrow
        | Shift::SatRoundNarrow => (2 * size.bits()).wrapping_sub(amount),
    };
    if x.mode == Mode::Scalar && kind.code() <= 6 && size != Size::Double {
        return Err("scalar shift by immediate (needs a doubleword)\0");
    }
    if x.mode == Mode::Vector && size == Size::Double && x.length == Length::D64 {
        return Err("shift by immediate (1D reserved)\0");
    }
    Ok(x.store(Op::VSHIFT, Shift::code))
}

pub(crate) fn element(word: u32) -> Decoded {
    let size = Size::new(byte(word, 22, 2));
    if !matches!(size, Size::Half | Size::Word) {
        return Err("by element (reserved size)\0");
    }
    let u = bit(word, 29);
    let code = byte(word, 12, 4);
    let kind = match code {
        0 | 4 if u => Same::ACCUMULATE_PRODUCT,
        8 if !u => Same::MULTIPLY,
        12 | 13 if !u => Same::DOUBLE_HIGH,
        2 | 6 | 10 | 3 | 7 | 11 if !u || code & 1 == 0 => {
            if bit(word, 28) {
                return Err("scalar by element (long form not implemented)\0");
            }
            let operation = match code {
                2 => Different::MultiplyAdd,
                6 => Different::MultiplySub,
                10 => Different::Multiply,
                3 => Different::DoubleAdd,
                7 => Different::DoubleSub,
                _ => Different::Double,
            };
            let x = element_operands(word, operation);
            return Ok(x.store(Op::VELEML, Different::code));
        }
        0 | 3 | 4 | 7 | 8 | 11 | 12 | 13 => return Err("by element (reserved)\0"),
        _ => return Err("by element (reserved opcode)\0"),
    };
    if bit(word, 28) && kind != Same::DOUBLE_HIGH {
        return Err("scalar by element (long form not implemented)\0");
    }
    let mut x = element_operands(word, kind);
    x.variant = if matches!(code, 4 | 13) { Variant::Alternate } else { Variant::Base };
    Ok(x.store(Op::VELEM, Same::code))
}

fn element_operands<K>(word: u32, kind: K) -> Integer<K> {
    let mut x = Integer::decode(word, kind);
    x.immediate = if x.size == Size::Half {
        x.regs.rm = Reg::new(byte(word, 16, 4));
        u32::from(byte(word, 11, 1) << 2 | byte(word, 20, 2))
    } else {
        u32::from(byte(word, 11, 1) << 1 | byte(word, 21, 1))
    };
    x
}

// Byte offsets wrap within the register, including unaligned accesses across its end.
#[inline(always)]
fn byte_shift(offset: usize) -> u32 {
    let [lo, ..] = offset.to_le_bytes();
    8 * u32::from(lo & 15)
}

#[inline(always)]
fn byte_mask(len: usize) -> u64 {
    if len >= 8 {
        return u64::MAX;
    }
    let [n, ..] = len.to_le_bytes();
    ones(8 * u32::from(n))
}

#[inline(never)]
pub fn ldn(b: &[u8; 16], off: usize, n: usize) -> u64 {
    let v = u128::from_le_bytes(*b).rotate_right(byte_shift(off));
    split(&v.to_le_bytes()).0 & byte_mask(n)
}

#[inline(never)]
pub fn stn(b: &mut [u8; 16], off: usize, n: usize, v: u64) {
    let r = byte_shift(off);
    let m = u128::from(byte_mask(n));
    let w = u128::from_le_bytes(*b).rotate_right(r);
    *b = ((w & !m) | (u128::from(v) & m)).rotate_left(r).to_le_bytes();
}

#[derive(Clone, Copy)]
struct Lane {
    bits: u32,
    mask: u64,
    max: i64,
}

impl Lane {
    #[inline(always)]
    fn new(size: Size) -> Self {
        let bits = size.bits();
        Self { bits, mask: ones(bits), max: ones(bits - 1).cast_signed() }
    }

    #[inline(always)]
    fn signed(self, x: u64) -> i64 {
        sign_extend(x, self.bits)
    }

    #[inline(always)]
    fn saturate(self, x: i64, qc: &mut bool) -> u64 {
        *qc |= x > self.max || x < !self.max;
        if x > self.max {
            self.max
        } else if x < !self.max {
            !self.max
        } else {
            x
        }
        .cast_unsigned()
    }

    #[inline(always)]
    fn unsigned(self, x: u64, qc: &mut bool) -> u64 {
        *qc |= x > self.mask;
        x.min(self.mask)
    }

    #[inline(always)]
    fn to_unsigned(self, x: i64, qc: &mut bool) -> u64 {
        *qc |= x < 0;
        self.unsigned(x.max(0).cast_unsigned(), qc)
    }

    #[inline(always)]
    fn left_unsigned(self, x: u64, shift: u32, qc: &mut bool) -> u64 {
        let over = x > self.mask.unbounded_shr(shift);
        *qc |= over;
        if over {
            self.mask
        } else {
            x.wrapping_shl(shift)
        }
    }

    #[inline(always)]
    fn left_signed(self, x: i64, shift: u32, qc: &mut bool) -> u64 {
        let limit = self.max >> shift.min(63);
        if x > limit || x < !limit || (shift >= self.bits && x != 0) {
            *qc = true;
            return (if x < 0 { !self.max } else { self.max }).cast_unsigned();
        }
        x.cast_unsigned().wrapping_shl(shift)
    }

    #[inline(always)]
    fn mixed(self, kind: Variant, src: u64, dst: u64) -> (u64, bool) {
        let mut qc;
        let r = match kind {
            Variant::Base => {
                let (sum, over) = self.signed(dst).overflowing_add_unsigned(src);
                qc = over;
                self.saturate(if over { i64::MAX } else { sum }, &mut qc)
            }
            Variant::Alternate => {
                let v = self.signed(src);
                let (sum, over) = dst.overflowing_add_signed(v);
                qc = over;
                self.unsigned(
                    if !over {
                        sum
                    } else if v < 0 {
                        0
                    } else {
                        self.mask
                    },
                    &mut qc,
                )
            }
        };
        (r, qc)
    }
}

#[inline(always)]
fn right(x: u64, bits: u32, shift: u32, kind: Variant) -> u64 {
    match kind {
        Variant::Base => (sign_extend(x, bits) >> shift.min(63)).cast_unsigned(),
        Variant::Alternate => x.unbounded_shr(shift),
    }
}

#[inline(always)]
fn lane(word: W, offset: u32) -> u64 {
    if offset < 64 {
        word.0 >> offset
    } else {
        word.1.wrapping_shr(offset)
    }
}

// A lane result may be sign extended. Discard those bits before placing it.
#[derive(Default)]
struct Output {
    pair: W,
    qc: bool,
    offset: u32,
}

impl Output {
    #[inline(always)]
    fn push(&mut self, bits: u32, value: u64) {
        let word = if self.offset < 64 { &mut self.pair.0 } else { &mut self.pair.1 };
        *word |= (value & ones(bits)).wrapping_shl(self.offset);
        self.offset += bits;
    }
}

impl<K> Integer<K> {
    #[inline(always)]
    fn width(&self) -> u32 {
        match (self.mode, self.length) {
            (Mode::Scalar, _) => self.size.bits(),
            (Mode::Vector, Length::D64) => 64,
            (Mode::Vector, Length::Q128) => 128,
        }
    }
}

impl Integer<Same> {
    #[inline(always)]
    fn shift_lane(&self, x: u64, amount: i8, qc: &mut bool) -> u64 {
        let l = Lane::new(self.size);
        let shift = u32::from(amount.unsigned_abs());
        if amount < 0 {
            let result = right(x, l.bits, shift, self.variant);
            let round = matches!(self.kind, Same::ROUND_SHIFT | Same::SAT_ROUND_SHIFT);
            let bit = right(x, l.bits, shift.wrapping_sub(1), self.variant) & 1;
            return result.wrapping_add(if round { bit } else { 0 });
        }
        if matches!(self.kind, Same::SHIFT | Same::ROUND_SHIFT) {
            return x.unbounded_shl(shift);
        }
        match self.variant {
            Variant::Base => l.left_signed(l.signed(x), shift, qc),
            Variant::Alternate => l.left_unsigned(x, shift, qc),
        }
    }

    #[inline(always)]
    fn lanes(self, n: W, m: W) -> (W, bool) {
        let l = Lane::new(self.size);
        let mut out = Output::default();
        let bias = if self.variant == Variant::Alternate { 1i64 << (l.bits - 2) } else { 0 };
        while out.offset < self.width() {
            let x = lane(n, out.offset);
            let y = lane(m, out.offset);
            let v = if self.kind == Same::DOUBLE_HIGH {
                let p = l.signed(x).wrapping_mul(l.signed(y));
                l.saturate(p.wrapping_add(bias) >> (l.bits - 1), &mut out.qc)
            } else {
                self.shift_lane(x & l.mask, low8(y).cast_signed(), &mut out.qc)
            };
            out.push(l.bits, v);
        }
        (out.pair, out.qc)
    }
}

impl Integer<Different> {
    #[inline(always)]
    fn lanes(self, n: W, m: W, d: W) -> (W, bool) {
        let l = Lane::new(self.size);
        let bits = 2 * l.bits;
        let max = ones(bits - 1).cast_signed();
        let n = self.length.half(n);
        let m = self.length.half(m);
        let mut out = Output::default();
        while out.offset < 128 {
            let k = out.offset;
            let a = l.signed(n.wrapping_shr(k / 2));
            let b = l.signed(m.wrapping_shr(k / 2));
            let p = a.wrapping_mul(b);
            // Only minimum times minimum overflows the doubled product.
            let overflow = p == 1i64.wrapping_shl(bits - 2);
            out.qc |= overflow;
            let product = if overflow { max } else { p.wrapping_mul(2) };
            if self.kind == Different::Double {
                out.push(bits, product.cast_unsigned());
                continue;
            }
            let acc = sign_extend(lane(d, k), bits);
            let (v, over) = if self.kind == Different::DoubleAdd { acc.overflowing_add(product) } else { acc.overflowing_sub(product) };
            out.qc |= over || v > max || v < !max;
            let result = (if over {
                if acc < 0 {
                    !max
                } else {
                    max
                }
            } else {
                v.min(max).max(!max)
            })
            .cast_unsigned();
            out.push(bits, result);
        }
        (out.pair, out.qc)
    }
}

impl Integer<Shift> {
    #[inline(always)]
    fn narrow_lane(&self, x: u64, qc: &mut bool) -> u64 {
        let l = Lane::new(self.size);
        let kind = if matches!(self.kind, Shift::Narrow | Shift::RoundNarrow) { Variant::Base } else { self.variant };
        let r = right(x, 2 * l.bits, self.immediate, kind);
        let round = matches!(self.kind, Shift::RoundNarrow | Shift::SatRoundNarrow);
        let bit = x.unbounded_shr(self.immediate.wrapping_sub(1)) & 1;
        let v = r.wrapping_add(if round { bit } else { 0 });
        if matches!(self.kind, Shift::Narrow | Shift::RoundNarrow) {
            l.to_unsigned(v.cast_signed(), qc)
        } else if kind == Variant::Alternate {
            l.unsigned(v, qc)
        } else {
            l.saturate(v.cast_signed(), qc)
        }
    }

    #[inline(always)]
    fn lanes(self, src: W, d: W) -> (W, bool) {
        let l = Lane::new(self.size);
        let mut out = Output::default();
        if !matches!(self.kind, Shift::SatLeft | Shift::SatUnsigned) {
            let width = if self.mode == Mode::Scalar { l.bits } else { 64 };
            while out.offset < width {
                let x = lane(src, 2 * out.offset) & ones(2 * l.bits);
                let v = self.narrow_lane(x, &mut out.qc);
                out.push(l.bits, v);
            }
            return (self.length.narrow(d, out.pair.0), out.qc);
        }
        while out.offset < self.width() {
            let x = lane(src, out.offset) & l.mask;
            let v = if self.kind == Shift::SatUnsigned {
                let signed = l.signed(x);
                out.qc |= signed < 0;
                l.left_unsigned(signed.max(0).cast_unsigned(), self.immediate, &mut out.qc)
            } else if self.variant == Variant::Alternate {
                l.left_unsigned(x, self.immediate, &mut out.qc)
            } else {
                l.left_signed(l.signed(x), self.immediate, &mut out.qc)
            };
            out.push(l.bits, v);
        }
        (out.pair, out.qc)
    }
}

impl Integer<Misc> {
    // Computing just lane zero took 0.63x on wasm32 SUQADD B.
    #[inline(always)]
    fn scalar(self, src: u64, d: u64) -> (W, bool) {
        let l = Lane::new(self.size);
        let u = self.variant == Variant::Alternate;
        let x = l.signed(src);
        let mut qc = false;
        let value = match self.kind {
            Misc::SAT_MIXED_ADD => {
                let (v, sat) = l.mixed(self.variant, src & l.mask, d & l.mask);
                qc = sat;
                v
            }
            Misc::SAT_ABS_NEG => {
                qc = x == !l.max;
                if qc {
                    l.max
                } else if u {
                    x.wrapping_neg()
                } else {
                    x.wrapping_abs()
                }
                .cast_unsigned()
            }
            Misc::GREATER_ZERO => 0u64.wrapping_sub(u64::from(if u { x >= 0 } else { x > 0 })),
            Misc::EQUAL_ZERO => 0u64.wrapping_sub(u64::from(if u { x <= 0 } else { x == 0 })),
            Misc::LESS_ZERO => 0u64.wrapping_sub(u64::from(x < 0)),
            Misc::ABS_NEG => if u { x.wrapping_neg() } else { x.wrapping_abs() }.cast_unsigned(),
            Misc::NARROW => l.to_unsigned(sign_extend(src, 2 * l.bits), &mut qc),
            Misc::SAT_NARROW if u => l.unsigned(src & ones(2 * l.bits), &mut qc),
            Misc::SAT_NARROW => l.saturate(sign_extend(src, 2 * l.bits), &mut qc),
            _ => 0,
        };
        ((value & l.mask, 0), qc)
    }

    #[inline(always)]
    fn lanes(self, src: W, d: W) -> (W, bool) {
        let l = Lane::new(self.size);
        let mut out = Output::default();
        if matches!(self.kind, Misc::NARROW | Misc::SAT_NARROW) {
            while out.offset < 64 {
                let x = lane(src, 2 * out.offset) & ones(2 * l.bits);
                let v = sign_extend(x, 2 * l.bits);
                let result = if self.kind == Misc::NARROW {
                    l.to_unsigned(v, &mut out.qc)
                } else if self.variant == Variant::Alternate {
                    l.unsigned(x, &mut out.qc)
                } else {
                    l.saturate(v, &mut out.qc)
                };
                out.push(l.bits, result);
            }
            return (self.length.narrow(d, out.pair.0), out.qc);
        }
        while out.offset < self.width() {
            let x = lane(src, out.offset) & l.mask;
            let result = if self.kind == Misc::SAT_MIXED_ADD {
                let (value, over) = l.mixed(self.variant, x, lane(d, out.offset) & l.mask);
                out.qc |= over;
                value
            } else if self.variant == Variant::Alternate {
                u64::from(x.leading_zeros().wrapping_sub(64 - l.bits))
            } else {
                let magnitude = (x ^ (l.signed(x) >> 63).cast_unsigned()) & l.mask;
                u64::from(magnitude.leading_zeros().wrapping_sub(65 - l.bits))
            };
            out.push(l.bits, result);
        }
        (out.pair, out.qc)
    }
}

impl<K> Integer<K> {
    #[inline(always)]
    fn broadcast(&self, st: &CpuState) -> W {
        let src = st.v_pair(self.regs.rm);
        let l = simd_lanes::L::new(u32::from(self.size.code()));
        let offset = self.immediate.wrapping_shl(u32::from(self.size.code()));
        let value = simd_lanes::rep(simd_lanes::lane_at(src, offset, l), l);
        (value, value)
    }
}

#[inline(always)]
fn three_same(i: &Insn, st: &mut CpuState, m: impl FnOnce(Integer<Same>, &CpuState) -> W) -> Flow {
    let x = Integer::of(i, Same::new);
    let n = st.v_pair(x.regs.rn);
    let m = m(x, st);
    let d = st.v_pair(x.regs.rd);
    let result = match simd_lanes::three_same(x, n, m, d) {
        Some(r) => r,
        None => x.lanes(n, m),
    };
    x.write(st, result)
}

#[inline(always)]
fn three_different(i: &Insn, st: &mut CpuState, m: impl FnOnce(Integer<Different>, &CpuState) -> W) -> Flow {
    let x = Integer::of(i, Different::new);
    let n = st.v_pair(x.regs.rn);
    let m = m(x, st);
    let d = st.v_pair(x.regs.rd);
    let result = match simd_lanes::three_different(x, n, m, d) {
        Some(r) => (r, false),
        None => x.lanes(n, m, d),
    };
    x.write(st, result)
}

#[cfg_attr(target_arch = "wasm32", inline(never))]
#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
pub fn v3s(i: &Insn, st: &mut CpuState) -> Flow {
    three_same(i, st, |x, st| st.v_pair(x.regs.rm))
}

#[cfg_attr(target_arch = "wasm32", inline(never))]
#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
pub fn velem(i: &Insn, st: &mut CpuState) -> Flow {
    three_same(i, st, |x, st| x.broadcast(st))
}

#[cfg_attr(target_arch = "wasm32", inline(never))]
#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
pub fn vdiff(i: &Insn, st: &mut CpuState) -> Flow {
    three_different(i, st, |x, st| st.v_pair(x.regs.rm))
}

#[cfg_attr(target_arch = "wasm32", inline(never))]
#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
pub fn veleml(i: &Insn, st: &mut CpuState) -> Flow {
    three_different(i, st, |x, st| x.broadcast(st))
}

#[cfg_attr(target_arch = "wasm32", inline(never))]
#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
pub fn vshift(i: &Insn, st: &mut CpuState) -> Flow {
    let x = Integer::of(i, Shift::new);
    let src = st.v_pair(x.regs.rn);
    let d = st.v_pair(x.regs.rd);
    let result = match simd_lanes::shift_imm(x, src, d) {
        Some(r) => (r, false),
        None => x.lanes(src, d),
    };
    x.write(st, result)
}

#[cfg_attr(target_arch = "wasm32", inline(never))]
#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
pub fn v2m(i: &Insn, st: &mut CpuState) -> Flow {
    let x = Integer::of(i, Misc::new);
    let src = st.v_pair(x.regs.rn);
    let d = st.v_pair(x.regs.rd);
    if x.mode == Mode::Scalar {
        return x.write(st, x.scalar(src.0, d.0));
    }
    let result = match simd_lanes::miscellaneous(x, src, d) {
        Some(r) => r,
        None => x.lanes(src, d),
    };
    x.write(st, result)
}

#[cfg_attr(target_arch = "wasm32", inline(never))]
#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
pub fn vacross(i: &Insn, st: &mut CpuState) -> Flow {
    let x = Integer::of(i, Reduction::new);
    let src = st.v_pair(x.regs.rn);
    let value = simd_lanes::across(x, src);
    st.set_v_pair(x.regs.rd, (value, 0));
    Flow::Next
}

#[test]
fn scalar_saturation_uses_only_lane_zero() -> Result<(), crate::Error> {
    use crate::{Engine, Event, Prot, RunFlags};

    let engine = Engine::new()?;
    let pc = 0x10000;
    engine.map(pc, 4096, Prot::R | Prot::X)?;
    // SQADD B31, B31, B31
    engine.write(pc, &0x5e3f_0fffu32.to_le_bytes())?;
    engine.write(pc + 4, &0xd400_0001u32.to_le_bytes())?;
    let mut cpu = engine.new_cpu()?;
    let r = Reg::new(31);
    for (byte, expected, flags) in [(1, 2, 0x10), (64, 127, 0x10 | FPSR_QC), (0, 0, 0x10 | FPSR_QC)] {
        let st = cpu.state();
        st.pc = pc;
        st.fpsr |= 0x10;
        st.set_v_pair(r, (0x7f7f_7f7f_7f7f_7f00 | byte, 0x7f7f_7f7f_7f7f_7f7f));
        assert!(matches!(cpu.run(0, RunFlags::NONE)?, Event::Syscall { .. }));
        assert_eq!(cpu.state().v_pair(r), (expected, 0));
        assert_eq!(cpu.state().fpsr, flags);
    }
    Ok(())
}

#[test]
fn integer_operands_round_trip() -> Result<(), &'static str> {
    let i = element(0x0f42_2020)?;
    let x = Integer::of(&i, Different::new);
    assert_eq!(x.kind, Different::MultiplyAdd);
    assert_eq!(x, Integer::of(&x.store(Op::VELEML, Different::code), Different::new));
    let i = shift(0x0f0f_0420)?;
    let x = Integer::of(&i, Shift::new);
    assert_eq!(x.immediate, 1);
    assert_eq!(x, Integer::of(&x.store(Op::VSHIFT, Shift::code), Shift::new));
    Ok(())
}
