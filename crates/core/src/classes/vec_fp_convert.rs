// Vector and scalar floating-point conversions of Advanced SIMD:
//   float to integer     FCVTNS, FCVTNU, FCVTMS, FCVTMU, FCVTPS, FCVTPU, FCVTZS, FCVTZU, FCVTAS, FCVTAU, and the fixed-point FCVTZS and FCVTZU (#fbits)
//   integer to float     SCVTF and UCVTF, with the fixed-point form
//   width changes        FCVTL (half to single, single to double), FCVTN (single to half, double to single), FCVTXN (double to single, round to odd)
// Lanes are half (the fixed-point forms only), single or double precision. FPCR, as in fp.rs and half.rs: a conversion to an integer rounds as the instruction says
// and one from an integer or to a narrower format as RMode says (FCVTXN always to odd); FZ (FZ16 for a half lane of SCVTF, UCVTF and FCVTZ) reads a denormal
// operand as zero and flushes a tiny result; FCVTL and FCVTN take the half lane as it is, in the alternative format under AHP; DN gives the default NaN.
//
// Every conversion works on the bits of the lane with integer arithmetic, so the result and the cumulative flags (IOC, OFC, UFC, IXC) do not depend on the host's
// floating point unit or on a library the freestanding core does not link. A float to integer conversion keeps the value as m * 2^e, shifts it to an integer with a
// round bit and a sticky bit, and applies the rounding mode to those two; an out of range value or a NaN is Invalid Operation with the saturated result (a NaN gives 0).
// An integer to float or a narrowing conversion rounds a magnitude into the target format once (round_fp), which is also where overflow, underflow and inexactness are found.
use crate::vmem::Mem;
use crate::decode::{Insn, Op, EMPTY};
use crate::features::Feat;
use crate::fp::{overflows_to_inf, rmode, rounds_up};
use crate::state::*;

// Whether a denormal lane of 1 << esz bytes is read as zero, and a tiny result in that format flushed: FZ16 for a half, FZ for the others.
#[inline(always)]
fn flushes(esz: u32, fl: u32) -> bool {
    fl & if esz == 1 { FPCR_FZ16 } else { FPCR_FZ } != 0
}

// Every form here belongs to FEAT_AdvSIMD, which is reported always, or to FEAT_FP16 (the half-precision fixed-point lanes), which has more forms elsewhere.
pub const REPORTS: &[Feat] = &[];
pub const ENDS_BLOCK: bool = false;
pub const TOP: u32 = super::top(&[0x0e, 0x0f, 0x1e, 0x1f]);

// Insn: a = the kind below, b = the rounding mode of a float to integer conversion (RN..RA), c bit 0 = unsigned, c bit 1 = scalar form, sf = Q,
// imm = log2 of the byte size of a source lane (1 half, 2 single, 3 double), imm2 = number of fraction bits (the fixed-point forms, else 0).
pub(crate) const TO_INT: u8 = 0;
pub(crate) const FROM_INT: u8 = 1;
const FCVTL: u8 = 2;
const FCVTN: u8 = 3;
const FCVTXN: u8 = 4;
const RN: u8 = 0;
const RP: u8 = 1;
const RM: u8 = 2;
pub(crate) const RZ: u8 = 3;
const RA: u8 = 4;

