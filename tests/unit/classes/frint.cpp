// FRINT family: round to an integral value (FRINTN, P, M, Z, A, I, X) and, with FEAT_FRINTTS, to a 32-bit or 64-bit integer range (FRINT32Z, 32X, 64Z, 64X).
// Scalar and vector forms. Every test starts from FPCR = 0 and FPSR = 0, with the operand in v1.
#include <math.h>
#include <string.h>
#include "../core_fixture.h"

enum { kIOC = 1, kIXC = 16 };
// Scalar opcodes (bits 20:15 of the floating-point data-processing 1 source class).
enum { kN = 8, kP = 9, kM = 10, kZ = 11, kA = 12, kX = 14, kI = 15, k32Z = 16, k32X = 17, k64Z = 18, k64X = 19 };

static uint64_t fr_d(double d) { uint64_t u; memcpy(&u, &d, 8); return u; }
static uint64_t fr_s(float x) { uint32_t u; memcpy(&u, &x, 4); return u; }

static uint32_t scalar_word(int ty, int op) { return 0x1e204020u | (uint32_t) ty << 22 | (uint32_t) op << 15; }  // frint* d0/s0, d1/s1

// Runs one scalar instruction on lane 0 of v1; returns v0 lane 0 and leaves the FPSR in *fpsr. The upper half of v0 starts non-zero to show it is cleared.
static uint64_t scalar(int ty, int op, uint64_t in, uint32_t *fpsr) {
  Fx f; fx_new(&f);
  put(&f, kBase, scalar_word(ty, op));

  const uint64_t v1[2] = {in, 0x1111};
  memcpy(f.st->v[1], v1, 16);
  const uint64_t v0[2] = {~0ULL, ~0ULL};
  memcpy(f.st->v[0], v0, 16);
  run_words(&f, 1);
  *fpsr = f.st->fpsr;
  const uint64_t r = vlo(&f, 0);
  CHECK_EQ(vhi(&f, 0), 0);
  fx_free(&f);
  return r;
}

#define SCALAR_D(op, in, want, wantfl) do { uint32_t fl_; CHECK_EQ(scalar(1, op, fr_d(in), &fl_), fr_d(want)); CHECK_EQ(fl_, wantfl); } while (0)
#define SCALAR_S(op, in, want, wantfl) do { uint32_t fl_; CHECK_EQ(scalar(0, op, fr_s(in), &fl_), fr_s(want)); CHECK_EQ(fl_, wantfl); } while (0)

TEST_CASE("test_frintn_rounds_ties_to_even_and_is_never_inexact") {
  SCALAR_D(kN, 2.5, 2.0, 0);
  SCALAR_D(kN, 3.5, 4.0, 0);
  SCALAR_D(kN, -2.5, -2.0, 0);
  SCALAR_D(kN, 0.5, 0.0, 0);
  SCALAR_D(kN, 1.5, 2.0, 0);
  SCALAR_D(kN, 0.75, 1.0, 0);
  SCALAR_D(kN, 0.25, 0.0, 0);
  SCALAR_S(kN, 2.5f, 2.0f, 0);
  SCALAR_S(kN, -0.5f, -0.0f, 0);
  SCALAR_S(kN, 8388609.0f, 8388609.0f, 0);
}

TEST_CASE("test_frinta_rounds_ties_away_from_zero") {
  SCALAR_D(kA, 2.5, 3.0, 0);
  SCALAR_D(kA, -2.5, -3.0, 0);
  SCALAR_D(kA, 0.5, 1.0, 0);
  SCALAR_D(kA, -0.49, -0.0, 0);
  SCALAR_S(kA, 1.5f, 2.0f, 0);
}

TEST_CASE("test_frintp_frintm_and_frintz_round_in_their_direction") {
  SCALAR_D(kP, 1.2, 2.0, 0);
  SCALAR_D(kP, -1.2, -1.0, 0);
  SCALAR_D(kP, -0.2, -0.0, 0);
  SCALAR_D(kP, 0.2, 1.0, 0);
  SCALAR_D(kM, 1.8, 1.0, 0);
  SCALAR_D(kM, -1.2, -2.0, 0);
  SCALAR_D(kM, -0.2, -1.0, 0);
  SCALAR_D(kZ, 1.8, 1.0, 0);
  SCALAR_D(kZ, -1.8, -1.0, 0);
  SCALAR_D(kZ, -0.3, -0.0, 0);
  SCALAR_S(kP, 1.2f, 2.0f, 0);
  SCALAR_S(kM, -1.2f, -2.0f, 0);
  SCALAR_S(kZ, -1.8f, -1.0f, 0);
}

TEST_CASE("test_frinti_uses_the_current_rounding_mode_and_frintx_also_raises_inexact") {
  SCALAR_D(kI, 2.5, 2.0, 0);
  SCALAR_D(kI, 1.5, 2.0, 0);
  SCALAR_D(kX, 2.5, 2.0, kIXC);
  SCALAR_D(kX, 2.0, 2.0, 0);
  SCALAR_D(kX, 0.1, 0.0, kIXC);
  SCALAR_S(kX, 1.5f, 2.0f, kIXC);
  SCALAR_S(kX, -3.0f, -3.0f, 0);
}

