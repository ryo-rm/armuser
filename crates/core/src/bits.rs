#![forbid(unsafe_code)]

#[path = "integer.rs"]
mod integer;
pub use integer::{length, low32};

#[inline]
pub fn low8(value: u64) -> u8 {
    let [a, ..] = value.to_le_bytes();
    a
}
#[inline]
pub fn low16(value: u64) -> u16 {
    let [a, b, ..] = value.to_le_bytes();
    u16::from_le_bytes([a, b])
}
#[inline]
pub fn high32(value: u64) -> u32 {
    low32(value >> 32)
}
#[inline]
pub fn index(value: u32) -> usize {
    usize::try_from(value).unwrap_or(0)
}
#[inline]
pub fn ones(n: u32) -> u64 {
    u64::MAX.unbounded_shr(64u32.saturating_sub(n))
}
#[inline]
pub fn field(word: u32, lo: u32, len: u32) -> u32 {
    word.unbounded_shr(lo) & low32(ones(len))
}
#[inline]
pub fn byte(word: u32, lo: u32, len: u32) -> u8 {
    low8(u64::from(field(word, lo, len)))
}
#[inline]
pub fn bit(word: u32, n: u32) -> bool {
    field(word, n, 1) != 0
}

// Inclusive high and low bit positions in an instruction encoding.
#[inline]
pub fn range(word: u32, hi: u32, lo: u32) -> u32 {
    field(word, lo, hi.wrapping_sub(lo).wrapping_add(1))
}

// Rotate the low w bits of v right by r. w is a power of two, at most 64.
#[inline(always)]
pub fn ror_w(v: u64, r: u32, w: u32) -> u64 {
    let r = r & (w.wrapping_sub(1));
    if r == 0 {
        return v & ones(w);
    }
    (v.wrapping_shr(r) | v.wrapping_shl(w.wrapping_sub(r))) & ones(w)
}

// Floating-point immediate shared by AArch32 and AArch64. Type 1 selects double precision.
pub fn vfp_expand(ftype: u32, imm8: u32) -> u64 {
    let (sign, b6, b54, frac) = (u64::from(bit(imm8, 7)), u64::from(bit(imm8, 6)), u64::from(field(imm8, 4, 2)), u64::from(imm8 & 15));
    if ftype == 1 {
        let exp = ((b6 ^ 1) << 10) | ((if b6 != 0 { 0xff } else { 0 }) << 2) | b54;
        return (sign << 63) | (exp << 52) | (frac << 48);
    }
    let exp = ((b6 ^ 1) << 7) | ((if b6 != 0 { 0x1f } else { 0 }) << 2) | b54;
    (sign << 31) | (exp << 23) | (frac << 19)
}

