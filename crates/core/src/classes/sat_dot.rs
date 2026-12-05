// FEAT_RDM: SQRDMLAH and SQRDMLSH (vector, by element and scalar). FEAT_DotProd: SDOT and UDOT. FEAT_I8MM: USDOT, SUDOT, SMMLA, UMMLA and USMMLA.
// Also the scalar saturating doubling multiplies SQDMULL, SQDMLAL and SQDMLSL (register and by element), which complete no feature alone.
// Every product is computed in 128 bits, so only the final saturation can lose a bit; a saturated result sets FPSR.QC.
use crate::vmem::Mem;
use crate::decode::{Insn, Op, EMPTY};
use crate::features::Feat;
use crate::state::*;

pub const REPORTS: &[Feat] = &[Feat::RDM, Feat::DotProd, Feat::I8MM];
pub const ENDS_BLOCK: bool = false;
pub const TOP: u32 = super::top(&[0x0e, 0x0f, 0x1e, 0x1f]);

// Insn: a = the group below, b = the variant, c = the size field (the element is 8 << c bits), imm = the index of the element of Rm or -1 for the register form,
// sf = Q, ra = 1 for the scalar form, rd, rn, rm = the registers.
const RDM: u8 = 0; // b: 0 SQRDMLAH, 1 SQRDMLSH
const DOT: u8 = 1; // b: 0 SDOT, 1 UDOT, 2 USDOT, 3 SUDOT
const MMLA: u8 = 2; // b: 0 SMMLA, 1 UMMLA, 2 USMMLA
const DMUL: u8 = 3; // b: 0 SQDMULL, 1 SQDMLAL, 2 SQDMLSL; c = 1: halfwords to words, 2: words to doublewords

