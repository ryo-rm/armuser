#![forbid(unsafe_code)]

use crate::bits::{bit, byte, low32, ones, operand, sign_extend, Reg};
use crate::decode::{Insn, Op};
use crate::features::Feat;
use crate::simd_operands::{Registers, Shape};
use crate::state::{CpuState, Flow, FPSR_QC};
use crate::vmem::Mem;

pub const REPORTS: &[Feat] = &[Feat::RDM, Feat::DotProd, Feat::I8MM];
pub const ENDS_BLOCK: bool = false;
pub const TOP: u32 = super::top(&[0x0e, 0x0f, 0x1e, 0x1f]);

operand!(Accumulate, 1, Add = 0, Sub = 1);
operand!(Signs, 3, Signed = 0, Unsigned = 1, UnsignedSigned = 2, SignedUnsigned = 3);
operand!(Long, 3, Product = 0, Add = 1, Sub = 2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Multiply {
    Round(Accumulate),
    Dot(Signs),
    Matrix(Signs),
    Double(Long),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Size {
    Half,
    Word,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Sat {
    pub(crate) regs: Registers,
    pub(crate) shape: Shape,
    pub(crate) size: Size,
    pub(crate) kind: Multiply,
    pub(crate) index: Option<u8>,
}

impl Sat {
    fn registers(w: u32, size: u8) -> Option<Result<Multiply, &'static str>> {
        use Multiply::*;
        let signs = if bit(w, 11) { Signs::UnsignedSigned } else { Signs::new(byte(w, 29, 1)) };
        let valid = matches!(size, 1 | 2);
        match w & 0xbf20_fc00 {
            0x2e00_8400 | 0x2e00_8c00 | 0x3e00_8400 | 0x3e00_8c00 if !bit(w, 28) || bit(w, 30) => {
                return Some(if valid { Ok(Round(Accumulate::new(byte(w, 11, 1)))) } else { Err("SQRDMLAH/SQRDMLSH (reserved size)\0") });
            }
            0x0e00_9400 | 0x2e00_9400 if size != 2 => return Some(Err("SDOT/UDOT (reserved size)\0")),
            0x0e00_9400 | 0x2e00_9400 | 0x0e00_9c00 if size == 2 => return Some(Ok(Dot(signs))),
            _ => {}
        }
        if matches!(w & 0xffe0_fc00, 0x4e80_a400 | 0x6e80_a400 | 0x4e80_ac00) {
            return Some(Ok(Matrix(signs)));
        }
        let mode = match w & 0xff20_fc00 {
            0x5e20_9000 => Long::Add,
            0x5e20_b000 => Long::Sub,
            0x5e20_d000 => Long::Product,
            _ => return None,
        };
        Some(if valid { Ok(Double(mode)) } else { Err("SQDMLAL/SQDMLSL/SQDMULL (reserved size)\0") })
    }

    fn element(w: u32, size: u8) -> Option<Multiply> {
        use Multiply::*;
        let valid = matches!(size, 1 | 2);
        match w & 0xbf00_f400 {
            0x2f00_d000 | 0x2f00_f000 if valid => return Some(Round(Accumulate::new(byte(w, 13, 1)))),
            0x0f00_e000 | 0x2f00_e000 if size == 2 => return Some(Dot(Signs::new(byte(w, 29, 1)))),
            0x0f00_f000 if size == 2 => return Some(Dot(Signs::UnsignedSigned)),
            0x0f00_f000 if size == 0 => return Some(Dot(Signs::SignedUnsigned)),
            _ => {}
        }
        if !valid {
            return None;
        }
        Some(match w & 0xff00_f400 {
            0x7f00_d000 | 0x7f00_f000 => Round(Accumulate::new(byte(w, 13, 1))),
            0x5f00_b000 => Double(Long::Product),
            0x5f00_3000 => Double(Long::Add),
            0x5f00_7000 => Double(Long::Sub),
            _ => return None,
        })
    }

    fn decode(w: u32) -> Option<Result<Self, &'static str>> {
        let code = byte(w, 22, 2);
        let shape = if bit(w, 28) { Shape::Scalar } else { Shape::vector(byte(w, 30, 1)) };
        let mut regs = Registers::decode(w);
        let size = if code == 1 { Size::Half } else { Size::Word };
        let (kind, index) = if bit(w, 24) {
            let kind = Self::element(w, code)?;
            let hl = (byte(w, 11, 1) << 1) | byte(w, 21, 1);
            // Halfword elements use M for the low index bit instead of the high register bit.
            let index = if size == Size::Half {
                regs.rm = Reg::new(byte(w, 16, 4));
                (hl << 1) | byte(w, 20, 1)
            } else {
                hl
            };
            (kind, Some(index))
        } else {
            match Self::registers(w, code)? {
                Ok(kind) => (kind, None),
                Err(e) => return Some(Err(e)),
            }
        };
        Some(Ok(Self { regs, shape, size, kind, index }))
    }

    fn store(self) -> Insn {
        let (a, b) = match self.kind {
            Multiply::Round(mode) => (0, mode.code()),
            Multiply::Dot(signs) => (1, signs.code()),
            Multiply::Matrix(signs) => (2, signs.code()),
            Multiply::Double(mode) => (3, mode.code()),
        };
        let c = if self.kind == Multiply::Dot(Signs::SignedUnsigned) {
            0
        } else if self.size == Size::Half {
            1
        } else {
            2
        };
        Insn {
            a,
            b,
            c,
            sf: u8::from(self.shape == Shape::Q128),
            ra: u8::from(self.shape == Shape::Scalar),
            imm: self.index.map_or(-1, i64::from),
            ..self.regs.store(Op::SAT_DOT)
        }
    }

    #[inline]
    fn is_matrix(i: &Insn) -> bool {
        i.a == 2
    }

    #[inline]
    fn matrix_signs(i: &Insn) -> Signs {
        match i.b {
            0 => Signs::Signed,
            1 => Signs::Unsigned,
            _ => Signs::UnsignedSigned,
        }
    }

    #[inline]
    pub(crate) fn of(i: &Insn) -> Self {
        let kind = match i.a {
            0 => Multiply::Round(Accumulate::new(i.b)),
            1 => Multiply::Dot(Signs::new(i.b)),
            2 => Multiply::Matrix(Self::matrix_signs(i)),
            _ => Multiply::Double(Long::new(i.b)),
        };
        let [index, ..] = i.imm.to_le_bytes();
        let size = if i.c == 1 { Size::Half } else { Size::Word };
        Self { kind, size, index: (i.imm >= 0).then_some(index & 7), regs: Registers::of(i), shape: Shape::of(i64::from(i.ra), i.sf) }
    }
}

pub fn decode(w: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    Sat::decode(w).map(|r| r.map(Sat::store))
}

#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, _m: &mut Mem) -> Flow {
    // Skipping shape and lane unpacking took 0.69x on native SMMLA.
    if Sat::is_matrix(i) {
        matrix(i, st);
        return Flow::Next;
    }
    let op = Sat::of(i);
    match op.kind {
        Multiply::Round(mode) => match op.size {
            Size::Half => op.round::<16>(st, mode),
            Size::Word => op.round::<32>(st, mode),
        },
        Multiply::Dot(signs) => op.dot(st, signs),
        Multiply::Matrix(_) => matrix(i, st),
        Multiply::Double(mode) => match op.size {
            Size::Half => op.double::<16>(st, mode),
            Size::Word => op.double::<32>(st, mode),
        },
    }
    Flow::Next
}

