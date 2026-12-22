use super::{Mem, Reg, State, Stop, Word};
use crate::a32::{profile::PROFILE, Access};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Transfer {
    Status { read: bool, rt: u8 },
    Word { read: bool, rt: u8, reg: Reg, high: bool },
    Pair { read: bool, rt: u8, rt2: u8, reg: Reg },
    Memory { load: bool, rn: u8, first: Reg, count: u8, offset: i16, pre: bool, writeback: bool },
    // VMOV between a core register and the low half of a single register.
    HalfWord { read: bool, rt: u8, reg: Reg },
    // VLDR and VSTR of one halfword.
    HalfMemory { load: bool, rn: u8, reg: Reg, offset: i16 },
}

impl Transfer {
    pub(super) fn decode(w: Word, thumb: bool) -> Option<Result<Self, Stop>> {
        let code = w.0 & 0x0fff_ffff;
        let rt = w.reg(12);
        let rn = w.reg(16);
        let read = w.bit(20);
        let double = w.bit(8);
        let first = Reg::field(w, 12, 22, double);
        if code & 0x0fe0_0fff == 0x0ee0_0a10 {
            if rt == 15 && (!read || rn != 1) {
                return Some(Err(Stop::Unpredictable));
            }
            if rn != 1 {
                return Some(Err(Stop::Undefined));
            }
            return Some(Ok(Self::Status { read, rt }));
        }
        if code & 0x0fe0_0f10 == 0x0e00_0910 {
            if rt == 15 {
                return Some(Err(Stop::Unpredictable));
            }
            return Some(Ok(Self::HalfWord { read, rt, reg: Reg::field(w, 16, 7, false) }));
        }
        if w.0 & 0x0f20_0f00 == 0x0d00_0900 {
            if thumb && rn == 15 && !read {
                return Some(Err(Stop::Undefined));
            }
            let bytes = i16::from(w.0 as u8) * 2;
            return Some(Ok(Self::HalfMemory { load: read, rn, reg: Reg::field(w, 12, 22, false), offset: if w.bit(23) { bytes } else { -bytes } }));
        }
        if w.reg(8) == 9 {
            return Some(Err(Stop::Undefined));
        }
        let single = code & 0x0fe0_0f7f == 0x0e00_0a10;
        let lane = code & 0x0fc0_0f7f == 0x0e00_0b10;
        if single || lane {
            if rt == 15 {
                return Some(Err(Stop::Unpredictable));
            }
            return Some(Ok(Self::Word { read, rt, reg: Reg::field(w, 16, 7, double), high: lane && w.bit(21) }));
        }
        if code & 0x0fe0_0ed0 == 0x0c40_0a10 {
            let reg = Reg::field(w, 0, 5, double);
            if rt == 15 || rn == 15 || read && rt == rn || !double && reg.index == 31 {
                return Some(Err(Stop::Unpredictable));
            }
            return Some(Ok(Self::Pair { read, rt, rt2: rn, reg }));
        }
        if code >> 25 != 6 {
            return None;
        }
        let (p, u, wb) = (w.bit(24), w.bit(23), w.bit(21));
        let words = code as u8;
        let offset = i16::from(words) * if u { 4 } else { -4 };
        let count = match (p, u, wb) {
            (true, _, false) => {
                if thumb && rn == 15 && !read {
                    return Some(Err(Stop::Undefined));
                }
                1
            }
            (false, true, _) | (true, false, true) => {
                if thumb && rn == 15 {
                    return Some(Err(Stop::Undefined));
                }
                let n = if double { words / 2 } else { words };
                let limit = if double && words & 1 != 0 { 16 } else { 32 };
                if n == 0 || u16::from(first.index) + u16::from(n) > limit || double && n > 16 || wb && rn == 15 {
                    return Some(Err(Stop::Unpredictable));
                }
                n
            }
            _ => return None,
        };
        Some(Ok(Self::Memory { load: read, rn, first, count, offset, pre: p, writeback: wb }))
    }

    pub(super) fn half(self) -> bool {
        matches!(self, Self::HalfWord { .. } | Self::HalfMemory { .. })
    }

    pub(super) fn half_word(self) -> bool {
        matches!(self, Self::HalfWord { .. })
    }

