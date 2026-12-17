// Floating-point arithmetic on vectors and on one scalar lane, single and double precision: FABD, FADDP (vector and scalar), FDIV, FMLS, FMULX, FRECPS, FRSQRTS, FMLA and FMLS by
// element, FNMUL. The vector forms with a half-precision lane belong to FEAT_FP16 and are not decoded here.
// Every lane takes the FPCR of the state (the rounding mode, flush to zero, the default NaN) and raises the FPSR flags as the scalar instructions do: the kernels of fp.rs.
use crate::vmem::Mem;
use crate::decode::{Insn, Op, EMPTY};
use crate::features::Feat;
use crate::fp;
use crate::simd_int::{ldn, stn};
use crate::state::*;

pub const REPORTS: &[Feat] = &[];
pub const ENDS_BLOCK: bool = false;
pub const TOP: u32 = super::top(&[0x0e, 0x0f, 0x1e, 0x1f]);

// Insn: a = the operation below, b = 1 for double precision, c = 1 for a 128-bit vector, imm = the element of an element form, imm2 = the form.
pub(crate) const FABD: u8 = 0;
pub(crate) const FADDP: u8 = 1;
pub(crate) const FDIV: u8 = 2;
pub(crate) const FMLA: u8 = 3;
pub(crate) const FMLS: u8 = 4;
const FMULX: u8 = 5;
pub(crate) const FRECPS: u8 = 6;
pub(crate) const FRSQRTS: u8 = 7;
pub(crate) const FNMUL: u8 = 8;

pub(crate) const VECTOR: i64 = 0; // Vd = op(Vn, Vm)
pub(crate) const SCALAR: i64 = 1; // one lane, the rest of Vd cleared
pub(crate) const ELEM: i64 = 2; // Vd = op(Vn, Vm[imm])
pub(crate) const SCALAR_ELEM: i64 = 3;
pub(crate) const PAIR: i64 = 4; // scalar FADDP: Vn[0] + Vn[1]

fn name(op: u8) -> &'static str {
    match op {
        FABD => "FABD (1D: UNDEFINED)\0",
        FADDP => "FADDP (1D: UNDEFINED)\0",
        FDIV => "FDIV (1D: UNDEFINED)\0",
        FMLA => "FMLA (by element: UNDEFINED)\0",
        FMLS => "FMLS (UNDEFINED)\0",
        FMULX => "FMULX (UNDEFINED)\0",
        FRECPS => "FRECPS (1D: UNDEFINED)\0",
        _ => "FRSQRTS (1D: UNDEFINED)\0",
    }
}

pub fn decode(w: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    let mut i = Insn { op: Op::VFPARITH, rd: (w & 31) as u8, rn: ((w >> 5) & 31) as u8, rm: ((w >> 16) & 31) as u8, b: ((w >> 22) & 1) as u8, c: ((w >> 30) & 1) as u8, ..EMPTY };
    let (u, bit23, opcode) = ((w >> 29) & 1, (w >> 23) & 1, (w >> 11) & 31);
    let (vector, scalar) = ((w & 0x9f20_0400) == 0x0e20_0400, (w & 0xdf20_0400) == 0x5e20_0400);
    if vector || scalar {
        i.a = match (u, bit23, opcode) {
            (1, 1, 0x1a) => FABD,
            (1, 0, 0x1a) if !scalar => FADDP,
            (1, 0, 0x1f) if !scalar => FDIV,
            (0, 1, 0x19) if !scalar => FMLS,
            (0, 0, 0x1b) => FMULX,
            (0, 0, 0x1f) => FRECPS,
            (0, 1, 0x1f) => FRSQRTS,
            _ => return None,
        };
        i.imm2 = if scalar { SCALAR } else { VECTOR };
        if scalar {
            i.c = 0;
        } else if i.c == 0 && i.b != 0 {
            return Some(Err(name(i.a)));
        }
        return Some(Ok(i));
    }
    let (vector, scalar) = ((w & 0x9f00_0400) == 0x0f00_0000, (w & 0xdf00_0400) == 0x5f00_0000);
    if vector || scalar {
        if bit23 == 0 {
            return None;
        }
        i.a = match (u, (w >> 12) & 15) {
            (0, 1) => FMLA,
            (0, 5) => FMLS,
            (1, 9) => FMULX,
            _ => return None,
        };
        let (h, l, m) = ((w >> 11) & 1, (w >> 21) & 1, (w >> 20) & 1);
        i.rm = (((w >> 16) & 15) | (m << 4)) as u8;
        if i.b != 0 {
            if l != 0 || (!scalar && i.c == 0) {
                return Some(Err(name(i.a)));
            }
            i.imm = h as i64;
        } else {
            i.imm = ((h << 1) | l) as i64;
        }
        i.imm2 = if scalar { SCALAR_ELEM } else { ELEM };
        if scalar {
            i.c = 0;
        }
        return Some(Ok(i));
    }
    if (w & 0xffbf_fc00) == 0x7e30_d800 {
        i.a = FADDP;
        i.imm2 = PAIR;
        i.c = 0;
        return Some(Ok(i));
    }
    if (w & 0xff20_fc00) == 0x1e20_8800 && (w >> 22) & 2 == 0 {
        i.a = FNMUL;
        i.imm2 = SCALAR;
        i.c = 0;
        return Some(Ok(i));
    }
    None
}

