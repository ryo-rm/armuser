// FEAT_LOR (LDLAR and STLLR), FEAT_XS (DSB with the nXS qualifier) and FEAT_CLRBHB (CLRBHB). x1 points into memory in every test.
#include <string.h>
#include <string>
#include "../core_fixture.h"

static const uint64_t kWord = kBase + 0x100;
static const uint64_t kUnmapped = kBase + kSize + 16;
static const uint32_t kMmfr1 = 0xd5380720, kIsar1 = 0xd5380620, kIsar2 = 0xd5380640;   // mrs x0, ID_AA64MMFR1_EL1 / ID_AA64ISAR1_EL1 / ID_AA64ISAR2_EL1

static uint32_t index_of(const char *name) {
  uint32_t k = 0;
  while (k < armu_feature_count() && strcmp(armu_feature_name(k), name) != 0) k++;
  return k;
}
static void lor_run(Fx *f, uint32_t word, uint64_t addr, uint64_t mem, uint64_t x0_in) {
  put(f, kBase, word);
  put64(f, kWord, mem);
  f->st->x[0] = x0_in; f->st->x[1] = addr;
  f->st->pc = kBase;
  CHECK_EQ(armu_cpu_run(f->c, 1, ARMU_RUN_EXACT, &f->ev), ARMU_OK);
}

TEST_CASE("test_ldlar_loads_the_zero_extended_value_of_each_size") {
  Fx f; fx_new(&f);
  lor_run(&f, 0xc8df7c20, kWord, 0x8899aabbccddeeff, ~0ull);   // ldlar x0, [x1]
  CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
  CHECK_EQ(f.st->x[0], 0x8899aabbccddeeff);
  lor_run(&f, 0x88df7c20, kWord, 0x8899aabbccddeeff, ~0ull);   // ldlar w0, [x1]
  CHECK_EQ(f.st->x[0], 0xccddeeff);
  lor_run(&f, 0x48df7c20, kWord, 0x8899aabbccddeeff, ~0ull);   // ldlarh w0, [x1]
  CHECK_EQ(f.st->x[0], 0xeeff);
  lor_run(&f, 0x08df7c20, kWord, 0x8899aabbccddeeff, ~0ull);   // ldlarb w0, [x1]
  CHECK_EQ(f.st->x[0], 0xff);
  fx_free(&f);
}

TEST_CASE("test_stllr_stores_the_low_bytes_of_each_size_and_nothing_else") {
  Fx f; fx_new(&f);
  lor_run(&f, 0xc89f7c20, kWord, 0x1111111111111111, 0x8899aabbccddeeff);   // stllr x0, [x1]
  CHECK_EQ(mem64(&f, kWord), 0x8899aabbccddeeff);
  lor_run(&f, 0x889f7c20, kWord, 0x1111111111111111, 0x8899aabbccddeeff);   // stllr w0, [x1]
  CHECK_EQ(mem64(&f, kWord), 0x11111111ccddeeff);
  lor_run(&f, 0x489f7c20, kWord, 0x1111111111111111, 0x8899aabbccddeeff);   // stllrh w0, [x1]
  CHECK_EQ(mem64(&f, kWord), 0x111111111111eeff);
  lor_run(&f, 0x089f7c20, kWord, 0x1111111111111111, 0x8899aabbccddeeff);   // stllrb w0, [x1]
  CHECK_EQ(mem64(&f, kWord), 0x11111111111111ff);
  lor_run(&f, 0xc89f7c3f, kWord, 0x1111111111111111, 0x8899aabbccddeeff);   // stllr xzr, [x1]
  CHECK_EQ(mem64(&f, kWord), 0);
  fx_free(&f);
}

TEST_CASE("test_an_unaligned_ldlar_and_stllr_fault_as_ldar_and_stlr_do") {
  const uint32_t words[4] = {0xc8df7c20, 0x88df7c20, 0x489f7c20, 0x889f7c20};   // ldlar x0 ; ldlar w0 ; stllrh w0 ; stllr w0
  for (uint32_t word : words) {
    Fx f; fx_new(&f);
    lor_run(&f, word, kWord + 1, 0, 0x1234);
    CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
    CHECK_EQ(f.ev.code, ARMU_FAULT_ALIGN);
    CHECK_EQ(f.ev.addr, kWord + 1);
    CHECK_EQ(f.st->pc, kBase);
    CHECK_EQ(f.st->x[0], 0x1234);
    fx_free(&f);
  }
}

