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

impl E<'_> {
    // ctx.<field at off> += 1
    fn count(&mut self, off: u32) {
        self.get(CTX);
        self.get(CTX);
        self.mem(0x29, off);
        self.i64c(1);
        self.op(0x7c);
        self.mem(0x37, off);
    }
    // Non-zero lanes where the single on the stack is not a normal number (fp.rs, normal).
    fn not_normal(&mut self) {
        self.splat32(0x7f80_0000);
        self.simd(0x4e); // v128.and
        self.splat32(0x0080_0000);
        self.simd(0xb1); // i32x4.sub
        self.splat32(0x7f00_0000);
        self.simd(0x40); // i32x4.ge_u
    }
    // Non-zero lanes where the single on the stack is not certainly a normal result: a magnitude of 2^-126 or less, an infinity or a NaN
    // (fp/float.rs, result_outside).
    fn outside(&mut self) {
        self.splat32(0x7fff_ffff);
        self.simd(0x4e);
        self.splat32(0x0080_0001);
        self.simd(0xb1);
        self.splat32(0x7f80_0000 - 0x0080_0001);
        self.simd(0x40);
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
            self.simd(0xab); // i32x4.shl
            self.splat32(0x0100_0000);
            self.simd(0xb1);
            self.splat32(0x0100_0000);
            self.simd(0x51);
            if k > 0 {
                self.simd(0xb9); // i32x4.max_u
            }
        }
        self.splat32(0xfe00_0001);
        self.simd(0x40);
        self.get(VR);
        self.outside();
        for l in [VL, VS] {
            self.get(l);
            self.splat64(0);
            self.simd(0x47); // f64x2.eq
        }
        self.shuffle([0, 1, 2, 3, 8, 9, 10, 11, 16, 17, 18, 19, 24, 25, 26, 27]);
        self.simd(0x4f); // v128.andnot
        self.simd(0x50);
    }
    // G = the guard: FPCR.RMode to nearest and AHP clear (fp.rs, plain), and FPSR.IXC set with no bit outside FPSR_BITS, so that an
    // instruction whose only possible flag is IXC leaves the FPSR as it is.
    fn rounding_guard(&mut self) {
        self.get(ST);
        self.mem(0x28, core::mem::offset_of!(CpuState, fpcr) as u32);
        self.i32c((FPCR_RMODE | FPCR_AHP) as i64);
        self.op(0x71);
        self.op(0x45);
        self.get(ST);
        self.mem(0x28, core::mem::offset_of!(CpuState, fpsr) as u32);
        self.i32c((FPSR_IXC | !FPSR_BITS) as i64);
        self.op(0x71);
        self.i32c(FPSR_IXC as i64);
        self.op(0x46);
        self.op(0x71);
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
        self.mem(0x28, core::mem::offset_of!(CpuState, fpcr) as u32);
        self.i32c(FPCR_FZ as i64);
        self.op(0x71);
        self.set(Z);
        if COUNT {
            self.count(ctx!(fp_tests));
            self.get(G);
            self.op(0x45);
            self.block(0x04);
            self.count(ctx!(fp_fails));
            self.end();
        }
    }
    fn row_half(&mut self, reg: u8, half: u32) {
        if !WIDE {
            self.get(ST);
            self.vmem(0x5d, V_OFF + 16 * reg as u32 + 8 * half); // v128.load64_zero
        } else if half == 0 {
            self.vget(reg);
            self.tee(VC);
        } else {
            self.get(VC);
            self.get(VC);
            self.shuffle(HIGH_HALF);
        }
        self.simd(0x5f); // f64x2.promote_low_f32x4
    }
    // VX * VY + VC on lanes 0 and 1 (hi: 2 and 3), fused: the two singles in lanes 0 and 1 of a v128 on the stack, lanes 2 and 3 zero, and
    // VS the sum s in doubles. The product of two singles is exact in a double, so s is the exact sum x rounded once to a double, and the
    // single that s rounds to is the one x rounds to unless s is a midpoint of two singles (mid). Every such midpoint is a double; rounding
    // to nearest is monotonic and leaves a double as it is, so for x strictly between two neighbouring midpoints s lies between them too,
    // and it equals one of them only when x is that midpoint or the rounding to a double moved x onto it. IXC is not derived: the guard has it set.
    fn fma_half(&mut self, hi: bool, splat: bool, halve: bool) {
        let half = |e: &mut E, l: u32, same: bool| {
            e.get(l);
            if hi && !same {
                e.get(l);
                e.shuffle(HIGH_HALF);
            }
            e.simd(0x5f); // f64x2.promote_low_f32x4
        };
        half(self, VX, false);
        half(self, VY, splat);
        self.simd(0xf2); // f64x2.mul
        half(self, VC, false);
        self.simd(0xf0); // f64x2.add
        if halve {
            // FRSQRTS halves before rounding to single. Scaling by a power of two
            // is exact here: even the product of two minimum singles fits in a normal double.
            self.splat64(0x3fe0_0000_0000_0000);
            self.simd(0xf2);
        }
        self.tee(VS);
        self.simd(0x5e); // f32x4.demote_f64x2_zero
    }
    // Non-zero lanes (of four i32, lanes 0 and 1 from VL, 2 and 3 from VS) where the double sum is a midpoint of two singles of its
    // binade: of its 29 bits below a single's last place, only the top one set. Its use only matters where the sum rounds to a normal single.
    fn mid(&mut self) {
        self.get(VL);
        self.get(VS);
        self.shuffle([0, 1, 2, 3, 8, 9, 10, 11, 16, 17, 18, 19, 24, 25, 26, 27]);
        self.i32c(3);
        self.simd(0xab); // i32x4.shl
        self.splat32(0x8000_0000);
        self.simd(0x37); // i32x4.eq
    }
    // Non-zero lanes where the single VR is certainly a normal result, the complement of outside: r << 1 above 2^24 and below 0xff00_0000,
    // constants that a vector move of one byte encodes on common hosts.
    fn inside(&mut self) {
        self.get(VR);
        self.i32c(1);
        self.simd(0xab);
        self.tee(VM);
        self.splat32(0x0100_0000);
        self.simd(0x3c); // i32x4.gt_u
        self.get(VM);
        self.splat32(0xff00_0000);
        self.simd(0x3a); // i32x4.lt_u
        self.simd(0x4e);
    }
}

