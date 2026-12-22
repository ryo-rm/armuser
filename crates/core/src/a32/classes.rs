// A32 class registration. Each row owns its allocation, operand decoder and executor.
// The exhaustive test checks the resulting classes against independent encoding masks.
use super::{alu, control, crc, dsp, dual, media, neon, sync, thumb, transfer, vfp, Mem, State, Stop};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Word(pub u32);
impl Word {
    pub fn bit(self, n: u32) -> bool {
        self.0 >> n & 1 != 0
    }
    pub fn reg(self, n: u32) -> u8 {
        (self.0 >> n & 15) as u8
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
            _ => false,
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
    // CRC32 with a condition is UNPREDICTABLE; the Raspberry Pi 5 executes it unconditionally.
    let condition = if matches!(op, Ok(Op::Crc(_)) | Err(Stop::Breakpoint)) || super::system::trap_arm(bits) { 14 } else { (bits >> 28) as u8 };
    Instruction { condition, op, it_rule: ItRule::Predicated }
}

impl Instruction {
    #[inline(always)]
    pub(super) fn passes(&self, s: &State) -> Result<bool, Stop> {
        let condition = if s.it == 0 {
            self.condition
        } else {
            match self.it_rule {
                ItRule::Undefined => return Err(Stop::Undefined),
                ItRule::Outside => return Err(Stop::Unpredictable),
                ItRule::Last if s.it & 7 != 0 => return Err(Stop::Unpredictable),
                ItRule::Always => 14,
                _ => s.it >> 4,
            }
        };
        Ok(condition >= 14 || s.condition(condition))
    }

    pub(super) fn checked(mut self, features: u64) -> Self {
        let required = match self.op {
            Ok(Op::Neon(n)) => crate::features::arm::NEON | crate::features::arm::VFP | n.features(),
            Ok(Op::Crc(_)) => crate::features::arm::CRC32,
            Ok(Op::Vfp(v)) => crate::features::arm::VFP | v.features(),
            Ok(Op::Control(control::Control::ReadTls(_))) => crate::features::arm::TLS,
            _ => 0,
        };
        if features & required != required {
            self.op = Err(Stop::Unsupported);
        }
        self
    }

    #[inline(always)]
    pub(super) fn execute(self, m: &mut Mem, s: &mut State, sequential: bool) -> Result<Flow, Stop> {
        if !self.passes(s)? {
            return Ok(Flow::Next);
        }
        let op = self.op?;
        // CBZ/CBNZ have no effects on fall-through. All other fall-through
        // operations must have a successor before they can change registers or memory.
        if !sequential && !op.writes_pc() && !matches!(op, Op::Thumb(thumb::Special::CompareBranch { .. })) {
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
    pub fn new(bits: u32, thumb: bool, features: u64) -> Self {
        let Instruction { condition, it_rule, op } = super::decode_bytes(bits, thumb).checked(features);
        let tag = if !thumb {
            1
        } else if bits as u16 >= 0xe800 {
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
        if self.tag == 2 {
            2
        } else {
            4
        }
    }
    pub fn matches(self, thumb: bool) -> bool {
        (self.tag != 1) == thumb
    }
    pub fn instruction(self) -> Instruction {
        Instruction { condition: self.condition, it_rule: self.it_rule, op: self.op }
    }
}
