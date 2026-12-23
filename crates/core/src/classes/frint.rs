// FRINT family: round to an integral value in floating-point format (FRINTN, FRINTP, FRINTM, FRINTZ, FRINTA, FRINTI, FRINTX) and, with FEAT_FRINTTS, to a value that
// fits a 32-bit or 64-bit signed integer (FRINT32Z, FRINT32X, FRINT64Z, FRINT64X). Scalar single and double, and vectors of 2S, 4S and 2D.
// "The current rounding mode" (FRINTI, FRINTX and the X forms of FRINT32 and FRINT64) is the one of FPCR.RMode. Under FPCR.FZ a denormal operand is a zero (IDC).
// Flags: a signalling NaN raises IOC and every NaN returns quietened with its payload (the default NaN under FPCR.DN); FRINTX and the FRINT32 and FRINT64 forms (Z too, as hardware does) raise IXC when the result differs from the operand and is in range; the
// forms with a range raise IOC and return the minimum of the range (-2^31 or -2^63 in the operand's format) for a NaN, an infinity or a rounded value out of range.
use crate::vmem::Mem;
use crate::decode::{Insn, Op, EMPTY};
use crate::features::Feat;
use crate::fp::{bias, expm, fbits, frac, fz, isinf, isnan, iszero, mode_of, nan_result, sign, CURRENT};
use crate::state::*;

pub const REPORTS: &[Feat] = &[Feat::FRINTTS];
pub const ENDS_BLOCK: bool = false;
pub const TOP: u32 = super::top(&[0x0e, 0x1e]);

// Insn: b = the rounding mode below, imm = 1 for the forms that raise IXC (FRINTX and all of FRINT32 and FRINT64), imm2 = the integer width of the FRINT32 and FRINT64 forms (32 or 64, else 0),
// a = 1 for a double element, sf = 1 for a vector, c = 1 for a 128-bit vector, rd and rn = the registers.
const NEAREST_EVEN: u8 = 0;
const PLUS_INF: u8 = 1;
const MINUS_INF: u8 = 2;
const ZERO: u8 = 3;
const NEAREST_AWAY: u8 = 4;

pub fn decode(w: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    let mut i = Insn { op: Op::FRINT, rd: (w & 31) as u8, rn: ((w >> 5) & 31) as u8, ..EMPTY };
    if (w & 0xff20_7c00) == 0x1e20_4000 {
        // floating-point data-processing (1 source): type 0 is single, 1 is double; the half-precision forms belong to FEAT_FP16
        let ty = (w >> 22) & 3;
        if ty > 1 {
            return None;
        }
        i.a = ty as u8;
        let opcode = (w >> 15) & 63;
        match opcode {
            8..=12 | 14 | 15 => {
                (i.b, i.imm) = match opcode {
                    8 => (NEAREST_EVEN, 0),
                    9 => (PLUS_INF, 0),
                    10 => (MINUS_INF, 0),
                    11 => (ZERO, 0),
                    12 => (NEAREST_AWAY, 0),
                    15 => (CURRENT, 0),
                    _ => (CURRENT, 1),
                };
            }
            16..=19 => {
                i.b = if opcode & 1 == 0 { ZERO } else { CURRENT };
                i.imm = 1;
                i.imm2 = if opcode < 18 { 32 } else { 64 };
            }
            _ => return None,
        }
        return Some(Ok(i));
    }
    if (w & 0x9f3e_0c00) == 0x0e20_0800 {
        // advanced SIMD two-register miscellaneous, single and double precision
        let (u, a, opc) = ((w >> 29) & 1, (w >> 23) & 1, (w >> 12) & 31);
        match (opc, u, a) {
            (0x18, 0, 0) | (0x18, 0, 1) | (0x18, 1, 0) | (0x19, 0, 0) | (0x19, 0, 1) | (0x19, 1, 0) | (0x19, 1, 1) | (0x1e, _, 0) | (0x1f, _, 0) => {}
            _ => return None,
        }
        i.sf = 1;
        i.a = ((w >> 22) & 1) as u8;
        i.c = ((w >> 30) & 1) as u8;
        if i.a == 1 && i.c == 0 {
            return Some(Err("FRINT (vector, one double: reserved)\0"));
        }
        match (opc, u, a) {
            (0x18, 0, 0) => i.b = NEAREST_EVEN,
            (0x18, 0, 1) => i.b = PLUS_INF,
            (0x18, 1, _) => i.b = NEAREST_AWAY,
            (0x19, 0, 0) => i.b = MINUS_INF,
            (0x19, 0, _) => i.b = ZERO,
            (0x19, 1, 0) => (i.b, i.imm) = (CURRENT, 1),
            (0x19, _, _) => i.b = CURRENT,
            _ => {
                i.b = if u == 0 { ZERO } else { CURRENT };
                i.imm = 1;
                i.imm2 = if opc == 0x1e { 32 } else { 64 };
            }
        }
        return Some(Ok(i));
    }
    None
}

