// FP maximum and minimum: FMAX, FMIN, FMAXNM, FMINNM as scalar, vector, pairwise (vector and scalar) and across-lanes forms, with the FPSR.IOC flag and the NaN rules.
#include "../core_fixture.h"

static const uint64_t kQnan = 0x7fc00000, kSnan = 0x7f800001, kQnanD = 0x7ff8000000000000, kSnanD = 0x7ff0000000000001;

// One instruction at kBase with v1 = (n_lo, n_hi) and v2 = (m_lo, m_hi); v0 starts as all ones to show what the instruction overwrites.
static void run1(Fx *f, uint32_t word, uint64_t n_lo, uint64_t n_hi, uint64_t m_lo, uint64_t m_hi) {
  put(f, kBase, word);
  memset(f->st->v[0], 0xff, 16);
  memcpy(f->st->v[1], &n_lo, 8); memcpy(f->st->v[1] + 8, &n_hi, 8);
  memcpy(f->st->v[2], &m_lo, 8); memcpy(f->st->v[2] + 8, &m_hi, 8);
  f->st->pc = kBase;
  f->st->fpsr = 0;
  run_words(f, 1);
}

TEST_CASE("test_scalar_fmax_and_fmin_pick_the_larger_and_the_smaller") {
  Fx f; fx_new(&f);
  run1(&f, 0x1e224820, 0xdeadbeef3f800000, 0, 0xcafe000040000000, 0);  // fmax s0, s1, s2: 1.0, 2.0
  CHECK_EQ(vlo(&f, 0), 0x40000000); CHECK_EQ(vhi(&f, 0), 0); CHECK_EQ(f.st->fpsr, 0);
  run1(&f, 0x1e225820, 0x3f800000, 0, 0x40000000, 0);  // fmin s0, s1, s2
  CHECK_EQ(vlo(&f, 0), 0x3f800000);
  run1(&f, 0x1e624820, 0x3ff0000000000000, 0, 0xc000000000000000, 0);  // fmax d0, d1, d2: 1.0, -2.0
  CHECK_EQ(vlo(&f, 0), 0x3ff0000000000000);
  run1(&f, 0x1e625820, 0x3ff0000000000000, 0, 0xc000000000000000, 0);  // fmin d0, d1, d2
  CHECK_EQ(vlo(&f, 0), 0xc000000000000000); CHECK_EQ(vhi(&f, 0), 0);
  fx_free(&f);
}

TEST_CASE("test_fmax_orders_negative_zero_below_positive_zero_in_both_operand_orders") {
  Fx f; fx_new(&f);
  run1(&f, 0x1e224820, 0x80000000, 0, 0, 0);  // fmax s0, s1, s2: -0, +0
  CHECK_EQ(vlo(&f, 0), 0);
  run1(&f, 0x1e224820, 0, 0, 0x80000000, 0);
  CHECK_EQ(vlo(&f, 0), 0);
  run1(&f, 0x1e225820, 0, 0, 0x80000000, 0);  // fmin
  CHECK_EQ(vlo(&f, 0), 0x80000000);
  run1(&f, 0x1e227820, 0x80000000, 0, 0, 0);  // fminnm
  CHECK_EQ(vlo(&f, 0), 0x80000000);
  fx_free(&f);
}

TEST_CASE("test_fmax_and_fmin_return_a_quiet_nan_and_fmaxnm_and_fminnm_return_the_number") {
  Fx f; fx_new(&f);
  run1(&f, 0x1e224820, kQnan | 5, 0, 0x3f800000, 0);  // fmax s0, s1, s2: qnan, 1.0
  CHECK_EQ(vlo(&f, 0), kQnan | 5); CHECK_EQ(f.st->fpsr, 0);
  run1(&f, 0x1e226820, kQnan | 5, 0, 0x3f800000, 0);  // fmaxnm
  CHECK_EQ(vlo(&f, 0), 0x3f800000); CHECK_EQ(f.st->fpsr, 0);
  run1(&f, 0x1e227820, 0xbf800000, 0, kQnan | 5, 0);  // fminnm: -1.0, qnan
  CHECK_EQ(vlo(&f, 0), 0xbf800000);
  run1(&f, 0x1e226820, kQnan | 5, 0, kQnan | 6, 0);  // fmaxnm of two quiet nans: the first
  CHECK_EQ(vlo(&f, 0), kQnan | 5);
  fx_free(&f);
}

TEST_CASE("test_a_signalling_nan_raises_invalid_operation_and_wins_over_a_quiet_one") {
  Fx f; fx_new(&f);
  run1(&f, 0x1e224820, kQnan | 5, 0, kSnan, 0);  // fmax s0, s1, s2: qnan, snan
  CHECK_EQ(vlo(&f, 0), kSnan | 0x400000); CHECK_EQ(f.st->fpsr, 1);
  run1(&f, 0x1e226820, kSnan, 0, 0x3f800000, 0);  // fmaxnm: snan, 1.0
  CHECK_EQ(vlo(&f, 0), kSnan | 0x400000); CHECK_EQ(f.st->fpsr, 1);
  run1(&f, 0x1e627820, 0x3ff0000000000000, 0, kSnanD, 0);  // fminnm d0, d1, d2
  CHECK_EQ(vlo(&f, 0), kQnanD | 1); CHECK_EQ(f.st->fpsr, 1);
  fx_free(&f);
}

