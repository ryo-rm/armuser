//! A32 and normalized T32 registers name the same D bank. Check Q alignment
//! before using the shared vector kernels on temporary registers V0, V1 and V2.
#![forbid(unsafe_code)]
use super::{d, n, rm, Bitwise, Data, HalfOp, Kind, Lookup, ProductMode, Stop, VectorOp, Word};
use crate::bits::{byte, low8, Reg};
use crate::features::arm::{AES, DOT, PMULL, RDM, SHA1, SHA256};
use crate::int::logical::Logic;
use crate::mem_ops::Size;
use crate::simd_int::{Length, Size as LaneSize};
use crate::simd_lanes::{Part, Permute, Shuffle};
use crate::simd_operands::Registers;

fn bit(mask: u64) -> u8 {
    low8(u64::from(mask.trailing_zeros()))
}
use Kind::*;
use Stop::Undefined;

pub(super) const Q: u32 = 1 << 30;
pub(super) const U: u32 = 1 << 29;

impl Data {
    pub(super) fn decode(w: Word) -> Result<Self, Stop> {
        let wide = w.bit(6);
        let data = Self { d: d(w), n: n(w), m: rm(w), wide, source_wide: wide, kind: Swap };
        let op = w.reg(8);
        let size = byte(w.0, 20, 2);
        if !w.bit(23) {
            return if op == 12 && !w.bit(4) { data.hash(w) } else { data.same(w, size) };
        }
        if w.bit(4) {
            return data.immediate(w, u32::from(op));
        }
        if size != 3 {
            return if wide { data.scalar(w, u32::from(size)) } else { data.different(w, u32::from(size)) };
        }
        data.other(w, op)
    }

    fn aligned(self, regs: u8) -> Result<Self, Stop> {
        if self.wide && regs & 1 != 0 {
            Err(Undefined)
        } else {
            Ok(self)
        }
    }

    // A32 and A64 share the same opcode order. Only register shifts
    // reverse the inputs, taking the shift amount from Dn instead of Vm.
    fn same(mut self, w: Word, size: u8) -> Result<Self, Stop> {
        let opc = u32::from(w.reg(8)) * 2 + u32::from(w.bit(4));
        let aligned = self.d | self.n | self.m;
        let u = w.bit(24);
        if opc >= 24 && size & 1 == 1 && !(u && opc == 25) {
            return self.half_same(w, opc);
        }
        let qbit = u32::from(self.wide) * Q;
        self.kind = match opc {
            23 | 25 if u && matches!(size, 1 | 2) => {
                let word = 0x2e02_8420 | qbit | (u32::from(size) << 22) | ((opc - 23) << 10);
                Gated { kernel: VectorOp::decode(word)?, feature: bit(RDM) }
            }
            27 | 31 if !u => Product(ProductMode { subtract: size == 2, step: opc == 31, lane: None }),
            16 => Arithmetic { size: Size::new(size), subtract: u },
            3 if !u || size == 0 => Logical(Bitwise {
                logic: if u {
                    Logic::Eor
                } else if size < 2 {
                    Logic::And
                } else {
                    Logic::Orr
                },
                invert: size & 1 != 0,
            }),
            _ => self.same_kernel(w, opc, u32::from(size))?,
        };
        self.aligned(aligned)
    }

