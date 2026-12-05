// Half precision on vectors: arithmetic, pairwise, across lanes, compares, by element, FMOV immediate, and FMLAL, FMLSL, FMLAL2, FMLSL2 (FEAT_FHM). v0 is the destination, v1 and v2 the operands.
#include "../core_fixture.h"

struct V { uint64_t lo, hi; };
static const uint64_t kJunk = 0xdeadbeefcafebabe;
static const uint32_t kIOC = 1, kDZC = 2, kOFC = 4, kIXC = 16;
static const uint64_t kInf = 0x7c00, kQnan = 0x7e00, kSnan = 0x7c01, kNeg = 0x8000, kOne = 0x3c00, kTwo = 0x4000, kThree = 0x4200;

// Eight halves, lane 0 first.
static V hv(uint64_t a, uint64_t b, uint64_t c, uint64_t d, uint64_t e, uint64_t f, uint64_t g, uint64_t h) {
  return V{a | b << 16 | c << 32 | d << 48, e | f << 16 | g << 32 | h << 48};
}
static V all(uint64_t h) { return hv(h, h, h, h, h, h, h, h); }
static const V kOnes = {~0ull, ~0ull};
static const V kEight = hv(0x3c00, 0x4000, 0x4200, 0x4400, 0x4500, 0x4600, 0x4700, 0x4800);  // 1 to 8

static void setv(Fx *f, int r, V v) { memcpy(f->st->v[r], &v.lo, 8); memcpy(f->st->v[r] + 8, &v.hi, 8); }
static void vrun(Fx *f, uint32_t word, V d, V n, V m) {
  put(f, kBase, word);
  setv(f, 0, d); setv(f, 1, n); setv(f, 2, m);
  f->st->fpsr = 0;
  f->st->pc = kBase;
  run_words(f, 1);
}
#define CHECK_V(f, r, v) do { CHECK_EQ(vlo(f, r), (v).lo); CHECK_EQ(vhi(f, r), (v).hi); } while (0)

TEST_CASE("test_half_vector_add_and_sub_work_on_each_lane_and_a_4h_form_clears_the_top") {
  Fx f; fx_new(&f);
  vrun(&f, 0x4e421420, kOnes, kEight, all(kOne));  // fadd v0.8h, v1.8h, v2.8h
  CHECK_V(&f, 0, hv(0x4000, 0x4200, 0x4400, 0x4500, 0x4600, 0x4700, 0x4800, 0x4880)); CHECK_EQ(f.st->fpsr, 0);
  vrun(&f, 0x4ec21420, kOnes, kEight, all(kOne));  // fsub v0.8h, v1.8h, v2.8h
  CHECK_V(&f, 0, hv(0, 0x3c00, 0x4000, 0x4200, 0x4400, 0x4500, 0x4600, 0x4700));
  vrun(&f, 0x0e421420, kOnes, kEight, all(kOne));  // fadd v0.4h, v1.4h, v2.4h
  CHECK_EQ(vlo(&f, 0), hv(0x4000, 0x4200, 0x4400, 0x4500, 0, 0, 0, 0).lo); CHECK_EQ(vhi(&f, 0), 0);
  fx_free(&f);
}

TEST_CASE("test_half_vector_flags_accumulate_over_the_lanes") {
  Fx f; fx_new(&f);
  vrun(&f, 0x4e421420, kOnes, hv(0x7bff, kOne, 0, 0, 0, 0, 0, 0), hv(0x7bff, 0x1000, 0, 0, 0, 0, 0, 0));  // fadd: overflow in lane 0, 1 + 2^-11 in lane 1
  CHECK_EQ(vlo(&f, 0) & 0xffffffff, kInf | kOne << 16); CHECK_EQ(f.st->fpsr, kOFC | kIXC);
  fx_free(&f);
}

