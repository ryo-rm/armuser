// Advanced SIMD integer kernels: three-same, two-register miscellaneous, shifts by immediate, across lanes, the long, wide and narrowing forms, and the
// forms by element. A saturating kernel sets FPSR.QC when a result saturates.
// A vector is its 16 little-endian bytes; an element is read and written by byte offset, and every offset is taken modulo 16 so that no access can leave the
// array. The operations that act on all lanes alike are in simd_lanes.rs, on whole 64-bit words; what is left here goes lane by lane.
use crate::decode::{ones, Insn};
use crate::simd_lanes::{self as lanes, join, split};
use crate::state::*;

// A mask of the low n <= 8 bytes.
#[inline(always)]
fn low_bytes(n: usize) -> u64 {
    if n >= 8 {
        !0
    } else {
        (1u64 << (8 * (n & 7))) - 1
    }
}
// n <= 8 bytes at off, as an integer; a lane that runs over the end continues at the start.
#[inline(always)]
fn ldx(b: &[u8; 16], off: usize, n: usize) -> u64 {
    (u128::from_le_bytes(*b).rotate_right(8 * (off & 15) as u32) as u64) & low_bytes(n)
}
#[inline(always)]
fn stx(b: &mut [u8; 16], off: usize, n: usize, v: u64) {
    let r = 8 * (off & 15) as u32;
    let m = low_bytes(n) as u128;
    let w = u128::from_le_bytes(*b).rotate_right(r);
    *b = ((w & !m) | (v as u128 & m)).rotate_left(r).to_le_bytes();
}
// The same for the instruction classes, which the run loop inlines: a call there keeps the loop small.
#[inline(never)]
pub fn ldn(b: &[u8; 16], off: usize, n: usize) -> u64 {
    ldx(b, off, n)
}
#[inline(never)]
pub fn stn(b: &mut [u8; 16], off: usize, n: usize, v: u64) {
    stx(b, off, n, v)
}
#[inline(always)]
pub(crate) fn load(b: &[u8; 16], i: usize, n: usize) -> u64 {
    ldx(b, i * n, n)
}
#[inline(always)]
pub(crate) fn sxn(v: u64, n: u32) -> i64 {
    (v.wrapping_shl(64 - n) as i64).wrapping_shr(64 - n)
}
#[inline(always)]
pub(crate) fn shl(v: u64, s: u32) -> u64 {
    if s >= 64 {
        0
    } else {
        v << s
    }
}
#[inline(always)]
pub(crate) fn shr(v: u64, s: u32) -> u64 {
    if s >= 64 {
        0
    } else {
        v >> s
    }
}
// Arithmetic right shift; an amount of 64 or more gives the sign.
#[inline(always)]
pub(crate) fn sar(v: i64, s: u32) -> i64 {
    v >> if s >= 64 { 63 } else { s }
}
// The lower half of d and the new upper half o: the "2" forms keep the lower half of the destination.
#[inline(always)]
pub(crate) fn upper_half(d: &[u8; 16], o: &[u8; 16]) -> [u8; 16] {
    let mut t = [0u8; 16];
    let mut k = 0;
    while k < 8 {
        t[k] = d[k];
        t[k + 8] = o[k];
        k += 1;
    }
    t
}

// Signed saturation to n bits. Sets q when the value was clamped.
#[inline(always)]
pub(crate) fn ssat(q: &mut bool, v: i64, n: u32) -> u64 {
    let hi = ones(n - 1) as i64;
    let lo = -hi - 1;
    if v > hi {
        *q = true;
        return hi as u64;
    }
    if v < lo {
        *q = true;
        return lo as u64;
    }
    v as u64
}