    fn same_kernel(self, w: Word, mut opc: u32, size: u32) -> Result<Kind, Stop> {
        let q = self.wide;
        let u = w.bit(24);
        let mut qbit = u32::from(q) * Q;
        let mut ubit = u32::from(u) * U;
        let mut regs = 0x20020;
        match opc {
            3 => (),
            1 | 5 | 8..=11 => {
                if (8..=11).contains(&opc) {
                    regs = 0x10040;
                }
                // For the A64 2D form a zero upper lane cannot saturate.
                if size == 3 {
                    qbit = Q;
                }
            }
            19 if u && size != 0 => return Err(Undefined),
            20 | 21 | 23 if q || opc == 23 && u => return Err(Undefined),
            22 if !matches!(size, 1 | 2) => return Err(Undefined),
            0..=23 if size == 3 => return Err(Undefined),
            24.. if size & 1 != 0 => return Err(Undefined),
            24 => return Err(Undefined),
            25 if u => return Err(Undefined),
            26 if u && size == 0 && q => return Err(Undefined),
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
        Ok(Kernel(VectorOp::decode(0x0e200400 | regs | qbit | ubit | size << 22 | opc << 11)?))
    }

    fn immediate(mut self, w: Word, op: u32) -> Result<Self, Stop> {
        let imm = (w.0 >> 16 & 63) | (w.0 >> 1 & 64);
        if imm >= 8 {
            return self.shift(w, op, imm);
        }
        if op == 15 && w.bit(5) {
            return Err(Undefined);
        }
        let val = u32::from(w.bit(24)) << 7 | imm << 4 | w.0 & 15;
        let word = 0x0f000400 | (u32::from(self.wide) * Q) | (w.0 & 32) << 24 | op << 12 | (val >> 5) << 16 | (val & 31) << 5;
        self.kind = Kernel(VectorOp::decode(word)?);
        self.aligned(self.d)
    }

    fn shift(mut self, w: Word, op: u32, mut imm: u32) -> Result<Self, Stop> {
        let mut aligned = self.d | self.m;
        let mut qbit = u32::from(self.wide) * Q;
        let ubit = u32::from(w.bit(24)) * U;
        let mut opc = op * 2;
        let mut half = false;
        match op {
            4 | 6 if !w.bit(24) => return Err(Undefined),
            0..=7 if imm >= 64 => qbit = Q,
            0..=7 => (),
            8 | 9 if imm < 64 => {
                if self.m & 1 != 0 {
                    return Err(Undefined);
                }
                opc += u32::from(self.wide);
                self.wide = false;
                self.source_wide = true;
                qbit = 0;
            }
            10 if !self.wide && imm < 64 => {
                aligned = self.d;
                self.wide = true;
            }
            14 | 15 if (32..64).contains(&imm) => opc += op & 1,
            12 | 13 if (48..64).contains(&imm) => {
                opc = (op + 2) * 2 + (op & 1);
                imm -= 32;
                half = true;
            }
            _ => return Err(Undefined),
        }
        let kernel = VectorOp::decode(0x0f000440 | ubit | qbit | imm << 16 | opc << 11)?;
        self.kind = if half { Half(kernel) } else { Kernel(kernel) };
        self.aligned(aligned)
    }

    fn different(mut self, w: Word, size: u32) -> Result<Self, Stop> {
        let op = u32::from(w.reg(8));
        let u = w.bit(24);
        let narrow = matches!(op, 4 | 6);
        if op == 15
            || op == 14 && (size == 1 || u)
            || matches!(op, 9 | 11 | 13) && (u || size == 0)
            || narrow && (self.n | self.m) & 1 != 0
            || matches!(op, 1 | 3) && self.n & 1 != 0
        {
            return Err(Undefined);
        }
        self.wide = !narrow;
        self.source_wide = narrow || matches!(op, 1 | 3);
        self.kind = if op == 14 && size == 2 {
            Gated { kernel: VectorOp::decode(0x0ee2_e020)?, feature: bit(PMULL) }
        } else {
            Kernel(VectorOp::decode(0x0e220020 | (u32::from(u) * U) | size << 22 | op << 12)?)
        };
        self.aligned(self.d)
    }

    fn scalar(mut self, w: Word, size: u32) -> Result<Self, Stop> {
        if size == 0 {
            return Err(Undefined);
        }
        let op = u32::from(w.reg(8));
        let u = w.bit(24);
        let long = matches!(op, 2 | 3 | 6 | 7 | 10 | 11);
        if long && op & 1 != 0 && u {
            return Err(Undefined);
        }
        self.wide = long || u;
        self.source_wide = !long && u;
        let lane = if size == 1 { self.m >> 3 } else { self.m >> 4 };
        self.m &= if size == 1 { 7 } else { 15 };
        let index = u32::from(lane) << (19 + size);
        self.kind = match op {
            14 | 15 => {
                // VQRDMLAH and VQRDMLSH by scalar encode Q in bit 24.
                let opcode = if op == 14 { 0xd000 } else { 0xf000 };
                let word = 0x2f02_0020 | opcode | (u32::from(u) * Q) | (size << 22) | index;
                Gated { kernel: VectorOp::decode(word)?, feature: bit(RDM) }
            }
            1 | 5 | 9 if size == 1 => {
                let op = match op {
                    1 => HalfOp::Accumulate,
                    5 => HalfOp::Subtract,
                    _ => HalfOp::Multiply,
                };
                HalfProduct { op, lane: Some(lane) }
            }
            1 | 5 => Product(ProductMode { subtract: op == 5, step: false, lane: Some(lane) }),
            _ => {
                let unsigned = if long { u32::from(u) * U } else { u32::from(matches!(op, 0 | 4)) * U };
                let word = 0x0f020020 | unsigned | (u32::from(self.source_wide) * Q) | index | size << 22 | op << 12;
                Kernel(VectorOp::decode(word)?)
            }
        };
        self.aligned(if long { self.d } else { self.d | self.n })
    }

    fn other(mut self, w: Word, op: u8) -> Result<Self, Stop> {
        let qbit = u32::from(self.wide) * Q;
        let mut aligned = self.d | self.n | self.m;
        if !w.bit(24) {
            if !self.wide && op >= 8 {
                return Err(Undefined);
            }
            self.kind = Kernel(VectorOp::decode(0x2e020020 | qbit | u32::from(op) << 11)?);
        } else if op < 8 {
            return self.misc(w);
        } else if op < 12 {
            let len = op - 7;
            if self.n + len > 32 {
                return Err(Stop::Unpredictable);
            }
            self.kind = Table(Lookup { len, extend: self.wide });
            self.wide = false;
        } else if op == 12 && !w.bit(7) && self.n & 7 != 0 {
            aligned = self.d;
            self.kind = Kernel(VectorOp::decode(0x0e000440 | qbit | u32::from(self.n) << 16)?);
        } else {
            return Err(Undefined);
        }
        self.aligned(aligned)
    }

    fn misc(mut self, w: Word) -> Result<Self, Stop> {
        let size = w.0 >> 18 & 3;
        let group = w.0 >> 16 & 3;
        let op = w.0 >> 7 & 15;
        let q = self.wide;
        let qbit = u32::from(q) * Q;
        let u = (op & 1) * U;
        let base = 0x0e200840 | qbit;
        if size == 3 {
            return Err(Undefined);
        }
        self.kind = match (group, op) {
            (0, 6 | 7) if size == 0 => Gated { kernel: VectorOp::decode(0x4e28_4840 | ((op - 6) * 2 + u32::from(q)) << 12)?, feature: bit(AES) },
            (1, 5) if size == 2 && q => Gated { kernel: VectorOp::decode(0x5e28_0840)?, feature: bit(SHA1) },
            (2, 7) if size == 2 => {
                Gated { kernel: VectorOp::decode(0x5e28_0840 | (1 + u32::from(q)) << 12)?, feature: bit(if q { SHA256 } else { SHA1 }) }
            }
            (0, 0..=2) if size + op > 2 => return Err(Undefined),
            (0, 10 | 11) if size != 0 => return Err(Undefined),
            (0, 0..=2 | 4 | 5 | 8..=15) => Kernel(VectorOp::decode(base | u | size << 22 | (op >> 1) << 12)?),
            (1, 0..=4 | 6 | 7) => Kernel(VectorOp::decode(base | u | size << 22 | (8 + op / 2) << 12)?),
            (2, 0..=3) => return self.permute(op, size),
            (2, 4..=6 | 12 | 14) => return self.resize(op, size),
            _ if matches!(size, 1 | 2) => Self::float((group, op), size, base)?,
            _ => return Err(Undefined),
        };
        if matches!(self.kind, Gated { .. }) {
            self.wide = true;
            self.source_wide = true;
        }
        self.aligned(self.d | self.m)
    }

    fn permute(mut self, op: u32, size: u32) -> Result<Self, Stop> {
        if op == 0 && size != 0 || op >= 2 && !self.wide && size == 2 {
            return Err(Undefined);
        }
        self.aligned(self.d | self.m)?;
        if self.d == self.m {
            return Err(Stop::Unpredictable);
        }
        self.kind = if op == 0 {
            Swap
        } else {
            self.n = self.d;
            let kind = match op {
                1 => Shuffle::Transpose,
                2 => Shuffle::Unzip,
                _ => Shuffle::Zip,
            };
            Pair(Permute {
                regs: Registers { rd: Reg::new(self.d), rn: Reg::new(self.n), rm: Reg::new(self.m) },
                kind,
                part: Part::First,
                size: LaneSize::new(byte(size, 0, 2)),
                length: Length::new(u8::from(self.wide)),
            })
        };
        Ok(self)
    }

    fn resize(mut self, op: u32, size: u32) -> Result<Self, Stop> {
        let q = self.wide;
        let word = match op {
            4 | 5 => {
                self.wide = false;
                self.source_wide = true;
                0x0e200840 | (u32::from(q) * U) | size << 22 | if op == 4 { 18 << 12 } else { 20 << 12 }
            }
            6 if !q => {
                self.wide = true;
                0x2e213840 | size << 22
            }
            12 | 14 if !q && size == 1 => {
                self.wide = op == 14;
                self.source_wide = !self.wide;
                0x0e200840 | if self.wide { 23 << 12 } else { 22 << 12 }
            }
            _ => return Err(Undefined),
        };
        if self.source_wide && self.m & 1 != 0 {
            return Err(Undefined);
        }
        self.kind = Kernel(VectorOp::decode(word)?);
        self.aligned(self.d)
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
        Ok(Self { d, n, m, wide: q, source_wide: q, kind: Gated { kernel: VectorOp::decode(word)?, feature: bit(DOT) } })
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
        self.kind = Gated { kernel: VectorOp::decode(0x5e02_0020 | code << 12)?, feature: bit(feature) };
        Ok(self)
    }
}
