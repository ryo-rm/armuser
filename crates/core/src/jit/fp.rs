#![forbid(unsafe_code)]
use crate::bits::length;
use crate::jit::wasm::*;

// Floating-point instruction forms: scalar compares and arithmetic, and the vector forms compiled under the guard. With the feature
// wasm-float only, the exception of fp/float.rs: the conditions below are those under which WebAssembly's result and the FPSR are the
// integer kernels' (packages/core/test/jit compares them with an interpreter built without the feature, and with wasm-relaxed-simd too).

use super::emit::{CTX, E, F, G, R, ST, V, VC, VL, VM, VR, VS, VX, VY, V_OFF, W, WIDE, Z};
use super::stats::COUNT;
use super::JitCtx;
use crate::classes;
use crate::decode::{Insn, Op};
use crate::state::*;

const HIGH_HALF: [u8; 16] = [8, 9, 10, 11, 12, 13, 14, 15, 8, 9, 10, 11, 12, 13, 14, 15];

use super::container::offset;
use super::emit::{FPCR_OFF, FPSR_OFF};
use super::simd::{vector_offset, Lane};
use crate::bits::{low32, low8};
use crate::bits::{Reg, Width};
use crate::classes::{fp_minmax as mm, vec_fp_arith as va, vec_fp_compare as cmp, vec_fp_convert as cv};
use crate::fp::scalar::{Action, Binary, CompareWith, Form, Precision, Scalar};
use crate::mem_ops::{Direction, Pair, Transfer};
use crate::simd_int::Size;
use crate::simd_operands::{Registers, Shape};
#[derive(Clone, Copy)]
enum Half {
    Low,
    High,
}
const JOIN_HALVES: [u8; 16] = [0, 1, 2, 3, 4, 5, 6, 7, 16, 17, 18, 19, 20, 21, 22, 23];

impl E<'_> {
    // ctx.<field at off> += 1
    fn count(&mut self, off: u32) {
        self.get(CTX);
        self.get(CTX);
        self.mem(I64_LOAD, off);
        self.i64c(1);
        self.op(I64_ADD);
        self.mem(I64_STORE, off);
    }
    // Non-zero lanes where the single on the stack is not a normal number (fp.rs, normal).
    fn not_normal(&mut self) {
        self.splat32(0x7f80_0000);
        self.simd(V128_AND);
        self.splat32(0x0080_0000);
        self.simd(I32X4_SUB);
        self.splat32(0x7f00_0000);
        self.simd(I32X4_GE_U);
    }
    // Non-zero lanes where the single on the stack is not certainly a normal result: a magnitude of 2^-126 or less, an infinity or a NaN
    // (fp/float.rs, result_outside).
    fn outside(&mut self) {
        self.splat32(0x7fff_ffff);
        self.simd(V128_AND);
        self.splat32(0x0080_0001);
        self.simd(I32X4_SUB);
        self.splat32(0x7f80_0000 - 0x0080_0001);
        self.simd(I32X4_GE_U);
    }
    // Non-zero lanes where a fused form needs the helper, when FPCR.FZ is set or a result is outside the normal range: an operand that is
    // neither normal nor zero, or a result outside the normal range that is not an exact zero. With zero operands the product is an exact
    // zero of the sign of the product and the sum is computed exactly when it is not a midpoint (fma_half); an exact zero sum is +0 unless both
    // terms are -0 (IEEE 754 rounding to nearest, as the kernels round). A sum that is not zero (VL, VS) but rounds outside the normal range
    // underflows or overflows: the helper flags it.
    fn fused_bad(&mut self) {
        // ((b << 1) - 2^24) ^ 2^24 is at least 0xfe00_0001 exactly for a subnormal, an infinity or a NaN; for a zero it is 0xfe00_0000.
        for (k, l) in [VX, VY, VC].into_iter().enumerate() {
            self.get(l);
            self.i32c(1);
            self.simd(I32X4_SHL);
            self.splat32(0x0100_0000);
            self.simd(I32X4_SUB);
            self.splat32(0x0100_0000);
            self.simd(V128_XOR);
            if k > 0 {
                self.simd(I32X4_MAX_U);
            }
        }
        self.splat32(0xfe00_0001);
        self.simd(I32X4_GE_U);
        self.get(VR);
        self.outside();
        for l in [VL, VS] {
            self.get(l);
            self.splat64(0);
            self.simd(F64X2_EQ);
        }
        self.shuffle([0, 1, 2, 3, 8, 9, 10, 11, 16, 17, 18, 19, 24, 25, 26, 27]);
        self.simd(V128_ANDNOT);
        self.simd(V128_OR);
    }
    // G = the guard: FPCR.RMode to nearest and AHP clear (fp.rs, plain), and FPSR.IXC set with no bit outside FPSR_BITS, so that an
    // instruction whose only possible flag is IXC leaves the FPSR as it is.
    fn rounding_guard(&mut self) {
        self.get(ST);
        self.mem(I32_LOAD, FPCR_OFF);
        self.i32c(i64::from(FPCR_RMODE | FPCR_AHP));
        self.op(I32_AND);
        self.op(I32_EQZ);
        self.get(ST);
        self.mem(I32_LOAD, FPSR_OFF);
        self.i32c(i64::from(FPSR_IXC | !FPSR_BITS));
        self.op(I32_AND);
        self.i32c(i64::from(FPSR_IXC));
        self.op(I32_EQ);
        self.op(I32_AND);
        self.set(G);
    }
    fn arithmetic_helper(&mut self, i: u32, pc: u64) {
        self.helper(i, pc);
        if self.inline_access {
            self.rounding_guard();
        }
    }
    fn guard(&mut self) {
        self.rounding_guard();
        self.get(ST);
        self.mem(I32_LOAD, FPCR_OFF);
        self.i32c(i64::from(FPCR_FZ));
        self.op(I32_AND);
        self.set(Z);
        if COUNT {
            self.count(ctx!(fp_tests));
            self.get(G);
            self.op(I32_EQZ);
            self.block(IF);
            self.count(ctx!(fp_fails));
            self.end();
        }
    }
    fn row_half(&mut self, reg: u8, half: u32) {
        if !WIDE {
            self.get(ST);
            self.vmem(V128_LOAD64_ZERO, V_OFF + 16 * u32::from(reg) + 8 * half);
        } else if half == 0 {
            self.vget(reg);
            self.tee(VC);
        } else {
            self.get(VC);
            self.get(VC);
            self.shuffle(HIGH_HALF);
        }
        self.simd(F64X2_PROMOTE_LOW_F32X4);
    }
    // VX * VY + VC on lanes 0 and 1 (hi: 2 and 3), fused: the two singles in lanes 0 and 1 of a v128 on the stack, lanes 2 and 3 zero, and
    // VS the sum s in doubles. The product of two singles is exact in a double, so s is the exact sum x rounded once to a double, and the
    // single that s rounds to is the one x rounds to unless s is a midpoint of two singles (mid). Every such midpoint is a double; rounding
    // to nearest is monotonic and leaves a double as it is, so for x strictly between two neighbouring midpoints s lies between them too,
    // and it equals one of them only when x is that midpoint or the rounding to a double moved x onto it. IXC is not derived: the guard has it set.
    fn fma_half(&mut self, part: Half, mode: Fast) {
        let hi = matches!(part, Half::High);
        let splat = mode.f.elem.is_some();
        let halve = mode.halve;
        let half = |e: &mut E, l: u32, same: bool| {
            e.get(l);
            if hi && !same {
                e.get(l);
                e.shuffle(HIGH_HALF);
            }
            e.simd(F64X2_PROMOTE_LOW_F32X4);
        };
        half(self, VX, false);
        half(self, VY, splat);
        self.simd(F64X2_MUL);
        half(self, VC, false);
        self.simd(F64X2_ADD);
        if halve {
            // FRSQRTS halves before rounding to single. Scaling by a power of two
            // is exact here: even the product of two minimum singles fits in a normal double.
            self.splat64(0x3fe0_0000_0000_0000);
            self.simd(F64X2_MUL);
        }
        self.tee(VS);
        self.simd(F32X4_DEMOTE_F64X2_ZERO);
    }
    // Non-zero lanes (of four i32, lanes 0 and 1 from VL, 2 and 3 from VS) where the double sum is a midpoint of two singles of its
    // binade: of its 29 bits below a single's last place, only the top one set. Its use only matters where the sum rounds to a normal single.
    fn mid(&mut self) {
        self.get(VL);
        self.get(VS);
        self.shuffle([0, 1, 2, 3, 8, 9, 10, 11, 16, 17, 18, 19, 24, 25, 26, 27]);
        self.i32c(3);
        self.simd(I32X4_SHL);
        self.splat32(0x8000_0000);
        self.simd(I32X4_EQ);
    }
    // Non-zero lanes where the single VR is certainly a normal result, the complement of outside: r << 1 above 2^24 and below 0xff00_0000,
    // constants that a vector move of one byte encodes on common hosts.
    fn inside(&mut self) {
        self.get(VR);
        self.i32c(1);
        self.simd(I32X4_SHL);
        self.tee(VM);
        self.splat32(0x0100_0000);
        self.simd(I32X4_GT_U);
        self.get(VM);
        self.splat32(0xff00_0000);
        self.simd(I32X4_LT_U);
        self.simd(V128_AND);
    }
}

