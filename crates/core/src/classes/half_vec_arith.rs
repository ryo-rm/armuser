// Half-precision vector arithmetic (FEAT_FP16): the three-register forms (vector and scalar) with FADD, FSUB, FMUL, FDIV, FABD, FMULX, FMLA, FMLS, FMAX, FMIN, FMAXNM, FMINNM,
// FRECPS, FRSQRTS, the compares and the pairwise forms; FADDP, FMAXP, FMINP, FMAXNMP and FMINNMP on one pair; FMAXV, FMINV, FMAXNMV and FMINNMV across the lanes;
// FMLA, FMLS, FMUL and FMULX by element; FMOV of a vector constant. And FEAT_FHM: FMLAL, FMLSL, FMLAL2 and FMLSL2, which widen halves to single precision, by vector and by element.
// The arithmetic of a lane is half.rs, for FPCR = 0. A scalar result and a 64-bit vector clear the rest of the register.
use crate::vmem::Mem;
use crate::decode::{Insn, Op, EMPTY};
use crate::features::Feat;
use crate::fp;
use crate::half;
use crate::simd::{lane32, put32};
use crate::simd_int::{ldn, stn};
use crate::state::*;

pub const REPORTS: &[Feat] = &[Feat::FHM];
pub const ENDS_BLOCK: bool = false;
pub const TOP: u32 = super::top(&[0x0e, 0x0f, 0x1e, 0x1f]);

// Insn: b = the form below, a = the operation, c = 1 for a 128-bit vector, imm = the element of a by-element form, imm2 = 1 for FMLAL2 and FMLSL2.
// The operation of the forms with halves in every lane is U:a:opcode of the encoding (bit 4 = U, bit 3 = the bit that selects the minimum or the subtraction), which is
// also the operation of the pairwise, across-lane and by-element forms that share it. For FMLAL and FMLSL a = 0 or 1.
pub(crate) const VECTOR: u8 = 0; // Vd = op(Vn, Vm), or of the pairs of Vn:Vm
const SCALAR: u8 = 1; // one lane
const ELEM: u8 = 2; // Vd = op(Vn, Vm[imm])
const SCALAR_ELEM: u8 = 3;
pub(crate) const PAIR: u8 = 4; // scalar form: Vn[0] op Vn[1]
const ACROSS: u8 = 5; // Vd = the reduction of Vn
pub(crate) const IMMEDIATE: u8 = 6; // imm = the constant
const LONG: u8 = 7; // FMLAL family
const LONG_ELEM: u8 = 8;

const FMAXNM: u8 = 0;
const FMLA: u8 = 1;
pub(crate) const FADD: u8 = 2;
const FMULX: u8 = 3;
const FCMEQ: u8 = 4;
const FMAX: u8 = 6;
const FRECPS: u8 = 7;
const FMINNM: u8 = 8;
const FMLS: u8 = 9;
pub(crate) const FSUB: u8 = 10;
const FMIN: u8 = 14;
const FRSQRTS: u8 = 15;
const FMAXNMP: u8 = 16;
pub(crate) const FADDP: u8 = 18;
const FMUL: u8 = 19;
const FCMGE: u8 = 20;
const FACGE: u8 = 21;
const FMAXP: u8 = 22;
const FDIV: u8 = 23;
const FMINNMP: u8 = 24;
const FABD: u8 = 26;
const FCMGT: u8 = 28;
const FACGT: u8 = 29;
const FMINP: u8 = 30;

fn is_pairwise(kind: u8) -> bool {
    matches!(kind, FMAXNMP | FADDP | FMAXP | FMINNMP | FMINP)
}

