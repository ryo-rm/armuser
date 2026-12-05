// Half precision, scalar conversions to and from integers: FCVT{N,P,M,Z,A}{S,U} to a general register (integer and fixed-point), SCVTF and UCVTF from a
// general register, and FMOV between a half register and a general register.
#include <string.h>
#include "../core_fixture.h"

static const uint32_t kIOC = 1, kOFC = 4, kIXC = 16;
static const uint64_t kOne = 0x3c00, kHalf = 0x3800, kOneHalf = 0x3e00, kNeg = 0x8000, kInf = 0x7c00, kQnan = 0x7e00, kMax = 0x7bff;

// The word of a conversion between h and a general register with the given fields; Rn = 1, Rd = 0.
static uint32_t cvt(int sf, int rmode, int opcode) { return 0x1ee00020u | (uint32_t) sf << 31 | (uint32_t) 1 << 21 | (uint32_t) rmode << 19 | (uint32_t) opcode << 16; }
static uint32_t fix(int sf, int rmode, int opcode, int scale) { return 0x1ec00020u | (uint32_t) sf << 31 | (uint32_t) rmode << 19 | (uint32_t) opcode << 16 | (uint32_t) scale << 10; }

static uint64_t g_fpsr;
// h to x0: v1 holds the half below junk; x0 starts as junk.
static uint64_t to_int(uint32_t word, uint64_t h) {
  Fx f; fx_new(&f);
  put(&f, kBase, word);
  f.st->x[0] = 0xdeadbeefdeadbeefull;
  const uint64_t v = 0xabcdef0123450000ull | h;
  memcpy(f.st->v[1], &v, 8);
  memset(f.st->v[1] + 8, 0xff, 8);
  f.st->pc = kBase;
  run_words(&f, 1);
  g_fpsr = f.st->fpsr;
  const uint64_t r = f.st->x[0];
  fx_free(&f);
  return r;
}
// x1 to h0: v0 starts as ones.
static uint64_t from_int(uint32_t word, uint64_t x) {
  Fx f; fx_new(&f);
  put(&f, kBase, word);
  f.st->x[1] = x;
  memset(f.st->v[0], 0xff, 16);
  f.st->pc = kBase;
  run_words(&f, 1);
  g_fpsr = f.st->fpsr;
  CHECK_EQ(vhi(&f, 0), 0);
  const uint64_t r = vlo(&f, 0);
  fx_free(&f);
  return r;
}

TEST_CASE("test_half_to_integer_rounds_as_the_instruction_says") {
  // 1.5: nearest even 2, away 2, up 2, down 1, toward zero 1; -1.5 mirrors it; all inexact
  CHECK_EQ(to_int(cvt(0, 0, 0), kOneHalf), 2); CHECK_EQ(g_fpsr, kIXC);   // fcvtns
  CHECK_EQ(to_int(cvt(0, 0, 4), kOneHalf), 2);                            // fcvtas
  CHECK_EQ(to_int(cvt(0, 1, 0), kOneHalf), 2);                            // fcvtps
  CHECK_EQ(to_int(cvt(0, 2, 0), kOneHalf), 1);                            // fcvtms
  CHECK_EQ(to_int(cvt(0, 3, 0), kOneHalf), 1);                            // fcvtzs
  CHECK_EQ(to_int(cvt(0, 3, 0), kNeg | kOneHalf), 0xffffffffull); CHECK_EQ(g_fpsr, kIXC);  // a W result is zero-extended
  CHECK_EQ(to_int(cvt(1, 3, 0), kNeg | kOneHalf), ~0ull);
  // 0.5: a tie that goes to even or away
  CHECK_EQ(to_int(cvt(1, 0, 0), kHalf), 0); CHECK_EQ(to_int(cvt(1, 0, 4), kHalf), 1);
  CHECK_EQ(to_int(cvt(1, 0, 1), kOne), 1); CHECK_EQ(g_fpsr, 0);           // fcvtnu, exact
}

