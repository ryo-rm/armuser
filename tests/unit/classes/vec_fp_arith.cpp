// Vector floating-point arithmetic: FABD, FADDP, FDIV, FMLA and FMLS by element, FMLS, FMULX, FRECPS, FRSQRTS, FNMUL, in the vector, scalar and by-element forms.
// v1 and v2 are the operands, v0 the destination (and the accumulator of FMLS and FMLA).
#include <string.h>
#include <string>
#include "../core_fixture.h"

static uint32_t fb(float x) { uint32_t u; memcpy(&u, &x, 4); return u; }
static uint64_t db(double x) { uint64_t u; memcpy(&u, &x, 8); return u; }
static uint64_t pair(uint32_t lo, uint32_t hi) { return (uint64_t) lo | ((uint64_t) hi << 32); }
static const uint32_t kInf = 0x7f800000, kNegInf = 0xff800000, kQnan = 0x7fc00000, kSnan = 0x7fa00000;

static void setv(Fx *f, int r, uint64_t lo, uint64_t hi) { memcpy(f->st->v[r], &lo, 8); memcpy(f->st->v[r] + 8, &hi, 8); }

// One instruction on v0 = d, v1 = n, v2 = m.
static void vrun(Fx *f, uint32_t word, uint64_t dlo, uint64_t dhi, uint64_t nlo, uint64_t nhi, uint64_t mlo, uint64_t mhi) {
  put(f, kBase, word);
  setv(f, 0, dlo, dhi); setv(f, 1, nlo, nhi); setv(f, 2, mlo, mhi);
  f->st->fpsr = 0;
  f->st->pc = kBase;
  CHECK_EQ(armu_cpu_run(f->c, 1, ARMU_RUN_EXACT, &f->ev), ARMU_OK);
  CHECK_EQ(f->ev.kind, ARMU_EV_YIELD);
}

TEST_CASE("test_fabd_is_the_absolute_difference_of_each_lane") {
  Fx f; fx_new(&f);
  vrun(&f, 0x6ea2d420, 0, 0, pair(fb(1), fb(5)), pair(fb(-2), fb(3)), pair(fb(4), fb(2)), pair(fb(-2), fb(-3)));  // fabd v0.4s, v1.4s, v2.4s
  CHECK_EQ(vlo(&f, 0), pair(fb(3), fb(3)));
  CHECK_EQ(vhi(&f, 0), pair(0, fb(6)));
  CHECK_EQ(f.st->fpsr, 0);
  vrun(&f, 0x7ea2d420, ~0ull, ~0ull, fb(1), 0, fb(4), 0);  // fabd s0, s1, s2 clears the rest of the register
  CHECK_EQ(vlo(&f, 0), fb(3));
  CHECK_EQ(vhi(&f, 0), 0);
  fx_free(&f);
}

TEST_CASE("test_faddp_adds_adjacent_lanes_of_the_pair_vm_vn") {
  Fx f; fx_new(&f);
  vrun(&f, 0x6e22d420, 0, 0, pair(fb(1), fb(2)), pair(fb(3), fb(4)), pair(fb(10), fb(20)), pair(fb(30), fb(40)));  // faddp v0.4s, v1.4s, v2.4s
  CHECK_EQ(vlo(&f, 0), pair(fb(3), fb(7)));
  CHECK_EQ(vhi(&f, 0), pair(fb(30), fb(70)));
  vrun(&f, 0x2e22d420, 0, 0, pair(fb(1), fb(2)), 0, pair(fb(10), fb(20)), 0);  // faddp v0.2s, v1.2s, v2.2s
  CHECK_EQ(vlo(&f, 0), pair(fb(3), fb(30)));
  CHECK_EQ(vhi(&f, 0), 0);
  vrun(&f, 0x7e70d820, ~0ull, ~0ull, db(1.5), db(2.25), 0, 0);  // faddp d0, v1.2d
  CHECK_EQ(vlo(&f, 0), db(3.75));
  CHECK_EQ(vhi(&f, 0), 0);
  vrun(&f, 0x7e30d820, ~0ull, ~0ull, pair(fb(1.5f), fb(2.25f)), 0, 0, 0);  // faddp s0, v1.2s
  CHECK_EQ(vlo(&f, 0), fb(3.75f));
  fx_free(&f);
}