// A vector form of single-precision arithmetic that vfp compiles: FMLA, FMLS, FMUL (op 0 to 2) by vector or by element, FADD and
// FSUB (3, 4) by vector.
#[derive(Clone, Copy)]
pub(super) struct Vf {
    op: u8,
    q: bool,
    elem: Option<u8>,
}
pub(super) fn vfp_form(x: &Insn) -> Option<Vf> {
    use classes::vec_fp_arith as va;
    let (q, single) = (x.c != 0, x.b == 0);
    let (op, elem) = match x.op {
        Op::VFPARITH if single && (x.a == va::FMLA || x.a == va::FMLS) && matches!(x.imm2, va::ELEM | va::SCALAR_ELEM | va::VECTOR) => {
            ((x.a == va::FMLS) as u8, (x.imm2 != va::VECTOR).then_some(x.imm as u8 & 3))
        }
        Op::VFPARITH if single && matches!(x.a, va::FRECPS | va::FRSQRTS) => (1, None),
        Op::VFMLA if single => (0, None),
        Op::VFMUL if single => (2, None),
        Op::VFMULE if single => (2, Some(x.imm as u8 & 3)),
        Op::VFADD if single => (3, None),
        Op::VFSUB if single => (4, None),
        _ => return None,
    };
    Some(Vf { op, q, elem })
}

#[derive(Default)]
pub(super) struct Rows {
    next: Option<usize>,
    sources: [Option<u8>; 4],
}

impl Rows {
    pub(super) fn emit(&mut self, e: &mut E, first: &Insn, page: crate::engine::Page<'_, Insn>, k: usize, entry: impl Fn(usize) -> bool) -> usize {
        use classes::vec_fp_arith as va;
        if first.a != va::FMLA || first.imm2 != va::ELEM || first.b != 0 || first.c == 0 {
            return 0;
        }
        let mut xs = [first; 4];
        let mut written = 1u32 << first.rd;
        let mut n = 1;
        for slot in xs.iter_mut().skip(1) {
            if k + n >= PAGE_WORDS || entry(k + n) {
                break;
            }
            let Some(x) = page.load(k + n).insn() else { break };
            if x.op != first.op
                || x.a != first.a
                || x.imm2 != first.imm2
                || x.b != first.b
                || x.c != first.c
                || x.rm != first.rm
                || x.imm != first.imm
                || written & ((1 << x.rd) | (1 << x.rn) | (1 << x.rm)) != 0
            {
                break;
            }
            written |= 1 << x.rd;
            *slot = x;
            n += 1;
        }
        if n < 2 {
            return 0;
        }
        let Some(row) = xs.get(..n) else { return 0 };
        let relaxed = relaxed_madd();
        let previous = if self.next == Some(k) && !entry(k) { self.sources } else { [None; 4] };
        self.sources = [None; 4];
        self.next = Some(k + n);
        if !relaxed {
            for (j, ((x, tag), old)) in row.iter().zip(&mut self.sources).zip(previous).enumerate() {
                if old != Some(x.rn) {
                    for h in 0..2 {
                        e.row_half(x.rn, h);
                        e.set(VL + 4 + 2 * j as u32 + h);
                    }
                }
                *tag = (written & (1 << x.rn) == 0).then_some(x.rn);
            }
        }
        if !e.g_ok {
            e.guard();
            e.g_ok = true;
        }
        e.block(0x02);
        e.block(0x02);
        e.get(G);
        e.op(0x45);
        e.byte(0x0d);
        e.u(0);
        e.get(ST);
        e.vmem(0x09, V_OFF + 16 * first.rm as u32 + 4 * (first.imm as u32 & 3)); // v128.load32_splat
        e.set(VY);
        e.get(Z);
        e.block(0x04);
        let magnitude = |e: &mut E| {
            e.i32c(1);
            e.simd(0xab);
            e.splat32(1);
            e.simd(0xb1);
        };
        e.get(VY);
        magnitude(e);
        for x in row {
            for r in [x.rn, x.rd] {
                e.vget(r);
                magnitude(e);
                e.simd(0xb7);
            }
        }
        e.splat32(0x00ff_ffff);
        e.simd(0x3a);
        e.simd(0x53);
        e.byte(0x0d);
        e.u(1);
        e.end();
        if !relaxed {
            e.get(VY);
            e.simd(0x5f);
            e.set(VY);
        }
        const LOW: u32 = 0x3811;
        const HIGH: u32 = 0x47ef;
        let results = [VL + 1, VL + 2, VL + 3, VR];
        for (j, (x, dst)) in row.iter().zip(results).enumerate() {
            if relaxed {
                e.vget(x.rn);
                e.get(VY);
                e.vget(x.rd);
                e.simd(0x105);
                e.tee(dst);
                e.outside();
            } else {
                for (h, sum) in [(0, VL), (1, VS)] {
                    e.get(VL + 4 + 2 * j as u32 + h);
                    e.get(VY);
                    e.simd(0xf2);
                    e.row_half(x.rd, h);
                    e.simd(0xf0);
                    e.tee(sum);
                    e.simd(0x5e);
                }
                e.shuffle([0, 1, 2, 3, 4, 5, 6, 7, 16, 17, 18, 19, 20, 21, 22, 23]);
                e.set(dst);
                e.get(VL);
                e.get(VS);
                e.shuffle([2, 3, 6, 7, 10, 11, 14, 15, 18, 19, 22, 23, 26, 27, 30, 31]);
                e.splat32(0x7fff_1fff);
                e.simd(0x4e);
                e.tee(VM);
                e.splat32((LOW << 16) | 0x1001);
                e.simd(0x91); // i16x8.sub
                e.get(VM);
                e.simd(0x97); // i16x8.min_u
            }
            if j != 0 {
                e.simd(if relaxed { 0xb9 } else { 0x99 }); // max_u
            }
        }
        if !relaxed {
            e.splat32(((HIGH - LOW) << 16) | 0x1000);
            e.simd(0x36); // i16x8.ge_u
        }
        e.simd(0x53);
        e.byte(0x0d);
        e.u(0);
        for (x, dst) in row.iter().zip(results) {
            if COUNT {
                e.count(ctx!(fp_inline));
            }
            e.get(ST);
            e.get(dst);
            e.vmem(0x0b, V_OFF + 16 * x.rd as u32);
        }
        e.byte(0x0c);
        e.u(1);
        e.end();
        for i in k..k + n {
            if COUNT {
                e.count(ctx!(fp_fallback));
            }
            e.helper(i as u32, e.base.wrapping_add(4 * i as u64));
        }
        e.rounding_guard();
        e.end();
        n
    }
}

