// Vector and scalar floating-point compares (FCMEQ, FCMGE, FCMGT, FACGE, FACGT, and the compares against zero) and the bitwise selects BSL and BIF.
#include <string.h>
#include "../core_fixture.h"

static const uint32_t kQnan32 = 0x7fc00000, kSnan32 = 0x7f800001, kOne32 = 0x3f800000, kTwo32 = 0x40000000, kNegOne32 = 0xbf800000;
static const uint64_t kQnan64 = 0x7ff8000000000000, kOne64 = 0x3ff0000000000000, kTwo64 = 0x4000000000000000;
static const uint64_t kNegOne64 = 0xbff0000000000000;
static const uint32_t kIOC = 1;

static void set_v(Fx *f, int r, uint64_t lo, uint64_t hi) {
  memcpy(f->st->v[r], &lo, 8);
  memcpy(f->st->v[r] + 8, &hi, 8);
}
static void set_s4(Fx *f, int r, uint32_t a, uint32_t b, uint32_t c, uint32_t d) { set_v(f, r, a | (uint64_t) b << 32, c | (uint64_t) d << 32); }

// One instruction with v1 and v2 as given and v0 as a dirty destination.
static void run1(Fx *f, uint32_t word) {
  put(f, kBase, word);
  f->st->pc = kBase;
  CHECK_EQ(armu_cpu_run(f->c, 1, ARMU_RUN_EXACT, &f->ev), ARMU_OK);
  CHECK_EQ(f->ev.kind, ARMU_EV_YIELD);
}

TEST_CASE("test_vec_fcmeq_gives_ones_in_the_lanes_that_are_equal") {
  Fx f; fx_new(&f);
  set_s4(&f, 1, kOne32, kTwo32, 0, 0x80000000); set_s4(&f, 2, kOne32, kOne32, 0x80000000, 0);
  set_v(&f, 0, ~0ull, ~0ull);
  run1(&f, 0x4e22e420);  // fcmeq v0.4s, v1.4s, v2.4s: +0 equals -0
  CHECK_EQ(vlo(&f, 0), 0x00000000ffffffff);
  CHECK_EQ(vhi(&f, 0), 0xffffffffffffffff);
  CHECK_EQ(f.st->fpsr, 0);
  fx_free(&f);
}

TEST_CASE("test_vec_fcmeq_2s_clears_the_upper_half_and_2d_compares_doubles") {
  Fx f; fx_new(&f);
  set_s4(&f, 1, kOne32, kTwo32, 7, 7); set_s4(&f, 2, kOne32, kOne32, 7, 7);
  set_v(&f, 0, 0, ~0ull);
  run1(&f, 0x0e22e420);  // fcmeq v0.2s, v1.2s, v2.2s
  CHECK_EQ(vlo(&f, 0), 0x00000000ffffffff);
  CHECK_EQ(vhi(&f, 0), 0);
  set_v(&f, 1, kOne64, kTwo64); set_v(&f, 2, kTwo64, kTwo64);
  run1(&f, 0x4e62e420);  // fcmeq v0.2d, v1.2d, v2.2d
  CHECK_EQ(vlo(&f, 0), 0);
  CHECK_EQ(vhi(&f, 0), ~0ull);
  fx_free(&f);
}

TEST_CASE("test_vec_fcmeq_raises_invalid_operation_on_a_signalling_nan_only") {
  Fx f; fx_new(&f);
  set_s4(&f, 1, kQnan32, kOne32, kOne32, kOne32); set_s4(&f, 2, kOne32, kOne32, kOne32, kOne32);
  run1(&f, 0x4e22e420);
  CHECK_EQ(vlo(&f, 0), 0xffffffff00000000);
  CHECK_EQ(f.st->fpsr, 0);
  set_s4(&f, 1, kOne32, kOne32, kOne32, kOne32); set_s4(&f, 2, kOne32, kOne32, kSnan32, kOne32);
  run1(&f, 0x4e22e420);
  CHECK_EQ(vlo(&f, 0), 0xffffffffffffffff);
  CHECK_EQ(vhi(&f, 0), 0xffffffff00000000);
  CHECK_EQ(f.st->fpsr, kIOC);
  fx_free(&f);
}

TEST_CASE("test_vec_fcmge_and_fcmgt_are_false_and_signal_on_any_nan") {
  Fx f; fx_new(&f);
  set_s4(&f, 1, kTwo32, kOne32, kQnan32, kOne32); set_s4(&f, 2, kOne32, kOne32, kOne32, kTwo32);
  run1(&f, 0x6e22e420);  // fcmge v0.4s, v1.4s, v2.4s
  CHECK_EQ(vlo(&f, 0), 0xffffffffffffffff);
  CHECK_EQ(vhi(&f, 0), 0x0000000000000000);
  CHECK_EQ(f.st->fpsr, kIOC);
  f.st->fpsr = 0;
  run1(&f, 0x6ea2e420);  // fcmgt v0.4s, v1.4s, v2.4s
  CHECK_EQ(vlo(&f, 0), 0x00000000ffffffff);
  CHECK_EQ(f.st->fpsr, kIOC);
  fx_free(&f);
}

