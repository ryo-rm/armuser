//! FCVT{N,P,M,A}{S,U} saturate using the instruction's rounding mode. FJCVTZS wraps modulo 2^32.
#![forbid(unsafe_code)]

use crate::bits::{byte, low32, Nzcv, Reg, Width};
use crate::decode::{Insn, Op, EMPTY};
use crate::features::Feat;
use crate::fp::scalar::{Fixed, Precision, Rounding, Signedness};
use crate::fp::{fz, integer, isinf, isnan, split};
use crate::state::{fp_done, fp_env, CpuState, Flow, FPSR_IOC, FPSR_IXC};
use crate::vmem::Mem;

pub const REPORTS: &[Feat] = &[Feat::JSCVT];
pub const ENDS_BLOCK: bool = false;
pub const TOP: u32 = super::top(&[0x1e]);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Conversion {
    Saturate { precision: Precision, mode: Rounding, width: Width, sign: Signedness },
    Javascript,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RoundConvert {
    pub(crate) rd: Reg,
    pub(crate) rn: Reg,
    pub(crate) conversion: Conversion,
}

impl RoundConvert {
    fn decode(word: u32) -> Option<Self> {
        let conversion = if word & 0xffff_fc00 == 0x1e7e_0000 {
            Conversion::Javascript
        } else {
            if word & 0x7fa0_fc00 != 0x1e20_0000 {
                return None;
            }
            let opcode = byte(word, 16, 3);
            let mode = match (byte(word, 19, 2), opcode) {
                (r @ 0..=2, 0 | 1) => Rounding::new(r),
                (0, 4 | 5) => Rounding::AWAY,
                _ => return None,
            };
            Conversion::Saturate {
                precision: Precision::new(byte(word, 22, 1)),
                mode,
                width: Width::new(byte(word, 31, 1)),
                sign: Signedness::new(opcode),
            }
        };
        Some(Self { rd: Reg::new(byte(word, 0, 5)), rn: Reg::new(byte(word, 5, 5)), conversion })
    }

    fn store(self) -> Insn {
        let base = Insn { op: Op::FRCVT, rd: self.rd.number(), rn: self.rn.number(), ..EMPTY };
        match self.conversion {
            Conversion::Saturate { precision, mode, width, sign } => {
                Insn { a: precision.code(), b: mode.code(), sf: width.code(), c: sign.code(), ..base }
            }
            Conversion::Javascript => Insn { imm: 1, ..base },
        }
    }

    #[inline(always)]
    pub(crate) fn of(i: &Insn) -> Self {
        let conversion = if i.imm == 0 {
            Conversion::Saturate { precision: Precision::new(i.a), mode: Rounding::new(i.b), width: Width::new(i.sf), sign: Signedness::new(i.c) }
        } else {
            Conversion::Javascript
        };
        Self { rd: Reg::new(i.rd), rn: Reg::new(i.rn), conversion }
    }
}

pub fn decode(word: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    Some(Ok(RoundConvert::decode(word)?.store()))
}

// Z means an exact signed word. Negative zero and a flushed input both clear Z.
#[inline(always)]
fn fjcvtzs(given: u64, fl: &mut u32) -> (u64, Nzcv) {
    let bits = fz::<true>(given, fl);
    if isnan::<true>(bits) || isinf::<true>(bits) {
        *fl |= FPSR_IOC;
        return (0, Nzcv::new(0));
    }
    let neg = bits >> 63 != 0;
    let x = split::<true>(bits);
    let (mag, inexact) = if x.e >= 0 {
        (x.m.unbounded_shl(x.e.cast_unsigned()), false)
    } else {
        let shift = x.e.unsigned_abs();
        let mag = x.m.unbounded_shr(shift);
        (mag, mag.wrapping_shl(shift) != x.m)
    };
    // Every normal significand has 53 bits. A left shift past bit 63 loses high bits but preserves the low word.
    let fits = x.e <= 11 && mag <= if neg { 1 << 31 } else { (1 << 31) - 1 };
    let value = if neg { low32(mag).wrapping_neg() } else { low32(mag) };
    if !fits {
        *fl |= FPSR_IOC;
    } else if inexact {
        *fl |= FPSR_IXC;
    }
    let exact = fits && !inexact && !(mag == 0 && neg) && bits == given;
    (u64::from(value), Nzcv::new(if exact { 4 } else { 0 }))
}

#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, _m: &mut Mem) -> Flow {
    let RoundConvert { rd, rn, conversion } = RoundConvert::of(i);
    let mut fl = fp_env(st);
    let bits = st.v_pair(rn).0;
    let value = match conversion {
        Conversion::Javascript => {
            let (v, flags) = fjcvtzs(bits, &mut fl);
            st.set_flags(flags);
            v
        }
        Conversion::Saturate { precision, mode, width, sign } => {
            let fixed = Fixed { fraction: 0, sign, mode, width: width.bits() };
            match precision {
                Precision::Double => integer::<true>(bits, fixed, &mut fl),
                Precision::Single => integer::<false>(u64::from(low32(bits)), fixed, &mut fl),
            }
        }
    };
    fp_done(st, fl);
    st.set_x_or_zero(rd, value);
    Flow::Next
}

#[test]
fn rounded_conversions() -> Result<(), &'static str> {
    for word in [0x1e20_03ff, 0x9e65_03e0, 0x1e70_003f, 0x1e7e_03ff] {
        let x = RoundConvert::decode(word).ok_or("rounded conversion")?;
        assert_eq!(RoundConvert::of(&x.store()), x);
    }
    for (given, result, status, nzcv) in [
        (0x41e0_0000_0000_0000, 1 << 31, FPSR_IOC, 0),
        (0xc1e0_0000_0000_0000, 1 << 31, 0, 4),
        (0x43f0_0000_0000_0001, 4096, FPSR_IOC, 0),
        (1 << 63, 0, 0, 0),
    ] {
        let mut fl = 0;
        assert_eq!(fjcvtzs(given, &mut fl), (result, Nzcv::new(nzcv)));
        assert_eq!(fl, status);
    }
    Ok(())
}