TEST_CASE("test_half_vector_mul_div_and_mulx") {
  Fx f; fx_new(&f);
  vrun(&f, 0x6e421c20, kOnes, hv(0x4000, 0x4200, 0x3800, 0xbc00, 0, 0, 0, 0), hv(0x4400, 0x4200, 0x4400, 0x4000, 0, 0, 0, 0));  // fmul v0.8h
  CHECK_EQ(vlo(&f, 0), hv(0x4800, 0x4880, 0x4000, 0xc000, 0, 0, 0, 0).lo); CHECK_EQ(f.st->fpsr, 0);
  vrun(&f, 0x6e421c20, kOnes, hv(0, 0, 0, 0, 0, 0, 0, 0), all(kInf));  // 0 * inf
  CHECK_V(&f, 0, all(kQnan)); CHECK_EQ(f.st->fpsr, kIOC);
  vrun(&f, 0x6e423c20, kOnes, hv(kOne, kOne, 0, kOne, 0, 0, 0, 0), hv(kThree, 0, 0, kTwo, kOne, kOne, kOne, kOne));  // fdiv v0.8h
  CHECK_EQ(vlo(&f, 0), hv(0x3555, kInf, kQnan, 0x3800, 0, 0, 0, 0).lo); CHECK_EQ(f.st->fpsr, kIXC | kDZC | kIOC);
  vrun(&f, 0x4e421c20, kOnes, hv(0, kNeg, kTwo, 0, 0, 0, 0, 0), hv(kInf, kInf, kThree, kOne, 0, 0, 0, 0));  // fmulx v0.8h: 0 * inf is 2
  CHECK_EQ(vlo(&f, 0), hv(kTwo, 0xc000, 0x4600, 0, 0, 0, 0, 0).lo); CHECK_EQ(f.st->fpsr, 0);
  vrun(&f, 0x5e421c20, kOnes, V{kJunk << 16 | 0, 0}, V{kJunk << 16 | kInf, 0});  // fmulx h0, h1, h2
  CHECK_EQ(vlo(&f, 0), kTwo); CHECK_EQ(vhi(&f, 0), 0);
  fx_free(&f);
}

TEST_CASE("test_half_vector_max_and_min_and_their_number_forms_treat_a_quiet_nan_differently") {
  Fx f; fx_new(&f);
  V n = hv(kOne, kQnan, kNeg, kTwo, 0, 0, 0, 0), m = hv(kTwo, kOne, 0, kQnan, 0, 0, 0, 0);
  vrun(&f, 0x4e423420, kOnes, n, m);  // fmax v0.8h: a NaN wins, -0 < +0
  CHECK_EQ(vlo(&f, 0), hv(kTwo, kQnan, 0, kQnan, 0, 0, 0, 0).lo); CHECK_EQ(f.st->fpsr, 0);
  vrun(&f, 0x4ec23420, kOnes, n, m);  // fmin v0.8h
  CHECK_EQ(vlo(&f, 0), hv(kOne, kQnan, kNeg, kQnan, 0, 0, 0, 0).lo);
  vrun(&f, 0x4e420420, kOnes, n, m);  // fmaxnm v0.8h: a number wins over a quiet NaN
  CHECK_EQ(vlo(&f, 0), hv(kTwo, kOne, 0, kTwo, 0, 0, 0, 0).lo);
  vrun(&f, 0x4ec20420, kOnes, n, m);  // fminnm v0.8h
  CHECK_EQ(vlo(&f, 0), hv(kOne, kOne, kNeg, kTwo, 0, 0, 0, 0).lo);
  vrun(&f, 0x4e423420, kOnes, hv(kSnan, 0, 0, 0, 0, 0, 0, 0), all(kOne));  // a signalling NaN is quieted and raises Invalid Operation
  CHECK_EQ(vlo(&f, 0) & 0xffff, 0x7e01); CHECK_EQ(f.st->fpsr, kIOC);
  fx_free(&f);
}

TEST_CASE("test_half_pairwise_forms_read_the_pairs_of_vn_then_those_of_vm") {
  Fx f; fx_new(&f);
  V m = hv(kOne, kOne, kTwo, kTwo, kThree, kThree, 0x4400, 0x4400);
  vrun(&f, 0x6e421420, kOnes, kEight, m);  // faddp v0.8h, v1.8h, v2.8h
  CHECK_V(&f, 0, hv(0x4200, 0x4700, 0x4980, 0x4b80, 0x4000, 0x4400, 0x4600, 0x4800));
  vrun(&f, 0x2e421420, kOnes, kEight, m);  // faddp v0.4h, v1.4h, v2.4h
  CHECK_EQ(vlo(&f, 0), hv(0x4200, 0x4700, 0x4000, 0x4400, 0, 0, 0, 0).lo); CHECK_EQ(vhi(&f, 0), 0);
  vrun(&f, 0x6e423420, kOnes, hv(kQnan, kOne, 0x4500, kTwo, 0, 0, 0, 0), all(kOne));  // fmaxp v0.8h: a NaN propagates
  CHECK_EQ(vlo(&f, 0) & 0xffffffff, kQnan | 0x4500 << 16);
  vrun(&f, 0x6ec20420, kOnes, hv(kQnan, 0x4500, kTwo, kQnan, 0, 0, 0, 0), all(kOne));  // fminnmp v0.8h: a number wins
  CHECK_EQ(vlo(&f, 0) & 0xffffffff, 0x4500 | kTwo << 16);
  fx_free(&f);
}