// Signed value of the low bits, for widths 1..=64.
#[inline]
pub fn sign_extend(value: u64, bits: u32) -> i64 {
    let shift = 64u32.wrapping_sub(bits);
    value.wrapping_shl(shift).cast_signed().wrapping_shr(shift)
}
#[inline]
pub fn sign_extend8(value: u64) -> u64 {
    i64::from(low8(value).cast_signed()).cast_unsigned()
}
#[inline]
pub fn sign_extend16(value: u64) -> u64 {
    i64::from(low16(value).cast_signed()).cast_unsigned()
}
#[inline]
pub fn sign_extend32(value: u64) -> u64 {
    sign_extend(value, 32).cast_unsigned()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reg(u8);
impl Reg {
    #[inline]
    pub fn new(number: u8) -> Self {
        Self(number & 31)
    }
    #[inline]
    pub fn number(self) -> u8 {
        self.0
    }
}

impl Width {
    #[inline]
    pub fn bits(self) -> u32 {
        match self {
            Self::W32 => 32,
            Self::X64 => 64,
        }
    }
    // Constant widths fold flag tests. Native ADCS took 1.45x as long with a dynamic width.
    #[inline(always)]
    pub fn specialize(self, mut f: impl FnMut(Self)) {
        match self {
            Self::W32 => f(Self::W32),
            Self::X64 => f(Self::X64),
        }
    }
    #[inline]
    pub fn truncate(self, value: u64) -> u64 {
        match self {
            Self::W32 => u64::from(low32(value)),
            Self::X64 => value,
        }
    }
    #[inline]
    pub fn sign_bit(self, value: u64) -> u32 {
        low32(value.wrapping_shr(self.bits().wrapping_sub(1))) & 1
    }
}

#[inline]
pub fn rotate_right(width: Width, value: u64, by: u32) -> u64 {
    match width {
        Width::W32 => u64::from(low32(value).rotate_right(by)),
        Width::X64 => value.rotate_right(by),
    }
}

// A field and its stored byte use the same encoding in both directions.
macro_rules! operand {
    ($name:ident, $mask:literal, $zero:ident = 0, $($case:ident = $code:literal),+) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum $name { $zero, $($case),+ }
        impl $name {
            #[inline]
            pub const fn new(code: u8) -> Self {
                match code & $mask { $($code => Self::$case,)+ _ => Self::$zero }
            }
            #[inline]
            pub fn code(self) -> u8 {
                match self { Self::$zero => 0, $(Self::$case => $code,)+ }
            }
        }
    };
}
pub(crate) use operand;
self::operand!(Width, 1, W32 = 0, X64 = 1);
operand!(Shift, 3, Lsl = 0, Lsr = 1, Asr = 2, Ror = 3);
operand!(Extend, 7, Uxtb = 0, Uxth = 1, Uxtw = 2, Uxtx = 3, Sxtb = 4, Sxth = 5, Sxtw = 6, Sxtx = 7);
operand! {
    Cond, 15,
    Eq = 0, Ne = 1, Cs = 2, Cc = 3, Mi = 4, Pl = 5, Vs = 6, Vc = 7,
    Hi = 8, Ls = 9, Ge = 10, Lt = 11, Gt = 12, Le = 13, Al = 14, Nv = 15
}

impl Shift {
    #[inline]
    pub fn immediate(self, width: Width, value: u64, amount: u32) -> u64 {
        // Skipping shift dispatch for zero saves a branch table. Unshifted ADD took 1.25x as long on wasm32 without it.
        #[cfg(target_arch = "wasm32")]
        if amount == 0 {
            return width.truncate(value);
        }
        self.apply(width, value, amount)
    }

    #[inline]
    pub fn apply(self, width: Width, value: u64, amount: u32) -> u64 {
        let v = width.truncate(value);
        match self {
            Self::Lsl => width.truncate(v.wrapping_shl(amount)),
            Self::Lsr => v.wrapping_shr(amount),
            Self::Asr => match width {
                Width::W32 => u64::from(low32(v).cast_signed().wrapping_shr(amount).cast_unsigned()),
                Width::X64 => v.cast_signed().wrapping_shr(amount).cast_unsigned(),
            },
            Self::Ror => rotate_right(width, v, amount),
        }
    }
}

impl Extend {
    #[inline]
    pub fn apply(self, value: u64, left: u32) -> u64 {
        let unused = match self {
            Self::Uxtb | Self::Sxtb => 56,
            Self::Uxth | Self::Sxth => 48,
            Self::Uxtw | Self::Sxtw => 32,
            Self::Uxtx | Self::Sxtx => 0,
        };
        let top = value.wrapping_shl(unused);
        let extended = match self {
            Self::Uxtb | Self::Uxth | Self::Uxtw | Self::Uxtx => top.wrapping_shr(unused),
            Self::Sxtb | Self::Sxth | Self::Sxtw | Self::Sxtx => top.cast_signed().wrapping_shr(unused).cast_unsigned(),
        };
        extended.wrapping_shl(left)
    }
}