#[inline(always)]
fn signed<const B: u32>((lo, hi): (u64, u64), index: u32) -> i64 {
    let shift = index.wrapping_mul(B);
    sign_extend((if shift < 64 { lo } else { hi }).wrapping_shr(shift), B)
}

#[inline(always)]
fn saturate(st: &mut CpuState, value: i64, limit: i64) -> i64 {
    let result = value.clamp(!limit, limit);
    if result != value {
        st.fpsr |= FPSR_QC;
    }
    result
}

// The integer accumulator can be added after rounding. The undoubled signed product fits in 63 bits plus sign.
#[inline(always)]
fn rounded<const B: u32>(mode: Accumulate, x: i64, y: i64, d: i64) -> i64 {
    let product = if mode == Accumulate::Add { x * y } else { -(x * y) };
    d + ((product + (1i64 << (B - 2))) >> (B - 1))
}

impl Sat {
    #[inline(always)]
    fn round<const B: u32>(self, st: &mut CpuState, mode: Accumulate) {
        let (n, m, d) = (st.v_pair(self.regs.rn), st.v_pair(self.regs.rm), st.v_pair(self.regs.rd));
        let count = match self.shape {
            Shape::Scalar => 1,
            Shape::D64 => 64 / B,
            Shape::Q128 => 128 / B,
        };
        let mut result = (0, 0);
        for k in 0..count {
            let x = signed::<B>(n, k);
            let y = signed::<B>(m, self.index.map_or(k, u32::from));
            let sum = rounded::<B>(mode, x, y, signed::<B>(d, k));
            let value = saturate(st, sum, (1i64 << (B - 1)) - 1);
            let out = if k * B < 64 { &mut result.0 } else { &mut result.1 };
            *out |= (value.cast_unsigned() & ones(B)).wrapping_shl(k * B);
        }
        st.set_v_pair(self.regs.rd, result);
    }

