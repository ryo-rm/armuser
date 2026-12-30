//! Scalar, vector, pairwise and across-lane floating-point minima and maxima.
//! Signalling NaNs take priority. A number wins over a quiet NaN only for the NM variants.
#![forbid(unsafe_code)]

use crate::bits::{bit, byte, operand, Reg};
use crate::decode::{Insn, Op, EMPTY};
use crate::features::Feat;
use crate::fp::scalar::Precision;
use crate::fp::{expm, fz, nan_result, quiet, sign};
use crate::state::{fp_done, CpuState, Flow, FPCR_BITS, M32};
use crate::vmem::Mem;

pub const REPORTS: &[Feat] = &[];
pub const ENDS_BLOCK: bool = false;
pub const TOP: u32 = super::top(&[0x0e, 0x1e]);

operand!(Kind, 3, Max = 0, Min = 1, MaxNum = 2, MinNum = 3);
operand!(Form, 7, Scalar = 0, Vector = 1, Pairwise = 2, ScalarPair = 3, Across = 4);
#[cfg(feature = "aot")]
pub(crate) const VECTOR: u8 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MinMax {
    pub(crate) rd: Reg,
    pub(crate) rn: Reg,
    pub(crate) rm: Reg,
    pub(crate) precision: Precision,
    pub(crate) kind: Kind,
    pub(crate) form: Form,
    pub(crate) lanes: u8,
}

impl MinMax {
    fn decode(word: u32) -> Option<Result<Self, &'static str>> {
        let precision = Precision::new(byte(word, 22, 1));
        let q = bit(word, 30);
        let (kind, form, lanes) = if word & 0xffa0_0c00 == 0x1e20_0800 && matches!(byte(word, 12, 4), 4..=7) {
            (Kind::new(byte(word, 12, 2)), Form::Scalar, 0)
        } else if word & 0x9f20_0400 == 0x0e20_0400 {
            let kind = Kind::vector(word, byte(word, 11, 5))?;
            let lanes = match (q, precision) {
                (false, Precision::Double) => return Some(Err("FMAX/FMIN vector (64-bit lanes in a 64-bit vector: reserved)\0")),
                (true, Precision::Single) => 4,
                _ => 2,
            };
            (kind, if bit(word, 29) { Form::Pairwise } else { Form::Vector }, lanes)
        } else {
            let kind = Kind::vector(word, byte(word, 12, 5) << 1)?;
            if word & 0xbf3e_0c00 == 0x2e30_0800 {
                if !q || precision == Precision::Double {
                    return Some(Err("FMAXV/FMINV (only the four singles of a 128-bit vector: reserved)\0"));
                }
                (kind, Form::Across, 4)
            } else if word & 0xff3e_0c00 == 0x7e30_0800 {
                (kind, Form::ScalarPair, 2)
            } else {
                return None;
            }
        };
        Some(Ok(Self {
            rd: Reg::new(byte(word, 0, 5)),
            rn: Reg::new(byte(word, 5, 5)),
            rm: Reg::new(byte(word, 16, 5)),
            precision,
            kind,
            form,
            lanes,
        }))
    }

    fn store(self) -> Insn {
        Insn {
            op: Op::FP_MINMAX,
            rd: self.rd.number(),
            rn: self.rn.number(),
            rm: self.rm.number(),
            a: self.precision.code(),
            b: self.kind.code(),
            c: self.form.code(),
            imm: i64::from(self.lanes),
            ..EMPTY
        }
    }

    #[inline(always)]
    pub(crate) fn of(i: &Insn) -> Self {
        Self {
            rd: Reg::new(i.rd),
            rn: Reg::new(i.rn),
            rm: Reg::new(i.rm),
            precision: Precision::new(i.a),
            kind: Kind::new(i.b),
            form: Form::new(i.c),
            lanes: crate::bits::low8(i.imm.cast_unsigned()),
        }
    }

    #[inline(always)]
    fn execute<const D: bool>(self, st: &mut CpuState) {
        let mut fl = st.fpcr & FPCR_BITS;
        let lanes = |reg| {
            let (lo, hi) = st.v_pair(reg);
            if D {
                [lo, hi, 0, 0]
            } else {
                [lo & M32, lo >> 32, hi & M32, hi >> 32]
            }
        };
        let [a, b, c, d] = lanes(self.rn);
        let [e, f, g, h] = lanes(self.rm);
        let mut pick = |x, y| self.kind.pick::<D>(x, y, &mut fl);
        let [w, x, y, z] = match self.form {
            Form::Scalar => [pick(a, e), 0, 0, 0],
            Form::ScalarPair => [pick(a, b), 0, 0, 0],
            Form::Vector if self.lanes == 4 => [pick(a, e), pick(b, f), pick(c, g), pick(d, h)],
            Form::Vector => [pick(a, e), pick(b, f), 0, 0],
            Form::Pairwise if self.lanes == 4 => [pick(a, b), pick(c, d), pick(e, f), pick(g, h)],
            Form::Pairwise => [pick(a, b), pick(e, f), 0, 0],
            Form::Across => {
                let (lo, hi) = (pick(a, b), pick(c, d));
                [pick(lo, hi), 0, 0, 0]
            }
        };
        st.set_v_pair(self.rd, if D { (w, x) } else { (w | x << 32, y | z << 32) });
        fp_done(st, st.fpsr | fl);
    }
}

