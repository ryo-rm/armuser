// The feature set of an engine (armu_config.features): what it reports in the ID registers and in the Linux hwcaps, and which instructions it executes.
// Nothing here names the features the core has: the tests walk the list of armu_feature_name, and take an instruction of each feature from the table the
// decoder itself uses (core/decode.h).
#include <string.h>
#include <set>
#include <string>
#include "../core_fixture.h"
#include "core/decode.h"

static uint32_t enc(uint32_t mrs_word) { return (mrs_word >> 5) & 0xffff; }
static const uint32_t kPfr0 = 0xd5380400, kIsar0 = 0xd5380600, kIsar1 = 0xd5380620, kIsar2 = 0xd5380640, kMmfr1 = 0xd5380720;   // mrs x0, ID_AA64PFR0_EL1 / ID_AA64ISAR0_EL1 / ID_AA64ISAR1_EL1 / ID_AA64ISAR2_EL1 / ID_AA64MMFR1_EL1

// The set of a level as one word, and what the core lacks of it as the result (a count, or a negative code), as the tests below walk them.
static int32_t level_set(const char *level, uint64_t *set) {
  uint32_t missing = 0;
  const int32_t rc = armu_level_features(level, set, 1, &missing);
  return rc == ARMU_OK ? (int32_t) missing : rc;
}

// The index of a feature by name, or the count.
static uint32_t index_of(const char *name) {
  uint32_t k = 0;
  while (k < armu_feature_count() && strcmp(armu_feature_name(k), name) != 0) k++;
  return k;
}
// feature and everything that cannot be selected without it, as a set.
static uint64_t with_dependents(uint64_t feature) {
  uint64_t set = feature;
  for (uint32_t round = 0; round < armu_feature_count(); round++)
    for (uint32_t k = 0; k < armu_feature_count(); k++)
      if (fset_requires(k) & set) set |= fset_mask(k);
  return set;
}
// feature and everything it cannot be selected without, on top of the base.
static uint64_t alone(uint32_t k) { return fset_base() | fset_mask(k) | fset_requires(k); }

// What an engine tells a guest: the five ID registers that hold feature fields, as the guest reads them, and the hwcaps.
struct Report { uint64_t pfr0, isar0, isar1, isar2, mmfr1, hwcap, hwcap2; };
static Report report(uint64_t features) {
  Fx f; fx_new_with(&f, features);
  Report r = {};
  put(&f, kBase, kPfr0); put(&f, kBase + 4, kIsar0 | 1); put(&f, kBase + 8, kIsar1 | 2); put(&f, kBase + 12, kIsar2 | 3); put(&f, kBase + 16, kMmfr1 | 4);
  run_words(&f, 5);
  r.pfr0 = f.st->x[0]; r.isar0 = f.st->x[1]; r.isar1 = f.st->x[2]; r.isar2 = f.st->x[3]; r.mmfr1 = f.st->x[4];
  uint64_t v = 0;
  REQUIRE_EQ(armu_sysreg_read(f.c, enc(kIsar0), &v), ARMU_OK);
  CHECK_EQ(v, r.isar0);   // the host reads what the guest reads
  uint64_t hw[2] = {0, 0};
  REQUIRE_EQ(armu_engine_hwcaps(f.e, hw, 2), ARMU_OK);
  r.hwcap = hw[0]; r.hwcap2 = hw[1];
  CHECK_EQ(fset_engine(f.e), features);
  fx_free(&f);
  return r;
}
// An ID register that holds what both hold: its fields are four bits wide and a larger value includes a smaller one.
static uint64_t fields_max(uint64_t a, uint64_t b) {
  uint64_t out = 0;
  for (int lsb = 0; lsb < 64; lsb += 4) {
    const uint64_t x = (a >> lsb) & 15, y = (b >> lsb) & 15;
    out |= (x > y ? x : y) << lsb;
  }
  return out;
}
// The report of a set, put together from the reports of its features one at a time.
static Report sum_of(uint64_t features) {
  Report r = report(fset_base());
  for (uint32_t k = 0; k < armu_feature_count(); k++) {
    if (!(features & fset_mask(k))) continue;
    const Report one = report(alone(k));
    r.pfr0 = fields_max(r.pfr0, one.pfr0); r.isar0 = fields_max(r.isar0, one.isar0); r.isar1 = fields_max(r.isar1, one.isar1); r.isar2 = fields_max(r.isar2, one.isar2); r.mmfr1 = fields_max(r.mmfr1, one.mmfr1);
    r.hwcap |= one.hwcap; r.hwcap2 |= one.hwcap2;
  }
  return r;
}
static bool same(const Report &a, const Report &b) { return memcmp(&a, &b, sizeof a) == 0; }