    pub(super) fn execute(self, m: &mut Mem, s: &mut State) -> Result<(), Stop> {
        match self {
            Self::HalfWord { read, rt, reg } => {
                if read {
                    s.set_reg(rt, reg.read(s) as u32 & 0xffff);
                } else {
                    reg.write(s, u64::from(s.operand(rt) & 0xffff));
                }
            }
            Self::HalfMemory { load, rn, reg, offset } => {
                let base = if rn == 15 { s.operand(15) & !3 } else { s.operand(rn) };
                let addr = base.wrapping_add_signed(i32::from(offset));
                if addr & 1 != 0 {
                    return Err(m.alignment(addr, if load { Access::Read } else { Access::Write }, 2));
                }
                let mut bytes = [0; 2];
                if load {
                    m.access(addr, &mut bytes, Access::Read)?;
                    reg.write(s, u64::from(u16::from_le_bytes(bytes)));
                } else {
                    bytes = (reg.read(s) as u16).to_le_bytes();
                    m.access(addr, &mut bytes, Access::Write)?;
                }
            }
            Self::Status { read: true, rt: 15 } => s.apsr = s.apsr & 0x0fff_ffff | s.fpscr & 0xf000_0000,
            Self::Status { read: true, rt } => s.set_reg(rt, s.fpscr),
            Self::Status { read: false, rt } => s.fpscr = s.operand(rt) & PROFILE.fpscr_mask,
            Self::Word { read, rt, reg, high } => {
                let value = reg.read(s);
                let shift = u32::from(high) * 32;
                if read {
                    s.set_reg(rt, (value >> shift) as u32);
                } else {
                    reg.write(s, value & !(0xffff_ffff << shift) | u64::from(s.operand(rt)) << shift);
                }
            }
            Self::Pair { read, rt, rt2, reg } => {
                let next = Reg { index: reg.index.wrapping_add(1), ..reg };
                if read {
                    let a = reg.read(s);
                    s.set_reg(rt, a as u32);
                    s.set_reg(rt2, if reg.double { (a >> 32) as u32 } else { next.read(s) as u32 });
                } else {
                    let (a, b) = (u64::from(s.operand(rt)), u64::from(s.operand(rt2)));
                    if reg.double {
                        reg.write(s, a | b << 32);
                    } else {
                        reg.write(s, a);
                        next.write(s, b);
                    }
                }
            }
            Self::Memory { load, rn, first, count, offset, pre, writeback } => {
                let base = if rn == 15 { s.operand(15) & !3 } else { s.operand(rn) };
                let end = base.wrapping_add_signed(i32::from(offset));
                let addr = if pre { end } else { base };
                let size = if first.double { 8 } else { 4 };
                let len = usize::from(count) * size;
                if addr & 3 != 0 {
                    return Err(m.alignment(addr, if load { Access::Read } else { Access::Write }, len as u32));
                }
                addr.checked_add(len as u32 - 1).ok_or(Stop::Unpredictable)?;
                // At most 32 S or 16 D registers. Legacy padding contributes only to writeback.
                let mut buffer = [0; 128];
                let bytes = buffer.get_mut(..len).ok_or(Stop::Unpredictable)?;
                let reg = |i: usize| Reg { index: first.index + i as u8, ..first };
                if load {
                    // A faulting load leaves the entire FP bank and base at their input values.
                    m.access(addr, bytes, Access::Read)?;
                    for (i, src) in bytes.chunks_exact(size).enumerate() {
                        let mut value = [0; 8];
                        value[..size].copy_from_slice(src);
                        reg(i).write(s, u64::from_le_bytes(value));
                    }
                } else {
                    for (i, dst) in bytes.chunks_exact_mut(size).enumerate() {
                        dst.copy_from_slice(&reg(i).read(s).to_le_bytes()[..size]);
                    }
                    // At a Pi page fault only complete pairs from the start of the list were visible.
                    // chunks_mut also transfers a final single register (including a scalar store).
                    let pair = 2 * size;
                    for (i, src) in bytes.chunks_mut(pair).enumerate() {
                        m.access(addr + (i * pair) as u32, src, Access::Write)?;
                    }
                }
                if writeback {
                    s.set_reg(rn, end);
                }
            }
        }
        Ok(())
    }
}
