// FEAT_BF16 (BFDOT, BFMLALB, BFMLALT, BFMMLA, BFCVT, BFCVTN, BFCVTN2) and FEAT_FCMA (FCMLA, FCADD).
//
// The BFloat16 dot products and BFMMLA behave as on a CPU without FPCR.EBF (measured on hardware): the products are exact single-precision numbers, each sum rounds to odd
// (the truncated result with its lowest bit set when anything was lost, infinity on overflow), denormal operands and results read as zero, any NaN or invalid operation gives the
// default NaN, and the FPSR is neither read nor written. A pair is added first and the addend after it; BFMMLA adds the two pairs of a row one after the other.
// BFMLALB and BFMLALT are ordinary fused multiply-adds of the widened operands (fp.rs): they set the flags and take FPCR as such.
// FCMLA and FCADD use the fused multiply-add and the addition of the lane helpers; half precision takes the shared kernel of half.rs.
use crate::vmem::Mem;
use crate::decode::{Insn, Op, EMPTY};
use crate::features::Feat;
use crate::fp as fpl;
use crate::simd_int::{ldn, stn};
use crate::state::*;

pub const REPORTS: &[Feat] = &[Feat::BF16, Feat::FCMA];
pub const ENDS_BLOCK: bool = false;
pub const TOP: u32 = super::top(&[0x0e, 0x0f, 0x1e]);

// Insn: a = the kind below, rd, rn, rm = the registers (rm of a by-element form includes the M bit where the encoding has it), c = Q.
// b = the element size of FCMLA and FCADD (1 half, 2 single, 3 double), or 1 for BFMLALT and 0 for BFMLALB; imm = the rotation (0..3, FCADD 0 or 1) or the element index;
// imm2 = the index of FCMLA by element.
const BFDOT: u8 = 0;
const BFDOT_ELT: u8 = 1;
const BFMLAL: u8 = 2;
const BFMLAL_ELT: u8 = 3;
const BFMMLA: u8 = 4;
const BFCVTN: u8 = 5;
const BFCVT: u8 = 6;
const FCADD: u8 = 7;
const FCMLA: u8 = 8;
const FCMLA_ELT: u8 = 9;

pub fn decode(w: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    let q = ((w >> 30) & 1) as u8;
    let size = ((w >> 22) & 3) as u8;
    let mut i = Insn { op: Op::BF16_FCMA, rd: (w & 31) as u8, rn: ((w >> 5) & 31) as u8, rm: ((w >> 16) & 31) as u8, c: q, ..EMPTY };
    if (w & 0xbfe0fc00) == 0x2e40fc00 {
        i.a = BFDOT;
    } else if (w & 0xbfe0fc00) == 0x2ec0fc00 {
        i.a = BFMLAL;
        i.b = q;
        i.c = 1;
    } else if (w & 0xffe0fc00) == 0x6e40ec00 {
        i.a = BFMMLA;
    } else if (w & 0xbffffc00) == 0x0ea16800 {
        i.a = BFCVTN;
    } else if (w & 0xfffffc00) == 0x1e634000 {
        i.a = BFCVT;
    } else if (w & 0xbfc0f400) == 0x0f40f000 {
        i.a = BFDOT_ELT;
        i.rm = (((w >> 20) & 1) << 4 | ((w >> 16) & 15)) as u8;
        i.imm = (((w >> 11) & 1) << 1 | ((w >> 21) & 1)) as i64;
    } else if (w & 0xbfc0f400) == 0x0fc0f000 {
        i.a = BFMLAL_ELT;
        i.b = q;
        i.c = 1;
        i.rm = ((w >> 16) & 15) as u8;
        i.imm = (((w >> 11) & 1) << 2 | ((w >> 21) & 1) << 1 | ((w >> 20) & 1)) as i64;
    } else if (w & 0xbf20ec00) == 0x2e00e400 {
        if size == 0 || (size == 3 && q == 0) {
            return Some(Err("FCADD (reserved size)\0"));
        }
        i.a = FCADD;
        i.b = size;
        i.imm = ((w >> 12) & 1) as i64;
    } else if (w & 0xbf20e400) == 0x2e00c400 {
        if size == 0 || (size == 3 && q == 0) {
            return Some(Err("FCMLA (reserved size)\0"));
        }
        i.a = FCMLA;
        i.b = size;
        i.imm = ((w >> 11) & 3) as i64;
    } else if (w & 0xbf009400) == 0x2f001000 {
        let (l, h) = ((w >> 21) & 1, (w >> 11) & 1);
        i.rm = (((w >> 20) & 1) << 4 | ((w >> 16) & 15)) as u8;
        i.a = FCMLA_ELT;
        i.b = size;
        i.imm = ((w >> 13) & 3) as i64;
        match size {
            1 if q == 0 && h == 1 => return Some(Err("FCMLA by element (reserved index)\0")),
            1 => i.imm2 = (h << 1 | l) as i64,
            2 if q == 0 || l == 1 => return Some(Err("FCMLA by element (reserved size)\0")),
            2 => i.imm2 = h as i64,
            _ => return Some(Err("FCMLA by element (reserved size)\0")),
        }
    } else {
        return None;
    }
    Some(Ok(i))
}

