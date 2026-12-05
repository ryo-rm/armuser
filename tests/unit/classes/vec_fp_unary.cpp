// Vector and scalar floating-point unary instructions: FABS, FNEG, FSQRT, FRECPE, FRSQRTE, FRECPX, and the integer URECPE, URSQRTE.
// The expected values are what an Armv8 core returns.
#include "../core_fixture.h"

static const uint32_t kQ = 0x40000000, kD = 0x00400000;  // Q selects 128 bits; sz selects doubles
static const uint32_t kFabs = 0x0ea0f820, kFneg = 0x2ea0f820, kFrecpe = 0x0ea1d820, kFrsqrte = 0x2ea1d820, kFsqrt = 0x2ea1f820, kUrecpe = 0x0ea1c820, kUrsqrte = 0x2ea1c820;
static const uint32_t kSFrecpe = 0x5ea1d820, kSFrsqrte = 0x7ea1d820, kSFrecpx = 0x5ea1f820;  // v0 = op(v1); the scalar forms take sz for D
static const uint32_t kIoc = 1, kDzc = 2, kOfc = 4, kIxc = 16;

// One instruction: v1 = (hi, lo), v0 preset to all ones, FPSR = fpsr_in.
static void un_run(Fx *f, uint32_t word, uint64_t lo, uint64_t hi, uint32_t fpsr_in = 0) {
  put(f, kBase, word);
  memset(f->st->v[0], 0xff, 16);
  memcpy(f->st->v[1], &lo, 8); memcpy(f->st->v[1] + 8, &hi, 8);
  f->st->fpsr = fpsr_in;
  f->st->pc = kBase;
  CHECK_EQ(armu_cpu_run(f->c, 1, ARMU_RUN_EXACT, &f->ev), ARMU_OK);
  CHECK_EQ(f->ev.kind, ARMU_EV_YIELD);
}
static uint32_t lane32_of(Fx *f, int k) { uint32_t v; memcpy(&v, f->st->v[0] + 4 * k, 4); return v; }

TEST_CASE("test_fabs_and_fneg_move_the_sign_bit_of_every_lane_and_leave_a_nan_alone") {
  Fx f; fx_new(&f);
  un_run(&f, kFabs | kQ, 0xbf800000'80000000, 0x7fa00001'ff800000);  // fabs v0.4s: a signalling NaN stays signalling and raises nothing
  CHECK_EQ(vlo(&f, 0), 0x3f80000000000000);
  CHECK_EQ(vhi(&f, 0), 0x7fa000017f800000);
  CHECK_EQ(f.st->fpsr, 0);
  un_run(&f, kFneg | kQ, 0xbf800000'80000000, 0x7fa00001'ff800000);  // fneg v0.4s
  CHECK_EQ(vlo(&f, 0), 0x3f80000000000000);
  CHECK_EQ(vhi(&f, 0), 0xffa000017f800000);
  CHECK_EQ(f.st->fpsr, 0);
  un_run(&f, kFneg | kQ | kD, 0x8000000000000000, 0x7ff0000000000001);  // fneg v0.2d
  CHECK_EQ(vlo(&f, 0), 0);
  CHECK_EQ(vhi(&f, 0), 0xfff0000000000001);
  un_run(&f, kFabs | kQ | kD, 0xfff0000000000000, 0x8000000000000000);  // fabs v0.2d
  CHECK_EQ(vlo(&f, 0), 0x7ff0000000000000);
  CHECK_EQ(vhi(&f, 0), 0);
  fx_free(&f);
}

