//! The cache and emitter share the operation and IT placement. Only the cache specializes PC-free data instructions.
#![forbid(unsafe_code)]
use super::operands::{ItBlock, ThumbState};
use crate::bits::{bit, byte, low16, Cond};

// A32 class registration. Each row owns its allocation, operand decoder and executor.
// The exhaustive test checks the resulting classes against independent encoding masks.
use super::{alu, control, crc, dsp, dual, media, neon, sync, thumb, transfer, vfp, Mem, State, Stop};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Word(pub u32);
impl Word {
    pub fn bit(self, n: u32) -> bool {
        bit(self.0, n)
    }
    pub fn reg(self, n: u32) -> u8 {
        byte(self.0, n, 4)
    }
}

// An explicit target can equal the wrapped sequential address.
pub(crate) enum Flow {
    Next,
    Branch(u32),
    Svc(u32),
}

/// Validated destinations distinguish an interworking PC write from an ordinary register write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Destination {
    Register(u8),
    Exchange,
    ThumbPc,
}

impl Destination {
    pub fn new(reg: u8) -> Self {
        if reg == 15 {
            Self::Exchange
        } else {
            Self::Register(reg)
        }
    }

    pub(super) fn write(self, s: &mut State, val: u32) -> Result<Flow, Stop> {
        match self {
            Self::ThumbPc => Ok(Flow::Branch(val & !1)),
            Self::Exchange => s.exchange(val).map(Flow::Branch),
            Self::Register(reg) => {
                s.set_reg(reg, val);
                Ok(Flow::Next)
            }
        }
    }
}

macro_rules! classes {
    ($($class:ident => $module:ident::$operand:ident),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub(crate) enum Op { $($class($module::$operand)),+, Thumb(thumb::Special), FlatData(alu::FlatData) }

        fn operation(bits: u32) -> Result<Op, Stop> {
            let w = Word(bits);
            $(if let Some(op) = $module::$operand::decode(w) { return op.map(Op::$class); })+
            Err(Stop::Undefined)
        }

        macro_rules! dispatch32 {
            ($value:expr, $mem:ident, $state:ident, $fast:ident) => {
                match $value {
                    Op::FlatData(op) => $fast!(op.execute($mem, $state)),
                    Op::Thumb(op) => $fast!(op.execute($mem, $state)),
                    $(Op::$class(op) => $fast!(op.execute($mem, $state))),+
                }
            };
        }
        pub(super) use dispatch32;
    };
}
classes! {
    Sync => sync::Sync,
    Neon => neon::Neon,
    Crc => crc::Crc,
    Vfp => vfp::Vfp,
    Control => control::Control,
    Multiply => alu::Multiply,
    Media => media::Media,
    Dsp => dsp::Dsp,
    Dual => dual::Dual,
    Transfer => transfer::Transfer,
    Multiple => transfer::Multiple,
    Data => alu::Data,
}

