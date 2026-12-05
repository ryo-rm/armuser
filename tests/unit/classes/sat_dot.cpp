// FEAT_RDM, FEAT_DotProd and FEAT_I8MM: rounding doubling multiply-accumulate, dot products, 8-bit matrix multiply, and the scalar doubling multiplies.
// v0 is the accumulator and v1, v2 the operands in every test.
#include <string>
#include "../core_fixture.h"

// Fill a register with one byte, or with 16-bit or 32-bit lanes (lane 0 first; the remaining lanes repeat `rest`).
static void fill(Fx *f, int r, uint8_t b) { memset(f->st->v[r], b, 16); }
static void set16(Fx *f, int r, const uint16_t *lanes, int n, uint16_t rest) {
  for (int k = 0; k < 8; k++) { uint16_t x = k < n ? lanes[k] : rest; memcpy(f->st->v[r] + 2 * k, &x, 2); }
}
static void set32(Fx *f, int r, const uint32_t *lanes, int n, uint32_t rest) {
  for (int k = 0; k < 4; k++) { uint32_t x = k < n ? lanes[k] : rest; memcpy(f->st->v[r] + 4 * k, &x, 4); }
}
static uint32_t lane16(Fx *f, int r, int k) { uint16_t x; memcpy(&x, f->st->v[r] + 2 * k, 2); return x; }
static uint32_t lane32(Fx *f, int r, int k) { uint32_t x; memcpy(&x, f->st->v[r] + 4 * k, 4); return x; }
static void step(Fx *f, uint32_t word) {
  put(f, kBase, word);
  f->st->pc = kBase;
  CHECK_EQ(armu_cpu_run(f->c, 1, ARMU_RUN_EXACT, &f->ev), ARMU_OK);
  CHECK_EQ(f->ev.kind, ARMU_EV_YIELD);
}
static const uint32_t kQC = 1u << 27;

TEST_CASE("test_sqrdmlah_rounds_the_doubled_product_and_saturates_with_qc") {
  Fx f; fx_new(&f);
  const uint16_t acc[] = {0x100, 0}, a[] = {0x4000, 0x8000}, b[] = {0x4000, 0x8000};
  set16(&f, 0, acc, 2, 0); set16(&f, 1, a, 2, 0); set16(&f, 2, b, 2, 0);
  step(&f, 0x6e428420);  // sqrdmlah v0.8h, v1.8h, v2.8h
  CHECK_EQ(lane16(&f, 0, 0), 0x2100);
  CHECK_EQ(lane16(&f, 0, 1), 0x7fff);
  CHECK_EQ(lane16(&f, 0, 2), 0);
  CHECK_EQ(f.st->fpsr, kQC);
  fx_free(&f);
}

TEST_CASE("test_sqrdmlsh_subtracts_with_the_accumulator_in_the_upper_half") {
  Fx f; fx_new(&f);
  const uint32_t acc[] = {0x1000}, a[] = {0x40000000}, b[] = {0x40000000};
  set32(&f, 0, acc, 1, 0); set32(&f, 1, a, 1, 0); set32(&f, 2, b, 1, 0);
  step(&f, 0x6e828c20);  // sqrdmlsh v0.4s, v1.4s, v2.4s
  CHECK_EQ(lane32(&f, 0, 0), 0xe0001000);
  CHECK_EQ(f.st->fpsr, 0);
  fx_free(&f);
}

