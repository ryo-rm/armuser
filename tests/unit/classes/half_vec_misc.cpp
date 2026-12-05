// Half precision, vector and scalar two-register instructions: FABS, FNEG, FSQRT, FRINT*, the integer conversions, SCVTF, UCVTF, compares with zero and the estimates.
#include "../core_fixture.h"

static const uint32_t kIOC = 1, kDZC = 2, kOFC = 4, kUFC = 8, kIXC = 16;
static const uint64_t kJunk = 0xdeadbeefcafe0000;  // above a half in a scalar operand: an instruction must not read it

static uint64_t lanes(uint64_t a, uint64_t b, uint64_t c, uint64_t d) { return a | b << 16 | c << 32 | d << 48; }

// The word of a vector (Q, U, a) or scalar instruction with this opcode, v0 <- v1.
static uint32_t vec_word(uint32_t q, uint32_t u, uint32_t a, uint32_t opcode) { return 0x0e780800u | q << 30 | u << 29 | a << 23 | opcode << 12 | 1u << 5; }
static uint32_t sca_word(uint32_t u, uint32_t a, uint32_t opcode) { return 0x5e780800u | u << 29 | a << 23 | opcode << 12 | 1u << 5; }

// v1 = lo:hi, v0 starts as all ones to show what the instruction overwrites.
static void run_misc(Fx *f, uint32_t word, uint64_t lo, uint64_t hi) {
  put(f, kBase, word);
  memset(f->st->v[0], 0xff, 16);
  memcpy(f->st->v[1], &lo, 8);
  memcpy(f->st->v[1] + 8, &hi, 8);
  f->st->pc = kBase;
  f->st->fpsr = 0;
  run_words(f, 1);
}

TEST_CASE("test_half_fabs_and_fneg_move_the_sign_bit_and_raise_nothing") {
  Fx f; fx_new(&f);
  run_misc(&f, vec_word(1, 0, 1, 0x0f), lanes(0x8001, 0x3c00, 0xfc01, 0xbc00), lanes(0, 0x8000, 0x7e00, 0xfe00));  // fabs v0.8h, v1.8h
  CHECK_EQ(vlo(&f, 0), lanes(0x0001, 0x3c00, 0x7c01, 0x3c00)); CHECK_EQ(vhi(&f, 0), lanes(0, 0, 0x7e00, 0x7e00)); CHECK_EQ(f.st->fpsr, 0);
  run_misc(&f, vec_word(0, 1, 1, 0x0f), lanes(0x8001, 0x3c00, 0xfc01, 0xbc00), lanes(1, 2, 3, 4));  // fneg v0.4h, v1.4h
  CHECK_EQ(vlo(&f, 0), lanes(0x0001, 0xbc00, 0x7c01, 0x3c00)); CHECK_EQ(vhi(&f, 0), 0); CHECK_EQ(f.st->fpsr, 0);
  fx_free(&f);
}

TEST_CASE("test_half_compare_with_zero_gives_all_ones_or_zero_per_lane") {
  Fx f; fx_new(&f);
  const uint64_t in = lanes(0x0000, 0x8000, 0x3c00, 0xbc00);
  run_misc(&f, vec_word(0, 0, 1, 0x0d), in, 0);  // fcmeq v0.4h, v1.4h, #0
  CHECK_EQ(vlo(&f, 0), lanes(0xffff, 0xffff, 0, 0)); CHECK_EQ(f.st->fpsr, 0);
  run_misc(&f, vec_word(0, 1, 1, 0x0c), in, 0);  // fcmge
  CHECK_EQ(vlo(&f, 0), lanes(0xffff, 0xffff, 0xffff, 0));
  run_misc(&f, vec_word(0, 0, 1, 0x0c), in, 0);  // fcmgt
  CHECK_EQ(vlo(&f, 0), lanes(0, 0, 0xffff, 0));
  run_misc(&f, vec_word(0, 1, 1, 0x0d), in, 0);  // fcmle
  CHECK_EQ(vlo(&f, 0), lanes(0xffff, 0xffff, 0, 0xffff));
  run_misc(&f, vec_word(0, 0, 1, 0x0e), in, 0);  // fcmlt
  CHECK_EQ(vlo(&f, 0), lanes(0, 0, 0, 0xffff));
  fx_free(&f);
}

TEST_CASE("test_half_compare_with_zero_flags_a_quiet_nan_only_for_the_ordered_forms") {
  Fx f; fx_new(&f);
  run_misc(&f, vec_word(0, 0, 1, 0x0d), lanes(0x7e00, 0, 0, 0), 0);  // fcmeq: a quiet NaN is no exception
  CHECK_EQ(vlo(&f, 0), lanes(0, 0xffff, 0xffff, 0xffff)); CHECK_EQ(f.st->fpsr, 0);
  run_misc(&f, vec_word(0, 0, 1, 0x0d), lanes(0x7c01, 0, 0, 0), 0);  // fcmeq: a signalling NaN is
  CHECK_EQ(f.st->fpsr, kIOC);
  run_misc(&f, vec_word(0, 0, 1, 0x0c), lanes(0x7e00, 0, 0, 0), 0);  // fcmgt
  CHECK_EQ(vlo(&f, 0), 0); CHECK_EQ(f.st->fpsr, kIOC);
  run_misc(&f, vec_word(0, 0, 1, 0x0e), lanes(0x7e00, 0, 0, 0), 0);  // fcmlt
  CHECK_EQ(f.st->fpsr, kIOC);
  fx_free(&f);
}

