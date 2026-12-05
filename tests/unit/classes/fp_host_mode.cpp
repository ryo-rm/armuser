// The result of a floating-point instruction does not depend on the floating-point mode of the thread that runs the core: the same words give the same registers and flags with
// the host in round-toward-zero and flush-to-zero mode as in its default mode, and those are the values the Arm architecture defines (round to nearest even, subnormals kept).
// Only the native presets can set a host mode. Every operand is a bit pattern: nothing in this file computes with a host float.
#if !defined(__EMSCRIPTEN__) && (defined(__aarch64__) || defined(__x86_64__))
#include <string.h>
#include "../core_fixture.h"
#if defined(__aarch64__)
static uint64_t host_mode_hostile() {
  uint64_t old;
  __asm__ volatile("mrs %0, fpcr" : "=r"(old));
  const uint64_t hostile = old | 3ull << 22 | 1ull << 24 | 1ull << 25;   // RMode = round toward zero, FZ, DN
  __asm__ volatile("msr fpcr, %0" : : "r"(hostile));
  return old;
}
static void host_mode_restore(uint64_t old) { __asm__ volatile("msr fpcr, %0" : : "r"(old)); }
#else
#include <xmmintrin.h>
static uint64_t host_mode_hostile() {
  const unsigned old = _mm_getcsr();
  _mm_setcsr(old | 3u << 13 | 1u << 15 | 1u << 6);   // round toward zero, flush to zero, denormals are zero
  return old;
}
static void host_mode_restore(uint64_t old) { _mm_setcsr((unsigned) old); }
#endif

static const uint32_t kIXC = 16;

struct Out { uint64_t lo, hi, x1, fpsr; };
// One instruction with v0 = (a, a2), v1 = (b, b2), v7 = (c, 0) and x0 = x, run once in the default host mode and once in the hostile one; the registers must agree.
static Out run_both(uint32_t word, int dest, uint64_t a, uint64_t a2, uint64_t b, uint64_t b2, uint64_t c, uint64_t x) {
  Out out[2];
  for (int hostile = 0; hostile < 2; hostile++) {
    Fx f; fx_new(&f);
    put(&f, kBase, word);
    memcpy(f.st->v[0], &a, 8); memcpy(f.st->v[0] + 8, &a2, 8);
    memcpy(f.st->v[1], &b, 8); memcpy(f.st->v[1] + 8, &b2, 8);
    memcpy(f.st->v[7], &c, 8);
    memcpy(f.st->v[16], &c, 8); memcpy(f.st->v[16] + 8, &c, 8);   // the accumulator of FMLA
    f.st->x[0] = x;
    const uint64_t old = hostile ? host_mode_hostile() : 0;
    run_words(&f, 1);
    if (hostile) host_mode_restore(old);
    out[hostile] = {vlo(&f, dest), vhi(&f, dest), f.st->x[1], f.st->fpsr};
    fx_free(&f);
  }
  CHECK_EQ(out[1].lo, out[0].lo);
  CHECK_EQ(out[1].hi, out[0].hi);
  CHECK_EQ(out[1].x1, out[0].x1);
  CHECK_EQ(out[1].fpsr, out[0].fpsr);
  return out[0];
}

// double: 1.0, 2^-54, 5.0, 3.0, 2.0, 2^-1022, 0.5, 1 + 2^-52, 2^-60, 1 + 2^-30
static const uint64_t D1 = 0x3ff0000000000000, D2M54 = 0x3c90000000000000, D5 = 0x4014000000000000, D3 = 0x4008000000000000, D2 = 0x4000000000000000;
static const uint64_t DMINNORM = 0x0010000000000000, DHALF = 0x3fe0000000000000, D1P52 = 0x3ff0000000000001, D2M60 = 0x3c30000000000000, D1P30 = 0x3ff0000000400000;
// single: 1.0 and 2^-25
static const uint64_t S1 = 0x3f800000, S2M25 = 0x33000000;

