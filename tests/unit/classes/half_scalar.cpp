// Half precision, scalar: arithmetic, compares, conditional select, moves, rounding to an integral value and FCVT to and from single and double, with the FPSR flags.
#include "../core_fixture.h"

static const uint64_t kOne = 0x3c00, kTwo = 0x4000, kThree = 0x4200, kHalf = 0x3800, kMax = 0x7bff, kMinNormal = 0x0400, kMinSubnormal = 0x0001;
static const uint64_t kInf = 0x7c00, kQnan = 0x7e00, kSnan = 0x7c01, kNeg = 0x8000;
static const uint32_t kIOC = 1, kDZC = 2, kOFC = 4, kUFC = 8, kIXC = 16;
static const uint64_t kJunk = 0xdeadbeefcafe0000;  // above a half: an instruction must not read it

// One instruction at kBase with v1 = n, v2 = m and v3 = a in their low doublewords, and NZCV = Z. v0 starts as all ones to show what the instruction overwrites.
static void run_raw(Fx *f, uint32_t word, uint64_t n, uint64_t m, uint64_t a) {
  const uint64_t r[3] = {n, m, a};
  put(f, kBase, word);
  memset(f->st->v[0], 0xff, 16);
  for (int k = 0; k < 3; k++) { memset(f->st->v[k + 1], 0xee, 16); memcpy(f->st->v[k + 1], &r[k], 8); }
  f->st->pc = kBase;
  f->st->fpsr = 0;
  f->st->pstate = 4u << 28;
  run_words(f, 1);
}
// The same with half-precision operands, each below junk.
static void run1(Fx *f, uint32_t word, uint64_t n, uint64_t m, uint64_t a) { run_raw(f, word, kJunk | n, kJunk | m, kJunk | a); }
static uint32_t nzcv(Fx *f) { return f->st->pstate >> 28; }

TEST_CASE("test_half_add_writes_the_sum_and_clears_the_rest_of_the_register") {
  Fx f; fx_new(&f);
  run1(&f, 0x1ee22820, kOne, kTwo, 0);  // fadd h0, h1, h2
  CHECK_EQ(vlo(&f, 0), kThree); CHECK_EQ(vhi(&f, 0), 0); CHECK_EQ(f.st->fpsr, 0);
  run1(&f, 0x1ee23820, kOne, kTwo, 0);  // fsub h0, h1, h2
  CHECK_EQ(vlo(&f, 0), kNeg | kOne); CHECK_EQ(f.st->fpsr, 0);
  run1(&f, 0x1ee23820, kOne, kOne, 0);  // an exact difference of zero is +0
  CHECK_EQ(vlo(&f, 0), 0);
  fx_free(&f);
}

TEST_CASE("test_half_sum_that_needs_twelve_bits_rounds_to_even_and_is_inexact") {
  Fx f; fx_new(&f);
  run1(&f, 0x1ee22820, kOne, 0x1000, 0);  // 1 + 2^-11: a tie between 1 and 1 + 2^-10
  CHECK_EQ(vlo(&f, 0), kOne); CHECK_EQ(f.st->fpsr, kIXC);
  run1(&f, 0x1ee22820, kOne | 1, 0x1000, 0);  // (1 + 2^-10) + 2^-11: the tie goes up to the even neighbour
  CHECK_EQ(vlo(&f, 0), kOne | 2); CHECK_EQ(f.st->fpsr, kIXC);
  fx_free(&f);
}