// (3 - x * y) / 2, rounded once: the hardware halves the exact value before it rounds, so a sum that overflows the format when it is whole can still be finite.
#[inline(never)]
fn rsqrt_step<const D: bool>(x: u64, y: u64, fl: &mut u32) -> u64 {
    let (sgn, two, three) = (fp::sign::<D>(), if D { 0x4000_0000_0000_0000 } else { 0x4000_0000 }, if D { 0x4008_0000_0000_0000 } else { 0x4040_0000 });
    let finite = |u: u64| (u & fp::expm::<D>()) != fp::expm::<D>();
    if !finite(x) || !finite(y) || fp::iszero::<D>(x) || fp::iszero::<D>(y) {
        // a NaN or an infinity decides the result, a zero product leaves 3 / 2: both are exact in the format
        let r = fp::madd::<D>(0, x ^ sgn, y, three, fl);
        return fp::arith::<D>(1, r, two, fl);
    }
    let Some(mut f) = fp::fused::<D>(x ^ sgn, y, three) else { return fp::zero_sum::<D>(*fl) };
    f.g -= 1;
    fp::rnd::<D>(f.neg, f.m, f.g, f.sticky, fl)
}

// The lane operations. x = Vn, y = Vm or its element, acc = Vd (the accumulator of FMLA and FMLS).
#[inline(always)]
fn lane<const D: bool>(op: u8, x: u64, y: u64, acc: u64, fl: &mut u32) -> u64 {
    let (sgn, two) = (fp::sign::<D>(), if D { 0x4000_0000_0000_0000 } else { 0x4000_0000 });
    // Every operation here reads its operands as numbers, so FPCR.FZ applies to them before the special cases are told apart.
    let (x, y) = (fp::fz::<D>(x, fl), fp::fz::<D>(y, fl));
    // 0 * inf with neither a NaN: the steps and FMULX return a constant instead of the default NaN, and raise nothing.
    let zero_inf = !fp::isnan::<D>(x) && !fp::isnan::<D>(y) && ((fp::isinf::<D>(x) && fp::iszero::<D>(y)) || (fp::iszero::<D>(x) && fp::isinf::<D>(y)));
    match op {
        FABD => fp::arith::<D>(3, x, y, fl) & !sgn,
        FADDP => fp::arith::<D>(2, x, y, fl),
        FDIV => fp::arith::<D>(1, x, y, fl),
        FMLA => fp::madd::<D>(0, x, y, acc, fl),
        FMLS => fp::madd::<D>(0, x ^ sgn, y, acc, fl),
        FMULX if zero_inf => two | ((x ^ y) & sgn),
        FMULX => fp::arith::<D>(0, x, y, fl),
        FRECPS if zero_inf => two,
        FRECPS => fp::madd::<D>(0, x ^ sgn, y, two, fl),
        FRSQRTS if zero_inf => if D { 0x3ff8_0000_0000_0000 } else { 0x3fc0_0000 },
        FRSQRTS => rsqrt_step::<D>(x, y, fl),
        _ => fp::arith::<D>(0, x, y, fl) ^ sgn,
    }
}

#[inline(never)]
fn run<const D: bool>(i: &Insn, st: &mut CpuState) {
    let (n, m, d) = (vr(st, i.rn), vr(st, i.rm), vr(st, i.rd));
    let (w, mut fl, mut o) = (if D { 8 } else { 4 }, fp_env(st), [0u8; 16]);
    let all = if i.c != 0 { 16 / w } else { 8 / w };
    match i.imm2 {
        PAIR => stn(&mut o, 0, w, lane::<D>(i.a, ldn(&n, 0, w), ldn(&n, w, w), 0, &mut fl)),
        VECTOR if i.a == FADDP => {
            // the pairs of Vn fill the low half of the result, those of Vm the high half
            let half = all / 2;
            for k in 0..all {
                let (src, e) = if k < half { (&n, k) } else { (&m, k - half) };
                stn(&mut o, w * k, w, lane::<D>(i.a, ldn(src, 2 * w * e, w), ldn(src, 2 * w * e + w, w), 0, &mut fl));
            }
        }
        _ => {
            let elem = i.imm2 == ELEM || i.imm2 == SCALAR_ELEM;
            let count = if i.imm2 == SCALAR || i.imm2 == SCALAR_ELEM { 1 } else { all };
            let ev = ldn(&m, w * (i.imm as usize & 3), w);
            for k in 0..count {
                let y = if elem { ev } else { ldn(&m, w * k, w) };
                stn(&mut o, w * k, w, lane::<D>(i.a, ldn(&n, w * k, w), y, ldn(&d, w * k, w), &mut fl));
            }
        }
    }
    fp_done(st, fl);
    vw(st, i.rd, o);
}

// FMLA and FMLS on vectors of singles, by element or by vector: the lanes together (fp.rs, the lanes of a vector form). False, with nothing written, when the
// kernel has to compute the instruction.
#[inline(never)]
fn fused_singles(i: &Insn, st: &mut CpuState) -> bool {
    let (m0, m1) = vr2(st, i.rm);
    let m = if i.imm2 == ELEM { fp::every_lane((if i.imm & 2 != 0 { m1 } else { m0 }) >> (32 * (i.imm as u32 & 1))) } else { (m0, m1) };
    fp::vector_singles(st, i.rd, i.rn, m, if i.a == FMLS { fp::SIGNS_OF_SINGLES } else { 0 }, i.c != 0, false)
}

#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, _m: &mut Mem) -> Flow {
    if i.b == 0 && (i.a == FMLA || i.a == FMLS) && (i.imm2 == ELEM || i.imm2 == VECTOR) && fused_singles(i, st) {
        return Flow::Next;
    }
    if i.b != 0 {
        run::<true>(i, st)
    } else {
        run::<false>(i, st)
    }
    Flow::Next
}
