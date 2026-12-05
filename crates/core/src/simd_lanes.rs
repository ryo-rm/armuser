// Advanced SIMD integer operations on the 64-bit words of a vector, all the lanes of a word at once.
// A vector is a pair of words (low, high), lane 0 in the lowest bits. One identity serves every lane width of 8, 16, 32 and 64 bits: a lane is told only by
// its geometry `L` (the width, a one at the bottom of every lane, a one at the top of every lane). The identities keep a carry or a borrow inside its lane
// by clearing the top bit of each lane before an addition and putting it back afterwards (Warren, Hacker's Delight, 2nd ed., 2-18); a comparison is the borrow out of the top bit; a mask of whole
// lanes is made from the top bits by `spread`. No identity reads a lane from another, so the lanes of a 64-bit vector (the high word) need no special case:
// they are not computed, and the result's high word is zero.
// The forms that do not fit an identity (shifts by a register, doubling multiplies, the saturating narrows, CLZ and CLS) stay lane by lane in simd_int.rs.
use crate::decode::{ones, Insn};

pub(crate) type W = (u64, u64);

#[inline(always)]
pub(crate) fn split(b: &[u8; 16]) -> W {
    let v = u128::from_le_bytes(*b);
    (v as u64, (v >> 64) as u64)
}
#[inline(always)]
pub(crate) fn join(w: W) -> [u8; 16] {
    ((w.0 as u128) | ((w.1 as u128) << 64)).to_le_bytes()
}

#[inline(always)]
fn shl(v: u64, s: u32) -> u64 {
    if s >= 64 {
        0
    } else {
        v << s
    }
}
#[inline(always)]
fn shr(v: u64, s: u32) -> u64 {
    if s >= 64 {
        0
    } else {
        v >> s
    }
}

// The geometry of a lane width.
#[derive(Clone, Copy)]
pub(crate) struct L {
    pub bits: u32,
    // a one at the bottom of every lane
    pub lo: u64,
    // a one at the top of every lane
    pub hi: u64,
}

impl L {
    // The lanes of 8 << esz bits.
    #[inline(always)]
    pub(crate) fn new(esz: u32) -> L {
        match esz & 3 {
            0 => L { bits: 8, lo: 0x0101_0101_0101_0101, hi: 0x8080_8080_8080_8080 },
            1 => L { bits: 16, lo: 0x0001_0001_0001_0001, hi: 0x8000_8000_8000_8000 },
            2 => L { bits: 32, lo: 0x0000_0001_0000_0001, hi: 0x8000_0000_8000_0000 },
            _ => L { bits: 64, lo: 1, hi: 1 << 63 },
        }
    }
    // The lanes twice as wide.
    #[inline(always)]
    pub(crate) fn wide(self) -> L {
        match self.bits {
            8 => L::new(1),
            16 => L::new(2),
            _ => L::new(3),
        }
    }