TEST_CASE("test_sqrdmlah_by_element_of_four_halfwords_clears_the_upper_half") {
  Fx f; fx_new(&f);
  const uint16_t a[] = {0x4000, 0x2000, 0, 0xc000}, b[] = {0, 0, 0, 0, 0, 0, 0, 0x4000};
  set16(&f, 1, a, 4, 0); set16(&f, 2, b, 8, 0);
  fill(&f, 0, 0);
  memset(f.st->v[0] + 8, 0xff, 8);
  step(&f, 0x2f72d820);  // sqrdmlah v0.4h, v1.4h, v2.h[7]
  CHECK_EQ(vlo(&f, 0), 0xe000'0000'1000'2000);
  CHECK_EQ(vhi(&f, 0), 0);
  fx_free(&f);
}

TEST_CASE("test_scalar_sqrdmlah_by_element_keeps_only_the_result") {
  Fx f; fx_new(&f);
  const uint16_t a[] = {0x4000}, b[] = {0, 0, 0, 0x4000};
  fill(&f, 0, 0xff); f.st->v[0][0] = 0; f.st->v[0][1] = 1;
  set16(&f, 1, a, 1, 0); set16(&f, 2, b, 4, 0);
  step(&f, 0x7f72d020);  // sqrdmlah h0, h1, v2.h[3]
  CHECK_EQ(vlo(&f, 0), 0x2100);
  CHECK_EQ(vhi(&f, 0), 0);
  fx_free(&f);
}

TEST_CASE("test_scalar_sqrdmlsh_of_words") {
  Fx f; fx_new(&f);
  const uint32_t acc[] = {0x1000}, a[] = {0x40000000}, b[] = {0x40000000};
  set32(&f, 0, acc, 1, 0xffffffff); set32(&f, 1, a, 1, 0); set32(&f, 2, b, 1, 0);
  step(&f, 0x7e828c20);  // sqrdmlsh s0, s1, s2
  CHECK_EQ(vlo(&f, 0), 0xe0001000);
  CHECK_EQ(vhi(&f, 0), 0);
  fx_free(&f);
}

TEST_CASE("test_sdot_by_element_uses_one_group_of_four_bytes_for_every_lane") {
  Fx f; fx_new(&f);
  const uint32_t acc[] = {1000, 1000, 1000, 1000};
  for (int k = 0; k < 16; k++) f.st->v[1][k] = (uint8_t) (k + 1);
  set32(&f, 0, acc, 4, 0);
  const uint8_t group[4] = {1, 0xff, 2, 3};
  memset(f.st->v[2], 0, 16);
  memcpy(f.st->v[2] + 4, group, 4);
  step(&f, 0x4fa2e020);  // sdot v0.4s, v1.16b, v2.4b[1]
  CHECK_EQ(lane32(&f, 0, 0), 1017);
  CHECK_EQ(lane32(&f, 0, 1), 1037);
  CHECK_EQ(lane32(&f, 0, 2), 1057);
  CHECK_EQ(lane32(&f, 0, 3), 1077);
  fx_free(&f);
}

TEST_CASE("test_udot_of_two_lanes_treats_bytes_as_unsigned_and_clears_the_upper_half") {
  Fx f; fx_new(&f);
  fill(&f, 0, 0xff); fill(&f, 1, 0xff); fill(&f, 2, 2);
  memset(f.st->v[0], 0, 8);
  step(&f, 0x2e829420);  // udot v0.2s, v1.8b, v2.8b
  CHECK_EQ(vlo(&f, 0), 0x000007f8'000007f8);
  CHECK_EQ(vhi(&f, 0), 0);
  fx_free(&f);
}

TEST_CASE("test_usdot_takes_the_first_operand_unsigned_and_the_second_signed") {
  Fx f; fx_new(&f);
  fill(&f, 0, 0); fill(&f, 1, 0xff); fill(&f, 2, 0x80);
  step(&f, 0x4e829c20);  // usdot v0.4s, v1.16b, v2.16b
  CHECK_EQ(lane32(&f, 0, 0), (uint32_t) (-130560));
  CHECK_EQ(lane32(&f, 0, 3), (uint32_t) (-130560));
  fx_free(&f);
}

TEST_CASE("test_sudot_and_usdot_by_element_differ_in_which_operand_is_signed") {
  Fx f; fx_new(&f);
  fill(&f, 0, 0); fill(&f, 1, 0xff); fill(&f, 2, 0x80);
  step(&f, 0x4f02f820);  // sudot v0.4s, v1.16b, v2.4b[2]: bytes of v1 signed (-1), of v2 unsigned (128)
  CHECK_EQ(lane32(&f, 0, 1), (uint32_t) (-512));
  fill(&f, 0, 0);
  step(&f, 0x4f82f820);  // usdot v0.4s, v1.16b, v2.4b[2]: bytes of v1 unsigned (255), of v2 signed (-128)
  CHECK_EQ(lane32(&f, 0, 1), (uint32_t) (-130560));
  fx_free(&f);
}

// Rows of eight bytes: v1 = (r0, r1), v2 = (s0, s1).
static void rows(Fx *f, uint8_t r0, uint8_t r1, uint8_t s0, uint8_t s1) {
  memset(f->st->v[1], r0, 8); memset(f->st->v[1] + 8, r1, 8);
  memset(f->st->v[2], s0, 8); memset(f->st->v[2] + 8, s1, 8);
  memset(f->st->v[0], 0, 16);
}

TEST_CASE("test_smmla_multiplies_two_by_eight_with_the_transpose_of_two_by_eight") {
  Fx f; fx_new(&f);
  rows(&f, 1, 2, 1, 3);
  step(&f, 0x4e82a420);  // smmla v0.4s, v1.16b, v2.16b
  CHECK_EQ(lane32(&f, 0, 0), 8);
  CHECK_EQ(lane32(&f, 0, 1), 24);
  CHECK_EQ(lane32(&f, 0, 2), 16);
  CHECK_EQ(lane32(&f, 0, 3), 48);
  fx_free(&f);
}

TEST_CASE("test_ummla_and_usmmla_differ_in_the_sign_of_the_operands") {
  Fx f; fx_new(&f);
  rows(&f, 0xff, 1, 0xff, 1);
  step(&f, 0x6e82a420);  // ummla v0.4s, v1.16b, v2.16b
  CHECK_EQ(lane32(&f, 0, 0), 520200);
  CHECK_EQ(lane32(&f, 0, 3), 8);
  rows(&f, 0xff, 1, 0xff, 1);
  step(&f, 0x4e82ac20);  // usmmla v0.4s, v1.16b, v2.16b
  CHECK_EQ(lane32(&f, 0, 0), (uint32_t) (-2040));
  CHECK_EQ(lane32(&f, 0, 1), 255 * 8);
  fx_free(&f);
}

TEST_CASE("test_scalar_sqdmull_doubles_and_saturates_the_single_overflow") {
  Fx f; fx_new(&f);
  const uint16_t a[] = {3}, b[] = {4};
  fill(&f, 0, 0xff); set16(&f, 1, a, 1, 0); set16(&f, 2, b, 1, 0);
  step(&f, 0x5e62d020);  // sqdmull s0, h1, h2
  CHECK_EQ(vlo(&f, 0), 24);
  CHECK_EQ(vhi(&f, 0), 0);
  CHECK_EQ(f.st->fpsr, 0);
  const uint16_t m[] = {0x8000};
  set16(&f, 1, m, 1, 0); set16(&f, 2, m, 1, 0);
  step(&f, 0x5e62d020);
  CHECK_EQ(vlo(&f, 0), 0x7fffffff);
  CHECK_EQ(f.st->fpsr, kQC);
  fx_free(&f);
}

TEST_CASE("test_scalar_sqdmlal_accumulates_with_saturation_of_the_sum") {
  Fx f; fx_new(&f);
  fill(&f, 0, 0); f.st->v[0][0] = 10;
  const uint32_t a[] = {3}, b[] = {5};
  set32(&f, 1, a, 1, 0); set32(&f, 2, b, 1, 0);
  step(&f, 0x5ea29020);  // sqdmlal d0, s1, s2
  CHECK_EQ(vlo(&f, 0), 40);
  CHECK_EQ(f.st->fpsr, 0);
  const uint32_t m[] = {0x80000000};
  fill(&f, 0, 0); f.st->v[0][0] = 1;
  set32(&f, 1, m, 1, 0); set32(&f, 2, m, 1, 0);
  step(&f, 0x5ea29020);
  CHECK_EQ(vlo(&f, 0), 0x7fffffffffffffff);
  CHECK_EQ(f.st->fpsr, kQC);
  fx_free(&f);
}

TEST_CASE("test_scalar_sqdmlsl_and_sqdmull_by_element") {
  Fx f; fx_new(&f);
  const uint16_t a[] = {5}, b[] = {0, 0, 0, 0, 0, 7};
  fill(&f, 0, 0); f.st->v[0][0] = 100;
  set16(&f, 1, a, 1, 0); set16(&f, 2, b, 6, 0);
  step(&f, 0x5f527820);  // sqdmlsl s0, h1, v2.h[5]
  CHECK_EQ(vlo(&f, 0), 30);
  const uint32_t c[] = {0x10000}, d[] = {0, 0, 0, 3};
  set32(&f, 1, c, 1, 0); set32(&f, 2, d, 4, 0);
  step(&f, 0x5fa2b820);  // sqdmull d0, s1, v2.s[3]
  CHECK_EQ(vlo(&f, 0), 0x60000);
  fx_free(&f);
}

TEST_CASE("test_id_registers_report_the_dot_product_matrix_and_rounding_instructions") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0xd5380600);  // mrs x0, ID_AA64ISAR0_EL1
  put(&f, kBase + 4, 0xd5380620);  // mrs x0, ID_AA64ISAR1_EL1
  run_words(&f, 1);
  CHECK_EQ((f.st->x[0] >> 28) & 15, 1);  // RDM
  CHECK_EQ((f.st->x[0] >> 44) & 15, 1);  // DP
  run_words(&f, 1);
  CHECK_EQ((f.st->x[0] >> 52) & 15, 1);  // I8MM
  fx_free(&f);
}