pub fn decode(w: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    let mut i = Insn { op: Op::VEC_FP_CONVERT, rd: (w & 31) as u8, rn: ((w >> 5) & 31) as u8, sf: ((w >> 30) & 1) as u8, ..EMPTY };
    let (u, o2, sz, opcode) = ((w >> 29) & 1, (w >> 23) & 1, ((w >> 22) & 1) as i64, (w >> 12) & 31);
    let scalar = (w & 0xdf3e_0c00) == 0x5e20_0800;
    if (w & 0x9f3e_0c00) == 0x0e20_0800 || scalar {
        // Two-register miscellaneous; the scalar form has no Q.
        if scalar {
            i.sf = 0;
            i.c = 2;
        }
        i.c |= u as u8;
        i.imm = 2 + sz;
        let (kind, rm) = match (opcode, o2, u) {
            (0x1a, 0, _) => (TO_INT, RN),
            (0x1a, 1, _) => (TO_INT, RP),
            (0x1b, 0, _) => (TO_INT, RM),
            (0x1b, 1, _) => (TO_INT, RZ),
            (0x1c, 0, _) => (TO_INT, RA),
            (0x1d, 0, _) => (FROM_INT, RN),
            (0x16, 0, 0) if !scalar => (FCVTN, RN),
            (0x16, 0, 1) => (FCVTXN, RN),
            (0x17, 0, 0) if !scalar => (FCVTL, RN),
            _ => return None,
        };
        i.a = kind;
        i.b = rm;
        match kind {
            FCVTXN if sz == 0 => return Some(Err("FCVTXN (single destination from a single source: UNDEFINED)\0")),
            FCVTN | FCVTL => i.imm = if kind == FCVTN { 2 + sz } else { 1 + sz },
            FCVTXN => i.imm = 3,
            _ => {
                if i.sf == 0 && i.c & 2 == 0 && sz == 1 {
                    return Some(Err("floating-point conversion of one doubleword lane (UNDEFINED)\0"));
                }
            }
        }
        return Some(Ok(i));
    }
    let scalar = (w & 0xdf80_0400) == 0x5f00_0400;
    if (w & 0x9f80_0400) == 0x0f00_0400 || scalar {
        // Shift by immediate: the fixed-point conversions (opcode 11100 and 11111).
        let opc = (w >> 11) & 31;
        if opc != 0x1c && opc != 0x1f {
            return None;
        }
        let (immh, immhb) = ((w >> 19) & 15, (w >> 16) & 127);
        if immh == 0 {
            return None;
        }
        let esz = if immh & 8 != 0 {
            3
        } else if immh & 4 != 0 {
            2
        } else if immh & 2 != 0 {
            1
        } else {
            return Some(Err("fixed-point conversion of byte lanes (UNDEFINED)\0"));
        };
        if !scalar && esz == 3 && i.sf == 0 {
            return Some(Err("fixed-point conversion of one doubleword lane (UNDEFINED)\0"));
        }
        if scalar {
            i.sf = 0;
            i.c = 2;
        }
        i.c |= ((w >> 29) & 1) as u8;
        i.a = if opc == 0x1c { FROM_INT } else { TO_INT };
        i.b = RZ;
        i.imm = esz;
        i.imm2 = (16i64 << esz) - immhb as i64;
        return Some(Ok(i));
    }
    None
}

// The format of a lane of 1 << esz bytes: (exponent bits, fraction bits).
#[inline(always)]
fn fmt(esz: u32) -> (u32, u32) {
    match esz {
        1 => (5, 10),
        2 => (8, 23),
        _ => (11, 52),
    }
}