TEST_CASE("test_the_feature_list_has_names_and_one_bit_each") {
  const uint32_t n = armu_feature_count();
  uint64_t seen = 0;
  for (uint32_t k = 0; k < n; k++) {
    const uint64_t id = fset_mask(k);
    CHECK_EQ(strncmp(armu_feature_name(k), "FEAT_", 5), 0);
    CHECK_EQ(id != 0 && (id & (id - 1)) == 0, 1);   // one bit
    CHECK_EQ(seen & id, 0);                          // of its own
    CHECK_EQ(fset_requires(k) & id, 0);
    seen |= id;
  }
  CHECK_EQ(armu_feature_name(n) == NULL, 1);
  uint64_t none = 77;
  CHECK_EQ(armu_feature_mask(n, &none, 1), ARMU_ERR_ARG);   // no feature, no set
  CHECK_EQ(none, 77);
  CHECK_EQ(fset_default() & ~seen, 0);
  CHECK_EQ(fset_base(), fset_mask(index_of("FEAT_FP")) | fset_mask(index_of("FEAT_AdvSIMD")));
  CHECK_EQ(fset_base() & ~fset_default(), 0);
}

TEST_CASE("test_an_engine_without_a_set_has_every_feature_the_core_reports") {
  Fx f; fx_new(&f);
  CHECK_EQ(fset_engine(f.e), fset_default());
  fx_free(&f);
  CHECK_EQ(same(report(fset_default()), sum_of(fset_default())), 1);
}

TEST_CASE("test_the_base_engine_reports_fp_and_advsimd_only") {
  const Report r = report(fset_base());
  CHECK_EQ(r.pfr0, 0x11);     // EL0 and EL1 in AArch64; FP = 0 and AdvSIMD = 0, which mean implemented
  CHECK_EQ(r.isar0, 0);
  CHECK_EQ(r.isar1, 0);
  CHECK_EQ(r.isar2, 0);
  CHECK_EQ(r.mmfr1, 0);
  CHECK_EQ(r.hwcap, 0x803);   // HWCAP_FP, HWCAP_ASIMD, HWCAP_CPUID
  CHECK_EQ(r.hwcap2, 0);
}

TEST_CASE("test_a_feature_alone_is_reported_in_the_linux_bits_and_the_id_field_of_its_name") {
  const Report lse = report(alone(index_of("FEAT_LSE")));
  CHECK_EQ(lse.hwcap, 0x803 | 1 << 8);          // HWCAP_ATOMICS
  CHECK_EQ(lse.isar0, 2ull << 20);              // ID_AA64ISAR0_EL1.Atomic
  const Report pmull = report(alone(index_of("FEAT_PMULL")));
  CHECK_EQ(pmull.hwcap, 0x803 | 1 << 3 | 1 << 4);   // HWCAP_AES, which it requires, and HWCAP_PMULL
  CHECK_EQ(pmull.isar0, 2ull << 4);             // ID_AA64ISAR0_EL1.AES
  const Report frint = report(alone(index_of("FEAT_FRINTTS")));
  CHECK_EQ(frint.hwcap2, 1 << 8);               // HWCAP2_FRINT
  CHECK_EQ(frint.isar1, 1ull << 32);            // ID_AA64ISAR1_EL1.FRINTTS
  const Report dpb2 = report(alone(index_of("FEAT_DPB2")));
  CHECK_EQ(dpb2.hwcap, 0x803 | 1 << 16);        // HWCAP_DCPOP, which it requires
  CHECK_EQ(dpb2.hwcap2, 1);                     // HWCAP2_DCPODP
  CHECK_EQ(dpb2.isar1, 2);                      // ID_AA64ISAR1_EL1.DPB
  const Report wfxt = report(alone(index_of("FEAT_WFxT")));
  CHECK_EQ(wfxt.hwcap2, 1ull << 31);            // HWCAP2_WFXT
  CHECK_EQ(wfxt.isar2, 2);                      // ID_AA64ISAR2_EL1.WFxT
}

