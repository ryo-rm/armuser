// Vector and scalar floating-point conversions: float to integer in every rounding mode, integer to float, the fixed-point forms, and the width changes
// (FCVTL, FCVTN, FCVTXN). v1 holds the source; v0 receives the result.
#include "../core_fixture.h"

static const uint32_t kIOC = 1, kOFC = 4, kUFC = 8, kIXC = 16;

// One instruction with v1 = (lo, hi) and v0 = (lo0, hi0) on entry; FPSR starts clear.
static void conv_run(Fx *f, uint32_t word, uint64_t lo, uint64_t hi, uint64_t lo0 = 0x5555555555555555, uint64_t hi0 = 0x6666666666666666) {
  put(f, kBase, word);
  memcpy(f->st->v[1], &lo, 8); memcpy(f->st->v[1] + 8, &hi, 8);
  memcpy(f->st->v[0], &lo0, 8); memcpy(f->st->v[0] + 8, &hi0, 8);
  f->st->fpsr = 0;
  f->st->pc = kBase;
  CHECK_EQ(armu_cpu_run(f->c, 1, ARMU_RUN_EXACT, &f->ev), ARMU_OK);
  CHECK_EQ(f->ev.kind, ARMU_EV_YIELD);
}
static uint64_t two(uint32_t a, uint32_t b) { return a | ((uint64_t) b << 32); }

TEST_CASE("test_fcvtzs_truncates_and_saturates_a_vector_of_singles") {
  Fx f; fx_new(&f);
  conv_run(&f, 0x4ea1b820, two(0x3fc00000, 0xbfc00000), two(0x40200000, 0x7fc00000));  // fcvtzs v0.4s, v1.4s: 1.5, -1.5, 2.5, NaN
  CHECK_EQ(vlo(&f, 0), two(1, 0xffffffff));
  CHECK_EQ(vhi(&f, 0), two(2, 0));
  CHECK_EQ(f.st->fpsr, kIXC | kIOC);
  conv_run(&f, 0x4ea1b820, two(0x4f32d05e, 0xcf32d05e), two(0x7f800000, 0xff800000));  // 3e9, -3e9, +inf, -inf
  CHECK_EQ(vlo(&f, 0), two(0x7fffffff, 0x80000000));
  CHECK_EQ(vhi(&f, 0), two(0x7fffffff, 0x80000000));
  CHECK_EQ(f.st->fpsr, kIOC);
  fx_free(&f);
}

TEST_CASE("test_fcvtzu_of_doubles_clamps_below_zero_without_invalid_and_above_with_it") {
  Fx f; fx_new(&f);
  conv_run(&f, 0x6ee1b820, 0xbfe0000000000000, 0x7ff0000000000000);  // fcvtzu v0.2d, v1.2d: -0.5, +inf
  CHECK_EQ(vlo(&f, 0), 0);
  CHECK_EQ(vhi(&f, 0), 0xffffffffffffffff);
  CHECK_EQ(f.st->fpsr, kIXC | kIOC);
  conv_run(&f, 0x6ee1b820, 0xbff0000000000000, 0);  // -1.0 is out of range of an unsigned result
  CHECK_EQ(vlo(&f, 0), 0);
  CHECK_EQ(f.st->fpsr, kIOC);
  fx_free(&f);
}

TEST_CASE("test_each_rounding_mode_rounds_its_own_way") {
  Fx f; fx_new(&f);
  const uint64_t a = two(0x3fc00000, 0x40200000), b = two(0xbfc00000, 0xc0200000);  // 1.5, 2.5, -1.5, -2.5
  conv_run(&f, 0x4e21a820, a, b);  // fcvtns v0.4s: ties to even
  CHECK_EQ(vlo(&f, 0), two(2, 2));
  CHECK_EQ(vhi(&f, 0), two(0xfffffffe, 0xfffffffe));
  CHECK_EQ(f.st->fpsr, kIXC);
  conv_run(&f, 0x4e21c820, a, b);  // fcvtas v0.4s: ties away from zero (the 4s form of 0x0e21c820)
  CHECK_EQ(vlo(&f, 0), two(2, 3));
  CHECK_EQ(vhi(&f, 0), two(0xfffffffe, 0xfffffffd));
  conv_run(&f, 0x4ea1a820, a, b);  // fcvtps v0.4s: towards +infinity
  CHECK_EQ(vlo(&f, 0), two(2, 3));
  CHECK_EQ(vhi(&f, 0), two(0xffffffff, 0xfffffffe));
  conv_run(&f, 0x4e21b820, a, b);  // fcvtms v0.4s: towards -infinity
  CHECK_EQ(vlo(&f, 0), two(1, 2));
  CHECK_EQ(vhi(&f, 0), two(0xfffffffe, 0xfffffffd));
  fx_free(&f);
}

