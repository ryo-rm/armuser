use super::{d, n, rm, Data, HalfOp, Kind, Stop, Word};
use crate::features::arm::{AES, DOT, PMULL, RDM, SHA1, SHA256};

const fn bit(mask: u64) -> u8 {
    mask.trailing_zeros() as u8
}
use Kind::*;
use Stop::Undefined;

const Q: u32 = 1 << 30;
const U: u32 = 1 << 29;
// The three-register integer groups use the same opcode order as A64.
// The register shift amount is Dn in A32, Vm in A64.
impl Data {
    pub(super) fn decode(w: Word) -> Result<Self, Stop> {
        let (d, n, m) = (d(w), n(w), rm(w));
        let q = w.bit(6);
        let u = w.bit(24);
        let size = w.0 >> 20 & 3;
        let op = w.0 >> 8 & 15;
        let mut r = Self { d, n, m, wide: q, source_wide: q, kind: Swap };
        let mut aligned = d | n | m;
        let mut qbit = u32::from(q) * Q;
        let mut ubit = u32::from(u) * U;
        if !w.bit(23) {
            if op == 12 && !w.bit(4) {
                return r.hash(w);
            }
            let mut opc = op * 2 + (w.0 >> 4 & 1);
            let mut regs = 0x20020;
            if opc >= 24 && size & 1 == 1 && !(u && opc == 25) {
                return r.half_same(opc, size >> 1 != 0, u, aligned);
            }
            match opc {
                3 => (),
                1 | 5 | 8..=11 | 16 => {
                    if (8..=11).contains(&opc) {
                        regs = 0x10040;
                    }
                    // A64 only has the 2D vector form. A zero upper lane
                    // cannot saturate and the write still targets one D.
                    if size == 3 {
                        qbit = Q;
                    }
                }
                23 | 25 if u && matches!(size, 1 | 2) => {
                    if q && aligned & 1 != 0 {
                        return Err(Undefined);
                    }
                    r.kind = Gated {
                        word: 0x2e00_8400 | (u32::from(q) * Q) | (size << 22) | (2 << 16) | (1 << 5) | ((opc - 23) << 10),
                        feature: bit(RDM),
                    };
                    r.wide = q;
                    r.source_wide = q;
                    return Ok(r);
                }
                19 if u && size != 0 => return Err(Undefined),
                20 | 21 | 23 if q || opc == 23 && u => return Err(Undefined),
                22 if !matches!(size, 1 | 2) => return Err(Undefined),
                0..=23 if size == 3 => return Err(Undefined),
                24.. if size & 1 != 0 => return Err(Undefined),
                24 => return Err(Undefined),
                25 if u => return Err(Undefined),
                26 if u && size == 0 && q => return Err(Undefined),
                27 | 31 if !u => {
                    if q && aligned & 1 != 0 {
                        return Err(Undefined);
                    }
                    r.kind = Product { subtract: size == 2, step: opc == 31, lane: None };
                    return Ok(r);
                }
                27 if size != 0 => return Err(Undefined),
                28 if !u && size != 0 => return Err(Undefined),
                29 if !u => return Err(Undefined),
                30 if u && q => return Err(Undefined),
                31 => {
                    opc = 24;
                    ubit = 0;
                }
                _ => (),
            }
            r.kind = match opc {
                16 => Arithmetic { size: size as u8, subtract: u },
                3 if !u || size == 0 => Logical(if u { 4 } else { size as u8 }),
                _ => Kernel(0x0e200400 | regs | qbit | ubit | size << 22 | opc << 11),
            };
        } else if w.bit(4) {
            let mut imm = (w.0 >> 16 & 63) | (w.0 >> 1 & 64);
            aligned = d | m;
            if imm < 8 {
                aligned = d;
                if op == 15 && w.bit(5) {
                    return Err(Undefined);
                }
                let byte = u32::from(u) << 7 | imm << 4 | (w.0 & 15);
                r.kind = Kernel(0x0f000400 | qbit | (w.0 & 32) << 24 | op << 12 | (byte >> 5) << 16 | (byte & 31) << 5);
            } else {
                let mut opc = op * 2;
                let mut half = false;
                match op {
                    4 | 6 if !u => return Err(Undefined),
                    0..=7 => {
                        if imm >= 64 {
                            qbit = Q;
                        }
                    }
                    8 | 9 if imm < 64 => {
                        if m & 1 != 0 {
                            return Err(Undefined);
                        }
                        r.wide = false;
                        r.source_wide = true;
                        opc += u32::from(q);
                        qbit = 0;
                    }
                    10 if !q && imm < 64 => {
                        aligned = d;
                        r.wide = true;
                    }
                    14 | 15 if (32..64).contains(&imm) => opc += op & 1,
                    12 | 13 if (48..64).contains(&imm) => {
                        opc = (op + 2) * 2 + (op & 1);
                        imm -= 32;
                        half = true;
                    }
                    _ => return Err(Undefined),
                }
                let word = 0x0f000440 | ubit | qbit | imm << 16 | opc << 11;
                r.kind = if half { Kind::Half(word) } else { Kernel(word) };
            }
        } else if size != 3 {
            if !q {
                let narrow = matches!(op, 4 | 6);
                if op == 15
                    || op == 14 && (size == 1 || u)
                    || matches!(op, 9 | 11 | 13) && (u || size == 0)
                    || narrow && (n | m) & 1 != 0
                    || matches!(op, 1 | 3) && n & 1 != 0
                {
                    return Err(Undefined);
                }
                aligned = d;
                r.wide = !narrow;
                r.source_wide = narrow || matches!(op, 1 | 3);
                r.kind = if op == 14 && size == 2 {
                    Gated { word: 0x0ee2_e020, feature: bit(PMULL) }
                } else {
                    Kernel(0x0e220020 | ubit | size << 22 | op << 12)
                };
            } else {
                if size == 0 || op >= 16 || matches!(op, 1 | 5 | 9) && size != 2 && size != 1 {
                    return Err(Undefined);
                }
                if op >= 14 {
                    // VQRDMLAH and VQRDMLSH by scalar: the Q bit is bit 24.
                    let wide = u;
                    if wide && (d | n) & 1 != 0 {
                        return Err(Undefined);
                    }
                    r.wide = wide;
                    r.source_wide = wide;
                    r.m = m & if size == 1 { 7 } else { 15 };
                    let lane = if size == 1 { m >> 3 } else { m >> 4 };
                    let opcode = if op == 14 { 0xd000 } else { 0xf000 };
                    r.kind = Gated {
                        word: 0x2f02_0020 | opcode | (u32::from(wide) * Q) | (size << 22) | (u32::from(lane) << (19 + size)),
                        feature: bit(RDM),
                    };
                    return Ok(r);
                }
                let long = matches!(op, 2 | 3 | 6 | 7 | 10 | 11);
                if long && op & 1 != 0 && u {
                    return Err(Undefined);
                }
                r.wide = long || u;
                r.source_wide = !long && u;
                aligned = if long { d } else { d | n };
                r.m = m & if size == 1 { 7 } else { 15 };
                let lane = if size == 1 { m >> 3 } else { m >> 4 };
                if matches!(op, 1 | 5 | 9) && size == 1 {
                    if r.wide && (d | n) & 1 != 0 {
                        return Err(Undefined);
                    }
                    let op = match op {
                        1 => HalfOp::Accumulate,
                        5 => HalfOp::Subtract,
                        _ => HalfOp::Multiply,
                    };
                    r.kind = Kind::HalfProduct { op, lane: Some(lane) };
                    return Ok(r);
                }
                if matches!(op, 1 | 5) {
                    r.kind = Product { subtract: op == 5, step: false, lane: Some(lane) };
                } else {
                    let index = u32::from(lane) << (19 + size);
                    let unsigned = if long {
                        ubit
                    } else if matches!(op, 0 | 4) {
                        U
                    } else {
                        0
                    };
                    r.kind = Kernel(0x0f020020 | unsigned | if r.source_wide { Q } else { 0 } | index | size << 22 | op << 12);
                }
            }
        } else if !u {
            if !q && op >= 8 {
                return Err(Undefined);
            }
            r.kind = Kernel(0x2e020020 | qbit | op << 11);
        } else if op < 8 {
            return r.misc(w);
        } else if op < 12 {
            let len = op as u8 - 7;
            if n + len > 32 {
                return Err(Stop::Unpredictable);
            }
            r.wide = false;
            r.kind = Table(len, q);
        } else if op == 12 && !w.bit(7) && n & 7 != 0 {
            aligned = d;
            r.kind = Kernel(0x0e000440 | qbit | u32::from(n) << 16);
        } else {
            return Err(Undefined);
        }
        if r.wide && aligned & 1 != 0 {
            return Err(Undefined);
        }
        Ok(r)
    }

