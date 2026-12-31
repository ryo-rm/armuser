#![forbid(unsafe_code)]

use super::{arith, binary, bitfield, logical, moves, product, select, unary};
use crate::bits::{bit, field};
use crate::decode::Insn;

// Pick the tag while the typed operands are live. Native ADD immediate decode took 0.93x the time.
#[cfg_attr(target_arch = "wasm32", inline(always))]
pub(crate) fn decode_immediate<const SPECIALIZE: bool>(w: u32, pc: u64) -> Result<Insn, &'static str> {
    match field(w, 23, 3) {
        0 | 1 | 5 => Ok(moves::Move::decode(w, pc).store(w)),
        2 | 3 => {
            let value = arith::Immediate::decode(w);
            let mut i = value.store();
            if SPECIALIZE {
                i.op = value.dispatch();
            }
            Ok(i)
        }
        4 => {
            let value = logical::Immediate::decode(w)?;
            let mut i = value.store();
            if SPECIALIZE {
                i.op = value.dispatch();
            }
            Ok(i)
        }
        6 => Ok(bitfield::Move::decode(w)?.store()),
        _ => Ok(bitfield::Extract::decode(w).store()),
    }
}

pub(crate) fn decode_register(w: u32) -> Result<Insn, &'static str> {
    match w & 0x1f00_0000 {
        0x0a00_0000 => return Ok(logical::Shifted::decode(w)?.store()),
        0x0b00_0000 if bit(w, 21) => return Ok(arith::Extended::decode(w)?.store()),
        0x0b00_0000 => return Ok(arith::Shifted::decode(w)?.store()),
        0x1b00_0000 => return Ok(product::Product::decode(w)?.store()),
        _ => {}
    }
    match w & 0x1fe0_0000 {
        0x1a00_0000 => Ok(arith::Carry::decode(w)?.store()),
        0x1a40_0000 => Ok(arith::CondCompare::decode(w).store()),
        0x1a80_0000 => Ok(select::Select::decode(w).store()),
        0x1ac0_0000 if bit(w, 30) => Ok(unary::Unary::decode(w)?.store(w)),
        0x1ac0_0000 => Ok(binary::Binary::decode(w)?.store()),
        _ => Err("data processing register (unclassified)\0"),
    }
}
