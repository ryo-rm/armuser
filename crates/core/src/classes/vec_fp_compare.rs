// Vector and scalar floating-point compares and the bitwise selects: FCMEQ, FCMGE, FCMGT, FACGE and FACGT of two registers (single and double), FCMEQ, FCMGE, FCMGT,
// FCMLE and (scalar) FCMLT against zero, and BSL and BIF.
// A true lane is all ones and a false lane zero. The unordered case (a NaN operand) is false. FCMGE, FCMGT, FACGE, FACGT and the compares against zero raise Invalid
// Operation on any NaN; FCMEQ only on a signalling NaN. The scalar forms and the 64-bit vectors clear the rest of the register.
use crate::vmem::Mem;
use crate::decode::{Insn, Op, EMPTY};
use crate::features::Feat;
use crate::fp;
use crate::simd::{lane32, put32};
use crate::simd_int::{ldn, stn};
use crate::state::*;

pub const REPORTS: &[Feat] = &[];
pub const ENDS_BLOCK: bool = false;
pub const TOP: u32 = super::top(&[0x0e, 0x1e]);

// Insn: a = the kind below, b = 1 for double elements, c = 1 for a 128-bit vector, imm = 1 for a scalar, imm2 = 1 for the form against zero.
pub(crate) const EQ: u8 = 0;
pub(crate) const GE: u8 = 1;
pub(crate) const GT: u8 = 2;
const ACGE: u8 = 3;
const ACGT: u8 = 4;
pub(crate) const LE: u8 = 5;
pub(crate) const LT: u8 = 6;
pub(crate) const BSL: u8 = 7;
pub(crate) const BIF: u8 = 8;

pub fn decode(w: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    let (q, u, size) = ((w >> 30) & 1, (w >> 29) & 1, (w >> 22) & 3);
    let scalar = (w & 0xdf00_0000) == 0x5e00_0000;
    let mut i = Insn { op: Op::VEC_FP_COMPARE, rd: (w & 31) as u8, rn: ((w >> 5) & 31) as u8, rm: ((w >> 16) & 31) as u8, c: q as u8, b: (size & 1) as u8, ..EMPTY };
    if scalar {
        i.c = 0;
        i.imm = 1;
    } else if (w & 0x9f00_0000) != 0x0e00_0000 {
        return None;
    }
    if (w & 0x0020_0400) == 0x0020_0400 {
        // three registers of the same type
        let opcode = (w >> 11) & 31;
        i.a = match (opcode, u, size >> 1) {
            (28, 0, 0) => EQ,
            (28, 1, 0) => GE,
            (28, 1, 1) => GT,
            (29, 1, 0) => ACGE,
            (29, 1, 1) => ACGT,
            (3, 1, _) if !scalar && (size == 1 || size == 3) => {
                i.a = if size == 1 { BSL } else { BIF };
                i.b = 0;
                return Some(Ok(i));
            }
            _ => return None,
        };
    } else if (w & 0x003e_0c00) == 0x0020_0800 && size >= 2 {
        // two registers: the compare against zero
        let opcode = (w >> 12) & 31;
        i.imm2 = 1;
        i.a = match (opcode, u) {
            (12, 0) => GT,
            (12, 1) => GE,
            (13, 0) => EQ,
            (13, 1) => LE,
            (14, 0) if scalar => LT,
            _ => return None,
        };
    } else {
        return None;
    }
    if i.b != 0 && i.c == 0 && !scalar {
        return Some(Err("vector FP compare (2D with Q=0 reserved)\0"));
    }
    Some(Ok(i))
}

// One lane of the comparison; the result is true or false and fl collects Invalid Operation.
#[inline(always)]
fn compare<const D: bool>(kind: u8, x: u64, y: u64, fl: &mut u32) -> bool {
    let (x, y) = (fp::fz::<D>(x, fl), fp::fz::<D>(y, fl));
    if fp::isnan::<D>(x) || fp::isnan::<D>(y) {
        if kind != EQ || fp::issnan::<D>(x) || fp::issnan::<D>(y) {
            *fl |= FPSR_IOC;
        }
        return false;
    }
    let (x, y) = if kind == ACGE || kind == ACGT { (x & !fp::sign::<D>(), y & !fp::sign::<D>()) } else { (x, y) };
    let c = fp::cmp::<D>(x, y);
    test(kind, c == 0, c >= 0, c > 0, c <= 0, c < 0)
}
#[inline(always)]
fn test(kind: u8, eq: bool, ge: bool, gt: bool, le: bool, lt: bool) -> bool {
    match kind {
        EQ => eq,
        GE | ACGE => ge,
        GT | ACGT => gt,
        LE => le,
        _ => lt,
    }
}

#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, _m: &mut Mem) -> Flow {
    if i.a >= BSL {
        let (d0, d1) = vr2(st, i.rd);
        let (n0, n1) = vr2(st, i.rn);
        let (m0, m1) = vr2(st, i.rm);
        let (r0, r1) = if i.a == BSL { ((d0 & n0) | (!d0 & m0), (d1 & n1) | (!d1 & m1)) } else { ((d0 & m0) | (n0 & !m0), (d1 & m1) | (n1 & !m1)) };
        vw2(st, i.rd, r0, if i.c != 0 { r1 } else { 0 });
        return Flow::Next;
    }
    let n = vr(st, i.rn);
    let m = if i.imm2 != 0 { [0u8; 16] } else { vr(st, i.rm) };
    let mut o = [0u8; 16];
    let mut fl = fp_env(st);
    if i.b != 0 {
        for k in 0..(if i.c != 0 { 2usize } else { 1 }) {
            let t = compare::<true>(i.a, ldn(&n, 8 * k, 8), ldn(&m, 8 * k, 8), &mut fl);
            stn(&mut o, 8 * k, 8, if t { !0 } else { 0 });
        }
    } else {
        for k in 0..(if i.imm != 0 { 1usize } else if i.c != 0 { 4 } else { 2 }) {
            let t = compare::<false>(i.a, lane32(&n, k), lane32(&m, k), &mut fl);
            put32(&mut o, k, if t { M32 } else { 0 });
        }
    }
    fp_done(st, fl);
    vw(st, i.rd, o);
    Flow::Next
}
