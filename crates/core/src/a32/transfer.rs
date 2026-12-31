//! A load commits its destination before writeback. A fault on a list leaves the base unchanged.
#![forbid(unsafe_code)]

use super::{
    alu::Operand,
    classes::{Destination, Flow, Word},
    operands::Source,
    Access, Mem, State, Stop,
};
use crate::bits::{low16, low32, sign_extend16, sign_extend8};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Direction {
    Load(Destination),
    Store(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Transfer {
    pub(crate) rn: u8,
    pub(crate) direction: Direction,
    pub(crate) offset: Operand,
    pub(crate) size: u8,
    pub(crate) signed: bool,
    pub(crate) pre: bool,
    pub(crate) up: bool,
    pub(crate) writeback: bool,
}

impl Transfer {
    pub(super) fn decode(w: Word) -> Option<Result<Self, Stop>> {
        let (rn, rt) = (w.reg(16), w.reg(12));
        let pre = w.bit(24);
        let writeback = !pre || w.bit(21);
        let load = w.bit(20);
        let (size, signed, offset) = match w.0 >> 25 & 7 {
            2 | 3 if !w.bit(25) || !w.bit(4) => {
                if w.bit(25) && w.reg(0) == 15 {
                    return Some(Err(Stop::Unpredictable));
                }
                let offset = if w.bit(25) { Operand::shifted(w) } else { Operand::immediate(w.0 & 4095) };
                (if w.bit(22) { 1 } else { 4 }, false, offset)
            }
            0 if w.0 & 0x90 == 0x90 && w.0 & 0x60 != 0 => {
                if !load && w.bit(6) {
                    return None;
                } // doubleword
                let offset = if w.bit(22) {
                    Operand::immediate((w.0 >> 4 & 0xf0) | (w.0 & 15))
                } else {
                    if w.reg(8) != 0 || w.reg(0) == 15 {
                        return Some(Err(Stop::Unpredictable));
                    }
                    Operand::Shift { reg: w.reg(0), kind: 0, count: super::alu::Count::Immediate(0) }
                };
                (if w.bit(5) { 2 } else { 1 }, w.bit(6), offset)
            }
            _ => return None,
        };
        if !pre && w.bit(21) && rt == 15 {
            return Some(Err(Stop::Unpredictable));
        }
        if writeback && (rn == 15 || rt == rn) || size != 4 && rt == 15 {
            return Some(Err(Stop::Unpredictable));
        }
        let direction = if load { Direction::Load(Destination::new(rt)) } else { Direction::Store(rt) };
        Some(Ok(Self { rn, direction, offset, size, signed, pre, up: w.bit(23), writeback }))
    }

    // Rt and the base can alias only when writeback is disabled.
    // Inlining the transfer took 0.85x for Thumb LDR and STR on native.
    #[inline(always)]
    pub(super) fn execute(self, m: &mut Mem, s: &mut State) -> Result<Flow, Stop> {
        let base = if s.thumb { Source::literal(self.rn) } else { Source::new(self.rn) }.read(s);
        let offset = self.offset.value(s).value;
        let updated = if self.up { base.wrapping_add(offset) } else { base.wrapping_sub(offset) };
        let addr = if self.pre { updated } else { base };
        let flow = match self.direction {
            Direction::Load(dst) => {
                if dst == Destination::Exchange && addr & 3 != 0 {
                    return Err(m.alignment(addr, Access::Read, 4));
                }
                dst.write(s, self.load(m, addr)?)?
            }
            Direction::Store(reg) => {
                let mut bytes = s.operand(reg).to_le_bytes();
                match self.size {
                    1 => m.access(addr, &mut bytes[..1], Access::Write)?,
                    2 => m.access(addr, &mut bytes[..2], Access::Write)?,
                    4 => m.access(addr, &mut bytes, Access::Write)?,
                    _ => return Err(Stop::Undefined),
                }
                Flow::Next
            }
        };
        if self.writeback {
            s.set_reg(self.rn, updated);
        }
        Ok(flow)
    }
    #[inline]
    fn load(self, m: &mut Mem, addr: u32) -> Result<u32, Stop> {
        match self.size {
            1 => {
                let mut bytes = [0; 1];
                m.read(addr, &mut bytes)?;
                let value = u8::from_le_bytes(bytes);
                Ok(if self.signed { low32(sign_extend8(u64::from(value))) } else { u32::from(value) })
            }
            2 => {
                let mut bytes = [0; 2];
                m.read(addr, &mut bytes)?;
                let value = u16::from_le_bytes(bytes);
                Ok(if self.signed { low32(sign_extend16(u64::from(value))) } else { u32::from(value) })
            }
            4 => {
                let mut bytes = [0; 4];
                m.read(addr, &mut bytes)?;
                Ok(u32::from_le_bytes(bytes))
            }
            _ => Err(Stop::Undefined),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Multiple {
    pub(crate) rn: u8,
    pub(crate) list: u16,
    pub(crate) load: bool,
    pub(crate) up: bool,
    pub(crate) pre: bool,
    pub(crate) writeback: bool,
}

impl Multiple {
    pub(super) fn decode(w: Word) -> Option<Result<Self, Stop>> {
        if w.0 >> 25 & 7 != 4 {
            return None;
        }
        let rn = w.reg(16);
        let list = low16(u64::from(w.0));
        let load = w.bit(20);
        if w.bit(22) && load && list & 0x8000 != 0 {
            return Some(Err(Stop::Undefined));
        }
        // The user register forms do not write back.
        let writeback = w.bit(21) && !w.bit(22);
        // Only a base-first STM can write back with the base in the list.
        if rn == 15 || list == 0 || writeback && list >> rn & 1 != 0 && (load || list.trailing_zeros() != u32::from(rn)) {
            return Some(Err(Stop::Unpredictable));
        }
        Some(Ok(Self { rn, list, load, writeback, up: w.bit(23), pre: w.bit(24) }))
    }

    // Inlining register lists took 0.95x for STM on wasm32.
    #[inline(always)]
    pub(super) fn execute(self, m: &mut Mem, s: &mut State) -> Result<Flow, Stop> {
        let base = s.register(self.rn);
        let len = self.list.count_ones() * 4;
        let end = if self.up { base.wrapping_add(len) } else { base.wrapping_sub(len) };
        let low = if self.up { base } else { end };
        let mut addr = low.wrapping_add(if self.pre == self.up { 4 } else { 0 });
        if base & 3 != 0 {
            return Err(m.alignment(addr, if self.load { Access::Read } else { Access::Write }, 4));
        }
        // Check only bytes actually transferred. The writeback itself may wrap.
        addr.checked_add(len.wrapping_sub(1)).ok_or(Stop::Unpredictable)?;
        let mut flow = Flow::Next;
        let mut loaded_base = None;
        // Walking only set bits took 0.77x for native LDM.
        let mut registers = self.list;
        while registers != 0 {
            let reg = crate::bits::low8(u64::from(registers.trailing_zeros()));
            registers &= registers - 1;
            if self.load {
                let mut bytes = [0; 4];
                m.read(addr, &mut bytes)?;
                let val = u32::from_le_bytes(bytes);
                if reg == self.rn {
                    loaded_base = Some(val);
                } else if reg == 15 {
                    flow = Flow::Branch(s.exchange(val)?);
                } else {
                    s.set_reg(reg, val);
                }
            } else {
                m.access(addr, &mut s.operand(reg).to_le_bytes(), Access::Write)?;
            }
            addr = addr.wrapping_add(4);
        }
        if self.writeback {
            s.set_reg(self.rn, end);
        } else if let Some(val) = loaded_base {
            s.set_reg(self.rn, val);
        }
        Ok(flow)
    }
}