    fn misc(mut self, w: Word) -> Result<Self, Stop> {
        let size = w.0 >> 18 & 3;
        let group = w.0 >> 16 & 3;
        let op = w.0 >> 7 & 15;
        let q = w.bit(6);
        let qbit = u32::from(q) * Q;
        let u = (op & 1) * U;
        let base = 0x0e200840 | qbit;
        if size == 3 {
            return Err(Undefined);
        }
        let mut odd = self.d | self.m;
        self.kind = match (group, op) {
            (0, 6 | 7) if size == 0 => Gated { word: 0x4e28_4840 | ((op - 6) * 2 + u32::from(q)) << 12, feature: bit(AES) },
            (1, 5) if size == 2 && q => Gated { word: 0x5e28_0840, feature: bit(SHA1) },
            (2, 7) if size == 2 => Gated { word: 0x5e28_0840 | (1 + u32::from(q)) << 12, feature: bit(if q { SHA256 } else { SHA1 }) },
            (0, 0..=2) if size + op > 2 => return Err(Undefined),
            (0, 10 | 11) if size != 0 => return Err(Undefined),
            (0, 0..=2 | 4 | 5 | 8..=15) => Kernel(base | u | size << 22 | (op >> 1) << 12),
            (1, 0..=4 | 6 | 7) => Kernel(base | u | size << 22 | (8 + op / 2) << 12),
            (1, 8..=12 | 14 | 15) if size == 2 || size == 1 => Kernel(base | u | 1 << 23 | (8 + op / 2) << 12),
            (2, 0..=3) => {
                if op == 0 && size != 0 || op >= 2 && !q && size == 2 {
                    return Err(Undefined);
                }
                if q && odd & 1 != 0 {
                    return Err(Undefined);
                }
                if self.d == self.m {
                    return Err(Stop::Unpredictable);
                }
                if op == 0 {
                    Swap
                } else {
                    self.n = self.d;
                    let perm = match op {
                        1 => 5,
                        2 => 3,
                        _ => 7,
                    };
                    Pair(0x0e020020 | qbit | size << 22 | perm << 11)
                }
            }
            (2, 4 | 5) => {
                self.wide = false;
                self.source_wide = true;
                if self.m & 1 != 0 {
                    return Err(Undefined);
                }
                Kernel(0x0e200840 | (u32::from(q) * U) | size << 22 | if op == 4 { 18 << 12 } else { 20 << 12 })
            }
            (2, 6) if !q => {
                self.wide = true;
                odd = self.d;
                Kernel(0x2e213840 | size << 22)
            }
            (2, 12 | 14) if !q && size == 1 => {
                self.wide = op == 14;
                self.source_wide = !self.wide;
                odd = self.d;
                if self.source_wide && self.m & 1 != 0 {
                    return Err(Undefined);
                }
                Kernel(0x0e200840 | if self.wide { 23 << 12 } else { 22 << 12 })
            }
            (2, 8 | 9 | 10 | 11 | 13 | 15) if size == 2 || size == 1 => {
                let mode = match op {
                    8 => 0,
                    9 => U | 0x1000,
                    10 => U,
                    11 => 0x801000,
                    13 => 0x1000,
                    _ => 0x800000,
                };
                Kernel(base | 0x18000 | mode)
            }
            (3, 8 | 9) if size == 1 => return Err(Undefined),
            (3, _) if size == 2 || size == 1 => {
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
                Kernel(base | u | code)
            }
            _ => return Err(Undefined),
        };
        if let (1, Kernel(code)) = (size, self.kind) {
            if matches!((group, op), (1, 8..=12 | 14 | 15) | (2, 8..=11 | 13 | 15) | (3, _)) {
                self.kind = Kind::Half(code | 0x58_0000);
            }
        }
        if matches!(self.kind, Gated { .. }) {
            self.wide = true;
            self.source_wide = true;
        }
        if self.wide && odd & 1 != 0 {
            return Err(Undefined);
        }
        Ok(self)
    }

