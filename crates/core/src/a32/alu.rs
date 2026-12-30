//! ARM and Thumb use the same data operations. The emitter reads the stored opcode,
//! shift and optional carry directly, while the cache excludes PC operands from FlatData.
#![forbid(unsafe_code)]

use super::{
    classes::{Destination, Flow, Word},
    operands::{Amount, ImmediateCarry, Shifted, Source},
    Mem, State, Stop,
};
use crate::bits::{byte, high32, low32, low8, nz, operand, sum, Shift, Width};

const C: u32 = 1 << 29;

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

    pub(super) fn shifted(w: Word) -> Self {
        if w.0 & 0xfe0 == 0 {
            return Self::Register(w.reg(0));
        }
        Self::shift(w, Count::Immediate(byte(w.0, 7, 5)))
    }

    fn shift(w: Word, count: Count) -> Self {
        Self::Shift { reg: w.reg(0), kind: byte(w.0, 5, 2), count }
    }

    pub(super) fn rotated(value: u32, carry: ImmediateCarry) -> Self {
        Self::Immediate { value, carry: carry.store() }
    }

    // Inlining the operand took 0.74x for PC-relative ADD on wasm32.
    #[inline(always)]
    pub(super) fn value(self, s: &State) -> Shifted {
        let c = s.apsr & C != 0;
        match self {
            Self::Register(reg) => Shifted { value: s.operand(reg), carry: c },
            Self::Immediate { value, carry } => ImmediateCarry::of(carry).apply(value, c),
            Self::Shift { reg, kind, count } => {
                let amount = match count {
                    Count::Immediate(n) => Amount::Immediate(n),
                    Count::Register(r) => Amount::Register(low8(u64::from(s.operand(r)))),
                };
                amount.apply(s.operand(reg), Shift::new(kind), c)
            }
        }
    }
}

operand! {
    Operation, 31,
    And = 0, Eor = 1, Sub = 2, Rsb = 3, Add = 4, Adc = 5, Sbc = 6, Rsc = 7,
    Tst = 8, Teq = 9, Cmp = 10, Cmn = 11, Orr = 12, Mov = 13, Bic = 14, Mvn = 15, Orn = 16
}

impl Operation {
    pub(super) fn test(self) -> bool {
        matches!(self, Self::Tst | Self::Teq | Self::Cmp | Self::Cmn)
    }
    fn unary(self) -> bool {
        matches!(self, Self::Mov | Self::Mvn)
    }