    // x + y in every lane.
    #[inline(always)]
    pub(crate) fn add(self, x: u64, y: u64) -> u64 {
        ((x & !self.hi).wrapping_add(y & !self.hi)) ^ ((x ^ y) & self.hi)
    }
    // x - y in every lane.
    #[inline(always)]
    pub(crate) fn sub(self, x: u64, y: u64) -> u64 {
        ((x | self.hi).wrapping_sub(y & !self.hi)) ^ ((x ^ !y) & self.hi)
    }
    // The top bit of every lane that is not zero.
    #[inline(always)]
    fn nonzero(self, z: u64) -> u64 {
        ((z & !self.hi).wrapping_add(!self.hi) | z) & self.hi
    }
    // Whole lanes from top bits.
    #[inline(always)]
    pub(crate) fn spread(self, t: u64) -> u64 {
        t.wrapping_sub(t >> (self.bits - 1)) | t
    }
    // The top bit of every lane where x < y, unsigned: the borrow out of x - y.
    #[inline(always)]
    fn ltu(self, x: u64, y: u64) -> u64 {
        let d = self.sub(x, y);
        ((!x & y) | (!(x ^ y) & d)) & self.hi
    }
    // Whole lanes where x < y.
    #[inline(always)]
    pub(crate) fn lt(self, x: u64, y: u64, signed: bool) -> u64 {
        let f = if signed { self.hi } else { 0 };
        self.spread(self.ltu(x ^ f, y ^ f))
    }
    // Whole lanes where x == y.
    #[inline(always)]
    fn eq(self, x: u64, y: u64) -> u64 {
        self.spread(!self.nonzero(x ^ y) & self.hi)
    }
    // The lanes of a where m is set, the lanes of b elsewhere.
    #[inline(always)]
    fn sel(m: u64, a: u64, b: u64) -> u64 {
        (a & m) | (b & !m)
    }
    #[inline(always)]
    fn max(self, x: u64, y: u64, signed: bool) -> u64 {
        L::sel(self.lt(x, y, signed), y, x)
    }
    #[inline(always)]
    fn min(self, x: u64, y: u64, signed: bool) -> u64 {
        L::sel(self.lt(x, y, signed), x, y)
    }
    // (x + y) >> 1 without losing the carry, and the rounding form (x + y + 1) >> 1, unsigned (Hacker's Delight, 2-5). A signed lane is biased by its sign bit.
    #[inline(always)]
    fn hadd(self, x: u64, y: u64, signed: bool, round: bool) -> u64 {
        let f = if signed { self.hi } else { 0 };
        let (x, y) = (x ^ f, y ^ f);
        let half = ((x ^ y) >> 1) & !self.hi;
        (if round { (x | y).wrapping_sub(half) } else { (x & y).wrapping_add(half) }) ^ f
    }
    // (x - y) >> 1 (arithmetic for signed lanes) computed as the bits of the exact difference.
    #[inline(always)]
    fn hsub(self, x: u64, y: u64, signed: bool) -> u64 {
        let f = if signed { self.hi } else { 0 };
        let (x, y) = (x ^ f, y ^ f);
        let h = self.sub((x >> 1) & !self.hi, (y >> 1) & !self.hi);
        self.sub(h, (!x & y) & self.lo)
    }
    // The bits that a right shift by sh leaves in a lane; zero when sh is the lane width or more.
    #[inline(always)]
    fn shr_mask(self, sh: u32) -> u64 {
        if sh >= self.bits {
            0
        } else {
            (ones(self.bits) >> sh).wrapping_mul(self.lo)
        }
    }
    #[inline(always)]
    fn shl_mask(self, sh: u32) -> u64 {
        if sh >= self.bits {
            0
        } else {
            ((ones(self.bits) << sh) & ones(self.bits)).wrapping_mul(self.lo)
        }
    }
    // A right shift of every lane by sh: logical, or arithmetic for signed lanes; with the rounding bit added when round.
    #[inline(always)]
    fn shift_right(self, x: u64, sh: u32, signed: bool, round: bool) -> u64 {
        let m = self.shr_mask(sh);
        let mut r = shr(x, sh) & m;
        if signed {
            r |= self.spread(x & self.hi) & !m;
        }
        if round {
            r = self.add(r, if sh == 0 { 0 } else { shr(x, sh - 1) & self.lo });
        }
        r
    }
    #[inline(always)]
    fn shift_left(self, x: u64, sh: u32) -> u64 {
        shl(x, sh) & self.shl_mask(sh)
    }
    // The product of every pair of lanes, kept to the lane width. One multiply for each lane.
    #[inline(always)]
    fn mul(self, x: u64, y: u64) -> u64 {
        if self.bits == 64 {
            return x.wrapping_mul(y);
        }
        let m = ones(self.bits);
        let mut r = 0u64;
        let mut k = 0u32;
        while k < 64 {
            r |= ((x >> k).wrapping_mul(y >> k) & m) << k;
            k += self.bits;
        }
        r
    }
    // Zero-extend the lanes in the low 32 bits of x to lanes twice as wide, or sign-extend them.
    #[inline(always)]
    fn widen(self, x: u64, signed: bool) -> u64 {
        let w = self.wide();
        let e = expand(x, self.bits);
        if signed {
            let h = w.lo << (self.bits - 1);
            w.sub(e ^ h, h)
        } else {
            e
        }
    }
}

// The lanes (of b bits) of the low 32 bits of x, moved to the even lanes of the word; the odd lanes are zero.
#[inline(always)]
pub(crate) fn expand(x: u64, b: u32) -> u64 {
    let mut x = x & 0xffff_ffff;
    match b {
        8 => {
            x = (x | (x << 16)) & 0x0000_ffff_0000_ffff;
            (x | (x << 8)) & 0x00ff_00ff_00ff_00ff
        }
        16 => (x | (x << 16)) & 0x0000_ffff_0000_ffff,
        _ => x,
    }
}
// The even lanes of the word packed into its low 32 bits (the inverse of expand); the high 32 bits are zero.
#[inline(always)]
pub(crate) fn even_lanes(x: u64, b: u32) -> u64 {
    match b {
        8 => {
            let x = x & 0x00ff_00ff_00ff_00ff;
            let x = (x | (x >> 8)) & 0x0000_ffff_0000_ffff;
            (x | (x >> 16)) & 0xffff_ffff
        }
        16 => {
            let x = x & 0x0000_ffff_0000_ffff;
            (x | (x >> 16)) & 0xffff_ffff
        }
        _ => x & 0xffff_ffff,
    }
}
// A lane of b bits repeated in every lane of a word.
#[inline(always)]
pub(crate) fn rep(e: u64, l: L) -> u64 {
    (e & ones(l.bits)).wrapping_mul(l.lo)
}
// The low 32 bits of x and y interleaved, lane by lane, x first.
#[inline(always)]
fn zip32(x: u64, y: u64, b: u32) -> u64 {
    expand(x, b) | (expand(y, b) << b)
}

