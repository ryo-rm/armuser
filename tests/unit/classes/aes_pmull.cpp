// FEAT_AES and FEAT_PMULL: the AES round instructions and the polynomial multiply.
#include "../core_fixture.h"

static void set_v(Fx *f, int r, const uint8_t *b) { memcpy(f->st->v[r], b, 16); }
static void set_v64(Fx *f, int r, uint64_t lo, uint64_t hi) { memcpy(f->st->v[r], &lo, 8); memcpy(f->st->v[r] + 8, &hi, 8); }

static const uint8_t kPlain[16] = {0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff};
static const uint8_t kKey[16] = {0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f};
// The first round of the example in FIPS 197: after SubBytes and ShiftRows, and after MixColumns.
static const uint8_t kShifted[16] = {0x63, 0x53, 0xe0, 0x8c, 0x09, 0x60, 0xe1, 0x04, 0xcd, 0x70, 0xb7, 0x51, 0xba, 0xca, 0xd0, 0xe7};
static const uint8_t kMixed[16] = {0x5f, 0x72, 0x64, 0x15, 0x57, 0xf5, 0xbc, 0x92, 0xf7, 0xbe, 0x3b, 0x29, 0x1d, 0xb9, 0xf9, 0x1a};

TEST_CASE("test_aese_adds_the_key_then_shifts_rows_and_substitutes_bytes") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0x4e284820);  // aese v0.16b, v1.16b
  set_v(&f, 0, kPlain); set_v(&f, 1, kKey);
  run_words(&f, 1);
  CHECK_EQ(memcmp(f.st->v[0], kShifted, 16), 0);
  CHECK_EQ(memcmp(f.st->v[1], kKey, 16), 0);
  fx_free(&f);
}

TEST_CASE("test_aesmc_mixes_columns_and_aesimc_undoes_it") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0x4e286820);      // aesmc v0.16b, v1.16b
  put(&f, kBase + 4, 0x4e287822);  // aesimc v2.16b, v1.16b
  set_v(&f, 1, kShifted);
  run_words(&f, 1);
  CHECK_EQ(memcmp(f.st->v[0], kMixed, 16), 0);
  set_v(&f, 1, kMixed);
  run_words(&f, 1);
  CHECK_EQ(memcmp(f.st->v[2], kShifted, 16), 0);
  fx_free(&f);
}

TEST_CASE("test_aesd_inverts_aese_with_a_zero_key") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0x4e285820);  // aesd v0.16b, v1.16b
  set_v(&f, 0, kShifted);
  run_words(&f, 1);
  uint8_t want[16];
  for (int i = 0; i < 16; i++) want[i] = kPlain[i] ^ kKey[i];
  CHECK_EQ(memcmp(f.st->v[0], want, 16), 0);
  fx_free(&f);
}

TEST_CASE("test_aese_of_zero_substitutes_every_byte_with_0x63") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0x4e284820);
  run_words(&f, 1);
  for (int i = 0; i < 16; i++) CHECK_EQ(f.st->v[0][i], 0x63);
  fx_free(&f);
}

TEST_CASE("test_pmull_of_bytes_multiplies_without_carries_into_halfwords") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0x0e22e020);      // pmull v0.8h, v1.8b, v2.8b
  put(&f, kBase + 4, 0x4e22e020);  // pmull2 v0.8h, v1.16b, v2.16b
  set_v64(&f, 1, 0x0000000000ff0003, 0x00000000000000ff);
  set_v64(&f, 2, 0x0000000000ff0003, 0x00000000000000ff);
  run_words(&f, 1);
  CHECK_EQ(vlo(&f, 0), 0x0000555500000005);  // lane 0: 0x03 * 0x03 = 0x05, lane 2: 0xff * 0xff = 0x5555
  CHECK_EQ(vhi(&f, 0), 0);
  run_words(&f, 1);
  CHECK_EQ(vlo(&f, 0), 0x5555);  // 0xff * 0xff
  CHECK_EQ(vhi(&f, 0), 0);
  fx_free(&f);
}

TEST_CASE("test_pmull_of_doublewords_gives_a_128_bit_product") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0x0ee2e020);      // pmull v0.1q, v1.1d, v2.1d
  put(&f, kBase + 4, 0x4ee2e020);  // pmull2 v0.1q, v1.2d, v2.2d
  set_v64(&f, 1, 0x8000000000000001, 0x3);
  set_v64(&f, 2, 0x8000000000000001, 0x5);
  run_words(&f, 1);
  CHECK_EQ(vlo(&f, 0), 1);  // (x^63 + 1)^2 = x^126 + 1
  CHECK_EQ(vhi(&f, 0), 0x4000000000000000);
  run_words(&f, 1);
  CHECK_EQ(vlo(&f, 0), 0xf);  // 3 * 5 = 15
  CHECK_EQ(vhi(&f, 0), 0);
  fx_free(&f);
}

TEST_CASE("test_id_register_reports_aes_and_pmull") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0xd5380600);  // mrs x0, ID_AA64ISAR0_EL1
  run_words(&f, 1);
  CHECK_EQ((f.st->x[0] >> 4) & 15, 2);  // AES = 2: FEAT_AES and FEAT_PMULL
  fx_free(&f);
}