TEST_CASE("test_an_engine_without_a_feature_reports_exactly_the_others") {
  const Report all = report(fset_default());
  for (uint32_t k = 0; k < armu_feature_count(); k++) {
    const uint64_t id = fset_mask(k);
    if (!(fset_default() & id) || (fset_base() & id)) continue;
    const uint64_t set = fset_default() & ~with_dependents(id);
    const Report r = report(set);
    CHECK_EQ(same(r, sum_of(set)), 1);
    CHECK_EQ(same(r, all), 0);   // the guest can tell
  }
}

TEST_CASE("test_engine_new_refuses_a_set_no_engine_can_have") {
  armu_engine *e = NULL;
  armu_config cfg = ARMU_CONFIG_INIT; cfg.code_chunk_insns = g_code_chunk;
  cfg.feature_words = 1;
  uint64_t set = fset_default() & ~fset_mask(index_of("FEAT_FP"));   // without a base feature
  cfg.features = &set;
  CHECK_EQ(armu_engine_new(&cfg, &e), ARMU_ERR_ARG);
  set = fset_base() | fset_mask(index_of("FEAT_PMULL"));    // without FEAT_AES, which FEAT_PMULL requires
  CHECK_EQ(armu_engine_new(&cfg, &e), ARMU_ERR_ARG);
  set = fset_default() | 1ull << 63;                             // a bit of no feature
  CHECK_EQ(armu_engine_new(&cfg, &e), ARMU_ERR_UNIMPL);
  CHECK_EQ(e == NULL, 1);
}

// One instruction of the feature, in an engine: every register points into mapped memory, so that a load or a store of the feature has somewhere to go.
static void run_feature_word(Fx *f, uint32_t word) {
  put(f, kBase, word);
  for (uint64_t &x : f->st->x) x = kBase + 0x8000;
  f->st->sp = kBase + 0x8000;
  CHECK_EQ(armu_cpu_run(f->c, 1, ARMU_RUN_EXACT, &f->ev), ARMU_OK);
}

TEST_CASE("test_an_instruction_of_each_feature_runs_with_the_feature_and_faults_without_it") {
  for (uint32_t k = 0; k < armu_feature_count(); k++) {
    const uint64_t id = fset_mask(k);
    if (!(fset_default() & id) || (fset_base() & id)) continue;
    const uint32_t word = armu::armu_core_feature_word(k);
    if (word == 0 && strcmp(armu_feature_name(k), "FEAT_CLRBHB") == 0) continue;   // its one instruction is a hint, a NOP without the feature
    CHECK_EQ(word != 0, 1);   // every other feature that can be left out has an instruction
    Fx on; fx_new(&on);
    run_feature_word(&on, word);
    CHECK_EQ(on.ev.kind, ARMU_EV_YIELD);
    CHECK_EQ(on.st->pc, kBase + 4);
    fx_free(&on);
    Fx off; fx_new_with(&off, fset_default() & ~with_dependents(id));
    run_feature_word(&off, word);
    CHECK_EQ(off.ev.kind, ARMU_EV_FAULT);
    CHECK_EQ(off.ev.code, ARMU_FAULT_UNDEFINED);
    CHECK_EQ(off.ev.insn, word);
    CHECK_EQ(off.st->pc, kBase);
    char text[96];
    armu_event_text(off.c, text, sizeof text);
    const std::string want = std::string(armu_feature_name(k)) + " is disabled for this engine";
    CHECK_EQ(std::string(text), want.c_str());
    fx_free(&off);
  }
}

TEST_CASE("test_engines_with_different_sets_decode_the_same_word_each_for_itself") {
  const uint32_t k = index_of("FEAT_CRC32");
  const uint32_t word = armu::armu_core_feature_word(k);
  Fx with; fx_new(&with);
  Fx without; fx_new_with(&without, fset_default() & ~fset_mask(k));
  run_feature_word(&without, word);
  run_feature_word(&with, word);
  CHECK_EQ(with.ev.kind, ARMU_EV_YIELD);
  CHECK_EQ(without.ev.kind, ARMU_EV_FAULT);
  fx_free(&with); fx_free(&without);
}

