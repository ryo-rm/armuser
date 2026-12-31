//! Vector floating-point encodings select a shared kernel or a separately rounded half product.
#![forbid(unsafe_code)]
use super::{
    data::{Q, U},
    Data, HalfOp, Kind, Stop, VectorOp, Word,
};
use Kind::{Half, Kernel};
use Stop::Undefined;

impl Data {
    pub(super) fn float((group, op): (u32, u32), size: u32, base: u32) -> Result<Kind, Stop> {
        let u = (op & 1) * U;
        let word = match (group, op) {
            (1, 8..=12 | 14 | 15) => base | u | 1 << 23 | (8 + op / 2) << 12,
            (2, 8..=11 | 13 | 15) => {
                let mode = match op {
                    8 => 0,
                    9 => U | 0x1000,
                    10 => U,
                    11 => 0x801000,
                    13 => 0x1000,
                    _ => 0x800000,
                };
                base | 0x18000 | mode
            }
            (3, 8 | 9) if size == 1 => return Err(Undefined),
            (3, _) => {
                let code = match op / 2 {
                    0 => 0x1c000,
                    1 => 0x1a000,
                    2 => 0x81a000,
                    3 => 0x1b000,
                    4 => 0x81c000,
                    5 => 0x81d000,
                    6 => 0x1d000,
                    _ => 0x81b000,
                };
                base | u | code
            }
            _ => return Err(Undefined),
        };
        Ok(if size == 1 { Half(VectorOp::decode(word | 0x58_0000)?) } else { Kernel(VectorOp::decode(word)?) })
    }

    // The three-register half-precision forms: the A32 operation selector is opc (24 to 31) with the operation bit a.
    pub(super) fn half_same(mut self, w: Word, opc: u32) -> Result<Self, Stop> {
        let (a, u) = (w.bit(21), w.bit(24));
        let q = self.wide;
        let sub = u32::from(a) << 23;
        let word = |base: u32| VectorOp::decode(base | sub | 0x20020 | (u32::from(q) * Q)).map(Half);
        let product = |op| Kind::HalfProduct { op, lane: None };
        let (kind, pairwise) = match (opc, u, a) {
            (25, false, _) => (word(0x0e400c00)?, false),
            (26, false, _) => (word(0x0e401400)?, false),
            (26, true, false) => (word(0x2e401400)?, true),
            (26, true, true) => (word(0x2e401400)?, false),
            (27, false, _) => (product(if a { HalfOp::Subtract } else { HalfOp::Accumulate }), false),
            (27, true, false) => (word(0x2e401c00)?, false),
            (28, false, false) => (word(0x0e402400)?, false),
            (28, true, _) => (word(0x2e402400)?, false),
            (29, true, _) => (word(0x2e402c00)?, false),
            (30, false, _) => (word(0x0e403400)?, false),
            (30, true, _) => (word(0x2e403400)?, true),
            (31, false, _) => (product(if a { HalfOp::RootStep } else { HalfOp::ReciprocalStep }), false),
            (31, true, _) => (word(0x0e400400)?, false),
            _ => return Err(Undefined),
        };
        if pairwise && q || q && (self.d | self.n | self.m) & 1 != 0 {
            return Err(Undefined);
        }
        self.kind = kind;
        Ok(self)
    }
}
