#![forbid(unsafe_code)]

use crate::bits::{byte, field, low16, operand, sign_extend16, Reg};
use crate::decode::{Insn, Op, EMPTY};
use crate::features::Feat;
use crate::half;
use crate::simd_operands::{Rounding, Shape};
use crate::state::*;
use crate::vmem::Mem;

pub const REPORTS: &[Feat] = &[];
pub const ENDS_BLOCK: bool = false;
pub const TOP: u32 = super::top(&[0x0e, 0x1e]);

#[cfg(feature = "jit")]
pub(crate) const FABS: u8 = 0;
#[cfg(feature = "jit")]
pub(crate) const FNEG: u8 = 1;

operand! {
    Kind, 31, Abs = 0, Neg = 1, Sqrt = 2, Round = 3, RoundExact = 4, ToInt = 5, ToUint = 6,
    Scvtf = 7, Ucvtf = 8, Recip = 9, Rsqrt = 10, Exponent = 11, Eq = 12, Ge = 13, Gt = 14, Le = 15, Lt = 16
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct HalfMisc {
    pub(crate) rd: Reg,
    pub(crate) rn: Reg,
    pub(crate) kind: Kind,
    pub(crate) mode: Rounding,
    pub(crate) shape: Shape,
}

impl HalfMisc {
    fn decode(w: u32) -> Option<Self> {
        let vector = (w & 0x9f7e_0c00) == 0x0e78_0800;
        let scalar = (w & 0xdf7e_0c00) == 0x5e78_0800;
        if !vector && !scalar {
            return None;
        }
        let (u, a, opcode) = (field(w, 29, 1), field(w, 23, 1), field(w, 12, 5));
        use Kind::*;
        let (kind, mode) = match (a, opcode, u) {
            (0, 0x18, 0) if vector => (Round, Rounding::NearestEven),
            (0, 0x18, 1) if vector => (Round, Rounding::NearestAway),
            (0, 0x19, 0) if vector => (Round, Rounding::MinusInf),
            (0, 0x19, 1) if vector => (RoundExact, Rounding::Current),
            (0, 0x1a, _) => (if u == 0 { ToInt } else { ToUint }, Rounding::NearestEven),
            (0, 0x1b, _) => (if u == 0 { ToInt } else { ToUint }, Rounding::MinusInf),
            (0, 0x1c, _) => (if u == 0 { ToInt } else { ToUint }, Rounding::NearestAway),
            (0, 0x1d, _) => (if u == 0 { Scvtf } else { Ucvtf }, Rounding::NearestEven),
            (1, 0x0c, 0) => (Gt, Rounding::NearestEven),
            (1, 0x0c, 1) => (Ge, Rounding::NearestEven),
            (1, 0x0d, 0) => (Eq, Rounding::NearestEven),
            (1, 0x0d, 1) => (Le, Rounding::NearestEven),
            (1, 0x0e, 0) => (Lt, Rounding::NearestEven),
            (1, 0x0f, 0) if vector => (Abs, Rounding::NearestEven),
            (1, 0x0f, 1) if vector => (Neg, Rounding::NearestEven),
            (1, 0x18, 0) if vector => (Round, Rounding::PlusInf),
            (1, 0x19, 0) if vector => (Round, Rounding::TowardZero),
            (1, 0x19, 1) if vector => (Round, Rounding::Current),
            (1, 0x1a, _) => (if u == 0 { ToInt } else { ToUint }, Rounding::PlusInf),
            (1, 0x1b, _) => (if u == 0 { ToInt } else { ToUint }, Rounding::TowardZero),
            (1, 0x1d, 0) => (Recip, Rounding::NearestEven),
            (1, 0x1d, 1) => (Rsqrt, Rounding::NearestEven),
            (1, 0x1f, 0) if scalar => (Exponent, Rounding::NearestEven),
            (1, 0x1f, 1) if vector => (Sqrt, Rounding::NearestEven),
            _ => return None,
        };

        let shape = if scalar { Shape::Scalar } else { Shape::vector(byte(w, 30, 1)) };
        Some(Self { rd: Reg::new(byte(w, 0, 5)), rn: Reg::new(byte(w, 5, 5)), shape, kind, mode })
    }

    fn store(self) -> Insn {
        // The scalar encoding also has bit 30 set.
        Insn {
            op: Op::HALF_VEC_MISC,
            rd: self.rd.number(),
            rn: self.rn.number(),
            a: self.kind.code(),
            b: self.mode.code(),
            c: u8::from(self.shape != Shape::D64),
            imm: i64::from(self.shape == Shape::Scalar),
            ..EMPTY
        }
    }

    #[inline]
    pub(crate) fn of(i: &Insn) -> Self {
        Self { rd: Reg::new(i.rd), rn: Reg::new(i.rn), kind: Kind::new(i.a), mode: Rounding::new(i.b), shape: Shape::of(i.imm, i.c) }
    }

    #[inline(always)]
    fn map(self, st: &mut CpuState, mut f: impl FnMut(u16, &mut u32) -> u16) {
        let mut fl = fp_env(st);
        if self.shape == Shape::Scalar {
            let value = f(low16(st.v_pair(self.rn).0), &mut fl);
            st.set_v_pair(self.rd, (u64::from(value), 0));
        } else {
            let input = st.v(self.rn);
            let mut output = [0; 16];
            let lanes = input.as_chunks::<2>().0.iter().zip(output.as_chunks_mut::<2>().0);
            for (&src, dst) in lanes.take(if self.shape == Shape::Q128 { 8 } else { 4 }) {
                *dst = f(u16::from_le_bytes(src), &mut fl).to_le_bytes();
            }
            st.set_v(self.rd, output);
        }
        fp_done(st, fl);
    }

    #[inline(always)]
    fn execute(self, st: &mut CpuState) {
        let mode = self.mode.code();
        let mask = |yes: bool| if yes { u16::MAX } else { 0 };
        match self.kind {
            Kind::Abs => self.map(st, |x, _| x & !half::SIGN),
            Kind::Neg => self.map(st, |x, _| x ^ half::SIGN),
            Kind::Sqrt => {
                // FPSR flags are cumulative. Reusing repeated nonzero lanes took 0.25x on native FSQRT.8H.
                let mut previous = None;
                self.map(st, |x, fl| {
                    if half::is_zero(x) {
                        return x;
                    }
                    if let Some((arg, value)) = previous {
                        if arg == x {
                            return value;
                        }
                    }
                    let value = half::sqrt(x, fl);
                    previous = Some((x, value));
                    value
                });
            }
            Kind::Round => self.map(st, |x, fl| half::round_int(x, mode, false, fl)),
            Kind::RoundExact => self.map(st, |x, fl| half::round_int(x, mode, true, fl)),
            Kind::ToInt => self.map(st, |x, fl| low16(half::to_fixed(x, 0, mode, false, 16, fl))),
            Kind::ToUint => self.map(st, |x, fl| low16(half::to_fixed(x, 0, mode, true, 16, fl))),
            Kind::Scvtf => self.map(st, |x, fl| half::from_fixed(sign_extend16(u64::from(x)), 0, false, fl)),
            Kind::Ucvtf => self.map(st, |x, fl| half::from_fixed(u64::from(x), 0, true, fl)),
            Kind::Recip => self.map(st, half::recip_estimate_half),
            Kind::Rsqrt => self.map(st, half::rsqrt_estimate_half),
            Kind::Exponent => self.map(st, half::recip_exponent),
            Kind::Eq => self.map(st, |x, fl| mask(half::eq(x, 0, fl))),
            Kind::Ge => self.map(st, |x, fl| mask(half::ge(x, 0, fl))),
            Kind::Gt => self.map(st, |x, fl| mask(half::gt(x, 0, fl))),
            Kind::Le => self.map(st, |x, fl| mask(half::ge(0, x, fl))),
            Kind::Lt => self.map(st, |x, fl| mask(half::gt(0, x, fl))),
        }
    }
}

pub fn decode(w: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    HalfMisc::decode(w).map(|op| Ok(op.store()))
}

#[inline(never)]
fn run(i: &Insn, st: &mut CpuState) {
    let op = HalfMisc::of(i);
    // Specializing the single lane took 0.63x on native FRECPX.
    match op.shape {
        Shape::Scalar => HalfMisc { shape: Shape::Scalar, ..op }.execute(st),
        Shape::D64 | Shape::Q128 => op.execute(st),
    }
}

#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, _m: &mut Mem) -> Flow {
    run(i, st);
    Flow::Next
}