TEST_CASE("test_half_fcvtz_truncates_and_saturates_to_sixteen_bits") {
  Fx f; fx_new(&f);
  run_misc(&f, vec_word(0, 0, 1, 0x1b), lanes(0x4248, 0xc248, 0x7bff, 0xfc00), 0);  // fcvtzs v0.4h: 3.14, -3.14, 65504, -inf
  CHECK_EQ(vlo(&f, 0), lanes(3, 0xfffd, 0x7fff, 0x8000)); CHECK_EQ(f.st->fpsr, kIOC | kIXC);
  run_misc(&f, vec_word(0, 1, 1, 0x1b), lanes(0x4248, 0xc248, 0x7bff, 0x7e00), 0);  // fcvtzu v0.4h: 3.14, -3.14, 65504, NaN
  CHECK_EQ(vlo(&f, 0), lanes(3, 0, 0xffe0, 0)); CHECK_EQ(f.st->fpsr, kIOC | kIXC);
  run_misc(&f, vec_word(0, 0, 1, 0x1b), lanes(0x4000, 0xc000, 0, 0), 0);  // exact values raise nothing
  CHECK_EQ(vlo(&f, 0), lanes(2, 0xfffe, 0, 0)); CHECK_EQ(f.st->fpsr, 0);
  fx_free(&f);
}

TEST_CASE("test_half_fcvt_rounding_modes_pick_the_neighbour") {
  Fx f; fx_new(&f);
  const uint64_t in = lanes(0x4100, 0xc100, 0x3800, 0xb800);  // 2.5, -2.5, 0.5, -0.5
  run_misc(&f, vec_word(0, 0, 0, 0x1a), in, 0);  // fcvtns
  CHECK_EQ(vlo(&f, 0), lanes(2, 0xfffe, 0, 0)); CHECK_EQ(f.st->fpsr, kIXC);
  run_misc(&f, vec_word(0, 0, 0, 0x1c), in, 0);  // fcvtas
  CHECK_EQ(vlo(&f, 0), lanes(3, 0xfffd, 1, 0xffff));
  run_misc(&f, vec_word(0, 0, 0, 0x1b), in, 0);  // fcvtms
  CHECK_EQ(vlo(&f, 0), lanes(2, 0xfffd, 0, 0xffff));
  run_misc(&f, vec_word(0, 0, 1, 0x1a), in, 0);  // fcvtps
  CHECK_EQ(vlo(&f, 0), lanes(3, 0xfffe, 1, 0));
  run_misc(&f, vec_word(0, 1, 1, 0x1a), in, 0);  // fcvtpu: a negative operand saturates to zero, inexact
  CHECK_EQ(vlo(&f, 0), lanes(3, 0, 1, 0)); CHECK_EQ(f.st->fpsr, kIOC | kIXC);
  fx_free(&f);
}

TEST_CASE("test_half_scvtf_and_ucvtf_round_a_sixteen_bit_integer_once") {
  Fx f; fx_new(&f);
  run_misc(&f, vec_word(0, 0, 0, 0x1d), lanes(1, 0xffff, 0x8000, 2049), 0);  // scvtf v0.4h: 1, -1, -32768, 2049
  CHECK_EQ(vlo(&f, 0), lanes(0x3c00, 0xbc00, 0xf800, 0x6800)); CHECK_EQ(f.st->fpsr, kIXC);
  run_misc(&f, vec_word(0, 1, 0, 0x1d), lanes(1, 0xffff, 0x8000, 0), 0);  // ucvtf: 65535 rounds up out of range
  CHECK_EQ(vlo(&f, 0), lanes(0x3c00, 0x7c00, 0x7800, 0)); CHECK_EQ(f.st->fpsr, kOFC | kIXC);
  fx_free(&f);
}