    // Without forced inlining wasm32 ADCS took 1.27x as long.
    #[inline(always)]
    fn calculate<const SET: bool>(self, s: &mut State, a: u32, rhs: Shifted) -> u32 {
        let b = rhs.value;
        let carry = s.apsr & C != 0;
        let add = |s: &mut State, x: u32, y: u32, c| {
            let result = sum(Width::W32, u64::from(x), u64::from(y), c);
            if SET {
                s.apsr = s.apsr & 0x0fff_ffff | result.flags().get();
            }
            low32(result.value)
        };
        let logical = |s: &mut State, x: u32| {
            if SET {
                let flags = nz(Width::W32, u64::from(x)).get() | u32::from(rhs.carry) << 29;
                s.apsr = s.apsr & 0x1fff_ffff | flags;
            }
            x
        };
        match self {
            Self::And | Self::Tst => logical(s, a & b),
            Self::Eor | Self::Teq => logical(s, a ^ b),
            Self::Sub | Self::Cmp => add(s, a, !b, true),
            Self::Rsb => add(s, b, !a, true),
            Self::Add | Self::Cmn => add(s, a, b, false),
            Self::Adc => add(s, a, b, carry),
            Self::Sbc => add(s, a, !b, carry),
            Self::Rsc => add(s, b, !a, carry),
            Self::Orr => logical(s, a | b),
            Self::Mov => logical(s, b),
            Self::Bic => logical(s, a & !b),
            Self::Mvn => logical(s, !b),
            Self::Orn => logical(s, a | !b),
        }
    }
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
        let op = Operation::new(byte(w.0, 21, 4));
        let test = op.test();
        let register = group == 0 && w.bit(4);
        // Miscellaneous instructions and status register transfers have this prefix.
        if test && !w.bit(20) {
            return None;
        }
        // An exception return is unpredictable in user mode.
        if rd == 15 && w.bit(20) {
            return Some(Err(Stop::Unpredictable));
        }
        if test && rd != 0 || op.unary() && rn != 0 || register && [rn, rd, rs, rm].contains(&15) {
            return Some(Err(Stop::Unpredictable));
        }
        let rhs = if group == 1 {
            let rot = (w.0 >> 8 & 15) * 2;
            let value = (w.0 & 255).rotate_right(rot);
            Operand::rotated(value, ImmediateCarry::rotation(value, rot))
        } else if register {
            Operand::shift(w, Count::Register(rs))
        } else {
            Operand::shifted(w)
        };
        Some(Ok(Self { op: op.code(), rn, dst: (!test).then(|| Destination::new(rd)), flags: w.bit(20).into(), rhs }))
    }

    #[inline(always)]
    pub(super) fn execute(self, _: &mut Mem, s: &mut State) -> Result<Flow, Stop> {
        self.run(s)
    }

    pub(super) fn run(self, s: &mut State) -> Result<Flow, Stop> {
        if self.flags.writes(s) {
            self.apply::<true>(s)
        } else {
            self.apply::<false>(s)
        }
    }

    #[inline(always)]
    fn apply<const SET: bool>(self, s: &mut State) -> Result<Flow, Stop> {
        let rhs = self.rhs.value(s);
        let lhs = if s.thumb && matches!(self.rhs, Operand::Immediate { .. }) { Source::literal(self.rn) } else { Source::new(self.rn) };
        let val = Operation::new(self.op).calculate::<SET>(s, lhs.read(s), rhs);
        match self.dst {
            Some(d) => d.write(s, val),
            None => Ok(Flow::Next),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Form {
    Register,
    Immediate,
    ShiftImmediate,
    ShiftRegister,
}

// Excluding PC from cached data took 0.64x for register ADDS on wasm32. PC reads and writes stay with Data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FlatData {
    op: Operation,
    rn: u8,
    rd: u8,
    flags: Flags,
    source: Form,
    rm: u8,
    kind: Shift,
    count: u8,
    value: u32,
    carry: ImmediateCarry,
}

impl FlatData {
    pub(super) fn new(d: Data) -> Option<Self> {
        let op = Operation::new(d.op);
        if d.rn == 15 && !op.unary() {
            return None;
        }
        let rd = match d.dst {
            Some(Destination::Register(r)) => r,
            None => 15,
            Some(Destination::Exchange | Destination::ThumbPc) => return None,
        };
        let rn = if d.rn == 15 { 0 } else { d.rn };
        let mut f =
            Self { op, rn, rd, flags: d.flags, source: Form::Register, rm: 0, kind: Shift::Lsl, count: 0, value: 0, carry: ImmediateCarry::Keep };
        match d.rhs {
            Operand::Register(r) => f.rm = r,
            Operand::Immediate { value, carry } => {
                f.source = Form::Immediate;
                f.value = value;
                f.carry = ImmediateCarry::of(carry);
            }
            Operand::Shift { reg, kind, count } => {
                f.rm = reg;
                f.kind = Shift::new(kind);
                (f.source, f.count) = match count {
                    Count::Immediate(n) => (Form::ShiftImmediate, n),
                    Count::Register(15) => return None,
                    Count::Register(r) => (Form::ShiftRegister, r),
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
    pub(super) fn run(self, s: &mut State) {
        let c = s.apsr & C != 0;
        let rhs = match self.source {
            Form::Register => Shifted { value: s.register(self.rm), carry: c },
            Form::Immediate => self.carry.apply(self.value, c),
            Form::ShiftImmediate => Amount::Immediate(self.count).apply(s.register(self.rm), self.kind, c),
            Form::ShiftRegister => Amount::Register(low8(u64::from(s.register(self.count)))).apply(s.register(self.rm), self.kind, c),
        };
        let a = s.register(self.rn);
        let value = if self.flags.writes(s) { self.op.calculate::<true>(s, a, rhs) } else { self.op.calculate::<false>(s, a, rhs) };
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

    // Inlining the multiply took 0.71x for long products on wasm32.
    #[inline(always)]
    pub(super) fn execute(self, _: &mut Mem, s: &mut State) -> Result<Flow, Stop> {
        let (a, b) = (s.register(self.x), s.register(self.y));
        let (width, value) = match self.product {
            Product::Long { low, signed, accumulate } => {
                let p = if signed { (i64::from(a.cast_signed()) * i64::from(b.cast_signed())).cast_unsigned() } else { u64::from(a) * u64::from(b) };
                let acc = match accumulate {
                    Accumulate::None => 0,
                    Accumulate::Pair => u64::from(s.register(self.dst)) << 32 | u64::from(s.register(low)),
                    Accumulate::Separate => u64::from(s.register(self.dst)) + u64::from(s.register(low)),
                };
                let p = p.wrapping_add(acc);
                s.set_reg(low, low32(p));
                s.set_reg(self.dst, high32(p));
                (Width::X64, p)
            }
            Product::Subtract(reg) => {
                let v = s.register(reg).wrapping_sub(a.wrapping_mul(b));
                s.set_reg(self.dst, v);
                (Width::W32, u64::from(v))
            }
            Product::Low { accumulate } => {
                let v = a.wrapping_mul(b).wrapping_add(accumulate.map_or(0, |reg| s.register(reg)));
                s.set_reg(self.dst, v);
                (Width::W32, u64::from(v))
            }
        };
        if self.flags.writes(s) {
            s.apsr = (s.apsr & 0x3fff_ffff) | nz(width, value).get();
        }
        Ok(Flow::Next)
    }
}