// Three registers of the same size (the "three same" group): in->a = opcode (bits 15:11), sf = U, b = log2 element size, c = Q, ra = scalar.
// Returns whether an element was saturated (FPSR.QC) and the 16 bytes of the result.
#[inline(always)]
pub fn three_same(i: &Insn, sn: &[u8; 16], sm: &[u8; 16], sd: &[u8; 16]) -> (bool, [u8; 16]) {
    if let Some((r, q)) = lanes::three_same(i, split(sn), split(sm), split(sd)) {
        return (q, join(r));
    }
    three_same_lanes(i, sn, sm)
}
// What is left of the group: the shifts by a register and the doubling multiplies, lane by lane. Kept out of line, so that the forms on whole words do not
// pay for the frame of this function.
#[inline(never)]
fn three_same_lanes(i: &Insn, sn: &[u8; 16], sm: &[u8; 16]) -> (bool, [u8; 16]) {
    let op = i.a as u32;
    let esz = (i.b & 3) as u32;
    let eb = 1usize << esz;
    let bits = 8 * eb as u32;
    let u = i.sf != 0;
    let m = ones(bits);
    let smax = ones(bits - 1) as i64;
    let smin = -smax - 1;
    let mut o = [0u8; 16];
    let mut q = false;
    let sx = |v: u64| sxn(v, bits);
    // a value shifted by a signed amount (the low byte of the second operand): left, or right with optional rounding; saturating on the left when sat
    let shift = |q: &mut bool, e: u64, amt: i32, rnd: bool, sat: bool| -> u64 {
        if amt >= 0 {
            let a = amt as u32;
            if !sat {
                return if a >= bits { 0 } else { shl(e, a) & m };
            }
            if u {
                if e == 0 {
                    return 0;
                }
                let t = shl(e, a);
                let over = a >= bits || shr(t, a) != e || t > m;
                *q |= over;
                return if over { m } else { t };
            }
            let v = sx(e);
            if v == 0 {
                return 0;
            }
            if a >= bits {
                *q = true;
                return (if v > 0 { smax } else { smin }) as u64 & m;
            }
            let t = shl(v as u64, a) as i64;
            let over = sar(t, a) != v || t > smax || t < smin;
            *q |= over;
            return (if over {
                if v > 0 {
                    smax
                } else {
                    smin
                }
            } else {
                t
            }) as u64
                & m;
        }
        let r = (-amt) as u32;
        let sv = if u { e as i64 } else { sx(e) };
        let mut res = if u { shr(e, r) } else { sar(sv, r) as u64 };
        if rnd {
            let s0 = r - 1;
            res = res.wrapping_add(if u { shr(e, s0) & 1 } else { sar(sv, s0) as u64 & 1 });
        }
        res & m
    };
    let n = if i.ra != 0 { 1 } else { (if i.c != 0 { 16usize } else { 8 }) >> esz };
    let mut k = 0usize;
    while k < n {
        let a = load(sn, k, eb);
        let b = load(sm, k, eb);
        let mut r: u64;
        let (sa, sb) = (sx(a), sx(b));
        match op {
            8..=11 => r = shift(&mut q, a, (b as u8 as i8) as i32, op & 2 != 0, op & 1 != 0), // SSHL USHL, SQSHL UQSHL, SRSHL URSHL, SQRSHL UQRSHL
            _ => {
                // 22: SQDMULH, SQRDMULH
                let pr = sa.wrapping_mul(sb);
                let t = pr.wrapping_add(if u { 1i64 << (bits - 2) } else { 0 }) >> (bits - 1);
                r = ssat(&mut q, t, bits);
            }
        }
        r &= m;
        stx(&mut o, k * eb, eb, r);
        k += 1;
    }
    (q, o)
}

// The "three different" group: long, wide and narrowing forms. in->a = opcode (bits 15:12), sf = U, b = log2 of the narrow element size, c = Q.
// Returns whether an element was saturated (FPSR.QC) and the 16 bytes of the result.
#[inline(always)]
pub fn three_different(i: &Insn, sn: &[u8; 16], sm: &[u8; 16], sd: &[u8; 16]) -> (bool, [u8; 16]) {
    if let Some(r) = lanes::three_different(i, split(sn), split(sm), split(sd)) {
        return (false, join(r));
    }
    three_different_lanes(i, sn, sm, sd)
}
// What is left of the group: the saturating doubling multiplies (SQDMLAL, SQDMLSL, SQDMULL), lane by lane.
#[inline(never)]
fn three_different_lanes(i: &Insn, sn: &[u8; 16], sm: &[u8; 16], sd: &[u8; 16]) -> (bool, [u8; 16]) {
    let op = i.a as u32;
    let esz = (i.b & 3) as u32;
    let eb = 1usize << esz;
    let bits = 8 * eb as u32;
    let wbits = 2 * bits;
    let u = i.sf != 0;
    let mut o = [0u8; 16];
    let mut q = false;
    let ext = |v: u64, n: u32| if u { v } else { sxn(v, n) as u64 };
    let count = 8usize >> esz;
    let off = if i.c != 0 { 8 } else { 0 };
    for k in 0..count {
        let a = ext(ldx(sn, off + k * eb, eb), bits);
        let b = ext(ldx(sm, off + k * eb, eb), bits);
        let acc = load(sd, k, 2 * eb);
        // 9 SQDMLAL, 11 SQDMLSL, 13 SQDMULL
        let (sa, sb) = (sxn(a, bits), sxn(b, bits));
        let p = sa.wrapping_mul(sb);
        let ovf = p == 1i64 << (2 * bits - 2); // only (min * min) overflows the doubled product
        q |= ovf;
        let dbl = if ovf { ones(wbits - 1) as i64 } else { p.wrapping_mul(2) };
        let mut t = dbl;
        if op != 13 {
            let sc = sxn(acc, wbits);
            if wbits == 64 {
                let (v, ov) = if op == 9 { sc.overflowing_add(dbl) } else { sc.overflowing_sub(dbl) };
                t = v;
                if ov {
                    q = true;
                    t = if sc < 0 { i64::MIN } else { i64::MAX };
                }
            } else {
                t = if op == 9 { sc + dbl } else { sc - dbl };
            }
        }
        let hi = ones(wbits - 1) as i64;
        let lo = -hi - 1;
        q |= t > hi || t < lo;
        let r = (if t > hi {
            hi
        } else if t < lo {
            lo
        } else {
            t
        }) as u64;
        stx(&mut o, k * 2 * eb, 2 * eb, r & ones(wbits));
    }
    (q, o)
}