impl Op {
    pub fn writes_pc(self) -> bool {
        match self {
            Self::Control(control::Control::Branch { .. } | control::Control::Exchange { .. }) | Self::Thumb(thumb::Special::Table { .. }) => true,
            Self::Transfer(t) => t.direction == transfer::Direction::Load(Destination::Exchange),
            Self::Multiple(t) => t.load && t.list & 0x8000 != 0,
            Self::Data(d) => matches!(d.dst, Some(Destination::Exchange | Destination::ThumbPc)),
            Self::Control(_)
            | Self::Thumb(_)
            | Self::FlatData(_)
            | Self::Sync(_)
            | Self::Neon(_)
            | Self::Crc(_)
            | Self::Vfp(_)
            | Self::Multiply(_)
            | Self::Media(_)
            | Self::Dsp(_)
            | Self::Dual(_) => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum ItRule {
    Predicated,
    Always,
    Outside,
    Undefined,
    Last,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Instruction {
    pub(crate) condition: u8,
    pub(super) it_rule: ItRule,
    pub(crate) op: Result<Op, Stop>,
}

pub(super) fn decode(bits: u32) -> Instruction {
    let op = operation(bits);
    // The guest profile executes conditional CRC32 unconditionally.
    let condition = if matches!(op, Ok(Op::Crc(_)) | Err(Stop::Breakpoint)) || super::system::trap_arm(bits) { 14 } else { byte(bits, 28, 4) };
    Instruction { condition, op, it_rule: ItRule::Predicated }
}

// The emitter and page cache store the condition code separately from IT placement.
#[derive(Clone, Copy)]
struct Predicate {
    condition: Cond,
    rule: ItRule,
}

impl Predicate {
    #[inline]
    fn passes(self, s: &State) -> Result<bool, Stop> {
        let it = ItBlock::new(s.it);
        if !it.active() {
            return Ok(self.condition.holds(s.apsr));
        }
        match self.rule {
            ItRule::Undefined => Err(Stop::Undefined),
            ItRule::Outside => Err(Stop::Unpredictable),
            ItRule::Last if !it.last() => Err(Stop::Unpredictable),
            ItRule::Always => Ok(true),
            ItRule::Predicated | ItRule::Last => Ok(it.condition().holds(s.apsr)),
        }
    }
}

impl Instruction {
    pub(super) fn checked(mut self, features: u64) -> Self {
        let required = match self.op {
            Ok(Op::Neon(n)) => crate::features::arm::NEON | crate::features::arm::VFP | n.features(),
            Ok(Op::Crc(_)) => crate::features::arm::CRC32,
            Ok(Op::Vfp(v)) => crate::features::arm::VFP | v.features(),
            Ok(Op::Control(control::Control::ReadTls(_))) => crate::features::arm::TLS,
            Ok(
                Op::Control(_)
                | Op::Thumb(_)
                | Op::FlatData(_)
                | Op::Sync(_)
                | Op::Multiply(_)
                | Op::Media(_)
                | Op::Dsp(_)
                | Op::Dual(_)
                | Op::Transfer(_)
                | Op::Multiple(_)
                | Op::Data(_),
            )
            | Err(_) => 0,
        };
        if features & required != required {
            self.op = Err(Stop::Unsupported);
        }
        self
    }

    #[inline(always)]
    pub(super) fn execute(self, m: &mut Mem, s: &mut State, next: Option<u32>) -> Result<Flow, Stop> {
        let predicate = Predicate { condition: Cond::new(self.condition), rule: self.it_rule };
        if !predicate.passes(s)? {
            return Ok(Flow::Next);
        }
        let op = self.op?;
        // CBZ/CBNZ have no effects on fall-through. All other fall-through
        // operations must have a successor before they can change registers or memory.
        if next.is_none() && !op.writes_pc() && !matches!(op, Op::Thumb(thumb::Special::CompareBranch { .. })) {
            return Err(Stop::Unpredictable);
        }
        macro_rules! plain {
            ($e:expr) => {
                $e
            };
        }
        dispatch32!(op, m, s, plain)
    }
}

#[derive(Clone, Copy)]
#[repr(C)]
pub(crate) struct Insn32 {
    pub tag: u16,
    pub condition: u8,
    pub it_rule: ItRule,
    pub bits: u32,
    pub op: Result<Op, Stop>,
}
impl Insn32 {
    pub fn new(bits: u32, thumb: ThumbState, features: u64) -> Self {
        let Instruction { condition, it_rule, op } = super::decode_bytes(bits, thumb).checked(features);
        let tag = if !thumb {
            1
        } else if low16(u64::from(bits)) >= 0xe800 {
            3
        } else {
            2
        };
        let op = match op {
            Ok(Op::Data(d)) => Ok(alu::FlatData::new(d).map_or(Op::Data(d), Op::FlatData)),
            other => other,
        };
        Self { tag, condition, it_rule, bits, op }
    }
    pub fn len(self) -> u64 {
        u64::from(self.bytes())
    }
    pub(super) fn bytes(&self) -> u32 {
        if self.tag == 2 {
            2
        } else {
            4
        }
    }
    pub fn matches(self, thumb: ThumbState) -> bool {
        (self.tag != 1) == thumb
    }
    #[inline]
    pub(super) fn passes(&self, s: &State) -> Result<bool, Stop> {
        Predicate { condition: Cond::new(self.condition), rule: self.it_rule }.passes(s)
    }
    pub fn instruction(self) -> Instruction {
        Instruction { condition: self.condition, it_rule: self.it_rule, op: self.op }
    }
}

#[test]
fn placement_precedes_a_failed_condition() {
    let s = State { it: 0x0c, ..State::default() };
    let passes = |rule| Predicate { condition: Cond::Al, rule }.passes(&s);
    assert_eq!(passes(ItRule::Predicated), Ok(false));
    assert_eq!(passes(ItRule::Always), Ok(true));
    assert_eq!(passes(ItRule::Last), Err(Stop::Unpredictable));
    assert_eq!(passes(ItRule::Outside), Err(Stop::Unpredictable));
    assert_eq!(passes(ItRule::Undefined), Err(Stop::Undefined));
}