// A float lane, in the integer of its own size (n bits) with rounding mode rm: the integer as the low n bits, the flags in fl.
fn to_int(bits: u64, esz: u32, fb: u32, rm: u8, uns: bool, fl: &mut u32) -> u64 {
    let (eb, fr) = fmt(esz);
    let n = 8u32 << esz;
    let mask = u64::MAX >> (64 - n);
    let neg = (bits >> (eb + fr)) & 1 != 0;
    let ex = ((bits >> fr) & ((1u64 << eb) - 1)) as i32;
    let f = bits & ((1u64 << fr) - 1);
    // the saturated result, and the largest magnitude the result holds
    let (sat, lim) = if uns {
        if neg {
            (0, 0)
        } else {
            (mask, mask)
        }
    } else if neg {
        (1u64 << (n - 1), 1u64 << (n - 1))
    } else {
        (mask >> 1, mask >> 1)
    };
    if ex == (1i32 << eb) - 1 {
        *fl |= FPSR_IOC;
        return if f != 0 { 0 } else { sat };
    }
    let m = if ex == 0 { f } else { f | (1u64 << fr) };
    if m == 0 {
        return 0;
    }
    if ex == 0 && flushes(esz, *fl) {
        if esz != 1 {
            *fl |= FPSR_IDC; // a half raises no IDC
        }
        return 0;
    }
    let bias = (1i32 << (eb - 1)) - 1;
    // the value is m * 2^e
    let e = ex.max(1) - bias - fr as i32 + fb as i32;
    let (q, half, sticky, ovf) = if e >= 0 {
        if e >= 64 || (m.leading_zeros() as i32) < e {
            (0, false, false, true)
        } else {
            (m << (e as u32 & 63), false, false, false)
        }
    } else {
        let s = e.unsigned_abs();
        if s >= 54 {
            (0, false, true, false)
        } else {
            (m >> (s & 63), (m >> ((s - 1) & 63)) & 1 != 0, m & ((1u64 << ((s - 1) & 63)) - 1) != 0, false)
        }
    };
    let inexact = half || sticky;
    let inc = rounds_up(rm, neg, q & 1 != 0, half, sticky);
    let mag = match q.checked_add(inc as u64) {
        Some(v) if !ovf && v <= lim => v,
        _ => {
            *fl |= FPSR_IOC;
            return sat;
        }
    };
    if inexact {
        *fl |= FPSR_IXC;
    }
    (if neg { mag.wrapping_neg() } else { mag }) & mask
}

// mag * 2^-fb (mag != 0) rounded into the format of a lane of 1 << to bytes, as FPCR.RMode says or, with odd, to odd: the last bit of an inexact result is set, and an
// overflow gives the largest finite number. flush: a result that is tiny before rounding is a zero with UFC. alt: the result is a half in the alternative
// format, where a value too large is the largest magnitude with IOC.
fn round_fp(neg: bool, mag: u64, fb: i32, to: u32, odd: bool, flush: bool, alt: bool, fl: &mut u32) -> u64 {
    let (eb, fr) = fmt(to);
    let p = fr as i32 + 1;
    let bias = (1i32 << (eb - 1)) - 1;
    let emin = 1 - bias;
    let sg = (neg as u64) << (eb + fr);
    let l = 64 - mag.leading_zeros() as i32;
    // the weight of the last bit kept is 2^(k - fb): p bits of a normal number, or the fixed weight of a subnormal one
    let k = (l - p).max(emin - p + 1 + fb);
    let (mut q, half, sticky) = if k <= 0 {
        (mag << ((k.unsigned_abs()) & 63), false, false)
    } else if k >= 65 {
        (0, false, true)
    } else if k == 64 {
        (0, mag >> 63 != 0, mag << 1 != 0)
    } else {
        let k = k as u32;
        (mag >> k, (mag >> (k - 1)) & 1 != 0, mag & ((1u64 << (k - 1)) - 1) != 0)
    };
    let inexact = half || sticky;
    if flush && l - 1 - fb < emin {
        *fl |= FPSR_UFC;
        return sg;
    }
    if odd {
        q |= inexact as u64;
    } else if rounds_up(rmode(*fl), neg, q & 1 != 0, half, sticky) {
        q += 1;
    }
    // In the alternative format a value too large raises IOC alone, so the inexact flags wait for the range check.
    let inexact_flags = if !inexact {
        0
    } else if l - 1 - fb < emin {
        FPSR_IXC | FPSR_UFC
    } else {
        FPSR_IXC
    };
    let mut x = k - fb;
    if q == 0 {
        *fl |= inexact_flags;
        return sg;
    }
    if q >> p != 0 {
        q >>= 1;
        x += 1;
    }
    let top = 1u64 << (p - 1);
    if q < top {
        *fl |= inexact_flags;
        return sg | q;
    }
    let biased = x + p - 1 + bias;
    if biased >= (1i32 << eb) - 1 + alt as i32 {
        if alt {
            *fl |= FPSR_IOC;
            return sg | 0x7fff;
        }
        *fl |= FPSR_OFC | FPSR_IXC;
        return if odd || !overflows_to_inf(rmode(*fl), neg) { sg | ((((1u64 << eb) - 2) << fr) | ((1u64 << fr) - 1)) } else { sg | (((1u64 << eb) - 1) << fr) };
    }
    *fl |= inexact_flags;
    sg | ((biased as u64) << fr) | (q - top)
}