TEST_CASE("test_half_frint_family_rounds_to_an_integral_value") {
  Fx f; fx_new(&f);
  const uint64_t in = lanes(0x4100, 0xc100, 0x3800, 0xb800);  // 2.5, -2.5, 0.5, -0.5
  run_misc(&f, vec_word(0, 0, 0, 0x18), in, 0);  // frintn
  CHECK_EQ(vlo(&f, 0), lanes(0x4000, 0xc000, 0, 0x8000)); CHECK_EQ(f.st->fpsr, 0);
  run_misc(&f, vec_word(0, 1, 0, 0x18), in, 0);  // frinta
  CHECK_EQ(vlo(&f, 0), lanes(0x4200, 0xc200, 0x3c00, 0xbc00));
  run_misc(&f, vec_word(0, 0, 0, 0x19), in, 0);  // frintm
  CHECK_EQ(vlo(&f, 0), lanes(0x4000, 0xc200, 0, 0xbc00));
  run_misc(&f, vec_word(0, 0, 1, 0x18), in, 0);  // frintp
  CHECK_EQ(vlo(&f, 0), lanes(0x4200, 0xc000, 0x3c00, 0x8000));
  run_misc(&f, vec_word(0, 0, 1, 0x19), in, 0);  // frintz
  CHECK_EQ(vlo(&f, 0), lanes(0x4000, 0xc000, 0, 0x8000));
  run_misc(&f, vec_word(0, 1, 1, 0x19), in, 0);  // frinti: nearest even, no flag
  CHECK_EQ(vlo(&f, 0), lanes(0x4000, 0xc000, 0, 0x8000)); CHECK_EQ(f.st->fpsr, 0);
  run_misc(&f, vec_word(0, 1, 0, 0x19), in, 0);  // frintx: the same value, inexact
  CHECK_EQ(vlo(&f, 0), lanes(0x4000, 0xc000, 0, 0x8000)); CHECK_EQ(f.st->fpsr, kIXC);
  fx_free(&f);
}

TEST_CASE("test_half_fsqrt_rounds_once_and_a_negative_operand_gives_the_default_nan") {
  Fx f; fx_new(&f);
  run_misc(&f, vec_word(1, 1, 1, 0x1f), lanes(0x4400, 0x4000, 0, 0xbc00), lanes(0x7c00, 0x7c01, 0x8000, 0x0001));  // fsqrt v0.8h, v1.8h
  CHECK_EQ(vlo(&f, 0), lanes(0x4000, 0x3da8, 0, 0x7e00)); CHECK_EQ(vhi(&f, 0), lanes(0x7c00, 0x7e01, 0x8000, 0x0c00));
  CHECK_EQ(f.st->fpsr, kIOC | kIXC);
  fx_free(&f);
}

TEST_CASE("test_half_estimates_are_eight_bit_approximations") {
  Fx f; fx_new(&f);
  run_misc(&f, vec_word(0, 0, 1, 0x1d), lanes(0x3c00, 0, 0x8000, 0x7c00), 0);  // frecpe v0.4h: 1.0, 0, -0, inf
  CHECK_EQ(vlo(&f, 0), lanes(0x3bfc, 0x7c00, 0xfc00, 0)); CHECK_EQ(f.st->fpsr, kDZC);
  run_misc(&f, vec_word(0, 1, 1, 0x1d), lanes(0x4400, 0, 0xbc00, 0x7c00), 0);  // frsqrte v0.4h: 4.0, 0, -1.0, inf
  CHECK_EQ(vlo(&f, 0), lanes(0x37fc, 0x7c00, 0x7e00, 0)); CHECK_EQ(f.st->fpsr, kDZC | kIOC);
  fx_free(&f);
}

TEST_CASE("test_half_scalar_forms_write_one_lane_and_clear_the_rest") {
  Fx f; fx_new(&f);
  run_misc(&f, sca_word(0, 1, 0x1b), kJunk | 0x4248, 0xffffffffffffffff);  // fcvtzs h0, h1
  CHECK_EQ(vlo(&f, 0), 3); CHECK_EQ(vhi(&f, 0), 0); CHECK_EQ(f.st->fpsr, kIXC);
  run_misc(&f, sca_word(0, 0, 0x1d), kJunk | 0xffff, 0xffffffffffffffff);  // scvtf h0, h1: -1
  CHECK_EQ(vlo(&f, 0), 0xbc00); CHECK_EQ(vhi(&f, 0), 0);
  run_misc(&f, sca_word(0, 1, 0x0d), kJunk | 0x8000, 0xffffffffffffffff);  // fcmeq h0, h1, #0: -0
  CHECK_EQ(vlo(&f, 0), 0xffff); CHECK_EQ(vhi(&f, 0), 0);
  run_misc(&f, sca_word(0, 1, 0x1f), kJunk | 0x3c00, 0);  // frecpx h0, h1: 1.0
  CHECK_EQ(vlo(&f, 0), 0x4000); CHECK_EQ(vhi(&f, 0), 0);
  run_misc(&f, sca_word(0, 1, 0x1f), kJunk | 0x0000, 0);  // frecpx of zero: the largest finite exponent
  CHECK_EQ(vlo(&f, 0), 0x7800);
  run_misc(&f, sca_word(0, 1, 0x1d), kJunk | 0x3c00, 0);  // frecpe h0, h1
  CHECK_EQ(vlo(&f, 0), 0x3bfc);
  fx_free(&f);
}
