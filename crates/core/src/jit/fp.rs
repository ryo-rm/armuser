// Floating-point instruction forms: scalar compares and arithmetic, and the vector forms compiled under the guard. With the feature
// wasm-float only, the exception of fp/float.rs: the conditions below are those under which WebAssembly's result and the FPSR are the
// integer kernels' (packages/core/test/jit compares them with an interpreter built without the feature, and with wasm-relaxed-simd too).

use super::emit::{CTX, E, F, G, R, ST, VC, VL, VM, VR, VS, VX, VY, V_OFF, Z};
use super::stats::COUNT;
use super::JitCtx;
use crate::classes;
use crate::decode::{Insn, Op};
use crate::state::*;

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
    fn guard(&mut self) {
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
    // VX * VY + VC on lanes 0 and 1 (hi: 2 and 3), fused: the two singles in lanes 0 and 1 of a v128 on the stack, lanes 2 and 3 zero, and
    // VS the sum s in doubles. The product of two singles is exact in a double, so s is the exact sum x rounded once to a double, and the
    // single that s rounds to is the one x rounds to unless s is a midpoint of two singles (mid). Every such midpoint is a double; rounding
    // to nearest is monotonic and leaves a double as it is, so for x strictly between two neighbouring midpoints s lies between them too,
    // and it equals one of them only when x is that midpoint or the rounding to a double moved x onto it. IXC is not derived: the guard has it set.
    fn fma_half(&mut self, hi: bool, splat: bool) {
        const HIGH: [u8; 16] = [8, 9, 10, 11, 12, 13, 14, 15, 8, 9, 10, 11, 12, 13, 14, 15];
        let half = |e: &mut E, l: u32, same: bool| {
            e.get(l);
            if hi && !same {
                e.get(l);
                e.shuffle(HIGH);
            }
            e.simd(0x5f); // f64x2.promote_low_f32x4
        };
        half(self, VX, false);
        half(self, VY, splat);
        self.simd(0xf2); // f64x2.mul
        half(self, VC, false);
        self.simd(0xf0); // f64x2.add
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
        Op::VFPARITH if single && (x.a == va::FMLA || x.a == va::FMLS) && (x.imm2 == va::ELEM || x.imm2 == va::VECTOR) => {
            ((x.a == va::FMLS) as u8, (x.imm2 == va::ELEM).then_some(x.imm as u8 & 3))
        }
        Op::VFMLA if single => (0, None),
        Op::VFMUL if single => (2, None),
        Op::VFMULE if single && x.a == 0 => (2, Some(x.imm as u8 & 3)),
        Op::VFADD if single => (3, None),
        Op::VFSUB if single => (4, None),
        _ => return None,
    };
    Some(Vf { op, q, elem })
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
    let low: (u64, u64) = (u64::MAX, 0);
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
    let relaxed = f.op <= 1 && relaxed_madd();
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
        e.vget(x.rd);
        e.set(VC);
        e.fma_half(false, f.elem.is_some());
        e.get(VS);
        e.set(VL);
        if f.q {
            e.fma_half(true, f.elem.is_some());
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
        e.vconst(0, u64::MAX);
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
    // The helper runs the instruction through the kernels, which only add flags to the FPSR: G stays valid.
    e.helper(i, pc);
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
    let zero = x.b != 0;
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
    let t = Sc { d: x.a != 0 };
    let op = x.b & 3;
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
    e.mem(0x37, at);
    e.get(ST);
    e.i64c(0);
    e.mem(0x37, at + 8);
    e.byte(0x0c);
    e.u(1);
    e.end();
    e.helper(i, pc);
    e.end();
}

// One instruction of this kind. False: not compiled here.
pub(super) fn insn(e: &mut E, x: &Insn, i: u32, pc: u64) -> bool {
    match x.op {
        Op::FCMP => fcmp(e, x, i, pc),
        Op::FARITH => farith(e, x, i, pc),
        _ => match vfp_form(x) {
            Some(f) => vfp(e, f, x, i, pc),
            None => return false,
        },
    }
    true
}