// SCVTF and UCVTF of one lane, with fb fraction bits.
fn from_int(v: u64, esz: u32, fb: u32, uns: bool, fl: &mut u32) -> u64 {
    let n = 8u32 << esz;
    let mask = u64::MAX >> (64 - n);
    let neg = !uns && (v >> (n - 1)) & 1 != 0;
    let mag = if neg { v.wrapping_neg() & mask } else { v & mask };
    if mag == 0 {
        return 0;
    }
    round_fp(neg, mag, fb as i32, esz, false, flushes(esz, *fl), false, fl)
}

// Whether a NaN is signalling, and its fraction made quiet.
#[inline(always)]
fn quiet_frac(f: u64, fr: u32) -> (u64, bool) {
    let q = 1u64 << (fr - 1);
    (f | q, f & q == 0)
}

// FCVTL: exact. A NaN keeps its sign and the top of its fraction, quiet. A half in the alternative format has numbers where the NaNs and infinities are.
fn widen(src: u64, from: u32, fl: &mut u32) -> u64 {
    let to = from + 1;
    let ((eb1, fr1), (eb2, fr2)) = (fmt(from), fmt(to));
    let sg = ((src >> (eb1 + fr1)) & 1) << (eb2 + fr2);
    let ex = ((src >> fr1) & ((1u64 << eb1) - 1)) as i32;
    let f = src & ((1u64 << fr1) - 1);
    let (bias1, bias2) = ((1i32 << (eb1 - 1)) - 1, (1i32 << (eb2 - 1)) - 1);
    let alt = from == 1 && *fl & FPCR_AHP != 0;
    if ex == (1i32 << eb1) - 1 && !alt {
        if f == 0 {
            return sg | (((1u64 << eb2) - 1) << fr2);
        }
        let (q, signalling) = quiet_frac(f, fr1);
        if signalling {
            *fl |= FPSR_IOC;
        }
        if *fl & FPCR_DN != 0 {
            return (((1u64 << eb2) - 1) << fr2) | (1u64 << (fr2 - 1));
        }
        return sg | (((1u64 << eb2) - 1) << fr2) | (q << (fr2 - fr1));
    }
    if ex == 0 && f != 0 && from != 1 && *fl & FPCR_FZ != 0 {
        *fl |= FPSR_IDC;
        return sg;
    }
    if ex != 0 {
        return sg | (((ex - bias1 + bias2) as u64) << fr2) | (f << (fr2 - fr1));
    }
    if f == 0 {
        return sg;
    }
    // a subnormal number: normalise it
    let l = 64 - f.leading_zeros() as i32;
    let biased = (1 - bias1 - fr1 as i32) + (l - 1) + bias2;
    let sh = (fr2 as i32 - l + 1) as u32;
    sg | ((biased as u64) << fr2) | ((f << (sh & 63)) & ((1u64 << fr2) - 1))
}

