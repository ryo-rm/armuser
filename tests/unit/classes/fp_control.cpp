// FPCR: the rounding mode, flush-to-zero, the default NaN, the alternative half precision and FZ16, on one instruction of each kind that takes them.
// The expected values are what an Armv8.2-A CPU with FEAT_FP16 gives; the differential test compares every floating-point form under these controls with
// hardware, and these tests pin one case of each rule. Operands are bit patterns: nothing here computes with a host float.
#include "../core_fixture.h"

static const uint32_t kRP = 1u << 22, kRM = 2u << 22, kRZ = 3u << 22, kFZ = 1u << 24, kDN = 1u << 25, kAHP = 1u << 26, kFZ16 = 1u << 19;
static const uint32_t kIOC = 1, kOFC = 4, kUFC = 8, kIXC = 16, kIDC = 128;

struct Res { uint64_t v, x, fpsr; };
// One instruction under an FPCR, with v1 = a, v2 = b, v3 = c and x1 = x: v0, x0 and the FPSR after it, which starts at zero.
static Res under(uint32_t fpcr, uint32_t word, uint64_t a, uint64_t b = 0, uint64_t c = 0, uint64_t x = 0) {
  Fx f; fx_new(&f);
  put(&f, kBase, word);
  memcpy(f.st->v[1], &a, 8); memcpy(f.st->v[2], &b, 8); memcpy(f.st->v[3], &c, 8);
  f.st->x[1] = x;
  f.st->fpcr = fpcr;
  run_words(&f, 1);
  CHECK_EQ(f.st->fpcr, fpcr);   // no instruction but msr changes it
  const Res r = {vlo(&f, 0), f.st->x[0], f.st->fpsr};
  fx_free(&f);
  return r;
}
static const uint32_t FADD_S = 0x1e222820, FADD_D = 0x1e622820, FMUL_S = 0x1e220820, FSUB_S = 0x1e223820, FADD_H = 0x1ee22820;   // op d0, d1, d2
static const uint64_t kOne = 0x3f800000, kTiny = 0x33000000 /* 2^-25 */, kMax = 0x7f7fffff, kDenormal = 0x00000001, kMinNormal = 0x00800000;

TEST_CASE("test_rmode_decides_the_one_rounding_step") {
  // 1 + 2^-25 lies between 1 and its successor, nearer to 1
  Res r = under(0, FADD_S, kOne, kTiny);    CHECK_EQ(r.v, 0x3f800000); CHECK_EQ(r.fpsr, kIXC);
  r = under(kRP, FADD_S, kOne, kTiny);      CHECK_EQ(r.v, 0x3f800001); CHECK_EQ(r.fpsr, kIXC);
  r = under(kRM, FADD_S, kOne, kTiny);      CHECK_EQ(r.v, 0x3f800000);
  r = under(kRZ, FADD_S, kOne, kTiny);      CHECK_EQ(r.v, 0x3f800000);
  // the same magnitude, negative: toward minus infinity is now away from zero
  r = under(kRM, FADD_S, kOne | 0x80000000, kTiny | 0x80000000);   CHECK_EQ(r.v, 0xbf800001);
  r = under(kRP, FADD_S, kOne | 0x80000000, kTiny | 0x80000000);   CHECK_EQ(r.v, 0xbf800000);
  r = under(kRP, FADD_D, 0x3ff0000000000000, 0x3c00000000000000);  CHECK_EQ(r.v, 0x3ff0000000000001);   // a double: 1 + 2^-63
}

TEST_CASE("test_rmode_decides_the_result_of_an_overflow") {
  Res r = under(0, FADD_S, kMax, kMax);     CHECK_EQ(r.v, 0x7f800000); CHECK_EQ(r.fpsr, kOFC | kIXC);
  r = under(kRZ, FADD_S, kMax, kMax);       CHECK_EQ(r.v, kMax);       CHECK_EQ(r.fpsr, kOFC | kIXC);
  r = under(kRM, FADD_S, kMax, kMax);       CHECK_EQ(r.v, kMax);
  r = under(kRP, FADD_S, kMax, kMax);       CHECK_EQ(r.v, 0x7f800000);
  r = under(kRP, FADD_S, kMax | 0x80000000, kMax | 0x80000000);   CHECK_EQ(r.v, 0xff7fffff);   // toward plus infinity, a negative overflow stays finite
}

TEST_CASE("test_an_exact_zero_sum_is_negative_only_toward_minus_infinity") {
  Res r = under(0, FSUB_S, kOne, kOne);     CHECK_EQ(r.v, 0);          CHECK_EQ(r.fpsr, 0);
  r = under(kRM, FSUB_S, kOne, kOne);       CHECK_EQ(r.v, 0x80000000); CHECK_EQ(r.fpsr, 0);
  r = under(kRZ, FSUB_S, kOne, kOne);       CHECK_EQ(r.v, 0);
}