TEST_CASE("test_vec_fcmgt_2d_orders_negative_values") {
  Fx f; fx_new(&f);
  set_v(&f, 1, kOne64, kNegOne64); set_v(&f, 2, kNegOne64, kOne64);
  run1(&f, 0x6ee2e420);  // fcmgt v0.2d, v1.2d, v2.2d
  CHECK_EQ(vlo(&f, 0), ~0ull);
  CHECK_EQ(vhi(&f, 0), 0);
  fx_free(&f);
}

TEST_CASE("test_vec_facge_and_facgt_compare_magnitudes") {
  Fx f; fx_new(&f);
  set_s4(&f, 1, kNegOne32, kNegOne32, kOne32, kOne32); set_s4(&f, 2, kOne32, kTwo32, kNegOne32, 0xc0000000);
  run1(&f, 0x6e22ec20);  // facge v0.4s, v1.4s, v2.4s
  CHECK_EQ(vlo(&f, 0), 0x00000000ffffffff);
  CHECK_EQ(vhi(&f, 0), 0x00000000ffffffff);
  run1(&f, 0x6ea2ec20);  // facgt v0.4s, v1.4s, v2.4s
  CHECK_EQ(vlo(&f, 0), 0);
  CHECK_EQ(vhi(&f, 0), 0);
  set_v(&f, 1, kNegOne64, kQnan64); set_v(&f, 2, kOne64, kOne64);
  run1(&f, 0x6e62ec20);  // facge v0.2d, v1.2d, v2.2d
  CHECK_EQ(vlo(&f, 0), ~0ull);
  CHECK_EQ(vhi(&f, 0), 0);
  CHECK_EQ(f.st->fpsr, kIOC);
  fx_free(&f);
}

TEST_CASE("test_vec_compares_against_zero") {
  Fx f; fx_new(&f);
  set_s4(&f, 1, kOne32, 0, 0x80000000, kNegOne32);
  run1(&f, 0x4ea0c820);  // fcmgt v0.4s, v1.4s, #0
  CHECK_EQ(vlo(&f, 0), 0x00000000ffffffff);  CHECK_EQ(vhi(&f, 0), 0);
  run1(&f, 0x6ea0c820);  // fcmge v0.4s, v1.4s, #0
  CHECK_EQ(vlo(&f, 0), ~0ull);  CHECK_EQ(vhi(&f, 0), 0xffffffff);
  run1(&f, 0x4ea0d820);  // fcmeq v0.4s, v1.4s, #0
  CHECK_EQ(vlo(&f, 0), 0xffffffff00000000);  CHECK_EQ(vhi(&f, 0), 0xffffffff);
  run1(&f, 0x6ea0d820);  // fcmle v0.4s, v1.4s, #0
  CHECK_EQ(vlo(&f, 0), 0xffffffff00000000);  CHECK_EQ(vhi(&f, 0), 0xffffffffffffffff);
  run1(&f, 0x4ea0e820);  // fcmlt v0.4s, v1.4s, #0
  CHECK_EQ(vlo(&f, 0), 0);  CHECK_EQ(vhi(&f, 0), 0xffffffff00000000);
  CHECK_EQ(f.st->fpsr, 0);
  fx_free(&f);
}

TEST_CASE("test_vec_compares_against_zero_signal_on_nan_except_fcmeq") {
  Fx f; fx_new(&f);
  set_s4(&f, 1, kQnan32, kQnan32, kQnan32, kQnan32);
  run1(&f, 0x4ea0d820);  // fcmeq v0.4s, v1.4s, #0
  CHECK_EQ(vlo(&f, 0), 0);  CHECK_EQ(f.st->fpsr, 0);
  run1(&f, 0x6ea0d820);  // fcmle v0.4s, v1.4s, #0
  CHECK_EQ(vlo(&f, 0), 0);  CHECK_EQ(f.st->fpsr, kIOC);
  f.st->fpsr = 0;
  set_v(&f, 1, kQnan64, 0);
  run1(&f, 0x6ee0c820);  // fcmge v0.2d, v1.2d, #0
  CHECK_EQ(vlo(&f, 0), 0);  CHECK_EQ(vhi(&f, 0), ~0ull);  CHECK_EQ(f.st->fpsr, kIOC);
  fx_free(&f);
}