// The byte order of every lane of 8 << e bits reversed (e = 0 leaves the word as it is).
#[inline(always)]
fn rev_in_lane(x: u64, e: u32) -> u64 {
    match e {
        0 => x,
        1 => ((x >> 8) & 0x00ff_00ff_00ff_00ff) | ((x & 0x00ff_00ff_00ff_00ff) << 8),
        2 => {
            let y = ((x >> 8) & 0x00ff_00ff_00ff_00ff) | ((x & 0x00ff_00ff_00ff_00ff) << 8);
            ((y >> 16) & 0x0000_ffff_0000_ffff) | ((y & 0x0000_ffff_0000_ffff) << 16)
        }
        _ => x.swap_bytes(),
    }
}

// The carry-less product of two 8-bit lanes in the 16-bit lanes of x and y (the upper byte of each is zero).
#[inline(always)]
fn clmul_8_in_16(x: u64, y: u64) -> u64 {
    let mut r = 0u64;
    let mut t = 0;
    while t < 8 {
        r ^= (x << t) & ((y >> t) & 0x0001_0001_0001_0001).wrapping_mul(0xffff);
        t += 1;
    }
    r
}
// The carry-less product of the bytes of x and y, each in its own byte (the low byte of the 16-bit product).
#[inline(always)]
fn clmul_bytes(x: u64, y: u64) -> u64 {
    let lo = 0x0101_0101_0101_0101u64;
    let mut r = 0u64;
    let mut t = 0;
    while t < 8 {
        let keep = ((0xffu64 << t) & 0xff).wrapping_mul(lo);
        r ^= (x << t) & keep & ((y >> t) & lo).wrapping_mul(0xff);
        t += 1;
    }
    r
}
// PMULL of eight bytes: the eight 16-bit products of the bytes of x and y.
// Out of line, as clmul64: PMULL is executed from a function that the run loop inlines.
#[inline(never)]
pub(crate) fn pmull_bytes(x: u64, y: u64) -> W {
    let even = 0x00ff_00ff_00ff_00ffu64;
    let e = clmul_8_in_16(x & even, y & even);
    let o = clmul_8_in_16((x >> 8) & even, (y >> 8) & even);
    (zip32(e, o, 16), zip32(e >> 32, o >> 32, 16))
}
// The low 64 bits of the carry-less product, by the product of the integers with the operands split into four interleaved sets of bits: the set bits of
// a split are four apart, so at most 16 terms meet at a bit and the carry of a sum stays in the three clear bits above it (16 itself would reach the next set
// bit only above bit 63) (Pornin, BearSSL, Constant-Time Crypto, GHASH).
#[inline(always)]
fn clmul_low(x: u64, y: u64) -> u64 {
    let m = 0x1111_1111_1111_1111u64;
    let (x0, x1, x2, x3) = (x & m, x & (m << 1), x & (m << 2), x & (m << 3));
    let (y0, y1, y2, y3) = (y & m, y & (m << 1), y & (m << 2), y & (m << 3));
    let z0 = x0.wrapping_mul(y0) ^ x1.wrapping_mul(y3) ^ x2.wrapping_mul(y2) ^ x3.wrapping_mul(y1);
    let z1 = x0.wrapping_mul(y1) ^ x1.wrapping_mul(y0) ^ x2.wrapping_mul(y3) ^ x3.wrapping_mul(y2);
    let z2 = x0.wrapping_mul(y2) ^ x1.wrapping_mul(y1) ^ x2.wrapping_mul(y0) ^ x3.wrapping_mul(y3);
    let z3 = x0.wrapping_mul(y3) ^ x1.wrapping_mul(y2) ^ x2.wrapping_mul(y1) ^ x3.wrapping_mul(y0);
    (z0 & m) | (z1 & (m << 1)) | (z2 & (m << 2)) | (z3 & (m << 3))
}
// The 128-bit carry-less product: the high half is the reversal of the low half of the product of the reversed operands, one bit up.
#[inline(never)]
pub(crate) fn clmul64(x: u64, y: u64) -> W {
    let hi = clmul_low(x.reverse_bits(), y.reverse_bits()).reverse_bits() >> 1;
    (clmul_low(x, y), hi)
}

// The pairs of lanes (2k, 2k + 1) of a word of lanes narrower than 64 bits, each reduced by the operation (12 maximum, 13 minimum, 16 sum), packed into
// the low 32 bits. The even and the odd lanes go to slots twice as wide, where a sum cannot carry out of its slot and a comparison is the borrow
// out of the lane's top.
#[inline(always)]
fn pair_word(op: u32, u: bool, l: L, x: u64) -> u64 {
    let w = l.wide();
    let ee = w.lo.wrapping_mul(ones(l.bits));
    let (e, o) = (x & ee, (x >> l.bits) & ee);
    let r = if op == 16 {
        e.wrapping_add(o)
    } else {
        let flip = if u { 0 } else { w.lo << (l.bits - 1) };
        let carry = w.lo << l.bits;
        let ge = ((e ^ flip) | carry).wrapping_sub(o ^ flip) & carry; // e >= o, in bit b of the slot
        let m = ge.wrapping_sub(ge >> l.bits);
        let pick = (e ^ o) & m;
        if op == 12 {
            o ^ pick
        } else {
            e ^ pick
        }
    };
    even_lanes(r, l.bits)
}

