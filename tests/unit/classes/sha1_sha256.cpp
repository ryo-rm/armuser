// FEAT_SHA1 and FEAT_SHA256: the hash instructions on v0 = X, v1 = Y, v2 = Z. The expected values come from the published algorithms (FIPS 180-4).
#include "../core_fixture.h"

static const uint64_t kX[2] = {0x0706050403020100, 0x0f0e0d0c0b0a0908};
static const uint64_t kY[2] = {0xf7f6f5f4f3f2f1f0, 0xfffefdfcfbfaf9f8};
static const uint64_t kZ[2] = {0x89abcdef01234567, 0x13579bdf2468ace0};

static void sha_run(Fx *f, uint32_t word) {
  put(f, kBase, word);
  memcpy(f->st->v[0], kX, 16); memcpy(f->st->v[1], kY, 16); memcpy(f->st->v[2], kZ, 16);
  f->st->pc = kBase;
  run_words(f, 1);
}

// The result in v0 as {low, high} doublewords.
static void check_v0(Fx *f, uint64_t lo, uint64_t hi) {
  CHECK_EQ(vlo(f, 0), lo);
  CHECK_EQ(vhi(f, 0), hi);
}

TEST_CASE("test_sha1c_runs_four_rounds_with_the_choose_function") {
  Fx f; fx_new(&f);
  sha_run(&f, 0x5e020020);  // sha1c q0, s1, v2.4s
  check_v0(&f, 0xeaf2351dfb67c8e4, 0xd8181817eb737bfb);
  fx_free(&f);
}

TEST_CASE("test_sha1p_runs_four_rounds_with_the_parity_function") {
  Fx f; fx_new(&f);
  sha_run(&f, 0x5e021020);  // sha1p q0, s1, v2.4s
  check_v0(&f, 0x3a99f533e3b0bd01, 0xd6161615eb639bcb);
  fx_free(&f);
}

TEST_CASE("test_sha1m_runs_four_rounds_with_the_majority_function") {
  Fx f; fx_new(&f);
  sha_run(&f, 0x5e022020);  // sha1m q0, s1, v2.4s
  check_v0(&f, 0x3940430e45698727, 0xd9191918ca121a19);
  fx_free(&f);
}

TEST_CASE("test_sha1su0_and_sha1su1_extend_the_message_schedule") {
  Fx f; fx_new(&f);
  sha_run(&f, 0x5e023020);  // sha1su0 v0.4s, v1.4s, v2.4s
  check_v0(&f, 0x81a3c5e7092b4d6f, 0xebaf6327dc905418);
  sha_run(&f, 0x5e281820);  // sha1su1 v0.4s, v1.4s
  check_v0(&f, 0xf9f9f9f9e9e9e9e9, 0xcdcfc9cbe9e9e9e9);
  fx_free(&f);
}

TEST_CASE("test_sha1h_rotates_a_word_left_by_30_and_clears_the_rest_of_the_register") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0x5e280820);  // sha1h s0, s1
  memset(f.st->v[0], 0xff, 16);
  f.st->v[1][0] = 0x01; f.st->v[1][1] = 0; f.st->v[1][2] = 0; f.st->v[1][3] = 0x80;
  f.st->v[1][4] = 0xee;  // outside the word
  f.st->pc = kBase;
  run_words(&f, 1);
  check_v0(&f, 0x60000000, 0);
  fx_free(&f);
}

TEST_CASE("test_sha256h_and_sha256h2_run_four_rounds_and_return_the_two_halves") {
  Fx f; fx_new(&f);
  sha_run(&f, 0x5e024020);  // sha256h q0, q1, v2.4s
  check_v0(&f, 0x8c55b4b3b4959f25, 0x058d2497d4d667af);
  sha_run(&f, 0x5e025020);  // sha256h2 q0, q1, v2.4s
  check_v0(&f, 0xcf3f0d93e789a2be, 0xbc4741bc7a79219f);
  fx_free(&f);
}

TEST_CASE("test_sha256su0_and_sha256su1_extend_the_message_schedule") {
  Fx f; fx_new(&f);
  sha_run(&f, 0x5e282820);  // sha256su0 v0.4s, v1.4s
  check_v0(&f, 0x9a3b5cf58cb1ce6b, 0x52f3942da5c6e780);
  sha_run(&f, 0x5e026020);  // sha256su1 v0.4s, v1.4s, v2.4s
  check_v0(&f, 0x4191bd233ede0386, 0xf956ff08ccc57638);
  fx_free(&f);
}

TEST_CASE("test_a_reserved_opcode_of_the_group_is_not_a_hash_instruction") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0x5e027020);  // the opcode after sha256su1 is unallocated
  memcpy(f.st->v[0], kX, 16);
  f.st->pc = kBase;
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ((int) (f.ev.kind != ARMU_EV_YIELD), 1);
  CHECK_EQ(vlo(&f, 0), kX[0]);
  fx_free(&f);
}

TEST_CASE("test_id_register_reports_sha1_and_sha256") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0xd5380600);  // mrs x0, ID_AA64ISAR0_EL1
  run_words(&f, 1);
  CHECK_EQ((f.st->x[0] >> 8) & 15, 1);   // SHA1 = 1: FEAT_SHA1
  CHECK_EQ((f.st->x[0] >> 12) & 15, 2);  // SHA2 = 2: FEAT_SHA256 and FEAT_SHA512
  fx_free(&f);
}