    // SQDMLAL and SQDMLSL saturate both the product and the sum.
    #[inline(always)]
    fn double<const B: u32>(self, st: &mut CpuState, mode: Long) {
        let x = signed::<B>(st.v_pair(self.regs.rn), 0);
        let y = signed::<B>(st.v_pair(self.regs.rm), u32::from(self.index.unwrap_or(0)));
        let limit = ones(2 * B - 1).cast_signed();
        // Only the square of the most negative lane can overflow the doubled product.
        let product = x * y;
        let saturated = product == (1i64 << (2 * B - 2));
        st.fpsr |= u32::from(saturated) * FPSR_QC;
        let p = product.wrapping_mul(2).wrapping_sub(i64::from(saturated));
        // Writing the unaccumulated product directly took 0.74x on native SQDMULL.H.
        if mode == Long::Product {
            st.set_v_pair(self.regs.rd, (p.cast_unsigned() & ones(2 * B), 0));
            return;
        }
        let acc = sign_extend(st.v_pair(self.regs.rd).0, 2 * B);
        let (r, overflow) = match mode {
            Long::Product => (p, false),
            Long::Add => acc.overflowing_add(p),
            Long::Sub => acc.overflowing_sub(p),
        };
        let result = if B == 16 {
            saturate(st, r, limit)
        } else if overflow {
            st.fpsr |= FPSR_QC;
            if acc < 0 {
                !limit
            } else {
                limit
            }
        } else {
            r
        };
        st.set_v_pair(self.regs.rd, (result.cast_unsigned() & ones(2 * B), 0));
    }

    #[inline(never)]
    fn dot(self, st: &mut CpuState, signs: Signs) {
        let n = st.v(self.regs.rn);
        let mut m = st.v(self.regs.rm);
        let d = st.v(self.regs.rd);
        let mut out = [0; 16];
        if let Some(index) = self.index {
            let pair = st.v_pair(self.regs.rm);
            let word = low32((if index < 2 { pair.0 } else { pair.1 }) >> (32 * (index & 1))).to_le_bytes();
            for dst in m.as_chunks_mut::<4>().0 {
                *dst = word;
            }
        }
        let count = if self.shape == Shape::D64 { 2 } else { 4 };
        let inputs = n.as_chunks::<4>().0.iter().zip(m.as_chunks::<4>().0).zip(d.as_chunks::<4>().0);
        for (target, ((&a, &b), &acc)) in out.as_chunks_mut::<4>().0.iter_mut().zip(inputs).take(count) {
            *target = i32::from_le_bytes(acc).wrapping_add(signs.sum(a, b)).to_le_bytes();
        }
        st.set_v(self.regs.rd, out);
    }
}
// The rows of Vn and Vm are eight bytes each. The four inner products accumulate into Vd in row order.
#[inline(never)]
fn matrix(i: &Insn, st: &mut CpuState) {
    let regs = Registers::of(i);
    let n = u128::from_le_bytes(st.v(regs.rn));
    let m = u128::from_le_bytes(st.v(regs.rm));
    let d = u128::from_le_bytes(st.v(regs.rd));
    let signs = Sat::matrix_signs(i);
    let mut result = 0u128;
    for r in 0..2 {
        for c in 0..2 {
            let shift = 32 * (2 * r + c);
            let [a, b, c0, d0, ..] = (d >> shift).to_le_bytes();
            let mut acc = i32::from_le_bytes([a, b, c0, d0]);
            for k in 0..8 {
                let [x, ..] = (n >> (64 * r + 8 * k)).to_le_bytes();
                let [y, ..] = (m >> (64 * c + 8 * k)).to_le_bytes();
                let x = if signs == Signs::Signed { i32::from(x.cast_signed()) } else { i32::from(x) };
                let y = if signs != Signs::Unsigned { i32::from(y.cast_signed()) } else { i32::from(y) };
                acc = acc.wrapping_add(x * y);
            }
            result |= u128::from(acc.cast_unsigned()) << shift;
        }
    }
    st.set_v(regs.rd, result.to_le_bytes());
}