#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, _m: &mut Mem) -> Flow {
    step(i, st)
}

#[inline(always)]
fn half(b: &[u8; 16], k: usize) -> u16 {
    ldn(b, 2 * k, 2) as u16
}
#[inline(always)]
fn single(b: &[u8; 16], k: usize) -> u32 {
    ldn(b, 4 * k, 4) as u32
}
#[inline(always)]
fn put_single(b: &mut [u8; 16], k: usize, v: u32) {
    stn(b, 4 * k, 4, v as u64)
}

#[inline(never)]
fn step(i: &Insn, st: &mut CpuState) -> Flow {
    let (n, m, d) = (vr(st, i.rn), vr(st, i.rm), vr(st, i.rd));
    let mut o = [0u8; 16];
    let mut fl = fp_env(st);
    let lanes = if i.c != 0 { 4 } else { 2 };
    let idx = (i.imm & 7) as usize;
    match i.a {
        BFDOT | BFDOT_ELT => {
            for k in 0..lanes {
                let j = if i.a == BFDOT { k } else { idx };
                put_single(&mut o, k, dotadd(single(&d, k), half(&n, 2 * k), half(&n, 2 * k + 1), half(&m, 2 * j), half(&m, 2 * j + 1)));
            }
        }
        BFMLAL | BFMLAL_ELT => {
            let sel = (i.b & 1) as usize;
            for k in 0..4 {
                let mk = if i.a == BFMLAL { 2 * k + sel } else { idx };
                let r = fpl::fma::<false>(((half(&n, 2 * k + sel) as u32) << 16) as u64, ((half(&m, mk) as u32) << 16) as u64, single(&d, k) as u64, &mut fl);
                put_single(&mut o, k, r as u32);
            }
        }
        BFMMLA => {
            for r in 0..2 {
                for c in 0..2 {
                    let acc = dotadd(single(&d, 2 * r + c), half(&n, 4 * r), half(&n, 4 * r + 1), half(&m, 4 * c), half(&m, 4 * c + 1));
                    put_single(&mut o, 2 * r + c, dotadd(acc, half(&n, 4 * r + 2), half(&n, 4 * r + 3), half(&m, 4 * c + 2), half(&m, 4 * c + 3)));
                }
            }
        }
        BFCVTN => {
            // BFCVTN writes the lower four halves and clears the upper ones; BFCVTN2 writes the upper four and keeps the lower ones.
            let base = if i.c != 0 { 4 } else { 0 };
            if i.c != 0 {
                o = d;
            }
            for k in 0..4 {
                let r = bfcvt(single(&n, k), &mut fl);
                stn(&mut o, 2 * (base + k), 2, r as u64);
            }
        }
        BFCVT => {
            stn(&mut o, 0, 2, bfcvt(single(&n, 0), &mut fl) as u64);
        }
        _ => complex(i, &n, &m, &d, &mut o, &mut fl),
    }
    fp_done(st, fl);
    vw(st, i.rd, o);
    Flow::Next
}

// ---- BFloat16 ----

const DNAN: u32 = 0x7fc0_0000;
const SIGN: u32 = 0x8000_0000;

