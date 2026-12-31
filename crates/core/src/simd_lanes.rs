//! Packed integer operations on the two words of a SIMD register, lane zero first.
//! Clearing each lane's top bit keeps a carry or borrow inside the lane.
//! Restore those bits after the operation (Hacker's Delight, 2nd ed., 2-18).
//! A comparison takes the borrow out of each lane and spreads it to a mask.
#![forbid(unsafe_code)]

use crate::bits::{byte, low32, ones, operand};
use crate::decode::{Insn, Op};
use crate::simd_int::{Different, Integer, Length, Misc, Mode, Reduction, Same, Shift, Size, Variant};
use crate::simd_operands::Registers;
use crate::state::{CpuState, Flow};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sign {
    Signed,
    Unsigned,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Rounding {
    Truncate,
    Round,
}

impl Variant {
    #[inline(always)]
    fn sign(self) -> Sign {
        match self {
            Self::Base => Sign::Signed,
            Self::Alternate => Sign::Unsigned,
        }
    }
}

pub(crate) type W = (u64, u64);

#[inline(always)]
pub(crate) fn split(b: &[u8; 16]) -> W {
    let v = u128::from_le_bytes(*b);
    (u64::try_from(v & u128::from(u64::MAX)).unwrap_or_default(), u64::try_from(v >> 64).unwrap_or_default())
}
#[inline(always)]
pub(crate) fn join(w: W) -> [u8; 16] {
    (u128::from(w.0) | (u128::from(w.1) << 64)).to_le_bytes()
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
    // Adding the sign bit to the signed maximum gives the limit for each lane. Native SQADD.4S took 0.94x.
    #[inline(always)]
    fn signed_limit(self, x: u64) -> u64 {
        (!self.hi).wrapping_add((x & self.hi) >> (self.bits - 1))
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
    fn lt(self, x: u64, y: u64, sign: Sign) -> u64 {
        let f = if sign == Sign::Signed { self.hi } else { 0 };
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
    fn max(self, x: u64, y: u64, sign: Sign) -> u64 {
        L::sel(self.lt(x, y, sign), y, x)
    }
    #[inline(always)]
    fn min(self, x: u64, y: u64, sign: Sign) -> u64 {
        L::sel(self.lt(x, y, sign), x, y)
    }
    // (x + y) >> 1 without losing the carry, and the rounding form (x + y + 1) >> 1, unsigned (Hacker's Delight, 2-5). A signed lane is biased by its sign bit.
    #[inline(always)]
    fn hadd(self, x: u64, y: u64, (sign, round): (Sign, Rounding)) -> u64 {
        let f = if sign == Sign::Signed { self.hi } else { 0 };
        let (x, y) = (x ^ f, y ^ f);
        let half = ((x ^ y) >> 1) & !self.hi;
        (if round == Rounding::Round { (x | y).wrapping_sub(half) } else { (x & y).wrapping_add(half) }) ^ f
    }
    // (x - y) >> 1 (arithmetic for signed lanes) computed as the bits of the exact difference.
    #[inline(always)]
    fn hsub(self, x: u64, y: u64, sign: Sign) -> u64 {
        let f = if sign == Sign::Signed { self.hi } else { 0 };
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
    fn shift_right(self, x: u64, sh: u32, (sign, round): (Sign, Rounding)) -> u64 {
        let m = self.shr_mask(sh);
        let mut r = shr(x, sh) & m;
        if sign == Sign::Signed {
            r |= self.spread(x & self.hi) & !m;
        }
        if round == Rounding::Round {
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
    fn widen(self, x: u64, sign: Sign) -> u64 {
        let w = self.wide();
        let e = expand(x, self.bits);
        if sign == Sign::Signed {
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

// A pair occupies a double-width slot. Its sum fits there and its comparison
// can borrow from the bit immediately above the narrow lane.
#[inline(always)]
fn pair_word(op: Same, sign: Sign, l: L, x: u64) -> u64 {
    let w = l.wide();
    let ee = w.lo.wrapping_mul(ones(l.bits));
    let (e, o) = (x & ee, (x >> l.bits) & ee);
    let r = if op == Same::PAIR_ADD {
        e.wrapping_add(o)
    } else {
        let flip = if sign == Sign::Unsigned { 0 } else { w.lo << (l.bits - 1) };
        let carry = w.lo << l.bits;
        let ge = ((e ^ flip) | carry).wrapping_sub(o ^ flip) & carry; // e >= o, in bit b of the slot
        let m = ge.wrapping_sub(ge >> l.bits);
        let pick = (e ^ o) & m;
        if op == Same::PAIR_MAX {
            o ^ pick
        } else {
            e ^ pick
        }
    };
    even_lanes(r, l.bits)
}

#[inline(always)]
fn saturating_add(l: L, sign: Sign, x: u64, y: u64) -> W {
    let r = l.add(x, y);
    if sign == Sign::Unsigned {
        let c = ((x & y) | ((x | y) & !r)) & l.hi;
        (r | l.spread(c), c)
    } else {
        let ov = !(x ^ y) & (x ^ r) & l.hi;
        (L::sel(l.spread(ov), l.signed_limit(x), r), ov)
    }
}

#[inline(always)]
fn saturating_sub(l: L, sign: Sign, x: u64, y: u64) -> W {
    let r = l.sub(x, y);
    if sign == Sign::Unsigned {
        let b = ((!x & y) | (!(x ^ y) & r)) & l.hi;
        (r & !l.spread(b), b)
    } else {
        let ov = (x ^ y) & (x ^ r) & l.hi;
        (L::sel(l.spread(ov), l.signed_limit(x), r), ov)
    }
}

#[derive(Clone, Copy)]
struct Sources {
    n: W,
    m: W,
}

impl Sources {
    #[inline(always)]
    fn saturating(self, i: Integer<Same>, l: L) -> (W, bool) {
        let s = i.variant.sign();
        let (lo, a) = if i.kind == Same::SAT_ADD { saturating_add(l, s, self.n.0, self.m.0) } else { saturating_sub(l, s, self.n.0, self.m.0) };
        if i.mode == Mode::Scalar {
            return ((lo & ones(l.bits), 0), a & ones(l.bits) != 0);
        }
        if i.length == Length::D64 {
            return ((lo, 0), a != 0);
        }
        let (hi, b) = if i.kind == Same::SAT_ADD { saturating_add(l, s, self.n.1, self.m.1) } else { saturating_sub(l, s, self.n.1, self.m.1) };
        ((lo, hi), a | b != 0)
    }

    #[inline(always)]
    fn pairs(self, i: Integer<Same>, l: L) -> W {
        let (n, m) = (self.n, self.m);
        if l.bits == 64 {
            return (n.0.wrapping_add(n.1), m.0.wrapping_add(m.1));
        }
        let pairs = |x| pair_word(i.kind, i.variant.sign(), l, x);
        match i.length {
            Length::D64 => (pairs(n.0) | (pairs(m.0) << 32), 0),
            Length::Q128 => (pairs(n.0) | (pairs(n.1) << 32), pairs(m.0) | (pairs(m.1) << 32)),
        }
    }
}

#[inline(always)]
fn difference(l: L, s: Sign, x: u64, y: u64) -> u64 {
    let g = l.lt(y, x, s);
    l.sub(L::sel(g, x, y), L::sel(g, y, x))
}

#[inline(always)]
pub(crate) fn three_same(i: Integer<Same>, n: W, m: W, d: W) -> Option<(W, bool)> {
    if matches!(i.kind, Same::PAIR_MAX | Same::PAIR_MIN | Same::PAIR_ADD) {
        let src = Sources { n, m };
        let r = match i.size {
            Size::Byte => src.pairs(i, L::new(0)),
            Size::Half => src.pairs(i, L::new(1)),
            Size::Word => src.pairs(i, L::new(2)),
            Size::Double => src.pairs(i, L::new(3)),
        };
        return Some((r, false));
    }
    match i.size {
        Size::Byte => three_same_at::<0>(i, n, m, d),
        Size::Half => three_same_at::<1>(i, n, m, d),
        Size::Word => three_same_at::<2>(i, n, m, d),
        Size::Double => three_same_at::<3>(i, n, m, d),
    }
}

// Expanding the two words here avoids a call per word. Native MLA.16B took 0.48x.
macro_rules! apply {
    (($n:expr,$dst:expr,$len:expr),|$x:pat_param,$d:pat_param|$expr:expr) => {
        apply!(($n, $n, $dst, $len), |$x, _, $d| $expr)
    };
    (($n:expr,$m:expr,$dst:expr,$len:expr),|$x:pat_param,$y:pat_param,$d:pat_param|$expr:expr) => {{
        let lo = {
            let ($x, $y, $d) = ($n.0, $m.0, $dst.0);
            $expr
        };
        let hi = if $len == Length::Q128 {
            let ($x, $y, $d) = ($n.1, $m.1, $dst.1);
            $expr
        } else {
            0
        };
        (lo, hi)
    }};
}
#[inline(always)]
fn three_same_at<const E: u32>(i: Integer<Same>, n: W, m: W, d: W) -> Option<(W, bool)> {
    let l = L::new(E);
    let src = Sources { n, m };
    let s = i.variant.sign();
    let q = i.length;
    let u = i.variant == Variant::Alternate;
    let result = match i.kind {
        Same::SHIFT | Same::SAT_SHIFT | Same::ROUND_SHIFT | Same::SAT_ROUND_SHIFT | Same::DOUBLE_HIGH => return None,

        Same::HALVE_ADD => apply!((n, m, d, q), |x, y, _| l.hadd(x, y, (s, Rounding::Truncate))),
        Same::SAT_ADD | Same::SAT_SUB => return Some(src.saturating(i, l)),
        Same::ROUND_HALVE_ADD => apply!((n, m, d, q), |x, y, _| l.hadd(x, y, (s, Rounding::Round))),
        Same::HALVE_SUB => apply!((n, m, d, q), |x, y, _| l.hsub(x, y, s)),
        Same::GREATER => apply!((n, m, d, q), |x, y, _| l.lt(y, x, s)),
        Same::GREATER_EQUAL => apply!((n, m, d, q), |x, y, _| !l.lt(x, y, s)),
        Same::MAX => apply!((n, m, d, q), |x, y, _| l.max(x, y, s)),
        Same::MIN => apply!((n, m, d, q), |x, y, _| l.min(x, y, s)),
        Same::ABS_DIFF => apply!((n, m, d, q), |x, y, _| difference(l, s, x, y)),
        Same::ACCUMULATE_DIFF => apply!((n, m, d, q), |x, y, d| l.add(d, difference(l, s, x, y))),
        Same::ADD_SUB if u => apply!((n, m, d, q), |x, y, _| l.sub(x, y)),
        Same::ADD_SUB => apply!((n, m, d, q), |x, y, _| l.add(x, y)),
        Same::TEST_EQUAL if u => apply!((n, m, d, q), |x, y, _| l.eq(x, y)),
        Same::TEST_EQUAL => apply!((n, m, d, q), |x, y, _| !l.eq(x & y, 0)),
        Same::ACCUMULATE_PRODUCT if u => apply!((n, m, d, q), |x, y, d| l.sub(d, l.mul(x, y))),
        Same::ACCUMULATE_PRODUCT => apply!((n, m, d, q), |x, y, d| l.add(d, l.mul(x, y))),
        Same::MULTIPLY if u => apply!((n, m, d, q), |x, y, _| clmul_bytes(x, y)),
        Same::MULTIPLY => apply!((n, m, d, q), |x, y, _| l.mul(x, y)),
        _ => return None,
    };
    Some((result, false))
}

#[inline(always)]
fn count_bits(i: Integer<Misc>, x: u64) -> u64 {
    let u = i.variant == Variant::Alternate;
    if !u {
        // CNT
        let x = x.wrapping_sub((x >> 1) & 0x5555_5555_5555_5555);
        let x = (x & 0x3333_3333_3333_3333).wrapping_add((x >> 2) & 0x3333_3333_3333_3333);
        x.wrapping_add(x >> 4) & 0x0f0f_0f0f_0f0f_0f0f
    } else if i.immediate == 0 {
        !x // NOT
    } else {
        // RBIT: the bits of each byte
        let x = ((x >> 1) & 0x5555_5555_5555_5555) | ((x & 0x5555_5555_5555_5555) << 1);
        let x = ((x >> 2) & 0x3333_3333_3333_3333) | ((x & 0x3333_3333_3333_3333) << 2);
        ((x >> 4) & 0x0f0f_0f0f_0f0f_0f0f) | ((x & 0x0f0f_0f0f_0f0f_0f0f) << 4)
    }
}

#[inline(always)]
fn pair_sum(i: Integer<Misc>, l: L, x: u64, d: u64) -> u64 {
    let w = l.wide();
    let ee = w.lo.wrapping_mul(ones(l.bits));
    let (e, o) = (x & ee, (x >> l.bits) & ee);
    let sum = if i.variant == Variant::Alternate {
        e.wrapping_add(o)
    } else {
        let h = w.lo << (l.bits - 1);
        w.sub((e ^ h).wrapping_add(o ^ h), w.lo << l.bits)
    };
    if i.kind == Misc::PAIR_ACCUMULATE {
        w.add(sum, d)
    } else {
        sum
    }
}

#[inline(always)]
fn sat_abs_neg(l: L, variant: Variant, x: u64) -> W {
    let t = l.eq(x, l.hi) & l.hi;
    let neg = l.sub(0, x);
    let r = if variant == Variant::Alternate { neg } else { L::sel(l.spread(x & l.hi), neg, x) };
    (r ^ l.spread(t), t)
}

#[inline(always)]
pub(crate) fn miscellaneous(i: Integer<Misc>, s: W, d: W) -> Option<(W, bool)> {
    match i.size {
        Size::Byte => two_reg_at::<0>(i, s, d),
        Size::Half => two_reg_at::<1>(i, s, d),
        Size::Word => two_reg_at::<2>(i, s, d),
        Size::Double => two_reg_at::<3>(i, s, d),
    }
}

#[inline(always)]
fn two_reg_at<const E: u32>(i: Integer<Misc>, s: W, d: W) -> Option<(W, bool)> {
    let l = L::new(E);
    let u = i.variant == Variant::Alternate;
    let q = i.length;
    let r = match i.kind {
        Misc::NARROW if !u => q.narrow(d, even_lanes(s.0, l.bits) | (even_lanes(s.1, l.bits) << 32)),
        Misc::SHIFT_LONG => {
            let h = q.half(s);
            (shl(expand(h, l.bits), l.bits), shl(expand(h >> 32, l.bits), l.bits))
        }
        Misc::REVERSE | Misc::REVERSE16 => {
            let c = if i.kind == Misc::REVERSE16 {
                1
            } else if u {
                2
            } else {
                3
            };
            apply!((s, d, q), |x, _| rev_in_lane(rev_in_lane(x, c), E))
        }
        Misc::PAIR_ADD_LONG | Misc::PAIR_ACCUMULATE => apply!((s, d, q), |x, d| pair_sum(i, l, x, d)),
        Misc::COUNT_BITS => apply!((s, d, q), |x, _| count_bits(i, x)),
        Misc::SAT_ABS_NEG => {
            let (lo, a) = sat_abs_neg(l, i.variant, s.0);
            let (hi, b) = if q == Length::Q128 { sat_abs_neg(l, i.variant, s.1) } else { (0, 0) };
            return Some(((lo, hi), a | b != 0));
        }
        Misc::GREATER_ZERO if u => apply!((s, d, q), |x, _| !l.spread(x & l.hi)),
        Misc::GREATER_ZERO => apply!((s, d, q), |x, _| l.lt(0, x, Sign::Signed)),
        Misc::EQUAL_ZERO if u => apply!((s, d, q), |x, _| !l.lt(0, x, Sign::Signed)),
        Misc::EQUAL_ZERO => apply!((s, d, q), |x, _| l.eq(x, 0)),
        Misc::LESS_ZERO => apply!((s, d, q), |x, _| l.spread(x & l.hi)),
        Misc::ABS_NEG if u => apply!((s, d, q), |x, _| l.sub(0, x)),
        Misc::ABS_NEG => apply!((s, d, q), |x, _| L::sel(l.spread(x & l.hi), l.sub(0, x), x)),
        _ => return None,
    };
    Some((r, false))
}

#[inline(always)]
pub(crate) fn across(i: Integer<Reduction>, src: W) -> u64 {
    match i.size {
        Size::Byte => across_at::<0>(i, src),
        Size::Half => across_at::<1>(i, src),
        Size::Word | Size::Double => across_at::<2>(i, src),
    }
}

#[inline(always)]
fn sum(i: Integer<Reduction>, l: L, s: W) -> u64 {
    let b = l.bits;
    let w = l.wide();
    let ee = w.lo.wrapping_mul(ones(b));
    // At most 16 lanes contribute to a sum, so no sum carries out of its double-width slot.
    // ADDV truncates the sum, so the sign extension also works for that form.
    let signed = i.variant == Variant::Base;
    let f = if signed { l.hi } else { 0 };
    let pairs = |x: u64| (x & ee).wrapping_add((x >> b) & ee);
    let q = i.length == Length::Q128;
    let t = pairs(s.0 ^ f).wrapping_add(if q { pairs(s.1 ^ f) } else { 0 });
    // The top slot of the product sums all slots. ADDV.16B took 0.81x on wasm32.
    let total = t.wrapping_mul(w.lo) >> (64 - w.bits);
    let n = (if q { 128 } else { 64 }) / b;
    let bias = if signed { u64::from(n) << (b - 1) } else { 0 };
    total.wrapping_sub(bias) & ones(if i.kind == Reduction::ADD_LONG { 2 * b } else { b })
}

#[inline(always)]
fn across_at<const E: u32>(i: Integer<Reduction>, s: W) -> u64 {
    let l = L::new(E);
    if matches!(i.kind, Reduction::ADD_LONG | Reduction::ADD) {
        return sum(i, l, s);
    }
    let bias = if i.variant == Variant::Base { l.hi } else { 0 };
    // Bias once and reduce to an unsigned maximum. Native SMINV.8H took 0.75x.
    let invert = if i.kind == Reduction::MIN { u64::MAX } else { 0 };
    let f = bias ^ invert;
    let mut t = if i.length == Length::Q128 { l.max(s.0 ^ f, s.1 ^ f, Sign::Unsigned) } else { s.0 ^ f };
    let mut sh = 32;
    while sh > l.bits {
        t = l.max(t, t >> sh, Sign::Unsigned);
        sh >>= 1;
    }
    let mask = ones(l.bits);
    ((t & mask).max((t >> l.bits) & mask) ^ f) & mask
}

#[inline(always)]
fn shift_word(i: Integer<Shift>, l: L, x: u64, d: u64) -> u64 {
    use Shift::*;
    let sh = i.immediate;
    match i.kind {
        Right | Accumulate | RoundRight | RoundAccumulate => {
            let round = if matches!(i.kind, RoundRight | RoundAccumulate) { Rounding::Round } else { Rounding::Truncate };
            let r = l.shift_right(x, sh, (i.variant.sign(), round));
            if matches!(i.kind, Accumulate | RoundAccumulate) {
                l.add(r, d)
            } else {
                r
            }
        }
        InsertRight => (d & !l.shr_mask(sh)) | (shr(x, sh) & l.shr_mask(sh)),
        Left => l.shift_left(x, sh),
        InsertLeft => (d & !l.shl_mask(sh)) | l.shift_left(x, sh),
        SatLeft | SatUnsigned | Narrow | RoundNarrow | SatNarrow | SatRoundNarrow | Long => 0,
    }
}

#[inline(always)]
pub(crate) fn shift_imm(i: Integer<Shift>, s: W, d: W) -> Option<W> {
    match i.size {
        Size::Byte => shift_imm_at::<0>(i, s, d),
        Size::Half => shift_imm_at::<1>(i, s, d),
        Size::Word => shift_imm_at::<2>(i, s, d),
        Size::Double => shift_imm_at::<3>(i, s, d),
    }
}

#[inline(always)]
fn shift_imm_at<const E: u32>(i: Integer<Shift>, s: W, d: W) -> Option<W> {
    use Shift::*;
    let l = L::new(E);
    let w = l.wide();
    let sh = i.immediate;
    match i.kind {
        Right | Accumulate | RoundRight | RoundAccumulate | InsertRight | Left | InsertLeft => {
            let lo = shift_word(i, l, s.0, d.0);
            if i.mode == Mode::Scalar {
                return Some((lo & ones(l.bits), 0));
            }
            Some((lo, if i.length == Length::Q128 { shift_word(i, l, s.1, d.1) } else { 0 }))
        }
        Narrow | RoundNarrow if i.variant == Variant::Base && i.mode == Mode::Vector => {
            let rounding = if i.kind == RoundNarrow { Rounding::Round } else { Rounding::Truncate };
            let lo = even_lanes(w.shift_right(s.0, sh, (Sign::Unsigned, rounding)), l.bits);
            let hi = even_lanes(w.shift_right(s.1, sh, (Sign::Unsigned, rounding)), l.bits);
            Some(i.length.narrow(d, lo | (hi << 32)))
        }
        Long => {
            let h = i.length.half(s);
            let sign = i.variant.sign();
            Some((w.shift_left(l.widen(h, sign), sh), w.shift_left(l.widen(h >> 32, sign), sh)))
        }
        SatLeft | SatUnsigned | Narrow | RoundNarrow | SatNarrow | SatRoundNarrow => None,
    }
}

#[inline(always)]
pub(crate) fn three_different(i: Integer<Different>, n: W, m: W, d: W) -> Option<W> {
    match i.size {
        Size::Byte => three_different_at::<0>(i, n, m, d),
        Size::Half => three_different_at::<1>(i, n, m, d),
        Size::Word | Size::Double => three_different_at::<2>(i, n, m, d),
    }
}

#[inline(always)]
fn three_different_at<const E: u32>(i: Integer<Different>, n: W, m: W, d: W) -> Option<W> {
    use Different::*;
    let l = L::new(E);
    let w = l.wide();
    let halves = (i.length.half(n), i.length.half(m));
    let r = match i.kind {
        AddHigh | SubHigh => {
            let lo = high(i, l, n.0, m.0);
            let hi = high(i, l, n.1, m.1);
            i.length.narrow(d, lo | (hi << 32))
        }
        SubLong => {
            let bias = if i.variant == Variant::Base { l.hi } else { 0 };
            let x = halves.0 ^ bias;
            let y = halves.1 ^ bias;
            let lo = w.sub(expand(x, l.bits), expand(y, l.bits));
            let hi = w.sub(expand(x >> 32, l.bits), expand(y >> 32, l.bits));
            (lo, hi)
        }
        AddLong | AccumulateDiff | AbsDiff => long_sum(i, l, halves, d),
        MultiplyAdd | MultiplySub | Multiply => long_mul(i, l, halves, d),
        AddWide | SubWide => {
            let y0 = l.widen(halves.1, i.variant.sign());
            let y1 = l.widen(halves.1 >> 32, i.variant.sign());
            if i.kind == AddWide {
                (w.add(n.0, y0), w.add(n.1, y1))
            } else {
                (w.sub(n.0, y0), w.sub(n.1, y1))
            }
        }
        Polynomial if l.bits == 8 && i.variant == Variant::Base => pmull_bytes(halves.0, halves.1),
        Polynomial | DoubleAdd | DoubleSub | Double => return None,
    };
    Some(r)
}

#[inline(always)]
fn high(i: Integer<Different>, l: L, x: u64, y: u64) -> u64 {
    let w = l.wide();
    let mut r = if i.kind == Different::AddHigh { w.add(x, y) } else { w.sub(x, y) };
    if i.variant == Variant::Alternate {
        r = w.add(r, w.lo << (l.bits - 1));
    }
    even_lanes(r >> l.bits, l.bits)
}

// The even lanes already occupy double-width slots. Shift the odd lanes into
// the same positions and interleave the results only after the operation.
#[inline(always)]
fn interleave(w: L, even: u64, odd: u64) -> W {
    if w.bits == 64 {
        (even, odd)
    } else {
        (zip32(even, odd, w.bits), zip32(even >> 32, odd >> 32, w.bits))
    }
}

#[inline(always)]
fn long_sum(i: Integer<Different>, l: L, (hn, hm): W, d: W) -> W {
    let w = l.wide();
    let ee = w.lo.wrapping_mul(ones(l.bits));
    let bias = if i.variant == Variant::Alternate { 0 } else { l.hi };
    let (xn, xm) = (hn ^ bias, hm ^ bias);
    let even = sum_slots(i, l, xn & ee, xm & ee);
    let odd = sum_slots(i, l, (xn >> l.bits) & ee, (xm >> l.bits) & ee);
    let (lo, hi) = interleave(w, even, odd);
    if i.kind == Different::AccumulateDiff {
        (w.add(d.0, lo), w.add(d.1, hi))
    } else {
        (lo, hi)
    }
}

#[inline(always)]
fn sum_slots(i: Integer<Different>, l: L, x: u64, y: u64) -> u64 {
    let w = l.wide();
    // Signed lanes have a bias of 2^(b-1). It cancels in a difference.
    if i.kind == Different::AddLong {
        let sum = x.wrapping_add(y);
        return if i.variant == Variant::Alternate { sum } else { w.sub(sum, w.lo << l.bits) };
    }
    let diff = w.sub(x, y);
    let neg = w.spread(diff & w.hi);
    w.sub(diff ^ neg, neg)
}

// Inlining keeps the lane width constant and unrolls the products. SMLAL took 0.67x on wasm32.
#[inline(always)]
fn long_mul(i: Integer<Different>, l: L, (hn, hm): W, d: W) -> W {
    let w = l.wide();
    let ee = w.lo.wrapping_mul(ones(l.bits));
    let bias = if i.variant == Variant::Alternate { 0 } else { l.hi };
    let (xn, xm) = (hn ^ bias, hm ^ bias);
    let even = product(i.variant, l, xn & ee, xm & ee);
    let odd = product(i.variant, l, (xn >> l.bits) & ee, (xm >> l.bits) & ee);
    let (lo, hi) = interleave(w, even, odd);
    if i.kind == Different::MultiplyAdd {
        (w.add(d.0, lo), w.add(d.1, hi))
    } else if i.kind == Different::MultiplySub {
        (w.sub(d.0, lo), w.sub(d.1, hi))
    } else {
        (lo, hi)
    }
}

// With h = 2^(b-1), the signed product is x*y - h*(x+y) + h*h.
#[inline(always)]
fn product(variant: Variant, l: L, x: u64, y: u64) -> u64 {
    let w = l.wide();
    let p = w.mul(x, y);
    match variant {
        Variant::Alternate => p,
        Variant::Base => w.add(w.sub(p, x.wrapping_add(y) << (l.bits - 1)), w.lo << (2 * l.bits - 2)),
    }
}

operand!(Shuffle, 3, Reserved = 0, Unzip = 1, Transpose = 2, Zip = 3);
operand!(Part, 1, First = 0, Second = 1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Permute {
    pub(crate) regs: Registers,
    pub(crate) kind: Shuffle,
    pub(crate) part: Part,
    pub(crate) size: Size,
    pub(crate) length: Length,
}

impl Permute {
    pub(crate) fn decode(word: u32) -> Result<Self, &'static str> {
        let kind = Shuffle::new(byte(word, 12, 2));
        if kind == Shuffle::Reserved {
            return Err("permute (reserved opcode)\0");
        }
        let size = Size::new(byte(word, 22, 2));
        let length = Length::new(byte(word, 30, 1));
        if size == Size::Double && length == Length::D64 {
            return Err("permute (1D reserved)\0");
        }
        Ok(Self { regs: Registers::decode(word), kind, part: Part::new(byte(word, 14, 1)), size, length })
    }

    pub(crate) fn store(self) -> Insn {
        let mut i = self.regs.store(Op::VPERM);
        i.a = self.kind.code() | (self.part.code() << 2);
        i.b = self.size.code();
        i.c = self.length.code();
        i
    }

    #[inline(always)]
    pub(crate) fn of(i: &Insn) -> Self {
        Self { regs: Registers::of(i), kind: Shuffle::new(i.a), part: Part::new(i.a >> 2), size: Size::new(i.b), length: Length::new(i.c) }
    }

    #[inline(always)]
    pub(crate) fn exec(self, st: &mut CpuState) -> Flow {
        let n = st.v_pair(self.regs.rn);
        let m = st.v_pair(self.regs.rm);
        if self.kind == Shuffle::Unzip {
            let part = u32::from(self.part.code());
            let ev = match self.size {
                Size::Byte => self.unzip::<8>(n, m, part * 8),
                Size::Half => self.unzip::<16>(n, m, part * 16),
                Size::Word => self.unzip::<32>(n, m, part * 32),
                Size::Double => {
                    if self.part == Part::First {
                        (n.0, m.0)
                    } else {
                        (n.1, m.1)
                    }
                }
            };
            st.set_v_pair(self.regs.rd, ev);
            return Flow::Next;
        }
        let out = match self.size {
            Size::Byte => self.apply::<0>(n, m),
            Size::Half => self.apply::<1>(n, m),
            Size::Word => self.apply::<2>(n, m),
            Size::Double => self.apply::<3>(n, m),
        };
        st.set_v_pair(self.regs.rd, out);
        Flow::Next
    }

    #[cfg(feature = "aarch32")]
    pub(crate) fn pair(self, n: W, m: W) -> (W, W) {
        match self.size {
            Size::Byte => self.parts::<0, 8>(n, m),
            Size::Half => self.parts::<1, 16>(n, m),
            Size::Word => self.parts::<2, 32>(n, m),
            Size::Double => ((n.0, m.0), (n.1, m.1)),
        }
    }

    #[cfg(feature = "aarch32")]
    #[inline(always)]
    fn parts<const E: u32, const B: u32>(self, n: W, m: W) -> (W, W) {
        if self.kind == Shuffle::Unzip {
            (self.unzip::<B>(n, m, 0), self.unzip::<B>(n, m, B))
        } else {
            let second = Self { part: Part::Second, ..self };
            (self.apply::<E>(n, m), second.apply::<E>(n, m))
        }
    }

    #[inline(always)]
    fn unzip<const B: u32>(self, n: W, m: W, sh: u32) -> W {
        // Selecting the length before packing bytes took 0.72–0.95x on native UZP1 and UZP2.
        if B == 8 {
            let pack = |x: u64| even_lanes(x >> sh, B);
            return match self.length {
                Length::Q128 => (pack(n.0) | (pack(n.1) << 32), pack(m.0) | (pack(m.1) << 32)),
                Length::D64 => (pack(n.0) | (pack(m.0) << 32), 0),
            };
        }
        let x = even_lanes(n.0 >> sh, B);
        let y = even_lanes(m.0 >> sh, B);
        if self.length == Length::D64 {
            (x | (y << 32), 0)
        } else {
            (x | (even_lanes(n.1 >> sh, B) << 32), y | (even_lanes(m.1 >> sh, B) << 32))
        }
    }
    #[inline(always)]
    fn apply<const E: u32>(self, n: W, m: W) -> W {
        let q = self.length == Length::Q128;
        let part = u32::from(self.part.code());
        let l = L::new(E);
        let b = l.bits;
        if b == 64 {
            // two lanes in a vector: every form takes the same lane of each source
            return if part & 1 != 0 { (n.1, m.1) } else { (n.0, m.0) };
        }
        match self.kind {
            Shuffle::Transpose => {
                // TRN: the even (or odd) lanes of Rn and Rm in turn
                let e = l.wide().lo.wrapping_mul(ones(b));
                // Sharing the shift across both words took 0.75–0.78x on native TRN1 and TRN2.
                if b == 32 {
                    let shift = part * 32;
                    let word = |x: u64, y: u64| ((x >> shift) & e) | ((y >> shift) << 32);
                    return (word(n.0, m.0), if q { word(n.1, m.1) } else { 0 });
                }
                if part == 0 {
                    ((n.0 & e) | ((m.0 & e) << b), if q { (n.1 & e) | ((m.1 & e) << b) } else { 0 })
                } else {
                    (((n.0 >> b) & e) | (m.0 & !e), if q { ((n.1 >> b) & e) | (m.1 & !e) } else { 0 })
                }
            }
            Shuffle::Unzip | Shuffle::Zip | Shuffle::Reserved => {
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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Extract {
    pub(crate) regs: Registers,
    pub(crate) offset: u32,
    pub(crate) length: Length,
}

impl Extract {
    pub(crate) fn decode(word: u32) -> Result<Self, &'static str> {
        let offset = u32::from(byte(word, 11, 4));
        let length = Length::new(byte(word, 30, 1));
        if length == Length::D64 && offset >= 8 {
            return Err("EXT (reserved)\0");
        }
        Ok(Self { regs: Registers::decode(word), offset, length })
    }

    pub(crate) fn store(self) -> Insn {
        let mut i = self.regs.store(Op::VEXT);
        i.b = self.length.code();
        i.imm = i64::from(self.offset);
        i
    }

    #[inline(always)]
    pub(crate) fn of(i: &Insn) -> Self {
        Self { regs: Registers::of(i), length: Length::new(i.b), offset: low32(i.imm.cast_unsigned()) & 15 }
    }

    #[inline(always)]
    pub(crate) fn exec(self, st: &mut CpuState) -> Flow {
        let n = st.v_pair(self.regs.rn);
        // Skipping the second register for a zero offset took 0.65x on wasm32 EXT.16B.
        if self.offset == 0 {
            st.set_v_pair(self.regs.rd, if self.length == Length::Q128 { n } else { (n.0, 0) });
            return Flow::Next;
        }
        let m = st.v_pair(self.regs.rm);
        let shift = (self.offset & 7) * 8;
        if self.length == Length::D64 {
            // One double-width shift took 0.87x on wasm32 EXT.8B.
            let both = u128::from(n.0) | (u128::from(m.0) << 64);
            st.set_v(self.regs.rd, ((both >> shift) & u128::from(u64::MAX)).to_le_bytes());
            return Flow::Next;
        }
        let window = |lo: u64, hi: u64| (lo >> shift) | hi.unbounded_shl(64 - shift);
        let result = if self.offset < 8 { (window(n.0, n.1), window(n.1, m.0)) } else { (window(n.1, m.0), window(m.0, m.1)) };
        st.set_v_pair(self.regs.rd, result);
        Flow::Next
    }
}

// The lane at byte offset off (a multiple of the lane width, below 16) of the vector.
#[inline(always)]
pub(crate) fn lane_at(s: W, off: u32, l: L) -> u64 {
    let off = off & 15;
    (if off < 8 { s.0 >> (8 * off) } else { s.1 >> (8 * (off - 8)) }) & ones(l.bits)
}

#[test]
fn signed_saturation_keeps_adjacent_lanes_independent() {
    let l = L::new(2);
    let x = 0x8000_0000_7fff_ffff;
    let y = 0xffff_ffff_0000_0001;
    assert_eq!(saturating_add(l, Sign::Signed, x, y), (x, l.hi));
    assert_eq!(saturating_sub(l, Sign::Signed, x, y), (0x8000_0001_7fff_fffe, 0));
    assert_eq!(saturating_sub(l, Sign::Signed, x, 1 << 32), (x, 1 << 63));
}

// The emitter supplies byte indices in place of registers to build shuffle masks.
#[cfg(feature = "jit")]
pub(crate) fn two_reg(i: &Insn, s: W, d: W) -> Option<(W, bool)> {
    miscellaneous(Integer::of(i, Misc::new), s, d)
}

#[cfg(feature = "jit")]
pub(crate) const PERMUTE: fn(u32, u32, u32, bool, W, W) -> W = |kind, part, size, q, n, m| {
    let op = Permute {
        regs: Registers::decode(0),
        kind: Shuffle::new(byte(kind, 0, 2)),
        part: Part::new(byte(part, 0, 1)),
        size: Size::new(byte(size, 0, 2)),
        length: Length::new(u8::from(q)),
    };

    let shift = (part & 1) * op.size.bits();
    match (op.kind, op.size) {
        (Shuffle::Unzip, Size::Byte) => op.unzip::<8>(n, m, shift),
        (Shuffle::Unzip, Size::Half) => op.unzip::<16>(n, m, shift),
        (Shuffle::Unzip, Size::Word) => op.unzip::<32>(n, m, shift),
        (_, Size::Byte) => op.apply::<0>(n, m),
        (_, Size::Half) => op.apply::<1>(n, m),
        (_, Size::Word) => op.apply::<2>(n, m),
        (_, Size::Double) => op.apply::<3>(n, m),
    }
};
#[cfg(feature = "jit")]
pub(crate) const EXT: fn(u32, bool, W, W) -> W = |offset, q, n, m| {
    let shift = 8 * (offset & 15);
    let a = u128::from_le_bytes(join(if q { n } else { (n.0, m.0) }));
    let b = u128::from_le_bytes(join(m));
    let (lo, hi) = split(&((a >> shift) | b.unbounded_shl(128 - shift)).to_le_bytes());
    (lo, if q { hi } else { 0 })
};
#[cfg(feature = "jit")]
pub(crate) use {EXT as ext, PERMUTE as permute};
