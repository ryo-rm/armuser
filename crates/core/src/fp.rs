// Scalar floating point, and the kernel behind every single and double precision instruction, scalar or vector: moves, arithmetic, compares, conversions, and the derivation of
// the FPSR flags (IOC, DZC, OFC, UFC, IXC, IDC) under the FPCR controls RMode, FZ and DN. The decoder comments in decode.rs give the meaning of a, b, c and imm for each operation.
//
// Everything works on the bits with integer arithmetic. No host floating-point operation, type, comparison, cast or library call is used, so that no result bit and no flag
// depends on the rounding mode, the flush-to-zero mode or the NaN behaviour of the machine the core runs on. An operation unpacks its operands to an exact value (m + t) * 2^g,
// and one routine (rnd) rounds it once, in the mode of FPCR.RMode, and derives the flags from the bits it drops, as FPRoundBase does (Arm DDI 0487, whose pseudocode functions this file names). half.rs is the same design on u16 and u64 and stays a separate
// kernel: a half and its exact sums fit machine words throughout, while the 128-bit values here need the U128 helpers below. The common case of an operation (FPCR all
// clear, normal operands, a normal result) is taken first by a fast path that must return what this kernel returns: see "The fast paths" below.
//
// ARM NaN rules (FPProcessNaN, FPProcessNaNs, FPProcessNaNs3, FPConvertNaN, FPDefaultNaN): an operand NaN is picked by ARM priority (a signalling NaN before a quiet one, in
// operand order) and quieted; an operation with no NaN operand that produces a NaN (inf - inf, 0 * inf, 0 / 0) returns the default NaN; fabs, fneg, fmov and fcsel move bits.
// Underflow is not trapped: UFC needs a result that is tiny before rounding (below the smallest normal number in magnitude) and inexact.
//
// Every routine takes fl, the word of state.rs (fp_env): it ORs the flags it raises into the FPSR bits and reads the FPCR controls from the others.
//   RMode  the one rounding step, the result of an overflow (an infinity or the largest finite number) and the sign of an exact zero sum (negative toward minus infinity).
//          An instruction that names its own rounding (the conversions to an integer, FRINTN and the like) passes that instead.
//   FZ     a denormal operand is read as a zero of its sign and raises IDC; a result that is tiny before rounding is a zero of its sign with UFC alone.
//   DN     every NaN result is the default NaN; a signalling operand still raises IOC.
// The trap enables are RES0 (sys.rs), so no flag ever stops an instruction.
//
// Values travel as bits in a u64: the low 32 bits for a single (const parameter D = false), all 64 for a double (D = true). No path here may panic: the core is linked without the
// panic machinery, so every shift, division and index is written in a form the compiler can prove or that cannot fail.
use crate::decode::Insn;
use crate::state::*;

#[inline(always)]
pub(crate) const fn fbits<const D: bool>() -> u32 {
    if D {
        52
    } else {
        23
    }
}
#[inline(always)]
pub(crate) const fn bias<const D: bool>() -> i32 {
    if D {
        1023
    } else {
        127
    }
}
#[inline(always)]
pub(crate) const fn sign<const D: bool>() -> u64 {
    if D {
        1 << 63
    } else {
        1 << 31
    }
}
#[inline(always)]
pub(crate) const fn expm<const D: bool>() -> u64 {
    if D {
        0x7ff0_0000_0000_0000
    } else {
        0x7f80_0000
    }
}
#[inline(always)]
pub(crate) const fn frac<const D: bool>() -> u64 {
    if D {
        0x000f_ffff_ffff_ffff
    } else {
        0x007f_ffff
    }
}
#[inline(always)]
pub(crate) const fn quiet<const D: bool>() -> u64 {
    if D {
        1 << 51
    } else {
        1 << 22
    }
}
#[inline(always)]
pub(crate) const fn dnan<const D: bool>() -> u64 {
    if D {
        0x7ff8_0000_0000_0000
    } else {
        0x7fc0_0000
    }
}

#[inline(always)]
pub(crate) fn isnan<const D: bool>(u: u64) -> bool {
    (u & expm::<D>()) == expm::<D>() && (u & frac::<D>()) != 0
}
#[inline(always)]
pub(crate) fn issnan<const D: bool>(u: u64) -> bool {
    isnan::<D>(u) && (u & quiet::<D>()) == 0
}
#[inline(always)]
pub(crate) fn isinf<const D: bool>(u: u64) -> bool {
    (u & !sign::<D>()) == expm::<D>()
}
#[inline(always)]
pub(crate) fn iszero<const D: bool>(u: u64) -> bool {
    (u & !sign::<D>()) == 0
}
// FPProcessNaN: quiet a signalling NaN.
#[inline(always)]
pub(crate) fn procnan<const D: bool>(u: u64) -> u64 {
    u | quiet::<D>()
}
// The NaN an operation returns for the NaN operand u: quieted, or the default NaN under FPCR.DN. IOC when it was signalling.
#[inline(always)]
pub(crate) fn nan_result<const D: bool>(u: u64, fl: &mut u32) -> u64 {
    if issnan::<D>(u) {
        *fl |= FPSR_IOC;
    }
    if (*fl & FPCR_DN) != 0 {
        dnan::<D>()
    } else {
        procnan::<D>(u)
    }
}
// FPProcessNaNs and FPProcessNaNs3: the first signalling NaN (Invalid Operation), else the first quiet NaN, as nan_result gives it. None when no operand is a NaN.
pub(crate) fn nans<const D: bool>(ops: &[u64], fl: &mut u32) -> Option<u64> {
    for &o in ops {
        if issnan::<D>(o) {
            return Some(nan_result::<D>(o, fl));
        }
    }
    for &o in ops {
        if isnan::<D>(o) {
            return Some(nan_result::<D>(o, fl));
        }
    }
    None
}
// FPCR.FZ: a denormal operand is read as a zero of its sign, and raises IDC. Every kernel calls this on every operand, so the common case, FZ clear, is one
// test of fl and the rest is out of line, so that each inlined call is one test.
#[inline(always)]
pub(crate) fn fz<const D: bool>(u: u64, fl: &mut u32) -> u64 {
    if (*fl & FPCR_FZ) == 0 {
        return u;
    }
    flushed::<D>(u, fl)
}
#[cold]
#[inline(never)]
fn flushed<const D: bool>(u: u64, fl: &mut u32) -> u64 {
    if (u & expm::<D>()) == 0 && (u & frac::<D>()) != 0 {
        *fl |= FPSR_IDC;
        u & sign::<D>()
    } else {
        u
    }
}
// The exact sum zero of two terms of opposite sign: +0, or -0 when FPCR rounds toward minus infinity.
#[inline(always)]
pub(crate) fn zero_sum<const D: bool>(fl: u32) -> u64 {
    if rmode(fl) == DOWN {
        sign::<D>()
    } else {
        0
    }
}

// A finite non-zero magnitude as m * 2^e.
#[derive(Clone, Copy)]
pub(crate) struct Dyadic {
    pub(crate) m: u64,
    pub(crate) e: i32,
}
#[inline(always)]
pub(crate) fn split<const D: bool>(u: u64) -> Dyadic {
    let be = ((u & expm::<D>()) >> fbits::<D>()) as i32;
    let fr = u & frac::<D>();
    let fb = fbits::<D>() as i32;
    if be != 0 {
        Dyadic { m: fr | (1u64 << fbits::<D>()), e: be - bias::<D>() - fb }
    } else {
        Dyadic { m: fr, e: 1 - bias::<D>() - fb }
    }
}
// m has exactly p bits.
#[inline(always)]
pub(crate) fn norm<const D: bool>(u: u64) -> Dyadic {
    let d = split::<D>(u);
    let sh = d.m.leading_zeros().wrapping_sub(63 - fbits::<D>());
    Dyadic { m: d.m.checked_shl(sh).unwrap_or(0), e: d.e - sh as i32 }
}

// 128-bit unsigned integers for the aligned sum of a product and an addend (a 128-bit shift is a library call on wasm32).
#[derive(Clone, Copy)]
pub(crate) struct U128 {
    pub(crate) hi: u64,
    pub(crate) lo: u64,
}
pub(crate) const ZERO: U128 = U128 { hi: 0, lo: 0 };
// k < 128
pub(crate) fn shl(x: U128, k: u32) -> U128 {
    if k >= 64 {
        U128 { hi: x.lo.wrapping_shl(k - 64), lo: 0 }
    } else if k != 0 {
        U128 { hi: (x.hi << k) | (x.lo >> (64 - k)), lo: x.lo << k }
    } else {
        x
    }
}
// k < 128
pub(crate) fn shr(x: U128, k: u32) -> U128 {
    if k >= 64 {
        U128 { hi: 0, lo: x.hi.wrapping_shr(k - 64) }
    } else if k != 0 {
        U128 { hi: x.hi >> k, lo: (x.lo >> k) | (x.hi << (64 - k)) }
    } else {
        x
    }
}
pub(crate) fn add(a: U128, b: U128) -> U128 {
    let lo = a.lo.wrapping_add(b.lo);
    U128 { hi: a.hi.wrapping_add(b.hi).wrapping_add((lo < a.lo) as u64), lo }
}
pub(crate) fn sub(a: U128, b: U128) -> U128 {
    U128 { hi: a.hi.wrapping_sub(b.hi).wrapping_sub((a.lo < b.lo) as u64), lo: a.lo.wrapping_sub(b.lo) }
}
pub(crate) fn lt(a: U128, b: U128) -> bool {
    if a.hi != b.hi {
        a.hi < b.hi
    } else {
        a.lo < b.lo
    }
}
// x != 0
pub(crate) fn len(x: U128) -> i32 {
    if x.hi != 0 {
        128 - x.hi.leading_zeros() as i32
    } else {
        64 - x.lo.leading_zeros() as i32
    }
}