TEST_CASE("test_infinities_and_integers_pass_through_and_nans_follow_the_default_rules") {
  SCALAR_D(kN, INFINITY, INFINITY, 0);
  SCALAR_D(kM, -INFINITY, -INFINITY, 0);
  SCALAR_D(kZ, 4503599627370497.0, 4503599627370497.0, 0);
  uint32_t fl;
  CHECK_EQ(scalar(1, kN, 0x7ff8000000000123, &fl), 0x7ff8000000000123);  // a quiet NaN keeps its payload
  CHECK_EQ(fl, 0);
  CHECK_EQ(scalar(1, kZ, 0x7ff0000000000123, &fl), 0x7ff8000000000123);  // a signalling NaN is quietened
  CHECK_EQ(fl, kIOC);
  CHECK_EQ(scalar(0, kA, 0x7f800123, &fl), 0x7fc00123);
  CHECK_EQ(fl, kIOC);
}

TEST_CASE("test_frint32_and_frint64_round_into_the_integer_range_or_return_the_minimum") {
  SCALAR_D(k32Z, 2.9, 2.0, kIXC);
  SCALAR_D(k32Z, -2.9, -2.0, kIXC);
  SCALAR_D(k32X, 2.5, 2.0, kIXC);
  SCALAR_D(k32X, 2147483647.0, 2147483647.0, 0);
  SCALAR_D(k32Z, 2147483648.0, -2147483648.0, kIOC);
  SCALAR_D(k32Z, -2147483648.0, -2147483648.0, 0);
  SCALAR_D(k32Z, -2147483648.5, -2147483648.0, kIXC);  // truncates into the range
  SCALAR_D(k32X, -2147483648.5, -2147483648.0, kIXC);
  SCALAR_D(k32X, 2147483647.5, -2147483648.0, kIOC);  // rounds to 2^31
  SCALAR_D(k32Z, 1e30, -2147483648.0, kIOC);
  SCALAR_D(k64Z, 9223372036854775807.0, -9223372036854775808.0, kIOC);  // the double 2^63
  SCALAR_D(k64Z, -9223372036854775808.0, -9223372036854775808.0, 0);
  SCALAR_D(k64X, 1.5, 2.0, kIXC);
  SCALAR_D(k64Z, 4611686018427387904.0, 4611686018427387904.0, 0);
  SCALAR_S(k32Z, 2147483648.0f, -2147483648.0f, kIOC);
  SCALAR_S(k32Z, 2147483520.0f, 2147483520.0f, 0);
  SCALAR_S(k64X, 9223372036854775808.0f, -9223372036854775808.0f, kIOC);
  SCALAR_S(k64Z, 3.5f, 3.0f, kIXC);
}

TEST_CASE("test_frint32_and_frint64_of_nans_and_infinities_are_invalid") {
  uint32_t fl;
  CHECK_EQ(scalar(1, k32Z, fr_d(INFINITY), &fl), fr_d(-2147483648.0));
  CHECK_EQ(fl, kIOC);
  CHECK_EQ(scalar(1, k64X, 0x7ff8000000000000, &fl), fr_d(-9223372036854775808.0));
  CHECK_EQ(fl, kIOC);
  CHECK_EQ(scalar(0, k32X, 0x7fc00000, &fl), fr_s(-2147483648.0f));
  CHECK_EQ(fl, kIOC);
}

// Vector forms: frint* v0.<T>, v1.<T>. Bits: Q 30, U 29, a 23, sz 22, opcode 16:12.
static uint32_t vector_word(int q, int u, int a, int sz, int opc) {
  return 0x0e200820u | (uint32_t) q << 30 | (uint32_t) u << 29 | (uint32_t) a << 23 | (uint32_t) sz << 22 | (uint32_t) opc << 12;
}

static void vector(uint32_t word, uint64_t lo, uint64_t hi, uint64_t *rlo, uint64_t *rhi, uint32_t *fpsr) {
  Fx f; fx_new(&f);
  put(&f, kBase, word);
  const uint64_t v1[2] = {lo, hi};
  memcpy(f.st->v[1], v1, 16);
  const uint64_t v0[2] = {~0ULL, ~0ULL};
  memcpy(f.st->v[0], v0, 16);
  run_words(&f, 1);
  *fpsr = f.st->fpsr;
  *rlo = vlo(&f, 0);
  *rhi = vhi(&f, 0);
  fx_free(&f);
}

