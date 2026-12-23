use super::super::{
    alu::{Multiply, Product},
    media::{Kind, Media, Unary},
};
use super::*;

pub(super) fn decode(h: u16, condition: &mut u8) -> Decoded {
    let bits = u32::from(h);
    let d = (h & 7) as u8;
    let n = (h >> 3 & 7) as u8;
    let m = (h >> 6 & 7) as u8;
    let high = (h >> 8 & 7) as u8;
    let imm = Operand::immediate;
    let flags = super::super::alu::Flags::OutsideIt;
    Ok(match h {
        0..=0x17ff => data(13, 0, d, Operand::Shift { reg: n, kind: (h >> 11) as u8, count: Count::Immediate((h >> 6 & 31) as u8) }, flags),
        0x1800..=0x1fff => data(if h & 512 != 0 { 2 } else { 4 }, n, d, if h & 1024 != 0 { imm(u32::from(m)) } else { reg(m) }, flags),
        0x2000..=0x3fff => {
            let op = match h >> 11 & 3 {
                0 => 13,
                1 => 10,
                2 => 4,
                _ => 2,
            };
            data(op, high, high, imm(bits & 255), if op == 10 { true.into() } else { flags })
        }
        0x4000..=0x43ff => {
            let op = h >> 6 & 15;
            match op {
                2..=4 | 7 => {
                    data(13, 0, d, Operand::Shift { reg: d, kind: if op == 7 { 3 } else { (op - 2) as u8 }, count: Count::Register(n) }, flags)
                }
                9 => data(3, n, d, imm(0), flags),
                13 => Op::Multiply(Multiply { dst: d, x: d, y: n, product: Product::Low { accumulate: None }, flags }),
                _ => {
                    let op = match op {
                        0 => 0,
                        1 => 1,
                        5 => 5,
                        6 => 6,
                        8 => 8,
                        10 => 10,
                        11 => 11,
                        12 => 12,
                        14 => 14,
                        _ => 15,
                    };
                    data(op, d, d, reg(n), if (8..12).contains(&op) { true.into() } else { flags })
                }
            }
        }
        0x4400..=0x46ff => {
            let rd = d | ((h >> 4) as u8 & 8);
            let rm = (h >> 3 & 15) as u8;
            let op = match h >> 8 & 3 {
                0 => 4,
                1 => 10,
                _ => 13,
            };
            if op == 10 && (rd == 15 || rm == 15 || rd < 8 && rm < 8) || op == 4 && rd == 15 && rm == 15 {
                return Err(Stop::Unpredictable);
            }
            data(op, rd, rd, reg(rm), op == 10)
        }
        0x4700..=0x47ff => {
            let rm = (h >> 3 & 15) as u8;
            let link = h & 128 != 0;
            if d != 0 || link && rm == 15 {
                return Err(Stop::Unpredictable);
            }
            Op::Control(Control::Exchange { reg: rm, link })
        }
        0x4800..=0x4fff => Op::Transfer(transfer(15, high, true, 4, false, imm((bits & 255) * 4))),
        0x5000..=0x5fff => {
            let kind = h >> 9 & 7;
            let size = match kind {
                0 | 4 => 4,
                1 | 5 | 7 => 2,
                _ => 1,
            };
            Op::Transfer(transfer(n, d, kind >= 3, size, matches!(kind, 3 | 7), reg(m)))
        }
        0x6000..=0x8fff => {
            let size = match h >> 12 {
                6 => 4,
                7 => 1,
                _ => 2,
            };
            Op::Transfer(transfer(n, d, h & 2048 != 0, size, false, imm((bits >> 6 & 31) * u32::from(size))))
        }
        0x9000..=0x9fff => Op::Transfer(transfer(13, high, h & 2048 != 0, 4, false, imm((bits & 255) * 4))),
        0xa000..=0xafff => data(4, if h & 2048 != 0 { 13 } else { 15 }, high, imm((bits & 255) * 4), false),
        0xb000..=0xb0ff => data(if h & 128 != 0 { 2 } else { 4 }, 13, 13, imm((bits & 127) * 4), false),
        _ if h & 0xf500 == 0xb100 => {
            Op::Thumb(Special::CompareBranch { rn: d, nonzero: h & 2048 != 0, offset: ((bits >> 3 & 31) << 1) | ((bits >> 9 & 1) << 6) })
        }
        0xb200..=0xb2ff => {
            Op::Media(Media { rd: d, src: n, kind: Kind::Extend { rotate: 0, unsigned: h & 128 != 0, half: h & 64 == 0, pair: false, add: None } })
        }
        0xba00..=0xbaff => {
            let u = match h >> 6 & 3 {
                0 => Unary::Rev,
                1 => Unary::Rev16,
                3 => Unary::Revsh,
                _ => return Err(PROFILE.hlt),
            };
            Op::Media(Media { rd: d, src: n, kind: Kind::Unary(u) })
        }
        _ if h & 0xf600 == 0xb400 => {
            let load = h & 2048 != 0;
            let list = (h & 255) | ((h >> 8 & 1) << if load { 15 } else { 14 });
            if list == 0 {
                return Err(Stop::Unpredictable);
            }
            Op::Multiple(Multiple { rn: 13, list, load, pre: !load, up: load, writeback: true })
        }
        0xbf00..=0xbfff => {
            let mask = h & 15;
            let cond = h >> 4 & 15;
            if mask == 0 {
                return hint(cond as u8);
            }
            if cond == 15 || cond == 14 && !mask.is_power_of_two() {
                return Err(Stop::Unpredictable);
            }
            Op::Thumb(Special::It(h as u8))
        }
        0xc000..=0xcfff => {
            let list = h & 255;
            let load = h & 2048 != 0;
            let base = list >> high & 1 != 0;
            // For a non-first STM base the stored word is UNKNOWN. Store the original base.
            if list == 0 || !PROFILE.stm_unknown_base && !load && base && list.trailing_zeros() != u32::from(high) {
                return Err(Stop::Unpredictable);
            }
            Op::Multiple(Multiple { rn: high, list, load, pre: false, up: true, writeback: !(load && base) })
        }
        0xd000..=0xddff => {
            *condition = (h >> 8 & 15) as u8;
            branch(signed((bits & 255) << 1, 9), false, true)
        }
        0xdf00..=0xdfff => Op::Control(Control::Svc(bits & 255)),
        0xe000..=0xe7ff => branch(signed((bits & 2047) << 1, 12), false, true),
        0xb600..=0xb67f | 0xbe00..=0xbeff | 0xde01 => return super::super::system::narrow(h).unwrap_or(Err(Stop::Undefined)).map(Op::Control),
        _ => return Err(Stop::Undefined),
    })
}