// V3S: integer three same.
#[inline(never)]
pub fn v3s(i: &Insn, st: &mut CpuState) -> Flow {
    let (q, o) = three_same(i, &vr(st, i.rn), &vr(st, i.rm), &vr(st, i.rd));
    if q {
        st.fpsr |= FPSR_QC;
    }
    vw(st, i.rd, o);
    Flow::Next
}

// VDIFF: three different.
#[inline(never)]
pub fn vdiff(i: &Insn, st: &mut CpuState) -> Flow {
    let (q, o) = three_different(i, &vr(st, i.rn), &vr(st, i.rm), &vr(st, i.rd));
    if q {
        st.fpsr |= FPSR_QC;
    }
    vw(st, i.rd, o);
    Flow::Next
}

// The element of Rm at imm, replicated, is the second operand of the register form.
#[inline(always)]
pub(crate) fn by_element(i: &Insn, st: &mut CpuState, long: bool) -> Flow {
    let eb = 1usize << (i.b & 3);
    let src = vr(st, i.rm);
    let e = ldx(&src, (i.imm as usize & 15) * eb, eb);
    let r = lanes::rep(e, lanes::L::new((i.b & 3) as u32));
    let bv = join((r, r));
    let (q, o) = if long { three_different(i, &vr(st, i.rn), &bv, &vr(st, i.rd)) } else { three_same(i, &vr(st, i.rn), &bv, &vr(st, i.rd)) };
    if q {
        st.fpsr |= FPSR_QC;
    }
    vw(st, i.rd, o);
    Flow::Next
}
#[inline(never)]
pub fn velem(i: &Insn, st: &mut CpuState) -> Flow {
    by_element(i, st, false)
}
#[inline(never)]
pub fn veleml(i: &Insn, st: &mut CpuState) -> Flow {
    by_element(i, st, true)
}

// Right shift of a source value of n bits, signed or unsigned, with the rounding bit added when rnd; the result is a 64-bit two's complement value.
#[inline(always)]
pub(crate) fn shr_round(v: u64, n: u32, uns: bool, amount: u32, rnd: bool) -> u64 {
    let sv = if uns { v as i64 } else { sxn(v, n) };
    let q = if uns { shr(v, amount) } else { sar(sv, amount) as u64 };
    // the bit shifted out last is the same in v and in its sign extension when amount <= n
    q.wrapping_add(if rnd { shr(v, amount.wrapping_sub(1)) & 1 } else { 0 })
}
// signed to unsigned of n bits
#[inline(always)]
pub(crate) fn satu(q: &mut bool, v: i64, n: u32) -> u64 {
    if v < 0 {
        *q = true;
        return 0;
    }
    if n < 64 && (v as u64) > ones(n) {
        *q = true;
        return ones(n);
    }
    v as u64
}
#[inline(always)]
pub(crate) fn satuu(q: &mut bool, v: u64, n: u32) -> u64 {
    if n < 64 && v > ones(n) {
        *q = true;
        return ones(n);
    }
    v
}

