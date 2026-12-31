#![forbid(unsafe_code)]

use super::super::dual::Dual;
use super::*;
use crate::bits::{byte, low16};

pub(super) fn multiple(w: Word) -> Decoded {
    let list = low16(u64::from(w.0));
    let rn = w.reg(16);
    let load = w.bit(20);
    let wb = w.bit(21);
    if rn == 15 || list.count_ones() < 2 || list & 0x2000 != 0 || (!load || list & 0x4000 != 0) && list & 0x8000 != 0 || wb && list >> rn & 1 != 0 {
        return Err(Stop::Unpredictable);
    }
    Ok(Op::Multiple(Multiple { rn, list, load, up: w.bit(23), pre: !w.bit(23), writeback: wb }))
}

pub(super) fn dual(w: Word) -> Decoded {
    let (rn, rt, rt2) = (w.reg(16), w.reg(12), w.reg(8));
    let (pre, up, writeback, load) = (w.bit(24), w.bit(23), w.bit(21), w.bit(20));
    if [rt, rt2].iter().any(|r| !PROFILE.general(*r)) || load && rt == rt2 || writeback && [rt, rt2, 15].contains(&rn) || rn == 15 && !load {
        return Err(Stop::Unpredictable);
    }
    Ok(Op::Dual(Dual { rn, rt, rt2, load, pre, up, writeback, offset: Operand::immediate((w.0 & 255) * 4) }))
}

pub(super) fn single(w: Word) -> Decoded {
    let (rn, rt) = (w.reg(16), w.reg(12));
    let size = 1u8 << (w.0 >> 21 & 3);
    let load = w.bit(20);
    let signed = w.bit(24);
    if size > 4 || signed && (!load || size == 4) {
        return Err(Stop::Undefined);
    }
    let literal = rn == 15 && load;
    if rn == 15 && !load {
        return Err(Stop::Undefined);
    }
    let access = if signed {
        AccessKind::Signed(size)
    } else if load {
        AccessKind::Load(size)
    } else {
        AccessKind::Store(size)
    };
    let mut t = transfer(rn, rt, access, Operand::immediate(w.0 & 4095));
    if literal {
        t.up = w.bit(23);
    } else if !w.bit(23) {
        offset(w, &mut t, rt)?;
    }
    if load && rt == 15 && size != 4 {
        return if t.writeback { Err(Stop::Undefined) } else { Ok(Op::Control(Control::Nop)) };
    }
    if rt == 15 && !load || size != 4 && !PROFILE.general(rt) {
        return Err(Stop::Unpredictable);
    }
    Ok(Op::Transfer(t))
}

fn offset(w: Word, t: &mut Transfer, rt: u8) -> Result<(), Stop> {
    let rm = w.reg(0);
    if w.bit(11) {
        t.pre = w.bit(10);
        t.up = w.bit(9);
        t.writeback = w.bit(8);
        if !t.pre && !t.writeback {
            return Err(Stop::Undefined);
        }
        if t.pre && t.up && !t.writeback && !PROFILE.general(rt) {
            return Err(Stop::Unpredictable);
        }
        if t.writeback && t.rn == rt {
            return Err(Stop::Unpredictable);
        }
        t.offset = Operand::immediate(w.0 & 255);
    } else {
        if w.0 & 0xfc0 != 0 {
            return Err(Stop::Undefined);
        }
        if !PROFILE.general(rm) {
            return Err(Stop::Unpredictable);
        }
        t.offset = Operand::Shift { reg: rm, kind: 0, count: Count::Immediate(byte(w.0, 4, 2)) };
    }
    Ok(())
}