TEST_CASE("test_half_scalar_pair_forms_clear_the_rest_of_the_register") {
  Fx f; fx_new(&f);
  vrun(&f, 0x5e30d820, kOnes, V{kOne | kTwo << 16 | kJunk << 32, kJunk}, kOnes);  // faddp h0, v1.2h
  CHECK_EQ(vlo(&f, 0), kThree); CHECK_EQ(vhi(&f, 0), 0);
  vrun(&f, 0x5e30c820, kOnes, V{kQnan | kTwo << 16, 0}, kOnes);  // fmaxnmp h0, v1.2h
  CHECK_EQ(vlo(&f, 0), kTwo); CHECK_EQ(vhi(&f, 0), 0);
  vrun(&f, 0x5eb0f820, kOnes, V{kThree | kTwo << 16, 0}, kOnes);  // fminp h0, v1.2h
  CHECK_EQ(vlo(&f, 0), kTwo);
  fx_free(&f);
}

TEST_CASE("test_half_across_lanes_reduce_the_vector_to_one_half") {
  Fx f; fx_new(&f);
  V v = hv(0x4200, 0x3c00, 0x4400, 0x3c00, 0x4500, 0x4880, 0x4000, 0x4600);  // 3 1 4 1 5 9 2 6
  vrun(&f, 0x4e30f820, kOnes, v, kOnes);  // fmaxv h0, v1.8h
  CHECK_EQ(vlo(&f, 0), 0x4880); CHECK_EQ(vhi(&f, 0), 0);
  vrun(&f, 0x0e30f820, kOnes, v, kOnes);  // fmaxv h0, v1.4h
  CHECK_EQ(vlo(&f, 0), 0x4400);
  vrun(&f, 0x4eb0f820, kOnes, v, kOnes);  // fminv h0, v1.8h
  CHECK_EQ(vlo(&f, 0), kOne);
  vrun(&f, 0x0eb0c820, kOnes, v, kOnes);  // fminnmv h0, v1.4h
  CHECK_EQ(vlo(&f, 0), kOne);
  V q = hv(0x4200, 0x3c00, 0x4400, kQnan, 0x4500, 0x4880, 0x4000, 0x4600);
  vrun(&f, 0x4e30f820, kOnes, q, kOnes);  // fmaxv: the NaN wins
  CHECK_EQ(vlo(&f, 0), kQnan); CHECK_EQ(f.st->fpsr, 0);
  vrun(&f, 0x4e30c820, kOnes, q, kOnes);  // fmaxnmv: the NaN is ignored
  CHECK_EQ(vlo(&f, 0), 0x4880);
  vrun(&f, 0x4e30f820, kOnes, hv(0x4200, 0x3c00, kSnan, 0x3c00, 0x4500, 0x4880, 0x4000, 0x4600), kOnes);
  CHECK_EQ(vlo(&f, 0), 0x7e01); CHECK_EQ(f.st->fpsr, kIOC);
  fx_free(&f);
}