TEST_CASE("test_fz_reads_a_denormal_operand_as_zero_and_flushes_a_tiny_result") {
  Res r = under(0, FADD_S, kDenormal, kOne);    CHECK_EQ(r.v, 0x3f800000); CHECK_EQ(r.fpsr, kIXC);
  r = under(kFZ, FADD_S, kDenormal, kOne);      CHECK_EQ(r.v, 0x3f800000); CHECK_EQ(r.fpsr, kIDC);        // 0 + 1, exact, and the operand is reported
  r = under(kFZ, FADD_S, kDenormal, 0);         CHECK_EQ(r.v, 0);          CHECK_EQ(r.fpsr, kIDC);
  r = under(0, FMUL_S, kMinNormal, 0x3f000000); CHECK_EQ(r.v, 0x00400000); CHECK_EQ(r.fpsr, 0);           // 2^-126 / 2, an exact denormal
  r = under(kFZ, FMUL_S, kMinNormal, 0x3f000000); CHECK_EQ(r.v, 0);        CHECK_EQ(r.fpsr, kUFC);        // flushed: UFC alone
  r = under(kFZ, FMUL_S, kMinNormal | 0x80000000, 0x3f000000); CHECK_EQ(r.v, 0x80000000);                 // with the sign of the result
  r = under(kFZ, 0x1e202028, kDenormal);        CHECK_EQ(r.fpsr, kIDC);                                   // fcmp s1, #0.0: compares as zero
}

TEST_CASE("test_dn_gives_the_default_nan_and_keeps_the_invalid_flag_of_a_signalling_one") {
  Res r = under(0, FADD_S, 0xffc01234, kOne);   CHECK_EQ(r.v, 0xffc01234); CHECK_EQ(r.fpsr, 0);
  r = under(kDN, FADD_S, 0xffc01234, kOne);     CHECK_EQ(r.v, 0x7fc00000); CHECK_EQ(r.fpsr, 0);
  r = under(kDN, FADD_S, 0xff801234, kOne);     CHECK_EQ(r.v, 0x7fc00000); CHECK_EQ(r.fpsr, kIOC);
  r = under(kDN, 0x1e624020, 0xfff8000000001234);   CHECK_EQ(r.v, 0x7fc00000);        // fcvt s0, d1
  r = under(kDN, 0x1e226820, 0xffc01234, kOne);     CHECK_EQ(r.v, 0x3f800000);        // fmaxnm s0, s1, s2: the number still wins over a quiet NaN
}

TEST_CASE("test_the_current_rounding_mode_is_for_the_instructions_that_name_none") {
  const uint64_t two_and_half = 0x40200000;
  Res r = under(kRP, 0x1e27c020, two_and_half);   CHECK_EQ(r.v, 0x40400000);                              // frinti s0, s1: 3
  r = under(kRZ, 0x1e274020, two_and_half);       CHECK_EQ(r.v, 0x40000000); CHECK_EQ(r.fpsr, kIXC);      // frintx s0, s1: 2, inexact
  r = under(kRP, 0x1e244020, two_and_half);       CHECK_EQ(r.v, 0x40000000);                              // frintn s0, s1: to nearest even whatever FPCR says
  r = under(kRP, 0x1e200020, two_and_half);       CHECK_EQ(r.x, 2);                                       // fcvtns w0, s1: the instruction's mode
  r = under(kRP, 0x1e380020, two_and_half);       CHECK_EQ(r.x, 2);                                       // fcvtzs w0, s1
  r = under(kRP, 0x9e220020, 0, 0, 0, (1ull << 24) + 1);   CHECK_EQ(r.v, 0x4b800001);                    // scvtf s0, x1: 2^24 + 1 rounds up
  r = under(kRZ, 0x9e220020, 0, 0, 0, (1ull << 24) + 3);   CHECK_EQ(r.v, 0x4b800001);                    // and 2^24 + 3 down
}

TEST_CASE("test_ahp_is_the_format_of_the_conversions_to_and_from_a_half_only") {
  Res r = under(0, 0x1e23c020, 0x7f800000);       CHECK_EQ(r.v, 0x7c00); CHECK_EQ(r.fpsr, 0);             // fcvt h0, s1: infinity
  r = under(kAHP, 0x1e23c020, 0x7f800000);        CHECK_EQ(r.v, 0x7fff); CHECK_EQ(r.fpsr, kIOC);          // no infinity: the largest magnitude
  r = under(kAHP, 0x1e23c020, 0x7fc00000);        CHECK_EQ(r.v, 0x0000); CHECK_EQ(r.fpsr, kIOC);          // no NaN: zero
  r = under(kAHP, 0x1e23c020, 0x47800000);        CHECK_EQ(r.v, 0x7c00); CHECK_EQ(r.fpsr, 0);             // 2^16 is a number
  r = under(kAHP, 0x1ee24020, 0x7c00);            CHECK_EQ(r.v, 0x47800000);                              // fcvt s0, h1: and back
  r = under(kAHP, FADD_H, 0x7c00, 0x3c00);        CHECK_EQ(r.v, 0x7c00); CHECK_EQ(r.fpsr, 0);             // fadd h0, h1, h2: the arithmetic keeps IEEE halves
}

TEST_CASE("test_fz16_is_the_flush_to_zero_of_half_precision_arithmetic") {
  Res r = under(kFZ16, FADD_H, 0x0001, 0x3c00);   CHECK_EQ(r.v, 0x3c00); CHECK_EQ(r.fpsr, 0);             // the denormal half is zero, and no IDC for a half
  r = under(kFZ, FADD_H, 0x0001, 0x0001);         CHECK_EQ(r.v, 0x0002); CHECK_EQ(r.fpsr, 0);             // FZ is not for halves
  r = under(kFZ16, FADD_S, kDenormal, kDenormal); CHECK_EQ(r.v, 0x00000002);                              // and FZ16 not for singles
  r = under(kFZ16, 0x1ee24020, 0x0001);           CHECK_EQ(r.v, 0x33800000);                              // fcvt s0, h1: a conversion takes the half as it is
}