// The value rounded to an integer in the mode, and whether the rounding changed it. The operand is finite.
#[inline(always)]
fn round<const D: bool>(u: u64, mode: u8) -> (u64, bool) {
    let fb = fbits::<D>();
    let sg = u & sign::<D>();
    let neg = sg != 0;
    let ex = ((u & expm::<D>()) >> fb) as i32 - bias::<D>();
    if ex >= fb as i32 || iszero::<D>(u) {
        return (u, false); // an integer already, or a zero
    }
    let one = (bias::<D>() as u64) << fb;
    let toward = match mode {
        PLUS_INF => !neg,
        MINUS_INF => neg,
        _ => false,
    };
    if ex < 0 {
        // Magnitude below one: zero, or one when the mode rounds up, or when the magnitude reaches one half and the mode is a nearest one (a tie goes to zero when even).
        let half_up = ex == -1 && match mode {
            NEAREST_EVEN => (u & frac::<D>()) != 0,
            NEAREST_AWAY => true,
            _ => false,
        };
        return (sg | if toward || half_up { one } else { 0 }, true);
    }
    let sh = (fb as i32 - ex) as u32; // the fraction bits, 1 to fb
    let mask = (1u64.wrapping_shl(sh)).wrapping_sub(1);
    let rem = u & mask;
    if rem == 0 {
        return (u, false);
    }
    let t = u & !mask;
    let half = 1u64.wrapping_shl(sh.wrapping_sub(1));
    let odd = (((u & frac::<D>()) | (1u64 << fb)) >> sh) & 1 == 1;
    let up = match mode {
        NEAREST_EVEN => rem > half || (rem == half && odd),
        NEAREST_AWAY => rem >= half,
        _ => toward,
    };
    (if up { t.wrapping_add(1u64.wrapping_shl(sh)) } else { t }, true)
}

// One element. width is 0, or 32 or 64 for the forms that need the result inside the signed integer range.
#[inline(always)]
pub(crate) fn frint<const D: bool>(u: u64, mode: u8, exact: bool, width: u32, fl: &mut u32) -> u64 {
    let lim = width.wrapping_sub(1) as i32; // the magnitude 2^lim is the first one out of range
    let minimum = sign::<D>() | (((bias::<D>() + lim) as u64) << fbits::<D>());
    let (u, mode) = (fz::<D>(u, fl), mode_of(mode, *fl));
    if isnan::<D>(u) || isinf::<D>(u) {
        if width != 0 {
            *fl |= FPSR_IOC;
            return minimum;
        }
        return if isnan::<D>(u) { nan_result::<D>(u, fl) } else { u };
    }
    let (r, changed) = round::<D>(u, mode);
    if width != 0 {
        let ex = ((r & expm::<D>()) >> fbits::<D>()) as i32 - bias::<D>();
        let fits = ex < lim || (ex == lim && (r & sign::<D>()) != 0 && (r & frac::<D>()) == 0);
        if !fits {
            *fl |= FPSR_IOC;
            return minimum;
        }
    }
    if exact && changed {
        *fl |= FPSR_IXC;
    }
    r
}

#[inline(always)]
fn element<const D: bool>(i: &Insn, u: u64, fl: &mut u32) -> u64 {
    frint::<D>(u, i.b, i.imm != 0, i.imm2 as u32, fl)
}

#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, _m: &mut Mem) -> Flow {
    let mut fl = fp_env(st);
    let (lo, hi) = vr2(st, i.rn);
    let (rlo, rhi) = if i.sf == 0 {
        let r = if i.a != 0 { element::<true>(i, lo, &mut fl) } else { element::<false>(i, lo & M32, &mut fl) };
        (r, 0)
    } else if i.a != 0 {
        (element::<true>(i, lo, &mut fl), element::<true>(i, hi, &mut fl))
    } else {
        let l = element::<false>(i, lo & M32, &mut fl) | element::<false>(i, lo >> 32, &mut fl) << 32;
        let h = if i.c != 0 { element::<false>(i, hi & M32, &mut fl) | element::<false>(i, hi >> 32, &mut fl) << 32 } else { 0 };
        (l, h)
    };
    vw2(st, i.rd, rlo, rhi);
    fp_done(st, fl);
    Flow::Next
}