#[inline(always)]
fn is_nan(x: u32) -> bool {
    x & 0x7fff_ffff > 0x7f80_0000
}
// A denormal single reads and rounds as a zero of its sign.
#[inline(always)]
fn flush(x: u32) -> u32 {
    if x & 0x7f80_0000 == 0 {
        x & SIGN
    } else {
        x
    }
}
// The product of two BFloat16 numbers as a single: exact, unless it overflows or falls below the smallest normal number.
#[inline(always)]
fn bf_mul(a: u16, b: u16) -> u32 {
    let (x, y) = (flush((a as u32) << 16), flush((b as u32) << 16));
    if is_nan(x) || is_nan(y) {
        return DNAN;
    }
    let r = fpl::arith::<false>(0, x as u64, y as u64, &mut 0) as u32;
    if is_nan(r) {
        return DNAN; // infinity times zero
    }
    flush(r)
}
// x + y of two singles that are zeros, infinities, NaNs or normal numbers: rounded to odd, a tiny result flushed to zero, overflow to infinity.
fn rto_add(x: u32, y: u32) -> u32 {
    if is_nan(x) || is_nan(y) {
        return DNAN;
    }
    let (xi, yi) = (x & 0x7fff_ffff == 0x7f80_0000, y & 0x7fff_ffff == 0x7f80_0000);
    if xi || yi {
        if xi && yi && (x ^ y) & SIGN != 0 {
            return DNAN;
        }
        return if xi { x } else { y };
    }
    let (xz, yz) = (x & 0x7fff_ffff == 0, y & 0x7fff_ffff == 0);
    if xz && yz {
        return if x == y { x } else { 0 };
    }
    if xz {
        return y;
    }
    if yz {
        return x;
    }
    let (big, small) = if x & 0x7fff_ffff >= y & 0x7fff_ffff { (x, y) } else { (y, x) };
    let mant = |v: u32| ((v & 0x7f_ffff) | 0x80_0000) as u128;
    let (eb, es) = (((big >> 23) & 255) as i32, ((small >> 23) & 255) as i32);
    // The larger operand sits at bits 64.., the smaller one is shifted down to it with what falls off kept as a sticky bit 0.
    let a = mant(big) << 64;
    let t = mant(small) << 64;
    let dist = (eb - es) as u32;
    let b = if dist >= 90 {
        1
    } else {
        let s = t.wrapping_shr(dist);
        s | (s.wrapping_shl(dist) != t) as u128
    };
    let r = if (big ^ small) & SIGN == 0 { a + b } else { a - b };
    if r == 0 {
        return 0;
    }
    let len = 128 - r.leading_zeros() as i32;
    let shift = (len - 24) as u32;
    let lost = r & (1u128 << shift).wrapping_sub(1) != 0;
    let q = (r >> shift) as u32 | lost as u32;
    let biased = eb + len - 88;
    let sign = big & SIGN;
    if biased >= 255 {
        sign | 0x7f80_0000
    } else if biased <= 0 {
        sign
    } else {
        sign | ((biased as u32) << 23) | (q & 0x7f_ffff)
    }
}
// addend + (n0 * m0 + n1 * m1)
fn dotadd(addend: u32, n0: u16, n1: u16, m0: u16, m1: u16) -> u32 {
    rto_add(flush(addend), rto_add(bf_mul(n0, m0), bf_mul(n1, m1)))
}
// A single to BFloat16, with the flags of a conversion: a signaling NaN is Invalid Operation, a NaN keeps the top of its payload. Unlike the dot products,
// the conversion takes FPCR as the other conversions do (measured on hardware): it rounds as RMode says, FZ reads a denormal single as zero (IDC) and DN gives
// the default NaN. The magnitudes of both formats order as their bits do, so the rounding is one step on the upper half of the single.
fn bfcvt(x: u32, fl: &mut u32) -> u16 {
    let x = fpl::fz::<false>(x as u64, fl) as u32;
    if is_nan(x) {
        if x & 0x0040_0000 == 0 {
            *fl |= FPSR_IOC;
        }
        return if *fl & FPCR_DN != 0 { 0x7fc0 } else { (x >> 16) as u16 | 0x0040 };
    }
    let neg = x & SIGN != 0;
    let sign = (x >> 16) as u16 & 0x8000;
    let mag = x & 0x7fff_ffff;
    if mag == 0x7f80_0000 {
        return sign | 0x7f80;
    }
    let (kept, guard, rest) = (mag >> 16, mag & 0x8000 != 0, mag & 0x7fff != 0);
    let r = kept + fpl::rounds_up(fpl::rmode(*fl), neg, kept & 1 != 0, guard, rest) as u32;
    if guard || rest {
        *fl |= if mag < 0x0080_0000 { FPSR_IXC | FPSR_UFC } else { FPSR_IXC };
    }
    if r >= 0x7f80 {
        *fl |= FPSR_OFC | FPSR_IXC;
        return sign | if fpl::overflows_to_inf(fpl::rmode(*fl), neg) { 0x7f80 } else { 0x7f7f };
    }
    sign | r as u16
}

