// FCVTNS, FCVTNU, FCVTPS, FCVTPU, FCVTMS, FCVTMU, FCVTAS and FCVTAU from a single or a double to a general register, and FJCVTZS (FEAT_JSCVT).
// The rounding is the instruction's, whatever FPCR.RMode says. The conversion is the saturating FPToFixed of fp.rs with the rounding of the
// instruction: a result out of range is IOC, an inexact one IXC. Under FPCR.FZ a denormal operand is a zero (IDC).
use crate::vmem::Mem;
use crate::decode::{Insn, Op, EMPTY};
use crate::features::Feat;
use crate::fp::{fz, isinf, isnan, rd, rds, split, to_fixed, DOWN, TIE_AWAY, TIE_EVEN, UP};
use crate::state::*;

pub const REPORTS: &[Feat] = &[Feat::JSCVT];
pub const ENDS_BLOCK: bool = false;
pub const TOP: u32 = super::top(&[0x1e]);

// Insn: a = 1 for a double source, b = the rounding (below), c = 1 for an unsigned result, sf = 64-bit destination, imm = 1 for FJCVTZS.

pub fn decode(w: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    let mut i = Insn { op: Op::FRCVT, rd: (w & 31) as u8, rn: ((w >> 5) & 31) as u8, ..EMPTY };
    if w == (0x1e7e0000 | (w & 0x3ff)) {
        i.imm = 1;
        return Some(Ok(i));
    }
    if (w & 0x7f20fc00) != 0x1e200000 {
        return None;
    }
    let (rmode, opcode) = ((w >> 19) & 3, (w >> 16) & 7);
    i.b = match (rmode, opcode) {
        (0, 0 | 1 | 4 | 5) => {
            if opcode >= 4 {
                TIE_AWAY
            } else {
                TIE_EVEN
            }
        }
        (1, 0 | 1) => UP,
        (2, 0 | 1) => DOWN,
        _ => return None,
    };
    i.a = match (w >> 22) & 3 {
        0 => 0,
        1 => 1,
        _ => return None,
    };
    i.c = (opcode & 1) as u8;
    i.sf = (w >> 31) as u8;
    Some(Ok(i))
}

// FJCVTZS: the double truncated toward zero, modulo 2^32, as in JavaScript. Z is set when the conversion was exact; N, C and V are cleared.
// A NaN, an infinity and a value outside the range of a signed word are IOC, an inexact value in range is IXC.
fn fjcvtzs(i: &Insn, st: &mut CpuState) -> Flow {
    let mut fl = fp_env(st);
    let given = rd(st, i.rn);
    let bits = fz::<true>(given, &mut fl);
    let neg = bits >> 63 != 0;
    let (low, flags, exact) = if isnan::<true>(bits) || isinf::<true>(bits) {
        (0u32, FPSR_IOC, false)
    } else {
        let x = split::<true>(bits);
        let bitlen = 64 - x.m.leading_zeros() as i32;
        if x.m != 0 && bitlen + x.e > 63 {
            // an integer of 2^63 or more in magnitude: the low word of the significand shifted by the exponent
            let v = if x.e >= 64 { 0 } else { x.m.wrapping_shl(x.e as u32) as u32 };
            (if neg { v.wrapping_neg() } else { v }, FPSR_IOC, false)
        } else {
            let (mag, inexact) = if x.e >= 0 {
                (x.m << x.e as u32, false)
            } else if x.e <= -64 {
                (0, x.m != 0)
            } else {
                (x.m >> (-x.e) as u32, (x.m & ((1u64 << (-x.e) as u32) - 1)) != 0)
            };
            let in_range = mag <= if neg { 1 << 31 } else { (1 << 31) - 1 };
            let v = if neg { (mag as u32).wrapping_neg() } else { mag as u32 };
            let flags = if !in_range { FPSR_IOC } else if inexact { FPSR_IXC } else { 0 };
            // a denormal that FPCR.FZ read as zero is not an exact conversion (measured on hardware: Z stays clear)
            (v, flags, in_range && !inexact && !(mag == 0 && neg) && bits == given)
        }
    };
    fp_done(st, fl | flags);
    set_nzcv(st, if exact { 1 << 30 } else { 0 });
    wz(st, i.rd, low as u64);
    Flow::Next
}

#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, _m: &mut Mem) -> Flow {
    if i.imm != 0 {
        return fjcvtzs(i, st);
    }
    let (sf, uns) = (i.sf != 0, i.c != 0);
    let mut fl = fp_env(st);
    let v = if i.a != 0 { to_fixed::<true>(rd(st, i.rn), 0, i.b, sf, uns, &mut fl) } else { to_fixed::<false>(rds(st, i.rn), 0, i.b, sf, uns, &mut fl) };
    fp_done(st, fl);
    wz(st, i.rd, v);
    Flow::Next
}