TEST_CASE("test_half_vector_and_scalar_compares_give_all_ones_or_zero") {
  Fx f; fx_new(&f);
  V n = hv(kOne, kTwo, kThree, kQnan, 0, kNeg, kInf, 0xbc00), m = hv(kOne, kOne, 0x4400, kOne, kNeg, 0, kInf, 0xc000);
  const uint64_t T = 0xffff;
  vrun(&f, 0x4e422420, kOnes, n, m);  // fcmeq v0.8h: a quiet NaN raises nothing
  CHECK_V(&f, 0, hv(T, 0, 0, 0, T, T, T, 0)); CHECK_EQ(f.st->fpsr, 0);
  vrun(&f, 0x6e422420, kOnes, n, m);  // fcmge v0.8h: any NaN is Invalid Operation
  CHECK_V(&f, 0, hv(T, T, 0, 0, T, T, T, T)); CHECK_EQ(f.st->fpsr, kIOC);
  vrun(&f, 0x6ec22420, kOnes, n, m);  // fcmgt v0.8h
  CHECK_V(&f, 0, hv(0, T, 0, 0, 0, 0, 0, T)); CHECK_EQ(f.st->fpsr, kIOC);
  vrun(&f, 0x6e422c20, kOnes, n, m);  // facge v0.8h
  CHECK_V(&f, 0, hv(T, T, 0, 0, T, T, T, 0));
  vrun(&f, 0x6ec22c20, kOnes, n, m);  // facgt v0.8h
  CHECK_V(&f, 0, hv(0, T, 0, 0, 0, 0, 0, 0));
  vrun(&f, 0x7ec22420, kOnes, V{kTwo | kJunk << 16, 0}, V{kOne, 0});  // fcmgt h0, h1, h2
  CHECK_EQ(vlo(&f, 0), T); CHECK_EQ(vhi(&f, 0), 0);
  vrun(&f, 0x7e422c20, kOnes, V{kNeg | kOne, 0}, V{kTwo, 0});  // facge h0, h1, h2: |-1| < 2
  CHECK_EQ(vlo(&f, 0), 0);
  fx_free(&f);
}

TEST_CASE("test_half_fabd_frecps_and_frsqrts") {
  Fx f; fx_new(&f);
  vrun(&f, 0x6ec21420, kOnes, kEight, all(kThree));  // fabd v0.8h
  CHECK_V(&f, 0, hv(0x4000, 0x3c00, 0, 0x3c00, 0x4000, 0x4200, 0x4400, 0x4500)); CHECK_EQ(f.st->fpsr, 0);
  vrun(&f, 0x7ec21420, kOnes, V{0xc000 | kJunk << 16, 0}, V{kThree, 0});  // fabd h0, h1, h2: |-2 - 3|
  CHECK_EQ(vlo(&f, 0), 0x4500); CHECK_EQ(vhi(&f, 0), 0);
  vrun(&f, 0x4e423c20, kOnes, hv(kOne, 0, kTwo, 0, 0, 0, 0, 0), hv(0x3800, kInf, kOne, 0, 0, 0, 0, 0));  // frecps v0.8h: 2 - n * m
  CHECK_EQ(vlo(&f, 0) & 0xffffffffffff, 0x3e00 | kTwo << 16 | 0ull << 32); CHECK_EQ(f.st->fpsr, 0);
  vrun(&f, 0x4ec23c20, kOnes, hv(kOne, 0, kThree, 0, 0, 0, 0, 0), hv(kOne, kInf, kOne, 0, 0, 0, 0, 0));  // frsqrts v0.8h: (3 - n * m) / 2
  CHECK_EQ(vlo(&f, 0) & 0xffffffffffff, 0x3c00 | 0x3e00 << 16 | 0ull << 32); CHECK_EQ(f.st->fpsr, 0);
  vrun(&f, 0x5e423c20, kOnes, V{kOne | kJunk << 16, 0}, V{0x3800, 0});  // frecps h0, h1, h2
  CHECK_EQ(vlo(&f, 0), 0x3e00); CHECK_EQ(vhi(&f, 0), 0);
  fx_free(&f);
}

TEST_CASE("test_half_fmla_and_fmls_round_once") {
  Fx f; fx_new(&f);
  vrun(&f, 0x4e420c20, all(kOne), all(kTwo), all(kThree));  // fmla v0.8h: 1 + 2 * 3
  CHECK_V(&f, 0, all(0x4700));
  vrun(&f, 0x4ec20c20, all(kOne), all(kTwo), all(kThree));  // fmls v0.8h: 1 - 2 * 3
  CHECK_V(&f, 0, all(0xc500));
  vrun(&f, 0x4e420c20, all(0xbc02), all(0x3c01), all(0x3c01));  // (1 + 2^-10)^2 - (1 + 2^-9) is 2^-20, exact only without an intermediate rounding
  CHECK_V(&f, 0, all(0x0010)); CHECK_EQ(f.st->fpsr, 0);
  fx_free(&f);
}