TEST_CASE("test_vector_frint_rounds_every_lane_and_accumulates_the_flags") {
  uint64_t lo, hi; uint32_t fl;
  vector(vector_word(1, 0, 0, 0, 0x18), fr_s(2.5f) | fr_s(-1.5f) << 32, fr_s(0.5f) | fr_s(3.5f) << 32, &lo, &hi, &fl);  // frintn v0.4s, v1.4s
  CHECK_EQ(lo, fr_s(2.0f) | fr_s(-2.0f) << 32);
  CHECK_EQ(hi, fr_s(0.0f) | fr_s(4.0f) << 32);
  CHECK_EQ(fl, 0);
  vector(vector_word(1, 0, 1, 1, 0x18), fr_d(1.2), fr_d(-1.2), &lo, &hi, &fl);  // frintp v0.2d, v1.2d
  CHECK_EQ(lo, fr_d(2.0));
  CHECK_EQ(hi, fr_d(-1.0));
  vector(vector_word(1, 0, 0, 1, 0x19), fr_d(1.8), fr_d(-1.8), &lo, &hi, &fl);  // frintm v0.2d, v1.2d
  CHECK_EQ(lo, fr_d(1.0));
  CHECK_EQ(hi, fr_d(-2.0));
  vector(vector_word(1, 0, 1, 1, 0x19), fr_d(1.8), fr_d(-1.8), &lo, &hi, &fl);  // frintz v0.2d, v1.2d
  CHECK_EQ(lo, fr_d(1.0));
  CHECK_EQ(hi, fr_d(-1.0));
  vector(vector_word(1, 1, 0, 1, 0x18), fr_d(2.5), fr_d(-2.5), &lo, &hi, &fl);  // frinta v0.2d, v1.2d
  CHECK_EQ(lo, fr_d(3.0));
  CHECK_EQ(hi, fr_d(-3.0));
  vector(vector_word(1, 1, 1, 1, 0x19), fr_d(2.5), fr_d(2.0), &lo, &hi, &fl);  // frinti v0.2d, v1.2d
  CHECK_EQ(lo, fr_d(2.0));
  CHECK_EQ(fl, 0);
  vector(vector_word(1, 1, 0, 1, 0x19), fr_d(2.5), fr_d(2.0), &lo, &hi, &fl);  // frintx v0.2d, v1.2d
  CHECK_EQ(lo, fr_d(2.0));
  CHECK_EQ(hi, fr_d(2.0));
  CHECK_EQ(fl, kIXC);
}

TEST_CASE("test_vector_frint_of_the_64_bit_half_clears_the_upper_half") {
  uint64_t lo, hi; uint32_t fl;
  vector(vector_word(0, 0, 0, 0, 0x18), fr_s(2.5f) | fr_s(-1.5f) << 32, fr_s(9.0f), &lo, &hi, &fl);  // frintn v0.2s, v1.2s
  CHECK_EQ(lo, fr_s(2.0f) | fr_s(-2.0f) << 32);
  CHECK_EQ(hi, 0);
}

TEST_CASE("test_vector_frint32_and_frint64_range_each_lane") {
  uint64_t lo, hi; uint32_t fl;
  vector(vector_word(1, 0, 0, 0, 0x1e), fr_s(2.9f) | fr_s(3e9f) << 32, fr_s(-2.9f) | fr_s(-3e9f) << 32, &lo, &hi, &fl);  // frint32z v0.4s, v1.4s
  CHECK_EQ(lo, fr_s(2.0f) | fr_s(-2147483648.0f) << 32);
  CHECK_EQ(hi, fr_s(-2.0f) | fr_s(-2147483648.0f) << 32);
  CHECK_EQ(fl, kIOC | kIXC);
  vector(vector_word(1, 1, 0, 1, 0x1f), fr_d(1.5), fr_d(1e30), &lo, &hi, &fl);  // frint64x v0.2d, v1.2d
  CHECK_EQ(lo, fr_d(2.0));
  CHECK_EQ(hi, fr_d(-9223372036854775808.0));
  CHECK_EQ(fl, kIOC | kIXC);
  vector(vector_word(1, 1, 0, 0, 0x1e), fr_s(1.5f) | fr_s(2.0f) << 32, 0, &lo, &hi, &fl);  // frint32x v0.4s, v1.4s
  CHECK_EQ(lo, fr_s(2.0f) | fr_s(2.0f) << 32);
  CHECK_EQ(fl, kIXC);
  vector(vector_word(1, 0, 0, 1, 0x1f), fr_d(-7.9), fr_d(7.9), &lo, &hi, &fl);  // frint64z v0.2d, v1.2d
  CHECK_EQ(lo, fr_d(-7.0));
  CHECK_EQ(hi, fr_d(7.0));
}

TEST_CASE("test_vector_frint_of_one_double_in_a_64_bit_register_is_unallocated") {
  Fx f; fx_new(&f);
  put(&f, kBase, vector_word(0, 0, 0, 1, 0x18));  // frintn with Q = 0 and sz = 1
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_UNDEFINED);
  fx_free(&f);
}

TEST_CASE("test_id_register_reports_frint32_and_frint64") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0xd5380620);  // mrs x0, ID_AA64ISAR1_EL1
  run_words(&f, 1);
  CHECK_EQ((f.st->x[0] >> 32) & 15, 1);  // FRINTTS = 1
  fx_free(&f);
}
