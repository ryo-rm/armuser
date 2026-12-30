#![forbid(unsafe_code)]

use super::super::{
    alu::{Accumulate, Multiply, Product},
    media::{Kind, Media, Unary},
};
use super::*;
use crate::a32::operands::ImmediateCarry;
use crate::bits::byte;

pub(super) fn imm12(w: Word) -> u32 {
    (w.0 >> 15 & 0x800) | (w.0 >> 4 & 0x700) | w.0 & 255
}
fn amount(w: Word) -> u8 {
    byte(w.0, 12, 3) << 2 | byte(w.0, 6, 2)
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
        Ok(Operand::rotated(value, ImmediateCarry::rotation(value, imm >> 7)))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Form {
    Shifted,
    Immediate,
}

pub(super) fn processing(w: Word, form: Form) -> Decoded {
    let immediate = form == Form::Immediate;
    let (rn, rd, rm) = (w.reg(16), w.reg(8), w.reg(0));
    let flags = w.bit(20);
    let test = rd == 15 && flags;
    let op = match (w.0 >> 21 & 15, test, rn) {
        (0, true, _) => Operation::Tst,
        (4, true, _) => Operation::Teq,
        (8, true, _) => Operation::Cmn,
        (13, true, _) => Operation::Cmp,
        (0, false, _) => Operation::And,
        (1, false, _) => Operation::Bic,
        (2, false, 15) => Operation::Mov,
        (3, false, 15) => Operation::Mvn,
        (2, false, _) => Operation::Orr,
        (3, false, _) => Operation::Orn,
        (4, false, _) => Operation::Eor,
        (8, false, _) => Operation::Add,
        (10, false, _) => Operation::Adc,
        (11, false, _) => Operation::Sbc,
        (13, false, _) => Operation::Sub,
        (14, false, _) => Operation::Rsb,
        (1 | 2 | 3 | 10 | 11 | 14, true, _) => return Err(Stop::Unpredictable),
        _ => return Err(other(w.0)),
    };
    let sp_base = rn == 13 && matches!(op, Operation::Sub | Operation::Add | Operation::Cmp | Operation::Cmn);
    let plain_move = !immediate && op == Operation::Mov && !flags && (rd, rm) != (13, 13) && amount(w) == 0 && w.0 & 0x30 == 0;
    let sp_destination = rd == 13 && (plain_move || sp_base && (immediate || w.0 & 0x30 == 0 && amount(w) <= 3));
    if !(PROFILE.general(rd) || test || sp_destination)
        || !(PROFILE.general(rn) || sp_base || rn == 15 && matches!(op, Operation::Mov | Operation::Mvn))
        || !(immediate || PROFILE.general(rm) || plain_move && rm == 13)
    {
        return Err(Stop::Unpredictable);
    }
    let rhs = if immediate { expanded(imm12(w))? } else { Operand::Shift { reg: rm, kind: byte(w.0, 4, 2), count: Count::Immediate(amount(w)) } };
    Ok(data(op, (rn, rd), rhs, flags.into()))
}

pub(super) fn bitfield(w: Word) -> Decoded {
    let (src, rd) = (w.reg(16), w.reg(8));
    let lsb = amount(w);
    let field = byte(w.0, 0, 5);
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
            rotate: byte(w.0, 4, 2) * 8,
            unsigned: w.bit(20),
            half: w.0 >> 21 & 3 == 0,
            pair: w.0 >> 21 & 3 == 1,
            add: (rn != 15).then_some(rn),
        },
        _ if w.0 & 0xff80_f0f0 == 0xfa00_f000 => {
            if [rn, rd, rm].iter().any(|r| !PROFILE.general(*r)) {
                return Some(Err(Stop::Unpredictable));
            }
            let rhs = Operand::Shift { reg: rn, kind: byte(w.0, 21, 2), count: Count::Register(rm) };
            return Some(Ok(data(Operation::Mov, (0, rd), rhs, w.bit(20).into())));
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