    // VSDOT and VUDOT, by vector and by element, on the A64 dot product of the same shape.
    pub(super) fn dot(w: Word) -> Result<Self, Stop> {
        let (q, unsigned, element) = (w.bit(6), u32::from(w.bit(4)), w.bit(25));
        let (d, n) = (d(w), n(w));
        let m = if element { w.reg(0) } else { rm(w) };
        if q && (d | n | if element { 0 } else { m }) & 1 != 0 {
            return Err(Undefined);
        }
        let base = if element { 0x0f80_e000 | (u32::from(w.bit(5)) << 21) } else { 0x0e80_9400 };
        let word = base | (2 << 16) | (1 << 5) | (u32::from(q) * Q) | (unsigned * U);
        Ok(Self { d, n, m, wide: q, source_wide: q, kind: Gated { word, feature: bit(DOT) } })
    }

    // SHA1C, SHA1P, SHA1M, SHA1SU0, SHA256H, SHA256H2 and SHA256SU1 take Q registers.
    fn hash(mut self, w: Word) -> Result<Self, Stop> {
        let size = w.0 >> 20 & 3;
        let (code, feature) = match (w.bit(24), size) {
            (false, _) => (size, SHA1),
            (true, 0..=2) => (4 + size, SHA256),
            _ => return Err(Undefined),
        };
        if !w.bit(6) || (self.d | self.n | self.m) & 1 != 0 {
            return Err(Undefined);
        }
        self.wide = true;
        self.source_wide = true;
        self.kind = Gated { word: 0x5e02_0020 | code << 12, feature: bit(feature) };
        Ok(self)
    }
}