// FCVTN (to nearest even) and FCVTXN (to odd): from a lane of 1 << from bytes to one of half the size.
fn narrow(src: u64, from: u32, odd: bool, fl: &mut u32) -> u64 {
    let to = from - 1;
    let ((eb1, fr1), (eb2, fr2)) = (fmt(from), fmt(to));
    let neg = (src >> (eb1 + fr1)) & 1 != 0;
    let sg = (neg as u64) << (eb2 + fr2);
    let ex = ((src >> fr1) & ((1u64 << eb1) - 1)) as i32;
    let f = src & ((1u64 << fr1) - 1);
    let alt = to == 1 && *fl & FPCR_AHP != 0;
    if ex == (1i32 << eb1) - 1 {
        if alt {
            // no infinity and no NaN in the alternative format
            *fl |= FPSR_IOC;
            return if f == 0 { sg | 0x7fff } else { sg };
        }
        if f == 0 {
            return sg | (((1u64 << eb2) - 1) << fr2);
        }
        let (q, signalling) = quiet_frac(f, fr1);
        if signalling {
            *fl |= FPSR_IOC;
        }
        if *fl & FPCR_DN != 0 {
            return (((1u64 << eb2) - 1) << fr2) | (1u64 << (fr2 - 1));
        }
        return sg | (((1u64 << eb2) - 1) << fr2) | (q >> (fr1 - fr2));
    }
    let m = if ex == 0 { f } else { f | (1u64 << fr1) };
    if m == 0 {
        return sg;
    }
    if ex == 0 && *fl & FPCR_FZ != 0 {
        *fl |= FPSR_IDC;
        return sg;
    }
    let bias1 = (1i32 << (eb1 - 1)) - 1;
    // a half result is never flushed
    round_fp(neg, m, fr1 as i32 - (ex.max(1) - bias1), to, odd, to != 1 && *fl & FPCR_FZ != 0, alt, fl)
}

#[inline(always)]
fn get(b: &[u8; 16], off: usize, n: usize) -> u64 {
    let mut v = 0u64;
    for k in 0..n {
        v |= (b[(off + k) & 15] as u64).wrapping_shl(8 * k as u32);
    }
    v
}
#[inline(always)]
fn put(b: &mut [u8; 16], off: usize, n: usize, v: u64) {
    for k in 0..n {
        b[(off + k) & 15] = v.wrapping_shr(8 * k as u32) as u8;
    }
}

#[inline(never)]
fn run(i: &Insn, src: &[u8; 16], old: [u8; 16], fl: &mut u32) -> [u8; 16] {
    let esz = (i.imm as u32) & 3;
    let n = 1usize << esz;
    let scalar = i.c & 2 != 0;
    let q = i.sf != 0;
    let mut out = [0u8; 16];
    match i.a {
        TO_INT | FROM_INT => {
            let lanes = if scalar { 1 } else { (if q { 16 } else { 8 }) >> esz };
            for k in 0..lanes {
                let v = get(src, k << esz, n);
                let r = if i.a == TO_INT { to_int(v, esz, i.imm2 as u32, i.b, i.c & 1 != 0, fl) } else { from_int(v, esz, i.imm2 as u32, i.c & 1 != 0, fl) };
                put(&mut out, k << esz, n, r);
            }
        }
        FCVTL => {
            let (base, lanes) = (if q { 8 } else { 0 }, 8 >> esz);
            for k in 0..lanes {
                put(&mut out, k << (esz + 1), n * 2, widen(get(src, base + (k << esz), n), esz, fl));
            }
        }
        _ => {
            // FCVTN, FCVTXN: the narrow lanes fill the lower half of Vd, or the upper half (the "2" forms), which leaves the lower half alone
            let narrow_n = n / 2;
            let lanes = if scalar { 1 } else { 8 >> (esz - 1) };
            let base = if q && !scalar { 8 } else { 0 };
            if base != 0 {
                out = old;
            }
            for k in 0..lanes {
                put(&mut out, base + (k << (esz - 1)), narrow_n, narrow(get(src, k << esz, n), esz, i.a == FCVTXN, fl));
            }
        }
    }
    out
}

#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, _m: &mut Mem) -> Flow {
    let src = vr(st, i.rn);
    let old = vr(st, i.rd);
    let mut fl = fp_env(st);
    let out = run(i, &src, old, &mut fl);
    vw(st, i.rd, out);
    fp_done(st, fl);
    Flow::Next
}
