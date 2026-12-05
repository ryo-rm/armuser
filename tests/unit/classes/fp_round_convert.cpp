// FP conversions to an integer with a chosen rounding (FCVTN, FCVTP, FCVTM, FCVTA in signed and unsigned form) and FJCVTZS. Each test runs one instruction
// with x0 = 0xdead and the source in v1, and reads x0, FPSR and NZCV.
#include <string.h>
#include "../core_fixture.h"

static const uint32_t kIOC = 1, kIXC = 16;
static const uint64_t kNan = 0x7ff8000000000000, kInf = 0x7ff0000000000000;

// The word of a conversion from v1 to x0 / w0: ftype 0 single, 1 double; rmode and opcode as the encoding gives them.
static uint32_t cvt(int sf, int ftype, int rmode, int opcode) { return 0x1e200020u | (uint32_t) sf << 31 | (uint32_t) ftype << 22 | (uint32_t) rmode << 19 | (uint32_t) opcode << 16; }
// fcvtns 0/0, fcvtnu 0/1, fcvtps 1/0, fcvtpu 1/1, fcvtms 2/0, fcvtmu 2/1, fcvtas 0/4, fcvtau 0/5
static uint32_t NS(int sf, int ft) { return cvt(sf, ft, 0, 0); }
static uint32_t NU(int sf, int ft) { return cvt(sf, ft, 0, 1); }
static uint32_t PS(int sf, int ft) { return cvt(sf, ft, 1, 0); }
static uint32_t PU(int sf, int ft) { return cvt(sf, ft, 1, 1); }
static uint32_t MS(int sf, int ft) { return cvt(sf, ft, 2, 0); }
static uint32_t MU(int sf, int ft) { return cvt(sf, ft, 2, 1); }
static uint32_t AS(int sf, int ft) { return cvt(sf, ft, 0, 4); }
static uint32_t AU(int sf, int ft) { return cvt(sf, ft, 0, 5); }

static uint64_t g_fpsr;
static uint32_t g_nzcv;
static uint64_t run1(uint32_t word, uint64_t v1) {
  Fx f; fx_new(&f);
  put(&f, kBase, word);
  f.st->x[0] = 0xdead;
  memcpy(f.st->v[1], &v1, 8);
  memset(f.st->v[1] + 8, 0xff, 8);
  f.st->pc = kBase;
  run_words(&f, 1);
  g_fpsr = f.st->fpsr;
  g_nzcv = f.st->pstate >> 28;
  const uint64_t r = f.st->x[0];
  fx_free(&f);
  return r;
}
static uint64_t sg(float x) { uint32_t u; memcpy(&u, &x, 4); return u | 0xabcd00000000ull; }  // the upper half of the register is ignored for a single
static uint64_t db(double x) { uint64_t u; memcpy(&u, &x, 8); return u; }

TEST_CASE("test_nearest_even_and_nearest_away_differ_on_halves") {
  CHECK_EQ(run1(NS(1, 1), db(2.5)), 2);    CHECK_EQ(g_fpsr, kIXC);
  CHECK_EQ(run1(NS(1, 1), db(3.5)), 4);    CHECK_EQ(g_fpsr, kIXC);
  CHECK_EQ(run1(NS(1, 1), db(-2.5)), (uint64_t) -2);
  CHECK_EQ(run1(AS(1, 1), db(2.5)), 3);    CHECK_EQ(g_fpsr, kIXC);
  CHECK_EQ(run1(AS(1, 1), db(-2.5)), (uint64_t) -3);
  CHECK_EQ(run1(AS(1, 1), db(2.4999999999999996)), 2);
  CHECK_EQ(run1(NS(0, 0), sg(0.5f)), 0);   CHECK_EQ(g_fpsr, kIXC);
  CHECK_EQ(run1(AS(0, 0), sg(0.5f)), 1);
  CHECK_EQ(run1(AU(1, 1), db(0.5)), 1);
}

TEST_CASE("test_up_and_down_round_towards_the_infinities") {
  CHECK_EQ(run1(PS(1, 1), db(2.1)), 3);    CHECK_EQ(g_fpsr, kIXC);
  CHECK_EQ(run1(PS(1, 1), db(-2.9)), (uint64_t) -2);
  CHECK_EQ(run1(PS(1, 1), db(-0.5)), 0);   CHECK_EQ(g_fpsr, kIXC);
  CHECK_EQ(run1(MS(1, 1), db(2.9)), 2);
  CHECK_EQ(run1(MS(1, 1), db(-2.1)), (uint64_t) -3);
  CHECK_EQ(run1(MS(1, 1), db(-0.25)), (uint64_t) -1);
  CHECK_EQ(run1(PU(0, 0), sg(0.25f)), 1);
  CHECK_EQ(run1(MU(0, 0), sg(2.75f)), 2);
  CHECK_EQ(run1(MU(1, 1), db(0.75)), 0);   CHECK_EQ(g_fpsr, kIXC);
}