#[derive(Clone, Copy)]
enum Addend {
    Register(Reg),
    Negated(Reg),
    Reciprocal,
    ReciprocalSqrt,
}

#[derive(Clone, Copy)]
enum Calculation {
    Fused(Addend),
    SubtractProduct(Addend),
    Multiply,
    Add,
    Subtract,
}

impl Calculation {
    fn addend(self) -> Option<Addend> {
        match self {
            Self::Fused(a) | Self::SubtractProduct(a) => Some(a),
            Self::Multiply | Self::Add | Self::Subtract => None,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Vf {
    regs: Registers,
    op: Calculation,
    shape: Shape,
    elem: Option<Lane>,
}

impl Vf {
    fn fused(x: Scalar) -> Option<Self> {
        let Action::Fused(kind, ra) = x.action else { return None };
        if x.precision != Precision::Single {
            return None;
        }
        let (neg_n, neg_a) = crate::fp::madd_negations(kind.code());
        let addend = if neg_a { Addend::Negated(ra) } else { Addend::Register(ra) };
        let op = if neg_n { Calculation::SubtractProduct(addend) } else { Calculation::Fused(addend) };
        let regs = Registers { rd: x.rd, rn: x.rn, rm: x.rm };
        Some(Self { regs, op, shape: Shape::Scalar, elem: None })
    }

    fn arithmetic(x: va::Arithmetic) -> Option<Self> {
        if x.precision != Precision::Single {
            return None;
        }
        let addend = Addend::Register(x.regs.rd);
        let op = match x.kind.code() {
            va::FMLA => Calculation::Fused(addend),
            va::FMLS => Calculation::SubtractProduct(addend),
            va::FRECPS => Calculation::SubtractProduct(Addend::Reciprocal),
            va::FRSQRTS => Calculation::SubtractProduct(Addend::ReciprocalSqrt),
            _ => return None,
        };
        let elem = match x.source {
            va::Source::Element(k) => Some(Lane::new(Size::Word, u32::from(k))),
            va::Source::Register => None,
            va::Source::Pair => return None,
        };
        Some(Self { regs: x.regs, op, shape: x.shape, elem })
    }
}

pub(super) fn vfp_form(x: &Insn) -> Option<Vf> {
    let regs = Registers::of(x);
    let op = match (x.op, x.imm2) {
        (Op::FMADD, _) => return Vf::fused(Scalar::of(Form::Fused, x)),
        (Op::VFPARITH, va::VECTOR | va::SCALAR | va::ELEM | va::SCALAR_ELEM | va::PAIR) => return Vf::arithmetic(va::Arithmetic::of(x)),
        (Op::VFMLA, _) => Calculation::Fused(Addend::Register(regs.rd)),
        (Op::VFMUL | Op::VFMULE, _) => Calculation::Multiply,
        (Op::VFADD, _) => Calculation::Add,
        (Op::VFSUB, _) => Calculation::Subtract,
        _ => return None,
    };
    if Precision::new(x.b) != Precision::Single {
        return None;
    }
    let (shape, elem) = if x.op == Op::VFMULE {
        (Shape::of(i64::from(x.a), x.c), Some(Lane::new(Size::Word, low32(x.imm.cast_unsigned()))))
    } else {
        (Shape::vector(x.c), None)
    };
    Some(Vf { regs, op, shape, elem })
}

// Only a straight-line loop with one conditional back edge. Loads never
// overwrite a cached register and the only other writers use vfp. Thus
// a memory miss only needs a flush, and an FP helper reloads just its result.
pub(super) fn accumulators(page: crate::engine::Page<'_, Insn>, k: usize, base: u64, entry: impl Fn(usize) -> bool) -> u32 {
    let mut mask = 0u32;
    let mut loaded = 0u32;
    for j in k..PAGE_WORDS {
        if j != k && entry(j) {
            break;
        }
        let Some(x) = page.load(j).insn() else { break };
        match x {
            Insn { op: Op::LDSTP, .. } => {
                let pair = Pair::of(x);
                if pair.transfer != Transfer::LOAD_VECTOR || !(2..=4).contains(&pair.size.code()) {
                    break;
                }
                loaded |= 1 << pair.first.number() | 1 << pair.second.number();
            }
            Insn { op: Op::VLDST, .. } => {
                let Some(op) = super::simd::Structure::of(x) else { break };
                if op.direction != Direction::Load || op.count != 1 || op.arrangement != super::simd::Arrangement::Contiguous {
                    break;
                }
                loaded |= 1 << op.first.number();
            }
            Insn { op: add_immediate_ops!(), .. } => {}
            Insn { op: Op::VFMLA | Op::VFMUL | Op::VFADD | Op::VFSUB, .. } => {
                let Some(Vf { regs, op, .. }) = vfp_form(x) else { break };
                if op.addend().is_some() || regs.rn == regs.rd || regs.rm == regs.rd {
                    mask |= 1 << regs.rd.number();
                }
            }
            Insn { op: Op::BCOND, .. } if crate::branch::Relative::of(x, crate::branch::Form::Flags).target == base + 4 * length(k) => {
                mask &= !loaded;
                if mask.count_ones() <= 4 {
                    return mask;
                }
                break;
            }
            _ => break,
        }
    }
    0
}

#[derive(Default)]
pub(super) struct Rows {
    next: Option<usize>,
    sources: [Option<Reg>; 4],
}

impl Rows {
    pub(super) fn emit(
        &mut self,
        e: &mut E,
        (first, k): (&Insn, usize),
        (page, entry): (crate::engine::Page<'_, Insn>, impl Fn(usize) -> bool),
    ) -> usize {
        let first = va::Arithmetic::of(first);
        let va::Source::Element(lane) = first.source else { return 0 };
        if first.kind != va::Kind::Fmla || first.precision != Precision::Single || first.shape != Shape::Q128 {
            return 0;
        }
        let mut xs = [first.regs; 4];
        let mut written = 1u32 << first.regs.rd.number();
        let mut n = 1;
        for slot in xs.iter_mut().skip(1) {
            if k + n >= PAGE_WORDS || entry(k + n) {
                break;
            }
            let Some(x) = page.load(k + n).insn() else { break };
            if x.op != Op::VFPARITH {
                break;
            }
            let op = va::Arithmetic::of(x);
            let regs = op.regs;
            if op != (va::Arithmetic { regs, ..first })
                || regs.rm != first.regs.rm
                || written & ((1 << regs.rd.number()) | (1 << regs.rn.number()) | (1 << regs.rm.number())) != 0
            {
                break;
            }
            written |= 1 << regs.rd.number();
            *slot = regs;
            n += 1;
        }
        if n < 2 {
            return 0;
        }
        let Some(row) = xs.get(..n) else { return 0 };
        let src = Lane::new(Size::Word, u32::from(lane)).at(first.regs.rm);
        self.emit_row(e, (k, written), (row, src, entry(k)));
        n
    }
    fn emit_row(&mut self, e: &mut E, (k, written): (usize, u32), (row, src, at_entry): (&[Registers], u32, bool)) {
        let n = row.len();
        let relaxed = relaxed_madd();
        let previous = if self.next == Some(k) && !at_entry { self.sources } else { [None; 4] };
        self.sources = [None; 4];
        self.next = Some(k + n);
        if !relaxed {
            for (j, ((x, tag), old)) in row.iter().zip(&mut self.sources).zip(previous).enumerate() {
                if old != Some(x.rn) {
                    for h in 0..2 {
                        e.row_half(x.rn.number(), h);
                        e.set(VL + 4 + 2 * offset(j) + h);
                    }
                }
                *tag = (written & (1 << x.rn.number()) == 0).then_some(x.rn);
            }
        }
        guard_row(e, row, src);
        row_results(e, row);
        row_finish(e, row, k);
    }
}

fn guard_row(e: &mut E, row: &[Registers], src: u32) {
    if !e.g_ok {
        e.guard();
        e.g_ok = true;
    }
    e.block(BLOCK);
    e.block(BLOCK);
    e.get(G);
    e.op(I32_EQZ);
    e.byte(BR_IF);
    e.u(INNER);
    e.get(ST);
    e.vmem(V128_LOAD32_SPLAT, src);
    e.set(VY);
    e.get(Z);
    e.block(IF);
    let magnitude = |e: &mut E| {
        e.i32c(1);
        e.simd(I32X4_SHL);
        e.splat32(1);
        e.simd(I32X4_SUB);
    };
    e.get(VY);
    magnitude(e);
    for x in row {
        for r in [x.rn, x.rd] {
            e.vget(r.number());
            magnitude(e);
            e.simd(I32X4_MIN_U);
        }
    }
    e.splat32(0x00ff_ffff);
    e.simd(I32X4_LT_U);
    e.simd(V128_ANY_TRUE);
    e.byte(BR_IF);
    e.u(PARENT);
    e.end();
}
const LOW: u32 = 0x3811;
const HIGH: u32 = 0x47ef;
const RESULTS: [u32; 4] = [VL + 1, VL + 2, VL + 3, VR];
fn row_results(e: &mut E, row: &[Registers]) {
    let relaxed = relaxed_madd();
    if !relaxed {
        e.get(VY);
        e.simd(F64X2_PROMOTE_LOW_F32X4);
        e.set(VY);
    }
    for (j, (x, dst)) in row.iter().zip(RESULTS).enumerate() {
        if relaxed {
            e.vget(x.rn.number());
            e.get(VY);
            e.vget(x.rd.number());
            e.simd(F32X4_RELAXED_MADD);
            e.tee(dst);
            e.outside();
        } else {
            row_sum(e, x.rd.number(), dst, offset(j));
        }
        if j != 0 {
            e.simd(if relaxed { I32X4_MAX_U } else { I16X8_MAX_U }); // max_u
        }
    }
    if !relaxed {
        e.splat32(((HIGH - LOW) << 16) | 0x1000);
        e.simd(I16X8_GE_U);
    }
    e.simd(V128_ANY_TRUE);
    e.byte(BR_IF);
    e.u(INNER);
}
fn row_sum(e: &mut E, rd: u8, dst: u32, j: u32) {
    for (h, sum) in [(0, VL), (1, VS)] {
        e.get(VL + 4 + 2 * j + h);
        e.get(VY);
        e.simd(F64X2_MUL);
        e.row_half(rd, h);
        e.simd(F64X2_ADD);
        e.tee(sum);
        e.simd(F32X4_DEMOTE_F64X2_ZERO);
    }
    e.shuffle(JOIN_HALVES);
    e.set(dst);
    e.get(VL);
    e.get(VS);
    e.shuffle([2, 3, 6, 7, 10, 11, 14, 15, 18, 19, 22, 23, 26, 27, 30, 31]);
    e.splat32(0x7fff_1fff);
    e.simd(V128_AND);
    e.tee(VM);
    e.splat32((LOW << 16) | 0x1001);
    e.simd(I16X8_SUB);
    e.get(VM);
    e.simd(I16X8_MIN_U);
}
fn row_finish(e: &mut E, row: &[Registers], k: usize) {
    for (x, dst) in row.iter().zip(RESULTS) {
        if COUNT {
            e.count(ctx!(fp_inline));
        }
        e.get(ST);
        e.get(dst);
        e.vmem(V128_STORE, vector_offset(x.rd));
    }
    e.byte(BR);
    e.u(PARENT);
    e.end();
    for i in k..k + row.len() {
        if COUNT {
            e.count(ctx!(fp_fallback));
        }
        e.helper(offset(i), e.base.wrapping_add(4 * length(i)));
    }
    e.rounding_guard();
    e.end();
}
#[derive(Clone, Copy)]
struct Fast {
    f: Vf,
    scalar: bool,
    halve: bool,
    relaxed: bool,
    fused: bool,
    low: (u64, u64),
}
// The form f of x inline, under the guard (G) and when every lane used has a result certainly normal (fp/float.rs, result_outside) and,
// with FPCR.FZ set (Z), normal operands, or, for fused forms, normal or zero operands and a result certainly normal or an exact zero (fused_bad): the
// rounding is then the only event, its flag IXC is already set, and FPCR.FZ and FPCR.DN change nothing. Otherwise the helper runs it.
// WebAssembly fixes f32 and f64 addition, subtraction and multiplication, promotion and demotion to IEEE 754 rounding to nearest, ties to
// even; no NaN computed here is kept.
// With wasm-relaxed-simd on an engine that passes the fusion check, scalar and vector multiply-add use f32x4.relaxed_madd and
// relaxed_nmadd with a separate or in-place addend, rounded once as the architecture rounds, under the conditions of FMUL, FADD and FSUB: every lane used has
// a result certainly normal and, with FZ set, normal operands, addend included. An exact zero and a result at the edge of the normal range go to
// the helper.

fn vfp(e: &mut E, f: Vf, (i, pc): (u32, u64)) {
    let scalar = f.shape == Shape::Scalar;
    let addend = f.op.addend();
    let halve = matches!(addend, Some(Addend::ReciprocalSqrt));
    let low = (if scalar { u64::from(u32::MAX) } else { u64::MAX }, 0);
    e.block(BLOCK);
    e.block(BLOCK);
    if !e.g_ok {
        e.guard();
        e.g_ok = true;
    }
    e.get(G);
    e.op(I32_EQZ);
    e.byte(BR_IF);
    e.u(INNER);
    let relaxed = matches!(addend, Some(Addend::Register(_) | Addend::Negated(_))) && relaxed_madd();

    let fused = addend.is_some() && !relaxed;
    let mode = Fast { f, scalar, halve, relaxed, fused, low };
    mode.inputs(e);
    mode.result(e);
    mode.check(e);
    mode.check_lanes(e);
    mode.check_sum(e);
    vector_finish(e, f.regs.rd.number(), i, pc);
}
impl Fast {
    fn inputs(self, e: &mut E) {
        let Self { f, relaxed, .. } = self;
        e.vget(f.regs.rn.number());
        if matches!(f.op, Calculation::SubtractProduct(_)) && !relaxed {
            e.splat32(0x8000_0000);
            e.simd(V128_XOR); // v128.xor: FMLS negates the lanes of Vn
        }
        e.set(VX);
        e.vget(f.regs.rm.number());
        if let Some(lane) = f.elem {
            e.tee(VY);
            e.get(VY);
            let mut l = [0u8; 16];
            for (j, b) in l.iter_mut().enumerate() {
                *b = low8(u64::from(lane.offset)) + (u8::try_from(j).unwrap_or_default() & 3);
            }
            e.shuffle(l);
        }
        e.set(VY);
        if let Some(addend) = f.op.addend() {
            match addend {
                Addend::Reciprocal => e.splat32(0x4000_0000),
                Addend::ReciprocalSqrt => e.splat32(0x4040_0000),
                Addend::Register(reg) => e.vget(reg.number()),
                Addend::Negated(reg) => {
                    e.vget(reg.number());
                    e.simd(F32X4_NEG);
                }
            }
            e.set(VC);
        }
    }
    fn result(self, e: &mut E) {
        let Self { f, relaxed, low, fused, scalar, .. } = self;
        if relaxed {
            e.get(VX);
            e.get(VY);
            e.get(VC);
            e.simd(if matches!(f.op, Calculation::Fused(_)) { F32X4_RELAXED_MADD } else { F32X4_RELAXED_NMADD }); // f32x4.relaxed_madd, f32x4.relaxed_nmadd
            if f.shape != Shape::Q128 {
                e.vconst(low.0, low.1);
                e.simd(V128_AND);
            }
        } else if fused {
            e.fma_half(Half::Low, self);
            e.get(VS);
            e.set(VL);
            if f.shape == Shape::Q128 {
                e.fma_half(Half::High, self);
                e.shuffle(JOIN_HALVES);
            }
        } else {
            e.get(VX);
            e.get(VY);
            e.simd(match f.op {
                Calculation::Multiply => F32X4_MUL,
                Calculation::Add => F32X4_ADD,
                Calculation::Subtract => F32X4_SUB,
                Calculation::Fused(_) | Calculation::SubtractProduct(_) => return,
            });
            if f.shape != Shape::Q128 {
                e.vconst(low.0, low.1);
                e.simd(V128_AND);
            }
        }
        if scalar && fused {
            e.vconst(low.0, 0);
            e.simd(V128_AND);
        }
        e.set(VR);
    }
    fn check(self, e: &mut E) {
        let Self { f, low, fused, .. } = self;
        // With FPCR.FZ clear an operand that is not normal raises no flag here: a subnormal number is exact in a double and in the arithmetic
        // of singles, and an infinity or a NaN gives an infinity or a NaN, which is outside. So the operands are tested only when FZ is set or
        // a result is outside the normal range. One test of all lanes on the way that is taken: results inside the normal range and, for
        // FMLA and FMLS, sums not on a midpoint; the block it opens finds again which test failed.
        e.inside();
        if fused {
            e.mid();
            e.simd(V128_ANDNOT);
        }
        if f.shape != Shape::Q128 {
            e.vconst(!low.0, u64::MAX);
            e.simd(V128_OR);
        }
        e.simd(I32X4_ALL_TRUE);
        e.op(I32_EQZ);
        e.get(Z);
        e.op(I32_OR);
        e.block(IF);
    }
    fn check_lanes(self, e: &mut E) {
        let Self { f, low, fused, relaxed, .. } = self;
        if fused {
            e.fused_bad();
        } else {
            e.get(VX);
            e.not_normal();
            e.get(VY);
            e.not_normal();
            e.simd(V128_OR);
            if relaxed {
                e.get(VC);
                e.not_normal();
                e.simd(V128_OR);
            }
            e.get(VR);
            e.outside();
            e.simd(V128_OR);
        }
        if f.shape != Shape::Q128 {
            e.vconst(low.0, low.1);
            e.simd(V128_AND);
        }
        e.simd(V128_ANY_TRUE);
        if COUNT {
            e.block(IF);
            e.count(ctx!(fp_fallback));
            e.byte(BR);
            e.u(GRANDPARENT);
            e.end();
        } else {
            e.byte(BR_IF);
            e.u(PARENT);
        }
    }
    fn check_sum(self, e: &mut E) {
        let Self { f, low, fused, .. } = self;
        if fused {
            // A sum on a midpoint: the helper rounds the exact sum.
            e.mid();
            if f.shape != Shape::Q128 {
                e.vconst(low.0, low.1);
                e.simd(V128_AND);
            }
            e.simd(V128_ANY_TRUE);
            if COUNT {
                e.block(IF);
                e.count(ctx!(fp_mid));
                e.byte(BR);
                e.u(GRANDPARENT);
                e.end();
            } else {
                e.byte(BR_IF);
                e.u(PARENT);
            }
        }
        if COUNT && fused {
            e.count(ctx!(fp_zero));
        }
        e.end();
    }
}
fn vector_finish(e: &mut E, rd: u8, i: u32, pc: u64) {
    if let Some(l) = e.accumulator(rd) {
        e.get(VR);
        e.set(l);
    } else {
        e.get(ST);
        e.get(VR);
        e.vmem(V128_STORE, V_OFF + 16 * (u32::from(rd) & 31));
    }
    if COUNT {
        e.count(ctx!(fp_inline));
    }
    e.byte(BR);
    e.u(PARENT);
    e.end();
    e.flush_accumulators();
    e.arithmetic_helper(i, pc);
    if let Some(l) = e.accumulator(rd) {
        e.get(ST);
        e.vmem(V128_LOAD, V_OFF + 16 * u32::from(rd));
        e.set(l);
    }
    e.end();
}

#[cfg(feature = "wasm-relaxed-simd")]
use super::relaxed::fused as relaxed_madd;
#[cfg(not(feature = "wasm-relaxed-simd"))]
fn relaxed_madd() -> bool {
    false
}

// The scalar operations on the bits of a single (i32) or of a double (i64).
#[derive(Clone, Copy)]
struct Sc {
    d: bool,
}
impl Sc {
    fn load(&self, e: &mut E, n: u8) {
        e.get(ST);
        e.mem(if self.d { I64_LOAD } else { I32_LOAD }, V_OFF + 16 * (u32::from(n) & 31));
    }
    fn c(&self, e: &mut E, s: u64, d: u64) {
        if self.d {
            e.i64c(d.cast_signed());
        } else {
            e.i32c(s.cast_signed());
        }
    }
    fn op(&self, e: &mut E, s: u8, d: u8) {
        e.op(if self.d { d } else { s });
    }
    // Not 0 when the value on the stack is a subnormal number, an infinity or a NaN: ((u << 1) - m) ^ m, with m the lowest bit of the
    // exponent shifted left by one, is then above the value that a zero gives, and a normal number gives less.
    fn bad(&self, e: &mut E) {
        self.c(e, 1, 1);
        self.op(e, I32_SHL, I64_SHL);
        self.c(e, 1 << 24, 1 << 53);
        self.op(e, I32_SUB, I64_SUB);
        self.c(e, 1 << 24, 1 << 53);
        self.op(e, I32_XOR, I64_XOR);
        self.c(e, 0xfe00_0001, 0xffc0_0000_0000_0001);
        self.op(e, I32_GE_U, I64_GE_U); // ge_u
    }
    // 1 when the value on the stack is a zero of either sign
    fn zero(&self, e: &mut E) {
        self.c(e, 1, 1);
        self.op(e, I32_SHL, I64_SHL);
        self.op(e, I32_EQZ, I64_EQZ);
    }
}

// FCMP and FCMPE (fp.rs, fcmp): inline when neither operand is a subnormal number, an infinity or a NaN, so that no FP flag is raised
// (FPCR.FZ flushes only subnormal numbers). The order of two such numbers is that of WebAssembly's comparisons.
fn fcmp(e: &mut E, x: Scalar, i: u32, pc: u64) {
    let t = Sc { d: x.precision == Precision::Double };
    let zero = matches!(x.action, Action::Compare(CompareWith::Zero, _));
    e.block(BLOCK);
    e.block(BLOCK);
    t.load(e, x.rn.number());
    t.bad(e);
    if !zero {
        t.load(e, x.rm.number());
        t.bad(e);
        e.op(I32_OR);
    }
    e.byte(BR_IF);
    e.u(INNER);
    compare_flags(e, t, x);
    e.mask_fpsr();
    e.byte(BR);
    e.u(PARENT);
    e.end();
    e.helper(i, pc);
    e.end();
}

fn compare_flags(e: &mut E, t: Sc, x: Scalar) {
    let fl = |e: &mut E| compare_inputs(e, t, x);
    // N less, Z equal, C greater or equal, V 0
    fl(e);
    e.op(if t.d { F64_LT } else { F32_LT });
    e.i32c(31);
    e.op(I32_SHL);
    fl(e);
    e.op(if t.d { F64_EQ } else { F32_EQ });
    e.i32c(30);
    e.op(I32_SHL);
    e.op(I32_OR);
    fl(e);
    e.op(if t.d { F64_GE } else { F32_GE });
    e.i32c(29);
    e.op(I32_SHL);
    e.op(I32_OR);
    e.set(F);
    e.put_flags();
}
fn compare_inputs(e: &mut E, t: Sc, x: Scalar) {
    let zero = matches!(x.action, Action::Compare(CompareWith::Zero, _));
    e.get(ST);
    e.mem(if t.d { F64_LOAD } else { F32_LOAD }, V_OFF + 16 * (u32::from(x.rn.number()) & 31));
    if zero {
        if t.d {
            e.op(F64_CONST);
            for _ in 0..8 {
                e.byte(ZERO_BYTE);
            }
        } else {
            e.op(F32_CONST);
            for _ in 0..4 {
                e.byte(ZERO_BYTE);
            }
        }
    } else {
        e.get(ST);
        e.mem(if t.d { F64_LOAD } else { F32_LOAD }, V_OFF + 16 * (u32::from(x.rm.number()) & 31));
    }
}
const ZERO_BYTE: u8 = 0;
// The square root of a positive normal is normal. Under G the rounding agrees with the kernel
// and its only possible exception, inexact, is already set. The unsigned range check rejects both signs of zero.
fn fsqrt(e: &mut E, x: Scalar, i: u32, pc: u64) {
    let t = Sc { d: x.precision == Precision::Double };
    if !e.g_ok {
        e.guard();
        e.g_ok = true;
    }
    e.get(G);
    t.load(e, x.rn.number());
    t.c(e, 0x0080_0000, 0x0010_0000_0000_0000);
    t.op(e, I32_SUB, I64_SUB);
    t.c(e, 0x7f00_0000, 0x7fe0_0000_0000_0000);
    t.op(e, I32_LT_U, I64_LT_U); // lt_u
    e.op(I32_AND);
    e.block(IF);
    e.get(ST);
    e.get(ST);
    e.mem(if t.d { F64_LOAD } else { F32_LOAD }, V_OFF + 16 * u32::from(x.rn.number() & 31));
    t.op(e, F32_SQRT, F64_SQRT); // sqrt
    t.op(e, I32_REINTERPRET_F32, I64_REINTERPRET_F64);
    if !t.d {
        e.op(I64_EXTEND_I32_U);
    }
    e.store_scalar(x.rd.number());
    e.byte(ELSE);
    e.arithmetic_helper(i, pc);
    e.end();
}

// FMUL, FDIV, FADD and FSUB (scalar, fp.rs, farith) inline under the guard (G), with normal or zero operands (for FDIV a normal divisor)
// and a result that is normal or an exact zero: rounding is then the only event, its flag IXC already set. WebAssembly rounds the four
// operations to nearest, ties to even, and gives a zero result the sign IEEE 754 gives it, as the kernels do. A zero result is exact for
// FADD and FSUB (a sum that is not zero is at least the smallest subnormal number, and a sum below the normal range is exact), for FMUL
// when an operand is zero and for FDIV when the dividend is zero; any other result outside the normal range goes to the helper.
#[derive(Clone, Copy)]
struct Arithmetic {
    regs: Registers,
    t: Sc,
    op: Binary,
    negate: bool,
}
impl Arithmetic {
    fn binary(x: Scalar) -> Self {
        let Action::Binary(op) = x.action else { return Self::multiply(x) };
        Self { op, ..Self::multiply(x) }
    }
    fn multiply(x: Scalar) -> Self {
        Self { regs: Registers { rd: x.rd, rn: x.rn, rm: x.rm }, t: Sc { d: x.precision == Precision::Double }, op: Binary::Mul, negate: false }
    }
    fn negated(x: va::Arithmetic) -> Self {
        Self { regs: x.regs, t: Sc { d: x.precision == Precision::Double }, op: Binary::Mul, negate: true }
    }
    fn emit(self, e: &mut E, i: u32, pc: u64) {
        let Self { regs: x, t, op, .. } = self;
        e.block(BLOCK);
        e.block(BLOCK);
        if !e.g_ok {
            e.guard();
            e.g_ok = true;
        }
        e.get(G);
        e.op(I32_EQZ);
        t.load(e, x.rn.number());
        t.bad(e);
        e.op(I32_OR);
        t.load(e, x.rm.number());
        t.bad(e);
        e.op(I32_OR);
        if op == Binary::Div {
            t.load(e, x.rm.number());
            t.zero(e);
            e.op(I32_OR);
        }
        e.byte(BR_IF);
        e.u(INNER);
        self.calculate(e);
        self.check(e);
        self.store(e, i, pc);
    }
    fn calculate(self, e: &mut E) {
        let Self { regs: x, t, op, .. } = self;
        let f = |e: &mut E, n: u8| {
            e.get(ST);
            e.mem(if t.d { F64_LOAD } else { F32_LOAD }, V_OFF + 16 * (u32::from(n) & 31));
        };
        f(e, x.rn.number());
        f(e, x.rm.number());

        match op {
            Binary::Mul => t.op(e, F32_MUL, F64_MUL),
            Binary::Div => t.op(e, F32_DIV, F64_DIV),
            Binary::Add => t.op(e, F32_ADD, F64_ADD),
            Binary::Sub => t.op(e, F32_SUB, F64_SUB),
        }
        if t.d {
            e.op(I64_REINTERPRET_F64);
        } else {
            e.op(I32_REINTERPRET_F32);
            e.op(I64_EXTEND_I32_U);
        }
        e.set(R);
    }
    fn check(self, e: &mut E) {
        let Self { regs: x, t, op, .. } = self;
        // outside the normal range: (|r| - (the smallest normal + 1)) >= (infinity - (the smallest normal + 1)), unsigned
        let r = |e: &mut E| {
            e.get(R);
            if !t.d {
                e.op(I32_WRAP_I64);
            }
        };
        r(e);
        t.c(e, 0x7fff_ffff, 0x7fff_ffff_ffff_ffff);
        t.op(e, I32_AND, I64_AND);
        t.c(e, 0x0080_0001, 0x0010_0000_0000_0001);
        t.op(e, I32_SUB, I64_SUB);
        t.c(e, 0x7f80_0000 - 0x0080_0001, 0x7ff0_0000_0000_0000 - 0x0010_0000_0000_0001);
        t.op(e, I32_GE_U, I64_GE_U);
        r(e);
        t.zero(e);
        match op {
            Binary::Mul => {
                t.load(e, x.rn.number());
                t.zero(e);
                t.load(e, x.rm.number());
                t.zero(e);
                e.op(I32_OR);
                e.op(I32_AND);
            }
            Binary::Div => {
                t.load(e, x.rn.number());
                t.zero(e);
                e.op(I32_AND);
            }
            Binary::Add | Binary::Sub => {}
        }
        e.op(I32_EQZ);
        e.op(I32_AND); // outside and not an exact zero
        e.byte(BR_IF);
        e.u(INNER);
    }
    fn store(self, e: &mut E, i: u32, pc: u64) {
        let Self { regs: x, t, negate, .. } = self;
        let at = V_OFF + 16 * (u32::from(x.rd.number()) & 31);
        e.get(ST);
        e.get(R);
        if negate {
            // FNMUL flips the rounded product's sign, including an exact zero.
            e.i64c(if t.d { i64::MIN } else { 1 << 31 });
            e.op(I64_XOR);
        }
        e.mem(I64_STORE, at);
        e.get(ST);
        e.i64c(0);
        e.mem(I64_STORE, at + 8);
        e.byte(BR);
        e.u(PARENT);
        e.end();
        e.arithmetic_helper(i, pc);
        e.end();
    }
}
#[derive(Clone, Copy)]
enum Vector {
    Arithmetic(u32),
    Difference,
    Element(Lane, Option<u32>),
    Pair,
    Sqrt,
    Ordered(u32, cmp::Source),
    FromInt(cv::Signedness),
    ToInt(cv::Signedness),
}

pub(super) fn vector_form(x: &Insn) -> bool {
    vector(x).is_some() || half_form(x).is_some() || Convert::of(x).is_some() || (x.op == Op::VFPARITH && x.a == classes::vec_fp_arith::FNMUL)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HalfOp {
    Add,
    Subtract,
    Pair,
    NegMul,
}

#[derive(Clone, Copy)]
struct HalfArithmetic {
    regs: Registers,
    op: HalfOp,
    shape: Shape,
}

fn half_form(i: &Insn) -> Option<HalfArithmetic> {
    use classes::{half_scalar as scalar, half_vec_arith as h};
    if i.op == Op::HALF_SCALAR {
        let x = scalar::HalfScalar::of(i);
        let scalar::Operation::Binary(binary) = x.op else { return None };
        let op = match binary {
            scalar::Binary::Add => HalfOp::Add,
            scalar::Binary::Sub => HalfOp::Subtract,
            scalar::Binary::NegMul => HalfOp::NegMul,
            scalar::Binary::Mul
            | scalar::Binary::Div
            | scalar::Binary::Max
            | scalar::Binary::Min
            | scalar::Binary::MaxNum
            | scalar::Binary::MinNum => return None,
        };
        return Some(HalfArithmetic { regs: Registers { rd: x.rd, rn: x.rn, rm: x.rm }, op, shape: Shape::Scalar });
    }
    if i.op != Op::HALF_VEC_ARITH {
        return None;
    }
    let x = h::HalfArithmetic::of(i);
    let op = match x.form {
        h::Form::Vector(kind) => match kind.code() {
            h::FADD => HalfOp::Add,
            h::FSUB => HalfOp::Subtract,
            h::FADDP => HalfOp::Pair,
            _ => return None,
        },
        h::Form::Pair(h::Kind::Addp) => HalfOp::Pair,
        h::Form::Scalar(_)
        | h::Form::Element(..)
        | h::Form::ScalarElement(..)
        | h::Form::Pair(_)
        | h::Form::Across(_)
        | h::Form::Immediate(_)
        | h::Form::Long(..) => return None,
    };
    Some(HalfArithmetic { regs: x.regs, op, shape: x.shape })
}

fn half_arithmetic(e: &mut E, x: HalfArithmetic, i: u32, pc: u64) {
    let pair = x.op == HalfOp::Pair;
    let scalar = x.shape == Shape::Scalar;
    let q = x.shape == Shape::Q128;
    e.block(BLOCK);
    e.block(BLOCK);
    if !e.g_ok {
        e.guard();
        e.g_ok = true;
    }
    e.get(G);
    e.op(I32_EQZ);
    e.byte(BR_IF);
    e.u(INNER);
    for (odd, reg, local) in [(0, x.regs.rn, VX), (1, x.regs.rm, VY)] {
        if scalar {
            e.get(ST);
            let (reg, offset) = if pair { (x.regs.rn, 2 * odd) } else { (reg, 0) };
            e.vmem(V128_LOAD16_SPLAT, vector_offset(reg) + offset);
        } else if pair {
            e.vget(x.regs.rn.number());
            e.vget(x.regs.rm.number());
            e.shuffle(super::int::permute_order(1, odd, 1, x.shape));
        } else {
            e.vget(reg.number());
        }
        e.set(local);
    }
    for high in 0..=u32::from(q) {
        half_result(e, x.op, high);
    }
    half_store(e, x, i, pc);
}
fn half_store(e: &mut E, x: HalfArithmetic, i: u32, pc: u64) {
    let scalar = x.shape == Shape::Scalar;
    let q = x.shape == Shape::Q128;
    e.get(ST);
    e.get(VL);
    if q {
        e.get(VM);
    } else {
        e.vconst(0, 0);
    }
    e.shuffle([0, 1, 4, 5, 8, 9, 12, 13, 16, 17, 20, 21, 24, 25, 28, 29]);
    if scalar {
        e.vconst(0xffff, 0);
        e.simd(V128_AND);
    }
    e.store_vector(x.regs.rd.number(), Shape::Q128);
    e.byte(BR);
    e.u(PARENT);
    e.end();
    e.arithmetic_helper(i, pc);
    e.end();
}
fn half_range(e: &mut E, min: u32, end: u32) {
    e.splat32(min);
    e.simd(I32X4_SUB);
    e.splat32(end - min);
    e.simd(I32X4_GE_U);
    e.simd(V128_ANY_TRUE);
    e.byte(BR_IF);
    e.u(INNER);
}
fn half_input(e: &mut E, high: u32) {
    for l in [VX, VY] {
        e.get(l);
        e.simd(I32X4_EXTEND_LOW_I16X8_U + high); // i32x4.extend_low/high_i16x8_u
        e.tee(VM);
        e.splat32(0x7fff);
        e.simd(V128_AND);
        e.tee(VS);
        half_range(e, 0x0400, 0x7c00);
        e.get(VS);
        e.i32c(13);
        e.simd(I32X4_SHL);
        e.splat32(0x3800_0000);
        e.simd(I32X4_ADD);
        e.get(VM);
        e.splat32(0x8000);
        e.simd(V128_AND);
        e.i32c(16);
        e.simd(I32X4_SHL);
        e.simd(V128_OR);
    }
}
fn half_result(e: &mut E, op: HalfOp, high: u32) {
    let mul = op == HalfOp::NegMul;
    half_input(e, high);
    e.simd(if mul {
        F32X4_MUL
    } else if op == HalfOp::Subtract {
        F32X4_SUB
    } else {
        F32X4_ADD
    });
    e.tee(VR);
    e.simd(F32X4_ABS);
    e.tee(VS);
    half_range(e, 0x3880_0000, 0x477f_f000);

    e.get(VS);
    e.splat32(0x3800_0000 - 0xfff);
    e.simd(I32X4_SUB);
    e.get(VS);
    e.i32c(13);
    e.simd(I32X4_SHR_U);
    e.splat32(1);
    e.simd(V128_AND);
    e.simd(I32X4_ADD);
    e.i32c(13);
    e.simd(I32X4_SHR_U);
    e.get(VR);
    e.i32c(16);
    e.simd(I32X4_SHR_U);
    e.splat32(0x8000);
    e.simd(V128_AND);
    e.simd(V128_OR);
    if mul {
        e.splat32(0x8000);
        e.simd(V128_XOR);
    }
    e.set(if high == 0 { VL } else { VM });
}
struct VectorOp {
    regs: Registers,
    shape: Shape,
    precision: Precision,
    op: Vector,
}

impl VectorOp {
    fn arithmetic(x: va::Arithmetic) -> Option<Self> {
        let op = match x.kind.code() {
            va::FABD => Vector::Difference,
            va::FDIV => Vector::Arithmetic(if x.precision == Precision::Single { F32X4_DIV } else { F64X2_DIV }),
            va::FADDP => Vector::Pair,
            va::FMLA | va::FMLS if x.precision == Precision::Double => {
                let va::Source::Element(index) = x.source else { return None };
                let add = if x.kind == va::Kind::Fmls { F64X2_SUB } else { F64X2_ADD };
                Vector::Element(Lane::new(Size::Double, u32::from(index)), Some(add))
            }
            _ => return None,
        };
        Some(Self { regs: x.regs, shape: x.shape, precision: x.precision, op })
    }

    fn compare(x: cmp::Compare) -> Option<Self> {
        let cmp::Action::Compare(predicate) = x.action else { return None };
        let base = if x.precision == Precision::Single { F32X4_EQ } else { F64X2_EQ };
        let code = base
            + match predicate.code() {
                cmp::EQ => 0,
                cmp::LT => 2,
                cmp::GT => 3,
                cmp::LE => 4,
                cmp::GE => 5,
                _ => return None,
            };
        Some(Self { regs: x.regs, shape: x.shape, precision: x.precision, op: Vector::Ordered(code, x.rhs) })
    }

    fn convert(x: cv::Conversion) -> Option<Self> {
        if x.format != crate::fp::Format::Single || x.fraction != 0 || x.shape == Shape::Scalar {
            return None;
        }
        let op = match x.op {
            cv::Operation::FromInt => Vector::FromInt(x.sign),
            cv::Operation::ToInt(mode) if mode.code() == cv::RZ => Vector::ToInt(x.sign),
            cv::Operation::ToInt(_) | cv::Operation::Widen | cv::Operation::Narrow(_) => return None,
        };
        let regs = Registers { rd: x.rd, rn: x.rn, rm: x.rn };
        Some(Self { regs, shape: x.shape, precision: Precision::Single, op })
    }

    fn minmax(x: mm::MinMax) -> Option<Self> {
        if x.form != mm::Form::Vector {
            return None;
        }
        let d = x.precision == Precision::Double;
        let shape = if d || x.lanes == 4 { Shape::Q128 } else { Shape::D64 };
        let code = (if d { F64X2_MIN } else { F32X4_MIN }) + u32::from(x.kind.code() & 1 == 0);
        let regs = Registers { rd: x.rd, rn: x.rn, rm: x.rm };
        Some(Self { regs, shape, precision: x.precision, op: Vector::Ordered(code, cmp::Source::Register) })
    }
}

fn vector(x: &Insn) -> Option<VectorOp> {
    use classes::vec_fp_unary as vu;
    let precision = Precision::new(x.b);
    let mut shape = Shape::vector(x.c);
    let op = match (x.op, precision) {
        (Op::VFCMLT0, _) => Vector::Ordered(if precision == Precision::Single { F32X4_LT } else { F64X2_LT }, cmp::Source::Zero),
        (Op::VFPARITH, _) => return VectorOp::arithmetic(va::Arithmetic::of(x)),
        (Op::VFMULE, Precision::Double) => {
            shape = Shape::of(i64::from(x.a), x.c);
            Vector::Element(Lane::new(Size::Double, low32(x.imm.cast_unsigned())), None)
        }
        (Op::VFADD, Precision::Double) => Vector::Arithmetic(F64X2_ADD),
        (Op::VFSUB, Precision::Double) => Vector::Arithmetic(F64X2_SUB),
        (Op::VFMUL, Precision::Double) => Vector::Arithmetic(F64X2_MUL),
        (Op::VEC_FP_UNARY, _) => {
            let unary = vu::Unary::of(x);
            if unary.kind.code() != vu::FSQRT {
                return None;
            }
            let regs = Registers { rd: unary.rd, rn: unary.rn, rm: unary.rn };
            return Some(VectorOp { regs, shape: unary.shape, precision: unary.precision, op: Vector::Sqrt });
        }
        (Op::FP_MINMAX, _) => return VectorOp::minmax(mm::MinMax::of(x)),
        (Op::VEC_FP_COMPARE, _) if cmp::Compare::selection(x).is_none() => return VectorOp::compare(cmp::Compare::comparison(x)),
        (Op::VEC_FP_CONVERT, _) => return VectorOp::convert(cv::Conversion::of(x)),
        _ => return None,
    };
    Some(VectorOp { regs: Registers::of(x), shape, precision, op })
}

#[derive(Clone, Copy)]
struct Lanes {
    d: bool,
    q: bool,
    scalar: bool,
    mask: u64,
}

// With FZ clear, an ordered comparison or min/max on non-NaNs raises no
// flags, including on subnormals. For arithmetic require G and a magnitude
// strictly between the smallest normal and infinity. This excludes tiny
// results rounded up to normal, division by zero, and every NaN. Converting
// i32 to f32 can only set IXC. The reverse requires an in-range operand.

fn simple_vector(e: &mut E, x: VectorOp, (i, pc): (u32, u64)) {
    let VectorOp { regs, shape, precision, op } = x;
    let d = precision == Precision::Double;
    let q = shape == Shape::Q128;
    let scalar = shape == Shape::Scalar;
    let mask = if scalar && !d { u64::from(u32::MAX) } else { u64::MAX };
    let lanes = Lanes { d, q, scalar, mask };
    vector_guard(e, op);
    e.vget(regs.rn.number());
    match op {
        Vector::Pair => lanes.pair(e, regs),
        Vector::Ordered(code, source) => lanes.ordered(e, regs.rm, (code, source)),
        Vector::Difference => lanes.difference(e, regs.rm),
        Vector::Element(lane, add) => lanes.element(e, regs, (lane, add)),
        Vector::Arithmetic(code) => lanes.arithmetic(e, regs.rm, code),
        Vector::Sqrt => e.simd(if d { F64X2_SQRT } else { F32X4_SQRT }),
        Vector::FromInt(sign) => e.simd(F32X4_CONVERT_I32X4_S + u32::from(sign.code())),
        Vector::ToInt(sign) => lanes.to_int(e, sign),
    }
    e.set(VR);
    lanes.check_result(e, op);
    e.get(ST);
    e.get(VR);
    if !q {
        e.vconst(mask, 0);
        e.simd(V128_AND);
    }
    e.vmem(V128_STORE, vector_offset(regs.rd));
    e.byte(BR);
    e.u(PARENT);
    e.end();
    e.arithmetic_helper(i, pc);
    e.end();
}

fn vector_guard(e: &mut E, op: Vector) {
    e.block(BLOCK);
    e.block(BLOCK);
    if !e.g_ok {
        e.guard();
        e.g_ok = true;
    }
    if !matches!(op, Vector::Ordered(..)) {
        e.get(G);
        e.op(I32_EQZ);
        e.byte(BR_IF);
        e.u(INNER);
    }
    if !matches!(op, Vector::FromInt(_)) {
        e.get(Z);
        e.byte(BR_IF);
        e.u(INNER);
    }
}
impl Lanes {
    fn check(self, e: &mut E) {
        let Self { q, mask, .. } = self;
        if !q {
            e.vconst(!mask, u64::MAX);
            e.simd(V128_OR);
        }
        e.simd(I32X4_ALL_TRUE); // i32x4.all_true also checks both halves of each double mask
        e.op(I32_EQZ);
        e.byte(BR_IF);
        e.u(INNER);
    }
    fn pair(self, e: &mut E, x: Registers) {
        let Self { d, q, scalar, .. } = self;
        e.set(VX);
        e.vget(if scalar { x.rn } else { x.rm }.number());
        e.set(VY);
        for odd in [0, 1] {
            e.get(VX);
            e.get(VY);
            e.shuffle(super::int::permute_order(1, odd, if d { 3 } else { 2 }, crate::simd_operands::Shape::vector(u8::from(q || scalar))));
        }
        e.simd(if d { F64X2_ADD } else { F32X4_ADD });
    }
    fn ordered(self, e: &mut E, rm: Reg, (code, source): (u32, cmp::Source)) {
        let Self { d, .. } = self;
        e.set(VX);
        if source == cmp::Source::Zero {
            e.vconst(0, 0);
        } else {
            e.vget(rm.number());
        }
        e.set(VY);
        for r in [VX, VY] {
            e.get(r);
            e.get(r);
            e.simd(if d { F64X2_EQ } else { F32X4_EQ });
        }
        e.simd(V128_AND);
        self.check(e);
        e.get(VX);
        e.get(VY);
        e.simd(code);
        e.mask_fpsr();
    }
    fn difference(self, e: &mut E, rm: Reg) {
        let Self { d, .. } = self;
        e.tee(VX);
        e.vget(rm.number());
        e.tee(VY);
        e.simd(if d { F64X2_SUB } else { F32X4_SUB });
        e.simd(if d { F64X2_ABS } else { F32X4_ABS });
    }
    fn element(self, e: &mut E, regs: Registers, (lane, add): (Lane, Option<u32>)) {
        e.set(VX);
        e.get(ST);
        e.vmem(V128_LOAD64_SPLAT, lane.at(regs.rm));
        e.set(VY);
        e.get(VX);
        e.get(VY);
        e.simd(F64X2_MUL);
        if let Some(op) = add {
            self.add_element(e, regs.rd, op);
        }
    }
    fn add_element(self, e: &mut E, rd: Reg, op: u32) {
        let Self { scalar, .. } = self;
        e.set(VR);
        for lane in 0..if scalar { 1 } else { 2 } {
            for r in [VX, VY] {
                e.get(r);
                e.simd(I64X2_EXTRACT_LANE);
                e.byte(lane);
                e.i64c((1 << 52) - 1);
                e.op(I64_AND);
                e.i64c(1 << 52);
                e.op(I64_OR);
                e.op(I64_CTZ);
            }
            e.op(I64_ADD);
            e.i64c(53);
            e.op(I64_LT_U);
            e.byte(BR_IF);
            e.u(INNER);
        }
        for r in [VX, VY, VR] {
            e.get(r);
            e.simd(F64X2_ABS);
            e.splat64(0x0010_0000_0000_0000);
            e.simd(F64X2_GT);
            self.check(e);
        }
        e.vget(rd.number());
        e.get(VR);
        e.simd(op);
    }
    fn arithmetic(self, e: &mut E, rm: Reg, code: u32) {
        e.vget(rm.number());
        e.simd(code);
    }
    fn to_int(self, e: &mut E, sign: cv::Signedness) {
        e.tee(VX);
        if sign == cv::Signedness::Signed {
            e.simd(F32X4_ABS);
            e.splat32(0x4f00_0000);
            e.simd(F32X4_LT);
        } else {
            e.splat32(0x4f80_0000);
            e.simd(I32X4_LT_U);
        }
        self.check(e);
        e.get(VX);
        e.simd(I32X4_TRUNC_SAT_F32X4_S + u32::from(sign.code()));
    }
    fn check_result(self, e: &mut E, op: Vector) {
        let Self { d, .. } = self;
        if matches!(op, Vector::Arithmetic(_) | Vector::Pair | Vector::Sqrt | Vector::Element(..) | Vector::Difference) {
            e.get(VR);
            if d {
                e.simd(F64X2_ABS);
                e.tee(VX);
                e.splat64(0x0010_0000_0000_0000);
                e.simd(F64X2_GT);
                e.get(VX);
                e.splat64(0x7ff0_0000_0000_0000);
                e.simd(F64X2_LT);
                e.simd(V128_AND);
            } else {
                e.outside();
                e.simd(V128_NOT);
            }
            if matches!(op, Vector::Difference) {
                e.get(VR);
                e.vconst(0, 0);
                e.simd(if d { F64X2_EQ } else { F32X4_EQ });
                e.simd(V128_OR);
            }
            self.check(e);
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Conversion {
    Widen,
    Narrow,
    FromRegister,
    ToRegister,
    FromVector,
    ToVector,
}

#[derive(Clone, Copy)]
struct Convert {
    rd: Reg,
    rn: Reg,
    op: Conversion,
    precision: Precision,
    width: Width,
    uns: u8,
    shape: Shape,
}
impl Convert {
    fn of(i: &Insn) -> Option<Self> {
        use crate::fp::scalar::Unary;
        let x = match i {
            Insn { op: Op::FUN, .. } => Scalar::of(Form::Unary, i),
            Insn { op: Op::SCVTF, .. } => Scalar::of(Form::FromInt, i),
            Insn { op: Op::FCVTZ, .. } => Scalar::of(Form::ToInt, i),
            Insn { op: Op::VEC_FP_CONVERT, .. } => return Self::vector(cv::Conversion::of(i)),
            _ => return None,
        };
        let (op, uns) = match x.action {
            Action::Unary(Unary::ToSingle) => (Conversion::Narrow, 0),
            Action::Unary(Unary::ToDouble) => (Conversion::Widen, 0),
            Action::FromInt(sign, 0) => (Conversion::FromRegister, sign.code()),
            Action::ToInt(sign, 0) => (Conversion::ToRegister, sign.code()),
            Action::Move
            | Action::Immediate(_)
            | Action::FromGeneral
            | Action::ToGeneral
            | Action::InsertHigh
            | Action::ExtractHigh
            | Action::Unary(_)
            | Action::Binary(_)
            | Action::Fused(..)
            | Action::Compare(..)
            | Action::Conditional(..)
            | Action::Select(_)
            | Action::FromInt(..)
            | Action::ToInt(..) => return None,
        };
        Some(Self { rd: x.rd, rn: x.rn, op, uns, precision: x.precision, width: x.width, shape: Shape::Scalar })
    }

    fn vector(x: cv::Conversion) -> Option<Self> {
        if x.fraction != 0 {
            return None;
        }
        let (precision, width) = match x.format {
            crate::fp::Format::Double => (Precision::Double, Width::X64),
            crate::fp::Format::Single if x.shape == Shape::Scalar => (Precision::Single, Width::W32),
            crate::fp::Format::Single | crate::fp::Format::Half => return None,
        };
        let op = match x.op {
            cv::Operation::FromInt => Conversion::FromVector,
            cv::Operation::ToInt(mode) if mode.code() == cv::RZ => Conversion::ToVector,
            cv::Operation::ToInt(_) | cv::Operation::Widen | cv::Operation::Narrow(_) => return None,
        };
        Some(Self { rd: x.rd, rn: x.rn, op, precision, width, uns: x.sign.code(), shape: x.shape })
    }

    fn emit(self, e: &mut E, (i, pc): (u32, u64)) {
        let from = matches!(self.op, Conversion::FromRegister | Conversion::FromVector);
        let d = self.precision == Precision::Double;
        let wide = self.width == Width::X64;
        e.block(BLOCK);
        e.block(BLOCK);
        if self.op == Conversion::Widen || (from && d && !wide) {
            e.mask_fpsr();
        } else {
            if !e.g_ok {
                e.guard();
                e.g_ok = true;
            }
            e.get(G);
            e.op(I32_EQZ);
            e.byte(BR_IF);
            e.u(INNER);
            if !from {
                e.get(Z);
                e.byte(BR_IF);
                e.u(INNER);
            }
        }
        for (offset, local) in [(0, V), (8, W)] {
            if offset != 0 && self.shape != Shape::Q128 {
                break;
            }
            let src = vector_offset(self.rn) + offset;

            if matches!(self.op, Conversion::Widen | Conversion::Narrow) {
                self.change_precision(e, src);
            } else if from {
                self.integer_input(e, src);
            } else {
                self.integer_result(e, src);
            }
            e.set(local);
        }
        self.store(e, (i, pc));
    }
    fn store(self, e: &mut E, (i, pc): (u32, u64)) {
        let pair = self.shape == Shape::Q128;
        if self.op == Conversion::ToRegister {
            e.put_xz(self.rd.number(), V);
        } else {
            e.get(ST);
            e.get(V);
            e.store_scalar(self.rd.number());
            if pair {
                e.get(ST);
                e.get(W);
                e.mem(I64_STORE, vector_offset(self.rd) + 8);
            }
        }
        e.byte(BR);
        e.u(PARENT);
        e.end();
        e.arithmetic_helper(i, pc);
        e.end();
    }

    fn change_precision(self, e: &mut E, src: u32) {
        if self.op == Conversion::Widen {
            let sc = Sc { d: false };
            sc.load(e, self.rn.number());
            sc.bad(e);
            e.byte(BR_IF);
            e.u(INNER);
            e.get(ST);
            e.mem(F32_LOAD, src);
            e.op(F64_PROMOTE_F32);
            e.op(I64_REINTERPRET_F64);
        } else {
            e.get(ST);
            e.mem(F64_LOAD, src);
            e.op(F32_DEMOTE_F64);
            e.op(I32_REINTERPRET_F32);
            e.tee(F);
            e.i32c(0x7fff_ffff);
            e.op(I32_AND);
            e.i32c(0x0080_0001);
            e.op(I32_SUB);
            e.i32c(0x7f80_0000 - 0x0080_0001);
            e.op(I32_GE_U);
            e.byte(BR_IF);
            e.u(INNER);
            e.get(F);
            e.op(I64_EXTEND_I32_U);
        }
    }
    fn integer_input(self, e: &mut E, src: u32) {
        let d = self.precision == Precision::Double;
        let wide = self.width == Width::X64;
        if self.op == Conversion::FromVector {
            e.get(ST);
            e.mem(if wide { I64_LOAD } else { I32_LOAD }, src);
        } else {
            e.xz(self.rn.number());
            if !wide {
                e.op(I32_WRAP_I64);
            }
        }
        e.op(if d { F64_CONVERT_I32_S } else { F32_CONVERT_I32_S } + 2 * u8::from(wide) + self.uns);
        e.op(if d { I64_REINTERPRET_F64 } else { I32_REINTERPRET_F32 });
        if !d {
            e.op(I64_EXTEND_I32_U);
        }
    }
    fn integer_result(self, e: &mut E, src: u32) {
        let d = self.precision == Precision::Double;
        let wide = self.width == Width::X64;
        // Below 2^bits (2^(bits-1) in magnitude for signed), truncation
        // cannot trap or raise IOC. Unsigned bit order also rejects negatives.
        let bits = if wide { 64 } else { 32 } - u64::from(self.uns == 0);
        let sc = Sc { d };
        e.get(ST);
        e.mem(if d { I64_LOAD } else { I32_LOAD }, src);
        if self.uns == 0 {
            sc.c(e, 0x7fff_ffff, 0x7fff_ffff_ffff_ffff);
            sc.op(e, I32_AND, I64_AND);
        }
        sc.c(e, (127 + bits) << 23, (1023 + bits) << 52);
        sc.op(e, I32_GE_U, I64_GE_U);
        e.byte(BR_IF);
        e.u(INNER);
        e.get(ST);
        e.mem(if d { F64_LOAD } else { F32_LOAD }, src);
        e.op(if wide { I64_TRUNC_F32_S } else { I32_TRUNC_F32_S } + 2 * u8::from(d) + self.uns);
        if !wide {
            e.op(I64_EXTEND_I32_U);
        }
    }
}
fn conditional(e: &mut E, x: Scalar, i: u32, pc: u64) {
    let Action::Conditional(cond, flags, _) = x.action else { return };
    e.cond(cond.code(), None);
    e.block(IF);
    fcmp(e, x, i, pc);
    e.byte(ELSE);
    e.i32c(i64::from(flags.get()));
    e.set(F);
    e.put_flags();
    e.end();
}
// One instruction of this kind. False: not compiled here.
pub(super) fn insn(e: &mut E, x: &Insn, i: u32, pc: u64) -> bool {
    if let Some(half) = half_form(x) {
        half_arithmetic(e, half, i, pc);
        return true;
    }
    if let Some(convert) = Convert::of(x) {
        convert.emit(e, (i, pc));
        return true;
    }
    match (x.op, x.a, x.b) {
        (Op::FCCMP, ..) => conditional(e, Scalar::of(Form::Conditional, x), i, pc),
        (Op::FCMP, ..) => fcmp(e, Scalar::of(Form::Compare, x), i, pc),
        (Op::VFPARITH, va::FNMUL, _) => Arithmetic::negated(va::Arithmetic::of(x)).emit(e, i, pc),
        (Op::FUN, _, 6) => fsqrt(e, Scalar::of(Form::Unary, x), i, pc),
        (Op::FARITH, ..) => Arithmetic::binary(Scalar::of(Form::Binary, x)).emit(e, i, pc),
        _ => match vfp_form(x) {
            Some(f) => vfp(e, f, (i, pc)),
            None => match vector(x) {
                Some(op) => simple_vector(e, op, (i, pc)),
                None => return false,
            },
        },
    }
    true
}