TEST_CASE("test_ldlar_and_stllr_of_an_unmapped_address_fault_by_the_access") {
  Fx f; fx_new(&f);
  lor_run(&f, 0xc8df7c20, kUnmapped, 0, 0x1234);   // ldlar x0, [x1]
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_READ);
  CHECK_EQ(f.st->x[0], 0x1234);
  lor_run(&f, 0xc89f7c20, kUnmapped, 0, 0x1234);   // stllr x0, [x1]
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_WRITE);
  fx_free(&f);
}

TEST_CASE("test_dsb_nxs_and_clrbhb_complete_and_keep_the_registers") {
  const uint32_t words[5] = {0xd503323f, 0xd503363f, 0xd5033a3f, 0xd5033e3f, 0xd50322df};   // dsb oshnxs, nshnxs, ishnxs, synxs ; clrbhb
  for (uint32_t word : words) {
    Fx f; fx_new(&f);
    put(&f, kBase, word);
    for (int r = 0; r < 31; r++) f.st->x[r] = 0x100 + r;
    run_words(&f, 1);
    CHECK_EQ(f.st->pc, kBase + 4);
    for (int r = 0; r < 31; r++) CHECK_EQ(f.st->x[r], 0x100u + r);
    fx_free(&f);
  }
}

TEST_CASE("test_the_neighbours_of_dsb_nxs_stay_undefined") {
  // CRm bits 1:0 of the nXS form are 10; with another value the word is not allocated (op2 = 1 is no other barrier).
  const uint32_t words[3] = {0xd503303f, 0xd503313f, 0xd503333f};
  for (uint32_t word : words) {
    Fx f; fx_new(&f);
    put(&f, kBase, word);
    CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
    CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
    CHECK_EQ(f.ev.code, ARMU_FAULT_UNDEFINED);
    fx_free(&f);
  }
}

TEST_CASE("test_the_id_fields_and_the_linux_bits_of_the_three_features") {
  struct { const char *name; uint32_t mrs; int lsb; } rows[3] = {{"FEAT_LOR", kMmfr1, 16}, {"FEAT_XS", kIsar1, 56}, {"FEAT_CLRBHB", kIsar2, 28}};
  for (auto &r : rows) {
    const uint32_t k = index_of(r.name);
    CHECK_EQ(k < armu_feature_count(), 1);
    Fx f; fx_new_with(&f, fset_base() | fset_mask(k));
    put(&f, kBase, r.mrs);
    run_words(&f, 1);
    CHECK_EQ(f.st->x[0], 1ull << r.lsb);
    uint64_t hw[2] = {0, 0};
    REQUIRE_EQ(armu_engine_hwcaps(f.e, hw, 2), ARMU_OK);
    const uint64_t hwcap = hw[0], hwcap2 = hw[1];
    CHECK_EQ(hwcap, 0x803);   // no Linux hwcap names the feature
    CHECK_EQ(hwcap2, 0);
    fx_free(&f);
  }
}

TEST_CASE("test_an_engine_without_the_feature_refuses_its_words_by_name") {
  const struct { const char *name; uint32_t word; } rows[2] = {{"FEAT_LOR", 0xc8df7c20}, {"FEAT_XS", 0xd503323f}};
  for (auto &r : rows) {
    Fx f; fx_new_with(&f, fset_default() & ~fset_mask(index_of(r.name)));
    put(&f, kBase, r.word);
    CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
    CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
    CHECK_EQ(f.ev.code, ARMU_FAULT_UNDEFINED);
    char text[96];
    armu_event_text(f.c, text, sizeof text);
    const std::string want = std::string(r.name) + " is disabled for this engine";
    CHECK_EQ(std::string(text), want.c_str());
    fx_free(&f);
  }
}

// CLRBHB is HINT #22: a CPU without FEAT_CLRBHB runs it as a NOP, so an engine without the feature does too.
TEST_CASE("test_an_engine_without_clrbhb_runs_it_as_a_nop") {
  Fx f; fx_new_with(&f, fset_default() & ~fset_mask(index_of("FEAT_CLRBHB")));
  put(&f, kBase, 0xd50322df);
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
  CHECK_EQ(f.st->pc, kBase + 4);
  fx_free(&f);
}