impl Data {
    // The three-register half-precision forms: the A32 operation selector is opc (24 to 31) with the operation bit a.
    fn half_same(mut self, opc: u32, a: bool, u: bool, aligned: u8) -> Result<Self, Stop> {
        let q = self.wide;
        let sub = u32::from(a) << 23;
        let word = |base: u32| Kind::Half(base | sub | 0x20020 | (u32::from(q) * Q));
        let product = |op| Kind::HalfProduct { op, lane: None };
        let (kind, pairwise) = match (opc, u, a) {
            (25, false, _) => (word(0x0e400c00), false),
            (26, false, _) => (word(0x0e401400), false),
            (26, true, false) => (word(0x2e401400), true),
            (26, true, true) => (word(0x2e401400), false),
            (27, false, _) => (product(if a { HalfOp::Subtract } else { HalfOp::Accumulate }), false),
            (27, true, false) => (word(0x2e401c00), false),
            (28, false, false) => (word(0x0e402400), false),
            (28, true, _) => (word(0x2e402400), false),
            (29, true, _) => (word(0x2e402c00), false),
            (30, false, _) => (word(0x0e403400), false),
            (30, true, _) => (word(0x2e403400), true),
            (31, false, _) => (product(if a { HalfOp::RootStep } else { HalfOp::ReciprocalStep }), false),
            (31, true, _) => (word(0x0e400400), false),
            _ => return Err(Undefined),
        };
        if pairwise && q || q && aligned & 1 != 0 {
            return Err(Undefined);
        }
        self.kind = kind;
        Ok(self)
    }
}