// The form f of x inline, under the guard (G) and when every lane used has a result certainly normal (fp/float.rs, result_outside) and,
// with FPCR.FZ set (Z), normal operands, or, for FMLA and FMLS, normal or zero operands and a result certainly normal or an exact zero (fused_bad): the
// rounding is then the only event, its flag IXC is already set, and FPCR.FZ and FPCR.DN change nothing. Otherwise the helper runs it.
// WebAssembly fixes f32 and f64 addition, subtraction and multiplication, promotion and demotion to IEEE 754 rounding to nearest, ties to
// even; no NaN computed here is kept.
// With the feature wasm-relaxed-simd and an engine that the check of relaxed.rs found to fuse, FMLA and FMLS are f32x4.relaxed_madd and
// relaxed_nmadd of Vn, Vm and Vd, rounded once as the architecture rounds, under the conditions of FMUL, FADD and FSUB: every lane used has
// a result certainly normal and, with FZ set, normal operands, Vd included. An exact zero and a result at the edge of the normal range go to
// the helper.
fn vfp(e: &mut E, f: Vf, x: &Insn, i: u32, pc: u64) {
    use classes::vec_fp_arith as va;
    let scalar = if x.op == Op::VFMULE { x.a != 0 } else { x.op == Op::VFPARITH && matches!(x.imm2, va::SCALAR_ELEM | va::SCALAR) };
    let step = x.op == Op::VFPARITH && matches!(x.a, va::FRECPS | va::FRSQRTS);
    let halve = step && x.a == va::FRSQRTS;
    let low = (if scalar { u64::from(u32::MAX) } else { u64::MAX }, 0);
    e.block(0x02);
    e.block(0x02);
    if !e.g_ok {
        e.guard();
        e.g_ok = true;
    }
    e.get(G);
    e.op(0x45);
    e.byte(0x0d);
    e.u(0);
    let relaxed = f.op <= 1 && !step && relaxed_madd();
    e.vget(x.rn);
    if f.op == 1 && !relaxed {
        e.splat32(0x8000_0000);
        e.simd(0x51); // v128.xor: FMLS negates the lanes of Vn
    }
    e.set(VX);
    e.vget(x.rm);
    if let Some(k) = f.elem {
        e.tee(VY);
        e.get(VY);
        let mut l = [0u8; 16];
        for (j, b) in l.iter_mut().enumerate() {
            *b = 4 * k + (j as u8 & 3);
        }
        e.shuffle(l);
    }
    e.set(VY);
    let fused = f.op <= 1 && !relaxed;
    if relaxed {
        e.vget(x.rd);
        e.set(VC);
        e.get(VX);
        e.get(VY);
        e.get(VC);
        e.simd(if f.op == 0 { 0x105 } else { 0x106 }); // f32x4.relaxed_madd, f32x4.relaxed_nmadd
        if !f.q {
            e.vconst(low.0, low.1);
            e.simd(0x4e);
        }
    } else if fused {
        if step {
            e.splat32(if halve { 0x4040_0000 } else { 0x4000_0000 });
        } else {
            e.vget(x.rd);
        }
        e.set(VC);
        e.fma_half(false, f.elem.is_some(), halve);
        e.get(VS);
        e.set(VL);
        if f.q {
            e.fma_half(true, f.elem.is_some(), halve);
            e.shuffle([0, 1, 2, 3, 4, 5, 6, 7, 16, 17, 18, 19, 20, 21, 22, 23]);
        }
    } else {
        e.get(VX);
        e.get(VY);
        e.simd(match f.op {
            2 => 0xe6, // f32x4.mul
            3 => 0xe4, // f32x4.add
            _ => 0xe5, // f32x4.sub
        });
        if !f.q {
            e.vconst(low.0, low.1);
            e.simd(0x4e);
        }
    }
    if scalar && fused {
        e.vconst(low.0, 0);
        e.simd(0x4e);
    }
    e.set(VR);
    // With FPCR.FZ clear an operand that is not normal raises no flag here: a subnormal number is exact in a double and in the arithmetic
    // of singles, and an infinity or a NaN gives an infinity or a NaN, which is outside. So the operands are tested only when FZ is set or
    // a result is outside the normal range. One test of all lanes on the way that is taken: results inside the normal range and, for
    // FMLA and FMLS, sums not on a midpoint; the block it opens finds again which test failed.
    e.inside();
    if fused {
        e.mid();
        e.simd(0x4f);
    }
    if !f.q {
        e.vconst(!low.0, u64::MAX);
        e.simd(0x50);
    }
    e.simd(0xa3); // i32x4.all_true
    e.op(0x45);
    e.get(Z);
    e.op(0x72);
    e.block(0x04);
    if fused {
        e.fused_bad();
    } else {
        e.get(VX);
        e.not_normal();
        e.get(VY);
        e.not_normal();
        e.simd(0x50); // v128.or
        if relaxed {
            e.get(VC);
            e.not_normal();
            e.simd(0x50);
        }
        e.get(VR);
        e.outside();
        e.simd(0x50);
    }
    if !f.q {
        e.vconst(low.0, low.1);
        e.simd(0x4e);
    }
    e.simd(0x53);
    if COUNT {
        e.block(0x04);
        e.count(ctx!(fp_fallback));
        e.byte(0x0c);
        e.u(2);
        e.end();
    } else {
        e.byte(0x0d);
        e.u(1);
    }
    if fused {
        // A sum on a midpoint: the helper rounds the exact sum.
        e.mid();
        if !f.q {
            e.vconst(low.0, low.1);
            e.simd(0x4e);
        }
        e.simd(0x53);
        if COUNT {
            e.block(0x04);
            e.count(ctx!(fp_mid));
            e.byte(0x0c);
            e.u(2);
            e.end();
        } else {
            e.byte(0x0d);
            e.u(1);
        }
    }
    if COUNT && fused {
        e.count(ctx!(fp_zero));
    }
    e.end();
    e.get(ST);
    e.get(VR);
    e.vmem(0x0b, V_OFF + 16 * (x.rd as u32 & 31));
    if COUNT {
        e.count(ctx!(fp_inline));
    }
    e.byte(0x0c);
    e.u(1);
    e.end();
    e.arithmetic_helper(i, pc);
    e.end();
}