// a * b in 128 bits from 32-bit limbs. The black box on the partial products keeps LLVM from recognising the pattern as one 128-bit multiply, which wasm32 lowers to a
// library call that the freestanding link refuses.
pub(crate) fn mul_wide(a: u64, b: u64) -> U128 {
    use core::hint::black_box;
    let (al, ah, bl, bh) = (a & M32, a >> 32, b & M32, b >> 32);
    let (ll, lh, hl, hh) = (black_box(al * bl), black_box(al * bh), black_box(ah * bl), black_box(ah * bh));
    let mid = (ll >> 32) + (lh & M32) + (hl & M32);
    U128 { hi: hh + (lh >> 32) + (hl >> 32) + (mid >> 32), lo: ll.wrapping_add(lh << 32).wrapping_add(hl << 32) }
}

// The exact value of n * m + a for finite operands with n and m non-zero (a may be zero) as (M + t) * 2^g, negated when neg, with 0 <= t < 1 and t > 0 only when sticky: the smaller
// operand reached below the 128 bits, where the larger one is far above it. None when the terms cancel exactly.
pub(crate) struct Fused {
    pub(crate) m: U128,
    pub(crate) g: i32,
    pub(crate) sticky: bool,
    pub(crate) neg: bool,
}
pub(crate) fn fused<const D: bool>(n: u64, m: u64, a: u64) -> Option<Fused> {
    let (x, y) = (norm::<D>(n), norm::<D>(m));
    let pr = mul_wide(x.m, y.m); // 2p - 1 or 2p bits
    let ep = x.e + y.e;
    let sp = ((n ^ m) & sign::<D>()) != 0;
    if iszero::<D>(a) {
        return Some(Fused { m: pr, g: ep, sticky: false, neg: sp });
    }
    let sa = (a & sign::<D>()) != 0;
    let c = norm::<D>(a);
    let d = c.e - ep;
    let (aa, bb, g, sa_leads);
    let mut sticky = false;
    if d >= 64 {
        // the addend leads: it sits 64 bits up and the product is shifted down to it
        let k = (d - 64) as u32;
        g = c.e - 64;
        aa = U128 { hi: c.m, lo: 0 };
        bb = if k >= 128 { ZERO } else { shr(pr, k) };
        let back = if k >= 128 { ZERO } else { shl(bb, k) };
        sticky = back.hi != pr.hi || back.lo != pr.lo;
        sa_leads = true;
    } else if d >= 0 {
        g = ep;
        aa = pr;
        bb = shl(U128 { hi: 0, lo: c.m }, d as u32);
        sa_leads = false;
    } else if d >= -20 {
        g = c.e;
        aa = shl(pr, (-d) as u32);
        bb = U128 { hi: 0, lo: c.m };
        sa_leads = false;
    } else {
        // the product leads: 20 guard bits below it, the addend shifted down
        let k = (-d - 20) as u32;
        g = ep - 20;
        aa = shl(pr, 20);
        bb = U128 { hi: 0, lo: if k >= 64 { 0 } else { c.m >> k } };
        sticky = k >= 64 || bb.lo.wrapping_shl(k) != c.m;
        sa_leads = false;
    }
    // The signs of the first term (aa) and the second (bb).
    let (s1, s2) = if sa_leads { (sa, sp) } else { (sp, sa) };
    if s1 == s2 {
        return Some(Fused { m: add(aa, bb), g, sticky, neg: s1 });
    }
    if sticky {
        // A - (B + t) = (A - B - 1) + (1 - t)
        return Some(Fused { m: sub(sub(aa, bb), U128 { hi: 0, lo: 1 }), g, sticky, neg: s1 });
    }
    let (r, neg) = if lt(aa, bb) { (sub(bb, aa), s2) } else { (sub(aa, bb), s1) };
    if (r.hi | r.lo) == 0 {
        return None; // exact cancellation
    }
    Some(Fused { m: r, g, sticky, neg })
}

// Bit k of x (k < 128), and whether any bit below k is set (k <= 128).
pub(crate) fn bit_at(x: U128, k: u32) -> bool {
    (shr(x, k).lo & 1) != 0
}
pub(crate) fn below(x: U128, k: u32) -> bool {
    if k == 0 {
        return false;
    }
    let y = shl(x, 128 - k);
    (y.hi | y.lo) != 0
}

// The rounding modes. The first four are the values of FPCR.RMode; an instruction that rounds to an integer may name any of the five, or CURRENT for the one of FPCR.
pub(crate) const TIE_EVEN: u8 = 0;
pub(crate) const UP: u8 = 1;
pub(crate) const DOWN: u8 = 2;
pub(crate) const TOWARD_ZERO: u8 = 3;
pub(crate) const TIE_AWAY: u8 = 4;
pub(crate) const CURRENT: u8 = 5;
// FPCR.RMode of fl.
#[inline(always)]
pub(crate) fn rmode(fl: u32) -> u8 {
    ((fl & FPCR_RMODE) >> 22) as u8
}
// The mode an instruction names, with CURRENT resolved.
#[inline(always)]
pub(crate) fn mode_of(mode: u8, fl: u32) -> u8 {
    if mode == CURRENT {
        rmode(fl)
    } else {
        mode
    }
}
// Whether the magnitude goes up by one unit of its last kept bit: guard is the first dropped bit, rest whether anything below it is set, odd the last kept bit.
// To nearest even is tested first and alone: it is the mode of nearly every program, and the kernels round once per operation.
#[inline(always)]
pub(crate) fn rounds_up(mode: u8, neg: bool, odd: bool, guard: bool, rest: bool) -> bool {
    if mode == TIE_EVEN {
        return guard && (rest || odd);
    }
    match mode {
        UP => (guard || rest) && !neg,
        DOWN => (guard || rest) && neg,
        TOWARD_ZERO => false,
        _ => guard,
    }
}
// Whether a magnitude beyond the largest finite number becomes an infinity (else it is the largest finite number).
#[inline(always)]
pub(crate) fn overflows_to_inf(mode: u8, neg: bool) -> bool {
    match mode {
        UP => !neg,
        DOWN => neg,
        TOWARD_ZERO => false,
        _ => true,
    }
}
// The result of an overflow, with OFC and IXC.
#[inline(always)]
fn overflow<const D: bool>(neg: bool, fl: &mut u32) -> u64 {
    *fl |= FPSR_OFC | FPSR_IXC;
    let sgn = if neg { sign::<D>() } else { 0 };
    sgn | if overflows_to_inf(rmode(*fl), neg) { expm::<D>() } else { expm::<D>() - 1 }
}

// rnd for a value that fits 64 bits, with the rounding on one word.
#[inline(never)]
pub(crate) fn rnd64<const D: bool>(neg: bool, m: u64, g: i32, sticky: bool, fl: &mut u32) -> u64 {
    let fb = fbits::<D>();
    let p = fb as i32 + 1;
    let emin = 1 - bias::<D>();
    let top = g + 63 - m.leading_zeros() as i32;
    let t = top - (p - 1);
    let floor = emin - fb as i32;
    let q = if t > floor { t } else { floor }; // the weight of the last bit the format keeps at this magnitude
    let s = q - g;
    let (mut mant, guard, lower);
    if s <= 0 {
        mant = m << (-s).clamp(0, 63) as u32;
        guard = false;
        lower = false;
    } else if s > 64 {
        mant = 0;
        guard = false;
        lower = true;
    } else {
        let h = m.checked_shr((s - 1) as u32).unwrap_or(0); // s - 1 < 64
        mant = h >> 1;
        guard = (h & 1) != 0;
        lower = (m & ((1u64 << (s - 1) as u32) - 1)) != 0;
    }
    let sgn = if neg { sign::<D>() } else { 0 };
    if (*fl & FPCR_FZ) != 0 && top < emin {
        *fl |= FPSR_UFC; // flushed: tiny before rounding, exact or not
        return sgn;
    }
    if guard || lower || sticky {
        *fl |= if top < emin { FPSR_IXC | FPSR_UFC } else { FPSR_IXC };
    }
    if rounds_up(rmode(*fl), neg, (mant & 1) != 0, guard, lower || sticky) {
        mant += 1;
    }
    let ef = q + fb as i32 + bias::<D>() - 1; // the biased exponent less one: mant carries the implicit bit
    if ef >= (expm::<D>() >> fb) as i32 {
        return overflow::<D>(neg, fl);
    }
    let bits = ((ef as u64) << fb) + mant;
    if bits >= expm::<D>() {
        return overflow::<D>(neg, fl);
    }
    sgn | bits
}

