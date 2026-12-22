// FP maximum and minimum: FMAX, FMIN, FMAXNM and FMINNM as scalar (single and double), vector, vector pairwise, scalar pairwise and across-lanes (FMAXV, FMINV,
// FMAXNMV, FMINNMV) instructions.
// None of them rounds, so the flags are IOC, from a signalling NaN, and IDC, from a denormal operand that FPCR.FZ reads as a zero (the result is then that zero).
// The result is picked on the bits, never by the host: a NaN operand wins by the Arm priority
// (signalling before quiet, in operand order) and is quieted; FMAXNM and FMINNM first replace a quiet NaN that meets a number by the identity of the operation
// (-infinity for the maximum, +infinity for the minimum), so the number wins; zeros of both signs compare equal, and the maximum takes the positive one, the minimum the negative.
use crate::vmem::Mem;
use crate::decode::{Insn, Op, EMPTY};
use crate::features::Feat;
use crate::fp::*;
use crate::state::*;

pub const REPORTS: &[Feat] = &[];
pub const ENDS_BLOCK: bool = false;
pub const TOP: u32 = super::top(&[0x0e, 0x1e]);

// Insn: a = 1 for double, b = bit 0 minimum, bit 1 NM variant, c = the form below, imm = number of lanes of a vector form, rd, rn, rm.
const SCALAR: u8 = 0;
pub(crate) const VECTOR: u8 = 1;
const PAIRWISE: u8 = 2;
const SCALAR_PAIRWISE: u8 = 3;
const ACROSS: u8 = 4;

pub fn decode(w: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    let mut i = Insn { rd: (w & 31) as u8, rn: ((w >> 5) & 31) as u8, rm: ((w >> 16) & 31) as u8, op: Op::FP_MINMAX, ..EMPTY };
    let min = ((w >> 23) & 1) as u8;
    let sz = ((w >> 22) & 1) as u8;
    let q = (w >> 30) & 1;
    if (w & 0xff20_0c00) == 0x1e20_0800 {
        // Scalar: type 0 single, 1 double (3 is half precision, not here). Opcodes 4..7: FMAX, FMIN, FMAXNM, FMINNM.
        let opcode = (w >> 12) & 15;
        if (4..8).contains(&opcode) && (w >> 22) & 3 < 2 {
            i.a = ((w >> 22) & 1) as u8;
            i.b = ((opcode & 1) | ((opcode >> 1) & 1) << 1) as u8;
            i.c = SCALAR;
            return Some(Ok(i));
        }
        return None;
    }
    if (w & 0x9f20_0400) == 0x0e20_0400 {
        // Vector, three registers of the same type: FMAXNM 11000, FMAX 11110, with U = 1 pairwise.
        let opcode = (w >> 11) & 31;
        if opcode != 0x18 && opcode != 0x1e {
            return None;
        }
        if q == 0 && sz == 1 {
            return Some(Err("FMAX/FMIN vector (64-bit lanes in a 64-bit vector: reserved)\0"));
        }
        i.a = sz;
        i.b = min | if opcode == 0x18 { 2 } else { 0 };
        i.c = if (w >> 29) & 1 != 0 { PAIRWISE } else { VECTOR };
        i.imm = if sz == 1 { 2 } else { 2 + 2 * q as i64 };
        return Some(Ok(i));
    }
    if (w & 0xbf3e_0c00) == 0x2e30_0800 {
        // Across lanes, and bits 16:12 = 01100 FMAXNMV, 01111 FMAXV.
        let opcode = (w >> 12) & 31;
        if opcode != 0x0c && opcode != 0x0f {
            return None;
        }
        if q == 0 || sz == 1 {
            return Some(Err("FMAXV/FMINV (only the four singles of a 128-bit vector: reserved)\0"));
        }
        i.b = min | if opcode == 0x0c { 2 } else { 0 };
        i.c = ACROSS;
        i.imm = 4;
        return Some(Ok(i));
    }
    if (w & 0xff3e_0c00) == 0x7e30_0800 {
        // Scalar pairwise.
        let opcode = (w >> 12) & 31;
        if opcode != 0x0c && opcode != 0x0f {
            return None;
        }
        i.a = sz;
        i.b = min | if opcode == 0x0c { 2 } else { 0 };
        i.c = SCALAR_PAIRWISE;
        i.imm = 2;
        return Some(Ok(i));
    }
    None
}