// One word of a three-same operation: the result and the top bit of every lane that saturated.
#[inline(always)]
fn same_word(op: u32, u: bool, l: L, x: u64, y: u64, d: u64) -> (u64, u64) {
    let s = !u;
    match op {
        0 => (l.hadd(x, y, s, false), 0), // SHADD, UHADD
        1 => {
            // SQADD, UQADD
            let r = l.add(x, y);
            if u {
                let c = ((x & y) | ((x | y) & !r)) & l.hi;
                (r | l.spread(c), c)
            } else {
                let ov = !(x ^ y) & (x ^ r) & l.hi;
                (L::sel(l.spread(ov), !l.hi ^ l.spread(x & l.hi), r), ov)
            }
        }
        2 => (l.hadd(x, y, s, true), 0), // SRHADD, URHADD
        4 => (l.hsub(x, y, s), 0),       // SHSUB, UHSUB
        5 => {
            // SQSUB, UQSUB
            let r = l.sub(x, y);
            if u {
                let b = l.spread(l.ltu(x, y));
                (r & !b, b & l.hi)
            } else {
                let ov = (x ^ y) & (x ^ r) & l.hi;
                (L::sel(l.spread(ov), !l.hi ^ l.spread(x & l.hi), r), ov)
            }
        }
        6 => (l.lt(y, x, s), 0),  // CMGT, CMHI
        7 => (!l.lt(x, y, s), 0), // CMGE, CMHS
        12 => (l.max(x, y, s), 0),
        13 => (l.min(x, y, s), 0),
        14 | 15 => {
            // SABD UABD, SABA UABA
            let g = l.lt(y, x, s);
            let r = L::sel(g, l.sub(x, y), l.sub(y, x));
            (if op == 15 { l.add(d, r) } else { r }, 0)
        }
        16 => (if u { l.sub(x, y) } else { l.add(x, y) }, 0), // SUB, ADD
        17 => (
            // CMEQ, CMTST
            if u { l.eq(x, y) } else { !l.eq(x & y, 0) },
            0,
        ),
        18 => (if u { l.sub(d, l.mul(x, y)) } else { l.add(d, l.mul(x, y)) }, 0), // MLS, MLA
        _ => (if u { clmul_bytes(x, y) } else { l.mul(x, y) }, 0),                // 19: PMUL, MUL
    }
}

// The three-same integer operations that are computed on whole words: everything of that group but the shifts by a register and the doubling multiplies.
// Insn: a = opcode (bits 15:11), sf = U, b = log2 of the element size, c = Q, ra = scalar. Gives the 16 bytes of the result and whether a lane saturated
// (FPSR.QC); None for a form that stays lane by lane.
#[inline(always)]
pub(crate) fn three_same(i: &Insn, n: W, m: W, d: W) -> Option<(W, bool)> {
    match i.b & 3 {
        0 => three_same_at::<0>(i, n, m, d),
        1 => three_same_at::<1>(i, n, m, d),
        2 => three_same_at::<2>(i, n, m, d),
        _ => three_same_at::<3>(i, n, m, d),
    }
}
// The same for the lane width 8 << E: the masks of the geometry are constants of each copy.
#[inline(always)]
fn three_same_at<const E: u32>(i: &Insn, n: W, m: W, d: W) -> Option<(W, bool)> {
    let op = i.a as u32;
    let u = i.sf != 0;
    let l = L::new(E);
    if matches!(op, 8..=11 | 22) {
        return None;
    }
    if matches!(op, 20 | 21 | 23) {
        // SMAXP UMAXP, SMINP UMINP, ADDP: pairs of the concatenation Rn:Rm
        let (o, u) = match op {
            20 => (12, u),
            21 => (13, u),
            _ => (16, false),
        };
        if l.bits == 64 {
            let f = |x: u64, y: u64| same_word(o, u, l, x, y, 0).0;
            return Some(((f(n.0, n.1), f(m.0, m.1)), false));
        }
        let pairs = |x: u64| pair_word(o, u, l, x);
        return Some((
            if i.c != 0 { (pairs(n.0) | (pairs(n.1) << 32), pairs(m.0) | (pairs(m.1) << 32)) } else { (pairs(n.0) | (pairs(m.0) << 32), 0) },
            false,
        ));
    }
    let r0 = same_word(op, u, l, n.0, m.0, d.0);
    let r1 = if i.ra == 0 && i.c != 0 { same_word(op, u, l, n.1, m.1, d.1) } else { (0, 0) };
    if i.ra != 0 {
        // a scalar: lane 0 alone
        return Some(((r0.0 & ones(l.bits), 0), r0.1 & (1 << (l.bits - 1)) != 0));
    }
    Some(((r0.0, r1.0), (r0.1 | r1.1) != 0))
}

