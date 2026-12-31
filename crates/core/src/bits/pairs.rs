#![forbid(unsafe_code)]

use super::*;

#[cfg(kani)]
fn shift_reference(value: u64, amount: u64, code: u64) -> u64 {
    let bits = Width::new(low8(code >> 2)).bits();
    let by = low32(amount) % bits;
    let v = value & ones(bits);
    let result = match Shift::new(low8(code)) {
        Shift::Lsl => v << by,
        Shift::Lsr => v >> by,
        Shift::Asr => (sign_extend(v, bits) >> by).cast_unsigned(),
        Shift::Ror => (v >> by) | v.unbounded_shl(bits - by),
    };
    result & ones(bits)
}

fn plain_extend(value: u64, left: u64, code: u64) -> u64 {
    let extended = match Extend::new(low8(code)) {
        Extend::Uxtb => u64::from(low8(value)),
        Extend::Uxth => u64::from(low16(value)),
        Extend::Uxtw => u64::from(low32(value)),
        Extend::Sxtb => sign_extend8(value),
        Extend::Sxth => sign_extend16(value),
        Extend::Sxtw => sign_extend32(value),
        Extend::Uxtx | Extend::Sxtx => value,
    };
    extended << (low32(left) % 5)
}

pub struct Pair {
    pub name: &'static str,
    pub fast: fn(u64, u64, u64) -> u64,
    pub plain: fn(u64, u64, u64) -> u64,
}
#[cfg(not(kani))]
fn sum_inputs(code: u64) -> (Width, bool) {
    (Width::new(low8(code >> 1)), code & 1 != 0)
}

pub const PAIRS: &[Pair] = &[
    #[cfg(kani)]
    Pair {
        name: "shift",
        fast: |value, amount, code| {
            let width = Width::new(low8(code >> 2));
            Shift::new(low8(code)).immediate(width, value, low32(amount) % width.bits())
        },
        plain: shift_reference,
    },
    Pair { name: "extend", fast: |value, left, code| Extend::new(low8(code)).apply(value, low32(left) % 5), plain: plain_extend },
    #[cfg(not(kani))]
    Pair { name: "umulh", fast: |a, b, _| umulh(a, b), plain: |a, b, _| u64::try_from((u128::from(a) * u128::from(b)) >> 64).unwrap_or_default() },
    #[cfg(not(kani))]
    Pair {
        name: "sum",
        fast: |a, b, code| {
            let (width, carry) = sum_inputs(code);
            let result = sum(width, a, b, carry);
            result.value ^ u64::from(result.flags().get())
        },
        plain: |a, b, code| {
            let (width, carry) = sum_inputs(code);
            let (value, flags) = plain_sum(width, a, b, carry);
            value ^ u64::from(flags.get())
        },
    },
    #[cfg(not(kani))]
    Pair {
        name: "sign_extend",
        fast: |a, _, n| sign_extend(a, 1 + (low32(n) & 63)).cast_unsigned(),
        plain: |a, _, n| i64::try_from(plain_sign_extend(a, 1 + (low32(n) & 63))).unwrap_or_default().cast_unsigned(),
    },
    Pair {
        name: "condition",
        fast: |a, b, _| u64::from(Cond::new(low8(b)).holds(low32(a) << 28)),
        plain: |a, b, _| u64::from(Cond::new(low8(b)).plain(low32(a) << 28)),
    },
];

#[cfg(kani)]
#[kani::proof]
fn pairs_match() {
    let index = kani::any_where(|k: &usize| *k < PAIRS.len());
    let (a, b, c) = kani::any();
    if let Some(pair) = PAIRS.get(index) {
        assert!((pair.fast)(a, b, c) == (pair.plain)(a, b, c));
        kani::cover!(index == 0, "shift");
        kani::cover!(index == 1, "extend");
        kani::cover!(index == 2, "condition");
    }
}