TEST_CASE("test_half_by_element_forms_use_one_element_of_vm") {
  Fx f; fx_new(&f);
  V m = hv(0, 0, 0, 0x4400, 0, kThree, 0x4000, 0x4000);  // element 3 is 4, 5 is 3, 6 and 7 are 2
  vrun(&f, 0x4f121820, all(kOne), kEight, m);  // fmla v0.8h, v1.8h, v2.h[5]
  CHECK_V(&f, 0, hv(0x4400, 0x4700, 0x4900, 0x4a80, 0x4c00, 0x4cc0, 0x4d80, 0x4e40));
  vrun(&f, 0x0f325820, all(0x4900), kEight, m);  // fmls v0.4h, v1.4h, v2.h[7]
  CHECK_EQ(vlo(&f, 0), hv(0x4800, 0x4600, 0x4400, 0x4000, 0, 0, 0, 0).lo); CHECK_EQ(vhi(&f, 0), 0);
  vrun(&f, 0x5f321020, V{kOne | kJunk << 16, kJunk}, V{kTwo | kJunk << 16, 0}, m);  // fmla h0, h1, v2.h[3]
  CHECK_EQ(vlo(&f, 0), 0x4880); CHECK_EQ(vhi(&f, 0), 0);
  vrun(&f, 0x4f129820, kOnes, kEight, m);  // fmul v0.8h, v1.8h, v2.h[5]
  CHECK_V(&f, 0, hv(0x4200, 0x4600, 0x4880, 0x4a00, 0x4b80, 0x4c80, 0x4d40, 0x4e00));
  vrun(&f, 0x5f229820, kOnes, V{0x3e00 | kJunk << 16, 0}, m);  // fmul h0, h1, v2.h[6]
  CHECK_EQ(vlo(&f, 0), kThree); CHECK_EQ(vhi(&f, 0), 0);
  vrun(&f, 0x6f129020, kOnes, hv(0, kOne, kNeg, kTwo, 0, 0, kOne, kOne), hv(0, kInf, 0, 0, 0, 0, 0, 0));  // fmulx v0.8h, v1.8h, v2.h[1]
  CHECK_V(&f, 0, hv(kTwo, kInf, 0xc000, kInf, kTwo, kTwo, kInf, kInf)); CHECK_EQ(f.st->fpsr, 0);
  vrun(&f, 0x7f129020, kOnes, V{0, 0}, hv(0, kInf, 0, 0, 0, 0, 0, 0));  // fmulx h0, h1, v2.h[1]
  CHECK_EQ(vlo(&f, 0), kTwo); CHECK_EQ(vhi(&f, 0), 0);
  fx_free(&f);
}

TEST_CASE("test_half_fmov_immediate_fills_every_lane") {
  Fx f; fx_new(&f);
  vrun(&f, 0x4f03fe00, kOnes, kOnes, kOnes);  // fmov v0.8h, #1.0
  CHECK_V(&f, 0, all(kOne));
  vrun(&f, 0x0f04fc80, kOnes, kOnes, kOnes);  // fmov v0.4h, #-2.5
  CHECK_EQ(vlo(&f, 0), all(0xc100).lo); CHECK_EQ(vhi(&f, 0), 0);
  fx_free(&f);
}

static V singles(uint32_t a, uint32_t b, uint32_t c, uint32_t d) { return V{a | (uint64_t) b << 32, c | (uint64_t) d << 32}; }
static const V kN = hv(0x3c00, 0x4000, 0x4200, 0x4400, 0x4500, 0x4600, 0x4700, 0x4800);  // 1 to 8
static const V kM = hv(0x4000, 0x4000, 0x4000, 0x4000, 0x4200, 0x4200, 0x4200, 0x4200);  // 2 2 2 2 3 3 3 3
static const V kAcc = singles(0x3f800000, 0x3f800000, 0x3f800000, 0x3f800000);          // 1.0