// One word of the integer two-register miscellaneous operations that are computed on whole words.
// Insn: a = opcode (bits 16:12), sf = U, b = log2 of the element size, imm = 0 for NOT and 1 for RBIT.
#[inline(always)]
fn misc_word(i: &Insn, l: L, x: u64, d: u64) -> (u64, u64) {
    let u = i.sf != 0;
    let neg = |x: u64| l.sub(0, x);
    let sign = l.spread(x & l.hi); // whole lanes where x is negative
    match i.a {
        0 | 1 => {
            // REV64, REV32, REV16: the lanes of each container in the opposite order
            let c = if i.a == 1 {
                1
            } else if u {
                2
            } else {
                3
            };
            (rev_in_lane(rev_in_lane(x, c), i.b as u32), 0)
        }
        2 | 6 => {
            // SADDLP, UADDLP, SADALP, UADALP
            let w = l.wide();
            let ee = w.lo.wrapping_mul(ones(l.bits));
            let (e, o) = (x & ee, (x >> l.bits) & ee);
            let s = if u {
                e.wrapping_add(o)
            } else {
                let h = w.lo << (l.bits - 1);
                w.sub(w.add(e ^ h, o ^ h), w.lo << l.bits)
            };
            (if i.a == 6 { w.add(s, d) } else { s }, 0)
        }
        5 => {
            if !u {
                // CNT
                let x = x.wrapping_sub((x >> 1) & 0x5555_5555_5555_5555);
                let x = (x & 0x3333_3333_3333_3333).wrapping_add((x >> 2) & 0x3333_3333_3333_3333);
                (x.wrapping_add(x >> 4) & 0x0f0f_0f0f_0f0f_0f0f, 0)
            } else if i.imm == 0 {
                (!x, 0) // NOT
            } else {
                // RBIT: the bits of each byte
                let x = ((x >> 1) & 0x5555_5555_5555_5555) | ((x & 0x5555_5555_5555_5555) << 1);
                let x = ((x >> 2) & 0x3333_3333_3333_3333) | ((x & 0x3333_3333_3333_3333) << 2);
                (((x >> 4) & 0x0f0f_0f0f_0f0f_0f0f) | ((x & 0x0f0f_0f0f_0f0f_0f0f) << 4), 0)
            }
        }
        7 => {
            // SQABS, SQNEG: only the most negative lane overflows
            let t = l.eq(x, l.hi) & l.hi;
            let r = if u { neg(x) } else { L::sel(sign, neg(x), x) };
            (r ^ l.spread(t), t)
        }
        8 => (if u { !sign } else { l.lt(0, x, true) }, 0),         // CMGE 0, CMGT 0
        9 => (if u { !l.lt(0, x, true) } else { l.eq(x, 0) }, 0),   // CMLE 0, CMEQ 0
        10 => (sign, 0),                                            // CMLT 0
        _ => (if u { neg(x) } else { L::sel(sign, neg(x), x) }, 0), // 11: NEG, ABS
    }
}

// The two-register miscellaneous integer operations computed on whole words: reversal, pairwise addition, CNT, NOT, RBIT, SQABS, SQNEG, the comparisons
// with zero, ABS and NEG, XTN and SHLL. Insn: a = opcode (bits 16:12), sf = U, b = log2 of the element size, c = Q, ra = scalar, imm = 0 for NOT and 1 for
// RBIT. d is the old destination, s the source. Gives the result and whether a lane saturated; None for a form that stays lane by lane.
#[inline(always)]
pub(crate) fn two_reg(i: &Insn, s: W, d: W) -> Option<(W, bool)> {
    match i.b & 3 {
        0 => two_reg_at::<0>(i, s, d),
        1 => two_reg_at::<1>(i, s, d),
        2 => two_reg_at::<2>(i, s, d),
        _ => two_reg_at::<3>(i, s, d),
    }
}
#[inline(always)]
fn two_reg_at<const E: u32>(i: &Insn, s: W, d: W) -> Option<(W, bool)> {
    let l = L::new(E);
    let u = i.sf != 0;
    match i.a {
        18 if !u && i.ra == 0 => {
            // XTN, XTN2: the low half of every lane (twice as wide as the result)
            let b = l.bits;
            let r = even_lanes(s.0, b) | (even_lanes(s.1, b) << 32);
            return Some((if i.c != 0 { (d.0, r) } else { (r, 0) }, false));
        }
        19 => {
            // SHLL, SHLL2: the lanes of the lower or upper half, widened and shifted left by their width
            let h = if i.c != 0 { s.1 } else { s.0 };
            return Some((((shl(expand(h, l.bits), l.bits)), shl(expand(h >> 32, l.bits), l.bits)), false));
        }
        0 | 1 | 2 | 5 | 6 | 7 | 8 | 9 | 10 | 11 => {}
        _ => return None,
    }
    let r0 = misc_word(i, l, s.0, d.0);
    if i.ra != 0 {
        return Some(((r0.0 & ones(l.bits), 0), r0.1 & (1 << (l.bits - 1)) != 0));
    }
    let r1 = if i.c != 0 { misc_word(i, l, s.1, d.1) } else { (0, 0) };
    Some(((r0.0, r1.0), (r0.1 | r1.1) != 0))
}

