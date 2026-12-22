use super::{
    classes::{Destination, Flow, Word},
    Mem, State, Stop,
};

const C: u32 = 1 << 29;

fn nz(value: u32) -> u32 {
    (value & 0x80000000) | (u32::from(value == 0) << 30)
}

// Register counts use their low byte. Immediate zero encodes 32 (right shifts) or RRX.
fn shift(x: u32, kind: u32, count: u32, imm: bool, carry: bool) -> (u32, bool) {
    if count == 0 {
        if !imm || kind == 0 {
            return (x, carry);
        }
        if kind == 3 {
            return ((u32::from(carry) << 31) | x >> 1, x & 1 != 0);
        }
    }
    let n = if count == 0 { 32 } else { count };
    match kind {
        0 => (x.checked_shl(n).unwrap_or(0), n <= 32 && x.wrapping_shr(32u32.wrapping_sub(n)) & 1 != 0),
        1 => (x.checked_shr(n).unwrap_or(0), n <= 32 && x.wrapping_shr(n - 1) & 1 != 0),
        2 => (((x as i32) >> n.min(31)) as u32, x >> (n - 1).min(31) & 1 != 0),
        _ => {
            let value = x.rotate_right(n);
            (value, value >> 31 != 0)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Count {
    Immediate(u8),
    Register(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Operand {
    Register(u8),
    Immediate { value: u32, carry: Option<bool> },
    Shift { reg: u8, kind: u8, count: Count },
}

impl Operand {
    pub fn immediate(value: u32) -> Self {
        Self::Immediate { value, carry: None }
    }

    pub(super) fn shifted(w: Word, register: bool) -> Self {
        if !register && w.0 & 0xfe0 == 0 {
            return Self::Register(w.reg(0));
        }
        let count = if register { Count::Register(w.reg(8)) } else { Count::Immediate((w.0 >> 7 & 31) as u8) };
        Self::Shift { reg: w.reg(0), kind: (w.0 >> 5 & 3) as u8, count }
    }

    pub fn value(self, s: &State) -> (u32, bool) {
        let c = s.apsr & C != 0;
        match self {
            Self::Register(reg) => (s.operand(reg), c),
            Self::Immediate { value, carry } => (value, carry.unwrap_or(c)),
            Self::Shift { reg, kind, count } => {
                let n = match count {
                    Count::Immediate(n) => u32::from(n),
                    Count::Register(r) => s.operand(r) & 255,
                };
                shift(s.operand(reg), u32::from(kind), n, matches!(count, Count::Immediate(_)), c)
            }
        }
    }
}

fn add(x: u32, y: u32, c: bool) -> (u32, u32) {
    let sum = u64::from(x) + u64::from(y) + u64::from(c);
    let result = sum as u32;
    let overflow = (!(x ^ y) & (x ^ result)) >> 31;
    (result, nz(result) | ((sum >> 32) as u32) << 29 | overflow << 28)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Flags {
    Never,
    Always,
    OutsideIt,
}

impl From<bool> for Flags {
    fn from(set: bool) -> Self {
        if set {
            Self::Always
        } else {
            Self::Never
        }
    }
}

impl Flags {
    fn writes(self, s: &State) -> bool {
        self == Self::Always || self == Self::OutsideIt && s.it == 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Data {
    pub(crate) op: u8,
    pub(crate) rn: u8,
    pub(crate) dst: Option<Destination>,
    pub(crate) flags: Flags,
    pub(crate) rhs: Operand,
}

impl Data {
    pub(super) fn decode(w: Word) -> Option<Result<Self, Stop>> {
        let group = w.0 >> 25 & 7;
        if group > 1 || group == 0 && w.0 & 0x90 == 0x90 {
            return None;
        }
        let (rn, rd, rs, rm) = (w.reg(16), w.reg(12), w.reg(8), w.reg(0));
        let op = (w.0 >> 21 & 15) as u8;
        let test = (8..12).contains(&op);
        let register = group == 0 && w.bit(4);
        // Miscellaneous instructions and status register transfers have this prefix.
        if test && !w.bit(20) {
            return None;
        }
        // An exception return is unpredictable in user mode.
        if rd == 15 && w.bit(20) {
            return Some(Err(Stop::Unpredictable));
        }
        if test && rd != 0 || matches!(op, 13 | 15) && rn != 0 || register && [rn, rd, rs, rm].contains(&15) {
            return Some(Err(Stop::Unpredictable));
        }
        let rhs = if group == 1 {
            let rot = (w.0 >> 8 & 15) * 2;
            let value = (w.0 & 255).rotate_right(rot);
            Operand::Immediate { value, carry: (rot != 0).then_some(value >> 31 != 0) }
        } else {
            Operand::shifted(w, register)
        };
        Some(Ok(Self { op, rn, dst: (!test).then(|| Destination::new(rd)), flags: w.bit(20).into(), rhs }))
    }

    #[inline(always)]
    pub(super) fn execute(self, _: &mut Mem, s: &mut State) -> Result<Flow, Stop> {
        self.run(s)
    }

    fn run(self, s: &mut State) -> Result<Flow, Stop> {
        if self.flags.writes(s) {
            self.apply::<true>(s)
        } else {
            self.apply::<false>(s)
        }
    }

    #[inline(always)]
    fn apply<const SET: bool>(self, s: &mut State) -> Result<Flow, Stop> {
        let (b, sc) = self.rhs.value(s);
        let a = if s.thumb && self.rn == 15 && matches!(self.rhs, Operand::Immediate { .. }) { s.operand(15) & !3 } else { s.operand(self.rn) };
        let val = calculate::<SET>(s, self.op, a, b, sc);
        match self.dst {
            Some(d) => d.write(s, val),
            None => Ok(Flow::Next),
        }
    }
}

#[inline(always)]
fn calculate<const SET: bool>(s: &mut State, op: u8, a: u32, b: u32, sc: bool) -> u32 {
    let carry = s.apsr & C != 0;
    let logical = |x| (x, nz(x) | (u32::from(sc) << 29) | (s.apsr & (1 << 28)));

    let (val, flags) = match op {
        0 | 8 => logical(a & b),
        1 | 9 => logical(a ^ b),
        2 | 10 => add(a, !b, true),
        3 => add(b, !a, true),
        4 | 11 => add(a, b, false),
        5 => add(a, b, carry),
        6 => add(a, !b, carry),
        7 => add(b, !a, carry),
        12 => logical(a | b),
        13 => logical(b),
        14 => logical(a & !b),
        15 => logical(!b),
        _ => logical(a | !b),
    };
    if SET {
        s.apsr = (s.apsr & 0x0fffffff) | flags;
    }
    val
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    Register,
    Immediate,
    ShiftImmediate,
    ShiftRegister,
}

// Only cached instructions use this form. PC reads and writes stay with Data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FlatData {
    op: u8,
    rn: u8,
    rd: u8,
    flags: Flags,
    source: Source,
    rm: u8,
    kind: u8,
    count: u8,
    value: u32,
    carry: Option<bool>,
}

impl FlatData {
    pub(super) fn new(d: Data) -> Option<Self> {
        if d.rn == 15 && !matches!(d.op, 13 | 15) {
            return None;
        }
        let rd = match d.dst {
            Some(Destination::Register(r)) => r,
            None => 15,
            _ => return None,
        };
        let rn = if d.rn == 15 { 0 } else { d.rn };
        let mut f = Self { op: d.op, rn, rd, flags: d.flags, source: Source::Register, rm: 0, kind: 0, count: 0, value: 0, carry: None };
        match d.rhs {
            Operand::Register(r) => f.rm = r,
            Operand::Immediate { value, carry } => {
                f.source = Source::Immediate;
                f.value = value;
                f.carry = carry;
            }
            Operand::Shift { reg, kind, count } => {
                f.rm = reg;
                f.kind = kind;
                (f.source, f.count) = match count {
                    Count::Immediate(n) => (Source::ShiftImmediate, n),
                    Count::Register(15) => return None,
                    Count::Register(r) => (Source::ShiftRegister, r),
                };
            }
        }
        (f.rm != 15).then_some(f)
    }

    #[inline(always)]
    pub(super) fn execute(self, _: &mut Mem, s: &mut State) -> Result<Flow, Stop> {
        self.run(s);
        Ok(Flow::Next)
    }

    #[inline(always)]
    fn run(self, s: &mut State) {
        let reg = |r: u8| s.r[usize::from(r & 15)];
        let c = s.apsr & C != 0;
        let (b, sc) = match self.source {
            Source::Register => (reg(self.rm), c),
            Source::Immediate => (self.value, self.carry.unwrap_or(c)),
            Source::ShiftImmediate => shift(reg(self.rm), self.kind.into(), self.count.into(), true, c),
            Source::ShiftRegister => shift(reg(self.rm), self.kind.into(), reg(self.count) & 255, false, c),
        };
        let a = reg(self.rn);
        let value = if self.flags.writes(s) { calculate::<true>(s, self.op, a, b, sc) } else { calculate::<false>(s, self.op, a, b, sc) };
        if self.rd != 15 {
            s.set_reg(self.rd, value);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Accumulate {
    None,
    Pair,
    Separate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Product {
    Subtract(u8),
    Low { accumulate: Option<u8> },
    Long { low: u8, signed: bool, accumulate: Accumulate },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Multiply {
    pub(crate) dst: u8,
    pub(crate) x: u8,
    pub(crate) y: u8,
    pub(crate) product: Product,
    pub(crate) flags: Flags,
}

impl Multiply {
    pub(super) fn decode(w: Word) -> Option<Result<Self, Stop>> {
        let (dst, low, y, x) = (w.reg(16), w.reg(12), w.reg(8), w.reg(0));
        let product = if w.0 & 0x0fc0_00f0 == 0x90 {
            if !w.bit(21) && low != 0 {
                return Some(Err(Stop::Unpredictable));
            }
            Product::Low { accumulate: w.bit(21).then_some(low) }
        } else if w.0 & 0x0ff0_00f0 == 0x0060_0090 {
            Product::Subtract(low)
        } else if w.0 & 0x0f80_00f0 == 0x0080_0090 || w.0 & 0x0ff0_00f0 == 0x0040_0090 {
            if dst == low {
                return Some(Err(Stop::Unpredictable));
            }
            Product::Long {
                low,
                signed: w.bit(23) && w.bit(22),
                accumulate: if !w.bit(23) {
                    Accumulate::Separate
                } else if w.bit(21) {
                    Accumulate::Pair
                } else {
                    Accumulate::None
                },
            }
        } else {
            return None;
        };
        if [dst, low, y, x].contains(&15) {
            return Some(Err(Stop::Unpredictable));
        }
        Some(Ok(Self { dst, x, y, product, flags: w.bit(20).into() }))
    }

    pub(super) fn execute(self, _: &mut Mem, s: &mut State) -> Result<Flow, Stop> {
        let (a, b) = (s.operand(self.x), s.operand(self.y));
        let flags = match self.product {
            Product::Long { low, signed, accumulate } => {
                let p = if signed { (i64::from(a as i32) * i64::from(b as i32)) as u64 } else { u64::from(a) * u64::from(b) };
                let acc = match accumulate {
                    Accumulate::None => 0,
                    Accumulate::Pair => u64::from(s.operand(self.dst)) << 32 | u64::from(s.operand(low)),
                    Accumulate::Separate => u64::from(s.operand(self.dst)) + u64::from(s.operand(low)),
                };
                let p = p.wrapping_add(acc);
                s.set_reg(low, p as u32);
                s.set_reg(self.dst, (p >> 32) as u32);
                ((p >> 32) as u32 & 0x80000000) | (u32::from(p == 0) << 30)
            }
            Product::Subtract(reg) => {
                let v = s.operand(reg).wrapping_sub(a.wrapping_mul(b));
                s.set_reg(self.dst, v);
                nz(v)
            }
            Product::Low { accumulate } => {
                let v = a.wrapping_mul(b).wrapping_add(accumulate.map_or(0, |reg| s.operand(reg)));
                s.set_reg(self.dst, v);
                nz(v)
            }
        };
        if self.flags.writes(s) {
            s.apsr = (s.apsr & 0x3fff_ffff) | flags;
        }
        Ok(Flow::Next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::a32::{
        classes::{Insn32, Op},
        decode_bytes,
    };

    fn compare(bits: u32, thumb: bool, it: u8, r4: u32) {
        let Ok(Op::Data(data)) = decode_bytes(bits, thumb).op else { panic!("data {bits:x}") };
        let Ok(Op::FlatData(flat)) = Insn32::new(bits, thumb, 0).op else { panic!("generic {bits:x}") };
        let mut s = State { r: core::array::from_fn(|n| 0x8000_0001 + n as u32), apsr: 0x380f_0000, thumb, it, ..State::default() };
        s.r[4] = r4;
        let mut expected = s.clone();
        data.run(&mut expected).unwrap();
        flat.run(&mut s);
        assert_eq!((s.r, s.apsr), (expected.r, expected.apsr), "{bits:x}");
    }

    #[test]
    fn flat_rejects_pc_shift_count() {
        let Ok(Op::Data(mut data)) = decode_bytes(0xe071_2473, false).op else { panic!() };
        data.rhs = Operand::Shift { reg: 3, kind: 3, count: Count::Register(15) };
        assert!(FlatData::new(data).is_none());
    }

    #[test]
    fn flat_data() {
        for bits in [
            0xe011_2003,
            0xe021_2183,
            0xe251_2001,
            0xe071_2473,
            0xe081_2003,
            0xe0b1_2003,
            0xe0d1_2003,
            0xe0f1_2003,
            0xe311_0102,
            0xe331_0101,
            0xe351_0001,
            0xe171_0063,
            0xe181_2003,
            0xe1b0_2063,
            0xe1c1_2003,
            0xe1f0_2003,
        ] {
            compare(bits, false, 0, 5);
        }
        for count in [0, 32, 33, 256] {
            compare(0xe071_2413, false, 0, count);
            compare(0xe071_2473, false, 0, count);
        }
        for bits in [0x1842, 0x2000, 0x4088, 0x43c8, 0x0233_ea41, 0x0001_f04f, 0x0081_ea4f] {
            compare(bits, true, 0, 5);
            compare(bits, true, 8, 5);
        }
    }
}
