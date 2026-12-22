use super::super::{
    alu::{Accumulate, Multiply, Product},
    media::{Kind, Media, Unary},
};
use super::*;

pub(super) fn imm12(w: Word) -> u32 {
    (w.0 >> 15 & 0x800) | (w.0 >> 4 & 0x700) | w.0 & 255
}
fn amount(w: Word) -> u8 {
    ((w.0 >> 10 & 28) | (w.0 >> 6 & 3)) as u8
}

fn expanded(imm: u32) -> Result<Operand, Stop> {
    let byte = imm & 255;
    if imm < 1024 {
        if byte == 0 && imm >= 256 {
            return Err(Stop::Unpredictable);
        }
        let factor = match imm >> 8 {
            0 => 1,
            1 => 0x00010001,
            2 => 0x01000100,
            _ => 0x01010101,
        };
        Ok(Operand::immediate(byte * factor))
    } else {
        let value = (128 | imm & 127).rotate_right(imm >> 7);
        Ok(Operand::Immediate { value, carry: Some(value >> 31 != 0) })
    }
}

pub(super) fn processing(w: Word, immediate: bool) -> Decoded {
    let (rn, rd, rm) = (w.reg(16), w.reg(8), w.reg(0));
    let flags = w.bit(20);
    let test = rd == 15 && flags;
    let op = match (w.0 >> 21 & 15, test, rn) {
        (0, true, _) => 8,
        (4, true, _) => 9,
        (8, true, _) => 11,
        (13, true, _) => 10,
        (0, false, _) => 0,
        (1, false, _) => 14,
        (2, false, 15) => 13,
        (3, false, 15) => 15,
        (2, false, _) => 12,
        (3, false, _) => 16,
        (4, false, _) => 1,
        (8, false, _) => 4,
        (10, false, _) => 5,
        (11, false, _) => 6,
        (13, false, _) => 2,
        (14, false, _) => 3,
        (1 | 2 | 3 | 10 | 11 | 14, true, _) => return Err(Stop::Unpredictable),
        _ => return Err(other(w.0)),
    };
    let sp_base = rn == 13 && matches!(op, 2 | 4 | 10 | 11);
    let plain_move = !immediate && op == 13 && !flags && (rd, rm) != (13, 13) && amount(w) == 0 && w.0 & 0x30 == 0;
    let sp_destination = rd == 13 && (plain_move || sp_base && (immediate || w.0 & 0x30 == 0 && amount(w) <= 3));
    if !(PROFILE.general(rd) || test || sp_destination)
        || !(PROFILE.general(rn) || sp_base || rn == 15 && matches!(op, 13 | 15))
        || !(immediate || PROFILE.general(rm) || plain_move && rm == 13)
    {
        return Err(Stop::Unpredictable);
    }
    let rhs =
        if immediate { expanded(imm12(w))? } else { Operand::Shift { reg: rm, kind: (w.0 >> 4 & 3) as u8, count: Count::Immediate(amount(w)) } };
    Ok(data(op, rn, rd, rhs, flags))
}

pub(super) fn bitfield(w: Word) -> Decoded {
    let (src, rd) = (w.reg(16), w.reg(8));
    let lsb = amount(w);
    let field = (w.0 & 31) as u8;
    let kind = if w.0 >> 20 & 15 == 6 {
        if field < lsb {
            return Err(Stop::Unpredictable);
        }
        Kind::Insert { lsb, width: field - lsb + 1 }
    } else {
        if src == 15 || lsb + field >= 32 {
            return Err(Stop::Unpredictable);
        }
        Kind::Extract { lsb, width: field + 1, signed: !w.bit(23) }
    };
    if !PROFILE.general(rd) || src != 15 && !PROFILE.general(src) {
        return Err(Stop::Unpredictable);
    }
    Ok(Op::Media(Media { rd, src, kind }))
}

pub(super) fn register(w: Word) -> Option<Decoded> {
    let (rn, rd, rm) = (w.reg(16), w.reg(8), w.reg(0));
    let code = w.0 & 0xfff0_f0f0;
    let kind = match code {
        0xfa90_f080 | 0xfa90_f090 | 0xfa90_f0a0 | 0xfa90_f0b0 | 0xfab0_f080 => {
            if rm != rn {
                return Some(Err(Stop::Unpredictable));
            }
            Kind::Unary(match code {
                0xfa90f080 => Unary::Rev,
                0xfa90f090 => Unary::Rev16,
                0xfa90f0a0 => Unary::Rbit,
                0xfa90f0b0 => Unary::Revsh,
                _ => Unary::Clz,
            })
        }
        0xfb90_f0f0 | 0xfbb0_f0f0 => Kind::Divide { signed: !w.bit(21), divisor: rm },
        _ if w.0 & 0xff80_f0c0 == 0xfa00_f080 && w.0 >> 20 & 7 < 6 => Kind::Extend {
            rotate: ((w.0 >> 4 & 3) * 8) as u8,
            unsigned: w.bit(20),
            half: w.0 >> 21 & 3 == 0,
            pair: w.0 >> 21 & 3 == 1,
            add: (rn != 15).then_some(rn),
        },
        _ if w.0 & 0xff80_f0f0 == 0xfa00_f000 => {
            if [rn, rd, rm].iter().any(|r| !PROFILE.general(*r)) {
                return Some(Err(Stop::Unpredictable));
            }
            return Some(Ok(data(13, 0, rd, Operand::Shift { reg: rn, kind: (w.0 >> 21 & 3) as u8, count: Count::Register(rm) }, w.bit(20))));
        }
        _ => return None,
    };
    let src = if matches!(kind, Kind::Divide { .. }) { rn } else { rm };
    if [rd, rm, src].iter().any(|r| !PROFILE.general(*r)) || rn != 15 && !PROFILE.general(rn) {
        return Some(Err(Stop::Unpredictable));
    }
    Some(Ok(Op::Media(Media { rd, src, kind })))
}

pub(super) fn multiply(w: Word) -> Option<Decoded> {
    let (x, y, dst, ra) = (w.reg(16), w.reg(0), w.reg(8), w.reg(12));
    let product = match w.0 & 0xfff0_00f0 {
        0xfb00_0000 => Product::Low { accumulate: (ra != 15).then_some(ra) },
        0xfb00_0010 if ra != 15 => Product::Subtract(ra),
        0xfb00_0010 => return Some(Err(Stop::Unpredictable)),
        0xfb80_0000 | 0xfba0_0000 | 0xfbc0_0000 | 0xfbe0_0000 | 0xfbe0_0060 => {
            if ra == 15 || ra == dst {
                return Some(Err(Stop::Unpredictable));
            }
            Product::Long {
                low: ra,
                signed: !w.bit(21),
                accumulate: if w.bit(6) {
                    Accumulate::Separate
                } else if w.bit(22) {
                    Accumulate::Pair
                } else {
                    Accumulate::None
                },
            }
        }
        _ => return None,
    };
    if [x, y, dst].iter().any(|r| !PROFILE.general(*r)) || ra != 15 && !PROFILE.general(ra) {
        return Some(Err(Stop::Unpredictable));
    }
    Some(Ok(Op::Multiply(Multiply { dst, x, y, product, flags: false.into() })))
}