TEST_CASE("test_fdiv_of_a_finite_number_by_zero_sets_dzc") {
  Fx f; fx_new(&f);
  vrun(&f, 0x6e62fc20, 0, 0, db(1), db(6), db(0), db(3));  // fdiv v0.2d, v1.2d, v2.2d
  CHECK_EQ(vlo(&f, 0), 0x7ff0000000000000);
  CHECK_EQ(vhi(&f, 0), db(2));
  CHECK_EQ(f.st->fpsr, 2);
  vrun(&f, 0x6e22fc20, 0, 0, pair(fb(1), fb(1)), pair(fb(1), fb(1)), pair(fb(3), fb(4)), pair(fb(8), fb(2)));  // fdiv v0.4s, v1.4s, v2.4s: 1/3 is inexact
  CHECK_EQ(vlo(&f, 0), pair(fb(1.0f / 3.0f), fb(0.25f)));
  CHECK_EQ(f.st->fpsr, 16);
  fx_free(&f);
}

TEST_CASE("test_fmla_and_fmls_by_element_accumulate_the_product_of_the_selected_lane") {
  Fx f; fx_new(&f);
  vrun(&f, 0x4fa21020, pair(fb(1), fb(1)), pair(fb(1), fb(1)), pair(fb(1), fb(2)), pair(fb(3), fb(4)), pair(fb(7), fb(10)), pair(fb(0), fb(0)));  // fmla v0.4s, v1.4s, v2.s[1]
  CHECK_EQ(vlo(&f, 0), pair(fb(11), fb(21)));
  CHECK_EQ(vhi(&f, 0), pair(fb(31), fb(41)));
  vrun(&f, 0x4fa25020, pair(fb(100), fb(100)), pair(fb(100), fb(100)), pair(fb(1), fb(2)), pair(fb(3), fb(4)), pair(fb(7), fb(10)), 0);  // fmls v0.4s, v1.4s, v2.s[1]
  CHECK_EQ(vlo(&f, 0), pair(fb(90), fb(80)));
  CHECK_EQ(vhi(&f, 0), pair(fb(70), fb(60)));
  vrun(&f, 0x5fa21020, pair(fb(1), fb(9)), pair(fb(9), fb(9)), pair(fb(2), fb(9)), 0, pair(fb(7), fb(10)), 0);  // fmla s0, s1, v2.s[1]
  CHECK_EQ(vlo(&f, 0), fb(21));
  CHECK_EQ(vhi(&f, 0), 0);
  vrun(&f, 0x4fc21820, db(1), db(1), db(2), db(3), db(5), db(10));  // fmla v0.2d, v1.2d, v2.d[1] (H = 1)
  CHECK_EQ(vlo(&f, 0), db(21));
  CHECK_EQ(vhi(&f, 0), db(31));
  fx_free(&f);
}

TEST_CASE("test_fmls_subtracts_the_product_in_one_rounding") {
  Fx f; fx_new(&f);
  vrun(&f, 0x4ea2cc20, pair(fb(100), fb(100)), pair(fb(100), fb(100)), pair(fb(1), fb(2)), pair(fb(3), fb(4)), pair(fb(1), fb(2)), pair(fb(3), fb(4)));  // fmls v0.4s, v1.4s, v2.4s
  CHECK_EQ(vlo(&f, 0), pair(fb(99), fb(96)));
  CHECK_EQ(vhi(&f, 0), pair(fb(91), fb(84)));
  // (1 + 2^-23)^2 = 1 + 2^-22 + 2^-46: the fused 1 + 2^-22 - that leaves exactly -2^-46 where an unfused product would give 0.
  vrun(&f, 0x4ea2cc20, pair(fb(1.0f + 0x1p-22f), 0), 0, pair(fb(1.0f + 0x1p-23f), 0), 0, pair(fb(1.0f + 0x1p-23f), 0), 0);
  CHECK_EQ(vlo(&f, 0) & 0xffffffff, fb(-0x1p-46f));
  fx_free(&f);
}