TEST_CASE("test_host_rounding_and_flush_modes_do_not_change_scalar_double_results") {
  Out r = run_both(0x1e612802, 2, D1, 0, D2M54, 0, 0, 0);          // fadd d2, d0, d1: 1 + 2^-54 is 1 when rounded to nearest
  CHECK_EQ(r.lo, D1); CHECK_EQ(r.fpsr, kIXC);
  r = run_both(0x1e611802, 2, D5, 0, D3, 0, 0, 0);                  // fdiv d2, d0, d1: 5 / 3 rounds up
  CHECK_EQ(r.lo, 0x3ffaaaaaaaaaaaab); CHECK_EQ(r.fpsr, kIXC);
  r = run_both(0x1e610802, 2, DMINNORM, 0, DHALF, 0, 0, 0);         // fmul d2, d0, d1: the smallest normal number halved is an exact subnormal number
  CHECK_EQ(r.lo, 0x0008000000000000); CHECK_EQ(r.fpsr, 0);
  r = run_both(0x1e61c002, 2, D2, 0, 0, 0, 0, 0);                   // fsqrt d2, d0
  CHECK_EQ(r.lo, 0x3ff6a09e667f3bcd); CHECK_EQ(r.fpsr, kIXC);
  r = run_both(0x1f411c02, 2, D1P52, 0, D1, 0, D2M60, 0); // fmadd d2, d0, d1, d7: (1 + 2^-52) * 1 + 2^-60 is below half a unit in the last place
  CHECK_EQ(r.lo, D1P52); CHECK_EQ(r.fpsr, kIXC);
  r = run_both(0x1e624002, 2, D1P30, 0, 0, 0, 0, 0);                // fcvt s2, d0: 1 + 2^-30 is 1 when rounded to nearest
  CHECK_EQ(r.lo, S1); CHECK_EQ(r.fpsr, kIXC);
  r = run_both(0x9e620002, 2, 0, 0, 0, 0, 0, (1ull << 53) + 1);    // scvtf d2, x0: 2^53 + 1 ties to even
  CHECK_EQ(r.lo, 0x4340000000000000); CHECK_EQ(r.fpsr, kIXC);
  r = run_both(0x9e780001, 2, D5, 0, 0, 0, 0, 0);                   // fcvtzs x1, d0
  CHECK_EQ(r.x1, 5); CHECK_EQ(r.fpsr, 0);
}

TEST_CASE("test_host_rounding_and_flush_modes_do_not_change_scalar_single_results") {
  Out r = run_both(0x1e212802, 2, S1, 0, S2M25, 0, 0, 0);          // fadd s2, s0, s1: 1 + 2^-25 is 1 when rounded to nearest
  CHECK_EQ(r.lo, S1); CHECK_EQ(r.fpsr, kIXC);
  r = run_both(0x1e211802, 2, 0x3f800000, 0, 0x40400000, 0, 0, 0); // fdiv s2, s0, s1: 1 / 3 rounds up
  CHECK_EQ(r.lo, 0x3eaaaaab); CHECK_EQ(r.fpsr, kIXC);
  r = run_both(0x1e210802, 2, 0x00800000, 0, 0x3f000000, 0, 0, 0); // fmul s2, s0, s1: the smallest normal number halved
  CHECK_EQ(r.lo, 0x00400000); CHECK_EQ(r.fpsr, 0);
  r = run_both(0x1e21c002, 2, 0x40000000, 0, 0, 0, 0, 0);          // fsqrt s2, s0
  CHECK_EQ(r.lo, 0x3fb504f3); CHECK_EQ(r.fpsr, kIXC);
}

TEST_CASE("test_host_rounding_and_flush_modes_do_not_change_vector_results") {
  Out r = run_both(0x4e61d402, 2, D1, D1, D2M54, D2M54, 0, 0);     // fadd v2.2d, v0.2d, v1.2d
  CHECK_EQ(r.lo, D1); CHECK_EQ(r.hi, D1); CHECK_EQ(r.fpsr, kIXC);
  r = run_both(0x6e61fc02, 2, D5, D5, D3, D3, 0, 0);               // fdiv v2.2d, v0.2d, v1.2d
  CHECK_EQ(r.lo, 0x3ffaaaaaaaaaaaab); CHECK_EQ(r.hi, 0x3ffaaaaaaaaaaaab); CHECK_EQ(r.fpsr, kIXC);
  r = run_both(0x4e61cc10, 16, D1P52, D1P52, D1, D1, D2M60, 0);   // fmla v16.2d, v0.2d, v1.2d: v16 holds 2^-60
  CHECK_EQ(r.lo, D1P52); CHECK_EQ(r.hi, D1P52); CHECK_EQ(r.fpsr, kIXC);
  r = run_both(0x6e61dc02, 2, DMINNORM, DMINNORM, DHALF, DHALF, 0, 0); // fmul v2.2d, v0.2d, v1.2d
  CHECK_EQ(r.lo, 0x0008000000000000); CHECK_EQ(r.hi, 0x0008000000000000); CHECK_EQ(r.fpsr, 0);
}
#endif