#[cfg(feature = "wasm-relaxed-simd")]
use super::relaxed::fused as relaxed_madd;
#[cfg(not(feature = "wasm-relaxed-simd"))]
fn relaxed_madd() -> bool {
    false
}

// The scalar operations on the bits of a single (i32) or of a double (i64).
struct Sc {
    d: bool,
}
impl Sc {
    fn load(&self, e: &mut E, n: u8) {
        e.get(ST);
        e.mem(if self.d { 0x29 } else { 0x28 }, V_OFF + 16 * (n as u32 & 31));
    }
    fn c(&self, e: &mut E, s: u64, d: u64) {
        if self.d {
            e.i64c(d as i64);
        } else {
            e.i32c(s as i64);
        }
    }
    fn op(&self, e: &mut E, s: u8, d: u8) {
        e.op(if self.d { d } else { s });
    }
    // Not 0 when the value on the stack is a subnormal number, an infinity or a NaN: ((u << 1) - m) ^ m, with m the lowest bit of the
    // exponent shifted left by one, is then above the value that a zero gives, and a normal number gives less.
    fn bad(&self, e: &mut E) {
        self.c(e, 1, 1);
        self.op(e, 0x74, 0x86);
        self.c(e, 1 << 24, 1 << 53);
        self.op(e, 0x6b, 0x7d);
        self.c(e, 1 << 24, 1 << 53);
        self.op(e, 0x73, 0x85);
        self.c(e, 0xfe00_0001, 0xffc0_0000_0000_0001);
        self.op(e, 0x4f, 0x5a); // ge_u
    }
    // 1 when the value on the stack is a zero of either sign
    fn zero(&self, e: &mut E) {
        self.c(e, 1, 1);
        self.op(e, 0x74, 0x86);
        self.op(e, 0x45, 0x50);
    }
}

// FCMP and FCMPE (fp.rs, fcmp): inline when neither operand is a subnormal number, an infinity or a NaN, so that no FP flag is raised
// (FPCR.FZ flushes only subnormal numbers). The order of two such numbers is that of WebAssembly's comparisons.
fn fcmp(e: &mut E, x: &Insn, i: u32, pc: u64) {
    let t = Sc { d: x.a != 0 };
    let zero = x.op == Op::FCMP && x.b != 0;
    e.block(0x02);
    e.block(0x02);
    t.load(e, x.rn);
    t.bad(e);
    if !zero {
        t.load(e, x.rm);
        t.bad(e);
        e.op(0x72);
    }
    e.byte(0x0d);
    e.u(0);
    let fl = |e: &mut E| {
        e.get(ST);
        e.mem(if t.d { 0x2b } else { 0x2a }, V_OFF + 16 * (x.rn as u32 & 31));
        if zero {
            if t.d {
                e.op(0x44);
                for _ in 0..8 {
                    e.byte(0);
                }
            } else {
                e.op(0x43);
                for _ in 0..4 {
                    e.byte(0);
                }
            }
        } else {
            e.get(ST);
            e.mem(if t.d { 0x2b } else { 0x2a }, V_OFF + 16 * (x.rm as u32 & 31));
        }
    };
    // N less, Z equal, C greater or equal, V 0
    fl(e);
    e.op(if t.d { 0x63 } else { 0x5d });
    e.i32c(31);
    e.op(0x74);
    fl(e);
    e.op(if t.d { 0x61 } else { 0x5b });
    e.i32c(30);
    e.op(0x74);
    e.op(0x72);
    fl(e);
    e.op(if t.d { 0x66 } else { 0x60 });
    e.i32c(29);
    e.op(0x74);
    e.op(0x72);
    e.set(F);
    e.put_flags();
    e.mask_fpsr();
    e.byte(0x0c);
    e.u(1);
    e.end();
    e.helper(i, pc);
    e.end();
}

