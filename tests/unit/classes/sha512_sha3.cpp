// FEAT_SHA512 and FEAT_SHA3: SHA512H, SHA512H2, SHA512SU0, SHA512SU1, EOR3, BCAX, RAX1 and XAR. Expected values of the SHA-512 steps were taken from hardware.
#include <cstring>
#include "../core_fixture.h"

static void setv(Fx *f, int n, uint64_t lo, uint64_t hi) {
  memcpy(f->st->v[n], &lo, 8);
  memcpy(f->st->v[n] + 8, &hi, 8);
}
static uint64_t lane(Fx *f, int n, int k) {
  uint64_t x;
  memcpy(&x, f->st->v[n] + 8 * k, 8);
  return x;
}

// One instruction with v0 = a, v1 = b, v2 = c and v3 = e.
static void sha_run(Fx *f, uint32_t word) {
  put(f, kBase, word);
  setv(f, 0, 0x0123456789abcdefULL, 0xfedcba9876543210ULL);
  setv(f, 1, 0x0f1e2d3c4b5a6978ULL, 0x8796a5b4c3d2e1f0ULL);
  setv(f, 2, 0xdeadbeefcafef00dULL, 0x1122334455667788ULL);
  setv(f, 3, 0xf0f0f0f00f0f0f0fULL, 0x00ff00ff00ff00ffULL);
  f->st->pc = kBase;
  CHECK_EQ(armu_cpu_run(f->c, 1, ARMU_RUN_EXACT, &f->ev), ARMU_OK);
  CHECK_EQ(f->ev.kind, ARMU_EV_YIELD);
}

TEST_CASE("test_sha512h_matches_hardware") {
  Fx f; fx_new(&f);
  sha_run(&f, 0xce628020);  // sha512h q0, q1, v2.2d
  CHECK_EQ(lane(&f, 0, 0), 0x86e17eec4a31d710ULL);
  CHECK_EQ(lane(&f, 0, 1), 0x685c5448bfefe561ULL);
  fx_free(&f);
}

TEST_CASE("test_sha512h2_matches_hardware") {
  Fx f; fx_new(&f);
  sha_run(&f, 0xce628420);  // sha512h2 q0, q1, v2.2d
  CHECK_EQ(lane(&f, 0, 0), 0x70820b32d3085d89ULL);
  CHECK_EQ(lane(&f, 0, 1), 0xa0d03b4348a07d52ULL);
  fx_free(&f);
}

TEST_CASE("test_sha512su0_matches_hardware") {
  Fx f; fx_new(&f);
  sha_run(&f, 0xcec08020);  // sha512su0 v0.2d, v1.2d
  CHECK_EQ(lane(&f, 0, 0), 0x6f907deb1d5cb34dULL);
  CHECK_EQ(lane(&f, 0, 1), 0x7e7aef81d7c50c17ULL);
  fx_free(&f);
}

TEST_CASE("test_sha512su1_matches_hardware") {
  Fx f; fx_new(&f);
  sha_run(&f, 0xce628820);  // sha512su1 v0.2d, v1.2d, v2.2d
  CHECK_EQ(lane(&f, 0, 0), 0x15b3150cc304690aULL);
  CHECK_EQ(lane(&f, 0, 1), 0x7294559ee4e98611ULL);
  fx_free(&f);
}

TEST_CASE("test_eor3_xors_three_registers") {
  Fx f; fx_new(&f);
  sha_run(&f, 0xce020c20);  // eor3 v0.16b, v1.16b, v2.16b, v3.16b
  CHECK_EQ(lane(&f, 0, 0), 0x0f1e2d3c4b5a6978ULL ^ 0xdeadbeefcafef00dULL ^ 0xf0f0f0f00f0f0f0fULL);
  CHECK_EQ(lane(&f, 0, 1), 0x8796a5b4c3d2e1f0ULL ^ 0x1122334455667788ULL ^ 0x00ff00ff00ff00ffULL);
  fx_free(&f);
}

TEST_CASE("test_bcax_clears_the_bits_of_the_third_source_before_the_xor") {
  Fx f; fx_new(&f);
  sha_run(&f, 0xce220c20);  // bcax v0.16b, v1.16b, v2.16b, v3.16b
  CHECK_EQ(lane(&f, 0, 0), 0x0f1e2d3c4b5a6978ULL ^ (0xdeadbeefcafef00dULL & ~0xf0f0f0f00f0f0f0fULL));
  CHECK_EQ(lane(&f, 0, 1), 0x8796a5b4c3d2e1f0ULL ^ (0x1122334455667788ULL & ~0x00ff00ff00ff00ffULL));
  fx_free(&f);
}

TEST_CASE("test_rax1_rotates_each_doubleword_of_the_second_source_left_by_one") {
  Fx f; fx_new(&f);
  sha_run(&f, 0xce628c20);  // rax1 v0.2d, v1.2d, v2.2d
  uint64_t c0 = 0xdeadbeefcafef00dULL, c1 = 0x1122334455667788ULL;
  CHECK_EQ(lane(&f, 0, 0), 0x0f1e2d3c4b5a6978ULL ^ ((c0 << 1) | (c0 >> 63)));
  CHECK_EQ(lane(&f, 0, 1), 0x8796a5b4c3d2e1f0ULL ^ ((c1 << 1) | (c1 >> 63)));
  fx_free(&f);
}

TEST_CASE("test_xar_rotates_the_xor_right_by_the_immediate") {
  Fx f; fx_new(&f);
  uint64_t x0 = 0x0f1e2d3c4b5a6978ULL ^ 0xdeadbeefcafef00dULL, x1 = 0x8796a5b4c3d2e1f0ULL ^ 0x1122334455667788ULL;
  sha_run(&f, 0xce823420);  // xar v0.2d, v1.2d, v2.2d, #13
  CHECK_EQ(lane(&f, 0, 0), (x0 >> 13) | (x0 << 51));
  CHECK_EQ(lane(&f, 0, 1), (x1 >> 13) | (x1 << 51));
  sha_run(&f, 0xce820020);  // xar ..., #0
  CHECK_EQ(lane(&f, 0, 0), x0);
  sha_run(&f, 0xce82fc20);  // xar ..., #63
  CHECK_EQ(lane(&f, 0, 1), (x1 >> 63) | (x1 << 1));
  fx_free(&f);
}

TEST_CASE("test_destination_may_be_a_source") {
  Fx f; fx_new(&f);
  sha_run(&f, 0xce020c01);  // eor3 v1.16b, v0.16b, v2.16b, v3.16b
  CHECK_EQ(lane(&f, 1, 0), 0x0123456789abcdefULL ^ 0xdeadbeefcafef00dULL ^ 0xf0f0f0f00f0f0f0fULL);
  fx_free(&f);
}

TEST_CASE("test_id_register_reports_sha3") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0xd5380600);  // mrs x0, ID_AA64ISAR0_EL1
  run_words(&f, 1);
  // The SHA2 field (2 = FEAT_SHA512) is cumulative and also needs FEAT_SHA256, which another class completes.
  CHECK_EQ((f.st->x[0] >> 32) & 15, 1);  // SHA3 = 1
  fx_free(&f);
}