pub fn decode(w: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    let mut i = Insn { op: Op::HALF_VEC_ARITH, rd: (w & 31) as u8, rn: ((w >> 5) & 31) as u8, rm: ((w >> 16) & 31) as u8, c: ((w >> 30) & 1) as u8, ..EMPTY };
    let (u, a) = ((w >> 29) & 1, (w >> 23) & 1);
    let (vector, scalar) = ((w & 0x9f60_c400) == 0x0e40_0400, (w & 0xdf60_c400) == 0x5e40_0400);
    if vector || scalar {
        let kind = ((u << 4) | (a << 3) | ((w >> 11) & 7)) as u8;
        let ok = if scalar {
            matches!(kind, FMULX | FCMEQ | FRECPS | FRSQRTS | FCMGE | FACGE | FABD | FCMGT | FACGT)
        } else {
            matches!(kind, FMAXNM | FMLA | FADD | FMULX | FCMEQ | FMAX | FRECPS | FMINNM | FMLS | FSUB | FMIN | FRSQRTS)
                || matches!(kind, FMAXNMP | FADDP | FMUL | FCMGE | FACGE | FMAXP | FDIV | FMINNMP | FABD | FCMGT | FACGT | FMINP)
        };
        if !ok {
            return None;
        }
        i.a = kind;
        i.b = if scalar { SCALAR } else { VECTOR };
        if scalar {
            i.c = 0;
        }
        return Some(Ok(i));
    }
    let (vector, scalar) = ((w & 0x9fc0_0400) == 0x0f00_0000, (w & 0xdfc0_0400) == 0x5f00_0000);
    if vector || scalar {
        i.a = match (u, (w >> 12) & 15) {
            (0, 1) => FMLA,
            (0, 5) => FMLS,
            (0, 9) => FMUL,
            (1, 9) => FMULX,
            _ => return None,
        };
        let (h, l, m) = ((w >> 11) & 1, (w >> 21) & 1, (w >> 20) & 1);
        i.rm = ((w >> 16) & 15) as u8;
        i.imm = ((h << 2) | (l << 1) | m) as i64;
        i.b = if scalar { SCALAR_ELEM } else { ELEM };
        if scalar {
            i.c = 0;
        }
        return Some(Ok(i));
    }
    if (w & 0xbf7e_0c00) == 0x0e30_0800 {
        // across lanes: FMAXNMV and FMINNMV (opcode 01100), FMAXV and FMINV (01111); the bit 23 selects the minimum
        i.a = match ((w >> 12) & 31, a) {
            (12, 0) => FMAXNM,
            (12, _) => FMINNM,
            (15, 0) => FMAX,
            (15, _) => FMIN,
            _ => return None,
        };
        i.b = ACROSS;
        return Some(Ok(i));
    }
    if (w & 0xff7e_0c00) == 0x5e30_0800 {
        i.a = match ((w >> 12) & 31, a) {
            (12, 0) => FMAXNMP,
            (12, _) => FMINNMP,
            (13, 0) => FADDP,
            (15, 0) => FMAXP,
            (15, _) => FMINP,
            _ => return None,
        };
        i.b = PAIR;
        i.c = 0;
        return Some(Ok(i));
    }
    if (w & 0xbff8_fc00) == 0x0f00_fc00 {
        // FMOV: the 8-bit constant is a sign, three exponent bits (the first inverted and then repeated) and four fraction bits
        let imm8 = (((w >> 16) & 7) << 5) | ((w >> 5) & 31);
        let b6 = (imm8 >> 6) & 1;
        i.b = IMMEDIATE;
        i.imm = (((imm8 >> 7) << 15) | ((b6 ^ 1) << 14) | ((b6 * 3) << 12) | ((imm8 & 0x3f) << 6)) as i64;
        return Some(Ok(i));
    }
    if (w & 0xbf60_fc00) == 0x0e20_ec00 || (w & 0xbf60_fc00) == 0x2e20_cc00 {
        i.b = LONG;
        i.a = a as u8;
        i.imm2 = u as i64;
        return Some(Ok(i));
    }
    if (w & 0xbfc0_f400) == 0x0f80_0000 || (w & 0xbfc0_f400) == 0x0f80_4000 || (w & 0xbfc0_f400) == 0x2f80_8000 || (w & 0xbfc0_f400) == 0x2f80_c000 {
        i.b = LONG_ELEM;
        i.a = ((w >> 14) & 1) as u8;
        i.imm2 = u as i64;
        i.rm = ((w >> 16) & 15) as u8;
        i.imm = ((((w >> 11) & 1) << 2) | (((w >> 21) & 1) << 1) | ((w >> 20) & 1)) as i64;
        return Some(Ok(i));
    }
    None
}