// For each NZCV value, bit c is the outcome of condition c.
impl Cond {
    const fn plain(self, pstate: u32) -> bool {
        let n = pstate & (1 << 31) != 0;
        let z = pstate & (1 << 30) != 0;
        let c = pstate & (1 << 29) != 0;
        let v = pstate & (1 << 28) != 0;
        match self {
            Self::Eq => z,
            Self::Ne => !z,
            Self::Cs => c,
            Self::Cc => !c,
            Self::Mi => n,
            Self::Pl => !n,
            Self::Vs => v,
            Self::Vc => !v,
            Self::Hi => c && !z,
            Self::Ls => !c || z,
            Self::Ge => n == v,
            Self::Lt => n != v,
            Self::Gt => n == v && !z,
            Self::Le => n != v || z,
            Self::Al | Self::Nv => true,
        }
    }
    #[inline]
    pub fn holds(self, pstate: u32) -> bool {
        // Bypass the NZCV dependency. Native CCMP immediate with AL took 1.07x as long without this shortcut.
        matches!(self, Self::Al | Self::Nv) || cond_holds(pstate, self.code())
    }
}

const CONDITIONS: [u16; 16] = {
    let mut masks = [0; 16];
    let mut slots = masks.as_mut_slice();
    let mut flags = 0u32;
    while let Some((mask, rest)) = slots.split_first_mut() {
        let mut c = 0;
        while c < 16 {
            if Cond::new(c).plain(flags << 28) {
                *mask |= 1 << c;
            }
            c += 1;
        }
        flags += 1;
        slots = rest;
    }
    masks
};