// The number of the format that the exact value (m + t) * 2^g, negated when neg, rounds to in the mode of FPCR.RMode, with its flags: m != 0, and 0 <= t < 1 with t > 0
// only when sticky. The part of t that counts is below the rounding position whenever that position lies above bit 0 of m (every caller keeps a guard region there).
// IXC for an inexact result, UFC with it when the value is tiny before rounding, OFC with IXC for a magnitude beyond the largest finite number (an infinity or that
// number, as the mode says). Under FPCR.FZ a value that is tiny before rounding is a zero with UFC alone.
#[inline(never)]
pub(crate) fn rnd<const D: bool>(neg: bool, m: U128, g: i32, sticky: bool, fl: &mut u32) -> u64 {
    if m.hi == 0 {
        return rnd64::<D>(neg, m.lo, g, sticky, fl);
    }
    let fb = fbits::<D>();
    let p = fb as i32 + 1;
    let emin = 1 - bias::<D>();
    let top = g + len(m) - 1;
    let t = top - (p - 1);
    let floor = emin - fb as i32;
    let q = if t > floor { t } else { floor }; // the weight of the last bit the format keeps at this magnitude
    let s = q - g;
    let (mut mant, guard, lower);
    if s <= 0 {
        mant = shl(m, (-s).clamp(0, 127) as u32).lo;
        guard = false;
        lower = false;
    } else if s > 128 {
        mant = 0;
        guard = false;
        lower = true;
    } else if s == 128 {
        mant = 0;
        guard = bit_at(m, 127);
        lower = below(m, 127);
    } else {
        mant = shr(m, s as u32).lo;
        guard = bit_at(m, (s - 1) as u32);
        lower = below(m, (s - 1) as u32);
    }
    let sgn = if neg { sign::<D>() } else { 0 };
    if (*fl & FPCR_FZ) != 0 && top < emin {
        *fl |= FPSR_UFC; // flushed: tiny before rounding, exact or not
        return sgn;
    }
    if guard || lower || sticky {
        *fl |= if top < emin { FPSR_IXC | FPSR_UFC } else { FPSR_IXC };
    }
    if rounds_up(rmode(*fl), neg, (mant & 1) != 0, guard, lower || sticky) {
        mant += 1;
    }
    let ef = q + fb as i32 + bias::<D>() - 1; // the biased exponent less one: mant carries the implicit bit
    if ef >= (expm::<D>() >> fb) as i32 {
        return overflow::<D>(neg, fl);
    }
    let bits = ((ef as u64) << fb) + mant;
    if bits >= expm::<D>() {
        return overflow::<D>(neg, fl);
    }
    sgn | bits
}

// ---- The fast paths ----
//
// The common case of an operation is taken before the general kernel: rounding to nearest even (one compare of fl), every operand a normal number, and a result that
// is a normal number after its rounding. The significands are then full, nothing is tiny, nothing overflows, and the only flag is IXC, so the result is packed by one
// fixed sequence (pack). The other controls change nothing in that class, so a program that sets them keeps the fast paths: FPCR.FZ flushes a denormal operand or a
// result that is tiny before its rounding, FPCR.DN replaces a NaN, FPCR.FZ16 is read by half precision only. The compare, which takes denormal operands, asks for
// FZ clear itself. A fast path returns None, with fl untouched, for anything it does not cover, and the kernel below then computes the operation: the kernels define
// every result, and a fast path may only return what its kernel returns. tests/unit/classes/fp_fast.cpp holds them to that: the same instruction under FPCR.AHP,
// which no single or double operation reads and which keeps the fast paths out for that purpose, takes the kernel, and must give the same bits and the same FPSR.

// Rounding to nearest even, and AHP clear.
#[inline(always)]
pub(crate) fn plain(fl: u32) -> bool {
    (fl & (FPCR_RMODE | FPCR_AHP)) == 0
}
// A normal number: the exponent field neither zero nor all ones.
#[inline(always)]
pub(crate) fn normal<const D: bool>(u: u64) -> bool {
    let one = 1u64 << fbits::<D>();
    (u & expm::<D>()).wrapping_sub(one) < expm::<D>() - one
}
// The exponent field, and the significand of a normal number with its implicit bit.
#[inline(always)]
fn expf<const D: bool>(u: u64) -> u64 {
    (u & expm::<D>()) >> fbits::<D>()
}
#[inline(always)]
fn sig<const D: bool>(u: u64) -> u64 {
    (u & frac::<D>()) | (1u64 << fbits::<D>())
}

// The number of sign sgn whose magnitude is (r + t) * 2^(e - bias - 63), rounded to nearest even: r has bit 63 set, e is the exponent field of that bit, and 0 <= t < 1
// with t > 0 exactly when lost. None unless e is a normal exponent with one to spare above, so that a carry out of the significand still gives a finite number; the
// carry reaches the exponent field through the addition. This is rnd64 on the values it accepts, without a variable shift, and without a branch on the dropped
// bits: whether a result rounds up depends on the data, so a branch on it is not predictable.
#[inline(always)]
fn pack<const D: bool>(sgn: u64, e: u64, r: u64, lost: bool, fl: &mut u32) -> Option<u64> {
    let fb = fbits::<D>();
    if e.wrapping_sub(1) >= (expm::<D>() >> fb) - 2 {
        return None;
    }
    let half = 1u64 << (62 - fb); // the first dropped bit
    let tail = r & (half | (half - 1));
    let mant = r >> (63 - fb);
    let up = (tail > half) as u64 | ((tail == half) as u64 & (lost as u64 | mant));
    *fl |= if tail != 0 || lost { FPSR_IXC } else { 0 };
    Some(sgn | (((e - 1) << fb) + mant + up))
}

// x + y for two terms of signs sx and sy: each is at least 2^61 and below 2^63 with at least 10 zero bits at its low end, and its bit 62 has the weight of the
// exponent field ex or ey.
// The smaller exponent is aligned under the larger with the bits that fall off OR-ed into bit 0. Bits fall off only past those 10 zeros, and the sum or difference
// then keeps its leading bit within 3 of where it was, so the OR-ed bit stays below the first dropped bit of the rounding and counts as inexact, never as a tie.
// None for an exact zero (its sign belongs to the kernel) and for a distance between the exponents that a word cannot hold.
#[inline(always)]
fn sum_fast<const D: bool>(sx: u64, x: u64, ex: i64, sy: u64, y: u64, ey: i64, fl: &mut u32) -> Option<u64> {
    let (sb, big, small, e, d) = if ex >= ey { (sx, x, y, ex, ex - ey) } else { (sy, y, x, ey, ey - ex) };
    if d > 63 {
        return None;
    }
    let d = d as u32;
    let cut = small >> d;
    let small = cut | ((cut << d) != small) as u64;
    // The term of the larger exponent can be the smaller one only when nothing fell off.
    let (t, sgn) = if sx == sy {
        (big + small, sb)
    } else if big < small {
        (small - big, sb ^ sign::<D>())
    } else {
        (big - small, sb)
    };
    if t == 0 {
        return None;
    }
    let lz = t.leading_zeros();
    pack::<D>(sgn, (e + 1 - lz as i64) as u64, t.wrapping_shl(lz), false, fl)
}
#[inline(always)]
fn add_fast<const D: bool>(a: u64, b: u64, fl: &mut u32) -> Option<u64> {
    let up = 62 - fbits::<D>();
    sum_fast::<D>(a & sign::<D>(), sig::<D>(a) << up, expf::<D>(a) as i64, b & sign::<D>(), sig::<D>(b) << up, expf::<D>(b) as i64, fl)
}

// The product has its leading bit at 63 or 62 of the high word; what lies below that word is OR-ed into bit 0, which the rounding drops.
#[inline(always)]
fn mul_fast<const D: bool>(a: u64, b: u64, fl: &mut u32) -> Option<u64> {
    let r = if D {
        let p = mul_wide(sig::<D>(a) << 11, sig::<D>(b) << 11);
        p.hi | (p.lo != 0) as u64
    } else {
        (sig::<D>(a) * sig::<D>(b)) << 16
    };
    let lz = r.leading_zeros() as u64 & 1;
    pack::<D>((a ^ b) & sign::<D>(), (expf::<D>(a) + expf::<D>(b) + 1).wrapping_sub(bias::<D>() as u64 + lz), r << lz, false, fl)
}

// One 32-bit digit of a quotient by v >= 2^63, for u < v: floor(u * 2^32 / v) and the remainder u * 2^32 - q * v (Knuth, TAOCP vol. 2, 4.3.1, Algorithm D, step D3, for a divisor of two
// digits). The estimate from the high digit of v is never too small. A step down adds that digit, at least 2^31, to r, so r has 33 bits after at most two steps; and
// q * v <= u * 2^32, which makes q exact, holds as soon as the test fails or r has 33 bits (q is then below 2^32, so q * vl < 2^64 <= r * 2^32).
// The steps stay branches: a divisor with a short significand (an integer, a power of two) never takes one, and a form without branches would compute both steps for every division.
#[inline(always)]
fn digit(u: u64, v: u64) -> Option<(u64, u64)> {
    let (vh, vl) = (v >> 32, v & M32);
    let mut q = u.checked_div(vh)?;
    let mut r = u.wrapping_sub(q.wrapping_mul(vh));
    if (q >> 32) != 0 || q.wrapping_mul(vl) > (r << 32) {
        q = q.wrapping_sub(1);
        r += vh;
        if (r >> 32) == 0 && ((q >> 32) != 0 || q.wrapping_mul(vl) > (r << 32)) {
            q = q.wrapping_sub(1);
        }
    }
    Some((q, (u << 32).wrapping_sub(q.wrapping_mul(v))))
}
// The quotient of the significands times 2^63, which has its leading bit at 63 or 62, with a remainder OR-ed into bit 0.
#[inline(always)]
fn div_fast<const D: bool>(a: u64, b: u64, fl: &mut u32) -> Option<u64> {
    let (x, y) = (sig::<D>(a), sig::<D>(b));
    let r = if D {
        let v = y << 11;
        let (q1, u) = digit(x << 10, v)?;
        let (q0, rem) = digit(u, v)?;
        (q1 << 32) | q0 | (rem != 0) as u64
    } else {
        let n = x << 39;
        let q = n.checked_div(y)?;
        (q << 24) | (q.wrapping_mul(y) != n) as u64
    };
    let lz = r.leading_zeros() as u64 & 1;
    pack::<D>((a ^ b) & sign::<D>(), (expf::<D>(a) + bias::<D>() as u64).wrapping_sub(expf::<D>(b) + lz), r << lz, false, fl)
}