TEST_CASE("test_half_overflow_and_underflow_raise_their_flags") {
  Fx f; fx_new(&f);
  run1(&f, 0x1ee22820, kMax, kMax, 0);  // fadd
  CHECK_EQ(vlo(&f, 0), kInf); CHECK_EQ(f.st->fpsr, kOFC | kIXC);
  run1(&f, 0x1ee20820, kMinNormal, kHalf, 0);  // fmul: 2^-15 is a subnormal, and exact
  CHECK_EQ(vlo(&f, 0), 0x0200); CHECK_EQ(f.st->fpsr, 0);
  run1(&f, 0x1ee20820, kMinSubnormal, kNeg | kHalf, 0);  // half of the smallest subnormal: a tie that goes to zero
  CHECK_EQ(vlo(&f, 0), kNeg); CHECK_EQ(f.st->fpsr, kUFC | kIXC);
  run1(&f, 0x1ee20820, kMinSubnormal | 2, kHalf, 0);  // 1.5 of the smallest subnormal: the tie goes up to the even 2
  CHECK_EQ(vlo(&f, 0), 2); CHECK_EQ(f.st->fpsr, kUFC | kIXC);
  fx_free(&f);
}

TEST_CASE("test_half_division_rounds_the_quotient_and_reports_a_zero_divisor") {
  Fx f; fx_new(&f);
  run1(&f, 0x1ee21820, kOne, kThree, 0);  // fdiv h0, h1, h2
  CHECK_EQ(vlo(&f, 0), 0x3555); CHECK_EQ(f.st->fpsr, kIXC);
  run1(&f, 0x1ee21820, kThree, kTwo, 0);
  CHECK_EQ(vlo(&f, 0), 0x3e00); CHECK_EQ(f.st->fpsr, 0);
  run1(&f, 0x1ee21820, kNeg | kOne, 0, 0);
  CHECK_EQ(vlo(&f, 0), kNeg | kInf); CHECK_EQ(f.st->fpsr, kDZC);
  run1(&f, 0x1ee21820, 0, 0, 0);
  CHECK_EQ(vlo(&f, 0), kQnan); CHECK_EQ(f.st->fpsr, kIOC);
  fx_free(&f);
}

TEST_CASE("test_half_square_root") {
  Fx f; fx_new(&f);
  run1(&f, 0x1ee1c020, 0x4400, 0, 0);  // fsqrt h0, h1: 4.0
  CHECK_EQ(vlo(&f, 0), kTwo); CHECK_EQ(vhi(&f, 0), 0); CHECK_EQ(f.st->fpsr, 0);
  run1(&f, 0x1ee1c020, kTwo, 0, 0);
  CHECK_EQ(vlo(&f, 0), 0x3da8); CHECK_EQ(f.st->fpsr, kIXC);
  run1(&f, 0x1ee1c020, kMinSubnormal, 0, 0);  // 2^-24: the root 2^-12 is exact
  CHECK_EQ(vlo(&f, 0), 0x0c00); CHECK_EQ(f.st->fpsr, 0);
  run1(&f, 0x1ee1c020, kNeg | kOne, 0, 0);
  CHECK_EQ(vlo(&f, 0), kQnan); CHECK_EQ(f.st->fpsr, kIOC);
  run1(&f, 0x1ee1c020, kNeg, 0, 0);
  CHECK_EQ(vlo(&f, 0), kNeg); CHECK_EQ(f.st->fpsr, 0);
  fx_free(&f);
}

TEST_CASE("test_half_nan_operands_are_quieted_and_a_signalling_one_wins") {
  Fx f; fx_new(&f);
  run1(&f, 0x1ee22820, kSnan, kOne, 0);  // fadd
  CHECK_EQ(vlo(&f, 0), kQnan | 1); CHECK_EQ(f.st->fpsr, kIOC);
  run1(&f, 0x1ee20820, kQnan | 5, kNeg | kSnan | 2, 0);  // fmul: the signalling NaN of the second operand
  CHECK_EQ(vlo(&f, 0), kNeg | kQnan | 3); CHECK_EQ(f.st->fpsr, kIOC);
  run1(&f, 0x1ee23820, kOne, kQnan | 5, 0);  // fsub keeps the sign of a NaN operand
  CHECK_EQ(vlo(&f, 0), kQnan | 5); CHECK_EQ(f.st->fpsr, 0);
  run1(&f, 0x1ee23820, kInf, kInf, 0);  // inf - inf
  CHECK_EQ(vlo(&f, 0), kQnan); CHECK_EQ(f.st->fpsr, kIOC);
  run1(&f, 0x1ee20820, kInf, kNeg, 0);  // inf * 0
  CHECK_EQ(vlo(&f, 0), kQnan); CHECK_EQ(f.st->fpsr, kIOC);
  fx_free(&f);
}

