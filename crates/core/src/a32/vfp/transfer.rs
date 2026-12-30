//! VFP list loads commit the entire register group together. Stores commit complete pairs in address order.
#![forbid(unsafe_code)]

use super::{Bank, Mem, Reg, State, Stop, Word};
use crate::a32::operands::{Source, ThumbState};
use crate::a32::{profile::PROFILE, Access};
use crate::bits::{high32, low16, low32, low8};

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
    pub(super) fn decode(w: Word, thumb: ThumbState) -> Option<Result<Self, Stop>> {
        let code = w.0 & 0x0fff_ffff;
        let rt = w.reg(12);
        let rn = w.reg(16);
        let read = w.bit(20);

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
            return Some(Ok(Self::HalfWord { read, rt, reg: Reg::field(w, 16, 7, Bank::Single) }));
        }
        if w.0 & 0x0f20_0f00 == 0x0d00_0900 {
            if thumb && rn == 15 && !read {
                return Some(Err(Stop::Undefined));
            }
            let bytes = i16::from(low8(u64::from(w.0))) * 2;
            return Some(Ok(Self::HalfMemory {
                load: read,
                rn,
                reg: Reg::field(w, 12, 22, Bank::Single),
                offset: if w.bit(23) { bytes } else { -bytes },
            }));
        }
        if w.reg(8) == 9 {
            return Some(Err(Stop::Undefined));
        }
        Self::standard(w, thumb)
    }
    fn standard(w: Word, thumb: ThumbState) -> Option<Result<Self, Stop>> {
        let code = w.0 & 0x0fff_ffff;
        let (rt, rn, read) = (w.reg(12), w.reg(16), w.bit(20));
        let bank = Bank::decode(w);
        let single = code & 0x0fe0_0f7f == 0x0e00_0a10;
        let lane = code & 0x0fc0_0f7f == 0x0e00_0b10;
        if single || lane {
            if rt == 15 {
                return Some(Err(Stop::Unpredictable));
            }
            return Some(Ok(Self::Word { read, rt, reg: Reg::field(w, 16, 7, bank), high: lane && w.bit(21) }));
        }
        if code & 0x0fe0_0ed0 == 0x0c40_0a10 {
            let reg = Reg::field(w, 0, 5, bank);
            if rt == 15 || rn == 15 || read && rt == rn || !reg.double && reg.index == 31 {
                return Some(Err(Stop::Unpredictable));
            }
            return Some(Ok(Self::Pair { read, rt, rt2: rn, reg }));
        }
        if code >> 25 != 6 {
            return None;
        }
        Self::memory(w, thumb)
    }
    fn memory(w: Word, thumb: ThumbState) -> Option<Result<Self, Stop>> {
        let first = Reg::field(w, 12, 22, Bank::decode(w));
        let (rn, read, double) = (w.reg(16), w.bit(20), first.double);
        let (p, u, wb) = (w.bit(24), w.bit(23), w.bit(21));
        let words = low8(u64::from(w.0));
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

    #[cfg_attr(not(target_family = "wasm"), inline(always))]
    pub(super) fn execute(self, m: &mut Mem, s: &mut State) -> Result<(), Stop> {
        match self {
            Self::HalfWord { read, rt, reg } => {
                if read {
                    s.set_reg(rt, u32::from(low16(reg.read(s))));
                } else {
                    reg.write(s, u64::from(s.register(rt) & 0xffff));
                }
            }
            Self::HalfMemory { load, rn, reg, offset } => {
                let base = Source::literal(rn).read(s);
                let addr = base.wrapping_add_signed(i32::from(offset));
                reg.half_memory(m, s, (addr, if load { Access::Read } else { Access::Write }))?;
            }
            Self::Memory { load, rn, first, count, offset, pre, writeback } => {
                let base = Source::literal(rn).read(s);
                let end = base.wrapping_add_signed(i32::from(offset));
                let list = List { first, count, access: if load { Access::Read } else { Access::Write } };
                list.transfer(m, s, if pre { end } else { base })?;
                if writeback {
                    s.set_reg(rn, end);
                }
            }
            Self::Status { read: true, rt: 15 } => s.apsr = s.apsr & 0x0fff_ffff | s.fpscr & 0xf000_0000,
            Self::Status { read: true, rt } => s.set_reg(rt, s.fpscr),
            Self::Status { read: false, rt } => s.fpscr = s.operand(rt) & PROFILE.fpscr_mask,
            Self::Word { read, rt, reg, high } => {
                let value = reg.read(s);
                let shift = u32::from(high) * 32;
                if read {
                    s.set_reg(rt, low32(value >> shift));
                } else {
                    reg.write(s, value & !(0xffff_ffff << shift) | u64::from(s.register(rt)) << shift);
                }
            }
            Self::Pair { read: true, rt, rt2, reg } => reg.to_core(s, rt, rt2),
            Self::Pair { read: false, rt, rt2, reg } => reg.write_pair(s, rt, rt2),
        }
        Ok(())
    }
}