// A size these forms do not have is a reserved encoding, undefined on every CPU, and its text says so: an embedder tells it from a word the
// core has no case for by the text (a Linux embedder sends SIGILL for the one and stops for the other).
static void reserved(uint32_t word, const char *name) {
  Fx f; fx_new(&f);
  char text[96];
  put(&f, kBase, word);
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_UNDEFINED);
  armu_event_text(f.c, text, sizeof text);
  CHECK_EQ(std::string(text), name);
  fx_free(&f);
}

TEST_CASE("test_the_sizes_the_dot_products_and_doubling_multiplies_do_not_have_are_reserved") {
  reserved(0x0e029420, "SDOT/UDOT (reserved size)");                 // sdot with bytes for the sums
  reserved(0x6e429420, "SDOT/UDOT (reserved size)");                 // udot, halfwords
  reserved(0x4ec29420, "SDOT/UDOT (reserved size)");                 // sdot, doublewords
  reserved(0x2e028420, "SQRDMLAH/SQRDMLSH (reserved size)");         // sqrdmlah, bytes
  reserved(0x6ec28c20, "SQRDMLAH/SQRDMLSH (reserved size)");         // sqrdmlsh, doublewords
  reserved(0x7e028420, "SQRDMLAH/SQRDMLSH (reserved size)");         // scalar sqrdmlah, a byte
  reserved(0x7ec28c20, "SQRDMLAH/SQRDMLSH (reserved size)");         // scalar sqrdmlsh, a doubleword
  reserved(0x5e229020, "SQDMLAL/SQDMLSL/SQDMULL (reserved size)");   // scalar sqdmlal, a byte
  reserved(0x5ee2b020, "SQDMLAL/SQDMLSL/SQDMULL (reserved size)");   // scalar sqdmlsl, a doubleword
  reserved(0x5e22d020, "SQDMLAL/SQDMLSL/SQDMULL (reserved size)");   // scalar sqdmull, a byte
}