// One lane. x = Vn, y = Vm or its element, acc = Vd (the accumulator of FMLA and FMLS).
#[inline(always)]
fn lane(kind: u8, x: u16, y: u16, acc: u16, fl: &mut u32) -> u16 {
    let t = |b: bool| if b { 0xffffu16 } else { 0 };
    match kind {
        FMAXNM | FMAXNMP => half::max_min(2, x, y, fl),
        FMINNM | FMINNMP => half::max_min(3, x, y, fl),
        FMAX | FMAXP => half::max_min(0, x, y, fl),
        FMIN | FMINP => half::max_min(1, x, y, fl),
        FMLA => half::mul_add(acc, x, y, fl),
        FMLS => half::mul_add(acc, x ^ half::SIGN, y, fl),
        FADD | FADDP => half::add(x, y, fl),
        FSUB => half::sub(x, y, fl),
        FMUL => half::mul(x, y, fl),
        FMULX => half::mulx(x, y, fl),
        FDIV => half::div(x, y, fl),
        FABD => half::sub(x, y, fl) & !half::SIGN,
        FRECPS => half::recip_step(x, y, fl),
        FRSQRTS => half::rsqrt_step(x, y, fl),
        FCMEQ => t(half::eq(x, y, fl)),
        FCMGE => t(half::ge(x, y, fl)),
        FCMGT => t(half::gt(x, y, fl)),
        FACGE => t(half::ge(x & !half::SIGN, y & !half::SIGN, fl)),
        _ => t(half::gt(x & !half::SIGN, y & !half::SIGN, fl)),
    }
}

#[inline(always)]
fn hl(b: &[u8; 16], k: usize) -> u16 {
    ldn(b, 2 * k, 2) as u16
}
#[inline(always)]
fn put_h(b: &mut [u8; 16], k: usize, v: u16) {
    stn(b, 2 * k, 2, v as u64)
}

// The single-precision NaN of a NaN operand: the half widened (its payload shifted up), or the single itself, quieted.
fn quiet_single(x: u32) -> u32 {
    x | 0x0040_0000
}
fn widen_nan(h: u16) -> u32 {
    quiet_single(((h as u32 & 0x8000) << 16) | 0x7f80_0000 | ((h as u32 & 0x3ff) << 13))
}

// acc + x * y in single precision with one rounding, x and y halves (widened exactly). A NaN operand is chosen in the order acc, x, y: the first signalling one, else the first quiet one.
#[inline(never)]
fn fma_long(acc: u32, x: u16, y: u16, fl: &mut u32) -> u32 {
    // Measured on hardware: the halves take FPCR.FZ16 (no IDC) and never AHP, the single takes FPCR.FZ (IDC, also beside a NaN operand).
    let (acc, x, y) = (fp::fz::<false>(acc as u64, fl) as u32, half::fz(x, fl), half::fz(y, fl));
    let snan_s = |s: u32| (s & 0x7fff_ffff) > 0x7f80_0000 && s & 0x0040_0000 == 0;
    let nan_s = |s: u32| (s & 0x7fff_ffff) > 0x7f80_0000;
    // A quiet NaN addend does not hide an invalid product: infinity times zero gives the default NaN.
    let invalid = (half::is_inf(x) && half::is_zero(y)) || (half::is_zero(x) && half::is_inf(y));
    if nan_s(acc) && !snan_s(acc) && invalid {
        *fl |= FPSR_IOC;
        return 0x7fc0_0000;
    }
    let (sa, sx, sy) = (snan_s(acc), half::is_snan(x), half::is_snan(y));
    let (na, nx, ny) = (nan_s(acc), half::is_nan(x), half::is_nan(y));
    if na || nx || ny {
        if sa || sx || sy {
            *fl |= FPSR_IOC;
        }
        let pick = if sa {
            0
        } else if sx {
            1
        } else if sy {
            2
        } else if na {
            0
        } else if nx {
            1
        } else {
            2
        };
        if *fl & FPCR_DN != 0 {
            return 0x7fc0_0000;
        }
        return match pick {
            0 => quiet_single(acc),
            1 => widen_nan(x),
            _ => widen_nan(y),
        };
    }
    let mut none = 0u32;
    let (a, b) = (half::to_single(x, &mut none) as u64, half::to_single(y, &mut none) as u64);
    fp::madd::<false>(0, a, b, acc as u64, fl) as u32
}

