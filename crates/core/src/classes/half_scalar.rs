// Half precision, scalar: FADD, FSUB, FMUL, FDIV, FNMUL, FMAX, FMIN, FMAXNM, FMINNM, FSQRT, FMADD, FMSUB, FNMADD, FNMSUB, FABS, FNEG, FMOV (register and immediate),
// FCMP, FCMPE, FCCMP, FCCMPE, FCSEL, the FRINT family, and FCVT between half and single or double (the two directions to a half are base instructions that the
// single and double decoder leaves to this class).
// The arithmetic is half.rs: exact integers rounded once, for FPCR = 0. FABS, FNEG, FMOV and FCSEL move bits and raise nothing. Every result is written to the low
// bits of the register and clears the rest.
use crate::vmem::Mem;
use crate::decode::{Insn, Op, EMPTY};
use crate::features::Feat;
use crate::half;
use crate::state::*;

pub const REPORTS: &[Feat] = &[Feat::FP16]; // with half_convert, half_vec_misc and half_vec_arith: every half-precision form
pub const ENDS_BLOCK: bool = false;
pub const TOP: u32 = super::top(&[0x1e, 0x1f]);

// Insn: b = the group below, a = the instruction inside the group, rd, rn, rm, ra.
// ONE: a = the opcode field (0 FMOV, 1 FABS, 2 FNEG, 3 FSQRT, 4 FCVT to single, 5 FCVT to double, 8 to 15 the FRINT family), or FROM_SINGLE, FROM_DOUBLE.
// TWO: a = the opcode field (0 FMUL, 1 FDIV, 2 FADD, 3 FSUB, 4 FMAX, 5 FMIN, 6 FMAXNM, 7 FMINNM, 8 FNMUL).
// THREE: a = 0 FMADD, 1 FMSUB, 2 FNMADD, 3 FNMSUB.
// COMPARE: a = bit 0 compare with zero, bit 1 FCMPE. CCOMPARE: a = the condition, c = the flags when it fails, imm = FCCMPE. SELECT: a = the condition.
// IMMEDIATE: imm = the bits of the constant.
pub(crate) const ONE: u8 = 0;
pub(crate) const TWO: u8 = 1;
const THREE: u8 = 2;
const COMPARE: u8 = 3;
const CCOMPARE: u8 = 4;
pub(crate) const SELECT: u8 = 5;
pub(crate) const IMMEDIATE: u8 = 6;
const FROM_SINGLE: u8 = 16;
const FROM_DOUBLE: u8 = 17;

pub fn decode(w: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    let mut i = Insn { op: Op::HALF_SCALAR, rd: (w & 31) as u8, rn: ((w >> 5) & 31) as u8, rm: ((w >> 16) & 31) as u8, ra: ((w >> 10) & 31) as u8, ..EMPTY };
    let ftype = (w >> 22) & 3;
    if (w & 0xff3f_fc00) == 0x1e23_c000 && ftype < 2 {
        // FCVT Hd, Sn and FCVT Hd, Dn
        i.a = if ftype == 0 { FROM_SINGLE } else { FROM_DOUBLE };
        return Some(Ok(i));
    }
    if ftype != 3 {
        return None;
    }
    if (w & 0xff00_0000) == 0x1f00_0000 {
        i.b = THREE;
        i.a = (((w >> 21) & 1) << 1 | ((w >> 15) & 1)) as u8;
        return Some(Ok(i));
    }
    if (w & 0xff20_0000) != 0x1e20_0000 {
        return None;
    }
    if (w & 0x7c00) == 0x4000 {
        let opcode = (w >> 15) & 63;
        return match opcode {
            0..=5 | 8..=12 | 14 | 15 => {
                i.a = opcode as u8;
                Some(Ok(i))
            }
            _ => None,
        };
    }
    if (w & 0xfc07) == 0x2000 {
        i.b = COMPARE;
        i.a = ((w >> 3) & 3) as u8;
        return Some(Ok(i));
    }
    if (w & 0x1fe0) == 0x1000 {
        // The 8-bit constant: sign, three exponent bits (the first inverted and repeated), four fraction bits.
        let imm8 = (w >> 13) & 0xff;
        let b6 = (imm8 >> 6) & 1;
        i.b = IMMEDIATE;
        i.imm = (((imm8 >> 7) << 15) | ((b6 ^ 1) << 14) | ((b6 * 3) << 12) | ((imm8 & 0x3f) << 6)) as i64;
        return Some(Ok(i));
    }
    match (w >> 10) & 3 {
        1 => {
            i.b = CCOMPARE;
            i.a = ((w >> 12) & 15) as u8;
            i.c = (w & 15) as u8;
            i.imm = ((w >> 4) & 1) as i64;
            Some(Ok(i))
        }
        2 => {
            let opcode = (w >> 12) & 15;
            if opcode > 8 {
                return None;
            }
            i.b = TWO;
            i.a = opcode as u8;
            Some(Ok(i))
        }
        3 => {
            i.b = SELECT;
            i.a = ((w >> 12) & 15) as u8;
            Some(Ok(i))
        }
        _ => None,
    }
}