TEST_CASE("test_a_two_lane_form_clears_the_upper_half_and_an_exact_value_raises_nothing") {
  Fx f; fx_new(&f);
  conv_run(&f, 0x0e21c820, two(0x40000000, 0xc0400000), 0x3f8000003f800000);  // fcvtas v0.2s, v1.2s: 2.0, -3.0
  CHECK_EQ(vlo(&f, 0), two(2, 0xfffffffd));
  CHECK_EQ(vhi(&f, 0), 0);
  CHECK_EQ(f.st->fpsr, 0);
  fx_free(&f);
}

TEST_CASE("test_scvtf_and_ucvtf_round_to_nearest_even_and_flag_inexact_results") {
  Fx f; fx_new(&f);
  conv_run(&f, 0x4e21d820, two(1, 0xffffffff), two(0x01000001, 0));  // scvtf v0.4s, v1.4s: 1, -1, 16777217, 0
  CHECK_EQ(vlo(&f, 0), two(0x3f800000, 0xbf800000));
  CHECK_EQ(vhi(&f, 0), two(0x4b800000, 0));
  CHECK_EQ(f.st->fpsr, kIXC);
  conv_run(&f, 0x6e61d820, 0xffffffffffffffff, 3);  // ucvtf v0.2d, v1.2d
  CHECK_EQ(vlo(&f, 0), 0x43f0000000000000);
  CHECK_EQ(vhi(&f, 0), 0x4008000000000000);
  CHECK_EQ(f.st->fpsr, kIXC);
  fx_free(&f);
}

TEST_CASE("test_fixed_point_forms_scale_by_a_power_of_two") {
  Fx f; fx_new(&f);
  conv_run(&f, 0x4f3de420, two(8, 12), two(0xfffffffc, 1));  // scvtf v0.4s, v1.4s, #3
  CHECK_EQ(vlo(&f, 0), two(0x3f800000, 0x3fc00000));
  CHECK_EQ(vhi(&f, 0), two(0xbf000000, 0x3e000000));
  CHECK_EQ(f.st->fpsr, 0);
  conv_run(&f, 0x4f3dfc20, two(0x3f800000, 0xbf000000), two(0x4d800000, 0x3d800000));  // fcvtzs v0.4s, v1.4s, #3: 1.0, -0.5, 2^28, 0.0625
  CHECK_EQ(vlo(&f, 0), two(8, 0xfffffffc));
  CHECK_EQ(vhi(&f, 0), two(0x7fffffff, 0));
  CHECK_EQ(f.st->fpsr, kIOC | kIXC);
  conv_run(&f, 0x6f44fc20, 0x3ff0000000000000, 0x4030000000000000);  // fcvtzu v0.2d, v1.2d, #60: 1.0, 16.0
  CHECK_EQ(vlo(&f, 0), 0x1000000000000000);
  CHECK_EQ(vhi(&f, 0), 0xffffffffffffffff);
  CHECK_EQ(f.st->fpsr, kIOC);
  fx_free(&f);
}