// The across-lanes integer reductions: a = opcode (bits 16:12) 3 (SADDLV, UADDLV), 10 (SMAXV, UMAXV), 26 (SMINV, UMINV), anything else ADDV.
// The result is in the low bits: of the lane width, and twice that for the long sum.
#[inline(always)]
pub(crate) fn across(a: u32, u: bool, esz: u32, q: bool, s: W) -> u64 {
    match esz & 3 {
        0 => across_at::<0>(a, u, q, s),
        1 => across_at::<1>(a, u, q, s),
        2 => across_at::<2>(a, u, q, s),
        _ => across_at::<3>(a, u, q, s),
    }
}
#[inline(always)]
fn across_at<const E: u32>(a: u32, u: bool, q: bool, s: W) -> u64 {
    let l = L::new(E);
    let b = l.bits;
    if a == 3 {
        let w = l.wide();
        let ee = w.lo.wrapping_mul(ones(b));
        // signed lanes are biased to unsigned ones, and the bias taken off at the end
        let f = if u { 0 } else { l.hi };
        let pairs = |x: u64| (x & ee).wrapping_add((x >> b) & ee);
        let mut t = pairs(s.0 ^ f);
        if q {
            t = w.add(t, pairs(s.1 ^ f));
        }
        let mut sh = 32;
        while sh >= w.bits {
            t = w.add(t, t >> sh);
            sh >>= 1;
        }
        let n = (if q { 128 } else { 64 }) / b;
        if !u {
            t = t.wrapping_sub((n as u64) << (b - 1));
        }
        return t & ones(2 * b);
    }
    let f = |x: u64, y: u64| match a {
        10 => l.max(x, y, !u),
        26 => l.min(x, y, !u),
        _ => l.add(x, y),
    };
    let mut t = if q { f(s.0, s.1) } else { s.0 };
    let mut sh = 32;
    while sh >= b {
        t = f(t, t >> sh);
        sh >>= 1;
    }
    t & ones(b)
}

// The shifts by an immediate on whole words: right shifts (SSHR USHR, SSRA USRA, SRSHR URSHR, SRSRA URSRA), SRI, SHL, SLI, the plain and rounding narrowing
// shifts (SHRN, RSHRN) and the widening ones (SSHLL, USHLL). Insn: a = kind (decode.rs), b = log2 of the element size, imm = the amount, sf = unsigned,
// c = the "2" form, ra = scalar. s is the source, d the old destination. None for the saturating forms.
#[inline(always)]
pub(crate) fn shift_imm(i: &Insn, s: W, d: W) -> Option<W> {
    match i.b & 3 {
        0 => shift_imm_at::<0>(i, s, d),
        1 => shift_imm_at::<1>(i, s, d),
        2 => shift_imm_at::<2>(i, s, d),
        _ => shift_imm_at::<3>(i, s, d),
    }
}
#[inline(always)]
fn shift_imm_at<const E: u32>(i: &Insn, s: W, d: W) -> Option<W> {
    let kind = i.a as u32;
    let l = L::new(E);
    let u = i.sf != 0;
    let sh = i.imm as u32;
    if kind <= 6 {
        let word = |x: u64, d: u64| -> u64 {
            match kind {
                0..=3 => {
                    // SSHR USHR, SSRA USRA, SRSHR URSHR, SRSRA URSRA
                    let r = l.shift_right(x, sh, !u, kind & 2 != 0);
                    if kind & 1 != 0 {
                        l.add(r, d)
                    } else {
                        r
                    }
                }
                4 => (d & !l.shr_mask(sh)) | (shr(x, sh) & l.shr_mask(sh)), // SRI: the top sh bits of the destination stay
                5 => l.shift_left(x, sh),                                   // SHL
                _ => (d & !l.shl_mask(sh)) | l.shift_left(x, sh),           // SLI: the low sh bits of the destination stay
            }
        };
        if i.ra != 0 {
            return Some((word(s.0, d.0) & ones(l.bits), 0));
        }
        return Some((word(s.0, d.0), if i.c != 0 { word(s.1, d.1) } else { 0 }));
    }
    if kind == 9 || kind == 10 {
        if u || i.ra != 0 {
            return None;
        }
        // SHRN, RSHRN: the source lanes are twice as wide as the result
        let w = l.wide();
        let word = |x: u64| even_lanes(w.shift_right(x, sh, false, kind == 10), l.bits);
        let r = word(s.0) | (word(s.1) << 32);
        return Some(if i.c != 0 { (d.0, r) } else { (r, 0) });
    }
    if kind > 12 {
        // SSHLL, USHLL: the lanes of the lower or upper half, widened and shifted left
        let w = l.wide();
        let h = if i.c != 0 { s.1 } else { s.0 };
        return Some((w.shift_left(l.widen(h, !u), sh), w.shift_left(l.widen(h >> 32, !u), sh)));
    }
    None
}