TEST_CASE("test_sysreg_width") {
  Fx f; fx_new(&f);
  uint64_t v = 0;
  REQUIRE_EQ(armu_sysreg_read(f.c, 0xc000, &v), ARMU_OK);
  CHECK_EQ(armu_sysreg_read(f.c, 0x1c000, &v), ARMU_ERR_ARG);
  CHECK_EQ(armu_sysreg_read(f.c, 0x8000c000, &v), ARMU_ERR_ARG);
  fx_free(&f);
}

TEST_CASE("test_fixed_fp16") {
  Fx f; fx_new_with(&f, fset_default() & ~with_dependents(fset_mask(index_of("FEAT_FP16"))));
  for (uint32_t shape : {0x0f000000u, 0x4f000000u, 0x5f000000u}) {
    for (uint32_t op : {0xe420u, 0x2000e420u, 0xfc20u, 0x2000fc20u}) {
      for (uint32_t imm : {16u, 28u, 29u, 31u, 32u, 64u}) {
        if (imm == 64 && shape == 0x0f000000) continue;
        f.st->pc = kBase;
        run_feature_word(&f, shape | op | (imm << 16));
        if (imm < 32) {
          CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
          CHECK_EQ(f.ev.code, ARMU_FAULT_UNDEFINED);
          CHECK_EQ(f.st->pc, kBase);
        } else {
          CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
        }
      }
    }
  }
  fx_free(&f);
}

TEST_CASE("test_fz16_is_res0_in_an_engine_without_half_precision") {
  Fx f; fx_new_with(&f, fset_default() & ~with_dependents(fset_mask(index_of("FEAT_FP16"))));
  put(&f, kBase, 0xd51b4401);       // msr fpcr, x1
  put(&f, kBase + 4, 0xd53b4402);   // mrs x2, fpcr
  f.st->x[1] = ~0ull;
  run_words(&f, 2);
  CHECK_EQ(f.st->x[2], 0x07c00000);
  fx_free(&f);
}

TEST_CASE("test_a_run_refuses_fz16_in_an_engine_without_half_precision") {
  Fx f; fx_new_with(&f, fset_default() & ~with_dependents(fset_mask(index_of("FEAT_FP16"))));
  f.st->fpcr = 1u << 19;
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_ERR_ARG);
  fx_free(&f);
}

// ---- levels of the architecture ----
// What each level of the Arm architecture makes mandatory, by hand from Features.json of tests/e2e/inputs.cmake (packages/core/test/levels.test.ts derives the same
// from it): the features of the table that the set of the level holds, and the EL0-visible features that the core lacks, as a level adds them to the level
// before it. A v9 level is the v8 level it implies, plus what v9 adds.
typedef std::set<std::string> Names;
struct Step { const char *level; Names set, missing; };
static const Step kSteps[] = {
  {"v8.1", {"FEAT_LSE", "FEAT_CRC32", "FEAT_RDM", "FEAT_LOR"}, {}},
  {"v8.2", {"FEAT_DPB"}, {}},
  {"v8.3", {"FEAT_JSCVT", "FEAT_FCMA", "FEAT_LRCPC"}, {"FEAT_PAuth"}},
  {"v8.4", {"FEAT_DotProd", "FEAT_LRCPC2", "FEAT_FlagM", "FEAT_DIT"}, {"FEAT_LSE2"}},
  {"v8.5", {"FEAT_FlagM2", "FEAT_FRINTTS", "FEAT_SB", "FEAT_DPB2"}, {"FEAT_BTI", "FEAT_SPECRES"}},
  {"v8.6", {"FEAT_BF16", "FEAT_I8MM"}, {"FEAT_PAuth2", "FEAT_ECV"}},
  {"v8.7", {"FEAT_WFxT", "FEAT_XS"}, {"FEAT_AFP"}},
  {"v8.8", {}, {"FEAT_HBC", "FEAT_MOPS"}},
  {"v8.9", {"FEAT_CLRBHB"}, {"FEAT_CSSC", "FEAT_SPECRES2"}},
};
// The set and the missing names of the level k (0 = v8.0 ... 9 = v8.9) by the steps above.
static void expect_v8(size_t k, Names *set, Names *missing) {
  set->clear(); missing->clear();
  for (size_t i = 0; i < k; i++) { set->insert(kSteps[i].set.begin(), kSteps[i].set.end()); missing->insert(kSteps[i].missing.begin(), kSteps[i].missing.end()); }
}
static Names names_of(uint64_t set) {
  Names out;
  for (uint32_t k = 0; k < armu_feature_count(); k++) if ((set & fset_mask(k)) && !(fset_base() & fset_mask(k))) out.insert(armu_feature_name(k));
  return out;
}
static Names missing_of(const char *level, int32_t n) {
  Names out;
  for (int32_t i = 0; i < n; i++) { const char *m = armu_level_missing(level, i); CHECK_EQ(m != NULL, 1); out.insert(m); }
  CHECK_EQ(armu_level_missing(level, n) == NULL, 1);
  CHECK_EQ(out.size(), (size_t)n);   // no name twice
  return out;
}