#[test]
fn compare_zero_in_place_at_v31() -> Result<(), &'static str> {
    let engine = crate::Engine::new().map_err(|_| "engine")?;
    let mut cpu = engine.new_cpu().map_err(|_| "cpu")?;
    let st = cpu.state();
    let last = Reg::new(31);
    for (word, expected) in [(0x5ef8_dbff, (0xffff, 0)), (0x0ef8_dbff, (u64::MAX, 0)), (0x4ef8_dbff, (u64::MAX, u64::MAX))] {
        let op = HalfMisc::decode(word).ok_or("FCMEQ")?;
        assert_eq!(op, HalfMisc::of(&op.store()));
        st.set_v(last, [0; 16]);
        op.execute(st);
        assert_eq!(st.v_pair(last), expected);
    }
    Ok(())
}

#[test]
fn repeated_square_roots_match_independent_lanes() -> Result<(), &'static str> {
    let engine = crate::Engine::new().map_err(|_| "engine")?;
    let mut cpu = engine.new_cpu().map_err(|_| "cpu")?;
    let st = cpu.state();
    let op = HalfMisc::decode(0x6ef9_f820).ok_or("FSQRT")?;
    for x in 0..=u16::MAX {
        let mut input = [0; 16];
        let mut expected = [0; 16];
        st.fpsr = FPSR_IXC;
        let mut fl = fp_env(st);
        let lanes = [x, x, half::SIGN, x, 0, x, !x, !x];
        for ((src, dst), lane) in input.as_chunks_mut::<2>().0.iter_mut().zip(expected.as_chunks_mut::<2>().0).zip(lanes) {
            *src = lane.to_le_bytes();
            *dst = half::sqrt(lane, &mut fl).to_le_bytes();
        }
        st.set_v(op.rn, input);
        op.execute(st);
        assert_eq!(st.v(op.rd), expected);
        assert_eq!(st.fpsr, fl & FPSR_BITS);
    }
    Ok(())
}