TEST_CASE("test_half_fnmul_negates_the_product_and_a_nan_result_too") {
  Fx f; fx_new(&f);
  run1(&f, 0x1ee28820, kOne, kTwo, 0);  // fnmul h0, h1, h2
  CHECK_EQ(vlo(&f, 0), kNeg | kTwo); CHECK_EQ(f.st->fpsr, 0);
  run1(&f, 0x1ee28820, kQnan | 5, kTwo, 0);
  CHECK_EQ(vlo(&f, 0), kNeg | kQnan | 5);
  fx_free(&f);
}

TEST_CASE("test_half_maximum_and_minimum") {
  Fx f; fx_new(&f);
  run1(&f, 0x1ee24820, kOne, kNeg | kTwo, 0);  // fmax h0, h1, h2
  CHECK_EQ(vlo(&f, 0), kOne); CHECK_EQ(vhi(&f, 0), 0);
  run1(&f, 0x1ee25820, kOne, kNeg | kTwo, 0);  // fmin
  CHECK_EQ(vlo(&f, 0), kNeg | kTwo);
  run1(&f, 0x1ee24820, kNeg, 0, 0);  // fmax(-0, +0)
  CHECK_EQ(vlo(&f, 0), 0);
  run1(&f, 0x1ee25820, 0, kNeg, 0);  // fmin(+0, -0)
  CHECK_EQ(vlo(&f, 0), kNeg);
  run1(&f, 0x1ee24820, kQnan | 5, kOne, 0);  // fmax returns the quiet NaN
  CHECK_EQ(vlo(&f, 0), kQnan | 5); CHECK_EQ(f.st->fpsr, 0);
  run1(&f, 0x1ee26820, kQnan | 5, kOne, 0);  // fmaxnm returns the number
  CHECK_EQ(vlo(&f, 0), kOne); CHECK_EQ(f.st->fpsr, 0);
  run1(&f, 0x1ee27820, kNeg | kOne, kQnan | 5, 0);  // fminnm
  CHECK_EQ(vlo(&f, 0), kNeg | kOne);
  run1(&f, 0x1ee26820, kSnan, kOne, 0);  // a signalling NaN wins in fmaxnm too
  CHECK_EQ(vlo(&f, 0), kQnan | 1); CHECK_EQ(f.st->fpsr, kIOC);
  fx_free(&f);
}

TEST_CASE("test_half_fused_multiply_add_and_its_three_negations") {
  Fx f; fx_new(&f);
  run1(&f, 0x1fc20c20, kOne, kTwo, kThree);  // fmadd h0, h1, h2, h3: 3 + 1 * 2
  CHECK_EQ(vlo(&f, 0), 0x4500); CHECK_EQ(vhi(&f, 0), 0); CHECK_EQ(f.st->fpsr, 0);
  run1(&f, 0x1fc28c20, kOne, kTwo, kThree);  // fmsub: 3 - 1 * 2
  CHECK_EQ(vlo(&f, 0), kOne);
  run1(&f, 0x1fe20c20, kOne, kTwo, kThree);  // fnmadd: -3 - 1 * 2
  CHECK_EQ(vlo(&f, 0), 0xc500);
  run1(&f, 0x1fe28c20, kOne, kTwo, kThree);  // fnmsub: -3 + 1 * 2
  CHECK_EQ(vlo(&f, 0), kNeg | kOne);
  fx_free(&f);
}