TEST_CASE("test_the_levels_are_listed_by_name") {
  CHECK_EQ(armu_level_count(), 16);
  CHECK_EQ(std::string(armu_level_name(0)), "v8.0");
  CHECK_EQ(std::string(armu_level_name(9)), "v8.9");
  CHECK_EQ(std::string(armu_level_name(10)), "v9.0");
  CHECK_EQ(std::string(armu_level_name(15)), "v9.5");
  CHECK_EQ(armu_level_name(16) == NULL, 1);
}

TEST_CASE("test_v8_0_is_the_base_and_needs_nothing_else") {
  uint64_t set = 0;
  uint32_t missing = 77;
  CHECK_EQ(armu_level_features("v8.0", &set, 1, &missing), ARMU_OK);
  CHECK_EQ(missing, 0);
  CHECK_EQ(set, fset_base());
}

TEST_CASE("test_an_unknown_level_is_an_error") {
  uint64_t set = 77;
  const char *bad[] = {"", "v8", "v8.10", "v8.0 ", "V8.0", "v7.0", "v9.6", "v8.", "FEAT_LSE"};
  for (const char *name : bad) {
    CHECK_EQ(armu_level_features(name, &set, 1, NULL), ARMU_ERR_ARG);
    CHECK_EQ(armu_level_missing(name, 0) == NULL, 1);
  }
  CHECK_EQ(set, 77);   // untouched
  CHECK_EQ(armu_level_features(NULL, &set, 1, NULL), ARMU_ERR_ARG);
  CHECK_EQ(armu_level_features("v8.0", NULL, 1, NULL), ARMU_ERR_ARG);
  CHECK_EQ(armu_level_missing(NULL, 0) == NULL, 1);
}

TEST_CASE("test_the_set_of_a_v8_level_holds_what_the_level_makes_mandatory_and_names_what_the_core_lacks") {
  for (size_t k = 0; k < 10; k++) {
    const char *level = armu_level_name((uint32_t)k);
    Names set, missing;
    expect_v8(k, &set, &missing);
    uint64_t got = 0;
    const int32_t n = level_set(level, &got);
    CHECK_EQ(n >= 0, 1);
    CHECK_EQ(fset_base() & ~got, 0);
    CHECK_EQ(names_of(got) == set, 1);
    CHECK_EQ(missing_of(level, n) == missing, 1);
  }
}

TEST_CASE("test_a_v9_level_is_the_v8_level_it_implies_with_half_precision_and_what_v9_adds") {
  const Names v9_adds[] = {{}, {}, {}, {}, {}, {"FEAT_CPA", "FEAT_LUT", "FEAT_FAMINMAX"}};
  for (size_t k = 0; k < 6; k++) {
    const char *level = armu_level_name(10 + (uint32_t)k);
    Names set, missing;
    expect_v8(k + 5 < 9 ? k + 5 : 9, &set, &missing);
    set.insert("FEAT_FP16"); set.insert("FEAT_FHM");
    missing.insert(v9_adds[k].begin(), v9_adds[k].end());
    uint64_t got = 0;
    const int32_t n = level_set(level, &got);
    CHECK_EQ(names_of(got) == set, 1);
    CHECK_EQ(missing_of(level, n) == missing, 1);
  }
}

TEST_CASE("test_the_set_of_a_level_grows_with_the_level_and_every_set_makes_an_engine") {
  uint64_t prev[16] = {};
  for (uint32_t k = 0; k < armu_level_count(); k++) {
    uint64_t set = 0;
    CHECK_EQ(level_set(armu_level_name(k), &set) >= 0, 1);
    if (k >= 1 && k < 10) CHECK_EQ(prev[k - 1] & ~set, 0);               // v8.n holds v8.(n-1)
    if (k >= 11) CHECK_EQ(prev[k - 1] & ~set, 0);                        // v9.n holds v9.(n-1)
    if (k >= 10) CHECK_EQ(prev[(k - 10 + 5 < 9 ? k - 10 + 5 : 9)] & ~set, 0);   // v9.n holds the v8 level it implies
    prev[k] = set;
    Fx f; fx_new_with(&f, set);
    CHECK_EQ(fset_engine(f.e), set);
    fx_free(&f);
  }
  CHECK_EQ(prev[1] != prev[0], 1);
}

