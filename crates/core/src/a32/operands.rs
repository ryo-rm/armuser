//! A32 reads include the pipeline offset for PC and a separate carry result for shifted operands.
#![forbid(unsafe_code)]

use super::State;
use crate::bits::{low32, CarryIn, Cond, Shift, Width};

/// A read of R15 observes the pipeline offset. Literal bases also clear bits 1:0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Source {
    Register(u8),
    Pc,
    AlignedPc,
}

impl Source {
    pub(super) fn new(reg: u8) -> Self {
        if reg == 15 {
            Self::Pc
        } else {
            Self::Register(reg)
        }
    }

    pub(super) fn literal(reg: u8) -> Self {
        if reg == 15 {
            Self::AlignedPc
        } else {
            Self::Register(reg)
        }
    }

    #[inline]
    pub(super) fn read(self, s: &State) -> u32 {
        match self {
            Self::Register(r) => s.register(r),
            Self::Pc => s.r[15].wrapping_add(if s.thumb { 4 } else { 8 }),
            Self::AlignedPc => Self::Pc.read(s) & !3,
        }
    }
}

impl State {
    #[inline]
    pub(super) fn dreg(&self, reg: u8) -> u64 {
        self.d.get(usize::from(reg & 31)).copied().unwrap_or_default()
    }

    #[inline]
    pub(super) fn set_dreg(&mut self, reg: u8, value: u64) {
        if let Some(slot) = self.d.get_mut(usize::from(reg & 31)) {
            *slot = value;
        }
    }

    #[inline]
    pub(super) fn register(&self, reg: u8) -> u32 {
        self.r.get(usize::from(reg & 15)).copied().unwrap_or_default()
    }
}

#[test]
fn pipeline_and_literal_addresses() {
    for (thumb, pc, operand, aligned) in [(false, 0xffff_fffc, 4, 4), (true, 0x1002, 0x1006, 0x1004)] {
        let mut s = State { thumb, ..State::default() };
        s.r[15] = pc;
        s.r[14] = 5;
        assert_eq!(Source::new(15).read(&s), operand);
        assert_eq!(Source::literal(15).read(&s), aligned);
        assert_eq!(Source::literal(14).read(&s), 5);
    }
}

// The T bit at the engine and emitter boundaries.
pub(crate) type ThumbState = bool;

#[derive(Clone, Copy)]
pub(super) struct ItBlock(u8);

impl ItBlock {
    pub(super) fn new(bits: u8) -> Self {
        Self(bits)
    }
    pub(super) fn active(self) -> bool {
        self.0 != 0
    }
    pub(super) fn last(self) -> bool {
        self.0 & 7 == 0
    }
    pub(super) fn condition(self) -> Cond {
        Cond::new(self.0 >> 4)
    }
    pub(super) fn advance(self, s: &mut State) {
        // An IT instruction installs the state for the next instruction.
        if self.active() {
            s.it = if self.last() { 0 } else { self.0 & 0xe0 | (self.0 << 1 & 31) };
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Shifted {
    pub value: u32,
    pub carry: bool,
}

// The stored operand represents an unrotated immediate by an absent carry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ImmediateCarry {
    Keep,
    Clear,
    Set,
}

impl ImmediateCarry {
    pub(super) fn rotation(value: u32, rotation: u32) -> Self {
        if rotation == 0 {
            Self::Keep
        } else if value >> 31 != 0 {
            Self::Set
        } else {
            Self::Clear
        }
    }

    pub(super) fn of(carry: Option<bool>) -> Self {
        match carry {
            None => Self::Keep,
            Some(false) => Self::Clear,
            Some(true) => Self::Set,
        }
    }

    pub(super) fn store(self) -> Option<bool> {
        match self {
            Self::Keep => None,
            Self::Clear => Some(false),
            Self::Set => Some(true),
        }
    }

    pub(super) fn apply(self, value: u32, carry: CarryIn) -> Shifted {
        Shifted { value, carry: self.store().unwrap_or(carry) }
    }
}

pub(super) enum Amount {
    Immediate(u8),
    Register(u8),
}

impl Amount {
    // Immediate zero denotes a 32-bit right shift or RRX. A register count of zero keeps C.
    #[inline]
    pub(super) fn apply(self, x: u32, kind: Shift, carry: CarryIn) -> Shifted {
        let n = match (self, kind) {
            (Self::Register(0), _) | (Self::Immediate(0), Shift::Lsl) => return Shifted { value: x, carry },
            (Self::Immediate(0), Shift::Ror) => return Shifted { value: u32::from(carry) << 31 | x >> 1, carry: x & 1 != 0 },
            (Self::Immediate(0), Shift::Lsr | Shift::Asr) => 32,
            (Self::Register(n) | Self::Immediate(n), _) => u32::from(n),
        };
        let value = match kind {
            Shift::Lsl | Shift::Lsr if n >= 32 => 0,
            Shift::Asr => low32(kind.apply(Width::W32, u64::from(x), n.min(31))),
            Shift::Lsl | Shift::Lsr | Shift::Ror => low32(kind.apply(Width::W32, u64::from(x), n)),
        };
        let carry = match kind {
            Shift::Lsl => n <= 32 && x.wrapping_shr(32u32.wrapping_sub(n)) & 1 != 0,
            Shift::Lsr => n <= 32 && x.wrapping_shr(n - 1) & 1 != 0,
            Shift::Asr => x >> (n - 1).min(31) & 1 != 0,
            Shift::Ror => value >> 31 != 0,
        };
        Shifted { value, carry }
    }
}

#[test]
fn immediate_carry_and_register_counts() {
    for c in [false, true] {
        for (value, rotation, expected) in [(0x80, 0, c), (0x8000_0000, 8, true), (1, 30, false)] {
            let carry = ImmediateCarry::rotation(value, rotation);
            assert_eq!(ImmediateCarry::of(carry.store()).apply(value, c), Shifted { value, carry: expected });
        }
        let x = 0x8000_0001;
        for kind in [Shift::Lsl, Shift::Lsr, Shift::Asr, Shift::Ror] {
            assert_eq!(Amount::Register(0).apply(x, kind, c), Shifted { value: x, carry: c });
        }
        assert_eq!(Amount::Immediate(0).apply(x, Shift::Ror, c), Shifted { value: 0x4000_0000 | u32::from(c) << 31, carry: true });
        assert_eq!(Amount::Register(255).apply(x, Shift::Asr, c), Shifted { value: u32::MAX, carry: true });
    }
}

#[test]
fn then_and_else_slots() {
    let mut s = State { it: 0x0c, ..State::default() };
    let first = ItBlock::new(s.it);
    assert_eq!(first.condition(), Cond::Eq);
    assert!(!first.last());
    first.advance(&mut s);
    let second = ItBlock::new(s.it);
    assert_eq!(second.condition(), Cond::Ne);
    assert!(second.last());
    second.advance(&mut s);
    assert_eq!(s.it, 0);
    s.it = 0x18;
    ItBlock::new(0).advance(&mut s);
    assert_eq!(s.it, 0x18);
}