TEST_CASE("test_half_fused_multiply_add_rounds_once") {
  Fx f; fx_new(&f);
  // (1 + 2^-10)^2 - (1 + 2^-9) = 2^-20 exactly; a product rounded first would cancel to zero
  run1(&f, 0x1fc20c20, kOne | 1, kOne | 1, kNeg | kOne | 2);
  CHECK_EQ(vlo(&f, 0), 0x0010); CHECK_EQ(f.st->fpsr, 0);
  // 2^15 * 2^15 - 2^-24: the addend is far below the last bit of the product, which overflows
  run1(&f, 0x1fc20c20, 0x7800, 0x7800, kNeg | kMinSubnormal);
  CHECK_EQ(vlo(&f, 0), kInf); CHECK_EQ(f.st->fpsr, kOFC | kIXC);
  // 1 - 2^-24 * 2^-24: just below 1, which rounds back to 1
  run1(&f, 0x1fc28c20, kMinSubnormal, kMinSubnormal, kOne);
  CHECK_EQ(vlo(&f, 0), kOne); CHECK_EQ(f.st->fpsr, kIXC);
  // 2^15 - 2^-48: the product lies more than fifty bits below the addend
  run1(&f, 0x1fc28c20, kMinSubnormal, kMinSubnormal, 0x7800);
  CHECK_EQ(vlo(&f, 0), 0x7800); CHECK_EQ(f.st->fpsr, kIXC);
  fx_free(&f);
}

TEST_CASE("test_half_fused_multiply_add_nan_rules") {
  Fx f; fx_new(&f);
  run1(&f, 0x1fc20c20, kQnan | 1, kQnan | 2, kQnan | 3);  // the addend comes first
  CHECK_EQ(vlo(&f, 0), kQnan | 3); CHECK_EQ(f.st->fpsr, 0);
  run1(&f, 0x1fc20c20, kInf, 0, kQnan | 3);  // inf * 0 with a quiet NaN addend: the default NaN
  CHECK_EQ(vlo(&f, 0), kQnan); CHECK_EQ(f.st->fpsr, kIOC);
  run1(&f, 0x1fc20c20, kInf, kOne, kNeg | kInf);  // inf - inf
  CHECK_EQ(vlo(&f, 0), kQnan); CHECK_EQ(f.st->fpsr, kIOC);
  run1(&f, 0x1fe20c20, kOne, kOne, kQnan | 3);  // fnmadd inverts the sign of the NaN addend
  CHECK_EQ(vlo(&f, 0), kNeg | kQnan | 3);
  fx_free(&f);
}

TEST_CASE("test_half_compare_sets_the_flags") {
  Fx f; fx_new(&f);
  run1(&f, 0x1ee22020, kOne, kTwo, 0);  // fcmp h1, h2
  CHECK_EQ(nzcv(&f), 8); CHECK_EQ(f.st->fpsr, 0);
  run1(&f, 0x1ee22020, kTwo, kOne, 0);
  CHECK_EQ(nzcv(&f), 2);
  run1(&f, 0x1ee22020, kNeg, 0, 0);  // -0 equals +0
  CHECK_EQ(nzcv(&f), 6);
  run1(&f, 0x1ee22020, kNeg | kOne, kMinSubnormal, 0);
  CHECK_EQ(nzcv(&f), 8);
  run1(&f, 0x1ee22020, kQnan, kOne, 0);  // unordered; a quiet NaN raises nothing in fcmp
  CHECK_EQ(nzcv(&f), 3); CHECK_EQ(f.st->fpsr, 0);
  run1(&f, 0x1ee22030, kQnan, kOne, 0);  // fcmpe h1, h2
  CHECK_EQ(nzcv(&f), 3); CHECK_EQ(f.st->fpsr, kIOC);
  run1(&f, 0x1ee22020, kOne, kSnan, 0);
  CHECK_EQ(nzcv(&f), 3); CHECK_EQ(f.st->fpsr, kIOC);
  fx_free(&f);
}