TEST_CASE("test_the_optional_features_are_added_by_the_caller_on_top_of_a_level") {
  uint64_t set = 0;
  CHECK_EQ(level_set("v8.2", &set) >= 0, 1);
  set |= fset_mask(index_of("FEAT_AES")) | fset_mask(index_of("FEAT_FP16"));
  Fx f; fx_new_with(&f, set);
  CHECK_EQ(fset_engine(f.e), set);
  fx_free(&f);
}

// A feature set is an array of 64-bit words, and feature k has the bit armu_feature_bit(k) of the whole array, in word bit / 64. A function that fills a set writes
// the words it has and zeroes the rest, and says ARMU_ERR_SIZE, writing nothing, when a feature lies beyond the words it is given; a function that reads a set takes the
// words it is not given as 0.
TEST_CASE("test_a_feature_set_is_counted_in_words_and_every_feature_has_a_bit_of_its_own") {
  const size_t words = armu_feature_words();
  CHECK_GE(words, 1);
  std::set<uint32_t> bits;
  for (uint32_t k = 0; k < armu_feature_count(); k++) {
    const uint32_t bit = armu_feature_bit(k);
    CHECK_LT(bit, 64 * words);
    CHECK_EQ(bits.insert(bit).second, true);
    uint64_t one[4];
    memset(one, 0xaa, sizeof one);
    CHECK_EQ(armu_feature_mask(k, one, 4), ARMU_OK);
    for (size_t w = 0; w < 4; w++) CHECK_EQ(one[w], w == bit / 64 ? uint64_t(1) << (bit % 64) : 0);
    CHECK_EQ(armu_feature_mask(k, one, 0), ARMU_ERR_SIZE);
  }
  CHECK_EQ(armu_feature_bit(armu_feature_count()), UINT32_MAX);
  uint64_t set[4] = {77, 77, 77, 77};
  CHECK_EQ(armu_feature_mask(armu_feature_count(), set, 4), ARMU_ERR_ARG);
  CHECK_EQ(armu_feature_requires(armu_feature_count(), set, 4), ARMU_ERR_ARG);
  CHECK_EQ(set[0], 77);
  CHECK_EQ(armu_feature_mask(0, NULL, 1), ARMU_ERR_ARG);
}

TEST_CASE("test_the_sets_the_core_names_are_written_as_words_and_refused_where_the_words_do_not_reach") {
  uint64_t two[2], four[4], none[1] = {77};
  memset(two, 0xaa, sizeof two);
  memset(four, 0xaa, sizeof four);
  CHECK_EQ(armu_features_default(four, 4), ARMU_OK);
  for (size_t w = 1; w < 4; w++) CHECK_EQ(four[w], 0);
  CHECK_EQ(armu_features_default(two, 2), ARMU_OK);
  CHECK_EQ(two[0], four[0]);
  CHECK_EQ(armu_features_default(none, 0), ARMU_ERR_SIZE);
  CHECK_EQ(none[0], 77);
  CHECK_EQ(armu_features_default(NULL, 4), ARMU_ERR_ARG);
  uint64_t base[4];
  CHECK_EQ(armu_features_base(base, 4), ARMU_OK);
  CHECK_EQ(base[0] != 0 && (base[0] & ~four[0]) == 0, true);
  CHECK_EQ(armu_features_base(none, 0), ARMU_ERR_SIZE);
  CHECK_EQ(armu_feature_requires(index_of("FEAT_PMULL"), four, 4), ARMU_OK);
  CHECK_EQ(four[0], uint64_t(1) << armu_feature_bit(index_of("FEAT_AES")));
  Fx f; fx_new(&f);
  memset(four, 0xaa, sizeof four);
  CHECK_EQ(armu_engine_features(f.e, four, 4), ARMU_OK);
  CHECK_EQ(four[0], fset_default());
  for (size_t w = 1; w < 4; w++) CHECK_EQ(four[w], 0);
  CHECK_EQ(armu_engine_features(f.e, none, 0), ARMU_ERR_SIZE);
  CHECK_EQ(armu_engine_features(NULL, four, 4), ARMU_ERR_ARG);
  CHECK_EQ(armu_engine_features(f.e, NULL, 4), ARMU_ERR_ARG);
  fx_free(&f);
}