// The three-different integer operations computed on whole words: the long and wide additions and subtractions, the absolute differences (SABAL, SABDL),
// the long multiplications (SMLAL, SMLSL, SMULL), PMULL on bytes, and the narrowing additions and subtractions (ADDHN, RADDHN, SUBHN, RSUBHN).
// Insn: a = opcode (bits 15:12), sf = U, b = log2 of the narrow element size, c = Q. None for the doubling multiplies.
#[inline(always)]
pub(crate) fn three_different(i: &Insn, n: W, m: W, d: W) -> Option<W> {
    match i.b & 3 {
        0 => three_different_at::<0>(i, n, m, d),
        1 => three_different_at::<1>(i, n, m, d),
        _ => three_different_at::<2>(i, n, m, d),
    }
}
#[inline(always)]
fn three_different_at<const E: u32>(i: &Insn, n: W, m: W, d: W) -> Option<W> {
    let op = i.a as u32;
    let u = i.sf != 0;
    let l = L::new(E);
    let w = l.wide();
    if op == 4 || op == 6 {
        // ADDHN SUBHN (U = 0), RADDHN RSUBHN (U = 1): the high half of the sum or difference of the wide lanes
        let word = |x: u64, y: u64| {
            let mut r = if op == 4 { w.add(x, y) } else { w.sub(x, y) };
            if u {
                r = w.add(r, w.lo << (l.bits - 1));
            }
            even_lanes(r >> l.bits, l.bits)
        };
        let r = word(n.0, m.0) | (word(n.1, m.1) << 32);
        return Some(if i.c != 0 { (d.0, r) } else { (r, 0) });
    }
    let (hn, hm) = if i.c != 0 { (n.1, m.1) } else { (n.0, m.0) };
    if op == 14 {
        // PMULL: bytes only
        return if u || l.bits != 8 { None } else { Some(pmull_bytes(hn, hm)) };
    }
    // A signed lane is carried as the unsigned lane that differs by 2^(b-1): sums and differences of the pair take the bias along, and a comparison or a
    // difference of two of them is the same as of the signed values. The multiplications need the true sign extension.
    let bias = if u { 0 } else { l.hi };
    let (half, full) = (w.lo << (l.bits - 1), w.lo << l.bits); // 2^(b-1) and 2^b in a wide lane
    if matches!(op, 0 | 2 | 5 | 7) {
        // The even lanes of a source are already in wide lanes after one mask, and so are the odd ones after a shift: both are computed and then put
        // back in order, which is cheaper than widening each source lane by lane.
        let ee = w.lo.wrapping_mul(ones(l.bits));
        let (xn, xm) = (hn ^ bias, hm ^ bias);
        let f = |x: u64, y: u64| -> u64 {
            match op {
                0 => {
                    // SADDL UADDL: the biased sum is 2^b too large when signed
                    let s = x.wrapping_add(y);
                    if u {
                        s
                    } else {
                        w.sub(s, full)
                    }
                }
                2 => w.sub(x, y), // SSUBL USUBL
                _ => {
                    // SABAL UABAL, SABDL UABDL: the difference is far from the top of a wide lane, so its top bit is its sign
                    let df = w.sub(x, y);
                    let neg = w.spread(df & w.hi);
                    w.sub(df ^ neg, neg)
                }
            }
        };
        let re = f(xn & ee, xm & ee);
        let ro = f((xn >> l.bits) & ee, (xm >> l.bits) & ee);
        let (z0, z1) = if w.bits == 64 { (re, ro) } else { (zip32(re, ro, w.bits), zip32(re >> 32, ro >> 32, w.bits)) };
        return Some(if op == 5 { (w.add(d.0, z0), w.add(d.1, z1)) } else { (z0, z1) });
    }
    if matches!(op, 8 | 10 | 12) {
        return Some(long_mul(op, u, l, hn, hm, d));
    }
    if op != 1 && op != 3 {
        return None;
    }
    // SADDW UADDW, SSUBW USUBW: the first operand is wide already
    let word = |x: u64, sh: u32| -> u64 {
        let y = expand((hm ^ bias) >> sh, l.bits);
        if op == 1 {
            let s = w.add(x, y);
            if u {
                s
            } else {
                w.sub(s, half)
            }
        } else {
            let s = w.sub(x, y);
            if u {
                s
            } else {
                w.add(s, half)
            }
        }
    };
    Some((word(n.0, 0), word(n.1, 32)))
}

