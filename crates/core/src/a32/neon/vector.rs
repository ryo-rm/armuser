//! The cached operand holds a decoded vector operation, including the expanded
//! immediate. A register transfer never needs the temporary vector bank.
#![forbid(unsafe_code)]
use crate::bits::{low16, low8, Reg};
use crate::decode::{Insn, EMPTY};
use crate::int::logical::Logic;
use crate::mem_ops::Size;
use crate::simd_lanes::Permute;

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Data {
    pub(super) d: u8,
    pub(super) n: u8,
    pub(super) m: u8,
    pub(super) wide: bool,
    pub(super) source_wide: bool,
    pub(super) kind: Kind,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Arithmetic { size: Size, subtract: bool },
    Logical(Bitwise),
    Kernel(VectorOp),
    Pair(Permute),
    Swap,
    Table(Lookup),
    Product(ProductMode),
    // Extensions also carry the index of their required feature bit.
    Gated { kernel: VectorOp, feature: u8 },
    Half(VectorOp),
    // Half-precision products and reciprocal steps, which round the product before the sum.
    HalfProduct { op: HalfOp, lane: Option<u8> },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HalfOp {
    Multiply,
    Accumulate,
    Subtract,
    ReciprocalStep,
    RootStep,
}
pub(super) fn d(w: Word) -> u8 {
    w.reg(12) | (u8::from(w.bit(22)) * 16)
}
pub(super) fn n(w: Word) -> u8 {
    w.reg(16) | (u8::from(w.bit(7)) * 16)
}
pub(super) fn rm(w: Word) -> u8 {
    w.reg(0) | (u8::from(w.bit(5)) * 16)
}

// V0, V1 and V2 are snapshots of Dd, Dn and Dm. This also handles overlaps
// between operands of different widths, and preserves the adjacent D on write.
pub(in crate::a32) fn scratch() -> CpuState {
    CpuState { x: [0; 32], v: [[0; 16]; 32], pc: 0, tpidr_el0: 0, tpidrro_el0: 0, pstate: 0, fpcr: 0, fpsr: 0, pad: [0; 3], reserved: [0; 26] }
}
impl Data {
    #[inline(always)]
    pub(super) fn execute(self, mem: &mut Mem, s: &mut State) -> Result<(), Stop> {
        // Same-width integer operations need neither the temporary A64
        // register bank nor a second decode. Q operands are even, so writing
        // the low half cannot affect either high source half.
        match self.kind {
            Kind::Arithmetic { size, subtract } => {
                let lanes = crate::simd_lanes::L::new(u32::from(size.code()));
                self.binary(s, |x, y| if subtract { lanes.sub(x, y) } else { lanes.add(x, y) });
            }
            Kind::Logical(op) => self.binary(s, |x, y| op.apply(x, y)),
            Kind::Table(lookup) => self.table(s, lookup),
            Kind::Pair(op) => self.permute_pair(s, op),
            Kind::Kernel(_) | Kind::Swap | Kind::Product(_) | Kind::Gated { .. } | Kind::Half(_) | Kind::HalfProduct { .. } => {
                return self.with_scratch(mem, s)
            }
        }
        Ok(())
    }

    // Direct D-register table lookup took 0.40x on native. Snapshot both inputs before writing a destination that may overlap the table.
    fn table(self, s: &mut State, Lookup { len, extend }: Lookup) {
        let mut bytes = if extend { s.dreg(self.d).to_le_bytes() } else { [0; 8] };
        for (dest, idx) in bytes.iter_mut().zip(s.dreg(self.m).to_le_bytes()) {
            if idx < len * 8 {
                *dest = low8(s.dreg(self.n.wrapping_add(idx / 8)) >> ((idx & 7) * 8));
            }
        }
        s.set_dreg(self.d, u64::from_le_bytes(bytes));
    }

    fn binary(self, s: &mut State, f: impl Fn(u64, u64) -> u64) {
        for k in 0..=u8::from(self.wide) {
            let at = |r: u8| r.wrapping_add(k);
            s.set_dreg(at(self.d), f(s.dreg(at(self.n)), s.dreg(at(self.m))));
        }
    }

    fn put(self, s: &mut State, r: u8, (lo, hi): (u64, u64)) {
        s.set_dreg(r, lo);
        if self.wide {
            s.set_dreg(r.wrapping_add(1), hi);
        }
    }

    // Both results read the original D or Q registers.
    fn permute_pair(self, s: &mut State, op: Permute) {
        let get = |r: u8| (s.dreg(r), if self.wide { s.dreg(r.wrapping_add(1)) } else { 0 });
        let n = get(op.regs.rn.number());
        let m = get(op.regs.rm.number());
        let (first, second) = op.pair(n, m);
        self.put(s, op.regs.rd.number(), first);
        self.put(s, op.regs.rm.number(), second);
    }

    fn with_scratch(self, mem: &mut Mem, s: &mut State) -> Result<(), Stop> {
        let mut st = scratch();
        st.fpcr = FPCR_DN | FPCR_FZ | (s.fpscr & (FPCR_AHP | FPCR_FZ16));
        for (v, r, q) in [(0, self.d, self.wide), (1, self.n, self.source_wide), (2, self.m, self.source_wide)] {
            st.set_v_pair(Reg::new(v), (s.dreg(r), if q { s.dreg(r.wrapping_add(1)) } else { 0 }));
        }
        match self.kind {
            Kind::Arithmetic { .. } | Kind::Logical(_) | Kind::Table(..) | Kind::Pair(_) => return Err(Stop::Undefined),
            Kind::Kernel(op) | Kind::Gated { kernel: op, .. } | Kind::Half(op) => op.run(&mut st, mem)?,
            Kind::HalfProduct { op, lane } => self.half_product(&mut st, op, lane),
            Kind::Swap => {
                self.put(s, self.m, st.v_pair(Reg::new(0)));
                self.put(s, self.d, st.v_pair(Reg::new(2)));
                return Ok(());
            }
            Kind::Product(mode) => self.product(&mut st, mode),
        }
        self.put(s, self.d, st.v_pair(Reg::new(0)));
        s.fpscr |= st.fpsr;
        Ok(())
    }

    fn half_product(self, st: &mut CpuState, op: HalfOp, lane: Option<u8>) {
        let mut fl = st.fpcr;
        for k in 0..if self.wide { 8 } else { 4 } {
            let at = |v: &[u8; 16], k: usize| low16(simd_int::ldn(v, 2 * k, 2));
            let args = [at(&st.v[0], k), at(&st.v[1], k), at(&st.v[2], lane.map_or(k, usize::from))];
            let result = half_product(op, args, &mut fl);
            simd_int::stn(&mut st.v[0], 2 * k, 2, u64::from(result));
        }
        st.fpsr = fl & FPSR_BITS;
    }

    fn product(self, st: &mut CpuState, ProductMode { subtract, step, lane }: ProductMode) {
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ProductMode {
    pub(super) subtract: bool,
    pub(super) step: bool,
    pub(super) lane: Option<u8>,
}

// The half-precision product rounds before the sum, and a step treats a flushed subnormal as zero before testing for zero times infinity.
fn half_product(op: HalfOp, [acc, x, y]: [u16; 3], fl: &mut u32) -> u16 {
    use crate::half;
    let zero = |v| half::is_zero(half::fz(v, fl));
    let infinite_zero = half::is_inf(y) && zero(x) || half::is_inf(x) && zero(y);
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

// The A64 decoder always targets V0, with no accumulator register. Its
// modified immediates need eight bytes, other immediates fit a signed byte.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum VectorOp {
    Vector { op: Op, rn: u8, rm: u8, sf: u8, a: u8, b: u8, c: u8, imm: i8, imm2: u8 },
    Immediate { action: Modified, wide: bool, value: [u8; 8] },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Modified {
    Move,
    Or,
    Clear,
}

impl core::fmt::Debug for VectorOp {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let i = self.instruction();
        f.debug_tuple(i.op.name()).field(&(i.rn, i.rm, i.sf, i.a, i.b, i.c, i.imm, i.imm2)).finish()
    }
}

impl VectorOp {
    pub(super) fn decode(word: u32) -> Result<Self, Stop> {
        let i = decode::decode(word, 0).map_err(|_| Stop::Undefined)?;
        if matches!(i.op, Op::VMOVI | Op::VLOGI) {
            let action = if i.op == Op::VMOVI {
                Modified::Move
            } else if i.b != 0 {
                Modified::Or
            } else {
                Modified::Clear
            };
            return Ok(Self::Immediate { action, wide: i.a != 0, value: i.imm.to_le_bytes() });
        }
        Ok(Self::Vector {
            op: i.op,
            rn: i.rn,
            rm: i.rm,
            sf: i.sf,
            a: i.a,
            b: i.b,
            c: i.c,
            imm: i8::try_from(i.imm).map_err(|_| Stop::Undefined)?,
            imm2: u8::try_from(i.imm2).map_err(|_| Stop::Undefined)?,
        })
    }

    fn instruction(self) -> Insn {
        match self {
            Self::Immediate { action, wide, value } => {
                let op = if action == Modified::Move { Op::VMOVI } else { Op::VLOGI };
                Insn { op, a: u8::from(wide), b: u8::from(action == Modified::Or), imm: i64::from_le_bytes(value), ..EMPTY }
            }
            Self::Vector { op, rn, rm, sf, a, b, c, imm, imm2 } => {
                Insn { op, rn, rm, sf, a, b, c, imm: i64::from(imm), imm2: i64::from(imm2), ..EMPTY }
            }
        }
    }

    fn run(self, st: &mut CpuState, m: &mut Mem) -> Result<(), Stop> {
        let i = &self.instruction();
        // The other vector operations use the ordinary class dispatch.
        let flow = match i {
            Insn { op: Op::VMOVI, .. } => simd::vmovi(i, st),
            Insn { op: Op::VLOGI, .. } => simd::vlogi(i, st),
            Insn { op: Op::VDUPE, .. } => simd::vdupe(i, st),
            Insn { op: Op::VEXT, .. } => simd::vext(i, st),
            Insn { op: Op::VBIN, .. } => simd::vbin(i, st),
            Insn { op: Op::VBIT, .. } => simd::vbit(i, st),
            Insn { op: Op::VFADD, .. } => simd::vfadd(i, st),
            Insn { op: Op::VFSUB, .. } => simd::vfsub(i, st),
            Insn { op: Op::VFMUL, .. } => simd::vfmul(i, st),
            Insn { op: Op::VFMLA, .. } => simd::vfmla(i, st),
            Insn { op: Op::VFMULE, .. } => simd::vfmule(i, st),
            Insn { op: Op::VFCMLT0, .. } => simd::vfcmlt0(i, st),
            Insn { op: Op::V3S, .. } => simd_int::v3s(i, st),
            Insn { op: Op::V2M, .. } => simd_int::v2m(i, st),
            Insn { op: Op::VSHIFT, .. } => simd_int::vshift(i, st),
            Insn { op: Op::VDIFF, .. } => simd_int::vdiff(i, st),
            Insn { op: Op::VELEM, .. } => simd_int::velem(i, st),
            Insn { op: Op::VELEML, .. } => simd_int::veleml(i, st),
            other => classes::exec(other, st, m),
        };
        if matches!(flow, crate::state::Flow::Next) {
            Ok(())
        } else {
            Err(Stop::Undefined)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Lookup {
    pub(super) len: u8,
    pub(super) extend: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Bitwise {
    pub(super) logic: Logic,
    pub(super) invert: bool,
}

impl Bitwise {
    fn apply(self, x: u64, y: u64) -> u64 {
        let rhs = if self.invert { !y } else { y };
        match self.logic {
            Logic::And | Logic::Ands => x & rhs,
            Logic::Orr => x | rhs,
            Logic::Eor => x ^ rhs,
        }
    }
}

#[test]
fn permute_operands() -> Result<(), &'static str> {
    for (arm, a64) in [(0xf3b2_0104, 0x0e04_1800), (0xf3b2_0184, 0x0e04_3800), (0xf3b2_01c4, 0x4e04_3800), (0xf3b2_0084, 0x0e04_2800)] {
        assert_eq!(Data::decode(Word(arm)).map(|op| op.kind), Ok(Kind::Pair(Permute::decode(a64)?)));
    }
    Ok(())
}

#[test]
fn cached_vector_operands() -> Result<(), (u32, &'static str)> {
    for word in [0x4e22_8420, 0x0f3f_0440, 0x0f00_0400, 0x4f07_17e0, 0x6f07_17e0, 0x6f07_e7e0] {
        let mut expected = decode::decode(word, 0).map_err(|reason| (word, reason))?;
        let cached = VectorOp::decode(word).map_err(|_| (word, "cache"))?.instruction();
        // Modified immediates occupy the source register fields.
        if matches!(expected.op, Op::VLOGI | Op::VMOVI) {
            expected.rn = 0;
            expected.rm = 0;
        }
        assert!(cached == expected, "{word:08x}");
    }
    Ok(())
}