// n * m + a. The product of two singles is exact in one word, so the sum is sum_fast. The product of two doubles takes two words, and the sum is the same
// alignment on 128 bits: the product has 21 zero bits at its low end and the addend 74, so again bits fall off only where the result keeps its leading bit.
#[inline(always)]
fn fma_fast<const D: bool>(n: u64, m: u64, a: u64, fl: &mut u32) -> Option<u64> {
    let (ep, ea) = (expf::<D>(n) as i64 + expf::<D>(m) as i64 + 1 - bias::<D>() as i64, expf::<D>(a) as i64);
    let (sp, sa) = ((n ^ m) & sign::<D>(), a & sign::<D>());
    if !D {
        return sum_fast::<D>(sp, (sig::<D>(n) * sig::<D>(m)) << 15, ep, sa, sig::<D>(a) << 39, ea, fl);
    }
    // bit 126 has the weight of ep in the product and of ea in the addend
    let p = mul_wide(sig::<D>(n) << 11, sig::<D>(m) << 10);
    let x = U128 { hi: sig::<D>(a) << 10, lo: 0 };
    let (sb, big, small, e, d) = if ep >= ea { (sp, p, x, ep, ep - ea) } else { (sa, x, p, ea, ea - ep) };
    if d > 127 {
        return None;
    }
    let d = d as u32;
    let cut = shr(small, d);
    let back = shl(cut, d);
    let small = U128 { hi: cut.hi, lo: cut.lo | (back.hi != small.hi || back.lo != small.lo) as u64 };
    let (t, sgn) = if sp == sa {
        (add(big, small), sb)
    } else if lt(big, small) {
        (sub(small, big), sb ^ sign::<D>())
    } else {
        (sub(big, small), sb)
    };
    if (t.hi | t.lo) == 0 {
        return None;
    }
    let lz = if t.hi != 0 { t.hi.leading_zeros() } else { 64 + t.lo.leading_zeros() };
    let t = shl(t, lz);
    pack::<D>(sgn, (e + 1 - lz as i64) as u64, t.hi, t.lo != 0, fl)
}

// ---- The lanes of a vector form ----
//
// A vector form on four singles is one straight line: the FPCR is tested once (plain), every lane is computed whatever its operands are, without a call or a branch on
// them, and one test at the end tells whether every lane was in the class of the fast paths (normal operands, a normal result). When one was not, nothing is written and
// the caller gives the whole instruction to the kernel, lane by lane. A lane returns the bits of its result, a word that is non-zero when the lane is outside
// the class (the bits then mean nothing), and a word that is non-zero when the result is inexact. Each lane is the fast path of the scalar operation written without
// its branches: the harnesses below prove them equal for every operand.

// On WebAssembly with the feature wasm-float, the lanes of a vector form are those of fp/float.rs instead (fma_lanes and mul_lanes): the same contract,
// computed with the target's floating-point instructions. The scalar fast paths are integer on every target.
#[cfg(all(feature = "wasm-float", target_family = "wasm"))]
mod float;
#[cfg(all(feature = "wasm-relaxed-simd", target_family = "wasm"))]
pub(crate) use float::relaxed_fused;
#[cfg(all(feature = "wasm-float", target_family = "wasm"))]
use float::{fma_lanes, mul_lanes};

// pack::<false> without its branch: the bits, non-zero where pack returns None, non-zero where it raises IXC. r has bit 63 set and nothing was lost below it.
#[cfg(not(all(feature = "wasm-float", target_family = "wasm")))]
#[inline(always)]
fn pack_lane(sgn: u64, e: u64, r: u64) -> (u64, u64, u64) {
    let half = 1u64 << 39;
    let tail = r & (half | (half - 1));
    let mant = r >> 40;
    let up = (tail > half) as u64 | ((tail == half) as u64 & mant);
    (sgn | (e.wrapping_sub(1) << 23).wrapping_add(mant).wrapping_add(up), (e.wrapping_sub(1) >= 253) as u64, tail)
}
// x * y + acc on singles: fma_fast::<false>, which is sum_fast on the exact product.
#[cfg(not(all(feature = "wasm-float", target_family = "wasm")))]
#[inline(always)]
fn fma_lane(x: u64, y: u64, acc: u64) -> (u64, u64, u64) {
    const S: u64 = 1 << 31;
    let out = !(normal::<false>(x) && normal::<false>(y) && normal::<false>(acc)) as u64;
    let (ep, ea) = (expf::<false>(x) as i64 + expf::<false>(y) as i64 + 1 - 127, expf::<false>(acc) as i64);
    let (sp, sa) = ((x ^ y) & S, acc & S);
    let (p, a) = ((sig::<false>(x) * sig::<false>(y)) << 15, sig::<false>(acc) << 39);
    let d = ep - ea;
    let (big, small, e, sb) = if d >= 0 { (p, a, ep, sp) } else { (a, p, ea, sa) };
    let d = d.unsigned_abs();
    let far = (d > 63) as u64;
    let d = (d & 63) as u32;
    let cut = small >> d;
    let small = cut | ((cut << d) != small) as u64;
    // big + small, or big - small as a two's complement sum; a negative difference (the term of the larger exponent was the smaller one) is negated.
    let sub = (sp ^ sa) >> 31;
    let mask = sub.wrapping_neg();
    let t = big.wrapping_add(small ^ mask).wrapping_add(sub);
    let neg = (((t as i64) >> 63) as u64) & mask;
    let t = (t ^ neg).wrapping_sub(neg);
    let lz = t.leading_zeros() & 63;
    let (r, tiny, tail) = pack_lane(sb ^ (neg & S), (e + 1 - lz as i64) as u64, t << lz);
    (r, out | far | (t == 0) as u64 | tiny, tail)
}
// x * y on singles: mul_fast::<false>.
#[cfg(not(all(feature = "wasm-float", target_family = "wasm")))]
#[inline(always)]
fn mul_lane(x: u64, y: u64) -> (u64, u64, u64) {
    let out = !(normal::<false>(x) && normal::<false>(y)) as u64;
    let r = (sig::<false>(x) * sig::<false>(y)) << 16;
    let lz = (r >> 63) ^ 1;
    let (r, tiny, tail) = pack_lane((x ^ y) & (1 << 31), (expf::<false>(x) + expf::<false>(y) + 1).wrapping_sub(127 + lz), r << lz);
    (r, out | tiny, tail)
}
// The four singles (q) or the two of the low half that op makes of the lanes of a, b and c, register halves: the halves of the result and whether a lane was inexact,
// or None when a lane is outside the class. Without q the high half of the result is zero.
#[cfg(not(all(feature = "wasm-float", target_arch = "wasm32")))]
#[inline(always)]
fn lanes(q: bool, a: (u64, u64), b: (u64, u64), c: (u64, u64), op: impl Fn(u64, u64, u64) -> (u64, u64, u64)) -> Option<(u64, u64, bool)> {
    let (r0, o0, t0) = op(a.0 & M32, b.0 & M32, c.0 & M32);
    let (r1, o1, t1) = op(a.0 >> 32, b.0 >> 32, c.0 >> 32);
    let (mut hi, mut out, mut tail) = (0, o0 | o1, t0 | t1);
    if q {
        let (r2, o2, t2) = op(a.1 & M32, b.1 & M32, c.1 & M32);
        let (r3, o3, t3) = op(a.1 >> 32, b.1 >> 32, c.1 >> 32);
        hi = r2 | (r3 << 32);
        out |= o2 | o3;
        tail |= t2 | t3;
    }
    if out != 0 {
        return None;
    }
    Some((r0 | (r1 << 32), hi, tail != 0))
}
// Every lane of an instruction by fma_lane or by mul_lane.
#[cfg(not(all(feature = "wasm-float", target_family = "wasm")))]
#[inline(always)]
fn fma_lanes(q: bool, a: (u64, u64), b: (u64, u64), c: (u64, u64)) -> Option<(u64, u64, bool)> {
    lanes(q, a, b, c, fma_lane)
}
#[cfg(not(all(feature = "wasm-float", target_family = "wasm")))]
#[inline(always)]
fn mul_lanes(q: bool, a: (u64, u64), b: (u64, u64)) -> Option<(u64, u64, bool)> {
    lanes(q, a, b, (0, 0), |x, y, _| mul_lane(x, y))
}
// Vd = Vd + (Vn ^ neg) * m on single lanes (FMLA; FMLS with neg the sign bits of the lanes), or Vd = Vn * m (mul: FMUL). m holds the multiplier of each lane: the
// halves of Vm, or its element in every lane. True when the instruction is done; false, with nothing written, when the kernel has to compute it.
#[inline(always)]
pub(crate) fn vector_singles(st: &mut CpuState, rd: u8, rn: u8, m: (u64, u64), neg: u64, q: bool, mul: bool) -> bool {
    let fl = fp_env(st);
    if !plain(fl) {
        return false;
    }
    let (n0, n1) = vr2(st, rn);
    let done = if mul { mul_lanes(q, (n0, n1), m) } else { fma_lanes(q, (n0 ^ neg, n1 ^ neg), m, vr2(st, rd)) };
    let Some((lo, hi, inexact)) = done else { return false };
    fp_done(st, if inexact { fl | FPSR_IXC } else { fl });
    vw2(st, rd, lo, hi);
    true
}
// A single in the four lanes of a register: the element of a by-element form as the multiplier of every lane.
#[inline(always)]
pub(crate) fn every_lane(y: u64) -> (u64, u64) {
    let y = (y & M32) | (y << 32);
    (y, y)
}
// Bit 31 of both singles of a register half: what negates the lanes of Vn for FMLS.
pub(crate) const SIGNS_OF_SINGLES: u64 = 0x8000_0000_8000_0000;

