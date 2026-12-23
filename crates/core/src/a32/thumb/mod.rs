#[cfg(test)]
pub(super) mod exhaustive;
mod narrow;
mod special;
mod wide;
mod wide_data;
mod wide_transfer;

use super::{
    alu::{Count, Data, Operand},
    classes::{Destination, Instruction, Op, Word},
    control::Control,
    profile::PROFILE,
    transfer::{Direction, Multiple, Transfer},
    Stop,
};
pub(super) use special::Special;

pub(super) fn other(_: u32) -> Stop {
    Stop::Undefined
}

type Decoded = Result<Op, Stop>;

fn reg(r: u8) -> Operand {
    Operand::Register(r)
}

fn data(op: u8, rn: u8, rd: u8, rhs: Operand, flags: impl Into<super::alu::Flags>) -> Op {
    let dst = if (8..12).contains(&op) {
        None
    } else if rd == 15 {
        Some(Destination::ThumbPc)
    } else {
        Some(Destination::Register(rd))
    };
    Op::Data(Data { op, rn, dst, rhs, flags: flags.into() })
}

fn transfer(rn: u8, rt: u8, load: bool, size: u8, signed: bool, offset: Operand) -> Transfer {
    let direction = if load { Direction::Load(Destination::new(rt)) } else { Direction::Store(rt) };
    Transfer { rn, direction, size, signed, offset, pre: true, up: true, writeback: false }
}

fn branch(offset: u32, link: bool, thumb: bool) -> Op {
    Op::Control(Control::Branch { offset, link, thumb })
}

fn hint(imm: u8) -> Decoded {
    super::profile::hint(imm).map(Op::Control)
}

fn signed(x: u32, bits: u8) -> u32 {
    ((x << (32 - bits)) as i32 >> (32 - bits)) as u32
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

pub(super) fn decode(bits: u32, wide: bool) -> Instruction {
    use super::classes::ItRule;
    let mut condition = 14;
    let op = if wide { wide::decode(Word(bits), &mut condition) } else { narrow::decode(bits as u16, &mut condition) };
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
        (_, _, Ok(Op::Control(Control::Branch { .. }))) if condition != 14 => ItRule::Outside,
        (true, _, Err(Stop::Undefined)) if super::system::trap_wide(bits) || bits & 0xfe10_f000 == 0xf810_f000 => ItRule::Always,
        (true, _, Err(Stop::Undefined)) if dot_space(bits) => ItRule::Undefined,
        (_, _, Err(Stop::Unpredictable)) => ItRule::Always,
        (_, _, Ok(op)) if op.writes_pc() => ItRule::Last,
        _ => ItRule::Predicated,
    };
    Instruction { condition, op, it_rule }
}