// FPMax, FPMin, FPMaxNum, FPMinNum on the bits of one lane.
#[inline(always)]
pub(crate) fn pick<const D: bool>(kind: u8, a: u64, b: u64, fl: &mut u32) -> u64 {
    let min = kind & 1 != 0;
    let (a, b) = (fz::<D>(a, fl), fz::<D>(b, fl));
    let (mut x, mut y) = (a, b);
    if kind & 2 != 0 {
        let (qa, qb) = (isnan::<D>(a) && !issnan::<D>(a), isnan::<D>(b) && !issnan::<D>(b));
        let identity = expm::<D>() | if min { 0 } else { sign::<D>() };
        if qa && !isnan::<D>(b) {
            x = identity;
        } else if qb && !isnan::<D>(a) {
            y = identity;
        }
    }
    if let Some(n) = nans::<D>(&[x, y], fl) {
        return n;
    }
    let c = cmp::<D>(x, y);
    let (less, equal) = (c < 0, c == 0);
    if equal {
        // Equal values differ only in the sign of a zero: the positive one is the larger.
        let x_negative = x & sign::<D>() != 0;
        return if x_negative == min { x } else { y };
    }
    if less != min {
        y
    } else {
        x
    }
}

#[inline(always)]
fn lanes<const D: bool>(v: (u64, u64)) -> [u64; 4] {
    if D {
        [v.0, v.1, 0, 0]
    } else {
        [v.0 & M32, v.0 >> 32, v.1 & M32, v.1 >> 32]
    }
}
#[inline(always)]
fn pack<const D: bool>(l: [u64; 4]) -> (u64, u64) {
    if D {
        (l[0], l[1])
    } else {
        (l[0] | l[1] << 32, l[2] | l[3] << 32)
    }
}

#[inline(never)]
fn run<const D: bool>(i: &Insn, st: &mut CpuState) -> Flow {
    let kind = i.b;
    let n = (i.imm & 7) as usize;
    let mut fl = fp_env(st);
    let x = lanes::<D>(vr2(st, i.rn));
    let y = lanes::<D>(vr2(st, i.rm));
    let mut out = [0u64; 4];
    match i.c {
        SCALAR => out[0] = pick::<D>(kind, x[0], y[0], &mut fl),
        VECTOR => {
            for k in 0..4 {
                if k < n {
                    out[k] = pick::<D>(kind, x[k], y[k], &mut fl);
                }
            }
        }
        PAIRWISE => {
            // The pairs run over Vn then Vm as one sequence of 2n lanes.
            let mut cat = [0u64; 8];
            for k in 0..4 {
                if k < n {
                    cat[k] = x[k];
                    cat[(n + k) & 7] = y[k];
                }
            }
            for k in 0..4 {
                if k < n {
                    out[k] = pick::<D>(kind, cat[(2 * k) & 7], cat[(2 * k + 1) & 7], &mut fl);
                }
            }
        }
        SCALAR_PAIRWISE => out[0] = pick::<D>(kind, x[0], x[1], &mut fl),
        _ => {
            // The reduction halves the vector: (e0, e1) and (e2, e3), then the two results.
            let (lo, hi) = (pick::<D>(kind, x[0], x[1], &mut fl), pick::<D>(kind, x[2], x[3], &mut fl));
            out[0] = pick::<D>(kind, lo, hi, &mut fl);
        }
    }
    fp_done(st, fl);
    let (lo, hi) = pack::<D>(out);
    vw2(st, i.rd, lo, hi);
    Flow::Next
}

#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, _m: &mut Mem) -> Flow {
    if i.a != 0 {
        run::<true>(i, st)
    } else {
        run::<false>(i, st)
    }
}