TEST_CASE("test_the_64_bit_arrangement_clears_the_upper_half_of_the_destination") {
  Fx f; fx_new(&f);
  un_run(&f, kFabs, 0xbf800000'bf800000, 0x1111111111111111);  // fabs v0.2s
  CHECK_EQ(vlo(&f, 0), 0x3f8000003f800000);
  CHECK_EQ(vhi(&f, 0), 0);
  fx_free(&f);
}

TEST_CASE("test_fsqrt_rounds_to_nearest_and_flags_inexact_and_invalid") {
  Fx f; fx_new(&f);
  un_run(&f, kFsqrt | kQ, 0x40800000'3f800000, 0x00000000'40000000);  // fsqrt v0.4s of 1, 4, 2, +0
  CHECK_EQ(lane32_of(&f, 0), 0x3f800000);
  CHECK_EQ(lane32_of(&f, 1), 0x40000000);
  CHECK_EQ(lane32_of(&f, 2), 0x3fb504f3);
  CHECK_EQ(lane32_of(&f, 3), 0);
  CHECK_EQ(f.st->fpsr, kIxc);
  un_run(&f, kFsqrt | kQ, 0xff800000'bf800000, 0x7fa00001'80000000);  // -1, -inf: default NaN and IOC; -0 stays; a signalling NaN is quieted
  CHECK_EQ(lane32_of(&f, 0), 0x7fc00000);
  CHECK_EQ(lane32_of(&f, 1), 0x7fc00000);
  CHECK_EQ(lane32_of(&f, 2), 0x80000000);
  CHECK_EQ(lane32_of(&f, 3), 0x7fe00001);
  CHECK_EQ(f.st->fpsr, kIoc);
  un_run(&f, kFsqrt | kQ | kD, 0x4000000000000000, 0x7ff0000000000000);  // fsqrt v0.2d of 2, +inf
  CHECK_EQ(vlo(&f, 0), 0x3ff6a09e667f3bcd);
  CHECK_EQ(vhi(&f, 0), 0x7ff0000000000000);
  CHECK_EQ(f.st->fpsr, kIxc);
  fx_free(&f);
}

TEST_CASE("test_frecpe_gives_the_architected_estimate") {
  Fx f; fx_new(&f);
  un_run(&f, kFrecpe | kQ, 0x40000000'3f800000, 0x3fc00000'3f000000);  // 1, 2, 0.5, 1.5
  CHECK_EQ(lane32_of(&f, 0), 0x3f7f8000);
  CHECK_EQ(lane32_of(&f, 1), 0x3eff8000);
  CHECK_EQ(lane32_of(&f, 2), 0x3fff8000);
  CHECK_EQ(lane32_of(&f, 3), 0x3f2a8000);
  CHECK_EQ(f.st->fpsr, 0);
  un_run(&f, kFrecpe | kQ | kD, 0x4000000000000000, 0x3ff8000000000000);  // frecpe v0.2d of 2, 1.5
  CHECK_EQ(vlo(&f, 0), 0x3fdff00000000000);
  CHECK_EQ(vhi(&f, 0), 0x3fe5500000000000);
  fx_free(&f);
}

TEST_CASE("test_frecpe_of_the_special_values_and_the_ends_of_the_range") {
  Fx f; fx_new(&f);
  un_run(&f, kFrecpe | kQ, 0xff800000'00000000, 0x7fc00000'7f800000);  // +0, -inf, +inf, quiet NaN
  CHECK_EQ(lane32_of(&f, 0), 0x7f800000);
  CHECK_EQ(lane32_of(&f, 1), 0x80000000);
  CHECK_EQ(lane32_of(&f, 2), 0);
  CHECK_EQ(lane32_of(&f, 3), 0x7fc00000);
  CHECK_EQ(f.st->fpsr, kDzc);
  un_run(&f, kFrecpe | kQ, 0x00000001'00200000, 0x7fa00001'7f7fffff);  // 2^-128 (the smallest value that does not overflow), 1 ulp (overflows), max, signalling NaN
  CHECK_EQ(lane32_of(&f, 0), 0x7f7f8000);
  CHECK_EQ(lane32_of(&f, 1), 0x7f800000);
  CHECK_EQ(lane32_of(&f, 2), 0x00200000);
  CHECK_EQ(lane32_of(&f, 3), 0x7fe00001);
  CHECK_EQ(f.st->fpsr, kIoc | kOfc | kIxc);
  un_run(&f, kFrecpe | kQ, 0x7e800000'80000000, 0x7f400000'7f000000);  // -0, 2^126 and 2^127 (denormal results), 1.5 * 2^127
  CHECK_EQ(lane32_of(&f, 0), 0xff800000);
  CHECK_EQ(lane32_of(&f, 1), 0x007fc000);
  CHECK_EQ(lane32_of(&f, 2), 0x003fe000);
  CHECK_EQ(lane32_of(&f, 3), 0x002aa000);
  CHECK_EQ(f.st->fpsr, kDzc);
  fx_free(&f);
}

TEST_CASE("test_frsqrte_gives_the_architected_estimate") {
  Fx f; fx_new(&f);
  un_run(&f, kFrsqrte | kQ, 0x40000000'3f800000, 0x3fc00000'3f000000);  // 1, 2, 0.5, 1.5
  CHECK_EQ(lane32_of(&f, 0), 0x3f7f8000);
  CHECK_EQ(lane32_of(&f, 1), 0x3f348000);
  CHECK_EQ(lane32_of(&f, 2), 0x3fb48000);
  CHECK_EQ(lane32_of(&f, 3), 0x3f510000);
  CHECK_EQ(f.st->fpsr, 0);
  un_run(&f, kFrsqrte | kQ | kD, 0x4000000000000000, 0x3ff8000000000000);  // frsqrte v0.2d of 2, 1.5
  CHECK_EQ(vlo(&f, 0), 0x3fe6900000000000);
  CHECK_EQ(vhi(&f, 0), 0x3fea200000000000);
  un_run(&f, kFrsqrte | kQ | kD, 0x0000000000000001, 0x0008000000000000);  // the smallest denormal, a denormal with its leading bit set
  CHECK_EQ(vlo(&f, 0), 0x617ff00000000000);
  CHECK_EQ(vhi(&f, 0), 0x5fe6900000000000);
  fx_free(&f);
}

TEST_CASE("test_frsqrte_of_the_special_values") {
  Fx f; fx_new(&f);
  un_run(&f, kFrsqrte | kQ, 0xff800000'80000000, 0x7f800000'00000000);  // -0, -inf, +0, +inf
  CHECK_EQ(lane32_of(&f, 0), 0xff800000);
  CHECK_EQ(lane32_of(&f, 1), 0x7fc00000);
  CHECK_EQ(lane32_of(&f, 2), 0x7f800000);
  CHECK_EQ(lane32_of(&f, 3), 0);
  CHECK_EQ(f.st->fpsr, kDzc | kIoc);
  un_run(&f, kFrsqrte | kQ, 0x7fa00001'bf800000, 0x7fc00000'00000007);  // -1 (invalid), signalling NaN, a denormal, quiet NaN
  CHECK_EQ(lane32_of(&f, 0), 0x7fc00000);
  CHECK_EQ(lane32_of(&f, 1), 0x7fe00001);
  CHECK_EQ(lane32_of(&f, 2), 0x64088000);
  CHECK_EQ(lane32_of(&f, 3), 0x7fc00000);
  CHECK_EQ(f.st->fpsr, kIoc);
  fx_free(&f);
}

TEST_CASE("test_urecpe_and_ursqrte_work_on_the_top_bits_of_each_lane") {
  Fx f; fx_new(&f);
  un_run(&f, kUrecpe | kQ, 0xffffffff'80000000, 0xc0000000'40000000);
  CHECK_EQ(lane32_of(&f, 0), 0xff800000);
  CHECK_EQ(lane32_of(&f, 1), 0x80000000);
  CHECK_EQ(lane32_of(&f, 2), 0xffffffff);
  CHECK_EQ(lane32_of(&f, 3), 0xaa800000);
  CHECK_EQ(f.st->fpsr, 0);
  un_run(&f, kUrsqrte | kQ, 0xffffffff'80000000, 0xc0000000'40000000);
  CHECK_EQ(lane32_of(&f, 0), 0xb4800000);
  CHECK_EQ(lane32_of(&f, 1), 0x80000000);
  CHECK_EQ(lane32_of(&f, 2), 0xff800000);
  CHECK_EQ(lane32_of(&f, 3), 0x93800000);
  un_run(&f, kUrsqrte, 0x00000001'3fffffff, 0);  // ursqrte v0.2s: below 2^30 is all ones
  CHECK_EQ(vlo(&f, 0), 0xffffffffffffffff);
  CHECK_EQ(vhi(&f, 0), 0);
  fx_free(&f);
}

TEST_CASE("test_scalar_estimates_clear_the_rest_of_the_register") {
  Fx f; fx_new(&f);
  un_run(&f, kSFrecpe, 0x3fc00000, 0);  // frecpe s0, s1
  CHECK_EQ(vlo(&f, 0), 0x3f2a8000);
  CHECK_EQ(vhi(&f, 0), 0);
  un_run(&f, kSFrecpe | kD, 0x3ff8000000000000, 0);  // frecpe d0, d1
  CHECK_EQ(vlo(&f, 0), 0x3fe5500000000000);
  CHECK_EQ(vhi(&f, 0), 0);
  un_run(&f, kSFrsqrte, 0x40000000, 0);  // frsqrte s0, s1
  CHECK_EQ(vlo(&f, 0), 0x3f348000);
  un_run(&f, kSFrsqrte | kD, 0xbff0000000000000, 0);  // frsqrte d0, d1 of -1
  CHECK_EQ(vlo(&f, 0), 0x7ff8000000000000);
  CHECK_EQ(f.st->fpsr, kIoc);
  fx_free(&f);
}

TEST_CASE("test_frecpx_keeps_the_sign_and_inverts_the_exponent") {
  Fx f; fx_new(&f);
  un_run(&f, kSFrecpx, 0xbfc00000, 0);  // frecpx s0, s1 of -1.5: -2
  CHECK_EQ(vlo(&f, 0), 0xc0000000);
  un_run(&f, kSFrecpx, 0x00000001, 0);  // a denormal gives the largest exponent below the all-ones one
  CHECK_EQ(vlo(&f, 0), 0x7f000000);
  un_run(&f, kSFrecpx | kD, 0x7ff0000000000000, 0);  // frecpx d0, d1 of +inf: +0
  CHECK_EQ(vlo(&f, 0), 0);
  un_run(&f, kSFrecpx | kD, 0x3ff8000000000000, 0);  // 1.5: the fraction goes
  CHECK_EQ(vlo(&f, 0), 0x4000000000000000);
  CHECK_EQ(f.st->fpsr, 0);
  un_run(&f, kSFrecpx, 0x7fa00001, 0);  // signalling NaN: quieted, invalid
  CHECK_EQ(vlo(&f, 0), 0x7fe00001);
  CHECK_EQ(f.st->fpsr, kIoc);
  fx_free(&f);
}

TEST_CASE("test_flags_accumulate_into_the_fpsr") {
  Fx f; fx_new(&f);
  un_run(&f, kFrecpe | kQ, 0x3f800000'3f800000, 0x3f800000'3f800000, kIoc | (1u << 27));
  CHECK_EQ(f.st->fpsr, kIoc | (1u << 27));
  fx_free(&f);
}

TEST_CASE("test_reserved_arrangements_are_undefined") {
  Fx f; fx_new(&f);
  static const uint32_t words[] = {
    kFabs | kD, kFneg | kD, kFrecpe | kD, kFrsqrte | kD, kFsqrt | kD,  // 1D
    kUrecpe | kQ | kD, kUrsqrte | kQ | kD,                               // doubleword urecpe, ursqrte
  };
  for (uint32_t w : words) {
    put(&f, kBase, w);
    f.st->pc = kBase;
    CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
    CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
    CHECK_EQ(f.ev.code, ARMU_FAULT_UNDEFINED);
  }
  fx_free(&f);
}

// The estimate tables, every input. The references restate the definitions with the exact arithmetic of the estimates:
// recip: floor(2^18 / a + 1/2) for a = 2x + 1; rsqrt: half of the least c in [513, 1024] with a * c^2 >= 2^28.
static uint32_t ref_recip(uint32_t x) {
  const double a = 2.0 * x + 1;
  return (uint32_t) (262144.0 / a + 0.5);
}
static uint32_t ref_rsqrt(uint32_t x) {
  const uint64_t a = x < 256 ? 2 * x + 1 : 2 * (x & ~1u) + 2;
  uint64_t c = 513;
  while (c < 1024 && a * c * c < (1u << 28)) c++;
  return (uint32_t) (c / 2);
}

TEST_CASE("test_urecpe_and_ursqrte_give_the_estimate_of_every_input") {
  Fx f; fx_new(&f);
  for (uint32_t v = 256; v < 512; v += 4) {  // the 9 bits below the top of the operand: 4 lanes per instruction
    uint64_t lo = 0, hi = 0;
    for (uint32_t k = 0; k < 2; k++) { lo |= (uint64_t) ((v + k) << 23) << (32 * k); hi |= (uint64_t) ((v + 2 + k) << 23) << (32 * k); }
    un_run(&f, kUrecpe | kQ, lo, hi);
    for (uint32_t k = 0; k < 4; k++) CHECK_EQ(lane32_of(&f, k), ref_recip(v + k) << 23);
  }
  for (uint32_t v = 128; v < 512; v += 4) {
    uint64_t lo = 0, hi = 0;
    for (uint32_t k = 0; k < 2; k++) { lo |= (uint64_t) ((v + k) << 23) << (32 * k); hi |= (uint64_t) ((v + 2 + k) << 23) << (32 * k); }
    un_run(&f, kUrsqrte | kQ, lo, hi);
    for (uint32_t k = 0; k < 4; k++) CHECK_EQ(lane32_of(&f, k), ref_rsqrt(v + k) << 23);
  }
  fx_free(&f);
}

TEST_CASE("test_frecpe_and_frsqrte_give_the_estimate_of_every_significand") {
  Fx f; fx_new(&f);
  for (uint32_t m = 0; m < 256; m += 4) {  // the top 8 bits of the fraction, in the binades [1, 2) and [2, 4)
    uint64_t one = 0, two = 0;
    for (uint32_t k = 0; k < 2; k++) {
      one |= (uint64_t) (0x3f800000u | (m + k) << 15) << (32 * k);
      two |= (uint64_t) (0x40000000u | (m + 2 + k) << 15) << (32 * k);
    }
    un_run(&f, kFrecpe | kQ, one, two);
    for (uint32_t k = 0; k < 2; k++) CHECK_EQ(lane32_of(&f, k), 126u << 23 | (ref_recip(256 | (m + k)) & 255) << 15);
    for (uint32_t k = 0; k < 2; k++) CHECK_EQ(lane32_of(&f, 2 + k), 125u << 23 | (ref_recip(256 | (m + 2 + k)) & 255) << 15);
    un_run(&f, kFrsqrte | kQ, one, two);  // [1, 2): the estimate of 128 | top 7 bits; [2, 4): of 256 | top 8 bits
    for (uint32_t k = 0; k < 2; k++) CHECK_EQ(lane32_of(&f, k), 126u << 23 | (ref_rsqrt(128 | ((m + k) >> 1)) & 255) << 15);
    for (uint32_t k = 0; k < 2; k++) CHECK_EQ(lane32_of(&f, 2 + k), 126u << 23 | (ref_rsqrt(256 | (m + 2 + k)) & 255) << 15);
  }
  fx_free(&f);
}