impl Kind {
    fn vector(word: u32, opcode: u8) -> Option<Self> {
        let min = byte(word, 23, 1);
        match opcode {
            24 => Some(Self::new(min | 2)),
            30 => Some(Self::new(min)),
            _ => None,
        }
    }

    #[inline(always)]
    fn pick<const D: bool>(self, a: u64, b: u64, fl: &mut u32) -> u64 {
        let (a, b) = (fz::<D>(a, fl), fz::<D>(b, fl));
        if a & !sign::<D>() > expm::<D>() || b & !sign::<D>() > expm::<D>() {
            return self.nan::<D>(a, b, fl);
        }
        // Reverse negative magnitudes so -0 immediately precedes +0.
        let key = |x: u64| if x & sign::<D>() == 0 { x | sign::<D>() } else { !x & (sign::<D>() - 1) };
        let min = matches!(self, Self::Min | Self::MinNum);
        if (key(a) < key(b)) == min {
            a
        } else {
            b
        }
    }

    #[cold]
    fn nan<const D: bool>(self, a: u64, b: u64, fl: &mut u32) -> u64 {
        let (na, nb) = (a & !sign::<D>() > expm::<D>(), b & !sign::<D>() > expm::<D>());
        if na && a & quiet::<D>() == 0 {
            return nan_result::<D>(a, fl);
        }
        if nb && b & quiet::<D>() == 0 {
            return nan_result::<D>(b, fl);
        }
        if matches!(self, Self::MaxNum | Self::MinNum) && na != nb {
            return if na { b } else { a };
        }
        nan_result::<D>(if na { a } else { b }, fl)
    }
}

#[cfg(feature = "aarch32")]
#[inline(always)]
pub(crate) fn pick<const D: bool>(kind: u8, a: u64, b: u64, fl: &mut u32) -> u64 {
    Kind::new(kind).pick::<D>(a, b, fl)
}

pub fn decode(word: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    Some(MinMax::decode(word)?.map(MinMax::store))
}

#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, _m: &mut Mem) -> Flow {
    let x = MinMax::of(i);
    match x.precision {
        Precision::Single => x.execute::<false>(st),
        Precision::Double => x.execute::<true>(st),
    }
    Flow::Next
}

#[test]
fn minmax_forms() -> Result<(), &'static str> {
    for word in [0x1e22_4bff, 0x7e70_f820, 0x6e30_c820, 0x2ea2_f420, 0x4e62_c420] {
        let x = MinMax::decode(word).ok_or("minimum or maximum")??;
        assert_eq!(MinMax::of(&x.store()), x);
    }
    Ok(())
}