// SMLAL UMLAL, SMLSL UMLSL, SMULL UMULL on the lanes of the halves hn and hm: even and odd lanes are multiplied in wide lanes and put back in order, as in
// the additions. A signed product is the product of the biased lanes less h * (x + y) plus h * h, with h = 2^(b-1). Out of line: one multiply for each
// lane makes it long.
#[inline(never)]
fn long_mul(op: u32, u: bool, l: L, hn: u64, hm: u64, d: W) -> W {
    let w = l.wide();
    let ee = w.lo.wrapping_mul(ones(l.bits));
    let bias = if u { 0 } else { l.hi };
    let (xn, xm) = (hn ^ bias, hm ^ bias);
    let square = w.lo << (2 * l.bits - 2);
    let prod = |x: u64, y: u64| -> u64 {
        let p = w.mul(x, y);
        if u {
            p
        } else {
            w.add(w.sub(p, x.wrapping_add(y) << (l.bits - 1)), square)
        }
    };
    let pe = prod(xn & ee, xm & ee);
    let po = prod((xn >> l.bits) & ee, (xm >> l.bits) & ee);
    let (z0, z1) = if w.bits == 64 { (pe, po) } else { (zip32(pe, po, w.bits), zip32(pe >> 32, po >> 32, w.bits)) };
    match op {
        8 => (w.add(d.0, z0), w.add(d.1, z1)),
        10 => (w.sub(d.0, z0), w.sub(d.1, z1)),
        _ => (z0, z1),
    }
}

// Whole words of the permutes. a = opcode (bits 14:12) 1 UZP, 2 TRN, 3 ZIP, part = 0 for the "1" forms and 1 for the "2" forms.
#[inline(always)]
pub(crate) fn permute(a: u32, part: u32, esz: u32, q: bool, n: W, m: W) -> W {
    match esz & 3 {
        0 => permute_at::<0>(a, part, q, n, m),
        1 => permute_at::<1>(a, part, q, n, m),
        2 => permute_at::<2>(a, part, q, n, m),
        _ => permute_at::<3>(a, part, q, n, m),
    }
}
#[inline(always)]
fn permute_at<const E: u32>(a: u32, part: u32, q: bool, n: W, m: W) -> W {
    let l = L::new(E);
    let b = l.bits;
    if b == 64 {
        // two lanes in a vector: every form takes the same lane of each source
        return if part & 1 != 0 { (n.1, m.1) } else { (n.0, m.0) };
    }
    let sh = part * b;
    match a {
        1 => {
            // UZP: the even (or odd) lanes of Rn, then of Rm
            let ev = |x: u64| even_lanes(x >> sh, b);
            if q {
                (ev(n.0) | (ev(n.1) << 32), ev(m.0) | (ev(m.1) << 32))
            } else {
                (ev(n.0) | (ev(m.0) << 32), 0)
            }
        }
        2 => {
            // TRN: the even (or odd) lanes of Rn and Rm in turn
            let e = l.wide().lo.wrapping_mul(ones(b));
            let word = |x: u64, y: u64| if part == 0 { (x & e) | ((y & e) << b) } else { ((x >> b) & e) | (y & !e) };
            (word(n.0, m.0), if q { word(n.1, m.1) } else { 0 })
        }
        _ => {
            // ZIP: the lanes of the lower (or upper) halves of Rn and Rm in turn
            if q {
                let (x, y) = if part == 0 { (n.0, m.0) } else { (n.1, m.1) };
                (zip32(x, y, b), zip32(x >> 32, y >> 32, b))
            } else {
                let h = 32 * part;
                (zip32(n.0 >> h, m.0 >> h, b), 0)
            }
        }
    }
}

// EXT: the bytes imm.. of Rn:Rm. q is the 128-bit form.
#[inline(always)]
pub(crate) fn ext(imm: u32, q: bool, n: W, m: W) -> W {
    let sh = 8 * (imm & 15);
    if q {
        let (a, b) = (((n.0 as u128) | ((n.1 as u128) << 64)), ((m.0 as u128) | ((m.1 as u128) << 64)));
        let r = if sh == 0 { a } else { (a >> sh) | (b << (128 - sh)) };
        (r as u64, (r >> 64) as u64)
    } else {
        let a = (n.0 as u128) | ((m.0 as u128) << 64);
        ((a >> sh) as u64, 0)
    }
}

// The lane at byte offset off (a multiple of the lane width, below 16) of the vector.
#[inline(always)]
pub(crate) fn lane_at(s: W, off: u32, l: L) -> u64 {
    let off = off & 15;
    (if off < 8 { s.0 >> (8 * off) } else { s.1 >> (8 * (off - 8)) }) & ones(l.bits)
}
