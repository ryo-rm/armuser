use super::*;

fn branches(w: Word, condition: &mut u8) -> Decoded {
    let s = u32::from(w.bit(26));
    let j1 = u32::from(w.bit(13));
    let j2 = u32::from(w.bit(11));
    let low = (w.0 & 2047) * 2;
    if w.0 & 0xd000 == 0x8000 {
        let cond = (w.0 >> 22 & 15) as u8;
        if cond >= 14 {
            return Err(other(w.0));
        }
        *condition = cond;
        let offset = s << 20 | j2 << 19 | j1 << 18 | (w.0 >> 16 & 63) << 12 | low;
        return Ok(branch(signed(offset, 21), false, true));
    }
    let thumb = w.bit(12);
    if !thumb && w.bit(0) {
        return Err(Stop::Undefined);
    }
    let offset = s << 24 | (1 ^ j1 ^ s) << 23 | (1 ^ j2 ^ s) << 22 | (w.0 >> 16 & 1023) << 12 | low;
    Ok(branch(signed(offset, 25), w.bit(14), thumb))
}

pub(super) fn decode(w: Word, condition: &mut u8) -> Decoded {
    let code = w.0;
    if let Some(op) = super::super::dsp::Dsp::thumb(w) {
        return op.map(Op::Dsp);
    }
    if let Some(op) = super::super::sync::Sync::thumb(w) {
        return op.map(Op::Sync);
    }
    if let Some(op) = super::super::neon::Neon::thumb(w) {
        return op.map(Op::Neon);
    }
    if let Some(op) = super::super::crc::Crc::thumb(w) {
        return op.map(Op::Crc);
    }
    if code & 0xffff_0fff == 0xee1d_0f70 && w.reg(12) != 15 {
        return Ok(Op::Control(Control::ReadTls(w.reg(12))));
    }
    if matches!(code >> 24, 0xec..=0xee | 0xfe) {
        if let Some(op) = super::super::vfp::Vfp::decode_for_isa(w, true) {
            return op.map(Op::Vfp);
        }
    }
    let rn = w.reg(16);
    let rd = w.reg(8);
    if let Some(op) = super::super::system::wide(w) {
        return op.map(Op::Control);
    }
    if code & 0xfff0_f000 == 0xf7f0_a000 {
        return Err(Stop::Undefined);
    }
    if code & 0xf800_8000 == 0xf000_8000 {
        return branches(w, condition);
    }
    if code & 0xfe00_8000 == 0xea00_0000 {
        return wide_data::processing(w, false);
    }
    if code & 0xfa00_8000 == 0xf000_0000 {
        return wide_data::processing(w, true);
    }
    match code & 0xfbf0_8000 {
        0xf200_0000 | 0xf2a0_0000 => {
            if !PROFILE.general(rd) && !(rd == 13 && rn == 13) {
                return Err(Stop::Unpredictable);
            }
            return Ok(data(if w.bit(23) { 2 } else { 4 }, rn, rd, Operand::immediate(wide_data::imm12(w)), false));
        }
        0xf240_0000 | 0xf2c0_0000 => {
            if !PROFILE.general(rd) {
                return Err(Stop::Unpredictable);
            }
            let imm = (wide_data::imm12(w) | u32::from(rn) << 12) as u16;
            return Ok(Op::Control(Control::Wide { rd, top: w.bit(23), imm }));
        }
        _ => (),
    }
    match code & 0xfff0_8020 {
        0xf340_0000 | 0xf360_0000 | 0xf3c0_0000 => return wide_data::bitfield(w),
        _ => (),
    }
    if let Some(op) = wide_data::register(w).or_else(|| wide_data::multiply(w)) {
        return op;
    }
    if code & 0xfff0_ffe0 == 0xe8d0_f000 {
        let rm = w.reg(0);
        if (!PROFILE.general(rn) && rn != 15) || !PROFILE.general(rm) {
            return Err(Stop::Unpredictable);
        }
        return Ok(Op::Thumb(Special::Table { rn, rm, half: w.bit(4) }));
    }
    match code & 0xffc0_0000 {
        0xe880_0000 | 0xe900_0000 => return wide_transfer::multiple(w),
        _ => (),
    }
    if code & 0xfe40_0000 == 0xe840_0000 && (w.bit(24) || w.bit(21)) {
        return wide_transfer::dual(w);
    }
    if code & 0xfe00_0000 == 0xf800_0000 && code >> 21 & 3 != 3 && (!w.bit(24) || w.bit(20) && !w.bit(22)) {
        return wide_transfer::single(w);
    }
    Err(other(code))
}