// a + b for finite non-zero a and b, in one word: the smaller magnitude is aligned under the larger one with 10 guard bits, and whatever falls off its end is OR-ed into the last
// bit. Only an alignment of more than 10 bits loses anything, and then the sum or difference keeps at least 62 bits, so the jammed bit stays far below the rounding position.
fn add_finite<const D: bool>(a: u64, b: u64, fl: &mut u32) -> u64 {
    let (a, b) = if (a & !sign::<D>()) >= (b & !sign::<D>()) { (a, b) } else { (b, a) };
    let (x, y) = (split::<D>(a), split::<D>(b));
    let d = (x.e - y.e) as u32;
    let small = y.m << 10;
    let small = if d >= 64 { 1 } else { (small >> d) | ((small & ((1u64 << d) - 1)) != 0) as u64 };
    let big = x.m << 10;
    let r = if (a ^ b) & sign::<D>() != 0 { big - small } else { big + small };
    if r == 0 {
        return zero_sum::<D>(*fl); // exact cancellation
    }
    rnd64::<D>((a & sign::<D>()) != 0, r, x.e - 10, false, fl)
}

// FPMulAdd: n * m + a with one rounding. The negations of FMSUB, FNMADD and FNMSUB are already applied to the operand bits.
#[inline(never)]
pub(crate) fn fma<const D: bool>(n: u64, m: u64, a: u64, fl: &mut u32) -> u64 {
    if plain(*fl) && normal::<D>(n) && normal::<D>(m) && normal::<D>(a) {
        if let Some(r) = fma_fast::<D>(n, m, a, fl) {
            return r;
        }
    }
    fma_kernel::<D>(n, m, a, fl)
}
#[inline(never)]
fn fma_kernel<const D: bool>(n: u64, m: u64, a: u64, fl: &mut u32) -> u64 {
    let (n, m, a) = if (*fl & FPCR_FZ) != 0 { (flushed::<D>(n, fl), flushed::<D>(m, fl), flushed::<D>(a, fl)) } else { (n, m, a) };
    let invalid = (isinf::<D>(n) && iszero::<D>(m)) || (iszero::<D>(n) && isinf::<D>(m));
    if invalid && isnan::<D>(a) && !issnan::<D>(a) {
        // a quiet NaN addend with 0 * inf: default NaN and Invalid Operation, before FPProcessNaNs3
        *fl |= FPSR_IOC;
        return dnan::<D>();
    }
    if let Some(x) = nans::<D>(&[a, n, m], fl) {
        return x; // the ARM ARM passes the addend first: it wins over the multiplicands
    }
    if invalid {
        *fl |= FPSR_IOC;
        return dnan::<D>();
    }
    let ps = (n ^ m) & sign::<D>();
    let sa = a & sign::<D>();
    if isinf::<D>(n) || isinf::<D>(m) {
        if isinf::<D>(a) && sa != ps {
            *fl |= FPSR_IOC;
            return dnan::<D>();
        }
        return ps | expm::<D>();
    }
    if isinf::<D>(a) {
        return a;
    }
    if iszero::<D>(n) || iszero::<D>(m) {
        // an exact zero product: the sum is the addend, or a zero whose sign is that of both operands when they agree
        if iszero::<D>(a) {
            return if ps == sa { a } else { zero_sum::<D>(*fl) };
        }
        return a;
    }
    match fused::<D>(n, m, a) {
        Some(f) => rnd::<D>(f.neg, f.m, f.g, f.sticky, fl),
        None => zero_sum::<D>(*fl), // exact cancellation
    }
}

// op: 0 fmul, 1 fdiv, 2 fadd, 3 fsub
#[inline(always)]
pub(crate) fn arith<const D: bool>(op: u8, a: u64, b: u64, fl: &mut u32) -> u64 {
    if plain(*fl) && normal::<D>(a) && normal::<D>(b) {
        let r = match op {
            0 => mul_fast::<D>(a, b, fl),
            1 => div_fast::<D>(a, b, fl),
            2 => add_fast::<D>(a, b, fl),
            _ => add_fast::<D>(a, b ^ sign::<D>(), fl),
        };
        if let Some(r) = r {
            return r;
        }
    }
    arith_kernel::<D>(op, a, b, fl)
}
#[inline(never)]
fn arith_kernel<const D: bool>(op: u8, a: u64, b: u64, fl: &mut u32) -> u64 {
    let (a, b) = if (*fl & FPCR_FZ) != 0 { (flushed::<D>(a, fl), flushed::<D>(b, fl)) } else { (a, b) };
    if isnan::<D>(a) || isnan::<D>(b) {
        if let Some(n) = nans::<D>(&[a, b], fl) {
            return n;
        }
    }
    let b = if op == 3 { b ^ sign::<D>() } else { b };
    let s = (a ^ b) & sign::<D>();
    match op {
        2 | 3 => {
            if isinf::<D>(a) || isinf::<D>(b) {
                if isinf::<D>(a) && isinf::<D>(b) && (a ^ b) & sign::<D>() != 0 {
                    *fl |= FPSR_IOC;
                    return dnan::<D>();
                }
                return if isinf::<D>(a) { a } else { b };
            }
            if iszero::<D>(a) {
                return if iszero::<D>(b) && (a ^ b) & sign::<D>() != 0 { zero_sum::<D>(*fl) } else { b };
            }
            if iszero::<D>(b) {
                return a;
            }
            add_finite::<D>(a, b, fl)
        }
        0 => {
            if (isinf::<D>(a) && iszero::<D>(b)) || (iszero::<D>(a) && isinf::<D>(b)) {
                *fl |= FPSR_IOC;
                return dnan::<D>();
            }
            if isinf::<D>(a) || isinf::<D>(b) {
                return s | expm::<D>();
            }
            if iszero::<D>(a) || iszero::<D>(b) {
                return s;
            }
            let (x, y) = (norm::<D>(a), norm::<D>(b));
            let pr = if D { mul_wide(x.m, y.m) } else { U128 { hi: 0, lo: x.m * y.m } };
            rnd::<D>(s != 0, pr, x.e + y.e, false, fl)
        }
        _ => {
            if (isinf::<D>(a) && isinf::<D>(b)) || (iszero::<D>(a) && iszero::<D>(b)) {
                *fl |= FPSR_IOC;
                return dnan::<D>();
            }
            if isinf::<D>(a) {
                return s | expm::<D>();
            }
            if isinf::<D>(b) {
                return s;
            }
            if iszero::<D>(b) {
                *fl |= FPSR_DZC;
                return s | expm::<D>();
            }
            if iszero::<D>(a) {
                return s;
            }
            let (x, y) = (norm::<D>(a), norm::<D>(b));
            // k extra quotient bits: the quotient of two p-bit integers, scaled by 2^k, has at least p + 2 bits, so that the rounding position lies above bit 0.
            let k = fbits::<D>() + 3;
            // The quotient comes in chunks: the remainder is below y.m < 2^p, so r << chunk stays below 2^64.
            let chunk = 63 - fbits::<D>();
            let mut q = x.m.checked_div(y.m).unwrap_or(0);
            let mut r = x.m.checked_rem(y.m).unwrap_or(0);
            let mut left = k;
            while left > 0 {
                let sh = if left < chunk { left } else { chunk };
                r <<= sh;
                q = (q << sh) + r.checked_div(y.m).unwrap_or(0);
                r = r.checked_rem(y.m).unwrap_or(0);
                left -= sh;
            }
            rnd::<D>(s != 0, U128 { hi: 0, lo: q }, x.e - y.e - k as i32, r != 0, fl)
        }
    }
}

// kind: 0 fmadd, 1 fmsub, 2 fnmadd, 3 fnmsub
#[inline(always)]
pub(crate) fn madd<const D: bool>(kind: u8, mut n: u64, m: u64, mut a: u64, fl: &mut u32) -> u64 {
    if kind == 1 || kind == 2 {
        n ^= sign::<D>(); // op1_neg = o0 != o1
    }
    if kind >= 2 {
        a ^= sign::<D>(); // opa_neg = o1
    }
    fma::<D>(n, m, a, fl)
}