TEST_CASE("test_half_precision_fixed_point_lanes_round_once_into_eleven_bits") {
  Fx f; fx_new(&f);
  conv_run(&f, 0x4f1ce420, 0x0000'7fff'fff8'0010, 0);  // scvtf v0.8h, v1.8h, #4: 16, -8, 32767
  CHECK_EQ(vlo(&f, 0) & 0xffffffffffff, 0x6800b8003c00);
  CHECK_EQ(vhi(&f, 0), 0);
  CHECK_EQ(f.st->fpsr, kIXC);
  conv_run(&f, 0x5f1dfc20, 0x3c00, 0);  // fcvtzs h0, h1, #3: 1.0
  CHECK_EQ(vlo(&f, 0), 8);
  CHECK_EQ(vhi(&f, 0), 0);
  fx_free(&f);
}

TEST_CASE("test_scalar_forms_write_one_lane_and_clear_the_rest") {
  Fx f; fx_new(&f);
  conv_run(&f, 0x5ee1b820, 0xc00599999999999a, 0x1234);  // fcvtzs d0, d1: -2.7
  CHECK_EQ(vlo(&f, 0), 0xfffffffffffffffe);
  CHECK_EQ(vhi(&f, 0), 0);
  CHECK_EQ(f.st->fpsr, kIXC);
  conv_run(&f, 0x5f3bfc20, 0xffffffff3fc00000, 0);  // fcvtzs s0, s1, #5: 1.5
  CHECK_EQ(vlo(&f, 0), 48);
  conv_run(&f, 0x5e21c820, 0x3f000000, 0);  // fcvtas s0, s1: 0.5
  CHECK_EQ(vlo(&f, 0), 1);
  conv_run(&f, 0x5f79e420, 0x0000000000000003, 0);  // scvtf d0, d1, #7: 3 / 128
  CHECK_EQ(vlo(&f, 0), 0x3f98000000000000);
  fx_free(&f);
}

TEST_CASE("test_fcvtl_widens_exactly_and_quiets_a_signalling_nan") {
  Fx f; fx_new(&f);
  conv_run(&f, 0x0e217820, 0x0001'c000'3c00'3c00, 0);  // fcvtl v0.4s, v1.4h: 1.0, 1.0, -2.0, min subnormal
  CHECK_EQ(vlo(&f, 0), two(0x3f800000, 0x3f800000));
  CHECK_EQ(vhi(&f, 0), two(0xc0000000, 0x33800000));
  CHECK_EQ(f.st->fpsr, 0);
  conv_run(&f, 0x0e217820, 0x0000'7c01'7c00'3c00, 0);  // 1.0, +inf, signalling NaN 0x7c01
  CHECK_EQ(vlo(&f, 0), two(0x3f800000, 0x7f800000));
  CHECK_EQ(vhi(&f, 0), two(0x7fc02000, 0));
  CHECK_EQ(f.st->fpsr, kIOC);
  conv_run(&f, 0x4e617820, 0, two(0x3f800000, 0xc0000000));  // fcvtl2 v0.2d, v1.4s: the upper two singles
  CHECK_EQ(vlo(&f, 0), 0x3ff0000000000000);
  CHECK_EQ(vhi(&f, 0), 0xc000000000000000);
  fx_free(&f);
}

TEST_CASE("test_fcvtn_rounds_to_nearest_even_and_flags_overflow_and_underflow") {
  Fx f; fx_new(&f);
  conv_run(&f, 0x0e216820, two(0x3f800000, 0x477ff000), two(0x33000000, 0x3f000000));  // fcvtn v0.4h, v1.4s: 1.0, 65520.0, 2^-25, 0.5
  CHECK_EQ(vlo(&f, 0), 0x3800'0000'7c00'3c00);
  CHECK_EQ(vhi(&f, 0), 0);
  CHECK_EQ(f.st->fpsr, kOFC | kIXC | kUFC);
  conv_run(&f, 0x4e616820, 0x3ff0000000000000, 0x7e37e43c8800759c, 0x1122334455667788, 0xaaaaaaaaaaaaaaaa);  // fcvtn2 v0.4s, v1.2d: 1.0, 1e300
  CHECK_EQ(vlo(&f, 0), 0x1122334455667788);
  CHECK_EQ(vhi(&f, 0), two(0x3f800000, 0x7f800000));
  CHECK_EQ(f.st->fpsr, kOFC | kIXC);
  fx_free(&f);
}

TEST_CASE("test_fcvtxn_rounds_to_odd") {
  Fx f; fx_new(&f);
  conv_run(&f, 0x2e616820, 0x3ff0000000000001, 0x7e37e43c8800759c);  // fcvtxn v0.2s, v1.2d: 1 + 2^-52 sticks into the last bit, 1e300 stays finite
  CHECK_EQ(vlo(&f, 0), two(0x3f800001, 0x7f7fffff));
  CHECK_EQ(vhi(&f, 0), 0);
  CHECK_EQ(f.st->fpsr, kOFC | kIXC);
  conv_run(&f, 0x7e616820, 0x3ff0000000000000, 0);  // fcvtxn s0, d1: 1.0 is exact
  CHECK_EQ(vlo(&f, 0), 0x3f800000);
  CHECK_EQ(f.st->fpsr, 0);
  fx_free(&f);
}

TEST_CASE("test_a_two_lane_double_form_in_a_64_bit_register_is_reserved") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0x0ee1b820);  // fcvtzs v0.1d, v1.1d
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  fx_free(&f);
}