// FMUL, FDIV, FADD and FSUB (scalar, fp.rs, farith) inline under the guard (G), with normal or zero operands (for FDIV a normal divisor)
// and a result that is normal or an exact zero: rounding is then the only event, its flag IXC already set. WebAssembly rounds the four
// operations to nearest, ties to even, and gives a zero result the sign IEEE 754 gives it, as the kernels do. A zero result is exact for
// FADD and FSUB (a sum that is not zero is at least the smallest subnormal number, and a sum below the normal range is exact), for FMUL
// when an operand is zero and for FDIV when the dividend is zero; any other result outside the normal range goes to the helper.
fn farith(e: &mut E, x: &Insn, i: u32, pc: u64) {
    let negate = x.op == Op::VFPARITH;
    let t = Sc { d: if negate { x.b != 0 } else { x.a != 0 } };
    let op = if negate { 0 } else { x.b & 3 };
    e.block(0x02);
    e.block(0x02);
    if !e.g_ok {
        e.guard();
        e.g_ok = true;
    }
    e.get(G);
    e.op(0x45);
    t.load(e, x.rn);
    t.bad(e);
    e.op(0x72);
    t.load(e, x.rm);
    t.bad(e);
    e.op(0x72);
    if op == 1 {
        t.load(e, x.rm);
        t.zero(e);
        e.op(0x72);
    }
    e.byte(0x0d);
    e.u(0);
    let f = |e: &mut E, n: u8| {
        e.get(ST);
        e.mem(if t.d { 0x2b } else { 0x2a }, V_OFF + 16 * (n as u32 & 31));
    };
    f(e, x.rn);
    f(e, x.rm);
    e.op([[0x94, 0x95, 0x92, 0x93], [0xa2, 0xa3, 0xa0, 0xa1]][t.d as usize][op as usize]);
    if t.d {
        e.op(0xbd); // i64.reinterpret_f64
    } else {
        e.op(0xbc); // i32.reinterpret_f32
        e.op(0xad);
    }
    e.set(R);
    // outside the normal range: (|r| - (the smallest normal + 1)) >= (infinity - (the smallest normal + 1)), unsigned
    let r = |e: &mut E| {
        e.get(R);
        if !t.d {
            e.op(0xa7);
        }
    };
    r(e);
    t.c(e, 0x7fff_ffff, 0x7fff_ffff_ffff_ffff);
    t.op(e, 0x71, 0x83);
    t.c(e, 0x0080_0001, 0x0010_0000_0000_0001);
    t.op(e, 0x6b, 0x7d);
    t.c(e, 0x7f80_0000 - 0x0080_0001, 0x7ff0_0000_0000_0000 - 0x0010_0000_0000_0001);
    t.op(e, 0x4f, 0x5a);
    r(e);
    t.zero(e);
    match op {
        0 => {
            t.load(e, x.rn);
            t.zero(e);
            t.load(e, x.rm);
            t.zero(e);
            e.op(0x72);
            e.op(0x71);
        }
        1 => {
            t.load(e, x.rn);
            t.zero(e);
            e.op(0x71);
        }
        _ => {}
    }
    e.op(0x45);
    e.op(0x71); // outside and not an exact zero
    e.byte(0x0d);
    e.u(0);
    let at = V_OFF + 16 * (x.rd as u32 & 31);
    e.get(ST);
    e.get(R);
    if negate {
        // FNMUL flips the rounded product's sign, including an exact zero.
        e.i64c(if t.d { i64::MIN } else { 1 << 31 });
        e.op(0x85);
    }
    e.mem(0x37, at);
    e.get(ST);
    e.i64c(0);
    e.mem(0x37, at + 8);
    e.byte(0x0c);
    e.u(1);
    e.end();
    e.arithmetic_helper(i, pc);
    e.end();
}

#[derive(Clone, Copy)]
enum Vector {
    Arithmetic(u32),
    Difference,
    Element,
    Pair,
    Sqrt,
    Ordered(u32),
    FromInt,
    ToInt,
}

pub(super) fn vector_form(x: &Insn) -> bool {
    vector(x).is_some() || half_form(x) || conversion(x) || (x.op == Op::VFPARITH && x.a == classes::vec_fp_arith::FNMUL)
}

fn half_form(x: &Insn) -> bool {
    use classes::half_vec_arith as h;
    match x.op {
        Op::HALF_SCALAR => x.b == classes::half_scalar::TWO && matches!(x.a, 2 | 3 | 8),
        Op::HALF_VEC_ARITH => (x.b == h::VECTOR && matches!(x.a, h::FADD | h::FSUB | h::FADDP)) || (x.b == h::PAIR && x.a == h::FADDP),
        _ => false,
    }
}

