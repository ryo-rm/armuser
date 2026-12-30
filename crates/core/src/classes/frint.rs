//! Round to an integral floating-point value, optionally constrained to a signed integer range.
//! A range error takes precedence over inexact and returns the signed minimum.
#![forbid(unsafe_code)]

use crate::bits::{bit, byte, low32, low8, Reg};
use crate::decode::{Insn, Op, EMPTY};
use crate::features::Feat;
use crate::fp::scalar::{Inexact, Precision, Rounding};
use crate::fp::{bias, expm, fbits, fz, mode_of, nan_result, sign, CURRENT, TIE_AWAY, TOWARD_ZERO};
use crate::state::{fp_done, CpuState, Flow, FPCR_BITS, FPSR_IOC, FPSR_IXC, M32};
use crate::vmem::Mem;

pub const REPORTS: &[Feat] = &[Feat::FRINTTS];
pub const ENDS_BLOCK: bool = false;
pub const TOP: u32 = super::top(&[0x0e, 0x1e]);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shape {
    Scalar,
    Pair,
    Quad,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Round {
    pub(crate) mode: Rounding,
    pub(crate) inexact: Inexact,
    pub(crate) width: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Frint {
    pub(crate) rd: Reg,
    pub(crate) rn: Reg,
    pub(crate) precision: Precision,
    pub(crate) shape: Shape,
    pub(crate) round: Round,
}

impl Frint {
    fn vector(word: u32) -> Option<u8> {
        match (byte(word, 12, 5), bit(word, 29), bit(word, 23)) {
            (24, false, false) => Some(8),
            (24, false, true) => Some(9),
            (24, true, false) => Some(12),
            (25, false, false) => Some(10),
            (25, false, true) => Some(11),
            (25, true, false) => Some(14),
            (25, true, true) => Some(15),
            (30, x, false) => Some(16 + u8::from(x)),
            (31, x, false) => Some(18 + u8::from(x)),
            _ => None,
        }
    }

    fn decode(word: u32) -> Option<Result<Self, &'static str>> {
        let precision = Precision::new(byte(word, 22, 1));
        let (opcode, shape) = if word & 0xffa0_7c00 == 0x1e20_4000 {
            (byte(word, 15, 6), Shape::Scalar)
        } else if word & 0x9f3e_0c00 == 0x0e20_0800 {
            let opcode = Self::vector(word)?;
            let shape = match (bit(word, 30), precision) {
                (false, Precision::Double) => return Some(Err("FRINT (vector, one double: reserved)\0")),
                (true, Precision::Single) => Shape::Quad,
                _ => Shape::Pair,
            };
            (opcode, shape)
        } else {
            return None;
        };
        let (mode, inexact, width) = match opcode {
            8..=12 => (opcode - 8, Inexact::Ignore, 0),
            14 => (CURRENT, Inexact::Report, 0),
            15 => (CURRENT, Inexact::Ignore, 0),
            16..=19 => (if opcode & 1 == 0 { TOWARD_ZERO } else { CURRENT }, Inexact::Report, if opcode < 18 { 32 } else { 64 }),
            _ => return None,
        };
        Some(Ok(Self {
            rd: Reg::new(byte(word, 0, 5)),
            rn: Reg::new(byte(word, 5, 5)),
            precision,
            shape,
            round: Round { mode: Rounding::new(mode), inexact, width },
        }))
    }

    fn store(self) -> Insn {
        Insn {
            op: Op::FRINT,
            rd: self.rd.number(),
            rn: self.rn.number(),
            a: self.precision.code(),
            b: self.round.mode.code(),
            sf: u8::from(self.shape != Shape::Scalar),
            c: u8::from(self.shape == Shape::Quad || (self.shape == Shape::Pair && self.precision == Precision::Double)),
            imm: i64::from(self.round.inexact.code()),
            imm2: i64::from(self.round.width),
            ..EMPTY
        }
    }

    #[inline(always)]
    pub(crate) fn of(i: &Insn) -> Self {
        let shape = match (i.sf, i.a, i.c) {
            (0, _, _) => Shape::Scalar,
            (_, 0, 1) => Shape::Quad,
            _ => Shape::Pair,
        };
        Self {
            rd: Reg::new(i.rd),
            rn: Reg::new(i.rn),
            precision: Precision::new(i.a),
            shape,
            round: Round { mode: Rounding::new(i.b), inexact: Inexact::new(low8(i.imm.cast_unsigned())), width: low32(i.imm2.cast_unsigned()) },
        }
    }

    #[inline(always)]
    fn execute(self, st: &mut CpuState) {
        let mut fl = st.fpcr & FPCR_BITS;
        let (lo, hi) = st.v_pair(self.rn);
        // Resolving the direction once per vector took 0.85x as long on wasm32 FRINTZ 2S.
        let r = self.round.resolve(fl);
        let out = match (self.precision, self.shape) {
            (Precision::Double, Shape::Scalar) => (r.apply::<true>(lo, &mut fl), 0),
            (Precision::Double, _) => (r.apply::<true>(lo, &mut fl), r.apply::<true>(hi, &mut fl)),
            (Precision::Single, Shape::Scalar) => (r.apply::<false>(lo & M32, &mut fl), 0),
            (Precision::Single, Shape::Pair) => (r.pair(lo, &mut fl), 0),
            (Precision::Single, Shape::Quad) => (r.pair(lo, &mut fl), r.pair(hi, &mut fl)),
        };
        st.set_v_pair(self.rd, out);
        fp_done(st, st.fpsr | fl);
    }
}

impl Round {
    #[inline(always)]
    fn resolve(self, fl: u32) -> Self {
        Self { mode: Rounding::new(mode_of(self.mode.code(), fl)), ..self }
    }

    #[inline(always)]
    fn pair(self, u: u64, fl: &mut u32) -> u64 {
        self.apply::<false>(u & M32, fl) | self.apply::<false>(u >> 32, fl) << 32
    }

    #[inline(always)]
    fn apply<const D: bool>(self, u: u64, fl: &mut u32) -> u64 {
        let u = fz::<D>(u, fl);
        let magnitude = u & !sign::<D>();
        let bias = bias::<D>().cast_unsigned();
        let fb = fbits::<D>();
        let exponent = low32(magnitude >> fb);
        if exponent >= bias + fb || magnitude == 0 {
            if self.width == 0 && magnitude > expm::<D>() {
                return nan_result::<D>(u, fl);
            }
            return self.checked::<D>(u, Inexact::Ignore, fl);
        }
        let mode = self.mode.code();
        let toward = mode == 1 + u8::from(u & sign::<D>() != 0);
        let result = if exponent < bias {
            let half = u64::from(bias - 1) << fb;
            let up = match mode {
                0 => magnitude > half,
                TIE_AWAY => magnitude >= half,
                _ => toward,
            };
            (u & sign::<D>()) | if up { u64::from(bias) << fb } else { 0 }
        } else {
            let unit = 1u64.wrapping_shl(bias + fb - exponent);
            let mask = unit.wrapping_sub(1);
            let rem = u & mask;
            if rem == 0 {
                return self.checked::<D>(u, Inexact::Ignore, fl);
            }
            // Both exponent biases are odd, so the implicit leading one also passes the parity test.
            let up = match mode {
                0 => rem > unit / 2 || (rem == unit / 2 && u & unit != 0),
                TIE_AWAY => rem >= unit / 2,
                _ => toward,
            };
            (u & !mask).wrapping_add(if up { unit } else { 0 })
        };
        self.checked::<D>(result, self.inexact, fl)
    }

    #[inline(always)]
    fn checked<const D: bool>(self, u: u64, changed: Inexact, fl: &mut u32) -> u64 {
        if self.width != 0 {
            let limit = u64::from(bias::<D>().cast_unsigned().wrapping_add(self.width).wrapping_sub(1)) << fbits::<D>();
            if (u & !sign::<D>()) >= limit && u != (sign::<D>() | limit) {
                *fl |= FPSR_IOC;
                return sign::<D>() | limit;
            }
        }
        if changed == Inexact::Report {
            *fl |= FPSR_IXC;
        }
        u
    }
}

#[cfg(feature = "aarch32")]
#[expect(clippy::too_many_arguments, clippy::fn_params_excessive_bools, reason = "AArch32 rounding interface")]
#[inline(always)]
pub(crate) fn frint<const D: bool>(u: u64, mode: u8, exact: bool, width: u32, fl: &mut u32) -> u64 {
    Round { mode: Rounding::new(mode), inexact: Inexact::new(u8::from(exact)), width }.resolve(*fl).apply::<D>(u, fl)
}

pub fn decode(word: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    Some(Frint::decode(word)?.map(Frint::store))
}

#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, _m: &mut Mem) -> Flow {
    Frint::of(i).execute(st);
    Flow::Next
}

#[test]
fn round_forms() -> Result<(), &'static str> {
    for word in [0x1e24_43ff, 0x1e69_c020, 0x0e21_8820, 0x6e21_f820, 0x4e61_8820] {
        let x = Frint::decode(word).ok_or("round")??;
        assert_eq!(Frint::of(&x.store()), x);
    }
    Ok(())
}

#[test]
fn rounded_value_must_fit() {
    let r = Round { mode: Rounding::new(0), inexact: Inexact::Report, width: 32 };
    for (input, result, flags) in [
        (0x41df_ffff_ffe0_0000, 0xc1e0_0000_0000_0000, FPSR_IOC),
        (0xc1df_ffff_ffe0_0000, 0xc1e0_0000_0000_0000, FPSR_IXC),
        (0xc1e0_0000_0000_0000, 0xc1e0_0000_0000_0000, 0),
    ] {
        let mut fl = 0;
        assert_eq!(r.apply::<true>(input, &mut fl), result);
        assert_eq!(fl, flags);
    }
}