// Shifts by an immediate, vector and scalar: in->a = kind (decode.rs), b = log2 of the element size, imm = the amount, sf = unsigned, c = the "2" variant, ra = scalar.
#[inline(never)]
pub fn vshift(i: &Insn, st: &mut CpuState) -> Flow {
    if let Some(r) = lanes::shift_imm(i, split(&vr(st, i.rn)), split(&vr(st, i.rd))) {
        vw(st, i.rd, join(r));
        return Flow::Next;
    }
    vshift_lanes(i, st)
}
// The saturating shifts and the saturating narrowing shifts, lane by lane.
#[inline(never)]
fn vshift_lanes(i: &Insn, st: &mut CpuState) -> Flow {
    let s = vr(st, i.rn);
    let d = vr(st, i.rd);
    let kind = i.a as u32;
    let esz = (i.b & 3) as u32;
    let eb = 1usize << esz;
    let bits = 8 * eb as u32;
    let sh = i.imm as u32;
    let u = i.sf != 0;
    let mut o = [0u8; 16];
    let mut q = false;
    if kind <= 8 {
        // SQSHL, UQSHL (immediate) and SQSHLU
        let n = if i.ra != 0 { 1 } else { (16usize >> esz) >> (if i.c != 0 { 0 } else { 1 }) };
        let m = ones(bits);
        for k in 0..n {
            let e = load(&s, k, eb);
            let mut r: u64;
            if kind == 7 {
                if u {
                    let t = shl(e, sh);
                    let over = (sh != 0 && shr(t, sh) != e) || (bits < 64 && t > m);
                    q |= over;
                    r = if over { m } else { t };
                } else {
                    let v = sxn(e, bits);
                    let t = shl(v as u64, sh) as i64;
                    let over = sh != 0 && sar(t, sh) != v;
                    q |= over;
                    r = if over { (if v < 0 { i64::MIN } else { i64::MAX }) as u64 } else { t as u64 };
                    r = ssat(&mut q, r as i64, bits);
                }
            } else {
                // SQSHLU: a signed input, an unsigned result
                let v = sxn(e, bits);
                if v < 0 {
                    q = true;
                    r = 0;
                } else {
                    let uu = v as u64;
                    let t = shl(uu, sh);
                    let over = (sh != 0 && shr(t, sh) != uu) || (bits < 64 && t > m);
                    q |= over;
                    r = if over { m } else { t };
                }
            }
            r &= m;
            stx(&mut o, k * eb, eb, r);
        }
    } else {
        // narrowing: source elements are twice as wide, kinds 9 SQSHRUN, 10 SQRSHRUN, 11 SQSHRN UQSHRN, 12 SQRSHRN UQRSHRN (SHRN and RSHRN are above)
        let n = if i.ra != 0 { 1 } else { 8usize >> esz };
        let sb = 2 * bits;
        let rnd = kind == 10 || kind == 12;
        for k in 0..n {
            let e = load(&s, k, 2 * eb);
            let mut r = if kind <= 10 {
                satu(&mut q, shr_round(e, sb, false, sh, rnd) as i64, bits) // SQSHRUN, SQRSHRUN
            } else if u {
                satuu(&mut q, shr_round(e, sb, true, sh, rnd), bits) // UQSHRN, UQRSHRN
            } else {
                ssat(&mut q, shr_round(e, sb, false, sh, rnd) as i64, bits) // SQSHRN, SQRSHRN
            };
            r &= ones(bits);
            stx(&mut o, k * eb, eb, r);
        }
        if i.c != 0 {
            o = upper_half(&d, &o); // the "2" form fills the upper half and keeps the lower
        }
    }
    if q {
        st.fpsr |= FPSR_QC;
    }
    vw(st, i.rd, o);
    Flow::Next
}

