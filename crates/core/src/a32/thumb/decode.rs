//! Narrow and wide instructions share A32 operations. The decoder records IT placement independently of the slot condition.
#![forbid(unsafe_code)]

use super::*;
use crate::bits::{low16, low32, sign_extend, Cond};

pub(in crate::a32) fn other(_: u32) -> Stop {
    Stop::Undefined
}

pub(super) type Decoded = Result<Op, Stop>;

pub(super) fn reg(r: u8) -> Operand {
    Operand::Register(r)
}

pub(super) fn data(op: Operation, (rn, rd): (u8, u8), rhs: Operand, flags: Flags) -> Op {
    let dst = if op.test() {
        None
    } else if rd == 15 {
        Some(Destination::ThumbPc)
    } else {
        Some(Destination::Register(rd))
    };
    Op::Data(Data { op: op.code(), rn, dst, rhs, flags })
}

pub(super) enum AccessKind {
    Load(u8),
    Signed(u8),
    Store(u8),
}

pub(super) fn transfer(rn: u8, rt: u8, access: AccessKind, offset: Operand) -> Transfer {
    let (direction, size, signed) = match access {
        AccessKind::Load(size) => (Direction::Load(Destination::new(rt)), size, false),
        AccessKind::Signed(size) => (Direction::Load(Destination::new(rt)), size, true),
        AccessKind::Store(size) => (Direction::Store(rt), size, false),
    };
    Transfer { rn, direction, size, signed, offset, pre: true, up: true, writeback: false }
}

pub(super) fn branch(offset: u32) -> Op {
    Op::Control(Control::Branch { offset, link: false, thumb: true })
}

pub(super) fn hint(imm: u8) -> Decoded {
    crate::a32::profile::hint(imm).map(Op::Control)
}

pub(super) fn signed(x: u32, bits: u8) -> u32 {
    low32(sign_extend(u64::from(x), u32::from(bits)).cast_unsigned())
}

// Armv8 Advanced SIMD numeric min/max, round-to-integral and directed
// conversions are undefined in any IT slot, even if the predicate fails.
fn simd_outside_it(bits: u32) -> bool {
    bits & 0xff90_0f10 == 0xff00_0f10
        || bits & 0xffbf_0c10 == 0xffbb_0000
        || matches!(bits & 0xffbf_0f90, 0xffba_0400 | 0xffba_0480 | 0xffba_0500 | 0xffba_0580 | 0xffba_0680 | 0xffba_0780)
}

fn dot_space(bits: u32) -> bool {
    matches!(bits & 0xffb0_0f00, 0xfc20_0d00 | 0xfe20_0d00)
        || matches!(bits & 0xff80_0f10, 0xff00_0b10 | 0xff00_0c10)
        || matches!(bits & 0xef80_0f50, 0xef80_0e40 | 0xef80_0f40) && bits & 0x0030_0000 != 0x0030_0000
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::a32) enum Encoding {
    Narrow,
    Wide,
}

impl From<bool> for Encoding {
    fn from(wide: bool) -> Self {
        if wide {
            Self::Wide
        } else {
            Self::Narrow
        }
    }
}

pub(in crate::a32) fn decode(bits: u32, encoding: impl Into<Encoding>) -> Instruction {
    let wide = encoding.into() == Encoding::Wide;
    use crate::a32::classes::ItRule;
    let mut condition = Cond::Al;
    let op = if wide { wide::decode(Word(bits), &mut condition) } else { narrow::decode(low16(u64::from(bits)), &mut condition) };
    let it_rule = match (wide, bits, op) {
        (false, 0..=0x3f, _) if !PROFILE.low_mov_in_it => ItRule::Outside,
        (false, 0xbe00..=0xbeff | 0xde00..=0xdeff, _) => ItRule::Always,
        (_, _, Ok(Op::Neon(_))) if simd_outside_it(bits) => ItRule::Undefined,
        (_, _, Ok(Op::Neon(n))) if n.gated() => ItRule::Undefined,
        (_, _, Ok(Op::Crc(_))) => ItRule::Undefined,
        (_, _, Ok(Op::Control(Control::Esb))) => ItRule::Undefined,
        (false, 0xba80..=0xbabf, _) => ItRule::Always,
        (false, 0xb640..=0xb65f, _) => ItRule::Always,
        (false, 0xb600..=0xb6ff, _) => ItRule::Undefined,
        (true, 0xf7f0_a000..=0xf7ff_afff, _) if bits & 0xfff0_f000 == 0xf7f0_a000 => ItRule::Always,
        (true, _, _) if matches!(bits >> 8, 0xf3af81 | 0xf3af84..=0xf3af87) => ItRule::Outside,
        (true, _, _) if bits >> 24 == 0xfe && matches!(bits >> 8 & 15, 9..=11) && op.is_ok() => ItRule::Undefined,
        (true, _, Ok(Op::Vfp(v))) if v.undefined_in_it() => ItRule::Undefined,
        (_, _, Ok(Op::Thumb(Special::It(_) | Special::CompareBranch { .. }))) => ItRule::Outside,
        (_, _, Ok(Op::Control(Control::Branch { .. }))) if condition != Cond::Al => ItRule::Outside,
        (true, _, Err(Stop::Undefined)) if crate::a32::system::trap_wide(bits) || bits & 0xfe10_f000 == 0xf810_f000 => ItRule::Always,
        (true, _, Err(Stop::Undefined)) if dot_space(bits) => ItRule::Undefined,
        (_, _, Err(Stop::Unpredictable)) => ItRule::Always,
        (_, _, Ok(op)) if op.writes_pc() => ItRule::Last,
        _ => ItRule::Predicated,
    };
    Instruction { condition: condition.code(), op, it_rule }
}