TEST_CASE("test_fmlal_and_fmlsl_widen_the_low_halves_and_fmlal2_and_fmlsl2_the_high_halves") {
  Fx f; fx_new(&f);
  vrun(&f, 0x4e22ec20, kAcc, kN, kM);  // fmlal v0.4s, v1.4h, v2.4h
  CHECK_V(&f, 0, singles(0x40400000, 0x40a00000, 0x40e00000, 0x41100000)); CHECK_EQ(f.st->fpsr, 0);
  vrun(&f, 0x0e22ec20, kAcc, kN, kM);  // fmlal v0.2s, v1.2h, v2.2h
  CHECK_V(&f, 0, singles(0x40400000, 0x40a00000, 0, 0));
  vrun(&f, 0x4ea2ec20, kAcc, kN, kM);  // fmlsl v0.4s, v1.4h, v2.4h
  CHECK_V(&f, 0, singles(0xbf800000, 0xc0400000, 0xc0a00000, 0xc0e00000));
  vrun(&f, 0x6e22cc20, kAcc, kN, kM);  // fmlal2 v0.4s, v1.4h, v2.4h
  CHECK_V(&f, 0, singles(0x41800000, 0x41980000, 0x41b00000, 0x41c80000));
  vrun(&f, 0x2e22cc20, kAcc, kN, kM);  // fmlal2 v0.2s, v1.2h, v2.2h
  CHECK_V(&f, 0, singles(0x40e00000, 0x41100000, 0, 0));
  vrun(&f, 0x6ea2cc20, kAcc, kN, kM);  // fmlsl2 v0.4s, v1.4h, v2.4h
  CHECK_V(&f, 0, singles(0xc1600000, 0xc1880000, 0xc1a00000, 0xc1b80000));
  fx_free(&f);
}

TEST_CASE("test_fmlal_by_element_uses_one_half_of_vm") {
  Fx f; fx_new(&f);
  V m = hv(0x4000, 0, 0, 0x4000, 0, kThree, 0, kThree);  // element 0 and 3 are 2, 5 and 7 are 3
  vrun(&f, 0x4f920820, kAcc, kN, m);  // fmlal v0.4s, v1.4h, v2.h[5]
  CHECK_V(&f, 0, singles(0x40800000, 0x40e00000, 0x41200000, 0x41500000));
  vrun(&f, 0x0f824020, kAcc, kN, m);  // fmlsl v0.2s, v1.2h, v2.h[0]
  CHECK_V(&f, 0, singles(0xbf800000, 0xc0400000, 0, 0));
  vrun(&f, 0x6fb28820, kAcc, kN, m);  // fmlal2 v0.4s, v1.4h, v2.h[7]
  CHECK_V(&f, 0, singles(0x41800000, 0x41980000, 0x41b00000, 0x41c80000));
  vrun(&f, 0x2fb2c020, kAcc, kN, m);  // fmlsl2 v0.2s, v1.2h, v2.h[3]
  CHECK_V(&f, 0, singles(0xc0a00000, 0xc0e00000, 0, 0));
  fx_free(&f);
}

TEST_CASE("test_fmlal_rounds_once_in_single_precision_and_raises_flags") {
  Fx f; fx_new(&f);
  vrun(&f, 0x4e22ec20, singles(0x4b800000, 0, 0, 0), hv(kOne, 0x0001, 0, 0, 0, 0, 0, 0), hv(kOne, kOne, 0, 0, 0, 0, 0, 0));  // 2^24 + 1 is a tie in single precision
  CHECK_EQ(vlo(&f, 0), 0x4b800000ull | 0x33800000ull << 32); CHECK_EQ(f.st->fpsr, kIXC);  // lane 1: the smallest subnormal half, widened exactly
  vrun(&f, 0x4e22ec20, kAcc, hv(kSnan, 0, 0, 0, 0, 0, 0, 0), all(kOne));  // a signalling NaN is quieted, widened, and raises Invalid Operation
  CHECK_EQ(vlo(&f, 0) & 0xffffffff, 0x7fc02000); CHECK_EQ(f.st->fpsr, kIOC);
  fx_free(&f);
}

TEST_CASE("test_fmlal_with_a_quiet_nan_addend_and_an_invalid_product_gives_the_default_nan") {
  Fx f; fx_new(&f);
  vrun(&f, 0x4e22ec20, singles(0x7fffffff, 0x7fffffff, 0, 0), hv(0, kOne, 0, 0, 0, 0, 0, 0), hv(kInf, kInf, 0, 0, 0, 0, 0, 0));  // lane 0: 0 * inf, lane 1: 1 * inf
  CHECK_EQ(vlo(&f, 0), 0x7fc00000ull | 0x7fffffffull << 32); CHECK_EQ(f.st->fpsr, kIOC);
  fx_free(&f);
}

TEST_CASE("test_id_register_reports_fhm") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0xd5380600);  // mrs x0, ID_AA64ISAR0_EL1
  run_words(&f, 1);
  CHECK_EQ((f.st->x[0] >> 48) & 15, 1);  // FHM = 1
  fx_free(&f);
}