// Integer two-register miscellaneous, vector and scalar: a = opcode (bits 16:12), sf = U, b = log2 element size, c = Q, ra = scalar.
// What does not fit a word identity is here, lane by lane: SUQADD and USQADD, CLS and CLZ, and the saturating narrows.
#[inline(never)]
pub fn v2m(i: &Insn, st: &mut CpuState) -> Flow {
    if let Some((r, q)) = lanes::two_reg(i, split(&vr(st, i.rn)), split(&vr(st, i.rd))) {
        if q {
            st.fpsr |= FPSR_QC;
        }
        vw(st, i.rd, join(r));
        return Flow::Next;
    }
    v2m_lanes(i, st)
}
#[inline(never)]
fn v2m_lanes(i: &Insn, st: &mut CpuState) -> Flow {
    let s = vr(st, i.rn);
    let d = vr(st, i.rd);
    let op = i.a as u32;
    let esz = (i.b & 3) as u32;
    let eb = 1usize << esz;
    let bits = 8 * eb as u32;
    let nb = if i.c != 0 { 16usize } else { 8 };
    let u = i.sf != 0;
    let mut o = [0u8; 16];
    let mut q = false;
    let n = if i.ra != 0 { 1 } else { nb >> esz };
    if op == 18 || op == 20 {
        // SQXTUN, SQXTN UQXTN: sources twice as wide as the results
        let dn = if i.ra != 0 { 1 } else { 8usize >> esz };
        for k in 0..dn {
            let e = load(&s, k, 2 * eb);
            let mut r;
            if op == 18 {
                // SQXTUN: signed in, unsigned out
                let v = sxn(e, 2 * bits);
                q |= v < 0 || (v as u64) > ones(bits);
                r = if v < 0 {
                    0
                } else if (v as u64) > ones(bits) {
                    ones(bits)
                } else {
                    v as u64
                };
            } else if u {
                // UQXTN
                q |= e > ones(bits);
                r = if e > ones(bits) { ones(bits) } else { e };
            } else {
                r = ssat(&mut q, sxn(e, 2 * bits), bits); // SQXTN
            }
            r &= ones(bits);
            stx(&mut o, k * eb, eb, r);
        }
        if i.c != 0 {
            o = upper_half(&d, &o); // SQXTN2 and the like keep the lower half
        }
    } else {
        // element-wise, same size
        let m = ones(bits);
        for k in 0..n {
            let a = load(&s, k, eb);
            let dd = load(&d, k, eb);
            let sa = sxn(a, bits);
            let mut r: u64;
            if op == 3 {
                // SUQADD (signed d + unsigned a, saturating to signed), USQADD (unsigned d + signed a, saturating to unsigned)
                if !u {
                    let sd = sxn(dd, bits);
                    if bits < 64 {
                        r = ssat(&mut q, sd.wrapping_add(a as i64), bits);
                    } else if sd >= 0 {
                        let over = a > (i64::MAX as u64).wrapping_sub(sd as u64);
                        q |= over;
                        r = if over { i64::MAX as u64 } else { (sd as u64).wrapping_add(a) };
                    } else {
                        let neg = ((-(sd + 1)) as u64).wrapping_add(1);
                        let over = a >= neg && a.wrapping_sub(neg) > i64::MAX as u64;
                        q |= over;
                        r = if over { i64::MAX as u64 } else { a.wrapping_sub(neg) };
                    }
                } else if bits < 64 {
                    let t = (dd as i64).wrapping_add(sa);
                    q |= t < 0 || (t as u64) > m;
                    r = if t < 0 {
                        0
                    } else if (t as u64) > m {
                        m
                    } else {
                        t as u64
                    };
                } else if sa >= 0 {
                    let sum = dd.wrapping_add(sa as u64);
                    let over = sum < dd;
                    q |= over;
                    r = if over { m } else { sum };
                } else {
                    let neg = ((-(sa + 1)) as u64).wrapping_add(1);
                    q |= dd < neg;
                    r = dd.saturating_sub(neg);
                }
            } else if u {
                // CLZ
                r = if a != 0 { (a.leading_zeros() - (64 - bits)) as u64 } else { bits as u64 };
            } else {
                // CLS
                let x = (a ^ (sa >> 63) as u64) & m;
                r = if x != 0 { (x.leading_zeros() - (64 - bits) - 1) as u64 } else { (bits - 1) as u64 };
            }
            r &= m;
            stx(&mut o, k * eb, eb, r);
        }
    }
    if q {
        st.fpsr |= FPSR_QC;
    }
    vw(st, i.rd, o);
    Flow::Next
}

// ADDV, SADDLV UADDLV, SMAXV UMAXV, SMINV UMINV: a = opcode (bits 16:12), sf = U.
#[inline(never)]
pub fn vacross(i: &Insn, st: &mut CpuState) -> Flow {
    let esz = (i.b & 3) as u32;
    let s = split(&vr(st, i.rn));
    let acc = lanes::across(i.a as u32, i.sf != 0, esz, i.c != 0, s);
    vw2(st, i.rd, acc, 0);
    Flow::Next
}