TEST_CASE("test_half_compare_with_zero_ignores_the_second_register") {
  Fx f; fx_new(&f);
  run1(&f, 0x1ee02028, kNeg | kOne, kNeg | kTwo, 0);  // fcmp h1, #0.0
  CHECK_EQ(nzcv(&f), 8);
  run1(&f, 0x1ee02028, kNeg, kOne, 0);
  CHECK_EQ(nzcv(&f), 6);
  run1(&f, 0x1ee02038, kQnan, kOne, 0);  // fcmpe h1, #0.0
  CHECK_EQ(nzcv(&f), 3); CHECK_EQ(f.st->fpsr, kIOC);
  fx_free(&f);
}

TEST_CASE("test_half_conditional_compare_takes_the_immediate_flags_when_the_condition_fails") {
  Fx f; fx_new(&f);
  run1(&f, 0x1ee20425, kOne, kTwo, 0);  // fccmp h1, h2, #5, eq: Z is set, so the compare runs
  CHECK_EQ(nzcv(&f), 8);
  run1(&f, 0x1ee21425, kSnan, kTwo, 0);  // ne fails: the flags are 5 and the NaN is not looked at
  CHECK_EQ(nzcv(&f), 5); CHECK_EQ(f.st->fpsr, 0);
  run1(&f, 0x1ee20435, kQnan, kTwo, 0);  // fccmpe, eq
  CHECK_EQ(nzcv(&f), 3); CHECK_EQ(f.st->fpsr, kIOC);
  run1(&f, 0x1ee20425, kQnan, kTwo, 0);  // fccmp, eq
  CHECK_EQ(nzcv(&f), 3); CHECK_EQ(f.st->fpsr, 0);
  fx_free(&f);
}

TEST_CASE("test_half_conditional_select_moves_the_bits") {
  Fx f; fx_new(&f);
  run1(&f, 0x1ee20c20, kSnan, kTwo, 0);  // fcsel h0, h1, h2, eq
  CHECK_EQ(vlo(&f, 0), kSnan); CHECK_EQ(vhi(&f, 0), 0); CHECK_EQ(f.st->fpsr, 0);
  run1(&f, 0x1ee21c20, kSnan, kTwo, 0);  // ne
  CHECK_EQ(vlo(&f, 0), kTwo);
  fx_free(&f);
}

TEST_CASE("test_half_moves_and_sign_operations_move_the_bits") {
  Fx f; fx_new(&f);
  run1(&f, 0x1ee04020, kSnan, 0, 0);  // fmov h0, h1
  CHECK_EQ(vlo(&f, 0), kSnan); CHECK_EQ(vhi(&f, 0), 0); CHECK_EQ(f.st->fpsr, 0);
  run1(&f, 0x1ee0c020, kNeg | kSnan, 0, 0);  // fabs h0, h1
  CHECK_EQ(vlo(&f, 0), kSnan); CHECK_EQ(f.st->fpsr, 0);
  run1(&f, 0x1ee14020, kOne, 0, 0);  // fneg h0, h1
  CHECK_EQ(vlo(&f, 0), kNeg | kOne); CHECK_EQ(vhi(&f, 0), 0);
  run1(&f, 0x1eee1000, 0, 0, 0);  // fmov h0, #1.0
  CHECK_EQ(vlo(&f, 0), kOne); CHECK_EQ(vhi(&f, 0), 0);
  run1(&f, 0x1ef01000, 0, 0, 0);  // fmov h0, #-2.0
  CHECK_EQ(vlo(&f, 0), kNeg | kTwo);
  run1(&f, 0x1ee5f000, 0, 0, 0);  // fmov h0, #15.5: every bit of the fraction field of the immediate
  CHECK_EQ(vlo(&f, 0), 0x4bc0);
  fx_free(&f);
}