impl Reg {
    fn half_memory(self, m: &mut Mem, s: &mut State, (addr, access): (u32, Access)) -> Result<(), Stop> {
        if addr & 1 != 0 {
            return Err(m.alignment(addr, access, 2));
        }
        let mut bytes = [0; 2];
        if access == Access::Read {
            m.access(addr, &mut bytes, Access::Read)?;
            self.write(s, u64::from(u16::from_le_bytes(bytes)));
        } else {
            bytes = low16(self.read(s)).to_le_bytes();
            m.access(addr, &mut bytes, Access::Write)?;
        }
        Ok(())
    }

    fn next(self) -> Self {
        Self { index: self.index.wrapping_add(1), ..self }
    }
    fn to_core(self, s: &mut State, rt: u8, rt2: u8) {
        let value = self.read(s);
        s.set_reg(rt, low32(value));
        s.set_reg(rt2, if self.double { high32(value) } else { low32(self.next().read(s)) });
    }
    fn write_pair(self, s: &mut State, rt: u8, rt2: u8) {
        let (a, b) = (u64::from(s.register(rt)), u64::from(s.register(rt2)));
        if self.double {
            self.write(s, a | b << 32);
        } else {
            self.write(s, a);
            self.next().write(s, b);
        }
    }
}

struct List {
    first: Reg,
    count: u8,
    access: Access,
}

impl List {
    fn single<const N: usize>(self, m: &mut Mem, s: &mut State, addr: u32) -> Result<(), Stop> {
        let mut bytes = if self.access == Access::Read { [0; 8] } else { self.first.read(s).to_le_bytes() };
        m.access(addr, bytes.get_mut(..N).ok_or(Stop::Unpredictable)?, self.access)?;
        if self.access == Access::Read {
            self.first.write(s, u64::from_le_bytes(bytes));
        }
        Ok(())
    }

    fn transfer(self, m: &mut Mem, s: &mut State, addr: u32) -> Result<(), Stop> {
        let size: u8 = if self.first.double { 8 } else { 4 };
        let len = u16::from(self.count) * u16::from(size);
        if addr & 3 != 0 {
            return Err(m.alignment(addr, self.access, u32::from(len)));
        }
        let last = len.checked_sub(1).ok_or(Stop::Unpredictable)?;
        addr.checked_add(u32::from(last)).ok_or(Stop::Unpredictable)?;
        // Skipping the list buffer took 0.89x for VLDR and VSTR on wasm32.
        if self.count == 1 {
            return if self.first.double { self.single::<8>(m, s, addr) } else { self.single::<4>(m, s, addr) };
        }
        // At most 32 S or 16 D registers. Legacy padding contributes only to writeback.
        let mut buffer = [0; 128];
        let bytes = buffer.get_mut(..usize::from(len)).ok_or(Stop::Unpredictable)?;
        let regs = (0..self.count).map(|i| Reg { index: self.first.index.wrapping_add(i), ..self.first });
        if self.access == Access::Read {
            // A faulting load leaves the entire FP bank and base at their input values.
            m.access(addr, bytes, self.access)?;
            for (reg, src) in regs.zip(bytes.chunks_exact(usize::from(size))) {
                let value = if self.first.double {
                    u64::from_le_bytes(src.try_into().map_err(|_| Stop::Unpredictable)?)
                } else {
                    u64::from(u32::from_le_bytes(src.try_into().map_err(|_| Stop::Unpredictable)?))
                };
                reg.write(s, value);
            }
        } else {
            for (reg, dst) in regs.zip(bytes.chunks_exact_mut(usize::from(size))) {
                let value = reg.read(s).to_le_bytes();
                dst.copy_from_slice(value.get(..dst.len()).ok_or(Stop::Unpredictable)?);
            }
            // A fault leaves complete pairs visible. The final register can stand alone.
            let pair = 2 * size;
            for (i, src) in (0u32..).zip(bytes.chunks_mut(usize::from(pair))) {
                m.access(addr + i * u32::from(pair), src, self.access)?;
            }
        }
        Ok(())
    }
}
