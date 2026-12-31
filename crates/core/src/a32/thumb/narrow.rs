#![forbid(unsafe_code)]

use super::super::{
    alu::{Multiply, Product},
    media::{Kind, Media, Unary},
};
use super::*;
use crate::bits::{byte, Cond};

pub(super) fn decode(h: u16, condition: &mut Cond) -> Decoded {
    let bits = u32::from(h);
    let d = byte(bits, 0, 3);
    let n = byte(bits, 3, 3);
    let high = byte(bits, 8, 3);
    let imm = Operand::immediate;
    Ok(match h {
        0..=0x43ff => arithmetic(bits, d, n, high),
        0x4400..=0x47ff => return high_register(bits, d),
        0x4800..=0x9fff => Op::Transfer(memory(bits, d, n, high)),
        0xa000..=0xafff => data(Operation::Add, (if h & 2048 != 0 { 13 } else { 15 }, high), imm((bits & 255) * 4), Flags::Never),
        0xb000..=0xb0ff => data(if h & 128 != 0 { Operation::Sub } else { Operation::Add }, (13, 13), imm((bits & 127) * 4), Flags::Never),
        _ if h & 0xf500 == 0xb100 => {
            Op::Thumb(Special::CompareBranch { rn: d, nonzero: h & 2048 != 0, offset: ((bits >> 3 & 31) << 1) | ((bits >> 9 & 1) << 6) })
        }
        0xb200..=0xb2ff | 0xba00..=0xbaff => return media(h, d, n),
        _ if h & 0xf600 == 0xb400 => return stack(h),
        0xbf00..=0xbfff => return it(bits),
        0xc000..=0xcfff => return multiple(h, high),
        0xd000..=0xddff => {
            *condition = Cond::new(byte(bits, 8, 4));
            branch(signed((bits & 255) << 1, 9))
        }
        0xdf00..=0xdfff => Op::Control(Control::Svc(bits & 255)),
        0xe000..=0xe7ff => branch(signed((bits & 2047) << 1, 12)),
        0xb600..=0xb67f | 0xbe00..=0xbeff | 0xde01 => return super::super::system::narrow(h).unwrap_or(Err(Stop::Undefined)).map(Op::Control),
        _ => return Err(Stop::Undefined),
    })
}

fn arithmetic(bits: u32, d: u8, n: u8, high: u8) -> Op {
    use Operation::*;
    let flags = Flags::OutsideIt;
    match bits {
        0..=0x17ff => data(Mov, (0, d), Operand::Shift { reg: n, kind: byte(bits, 11, 2), count: Count::Immediate(byte(bits, 6, 5)) }, flags),
        0x1800..=0x1fff => {
            let m = byte(bits, 6, 3);
            let rhs = if bits & 1024 != 0 { Operand::immediate(u32::from(m)) } else { reg(m) };
            data(if bits & 512 != 0 { Sub } else { Add }, (n, d), rhs, flags)
        }
        0x2000..=0x3fff => {
            let op = match bits >> 11 & 3 {
                0 => Mov,
                1 => Cmp,
                2 => Add,
                _ => Sub,
            };
            data(op, (high, high), Operand::immediate(bits & 255), if op.test() { Flags::Always } else { flags })
        }
        _ => match byte(bits, 6, 4) {
            code @ (2..=4 | 7) => {
                let kind = if code == 7 { 3 } else { code - 2 };
                data(Mov, (0, d), Operand::Shift { reg: d, kind, count: Count::Register(n) }, flags)
            }
            9 => data(Rsb, (n, d), Operand::immediate(0), flags),
            13 => Op::Multiply(Multiply { dst: d, x: d, y: n, product: Product::Low { accumulate: None }, flags }),
            code => {
                let op = Operation::new(code);
                data(op, (d, d), reg(n), if op.test() { Flags::Always } else { flags })
            }
        },
    }
}

fn high_register(bits: u32, d: u8) -> Decoded {
    let rm = byte(bits, 3, 4);
    let rd = d | byte(bits, 7, 1) << 3;
    let op = match bits >> 8 & 3 {
        0 => Operation::Add,
        1 => Operation::Cmp,
        2 => Operation::Mov,
        _ => {
            let link = bits & 128 != 0;
            if d != 0 || link && rm == 15 {
                return Err(Stop::Unpredictable);
            }
            return Ok(Op::Control(Control::Exchange { reg: rm, link }));
        }
    };
    if op == Operation::Cmp && (rd == 15 || rm == 15 || rd < 8 && rm < 8) || op == Operation::Add && rd == 15 && rm == 15 {
        return Err(Stop::Unpredictable);
    }
    Ok(data(op, (rd, rd), reg(rm), op.test().into()))
}

fn memory(bits: u32, d: u8, n: u8, high: u8) -> Transfer {
    use AccessKind::*;
    let access = |size| if bits & 2048 != 0 { Load(size) } else { Store(size) };
    let imm = Operand::immediate;
    match bits {
        0x4800..=0x4fff => transfer(15, high, Load(4), imm((bits & 255) * 4)),
        0x5000..=0x5fff => {
            let kind = match bits >> 9 & 7 {
                0 => Store(4),
                1 => Store(2),
                2 => Store(1),
                3 => Signed(1),
                4 => Load(4),
                5 => Load(2),
                6 => Load(1),
                _ => Signed(2),
            };
            transfer(n, d, kind, reg(byte(bits, 6, 3)))
        }
        0x6000..=0x8fff => {
            let size = match bits >> 12 {
                6 => 4,
                7 => 1,
                _ => 2,
            };
            transfer(n, d, access(size), imm((bits >> 6 & 31) * u32::from(size)))
        }
        _ => transfer(13, high, access(4), imm((bits & 255) * 4)),
    }
}

fn media(h: u16, rd: u8, src: u8) -> Decoded {
    let kind = if h & 2048 == 0 {
        Kind::Extend { rotate: 0, unsigned: h & 128 != 0, half: h & 64 == 0, pair: false, add: None }
    } else {
        Kind::Unary(match h >> 6 & 3 {
            0 => Unary::Rev,
            1 => Unary::Rev16,
            3 => Unary::Revsh,
            _ => return Err(PROFILE.hlt),
        })
    };
    Ok(Op::Media(Media { rd, src, kind }))
}

fn stack(h: u16) -> Decoded {
    let load = h & 2048 != 0;
    let list = (h & 255) | ((h >> 8 & 1) << if load { 15 } else { 14 });
    if list == 0 {
        return Err(Stop::Unpredictable);
    }
    Ok(Op::Multiple(Multiple { rn: 13, list, load, pre: !load, up: load, writeback: true }))
}

fn it(bits: u32) -> Decoded {
    let mask = bits & 15;
    let cond = Cond::new(byte(bits, 4, 4));
    if mask == 0 {
        return hint(cond.code());
    }
    if cond == Cond::Nv || cond == Cond::Al && !mask.is_power_of_two() {
        return Err(Stop::Unpredictable);
    }
    Ok(Op::Thumb(Special::It(byte(bits, 0, 8))))
}

fn multiple(h: u16, rn: u8) -> Decoded {
    let list = h & 255;
    let load = h & 2048 != 0;
    let base = list >> rn & 1 != 0;
    // A non-first STM base stores its original value in this profile.
    if list == 0 || !PROFILE.stm_unknown_base && !load && base && list.trailing_zeros() != u32::from(rn) {
        return Err(Stop::Unpredictable);
    }
    Ok(Op::Multiple(Multiple { rn, list, load, pre: false, up: true, writeback: !(load && base) }))
}