TEST_CASE("test_exact_values_raise_nothing") {
  CHECK_EQ(run1(NS(1, 1), db(-7.0)), (uint64_t) -7);  CHECK_EQ(g_fpsr, 0);
  CHECK_EQ(run1(PU(1, 1), db(7.0)), 7);               CHECK_EQ(g_fpsr, 0);
  CHECK_EQ(run1(MS(0, 0), sg(-0.0f)), 0);             CHECK_EQ(g_fpsr, 0);
  CHECK_EQ(run1(NS(1, 1), db(9007199254740993.0)), 9007199254740992);  CHECK_EQ(g_fpsr, 0);
}

TEST_CASE("test_negative_values_of_an_unsigned_conversion_saturate_to_zero_unless_they_round_to_zero") {
  CHECK_EQ(run1(NU(1, 1), db(-0.25)), 0);  CHECK_EQ(g_fpsr, kIXC);
  CHECK_EQ(run1(PU(1, 1), db(-0.75)), 0);  CHECK_EQ(g_fpsr, kIXC);
  CHECK_EQ(run1(NU(1, 1), db(-0.5)), 0);   CHECK_EQ(g_fpsr, kIXC);
  CHECK_EQ(run1(AU(1, 1), db(-0.5)), 0);   CHECK_EQ(g_fpsr, kIOC);
  CHECK_EQ(run1(MU(1, 1), db(-0.25)), 0);  CHECK_EQ(g_fpsr, kIOC);
  CHECK_EQ(run1(NU(1, 1), db(-1.0)), 0);   CHECK_EQ(g_fpsr, kIOC);
}

TEST_CASE("test_results_outside_the_range_saturate_with_invalid_operation") {
  CHECK_EQ(run1(NS(0, 1), db(2147483647.5)), 0x7fffffff);   CHECK_EQ(g_fpsr, kIOC);
  CHECK_EQ(run1(MS(0, 1), db(2147483647.5)), 0x7fffffff);   CHECK_EQ(g_fpsr, kIXC);
  CHECK_EQ(run1(PS(0, 1), db(2147483647.5)), 0x7fffffff);   CHECK_EQ(g_fpsr, kIOC);
  CHECK_EQ(run1(NS(0, 1), db(-2147483648.5)), 0x80000000);  CHECK_EQ(g_fpsr, kIXC);
  CHECK_EQ(run1(MS(0, 1), db(-2147483648.5)), 0x80000000);  CHECK_EQ(g_fpsr, kIOC);
  CHECK_EQ(run1(NU(0, 1), db(4294967295.5)), 0xffffffff);   CHECK_EQ(g_fpsr, kIOC);
  CHECK_EQ(run1(NS(1, 1), db(9223372036854775808.0)), 0x7fffffffffffffff);  CHECK_EQ(g_fpsr, kIOC);
  CHECK_EQ(run1(NS(1, 1), db(-9223372036854775808.0)), 0x8000000000000000);  CHECK_EQ(g_fpsr, 0);
  CHECK_EQ(run1(NU(1, 1), db(1.8446744073709552e19)), 0xffffffffffffffff);  CHECK_EQ(g_fpsr, kIOC);
  CHECK_EQ(run1(NU(1, 0), sg(4294967296.0f)), 0x100000000);  // exact: a single holds 2^32
  CHECK_EQ(run1(NS(1, 0), sg(-3.0e38f)), 0x8000000000000000);  CHECK_EQ(g_fpsr, kIOC);
}

TEST_CASE("test_nan_and_infinity_are_invalid_operations") {
  CHECK_EQ(run1(NS(1, 1), kNan), 0);                         CHECK_EQ(g_fpsr, kIOC);
  CHECK_EQ(run1(MU(0, 1), 0x7ff0000000000001), 0);            CHECK_EQ(g_fpsr, kIOC);  // a signalling NaN
  CHECK_EQ(run1(AS(0, 0), 0x7fc00000), 0);                   CHECK_EQ(g_fpsr, kIOC);
  CHECK_EQ(run1(PS(1, 1), kInf), 0x7fffffffffffffff);        CHECK_EQ(g_fpsr, kIOC);
  CHECK_EQ(run1(PS(1, 1), kInf | (1ull << 63)), 0x8000000000000000);  CHECK_EQ(g_fpsr, kIOC);
  CHECK_EQ(run1(AU(0, 0), 0xff800000), 0);                   CHECK_EQ(g_fpsr, kIOC);
  CHECK_EQ(run1(AU(0, 0), 0x7f800000), 0xffffffff);          CHECK_EQ(g_fpsr, kIOC);
}

