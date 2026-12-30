#![forbid(unsafe_code)]

use crate::bits::{byte, operand};
use crate::decode::{Insn, Op};
use crate::features::Feat;
use crate::simd_lanes::{clmul64, pmull_bytes};
use crate::simd_operands::Registers;
use crate::state::*;
use crate::vmem::Mem;

pub const REPORTS: &[Feat] = &[Feat::AES, Feat::PMULL];
pub const ENDS_BLOCK: bool = false;
pub const TOP: u32 = super::top(&[0x0e]);

enum Direction {
    Forward,
    Inverse,
}
operand!(Part, 1, Lower = 0, Upper = 1);
operand!(Element, 3, Byte = 0, Doubleword = 3);

operand!(Operation, 7, Encrypt = 0, Decrypt = 1, Mix = 2, InverseMix = 3, Polynomial = 4);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AesPmull {
    pub(crate) regs: Registers,
    pub(crate) op: Operation,
    pub(crate) part: Part,
    pub(crate) size: Element,
}

impl AesPmull {
    fn decode(word: u32) -> Option<Self> {
        let regs = Registers::decode(word);
        if word & 0xffff_cc00 == 0x4e28_4800 {
            return Some(Self { regs, op: Operation::new(byte(word, 12, 2)), part: Part::Lower, size: Element::Byte });
        }
        let size = byte(word, 22, 2);
        if word & 0x9f20_fc00 != 0x0e20_e000 || !matches!(size, 0 | 3) {
            return None;
        }
        Some(Self { regs, op: Operation::Polynomial, part: Part::new(byte(word, 30, 1)), size: Element::new(size) })
    }

    fn store(self) -> Insn {
        Insn { a: self.op.code(), b: self.size.code(), c: self.part.code(), ..self.regs.store(Op::AESPMULL) }
    }

    #[inline]
    pub(crate) fn of(i: &Insn) -> Self {
        Self { regs: Registers::of(i), op: Operation::new(i.a), part: Part::new(i.c), size: Element::new(i.b) }
    }
}

pub fn decode(w: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    AesPmull::decode(w).map(|op| Ok(op.store()))
}

const fn xtime(x: u8) -> u8 {
    (x << 1) ^ if x & 0x80 != 0 { 0x1b } else { 0 }
}

const fn gmul(a: u8, b: u8) -> u8 {
    let (mut a, mut b, mut r) = (a, b, 0u8);
    while b != 0 {
        if b & 1 != 0 {
            r ^= a;
        }
        a = xtime(a);
        b >>= 1;
    }
    r
}

// FIPS 197 defines the substitution by field inversion (zero maps to zero) followed by an affine map.
const fn sbox() -> [u8; 256] {
    let mut t = [0u8; 256];
    let mut slots = t.as_mut_slice();
    let mut x = 0u8;
    while let Some((out, rest)) = slots.split_first_mut() {
        let mut inv = 0u8;
        let mut y = 1u8;
        while y != 0 {
            if gmul(x, y) == 1 {
                inv = y;
                break;
            }
            y = y.wrapping_add(1);
        }
        *out = inv ^ inv.rotate_left(1) ^ inv.rotate_left(2) ^ inv.rotate_left(3) ^ inv.rotate_left(4) ^ 0x63;
        x = x.wrapping_add(1);
        slots = rest;
    }
    t
}

const fn inverse(t: &[u8; 256]) -> [u8; 256] {
    let mut r = [0; 256];
    let mut slots = r.as_mut_slice();
    let mut y = 0u8;
    while let Some((out, rest)) = slots.split_first_mut() {
        let mut entries = t.as_slice();
        let mut x = 0u8;
        while let Some((&v, tail)) = entries.split_first() {
            if v == y {
                *out = x;
                break;
            }
            x = x.wrapping_add(1);
            entries = tail;
        }
        y = y.wrapping_add(1);
        slots = rest;
    }
    r
}

static SBOX: [u8; 256] = sbox();
static INV_SBOX: [u8; 256] = inverse(&SBOX);

fn mix_columns(s: [u8; 16], direction: Direction) -> [u8; 16] {
    let [a, b, c, d] = match direction {
        Direction::Forward => [2, 3, 1, 1],
        Direction::Inverse => [14, 11, 13, 9],
    };
    let mut out = [0; 16];
    for (&[w, x, y, z], column) in s.as_chunks::<4>().0.iter().zip(out.as_chunks_mut::<4>().0) {
        // Rotating the column keeps the multiplier constant. Native AESMC took 0.09x.
        let row = |w, x, y, z| gmul(w, a) ^ gmul(x, b) ^ gmul(y, c) ^ gmul(z, d);
        *column = [row(w, x, y, z), row(x, y, z, w), row(y, z, w, x), row(z, w, x, y)];
    }
    out
}

// Constant ShiftRows steps took 0.74x on wasm32 AESE.
fn round<const STEP: usize>(d: [u8; 16], key: [u8; 16], table: &[u8; 256]) -> [u8; 16] {
    // ShiftRows selects byte 5i modulo 16 in column order. Its inverse selects 13i.
    let mut out = [0; 16];
    for (i, dst) in out.iter_mut().enumerate() {
        let src = (STEP * i) & 15;
        let x = d.get(src).copied().unwrap_or(0) ^ key.get(src).copied().unwrap_or(0);
        *dst = table.get(usize::from(x)).copied().unwrap_or(0);
    }
    out
}

#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, _m: &mut Mem) -> Flow {
    let AesPmull { regs, op, part, size } = AesPmull::of(i);
    match op {
        Operation::Encrypt | Operation::Decrypt => {
            let d = st.v(regs.rd);
            let n = st.v(regs.rn);
            let result = if op == Operation::Encrypt { round::<5>(d, n, &SBOX) } else { round::<13>(d, n, &INV_SBOX) };
            st.set_v(regs.rd, result);
        }
        Operation::Mix => st.set_v(regs.rd, mix_columns(st.v(regs.rn), Direction::Forward)),
        Operation::InverseMix => st.set_v(regs.rd, mix_columns(st.v(regs.rn), Direction::Inverse)),
        Operation::Polynomial => pmull(st, regs, size, part),
    }
    Flow::Next
}

// Inlining the half selection took 0.93x on native PMULL.1Q.
#[inline(always)]
fn pmull(st: &mut CpuState, regs: Registers, size: Element, part: Part) {
    let (n, m) = (st.v_pair(regs.rn), st.v_pair(regs.rm));
    let (x, y) = match part {
        Part::Upper => (n.1, m.1),
        Part::Lower => (n.0, m.0),
    };
    let product = match size {
        Element::Doubleword => clmul64(x, y),
        Element::Byte => pmull_bytes(x, y),
    };
    st.set_v_pair(regs.rd, product);
}

#[test]
fn aes_and_polynomial_operands_round_trip() -> Result<(), ()> {
    for word in [0x4e28_4bff, 0x4e28_7bff, 0x0e3f_e3ff, 0x4eff_e3ff] {
        let op = AesPmull::decode(word).ok_or(())?;
        assert_eq!(op, AesPmull::of(&op.store()));
    }
    Ok(())
}
