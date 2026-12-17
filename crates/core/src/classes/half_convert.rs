// Half precision, scalar conversions to and from integers: FCVTNS, FCVTNU, FCVTPS, FCVTPU, FCVTMS, FCVTMU, FCVTAS, FCVTAU, FCVTZS and FCVTZU from a half to a
// general register (also with fraction bits), SCVTF and UCVTF from a general register to a half (also with fraction bits), and FMOV between a half and a
// general register. The rounding is half.rs: one rounding of an exact value, for FPCR = 0.
use crate::vmem::Mem;
use crate::decode::{Insn, Op, EMPTY};
use crate::features::Feat;
use crate::half;
use crate::state::*;

pub const REPORTS: &[Feat] = &[];
pub const ENDS_BLOCK: bool = false;
pub const TOP: u32 = super::top(&[0x1e]);

// Insn: a = the kind below, b = the rounding of a conversion to an integer (half.rs), c = 1 for an unsigned integer, sf = 64-bit general register,
// imm = the fraction bits.
const TO_INT: u8 = 0;
const FROM_INT: u8 = 1;
pub(crate) const FMOV_TO: u8 = 2;
pub(crate) const FMOV_FROM: u8 = 3;

pub fn decode(w: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    // sf 0 0 11110 11, then the integer form (bit 21 set, the six bits below bit 10 zero) or the fixed-point form (bit 21 clear)
    if (w & 0x7fc0_0000) != 0x1ec0_0000 {
        return None;
    }
    let (rmode, opcode) = ((w >> 19) & 3, (w >> 16) & 7);
    let mut i = Insn { op: Op::HALF_CONVERT, rd: (w & 31) as u8, rn: ((w >> 5) & 31) as u8, sf: (w >> 31) as u8, c: (opcode & 1) as u8, ..EMPTY };
    if w & (1 << 21) != 0 {
        if (w >> 10) & 63 != 0 {
            return None;
        }
        match (rmode, opcode) {
            (0, 0 | 1 | 4 | 5) => i.a = TO_INT,
            (1 | 2, 0 | 1) => i.a = TO_INT,
            (3, 0 | 1) => i.a = TO_INT,
            (0, 2 | 3) => i.a = FROM_INT,
            (0, 6) => i.a = FMOV_TO,
            (0, 7) => i.a = FMOV_FROM,
            _ => return None,
        }
        i.b = match (rmode, opcode) {
            (0, 4 | 5) => half::NEAREST_AWAY,
            (0, _) => half::NEAREST_EVEN,
            (1, _) => half::PLUS_INF,
            (2, _) => half::MINUS_INF,
            _ => half::TOWARD_ZERO,
        };
        return Some(Ok(i));
    }
    // fixed point: scale = 64 - fraction bits; a 32-bit register needs scale >= 32 (bit 15 set), else it is unallocated
    let scale = (w >> 10) & 63;
    if i.sf == 0 && scale < 32 && matches!((rmode, opcode), (3, 0 | 1) | (0, 2 | 3)) {
        return Some(Err("half fixed-point conversion (32-bit register, scale below 32: UNDEFINED)\0"));
    }
    i.imm = (64 - scale) as i64;
    match (rmode, opcode) {
        (3, 0 | 1) => {
            i.a = TO_INT;
            i.b = half::TOWARD_ZERO;
        }
        (0, 2 | 3) => i.a = FROM_INT,
        _ => return None,
    }
    Some(Ok(i))
}

#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, _m: &mut Mem) -> Flow {
    let mut fl = fp_env(st);
    match i.a {
        TO_INT => {
            let h = vr2(st, i.rn).0 as u16;
            let v = half::to_fixed(h, i.imm as u32, i.b, i.c != 0, if i.sf != 0 { 64 } else { 32 }, &mut fl);
            wz(st, i.rd, v);
        }
        FROM_INT => {
            let x = rz(st, i.rn);
            let x = if i.sf != 0 {
                x
            } else if i.c != 0 {
                x as u32 as u64
            } else {
                x as u32 as i32 as i64 as u64
            };
            let r = half::from_fixed(x, i.imm as u32, i.c != 0, &mut fl);
            vw2(st, i.rd, r as u64, 0);
        }
        FMOV_TO => wz(st, i.rd, vr2(st, i.rn).0 & 0xffff),
        _ => vw2(st, i.rd, rz(st, i.rn) & 0xffff, 0),
    }
    fp_done(st, fl);
    Flow::Next
}