TEST_CASE("test_half_round_to_integral_in_every_rounding") {
  Fx f; fx_new(&f);
  const uint64_t two_and_half = 0x4100, minus_two_and_half = 0xc100;
  run1(&f, 0x1ee44020, two_and_half, 0, 0);  // frintn: ties to even
  CHECK_EQ(vlo(&f, 0), kTwo); CHECK_EQ(vhi(&f, 0), 0); CHECK_EQ(f.st->fpsr, 0);
  run1(&f, 0x1ee4c020, two_and_half, 0, 0);  // frintp
  CHECK_EQ(vlo(&f, 0), kThree);
  run1(&f, 0x1ee54020, minus_two_and_half, 0, 0);  // frintm
  CHECK_EQ(vlo(&f, 0), kNeg | kThree);
  run1(&f, 0x1ee5c020, minus_two_and_half, 0, 0);  // frintz
  CHECK_EQ(vlo(&f, 0), kNeg | kTwo);
  run1(&f, 0x1ee64020, two_and_half, 0, 0);  // frinta: ties away
  CHECK_EQ(vlo(&f, 0), kThree); CHECK_EQ(f.st->fpsr, 0);
  run1(&f, 0x1ee74020, two_and_half, 0, 0);  // frintx: inexact
  CHECK_EQ(vlo(&f, 0), kTwo); CHECK_EQ(f.st->fpsr, kIXC);
  run1(&f, 0x1ee74020, kTwo, 0, 0);
  CHECK_EQ(vlo(&f, 0), kTwo); CHECK_EQ(f.st->fpsr, 0);
  run1(&f, 0x1ee7c020, two_and_half, 0, 0);  // frinti: as frintn
  CHECK_EQ(vlo(&f, 0), kTwo); CHECK_EQ(f.st->fpsr, 0);
  fx_free(&f);
}

TEST_CASE("test_half_round_to_integral_below_one_and_of_special_values") {
  Fx f; fx_new(&f);
  run1(&f, 0x1ee44020, kNeg | kHalf, 0, 0);  // frintn(-0.5) = -0
  CHECK_EQ(vlo(&f, 0), kNeg);
  run1(&f, 0x1ee44020, kHalf | 1, 0, 0);  // just above one half
  CHECK_EQ(vlo(&f, 0), kOne);
  run1(&f, 0x1ee64020, kHalf, 0, 0);  // frinta(0.5) = 1
  CHECK_EQ(vlo(&f, 0), kOne);
  run1(&f, 0x1ee4c020, kMinSubnormal, 0, 0);  // frintp of the smallest subnormal
  CHECK_EQ(vlo(&f, 0), kOne);
  run1(&f, 0x1ee54020, kNeg | kMinSubnormal, 0, 0);  // frintm
  CHECK_EQ(vlo(&f, 0), kNeg | kOne);
  run1(&f, 0x1ee44020, 0x3fff, 0, 0);  // frintn(2 - 2^-10): the carry moves into the exponent
  CHECK_EQ(vlo(&f, 0), kTwo);
  run1(&f, 0x1ee74020, kSnan, 0, 0);  // frintx
  CHECK_EQ(vlo(&f, 0), kQnan | 1); CHECK_EQ(f.st->fpsr, kIOC);
  run1(&f, 0x1ee74020, kNeg | kInf, 0, 0);
  CHECK_EQ(vlo(&f, 0), kNeg | kInf); CHECK_EQ(f.st->fpsr, 0);
  run1(&f, 0x1ee74020, 0x6400, 0, 0);  // 1024: every half from here on is an integer
  CHECK_EQ(vlo(&f, 0), 0x6400); CHECK_EQ(f.st->fpsr, 0);
  fx_free(&f);
}

