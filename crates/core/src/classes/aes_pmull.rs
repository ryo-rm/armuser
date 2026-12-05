// FEAT_AES: AESE, AESD, AESMC, AESIMC on the 16 bytes of a vector register, which are the AES state in column order.
// FEAT_PMULL: PMULL and PMULL2 of bytes (eight 16-bit products) and of doublewords (one 128-bit product), a multiplication without carries.
// The substitution boxes are computed at compile time from the field arithmetic they are defined by (inversion in GF(2^8) modulo x^8 + x^4 + x^3 + x + 1,
// then an affine map: FIPS 197), so no table has to be typed in.
use crate::vmem::Mem;
use crate::decode::{Insn, Op, EMPTY};
use crate::features::Feat;
use crate::simd_lanes::{clmul64, pmull_bytes, split};
use crate::state::*;

pub const REPORTS: &[Feat] = &[Feat::AES, Feat::PMULL];
pub const ENDS_BLOCK: bool = false;
pub const TOP: u32 = super::top(&[0x0e]);

// Insn: a = the kind below, c = 1 for the upper half (PMULL2), b = the element size field of PMULL (0 bytes, 3 doublewords).
const AESE: u8 = 0;
const AESD: u8 = 1;
const AESMC: u8 = 2;
const AESIMC: u8 = 3;
const PMULL: u8 = 4;

pub fn decode(w: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    let mut i = Insn { op: Op::AESPMULL, rd: (w & 31) as u8, rn: ((w >> 5) & 31) as u8, rm: ((w >> 16) & 31) as u8, ..EMPTY };
    if (w & 0xffffcc00) == 0x4e284800 {
        // opcode 4..7 in bits 16:12: AESE, AESD, AESMC, AESIMC
        i.a = ((w >> 12) & 3) as u8;
        return Some(Ok(i));
    }
    if (w & 0x9f20fc00) == 0x0e20e000 {
        let size = ((w >> 22) & 3) as u8;
        if size == 0 || size == 3 {
            i.a = PMULL;
            i.b = size;
            i.c = ((w >> 30) & 1) as u8;
            return Some(Ok(i));
        }
    }
    None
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

const fn sbox() -> [u8; 256] {
    let mut t = [0u8; 256];
    let mut x = 0usize;
    while x < 256 {
        // the multiplicative inverse by search; 0 maps to 0
        let mut inv = 0u8;
        let mut y = 1usize;
        while y < 256 {
            if gmul(x as u8, y as u8) == 1 {
                inv = y as u8;
            }
            y += 1;
        }
        t[x] = inv ^ inv.rotate_left(1) ^ inv.rotate_left(2) ^ inv.rotate_left(3) ^ inv.rotate_left(4) ^ 0x63;
        x += 1;
    }
    t
}

const fn inverse(t: [u8; 256]) -> [u8; 256] {
    let mut r = [0u8; 256];
    let mut x = 0usize;
    while x < 256 {
        r[t[x] as usize] = x as u8;
        x += 1;
    }
    r
}

static SBOX: [u8; 256] = sbox();
static INV_SBOX: [u8; 256] = inverse(sbox());

fn mix_columns(s: [u8; 16], inverse: bool) -> [u8; 16] {
    let m: [u8; 4] = if inverse { [14, 11, 13, 9] } else { [2, 3, 1, 1] };
    let mut o = [0u8; 16];
    for c in 0..4 {
        for r in 0..4 {
            let mut v = 0;
            for k in 0..4 {
                // row r of the circulant matrix: coefficient m[(k - r) mod 4] on the input row k
                v ^= gmul(m[(k + 4 - r) & 3], s[(4 * c + k) & 15]);
            }
            o[(4 * c + r) & 15] = v;
        }
    }
    o
}

// The sources of the output bytes: ShiftRows moves row r left by r columns, so output byte i is input byte 5i mod 16; the inverse moves right, 13i mod 16.
fn round(d: [u8; 16], key: [u8; 16], inverse: bool) -> [u8; 16] {
    let mut o = [0u8; 16];
    for (i, out) in o.iter_mut().enumerate() {
        let src = (if inverse { 13 * i } else { 5 * i }) & 15;
        let x = (d[src] ^ key[src]) as usize;
        *out = if inverse { INV_SBOX[x] } else { SBOX[x] };
    }
    o
}

#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, _m: &mut Mem) -> Flow {
    match i.a {
        AESE | AESD => {
            let o = round(vr(st, i.rd), vr(st, i.rn), i.a == AESD);
            vw(st, i.rd, o);
        }
        AESMC | AESIMC => {
            let o = mix_columns(vr(st, i.rn), i.a == AESIMC);
            vw(st, i.rd, o);
        }
        _ => pmull(i, st),
    }
    Flow::Next
}

// PMULL and PMULL2, out of line: the run loop inlines exec.
#[inline(never)]
fn pmull(i: &Insn, st: &mut CpuState) {
    let (n, m) = (split(&vr(st, i.rn)), split(&vr(st, i.rm)));
    let (x, y) = if i.c != 0 { (n.1, m.1) } else { (n.0, m.0) };
    let r = if i.b == 3 { clmul64(x, y) } else { pmull_bytes(x, y) };
    vw2(st, i.rd, r.0, r.1);
}