// ---- FCMLA and FCADD ----

// The lane k of 16, 32 or 64 bits (size 1, 2, 3).
#[inline(always)]
fn lane(b: &[u8; 16], size: u8, k: usize) -> u64 {
    let w = 1usize << (size & 3);
    ldn(b, w * k, w)
}
#[inline(always)]
fn put_lane(b: &mut [u8; 16], size: u8, k: usize, v: u64) {
    let w = 1usize << (size & 3);
    stn(b, w * k, w, v)
}
#[inline(always)]
fn negate(size: u8, x: u64) -> u64 {
    x ^ (1u64 << ((8u32 << (size & 3)) - 1))
}
// n * m + a, fused
#[inline(always)]
fn fma(size: u8, n: u64, m: u64, a: u64, fl: &mut u32) -> u64 {
    match size {
        1 => crate::half::mul_add(a as u16, n as u16, m as u16, fl) as u64,
        2 => fpl::fma::<false>(n, m, a, fl),
        _ => fpl::fma::<true>(n, m, a, fl),
    }
}
#[inline(always)]
fn add(size: u8, a: u64, b: u64, fl: &mut u32) -> u64 {
    match size {
        1 => crate::half::mul_add(a as u16, 0x3c00, b as u16, fl) as u64,
        2 => fpl::arith::<false>(2, a, b, fl),
        _ => fpl::arith::<true>(2, a, b, fl),
    }
}

fn complex(i: &Insn, n: &[u8; 16], m: &[u8; 16], d: &[u8; 16], o: &mut [u8; 16], fl: &mut u32) {
    let size = i.b;
    let bytes = if i.c != 0 { 16 } else { 8 };
    let pairs = bytes >> (size & 3) >> 1;
    for e in 0..pairs {
        let (nr, ni) = (lane(n, size, 2 * e), lane(n, size, 2 * e + 1));
        let (mr, mi) = if i.a == FCMLA_ELT {
            let j = (i.imm2 & 3) as usize;
            (lane(m, size, 2 * j), lane(m, size, 2 * j + 1))
        } else {
            (lane(m, size, 2 * e), lane(m, size, 2 * e + 1))
        };
        let (re, im) = if i.a == FCADD {
            if i.imm == 0 {
                (add(size, nr, negate(size, mi), fl), add(size, ni, mr, fl))
            } else {
                (add(size, nr, mi, fl), add(size, ni, negate(size, mr), fl))
            }
        } else {
            let (dr, di) = (lane(d, size, 2 * e), lane(d, size, 2 * e + 1));
            // The real part takes (x1 * x2), the imaginary part (x3 * x4), each accumulated into the destination.
            let (x1, x2, x3, x4) = match i.imm & 3 {
                0 => (nr, mr, nr, mi),
                1 => (ni, negate(size, mi), ni, mr),
                2 => (nr, negate(size, mr), nr, negate(size, mi)),
                _ => (ni, mi, ni, negate(size, mr)),
            };
            (fma(size, x1, x2, dr, fl), fma(size, x3, x4, di, fl))
        };
        put_lane(o, size, 2 * e, re);
        put_lane(o, size, 2 * e + 1, im);
    }
}