#[inline]
pub fn cond_holds(pstate: u32, code: u8) -> bool {
    let mask = CONDITIONS.get(index(pstate >> 28)).copied().unwrap_or(0);
    mask & (1 << (code & 15)) != 0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Nzcv(u32);
impl Nzcv {
    #[inline]
    pub fn new(nibble: u8) -> Self {
        Self(u32::from(nibble) << 28)
    }
    #[inline]
    pub fn get(self) -> u32 {
        self.0
    }
    #[inline]
    pub fn code(self) -> u8 {
        low8(u64::from(self.0 >> 28))
    }
}

#[inline]
pub fn nz(width: Width, value: u64) -> Nzcv {
    Nzcv((width.sign_bit(value) << 31) | (u32::from(value == 0) << 30))
}

#[derive(Clone, Copy)]
pub struct Sum {
    pub value: u64,
    width: Width,
    a: u64,
    b: u64,
    carry: bool,
}
impl Sum {
    // Signed overflow requires both inputs to differ in sign from the result.
    #[inline]
    pub fn flags(self) -> Nzcv {
        let overflow = self.width.sign_bit((self.a ^ self.value) & (self.b ^ self.value));
        Nzcv(nz(self.width, self.value).0 | (u32::from(self.carry) << 29) | (overflow << 28))
    }
}

pub type CarryIn = bool;

#[inline]
pub fn sum(width: Width, a: u64, b: u64, carry: CarryIn) -> Sum {
    let (value, carry) = match width {
        Width::W32 => {
            let (value, carry) = low32(a).carrying_add(low32(b), carry);
            (u64::from(value), carry)
        }
        Width::X64 => a.carrying_add(b, carry),
    };
    Sum { value, width, a, b, carry }
}

// On wasm32 a single wide middle sum can be folded back into a call to a 128-bit multiply.
#[cfg(any(target_arch = "wasm32", test, kani))]
#[inline(always)]
fn high_product(ll: u64, lh: u64, hl: u64, hh: u64) -> u64 {
    let (middle, first) = high32(ll).overflowing_add(low32(lh));
    let (_, second) = middle.overflowing_add(low32(hl));
    hh.wrapping_add(lh >> 32).wrapping_add(hl >> 32).wrapping_add(u64::from(first)).wrapping_add(u64::from(second))
}

#[cfg(any(target_arch = "wasm32", test))]
#[inline(always)]
pub fn umulh(a: u64, b: u64) -> u64 {
    let (al, ah) = (u64::from(low32(a)), a >> 32);
    let (bl, bh) = (u64::from(low32(b)), b >> 32);
    high_product(al * bl, al * bh, ah * bl, ah * bh)
}

#[cfg(kani)]
#[kani::proof]
fn high_product_matches_reference() {
    // Independent partial products cover every 32-by-32 product, including both middle carries.
    let (ll, lh, hl, hh): (u64, u64, u64, u64) = kani::any();
    let middle = u128::from(ll >> 32) + u128::from(lh) + u128::from(hl);
    let high = u128::from(hh) + (middle >> 32);
    assert!(u128::from(high_product(ll, lh, hl, hh)) == (high & u128::from(u64::MAX)));
    kani::cover!(low32(lh) == u32::MAX && low32(hl) == u32::MAX && high32(ll) == u32::MAX);
}

#[cfg(any(test, kani))]
fn plain_sign_extend(value: u64, bits: u32) -> i128 {
    let modulus = 1i128 << bits;
    let low = i128::from(value) & (modulus - 1);
    if low >= modulus / 2 {
        low - modulus
    } else {
        low
    }
}

#[cfg(any(test, kani))]
pub fn plain_sum(width: Width, a: u64, b: u64, carry: CarryIn) -> (u64, Nzcv) {
    let bits = width.bits();
    let signed = |x| plain_sign_extend(x, bits);
    let unsigned = |x| u128::from(width.truncate(x));
    let total = unsigned(a) + unsigned(b) + u128::from(carry);
    let value = u64::try_from(total & u128::from(ones(bits))).unwrap_or_default();
    let negative = signed(value) < 0;
    let overflow = signed(a) + signed(b) + i128::from(carry) != signed(value);
    let flags = u8::from(negative) * 8 + u8::from(value == 0) * 4 + u8::from(total != u128::from(value)) * 2 + u8::from(overflow);
    (value, Nzcv::new(flags))
}

#[cfg(any(test, kani))]
#[path = "bits/pairs.rs"]
mod pairs;
#[cfg(test)]
pub use pairs::PAIRS;

#[test]
fn reference_pairs() {
    let mut seed = 88172645463325252u64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for pair in PAIRS {
        let check = |a, b, c| assert_eq!((pair.fast)(a, b, c), (pair.plain)(a, b, c), "{}({a}, {b}, {c})", pair.name);
        for n in 0..8 {
            for a in 0..1 << (n + 1) {
                for b in 0..1 << (n + 1) {
                    check(a, b, n);
                }
            }
        }
        let edges = [0, 1, 1 << 31, 0xffff_ffff, 1 << 32, i64::MAX.cast_unsigned(), 1 << 63, u64::MAX];
        for a in edges {
            for b in edges {
                for n in 0..64 {
                    check(a, b, n);
                }
            }
        }
        for _ in 0..1 << 20 {
            check(next(), next(), next());
        }
    }
}

#[cfg(kani)]
#[kani::proof]
fn sum_matches_reference() {
    let (a, b): (u64, u64) = kani::any();
    let width = if kani::any() { Width::X64 } else { Width::W32 };
    let carry = kani::any();
    let result = sum(width, a, b, carry);
    let (value, flags) = plain_sum(width, a, b, carry);
    assert!(result.value == value && result.flags() == flags);
    kani::cover!(result.carry && bit(result.flags().get(), 28));
}

#[cfg(kani)]
#[kani::proof]
fn sign_extend_matches_reference() {
    let (value, bits): (u64, u32) = kani::any();
    kani::assume(bits >= 1 && bits <= 64);
    assert!(i128::from(sign_extend(value, bits)) == plain_sign_extend(value, bits));
    kani::cover!(bits == 64 && value == u64::MAX);
}