fn half_arithmetic(e: &mut E, x: &Insn, i: u32, pc: u64) {
    use classes::half_vec_arith as h;
    let pair = x.op == Op::HALF_VEC_ARITH && x.a == h::FADDP;
    let scalar = x.op == Op::HALF_SCALAR || x.b == h::PAIR;
    let mul = x.op == Op::HALF_SCALAR && x.a == 8;
    let q = x.c != 0;
    e.block(0x02);
    e.block(0x02);
    if !e.g_ok {
        e.guard();
        e.g_ok = true;
    }
    e.get(G);
    e.op(0x45);
    e.byte(0x0d);
    e.u(0);
    for (odd, reg, local) in [(0, x.rn, VX), (1, x.rm, VY)] {
        if scalar {
            e.get(ST);
            let (reg, offset) = if pair { (x.rn, 2 * odd) } else { (reg, 0) };
            e.vmem(8, V_OFF + 16 * u32::from(reg & 31) + offset); // load16_splat
        } else if pair {
            e.vget(x.rn);
            e.vget(x.rm);
            e.shuffle(super::int::permute_order(1, odd, 1, q));
        } else {
            e.vget(reg);
        }
        e.set(local);
    }
    let range = |e: &mut E, min: u32, end: u32| {
        e.splat32(min);
        e.simd(0xb1);
        e.splat32(end - min);
        e.simd(0x40); // i32x4.ge_u
        e.simd(0x53);
        e.byte(0x0d);
        e.u(0);
    };
    for high in 0..=u32::from(q) {
        for l in [VX, VY] {
            e.get(l);
            e.simd(0xa9 + high); // i32x4.extend_low/high_i16x8_u
            e.tee(VM);
            e.splat32(0x7fff);
            e.simd(0x4e);
            e.tee(VS);
            range(e, 0x0400, 0x7c00);
            e.get(VS);
            e.i32c(13);
            e.simd(0xab);
            e.splat32(0x3800_0000);
            e.simd(0xae);
            e.get(VM);
            e.splat32(0x8000);
            e.simd(0x4e);
            e.i32c(16);
            e.simd(0xab);
            e.simd(0x50);
        }
        e.simd(if mul {
            0xe6
        } else if matches!(x.a, 3 | h::FSUB) {
            0xe5
        } else {
            0xe4
        });
        e.tee(VR);
        e.simd(0xe0); // f32x4.abs
        e.tee(VS);
        range(e, 0x3880_0000, 0x477f_f000);

        e.get(VS);
        e.splat32(0x3800_0000 - 0xfff);
        e.simd(0xb1);
        e.get(VS);
        e.i32c(13);
        e.simd(0xad);
        e.splat32(1);
        e.simd(0x4e);
        e.simd(0xae);
        e.i32c(13);
        e.simd(0xad);
        e.get(VR);
        e.i32c(16);
        e.simd(0xad);
        e.splat32(0x8000);
        e.simd(0x4e);
        e.simd(0x50);
        if mul {
            e.splat32(0x8000);
            e.simd(0x51);
        }
        e.set(if high == 0 { VL } else { VM });
    }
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
        e.simd(0x4e);
    }
    e.store_vector(x.rd, true);
    e.byte(0x0c);
    e.u(1);
    e.end();
    e.arithmetic_helper(i, pc);
    e.end();
}

fn vector(x: &Insn) -> Option<Vector> {
    use classes::{fp_minmax as mm, vec_fp_arith as va, vec_fp_compare as cmp, vec_fp_convert as cv, vec_fp_unary as vu};
    Some(match x.op {
        Op::VFCMLT0 => Vector::Ordered(if x.b == 0 { 0x43 } else { 0x49 }),
        Op::VFPARITH if x.a == va::FABD => Vector::Difference,
        Op::VFMULE if x.b != 0 => Vector::Element,
        Op::VFPARITH if x.b != 0 && matches!(x.a, va::FMLA | va::FMLS) && matches!(x.imm2, va::ELEM | va::SCALAR_ELEM) => Vector::Element,
        Op::VFADD if x.b != 0 => Vector::Arithmetic(0xf0),
        Op::VFSUB if x.b != 0 => Vector::Arithmetic(0xf1),
        Op::VFMUL if x.b != 0 => Vector::Arithmetic(0xf2),
        Op::VFPARITH if x.a == va::FDIV => Vector::Arithmetic(if x.b == 0 { 0xe7 } else { 0xf3 }),
        Op::VFPARITH if x.a == va::FADDP => Vector::Pair,
        Op::VEC_FP_UNARY if x.a == vu::FSQRT => Vector::Sqrt,
        Op::FP_MINMAX if x.c == mm::VECTOR => Vector::Ordered((if x.a == 0 { 0xe8 } else { 0xf4 }) + u32::from(x.b & 1 == 0)),
        Op::VEC_FP_COMPARE => {
            let base = if x.b == 0 { 0x41 } else { 0x47 };
            Vector::Ordered(
                base + match x.a {
                    cmp::EQ => 0,
                    cmp::LT => 2,
                    cmp::GT => 3,
                    cmp::LE => 4,
                    cmp::GE => 5,
                    _ => return None,
                },
            )
        }
        Op::VEC_FP_CONVERT if x.imm == 2 && x.imm2 == 0 && x.c < 2 => match x.a {
            cv::FROM_INT => Vector::FromInt,
            cv::TO_INT if x.b == cv::RZ => Vector::ToInt,
            _ => return None,
        },
        _ => return None,
    })
}