TEST_CASE("test_a_word_destination_clears_the_upper_half_and_the_flags_accumulate") {
  Fx f; fx_new(&f);
  put(&f, kBase, NS(0, 1));
  f.st->x[0] = 0xffffffff00000000;
  const uint64_t v = db(-5.0);
  memcpy(f.st->v[1], &v, 8);
  f.st->fpsr = kIXC | (1u << 27);
  f.st->pc = kBase;
  run_words(&f, 1);
  CHECK_EQ(f.st->x[0], 0xfffffffb);
  CHECK_EQ(f.st->fpsr, kIXC | (1u << 27));
  fx_free(&f);
}

TEST_CASE("test_the_zero_register_discards_the_result_but_still_raises_flags") {
  Fx f; fx_new(&f);
  put(&f, kBase, NS(1, 1) | 31);  // fcvtns xzr, d1
  const uint64_t v = db(1.5);
  memcpy(f.st->v[1], &v, 8);
  f.st->pc = kBase;
  run_words(&f, 1);
  CHECK_EQ(f.st->fpsr, kIXC);
  fx_free(&f);
}

TEST_CASE("test_the_half_precision_and_reserved_types_are_not_decoded_here") {
  Fx f; fx_new(&f);
  put(&f, kBase, cvt(1, 2, 0, 0));  // ftype 2 is reserved
  f.st->pc = kBase;
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_UNDEFINED);
  fx_free(&f);
}

// fjcvtzs w0, d1
static const uint32_t kFjcvtzs = 0x1e7e0020;

TEST_CASE("test_fjcvtzs_truncates_and_sets_z_only_for_an_exact_value") {
  CHECK_EQ(run1(kFjcvtzs, db(3.0)), 3);                  CHECK_EQ(g_fpsr, 0);      CHECK_EQ(g_nzcv, 4);
  CHECK_EQ(run1(kFjcvtzs, db(-3.0)), 0xfffffffd);        CHECK_EQ(g_nzcv, 4);
  CHECK_EQ(run1(kFjcvtzs, db(3.75)), 3);                 CHECK_EQ(g_fpsr, kIXC);   CHECK_EQ(g_nzcv, 0);
  CHECK_EQ(run1(kFjcvtzs, db(-3.75)), 0xfffffffd);       CHECK_EQ(g_fpsr, kIXC);   CHECK_EQ(g_nzcv, 0);
  CHECK_EQ(run1(kFjcvtzs, db(-0.0)), 0);                 CHECK_EQ(g_fpsr, 0);      CHECK_EQ(g_nzcv, 0);
}

TEST_CASE("test_fjcvtzs_wraps_modulo_two_to_the_32_and_reports_invalid_operation") {
  CHECK_EQ(run1(kFjcvtzs, db(4294967296.0 + 5.0)), 5);   CHECK_EQ(g_fpsr, kIOC);   CHECK_EQ(g_nzcv, 0);
  CHECK_EQ(run1(kFjcvtzs, db(2147483648.0)), 0x80000000);  CHECK_EQ(g_fpsr, kIOC);
  CHECK_EQ(run1(kFjcvtzs, db(-2147483649.0)), 0x7fffffff); CHECK_EQ(g_fpsr, kIOC);
  CHECK_EQ(run1(kFjcvtzs, db(1.0e19)), 0x89e80000);  // 10^19 mod 2^32
  CHECK_EQ(run1(kFjcvtzs, db(1.0e300)), 0);              CHECK_EQ(g_fpsr, kIOC);
  CHECK_EQ(run1(kFjcvtzs, kNan), 0);                     CHECK_EQ(g_fpsr, kIOC);   CHECK_EQ(g_nzcv, 0);
  CHECK_EQ(run1(kFjcvtzs, kInf), 0);                     CHECK_EQ(g_fpsr, kIOC);   CHECK_EQ(g_nzcv, 0);
}

TEST_CASE("test_id_register_reports_javascript_conversion") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0xd5380620);  // mrs x0, ID_AA64ISAR1_EL1
  run_words(&f, 1);
  CHECK_EQ((f.st->x[0] >> 12) & 15, 1);  // JSCVT = 1: FEAT_JSCVT
  fx_free(&f);
}