TEST_CASE("test_half_converts_to_single_and_double_exactly") {
  Fx f; fx_new(&f);
  run1(&f, 0x1ee24020, 0x3e00, 0, 0);  // fcvt s0, h1: 1.5
  CHECK_EQ(vlo(&f, 0), 0x3fc00000); CHECK_EQ(vhi(&f, 0), 0); CHECK_EQ(f.st->fpsr, 0);
  run1(&f, 0x1ee2c020, kNeg | kMinSubnormal, 0, 0);  // fcvt d0, h1: -2^-24
  CHECK_EQ(vlo(&f, 0), 0xbe70000000000000); CHECK_EQ(vhi(&f, 0), 0); CHECK_EQ(f.st->fpsr, 0);
  run1(&f, 0x1ee24020, kNeg | kInf, 0, 0);
  CHECK_EQ(vlo(&f, 0), 0xff800000);
  run1(&f, 0x1ee24020, kNeg | kSnan | 0x155, 0, 0);  // the payload moves to the top of the fraction
  CHECK_EQ(vlo(&f, 0), 0xffeaa000); CHECK_EQ(f.st->fpsr, kIOC);
  run1(&f, 0x1ee2c020, kQnan | 0x155, 0, 0);
  CHECK_EQ(vlo(&f, 0), 0x7ffd540000000000); CHECK_EQ(f.st->fpsr, 0);
  fx_free(&f);
}

TEST_CASE("test_single_and_double_convert_to_half_with_one_rounding") {
  Fx f; fx_new(&f);
  run_raw(&f, 0x1e23c020, 0xdeadbeef00000000 | 0x3fc00000, 0, 0);  // fcvt h0, s1: 1.5
  CHECK_EQ(vlo(&f, 0), 0x3e00); CHECK_EQ(vhi(&f, 0), 0); CHECK_EQ(f.st->fpsr, 0);
  run_raw(&f, 0x1e23c020, 0xdeadbeef00000000 | 0x3f801001, 0, 0);  // just above the tie between 1 and 1 + 2^-10
  CHECK_EQ(vlo(&f, 0), kOne | 1); CHECK_EQ(f.st->fpsr, kIXC);
  run_raw(&f, 0x1e63c020, 0x40efffffffffffff, 0, 0);  // fcvt h0, d1: just below 65536
  CHECK_EQ(vlo(&f, 0), kInf); CHECK_EQ(f.st->fpsr, kOFC | kIXC);
  run_raw(&f, 0x1e63c020, 0x40effdffffffffff, 0, 0);  // just below the midpoint above the largest half
  CHECK_EQ(vlo(&f, 0), kMax); CHECK_EQ(f.st->fpsr, kIXC);
  run_raw(&f, 0x1e63c020, 0x8000000000000001, 0, 0);  // the smallest double
  CHECK_EQ(vlo(&f, 0), kNeg); CHECK_EQ(f.st->fpsr, kUFC | kIXC);
  run_raw(&f, 0x1e63c020, 0x3e60000000000000, 0, 0);  // 2^-25: a tie that goes to zero
  CHECK_EQ(vlo(&f, 0), 0); CHECK_EQ(f.st->fpsr, kUFC | kIXC);
  run_raw(&f, 0x1e63c020, 0x3e70000000000000, 0, 0);  // 2^-24: exact
  CHECK_EQ(vlo(&f, 0), kMinSubnormal); CHECK_EQ(f.st->fpsr, 0);
  run_raw(&f, 0x1e23c020, 0xdeadbeef00000000 | 0xff800001, 0, 0);  // a signalling NaN whose payload falls off
  CHECK_EQ(vlo(&f, 0), kNeg | kQnan); CHECK_EQ(f.st->fpsr, kIOC);
  run_raw(&f, 0x1e63c020, 0x7ffd540000000000, 0, 0);
  CHECK_EQ(vlo(&f, 0), kQnan | 0x155); CHECK_EQ(f.st->fpsr, 0);
  fx_free(&f);
}

TEST_CASE("test_half_flags_accumulate_in_fpsr") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0x1ee21820);      // fdiv h0, h1, h2
  put(&f, kBase + 4, 0x1ee22824);  // fadd h4, h1, h2
  const uint64_t n = kOne, m = 0;
  memcpy(f.st->v[1], &n, 8); memcpy(f.st->v[2], &m, 8);
  f.st->fpsr = kIXC;
  run_words(&f, 2);
  CHECK_EQ(f.st->fpsr, kIXC | kDZC);
  CHECK_EQ(vlo(&f, 4), kOne);
  fx_free(&f);
}
