#![forbid(unsafe_code)]
use super::*;
use crate::fp::scalar::{Action, MultiplyAdd, Scalar};
use crate::jit::emit::{FPCR_OFF, FPSR_OFF, W};
use crate::jit::simd::vector_offset;
fn slow_if(e: &mut E) {
    e.byte(BR_IF);
    e.u(INNER);
}
fn exponent(e: &mut E, l: u32) {
    e.get(l);
    e.i64c(23);
    e.op(I64_SHR_U);
    e.i64c(255);
    e.op(I64_AND);
}
fn signed(e: &mut E, l: u32) {
    e.get(l);
    e.i64c(0x7f_ffff);
    e.op(I64_AND);
    e.i64c(0x80_0000);
    e.op(I64_OR);
    e.get(l);
    e.i64c(31);
    e.op(I64_SHR_U);
    e.tee(W);
    e.i64c(-1);
    e.op(I64_MUL);
    e.op(I64_XOR);
    e.get(W);
    e.op(I64_ADD);
}
fn inputs(e: &mut E, x: Scalar, kind: MultiplyAdd, ra: Reg) {
    e.get(ST);
    e.mem(I32_LOAD, FPCR_OFF);
    e.i32c(i64::from(FPCR_RMODE | FPCR_AHP));
    e.op(I32_AND);
    e.get(ST);
    e.mem(I32_LOAD, FPSR_OFF);
    e.i32c(i64::from(FPSR_IXC | !FPSR_BITS));
    e.op(I32_AND);
    e.i32c(i64::from(FPSR_IXC));
    e.op(I32_NE);
    e.op(I32_OR);
    slow_if(e);
    let (neg_n, neg_a) = crate::fp::madd_negations(kind.code());
    for (reg, local, negate) in [(x.rn, A, neg_n), (x.rm, B, false), (ra, R, neg_a)] {
        e.get(ST);
        e.mem(I64_LOAD32_U, vector_offset(reg));
        if negate {
            e.i64c(1 << 31);
            e.op(I64_XOR);
        }
        e.set(local);
        exponent(e, local);
        e.i64c(1);
        e.op(I64_SUB);
        e.i64c(254);
        e.op(I64_GE_U);
        slow_if(e);
    }
}
fn align(e: &mut E) {
    // V = En + Em (biased). Align the 24-bit addend by Ea - V + 127 + 23.
    // Shifts 0..=36 keep the magnitude below 2^61, even after addition.
    exponent(e, R);
    exponent(e, A);
    exponent(e, B);
    e.op(I64_ADD);
    e.tee(V);
    e.op(I64_SUB);
    e.i64c(150);
    e.op(I64_ADD);
    e.tee(W);
    e.i64c(36);
    e.op(I64_GT_U);
    slow_if(e);
    e.get(W);
    e.op(I32_WRAP_I64);
    e.set(F);
    signed(e, A);
    signed(e, B);
    e.op(I64_MUL);
    signed(e, R);
    e.get(F);
    e.op(I64_EXTEND_I32_U);
    e.op(I64_SHL);
    e.op(I64_ADD);
    e.tee(A);
    e.op(I64_EQZ);
    slow_if(e);
}
fn normalize(e: &mut E) {
    // W = sign mask, B = magnitude, R = leading zeros. The biased
    // exponent is V - 127 - 46 + 63 - R. Allow one carry from rounding.
    e.get(A);
    e.get(A);
    e.i64c(63);
    e.op(I64_SHR_S);
    e.tee(W);
    e.op(I64_XOR);
    e.get(W);
    e.op(I64_SUB);
    e.tee(B);
    e.op(I64_CLZ);
    e.set(R);
    e.get(V);
    e.i64c(111);
    e.op(I64_SUB);
    e.get(R);
    e.op(I64_SUB);
    e.tee(V);
    e.i64c(253);
    e.op(I64_GE_U);
    slow_if(e);
}
fn round(e: &mut E, rd: Reg) {
    // Normalize to bit 62. At least two low bits are zero, and adding
    // half a unit minus one plus the retained low bit rounds ties to even.
    e.get(B);
    e.get(R);
    e.i64c(1);
    e.op(I64_SUB);
    e.op(I64_SHL);
    e.set(B);
    e.get(ST);
    e.get(B);
    e.i64c((1 << 38) - 1);
    e.op(I64_ADD);
    e.get(B);
    e.i64c(39);
    e.op(I64_SHR_U);
    e.i64c(1);
    e.op(I64_AND);
    e.op(I64_ADD);
    e.i64c(39);
    e.op(I64_SHR_U);
    e.get(V);
    e.i64c(23);
    e.op(I64_SHL);
    e.op(I64_ADD);
    e.get(W);
    e.i64c(1 << 31);
    e.op(I64_AND);
    e.op(I64_OR);
    e.store_scalar(rd.number());
}
// For normal singles the exact product takes 48 bits. If the addend fits
// beside it in a signed word without losing any bits, round the sum once.
// Only IXC can be raised on this path, and it must already be set.
#[cfg(not(feature = "wasm-float"))]
pub(in crate::jit) fn fmadd(e: &mut E, x: Scalar, i: u32, pc: u64) -> bool {
    let Action::Fused(kind, ra) = x.action else { return false };
    e.block(BLOCK);
    e.block(BLOCK);
    inputs(e, x, kind, ra);
    align(e);
    normalize(e);
    round(e, x.rd);
    e.byte(BR);
    e.u(PARENT);
    e.end();
    e.helper(i, pc);
    e.end();
    true
}