#[inline(never)]
fn run(i: &Insn, st: &mut CpuState) {
    let (n, m, d) = (vr(st, i.rn), vr(st, i.rm), vr(st, i.rd));
    let (mut fl, mut o) = (fp_env(st), [0u8; 16]);
    let all = if i.c != 0 { 8usize } else { 4 };
    match i.b {
        VECTOR if is_pairwise(i.a) => {
            // the pairs of Vn fill the low half of the result, those of Vm the high half
            for k in 0..all {
                let (src, e) = if k < all / 2 { (&n, k) } else { (&m, k - all / 2) };
                put_h(&mut o, k, lane(i.a, hl(src, 2 * e), hl(src, 2 * e + 1), 0, &mut fl));
            }
        }
        VECTOR => {
            for k in 0..all {
                put_h(&mut o, k, lane(i.a, hl(&n, k), hl(&m, k), hl(&d, k), &mut fl));
            }
        }
        SCALAR => put_h(&mut o, 0, lane(i.a, hl(&n, 0), hl(&m, 0), 0, &mut fl)),
        ELEM => {
            let y = hl(&m, i.imm as usize & 7);
            for k in 0..all {
                put_h(&mut o, k, lane(i.a, hl(&n, k), y, hl(&d, k), &mut fl));
            }
        }
        SCALAR_ELEM => put_h(&mut o, 0, lane(i.a, hl(&n, 0), hl(&m, i.imm as usize & 7), hl(&d, 0), &mut fl)),
        PAIR => put_h(&mut o, 0, lane(i.a, hl(&n, 0), hl(&n, 1), 0, &mut fl)),
        ACROSS => {
            // the reduction halves the vector by combining neighbours, as the architecture's tree does
            let mut v = [0u16; 8];
            for k in 0..all {
                v[k & 7] = hl(&n, k);
            }
            let mut len = all;
            while len > 1 {
                for k in 0..len / 2 {
                    v[k & 7] = lane(i.a, v[(2 * k) & 7], v[(2 * k + 1) & 7], 0, &mut fl);
                }
                len /= 2;
            }
            put_h(&mut o, 0, v[0]);
        }
        IMMEDIATE => {
            for k in 0..all {
                put_h(&mut o, k, i.imm as u16);
            }
        }
        _ => {
            // FMLAL, FMLSL, FMLAL2, FMLSL2: each single of Vd takes one half of Vn and one of Vm (or Vm[imm]); the "2" forms read the upper halves
            let (lanes, part) = (if i.c != 0 { 4usize } else { 2 }, if i.imm2 != 0 { if i.c != 0 { 4usize } else { 2 } } else { 0 });
            for k in 0..lanes {
                let x = hl(&n, part + k) ^ if i.a != 0 { half::SIGN } else { 0 };
                let y = if i.b == LONG_ELEM { hl(&m, i.imm as usize & 7) } else { hl(&m, part + k) };
                put32(&mut o, k, fma_long(lane32(&d, k) as u32, x, y, &mut fl) as u64);
            }
        }
    }
    fp_done(st, fl);
    vw(st, i.rd, o);
}

#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, _m: &mut Mem) -> Flow {
    run(i, st);
    Flow::Next
}