TEST_CASE("test_half_to_integer_saturates_and_flags_invalid") {
  CHECK_EQ(to_int(cvt(0, 3, 1), kNeg | kOne), 0); CHECK_EQ(g_fpsr, kIOC);  // fcvtzu of -1
  CHECK_EQ(to_int(cvt(0, 3, 0), kInf), 0x7fffffffull); CHECK_EQ(g_fpsr, kIOC);
  CHECK_EQ(to_int(cvt(1, 3, 0), kNeg | kInf), 0x8000000000000000ull); CHECK_EQ(g_fpsr, kIOC);
  CHECK_EQ(to_int(cvt(1, 3, 1), kInf), ~0ull); CHECK_EQ(g_fpsr, kIOC);
  CHECK_EQ(to_int(cvt(0, 3, 0), kQnan), 0); CHECK_EQ(g_fpsr, kIOC);
  CHECK_EQ(to_int(cvt(0, 3, 0), kMax), 65504); CHECK_EQ(g_fpsr, 0);
}

TEST_CASE("test_half_to_fixed_point_scales_by_the_fraction_bits") {
  CHECK_EQ(to_int(fix(0, 3, 0, 64 - 4), kOneHalf), 24); CHECK_EQ(g_fpsr, 0);     // fcvtzs w0, h1, #4
  CHECK_EQ(to_int(fix(1, 3, 1, 64 - 63), kOne), 1ull << 63); CHECK_EQ(g_fpsr, 0);  // fcvtzu x0, h1, #63
  CHECK_EQ(to_int(fix(1, 3, 0, 64 - 63), kOne), 0x7fffffffffffffffull); CHECK_EQ(g_fpsr, kIOC);
  CHECK_EQ(to_int(fix(0, 3, 0, 64 - 1), 0x0001), 0); CHECK_EQ(g_fpsr, kIXC);
}

TEST_CASE("test_integer_to_half_rounds_once") {
  CHECK_EQ(from_int(cvt(0, 0, 2), 1), kOne); CHECK_EQ(g_fpsr, 0);                  // scvtf h0, w1
  CHECK_EQ(from_int(cvt(0, 0, 2), 0xffffffffull), kNeg | kOne);                      // -1
  CHECK_EQ(from_int(cvt(0, 0, 3), 0xffffffffull), 0x7c00); CHECK_EQ(g_fpsr, kOFC | kIXC);  // ucvtf of 2^32-1 overflows
  CHECK_EQ(from_int(cvt(1, 0, 3), 2049), 0x6800); CHECK_EQ(g_fpsr, kIXC);           // 2049 ties to 2048
  CHECK_EQ(from_int(cvt(1, 0, 2), 0x8000000000000000ull), kNeg | kInf); CHECK_EQ(g_fpsr, kOFC | kIXC);
  CHECK_EQ(from_int(cvt(0, 0, 2), 65519), kMax); CHECK_EQ(g_fpsr, kIXC);
}

TEST_CASE("test_fixed_point_to_half_divides_by_a_power_of_two") {
  CHECK_EQ(from_int(fix(0, 0, 2, 64 - 1), 3), kOneHalf); CHECK_EQ(g_fpsr, 0);      // scvtf h0, w1, #1
  CHECK_EQ(from_int(fix(1, 0, 3, 0), 1ull << 63), kHalf); CHECK_EQ(g_fpsr, 0);
  CHECK_EQ(from_int(fix(0, 0, 2, 64 - 32), 0x80000000ull), kNeg | kHalf);
}

TEST_CASE("test_fixed_point_with_a_scale_below_32_is_undefined_for_a_word") {
  Fx f; fx_new(&f);
  put(&f, kBase, fix(0, 3, 0, 31));
  f.st->pc = kBase;
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_UNDEFINED);
  fx_free(&f);
}

TEST_CASE("test_fmov_moves_the_bits_between_a_half_and_a_general_register") {
  CHECK_EQ(to_int(cvt(0, 0, 6), kNeg | 0x1234), 0x9234ull); CHECK_EQ(g_fpsr, 0);   // fmov w0, h1: zero-extended, no 'junk'
  CHECK_EQ(to_int(cvt(1, 0, 6), 0x7c01), 0x7c01ull);
  CHECK_EQ(from_int(cvt(0, 0, 7), 0xffff0000ull | 0x7c01), 0x7c01); CHECK_EQ(g_fpsr, 0);  // fmov h0, w1: the low 16 bits
  CHECK_EQ(from_int(cvt(1, 0, 7), 0x1122334455669abcull), 0x9abc);
}