impl Signs {
    #[inline(always)]
    fn sum<const N: usize>(self, n: [u8; N], m: [u8; N]) -> i32 {
        let mut sum = 0i32;
        for (a, b) in n.into_iter().zip(m) {
            let x = if matches!(self, Self::Signed | Self::SignedUnsigned) { i32::from(a.cast_signed()) } else { i32::from(a) };
            let y = if matches!(self, Self::Signed | Self::UnsignedSigned) { i32::from(b.cast_signed()) } else { i32::from(b) };
            sum = sum.wrapping_add(x * y);
        }
        sum
    }
}

#[test]
fn reserved_size_names() {
    for word in [0x2e02_8420, 0x0e02_9420, 0x5e22_d020] {
        let name = crate::decode::decode(word, 0).err();
        assert!(name.is_some_and(|s| s.ends_with('\0')), "{word:08x} {name:?}");
    }
}

#[test]
fn sat_operands_round_trip() -> Result<(), &'static str> {
    for w in [0x2e42_8420, 0x7f72_d820, 0x4e82_a420, 0x5fa2_7820, 0x0f02_f020] {
        let op = Sat::decode(w).ok_or("missing multiply")??;
        assert_eq!(op, Sat::of(&op.store()));
    }
    Ok(())
}

#[test]
fn rounding_matches_wide_accumulation() {
    fn check<const B: u32>() {
        let limit = 1i64 << (B - 1);
        let edges = [-limit, -limit + 1, -1, 0, 1, limit / 2, limit - 1];
        for mode in [Accumulate::Add, Accumulate::Sub] {
            for x in edges {
                for y in edges {
                    for d in edges {
                        let p = 2 * i128::from(x) * i128::from(y);
                        let sum = (i128::from(d) << B) + if mode == Accumulate::Add { p } else { -p };
                        assert_eq!(i128::from(rounded::<B>(mode, x, y, d)), (sum + (1i128 << (B - 1))) >> B);
                    }
                }
            }
        }
    }
    check::<16>();
    check::<32>();
}

#[test]
fn doubling_saturates_before_accumulation() -> Result<(), crate::Error> {
    fn check<const B: u32>(st: &mut CpuState, size: Size) {
        use crate::state::FPSR_IXC;
        let regs = Registers::decode(0x5e62_d020);
        let limit = 1i64 << (B - 1);
        let max = ones(2 * B - 1).cast_signed();
        let clamp = |v: i128| v.clamp(i128::from(!max), i128::from(max));
        for mode in [Long::Product, Long::Add, Long::Sub] {
            let op = Sat { regs, shape: Shape::Scalar, size, kind: Multiply::Double(mode), index: None };
            for x in [-limit, -1, 0, 1, limit - 1] {
                for y in [-limit, -1, 0, 1, limit - 1] {
                    let p = 2 * i128::from(x) * i128::from(y);
                    for d in [!max, -1, 0, 1, max] {
                        let sum = match mode {
                            Long::Product => clamp(p),
                            Long::Add => i128::from(d) + clamp(p),
                            Long::Sub => i128::from(d) - clamp(p),
                        };
                        st.set_v_pair(regs.rn, (x.cast_unsigned(), 0));
                        st.set_v_pair(regs.rm, (y.cast_unsigned(), 0));
                        st.set_v_pair(regs.rd, (d.cast_unsigned(), u64::MAX));
                        st.fpsr = FPSR_IXC;
                        op.double::<B>(st, mode);
                        let (lo, hi) = st.v_pair(regs.rd);
                        assert_eq!(i128::from(sign_extend(lo, 2 * B)), clamp(sum));
                        assert_eq!((lo & !ones(2 * B), hi), (0, 0));
                        let saturated = p != clamp(p) || sum != clamp(sum);
                        assert_eq!(st.fpsr, if saturated { FPSR_QC | FPSR_IXC } else { FPSR_IXC });
                    }
                }
            }
        }
    }
    let engine = crate::Engine::new()?;
    let mut cpu = engine.new_cpu()?;
    check::<16>(cpu.state(), Size::Half);
    check::<32>(cpu.state(), Size::Word);
    Ok(())
}