// With FZ clear, an ordered comparison or min/max on non-NaNs raises no
// flags, including on subnormals. For arithmetic require G and a magnitude
// strictly between the smallest normal and infinity. This excludes tiny
// results rounded up to normal, division by zero, and every NaN. Converting
// i32 to f32 can only set IXC. The reverse requires an in-range operand.
fn simple_vector(e: &mut E, op: Vector, x: &Insn, i: u32, pc: u64) {
    let (d, q) = match op {
        Vector::FromInt | Vector::ToInt => (false, x.sf != 0),
        Vector::Ordered(_) if x.op == Op::FP_MINMAX => (x.a != 0, x.a != 0 || x.imm == 4),
        _ => (x.b != 0, x.c != 0),
    };
    use classes::vec_fp_arith as va;
    let scalar = match x.op {
        Op::VEC_FP_COMPARE => x.imm != 0,
        Op::VFMULE => x.a != 0,
        Op::VFPARITH => matches!(x.imm2, va::PAIR | va::SCALAR | va::SCALAR_ELEM),
        _ => false,
    };
    let mask = if scalar && !d { u32::MAX as u64 } else { u64::MAX };
    let check = |e: &mut E| {
        if !q {
            e.vconst(!mask, u64::MAX);
            e.simd(0x50);
        }
        e.simd(0xa3); // i32x4.all_true also checks both halves of each double mask
        e.op(0x45);
        e.byte(0x0d);
        e.u(0);
    };
    e.block(0x02);
    e.block(0x02);
    if !e.g_ok {
        e.guard();
        e.g_ok = true;
    }
    if !matches!(op, Vector::Ordered(_)) {
        e.get(G);
        e.op(0x45);
        e.byte(0x0d);
        e.u(0);
    }
    if !matches!(op, Vector::FromInt) {
        e.get(Z);
        e.byte(0x0d);
        e.u(0);
    }
    e.vget(x.rn);
    match op {
        Vector::Pair => {
            e.set(VX);
            e.vget(if scalar { x.rn } else { x.rm });
            e.set(VY);
            for odd in [0, 1] {
                e.get(VX);
                e.get(VY);
                e.shuffle(super::int::permute_order(1, odd, if d { 3 } else { 2 }, q || scalar));
            }
            e.simd(if d { 0xf0 } else { 0xe4 });
        }
        Vector::Ordered(code) => {
            e.set(VX);
            if x.op == Op::VFCMLT0 || (x.op == Op::VEC_FP_COMPARE && x.imm2 != 0) {
                e.vconst(0, 0);
            } else {
                e.vget(x.rm);
            }
            e.set(VY);
            for r in [VX, VY] {
                e.get(r);
                e.get(r);
                e.simd(if d { 0x47 } else { 0x41 });
            }
            e.simd(0x4e);
            check(e);
            e.get(VX);
            e.get(VY);
            e.simd(code);
            e.mask_fpsr();
        }
        Vector::Difference => {
            e.tee(VX);
            e.vget(x.rm);
            e.tee(VY);
            e.simd(if d { 0xf1 } else { 0xe5 });
            e.simd(if d { 0xec } else { 0xe0 });
        }
        Vector::Element => {
            e.set(VX);
            e.get(ST);
            e.vmem(10, V_OFF + 16 * u32::from(x.rm & 31) + 8 * (x.imm as u32 & 1));
            e.set(VY);
            e.get(VX);
            e.get(VY);
            e.simd(0xf2);
            if x.op == Op::VFPARITH {
                e.set(VR);
                for lane in 0..if scalar { 1 } else { 2 } {
                    for r in [VX, VY] {
                        e.get(r);
                        e.simd(0x1d);
                        e.byte(lane);
                        e.i64c((1 << 52) - 1);
                        e.op(0x83);
                        e.i64c(1 << 52);
                        e.op(0x84);
                        e.op(0x7a); // i64.ctz
                    }
                    e.op(0x7c);
                    e.i64c(53);
                    e.op(0x54);
                    e.byte(0x0d);
                    e.u(0);
                }
                for r in [VX, VY, VR] {
                    e.get(r);
                    e.simd(0xec);
                    e.splat64(0x0010_0000_0000_0000);
                    e.simd(0x4a);
                    check(e);
                }
                e.vget(x.rd);
                e.get(VR);
                e.simd(if x.a == va::FMLS { 0xf1 } else { 0xf0 });
            }
        }
        Vector::Arithmetic(code) => {
            e.vget(x.rm);
            e.simd(code);
        }
        Vector::Sqrt => e.simd(if d { 0xef } else { 0xe3 }),
        Vector::FromInt => e.simd(0xfa + u32::from(x.c)),
        Vector::ToInt => {
            e.tee(VX);
            if x.c == 0 {
                e.simd(0xe0);
                e.splat32(0x4f00_0000);
                e.simd(0x43);
            } else {
                e.splat32(0x4f80_0000);
                e.simd(0x3a);
            }
            check(e);
            e.get(VX);
            e.simd(0xf8 + u32::from(x.c));
        }
    }
    e.set(VR);
    if matches!(op, Vector::Arithmetic(_) | Vector::Pair | Vector::Sqrt | Vector::Element | Vector::Difference) {
        e.get(VR);
        if d {
            e.simd(0xec);
            e.tee(VX);
            e.splat64(0x0010_0000_0000_0000);
            e.simd(0x4a);
            e.get(VX);
            e.splat64(0x7ff0_0000_0000_0000);
            e.simd(0x49);
            e.simd(0x4e);
        } else {
            e.outside();
            e.simd(0x4d);
        }
        if matches!(op, Vector::Difference) {
            e.get(VR);
            e.vconst(0, 0);
            e.simd(if d { 0x47 } else { 0x41 });
            e.simd(0x50);
        }
        check(e);
    }
    e.get(ST);
    e.get(VR);
    if !q {
        e.vconst(mask, 0);
        e.simd(0x4e);
    }
    e.vmem(0x0b, V_OFF + 16 * u32::from(x.rd & 31));
    e.byte(0x0c);
    e.u(1);
    e.end();
    e.arithmetic_helper(i, pc);
    e.end();
}