// Floor square root by bit recurrence, used only to build SQRT_SEED at compile time.
const fn isqrt_const(n: u64) -> u64 {
    let (mut n, mut r, mut bit) = (n, 0u64, 1u64 << 62);
    while bit > n {
        bit >>= 2;
    }
    while bit != 0 {
        if n >= r + bit {
            n -= r + bit;
            r = (r >> 1) + bit;
        } else {
            r >>= 1;
        }
        bit >>= 2;
    }
    r
}
static SQRT_SEED: [u32; 192] = {
    let mut t = [0u32; 192];
    let mut i = 0;
    while i < 192 {
        t[i] = isqrt_const(((64 + i as u64) << 56) + (1 << 55)) as u32;
        i += 1;
    }
    t
};
// The floor of the square root of n, for n >= 2^62. The seed is the root of the middle of the interval that the top 8 bits of n select, which is within 2^-7 of the root; two
// Newton steps (each one 64-bit division) bring the error to a few units, and the last loops settle it exactly.
fn isqrt64(n: u64) -> u64 {
    let mut x = match SQRT_SEED.get(((n >> 56) as usize).wrapping_sub(64)) {
        Some(&s) => s as u64,
        None => 0xffff_ffff,
    };
    for _ in 0..2 {
        x = (x + n.checked_div(x).unwrap_or(0)) >> 1;
    }
    x = x.clamp(1, 0xffff_ffff);
    for _ in 0..4 {
        if x * x <= n {
            break;
        }
        x -= 1;
    }
    for _ in 0..4 {
        if x == 0xffff_ffff || (x + 1) * (x + 1) > n {
            break;
        }
        x += 1;
    }
    x
}

// The correctly rounded square root. The radicand is m * 2^k with its top bit at bit 126 or 127; its high 64 bits give the first 32 bits of the root (isqrt64) and one division of
// the remainder gives 23 more (Zimmermann, Karatsuba Square Root, INRIA Research Report 3805, 1999). That is the root s of R2 = radicand >> 18, which has 55 bits: the root of the full radicand is s plus a fraction that is not zero exactly when
// the root of R2 is inexact or a dropped bit of the radicand is set.
pub(crate) fn sqrt<const D: bool>(u: u64, fl: &mut u32) -> u64 {
    let u = fz::<D>(u, fl);
    if isnan::<D>(u) {
        return nan_result::<D>(u, fl);
    }
    if iszero::<D>(u) {
        return u;
    }
    if (u & sign::<D>()) != 0 {
        *fl |= FPSR_IOC;
        return dnan::<D>();
    }
    if isinf::<D>(u) {
        return u;
    }
    let d = norm::<D>(u);
    let (mut m, mut e) = (d.m, d.e);
    if (e & 1) != 0 {
        m <<= 1;
        e -= 1;
    }
    let l = 64 - m.leading_zeros();
    let k = (128 - l) & !1;
    let rad = shl(U128 { hi: 0, lo: m }, k);
    let r1 = isqrt64(rad.hi);
    let rem1 = rad.hi - r1 * r1; // at most 2 * r1
    let num = (rem1 << 23) | (rad.lo >> 41);
    let mut s = (r1 << 23) + num.checked_div(r1 << 1).unwrap_or(0); // too large by at most 1
    let r2 = shr(rad, 18);
    let mut sq = mul_wide(s, s);
    if lt(r2, sq) {
        s -= 1;
        sq = mul_wide(s, s);
    }
    let rem = sub(r2, sq);
    let sticky = (rem.hi | rem.lo) != 0 || (rad.lo & 0x3_ffff) != 0;
    let g = (e - k as i32 + 18) / 2;
    // The fast path: the root is a normal number, so only the FPCR decides. s is the root of r2, which is at least 2^108, so it has 55 bits.
    if plain(*fl) {
        let lz = s.leading_zeros();
        if let Some(r) = pack::<D>(0, (g + 63 - lz as i32 + bias::<D>()) as u64, s.wrapping_shl(lz), sticky, fl) {
            return r;
        }
    }
    rnd::<D>(false, U128 { hi: 0, lo: s }, g, sticky, fl)
}

// FPConvertNaN (fcvt d to s, s to d): sign kept, quiet bit set, fraction truncated or widened. The default NaN under FPCR.DN.
#[inline(always)]
pub(crate) fn cvt_nan_d2s(d: u64) -> u64 {
    ((d >> 63) << 31) | 0x7fc0_0000 | ((d >> 29) & 0x3f_ffff)
}
#[inline(always)]
pub(crate) fn cvt_nan_s2d(s: u64) -> u64 {
    ((s >> 31) << 63) | 0x7ff8_0000_0000_0000 | ((s & 0x3f_ffff) << 29)
}
pub(crate) fn cvt_d2s(d: u64, fl: &mut u32) -> u64 {
    // The fast path: a normal double that is a normal single after the rounding. 896 is the difference of the biases.
    if plain(*fl) && normal::<true>(d) {
        if let Some(r) = pack::<false>((d >> 32) & sign::<false>(), expf::<true>(d).wrapping_sub(896), sig::<true>(d) << 11, false, fl) {
            return r;
        }
    }
    let d = fz::<true>(d, fl);
    if isnan::<true>(d) {
        if issnan::<true>(d) {
            *fl |= FPSR_IOC;
        }
        return if (*fl & FPCR_DN) != 0 { dnan::<false>() } else { cvt_nan_d2s(d) };
    }
    let s = (d >> 32) & sign::<false>();
    if isinf::<true>(d) {
        return s | expm::<false>();
    }
    if iszero::<true>(d) {
        return s;
    }
    let x = split::<true>(d);
    rnd::<false>(s != 0, U128 { hi: 0, lo: x.m }, x.e, false, fl)
}
pub(crate) fn cvt_s2d(s: u64, fl: &mut u32) -> u64 {
    // The fast path: a normal single is the same number as a normal double, exactly.
    if plain(*fl) && normal::<false>(s) {
        return ((s & sign::<false>()) << 32) | ((expf::<false>(s) + 896) << 52) | ((s & frac::<false>()) << 29);
    }
    let s = fz::<false>(s, fl);
    if isnan::<false>(s) {
        if issnan::<false>(s) {
            *fl |= FPSR_IOC;
        }
        return if (*fl & FPCR_DN) != 0 { dnan::<true>() } else { cvt_nan_s2d(s) };
    }
    let sg = (s & sign::<false>()) << 32;
    if isinf::<false>(s) {
        return sg | expm::<true>();
    }
    if iszero::<false>(s) {
        return sg;
    }
    let x = split::<false>(s);
    rnd::<true>(sg != 0, U128 { hi: 0, lo: x.m }, x.e, false, fl)
}

// The order of two numbers that are not NaNs: -1, 0 or 1. The zeros of both signs are equal.
#[inline(always)]
pub(crate) fn cmp<const D: bool>(a: u64, b: u64) -> i32 {
    if iszero::<D>(a) && iszero::<D>(b) {
        return 0;
    }
    let (na, nb) = ((a & sign::<D>()) != 0, (b & sign::<D>()) != 0);
    if na != nb {
        return if na { -1 } else { 1 };
    }
    let (x, y) = (a & !sign::<D>(), b & !sign::<D>());
    let o = if x < y {
        -1
    } else if x > y {
        1
    } else {
        0
    };
    if na {
        -o
    } else {
        o
    }
}

// NZCV of a comparison. FCMPE and FCCMPE (signal) raise Invalid Operation on any NaN, FCMP and FCCMP on a signalling NaN only.
#[inline(always)]
pub(crate) fn cmp_flags<const D: bool>(ua: u64, ub: u64, signal: bool, fl: &mut u32) -> u32 {
    // The fast path: with no NaN, the order is that of the magnitudes carrying their signs as integers, where both zeros are 0.
    let (x, y) = (ua & !sign::<D>(), ub & !sign::<D>());
    if plain(*fl) && (*fl & FPCR_FZ) == 0 && x <= expm::<D>() && y <= expm::<D>() {
        let (ma, mb) = (((x != ua) as u64).wrapping_neg(), ((y != ub) as u64).wrapping_neg());
        let (p, q) = ((x ^ ma).wrapping_sub(ma) as i64, (y ^ mb).wrapping_sub(mb) as i64);
        // N for less, Z C for equal, C for greater, without a branch on the order
        return (((p < q) as u32) << 31) | (((p == q) as u32) << 30) | (((p >= q) as u32) << 29);
    }
    let (ua, ub) = (fz::<D>(ua, fl), fz::<D>(ub, fl));
    if isnan::<D>(ua) || isnan::<D>(ub) {
        if signal || issnan::<D>(ua) || issnan::<D>(ub) {
            *fl |= FPSR_IOC;
        }
        return 0x3000_0000; // C V
    }
    match cmp::<D>(ua, ub) {
        0 => 0x6000_0000,  // Z C
        -1 => 0x8000_0000, // N
        _ => 0x2000_0000,  // C
    }
}

// SCVTF and UCVTF from a general register (32 bits unless sf), read as a fixed-point number with fb fraction bits (0 to 64; 0 is an integer). Returns the bits of a double or of a single.
pub(crate) fn from_int(mut v: u64, sf: bool, uns: bool, dbl: bool, fb: i32, fl: &mut u32) -> u64 {
    if !sf {
        v = if uns { v & M32 } else { v as i32 as i64 as u64 };
    }
    let (neg, mag) = if !uns && (v as i64) < 0 { (true, 0u64.wrapping_sub(v)) } else { (false, v) };
    if mag == 0 {
        return 0;
    }
    // The fast path: an integer of 64 bits with at most 64 fraction bits is a normal number in either format, so only the FPCR decides.
    if plain(*fl) {
        let lz = mag.leading_zeros();
        let (sgn, r, e) = (neg as u64, mag.wrapping_shl(lz), 63 - lz as i64 - fb as i64);
        let fast = if dbl {
            pack::<true>(sgn << 63, (e + bias::<true>() as i64) as u64, r, false, fl)
        } else {
            pack::<false>(sgn << 31, (e + bias::<false>() as i64) as u64, r, false, fl)
        };
        if let Some(r) = fast {
            return r;
        }
    }
    let m = U128 { hi: 0, lo: mag };
    if dbl {
        rnd::<true>(neg, m, -fb, false, fl)
    } else {
        rnd::<false>(neg, m, -fb, false, fl)
    }
}

