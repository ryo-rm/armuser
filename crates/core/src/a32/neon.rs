// Advanced SIMD. Normalize the T32 prefix once. Register numbers below always
// name D registers, including the first (even) register of a Q operand.
mod data;
mod memory;
use super::{
    classes::{Flow, Word},
    Mem, State, Stop,
};
use crate::{
    classes,
    decode::{self, Op},
    simd, simd_int,
    state::*,
};
use memory::Structure;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Neon {
    Data(Data),
    Lane(Word),
    Memory(Structure),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Data {
    d: u8,
    n: u8,
    m: u8,
    wide: bool,
    source_wide: bool,
    kind: Kind,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Arithmetic { size: u8, subtract: bool },
    Logical(u8),
    Kernel(u32),
    Pair(u32),
    Swap,
    Table(u8, bool),
    Product { subtract: bool, step: bool, lane: Option<u8> },
    // A64 word of an extension on Q0, Q1 and Q2, and the number of the bit of the feature that gates it.
    Gated { word: u32, feature: u8 },
    // A64 word of a half-precision operation, run on the same registers.
    Half(u32),
    // Half-precision products and reciprocal steps, which round the product before the sum.
    HalfProduct { op: HalfOp, lane: Option<u8> },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HalfOp {
    Multiply,
    Accumulate,
    Subtract,
    ReciprocalStep,
    RootStep,
}
fn d(w: Word) -> u8 {
    w.reg(12) | (u8::from(w.bit(22)) * 16)
}
fn n(w: Word) -> u8 {
    w.reg(16) | (u8::from(w.bit(7)) * 16)
}
fn rm(w: Word) -> u8 {
    w.reg(0) | (u8::from(w.bit(5)) * 16)
}

impl Neon {
    pub(super) fn features(self) -> u64 {
        match self {
            Self::Data(Data { kind: Kind::Gated { feature, .. }, .. }) => 1 << feature,
            Self::Data(Data { kind: Kind::Half(_) | Kind::HalfProduct { .. }, .. }) => crate::features::arm::FP16_SIMD,
            _ => 0,
        }
    }
    pub(super) fn gated(self) -> bool {
        matches!(self, Self::Data(Data { kind: Kind::Gated { .. } | Kind::Half(_) | Kind::HalfProduct { .. }, .. }))
    }
    pub(super) fn thumb(w: Word) -> Option<Result<Self, Stop>> {
        match w.0 >> 24 {
            0xef | 0xff => Self::decode(Word(0xf2000000 | (w.0 >> 4 & 0x01000000) | (w.0 & 0xffffff))),
            0xf9 if !w.bit(20) => Self::decode(Word(0xf4000000 | (w.0 & 0xffffff))),
            0xee | 0xfc | 0xfe => Self::decode(w),
            _ => None,
        }
    }
    pub(super) fn decode(w: Word) -> Option<Result<Self, Stop>> {
        if w.0 & 0xffb0_0f00 == 0xfc20_0d00 || w.0 & 0xffb0_0f00 == 0xfe20_0d00 {
            return Some(Data::dot(w).map(Self::Data));
        }
        if w.0 >> 25 == 0x79 {
            return Some(Data::decode(w).map(Self::Data));
        }
        if w.0 & 0xff100000 == 0xf4000000 {
            return Some(Structure::decode(w).map(Self::Memory));
        }
        // The existing scalar VFP word transfer also covers VMOV.32.
        if w.reg(28) == 15 || w.0 & 0x0f000f1f != 0x0e000b10 || w.0 & 0x00c00060 == 0 {
            return None;
        }
        let dup = w.bit(23) && !w.bit(20);
        if dup && (w.bit(6) || w.bit(22) && w.bit(5) || w.bit(21) && n(w) & 1 != 0) || !dup && !w.bit(22) && !w.bit(5) {
            return Some(Err(Stop::Undefined));
        }
        Some(if w.reg(12) == 15 { Err(Stop::Unpredictable) } else { Ok(Self::Lane(w)) })
    }
    pub(super) fn execute(self, m: &mut Mem, s: &mut State) -> Result<Flow, Stop> {
        match self {
            Self::Data(op) => op.execute(m, s)?,
            Self::Memory(op) => op.execute(m, s)?,
            Self::Lane(w) => {
                let r = w.reg(12);
                let index = usize::from(n(w) & 31);
                let bits = if w.bit(22) {
                    8
                } else if w.bit(5) {
                    16
                } else {
                    32
                };
                let mask = (1u64 << bits) - 1;
                let shift = (w.0 >> 16 & 32) | (w.0 >> 2 & 16) | if bits == 8 { w.0 >> 2 & 8 } else { 0 };
                let value = s.d[index];
                if w.bit(20) {
                    let x = ((value >> shift) & mask) as u32;
                    s.set_reg(r, if w.bit(23) { x } else { ((x << (32 - bits)) as i32 >> (32 - bits)) as u32 });
                } else if w.bit(23) {
                    let x = (u64::from(s.operand(r)) & mask).wrapping_mul(u64::MAX / mask);
                    s.d[index] = x;
                    if w.bit(21) {
                        s.d[(index + 1) & 31] = x;
                    }
                } else {
                    s.d[index] = value & !(mask << shift) | (u64::from(s.operand(r)) & mask) << shift;
                }
            }
        }
        Ok(Flow::Next)
    }
}

// V0, V1 and V2 are snapshots of Dd, Dn and Dm. This also handles overlaps
// between operands of different widths, and preserves the adjacent D on write.
pub(super) fn scratch() -> CpuState {
    CpuState { x: [0; 32], v: [[0; 16]; 32], pc: 0, tpidr_el0: 0, tpidrro_el0: 0, pstate: 0, fpcr: 0, fpsr: 0, pad: [0; 3], reserved: [0; 26] }
}
impl Data {
    fn execute(self, mem: &mut Mem, s: &mut State) -> Result<(), Stop> {
        // Same-width integer operations need neither the temporary A64
        // register bank nor a second decode. Q operands are even, so writing
        // the low half cannot affect either high source half.
        match self.kind {
            Kind::Arithmetic { size, subtract } => {
                let lanes = crate::simd_lanes::L::new(size.into());
                self.binary(s, |x, y| if subtract { lanes.sub(x, y) } else { lanes.add(x, y) });
            }
            Kind::Logical(op) => self.binary(s, |x, y| match op {
                0 => x & y,
                1 => x & !y,
                2 => x | y,
                3 => x | !y,
                _ => x ^ y,
            }),
            _ => return self.with_scratch(mem, s),
        }
        Ok(())
    }

    fn binary(self, s: &mut State, f: impl Fn(u64, u64) -> u64) {
        for k in 0..=usize::from(self.wide) {
            let at = |r: u8| (usize::from(r) + k) & 31;
            s.d[at(self.d)] = f(s.d[at(self.n)], s.d[at(self.m)]);
        }
    }

    fn with_scratch(self, mem: &mut Mem, s: &mut State) -> Result<(), Stop> {
        let mut st = scratch();
        st.fpcr = FPCR_DN | FPCR_FZ | (s.fpscr & (FPCR_AHP | FPCR_FZ16));
        for (v, r, q) in [(0, self.d, self.wide), (1, self.n, self.source_wide), (2, self.m, self.source_wide)] {
            let at = usize::from(r & 31);
            vw2(&mut st, v, s.d[at], if q { s.d[(at + 1) & 31] } else { 0 });
        }
        let put = |s: &mut State, r: u8, (lo, hi): (u64, u64)| {
            s.d[usize::from(r & 31)] = lo;
            if self.wide {
                s.d[usize::from(r.wrapping_add(1) & 31)] = hi;
            }
        };
        match self.kind {
            Kind::Arithmetic { .. } | Kind::Logical(_) => return Err(Stop::Undefined),
            Kind::Kernel(code) | Kind::Gated { word: code, .. } | Kind::Half(code) => kernel(code, &mut st, mem)?,
            Kind::HalfProduct { op, lane } => {
                let mut fl = st.fpcr;
                for k in 0..if self.wide { 8 } else { 4 } {
                    let at = |v: usize, k: usize| simd_int::ldn(&st.v[v], 2 * k, 2) as u16;
                    let r = half_product(op, at(0, k), at(1, k), at(2, lane.map_or(k, usize::from)), &mut fl);
                    simd_int::stn(&mut st.v[0], 2 * k, 2, u64::from(r));
                }
                st.fpsr = fl & FPSR_BITS;
            }
            Kind::Swap => {
                put(s, self.m, vr2(&st, 0));
                put(s, self.d, vr2(&st, 2));
                return Ok(());
            }
            Kind::Pair(code) => {
                kernel(code, &mut st, mem)?;
                kernel(code | 0x4003, &mut st, mem)?;
                put(s, self.m, vr2(&st, 3));
            }
            Kind::Table(len, extend) => {
                for k in 0..8 {
                    let idx = st.v[2][k];
                    if idx < len * 8 {
                        st.v[0][k] = (s.d[usize::from(self.n.wrapping_add(idx / 8) & 31)] >> ((idx & 7) * 8)) as u8;
                    } else if !extend {
                        st.v[0][k] = 0;
                    }
                }
            }
            Kind::Product { subtract, step, lane } => {
                // A32 VMLA/VMLS and reciprocal steps round the product
                // separately. Zero times infinity is special for both steps.
                use crate::fp;
                let mut fl = st.fpcr;
                for k in 0..if self.wide { 4 } else { 2 } {
                    let a = simd::lane32(&st.v[0], k);
                    let x = fp::fz::<false>(simd::lane32(&st.v[1], k), &mut fl);
                    let y = fp::fz::<false>(simd::lane32(&st.v[2], lane.map_or(k, usize::from)), &mut fl);
                    let val = if step && (fp::iszero::<false>(x) && fp::isinf::<false>(y) || fp::iszero::<false>(y) && fp::isinf::<false>(x)) {
                        if subtract {
                            0x3fc00000
                        } else {
                            0x40000000
                        }
                    } else {
                        let p = fp::arith::<false>(0, x, y, &mut fl);
                        if step {
                            let diff = fp::arith::<false>(2, if subtract { 0x40400000 } else { 0x40000000 }, p ^ 0x80000000, &mut fl);
                            if subtract {
                                fp::arith::<false>(0, diff, 0x3f000000, &mut fl)
                            } else {
                                diff
                            }
                        } else {
                            fp::arith::<false>(2, a, p ^ (u64::from(subtract) << 31), &mut fl)
                        }
                    };
                    simd::put32(&mut st.v[0], k, val);
                }
                st.fpsr = fl & FPSR_BITS;
            }
        }
        put(s, self.d, vr2(&st, 0));
        s.fpscr |= st.fpsr;
        Ok(())
    }
}

// The half-precision product rounds before the sum, and a step with zero times infinity is its constant.
fn half_product(op: HalfOp, acc: u16, x: u16, y: u16, fl: &mut u32) -> u16 {
    use crate::half;
    let infinite_zero = half::is_zero(x) && half::is_inf(y) || half::is_zero(y) && half::is_inf(x);
    match op {
        HalfOp::Multiply => half::mul(x, y, fl),
        HalfOp::Accumulate => half::add(acc, half::mul(x, y, fl), fl),
        HalfOp::Subtract => half::add(acc, half::mul(x, y, fl) ^ half::SIGN, fl),
        HalfOp::ReciprocalStep if infinite_zero => 0x4000,
        HalfOp::ReciprocalStep => half::add(0x4000, half::mul(x, y, fl) ^ half::SIGN, fl),
        HalfOp::RootStep if infinite_zero => 0x3e00,
        HalfOp::RootStep => {
            let diff = half::add(0x4200, half::mul(x, y, fl) ^ half::SIGN, fl);
            half::mul(diff, 0x3800, fl)
        }
    }
}

pub(super) fn kernel(word: u32, st: &mut CpuState, m: &mut Mem) -> Result<(), Stop> {
    let i = &decode::decode(word, 0).map_err(|_| Stop::Undefined)?;
    let flow = match i.op {
        Op::VMOVI => simd::vmovi(i, st),
        Op::VLOGI => simd::vlogi(i, st),
        Op::VDUPE => simd::vdupe(i, st),
        Op::VEXT => simd::vext(i, st),
        Op::VPERM => simd::vperm(i, st),
        Op::VBIN => simd::vbin(i, st),
        Op::VBIT => simd::vbit(i, st),
        Op::VFADD => simd::vfadd(i, st),
        Op::VFSUB => simd::vfsub(i, st),
        Op::VFMUL => simd::vfmul(i, st),
        Op::VFMLA => simd::vfmla(i, st),
        Op::VFMULE => simd::vfmule(i, st),
        Op::VFCMLT0 => simd::vfcmlt0(i, st),
        Op::V3S => simd_int::v3s(i, st),
        Op::V2M => simd_int::v2m(i, st),
        Op::VSHIFT => simd_int::vshift(i, st),
        Op::VDIFF => simd_int::vdiff(i, st),
        Op::VELEM => simd_int::velem(i, st),
        Op::VELEML => simd_int::veleml(i, st),
        _ => classes::exec(i, st, m),
    };
    if matches!(flow, crate::state::Flow::Next) {
        Ok(())
    } else {
        Err(Stop::Undefined)
    }
}