pub fn decode(w: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    let size = ((w >> 22) & 3) as u8;
    let (h, l, m) = ((w >> 11) & 1, (w >> 21) & 1, (w >> 20) & 1);
    let mut i = Insn {
        op: Op::SAT_DOT,
        rd: (w & 31) as u8,
        rn: ((w >> 5) & 31) as u8,
        rm: ((w >> 16) & 31) as u8,
        sf: ((w >> 30) & 1) as u8,
        c: size,
        imm: -1,
        ..EMPTY
    };
    // The element form: halfwords take Rm in 4 bits and the index H:L:M, words and bytes take Rm in 5 bits and the index H:L.
    let element = |i: &mut Insn| {
        if size == 1 {
            i.rm &= 15;
            i.imm = ((h << 2) | (l << 1) | m) as i64;
        } else {
            i.imm = ((h << 1) | l) as i64;
        }
    };
    // SQRDMLAH and the doubling multiplies exist for halfwords and words only, SDOT and UDOT for words: the other sizes of these
    // forms are reserved, and no other instruction's.
    let rdm_size = size == 1 || size == 2;
    match w & 0xbf20fc00 {
        0x2e008400 | 0x2e008c00 if !rdm_size => return Some(Err("SQRDMLAH/SQRDMLSH (reserved size)")),
        0x0e009400 | 0x2e009400 if size != 2 => return Some(Err("SDOT/UDOT (reserved size)")),
        _ => {}
    }
    match w & 0xbf20fc00 {
        // three registers of the same type, extra: SQRDMLAH, SQRDMLSH, SDOT, UDOT, USDOT
        0x2e008400 | 0x2e008c00 if rdm_size => {
            (i.a, i.b) = (RDM, ((w >> 11) & 1) as u8);
            return Some(Ok(i));
        }
        0x0e009400 | 0x2e009400 | 0x0e009c00 if size == 2 => {
            (i.a, i.b) = (DOT, if w & 0x00000800 != 0 { 2 } else { ((w >> 29) & 1) as u8 });
            return Some(Ok(i));
        }
        _ => {}
    }
    match w & 0xffe0fc00 {
        0x4e80a400 | 0x6e80a400 | 0x4e80ac00 => {
            (i.a, i.b) = (MMLA, if w & 0x800 != 0 { 2 } else { ((w >> 29) & 1) as u8 });
            return Some(Ok(i));
        }
        _ => {}
    }
    match w & 0xbf00f400 {
        // by element
        0x2f00d000 | 0x2f00f000 if rdm_size => {
            (i.a, i.b) = (RDM, ((w >> 13) & 1) as u8);
            element(&mut i);
            return Some(Ok(i));
        }
        0x0f00e000 | 0x2f00e000 if size == 2 => {
            (i.a, i.b) = (DOT, ((w >> 29) & 1) as u8);
            element(&mut i);
            return Some(Ok(i));
        }
        0x0f00f000 if size == 0 || size == 2 => {
            (i.a, i.b) = (DOT, if size == 2 { 2 } else { 3 });
            element(&mut i);
            return Some(Ok(i));
        }
        _ => {}
    }
    i.ra = 1;
    i.sf = 0;
    match w & 0xff20fc00 {
        0x7e008400 | 0x7e008c00 if !rdm_size => return Some(Err("SQRDMLAH/SQRDMLSH (reserved size)")),
        0x5e209000 | 0x5e20b000 | 0x5e20d000 if !rdm_size => return Some(Err("SQDMLAL/SQDMLSL/SQDMULL (reserved size)")),
        _ => {}
    }
    match w & 0xff20fc00 {
        // scalar three registers of the same type, extra
        0x7e008400 | 0x7e008c00 if rdm_size => {
            (i.a, i.b) = (RDM, ((w >> 11) & 1) as u8);
            return Some(Ok(i));
        }
        // scalar three different: SQDMLAL, SQDMLSL, SQDMULL
        0x5e209000 | 0x5e20b000 | 0x5e20d000 if rdm_size => {
            i.a = DMUL;
            i.b = match (w >> 12) & 15 {
                0xd => 0,
                0x9 => 1,
                _ => 2,
            };
            return Some(Ok(i));
        }
        _ => {}
    }
    match w & 0xff00f400 {
        0x7f00d000 | 0x7f00f000 if rdm_size => {
            (i.a, i.b) = (RDM, ((w >> 13) & 1) as u8);
            element(&mut i);
            Some(Ok(i))
        }
        0x5f00b000 | 0x5f003000 | 0x5f007000 if rdm_size => {
            i.a = DMUL;
            i.b = match (w >> 12) & 15 {
                0xb => 0,
                0x3 => 1,
                _ => 2,
            };
            element(&mut i);
            Some(Ok(i))
        }
        _ => None,
    }
}

#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, _m: &mut Mem) -> Flow {
    match i.a {
        RDM => rdm(i, st),
        DOT => dot(i, st),
        MMLA => mmla(i, st),
        _ => dmul(i, st),
    }
    Flow::Next
}

fn q(st: &CpuState, n: u8) -> u128 {
    u128::from_le_bytes(vr(st, n))
}

// The lane k of v, `bits` wide.
#[inline(always)]
fn lane(v: u128, k: u32, bits: u32) -> u64 {
    (v.wrapping_shr(k.wrapping_mul(bits)) as u64) & (u64::MAX >> (64 - bits))
}

// The lane as a signed number.
#[inline(always)]
fn slane(v: u128, k: u32, bits: u32) -> i128 {
    (((lane(v, k, bits) << (64 - bits)) as i64) >> (64 - bits)) as i128
}

// The signed value of the byte k of v, or the unsigned one.
#[inline(always)]
fn byte(v: u128, k: u32, signed: bool) -> i32 {
    let b = lane(v, k, 8);
    if signed {
        b as u8 as i8 as i32
    } else {
        b as i32
    }
}

// The value clamped to `bits` signed bits; sets FPSR.QC when it did not fit.
#[inline(always)]
fn saturate(st: &mut CpuState, v: i128, bits: u32) -> i128 {
    let max = (1i128 << (bits - 1)) - 1;
    let min = -max - 1;
    if v > max {
        st.fpsr |= FPSR_QC;
        max
    } else if v < min {
        st.fpsr |= FPSR_QC;
        min
    } else {
        v
    }
}