TEST_CASE("test_fmulx_of_zero_and_infinity_is_two_with_the_xor_of_the_signs_and_raises_nothing") {
  Fx f; fx_new(&f);
  vrun(&f, 0x4e22dc20, 0, 0, pair(kInf, fb(0.0f)), pair(kNegInf, fb(3)), pair(fb(0.0f), kNegInf), pair(fb(-0.0f), fb(4)));  // fmulx v0.4s, v1.4s, v2.4s
  CHECK_EQ(vlo(&f, 0), pair(fb(2), fb(-2)));
  CHECK_EQ(vhi(&f, 0), pair(fb(2), fb(12)));
  CHECK_EQ(f.st->fpsr, 0);
  vrun(&f, 0x4e22dc20, 0, 0, pair(kSnan, 0), 0, pair(fb(0), 0), 0);  // a signaling NaN is quieted and raises IOC, 0 * inf does not shadow it
  CHECK_EQ(vlo(&f, 0) & 0xffffffff, kQnan | 0x200000);
  CHECK_EQ(f.st->fpsr, 1);
  vrun(&f, 0x7fa29020, 0, 0, pair(kInf, 0), 0, pair(fb(0), fb(0)), 0);  // fmulx s0, s1, v2.s[1]
  CHECK_EQ(vlo(&f, 0), fb(2));
  fx_free(&f);
}

TEST_CASE("test_frecps_and_frsqrts_are_the_newton_steps") {
  Fx f; fx_new(&f);
  vrun(&f, 0x4e22fc20, 0, 0, pair(fb(1.5f), kInf), pair(fb(-1), fb(0)), pair(fb(1), fb(0)), pair(fb(2), kInf));  // frecps v0.4s, v1.4s, v2.4s: 2 - n * m
  CHECK_EQ(vlo(&f, 0), pair(fb(0.5f), fb(2)));
  CHECK_EQ(vhi(&f, 0), pair(fb(4), fb(2)));
  CHECK_EQ(f.st->fpsr, 0);
  vrun(&f, 0x4ea2fc20, 0, 0, pair(fb(1), kInf), pair(fb(-1), fb(0)), pair(fb(1), fb(0)), pair(fb(2), kInf));  // frsqrts v0.4s, v1.4s, v2.4s: (3 - n * m) / 2
  CHECK_EQ(vlo(&f, 0), pair(fb(1), fb(1.5f)));
  CHECK_EQ(vhi(&f, 0), pair(fb(2.5f), fb(1.5f)));
  vrun(&f, 0x5e22fc20, ~0ull, ~0ull, fb(1.5f), 0, fb(1), 0);  // frecps s0, s1, s2
  CHECK_EQ(vlo(&f, 0), fb(0.5f));
  CHECK_EQ(vhi(&f, 0), 0);
  fx_free(&f);
}

TEST_CASE("test_fnmul_negates_the_product") {
  Fx f; fx_new(&f);
  vrun(&f, 0x1e228820, ~0ull, ~0ull, fb(2), 0, fb(3), 0);  // fnmul s0, s1, s2
  CHECK_EQ(vlo(&f, 0), fb(-6));
  CHECK_EQ(vhi(&f, 0), 0);
  vrun(&f, 0x1e628820, ~0ull, ~0ull, db(-2), 0, db(0.5), 0);  // fnmul d0, d1, d2
  CHECK_EQ(vlo(&f, 0), db(1));
  vrun(&f, 0x1e228820, 0, 0, kInf, 0, fb(0), 0);  // inf * 0: the default NaN, negated
  CHECK_EQ(vlo(&f, 0), 0xffc00000);
  CHECK_EQ(f.st->fpsr, 1);
  fx_free(&f);
}

TEST_CASE("test_a_vector_of_one_double_is_reserved") {
  Fx f; fx_new(&f);
  char text[64];
  put(&f, kBase, 0x2e62fc20);  // fdiv v0.1d, v1.1d, v2.1d
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_UNDEFINED);
  armu_event_text(f.c, text, sizeof text);
  CHECK_EQ(std::string(text), "FDIV (1D: UNDEFINED)");
  fx_free(&f);
}
