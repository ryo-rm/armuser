// Half precision, vector and scalar two-register instructions (FEAT_FP16): FABS, FNEG, FSQRT, the FRINT family, FCVT{N,M,A,P,Z}{S,U} to a 16-bit integer,
// SCVTF and UCVTF from one, the compares with zero (FCMEQ, FCMGE, FCMGT, FCMLE, FCMLT), FRECPE, FRSQRTE and FRECPX.
// Each lane is computed by half.rs for FPCR = 0, and the lanes' flags are ORed into FPSR. FABS and FNEG only move the sign bit. A scalar form writes the low
// halfword of the register and clears the rest; a 4H vector clears the upper 64 bits.
use crate::vmem::Mem;
use crate::decode::{Insn, Op, EMPTY};
use crate::features::Feat;
use crate::half;
use crate::state::*;

pub const REPORTS: &[Feat] = &[];
pub const ENDS_BLOCK: bool = false;
pub const TOP: u32 = super::top(&[0x0e, 0x1e]);

// Insn: a = the kind below, b = the rounding mode of a conversion or FRINT (half.rs), c = 1 for a 128-bit vector, imm = 1 for the scalar forms, rn and rd.
// An unsigned conversion has its own kind, so the signedness is read from the kind.
pub(crate) const FABS: u8 = 0;
pub(crate) const FNEG: u8 = 1;
const FSQRT: u8 = 2;
const FRINT: u8 = 3;
const FRINTX: u8 = 4;
const TO_INT: u8 = 5;
const TO_UINT: u8 = 6;
const SCVTF: u8 = 7;
const UCVTF: u8 = 8;
const FRECPE: u8 = 9;
const FRSQRTE: u8 = 10;
const FRECPX: u8 = 11;
const FCMEQ: u8 = 12;
const FCMGE: u8 = 13;
const FCMGT: u8 = 14;
const FCMLE: u8 = 15;
const FCMLT: u8 = 16;

pub fn decode(w: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    let vector = (w & 0x9f7e_0c00) == 0x0e78_0800;
    let scalar = (w & 0xdf7e_0c00) == 0x5e78_0800;
    if !vector && !scalar {
        return None;
    }
    let (u, a, opcode) = ((w >> 29) & 1, (w >> 23) & 1, (w >> 12) & 31);
    let (kind, mode) = match (a, opcode, u) {
        (0, 0x18, 0) if vector => (FRINT, half::NEAREST_EVEN),
        (0, 0x18, 1) if vector => (FRINT, half::NEAREST_AWAY),
        (0, 0x19, 0) if vector => (FRINT, half::MINUS_INF),
        (0, 0x19, 1) if vector => (FRINTX, half::CURRENT),
        (0, 0x1a, _) => (if u == 0 { TO_INT } else { TO_UINT }, half::NEAREST_EVEN),
        (0, 0x1b, _) => (if u == 0 { TO_INT } else { TO_UINT }, half::MINUS_INF),
        (0, 0x1c, _) => (if u == 0 { TO_INT } else { TO_UINT }, half::NEAREST_AWAY),
        (0, 0x1d, _) => (if u == 0 { SCVTF } else { UCVTF }, 0),
        (1, 0x0c, 0) => (FCMGT, 0),
        (1, 0x0c, 1) => (FCMGE, 0),
        (1, 0x0d, 0) => (FCMEQ, 0),
        (1, 0x0d, 1) => (FCMLE, 0),
        (1, 0x0e, 0) => (FCMLT, 0),
        (1, 0x0f, 0) if vector => (FABS, 0),
        (1, 0x0f, 1) if vector => (FNEG, 0),
        (1, 0x18, 0) if vector => (FRINT, half::PLUS_INF),
        (1, 0x19, 0) if vector => (FRINT, half::TOWARD_ZERO),
        (1, 0x19, 1) if vector => (FRINT, half::CURRENT),
        (1, 0x1a, _) => (if u == 0 { TO_INT } else { TO_UINT }, half::PLUS_INF),
        (1, 0x1b, _) => (if u == 0 { TO_INT } else { TO_UINT }, half::TOWARD_ZERO),
        (1, 0x1d, 0) => (FRECPE, 0),
        (1, 0x1d, 1) => (FRSQRTE, 0),
        (1, 0x1f, 0) if scalar => (FRECPX, 0),
        (1, 0x1f, 1) if vector => (FSQRT, 0),
        _ => return None,
    };
    Some(Ok(Insn { op: Op::HALF_VEC_MISC, rd: (w & 31) as u8, rn: ((w >> 5) & 31) as u8, a: kind, b: mode, c: ((w >> 30) & 1) as u8, imm: scalar as i64, ..EMPTY }))
}

#[inline(always)]
fn mask(t: bool) -> u16 {
    if t {
        0xffff
    } else {
        0
    }
}

#[inline(always)]
fn element(kind: u8, mode: u8, x: u16, fl: &mut u32) -> u16 {
    match kind {
        FABS => x & !half::SIGN,
        FNEG => x ^ half::SIGN,
        FSQRT => half::sqrt(x, fl),
        // FRINTI is FRINT with the rounding FPCR names; it raises no inexact result
        FRINT => half::round_int(x, mode, false, fl),
        FRINTX => half::round_int(x, mode, true, fl),
        TO_INT => half::to_fixed(x, 0, mode, false, 16, fl) as u16,
        TO_UINT => half::to_fixed(x, 0, mode, true, 16, fl) as u16,
        SCVTF => half::from_fixed(x as i16 as i64 as u64, 0, false, fl),
        UCVTF => half::from_fixed(x as u64, 0, true, fl),
        FRECPE => half::recip_estimate_half(x, fl),
        FRSQRTE => half::rsqrt_estimate_half(x, fl),
        FRECPX => half::recip_exponent(x, fl),
        FCMEQ => mask(half::eq(x, 0, fl)),
        FCMGE => mask(half::ge(x, 0, fl)),
        FCMGT => mask(half::gt(x, 0, fl)),
        FCMLE => mask(half::ge(0, x, fl)),
        _ => mask(half::gt(0, x, fl)),
    }
}

#[inline(never)]
fn run(i: &Insn, st: &mut CpuState) -> Flow {
    let q = vr2(st, i.rn);
    let lanes = if i.imm != 0 { 1 } else if i.c != 0 { 8 } else { 4 };
    let (mut lo, mut hi, mut fl) = (0u64, 0u64, fp_env(st));
    for k in 0..lanes {
        let x = (if k < 4 { q.0 >> (16 * k) } else { q.1 >> (16 * (k - 4)) }) as u16;
        let r = element(i.a, i.b, x, &mut fl) as u64;
        if k < 4 {
            lo |= r << (16 * k);
        } else {
            hi |= r << (16 * (k - 4));
        }
    }
    fp_done(st, fl);
    vw2(st, i.rd, lo, hi);
    Flow::Next
}

#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, _m: &mut Mem) -> Flow {
    run(i, st)
}
