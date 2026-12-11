// armu_event.ran for each kind of event (cpu.h), with and without ARMU_RUN_EXACT. Shared by test_core.cpp, and by test_threads.cpp, whose build
// with compiled code (cmake/compiled_modules.cmake) runs it on compiled code too.
#pragma once
#include "core_fixture.h"

// Runs each case on the cpu c of the engine e, whose direct region is that of core_fixture.h, and checks the kind of its event and ran. Each case
// starts at a page of its own: add x0, x0, #1; b +8; add x0, x0, #100, which never runs; add x0, x0, #1; add x0, x0, #1; then the instruction of
// its event. So x0 is 3 at the event, and ran is 4 and the instruction of the event when it counts.
inline void check_ran_of_each_event(armu_engine *e, armu_cpu *c) {
  struct Case {
    const char *name;
    uint32_t word;      // the instruction of the event; 0 for the bl into the hostcall region, which the case computes
    uint32_t flags;     // added to the flags of the run
    uint64_t x1;
    uint32_t kind, code;
    uint64_t own;       // 1 when ran counts the instruction of the event
  };
  const Case cases[] = {
    {"svc", 0xd4000001, 0, 0, ARMU_EV_SYSCALL, 0, 1},                                   // svc #0
    {"bl into the hostcall region", 0, 0, 0, ARMU_EV_HOSTCALL, 0, 1},                   // bl kHost + 0x10
    {"load fault", 0xf9400021, 0, 0x1000, ARMU_EV_FAULT, ARMU_FAULT_READ, 0},          // ldr x1, [x1], outside the direct region
    {"brk", 0xd4200000, 0, 0, ARMU_EV_FAULT, ARMU_FAULT_BRK, 0},                        // brk #0
    {"undefined", 0xffffffff, 0, 0, ARMU_EV_FAULT, ARMU_FAULT_UNDEFINED, 0},
    {"sysreg trap", 0xd53bd041, ARMU_RUN_TRAP_SYSREG, 0, ARMU_EV_FAULT, ARMU_FAULT_SYSREG, 0},   // mrs x1, tpidr_el0
  };
  const uint32_t prefix[5] = {0x91000400, 0x14000002, 0x91019000, 0x91000400, 0x91000400};
  REQUIRE_EQ(armu_engine_set_hostcall_region(e, kHost, kHostSize), ARMU_OK);
  armu_cpu_state *st = armu_cpu_state_ptr(c);
  for (size_t i = 0; i < sizeof cases / sizeof cases[0]; i++) {
    const uint64_t at = kBase + 0x1000 * (i + 1);
    const uint64_t event_at = at + sizeof prefix;
    const uint32_t word = cases[i].word != 0 ? cases[i].word : 0x94000000 | (uint32_t) (((kHost + 0x10 - event_at) >> 2) & 0x3ffffff);
    REQUIRE_EQ(armu_mem_write(e, at, prefix, sizeof prefix), ARMU_OK);
    REQUIRE_EQ(armu_mem_write(e, event_at, &word, 4), ARMU_OK);
  }
  // The page of the end of the budget: add x0, x0, #1 throughout, so x0 is what ran.
  const uint64_t page = kBase + 0x1000 * (sizeof cases / sizeof cases[0] + 1);
  uint32_t adds[1024];
  for (uint32_t &w : adds) w = 0x91000400;
  REQUIRE_EQ(armu_mem_write(e, page, adds, sizeof adds), ARMU_OK);
  for (uint32_t exact : {0u, (uint32_t) ARMU_RUN_EXACT}) {
    CAPTURE(exact);
    for (size_t i = 0; i < sizeof cases / sizeof cases[0]; i++) {
      CAPTURE(cases[i].name);
      memset(st, 0, sizeof *st);
      st->pc = kBase + 0x1000 * (i + 1);
      st->x[1] = cases[i].x1;
      armu_event ev{};
      REQUIRE_EQ(armu_cpu_run(c, 0, exact | cases[i].flags, &ev), ARMU_OK);
      CHECK_EQ(ev.kind, cases[i].kind);
      if (cases[i].kind == ARMU_EV_FAULT) CHECK_EQ(ev.code, cases[i].code);
      CHECK_EQ(st->x[0], 3);
      CHECK_EQ(ev.ran, 4 + cases[i].own);
    }
    // The end of the budget: an exact run ends after 5 instructions, another at a check point after at least 5.
    memset(st, 0, sizeof *st);
    st->pc = page;
    armu_event ev{};
    REQUIRE_EQ(armu_cpu_run(c, 5, exact, &ev), ARMU_OK);
    CHECK_EQ(ev.kind, ARMU_EV_YIELD);
    CHECK_EQ(ev.code, ARMU_YIELD_BUDGET);
    CHECK_GE(st->x[0], 5);
    if (exact != 0) CHECK_EQ(st->x[0], 5);
    CHECK_EQ(ev.ran, st->x[0]);
    // A stop request made before the run ends it before its first instruction.
    memset(st, 0, sizeof *st);
    st->pc = page;
    armu_cpu_request_stop(c);
    REQUIRE_EQ(armu_cpu_run(c, 0, exact, &ev), ARMU_OK);
    CHECK_EQ(ev.kind, ARMU_EV_YIELD);
    CHECK_EQ(ev.code, ARMU_YIELD_STOP_REQUEST);
    CHECK_EQ(st->x[0], 0);
    CHECK_EQ(ev.ran, 0);
  }
}
