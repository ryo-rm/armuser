// FEAT_SHA1 and FEAT_SHA256: the SHA-1 and SHA-256 hash instructions of the Advanced SIMD crypto groups (SHA1C, SHA1P, SHA1M, SHA1H, SHA1SU0, SHA1SU1,
// SHA256H, SHA256H2, SHA256SU0, SHA256SU1), computed from the published algorithms (FIPS 180-4). None of them can fault or touch memory.
use crate::vmem::Mem;
use crate::decode::{Insn, Op, EMPTY};
use crate::features::Feat;
use crate::state::*;

pub const REPORTS: &[Feat] = &[Feat::SHA1, Feat::SHA256];
pub const ENDS_BLOCK: bool = false;
pub const TOP: u32 = super::top(&[0x1e]);

// Insn: a = the kind below, rd = Vd, rn = Vn, rm = Vm.
const SHA1C: u8 = 0;
const SHA1P: u8 = 1;
const SHA1M: u8 = 2;
const SHA1SU0: u8 = 3;
const SHA256H: u8 = 4;
const SHA256H2: u8 = 5;
const SHA256SU1: u8 = 6;
const SHA1H: u8 = 7;
const SHA1SU1: u8 = 8;
const SHA256SU0: u8 = 9;

pub fn decode(w: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    let mut i = Insn { op: Op::SHA, rd: (w & 31) as u8, rn: ((w >> 5) & 31) as u8, rm: ((w >> 16) & 31) as u8, ..EMPTY };
    if (w & 0xffe08c00) == 0x5e000000 {
        // Three registers: opcode in bits 14:12; 7 is unallocated.
        let opcode = ((w >> 12) & 7) as u8;
        if opcode == 7 {
            return None;
        }
        i.a = opcode;
        return Some(Ok(i));
    }
    if (w & 0xfffe0c00) == 0x5e280800 {
        // Two registers: opcode in bits 16:12; 0 SHA1H, 1 SHA1SU1, 2 SHA256SU0.
        i.a = match (w >> 12) & 31 {
            0 => SHA1H,
            1 => SHA1SU1,
            2 => SHA256SU0,
            _ => return None,
        };
        return Some(Ok(i));
    }
    None
}

#[inline(always)]
fn words(q: [u8; 16]) -> [u32; 4] {
    let mut o = [0u32; 4];
    for (k, c) in q.as_chunks::<4>().0.iter().enumerate() {
        o[k & 3] = u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
    }
    o
}

#[inline(always)]
fn bytes(w: [u32; 4]) -> [u8; 16] {
    let mut o = [0u8; 16];
    for (k, c) in o.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        c.copy_from_slice(&w[k & 3].to_le_bytes());
    }
    o
}

// Four rounds of SHA-1 on the state a, b, c, d (x) and e (y), the message words (with the round constant) in w.
#[inline(always)]
fn sha1_rounds(kind: u8, x: [u32; 4], y: u32, w: [u32; 4]) -> [u32; 4] {
    let [mut a, mut b, mut c, mut d] = x;
    let mut e = y;
    for k in w {
        let f = match kind {
            SHA1C => (b & c) | (!b & d),
            SHA1P => b ^ c ^ d,
            _ => (b & c) | (b & d) | (c & d),
        };
        let t = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k);
        e = d;
        d = c;
        c = b.rotate_left(30);
        b = a;
        a = t;
    }
    [a, b, c, d]
}

// Four rounds of SHA-256 on the state a..d (x) and e..h (y); returns the new (a..d, e..h).
#[inline(always)]
fn sha256_rounds(x: [u32; 4], y: [u32; 4], w: [u32; 4]) -> ([u32; 4], [u32; 4]) {
    let [mut a, mut b, mut c, mut d] = x;
    let [mut e, mut f, mut g, mut h] = y;
    for k in w {
        let t1 = h
            .wrapping_add(e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25))
            .wrapping_add((e & f) ^ (!e & g))
            .wrapping_add(k);
        let t2 = (a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22)).wrapping_add((a & b) ^ (a & c) ^ (b & c));
        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(t1);
        d = c;
        c = b;
        b = a;
        a = t1.wrapping_add(t2);
    }
    ([a, b, c, d], [e, f, g, h])
}

#[inline(always)]
fn small_sigma0(x: u32) -> u32 {
    x.rotate_right(7) ^ x.rotate_right(18) ^ (x >> 3)
}
#[inline(always)]
fn small_sigma1(x: u32) -> u32 {
    x.rotate_right(17) ^ x.rotate_right(19) ^ (x >> 10)
}

#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, _m: &mut Mem) -> Flow {
    let (d, n, m) = (vr(st, i.rd), vr(st, i.rn), vr(st, i.rm));
    let (dw, nw, mw) = (words(d), words(n), words(m));
    let out = match i.a {
        SHA1C | SHA1P | SHA1M => bytes(sha1_rounds(i.a, dw, nw[0], mw)),
        SHA1SU0 => {
            // (Vn low half : Vd high half) ^ Vd ^ Vm
            let t = [dw[2], dw[3], nw[0], nw[1]];
            bytes([t[0] ^ dw[0] ^ mw[0], t[1] ^ dw[1] ^ mw[1], t[2] ^ dw[2] ^ mw[2], t[3] ^ dw[3] ^ mw[3]])
        }
        SHA256H => bytes(sha256_rounds(dw, nw, mw).0),
        SHA256H2 => bytes(sha256_rounds(nw, dw, mw).1),
        SHA256SU1 => {
            let t = [nw[1], nw[2], nw[3], mw[0]];
            let w0 = dw[0].wrapping_add(small_sigma1(mw[2])).wrapping_add(t[0]);
            let w1 = dw[1].wrapping_add(small_sigma1(mw[3])).wrapping_add(t[1]);
            let w2 = dw[2].wrapping_add(small_sigma1(w0)).wrapping_add(t[2]);
            let w3 = dw[3].wrapping_add(small_sigma1(w1)).wrapping_add(t[3]);
            bytes([w0, w1, w2, w3])
        }
        SHA1H => bytes([nw[0].rotate_left(30), 0, 0, 0]),
        SHA1SU1 => {
            let t = [dw[0] ^ nw[1], dw[1] ^ nw[2], dw[2] ^ nw[3], dw[3]];
            bytes([t[0].rotate_left(1), t[1].rotate_left(1), t[2].rotate_left(1), t[3].rotate_left(1) ^ t[0].rotate_left(2)])
        }
        _ => {
            let t = [dw[1], dw[2], dw[3], nw[0]];
            bytes([
                dw[0].wrapping_add(small_sigma0(t[0])),
                dw[1].wrapping_add(small_sigma0(t[1])),
                dw[2].wrapping_add(small_sigma0(t[2])),
                dw[3].wrapping_add(small_sigma0(t[3])),
            ])
        }
    };
    vw(st, i.rd, out);
    Flow::Next
}