TEST_CASE("test_vector_forms_work_lane_by_lane_and_the_64_bit_form_clears_the_upper_half") {
  Fx f; fx_new(&f);
  run1(&f, 0x4e22f420, 0x400000003f800000, 0xc0800000bf800000, 0x3f80000040000000, 0xbf800000c0000000);  // fmax v0.4s, v1.4s, v2.4s
  CHECK_EQ(vlo(&f, 0), 0x4000000040000000); CHECK_EQ(vhi(&f, 0), 0xbf800000bf800000);
  run1(&f, 0x0ea2f420, 0x400000003f800000, 0, 0x3f80000040000000, 0);  // fmin v0.2s, v1.2s, v2.2s
  CHECK_EQ(vlo(&f, 0), 0x3f8000003f800000); CHECK_EQ(vhi(&f, 0), 0);
  run1(&f, 0x4e62c420, 0x3ff0000000000000, 0x7ff8000000000001, 0x4000000000000000, 0x3ff0000000000000);  // fmaxnm v0.2d, v1.2d, v2.2d
  CHECK_EQ(vlo(&f, 0), 0x4000000000000000); CHECK_EQ(vhi(&f, 0), 0x3ff0000000000000);
  run1(&f, 0x4ea2c420, kQnan | (kSnan << 32), 0, 0x3f800000 | (0x3f800000ull << 32), 0);  // fminnm v0.4s: lane 1 is a signalling nan
  CHECK_EQ(vlo(&f, 0) >> 32, kSnan | 0x400000); CHECK_EQ(vlo(&f, 0) & 0xffffffff, 0x3f800000); CHECK_EQ(f.st->fpsr, 1);
  fx_free(&f);
}

TEST_CASE("test_pairwise_vector_forms_combine_neighbours_of_vn_then_of_vm") {
  Fx f; fx_new(&f);
  run1(&f, 0x6e22f420, 0x400000003f800000, 0x40a0000040400000, 0x3f80000040000000, 0xbf800000c0000000);  // fmaxp v0.4s, v1.4s, v2.4s
  CHECK_EQ(vlo(&f, 0), 0x40a0000040000000); CHECK_EQ(vhi(&f, 0), 0xbf80000040000000);
  run1(&f, 0x6ea2f420, 0x400000003f800000, 0x40a0000040400000, 0x3f80000040000000, 0xbf800000c0000000);  // fminp v0.4s, v1.4s, v2.4s
  CHECK_EQ(vlo(&f, 0), 0x404000003f800000); CHECK_EQ(vhi(&f, 0), 0xc00000003f800000);
  run1(&f, 0x2e22c420, 0x400000003f800000, 0, 0x3f80000040000000, 0);  // fmaxnmp v0.2s, v1.2s, v2.2s
  CHECK_EQ(vlo(&f, 0), 0x4000000040000000); CHECK_EQ(vhi(&f, 0), 0);
  run1(&f, 0x6ee2c420, 0x7ff8000000000001, 0x4000000000000000, 0x3ff0000000000000, 0x7ff8000000000002);  // fminnmp v0.2d, v1.2d, v2.2d
  CHECK_EQ(vlo(&f, 0), 0x4000000000000000); CHECK_EQ(vhi(&f, 0), 0x3ff0000000000000);
  fx_free(&f);
}

TEST_CASE("test_scalar_pairwise_forms_reduce_the_two_lanes_of_vn") {
  Fx f; fx_new(&f);
  run1(&f, 0x7e30f820, 0x404000003f800000, 0, 0, 0);  // fmaxp s0, v1.2s: 1.0, 3.0
  CHECK_EQ(vlo(&f, 0), 0x40400000); CHECK_EQ(vhi(&f, 0), 0);
  run1(&f, 0x7ef0c820, 0x7ff8000000000001, 0x4000000000000000, 0, 0);  // fminnmp d0, v1.2d: qnan, 2.0
  CHECK_EQ(vlo(&f, 0), 0x4000000000000000); CHECK_EQ(vhi(&f, 0), 0);
  run1(&f, 0x7eb0f820, 0x7fc00005 | (0x3f800000ull << 32), 0, 0, 0);  // fminp s0, v1.2s: qnan, 1.0
  CHECK_EQ(vlo(&f, 0), 0x7fc00005);
  fx_free(&f);
}

TEST_CASE("test_across_lanes_forms_reduce_in_halves_and_keep_the_first_nan") {
  Fx f; fx_new(&f);
  run1(&f, 0x6e30f820, 0x40a000003f800000, 0x4000000040400000, 0, 0);  // fmaxv s0, v1.4s: 1, 5, 3, 2
  CHECK_EQ(vlo(&f, 0), 0x40a00000); CHECK_EQ(vhi(&f, 0), 0);
  run1(&f, 0x6eb0f820, 0x40a000003f800000, 0x4000000040400000, 0, 0);  // fminv
  CHECK_EQ(vlo(&f, 0), 0x3f800000);
  run1(&f, 0x6e30c820, 0x400000007fc00001, 0, 0, 0);  // fmaxnmv s0, v1.4s: qnan, 2.0, 0, 0
  CHECK_EQ(vlo(&f, 0), 0x40000000);
  run1(&f, 0x6e30f820, 0x3f8000007fc00005, 0x7fc000077f800001, 0, 0);  // fmaxv: qnan5, 1.0, snan, qnan7
  CHECK_EQ(vlo(&f, 0), 0x7fc00005); CHECK_EQ(f.st->fpsr, 1);
  fx_free(&f);
}
