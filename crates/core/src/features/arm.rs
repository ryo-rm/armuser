#![forbid(unsafe_code)]

use super::*;
const fn row(name: &'static str, bit: u32, hwcap: u64) -> Feature {
    Feature { name, bit, base: false, hwcap, hwcap2: 0, fields: &[], need: v8(0), off: "disabled AArch32 instruction\0" }
}
// The cryptographic extension and CRC32 set bits of AT_HWCAP2 only.
const fn crypto(name: &'static str, bit: u32, hwcap2: u64) -> Feature {
    Feature { hwcap2, ..row(name, bit, 0) }
}
const TABLE: &[Feature] = &[
    Feature { base: true, ..row("ARM and Thumb-2\0", 0, (1 << 1) | (1 << 2) | (1 << 4) | (1 << 7) | (1 << 17) | (1 << 18)) },
    row("TLS\0", 1, 1 << 15),
    row("scalar VFP\0", 2, (1 << 6) | (1 << 13) | (1 << 16) | (1 << 19)),
    row("Advanced SIMD\0", 3, 1 << 12),
    crypto("CRC32\0", 4, 1 << 4),
    crypto("AES\0", 5, 1 << 0),
    crypto("PMULL\0", 6, 1 << 1),
    crypto("SHA1\0", 7, 1 << 2),
    crypto("SHA256\0", 8, 1 << 3),
    row("dot product\0", 9, 1 << 24),
    row("rounding doubling multiply accumulate\0", 10, 0),
    row("half-precision scalar floating point\0", 11, 1 << 22),
    row("half-precision Advanced SIMD\0", 12, 1 << 23),
];
pub const TLS: u64 = 1 << 1;
pub const VFP: u64 = 1 << 2;
pub const NEON: u64 = 1 << 3;
pub const CRC32: u64 = 1 << 4;
pub const AES: u64 = 1 << 5;
pub const PMULL: u64 = 1 << 6;
pub const SHA1: u64 = 1 << 7;
pub const SHA256: u64 = 1 << 8;
pub const DOT: u64 = 1 << 9;
pub const RDM: u64 = 1 << 10;
pub const FP16: u64 = 1 << 11;
pub const FP16_SIMD: u64 = 1 << 12;
pub const fn all() -> u64 {
    let mut bits = 0;
    let mut rows = TABLE;
    while let [row, rest @ ..] = rows {
        bits |= 1 << row.bit;
        rows = rest;
    }
    bits
}
pub fn select(bits: u64) -> Result<u64, bool> {
    let base = TABLE.iter().filter(|f| f.base).fold(0, |set, f| set | (1 << f.bit));
    select_from!(bits, TABLE, all(), base, |k| match k {
        3 => VFP,
        5 | 7 | 8 | 9 | 10 => NEON,
        6 => NEON | AES,
        11 => VFP,
        12 => NEON | FP16,
        _ => 0u64,
    })
}
pub fn hwcaps(bits: u64) -> (u64, u64) {
    hwcaps_from!(bits, TABLE)
}