// FPToFixed: the bits of a single or a double times 2^fb (0 to 64), rounded to an integer by mode (TIE_EVEN to TIE_AWAY above) and saturated to the signed or unsigned range of 32
// bits, or 64 with sf. A NaN gives 0 and a value out of range the nearest end of the range, both with IOC and no IXC; an inexact value in range is IXC. The result is the low 32 bits
// of the register for a 32-bit destination.
pub(crate) fn to_fixed<const D: bool>(bits: u64, fb: i32, mode: u8, sf: bool, uns: bool, fl: &mut u32) -> u64 {
    if plain(*fl) && normal::<D>(bits) {
        if let Some(r) = to_fixed_fast::<D>(bits, fb, mode, sf, uns, fl) {
            return r;
        }
    }
    to_fixed_kernel::<D>(bits, fb, mode, sf, uns, fl)
}
// The fast path of to_fixed: a normal number whose integer part stays below the sign bit of the destination, so that nothing saturates. A magnitude that reaches the
// sign bit, by its size or by the rounding, and a negative value that does not round to zero in an unsigned destination go to the kernel.
#[inline(always)]
fn to_fixed_fast<const D: bool>(bits: u64, fb: i32, mode: u8, sf: bool, uns: bool, fl: &mut u32) -> Option<u64> {
    let n: i32 = if sf { 64 } else { 32 };
    let neg = (bits & sign::<D>()) != 0;
    let m = sig::<D>(bits);
    // the weight of the last bit of the significand
    let e = expf::<D>(bits) as i32 - bias::<D>() - fbits::<D>() as i32 + fb;
    let (q, half, sticky) = if e >= 0 {
        if e > n - 2 - fbits::<D>() as i32 {
            return None;
        }
        (m << e as u32, false, false)
    } else {
        // a significand has at most 53 bits: a shift of 63 gives what every longer one gives, no integer part, no half, and something below it
        let s = if e < -63 { 63 } else { (-e) as u32 };
        (m >> s, ((m >> (s - 1)) & 1) != 0, (m & ((1u64 << (s - 1)) - 1)) != 0)
    };
    let mag = q + rounds_up(mode_of(mode, *fl), neg, (q & 1) != 0, half, sticky) as u64;
    if (mag >> (n - 1) as u32) != 0 || (uns && neg && mag != 0) {
        return None;
    }
    if half || sticky {
        *fl |= FPSR_IXC;
    }
    Some((if neg { mag.wrapping_neg() } else { mag }) & if sf { u64::MAX } else { M32 })
}
fn to_fixed_kernel<const D: bool>(bits: u64, fb: i32, mode: u8, sf: bool, uns: bool, fl: &mut u32) -> u64 {
    let bits = fz::<D>(bits, fl);
    let neg = (bits & sign::<D>()) != 0;
    let mask = if sf { u64::MAX } else { M32 };
    // lim is the largest magnitude of the result; sat is the result for a value beyond it
    let (lim, sat) = if uns {
        if neg {
            (0, 0)
        } else {
            (mask, mask)
        }
    } else if neg {
        (mask / 2 + 1, (mask / 2 + 1).wrapping_neg() & mask)
    } else {
        (mask / 2, mask / 2)
    };
    if isnan::<D>(bits) {
        *fl |= FPSR_IOC;
        return 0;
    }
    if isinf::<D>(bits) {
        *fl |= FPSR_IOC;
        return sat;
    }
    let x = split::<D>(bits);
    if x.m == 0 {
        return 0;
    }
    let e = x.e + fb;
    let (q, half, sticky) = if e >= 0 {
        if e as u32 > x.m.leading_zeros() {
            *fl |= FPSR_IOC;
            return sat;
        }
        (x.m << e as u32, false, false)
    } else if e <= -54 {
        (0, false, true) // below 2^-1 for a significand under 2^53
    } else {
        let s = (-e) as u32;
        (x.m >> s, ((x.m >> (s - 1)) & 1) != 0, (x.m & ((1u64 << (s - 1)) - 1)) != 0)
    };
    let inexact = half || sticky;
    let inc = rounds_up(mode_of(mode, *fl), neg, (q & 1) != 0, half, sticky);
    let mag = match q.checked_add(inc as u64) {
        Some(v) if v <= lim => v,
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

// Lane 0 of Vn as a double or a single (the low 32 bits), and writes that clear the rest of the register.
#[inline(always)]
pub(crate) fn rd(st: &CpuState, n: u8) -> u64 {
    vr2(st, n).0
}
#[inline(always)]
pub(crate) fn rds(st: &CpuState, n: u8) -> u64 {
    rd(st, n) & M32
}
#[inline(always)]
pub(crate) fn wr(st: &mut CpuState, n: u8, u: u64) {
    vw2(st, n, u, 0)
}

#[inline(never)]
pub fn fmovr(i: &Insn, st: &mut CpuState) -> Flow {
    let v = if i.a != 0 { rd(st, i.rn) } else { rds(st, i.rn) };
    wr(st, i.rd, v);
    Flow::Next
}
#[inline(never)]
pub fn fmovi(i: &Insn, st: &mut CpuState) -> Flow {
    wr(st, i.rd, i.imm as u64);
    Flow::Next
}
#[inline(never)]
pub fn fmov_fg(i: &Insn, st: &mut CpuState) -> Flow {
    let x = rz(st, i.rn);
    wr(st, i.rd, if i.sf != 0 { x } else { x & M32 });
    Flow::Next
}
// fmov Vd.D[1], Xn: the lower half stays.
#[inline(never)]
pub fn fmov_tfg(i: &Insn, st: &mut CpuState) -> Flow {
    let (lo, _) = vr2(st, i.rd);
    let x = rz(st, i.rn);
    vw2(st, i.rd, lo, x);
    Flow::Next
}
#[inline(never)]
pub fn fmov_tgf(i: &Insn, st: &mut CpuState) -> Flow {
    let (_, hi) = vr2(st, i.rn);
    wz(st, i.rd, hi);
    Flow::Next
}
#[inline(never)]
pub fn fmov_gf(i: &Insn, st: &mut CpuState) -> Flow {
    let v = rd(st, i.rn);
    wz(st, i.rd, if i.sf != 0 { v } else { v & M32 });
    Flow::Next
}
#[inline(never)]
pub fn farith(i: &Insn, st: &mut CpuState) -> Flow {
    let (a, b) = (rd(st, i.rn), rd(st, i.rm));
    let mut fl = fp_env(st);
    let r = if i.a != 0 { arith::<true>(i.b, a, b, &mut fl) } else { arith::<false>(i.b, a & M32, b & M32, &mut fl) };
    fp_done(st, fl);
    wr(st, i.rd, r);
    Flow::Next
}
#[inline(never)]
pub fn fun(i: &Insn, st: &mut CpuState) -> Flow {
    let d = i.a != 0;
    let u = rd(st, i.rn);
    let fl = &mut fp_env(st);
    let r = match i.b {
        0 => {
            if d {
                u & !sign::<true>()
            } else {
                u & M32 & !sign::<false>()
            }
        }
        1 => {
            if d {
                u ^ sign::<true>()
            } else {
                (u & M32) ^ sign::<false>()
            }
        }
        2 => cvt_d2s(u, fl),
        3 => cvt_s2d(u & M32, fl),
        _ => {
            if d {
                sqrt::<true>(u, fl)
            } else {
                sqrt::<false>(u & M32, fl)
            }
        }
    };
    fp_done(st, *fl);
    wr(st, i.rd, r);
    Flow::Next
}
// b: compare with +0.0; c: FCMPE
#[inline(never)]
pub fn fcmp(i: &Insn, st: &mut CpuState) -> Flow {
    let (a, b) = (rd(st, i.rn), if i.b != 0 { 0 } else { rd(st, i.rm) });
    let mut fl = fp_env(st);
    let f = if i.a != 0 { cmp_flags::<true>(a, b, i.c != 0, &mut fl) } else { cmp_flags::<false>(a & M32, b & M32, i.c != 0, &mut fl) };
    fp_done(st, fl);
    set_nzcv(st, f);
    Flow::Next
}
// imm: FCCMPE. Nothing is compared, and no flag is raised, when the condition fails.
#[inline(never)]
pub fn fccmp(i: &Insn, st: &mut CpuState) -> Flow {
    if cond_holds(st.pstate, i.b) {
        let (a, b) = (rd(st, i.rn), rd(st, i.rm));
        let mut fl = fp_env(st);
        let f = if i.a != 0 { cmp_flags::<true>(a, b, i.imm != 0, &mut fl) } else { cmp_flags::<false>(a & M32, b & M32, i.imm != 0, &mut fl) };
        fp_done(st, fl);
        set_nzcv(st, f);
    } else {
        set_nzcv(st, (i.c as u32) << 28);
    }
    Flow::Next
}
#[inline(never)]
pub fn fcsel(i: &Insn, st: &mut CpuState) -> Flow {
    let src = if cond_holds(st.pstate, i.b) { i.rn } else { i.rm };
    let v = if i.a != 0 { rd(st, src) } else { rds(st, src) };
    wr(st, i.rd, v);
    Flow::Next
}
#[inline(never)]
pub fn fmadd(i: &Insn, st: &mut CpuState) -> Flow {
    let (n, m, a) = (rd(st, i.rn), rd(st, i.rm), rd(st, i.ra));
    let mut fl = fp_env(st);
    let r = if i.a != 0 { madd::<true>(i.b, n, m, a, &mut fl) } else { madd::<false>(i.b, n & M32, m & M32, a & M32, &mut fl) };
    fp_done(st, fl);
    wr(st, i.rd, r);
    Flow::Next
}
// b: unsigned; imm: fraction bits of a fixed-point source
#[inline(never)]
pub fn scvtf(i: &Insn, st: &mut CpuState) -> Flow {
    let mut fl = fp_env(st);
    let r = from_int(rz(st, i.rn), i.sf != 0, i.b != 0, i.a != 0, i.imm as i32, &mut fl);
    fp_done(st, fl);
    wr(st, i.rd, if i.a != 0 { r } else { r & M32 });
    Flow::Next
}
#[inline(never)]
pub fn fcvtz(i: &Insn, st: &mut CpuState) -> Flow {
    let (sf, uns, fb) = (i.sf != 0, i.b != 0, i.imm as i32);
    let mut fl = fp_env(st);
    let r = if i.a != 0 {
        to_fixed::<true>(rd(st, i.rn), fb, TOWARD_ZERO, sf, uns, &mut fl)
    } else {
        to_fixed::<false>(rds(st, i.rn), fb, TOWARD_ZERO, sf, uns, &mut fl)
    };
    fp_done(st, fl);
    wz(st, i.rd, r);
    Flow::Next
}

// Harnesses for the Kani verifier (the `rust-proofs` job of `.github/workflows/ci.yml` runs them): the parts of the fast paths that are shifts, additions and compares are the same function as the
// kernel, for every operand and every FPSR. A fast path needs FPCR.AHP clear, so the same call under FPCR.AHP, which nothing in this file reads, is the
// kernel. The products and the quotients are beyond the solver: tests/unit/classes/fp_fast.cpp compares those on the edges of the formats.
#[cfg(kani)]
mod proofs {
    use super::*;

    // The cumulative bits and the controls a fast path runs under before the operation, without and with the control that keeps the fast paths out.
    fn both() -> (u32, u32) {
        let before: u32 = kani::any();
        kani::assume((before & !(FPSR_BITS | FPCR_FZ | FPCR_DN | FPCR_FZ16)) == 0);
        assert!(plain(before & !FPCR_RMODE) && !plain(before | FPCR_AHP));
        kani::cover!();
        (before, before | FPCR_AHP)
    }

    // pack is rnd64 on every value it accepts, and leaves fl alone on every other.
    fn pack_is_rnd64<const D: bool>() {
        let (neg, e, r, lost): (bool, u64, u64, bool) = (kani::any(), kani::any(), kani::any(), kani::any());
        kani::assume((r >> 63) != 0 && e < 4096);
        let (before, _) = both();
        let (mut f, mut k) = (before, before);
        match pack::<D>(if neg { sign::<D>() } else { 0 }, e, r, lost, &mut f) {
            Some(x) => {
                assert!(x == rnd64::<D>(neg, r, e as i32 - bias::<D>() - 63, lost, &mut k) && f == k);
                kani::cover!(f != before);
            }
            None => assert!(f == before),
        }
    }
    #[kani::proof]
    fn pack_rounds_a_single_as_the_kernel() {
        pack_is_rnd64::<false>()
    }
    #[kani::proof]
    fn pack_rounds_a_double_as_the_kernel() {
        pack_is_rnd64::<true>()
    }

    // add_fast is add_finite, the kernel's sum of two finite numbers, on every pair of normal numbers it accepts.
    fn sum_is_the_kernel<const D: bool>() {
        let (a, b): (u64, u64) = (kani::any(), kani::any());
        kani::assume((D || ((a | b) >> 32) == 0) && normal::<D>(a) && normal::<D>(b));
        let (before, _) = both();
        let (mut f, mut k) = (before, before);
        match add_fast::<D>(a, b, &mut f) {
            Some(x) => {
                assert!(x == add_finite::<D>(a, b, &mut k) && f == k);
                kani::cover!(f != before);
            }
            None => assert!(f == before),
        }
    }
    #[kani::proof]
    fn the_sum_of_two_singles_is_the_kernel() {
        sum_is_the_kernel::<false>()
    }
    #[kani::proof]
    fn the_sum_of_two_doubles_is_the_kernel() {
        sum_is_the_kernel::<true>()
    }

    // The lanes of the vector forms are the fast paths of the scalar operations on singles: a lane is outside the class exactly where an operand is not a normal
    // number or the fast path returns None, and otherwise gives the same bits and the same inexact. Both sides form the product of the significands by the same
    // expression, so the solver compares the alignment, the sum and the rounding, not two multipliers. Bound: none; every x, y and acc.
    #[kani::proof]
    fn a_lane_of_a_fused_vector_form_is_the_fast_path() {
        let (x, y, acc): (u32, u32, u32) = (kani::any(), kani::any(), kani::any());
        let (x, y, acc) = (x as u64, y as u64, acc as u64);
        let mut f = 0u32;
        let fast = if normal::<false>(x) && normal::<false>(y) && normal::<false>(acc) { fma_fast::<false>(x, y, acc, &mut f) } else { None };
        let (r, out, tail) = fma_lane(x, y, acc);
        match fast {
            Some(v) => {
                assert!(out == 0 && r == v && (tail != 0) == (f == FPSR_IXC));
                kani::cover!(tail != 0);
                kani::cover!(tail == 0);
            }
            None => assert!(out != 0 && f == 0),
        }
    }
    #[kani::proof]
    fn a_lane_of_a_vector_product_is_the_fast_path() {
        let (x, y): (u32, u32) = (kani::any(), kani::any());
        let (x, y) = (x as u64, y as u64);
        let mut f = 0u32;
        let fast = if normal::<false>(x) && normal::<false>(y) { mul_fast::<false>(x, y, &mut f) } else { None };
        let (r, out, tail) = mul_lane(x, y);
        match fast {
            Some(v) => {
                assert!(out == 0 && r == v && (tail != 0) == (f == FPSR_IXC));
                kani::cover!(tail != 0);
                kani::cover!(tail == 0);
            }
            None => assert!(out != 0 && f == 0),
        }
    }

    fn compare_is_the_kernel<const D: bool>() {
        let (a, b, signal): (u64, u64, bool) = (kani::any(), kani::any(), kani::any());
        kani::assume(D || ((a | b) >> 32) == 0);
        let (mut f, mut k) = both();
        assert!(cmp_flags::<D>(a, b, signal, &mut f) == cmp_flags::<D>(a, b, signal, &mut k) && (f | FPCR_AHP) == k);
    }
    #[kani::proof]
    fn the_order_of_two_singles_is_the_kernel() {
        compare_is_the_kernel::<false>()
    }
    #[kani::proof]
    fn the_order_of_two_doubles_is_the_kernel() {
        compare_is_the_kernel::<true>()
    }

    #[kani::proof]
    fn a_double_as_a_single_is_the_kernel() {
        let d: u64 = kani::any();
        let (mut f, mut k) = both();
        assert!(cvt_d2s(d, &mut f) == cvt_d2s(d, &mut k) && (f | FPCR_AHP) == k);
    }
    #[kani::proof]
    fn a_single_as_a_double_is_the_kernel() {
        let s: u32 = kani::any();
        let (mut f, mut k) = both();
        assert!(cvt_s2d(s as u64, &mut f) == cvt_s2d(s as u64, &mut k) && (f | FPCR_AHP) == k);
    }

    #[kani::proof]
    fn an_integer_as_a_float_is_the_kernel() {
        let (v, sf, uns, dbl, fb): (u64, bool, bool, bool, i32) = (kani::any(), kani::any(), kani::any(), kani::any(), kani::any());
        kani::assume(fb >= 0 && fb <= 64);
        let (mut f, mut k) = both();
        assert!(from_int(v, sf, uns, dbl, fb, &mut f) == from_int(v, sf, uns, dbl, fb, &mut k) && (f | FPCR_AHP) == k);
    }

    fn to_fixed_is_the_kernel<const D: bool>() {
        let (bits, fb, mode, sf, uns): (u64, i32, u8, bool, bool) = (kani::any(), kani::any(), kani::any(), kani::any(), kani::any());
        kani::assume((D || (bits >> 32) == 0) && fb >= 0 && fb <= 64 && mode <= CURRENT);
        let (mut f, mut k) = both();
        assert!(to_fixed::<D>(bits, fb, mode, sf, uns, &mut f) == to_fixed::<D>(bits, fb, mode, sf, uns, &mut k) && (f | FPCR_AHP) == k);
    }
    #[kani::proof]
    fn a_single_as_an_integer_is_the_kernel() {
        to_fixed_is_the_kernel::<false>()
    }
    #[kani::proof]
    fn a_double_as_an_integer_is_the_kernel() {
        to_fixed_is_the_kernel::<true>()
    }
}
