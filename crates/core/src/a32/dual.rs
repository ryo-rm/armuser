//! LDRD and STRD transfer two words. An unaligned doubleword load reads each word before committing either register.
#![forbid(unsafe_code)]

use super::{
    alu::{Count, Operand},
    classes::{Flow, Word},
    operands::Source,
    Access, Mem, State, Stop,
};
use crate::bits::{high32, low32};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Dual {
    pub rn: u8,
    pub rt: u8,
    pub rt2: u8,
    pub load: bool,
    pub offset: Operand,
    pub pre: bool,
    pub up: bool,
    pub writeback: bool,
}
impl Dual {
    pub fn decode(w: Word) -> Option<Result<Self, Stop>> {
        if w.0 & 0x0e10_00d0 != 0xd0 {
            return None;
        }
        let rn = w.reg(16);
        let rt = w.reg(12);
        let load = !w.bit(5);
        let pre = w.bit(24);
        let writeback = !pre || w.bit(21);
        if !pre && w.bit(21) || rt & 1 != 0 || rt == 14 || writeback && [rt, rt + 1, 15].contains(&rn) {
            return Some(Err(Stop::Unpredictable));
        }
        let offset = if w.bit(22) {
            Operand::immediate((w.0 >> 4 & 0xf0) | w.0 & 15)
        } else {
            let rm = w.reg(0);
            if w.reg(8) != 0 || rm == 15 || load && [rt, rt + 1].contains(&rm) {
                return Some(Err(Stop::Unpredictable));
            }
            Operand::Shift { reg: rm, kind: 0, count: Count::Immediate(0) }
        };
        Some(Ok(Self { rn, rt, rt2: rt + 1, load, offset, pre, up: w.bit(23), writeback }))
    }

    // Without forced inlining Thumb LDRD took 1.15x as long on wasm32.
    #[inline(always)]
    pub fn execute(&self, m: &mut Mem, s: &mut State) -> Result<Flow, Stop> {
        let base = Source::literal(self.rn).read(s);
        // LDRD and STRD only admit an unshifted register or an immediate.
        let off = match self.offset {
            Operand::Immediate { value, .. } => value,
            Operand::Shift { reg, .. } | Operand::Register(reg) => s.register(reg),
        };
        let end = if self.up { base.wrapping_add(off) } else { base.wrapping_sub(off) };
        let addr = if self.pre { end } else { base };
        if addr & 3 != 0 {
            return Err(m.alignment(addr, if self.load { Access::Read } else { Access::Write }, 8));
        }
        if self.load {
            let mut pair = [0; 8];
            if addr & 7 == 0 {
                m.read(addr, &mut pair)?;
            } else {
                read_words(m, addr, &mut pair)?;
            }
            let value = u64::from_le_bytes(pair);
            s.set_reg(self.rt, low32(value));
            s.set_reg(self.rt2, high32(value));
        } else {
            // Check the whole store before either word becomes visible on Data Abort.
            let pair = u64::from(s.register(self.rt)) | u64::from(s.register(self.rt2)) << 32;
            m.access(addr, &mut pair.to_le_bytes(), Access::Write)?;
        }
        if self.writeback {
            s.set_reg(self.rn, end);
        }
        Ok(Flow::Next)
    }
}

fn read_words(m: &mut Mem, addr: u32, pair: &mut [u8; 8]) -> Result<(), Stop> {
    let second = addr.checked_add(4).ok_or(Stop::Unpredictable)?;
    let (lo, hi) = pair.split_at_mut(4);
    m.read(addr, lo)?;
    m.read(second, hi)
}
