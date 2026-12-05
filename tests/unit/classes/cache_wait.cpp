// FEAT_DPB, FEAT_DPB2 (DC CVAP, DC CVADP) and FEAT_WFxT (WFET, WFIT).
#include "../core_fixture.h"

static const uint64_t kUnmapped = kBase + kSize + 16;

TEST_CASE("test_dc_cvap_and_cvadp_fault_on_an_unmapped_address_like_dc_cvac") {
  const uint32_t words[2] = {0xd50b7c23, 0xd50b7d23};   // dc cvap, x3 ; dc cvadp, x3
  for (uint32_t word : words) {
    Fx f; fx_new(&f);
    put(&f, kBase, word);
    f.st->x[3] = kUnmapped;
    CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
    CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
    CHECK_EQ(f.ev.code, ARMU_FAULT_READ);
    CHECK_EQ(f.ev.addr, kUnmapped);
    f.st->pc = kBase; f.st->x[3] = kBase + 64;   // mapped: no fault
    run_words(&f, 1);
    CHECK_EQ(f.st->pc, kBase + 4);
    fx_free(&f);
  }
}

TEST_CASE("test_dc_cvap_with_the_zero_register_faults_at_address_zero") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0xd50b7c3f);   // dc cvap, xzr
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.addr, 0);
  fx_free(&f);
}

TEST_CASE("test_a_neighbour_of_dc_cvap_is_not_taken_by_the_class") {
  // dc cvadp is C13; C15 op2 1 is not a cache maintenance the core knows: it keeps stopping by name
  Fx f; fx_new(&f);
  put(&f, kBase, 0xd50b7f23);   // sys #3, C7, C15, #1
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_UNDEFINED);
  fx_free(&f);
}

TEST_CASE("test_wfet_and_wfit_complete_without_waiting_and_keep_the_registers") {
  const uint32_t words[2] = {0xd5031003, 0xd5031023};   // wfet x3 ; wfit x3
  for (uint32_t word : words) {
    Fx f; fx_new(&f);
    put(&f, kBase, word);
    f.st->x[3] = ~0ull;   // a deadline far away
    run_words(&f, 1);
    CHECK_EQ(f.st->pc, kBase + 4);
    CHECK_EQ(f.st->x[3], ~0ull);
    fx_free(&f);
  }
}

TEST_CASE("test_dc_cvap_ends_a_block") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0x91000400);      // add x0, x0, #1
  put(&f, kBase + 4, 0xd50b7c20);  // dc cvap, x0: it can fault
  put(&f, kBase + 8, 0x91000400);
  CHECK_EQ(armu_cpu_run(f.c, 0, ARMU_RUN_BLOCK_EVENTS, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_BLOCK);
  CHECK_EQ(f.ev.size, 8);
  fx_free(&f);
}

TEST_CASE("test_the_id_registers_and_hwcaps_report_dpb_dpb2_and_wfxt") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0xd5380621);      // mrs x1, ID_AA64ISAR1_EL1
  put(&f, kBase + 4, 0xd5380642);  // mrs x2, ID_AA64ISAR2_EL1
  run_words(&f, 2);
  CHECK_EQ(f.st->x[1] & 15, 2);    // DPB = 2: FEAT_DPB and FEAT_DPB2
  CHECK_EQ(f.st->x[2] & 15, 2);    // WFxT = 2: WFET and WFIT
  uint64_t hw[2] = {0, 0};
  REQUIRE_EQ(armu_engine_hwcaps(f.e, hw, 2), ARMU_OK);
  const uint64_t hwcap = hw[0], hwcap2 = hw[1];
  CHECK_EQ(hwcap >> 16 & 1, 1);    // HWCAP_DCPOP
  CHECK_EQ(hwcap2 & 1, 1);         // HWCAP2_DCPODP
  CHECK_EQ(hwcap2 >> 31 & 1, 1);   // HWCAP2_WFXT
  fx_free(&f);
}