fn conversion(x: &Insn) -> bool {
    use classes::vec_fp_convert as cv;
    match x.op {
        Op::FUN => matches!(x.b, 2 | 3),
        Op::SCVTF | Op::FCVTZ => x.imm == 0,
        Op::VEC_FP_CONVERT => {
            x.imm2 == 0 && (x.imm == 3 || (x.imm == 2 && x.c & 2 != 0)) && (x.a == cv::FROM_INT || (x.a == cv::TO_INT && x.b == cv::RZ))
        }
        _ => false,
    }
}

fn convert(e: &mut E, x: &Insn, i: u32, pc: u64) {
    let vec = x.op == Op::VEC_FP_CONVERT;
    let from = x.op == Op::SCVTF || (vec && x.a == classes::vec_fp_convert::FROM_INT);
    let widen = x.op == Op::FUN && x.b == 3;
    let d = if vec { x.imm == 3 } else { x.a != 0 };
    let wide = if vec { d } else { x.sf != 0 };
    let uns = if vec { x.c & 1 } else { x.b & 1 };
    let pair = vec && x.sf != 0;
    e.block(0x02);
    e.block(0x02);
    if widen || (from && d && !wide) {
        e.mask_fpsr();
    } else {
        if !e.g_ok {
            e.guard();
            e.g_ok = true;
        }
        e.get(G);
        e.op(0x45);
        e.byte(0x0d);
        e.u(0);
        if !from {
            e.get(Z);
            e.byte(0x0d);
            e.u(0);
        }
    }
    for (offset, local) in [(0, V), (8, W)] {
        if offset != 0 && !pair {
            break;
        }
        let src = V_OFF + 16 * u32::from(x.rn & 31) + offset;
        if x.op == Op::FUN {
            if widen {
                let sc = Sc { d: false };
                sc.load(e, x.rn);
                sc.bad(e);
                e.byte(0x0d);
                e.u(0);
                e.get(ST);
                e.mem(0x2a, src);
                e.op(0xbb);
                e.op(0xbd);
            } else {
                e.get(ST);
                e.mem(0x2b, src);
                e.op(0xb6);
                e.op(0xbc);
                e.tee(F);
                e.i32c(0x7fff_ffff);
                e.op(0x71);
                e.i32c(0x0080_0001);
                e.op(0x6b);
                e.i32c(0x7f80_0000 - 0x0080_0001);
                e.op(0x4f);
                e.byte(0x0d);
                e.u(0);
                e.get(F);
                e.op(0xad);
            }
        } else if from {
            if vec {
                e.get(ST);
                e.mem(if wide { 0x29 } else { 0x28 }, src);
            } else {
                e.xz(x.rn);
                if !wide {
                    e.op(0xa7);
                }
            }
            e.op(if d { 0xb7 } else { 0xb2 } + 2 * u8::from(wide) + uns);
            e.op(if d { 0xbd } else { 0xbc });
            if !d {
                e.op(0xad);
            }
        } else {
            // Below 2^bits (2^(bits-1) in magnitude for signed), truncation
            // cannot trap or raise IOC. Unsigned bit order also rejects negatives.
            let bits = if wide { 64 } else { 32 } - u64::from(uns == 0);
            let sc = Sc { d };
            e.get(ST);
            e.mem(if d { 0x29 } else { 0x28 }, src);
            if uns == 0 {
                sc.c(e, 0x7fff_ffff, 0x7fff_ffff_ffff_ffff);
                sc.op(e, 0x71, 0x83);
            }
            sc.c(e, (127 + bits) << 23, (1023 + bits) << 52);
            sc.op(e, 0x4f, 0x5a);
            e.byte(0x0d);
            e.u(0);
            e.get(ST);
            e.mem(if d { 0x2b } else { 0x2a }, src);
            e.op(if wide { 0xae } else { 0xa8 } + 2 * u8::from(d) + uns);
            if !wide {
                e.op(0xad);
            }
        }
        e.set(local);
    }
    if x.op == Op::FCVTZ {
        e.put_xz(x.rd, V);
    } else {
        e.get(ST);
        e.get(V);
        e.store_scalar(x.rd);
        if pair {
            e.get(ST);
            e.get(W);
            e.mem(0x37, V_OFF + 16 * u32::from(x.rd & 31) + 8);
        }
    }
    e.byte(0x0c);
    e.u(1);
    e.end();
    e.arithmetic_helper(i, pc);
    e.end();
}

// One instruction of this kind. False: not compiled here.
pub(super) fn insn(e: &mut E, x: &Insn, i: u32, pc: u64) -> bool {
    match x.op {
        Op::FCCMP => {
            e.cond(x.b, None);
            e.block(0x04);
            fcmp(e, x, i, pc);
            e.byte(0x05);
            e.i32c((u32::from(x.c) << 28) as i64);
            e.set(F);
            e.put_flags();
            e.end();
        }
        _ if half_form(x) => half_arithmetic(e, x, i, pc),
        _ if conversion(x) => convert(e, x, i, pc),
        Op::FCMP => fcmp(e, x, i, pc),
        Op::VFPARITH if x.a == classes::vec_fp_arith::FNMUL => farith(e, x, i, pc),
        Op::FARITH => farith(e, x, i, pc),
        _ => match vfp_form(x) {
            Some(f) => vfp(e, f, x, i, pc),
            None => match vector(x) {
                Some(op) => simple_vector(e, op, x, i, pc),
                None => return false,
            },
        },
    }
    true
}