// A set that armu_config names is read as words, the ones it is not given being 0.
TEST_CASE("test_a_configuration_takes_its_set_as_words") {
  armu_engine *e = NULL;
  uint64_t set[3] = {fset_base(), 0, 0};
  armu_config cfg = ARMU_CONFIG_INIT;
  cfg.features = set;
  cfg.feature_words = 3;
  CHECK_EQ(armu_engine_new(&cfg, &e), ARMU_OK);
  CHECK_EQ(fset_engine(e), fset_base());
  armu_engine_free(e);
  cfg.feature_words = 1;                       // the words not given are 0
  CHECK_EQ(armu_engine_new(&cfg, &e), ARMU_OK);
  armu_engine_free(e);
  set[2] = 1;                                  // a bit of a feature this version does not have
  cfg.feature_words = 3;
  CHECK_EQ(armu_engine_new(&cfg, &e), ARMU_ERR_UNIMPL);
  CHECK_EQ(e == NULL, 1);
  cfg.feature_words = 2;                       // and the same bit when the words do not reach it
  CHECK_EQ(armu_engine_new(&cfg, &e), ARMU_OK);
  armu_engine_free(e);
  cfg.feature_words = 0;                       // a set of no words is the empty set, which lacks the base
  CHECK_EQ(armu_engine_new(&cfg, &e), ARMU_ERR_ARG);
}

TEST_CASE("test_the_hwcaps_are_words_and_the_words_past_the_core_are_0") {
  Fx f; fx_new(&f);
  uint64_t w[4];
  memset(w, 0xaa, sizeof w);
  CHECK_EQ(armu_engine_hwcaps(f.e, w, 4), ARMU_OK);
  CHECK_EQ(w[0] & (1 << 11), 1 << 11);         // HWCAP_CPUID
  CHECK_EQ(w[1] != 0, true);                   // the default engine has features with an AT_HWCAP2 bit
  CHECK_EQ(w[2], 0);
  CHECK_EQ(w[3], 0);
  uint64_t one[1] = {77};
  CHECK_EQ(armu_engine_hwcaps(f.e, one, 1), ARMU_ERR_SIZE);   // AT_HWCAP2 lies beyond the words
  CHECK_EQ(one[0], 77);
  CHECK_EQ(armu_engine_hwcaps(f.e, w, 0), ARMU_ERR_SIZE);
  CHECK_EQ(armu_engine_hwcaps(f.e, NULL, 4), ARMU_ERR_ARG);
  CHECK_EQ(armu_engine_hwcaps(NULL, w, 4), ARMU_ERR_ARG);
  fx_free(&f);
  Fx g; fx_new_with(&g, fset_base());          // an engine without a feature that has an AT_HWCAP2 bit: the one word is enough
  CHECK_EQ(armu_engine_hwcaps(g.e, one, 1), ARMU_OK);
  fx_free(&g);
}

TEST_CASE("test_a_level_gives_its_set_as_words_and_the_count_of_what_the_core_lacks_through_a_pointer") {
  uint64_t set[4];
  uint32_t missing = 77;
  memset(set, 0xaa, sizeof set);
  CHECK_EQ(armu_level_features("v8.3", set, 4, &missing), ARMU_OK);
  CHECK_EQ(missing >= 1, true);                // FEAT_PAuth
  CHECK_EQ(std::string(armu_level_missing("v8.3", 0)), "FEAT_PAuth");
  for (size_t w = 1; w < 4; w++) CHECK_EQ(set[w], 0);
  CHECK_EQ(armu_level_features("v8.3", set, 4, NULL), ARMU_OK);   // the count is not asked for
  uint64_t none[1] = {77};
  CHECK_EQ(armu_level_features("v8.3", none, 0, &missing), ARMU_ERR_SIZE);
  CHECK_EQ(none[0], 77);
  CHECK_EQ(armu_level_features("v7", set, 4, &missing), ARMU_ERR_ARG);
}
