// FEAT_SHA512 and FEAT_SHA3: the SHA-512 hash steps (SHA512H, SHA512H2, SHA512SU0, SHA512SU1) and the Keccak helpers EOR3, BCAX, RAX1 and XAR (FIPS 180-4, FIPS 202).
// All of them work on whole 128-bit registers as two 64-bit lanes and touch no flags, memory or FPSR, so none can fault.
use crate::vmem::Mem;
use crate::decode::{Insn, Op, EMPTY};
use crate::features::Feat;
use crate::state::*;

pub const REPORTS: &[Feat] = &[Feat::SHA512, Feat::SHA3];
pub const ENDS_BLOCK: bool = false;
pub const TOP: u32 = super::top(&[0x0e]);

// Insn: b = the kind below, rd = Vd, rn = Vn, rm = Vm, ra = Va (EOR3, BCAX), imm = the rotate of XAR.
const SHA512H: u8 = 0;
const SHA512H2: u8 = 1;
const SHA512SU0: u8 = 2;
const SHA512SU1: u8 = 3;
pub(crate) const EOR3: u8 = 4;
pub(crate) const BCAX: u8 = 5;
pub(crate) const RAX1: u8 = 6;
pub(crate) const XAR: u8 = 7;

pub fn decode(w: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    let mut i = Insn { op: Op::SHA512_SHA3, rd: (w & 31) as u8, rn: ((w >> 5) & 31) as u8, rm: ((w >> 16) & 31) as u8, ..EMPTY };
    if (w & 0xff000000) != 0xce000000 {
        return None;
    }
    let kind = if (w & 0xffe08000) == 0xce000000 {
        i.ra = ((w >> 10) & 31) as u8;
        EOR3
    } else if (w & 0xffe08000) == 0xce200000 {
        i.ra = ((w >> 10) & 31) as u8;
        BCAX
    } else if (w & 0xffe00000) == 0xce800000 {
        i.imm = ((w >> 10) & 63) as i64;
        XAR
    } else if (w & 0xffe0fc00) == 0xce608000 {
        SHA512H
    } else if (w & 0xffe0fc00) == 0xce608400 {
        SHA512H2
    } else if (w & 0xffe0fc00) == 0xce608800 {
        SHA512SU1
    } else if (w & 0xffe0fc00) == 0xce608c00 {
        RAX1
    } else if (w & 0xfffffc00) == 0xcec08000 {
        SHA512SU0
    } else {
        return None;
    };
    i.b = kind;
    Some(Ok(i))
}

#[inline(always)]
fn big_sigma1(x: u64) -> u64 {
    x.rotate_right(14) ^ x.rotate_right(18) ^ x.rotate_right(41)
}
#[inline(always)]
fn big_sigma0(x: u64) -> u64 {
    x.rotate_right(28) ^ x.rotate_right(34) ^ x.rotate_right(39)
}
#[inline(always)]
fn small_sigma0(x: u64) -> u64 {
    x.rotate_right(1) ^ x.rotate_right(8) ^ (x >> 7)
}
#[inline(always)]
fn small_sigma1(x: u64) -> u64 {
    x.rotate_right(19) ^ x.rotate_right(61) ^ (x >> 6)
}

#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, _m: &mut Mem) -> Flow {
    let (d0, d1) = vr2(st, i.rd);
    let (n0, n1) = vr2(st, i.rn);
    let (m0, m1) = vr2(st, i.rm);
    let (r0, r1) = match i.b {
        // Two rounds of SHA-512 (SHA512H, with the sum of the round constant and message word in Vd) and the matching new state (SHA512H2).
        SHA512H => {
            let t1 = ((m1 & n0) ^ (!m1 & n1)).wrapping_add(big_sigma1(m1)).wrapping_add(d1);
            let t = t1.wrapping_add(m0);
            let t0 = ((t & m1) ^ (!t & n0)).wrapping_add(big_sigma1(t)).wrapping_add(d0);
            (t0, t1)
        }
        SHA512H2 => {
            let t1 = ((n0 & m1) ^ (n0 & m0) ^ (m1 & m0)).wrapping_add(big_sigma0(m0)).wrapping_add(d1);
            let t0 = ((t1 & m0) ^ (t1 & m1) ^ (m1 & m0)).wrapping_add(big_sigma0(t1)).wrapping_add(d0);
            (t0, t1)
        }
        SHA512SU0 => (d0.wrapping_add(small_sigma0(d1)), d1.wrapping_add(small_sigma0(n0))),
        SHA512SU1 => (d0.wrapping_add(small_sigma1(n0)).wrapping_add(m0), d1.wrapping_add(small_sigma1(n1)).wrapping_add(m1)),
        RAX1 => (n0 ^ m0.rotate_left(1), n1 ^ m1.rotate_left(1)),
        XAR => {
            let r = (i.imm & 63) as u32;
            ((n0 ^ m0).rotate_right(r), (n1 ^ m1).rotate_right(r))
        }
        EOR3 => {
            let (a0, a1) = vr2(st, i.ra);
            (n0 ^ m0 ^ a0, n1 ^ m1 ^ a1)
        }
        _ => {
            let (a0, a1) = vr2(st, i.ra);
            (n0 ^ (m0 & !a0), n1 ^ (m1 & !a1))
        }
    };
    vw2(st, i.rd, r0, r1);
    Flow::Next
}