TEST_CASE("test_scalar_compares_write_one_lane_and_clear_the_rest") {
  Fx f; fx_new(&f);
  set_s4(&f, 1, kTwo32, 5, 6, 7); set_s4(&f, 2, kOne32, 5, 6, 7);
  set_v(&f, 0, ~0ull, ~0ull);
  run1(&f, 0x7ea2e420);  // fcmgt s0, s1, s2
  CHECK_EQ(vlo(&f, 0), 0xffffffff);  CHECK_EQ(vhi(&f, 0), 0);
  set_v(&f, 1, kOne64, 9); set_v(&f, 2, kOne64, 9);
  run1(&f, 0x5e62e420);  // fcmeq d0, d1, d2
  CHECK_EQ(vlo(&f, 0), ~0ull);  CHECK_EQ(vhi(&f, 0), 0);
  run1(&f, 0x7e62ec20);  // facge d0, d1, d2
  CHECK_EQ(vlo(&f, 0), ~0ull);
  run1(&f, 0x7ee2ec20);  // facgt d0, d1, d2
  CHECK_EQ(vlo(&f, 0), 0);
  run1(&f, 0x7e62e420);  // fcmge d0, d1, d2
  CHECK_EQ(vlo(&f, 0), ~0ull);
  fx_free(&f);
}

TEST_CASE("test_scalar_compares_against_zero") {
  Fx f; fx_new(&f);
  set_s4(&f, 1, kNegOne32, 1, 1, 1);
  set_v(&f, 0, ~0ull, ~0ull);
  run1(&f, 0x5ea0e820);  // fcmlt s0, s1, #0
  CHECK_EQ(vlo(&f, 0), 0xffffffff);  CHECK_EQ(vhi(&f, 0), 0);
  run1(&f, 0x7ea0d820);  // fcmle s0, s1, #0
  CHECK_EQ(vlo(&f, 0), 0xffffffff);
  run1(&f, 0x5ea0c820);  // fcmgt s0, s1, #0
  CHECK_EQ(vlo(&f, 0), 0);
  run1(&f, 0x7ea0c820);  // fcmge s0, s1, #0
  CHECK_EQ(vlo(&f, 0), 0);
  run1(&f, 0x5ea0d820);  // fcmeq s0, s1, #0
  CHECK_EQ(vlo(&f, 0), 0);
  set_v(&f, 1, kNegOne64, 0);
  run1(&f, 0x5ee0e820);  // fcmlt d0, d1, #0
  CHECK_EQ(vlo(&f, 0), ~0ull);  CHECK_EQ(vhi(&f, 0), 0);
  fx_free(&f);
}

TEST_CASE("test_bsl_selects_with_the_destination_and_bif_inserts_where_the_mask_is_clear") {
  Fx f; fx_new(&f);
  set_v(&f, 0, 0xff00ff00ff00ff00, 0x0f0f0f0f0f0f0f0f); set_v(&f, 1, 0x1111111111111111, 0x3333333333333333); set_v(&f, 2, 0x2222222222222222, 0x4444444444444444);
  run1(&f, 0x6e621c20);  // bsl v0.16b, v1.16b, v2.16b
  CHECK_EQ(vlo(&f, 0), 0x1122112211221122);
  CHECK_EQ(vhi(&f, 0), 0x4343434343434343);
  set_v(&f, 0, 0xff00ff00ff00ff00, 0x0f0f0f0f0f0f0f0f); set_v(&f, 2, 0xf0f0f0f0f0f0f0f0, 0x00ff00ff00ff00ff);
  run1(&f, 0x6ee21c20);  // bif v0.16b, v1.16b, v2.16b
  CHECK_EQ(vlo(&f, 0), 0xf101f101f101f101);
  CHECK_EQ(vhi(&f, 0), 0x330f330f330f330f);
  fx_free(&f);
}

TEST_CASE("test_bsl_and_bif_of_8_bytes_clear_the_upper_half") {
  Fx f; fx_new(&f);
  set_v(&f, 0, ~0ull, ~0ull); set_v(&f, 1, 0, ~0ull); set_v(&f, 2, ~0ull, ~0ull);
  run1(&f, 0x2e621c20);  // bsl v0.8b, v1.8b, v2.8b
  CHECK_EQ(vlo(&f, 0), 0);  CHECK_EQ(vhi(&f, 0), 0);
  set_v(&f, 0, ~0ull, ~0ull);
  run1(&f, 0x2ee21c20);  // bif v0.8b, v1.8b, v2.8b
  CHECK_EQ(vlo(&f, 0), ~0ull);  CHECK_EQ(vhi(&f, 0), 0);
  fx_free(&f);
}

TEST_CASE("test_vec_fp_compare_with_2d_and_a_64_bit_vector_is_reserved") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0x0e62e420);  // fcmeq v0.1d: reserved
  f.st->pc = kBase;
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind == ARMU_EV_YIELD, 0);
  fx_free(&f);
}