// SQRDMLAH and SQRDMLSH: the accumulator is placed above the doubled product, so the rounding is that of the whole sum.
#[inline(never)]
fn rdm(i: &Insn, st: &mut CpuState) {
    let bits = 8u32 << i.c;
    let (vn, vm, vd) = (q(st, i.rn), q(st, i.rm), q(st, i.rd));
    let lanes = if i.ra != 0 { 1 } else { (8u32 << i.sf) >> i.c };
    let mut out = 0u128;
    for k in 0..lanes {
        let b = slane(vm, if i.imm >= 0 { i.imm as u32 } else { k }, bits);
        let prod = 2 * slane(vn, k, bits) * b;
        let sum = (slane(vd, k, bits) << bits) + if i.b == 0 { prod } else { -prod } + (1i128 << (bits - 1));
        let r = saturate(st, sum >> bits, bits);
        out |= ((r as u128) & ((1u128 << bits) - 1)) << (k * bits);
    }
    vw(st, i.rd, out.to_le_bytes());
}

// SDOT, UDOT, USDOT, SUDOT: four byte products per word. By element, the word `imm` of Rm serves every lane.
#[inline(never)]
fn dot(i: &Insn, st: &mut CpuState) {
    let (vn, vm, vd) = (q(st, i.rn), q(st, i.rm), q(st, i.rd));
    let (n_signed, m_signed) = match i.b {
        0 => (true, true),
        1 => (false, false),
        2 => (false, true),
        _ => (true, false),
    };
    let mut out = 0u128;
    for k in 0..(2u32 << i.sf) {
        let g = if i.imm >= 0 { i.imm as u32 } else { k };
        let mut acc = lane(vd, k, 32) as u32 as i32;
        for j in 0..4 {
            acc = acc.wrapping_add(byte(vn, 4 * k + j, n_signed).wrapping_mul(byte(vm, 4 * g + j, m_signed)));
        }
        out |= (acc as u32 as u128) << (32 * k);
    }
    vw(st, i.rd, out.to_le_bytes());
}

// SMMLA, UMMLA, USMMLA: Vd is a 2x2 matrix of words, Vn and Vm are 2x8 matrices of bytes (one row per half), Vd += Vn * Vm transposed.
#[inline(never)]
fn mmla(i: &Insn, st: &mut CpuState) {
    let (vn, vm, vd) = (q(st, i.rn), q(st, i.rm), q(st, i.rd));
    let (n_signed, m_signed) = match i.b {
        0 => (true, true),
        1 => (false, false),
        _ => (false, true),
    };
    let mut out = 0u128;
    for r in 0..2u32 {
        for c in 0..2u32 {
            let mut acc = lane(vd, 2 * r + c, 32) as u32 as i32;
            for k in 0..8 {
                acc = acc.wrapping_add(byte(vn, 8 * r + k, n_signed).wrapping_mul(byte(vm, 8 * c + k, m_signed)));
            }
            out |= (acc as u32 as u128) << (32 * (2 * r + c));
        }
    }
    vw(st, i.rd, out.to_le_bytes());
}

// Scalar SQDMULL, SQDMLAL, SQDMLSL: the doubled product saturates, then the accumulation saturates again.
#[inline(never)]
fn dmul(i: &Insn, st: &mut CpuState) {
    let bits = 8u32 << i.c;
    let (vn, vm, vd) = (q(st, i.rn), q(st, i.rm), q(st, i.rd));
    let wide = 2 * bits;
    let b = slane(vm, if i.imm >= 0 { i.imm as u32 } else { 0 }, bits);
    let prod = saturate(st, 2 * slane(vn, 0, bits) * b, wide);
    let r = match i.b {
        0 => prod,
        1 => saturate(st, slane(vd, 0, wide) + prod, wide),
        _ => saturate(st, slane(vd, 0, wide) - prod, wide),
    };
    vw(st, i.rd, (r as u128 & ((1u128 << wide) - 1)).to_le_bytes());
}