#[inline(always)]
fn h(st: &CpuState, n: u8) -> u16 {
    vr2(st, n).0 as u16
}

fn one(kind: u8, st: &CpuState, n: u8, fl: &mut u32) -> u64 {
    let x = h(st, n);
    let r = match kind {
        0 => x,
        1 => x & !half::SIGN,
        2 => x ^ half::SIGN,
        3 => half::sqrt(x, fl),
        4 => return half::to_single(x, fl) as u64,
        5 => return half::to_double(x, fl),
        FROM_SINGLE => half::from_single(vr2(st, n).0 as u32, fl),
        FROM_DOUBLE => half::from_double(vr2(st, n).0, fl),
        8 => half::round_int(x, half::NEAREST_EVEN, false, fl),
        9 => half::round_int(x, half::PLUS_INF, false, fl),
        10 => half::round_int(x, half::MINUS_INF, false, fl),
        11 => half::round_int(x, half::TOWARD_ZERO, false, fl),
        12 => half::round_int(x, half::NEAREST_AWAY, false, fl),
        // FRINTX reports an inexact result, FRINTI does not; both round as FPCR says
        14 => half::round_int(x, half::CURRENT, true, fl),
        _ => half::round_int(x, half::CURRENT, false, fl),
    };
    r as u64
}

fn two(kind: u8, x: u16, y: u16, fl: &mut u32) -> u16 {
    match kind {
        0 => half::mul(x, y, fl),
        1 => half::div(x, y, fl),
        2 => half::add(x, y, fl),
        3 => half::sub(x, y, fl),
        4..=7 => half::max_min(kind - 4, x, y, fl),
        _ => half::mul(x, y, fl) ^ half::SIGN,
    }
}

#[inline(never)]
fn run(i: &Insn, st: &mut CpuState) -> Flow {
    let mut fl = fp_env(st);
    let r = match i.b {
        ONE => one(i.a, st, i.rn, &mut fl),
        TWO => two(i.a, h(st, i.rn), h(st, i.rm), &mut fl) as u64,
        THREE => {
            let (mut n, m, mut a) = (h(st, i.rn), h(st, i.rm), h(st, i.ra));
            if i.a == 1 || i.a == 2 {
                n ^= half::SIGN;
            }
            if i.a >= 2 {
                a ^= half::SIGN;
            }
            half::mul_add(a, n, m, &mut fl) as u64
        }
        COMPARE | CCOMPARE => {
            let flags = if i.b == CCOMPARE && !cond_holds(st.pstate, i.a) {
                (i.c as u32) << 28
            } else if i.b == CCOMPARE {
                half::compare(h(st, i.rn), h(st, i.rm), i.imm != 0, &mut fl)
            } else {
                half::compare(h(st, i.rn), if i.a & 1 != 0 { 0 } else { h(st, i.rm) }, i.a & 2 != 0, &mut fl)
            };
            set_nzcv(st, flags);
            fp_done(st, fl);
            return Flow::Next;
        }
        SELECT => h(st, if cond_holds(st.pstate, i.a) { i.rn } else { i.rm }) as u64,
        _ => i.imm as u64,
    };
    fp_done(st, fl);
    vw2(st, i.rd, r, 0);
    Flow::Next
}

#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, _m: &mut Mem) -> Flow {
    run(i, st)
}
