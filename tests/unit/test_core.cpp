// Core unit tests. Each test places a few instruction words in the direct region, runs, and compares registers, pc and the Event.
// Words are written as hex with the assembly in a comment.
#define DOCTEST_CONFIG_IMPLEMENT
#include <stdlib.h>
#include <string.h>
#include <atomic>
#include <string>
#include <thread>
#include "thread_wait.h"
#include "core_fixture.h"
#include "event_ran.h"

static void add_one_page(Fx *f, uint64_t addr) {  // add x0, x0, #1 over one 4 KiB page
  for (uint64_t a = addr; a < addr + 4096; a += 4) put(f, a, 0x91000400);
}

TEST_CASE("test_add_exact_one") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0x91000c20);  // add x0, x1, #3
  f.st->x[1] = 10;
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
  CHECK_EQ(f.ev.code, ARMU_YIELD_BUDGET);
  CHECK_EQ(f.st->x[0], 13);
  CHECK_EQ(f.st->pc, kBase + 4);
  fx_free(&f);
}

TEST_CASE("test_svc_is_syscall") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0xd4002461);  // svc #0x123
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_SYSCALL);
  CHECK_EQ(f.ev.code, 0x123);
  CHECK_EQ(f.st->pc, kBase + 4);
  fx_free(&f);
}

TEST_CASE("test_unallocated_word_is_undefined") {
  Fx f; fx_new(&f);
  char text[96];
  put(&f, kBase, 0xffffffff);
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_UNDEFINED);
  CHECK_EQ(f.ev.insn, 0xffffffff);
  CHECK_EQ(f.st->pc, kBase);
  armu_event_text(f.c, text, sizeof text);
  CHECK_EQ(std::string(text), "unallocated, or a should-be-zero/one field off its value (Arm AARCHMRS JSON)");
  // ldxr x0, [x1] with Rs = 0 instead of its should-be-one 11111: allocated and CONSTRAINED UNPREDICTABLE, undefined here.
  put(&f, kBase, 0xc8407c20);
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.code, ARMU_FAULT_UNDEFINED);
  armu_event_text(f.c, text, sizeof text);
  CHECK_EQ(std::string(text), "unallocated, or a should-be-zero/one field off its value (Arm AARCHMRS JSON)");
  fx_free(&f);
}

// The instructions that leave EL0 for a higher exception level, or return from one, are undefined at EL0, and named as that.
TEST_CASE("test_exception_level_instructions_are_undefined_by_name") {
  Fx f; fx_new(&f);
  char text[96];
  const struct { uint32_t word; const char *name; } cases[] = {
    {0xd4000002, "HVC (UNDEFINED at EL0)"}, {0xd4000023, "SMC (UNDEFINED at EL0)"}, {0xd69f03e0, "ERET (UNDEFINED at EL0)"}, {0xd6bf03e0, "DRPS (UNDEFINED at EL0)"}};
  for (const auto &c : cases) {
    put(&f, kBase, c.word);
    f.st->pc = kBase;
    CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
    CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
    CHECK_EQ(f.ev.code, ARMU_FAULT_UNDEFINED);
    armu_event_text(f.c, text, sizeof text);
    CHECK_EQ(std::string(text), c.name);
  }
  fx_free(&f);
}

TEST_CASE("test_instruction_of_a_feature_outside_the_list_is_named_as_such") {
  const uint32_t words[3] = {0x54000010, 0xdac10001, 0xdac02020};  // bc.eq #0 (FEAT_HBC) ; pacia x1, x0 (FEAT_PAuth) ; abs x0, x1 (FEAT_CSSC)
  for (int i = 0; i < 3; i++) {
    Fx f; fx_new(&f);
    char text[96];
    put(&f, kBase, words[i]);
    CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
    CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
    CHECK_EQ(f.ev.code, ARMU_FAULT_UNDEFINED);
    CHECK_EQ(f.ev.insn, words[i]);
    armu_event_text(f.c, text, sizeof text);
    CHECK_EQ(std::string(text), "outside the feature list of the core");
    fx_free(&f);
  }
}

TEST_CASE("test_unknown_sysreg_is_named") {
  Fx f; fx_new(&f);
  char text[96];
  put(&f, kBase, 0xd53bf200);  // mrs x0, S3_3_C15_C2_0
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_SYSREG);
  armu_event_text(f.c, text, sizeof text);
  CHECK_EQ(std::string(text), "mrs S3_3_C15_C2_0");
  fx_free(&f);
}

TEST_CASE("test_load_outside_faults_without_writeback") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0xf8408c20);  // ldr x0, [x1, #8]!
  f.st->x[0] = 0x1111;
  f.st->x[1] = 0x1000;  // outside the direct region
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_READ);
  CHECK_EQ(f.ev.addr, 0x1008);
  CHECK_EQ(f.ev.size, 8);
  CHECK_EQ(f.st->pc, kBase);
  CHECK_EQ(f.st->x[0], 0x1111);
  CHECK_EQ(f.st->x[1], 0x1000);  // the base was not written back
  fx_free(&f);
}

TEST_CASE("test_store_past_region_end_faults") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0xf9000020);  // str x0, [x1]
  f.st->x[1] = kBase + kSize - 4;  // the first byte is inside, the access is not
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_WRITE);
  CHECK_EQ(f.ev.addr, kBase + kSize - 4);
  fx_free(&f);
}

TEST_CASE("test_bl_into_hostcall_region") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0x94040004);  // bl 0x500010
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_HOSTCALL);
  CHECK_EQ(f.ev.addr, kHost + 0x10);
  CHECK_EQ(f.st->x[30], kBase + 4);
  CHECK_EQ(f.st->pc, kBase + 4);  // pc := x30
  fx_free(&f);
}

TEST_CASE("test_default_budget_is_exceeded_by_a_bounded_amount") {
  Fx f; fx_new(&f);
  add_one_page(&f, kBase);
  CHECK_EQ(armu_cpu_run(f.c, 3, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
  CHECK_EQ(f.ev.code, ARMU_YIELD_BUDGET);
  CHECK_LE(3, f.st->x[0]);                 // the budget is a floor ...
  CHECK_LE(f.st->x[0], 3 + 1024);          // ... and is exceeded by at most 1024 instructions (see armu_cpu_run in include/armuser/cpu.h); where it stops is not promised
  CHECK_EQ(f.st->pc, kBase + 4 * f.st->x[0]);
  fx_free(&f);
}

TEST_CASE("test_exact_budget_is_exact") {
  Fx f; fx_new(&f);
  add_one_page(&f, kBase);
  CHECK_EQ(armu_cpu_run(f.c, 3, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
  CHECK_EQ(f.st->x[0], 3);
  CHECK_EQ(f.st->pc, kBase + 12);
  fx_free(&f);
}

TEST_CASE("test_branch_loop_obeys_budget") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0x14000000);  // b .
  CHECK_EQ(armu_cpu_run(f.c, 100, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
  CHECK_EQ(f.ev.code, ARMU_YIELD_BUDGET);
  CHECK_EQ(f.st->pc, kBase);
  fx_free(&f);
}

TEST_CASE("test_stop_request_pending_before_run") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0x91000400);  // add x0, x0, #1
  armu_cpu_request_stop(f.c);
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
  CHECK_EQ(f.ev.code, ARMU_YIELD_STOP_REQUEST);
  CHECK_EQ(f.st->x[0], 0);  // no instruction ran
  CHECK_EQ(f.st->pc, kBase);
  fx_free(&f);
}

TEST_CASE("test_write_invalidates_decoded_code") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0x91000c20);  // add x0, x1, #3
  f.st->x[1] = 10;
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.st->x[0], 13);
  put(&f, kBase, 0x91001020);  // add x0, x1, #4: the page was decoded already
  f.st->pc = kBase;
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.st->x[0], 14);
  fx_free(&f);
}

TEST_CASE("test_exclusive_pair_succeeds") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0xc85f7c20);      // ldxr x0, [x1]
  put(&f, kBase + 4, 0xc8027c23);  // stxr w2, x3, [x1]
  f.st->x[1] = kBase + 0x100;
  f.st->x[3] = 0xabcd;
  f.st->x[2] = 99;
  CHECK_EQ(armu_cpu_run(f.c, 2, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.st->x[2], 0);  // success status
  uint64_t v = 0;
  CHECK_EQ(armu_mem_read(f.e, kBase + 0x100, &v, 8), ARMU_OK);
  CHECK_EQ(v, 0xabcd);
  fx_free(&f);
}

TEST_CASE("test_cleared_monitor_fails_store_exclusive") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0xc85f7c20);      // ldxr x0, [x1]
  put(&f, kBase + 4, 0xc8027c23);  // stxr w2, x3, [x1]
  f.st->x[1] = kBase + 0x100;
  f.st->x[3] = 0xabcd;
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  armu_cpu_clear_exclusive(f.c);
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.st->x[2], 1);  // failure status
  uint64_t v = 7;
  CHECK_EQ(armu_mem_read(f.e, kBase + 0x100, &v, 8), ARMU_OK);
  CHECK_EQ(v, 0);
  fx_free(&f);
}

TEST_CASE("test_tagged_pointer_data_access_ignores_top_byte") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0xf9400020);  // ldr x0, [x1]
  const uint64_t v = 0x1122334455667788;
  REQUIRE_EQ(armu_mem_write(f.e, kBase + 0x100, &v, 8), ARMU_OK);
  f.st->x[1] = 0xab00000000000000ULL | (kBase + 0x100);
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
  CHECK_EQ(f.st->x[0], v);
  fx_free(&f);
}

// ARMv8.0 without FEAT_LSE2: the exclusive and acquire/release accesses fault on an address that is not aligned to their size.
static void check_unaligned_faults(uint32_t word) {
  Fx f; fx_new(&f);
  put(&f, kBase, word);
  f.st->x[1] = kBase + 0x101;
  f.st->x[0] = 0x1234;
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_ALIGN);
  CHECK_EQ(f.ev.addr, kBase + 0x101);
  CHECK_EQ(f.st->pc, kBase);
  CHECK_EQ(f.st->x[0], 0x1234);
  fx_free(&f);
}

TEST_CASE("test_unaligned_exclusive_and_ordered_accesses_fault") {
  check_unaligned_faults(0x88dffc20);  // ldar w0, [x1]
  check_unaligned_faults(0xc8dffc20);  // ldar x0, [x1]
  check_unaligned_faults(0x489ffc20);  // stlrh w0, [x1]
  check_unaligned_faults(0x889ffc20);  // stlr w0, [x1]
  check_unaligned_faults(0x885f7c20);  // ldxr w0, [x1]
  check_unaligned_faults(0xc85ffc20);  // ldaxr x0, [x1]
  check_unaligned_faults(0x88027c20);  // stxr w2, w0, [x1]
  check_unaligned_faults(0x8802fc20);  // stlxr w2, w0, [x1]
}

TEST_CASE("test_unaligned_store_exclusive_faults_before_the_monitor") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0x88027c20);  // stxr w2, w0, [x1] with no monitor set: aligned it would return 1, unaligned it faults and leaves w2 alone
  f.st->x[1] = kBase + 0x102;
  f.st->x[2] = 0x77;
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.code, ARMU_FAULT_ALIGN);
  CHECK_EQ(f.st->x[2], 0x77);
  fx_free(&f);
}

TEST_CASE("test_aligned_ordered_accesses_work") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0x889ffc20);      // stlr w0, [x1]
  put(&f, kBase + 4, 0x88dffc22);  // ldar w2, [x1]
  f.st->x[0] = 0xa1b2c3d4;
  f.st->x[1] = kBase + 0x104;
  CHECK_EQ(armu_cpu_run(f.c, 2, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
  CHECK_EQ(f.st->x[2], 0xa1b2c3d4);
  fx_free(&f);
}

TEST_CASE("test_mrs_tpidr_reads_state") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0xd53bd040);  // mrs x0, tpidr_el0
  f.st->tpidr_el0 = 0x7777;
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.st->x[0], 0x7777);
  fx_free(&f);
}

TEST_CASE("test_flags_keep_other_pstate_bits") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0xf1000401);  // subs x1, x0, #1 (x0 = 1: result 0, Z and C set)
  f.st->x[0] = 1;
  f.st->pstate = 0x01000000;  // DIT, the one bit outside N/Z/C/V that the state has: kept
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.st->pstate, 0x61000000);
  fx_free(&f);
}

// What the state does not define is zero, and a run refuses a state where it is not, as it refuses FPCR and FPSR bits: a later version
// can give such a bit or word a meaning without changing what an embedder that left something there gets.
TEST_CASE("test_run_refuses_state_bits_and_words_it_does_not_define") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0xd503201f);  // nop
  f.st->pstate = 0x000003c5;   // the interrupt masks and the mode of an SPSR_EL1: no state of EL0
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_ERR_ARG);
  f.st->pstate = 0xf1000000;   // every defined bit
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.st->pstate, 0xf1000000);
  f.st->pc = kBase;
  for (auto &word : f.st->pad) {
    word = UINT32_MAX;
    CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_ERR_ARG);
    word = 0;
  }
  for (auto &word : f.st->reserved) {
    word = 1ull << 63;
    CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_ERR_ARG);
    word = 0;
  }
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  fx_free(&f);
  // DIT is state of an engine with FEAT_DIT only, as FZ16 is of one with FEAT_FP16
  Fx g; fx_new_with(&g, fset_base());
  put(&g, kBase, 0xd503201f);
  g.st->pstate = 0x01000000;
  CHECK_EQ(armu_cpu_run(g.c, 1, ARMU_RUN_EXACT, &g.ev), ARMU_ERR_ARG);
  fx_free(&g);
}

TEST_CASE("test_restored_state_through_a_retained_pointer_between_hostcalls") {
  Fx f; fx_new(&f);
  const uint32_t words[] = {
    0xd61f0280,                                      // br x20
    0x910003e0, 0xd53b4201, 0xd53b4402, 0xd53b4423,  // mov x0, sp; mrs x1, nzcv; mrs x2, fpcr; mrs x3, fpsr
    0xd53bd044, 0xd53bd065, 0x9e6600e6, 0x4e183ce7,  // mrs x4, tpidr_el0; mrs x5, tpidrro_el0; fmov x6, d7; mov x7, v7.d[1]
    0xd61f02a0,                                      // br x21
  };
  REQUIRE_EQ(armu_mem_write(f.e, kBase, words, sizeof words), ARMU_OK);
  for (unsigned i = 0; i < 2; ++i) {
    armu_cpu_state saved;
    memset(&saved, i ? 0x5a : 0xa5, sizeof saved);
    saved.sp = 0x76543210 + 16 * i;
    saved.tpidr_el0 = 0xabcdef0000000000ull + i;
    saved.tpidrro_el0 = ~saved.tpidr_el0;
    const uint64_t lanes[] = {saved.sp + 1, ~saved.sp};
    memcpy(saved.v[7], lanes, sizeof lanes);
    saved.pstate &= 0xf1000000;
    saved.fpcr &= 0x07c80000;
    saved.fpsr &= 0x0800009f;
    memset(saved.pad, 0, sizeof saved.pad);
    memset(saved.reserved, 0, sizeof saved.reserved);
    saved.pc = kBase + 4 * i;
    saved.x[20 + i] = kHost + 4 * i;
    saved.x[30] = kBase + 4 * (1 - i);
    memcpy(f.st, &saved, sizeof saved);
    armu_cpu_clear_exclusive(f.c);
    memset(&f.ev, 0xff, sizeof f.ev);
    REQUIRE_EQ(armu_cpu_run(f.c, 10, 0, &f.ev), ARMU_OK);
    if (i != 0) {
      saved.x[0] = saved.sp;
      saved.x[1] = saved.pstate & 0xf0000000;
      saved.x[2] = saved.fpcr;
      saved.x[3] = saved.fpsr;
      saved.x[4] = saved.tpidr_el0;
      saved.x[5] = saved.tpidrro_el0;
      memcpy(&saved.x[6], saved.v[7], 16);
    }
    saved.pc = saved.x[30];
    CHECK_EQ(memcmp(f.st, &saved, sizeof saved), 0);
    armu_event expected{};
    expected.kind = ARMU_EV_HOSTCALL;
    expected.addr = kHost + 4 * i;
    expected.ran = i ? 9 : 1;
    CHECK_EQ(memcmp(&f.ev, &expected, sizeof expected), 0);
  }
  fx_free(&f);
}

// DIT is a register the guest reads and writes, so the host does too.
TEST_CASE("test_sysreg_api_reads_and_writes_dit") {
  Fx f; fx_new(&f);
  uint64_t v = 7;
  const uint32_t dit = (0xd53b42a0 >> 5) & 0xffff;   // mrs x0, dit
  CHECK_EQ(armu_sysreg_read(f.c, dit, &v), ARMU_OK);
  CHECK_EQ(v, 0);
  CHECK_EQ(armu_sysreg_write(f.c, dit, ~0ull), ARMU_OK);   // the one bit of the register is kept
  CHECK_EQ(f.st->pstate, 0x01000000);
  CHECK_EQ(armu_sysreg_read(f.c, dit, &v), ARMU_OK);
  CHECK_EQ(v, 0x01000000);
  put(&f, kBase, 0xd53b42a0);
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.st->x[0], 0x01000000);
  CHECK_EQ(armu_sysreg_write(f.c, dit, 0), ARMU_OK);
  CHECK_EQ(f.st->pstate, 0);
  fx_free(&f);
  Fx g; fx_new_with(&g, fset_base());   // an engine without FEAT_DIT has no such register
  CHECK_EQ(armu_sysreg_read(g.c, dit, &v), ARMU_ERR_ARG);
  CHECK_EQ(armu_sysreg_write(g.c, dit, 0), ARMU_ERR_ARG);
  fx_free(&g);
}

// A NULL handle is refused or ignored by every function, not followed.
TEST_CASE("test_null_handles_are_not_followed") {
  char text[8] = "x";
  CHECK_EQ(armu_cpu_state_ptr(NULL) == NULL, 1);
  armu_cpu_request_stop(NULL);
  armu_cpu_clear_exclusive(NULL);
  CHECK_EQ(armu_event_text(NULL, text, sizeof text), 0);
  CHECK_EQ(text[0], 0);
  armu_cpu_free(NULL);
  armu_engine_free(NULL);
}

// An engine freed before its cpus leaves them with nothing but their own memory: freeing them afterwards frees that and touches no engine.
TEST_CASE("test_a_cpu_freed_after_its_engine_is_only_freed") {
  armu_config cfg = ARMU_CONFIG_INIT; cfg.code_chunk_insns = g_code_chunk;
  armu_engine *e; armu_cpu *a, *b;
  REQUIRE_EQ(armu_engine_new(&cfg, &e), ARMU_OK);
  REQUIRE_EQ(armu_cpu_new(e, &a), ARMU_OK);
  REQUIRE_EQ(armu_cpu_new(e, &b), ARMU_OK);
  armu_engine_free(e);
  // A second engine of the same size may take the freed block: the orphans must not unlink themselves from it. Plain malloc hides a
  // write into freed memory; only a memory checker reports it, so this test shows the contract rather than guards it.
  armu_engine *e2; armu_cpu *c;
  REQUIRE_EQ(armu_engine_new(&cfg, &e2), ARMU_OK);
  REQUIRE_EQ(armu_cpu_new(e2, &c), ARMU_OK);
  armu_cpu_free(b);
  armu_cpu_free(a);
  armu_cpu_free(c);
  armu_engine_free(e2);
}

// Top-byte ignore is the slow side's (cpu.h): the fast path of the direct region compares whole addresses, so a region must lie where
// no address has a tag to ignore, below 2^55.
TEST_CASE("test_a_direct_region_ends_below_2_to_the_55") {
  armu_config cfg = ARMU_CONFIG_INIT; cfg.code_chunk_insns = g_code_chunk;
  armu_engine *e;
  REQUIRE_EQ(armu_engine_new(&cfg, &e), ARMU_OK);
  void *mem = aligned_alloc(4096, 8192);
  CHECK_EQ(armu_mem_map_direct(e, 1ull << 56, 4096, mem, ARMU_PROT_R | ARMU_PROT_W), ARMU_ERR_ARG);
  CHECK_EQ(armu_mem_map_direct(e, (1ull << 55) - 4096, 4096, mem, ARMU_PROT_R | ARMU_PROT_W), ARMU_ERR_ARG);
  CHECK_EQ(armu_mem_map_direct(e, (1ull << 55) - 8192, 4096, mem, ARMU_PROT_R | ARMU_PROT_W), ARMU_OK);
  armu_engine_free(e);
  free(mem);
}

TEST_CASE("test_fetch_outside_region_faults") {
  Fx f; fx_new(&f);
  f.st->pc = 0x7f00;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_FETCH);
  CHECK_EQ(f.ev.addr, 0x7f00);
  CHECK_EQ(f.st->pc, 0x7f00);
  fx_free(&f);
}

// The status codes lie below the errno range (host.h), so that a program never mistakes one family for the other; each code has its own number for good.
TEST_CASE("test_status_codes_have_their_numbers") {
  CHECK_EQ(ARMU_OK, 0);
  CHECK_EQ(ARMU_ERR_ARG, -4097);
  CHECK_EQ(ARMU_ERR_SIZE, -4098);
  CHECK_EQ(ARMU_ERR_NOMEM, -4099);
  CHECK_EQ(ARMU_ERR_BUSY, -4100);
  CHECK_EQ(ARMU_ERR_UNIMPL, -4101);
  CHECK_EQ(ARMU_ERR_UNMAPPED, -4102);
  CHECK_EQ(ARMU_ERR_NO_FRAME, -4103);
  CHECK_EQ(ARMU_ERR_FORMAT, -4104);
  CHECK_EQ(ARMU_ERR_STATE, -4105);
  CHECK_EQ(ARMU_ERR_HOST, -4106);
}

// An event has a fixed size with a reserved tail that the library writes as 0, whatever the kind: a later member reads 0 as the behaviour of the
// version that left it reserved.
TEST_CASE("test_an_event_is_64_bytes_and_its_reserved_tail_is_written_as_0") {
  CHECK_EQ(sizeof(armu_event), 64);
  Fx f; fx_new(&f);
  put(&f, kBase, 0xd4002461);   // svc #0x123
  alignas(8) unsigned char raw[128];
  for (int kind = 0; kind < 3; kind++) {
    f.st->pc = kBase;
    if (kind == 2) f.st->pc = 0x7f00;                      // a fault
    memset(raw, 0xaa, sizeof raw);
    CHECK_EQ(armu_cpu_run(f.c, kind == 1 ? 1 : 0, kind == 1 ? ARMU_RUN_EXACT : 0, (armu_event *) raw), ARMU_OK);   // a system call, a yield, a fault
    for (size_t i = 32; i < 64; i++) CHECK_EQ(raw[i], 0);   // after ran
    CHECK_EQ(raw[64], 0xaa);                               // and nothing behind it
  }
  fx_free(&f);
}

TEST_CASE("test_ran_counts_the_instructions_before_each_event_and_the_svc_and_the_bl_into_the_hostcall_region") {
  Fx f; fx_new(&f);
  check_ran_of_each_event(f.e, f.c);
  fx_free(&f);
}

TEST_CASE("test_unknown_run_flags_are_errors") {
  Fx f; fx_new(&f);
  CHECK_EQ(armu_cpu_run(f.c, 0, 16, &f.ev), ARMU_ERR_ARG);
  CHECK_EQ(armu_cpu_run(f.c, 0, 0x80000000u, &f.ev), ARMU_ERR_ARG);
  fx_free(&f);
}

// A structure the caller fills begins with its size and grows only at its end (cpu.h): the library reads a missing tail as zero and refuses a
// tail it does not know unless it is zero.
TEST_CASE("test_engine_new_reads_the_size_and_refuses_a_tail_it_does_not_know") {
  armu_engine *e = NULL;
  armu_config cfg = ARMU_CONFIG_INIT;
  CHECK_EQ(cfg.size, sizeof(armu_config));
  // too short to hold the size itself
  uint8_t tiny[3] = {3, 0, 0};
  CHECK_EQ(armu_engine_new((const armu_config *) tiny, &e), ARMU_ERR_SIZE);
  CHECK_EQ(e == NULL, 1);
  // a caller of an older version, whose structure is only its size, gets every member at its default
  uint32_t first = 4;
  CHECK_EQ(armu_engine_new((const armu_config *) &first, &e), ARMU_OK);
  CHECK_EQ(fset_engine(e) != 0, 1);
  armu_engine_free(e);
  // a caller of a newer version: a zero tail is members it does not use, a non-zero one asks for what this library cannot do
  struct { armu_config known; uint64_t later[2]; } newer;
  memset(&newer, 0, sizeof newer);
  newer.known.size = sizeof newer;
  CHECK_EQ(armu_engine_new((const armu_config *) &newer, &e), ARMU_OK);
  armu_engine_free(e);
  newer.later[1] = 1;
  CHECK_EQ(armu_engine_new((const armu_config *) &newer, &e), ARMU_ERR_SIZE);
  CHECK_EQ(e == NULL, 1);
  // what this version defines but keeps for a later one is zero
  cfg.reserved = 1;
  CHECK_EQ(armu_engine_new(&cfg, &e), ARMU_ERR_ARG);
  cfg.reserved = 0;
  e = (armu_engine *) &cfg;   // a failure must write *out, not leave it
  CHECK_EQ(armu_engine_new(NULL, &e), ARMU_ERR_ARG);
  CHECK_EQ(e == NULL, 1);
  armu_cpu *c = (armu_cpu *) &cfg;
  CHECK_EQ(armu_cpu_new(NULL, &c), ARMU_ERR_ARG);
  CHECK_EQ(c == NULL, 1);
  CHECK_EQ(armu_engine_new(&cfg, NULL), ARMU_ERR_ARG);
  // a size that ends inside a member, or is above 65536, is no size of any header
  cfg.size = offsetof(armu_config, features) + 2;
  CHECK_EQ(armu_engine_new(&cfg, &e), ARMU_ERR_SIZE);
  cfg.size = sizeof cfg;
  alignas(8) static uint8_t wide[65540];
  const uint32_t over = 65540;
  memcpy(wide, &over, sizeof over);
  CHECK_EQ(armu_engine_new((const armu_config *) wide, &e), ARMU_ERR_SIZE);
  CHECK_EQ(armu_version(), ARMU_VERSION);
}

// armu_config.code_chunk_insns: the words of a chunk of decoded code, a power of two from 32 to 512, 1024 for whole pages, 0 for the default,
// which is whole pages. Any other number is refused. An engine of each runs the same program, and holds for a page of which one
// chunk ran the records of that chunk and little more.
#if !defined(__EMSCRIPTEN__)
#include <sys/mman.h>
#include <unistd.h>
// A caller built for another version may have a configuration of another size: the size is its first word, and armu_engine_new reads nothing
// behind it before it has compared it. Here the word is the last of a page, and the page behind it cannot be read.
TEST_CASE("test_engine_new_reads_the_size_before_the_rest") {
  const size_t page = (size_t) sysconf(_SC_PAGESIZE);
  char *two = (char *) mmap(NULL, 2 * page, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANON, -1, 0);
  CHECK_EQ(two != MAP_FAILED, 1);
  CHECK_EQ(mprotect(two + page, page, PROT_NONE), 0);
  const uint32_t size = 4;
  memcpy(two + page - 4, &size, 4);
  armu_engine *e = NULL;
  CHECK_EQ(armu_engine_new((const armu_config *) (two + page - 4), &e), ARMU_OK);
  armu_engine_free(e);
  munmap(two, 2 * page);
}
#endif

TEST_CASE("test_engine_new_takes_the_words_of_a_chunk") {
  for (uint32_t words : {0u, 32u, 64u, 128u, 256u, 512u, 1024u}) {
    armu_config cfg = ARMU_CONFIG_INIT; cfg.code_chunk_insns = words;
    armu_engine *e = NULL; armu_cpu *c; armu_event ev;
    uint32_t *code = (uint32_t *) aligned_alloc(4096, 4096);
    for (int k = 0; k < 1024; k++) code[k] = 0x91000400;     // add x0, x0, #1
    code[4] = 0x140003fa;                                    // b to the last two words of the page
    code[1023] = 0xd4000001;                                 // svc #0
    REQUIRE_EQ(armu_engine_new(&cfg, &e), ARMU_OK);
    REQUIRE_EQ(armu_cpu_new(e, &c), ARMU_OK);
    REQUIRE_EQ(armu_mem_map_direct(e, 0x400000, 4096, code, ARMU_PROT_R | ARMU_PROT_X), ARMU_OK);
    armu_cpu_state *st = armu_cpu_state_ptr(c);
    st->pc = 0x400000;
    CHECK_EQ(armu_cpu_run(c, 0, 0, &ev), ARMU_OK);
    CHECK_EQ(ev.kind, ARMU_EV_SYSCALL);
    CHECK_EQ(st->x[0], 5);
    const uint64_t chunk = 32 * (words != 0 ? words : 1024);   // the bytes of the records of a chunk
    const uint64_t held = armu_code_cache_bytes(e);
    if (chunk < 32 * 1024) {
      // Two chunks ran, the first and the last of the page; the engine took one block of the chunks of a page for them.
      CHECK_EQ(held >= 2 * chunk, true);
      CHECK_LE(held, 32 * 1024 + 1024);
    } else {
      CHECK_EQ(held >= chunk, true);
      CHECK_LE(held, chunk + 128);
    }
    armu_cpu_free(c);
    armu_engine_free(e);
    free(code);
  }
  for (uint32_t words : {1u, 16u, 31u, 48u, 1000u, 2048u, 0x80000020u, 0xffffffffu}) {
    armu_config cfg = ARMU_CONFIG_INIT; cfg.code_chunk_insns = words;
    armu_engine *e = (armu_engine *) &cfg;
    CHECK_EQ(armu_engine_new(&cfg, &e), ARMU_ERR_ARG);
    CHECK_EQ(e == NULL, true);
  }
}

static uint32_t enc_of(uint32_t mrs_word) { return (mrs_word >> 5) & 0xffff; }

TEST_CASE("test_msr_tpidr_writes_state") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0xd51bd041);  // msr tpidr_el0, x1
  f.st->x[1] = 0x1234;
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
  CHECK_EQ(f.st->tpidr_el0, 0x1234);
  fx_free(&f);
}

TEST_CASE("test_mrs_tpidrro_reads_state") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0xd53bd060);  // mrs x0, tpidrro_el0
  f.st->tpidrro_el0 = 0x5678;
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.st->x[0], 0x5678);
  fx_free(&f);
}

TEST_CASE("test_msr_tpidrro_is_a_sysreg_fault") {
  Fx f; fx_new(&f);
  char text[96];
  put(&f, kBase, 0xd51bd061);  // msr tpidrro_el0, x1: read-only at EL0
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_SYSREG);
  armu_event_text(f.c, text, sizeof text);
  CHECK_EQ(std::string(text), "msr S3_3_C13_C0_3");
  fx_free(&f);
}


// msr FPCR keeps the bits the arithmetic implements and stores zero in the others; the write and the value read back, per value written.
TEST_CASE("test_fpcr_keeps_the_implemented_bits_and_reads_the_others_as_zero") {
  const uint64_t cases[][2] = {
    {0, 0},
    {0x00400000, 0x00400000}, {0x00800000, 0x00800000}, {0x00c00000, 0x00c00000},   // RMode
    {0x01000000, 0x01000000}, {0x02000000, 0x02000000}, {0x04000000, 0x04000000}, {0x00080000, 0x00080000},   // FZ, DN, AHP, FZ16
    {0x00009f00, 0},                      // the trap enables IOE, DZE, OFE, UFE, IXE and IDE: RES0, the core does not trap
    {0x00370007, 0},                      // Len and Stride of AArch32, and FIZ, AH and NEP of FEAT_AFP
    {0xffffffffffffffffULL, 0x07c80000},  // everything
  };
  for (const auto &c : cases) {
    Fx f; fx_new(&f);
    put(&f, kBase, 0xd51b4401);       // msr fpcr, x1
    put(&f, kBase + 4, 0xd53b4402);   // mrs x2, fpcr
    f.st->x[1] = c[0];
    f.st->x[2] = 0x55;
    CHECK_EQ(armu_cpu_run(f.c, 2, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
    CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
    CHECK_EQ(f.st->x[2], c[1]);
    CHECK_EQ(f.st->fpcr, c[1]);
    fx_free(&f);
  }
}

// FPSR bits: the cumulative exception flags and the saturation flag.
enum { IOC = 1, DZC = 2, OFC = 4, UFC = 8, IXC = 16, IDC = 128, QC = 1u << 27 };
static uint64_t dbits(double d) { uint64_t u; memcpy(&u, &d, 8); return u; }
static uint64_t fbits(float x) { uint32_t u; memcpy(&u, &x, 4); return u; }
static const uint64_t kQNaN = 0x7ff8000000000000ULL, kSNaN = 0x7ff0000000000001ULL, kInf = 0x7ff0000000000000ULL, kMinNormal = 0x0010000000000000ULL, kMaxSubnormal = 0x000fffffffffffffULL;

// FPSR after one instruction that reads v1, v2, v3 (both 64-bit lanes hold the value) and x1, started from FPSR = before.
static uint32_t fpsr_after(uint32_t word, uint64_t n, uint64_t m, uint64_t a, uint32_t before) {
  Fx f; fx_new(&f);
  put(&f, kBase, word);
  const uint64_t v[3][2] = {{n, n}, {m, m}, {a, a}};
  memcpy(f.st->v[1], v, sizeof v);
  f.st->x[1] = n;
  f.st->fpsr = before;
  REQUIRE_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
  const uint32_t r = f.st->fpsr;
  fx_free(&f);
  return r;
}

TEST_CASE("test_fpsr_is_read_and_written_in_its_implemented_bits") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0xd51b4423);       // msr fpsr, x3
  put(&f, kBase + 4, 0xd53b4424);   // mrs x4, fpsr
  f.st->x[3] = ~0ULL;
  CHECK_EQ(armu_cpu_run(f.c, 2, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
  CHECK_EQ(f.st->fpsr, QC | IDC | IXC | UFC | OFC | DZC | IOC);   // N, Z, C, V (31:28) belong to AArch32 and read as zero
  CHECK_EQ(f.st->x[4], 0x0800009f);
  fx_free(&f);
}

TEST_CASE("test_inexact_flag") {
  CHECK_EQ(fpsr_after(0x1e622820, dbits(1.0), dbits(0x1p-60), 0, 0), IXC);      // fadd d0, d1, d2
  CHECK_EQ(fpsr_after(0x1e622820, dbits(1.0), dbits(0x1p-52), 0, 0), 0);
  CHECK_EQ(fpsr_after(0x1e623820, dbits(0x1p-60), dbits(1.0), 0, 0), IXC);      // fsub d0, d1, d2
  CHECK_EQ(fpsr_after(0x1e620820, dbits(1.0 + 0x1p-30), dbits(1.0 + 0x1p-30), 0, 0), IXC);   // fmul d0, d1, d2: 1 + 2^-29 + 2^-60
  CHECK_EQ(fpsr_after(0x1e620820, dbits(1.0 + 0x1p-26), dbits(1.0 + 0x1p-26), 0, 0), 0);     // 1 + 2^-25 + 2^-52 fits
  CHECK_EQ(fpsr_after(0x1e621820, dbits(1.0), dbits(3.0), 0, 0), IXC);          // fdiv d0, d1, d2
  CHECK_EQ(fpsr_after(0x1e621820, dbits(9.0), dbits(3.0), 0, 0), 0);
  CHECK_EQ(fpsr_after(0x1e61c020, dbits(2.0), 0, 0, 0), IXC);                   // fsqrt d0, d1
  CHECK_EQ(fpsr_after(0x1e61c020, dbits(2.25), 0, 0, 0), 0);
  CHECK_EQ(fpsr_after(0x1e222820, fbits(1.0f), fbits(0x1p-30f), 0, 0), IXC);    // fadd s0, s1, s2
  CHECK_EQ(fpsr_after(0x1e221820, fbits(1.0f), fbits(4.0f), 0, 0), 0);          // fdiv s0, s1, s2
  CHECK_EQ(fpsr_after(0x1e21c020, fbits(3.0f), 0, 0, 0), IXC);                  // fsqrt s0, s1
  CHECK_EQ(fpsr_after(0x1e624020, dbits(0.1), 0, 0, 0), IXC);                   // fcvt s0, d1
  CHECK_EQ(fpsr_after(0x1e624020, dbits(0.5), 0, 0, 0), 0);
  CHECK_EQ(fpsr_after(0x9e620020, (1ULL << 53) + 1, 0, 0, 0), IXC);             // scvtf d0, x1
  CHECK_EQ(fpsr_after(0x9e620020, 1ULL << 62, 0, 0, 0), 0);
  CHECK_EQ(fpsr_after(0x1e230020, (1u << 24) + 1, 0, 0, 0), IXC);               // ucvtf s0, w1
  CHECK_EQ(fpsr_after(0x9e780020, dbits(1.5), 0, 0, 0), IXC);                   // fcvtzs x0, d1
  CHECK_EQ(fpsr_after(0x9e780020, dbits(-3.0), 0, 0, 0), 0);
  CHECK_EQ(fpsr_after(0x1e58f020, dbits(0.0625), 0, 0, 0), 0);                  // fcvtzs w0, d1, #4: 1/16 is one unit
  CHECK_EQ(fpsr_after(0x1e58f020, dbits(0.03125), 0, 0, 0), IXC);
  CHECK_EQ(fpsr_after(0x1e790020, dbits(-0.5), 0, 0, 0), IXC);                  // fcvtzu w0, d1: truncates to 0, inside the range
  CHECK_EQ(fpsr_after(0x1f420c20, dbits(3.0), dbits(5.0), dbits(-15.0), 0), 0);          // fmadd d0, d1, d2, d3: exact cancellation
  CHECK_EQ(fpsr_after(0x1f420c20, dbits(1.0 + 0x1p-30), dbits(1.0 + 0x1p-30), dbits(-1.0), 0), 0);   // 2^-29 + 2^-60 fits once the 1 is gone
  CHECK_EQ(fpsr_after(0x1f420c20, dbits(1.0 + 0x1p-30), dbits(1.0 + 0x1p-30), dbits(1.0), 0), IXC);
  CHECK_EQ(fpsr_after(0x1f420c20, dbits(0x1p-600), dbits(0x1p-600), dbits(1.0), 0), IXC);            // the product is far below the last bit of the sum
  CHECK_EQ(fpsr_after(0x1f020c20, fbits(3.0f), fbits(0x1p-30f), fbits(1.0f), 0), IXC);               // fmadd s0, s1, s2, s3
  CHECK_EQ(fpsr_after(0x1e64c020, dbits(1.5), 0, 0, 0), 0);                     // frintp d0, d1: rounding to an integer is not inexact here
}

TEST_CASE("test_overflow_flag") {
  CHECK_EQ(fpsr_after(0x1e620820, dbits(1e300), dbits(1e300), 0, 0), OFC | IXC);          // fmul d0, d1, d2
  CHECK_EQ(fpsr_after(0x1e622820, dbits(0x1.fffffffffffffp1023), dbits(0x1p970), 0, 0), OFC | IXC);   // fadd d0, d1, d2: half a unit above the largest number rounds to infinity
  CHECK_EQ(fpsr_after(0x1e622820, dbits(0x1.fffffffffffffp1023), dbits(0x1p969), 0, 0), IXC);
  CHECK_EQ(fpsr_after(0x1e621820, dbits(1e300), dbits(1e-300), 0, 0), OFC | IXC);         // fdiv d0, d1, d2
  CHECK_EQ(fpsr_after(0x1e624020, dbits(1e300), 0, 0, 0), OFC | IXC);                     // fcvt s0, d1
  CHECK_EQ(fpsr_after(0x1e220820, fbits(1e30f), fbits(1e30f), 0, 0), OFC | IXC);          // fmul s0, s1, s2
  CHECK_EQ(fpsr_after(0x1f420c20, dbits(1e300), dbits(1e300), dbits(1.0), 0), OFC | IXC); // fmadd d0, d1, d2, d3
  CHECK_EQ(fpsr_after(0x1e620820, kInf, dbits(2.0), 0, 0), 0);                            // an infinite operand is not an overflow
}

TEST_CASE("test_underflow_flag_needs_a_tiny_and_inexact_result") {
  CHECK_EQ(fpsr_after(0x1e620820, dbits(1e-300), dbits(1e-300), 0, 0), UFC | IXC);        // fmul d0, d1, d2
  CHECK_EQ(fpsr_after(0x1e620820, dbits(0x1p-600), dbits(0x1p-474), 0, 0), 0);            // 2^-1074: tiny and exact
  CHECK_EQ(fpsr_after(0x1e620820, kMaxSubnormal, dbits(1.0 + 0x1p-52), 0, 0), UFC | IXC); // rounds up to the smallest normal number: tiny before rounding
  CHECK_EQ(fpsr_after(0x1e620820, kMinNormal + 1, dbits(1.0 + 0x1p-52), 0, 0), IXC);      // above the smallest normal number: not tiny
  CHECK_EQ(fpsr_after(0x1e621820, kMinNormal, dbits(3.0), 0, 0), UFC | IXC);              // fdiv d0, d1, d2
  CHECK_EQ(fpsr_after(0x1e621820, kMinNormal, dbits(4.0), 0, 0), 0);
  CHECK_EQ(fpsr_after(0x1e621820, kMaxSubnormal, dbits(1.0 - 0x1p-53), 0, 0), UFC | IXC); // the quotient is just below the smallest normal number and rounds up to it
  CHECK_EQ(fpsr_after(0x1e622820, kMaxSubnormal, 1, 0, 0), 0);                            // fadd d0, d1, d2: sums of subnormal numbers are exact
  CHECK_EQ(fpsr_after(0x1e624020, dbits(1e-40), 0, 0, 0), UFC | IXC);                     // fcvt s0, d1
  CHECK_EQ(fpsr_after(0x1e624020, dbits(0x1p-149), 0, 0, 0), 0);
  CHECK_EQ(fpsr_after(0x1e63c020, dbits(0x1p-1074), 0, 0, 0), UFC | IXC);                 // fcvt h0, d1: the smallest exponent a guest reaches round_pack with, far below the smallest half
  CHECK_EQ(fpsr_after(0x1e23c020, fbits(0x1p-149f), 0, 0, 0), UFC | IXC);                // fcvt h0, s1
  CHECK_EQ(fpsr_after(0x1e220820, fbits(1e-30f), fbits(1e-30f), 0, 0), UFC | IXC);        // fmul s0, s1, s2
  CHECK_EQ(fpsr_after(0x1f420c20, dbits(1e-300), dbits(1e-300), 0, 0), UFC | IXC);        // fmadd d0, d1, d2, d3
  CHECK_EQ(fpsr_after(0x1f420c20, dbits(0x1p-600), dbits(0x1p-600), kMinNormal, 0), IXC); // the sum is not tiny
  CHECK_EQ(fpsr_after(0x1f428c20, dbits(0x1p-600), dbits(0x1p-600), kMinNormal, 0), UFC | IXC);   // fmsub d0, d1, d2, d3: just below the smallest normal number
  CHECK_EQ(fpsr_after(0x1f020c20, fbits(0x1p-100f), fbits(0x1p-100f), fbits(0x1p-140f), 0), UFC | IXC);   // fmadd s0, s1, s2, s3
}

TEST_CASE("test_divide_by_zero_flag") {
  CHECK_EQ(fpsr_after(0x1e621820, dbits(1.0), 0, 0, 0), DZC);                   // fdiv d0, d1, d2
  CHECK_EQ(fpsr_after(0x1e621820, dbits(-1.0), 1ULL << 63, 0, 0), DZC);
  CHECK_EQ(fpsr_after(0x1e621820, kInf, 0, 0, 0), 0);                           // infinity / 0 is exact
  CHECK_EQ(fpsr_after(0x1e221820, fbits(2.0f), 0, 0, 0), DZC);                  // fdiv s0, s1, s2
}

TEST_CASE("test_invalid_operation_flag") {
  CHECK_EQ(fpsr_after(0x1e621820, 0, 0, 0, 0), IOC);                            // fdiv d0, d1, d2: 0 / 0
  CHECK_EQ(fpsr_after(0x1e622820, kInf, kInf | 1ULL << 63, 0, 0), IOC);         // fadd d0, d1, d2: inf - inf
  CHECK_EQ(fpsr_after(0x1e620820, 0, kInf, 0, 0), IOC);                         // fmul d0, d1, d2
  CHECK_EQ(fpsr_after(0x1e622820, kSNaN, dbits(1.0), 0, 0), IOC);               // a signaling NaN operand
  CHECK_EQ(fpsr_after(0x1e622820, kQNaN, dbits(1.0), 0, 0), 0);                 // a quiet NaN operand
  CHECK_EQ(fpsr_after(0x1e61c020, dbits(-1.0), 0, 0, 0), IOC);                  // fsqrt d0, d1
  CHECK_EQ(fpsr_after(0x1e61c020, 1ULL << 63, 0, 0, 0), 0);                     // sqrt(-0) = -0
  CHECK_EQ(fpsr_after(0x1e622020, kQNaN, dbits(1.0), 0, 0), 0);                 // fcmp d1, d2: quiet
  CHECK_EQ(fpsr_after(0x1e622020, kSNaN, dbits(1.0), 0, 0), IOC);
  CHECK_EQ(fpsr_after(0x1e622030, kQNaN, dbits(1.0), 0, 0), IOC);               // fcmpe d1, d2: signaling
  CHECK_EQ(fpsr_after(0x1e602028, kQNaN, 0, 0, 0), 0);                          // fcmp d1, #0.0
  CHECK_EQ(fpsr_after(0x1e602038, kQNaN, 0, 0, 0), IOC);                        // fcmpe d1, #0.0
  CHECK_EQ(fpsr_after(0x1e620430, kQNaN, dbits(1.0), 0, 0), 0);                 // fccmpe d1, d2, #0, eq with Z clear: no comparison
  CHECK_EQ(fpsr_after(0x9e780020, kQNaN, 0, 0, 0), IOC);                        // fcvtzs x0, d1
  CHECK_EQ(fpsr_after(0x9e780020, dbits(1e300), 0, 0, 0), IOC);                 // out of range: invalid, not inexact
  CHECK_EQ(fpsr_after(0x9e780020, dbits(-0x1p63), 0, 0, 0), 0);                 // the smallest integer is in range
  CHECK_EQ(fpsr_after(0x1e780020, dbits(-2147483648.5), 0, 0, 0), IXC);         // fcvtzs w0, d1: truncates into the range
  CHECK_EQ(fpsr_after(0x1e780020, dbits(-2147483649.0), 0, 0, 0), IOC);
  CHECK_EQ(fpsr_after(0x1e790020, dbits(-1.0), 0, 0, 0), IOC);                  // fcvtzu w0, d1
  CHECK_EQ(fpsr_after(0x1e790020, dbits(4294967295.5), 0, 0, 0), IXC);
  CHECK_EQ(fpsr_after(0x1e790020, dbits(4294967296.0), 0, 0, 0), IOC);
  CHECK_EQ(fpsr_after(0x1f420c20, kInf, 0, kQNaN, 0), IOC);                     // fmadd d0, d1, d2, d3: inf * 0 with a quiet NaN addend
  CHECK_EQ(fpsr_after(0x1f420c20, dbits(1.0), dbits(1.0), kQNaN, 0), 0);
  CHECK_EQ(fpsr_after(0x1f420c20, kInf, dbits(1.0), kInf | 1ULL << 63, 0), IOC);
  CHECK_EQ(fpsr_after(0x1e64c020, kSNaN, 0, 0, 0), IOC);                        // frintp d0, d1
  CHECK_EQ(fpsr_after(0x1e22c020, 0x7f800001, 0, 0, 0), IOC);                   // fcvt d0, s1
  CHECK_EQ(fpsr_after(0x6ee2e420, kQNaN, dbits(1.0), 0, 0), IOC);               // fcmgt v0.2d, v1.2d, v2.2d: signaling
  CHECK_EQ(fpsr_after(0x4ee0d820, kQNaN, 0, 0, 0), 0);                          // fcmeq v0.2d, v1.2d, #0.0: quiet
  CHECK_EQ(fpsr_after(0x4ee0d820, kSNaN, 0, 0, 0), IOC);
  CHECK_EQ(fpsr_after(0x4ee0e820, kQNaN, 0, 0, 0), IOC);                        // fcmlt v0.2d, v1.2d, #0.0: signaling
}

TEST_CASE("test_input_denormal_flag_is_not_set_by_arithmetic_without_fz") {
  CHECK_EQ(fpsr_after(0x1e622820, 1, dbits(1.0), 0, 0), IXC);                   // fadd d0, d1, d2 with a subnormal operand: IDC needs FPCR.FZ, which is clear here
  CHECK_EQ(fpsr_after(0x1e620820, kMaxSubnormal, dbits(2.0), 0, 0), 0);         // fmul d0, d1, d2
  CHECK_EQ(fpsr_after(0x1e620820, kMaxSubnormal, dbits(2.0), 0, IDC), IDC);     // a guest that wrote the bit reads it back
}

TEST_CASE("test_cumulative_flags_are_sticky_and_add_up") {
  CHECK_EQ(fpsr_after(0x1e622820, dbits(1.0), dbits(1.0), 0, IXC | DZC), IXC | DZC);       // fadd d0, d1, d2: an exact result clears nothing
  CHECK_EQ(fpsr_after(0x1e620820, dbits(1e300), dbits(1e300), 0, IXC), OFC | IXC);         // fmul d0, d1, d2: overflow is found with IXC already set
  CHECK_EQ(fpsr_after(0x1e620820, dbits(1e-300), dbits(1e-300), 0, IXC | OFC), UFC | OFC | IXC);
  CHECK_EQ(fpsr_after(0x1e621820, dbits(1.0), 0, 0, IXC | QC), DZC | IXC | QC);            // fdiv d0, d1, d2
  CHECK_EQ(fpsr_after(0x4e62d420, dbits(1.0), dbits(0x1p-60), 0, 0), IXC);                 // fadd v0.2d, v1.2d, v2.2d
  Fx f; fx_new(&f);
  put(&f, kBase, 0x4e62d420);   // fadd v0.2d, v1.2d, v2.2d: lane 0 exact, lane 1 overflows
  const uint64_t v[2][2] = {{dbits(1.0), dbits(0x1.fffffffffffffp1023)}, {dbits(2.0), dbits(0x1.fffffffffffffp1023)}};
  memcpy(f.st->v[1], v, sizeof v);
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.st->fpsr, OFC | IXC);
  fx_free(&f);
}

TEST_CASE("test_vector_fp_instructions_set_flags_per_lane") {
  CHECK_EQ(fpsr_after(0x6e22dc20, fbits(1e30f) << 32 | fbits(1.0f), fbits(1e30f) << 32 | fbits(1.0f), 0, 0), OFC | IXC);   // fmul v0.4s, v1.4s, v2.4s
  CHECK_EQ(fpsr_after(0x4e62cc20, dbits(1e-300), dbits(1e-300), 0, 0), UFC | IXC);         // fmla v0.2d, v1.2d, v2.2d
  CHECK_EQ(fpsr_after(0x0e616820, dbits(1e300), 0, 0, 0), OFC | IXC);                      // fcvtn v0.2s, v1.2d
  CHECK_EQ(fpsr_after(0x0e617820, 0x7f8000013f800000ULL, 0, 0, 0), IOC);                   // fcvtl v0.2d, v1.2s
  CHECK_EQ(fpsr_after(0x4e61d820, (1ULL << 53) + 1, 0, 0, 0), IXC);                        // scvtf v0.2d, v1.2d
  CHECK_EQ(fpsr_after(0x4ee1b820, dbits(1e300), 0, 0, 0), IOC);                            // fcvtzs v0.2d, v1.2d
  CHECK_EQ(fpsr_after(0x4fc29820, dbits(1e300), dbits(1e300), 0, 0), OFC | IXC);           // fmul v0.2d, v1.2d, v2.d[1]
}

TEST_CASE("test_saturation_flag") {
  const uint64_t b7f = 0x7f7f7f7f7f7f7f7fULL;
  CHECK_EQ(fpsr_after(0x4e220c20, b7f, 0x0101010101010101ULL, 0, 0), QC);       // sqadd v0.16b, v1.16b, v2.16b
  CHECK_EQ(fpsr_after(0x4e220c20, 0x7e7e7e7e7e7e7e7eULL, 0x0101010101010101ULL, 0, 0), 0);
  CHECK_EQ(fpsr_after(0x6e622c20, 1, 2, 0, 0), QC);                             // uqsub v0.8h, v1.8h, v2.8h
  CHECK_EQ(fpsr_after(0x6e622c20, 2, 2, 0, 0), 0);
  CHECK_EQ(fpsr_after(0x7ee20c20, ~0ULL, 1, 0, 0), QC);                         // uqadd d0, d1, d2
  CHECK_EQ(fpsr_after(0x0e214820, 0x0080, 0, 0, 0), QC);                        // sqxtn v0.8b, v1.8h
  CHECK_EQ(fpsr_after(0x0e214820, 0x007f, 0, 0, 0), 0);
  CHECK_EQ(fpsr_after(0x2e214820, 0x0100, 0, 0, 0), QC);                        // uqxtn v0.8b, v1.8h
  CHECK_EQ(fpsr_after(0x2e214820, 0x00ff, 0, 0, 0), 0);
  CHECK_EQ(fpsr_after(0x2e212820, 0x8000, 0, 0, 0), QC);                        // sqxtun v0.8b, v1.8h: a negative source
  CHECK_EQ(fpsr_after(0x2e212820, 0x0100, 0, 0, 0), QC);                        // and one above 255
  CHECK_EQ(fpsr_after(0x2e212820, 0x00ff, 0, 0, 0), 0);
  CHECK_EQ(fpsr_after(0x4ea2b420, 0x80000000, 0x80000000, 0, 0), QC);           // sqdmulh v0.4s, v1.4s, v2.4s: only min * min saturates
  CHECK_EQ(fpsr_after(0x4ea2b420, 0x80000000, 0x7fffffff, 0, 0), 0);
  CHECK_EQ(fpsr_after(0x0f52d020, 0x8000, 0x80000000, 0, 0), QC);               // sqrdmulh v0.4h, v1.4h, v2.h[1]
  CHECK_EQ(fpsr_after(0x4f237420, 0x10000000, 0, 0, 0), QC);                    // sqshl v0.4s, v1.4s, #3
  CHECK_EQ(fpsr_after(0x4f237420, 0x0fffffff, 0, 0, 0), 0);
  CHECK_EQ(fpsr_after(0x4ea24c20, 1, 31, 0, 0), QC);                            // sqshl v0.4s, v1.4s, v2.4s
  CHECK_EQ(fpsr_after(0x4ea24c20, 1, 30, 0, 0), 0);
  CHECK_EQ(fpsr_after(0x4ee07820, 1ULL << 63, 0, 0, 0), QC);                    // sqabs v0.2d, v1.2d
  CHECK_EQ(fpsr_after(0x4ee07820, (1ULL << 63) + 1, 0, 0, 0), 0);
  CHECK_EQ(fpsr_after(0x0ea2d020, 0x80000000, 0x80000000, 0, 0), QC);           // sqdmull v0.2d, v1.2s, v2.2s
  CHECK_EQ(fpsr_after(0x0ea2d020, 0x80000000, 0x7fffffff, 0, 0), 0);
  CHECK_EQ(fpsr_after(0x0f0e9420, 0x0200, 0, 0, 0), QC);                        // sqshrn v0.8b, v1.8h, #2
  CHECK_EQ(fpsr_after(0x0f0e9420, 0x01ff, 0, 0, 0), 0);
  CHECK_EQ(fpsr_after(0x4e220c20, b7f, 0x0101010101010101ULL, 0, IXC), QC | IXC);
  Fx f; fx_new(&f);
  put(&f, kBase, 0x0ea29020);   // sqdmlal v0.2d, v1.2s, v2.2s: the product fits and the sum with the destination does not
  const uint64_t v[3][2] = {{0x7fffffffffffffffULL, 0}, {2, 0}, {2, 0}};
  memcpy(f.st->v[0], v, sizeof v);
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.st->fpsr, QC);
  fx_free(&f);
  fx_new(&f);
  put(&f, kBase, 0x4ea03820);   // suqadd v0.4s, v1.4s: the unsigned source added to the signed destination
  const uint64_t w[2][2] = {{0x7fffffff, 0}, {1, 0}};
  memcpy(f.st->v[0], w, sizeof w);
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.st->fpsr, QC);
  fx_free(&f);
}

// d0 (or s0 in its low 32 bits) and FPSR after a conversion from x1.
static uint64_t converted(uint32_t word, uint64_t x1, uint32_t *fpsr) {
  Fx f; fx_new(&f);
  put(&f, kBase, word);
  f.st->x[1] = x1;
  REQUIRE_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
  uint64_t d; memcpy(&d, f.st->v[0], 8);
  *fpsr = f.st->fpsr;
  fx_free(&f);
  return d;
}

TEST_CASE("test_fixed_point_to_floating_point_conversions") {
  uint32_t fl;
  CHECK_EQ(converted(0x1e42f820, 5, &fl), dbits(1.25));                           // scvtf d0, w1, #2
  CHECK_EQ(fl, 0);
  CHECK_EQ(converted(0x1e42f820, 0xfffffffb, &fl), dbits(-1.25));
  CHECK_EQ(converted(0x9e42d820, (uint64_t) -3072, &fl), dbits(-3.0));            // scvtf d0, x1, #10
  CHECK_EQ(converted(0x9e42d820, (1ULL << 60) + 1, &fl), dbits(0x1p50));          // the integer has 61 significant bits: rounded once
  CHECK_EQ(fl, IXC);
  CHECK_EQ(converted(0x1e038020, 0x80000000, &fl), fbits(0.5f));                  // ucvtf s0, w1, #32
  CHECK_EQ(fl, 0);
  CHECK_EQ(converted(0x9e030020, ~0ULL, &fl), fbits(1.0f));                       // ucvtf s0, x1, #64: rounds up to 2^64, then scaled
  CHECK_EQ(fl, IXC);
  CHECK_EQ(converted(0x9e02fc20, 3, &fl), fbits(1.5f));                           // scvtf s0, x1, #1
  CHECK_EQ(converted(0x9e430020, 1, &fl), dbits(0x1p-64));                        // ucvtf d0, x1, #64
  CHECK_EQ(fl, 0);
}

TEST_CASE("test_run_refuses_fp_state_it_does_not_implement") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0xd503201f);  // nop
  f.st->fpcr = 0x00000100;   // IOE: a trap enable, which the core does not implement
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_ERR_ARG);
  f.st->fpcr = 0; f.st->fpsr = 0x10000000;   // an FPSR bit outside the implemented ones
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_ERR_ARG);
  f.st->fpsr = 0x0800009f; f.st->fpcr = 0x07c80000;   // every implemented bit of both
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.st->fpsr, 0x0800009f);
  CHECK_EQ(f.st->fpcr, 0x07c80000);
  fx_free(&f);
}

TEST_CASE("test_mrs_dczid_prohibits_dc_zva") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0xd53b00e0);  // mrs x0, dczid_el0
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.st->x[0], 0x14);  // DZP = 1, block size 64 bytes
  fx_free(&f);
}

TEST_CASE("test_sysreg_api_shares_the_guest_table") {
  Fx f; fx_new(&f);
  uint64_t v = 0;
  put(&f, kBase, 0xd53bd040);  // mrs x0, tpidr_el0
  CHECK_EQ(armu_sysreg_write(f.c, enc_of(0xd53bd040), 0x4242), ARMU_OK);
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.st->x[0], 0x4242);
  CHECK_EQ(armu_sysreg_read(f.c, enc_of(0xd53b00e0), &v), ARMU_OK);  // dczid_el0
  CHECK_EQ(v, 0x14);
  CHECK_EQ(armu_sysreg_read(f.c, enc_of(0xd53b4400), &v), ARMU_OK);  // fpcr
  CHECK_EQ(armu_sysreg_write(f.c, enc_of(0xd51b4400), 0x01000100), ARMU_OK);  // fpcr keeps its implemented bits: FZ stays, IOE does not
  CHECK_EQ(armu_sysreg_read(f.c, enc_of(0xd53b4400), &v), ARMU_OK);
  CHECK_EQ(v, 0x01000000);
  CHECK_EQ(armu_sysreg_write(f.c, enc_of(0xd51b4420), 0xffffffff), ARMU_OK);  // fpsr keeps its implemented bits
  CHECK_EQ(armu_sysreg_read(f.c, enc_of(0xd53b4420), &v), ARMU_OK);
  CHECK_EQ(v, 0x0800009f);
  CHECK_EQ(armu_sysreg_write(f.c, enc_of(0xd53bd060), 1), ARMU_ERR_ARG);  // tpidrro_el0 is read-only, as for the guest
  CHECK_EQ(armu_sysreg_read(f.c, enc_of(0xd53bf200), &v), ARMU_ERR_ARG);  // S3_3_C15_C2_0
  fx_free(&f);
}

TEST_CASE("test_pair_load_fault_on_second_element_changes_nothing") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0xa9c10440);  // ldp x0, x1, [x2, #16]!
  f.st->x[0] = 0x1111;
  f.st->x[1] = 0x2222;
  f.st->x[2] = kBase + kSize - 8 - 16;  // the first element is the last 8 bytes of the region, the second is outside
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_READ);
  CHECK_EQ(f.ev.addr, kBase + kSize);
  CHECK_EQ(f.st->x[0], 0x1111);
  CHECK_EQ(f.st->x[1], 0x2222);
  CHECK_EQ(f.st->x[2], kBase + kSize - 8 - 16);
  fx_free(&f);
}

TEST_CASE("test_pair_q_load_fault_on_second_element_changes_nothing") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0xadc10440);  // ldp q0, q1, [x2, #32]!
  memset(f.st->v[0], 0xaa, 16);
  memset(f.st->v[1], 0xbb, 16);
  f.st->x[2] = kBase + kSize - 16 - 32;
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_READ);
  CHECK_EQ(f.ev.addr, kBase + kSize);
  CHECK_EQ(f.st->v[0][0], 0xaa);
  CHECK_EQ(f.st->v[0][15], 0xaa);
  CHECK_EQ(f.st->v[1][0], 0xbb);
  CHECK_EQ(f.st->v[1][15], 0xbb);
  CHECK_EQ(f.st->x[2], kBase + kSize - 16 - 32);
  fx_free(&f);
}

static void put_ldxr_x0_x1(Fx *f) {
  put(f, kBase, 0xc85f7c20);  // ldxr x0, [x1]
  f->st->x[1] = kBase + 0x100;
  f->st->x[3] = 0xabcd;
}

static void put_stxr_w2_x3_x1(Fx *f, uint64_t addr) { put(f, addr, 0xc8027c23); }  // stxr w2, x3, [x1]

TEST_CASE("test_monitor_is_dropped_by_syscall_and_by_fault") {
  Fx s; fx_new(&s);
  put_ldxr_x0_x1(&s);
  put(&s, kBase + 4, 0xd4000001);  // svc #0
  put_stxr_w2_x3_x1(&s, kBase + 8);
  CHECK_EQ(armu_cpu_run(s.c, 0, 0, &s.ev), ARMU_OK);
  CHECK_EQ(s.ev.kind, ARMU_EV_SYSCALL);
  CHECK_EQ(armu_cpu_run(s.c, 1, ARMU_RUN_EXACT, &s.ev), ARMU_OK);
  CHECK_EQ(s.st->x[2], 1);  // the store-exclusive failed
  fx_free(&s);
  Fx u; fx_new(&u);
  put_ldxr_x0_x1(&u);
  put(&u, kBase + 4, 0xffffffff);  // unallocated
  put_stxr_w2_x3_x1(&u, kBase + 8);
  CHECK_EQ(armu_cpu_run(u.c, 0, 0, &u.ev), ARMU_OK);
  CHECK_EQ(u.ev.kind, ARMU_EV_FAULT);
  u.st->pc = kBase + 8;
  CHECK_EQ(armu_cpu_run(u.c, 1, ARMU_RUN_EXACT, &u.ev), ARMU_OK);
  CHECK_EQ(u.st->x[2], 1);
  fx_free(&u);
}

TEST_CASE("test_monitor_survives_yield_and_hostcall") {
  Fx y; fx_new(&y);
  put_ldxr_x0_x1(&y);
  put_stxr_w2_x3_x1(&y, kBase + 4);
  CHECK_EQ(armu_cpu_run(y.c, 1, ARMU_RUN_EXACT, &y.ev), ARMU_OK);
  CHECK_EQ(y.ev.kind, ARMU_EV_YIELD);
  CHECK_EQ(armu_cpu_run(y.c, 1, ARMU_RUN_EXACT, &y.ev), ARMU_OK);
  CHECK_EQ(y.st->x[2], 0);  // the store-exclusive succeeded
  fx_free(&y);
  Fx h; fx_new(&h);
  put_ldxr_x0_x1(&h);
  put(&h, kBase + 4, 0x94040003);  // bl 0x500010
  put_stxr_w2_x3_x1(&h, kBase + 8);
  CHECK_EQ(armu_cpu_run(h.c, 0, 0, &h.ev), ARMU_OK);
  CHECK_EQ(h.ev.kind, ARMU_EV_HOSTCALL);
  CHECK_EQ(armu_cpu_run(h.c, 1, ARMU_RUN_EXACT, &h.ev), ARMU_OK);
  CHECK_EQ(h.st->x[2], 0);
  fx_free(&h);
}

static const uint64_t kP = 4096;

static void signal_run_start(armu_engine *engine, armu_cpu_state *state, uint64_t address) {
  const uint32_t code[] = {0xc89ffcc6, 0x17ffffbf};
  REQUIRE_EQ(armu_mem_write(engine, kBase + 0x100, code, sizeof code), ARMU_OK);
  state->pc = kBase + 0x100;
  state->x[6] = address;
}

TEST_CASE("test_stop_request_from_another_thread_interrupts_a_run" * doctest::skip(kNoHostThreads)) {
  Fx f; fx_new(&f);
  put(&f, kBase, 0x14000000);  // b .
  int32_t run_rc;
  signal_run_start(f.e, f.st, kBase + 8 * kP + 8);
  auto *started = (uint64_t *) ((char *) f.mem + 8 * kP) + 1;
  std::thread t([&] { run_rc = armu_cpu_run(f.c, 0, 0, &f.ev); });
  wait_while([&] { return __atomic_load_n(started, __ATOMIC_ACQUIRE) == 0; });
  armu_cpu_request_stop(f.c);
  t.join();
  CHECK_EQ(run_rc, ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
  CHECK_EQ(f.ev.code, ARMU_YIELD_STOP_REQUEST);
  CHECK_EQ(armu_cpu_run(f.c, 100, 0, &f.ev), ARMU_OK);  // the request was consumed by the Yield
  CHECK_EQ(f.ev.code, ARMU_YIELD_BUDGET);
  fx_free(&f);
}

TEST_CASE("test_growing_the_direct_region_maps_the_new_tail") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0xf9400020);  // ldr x0, [x1]
  f.st->x[1] = kBase + kSize;
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_READ);
  const uint64_t v = 0x5a5a;
  memcpy((char *) f.mem + kSize, &v, 8);
  REQUIRE_EQ(armu_mem_map_direct(f.e, kBase, 2 * kSize, f.mem, ARMU_PROT_R | ARMU_PROT_W | ARMU_PROT_X), ARMU_OK);
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
  CHECK_EQ(f.st->x[0], 0x5a5a);
  put(&f, kBase + kSize, 0x91000400);  // add x0, x0, #1, in the new tail
  f.st->pc = kBase + kSize;
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.st->x[0], 0x5a5b);
  fx_free(&f);
}

TEST_CASE("test_ic_ivau_drops_stale_decoded_code") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0xb9000062);      // str w2, [x3]
  put(&f, kBase + 4, 0xd50b7523);  // ic ivau, x3
  put(&f, kBase + 8, 0x91000c20);  // add x0, x1, #3: the word the str replaces
  f.st->x[1] = 10;
  f.st->x[2] = 0x91001020;         // add x0, x1, #4
  f.st->x[3] = kBase + 8;
  CHECK_EQ(armu_cpu_run(f.c, 3, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.st->x[0], 14);  // the page was decoded when the run started; without the ic ivau this would be 13
  fx_free(&f);
}

TEST_CASE("test_dc_cvau_and_ic_ivau_fault_on_unmapped_address") {
  const uint32_t words[2] = {0xd50b7b23, 0xd50b7523};  // dc cvau, x3 ; ic ivau, x3
  for (int i = 0; i < 2; i++) {
    Fx f; fx_new(&f);
    put(&f, kBase, words[i]);
    f.st->x[3] = kBase + kSize + 16;
    CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
    CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
    CHECK_EQ(f.ev.code, ARMU_FAULT_READ);
    CHECK_EQ(f.ev.addr, kBase + kSize + 16);
    f.st->pc = kBase; f.st->x[3] = kBase + 64;  // mapped: no fault
    CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
    CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
    fx_free(&f);
  }
}

// ---- page map (mem.h) ----

static const uint64_t kPg = 0x10000000;  // page-path addresses, outside the direct region
static const uint32_t kRW = ARMU_PROT_R | ARMU_PROT_W;
static const uint32_t kRWX = ARMU_PROT_R | ARMU_PROT_W | ARMU_PROT_X;

TEST_CASE("test_adrp_carry_and_borrow_across_bit_46") {
  Fx f; fx_new(&f);
  const uint64_t boundary = 1ULL << 46;
  REQUIRE_EQ(armu_mem_map(f.e, boundary - 4096, 8192, kRWX, NULL), ARMU_OK);
  const uint32_t code[] = {0xb0000000,  // adrp x0, +1 page
                           0xf0ffffe1};  // adrp x1, -1 page
  f.st->pc = boundary - 4;
  REQUIRE_EQ(armu_mem_write(f.e, f.st->pc, code, sizeof code), ARMU_OK);
  REQUIRE_EQ(armu_cpu_run(f.c, 2, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.st->x[0], boundary);
  CHECK_EQ(f.st->x[1], boundary - 4096);
  CHECK_EQ(f.st->pc, boundary + 4);
  fx_free(&f);
}

static uint64_t rd64(Fx *f, uint64_t addr) { uint64_t v = ~0ULL; REQUIRE_EQ(armu_mem_read(f->e, addr, &v, 8), ARMU_OK); return v; }

TEST_CASE("test_map_zeroed_memory_reads_back_across_pages") {
  Fx f; fx_new(&f);
  REQUIRE_EQ(armu_mem_map(f.e, kPg, 3 * 4096, kRW, NULL), ARMU_OK);
  CHECK_EQ(rd64(&f, kPg + 4092), 0);  // engine-owned memory is zeroed
  const uint8_t src[8] = {1, 2, 3, 4, 5, 6, 7, 8};
  CHECK_EQ(armu_mem_write(f.e, kPg + 4092, src, 8), ARMU_OK);  // crosses a page boundary
  CHECK_EQ(rd64(&f, kPg + 4092), 0x0807060504030201ULL);
  uint8_t tail[4];
  CHECK_EQ(armu_mem_read(f.e, kPg + 4096, tail, 4), ARMU_OK);
  CHECK_EQ(tail[0], 5);
  CHECK_EQ(tail[3], 8);
  fx_free(&f);
}

TEST_CASE("test_map_caller_memory_is_used_in_place") {
  Fx f; fx_new(&f);
  void *host = aligned_alloc(4096, 4096);
  memset(host, 0, 4096);
  REQUIRE_EQ(armu_mem_map(f.e, kPg, 4096, kRW, host), ARMU_OK);
  const uint32_t v = 0xdeadbeef;
  CHECK_EQ(armu_mem_write(f.e, kPg + 16, &v, 4), ARMU_OK);
  uint32_t seen;
  memcpy(&seen, (char *) host + 16, 4);
  CHECK_EQ(seen, 0xdeadbeef);
  fx_free(&f);
  free(host);
}

TEST_CASE("test_map_at_the_top_of_the_address_space") {
  Fx f; fx_new(&f);
  const uint64_t top = 0xfffffffffffff000ULL;
  REQUIRE_EQ(armu_mem_map(f.e, top, 4096, kRW, NULL), ARMU_OK);  // the range ends at 2^64
  const uint64_t v = 0x1122334455667788ULL;
  CHECK_EQ(armu_mem_write(f.e, top + 4088, &v, 8), ARMU_OK);
  CHECK_EQ(rd64(&f, top + 4088), v);
  uint8_t b[8];
  CHECK_EQ(armu_mem_read(f.e, top + 4092, b, 8), ARMU_ERR_UNMAPPED);  // runs past 2^64
  fx_free(&f);
}

TEST_CASE("test_map_checks_its_arguments") {
  Fx f; fx_new(&f);
  CHECK_EQ(armu_mem_map(f.e, kPg + 1, 4096, kRW, NULL), ARMU_ERR_ARG);
  CHECK_EQ(armu_mem_map(f.e, kPg, 4097, kRW, NULL), ARMU_ERR_ARG);
  CHECK_EQ(armu_mem_map(f.e, kPg, 0, kRW, NULL), ARMU_ERR_ARG);
  CHECK_EQ(armu_mem_map(f.e, kPg, 4096, 8, NULL), ARMU_ERR_ARG);
  CHECK_EQ(armu_mem_map(f.e, 0xfffffffffffff000ULL, 8192, kRW, NULL), ARMU_ERR_ARG);  // past 2^64
  CHECK_EQ(armu_mem_map(NULL, kPg, 4096, kRW, NULL), ARMU_ERR_ARG);
  CHECK_EQ(armu_mem_map(f.e, kBase + kSize - 4096, 8192, kRW, NULL), ARMU_ERR_ARG);  // overlaps the direct region
  CHECK_EQ(armu_mem_map(f.e, kBase - 4096, 8192, kRW, NULL), ARMU_ERR_ARG);
  CHECK_EQ(armu_mem_map(f.e, kBase + kSize, 4096, kRW, NULL), ARMU_OK);  // adjacent is fine
  CHECK_EQ(armu_mem_map_direct(f.e, kBase, 2 * kSize, f.mem, kRWX), ARMU_ERR_ARG);  // growing into a map
  fx_free(&f);
}

TEST_CASE("test_map_over_a_map_replaces_the_overlap_in_one_step") {
  Fx f; fx_new(&f);
  REQUIRE_EQ(armu_mem_map(f.e, kPg, 3 * 4096, kRW, NULL), ARMU_OK);
  const uint64_t v = 0x77;
  for (int i = 0; i < 3; i++) REQUIRE_EQ(armu_mem_write(f.e, kPg + i * 4096, &v, 8), ARMU_OK);
  REQUIRE_EQ(armu_mem_map(f.e, kPg + 4096, 4096, ARMU_PROT_R, NULL), ARMU_OK);  // the middle page, new content and permission
  CHECK_EQ(rd64(&f, kPg), 0x77);
  CHECK_EQ(rd64(&f, kPg + 4096), 0);
  CHECK_EQ(rd64(&f, kPg + 8192), 0x77);
  fx_free(&f);
}

TEST_CASE("test_unmap_removes_pages_and_tolerates_holes") {
  Fx f; fx_new(&f);
  REQUIRE_EQ(armu_mem_map(f.e, kPg, 3 * 4096, kRW, NULL), ARMU_OK);
  CHECK_EQ(armu_mem_unmap(f.e, kPg + 4096, 4096), ARMU_OK);
  uint8_t b;
  CHECK_EQ(armu_mem_read(f.e, kPg + 4096, &b, 1), ARMU_ERR_UNMAPPED);
  CHECK_EQ(armu_mem_read(f.e, kPg, &b, 1), ARMU_OK);
  CHECK_EQ(armu_mem_read(f.e, kPg + 8192, &b, 1), ARMU_OK);
  CHECK_EQ(armu_mem_unmap(f.e, kPg, 4 * 4096), ARMU_OK);  // covers a hole and a page past the end
  CHECK_EQ(armu_mem_read(f.e, kPg, &b, 1), ARMU_ERR_UNMAPPED);
  CHECK_EQ(armu_mem_read(f.e, kPg + 8192, &b, 1), ARMU_ERR_UNMAPPED);
  CHECK_EQ(armu_mem_unmap(f.e, kPg + 1, 4096), ARMU_ERR_ARG);
  CHECK_EQ(armu_mem_unmap(f.e, kBase, kSize), ARMU_ERR_ARG);  // the direct region is not unmapped here
  fx_free(&f);
}

TEST_CASE("test_protect_changes_guest_permissions_and_not_host_access") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0xf9000020);  // str x0, [x1]
  REQUIRE_EQ(armu_mem_map(f.e, kPg, 4096, kRW, NULL), ARMU_OK);
  f.st->x[0] = 0x55; f.st->x[1] = kPg + 8;
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
  CHECK_EQ(rd64(&f, kPg + 8), 0x55);
  CHECK_EQ(armu_mem_protect(f.e, kPg, 4096, ARMU_PROT_R), ARMU_OK);
  f.st->pc = kBase; f.st->x[0] = 0x66;
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_WRITE | ARMU_FAULT_PROT);
  CHECK_EQ(f.ev.addr, kPg + 8);
  CHECK_EQ(f.ev.size, 8);
  CHECK_EQ(rd64(&f, kPg + 8), 0x55);
  const uint64_t v = 0x99;
  CHECK_EQ(armu_mem_write(f.e, kPg + 8, &v, 8), ARMU_OK);  // host access ignores prot
  CHECK_EQ(rd64(&f, kPg + 8), 0x99);
  CHECK_EQ(armu_mem_protect(f.e, kPg, 4096, kRW), ARMU_OK);  // adding permissions
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
  CHECK_EQ(rd64(&f, kPg + 8), 0x66);
  fx_free(&f);
}

TEST_CASE("test_protect_needs_the_whole_range_mapped") {
  Fx f; fx_new(&f);
  REQUIRE_EQ(armu_mem_map(f.e, kPg, 4096, kRW, NULL), ARMU_OK);
  CHECK_EQ(armu_mem_protect(f.e, kPg, 8192, ARMU_PROT_R), ARMU_ERR_UNMAPPED);
  CHECK_EQ(armu_mem_protect(f.e, kPg + 1, 4096, ARMU_PROT_R), ARMU_ERR_ARG);
  CHECK_EQ(armu_mem_protect(f.e, kPg, 4096, 8), ARMU_ERR_ARG);
  CHECK_EQ(armu_mem_protect(f.e, kBase, kSize, ARMU_PROT_R), ARMU_ERR_ARG);  // the direct region has one fixed prot
  put(&f, kBase, 0xf9000020);  // str x0, [x1]
  f.st->x[1] = kPg;
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);  // the failed protect changed nothing
  CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
  fx_free(&f);
}

TEST_CASE("test_guest_access_across_two_pages_with_separate_host_memory") {
  Fx f; fx_new(&f);
  void *a = aligned_alloc(4096, 4096), *b = aligned_alloc(4096, 4096);
  memset(a, 0, 4096); memset(b, 0, 4096);
  REQUIRE_EQ(armu_mem_map(f.e, kPg, 4096, kRW, a), ARMU_OK);
  REQUIRE_EQ(armu_mem_map(f.e, kPg + 4096, 4096, kRW, b), ARMU_OK);
  put(&f, kBase, 0xf8000020);      // stur x0, [x1]
  put(&f, kBase + 4, 0xf8400022);  // ldur x2, [x1]
  f.st->x[0] = 0x0807060504030201ULL; f.st->x[1] = kPg + 4092;
  CHECK_EQ(armu_cpu_run(f.c, 2, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
  CHECK_EQ(f.st->x[2], 0x0807060504030201ULL);
  CHECK_EQ(((uint8_t *) a)[4092], 1);
  CHECK_EQ(((uint8_t *) a)[4095], 4);
  CHECK_EQ(((uint8_t *) b)[0], 5);
  CHECK_EQ(((uint8_t *) b)[3], 8);
  fx_free(&f);
  free(a); free(b);
}

TEST_CASE("test_guest_access_into_an_unmapped_or_protected_page_faults_with_the_first_address") {
  Fx f; fx_new(&f);
  REQUIRE_EQ(armu_mem_map(f.e, kPg, 4096, kRW, NULL), ARMU_OK);
  REQUIRE_EQ(armu_mem_map(f.e, kPg + 8192, 4096, ARMU_PROT_R, NULL), ARMU_OK);
  put(&f, kBase, 0xf8000020);  // stur x0, [x1]
  f.st->x[0] = ~0ULL;
  f.st->x[1] = kPg + 4092;     // the next page is unmapped
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_WRITE);
  CHECK_EQ(f.ev.addr, kPg + 4092);
  CHECK_EQ(f.ev.size, 8);
  CHECK_EQ(f.st->pc, kBase);
  REQUIRE_EQ(armu_mem_map(f.e, kPg + 4096, 4096, kRW, NULL), ARMU_OK);  // the page after it is read-only
  f.st->x[1] = kPg + 8188;
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.code, ARMU_FAULT_WRITE | ARMU_FAULT_PROT);
  CHECK_EQ(f.ev.addr, kPg + 8188);
  put(&f, kBase, 0xf8400020);  // ldur x0, [x1]
  f.st->x[1] = kPg + 4092;     // a load that crosses into a readable page works
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
  fx_free(&f);
}

TEST_CASE("test_host_access_into_unmapped_memory_transfers_nothing") {
  Fx f; fx_new(&f);
  REQUIRE_EQ(armu_mem_map(f.e, kPg, 4096, kRW, NULL), ARMU_OK);
  const uint8_t src[8] = {9, 9, 9, 9, 9, 9, 9, 9};
  CHECK_EQ(armu_mem_write(f.e, kPg + 4092, src, 8), ARMU_ERR_UNMAPPED);
  uint8_t tail[4];
  CHECK_EQ(armu_mem_read(f.e, kPg + 4092, tail, 4), ARMU_OK);
  CHECK_EQ(tail[0], 0);  // not even the part inside the map was written
  fx_free(&f);
}

TEST_CASE("test_code_runs_from_a_mapped_page") {
  Fx f; fx_new(&f);
  REQUIRE_EQ(armu_mem_map(f.e, kPg, 4096, ARMU_PROT_R | ARMU_PROT_X, NULL), ARMU_OK);
  const uint32_t code[2] = {0x91000400, 0xd4002461};  // add x0, x0, #1 ; svc #0x123
  CHECK_EQ(armu_mem_write(f.e, kPg, code, 8), ARMU_OK);
  f.st->pc = kPg;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_SYSCALL);
  CHECK_EQ(f.st->x[0], 1);
  CHECK_EQ(f.st->pc, kPg + 8);
  REQUIRE_EQ(armu_mem_protect(f.e, kPg, 4096, ARMU_PROT_R), ARMU_OK);  // no longer executable
  f.st->pc = kPg;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_FETCH | ARMU_FAULT_PROT);
  CHECK_EQ(f.ev.addr, kPg);
  REQUIRE_EQ(armu_mem_unmap(f.e, kPg, 4096), ARMU_OK);
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.code, ARMU_FAULT_FETCH);
  fx_free(&f);
}

// Beside a direct region, pages of the page map at addresses above any host address of a WebAssembly build (16 GiB and more) and just below 2^47,
// where a language runtime reserves its heap: loads, stores, exclusives, atomics and a fetch, the data in the caller's memory.
TEST_CASE("test_pages_far_above_the_direct_region_take_every_access") {
  for (const uint64_t at : {0x1000000000ULL, 0x7fffffffe000ULL}) {
    CAPTURE(at);
    Fx f; fx_new(&f);
    void *data = aligned_alloc(4096, 4096);
    memset(data, 0, 4096);
    REQUIRE_EQ(armu_mem_map(f.e, at, 4096, kRW, data), ARMU_OK);
    REQUIRE_EQ(armu_mem_map(f.e, at + 4096, 4096, ARMU_PROT_R | ARMU_PROT_X, NULL), ARMU_OK);
    const uint32_t callee[2] = {0x91000400, 0xd65f03c0};  // add x0, x0, #1 ; ret
    REQUIRE_EQ(armu_mem_write(f.e, at + 4096, callee, 8), ARMU_OK);
    const uint32_t code[] = {
      0xf9000020,  // str x0, [x1]
      0xf9400023,  // ldr x3, [x1]
      0xc85f7c24,  // ldxr x4, [x1]
      0xc8057c22,  // stxr w5, x2, [x1]
      0xf8200026,  // ldadd x0, x6, [x1]
      0xc8a77c20,  // cas x7, x0, [x1]
      0xc87fa428,  // ldaxp x8, x9, [x1]
      0xc82aa029,  // stlxp w10, x9, x8, [x1]
      0xd63f0160,  // blr x11
      0xd4200000,  // brk #0
    };
    for (size_t i = 0; i < sizeof code / 4; i++) put(&f, kBase + 4 * i, code[i]);
    f.st->x[0] = 0x1111; f.st->x[1] = at; f.st->x[2] = 0x2222; f.st->x[5] = 7; f.st->x[7] = 0x3333; f.st->x[10] = 7; f.st->x[11] = at + 4096;
    CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
    CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
    CHECK_EQ(f.ev.code, ARMU_FAULT_BRK);
    CHECK_EQ(f.st->pc, kBase + 4 * (sizeof code / 4 - 1));
    CHECK_EQ(f.st->x[3], 0x1111);
    CHECK_EQ(f.st->x[4], 0x1111);
    CHECK_EQ(f.st->x[5], 0);       // the store-exclusive stored 0x2222
    CHECK_EQ(f.st->x[6], 0x2222);  // ldadd: 0x2222 + 0x1111
    CHECK_EQ(f.st->x[7], 0x3333);  // cas found 0x3333 and stored 0x1111
    CHECK_EQ(f.st->x[8], 0x1111);
    CHECK_EQ(f.st->x[9], 0);
    CHECK_EQ(f.st->x[10], 0);      // the pair stored swapped
    CHECK_EQ(f.st->x[0], 0x1112);  // the call ran on the page above
    uint64_t w[2];
    memcpy(w, data, 16);
    CHECK_EQ(w[0], 0);
    CHECK_EQ(w[1], 0x1111);
    fx_free(&f);
    free(data);
  }
}

// An embedder that keeps a reservation in its own table commits a page when an access faults there and runs again: the run goes on at the
// faulting instruction, as if the page had been there. A store that crosses into an uncommitted page reports its first byte, so the embedder
// commits every page of [addr, addr + size).
TEST_CASE("test_a_page_committed_on_its_fault_resumes_the_run_exactly") {
  Fx f; fx_new(&f);
  const uint64_t res = 0x1000000000ULL, len = 0x11fffff000ULL;  // 72 GB
  const uint32_t code[] = {
    0xf9000020,  // l: str x0, [x1]
    0xf9400023,  // ldr x3, [x1]
    0x8b030000,  // add x0, x0, x3
    0x8b0c0021,  // add x1, x1, x12
    0xf1000442,  // subs x2, x2, #1
    0x54ffff61,  // b.ne l
    0xf81f4020,  // stur x0, [x1, #-12]: across the page before the next one
    0xd63f0160,  // blr x11
    0xd4200000,  // brk #0
  };
  for (size_t i = 0; i < sizeof code / 4; i++) put(&f, kBase + 4 * i, code[i]);
  const uint64_t stride = 0x123456000ULL;
  f.st->x[0] = 1; f.st->x[1] = res + 8; f.st->x[2] = 8; f.st->x[12] = stride; f.st->x[11] = res + len - 4096;
  int faults = 0;
  for (;;) {
    REQUIRE_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
    if (f.ev.kind != ARMU_EV_FAULT || f.ev.code == ARMU_FAULT_BRK) break;
    const uint32_t kind = f.ev.code & ARMU_FAULT_KIND_MASK;
    REQUIRE(f.ev.code == kind);  // unmapped, not a permission
    REQUIRE(f.ev.addr >= res);
    REQUIRE(f.ev.addr < res + len);
    faults++;
    if (kind == ARMU_FAULT_FETCH) {
      REQUIRE_EQ(armu_mem_map(f.e, f.ev.addr & ~4095ULL, 4096, ARMU_PROT_R | ARMU_PROT_X, NULL), ARMU_OK);
      const uint32_t callee[2] = {0x91000400, 0xd65f03c0};  // add x0, x0, #1 ; ret
      REQUIRE_EQ(armu_mem_write(f.e, f.ev.addr, callee, 8), ARMU_OK);
      continue;
    }
    const uint64_t first = f.ev.addr & ~4095ULL, last = (f.ev.addr + f.ev.size - 1) & ~4095ULL;
    for (uint64_t p = first; p <= last; p += 4096) {
      uint8_t b;
      if (armu_mem_read(f.e, p, &b, 1) == ARMU_ERR_UNMAPPED) REQUIRE_EQ(armu_mem_map(f.e, p, 4096, kRW, NULL), ARMU_OK);
    }
  }
  CHECK_EQ(f.ev.code, ARMU_FAULT_BRK);
  CHECK_EQ(faults, 8 + 1 + 1);  // the eight pages of the loop, the two pages of the stur at once, the code
  // The value doubles at every page: x0 = 2^8, then the call adds 1.
  CHECK_EQ(f.st->x[0], 257);
  for (uint64_t k = 0; k < 8; k++) CHECK_EQ(rd64(&f, res + 8 + k * stride), 1ULL << k);
  CHECK_EQ(rd64(&f, res + 8 * stride - 4), 256);
  fx_free(&f);
}

TEST_CASE("test_host_write_invalidates_code_in_a_mapped_page") {
  Fx f; fx_new(&f);
  REQUIRE_EQ(armu_mem_map(f.e, kPg, 4096, kRWX, NULL), ARMU_OK);
  uint32_t code[2] = {0x91000400, 0xd4002461};  // add x0, x0, #1 ; svc #0x123
  REQUIRE_EQ(armu_mem_write(f.e, kPg, code, 8), ARMU_OK);
  f.st->pc = kPg;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.st->x[0], 1);
  code[0] = 0x91001400;  // add x0, x0, #5
  REQUIRE_EQ(armu_mem_write(f.e, kPg, code, 4), ARMU_OK);
  f.st->pc = kPg;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.st->x[0], 6);
  fx_free(&f);
}

TEST_CASE("test_guest_write_invalidates_code_in_a_mapped_page") {
  Fx f; fx_new(&f);
  REQUIRE_EQ(armu_mem_map(f.e, kPg, 4096, kRWX, NULL), ARMU_OK);
  const uint32_t code[5] = {0xb9000041,   // str w1, [x2]: replaces the word at +16
                            0x14000003,   // b +12 (a taken branch ends the block)
                            0xd4200000,   // brk #0
                            0xd4200000,   // brk #0
                            0x91000400};  // add x0, x0, #1 ; the str makes it add x0, x0, #5
  const uint32_t svc = 0xd4002461;
  REQUIRE_EQ(armu_mem_write(f.e, kPg, code, sizeof code), ARMU_OK);
  REQUIRE_EQ(armu_mem_write(f.e, kPg + 20, &svc, 4), ARMU_OK);
  f.st->pc = kPg; f.st->x[1] = 0x91001400; f.st->x[2] = kPg + 16;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_SYSCALL);
  CHECK_EQ(f.st->x[0], 5);
  fx_free(&f);
}

extern "C" uint32_t armu_test_scalar_helpers();

TEST_CASE("test_mapped_scalar_helper_entries_per_million_instructions") {
  Fx f; fx_new(&f);
  REQUIRE_EQ(armu_mem_map(f.e, kPg, 4096, kRW, NULL), ARMU_OK);
  const uint32_t code[] = {
    0xf9000025,  // str x5, [x1]
    0xf9400022,  // ldr x2, [x1]
    0xf1000400,  // subs x0, x0, #1
    0x54ffffa1,  // b.ne to the str
    0xd4000001,  // svc #0
  };
  REQUIRE_EQ(armu_mem_write(f.e, kBase, code, sizeof code), ARMU_OK);
  f.st->x[1] = kPg;
  f.st->x[5] = 42;
  f.st->x[0] = 1;
  const uint32_t cold = armu_test_scalar_helpers();
  REQUIRE_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  REQUIRE_EQ(f.ev.kind, ARMU_EV_SYSCALL);
  REQUIRE_EQ(armu_test_scalar_helpers() - cold, 2u);
  f.st->pc = kBase;
  f.st->x[0] = 250001;
  f.st->x[5] = 43;
  const uint32_t warm = armu_test_scalar_helpers();
  REQUIRE_EQ(armu_cpu_run(f.c, 1000000, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.ran, 1000000u);
  CHECK_EQ(f.st->x[2], 43u);
  CHECK_EQ(armu_test_scalar_helpers() - warm, 0u);
  fx_free(&f);
}

// A running cpu remembers the pages of the page map it has reached (mem.h, "Check point"). The accesses that follow in the same run do what
// the first did: a tagged address reaches the same page, an access across the end of the page reaches the next one, and a store into a page
// that is only readable faults and writes nothing.
TEST_CASE("test_later_accesses_to_a_mapped_page_do_what_the_first_did") {
  Fx f; fx_new(&f);
  uint8_t *a = (uint8_t *) aligned_alloc(4096, 4096), *b = (uint8_t *) aligned_alloc(4096, 4096);
  memset(a, 0, 4096); memset(b, 0, 4096);
  for (int i = 0; i < 4; i++) { a[4092 + i] = (uint8_t) (1 + i); b[i] = (uint8_t) (5 + i); }
  REQUIRE_EQ(armu_mem_map(f.e, kPg, 4096, kRW, a), ARMU_OK);
  REQUIRE_EQ(armu_mem_map(f.e, kPg + 4096, 4096, ARMU_PROT_R, b), ARMU_OK);
  // A page at the address the tagged pointer spells out, which no guest access reaches: the tag is ignored.
  const uint64_t kTagged = 0xab00000000000000ULL | kPg, other = 0x9999;
  REQUIRE_EQ(armu_mem_map(f.e, kTagged, 4096, kRW, NULL), ARMU_OK);
  REQUIRE_EQ(armu_mem_write(f.e, kTagged + 16, &other, 8), ARMU_OK);
  const uint32_t code[8] = {0xf9000025,   // str x5, [x1]
                            0xf9400022,   // ldr x2, [x1]
                            0x8b020084,   // add x4, x4, x2
                            0xf84000c3,   // ldur x3, [x6]: the last four bytes of the page and the first four of the next
                            0xf9400107,   // ldr x7, [x8]: the address of x1 with a tag
                            0xf1000400,   // subs x0, x0, #1
                            0x54ffff41,   // b.ne to the str
                            0xf80000c5};  // stur x5, [x6]: into the page that is only readable
  REQUIRE_EQ(armu_mem_write(f.e, kBase, code, sizeof code), ARMU_OK);
  f.st->x[0] = 3; f.st->x[1] = kPg + 16; f.st->x[5] = 0x1111; f.st->x[6] = kPg + 4092; f.st->x[8] = kTagged + 16;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_WRITE | ARMU_FAULT_PROT);
  CHECK_EQ(f.ev.addr, kPg + 4092);
  CHECK_EQ(f.ev.size, 8);
  CHECK_EQ(f.st->pc, kBase + 28);
  CHECK_EQ(f.st->x[4], 3 * 0x1111);
  CHECK_EQ(f.st->x[3], 0x0807060504030201ULL);
  CHECK_EQ(f.st->x[7], 0x1111);
  CHECK_EQ(a[4092], 1);   // the store that faulted wrote nothing, also not into the page it may write
  CHECK_EQ(a[4095], 4);
  CHECK_EQ(b[0], 5);
  fx_free(&f);
  free(a); free(b);
}

// The page was reached by a store before any of its code was decoded: a later store of the same run still drops the code decoded since.
TEST_CASE("test_guest_write_to_a_page_it_wrote_before_invalidates_code_decoded_since") {
  Fx f; fx_new(&f);
  REQUIRE_EQ(armu_mem_map(f.e, kPg, 4096, kRWX, NULL), ARMU_OK);
  const uint32_t callee[2] = {0xd4200000,   // brk #0, which the first store replaces
                              0xd65f03c0};  // ret
  REQUIRE_EQ(armu_mem_write(f.e, kPg, callee, sizeof callee), ARMU_OK);
  const uint32_t code[7] = {0xb9000041,   // str w1, [x2]: movz x0, #1
                            0xd63f0060,   // blr x3
                            0x8b000084,   // add x4, x4, x0
                            0xb9000045,   // str w5, [x2]: movz x0, #2
                            0xd63f0060,   // blr x3
                            0x8b000084,   // add x4, x4, x0
                            0xd4000001};  // svc #0
  REQUIRE_EQ(armu_mem_write(f.e, kBase, code, sizeof code), ARMU_OK);
  f.st->x[1] = 0xd2800020; f.st->x[5] = 0xd2800040; f.st->x[2] = kPg; f.st->x[3] = kPg;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_SYSCALL);
  CHECK_EQ(f.st->x[4], 3);
  fx_free(&f);
}

TEST_CASE("test_unmap_waits_until_the_running_cpu_cannot_touch_the_memory" * doctest::skip(kNoHostThreads)) {
  Fx f; fx_new(&f);
  void *host = aligned_alloc(4096, 4096);
  memset(host, 0, 4096);
  REQUIRE_EQ(armu_mem_map(f.e, kPg, 4096, kRW, host), ARMU_OK);
  put(&f, kBase, 0xf9400022);       // ldr x2, [x1]
  put(&f, kBase + 4, 0xaa020084);   // orr x4, x4, x2
  put(&f, kBase + 8, 0x17fffffe);   // b kBase
  f.st->x[1] = kPg;
  int32_t unmap_rc = -99;
  int32_t run_rc;
  signal_run_start(f.e, f.st, kBase + 8 * kP + 8);
  auto *started = (uint64_t *) ((char *) f.mem + 8 * kP) + 1;
  std::thread t([&] { run_rc = armu_cpu_run(f.c, 0, 0, &f.ev); });
  wait_while([&] { return __atomic_load_n(started, __ATOMIC_ACQUIRE) == 0; });
  unmap_rc = armu_mem_unmap(f.e, kPg, 4096);
  memset(host, 0xff, 4096);
  t.join();
  CHECK_EQ(unmap_rc, ARMU_OK);
  CHECK_EQ(run_rc, ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_READ);
  CHECK_EQ(f.st->x[4], 0);  // no load saw the reused memory
  fx_free(&f);
  free(host);
}

TEST_CASE("test_protect_that_removes_write_waits_for_the_running_cpu" * doctest::skip(kNoHostThreads)) {
  Fx f; fx_new(&f);
  void *host = aligned_alloc(4096, 4096);
  memset(host, 0, 4096);
  REQUIRE_EQ(armu_mem_map(f.e, kPg, 4096, kRW, host), ARMU_OK);
  put(&f, kBase, 0xf9000025);       // str x5, [x1]
  put(&f, kBase + 4, 0x17ffffff);   // b kBase
  f.st->x[1] = kPg; f.st->x[5] = ~0ULL;
  int32_t protect_rc = -99;
  int32_t run_rc;
  signal_run_start(f.e, f.st, kBase + 8 * kP + 8);
  auto *started = (uint64_t *) ((char *) f.mem + 8 * kP) + 1;
  std::thread t([&] { run_rc = armu_cpu_run(f.c, 0, 0, &f.ev); });
  wait_while([&] { return __atomic_load_n(started, __ATOMIC_ACQUIRE) == 0; });
  protect_rc = armu_mem_protect(f.e, kPg, 4096, ARMU_PROT_R);
  memset(host, 0, 4096);
  t.join();
  CHECK_EQ(protect_rc, ARMU_OK);
  CHECK_EQ(run_rc, ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_WRITE | ARMU_FAULT_PROT);
  CHECK_EQ(((uint64_t *) host)[0], 0);
  fx_free(&f);
  free(host);
}

// ---- decoded code against other threads ----

static const uint64_t kCodePg = 0x30000000;   // a page of the page map that holds code

static uint32_t movz_x0(uint32_t v) { return 0xd2800000 | (v << 5); }

static uint32_t *code_page(uint32_t v) {      // movz x0, #v ; svc #0
  uint32_t *p = (uint32_t *) aligned_alloc(4096, 4096);
  memset(p, 0, 4096);
  p[0] = movz_x0(v); p[1] = 0xd4000001;
  return p;
}

// Keep all 20000 remaps, but bound the work a reader can do while the writer is descheduled. Synchronizing once per
// 100 rounds guarantees a successful fetch of 200 distinct first mappings and leaves the intervening remaps free to race.
static constexpr int kRemapRounds = 20000;
static constexpr int kRemapBatch = 100;
static_assert(kRemapRounds % kRemapBatch == 0 && 2 * kRemapRounds <= 0xffff);  // both mapping IDs fit in MOVZ's immediate

static void fetch_remapped_pages(armu_cpu *cpu, Progress &step, int &wrong) {
  armu_cpu_state *state = armu_cpu_state_ptr(cpu);
  armu_event ev;
  for (int round = 0; round < kRemapRounds; round += kRemapBatch) {
    const uint64_t first = 2 * round + 1;
    step.wait(2 * (round / kRemapBatch) + 1);
    state->pc = kCodePg; state->x[0] = 0;
    if (armu_cpu_run(cpu, 0, 0, &ev) != ARMU_OK || ev.kind != ARMU_EV_SYSCALL || state->x[0] != first) ++wrong;
    step.advance();
    // One fetch attempt per map or unmap in this batch. The writer can reach the next first mapping, where it waits.
    const uint64_t last = round + kRemapBatch == kRemapRounds ? 2 * kRemapRounds : first + 2 * kRemapBatch;
    for (int fetch = 0; fetch < 4 * kRemapBatch; ++fetch) {
      state->pc = kCodePg; state->x[0] = 0;
      if (armu_cpu_run(cpu, 0, 0, &ev) != ARMU_OK) ++wrong;
      else if (ev.kind == ARMU_EV_SYSCALL) wrong += state->x[0] < first || state->x[0] > last;
      else if (ev.kind != ARMU_EV_FAULT || ev.code != ARMU_FAULT_FETCH) ++wrong;
    }
  }
}

// Give each mapping its own return value. Only change the host pages after the preceding unmap has returned.
static int stale_runs_after_remap(Fx *f, uint32_t *one, uint32_t *two, Progress &step) {
  int stale = 0;
  for (int i = 0; i < kRemapRounds; i++) {
    const uint32_t first = 2 * i + 1;
    one[0] = movz_x0(first);
    two[0] = movz_x0(first + 1);
    REQUIRE_EQ(armu_mem_map(f->e, kCodePg, 4096, ARMU_PROT_R | ARMU_PROT_X, one), ARMU_OK);
    if (i % kRemapBatch == 0) {
      step.advance();
      step.wait(2 * (i / kRemapBatch + 1));
    }
    REQUIRE_EQ(armu_mem_unmap(f->e, kCodePg, 4096), ARMU_OK);
    REQUIRE_EQ(armu_mem_map(f->e, kCodePg, 4096, ARMU_PROT_R | ARMU_PROT_X, two), ARMU_OK);
    f->st->pc = kCodePg; f->st->x[0] = 0;
    if (armu_cpu_run(f->c, 0, 0, &f->ev) != ARMU_OK || f->ev.kind != ARMU_EV_SYSCALL || f->st->x[0] != first + 1) ++stale;
    REQUIRE_EQ(armu_mem_unmap(f->e, kCodePg, 4096), ARMU_OK);
  }
  return stale;
}

TEST_CASE("test_a_page_mapped_again_runs_its_own_code_while_another_cpu_fetches_it" * doctest::skip(kNoHostThreads)) {
  uint32_t *one = code_page(1), *two = code_page(2);
  // Every round decodes the page at least once: 20000 decoded pages are far more than the fixed memory of the WebAssembly build holds.
  Fx f; fx_new(&f);
  armu_cpu *other;
  REQUIRE_EQ(armu_cpu_new(f.e, &other), ARMU_OK);
  Progress step;
  int wrong_fetches = 0;
  std::thread t([&] { fetch_remapped_pages(other, step, wrong_fetches); });
  const int stale = stale_runs_after_remap(&f, one, two, step);
  t.join();
  armu_cpu_free(other);
  fx_free(&f);
  CHECK_EQ(wrong_fetches, 0);
  CHECK_EQ(stale, 0);   // no run after the second map executed code decoded from the first mapping
  free(one); free(two);
}

static void decode_on_go(armu_cpu *c, Progress *step, int rounds) {
  armu_event ev;
  for (int i = 1; i <= rounds; i++) {
    step->wait(2 * i - 1);
    armu_cpu_state_ptr(c)->pc = kCodePg;
    armu_cpu_run(c, 0, 0, &ev);
    step->advance();
  }
}

// Each round: the page holds "movz x0, #1" and no decoded page exists; the other cpu decodes it while this cpu stores "movz x0, #2"
// into it; a later run of the page must execute the stored instruction. The delay sweeps the store across the decode.
static int stale_runs_after_guest_write(Fx *f, armu_cpu *other, Progress *step, int rounds) {
  int stale = 0;
  armu_cpu_state *ost = armu_cpu_state_ptr(other);
  armu_event ev;
  for (int i = 1; i <= rounds; i++) {
    put(f, kCodePg, 0xd2800020);        // movz x0, #1 (armu_mem_write forgets the decoded page)
    f->st->pc = kBase;
    step->advance();
    for (volatile int d = 0; d < (i % 128) * 16;) { d = d + 1; }
    armu_cpu_run(f->c, 0, 0, &f->ev);     // str w1, [x2] ; svc #0
    step->wait(2 * i);
    ost->pc = kCodePg; ost->x[0] = 0;
    armu_cpu_run(other, 0, 0, &ev);       // a new run, after the store returned
    stale += ost->x[0] != 2;
  }
  return stale;
}

TEST_CASE("test_a_guest_write_to_a_page_another_cpu_is_decoding_invalidates_it" * doctest::skip(kNoHostThreads)) {
  Fx f; fx_new(&f);
  armu_cpu *other;
  REQUIRE_EQ(armu_cpu_new(f.e, &other), ARMU_OK);
  REQUIRE_EQ(armu_mem_map(f.e, kCodePg, 4096, ARMU_PROT_R | ARMU_PROT_W | ARMU_PROT_X, NULL), ARMU_OK);
  put(&f, kCodePg + 4, 0xd4000001);     // svc #0
  put(&f, kBase, 0xb9000041);           // str w1, [x2]
  put(&f, kBase + 4, 0xd4000001);       // svc #0
  f.st->x[1] = 0xd2800040;              // movz x0, #2
  f.st->x[2] = kCodePg;
  const int rounds = 3000;              // each round decodes the page at least twice
  Progress step;
  std::thread t(decode_on_go, other, &step, rounds);
  const int stale = stale_runs_after_guest_write(&f, other, &step, rounds);
  t.join();
  armu_cpu_free(other);
  fx_free(&f);
  CHECK_EQ(stale, 0);
}

// ---- decoded pages are freed ----

// The bytes the allocator has handed out, where the C library counts them (the WebAssembly build has one allocator for the whole module);
// 0 elsewhere, where only the fixed memory of the WebAssembly build bounds the tests below.
#if defined(__EMSCRIPTEN__)
#include <malloc.h>
static size_t allocated(void) { return (size_t) mallinfo().uordblks; }
#elif defined(__APPLE__)
#include <malloc/malloc.h>
static size_t allocated(void) { malloc_statistics_t s; malloc_zone_statistics(NULL, &s); return s.size_in_use; }
#else
static size_t allocated(void) { return 0; }
#endif
static const size_t kFewPages = 8 * 33000;   // a decoded page is about 32 KiB

// armu_mem_write retires the decoded page of the direct region every round, and the run decodes it again.
TEST_CASE("test_code_written_by_the_host_and_run_100000_times_keeps_the_memory_bounded") {
  Fx f; fx_new(&f);
  put(&f, kBase + 4, 0xd4000001);                 // svc #0
  size_t warm = 0;
  int wrong = 0;
  for (uint32_t i = 0; i < 100000; i++) {
    put(&f, kBase, 0xd2800000 | ((i & 0xffff) << 5));   // movz x0, #i
    f.st->pc = kBase;
    armu_cpu_run(f.c, 0, 0, &f.ev);
    wrong += f.ev.kind != ARMU_EV_SYSCALL || f.st->x[0] != (i & 0xffff);
    if (i == 100) warm = allocated();
  }
  CHECK_EQ(wrong, 0);
  CHECK_LE(allocated(), warm + kFewPages);
  fx_free(&f);
}

// A guest that rewrites its own code: one run stores an instruction into a page of the page map and calls the page, 100000 times. Every
// store retires the decoded page under the cpu that runs, which frees it at a later check point.
TEST_CASE("test_code_written_by_the_guest_and_run_100000_times_keeps_the_memory_bounded") {
  Fx f; fx_new(&f);
  REQUIRE_EQ(armu_mem_map(f.e, kCodePg, 4096, ARMU_PROT_R | ARMU_PROT_W | ARMU_PROT_X, NULL), ARMU_OK);
  put(&f, kCodePg + 4, 0xd65f03c0);     // ret
  put(&f, kBase, 0xb9000041);           // 1: str w1, [x2]
  put(&f, kBase + 4, 0xd63f0040);       // blr x2
  put(&f, kBase + 8, 0xf1000484);       // subs x4, x4, #1
  put(&f, kBase + 12, 0x54ffffa1);      // b.ne 1b
  put(&f, kBase + 16, 0xd4000001);      // svc #0
  f.st->x[1] = 0x91000463;              // add x3, x3, #1
  f.st->x[2] = kCodePg;
  size_t warm = 0;
  for (uint64_t rounds : {100, 100000}) {
    f.st->pc = kBase; f.st->x[3] = 0; f.st->x[4] = rounds;
    CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
    CHECK_EQ(f.ev.kind, ARMU_EV_SYSCALL);
    CHECK_EQ(f.st->x[3], rounds);
    if (rounds == 100) warm = allocated();
  }
  CHECK_LE(allocated(), warm + kFewPages);
  fx_free(&f);
}

// Code is mapped, run and unmapped 20000 times: the unmap retires the decoded page while no cpu runs, and frees it at once.
TEST_CASE("test_code_mapped_run_and_unmapped_20000_times_keeps_the_memory_bounded") {
  Fx f; fx_new(&f);
  void *one = code_page(1);
  size_t warm = 0;
  int wrong = 0;
  for (int i = 0; i < 20000; i++) {
    REQUIRE_EQ(armu_mem_map(f.e, kCodePg, 4096, ARMU_PROT_R | ARMU_PROT_X, one), ARMU_OK);
    f.st->pc = kCodePg; f.st->x[0] = 0;
    armu_cpu_run(f.c, 0, 0, &f.ev);
    wrong += f.ev.kind != ARMU_EV_SYSCALL || f.st->x[0] != 1;
    REQUIRE_EQ(armu_mem_unmap(f.e, kCodePg, 4096), ARMU_OK);
    if (i == 100) warm = allocated();
  }
  CHECK_EQ(wrong, 0);
  CHECK_LE(allocated(), warm + kFewPages);
  fx_free(&f);
  free(one);
}

// The direct region grows a page at a time, 1024 times, with code decoded in its first page: every step replaces the slot table and the
// layout, and the old ones are freed (at once here, where no cpu runs).
TEST_CASE("test_a_direct_region_grown_1024_times_keeps_the_memory_bounded") {
  const uint64_t pages = 1024;
  armu_config cfg = ARMU_CONFIG_INIT; cfg.code_chunk_insns = g_code_chunk;
  armu_engine *e; armu_cpu *c; armu_event ev;
  REQUIRE_EQ(armu_engine_new(&cfg, &e), ARMU_OK);
  REQUIRE_EQ(armu_cpu_new(e, &c), ARMU_OK);
  uint32_t *mem = (uint32_t *) aligned_alloc(4096, pages * 4096);
  memset(mem, 0, pages * 4096);
  for (uint64_t k = 0; k < pages; k++) {
    mem[k * 1024] = 0xd2800000 | ((uint32_t) (k + 1) << 5);   // movz x0, #(k + 1)
    mem[k * 1024 + 1] = 0xd4000001;                          // svc #0
  }
  armu_cpu_state *st = armu_cpu_state_ptr(c);
  size_t warm = 0;
  int wrong = 0;
  for (uint64_t k = 1; k <= pages; k++) {
    REQUIRE_EQ(armu_mem_map_direct(e, kBase, k * 4096, mem, ARMU_PROT_R | ARMU_PROT_W | ARMU_PROT_X), ARMU_OK);
    for (uint64_t page : {(uint64_t) 0, k - 1}) {   // the first page was decoded before the region grew: its code moved to the new table
      st->pc = kBase + page * 4096;
      armu_cpu_run(c, 0, 0, &ev);
      wrong += ev.kind != ARMU_EV_SYSCALL || st->x[0] != page + 1;
    }
    if (k > 1) REQUIRE_EQ(armu_code_invalidate(e, kBase + (k - 1) * 4096, 4096), ARMU_OK);
    if (k == 100) warm = allocated();
  }
  CHECK_EQ(wrong, 0);
  CHECK_LE(allocated(), warm + pages * 8 + kFewPages);   // the table has grown by a pointer per page
  // an invalidation of the whole region drops the code of the first page too
  mem[0] = 0xd2800000 | (7 << 5);   // movz x0, #7
  REQUIRE_EQ(armu_code_invalidate(e, kBase, pages * 4096), ARMU_OK);
  st->pc = kBase;
  armu_cpu_run(c, 0, 0, &ev);
  CHECK_EQ(st->x[0], 7);
  armu_cpu_free(c);
  armu_engine_free(e);
  free(mem);
}

// The same while a cpu runs in the region, from one page to the next and back, so that it looks its decoded pages up in the slot table
// all the time: a replaced table is freed when that cpu has passed a check point, and the growing call does not wait for it.
TEST_CASE("test_a_direct_region_grown_under_a_running_cpu_keeps_the_memory_bounded" * doctest::skip(kNoHostThreads)) {
  const uint64_t pages = 512;
  armu_config cfg = ARMU_CONFIG_INIT; cfg.code_chunk_insns = g_code_chunk;
  armu_engine *e; armu_cpu *c; armu_event ev;
  REQUIRE_EQ(armu_engine_new(&cfg, &e), ARMU_OK);
  REQUIRE_EQ(armu_cpu_new(e, &c), ARMU_OK);
  uint32_t *mem = (uint32_t *) aligned_alloc(4096, pages * 4096);
  memset(mem, 0, pages * 4096);
  mem[0] = 0x14000400;      // b . + 4096
  mem[1024] = 0x17fffc00;   // b . - 4096
  REQUIRE_EQ(armu_mem_map_direct(e, kBase, 2 * 4096, mem, ARMU_PROT_R | ARMU_PROT_W | ARMU_PROT_X), ARMU_OK);
  armu_cpu_state_ptr(c)->pc = kBase;
  const size_t before = allocated();
  std::thread t([c, &ev] { armu_cpu_run(c, 0, 0, &ev); });
  for (uint64_t k = 3; k <= pages; k++) {
    REQUIRE_EQ(armu_mem_map_direct(e, kBase, k * 4096, mem, ARMU_PROT_R | ARMU_PROT_W | ARMU_PROT_X), ARMU_OK);
    if (k % 64 == 0) REQUIRE_EQ(armu_code_invalidate(e, kBase, k * 4096), ARMU_OK);
  }
  armu_cpu_request_stop(c);
  t.join();
  CHECK_EQ(ev.kind, ARMU_EV_YIELD);
  CHECK_EQ(ev.code, ARMU_YIELD_STOP_REQUEST);
  CHECK_LE(allocated(), before + pages * 8 + kFewPages);   // the end of the run freed what the cpu had not passed
  armu_cpu_free(c);
  armu_engine_free(e);
  free(mem);
}

// Pages are mapped one at a time at separate addresses, as an embedder does that maps a page of a guest's area when the guest first touches
// it. Every map publishes a layout with one extent more and does not wait; the layout it replaced is freed at once when no cpu runs on
// it. Kept until a change waits, the layouts of 1000 maps are 24 MB. The hostcall region and the breakpoints publish layouts the same way.
TEST_CASE("test_1000_separate_maps_keep_the_memory_bounded") {
  Fx f; fx_new(&f);
  const uint64_t n = 1000;
  uint64_t *mem = (uint64_t *) aligned_alloc(4096, n * 4096);
  size_t warm = 0;
  for (uint64_t k = 0; k < n; k++) {
    mem[k * 512] = k;
    REQUIRE_EQ(armu_mem_map(f.e, kPg + k * 8192, 4096, kRW, mem + k * 512), ARMU_OK);
    if (k == 9) warm = allocated();
  }
  const size_t one_layout = n * 64;   // an extent is 48 bytes
  CHECK_LE(allocated(), warm + 2 * one_layout);
  CHECK_EQ(rd64(&f, kPg + (n - 1) * 8192), n - 1);
  const uint64_t stops[2] = {kPg, kPg + 8192};
  for (int i = 0; i < 100; i++) {
    REQUIRE_EQ(armu_engine_set_hostcall_region(f.e, kHost, kHostSize + 4096 * (i & 1)), ARMU_OK);
    REQUIRE_EQ(armu_engine_set_breakpoints(f.e, stops, 1 + (i & 1)), ARMU_OK);
  }
  CHECK_LE(allocated(), warm + 2 * one_layout);
  // a cpu that ran, and one that does not run, hold no layout
  put(&f, kBase, 0xd4000001);   // svc #0
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  for (uint64_t k = 0; k < n; k++) REQUIRE_EQ(armu_mem_map(f.e, kPg + k * 8192 + 4096, 4096, kRW, NULL), ARMU_OK);
  CHECK_LE(allocated(), warm + 2 * one_layout + n * 4096 + n * 64);   // the pages the engine allocated, and its note of each
  CHECK_EQ(rd64(&f, kPg + 8192), 1);
  fx_free(&f);
  free(mem);
}

#if !defined(__EMSCRIPTEN__)
#include <sys/resource.h>
#if defined(__GLIBC__) && defined(__linux__)
#include <errno.h>
#include <malloc.h>
#include <sys/wait.h>
#include <unistd.h>
#endif
static long page_faults(void) { struct rusage u; getrusage(RUSAGE_SELF, &u); return u.ru_minflt; }
// The slot table of a direct region has one pointer per 4 KiB: 512 MiB for a region of 256 GiB, which the allocator hands out untouched.
// An embedder that makes the whole address space of its process the region pays for the pages of the table that code runs in, and for
// no more when it invalidates the whole region or frees the engine: none of the two walks the table.
TEST_CASE("test_a_large_direct_region_costs_what_runs_in_it") {
  const uint64_t size = 1ull << 38;
  uint32_t *code = (uint32_t *) aligned_alloc(4096, 4096);   // the first page of the region; the rest is never touched
  code[0] = 0xd2800540;   // movz x0, #42
  code[1] = 0xd4000001;   // svc #0
  armu_config cfg = ARMU_CONFIG_INIT; cfg.code_chunk_insns = g_code_chunk;
  const long before = page_faults();
  {   // one engine: an allocator that hands a freed table out again may clear it by writing
    armu_engine *e; armu_cpu *c; armu_event ev;
    REQUIRE_EQ(armu_engine_new(&cfg, &e), ARMU_OK);
    REQUIRE_EQ(armu_cpu_new(e, &c), ARMU_OK);
    REQUIRE_EQ(armu_mem_map_direct(e, kBase, size, code, ARMU_PROT_R | ARMU_PROT_W | ARMU_PROT_X), ARMU_OK);
    armu_cpu_state *st = armu_cpu_state_ptr(c);
    for (int round = 0; round < 2; round++) {
      st->pc = kBase; st->x[0] = 0;
      CHECK_EQ(armu_cpu_run(c, 0, 0, &ev), ARMU_OK);
      CHECK_EQ(ev.kind, ARMU_EV_SYSCALL);
      CHECK_EQ(st->x[0], 42);
      REQUIRE_EQ(armu_code_invalidate(e, kBase, size), ARMU_OK);
    }
    armu_cpu_free(c);
    armu_engine_free(e);
  }
  CHECK_LE(page_faults() - before, 2000);   // a walk of one table is 32768 faults with 16 KiB pages, 131072 with 4 KiB pages
  free(code);
}
#endif

// ---- a page is decoded where it is executed ----

static const uint32_t kAdd1 = 0x91000400, kSvc = 0xd4000001;   // add x0, x0, #1 ; svc #0
static uint32_t b_to(int64_t bytes) { return 0x14000000 | ((uint32_t) (bytes / 4) & 0x03ffffff); }

#if !defined(__EMSCRIPTEN__)
// A word is decoded when a cpu first runs into it, and a page of code has memory only for the runs of words that code ran in: a page of
// which two instructions run costs the memory those two touch, not that of 1024 words. 256 pages with two instructions each, on an
// engine of its own.
TEST_CASE("test_a_page_of_code_costs_what_runs_in_it") {
#if defined(__GLIBC__) && defined(__linux__)
  // glibc can clear a 32 KiB calloc from its arena by writing every page. Use demand-zero mmap for these allocations
  // in a fresh process so that the faults measure the decoder's writes and the other tests retain their allocator.
  if (strcmp(doctest::getContextOptions()->binary_name.c_str(), "armuser-sparse-page-probe") != 0) {
    const std::string chunk = std::to_string(g_code_chunk);
    const pid_t child = fork();
    if (child == 0) {
      if (dup2(STDERR_FILENO, STDOUT_FILENO) < 0) _exit(127);   // keep child diagnostics out of the parent's report
      execl("/proc/self/exe", "armuser-sparse-page-probe", "--test-case=test_a_page_of_code_costs_what_runs_in_it", chunk.c_str(), (char *) NULL);
      _exit(127);
    }
    REQUIRE_GE(child, 0);
    int status;
    pid_t done;
    do { done = waitpid(child, &status, 0); } while (done < 0 && errno == EINTR);
    REQUIRE_EQ(done, child);
    REQUIRE(WIFEXITED(status));
    CHECK_EQ(WEXITSTATUS(status), 0);
    return;
  }
  REQUIRE_NE(mallopt(M_MMAP_THRESHOLD, 8192), 0);
#endif
  const uint64_t size = 256 * 4096;
  uint32_t *code = (uint32_t *) aligned_alloc(4096, size);
  memset(code, 0, size);
  for (uint32_t k = 0; k < 256; k++) {
    code[k * 1024] = kAdd1;
    code[k * 1024 + 1] = k == 255 ? kSvc : b_to(4096 - 4);   // on to the next page
  }
  armu_config cfg = ARMU_CONFIG_INIT; cfg.code_chunk_insns = g_code_chunk;
  armu_engine *e; armu_cpu *c; armu_event ev;
  REQUIRE_EQ(armu_engine_new(&cfg, &e), ARMU_OK);
  REQUIRE_EQ(armu_cpu_new(e, &c), ARMU_OK);
  REQUIRE_EQ(armu_mem_map_direct(e, kBase, size, code, ARMU_PROT_R | ARMU_PROT_X), ARMU_OK);
  armu_cpu_state *st = armu_cpu_state_ptr(c);
  st->pc = kBase;
  const long before = page_faults();
  CHECK_EQ(armu_cpu_run(c, 0, 0, &ev), ARMU_OK);
  const long faults = page_faults() - before;
  CHECK_EQ(ev.kind, ARMU_EV_SYSCALL);
  CHECK_EQ(st->x[0], 256);
  // 256 x 32 KiB written is 2048 faults with 4 KiB pages and 512 with 16 KiB pages, where the allocator hands the memory out untouched.
  CHECK_LE(faults, 400);
  armu_cpu_free(c);
  armu_engine_free(e);
  free(code);
}
#endif

// Two cpus of one engine run different parts of one page: each decodes its part into the page they share, and then runs the other's.
TEST_CASE("test_two_cpus_decode_different_parts_of_one_page") {
  Fx f; fx_new(&f);
  armu_cpu *d; armu_event ev;
  REQUIRE_EQ(armu_cpu_new(f.e, &d), ARMU_OK);
  armu_cpu_state *dst = armu_cpu_state_ptr(d);
  put(&f, kBase, movz_x0(1)); put(&f, kBase + 4, kSvc);
  put(&f, kBase + 0x100, movz_x0(2)); put(&f, kBase + 0x104, kSvc);
  f.st->pc = kBase;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.st->x[0], 1);
  dst->pc = kBase + 0x100;
  CHECK_EQ(armu_cpu_run(d, 0, 0, &ev), ARMU_OK);
  CHECK_EQ(ev.kind, ARMU_EV_SYSCALL);
  CHECK_EQ(dst->x[0], 2);
  f.st->pc = kBase + 0x100;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.st->x[0], 2);
  dst->pc = kBase;
  CHECK_EQ(armu_cpu_run(d, 0, ARMU_RUN_EXACT, &ev), ARMU_OK);
  CHECK_EQ(ev.kind, ARMU_EV_SYSCALL);
  CHECK_EQ(dst->x[0], 1);
  armu_cpu_free(d);
  fx_free(&f);
}

// A word behind an unconditional branch is not decoded with the code before it: an undecodable word there does no harm, it is decoded
// when a cpu gets there, and an invalidation drops the page with whatever of it was decoded.
TEST_CASE("test_code_behind_a_branch_is_decoded_when_a_cpu_gets_there") {
  Fx f; fx_new(&f);
  put(&f, kBase, b_to(16));
  put(&f, kBase + 4, 0x00000000);            // udf: never run in the first round
  put(&f, kBase + 16, movz_x0(5)); put(&f, kBase + 20, kSvc);
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_SYSCALL);
  CHECK_EQ(f.st->x[0], 5);
  f.st->pc = kBase + 4;                      // now it runs: decoded here, in a page that holds other decoded words
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_UNDEFINED);
  CHECK_EQ(f.st->pc, kBase + 4);
  put(&f, kBase + 4, movz_x0(7)); put(&f, kBase + 8, kSvc);   // armu_mem_write invalidates
  put(&f, kBase + 16, movz_x0(9));
  f.st->pc = kBase + 4;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_SYSCALL);
  CHECK_EQ(f.st->x[0], 7);
  f.st->pc = kBase;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.st->x[0], 9);
  fx_free(&f);
}

// Straight-line code that was decoded in two parts, the later part first, runs as one: the budget counts across the seam, and a block
// (ARMU_EV_BLOCK) reaches from the first part to the instruction that ends it in the second.
TEST_CASE("test_code_decoded_in_two_parts_runs_as_one") {
  Fx f; fx_new(&f);
  for (int i = 0; i < 8; i++) put(&f, kBase + 4 * i, kAdd1);
  put(&f, kBase + 32, kSvc);
  f.st->pc = kBase + 16;                     // the second half first
  CHECK_EQ(armu_cpu_run(f.c, 2, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
  CHECK_EQ(f.st->x[0], 2);
  f.st->pc = kBase; f.st->x[0] = 0;
  CHECK_EQ(armu_cpu_run(f.c, 6, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
  CHECK_EQ(f.st->x[0], 6);
  CHECK_EQ(f.st->pc, kBase + 24);
  f.st->pc = kBase; f.st->x[0] = 0;
  CHECK_EQ(armu_cpu_run(f.c, 0, ARMU_RUN_BLOCK_EVENTS, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_BLOCK);
  CHECK_EQ(f.ev.size, 36);                   // eight adds and the svc
  CHECK_EQ(f.ev.code, 0);                    // the size of a block is in size, not in code
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_SYSCALL);
  CHECK_EQ(f.st->x[0], 8);
  fx_free(&f);
}

// A page of the page map that the guest writes while only a part of it is decoded: the store drops the page, and both the part that was
// decoded and the part that was not run the bytes that are there now.
TEST_CASE("test_a_guest_write_drops_a_page_that_is_decoded_in_part") {
  Fx f; fx_new(&f);
  REQUIRE_EQ(armu_mem_map(f.e, kCodePg, 4096, ARMU_PROT_R | ARMU_PROT_W | ARMU_PROT_X, NULL), ARMU_OK);
  put(&f, kCodePg, movz_x0(1)); put(&f, kCodePg + 4, kSvc);
  put(&f, kCodePg + 0x40, movz_x0(2)); put(&f, kCodePg + 0x44, kSvc);
  f.st->pc = kCodePg;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.st->x[0], 1);
  // In the direct region: str w1, [x2] ; str w3, [x4] ; br x2
  put(&f, kBase, 0xb9000041); put(&f, kBase + 4, 0xb9000083); put(&f, kBase + 8, 0xd61f0040);
  f.st->pc = kBase; f.st->x[1] = movz_x0(11); f.st->x[2] = kCodePg; f.st->x[3] = movz_x0(12); f.st->x[4] = kCodePg + 0x40;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_SYSCALL);
  CHECK_EQ(f.st->x[0], 11);
  f.st->pc = kCodePg + 0x40;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.st->x[0], 12);
  fx_free(&f);
}

// Two threads run through one page at the same time, each along its own chain of 256 blocks that alternate with the other's, so both
// decode into the page while the other reads it; then the page is dropped and they start again.
static void run_chain(armu_cpu *c, uint64_t pc, int *wrong) {
  armu_event ev;
  armu_cpu_state *st = armu_cpu_state_ptr(c);
  st->pc = pc; st->x[0] = 0;
  armu_cpu_run(c, 0, 0, &ev);
  *wrong += ev.kind != ARMU_EV_SYSCALL || st->x[0] != 256;
}
TEST_CASE("test_two_threads_decode_one_page_at_the_same_time" * doctest::skip(kNoHostThreads)) {
  Fx f; fx_new(&f);
  armu_cpu *d;
  REQUIRE_EQ(armu_cpu_new(f.e, &d), ARMU_OK);
  // Block k is the words 2k and 2k + 1: add x0, x0, #1 ; b to the block after the next. The last block of each chain ends in svc.
  for (uint32_t k = 0; k < 512; k++) {
    put(&f, kBase + 8 * k, kAdd1);
    put(&f, kBase + 8 * k + 4, k >= 510 ? kSvc : b_to(12));
  }
  int wrong_c = 0, wrong_d = 0;
  for (int round = 0; round < 300; round++) {
    std::thread t(run_chain, d, kBase + 8, &wrong_d);
    run_chain(f.c, kBase, &wrong_c);
    t.join();
    REQUIRE_EQ(armu_code_invalidate(f.e, kBase, 4096), ARMU_OK);
  }
  CHECK_EQ(wrong_c, 0);
  CHECK_EQ(wrong_d, 0);
  armu_cpu_free(d);
  fx_free(&f);
}

// ---- decoded code holds memory for what ran (mem.h, armu_code_cache_bytes) ----

// A sparse program, two instructions in each of 256 pages: what the engine holds for it is one chunk for each page and little more
// (with chunks of 32 words a small multiple of what ran, far from the 256 x 1024 words of its pages), and running it again adds nothing.
TEST_CASE("test_decoded_code_of_a_sparse_program_costs_what_ran") {
  const uint64_t size = 256 * 4096;
  uint32_t *code = (uint32_t *) aligned_alloc(4096, size);
  memset(code, 0, size);
  for (uint32_t k = 0; k < 256; k++) {
    code[k * 1024] = kAdd1;
    code[k * 1024 + 1] = k == 255 ? kSvc : b_to(4096 - 4);   // on to the next page
  }
  armu_config cfg = ARMU_CONFIG_INIT; cfg.code_chunk_insns = g_code_chunk;
  armu_engine *e; armu_cpu *c; armu_event ev;
  REQUIRE_EQ(armu_engine_new(&cfg, &e), ARMU_OK);
  REQUIRE_EQ(armu_cpu_new(e, &c), ARMU_OK);
  CHECK_EQ(armu_code_cache_bytes(e), 0);
  REQUIRE_EQ(armu_mem_map_direct(e, kBase, size, code, ARMU_PROT_R | ARMU_PROT_X), ARMU_OK);
  CHECK_EQ(armu_code_cache_bytes(e), 0);            // the slot table of the region is not decoded code
  armu_cpu_state *st = armu_cpu_state_ptr(c);
  st->pc = kBase;
  CHECK_EQ(armu_cpu_run(c, 0, 0, &ev), ARMU_OK);
  CHECK_EQ(st->x[0], 256);
  const uint64_t held = armu_code_cache_bytes(e);
  CHECK_EQ(held > 0, true);
  CHECK_EQ(held >= 256 * 32 * chunk_words(), true);        // 256 chunks, or 256 whole pages, of records of 32 bytes
  CHECK_LE(held, 256 * (32 * chunk_words() + 1024));
  st->pc = kBase; st->x[0] = 0;
  CHECK_EQ(armu_cpu_run(c, 0, 0, &ev), ARMU_OK);
  CHECK_EQ(armu_code_cache_bytes(e), held);
  // A part of it is dropped: what the engine holds falls, and the same code decoded again takes the room that was left, no more.
  REQUIRE_EQ(armu_code_invalidate(e, kBase + 16 * 4096, 100 * 4096), ARMU_OK);
  CHECK_EQ(armu_code_cache_bytes(e) < held, true);
  st->pc = kBase; st->x[0] = 0;
  CHECK_EQ(armu_cpu_run(c, 0, 0, &ev), ARMU_OK);
  CHECK_EQ(st->x[0], 256);
  CHECK_EQ(armu_code_cache_bytes(e), held);
  // Dropped while no cpu runs, the code is freed at once: the allocator has all of it back, every time.
  for (int round = 0; round < 3; round++) {
    REQUIRE_EQ(armu_code_invalidate(e, kBase, size), ARMU_OK);
    CHECK_EQ(armu_code_cache_bytes(e), 0);
    st->pc = kBase; st->x[0] = 0;
    CHECK_EQ(armu_cpu_run(c, 0, 0, &ev), ARMU_OK);
    CHECK_EQ(armu_code_cache_bytes(e), held);
  }
  REQUIRE_EQ(armu_code_invalidate(e, kBase, size), ARMU_OK);
  CHECK_EQ(armu_code_cache_bytes(e), 0);
  armu_cpu_free(c);
  armu_engine_free(e);
  free(code);
}

// The engine takes the memory of chunks in blocks of the chunks of one page (mem.h): the first instruction of a page pays for a block,
// the code that runs next to it and elsewhere in the page fills the block, and a page that ran from end to end costs 32 bytes a word
// and a little for its table, as a whole page does from its first instruction. One invalidated word drops the page, and with
// nothing else decoded the block goes back.
TEST_CASE("test_a_page_that_ran_from_end_to_end_costs_32_bytes_a_word") {
  Fx f; fx_new(&f);
  // Runs of eight words: six adds, svc, and a brk that nothing runs (a straight line is decoded up to where it must end, mem.h).
  for (uint32_t k = 0; k < 1024; k++) put(&f, kBase + 4 * k, k % 8 == 7 ? 0xd4200000 : k % 8 == 6 ? kSvc : kAdd1);
  CHECK_EQ(armu_code_cache_bytes(f.e), 0);
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);               // the words 0 to 7
  CHECK_EQ(f.st->x[0], 6);
  const uint64_t one = armu_code_cache_bytes(f.e);
  CHECK_EQ(one >= 1024 * 32, true);
  CHECK_LE(one, 1024 * 32 + 1024);
  for (uint32_t k = 0; k < 128; k++) {
    f.st->pc = kBase + 32 * k;
    CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  }
  CHECK_EQ(armu_code_cache_bytes(f.e), one);
  REQUIRE_EQ(armu_code_invalidate(f.e, kBase + 0x800, 4), ARMU_OK);
  CHECK_EQ(armu_code_cache_bytes(f.e), 0);
  fx_free(&f);
}

TEST_CASE("test_a_store_to_a_mapped_page_that_became_code_drops_the_old_instruction") {
  Fx f; fx_new(&f);
  REQUIRE_EQ(armu_mem_map(f.e, kPg, 8192, kRWX, NULL), ARMU_OK);
  const uint64_t target = kPg + 4096;
  put(&f, kPg, 0xb9000022);  // str w2, [x1]
  put(&f, kPg + 4, b_to(4096 - 4));
  put(&f, target + 4, kSvc);
  f.st->x[1] = target;
  // The first store finds no decoded code at the destination. The branch publishes a page there.
  for (uint32_t n = 1; n <= 3; ++n) {
    f.st->x[2] = movz_x0(n);
    f.st->pc = kPg;
    REQUIRE_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
    CHECK_EQ(f.ev.kind, ARMU_EV_SYSCALL);
    CHECK_EQ(f.st->x[0], n);
  }
  // Remember both pages without a store between them, then revoke execute on the first.
  f.st->pc = kPg + 4;
  REQUIRE_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  REQUIRE_EQ(f.ev.kind, ARMU_EV_SYSCALL);
  REQUIRE_EQ(armu_mem_protect(f.e, kPg, 4096, kRW), ARMU_OK);
  f.st->pc = kPg + 4;
  REQUIRE_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_FETCH | ARMU_FAULT_PROT);
  CHECK_EQ(f.ev.addr, kPg + 4);
  fx_free(&f);
}

// Code that a running cpu drops is freed when the cpu has passed a check point or ended its run (mem.h): here the cpu drops its own page
// with ic ivau and runs on in it, decoded again, to the end of its run. What the engine holds then is the page once.
TEST_CASE("test_code_a_running_cpu_dropped_is_freed_when_its_run_ends") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0xd50b7521);                // ic ivau, x1
  put(&f, kBase + 4, kAdd1); put(&f, kBase + 8, kSvc);
  put(&f, kBase + 0x1000, kAdd1); put(&f, kBase + 0x1004, kSvc);
  f.st->pc = kBase + 0x1000;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);               // a page that stays
  f.st->pc = kBase + 4;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  const uint64_t two = armu_code_cache_bytes(f.e);                      // two pages
  f.st->pc = kBase; f.st->x[1] = kBase;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_SYSCALL);
  CHECK_EQ(armu_code_cache_bytes(f.e), two);        // the page was dropped and freed, and decoded again after the ic ivau
  fx_free(&f);
}

// ---- the runs of words a page is decoded in: what holds for a page holds at their boundaries ----

// The boundaries inside a page that a run of words may end at, whatever its length: every multiple of 64 bytes covers runs of 16 words
// and more.
static const uint64_t kSeams[] = {0x40, 0x80, 0x100, 0x200, 0x400, 0x800, 0xfc0};

// A branch into the middle of a run of words that nothing ran in yet, forwards and backwards, lands on its instruction; so does a
// branch to the first and to the last word of one.
TEST_CASE("test_a_branch_lands_in_a_part_of_the_page_that_nothing_ran_in") {
  for (uint32_t flags = 0; flags <= ARMU_RUN_EXACT; flags += ARMU_RUN_EXACT) {
    Fx f; fx_new(&f);
    // 0x000: b 0xa34 ; 0xa34: add ; b 0x5fc (the last word before a seam) ; 0x5fc: add ; then 0x600 (the first after it): add ; b 0x234 ; 0x234: add ; svc
    put(&f, kBase, b_to(0xa34));
    put(&f, kBase + 0xa34, kAdd1); put(&f, kBase + 0xa38, b_to(0x5fc - 0xa38));
    put(&f, kBase + 0x5fc, kAdd1); put(&f, kBase + 0x600, kAdd1); put(&f, kBase + 0x604, b_to(0x234 - 0x604));
    put(&f, kBase + 0x234, kAdd1); put(&f, kBase + 0x238, kSvc);
    CHECK_EQ(armu_cpu_run(f.c, 0, flags, &f.ev), ARMU_OK);
    CHECK_EQ(f.ev.kind, ARMU_EV_SYSCALL);
    CHECK_EQ(f.st->x[0], 4);
    CHECK_EQ(f.st->pc, kBase + 0x23c);
    f.st->pc = kBase; f.st->x[0] = 0;        // and again, now that all of it is decoded
    CHECK_EQ(armu_cpu_run(f.c, 0, flags, &f.ev), ARMU_OK);
    CHECK_EQ(f.st->x[0], 4);
    fx_free(&f);
  }
}

// Straight-line code runs across every seam, decoded in one go or in two parts with the later part first; a budget that ends at a
// seam ends there exactly, on either side of it, and the run goes on from there.
TEST_CASE("test_straight_line_code_and_a_budget_cross_the_seams_of_a_page") {
  for (uint64_t seam : kSeams) {
    for (int later_first = 0; later_first < 2; later_first++) {
      Fx f; fx_new(&f);
      const uint64_t from = kBase + seam - 24;   // six words before the seam, six after it, then svc
      for (int i = 0; i < 12; i++) put(&f, from + 4 * i, kAdd1);
      put(&f, from + 48, kSvc);
      if (later_first) {
        f.st->pc = kBase + seam;
        CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
        CHECK_EQ(f.st->x[0], 6);
      }
      for (uint64_t n = 5; n <= 7; n++) {      // the budget ends one before the seam, at it, one after it
        f.st->pc = from; f.st->x[0] = 0;
        CHECK_EQ(armu_cpu_run(f.c, n, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
        CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
        CHECK_EQ(f.ev.code, ARMU_YIELD_BUDGET);
        CHECK_EQ(f.st->x[0], n);
        CHECK_EQ(f.st->pc, from + 4 * n);
        CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
        CHECK_EQ(f.ev.kind, ARMU_EV_SYSCALL);
        CHECK_EQ(f.st->x[0], 12);
      }
      // A run that is not exact counts the same instructions: its budget is looked at where the line ends.
      f.st->pc = from; f.st->x[0] = 0;
      CHECK_EQ(armu_cpu_run(f.c, 1000, 0, &f.ev), ARMU_OK);
      CHECK_EQ(f.ev.kind, ARMU_EV_SYSCALL);
      CHECK_EQ(f.st->x[0], 12);
      // A block reaches across the seam to the instruction that ends it.
      f.st->pc = from; f.st->x[0] = 0;
      CHECK_EQ(armu_cpu_run(f.c, 0, ARMU_RUN_BLOCK_EVENTS, &f.ev), ARMU_OK);
      CHECK_EQ(f.ev.kind, ARMU_EV_BLOCK);
      CHECK_EQ(f.ev.addr, from);
      CHECK_EQ(f.ev.size, 52);
      CHECK_EQ(armu_cpu_run(f.c, 0, ARMU_RUN_BLOCK_EVENTS, &f.ev), ARMU_OK);
      CHECK_EQ(f.ev.kind, ARMU_EV_SYSCALL);
      CHECK_EQ(f.st->x[0], 12);
      fx_free(&f);
    }
  }
}

// An instruction that faults in the last word before a seam, or in the first after it, reports its own pc and leaves the registers of
// the instructions before it; an undecodable word there is reported when a cpu gets to it and not before.
TEST_CASE("test_a_fault_at_a_seam_of_a_page_is_reported_at_its_pc") {
  const uint32_t ldr_x1_x2 = 0xf9400041;     // ldr x1, [x2]
  for (uint64_t seam : kSeams) {
    for (uint64_t at : {seam - 4, seam}) {
      for (uint32_t flags = 0; flags <= ARMU_RUN_EXACT; flags += ARMU_RUN_EXACT) {
        Fx f; fx_new(&f);
        const uint64_t from = kBase + seam - 16;
        for (int i = 0; i < 8; i++) put(&f, from + 4 * i, kAdd1);
        put(&f, from + 32, kSvc);
        put(&f, kBase + at, ldr_x1_x2);
        f.st->pc = from; f.st->x[2] = 0x7000000000;   // unmapped
        CHECK_EQ(armu_cpu_run(f.c, 0, flags, &f.ev), ARMU_OK);
        CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
        CHECK_EQ(f.ev.code, ARMU_FAULT_READ);
        CHECK_EQ(f.ev.insn, ldr_x1_x2);
        CHECK_EQ(f.st->pc, kBase + at);
        CHECK_EQ(f.st->x[0], (kBase + at - from) / 4);
        put(&f, kBase + at, 0x00000000);              // udf: armu_mem_write invalidates
        f.st->pc = from; f.st->x[0] = 0;
        CHECK_EQ(armu_cpu_run(f.c, (kBase + at - from) / 4, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
        CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);            // the budget ends in front of the word: it is not looked at
        CHECK_EQ(f.st->pc, kBase + at);
        CHECK_EQ(armu_cpu_run(f.c, 0, flags, &f.ev), ARMU_OK);
        CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
        CHECK_EQ(f.ev.code, ARMU_FAULT_UNDEFINED);
        CHECK_EQ(f.st->pc, kBase + at);
        fx_free(&f);
      }
    }
  }
}

// One word is invalidated, on either side of a seam, through armu_mem_write and through armu_code_invalidate after a write through the
// host's pointer: the cpu runs the new word, and the words around it as before, also those beyond the seam.
TEST_CASE("test_invalidating_one_word_at_a_seam_drops_the_code_around_it") {
  for (uint64_t seam : kSeams) {
    for (uint64_t at : {seam - 4, seam}) {
      Fx f; fx_new(&f);
      const uint64_t from = kBase + seam - 16;
      for (int i = 0; i < 8; i++) put(&f, from + 4 * i, kAdd1);
      put(&f, from + 32, kSvc);
      f.st->pc = from;
      CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
      CHECK_EQ(f.st->x[0], 8);
      put(&f, kBase + at, 0x91002800);       // add x0, x0, #10
      f.st->pc = from; f.st->x[0] = 0;
      CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
      CHECK_EQ(f.st->x[0], 17);
      const uint32_t add100 = 0x91019000;    // add x0, x0, #100
      memcpy((char *) f.mem + (at), &add100, 4);
      REQUIRE_EQ(armu_code_invalidate(f.e, kBase + at, 4), ARMU_OK);
      f.st->pc = from; f.st->x[0] = 0;
      CHECK_EQ(armu_cpu_run(f.c, 0, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
      CHECK_EQ(f.ev.kind, ARMU_EV_SYSCALL);
      CHECK_EQ(f.st->x[0], 107);
      fx_free(&f);
    }
  }
}

// A second cpu runs into the part of a page beyond a seam that the first cpu decoded, and the first into the part the second decoded
// in front of it: each finds the other's instructions, and the engine holds one copy of them.
TEST_CASE("test_two_cpus_share_the_parts_of_a_page_on_both_sides_of_a_seam") {
  Fx f; fx_new(&f);
  armu_cpu *d; armu_event ev;
  REQUIRE_EQ(armu_cpu_new(f.e, &d), ARMU_OK);
  armu_cpu_state *dst = armu_cpu_state_ptr(d);
  for (int i = 0; i < 16; i++) put(&f, kBase + 0x400 - 32 + 4 * i, kAdd1);
  put(&f, kBase + 0x400 + 32, kSvc);
  f.st->pc = kBase + 0x400;                  // the first cpu: beyond the seam
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.st->x[0], 8);
  dst->pc = kBase + 0x400 - 32;              // the second: from in front of it, across
  CHECK_EQ(armu_cpu_run(d, 0, 0, &ev), ARMU_OK);
  CHECK_EQ(ev.kind, ARMU_EV_SYSCALL);
  CHECK_EQ(dst->x[0], 16);
  const uint64_t held = armu_code_cache_bytes(f.e);
  f.st->pc = kBase + 0x400 - 32; f.st->x[0] = 0;
  CHECK_EQ(armu_cpu_run(f.c, 0, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.st->x[0], 16);
  CHECK_EQ(armu_code_cache_bytes(f.e), held);
  armu_cpu_free(d);
  fx_free(&f);
}

// cpu.h: a store-exclusive compares the value and the address. Another cpu changes the word and changes it back between the
// load-exclusive and the store-exclusive: hardware fails the store, this core does not.
TEST_CASE("test_store_exclusive_succeeds_after_the_word_changed_and_changed_back") {
  Fx f; fx_new(&f);
  armu_cpu *other;
  REQUIRE_EQ(armu_cpu_new(f.e, &other), ARMU_OK);
  armu_cpu_state *ost = armu_cpu_state_ptr(other);
  armu_event ev;
  put(&f, kBase, 0xc85f7c20);           // ldxr x0, [x1]
  put(&f, kBase + 4, 0xc8027c23);       // stxr w2, x3, [x1]
  put(&f, kBase + 0x100, 0xf9000024);   // str x4, [x1]
  put(&f, kBase + 0x104, 0xf9000025);   // str x5, [x1]
  put64(&f, kBase + 0x1000, 7);
  f.st->x[1] = kBase + 0x1000; f.st->x[2] = 5; f.st->x[3] = 8;
  ost->pc = kBase + 0x100; ost->x[1] = kBase + 0x1000; ost->x[4] = 9; ost->x[5] = 7;
  run_words(&f, 1);
  CHECK_EQ(armu_cpu_run(other, 2, ARMU_RUN_EXACT, &ev), ARMU_OK);
  CHECK_EQ(mem64(&f, kBase + 0x1000), 7);
  run_words(&f, 1);
  CHECK_EQ(f.st->x[2], 0);              // the store-exclusive succeeded
  CHECK_EQ(mem64(&f, kBase + 0x1000), 8);
  armu_cpu_free(other);
  fx_free(&f);
}

// ---- breakpoints, block events, system register trap, hook ----

static void put_adds(Fx *f, uint64_t addr, int n) { for (int i = 0; i < n; i++) put(f, addr + 4 * i, 0x91000400); }  // add x0, x0, #1

TEST_CASE("test_breakpoint_stops_before_the_fetch") {
  Fx f; fx_new(&f);
  put_adds(&f, kBase, 4);
  const uint64_t breakpoints[3] = {kBase + 12, kBase + 8, kBase + 8};  // unsorted, with a duplicate
  REQUIRE_EQ(armu_engine_set_breakpoints(f.e, breakpoints, 3), ARMU_OK);
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_BREAKPOINT);
  CHECK_EQ(f.ev.addr, kBase + 8);
  CHECK_EQ(f.st->pc, kBase + 8);
  CHECK_EQ(f.st->x[0], 2);
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);  // pc is still a breakpoint: nothing runs
  CHECK_EQ(f.ev.kind, ARMU_EV_BREAKPOINT);
  CHECK_EQ(f.st->x[0], 2);
  f.st->pc = kBase + 12;
  CHECK_EQ(armu_cpu_run(f.c, 0, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_BREAKPOINT);
  CHECK_EQ(f.st->x[0], 2);
  REQUIRE_EQ(armu_engine_set_breakpoints(f.e, NULL, 0), ARMU_OK);  // cleared
  f.st->pc = kBase + 8;
  CHECK_EQ(armu_cpu_run(f.c, 2, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
  CHECK_EQ(f.st->x[0], 4);
  CHECK_EQ(armu_engine_set_breakpoints(f.e, NULL, 1), ARMU_ERR_ARG);
  fx_free(&f);
}

TEST_CASE("test_breakpoint_in_a_mapped_page_and_after_a_branch") {
  Fx f; fx_new(&f);
  REQUIRE_EQ(armu_mem_map(f.e, kPg, 4096, ARMU_PROT_R | ARMU_PROT_X, NULL), ARMU_OK);
  const uint32_t code[3] = {0x91000400, 0x14000002, 0xd4200000};  // add x0, x0, #1 ; b +8 ; brk
  REQUIRE_EQ(armu_mem_write(f.e, kPg, code, sizeof code), ARMU_OK);
  const uint64_t bp = kPg + 12;
  REQUIRE_EQ(armu_engine_set_breakpoints(f.e, &bp, 1), ARMU_OK);
  f.st->pc = kPg;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_BREAKPOINT);
  CHECK_EQ(f.st->pc, kPg + 12);
  CHECK_EQ(f.st->x[0], 1);
  fx_free(&f);
}

TEST_CASE("test_block_events_report_each_block_once") {
  Fx f; fx_new(&f);
  put_adds(&f, kBase, 2);
  put(&f, kBase + 8, 0x14000002);   // b +8: ends the block
  put(&f, kBase + 12, 0xd4200000);  // brk
  put(&f, kBase + 16, 0x91000400);  // add x0, x0, #1
  put(&f, kBase + 20, 0xd4002461);  // svc #0x123: can fault, so it ends a block
  CHECK_EQ(armu_cpu_run(f.c, 0, ARMU_RUN_BLOCK_EVENTS, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_BLOCK);
  CHECK_EQ(f.ev.size, 12);
  CHECK_EQ(f.st->pc, kBase);
  CHECK_EQ(f.st->x[0], 0);
  CHECK_EQ(armu_cpu_run(f.c, 0, ARMU_RUN_BLOCK_EVENTS, &f.ev), ARMU_OK);  // not reported again at the same pc
  CHECK_EQ(f.ev.kind, ARMU_EV_BLOCK);
  CHECK_EQ(f.ev.size, 8);
  CHECK_EQ(f.st->pc, kBase + 16);
  CHECK_EQ(f.st->x[0], 2);
  f.st->pc = kBase + 4;  // a changed pc starts a block
  CHECK_EQ(armu_cpu_run(f.c, 0, ARMU_RUN_BLOCK_EVENTS, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_BLOCK);
  CHECK_EQ(f.ev.size, 8);
  CHECK_EQ(f.st->pc, kBase + 4);
  CHECK_EQ(armu_cpu_run(f.c, 0, ARMU_RUN_BLOCK_EVENTS, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_BLOCK);
  CHECK_EQ(f.st->pc, kBase + 16);
  CHECK_EQ(armu_cpu_run(f.c, 0, ARMU_RUN_BLOCK_EVENTS, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_SYSCALL);
  CHECK_EQ(f.st->x[0], 4);
  fx_free(&f);
}

TEST_CASE("test_block_ends_at_a_page_boundary_and_at_a_memory_access") {
  Fx f; fx_new(&f);
  put_adds(&f, kBase + 4096 - 8, 4);  // two adds, the page boundary, two adds
  f.st->pc = kBase + 4096 - 8;
  CHECK_EQ(armu_cpu_run(f.c, 0, ARMU_RUN_BLOCK_EVENTS, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_BLOCK);
  CHECK_EQ(f.ev.size, 8);
  CHECK_EQ(armu_cpu_run(f.c, 0, ARMU_RUN_BLOCK_EVENTS, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_BLOCK);
  CHECK_EQ(f.st->pc, kBase + 4096);
  CHECK_EQ(f.st->x[0], 2);
  put(&f, kBase + 8192, 0x91000400);  // add
  put(&f, kBase + 8192 + 4, 0xf9400022);  // ldr x2, [x1]: a load can fault
  put(&f, kBase + 8192 + 8, 0x91000400);
  f.st->pc = kBase + 8192; f.st->x[1] = kBase;
  CHECK_EQ(armu_cpu_run(f.c, 0, ARMU_RUN_BLOCK_EVENTS, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_BLOCK);
  CHECK_EQ(f.ev.size, 8);
  fx_free(&f);
}

TEST_CASE("test_block_events_with_a_budget_do_not_repeat_mid_block") {
  Fx f; fx_new(&f);
  put_adds(&f, kBase, 3);
  put(&f, kBase + 12, 0x14000000);  // b .
  CHECK_EQ(armu_cpu_run(f.c, 0, ARMU_RUN_BLOCK_EVENTS, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.size, 16);
  CHECK_EQ(armu_cpu_run(f.c, 2, ARMU_RUN_BLOCK_EVENTS | ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);  // two instructions of the block ran
  CHECK_EQ(f.st->pc, kBase + 8);
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_BLOCK_EVENTS | ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);  // still inside the reported block
  CHECK_EQ(f.st->x[0], 3);
  fx_free(&f);
}

TEST_CASE("test_trap_sysreg_returns_the_instruction_unexecuted") {
  struct { uint32_t word; const char *text; } cases[4] = {
    {0xd53bd040, "mrs S3_3_C13_C0_2"},  // mrs x0, tpidr_el0
    {0xd51bd040, "msr S3_3_C13_C0_2"},  // msr tpidr_el0, x0
    {0xd50b7b23, "sys #3, C7, C11, #1"},  // dc cvau, x3
    {0xd50b7523, "sys #3, C7, C5, #1"},   // ic ivau, x3
  };
  for (int i = 0; i < 4; i++) {
    Fx f; fx_new(&f);
    char text[64];
    put(&f, kBase, cases[i].word);
    f.st->x[0] = 0x1234; f.st->x[3] = kBase;
    CHECK_EQ(armu_cpu_run(f.c, 0, ARMU_RUN_TRAP_SYSREG, &f.ev), ARMU_OK);
    CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
    CHECK_EQ(f.ev.code, ARMU_FAULT_SYSREG);
    CHECK_EQ(f.ev.insn, cases[i].word);
    CHECK_EQ(f.st->pc, kBase);
    CHECK_EQ(f.st->tpidr_el0, 0);
    armu_event_text(f.c, text, sizeof text);
    CHECK_EQ(std::string(text), cases[i].text);
    CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);  // without the flag the instruction runs
    CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
    fx_free(&f);
  }
}

struct Seen {
  int calls;
  uint32_t kind[8];
  uint64_t addr[8], value[8], pc[8], x0[8], mem[8];
  uint32_t size[8];
  armu_engine *e;
  int stop_after, set_hook_rc;
};

static void hook_cb(void *user, armu_cpu *c, uint32_t kind, uint64_t addr, uint32_t size, uint64_t value) {
  Seen *w = (Seen *) user;
  const int i = w->calls++;
  w->kind[i] = kind; w->addr[i] = addr; w->size[i] = size; w->value[i] = value;
  w->pc[i] = armu_cpu_state_ptr(c)->pc; w->x0[i] = armu_cpu_state_ptr(c)->x[0];
  w->mem[i] = ~0ULL;
  armu_mem_read(w->e, addr, &w->mem[i], size);  // allowed: the access has not happened yet
  w->set_hook_rc = armu_mem_set_hook(w->e, NULL, NULL);  // not while a cpu runs
  if (w->stop_after == w->calls) armu_cpu_request_stop(c);
}

TEST_CASE("test_hook_sees_page_path_accesses_before_they_run") {
  Fx f; fx_new(&f);
  Seen w; memset(&w, 0, sizeof w); w.e = f.e;
  REQUIRE_EQ(armu_mem_map(f.e, kPg, 4096, kRW, NULL), ARMU_OK);
  const uint64_t init[2] = {0x1111, 0x2222};
  REQUIRE_EQ(armu_mem_write(f.e, kPg + 16, init, 16), ARMU_OK);
  REQUIRE_EQ(armu_mem_set_hook(f.e, hook_cb, &w), ARMU_OK);
  put(&f, kBase, 0xf9400422);      // ldr x2, [x1, #8]   (page path)
  put(&f, kBase + 4, 0xa9400c22);  // ldp x2, x3, [x1]   (two accesses)
  put(&f, kBase + 8, 0xf9000820);  // str x0, [x1, #16]  (page path store)
  put(&f, kBase + 12, 0xf94000a4); // ldr x4, [x5]       (direct region: not hooked)
  f.st->x[0] = 0x77; f.st->x[1] = kPg + 16; f.st->x[5] = kBase;
  CHECK_EQ(armu_cpu_run(f.c, 4, ARMU_RUN_MEM_HOOK | ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
  CHECK_EQ(w.calls, 4);
  CHECK_EQ(w.kind[0], ARMU_MEM_HOOK_READ);
  CHECK_EQ(w.addr[0], kPg + 24);
  CHECK_EQ(w.size[0], 8);
  CHECK_EQ(w.value[0], 0x2222);
  CHECK_EQ(w.pc[0], kBase);
  CHECK_EQ(w.addr[1], kPg + 16);
  CHECK_EQ(w.addr[2], kPg + 24);
  CHECK_EQ(w.pc[2], kBase + 4);
  CHECK_EQ(w.kind[3], ARMU_MEM_HOOK_WRITE);
  CHECK_EQ(w.addr[3], kPg + 32);
  CHECK_EQ(w.value[3], 0x77);
  CHECK_EQ(w.mem[3], 0);  // the store had not happened yet
  CHECK_EQ(w.x0[3], 0x77);
  CHECK_EQ(w.set_hook_rc, ARMU_ERR_BUSY);
  CHECK_EQ(rd64(&f, kPg + 32), 0x77);
  fx_free(&f);
}

// A 16-byte access reports its first 8 bytes in value; the callback gets the other 8 with armu_mem_read of addr + 8 (mem.h).
struct Wide { armu_engine *e; int calls; uint32_t size; uint64_t value, rest; int rc; };
static void wide_cb(void *user, armu_cpu *, uint32_t, uint64_t addr, uint32_t size, uint64_t value) {
  Wide *w = (Wide *) user;
  w->calls++; w->size = size; w->value = value;
  w->rc = armu_mem_read(w->e, addr + 8, &w->rest, 8);
}
TEST_CASE("test_hook_of_a_16_byte_access_reads_the_other_half_with_mem_read") {
  Fx f; fx_new(&f);
  Wide w; memset(&w, 0, sizeof w); w.e = f.e;
  REQUIRE_EQ(armu_mem_map(f.e, kPg, 4096, kRW, NULL), ARMU_OK);
  const uint64_t init[2] = {0x1111, 0x2222};
  REQUIRE_EQ(armu_mem_write(f.e, kPg, init, 16), ARMU_OK);
  REQUIRE_EQ(armu_mem_set_hook(f.e, wide_cb, &w), ARMU_OK);
  put(&f, kBase, 0x3dc00020);  // ldr q0, [x1]
  f.st->x[1] = kPg;
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_MEM_HOOK | ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(w.calls, 1);
  CHECK_EQ(w.size, 16);
  CHECK_EQ(w.value, 0x1111);
  CHECK_EQ(w.rc, ARMU_OK);
  CHECK_EQ(w.rest, 0x2222);
  fx_free(&f);
}

TEST_CASE("test_hook_is_off_without_the_flag_and_flag_needs_a_hook") {
  Fx f; fx_new(&f);
  Seen w; memset(&w, 0, sizeof w); w.e = f.e;
  REQUIRE_EQ(armu_mem_map(f.e, kPg, 4096, kRW, NULL), ARMU_OK);
  put(&f, kBase, 0xf9400020);  // ldr x0, [x1]
  f.st->x[1] = kPg;
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_MEM_HOOK | ARMU_RUN_EXACT, &f.ev), ARMU_ERR_ARG);  // no hook set
  REQUIRE_EQ(armu_mem_set_hook(f.e, hook_cb, &w), ARMU_OK);
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(w.calls, 0);
  REQUIRE_EQ(armu_mem_set_hook(f.e, NULL, NULL), ARMU_OK);
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_MEM_HOOK | ARMU_RUN_EXACT, &f.ev), ARMU_ERR_ARG);
  fx_free(&f);
}

TEST_CASE("test_hook_does_not_see_a_faulting_access_and_a_callback_may_stop_the_run") {
  Fx f; fx_new(&f);
  Seen w; memset(&w, 0, sizeof w); w.e = f.e; w.stop_after = 1;
  REQUIRE_EQ(armu_mem_map(f.e, kPg, 4096, kRW, NULL), ARMU_OK);
  REQUIRE_EQ(armu_mem_set_hook(f.e, hook_cb, &w), ARMU_OK);
  put(&f, kBase, 0xf9400022);  // ldr x2, [x1]
  put(&f, kBase + 4, 0x91000400);
  f.st->x[1] = kPg + 8192;     // unmapped
  CHECK_EQ(armu_cpu_run(f.c, 0, ARMU_RUN_MEM_HOOK, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(w.calls, 0);
  f.st->x[1] = kPg; f.st->pc = kBase;
  CHECK_EQ(armu_cpu_run(f.c, 0, ARMU_RUN_MEM_HOOK, &f.ev), ARMU_OK);
  CHECK_EQ(w.calls, 1);
  CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
  CHECK_EQ(f.ev.code, ARMU_YIELD_STOP_REQUEST);
  CHECK_EQ(f.st->pc, kBase + 4);  // the hooked instruction completed
  fx_free(&f);
}

// Integer, memory and system instructions: one instruction per word, registers set by the test.

TEST_CASE("test_rbit_clz_cls") {
  Fx f; fx_new(&f);
  put(&f, kBase + 0, 0x5ac00041);   // rbit w1, w2
  put(&f, kBase + 4, 0xdac00043);   // rbit x3, x2
  put(&f, kBase + 8, 0x5ac01044);   // clz w4, w2
  put(&f, kBase + 12, 0xdac01045);  // clz x5, x2
  put(&f, kBase + 16, 0x5ac01446);  // cls w6, w2
  put(&f, kBase + 20, 0xdac01447);  // cls x7, x2
  f.st->x[2] = 0xffffffff00ff0000ULL;
  run_words(&f, 6);
  CHECK_EQ(f.st->x[1], 0x0000ff00);
  CHECK_EQ(f.st->x[3], 0x0000ff00ffffffffULL);
  CHECK_EQ(f.st->x[4], 8);
  CHECK_EQ(f.st->x[5], 0);
  CHECK_EQ(f.st->x[6], 7);
  CHECK_EQ(f.st->x[7], 31);
  fx_free(&f);
}

TEST_CASE("test_clz_cls_of_zero_and_of_all_ones") {
  Fx f; fx_new(&f);
  put(&f, kBase + 0, 0x5ac01041);   // clz w1, w2
  put(&f, kBase + 4, 0xdac01043);   // clz x3, x2
  put(&f, kBase + 8, 0x5ac01444);   // cls w4, w2
  put(&f, kBase + 12, 0xdac01445);  // cls x5, x2
  f.st->x[2] = 0;
  run_words(&f, 4);
  CHECK_EQ(f.st->x[1], 32); CHECK_EQ(f.st->x[3], 64); CHECK_EQ(f.st->x[4], 31); CHECK_EQ(f.st->x[5], 63);
  f.st->pc = kBase;
  f.st->x[2] = ~0ULL;
  run_words(&f, 4);
  CHECK_EQ(f.st->x[1], 0); CHECK_EQ(f.st->x[3], 0); CHECK_EQ(f.st->x[4], 31); CHECK_EQ(f.st->x[5], 63);
  fx_free(&f);
}

TEST_CASE("test_unprivileged_loads_and_stores_behave_as_normal_ones_at_el0") {
  Fx f; fx_new(&f);
  const uint64_t a = kBase + 0x100;
  put(&f, kBase + 0, 0xf8408841);   // ldtr x1, [x2, #8]
  put(&f, kBase + 4, 0xb81fc843);   // sttr w3, [x2, #-4]
  put(&f, kBase + 8, 0x38801845);   // ldtrsb x5, [x2, #1]
  put(&f, kBase + 12, 0xb8804846);  // ldtrsw x6, [x2, #4]
  put(&f, kBase + 16, 0x78400847);  // ldtrh w7, [x2]
  const uint8_t bytes[8] = {0x80, 0x80, 0, 0, 0, 0, 0xff, 0xff};
  REQUIRE_EQ(armu_mem_write(f.e, a, bytes, 8), ARMU_OK);
  put64(&f, a + 8, 0x1122334455667788ULL);
  f.st->x[2] = a; f.st->x[3] = 0xdeadbeef;
  run_words(&f, 5);
  CHECK_EQ(f.st->x[1], 0x1122334455667788ULL);
  CHECK_EQ(mem64(&f, a - 8) >> 32, 0xdeadbeef);
  CHECK_EQ(f.st->x[5], 0xffffffffffffff80ULL);
  CHECK_EQ(f.st->x[6], 0xffffffffffff0000ULL);
  CHECK_EQ(f.st->x[7], 0x8080);
  CHECK_EQ(f.st->x[2], a);
  fx_free(&f);
}

TEST_CASE("test_non_temporal_pairs_load_and_store_like_pairs") {
  Fx f; fx_new(&f);
  const uint64_t a = kBase + 0x200;
  put(&f, kBase + 0, 0xa8410861);   // ldnp x1, x2, [x3, #16]
  put(&f, kBase + 4, 0x28008865);   // stnp w5, w2, [x3, #4]
  put(&f, kBase + 8, 0x2c400869);   // ldnp s9, s2, [x3]
  put64(&f, a + 16, 0x1111); put64(&f, a + 24, 0x2222); put(&f, a, 0x3f800000);
  f.st->x[3] = a; f.st->x[5] = 0xaabbccdd;
  run_words(&f, 3);
  CHECK_EQ(f.st->x[1], 0x1111);
  CHECK_EQ(mem64(&f, a + 4), 0x00002222aabbccddULL);
  CHECK_EQ(vlo(&f, 9), 0x3f800000);
  CHECK_EQ(vlo(&f, 2), 0xaabbccdd);
  CHECK_EQ(f.st->x[3], a);
  fx_free(&f);
}

TEST_CASE("test_prefetches_and_hints_do_nothing_even_on_an_unmapped_address") {
  Fx f; fx_new(&f);
  const uint32_t words[] = {0xf9800020, 0xd8000040, 0xf8801020, 0xf8a26820, 0xd503203f, 0xd503205f, 0xd503207f, 0xd503209f, 0xd50320bf, 0xd503229f, 0xd5032c9f};
  for (unsigned i = 0; i < sizeof words / sizeof *words; i++) put(&f, kBase + 4 * i, words[i]);   // prfm [x1]; prfm literal; prfum; prfm [x1, x2]; yield wfe wfi sev sevl csdb; hint #100
  f.st->x[1] = 0x7000000000ULL; f.st->x[2] = 0x10;
  run_words(&f, 11);
  CHECK_EQ(f.st->pc, kBase + 44);
  CHECK_EQ(f.st->x[1], 0x7000000000ULL);
  fx_free(&f);
}

TEST_CASE("test_exclusive_pair_64_bit_stores_once") {
  Fx f; fx_new(&f);
  const uint64_t a = kBase + 0x300;
  put(&f, kBase + 0, 0xc87f0861);   // ldxp x1, x2, [x3]
  put(&f, kBase + 4, 0xc8241865);   // stxp w4, x5, x6, [x3]
  put(&f, kBase + 8, 0xc8241865);   // stxp w4, x5, x6, [x3]: the monitor is gone
  put64(&f, a, 0x1111); put64(&f, a + 8, 0x2222);
  f.st->x[3] = a; f.st->x[5] = 0xa5; f.st->x[6] = 0xb6; f.st->x[4] = 99;
  run_words(&f, 2);
  CHECK_EQ(f.st->x[1], 0x1111); CHECK_EQ(f.st->x[2], 0x2222); CHECK_EQ(f.st->x[4], 0);
  CHECK_EQ(mem64(&f, a), 0xa5); CHECK_EQ(mem64(&f, a + 8), 0xb6);
  put64(&f, a, 7); put64(&f, a + 8, 8);
  run_words(&f, 1);
  CHECK_EQ(f.st->x[4], 1);
  CHECK_EQ(mem64(&f, a), 7); CHECK_EQ(mem64(&f, a + 8), 8);
  fx_free(&f);
}

TEST_CASE("test_exclusive_pair_32_bit_with_acquire_and_release") {
  Fx f; fx_new(&f);
  const uint64_t a = kBase + 0x300;
  put(&f, kBase + 0, 0x887f8861);   // ldaxp w1, w2, [x3]
  put(&f, kBase + 4, 0x88249865);   // stlxp w4, w5, w6, [x3]
  put64(&f, a, 0x0000002200000011ULL);
  f.st->x[3] = a; f.st->x[5] = 5; f.st->x[6] = 6; f.st->x[4] = 99;
  run_words(&f, 2);
  CHECK_EQ(f.st->x[1], 0x11); CHECK_EQ(f.st->x[2], 0x22); CHECK_EQ(f.st->x[4], 0);
  CHECK_EQ(mem64(&f, a), 0x0000000600000005ULL);
  fx_free(&f);
}

TEST_CASE("test_exclusive_pair_fails_when_the_memory_changed_and_faults_when_misaligned") {
  Fx f; fx_new(&f);
  const uint64_t a = kBase + 0x300;
  put(&f, kBase + 0, 0x887f0861);   // ldxp w1, w2, [x3]
  put(&f, kBase + 4, 0x88241865);   // stxp w4, w5, w6, [x3]
  put64(&f, a, 0x1111);
  f.st->x[3] = a; f.st->x[5] = 5; f.st->x[6] = 6;
  run_words(&f, 1);
  put64(&f, a, 0x2222);   // another observer changes the pair
  run_words(&f, 1);
  CHECK_EQ(f.st->x[4], 1);
  CHECK_EQ(mem64(&f, a), 0x2222);
  f.st->pc = kBase; f.st->x[3] = a + 4;   // a pair of words must be 8-byte aligned
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT); CHECK_EQ(f.ev.code, ARMU_FAULT_ALIGN);
  fx_free(&f);
}

TEST_CASE("test_dc_cvac_and_civac_fault_on_an_unmapped_address_like_cvau") {
  Fx f; fx_new(&f);
  put(&f, kBase + 0, 0xd50b7a21);   // dc cvac, x1
  put(&f, kBase + 4, 0xd50b7e21);   // dc civac, x1
  f.st->x[1] = kBase + 0x40;
  run_words(&f, 2);
  f.st->pc = kBase; f.st->x[1] = 0x7000000000ULL;
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  f.st->pc = kBase + 4;
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  fx_free(&f);
}

TEST_CASE("test_modified_immediate_forms") {
  Fx f; fx_new(&f);
  const uint32_t words[] = {
    0x4f008641,   // movi v1.8h, #0x12
    0x4f00c642,   // movi v2.4s, #0x12, msl #8
    0x4f004643,   // movi v3.4s, #0x12, lsl #16
    0x6f00a644,   // mvni v4.8h, #0x12, lsl #8
    0x2f00d645,   // mvni v5.2s, #0x12, msl #16
    0x6f000406,   // mvni v6.4s, #0
    0x4f00b647,   // orr v7.8h, #0x12, lsl #8
    0x2f007648,   // bic v8.2s, #0x12, lsl #24
    0x2f05e5e9,   // movi d9, #0xff00ff00ffffffff
    0x4f00e64a};  // movi v10.16b, #0x12
  for (unsigned i = 0; i < sizeof words / sizeof *words; i++) put(&f, kBase + 4 * i, words[i]);
  memset(f.st->v[5], 0x55, 16); memset(f.st->v[7], 0x01, 16); memset(f.st->v[8], 0xff, 16); memset(f.st->v[9], 0x55, 16);
  run_words(&f, 10);
  CHECK_EQ(vlo(&f, 1), 0x0012001200120012ULL); CHECK_EQ(vhi(&f, 1), 0x0012001200120012ULL);
  CHECK_EQ(vlo(&f, 2), 0x000012ff000012ffULL); CHECK_EQ(vhi(&f, 2), 0x000012ff000012ffULL);
  CHECK_EQ(vlo(&f, 3), 0x0012000000120000ULL); CHECK_EQ(vhi(&f, 3), 0x0012000000120000ULL);
  CHECK_EQ(vlo(&f, 4), 0xedffedffedffedffULL); CHECK_EQ(vhi(&f, 4), 0xedffedffedffedffULL);
  CHECK_EQ(vlo(&f, 5), 0xffed0000ffed0000ULL); CHECK_EQ(vhi(&f, 5), 0);
  CHECK_EQ(vlo(&f, 6), ~0ULL); CHECK_EQ(vhi(&f, 6), ~0ULL);
  CHECK_EQ(vlo(&f, 7), 0x1301130113011301ULL); CHECK_EQ(vhi(&f, 7), 0x1301130113011301ULL);
  CHECK_EQ(vlo(&f, 8), 0xedffffffedffffffULL); CHECK_EQ(vhi(&f, 8), 0);
  CHECK_EQ(vlo(&f, 9), 0xff00ff00ffffffffULL); CHECK_EQ(vhi(&f, 9), 0);
  CHECK_EQ(vlo(&f, 10), 0x1212121212121212ULL); CHECK_EQ(vhi(&f, 10), 0x1212121212121212ULL);
  fx_free(&f);
}

TEST_CASE("test_fmov_moves_the_upper_half_of_a_vector_register") {
  Fx f; fx_new(&f);
  put(&f, kBase + 0, 0x9eaf0041);   // fmov v1.d[1], x2
  put(&f, kBase + 4, 0x9eae0023);   // fmov x3, v1.d[1]
  f.st->x[2] = 0x0123456789abcdefULL;
  memset(f.st->v[1], 0x11, 16);
  run_words(&f, 2);
  CHECK_EQ(vlo(&f, 1), 0x1111111111111111ULL); CHECK_EQ(vhi(&f, 1), 0x0123456789abcdefULL); CHECK_EQ(f.st->x[3], 0x0123456789abcdefULL);
  fx_free(&f);
}

TEST_CASE("test_scalar_shifts_by_immediate_on_a_doubleword") {
  Fx f; fx_new(&f);
  const uint32_t words[] = {
    0x5f745443,   // shl d3, d2, #52
    0x5f7d0444,   // sshr d4, d2, #3
    0x7f400445,   // ushr d5, d2, #64
    0x5f7f1446,   // ssra d6, d2, #1
    0x7f401447,   // usra d7, d2, #64
    0x5f7b2448,   // srshr d8, d2, #5
    0x7f402449,   // urshr d9, d2, #64
    0x5f7e344a,   // srsra d10, d2, #2
    0x7f7d344b,   // ursra d11, d2, #3
    0x7f79444c,   // sri d12, d2, #7
    0x7f7f544d};  // sli d13, d2, #63
  for (unsigned i = 0; i < sizeof words / sizeof *words; i++) put(&f, kBase + 4 * i, words[i]);
  const uint64_t n = 0x8123456789abcdefULL;
  memcpy(f.st->v[2], &n, 8); memset(f.st->v[2] + 8, 0x77, 8);
  for (int r = 3; r <= 13; r++) memset(f.st->v[r], 0x11, 16);
  run_words(&f, 11);
  CHECK_EQ(vlo(&f, 3), n << 52);
  CHECK_EQ(vlo(&f, 4), (uint64_t) ((int64_t) n >> 3));
  CHECK_EQ(vlo(&f, 5), 0);
  CHECK_EQ(vlo(&f, 6), 0x1111111111111111ULL + (uint64_t) ((int64_t) n >> 1));
  CHECK_EQ(vlo(&f, 7), 0x1111111111111111ULL + 0);
  CHECK_EQ(vlo(&f, 8), (uint64_t) ((int64_t) n >> 5) + ((n >> 4) & 1));
  CHECK_EQ(vlo(&f, 9), 1);                     // rounding bit of a 64-bit shift is the top bit
  CHECK_EQ(vlo(&f, 10), 0x1111111111111111ULL + (uint64_t) ((int64_t) n >> 2) + ((n >> 1) & 1));
  CHECK_EQ(vlo(&f, 11), 0x1111111111111111ULL + (n >> 3) + ((n >> 2) & 1));
  CHECK_EQ(vlo(&f, 12), (0x1111111111111111ULL & ~(~0ULL >> 7)) | (n >> 7));
  CHECK_EQ(vlo(&f, 13), (0x1111111111111111ULL & ~(~0ULL << 63)) | (n << 63));
  for (int r = 3; r <= 13; r++) CHECK_EQ(vhi(&f, r), 0);
  fx_free(&f);
}

TEST_CASE("test_vector_and_scalar_shifts_by_immediate") {
  Fx f; fx_new(&f);
  static const struct { uint32_t word; uint64_t lo, hi; } c[] = {
    {0x6f3d0443, 0x0ff9b5711ee8a470ULL, 0x13175b9f003ff000ULL},   // ushr v3.4s, v2.4s, #3
    {0x4f1c0444, 0x07fcfab8ff740238ULL, 0xf98bfdcf001ff800ULL},   // sshr v4.8h, v2.8h, #4
    {0x4f3d2445, 0x0ff9b571fee8a470ULL, 0xf3175ba0003ff000ULL},   // srshr v5.4s, v2.4s, #3
    {0x4f791446, 0x1210ac6824ff9b58ULL, 0x104286cb0d151011ULL},   // ssra v6.2d, v2.2d, #7
    {0x6f0b5447, 0xf9695949b9291909ULL, 0xc1d1e1f109f90101ULL},   // sli v7.16b, v2.16b, #3
    {0x6f1b4448, 0x13fe155c17ba111cULL, 0x14c516e7100f1400ULL},   // sri v8.8h, v2.8h, #5
    {0x0f0c8449, 0x8bcf1f00fcb87438ULL, 0x0000000000000000ULL},   // shrn v9.8b, v2.8h, #4
    {0x0f188c4a, 0xbaddff80cdac4524ULL, 0x0000000000000000ULL},   // rshrn v10.4h, v2.4s, #8
    {0x0f14944b, 0x80001ff87fff8000ULL, 0x0000000000000000ULL},   // sqshrn v11.4h, v2.4s, #12
    {0x2f2c944c, 0xffffffffffffffffULL, 0x0000000000000000ULL},   // uqshrn v12.2s, v2.2d, #20
    {0x2f0e844d, 0x00007f00ff0000ffULL, 0x0000000000000000ULL},   // sqshrun v13.8b, v2.8h, #2
    {0x2f0ba44e, 0x07b8022801180408ULL, 0x03f8066805580448ULL},   // ushll v14.8h, v2.8b, #3
    {0x4f12a44f, 0x000007fcfffe0000ULL, 0xfffe62e8ffff73f8ULL},   // sshll2 v15.4s, v2.8h, #2
    {0x4f2c7450, 0x7fffffff80000000ULL, 0x800000007fffffffULL},   // sqshl v16.4s, v2.4s, #12
    {0x6f197451, 0xffffffffffffffffULL, 0xffffffffffffffffULL},   // uqshl v17.8h, v2.8h, #9
    {0x6f0b6452, 0xff00000000ffff00ULL, 0x0000000008000000ULL},   // sqshlu v18.16b, v2.16b, #3
    {0x5f0b7453, 0x0000000000000080ULL, 0x0000000000000000ULL},   // sqshl b19, b2, #3
    {0x7f0d9454, 0x00000000000000ffULL, 0x0000000000000000ULL},   // uqshrn b20, h2, #3
    {0x4f0c8455, 0x1111111111111111ULL, 0x8bcf1f00fcb87438ULL},   // shrn2 v21.16b, v2.8h, #4
  };
  const uint8_t src[16] = {0x81, 0x23, 0x45, 0xf7, 0x89, 0xab, 0xcd, 0x7f, 0x00, 0x80, 0xff, 0x01, 0xfe, 0xdc, 0xba, 0x98};
  for (unsigned i = 0; i < sizeof c / sizeof *c; i++) put(&f, kBase + 4 * i, c[i].word);
  memcpy(f.st->v[2], src, 16);
  for (int r = 3; r <= 21; r++) memset(f.st->v[r], r == 6 || r == 7 || r == 8 || r == 21 ? 0x11 : 0xee, 16);   // accumulating and inserting forms start from 0x11
  run_words(&f, sizeof c / sizeof *c);
  for (unsigned i = 0; i < sizeof c / sizeof *c; i++) { CHECK_EQ(vlo(&f, 3 + (int) i), c[i].lo); CHECK_EQ(vhi(&f, 3 + (int) i), c[i].hi); }
  fx_free(&f);
}

TEST_CASE("test_sqshlu_keeps_a_result_above_the_signed_range") {
  Fx f; fx_new(&f);
  put(&f, kBase + 0, 0x6f416441);   // sqshlu v1.2d, v2.2d, #1
  put(&f, kBase + 4, 0x7f426443);   // sqshlu d3, d2, #2
  const uint64_t two[2] = {0x6000000000000000ULL, 0xc000000000000000ULL};   // the second lane is negative: 0
  memcpy(f.st->v[2], two, 16);
  run_words(&f, 2);
  CHECK_EQ(vlo(&f, 1), 0xc000000000000000ULL); CHECK_EQ(vhi(&f, 1), 0);
  CHECK_EQ(vlo(&f, 3), ~0ULL);   // 0x6000000000000000 << 2 does not fit 64 bits: saturates
  fx_free(&f);
}

TEST_CASE("test_structure_loads_and_stores") {
  Fx f; fx_new(&f);
  const uint64_t a = kBase + 0x1000;
  const uint32_t words[] = {0x4c40a020, 0x4cdf0844, 0x0c848068, 0x0d4078aa, 0x0dffc4cd, 0x4d9f84ef, 0x4cc97d10, 0x0d60e151, 0x4daca175};
  for (unsigned i = 0; i < sizeof words / sizeof *words; i++) put(&f, kBase + 4 * i, words[i]);
  uint8_t pat[256]; for (int i = 0; i < 256; i++) pat[i] = (uint8_t) i;
  REQUIRE_EQ(armu_mem_write(f.e, a, pat, 256), ARMU_OK);
  f.st->x[1] = a; f.st->x[2] = a; f.st->x[3] = a + 0x100; f.st->x[4] = 0x20; f.st->x[5] = a; f.st->x[6] = a + 0x30; f.st->x[7] = a + 0x140; f.st->x[8] = a + 0x50; f.st->x[9] = 0x20;
  f.st->x[10] = a + 0x60; f.st->x[11] = a + 0x180; f.st->x[12] = 0x40;
  for (int r = 8; r <= 9; r++) for (int i = 0; i < 16; i++) f.st->v[r][i] = (uint8_t) ((r == 8 ? 0x80 : 0xa0) + i);
  for (int i = 0; i < 16; i++) f.st->v[15][i] = (uint8_t) (0x50 + i);
  for (int r = 10; r <= 12; r++) memset(f.st->v[r], 0xee, 16);
  for (int r = 21; r <= 24; r++) for (int i = 0; i < 16; i++) f.st->v[r][i] = (uint8_t) (0x10 * (r - 20) + i);
  run_words(&f, sizeof words / sizeof *words);
  CHECK_EQ(vlo(&f, 0), 0x0706050403020100ULL); CHECK_EQ(vhi(&f, 0), 0x0f0e0d0c0b0a0908ULL);
  CHECK_EQ(vlo(&f, 1), 0x1716151413121110ULL); CHECK_EQ(vhi(&f, 1), 0x1f1e1d1c1b1a1918ULL);
  CHECK_EQ(vlo(&f, 4), 0x1312111003020100ULL); CHECK_EQ(vhi(&f, 4), 0x3332313023222120ULL);
  CHECK_EQ(vlo(&f, 5), 0x1716151407060504ULL); CHECK_EQ(vhi(&f, 5), 0x3736353427262524ULL);
  CHECK_EQ(vlo(&f, 6), 0x1b1a19180b0a0908ULL); CHECK_EQ(vhi(&f, 6), 0x3b3a39382b2a2928ULL);
  CHECK_EQ(vlo(&f, 7), 0x1f1e1d1c0f0e0d0cULL); CHECK_EQ(vhi(&f, 7), 0x3f3e3d3c2f2e2d2cULL);
  CHECK_EQ(vlo(&f, 10), 0x0100eeeeeeeeeeeeULL); CHECK_EQ(vhi(&f, 10), 0xeeeeeeeeeeeeeeeeULL);
  CHECK_EQ(vlo(&f, 11), 0x0302eeeeeeeeeeeeULL); CHECK_EQ(vhi(&f, 11), 0xeeeeeeeeeeeeeeeeULL);
  CHECK_EQ(vlo(&f, 12), 0x0504eeeeeeeeeeeeULL); CHECK_EQ(vhi(&f, 12), 0xeeeeeeeeeeeeeeeeULL);
  CHECK_EQ(vlo(&f, 13), 0x3130313031303130ULL); CHECK_EQ(vhi(&f, 13), 0x0000000000000000ULL);
  CHECK_EQ(vlo(&f, 14), 0x3332333233323332ULL); CHECK_EQ(vhi(&f, 14), 0x0000000000000000ULL);
  CHECK_EQ(vlo(&f, 16), 0x5756555453525150ULL); CHECK_EQ(vhi(&f, 16), 0x5f5e5d5c5b5a5958ULL);
  CHECK_EQ(vlo(&f, 17), 0x6060606060606060ULL); CHECK_EQ(vhi(&f, 17), 0x0000000000000000ULL);
  CHECK_EQ(vlo(&f, 18), 0x6161616161616161ULL); CHECK_EQ(vhi(&f, 18), 0x0000000000000000ULL);
  CHECK_EQ(vlo(&f, 19), 0x6262626262626262ULL); CHECK_EQ(vhi(&f, 19), 0x0000000000000000ULL);
  CHECK_EQ(vlo(&f, 20), 0x6363636363636363ULL); CHECK_EQ(vhi(&f, 20), 0x0000000000000000ULL);
  uint8_t out[16];
  REQUIRE_EQ(armu_mem_read(f.e, a + 0x100, out, 16), ARMU_OK);
  CHECK_EQ(memcmp(out, "\x80\xa0\x81\xa1\x82\xa2\x83\xa3\x84\xa4\x85\xa5\x86\xa6\x87\xa7", 16), 0);
  REQUIRE_EQ(armu_mem_read(f.e, a + 0x140, out, 8), ARMU_OK);
  CHECK_EQ(memcmp(out, "\x58\x59\x5a\x5b\x5c\x5d\x5e\x5f", 8), 0);
  REQUIRE_EQ(armu_mem_read(f.e, a + 0x180, out, 16), ARMU_OK);
  CHECK_EQ(memcmp(out, "\x18\x19\x1a\x1b\x28\x29\x2a\x2b\x38\x39\x3a\x3b\x48\x49\x4a\x4b", 16), 0);
  CHECK_EQ(f.st->x[2], a + 64); CHECK_EQ(f.st->x[3], a + 0x120); CHECK_EQ(f.st->x[6], a + 0x34); CHECK_EQ(f.st->x[7], a + 0x148); CHECK_EQ(f.st->x[8], a + 0x70); CHECK_EQ(f.st->x[11], a + 0x1c0); CHECK_EQ(f.st->x[1], a);
  fx_free(&f);
}

TEST_CASE("test_integer_three_same_instructions") {
  Fx f; fx_new(&f);
  static const struct { uint32_t word; uint64_t lo, hi; } c[] = {
    {0x0e220423, 0xffa7d6c3ff240900ULL, 0x0000000000000000ULL},   // v3
    {0x4e220c24, 0xff80ad86ff481300ULL, 0x80cad00a007e8001ULL},   // v4
    {0x6e622c25, 0x0000a88cef420000ULL, 0x0000000000000000ULL},   // v5
    {0x4ea23426, 0xffffffff00000000ULL, 0x00000000ffffffffULL},   // v6
    {0x6ea24427, 0x0ff9b57100000000ULL, 0xadcfe00003ff0000ULL},   // v7
    {0x4e625428, 0x0000f571ba280000ULL, 0x0000e00000000000ULL},   // v8
    {0x4e224c29, 0x00ff80f1807f0080ULL, 0xff80ff800080ff00ULL},   // v9
    {0x4ea2642a, 0x7fcdab890803f07fULL, 0xe010f40c01ff8000ULL},   // v10
    {0x6e62742b, 0x00b4a88cef42ccfeULL, 0x4756170efd800001ULL},   // v11
    {0x6ea2942c, 0x376e78ac21f88412ULL, 0xbdcc9d29cf119111ULL},   // v12
    {0x6e229c2d, 0x804d5695b8cf10ffULL, 0x00a03008ffd50000ULL},   // v13
    {0x4ea2a42e, 0x01ff80007fcdab89ULL, 0xff7f80010803f07fULL},   // v14
    {0x6e62b42f, 0x80b4fe07ff74fbb3ULL, 0x19c50345fffe7fffULL},   // v15
    {0x4ee2bc30, 0x18888887f944a381ULL, 0x6091f70a07837080ULL},   // v16
    {0x5ee28431, 0x004eae86ff491400ULL, 0x0000000000000000ULL},   // v17
    {0x5e220c32, 0x0000000000000000ULL, 0x0000000000000000ULL},   // v18
    {0x7ee28c33, 0x0000000000000000ULL, 0x0000000000000000ULL},   // v19
    {0x6e221434, 0x80a757c380248a80ULL, 0xbc65e88580bf8001ULL},   // v20
    {0x2ea25c35, 0x0ff9b571ffffffffULL, 0x0000000000000000ULL},   // v21
  };
  const uint8_t a[16] = {0x81, 0x23, 0x45, 0xf7, 0x89, 0xab, 0xcd, 0x7f, 0x00, 0x80, 0xff, 0x01, 0xfe, 0xdc, 0xba, 0x98}, b[16] = {0x7f, 0xf0, 0x03, 0x08, 0xfd, 0x02, 0x81, 0x80, 0x01, 0x80, 0x7f, 0xff, 0x0c, 0xf4, 0x10, 0xe0};
  for (unsigned i = 0; i < sizeof c / sizeof *c; i++) put(&f, kBase + 4 * i, c[i].word);
  memcpy(f.st->v[1], a, 16); memcpy(f.st->v[2], b, 16);
  for (int r = 3; r <= 21; r++) memset(f.st->v[r], 0x11, 16);   // MLS accumulates into the destination
  run_words(&f, sizeof c / sizeof *c);
  for (unsigned i = 0; i < sizeof c / sizeof *c; i++) { CHECK_EQ(vlo(&f, 3 + (int) i), c[i].lo); CHECK_EQ(vhi(&f, 3 + (int) i), c[i].hi); }
  fx_free(&f);
}

TEST_CASE("test_integer_two_register_permute_across_and_table_instructions") {
  Fx f; fx_new(&f);
  static const struct { uint32_t word; int reg; uint64_t lo, hi; } c[] = {
    {0x4e600823, 3, 0x2381f745ab897fcdULL, 0x800001ffdcfe98baULL},
    {0x6e200824, 4, 0x89abcd7f812345f7ULL, 0xfedcba980080ff01ULL},
    {0x0e201825, 5, 0xcd7f89ab45f78123ULL, 0x0000000000000000ULL},
    {0x4e602826, 6, 0x00002b5600001ac6ULL, 0xffff75b8ffff81ffULL},
    {0x6e206827, 7, 0x125d1245124d11b5ULL, 0x126312eb12111191ULL},
    {0x4ea03828, 8, 0x7fffffff7fffffffULL, 0x7fffffff13109111ULL},
    {0x6ea04829, 9, 0x0000000100000000ULL, 0x0000000000000007ULL},
    {0x4e60482a, 10, 0x0000000000030001ULL, 0x0000000100060000ULL},
    {0x4e20582b, 11, 0x0705050307030302ULL, 0x0305050701080100ULL},
    {0x6e20582c, 12, 0x8032547608badc7eULL, 0x67452301fe007fffULL},
    {0x2e60582d, 13, 0xfeb3d591efa2c481ULL, 0x0000000000000000ULL},
    {0x4e60782e, 14, 0x7fcd547708bb2381ULL, 0x6746230201ff7fffULL},
    {0x4ea0882f, 15, 0xffffffff00000000ULL, 0x00000000ffffffffULL},
    {0x6e209830, 16, 0x00ffffffff0000ffULL, 0xffffffff00ffffffULL},
    {0x4ee0b831, 17, 0x7fcdab89f7452381ULL, 0x67452301fe008000ULL},
    {0x6e60b832, 18, 0x8033547708bbdc7fULL, 0x67462302fe018000ULL},
    {0x0e212833, 19, 0xbafeff00cd894581ULL, 0x0000000000000000ULL},
    {0x4e612834, 20, 0x1111111111111111ULL, 0xdcfe8000ab892381ULL},
    {0x2e212835, 21, 0x0000ff00ff0000ffULL, 0x0000000000000000ULL},
    {0x2e614836, 22, 0xffffffffffffffffULL, 0x0000000000000000ULL},
    {0x2e613837, 23, 0xf745000023810000ULL, 0x7fcd0000ab890000ULL},
    {0x4e821838, 24, 0x01ff8000f7452381ULL, 0xff7f80010803f07fULL},
    {0x4e427839, 25, 0xff7f01ff80018000ULL, 0xe01098baf40cdcfeULL},
    {0x4e02283a, 26, 0x81cdfd8903457f81ULL, 0x10ba0cfe7fff0100ULL},
    {0x4e71b83b, 27, 0x0000000000003dd3ULL, 0x0000000000000000ULL},
    {0x6e70383c, 28, 0x0000000000043dd3ULL, 0x0000000000000000ULL},
    {0x4e30a83d, 29, 0x000000000000007fULL, 0x0000000000000000ULL},
    {0x4e1f203e, 30, 0x007f9800e0f0ab81ULL, 0x80030010812345f7ULL},
  };
  const uint8_t a[16] = {0x81, 0x23, 0x45, 0xf7, 0x89, 0xab, 0xcd, 0x7f, 0x00, 0x80, 0xff, 0x01, 0xfe, 0xdc, 0xba, 0x98}, b[16] = {0x7f, 0xf0, 0x03, 0x08, 0xfd, 0x02, 0x81, 0x80, 0x01, 0x80, 0x7f, 0xff, 0x0c, 0xf4, 0x10, 0xe0}, idx[16] = {0x00, 0x05, 0x11, 0x1f, 0x20, 0x0f, 0x10, 0xc8, 0x03, 0x02, 0x01, 0x00, 0x1e, 0x28, 0x12, 0x09};
  for (unsigned i = 0; i < sizeof c / sizeof *c; i++) put(&f, kBase + 4 * i, c[i].word);
  memcpy(f.st->v[1], a, 16); memcpy(f.st->v[2], b, 16); memcpy(f.st->v[31], idx, 16);
  for (int r = 3; r <= 30; r++) memset(f.st->v[r], 0x11, 16);   // the accumulating, inserting and upper-half forms start from 0x11
  run_words(&f, sizeof c / sizeof *c);
  for (unsigned i = 0; i < sizeof c / sizeof *c; i++) { CHECK_EQ(vlo(&f, c[i].reg), c[i].lo); CHECK_EQ(vhi(&f, c[i].reg), c[i].hi); }
  fx_free(&f);
}

TEST_CASE("test_three_different_and_scalar_misc_instructions") {
  Fx f; fx_new(&f);
  static const struct { uint32_t word; int reg; uint64_t lo, hi; } c[] = {
    {0x0e220023, 3, 0xffff004800130000ULL, 0xffffff4effadff86ULL},
    {0x6e621084, 4, 0x1112109011119112ULL, 0x1111f1211112051dULL},
    {0x0e224025, 5, 0x78d1010000aeff14ULL, 0x0000000000000000ULL},
    {0x0e625026, 6, 0x111121cf11114413ULL, 0x1112105d11116885ULL},
    {0x6ea2c027, 7, 0x01fe7f4041ff8000ULL, 0x85ad9ea5534473e8ULL},
    {0x0e62d028, 8, 0xff741b9efbb319feULL, 0x80b3cc9afe0730caULL},
    {0x0e22e029, 9, 0x07b800cf1f103fffULL, 0x3f80664d01567995ULL},
    {0x5ee0b82a, 10, 0x7fcdab89f7452381ULL, 0x0000000000000000ULL},
    {0x5e21482b, 11, 0x000000000000007fULL, 0x0000000000000000ULL},
    {0x5e20382c, 12, 0x000000000000007fULL, 0x0000000000000000ULL},
  };
  const uint8_t a[16] = {0x81, 0x23, 0x45, 0xf7, 0x89, 0xab, 0xcd, 0x7f, 0x00, 0x80, 0xff, 0x01, 0xfe, 0xdc, 0xba, 0x98}, b[16] = {0x7f, 0xf0, 0x03, 0x08, 0xfd, 0x02, 0x81, 0x80, 0x01, 0x80, 0x7f, 0xff, 0x0c, 0xf4, 0x10, 0xe0};
  for (unsigned i = 0; i < sizeof c / sizeof *c; i++) put(&f, kBase + 4 * i, c[i].word);
  memcpy(f.st->v[1], a, 16); memcpy(f.st->v[2], b, 16);
  for (int r = 3; r <= 12; r++) memset(f.st->v[r], 0x11, 16);
  run_words(&f, sizeof c / sizeof *c);
  for (unsigned i = 0; i < sizeof c / sizeof *c; i++) { CHECK_EQ(vlo(&f, c[i].reg), c[i].lo); CHECK_EQ(vhi(&f, c[i].reg), c[i].hi); }
  fx_free(&f);
}

TEST_CASE("test_by_element_smov_and_scalar_pair_instructions") {
  Fx f; fx_new(&f);
  static const struct { uint32_t word; int reg; uint64_t lo, hi; } c[] = {
    {0x4fa28823, 3, 0x9db29e6c95249e0cULL, 0x534473e89dfa0000ULL},
    {0x6f720824, 4, 0x6de1a9a1e5612921ULL, 0x5cb120f151011111ULL},
    {0x2f524025, 5, 0x29aac67603429e8eULL, 0x0000000000000000ULL},
    {0x4f62c026, 6, 0x02fbfe07ffcb00d4ULL, 0xfd96ff2e000bfd03ULL},
    {0x4fa2d027, 7, 0x80b324ba08b20ff9ULL, 0x66dd0cecfe02838bULL},
    {0x0f72a028, 8, 0x045919c5ee516401ULL, 0xc059e64d2a10f009ULL},
    {0x6f82a829, 9, 0x01fe7f4041ff8000ULL, 0x986e3332ab3bdcfeULL},
    {0x0f42282a, 10, 0x156e8856ff50b492ULL, 0xd12b10de3b4c3c9aULL},
    {0x6f82602b, 11, 0x11010d320b509111ULL, 0x0c48e07d96354f0fULL},
    {0x0f52b82c, 12, 0x0008cc76ffdc37feULL, 0xff7f336600551feeULL},
    {0x4fa2382d, 13, 0x109174d04d051111ULL, 0x2ad4ac47b799f8e1ULL},
    {0x0fa2702e, 14, 0x085f011875d8e017ULL, 0x7fffffffffffffffULL},
    {0x0e072c2f, -1, 0, 0},
    {0x4e162c30, -1, 0, 0},
    {0x4e142c31, -1, 0, 0},
    {0x0e1e2c32, -1, 0, 0},
    {0x5ef1b833, 19, 0x18888887f944a381ULL, 0x0000000000000000ULL},
    {0x5f72c034, 20, 0x000000000000dca2ULL, 0x0000000000000000ULL},
  };
  const uint8_t a[16] = {0x81, 0x23, 0x45, 0xf7, 0x89, 0xab, 0xcd, 0x7f, 0x00, 0x80, 0xff, 0x01, 0xfe, 0xdc, 0xba, 0x98}, b[16] = {0x7f, 0xf0, 0x03, 0x08, 0xfd, 0x02, 0x81, 0x80, 0x01, 0x80, 0x7f, 0xff, 0x0c, 0xf4, 0x10, 0xe0};
  for (unsigned i = 0; i < sizeof c / sizeof *c; i++) put(&f, kBase + 4 * i, c[i].word);
  memcpy(f.st->v[1], a, 16); memcpy(f.st->v[2], b, 16);
  for (int r = 3; r <= 20; r++) memset(f.st->v[r], 0x11, 16);
  run_words(&f, sizeof c / sizeof *c);
  for (unsigned i = 0; i < sizeof c / sizeof *c; i++) if (c[i].reg >= 0) { CHECK_EQ(vlo(&f, c[i].reg), c[i].lo); CHECK_EQ(vhi(&f, c[i].reg), c[i].hi); }
  CHECK_EQ(f.st->x[15], 0xfffffff7); CHECK_EQ(f.st->x[16], 0x1ffULL); CHECK_EQ(f.st->x[17], 0x1ff8000ULL); CHECK_EQ(f.st->x[18], 0xffff98ba);   // smov w, b[3]; x, h[5]; x, s[2]; w, h[7]
  fx_free(&f);
}

// Host memory that is not aligned where the guest address is: plain accesses work, and an exclusive or atomic access, which is a host atomic
// operation, stops with ARMU_FAULT_ALIGN instead of running a host atomic on a misaligned address.
TEST_CASE("test_atomic_on_misaligned_host_memory_is_an_alignment_fault") {
  Fx f; fx_new(&f);
  const uint64_t page = 0x20000000;
  char *host = (char *) aligned_alloc(4096, 2 * 4096);
  memset(host, 0, 2 * 4096);
  REQUIRE_EQ(armu_mem_map(f.e, page, 4096, ARMU_PROT_R | ARMU_PROT_W, host + 1), ARMU_OK);
  put64(&f, page + 8, 0x1122334455667788);
  put(&f, kBase, 0xf9400020);      // ldr x0, [x1]
  put(&f, kBase + 4, 0xc85f7c22);  // ldxr x2, [x1]
  f.st->x[1] = page + 8;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.st->x[0], 0x1122334455667788);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_ALIGN);
  CHECK_EQ(f.ev.addr, page + 8);
  CHECK_EQ(f.st->pc, kBase + 4);
  put(&f, kBase + 4, 0x085f7c22);  // ldxrb w2, [x1]: one byte is aligned anywhere
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
  CHECK_EQ(f.st->x[2], 0x88);
  REQUIRE_EQ(armu_mem_unmap(f.e, page, 4096), ARMU_OK);
  free(host);
  fx_free(&f);
}

// ---- what a cpu keeps from one run to the next ----

// A change of the address space is visible when the call returns (mem.h), also to a cpu that reached the page in an earlier run and
// remembers it for the next one: the page then has other memory, another protection, or none.
TEST_CASE("test_a_change_between_two_runs_is_seen_by_the_page_the_first_run_reached") {
  Fx f; fx_new(&f);
  uint64_t *one = (uint64_t *) aligned_alloc(4096, 4096), *two = (uint64_t *) aligned_alloc(4096, 4096);
  memset(one, 0, 4096); memset(two, 0, 4096);
  one[1] = 0x1111; two[1] = 0x2222;
  REQUIRE_EQ(armu_mem_map(f.e, kPg, 4096, kRW, one), ARMU_OK);
  put(&f, kBase, 0xf9400020);      // ldr x0, [x1]
  put(&f, kBase + 4, 0xf9000422);  // str x2, [x1, #8]
  put(&f, kBase + 8, 0xd4000001);  // svc #0
  f.st->x[1] = kPg + 8; f.st->x[2] = 0x77;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_SYSCALL);
  CHECK_EQ(f.st->x[0], 0x1111);
  CHECK_EQ(one[2], 0x77);
  // nothing changed: the same memory, also for what the host wrote into it
  one[1] = 0x1112; f.st->pc = kBase; f.st->x[2] = 0x78;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.st->x[0], 0x1112);
  CHECK_EQ(one[2], 0x78);
  // a map of another page adds: the page keeps its memory
  REQUIRE_EQ(armu_mem_map(f.e, kPg + 4096, 4096, kRW, NULL), ARMU_OK);
  f.st->pc = kBase; f.st->x[2] = 0x79;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.st->x[0], 0x1112);
  CHECK_EQ(one[2], 0x79);
  // a map over the page: other memory, and the first is the caller's again
  REQUIRE_EQ(armu_mem_map(f.e, kPg, 4096, kRW, two), ARMU_OK);
  memset(one, 0xee, 4096);
  f.st->pc = kBase; f.st->x[2] = 0x7a;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_SYSCALL);
  CHECK_EQ(f.st->x[0], 0x2222);
  CHECK_EQ(two[2], 0x7a);
  CHECK_EQ(one[2], 0xeeeeeeeeeeeeeeeeULL);
  // a protect that takes the write away: the load works and the store faults
  REQUIRE_EQ(armu_mem_protect(f.e, kPg, 4096, ARMU_PROT_R), ARMU_OK);
  f.st->pc = kBase; f.st->x[0] = 0; f.st->x[2] = 0x7b;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.st->x[0], 0x2222);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_WRITE | ARMU_FAULT_PROT);
  CHECK_EQ(f.ev.addr, kPg + 16);
  CHECK_EQ(two[2], 0x7a);
  // an unmap: the load faults
  REQUIRE_EQ(armu_mem_unmap(f.e, kPg, 4096), ARMU_OK);
  f.st->pc = kBase;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_READ);
  CHECK_EQ(f.ev.addr, kPg + 8);
  free(one); free(two);
  fx_free(&f);
}

// The hook is told of every access to the page map of a run with ARMU_RUN_MEM_HOOK, also to a page that a run without the flag reached before.
TEST_CASE("test_the_hook_is_told_of_a_page_that_an_earlier_run_reached") {
  Fx f; fx_new(&f);
  Seen w; memset(&w, 0, sizeof w); w.e = f.e;
  REQUIRE_EQ(armu_mem_map(f.e, kPg, 4096, kRW, NULL), ARMU_OK);
  REQUIRE_EQ(armu_mem_set_hook(f.e, hook_cb, &w), ARMU_OK);
  put(&f, kBase, 0xf9400020);      // ldr x0, [x1]
  put(&f, kBase + 4, 0xf9000422);  // str x2, [x1, #8]
  put(&f, kBase + 8, 0xd4000001);  // svc #0
  f.st->x[1] = kPg; f.st->x[2] = 5;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_SYSCALL);
  CHECK_EQ(w.calls, 0);
  f.st->pc = kBase;
  CHECK_EQ(armu_cpu_run(f.c, 0, ARMU_RUN_MEM_HOOK, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_SYSCALL);
  CHECK_EQ(w.calls, 2);
  CHECK_EQ(w.kind[0], ARMU_MEM_HOOK_READ);
  CHECK_EQ(w.addr[1], kPg + 8);
  f.st->pc = kBase;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(w.calls, 2);
  f.st->pc = kBase;
  CHECK_EQ(armu_cpu_run(f.c, 0, ARMU_RUN_MEM_HOOK, &f.ev), ARMU_OK);
  CHECK_EQ(w.calls, 4);
  fx_free(&f);
}

// ---- armu_mem_region_set_exec: executable ranges of a direct region made without ARMU_PROT_X ----

// The fixture with a region that is readable and writable only.
static void fx_new_data(Fx *f) {
  armu_config cfg = ARMU_CONFIG_INIT; cfg.code_chunk_insns = g_code_chunk;
  REQUIRE_EQ(armu_engine_new(&cfg, &f->e), ARMU_OK);
  f->mem = aligned_alloc(4096, 2 * kSize);
  memset(f->mem, 0, 2 * kSize);
  REQUIRE_EQ(armu_mem_map_direct(f->e, kBase, kSize, f->mem, kRW), ARMU_OK);
  REQUIRE_EQ(armu_engine_set_hostcall_region(f->e, kHost, kHostSize), ARMU_OK);
  REQUIRE_EQ(armu_cpu_new(f->e, &f->c), ARMU_OK);
  f->st = armu_cpu_state_ptr(f->c);
  f->st->pc = kBase;
}

// One run from pc must be the fault of a fetch from memory that is not executable.
static void check_not_executable(Fx *f, uint64_t pc, uint32_t flags) {
  char text[64];
  f->st->pc = pc;
  CHECK_EQ(armu_cpu_run(f->c, 0, flags, &f->ev), ARMU_OK);
  CHECK_EQ(f->ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f->ev.code, ARMU_FAULT_FETCH | ARMU_FAULT_PROT);
  CHECK_EQ(f->ev.addr, pc);
  CHECK_EQ(f->ev.size, 4);
  CHECK_EQ(f->st->pc, pc);
  armu_event_text(f->c, text, sizeof text);
  CHECK_EQ(std::string(text), "instruction fetch from a non-executable region");
}

// add x0, x0, #1 ; svc #0 at pc must run.
static void check_executable(Fx *f, uint64_t pc, uint32_t flags) {
  put(f, pc, 0x91000400);
  put(f, pc + 4, 0xd4000001);
  f->st->pc = pc;
  f->st->x[0] = 41;
  CHECK_EQ(armu_cpu_run(f->c, 0, flags, &f->ev), ARMU_OK);
  CHECK_EQ(f->ev.kind, ARMU_EV_SYSCALL);
  CHECK_EQ(f->st->x[0], 42);
}

TEST_CASE("test_region_set_exec_makes_only_its_ranges_executable") {
  Fx f; fx_new_data(&f);
  put(&f, kBase, 0x91000400);
  check_not_executable(&f, kBase, 0);
  CHECK_EQ(f.ev.insn, 0x91000400);   // the word is readable, as on a page of the page map without X
  check_not_executable(&f, kBase, ARMU_RUN_EXACT);
  REQUIRE_EQ(armu_mem_region_set_exec(f.e, kBase + kP, 2 * kP, 1), ARMU_OK);
  check_executable(&f, kBase + kP, 0);
  check_executable(&f, kBase + 2 * kP, ARMU_RUN_EXACT);
  check_not_executable(&f, kBase, 0);
  check_not_executable(&f, kBase + 3 * kP, 0);
  check_not_executable(&f, kBase + kSize - 4, ARMU_RUN_EXACT);
  // data accesses keep the protection of the region, inside the ranges and outside
  put(&f, kBase + kP, 0xf9000022);      // str x2, [x1]
  put(&f, kBase + kP + 4, 0xf9400023);  // ldr x3, [x1]
  f.st->pc = kBase + kP; f.st->x[1] = kBase + 2 * kP + 64; f.st->x[2] = 0x1234;
  run_words(&f, 2);
  CHECK_EQ(f.st->x[3], 0x1234);
  f.st->pc = kBase + kP; f.st->x[1] = kBase + 64; f.st->x[2] = 0x5678;
  run_words(&f, 2);
  CHECK_EQ(f.st->x[3], 0x5678);
  fx_free(&f);
}

TEST_CASE("test_straight_line_code_faults_where_it_leaves_an_executable_range") {
  Fx f; fx_new_data(&f);
  REQUIRE_EQ(armu_mem_region_set_exec(f.e, kBase, kP, 1), ARMU_OK);
  add_one_page(&f, kBase);
  add_one_page(&f, kBase + kP);
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_FETCH | ARMU_FAULT_PROT);
  CHECK_EQ(f.ev.addr, kBase + kP);
  CHECK_EQ(f.st->pc, kBase + kP);
  CHECK_EQ(f.st->x[0], 1024);
  put(&f, kBase, 0x14000400);  // b kBase + 4096
  f.st->pc = kBase;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.code, ARMU_FAULT_FETCH | ARMU_FAULT_PROT);
  CHECK_EQ(f.st->pc, kBase + kP);
  fx_free(&f);
}

TEST_CASE("test_region_set_exec_checks_its_arguments") {
  Fx f; fx_new_data(&f);
  CHECK_EQ(armu_mem_region_set_exec(NULL, kBase, kP, 1), ARMU_ERR_ARG);
  CHECK_EQ(armu_mem_region_set_exec(f.e, kBase + 4, kP, 1), ARMU_ERR_ARG);
  CHECK_EQ(armu_mem_region_set_exec(f.e, kBase, kP + 4, 1), ARMU_ERR_ARG);
  CHECK_EQ(armu_mem_region_set_exec(f.e, kBase, 0, 1), ARMU_ERR_ARG);
  CHECK_EQ(armu_mem_region_set_exec(f.e, kBase, kP, 2), ARMU_ERR_ARG);
  CHECK_EQ(armu_mem_region_set_exec(f.e, kBase - kP, kP, 1), ARMU_ERR_UNMAPPED);
  CHECK_EQ(armu_mem_region_set_exec(f.e, kBase - kP, 2 * kP, 1), ARMU_ERR_UNMAPPED);
  CHECK_EQ(armu_mem_region_set_exec(f.e, kBase + kSize - kP, 2 * kP, 1), ARMU_ERR_UNMAPPED);
  CHECK_EQ(armu_mem_region_set_exec(f.e, kBase + kSize, kP, 0), ARMU_ERR_UNMAPPED);
  CHECK_EQ(armu_mem_region_set_exec(f.e, kBase, 0 - kP, 1), ARMU_ERR_UNMAPPED);          // wraps past 2^64
  CHECK_EQ(armu_mem_region_set_exec(f.e, 0 - kP, kP, 1), ARMU_ERR_UNMAPPED);
  check_not_executable(&f, kBase, 0);                                           // nothing changed
  CHECK_EQ(armu_mem_region_set_exec(f.e, kBase, kSize, 1), ARMU_OK);                  // the whole region
  CHECK_EQ(armu_mem_region_set_exec(f.e, kBase, kSize, 1), ARMU_OK);                  // again: no change
  CHECK_EQ(armu_mem_region_set_exec(f.e, kBase, kSize, 0), ARMU_OK);
  CHECK_EQ(armu_mem_region_set_exec(f.e, kBase, kSize, 0), ARMU_OK);
  check_not_executable(&f, kBase, 0);
  fx_free(&f);
  // a region made with X is executable as a whole, and an engine without a region has nothing to make executable
  Fx g; fx_new(&g);
  CHECK_EQ(armu_mem_region_set_exec(g.e, kBase, kP, 0), ARMU_ERR_ARG);
  CHECK_EQ(armu_mem_region_set_exec(g.e, kBase, kP, 1), ARMU_ERR_ARG);
  check_executable(&g, kBase, 0);
  fx_free(&g);
  armu_config cfg = ARMU_CONFIG_INIT; cfg.code_chunk_insns = g_code_chunk;
  armu_engine *e;
  REQUIRE_EQ(armu_engine_new(&cfg, &e), ARMU_OK);
  CHECK_EQ(armu_mem_region_set_exec(e, kBase, kP, 1), ARMU_ERR_ARG);
  armu_engine_free(e);
}

TEST_CASE("test_region_set_exec_off_drops_the_decoded_code") {
  Fx f; fx_new_data(&f);
  REQUIRE_EQ(armu_mem_region_set_exec(f.e, kBase, 2 * kP, 1), ARMU_OK);
  check_executable(&f, kBase, 0);        // decoded
  check_executable(&f, kBase + kP, 0);
  REQUIRE_EQ(armu_mem_region_set_exec(f.e, kBase, kP, 0), ARMU_OK);
  check_not_executable(&f, kBase, 0);    // the decoded page is not found again
  check_not_executable(&f, kBase + 4, ARMU_RUN_EXACT);
  f.st->pc = kBase + kP; f.st->x[0] = 0;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);   // the rest of the range stays
  CHECK_EQ(f.ev.kind, ARMU_EV_SYSCALL);
  // The host changes the word through its own pointer and does not invalidate: the page is decoded again when it is executable again.
  const uint32_t add7 = 0x91001c00;      // add x0, x0, #7
  memcpy(f.mem, &add7, 4);
  REQUIRE_EQ(armu_mem_region_set_exec(f.e, kBase, kP, 1), ARMU_OK);
  f.st->pc = kBase; f.st->x[0] = 0;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_SYSCALL);
  CHECK_EQ(f.st->x[0], 7);
  fx_free(&f);
}

TEST_CASE("test_region_set_exec_ranges_join_split_and_have_no_small_limit") {
  const uint64_t pages = 1024;
  armu_config cfg = ARMU_CONFIG_INIT; cfg.code_chunk_insns = g_code_chunk;
  Fx f;
  REQUIRE_EQ(armu_engine_new(&cfg, &f.e), ARMU_OK);
  f.mem = aligned_alloc(4096, pages * kP);
  memset(f.mem, 0, pages * kP);
  REQUIRE_EQ(armu_mem_map_direct(f.e, kBase, pages * kP, f.mem, kRW), ARMU_OK);
  REQUIRE_EQ(armu_cpu_new(f.e, &f.c), ARMU_OK);
  f.st = armu_cpu_state_ptr(f.c);
  // one range, a hole cut into it, the hole closed from both sides
  REQUIRE_EQ(armu_mem_region_set_exec(f.e, kBase, 8 * kP, 1), ARMU_OK);
  REQUIRE_EQ(armu_mem_region_set_exec(f.e, kBase + 2 * kP, 3 * kP, 0), ARMU_OK);
  check_executable(&f, kBase + kP, 0);
  check_not_executable(&f, kBase + 2 * kP, 0);
  check_not_executable(&f, kBase + 4 * kP, 0);
  check_executable(&f, kBase + 5 * kP, 0);
  REQUIRE_EQ(armu_mem_region_set_exec(f.e, kBase + kP, 2 * kP, 1), ARMU_OK);   // overlaps the range before the hole
  REQUIRE_EQ(armu_mem_region_set_exec(f.e, kBase + 4 * kP, 2 * kP, 1), ARMU_OK);   // and the one after it
  check_executable(&f, kBase + 2 * kP, 0);
  check_not_executable(&f, kBase + 3 * kP, 0);
  check_executable(&f, kBase + 4 * kP, 0);
  REQUIRE_EQ(armu_mem_region_set_exec(f.e, kBase, pages * kP, 0), ARMU_OK);
  // 512 separate ranges: every other page
  int32_t rc = ARMU_OK;
  for (uint64_t k = 0; k < pages; k += 2) rc |= armu_mem_region_set_exec(f.e, kBase + k * kP, kP, 1);
  CHECK_EQ(rc, ARMU_OK);
  check_executable(&f, kBase, 0);
  check_not_executable(&f, kBase + kP, 0);
  check_executable(&f, kBase + 510 * kP, 0);
  check_not_executable(&f, kBase + 511 * kP, 0);
  check_executable(&f, kBase + 1022 * kP, 0);
  check_not_executable(&f, kBase + 1023 * kP, 0);
  REQUIRE_EQ(armu_mem_region_set_exec(f.e, kBase + 509 * kP, 3 * kP, 0), ARMU_OK);   // takes one range away and leaves its neighbours
  check_executable(&f, kBase + 508 * kP, 0);
  check_not_executable(&f, kBase + 510 * kP, 0);
  check_executable(&f, kBase + 512 * kP, 0);
  fx_free(&f);
}

TEST_CASE("test_region_set_exec_off_waits_until_no_cpu_runs_in_the_range" * doctest::skip(kNoHostThreads)) {
  Fx f; fx_new_data(&f);
  REQUIRE_EQ(armu_mem_region_set_exec(f.e, kBase, kP, 1), ARMU_OK);
  put(&f, kBase, 0x91000400);       // add x0, x0, #1
  put(&f, kBase + 4, 0xf9000020);   // str x0, [x1]
  put(&f, kBase + 8, 0x17fffffe);   // b kBase
  f.st->x[1] = kBase + 8 * kP;
  const std::atomic<uint64_t> *count = (const std::atomic<uint64_t> *) ((char *) f.mem + 8 * kP);
  int32_t rc = -99;
  uint64_t at_return = 0, later = 1;
  int32_t run_rc;
  std::thread t([&] { run_rc = armu_cpu_run(f.c, 1ULL << 40, 0, &f.ev); });
  wait_while([&] { return count->load() == 0; });
  rc = armu_mem_region_set_exec(f.e, kBase, kP, 0);
  at_return = count->load();
  t.join();
  later = count->load();
  CHECK_EQ(rc, ARMU_OK);
  CHECK_EQ(run_rc, ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_FETCH | ARMU_FAULT_PROT);
  CHECK_EQ(f.ev.addr, kBase);       // the fetch after the taken branch
  CHECK_EQ(later, at_return);
  CHECK_EQ(at_return > 0, 1);
  CHECK_EQ(f.st->x[0], at_return);
  fx_free(&f);
}

TEST_CASE("test_region_set_exec_on_reaches_a_running_cpu" * doctest::skip(kNoHostThreads)) {
  Fx f; fx_new_data(&f);
  REQUIRE_EQ(armu_mem_region_set_exec(f.e, kBase, kP, 1), ARMU_OK);
  put(&f, kBase, 0xf9400022);            // ldr x2, [x1]
  put(&f, kBase + 4, 0xb4ffffe2);        // cbz x2, kBase: wait for the host's flag
  put(&f, kBase + 8, 0x140003fe);        // b kBase + kP: a fetch from the range added below
  put(&f, kBase + kP, 0xd4000001);       // svc #0
  std::atomic<uint64_t> *flag = (std::atomic<uint64_t> *) ((char *) f.mem + 8 * kP);
  flag->store(0);
  armu_cpu *other;
  REQUIRE_EQ(armu_cpu_new(f.e, &other), ARMU_OK);
  armu_cpu_state *os = armu_cpu_state_ptr(other);
  os->pc = kBase;
  os->x[1] = kBase + 8 * kP;
  armu_event oev;
  signal_run_start(f.e, os, kBase + 8 * kP + 8);
  auto *started = (uint64_t *) ((char *) f.mem + 8 * kP) + 1;
  std::thread t([&] { armu_cpu_run(other, 0, 0, &oev); });
  wait_while([&] { return __atomic_load_n(started, __ATOMIC_ACQUIRE) == 0; });
  CHECK_EQ(armu_mem_region_set_exec(f.e, kBase + kP, kP, 1), ARMU_OK);
  flag->store(1);                        // the running cpu now leaves the page for the new range
  t.join();
  CHECK_EQ(oev.kind, ARMU_EV_SYSCALL);
  armu_cpu_free(other);
  fx_free(&f);
}

TEST_CASE("test_growing_the_direct_region_keeps_the_executable_ranges") {
  Fx f; fx_new_data(&f);
  REQUIRE_EQ(armu_mem_region_set_exec(f.e, kBase + kSize - kP, kP, 1), ARMU_OK);
  check_executable(&f, kBase + kSize - kP, 0);
  CHECK_EQ(armu_mem_region_set_exec(f.e, kBase + kSize, kP, 1), ARMU_ERR_UNMAPPED);
  REQUIRE_EQ(armu_mem_map_direct(f.e, kBase, 2 * kSize, f.mem, kRW), ARMU_OK);
  f.st->pc = kBase + kSize - kP; f.st->x[0] = 0;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);   // the page decoded before the grow
  CHECK_EQ(f.ev.kind, ARMU_EV_SYSCALL);
  check_not_executable(&f, kBase, 0);
  check_not_executable(&f, kBase + kSize, 0);        // the new tail is not executable, though it touches a range
  REQUIRE_EQ(armu_mem_region_set_exec(f.e, kBase + kSize, 2 * kP, 1), ARMU_OK);
  check_executable(&f, kBase + kSize + kP, 0);
  REQUIRE_EQ(armu_mem_region_set_exec(f.e, kBase + kSize - kP, 2 * kP, 0), ARMU_OK);   // across the old end
  check_not_executable(&f, kBase + kSize - kP, 0);
  check_not_executable(&f, kBase + kSize, 0);
  check_executable(&f, kBase + kSize + kP, 0);
  CHECK_EQ(armu_mem_map_direct(f.e, kBase, 2 * kSize, f.mem, kRWX), ARMU_ERR_ARG);   // the protection of a region does not change
  fx_free(&f);
}

TEST_CASE("test_code_in_an_executable_range_is_invalidated_as_elsewhere_in_the_region") {
  Fx f; fx_new_data(&f);
  REQUIRE_EQ(armu_mem_region_set_exec(f.e, kBase, kP, 1), ARMU_OK);
  check_executable(&f, kBase, 0);
  put(&f, kBase, 0x91001c00);            // armu_mem_write: add x0, x0, #7
  f.st->pc = kBase; f.st->x[0] = 0;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.st->x[0], 7);
  const uint32_t add3 = 0x91000c00;      // the host's own pointer: stale until the invalidation
  memcpy(f.mem, &add3, 4);
  f.st->pc = kBase; f.st->x[0] = 0;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.st->x[0], 7);
  REQUIRE_EQ(armu_code_invalidate(f.e, kBase, 4), ARMU_OK);
  f.st->pc = kBase; f.st->x[0] = 0;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.st->x[0], 3);
  // a guest store does not invalidate (mem.h), and ic ivau does
  put(&f, kBase + 16, 0xb9000022);       // str w2, [x1]
  put(&f, kBase + 20, 0x91000400);       // add x0, x0, #1  <- overwritten by the store with add x0, x0, #7
  put(&f, kBase + 24, 0xd4000001);       // svc #0
  f.st->pc = kBase + 20; f.st->x[0] = 0;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);   // decoded
  f.st->pc = kBase + 16; f.st->x[0] = 0; f.st->x[1] = kBase + 20; f.st->x[2] = 0x91001c00;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.st->x[0], 1);
  put(&f, kBase + 28, 0xd50b7521);       // ic ivau, x1
  put(&f, kBase + 32, 0x17fffffd);       // b kBase + 20
  f.st->pc = kBase + 28; f.st->x[0] = 0;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_SYSCALL);
  CHECK_EQ(f.st->x[0], 7);
  fx_free(&f);
}

TEST_CASE("test_breakpoints_blocks_the_hook_and_host_calls_with_executable_ranges") {
  Fx f; fx_new_data(&f);
  Seen w; memset(&w, 0, sizeof w); w.e = f.e;
  REQUIRE_EQ(armu_mem_region_set_exec(f.e, kBase, kP, 1), ARMU_OK);
  // a host call from a range, and a return to an address that is not executable
  put(&f, kBase, 0x94040004);            // bl 0x500010
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_HOSTCALL);
  CHECK_EQ(f.st->pc, kBase + 4);
  put(&f, kBase + 4, 0xd65f03c0);        // ret
  f.st->x[30] = kBase + 2 * kP;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_FETCH | ARMU_FAULT_PROT);
  CHECK_EQ(f.ev.addr, kBase + 2 * kP);
  // block events: a pc that is not executable starts no block
  check_not_executable(&f, kBase + 2 * kP, ARMU_RUN_BLOCK_EVENTS);
  put_adds(&f, kBase + 8, 2);
  put(&f, kBase + 16, 0xd4000001);       // svc #0
  f.st->pc = kBase + 8;
  CHECK_EQ(armu_cpu_run(f.c, 0, ARMU_RUN_BLOCK_EVENTS, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_BLOCK);
  CHECK_EQ(f.ev.size, 12);
  // the hook: page-path accesses of code in a range are reported, and the fetch outside faults under the flag too
  REQUIRE_EQ(armu_mem_map(f.e, kPg, 4096, kRW, NULL), ARMU_OK);
  REQUIRE_EQ(armu_mem_set_hook(f.e, hook_cb, &w), ARMU_OK);
  put(&f, kBase + 32, 0xf9000020);       // str x0, [x1]
  put(&f, kBase + 36, 0x140003f7);       // b kBase + 4096
  f.st->pc = kBase + 32; f.st->x[0] = 0x77; f.st->x[1] = kPg;
  CHECK_EQ(armu_cpu_run(f.c, 0, ARMU_RUN_MEM_HOOK, &f.ev), ARMU_OK);
  CHECK_EQ(w.calls, 1);
  CHECK_EQ(w.addr[0], kPg);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_FETCH | ARMU_FAULT_PROT);
  CHECK_EQ(f.st->pc, kBase + kP);
  // a breakpoint stops before the fetch, executable or not
  const uint64_t breakpoints[1] = {kBase + kP};
  REQUIRE_EQ(armu_engine_set_breakpoints(f.e, breakpoints, 1), ARMU_OK);
  f.st->pc = kBase + 36;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_BREAKPOINT);
  CHECK_EQ(f.ev.addr, kBase + kP);
  check_not_executable(&f, kBase + 3 * kP, 0);       // a run with breakpoints is exact: the same fault
  fx_free(&f);
}

// ---- what a cpu keeps of its decoded code from one run to the next ----
// A run starts in the decoded page the cpu's last run ended in, without looking it up, when nothing changed in between (engine.rs,
// Pin::new). Every test below changes something between two runs: the second run must see it.

static const uint32_t kAdd2 = 0x91000800;  // add x0, x0, #2

// One instruction at pc, of an exact run or of a run that goes on to the svc behind it.
static void step_at(Fx *f, uint64_t pc, uint32_t flags) {
  f->st->pc = pc;
  CHECK_EQ(armu_cpu_run(f->c, flags ? 1 : 0, flags, &f->ev), ARMU_OK);
  CHECK_EQ(f->ev.kind, flags ? ARMU_EV_YIELD : ARMU_EV_SYSCALL);
}

TEST_CASE("test_a_loop_of_host_calls_resumes_where_each_one_returned") {
  for (uint32_t flags : {0u, (uint32_t) ARMU_RUN_EXACT}) {
    Fx f; fx_new(&f);
    const uint32_t words[4] = {0xd63f0120, 0xf1000673, 0x54ffffc1, 0xd4000021};  // blr x9 ; subs x19, x19, #1 ; b.ne -8 ; svc #1
    for (int k = 0; k < 4; k++) put(&f, kBase + 4 * k, words[k]);
    f.st->x[9] = kHost + 0x40;
    f.st->x[19] = 5;
    int calls = 0;
    for (;;) {
      CHECK_EQ(armu_cpu_run(f.c, 0, flags, &f.ev), ARMU_OK);
      if (f.ev.kind != ARMU_EV_HOSTCALL) break;
      CHECK_EQ(f.ev.addr, kHost + 0x40);
      CHECK_EQ(f.st->pc, kBase + 4);
      if (++calls > 5) break;
    }
    CHECK_EQ(calls, 5);
    CHECK_EQ(f.ev.kind, ARMU_EV_SYSCALL);
    CHECK_EQ(f.ev.code, 1);
    CHECK_EQ(f.st->x[19], 0);
    fx_free(&f);
  }
}

TEST_CASE("test_an_unaligned_pc_is_a_fetch_fault_also_in_the_hostcall_region") {
  for (uint64_t pc : {kHost + 0x12, kBase + 2, kPg + 2}) {
    Fx f; fx_new(&f);
    char text[64];
    put(&f, kBase, 0xd61f0120);  // br x9
    f.st->x[9] = pc;
    CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
    CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
    CHECK_EQ(f.ev.code, ARMU_FAULT_FETCH);
    CHECK_EQ(f.ev.addr, pc);
    CHECK_EQ(f.st->pc, pc);
    armu_event_text(f.c, text, sizeof text);
    CHECK_EQ(std::string(text), "unaligned pc");
    fx_free(&f);
  }
}

TEST_CASE("test_a_run_that_starts_in_another_page_does_not_use_the_page_of_the_last_run") {
  for (uint32_t flags : {0u, (uint32_t) ARMU_RUN_EXACT}) {
    Fx f; fx_new(&f);
    put(&f, kBase, kAdd1); put(&f, kBase + 4, kSvc);
    put(&f, kBase + 4096, kAdd2); put(&f, kBase + 4100, kSvc);
    REQUIRE_EQ(armu_mem_map(f.e, kPg, 4096, kRWX, NULL), ARMU_OK);
    put(&f, kPg, 0x91001000); put(&f, kPg + 4, kSvc);  // add x0, x0, #4
    step_at(&f, kBase, flags);
    CHECK_EQ(f.st->x[0], 1);
    step_at(&f, kBase + 4096, flags);   // the same offset in the next page of the direct region
    CHECK_EQ(f.st->x[0], 3);
    step_at(&f, kPg, flags);            // and in a page of the page map
    CHECK_EQ(f.st->x[0], 7);
    step_at(&f, kBase, flags);
    CHECK_EQ(f.st->x[0], 8);
    step_at(&f, kBase, flags);          // the page of the last run again
    CHECK_EQ(f.st->x[0], 9);
    fx_free(&f);
  }
}

TEST_CASE("test_a_hostcall_region_set_between_two_runs_is_seen_by_the_second") {
  for (uint32_t flags : {0u, (uint32_t) ARMU_RUN_EXACT}) {
    Fx f; fx_new(&f);
    REQUIRE_EQ(armu_mem_map(f.e, kPg, 4096, kRWX, NULL), ARMU_OK);
    put(&f, kPg, kAdd1); put(&f, kPg + 4, kSvc); put(&f, kPg + 8, kAdd1); put(&f, kPg + 12, kSvc);
    step_at(&f, kPg, flags);
    CHECK_EQ(f.st->x[0], 1);
    // The region now covers the page the cpu ran in: its code is not code any more.
    REQUIRE_EQ(armu_engine_set_hostcall_region(f.e, kPg, 4096), ARMU_OK);
    f.st->pc = kPg + 8;
    f.st->x[30] = kBase;
    CHECK_EQ(armu_cpu_run(f.c, flags ? 1 : 0, flags, &f.ev), ARMU_OK);
    CHECK_EQ(f.ev.kind, ARMU_EV_HOSTCALL);
    CHECK_EQ(f.ev.addr, kPg + 8);
    CHECK_EQ(f.st->x[0], 1);
    // And back: the page is code again.
    REQUIRE_EQ(armu_engine_set_hostcall_region(f.e, kHost, kHostSize), ARMU_OK);
    step_at(&f, kPg + 8, flags);
    CHECK_EQ(f.st->x[0], 2);
    fx_free(&f);
  }
}

// A hostcall region may lie inside a page of code. Its words are never instructions, whatever ran in the page before: code that runs on
// into the region, a call into it from the same page and a run that starts in it all end with ARMU_EV_HOSTCALL.
TEST_CASE("test_a_hostcall_region_inside_a_page_of_code_is_entered_by_every_way") {
  for (uint32_t flags : {0u, (uint32_t) ARMU_RUN_EXACT}) {
    for (int decoded_first : {0, 1}) {
      Fx f; fx_new(&f);
      REQUIRE_EQ(armu_mem_map(f.e, kPg, 4096, kRWX, NULL), ARMU_OK);
      put(&f, kPg, 0x94000040);                                      // bl kPg + 0x100
      put(&f, kPg + 0xf8, kAdd1); put(&f, kPg + 0xfc, kAdd1);
      put(&f, kPg + 0x100, movz_x0(42)); put(&f, kPg + 0x104, kSvc);
      if (decoded_first) {   // the words of the region run as code while there is no region there
        f.st->pc = kPg + 0xf8;
        CHECK_EQ(armu_cpu_run(f.c, 0, flags, &f.ev), ARMU_OK);
        CHECK_EQ(f.ev.kind, ARMU_EV_SYSCALL);
        CHECK_EQ(f.st->x[0], 42);
      }
      REQUIRE_EQ(armu_engine_set_hostcall_region(f.e, kPg + 0x100, 16), ARMU_OK);
      f.st->pc = kPg + 0xf8; f.st->x[0] = 0; f.st->x[30] = kBase;
      CHECK_EQ(armu_cpu_run(f.c, 0, flags, &f.ev), ARMU_OK);         // running on into the region
      CHECK_EQ(f.ev.kind, ARMU_EV_HOSTCALL);
      CHECK_EQ(f.ev.addr, kPg + 0x100);
      CHECK_EQ(f.st->x[0], 2);
      CHECK_EQ(f.st->pc, kBase);
      f.st->pc = kPg;
      CHECK_EQ(armu_cpu_run(f.c, 0, flags, &f.ev), ARMU_OK);         // a call from the same page
      CHECK_EQ(f.ev.kind, ARMU_EV_HOSTCALL);
      CHECK_EQ(f.st->pc, kPg + 4);
      f.st->pc = kPg + 0x104; f.st->x[30] = kBase;
      CHECK_EQ(armu_cpu_run(f.c, 0, flags, &f.ev), ARMU_OK);         // a run that starts inside
      CHECK_EQ(f.ev.kind, ARMU_EV_HOSTCALL);
      CHECK_EQ(f.ev.addr, kPg + 0x104);
      // the region moves away: the words are code again
      REQUIRE_EQ(armu_engine_set_hostcall_region(f.e, kHost, kHostSize), ARMU_OK);
      f.st->pc = kPg + 0xf8; f.st->x[0] = 0;
      CHECK_EQ(armu_cpu_run(f.c, 0, flags, &f.ev), ARMU_OK);
      CHECK_EQ(f.ev.kind, ARMU_EV_SYSCALL);
      CHECK_EQ(f.st->x[0], 42);
      fx_free(&f);
    }
  }
}

TEST_CASE("test_code_invalidated_between_two_runs_is_decoded_again") {
  for (uint32_t flags : {0u, (uint32_t) ARMU_RUN_EXACT}) {
    Fx f; fx_new(&f);
    put(&f, kBase, kAdd1); put(&f, kBase + 4, kSvc);
    step_at(&f, kBase, flags);
    CHECK_EQ(f.st->x[0], 1);
    memcpy(f.mem, &kAdd2, 4);  // the embedder writes its own memory, and says so
    armu_code_invalidate(f.e, kBase, 4);
    step_at(&f, kBase, flags);
    CHECK_EQ(f.st->x[0], 3);
    // A second cpu drops the code from inside its run (ic ivau) while the first is outside one.
    armu_cpu *other;
    REQUIRE_EQ(armu_cpu_new(f.e, &other), ARMU_OK);
    armu_cpu_state *os = armu_cpu_state_ptr(other);
    put(&f, kBase + 8192, 0xb9000062); put(&f, kBase + 8196, 0xd50b7523); put(&f, kBase + 8200, kSvc);  // str w2, [x3] ; ic ivau, x3 ; svc #0
    step_at(&f, kBase, flags);
    CHECK_EQ(f.st->x[0], 5);
    os->pc = kBase + 8192; os->x[2] = 0x91001000; os->x[3] = kBase;  // add x0, x0, #4
    armu_event ev;
    CHECK_EQ(armu_cpu_run(other, 0, 0, &ev), ARMU_OK);
    CHECK_EQ(ev.kind, ARMU_EV_SYSCALL);
    step_at(&f, kBase, flags);
    CHECK_EQ(f.st->x[0], 9);
    armu_cpu_free(other);
    fx_free(&f);
  }
}

TEST_CASE("test_a_page_unmapped_or_replaced_between_two_runs_is_not_run_from_what_was_decoded") {
  for (uint32_t flags : {0u, (uint32_t) ARMU_RUN_EXACT}) {
    Fx f; fx_new(&f);
    REQUIRE_EQ(armu_mem_map(f.e, kPg, 4096, kRWX, NULL), ARMU_OK);
    put(&f, kPg, kAdd1); put(&f, kPg + 4, kSvc);
    step_at(&f, kPg, flags);
    CHECK_EQ(f.st->x[0], 1);
    // A map over the page: other memory, other code.
    uint32_t *fresh = (uint32_t *) aligned_alloc(4096, 4096);
    memset(fresh, 0, 4096);
    fresh[0] = kAdd2; fresh[1] = kSvc;
    REQUIRE_EQ(armu_mem_map(f.e, kPg, 4096, kRWX, fresh), ARMU_OK);
    step_at(&f, kPg, flags);
    CHECK_EQ(f.st->x[0], 3);
    // The right to execute goes.
    REQUIRE_EQ(armu_mem_protect(f.e, kPg, 4096, kRW), ARMU_OK);
    f.st->pc = kPg;
    CHECK_EQ(armu_cpu_run(f.c, flags ? 1 : 0, flags, &f.ev), ARMU_OK);
    CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
    CHECK_EQ(f.ev.code, ARMU_FAULT_FETCH | ARMU_FAULT_PROT);
    CHECK_EQ(f.st->x[0], 3);
    REQUIRE_EQ(armu_mem_protect(f.e, kPg, 4096, kRWX), ARMU_OK);
    step_at(&f, kPg, flags);
    CHECK_EQ(f.st->x[0], 5);
    // The page goes.
    REQUIRE_EQ(armu_mem_unmap(f.e, kPg, 4096), ARMU_OK);
    f.st->pc = kPg;
    CHECK_EQ(armu_cpu_run(f.c, flags ? 1 : 0, flags, &f.ev), ARMU_OK);
    CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
    CHECK_EQ(f.ev.code, ARMU_FAULT_FETCH);
    CHECK_EQ(f.st->x[0], 5);
    free(fresh);
    fx_free(&f);
  }
}

TEST_CASE("test_an_executable_range_taken_away_between_two_runs_is_not_run") {
  Fx f; fx_new_data(&f);
  REQUIRE_EQ(armu_mem_region_set_exec(f.e, kBase, kP, 1), ARMU_OK);
  check_executable(&f, kBase, 0);
  REQUIRE_EQ(armu_mem_region_set_exec(f.e, kBase, kP, 0), ARMU_OK);
  check_not_executable(&f, kBase, 0);
  REQUIRE_EQ(armu_mem_region_set_exec(f.e, kBase, kP, 1), ARMU_OK);
  check_executable(&f, kBase, 0);
  fx_free(&f);
}

TEST_CASE("test_a_breakpoint_set_between_two_runs_stops_the_second") {
  Fx f; fx_new(&f);
  put(&f, kBase, kAdd1); put(&f, kBase + 4, kAdd1); put(&f, kBase + 8, kSvc);
  step_at(&f, kBase, ARMU_RUN_EXACT);
  const uint64_t at = kBase + 4;
  REQUIRE_EQ(armu_engine_set_breakpoints(f.e, &at, 1), ARMU_OK);
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_BREAKPOINT);
  CHECK_EQ(f.ev.addr, kBase + 4);
  CHECK_EQ(f.st->x[0], 1);
  fx_free(&f);
}

// Every test of the program.
// ---- the frame region (armu_mem_map_frames) ----

// An engine with a frame region of kFrPages pages at kBase in place of the direct region, and a hostcall region; a page gets its frame from fr_give.
enum { kFrPages = 16 };
static const uint64_t kFrPage = 4096;
static const uint32_t kSvc0 = 0xd4000001;  // svc #0
struct Fr {
  armu_engine *e;
  armu_cpu *c;
  armu_cpu_state *st;
  void *table[kFrPages];
  armu_event ev;
};
static void fr_new_prot(Fr *f, uint32_t prot) {
  armu_config cfg = ARMU_CONFIG_INIT; cfg.code_chunk_insns = g_code_chunk;
  REQUIRE_EQ(armu_engine_new(&cfg, &f->e), ARMU_OK);
  memset(f->table, 0, sizeof f->table);
  REQUIRE_EQ(armu_mem_map_frames(f->e, kBase, kFrPages * kFrPage, f->table, prot), ARMU_OK);
  REQUIRE_EQ(armu_engine_set_hostcall_region(f->e, kHost, kHostSize), ARMU_OK);
  REQUIRE_EQ(armu_cpu_new(f->e, &f->c), ARMU_OK);
  f->st = armu_cpu_state_ptr(f->c);
  f->st->pc = kBase;
}
static void fr_new(Fr *f) { fr_new_prot(f, ARMU_PROT_R | ARMU_PROT_W | ARMU_PROT_X); }
// The page gets a frame of zeroed bytes: the bytes first, then the pointer, as another thread may run a cpu.
static void fr_give(Fr *f, int page) {
  void *frame = aligned_alloc(4096, 4096);
  memset(frame, 0, 4096);
  __atomic_store_n(&f->table[page], frame, __ATOMIC_RELEASE);
}
// The frame of the page goes: no cpu runs, and the decoded code of the page is dropped.
static void fr_take(Fr *f, int page) {
  free(f->table[page]);
  f->table[page] = NULL;
  REQUIRE_EQ(armu_code_invalidate(f->e, kBase + (uint64_t) page * kFrPage, kFrPage), ARMU_OK);
}
static void fr_free(Fr *f) {
  armu_cpu_free(f->c);
  armu_engine_free(f->e);
  for (int k = 0; k < kFrPages; k++) free(f->table[k]);
}
static void fr_put(Fr *f, uint64_t addr, uint32_t word) { REQUIRE_EQ(armu_mem_write(f->e, addr, &word, 4), ARMU_OK); }
static uint64_t fr_page(int page) { return kBase + (uint64_t) page * kFrPage; }
// One run that ends with ARMU_EV_NO_FRAME for the access (code, addr, size) of the instruction at pc.
static void fr_expect_no_frame(Fr *f, uint32_t flags, uint64_t pc, uint32_t code, uint64_t addr, uint32_t size) {
  CHECK_EQ(armu_cpu_run(f->c, 0, flags, &f->ev), ARMU_OK);
  CHECK_EQ(f->ev.kind, ARMU_EV_NO_FRAME);
  CHECK_EQ(f->ev.code, code);
  CHECK_EQ(f->ev.addr, addr);
  CHECK_EQ(f->ev.size, size);
  CHECK_EQ(f->st->pc, pc);
}
static void fr_expect_syscall(Fr *f, uint32_t flags) {
  CHECK_EQ(armu_cpu_run(f->c, 0, flags, &f->ev), ARMU_OK);
  CHECK_EQ(f->ev.kind, ARMU_EV_SYSCALL);
}

TEST_CASE("test_a_frame_region_runs_code_and_reaches_data_through_its_frames") {
  Fr f; fr_new(&f);
  fr_give(&f, 0); fr_give(&f, 5);
  fr_put(&f, kBase, 0xf9400020);      // ldr x0, [x1]
  fr_put(&f, kBase + 4, 0x91000400);  // add x0, x0, #1
  fr_put(&f, kBase + 8, 0xf9000440);  // str x0, [x2, #8]
  fr_put(&f, kBase + 12, kSvc0);
  uint64_t v = 41;
  REQUIRE_EQ(armu_mem_write(f.e, fr_page(5) + 16, &v, 8), ARMU_OK);
  f.st->x[1] = fr_page(5) + 16; f.st->x[2] = fr_page(5) + 16;
  fr_expect_syscall(&f, 0);
  CHECK_EQ(f.st->x[0], 42);
  uint64_t back = 0;
  memcpy(&back, (char *) f.table[5] + 24, 8);  // the store went to the frame the table names
  CHECK_EQ(back, 42);
  REQUIRE_EQ(armu_mem_read(f.e, fr_page(5) + 24, &back, 8), ARMU_OK);
  CHECK_EQ(back, 42);
  // an address outside the region is a fault, as without one
  f.st->pc = kBase; f.st->x[1] = fr_page(kFrPages);
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_READ);
  CHECK_EQ(f.ev.addr, fr_page(kFrPages));
  fr_free(&f);
}

// A load and a store of 1, 2, 4, 8 and 16 bytes, wholly in the last bytes of page 2 and across the end of page 2 into page 3, with each
// of the two pages with or without its frame: the run ends once for each page the access needs and lacks, the first one first, with
// nothing done, and the access is then made once.
TEST_CASE("test_loads_and_stores_of_every_width_at_the_end_of_a_frame_and_across_two") {
  const struct { uint32_t n, load, store; } widths[] = {
    {1, 0x39400020, 0x39000040},    // ldrb w0, [x1] ; strb w0, [x2]
    {2, 0x79400020, 0x79000040},    // ldrh w0, [x1] ; strh w0, [x2]
    {4, 0xb9400020, 0xb9000040},    // ldr w0, [x1] ; str w0, [x2]
    {8, 0xf9400020, 0xf9000040},    // ldr x0, [x1] ; str x0, [x2]
    {16, 0x3dc00020, 0x3d800040}};  // ldr q0, [x1] ; str q0, [x2]
  uint8_t pattern[16];
  for (int k = 0; k < 16; k++) pattern[k] = (uint8_t) (0xa1 + 7 * k);
  for (const auto &w : widths) {
    for (int across = 0; across < 2; across++) {
      if (across && w.n == 1) continue;
      for (int have = 0; have < 4; have++) {      // bit 0: page 2 has its frame, bit 1: page 3
        for (int store = 0; store < 2; store++) {
          for (uint32_t flags = 0; flags < 2; flags++) {  // and with ARMU_RUN_EXACT
            Fr f; fr_new(&f);
            fr_give(&f, 0);
            if (have & 1) fr_give(&f, 2);
            if (have & 2) fr_give(&f, 3);
            const uint64_t addr = fr_page(3) - (across ? w.n / 2 : w.n);
            const uint32_t word = store ? w.store : w.load;
            fr_put(&f, kBase, word); fr_put(&f, kBase + 4, kSvc0);
            f.st->x[1] = addr; f.st->x[2] = addr;
            f.st->x[0] = 0x1111; memset(f.st->v[0], 0x11, 16);
            if (store) { memcpy(f.st->v[0], pattern, 16); memcpy(&f.st->x[0], pattern, 8); }
            // the bytes of the access that lie in a page, for a load: written when the page has its frame
            auto fill = [&](int page) {
              if (store) return;
              for (uint32_t k = 0; k < w.n; k++)
                if ((addr + k) / kFrPage == fr_page(page) / kFrPage) REQUIRE_EQ(armu_mem_write(f.e, addr + k, &pattern[k], 1), ARMU_OK);
            };
            if (have & 1) fill(2);
            if (have & 2) fill(3);
            const uint32_t code = store ? ARMU_FAULT_WRITE : ARMU_FAULT_READ;
            if (!(have & 1)) {
              fr_expect_no_frame(&f, flags, kBase, code, addr, w.n);
              CHECK_EQ(f.ev.insn, word);
              if (!store) CHECK_EQ(f.st->x[0], 0x1111);
              // the same run again, without the frame: the same event
              fr_expect_no_frame(&f, flags, kBase, code, addr, w.n);
              fr_give(&f, 2); fill(2);
            }
            if (across && !(have & 2)) {
              fr_expect_no_frame(&f, flags, kBase, code, fr_page(3), w.n);
              if (!store) CHECK_EQ(f.st->x[0], 0x1111);
              if (store) {  // nothing of the store is in page 2 yet: an access across two pages is made whole
                uint8_t got[16] = {0};
                REQUIRE_EQ(armu_mem_read(f.e, addr, got, w.n / 2), ARMU_OK);
                for (uint32_t k = 0; k < w.n / 2; k++) CHECK_EQ(got[k], 0);
              }
              fr_give(&f, 3); fill(3);
            }
            fr_expect_syscall(&f, flags);
            CHECK_EQ(f.st->pc, kBase + 8);
            uint8_t got[16] = {0};
            if (store) {
              REQUIRE_EQ(armu_mem_read(f.e, addr, got, w.n), ARMU_OK);
            } else if (w.n == 16) {
              memcpy(got, f.st->v[0], 16);
            } else {
              memcpy(got, &f.st->x[0], 8);
              for (uint32_t k = w.n; k < 8; k++) CHECK_EQ(got[k], 0);  // zero-extended
            }
            CHECK_EQ(memcmp(got, pattern, w.n), 0);
            if (store) {  // and the bytes around the store are as they were
              uint8_t before = 1, after = 1;
              REQUIRE_EQ(armu_mem_read(f.e, addr - 1, &before, 1), ARMU_OK);
              CHECK_EQ(before, 0);
              if (across || (have & 2)) { REQUIRE_EQ(armu_mem_read(f.e, addr + w.n, &after, 1), ARMU_OK); CHECK_EQ(after, 0); }
            }
            fr_free(&f);
          }
        }
      }
    }
  }
}

TEST_CASE("test_a_tagged_address_reaches_the_frame_region_and_the_event_names_the_page") {
  Fr f; fr_new(&f);
  fr_give(&f, 0);
  fr_put(&f, kBase, 0xf9400020);  // ldr x0, [x1]
  fr_put(&f, kBase + 4, kSvc0);
  const uint64_t tag = 0x5aull << 56;
  f.st->x[1] = tag | (fr_page(4) + 8);
  fr_expect_no_frame(&f, 0, kBase, ARMU_FAULT_READ, fr_page(4) + 8, 8);  // the address without its tag: the index of the table follows from it
  fr_give(&f, 4);
  uint64_t v = 77;
  REQUIRE_EQ(armu_mem_write(f.e, fr_page(4) + 8, &v, 8), ARMU_OK);
  fr_expect_syscall(&f, 0);
  CHECK_EQ(f.st->x[0], 77);
  fr_free(&f);
}

TEST_CASE("test_a_fetch_from_a_page_without_a_frame_and_code_that_runs_on_into_one") {
  for (uint32_t flags = 0; flags < 2; flags++) {
    Fr f; fr_new(&f);
    // a run that starts in a page without a frame
    f.st->pc = fr_page(3) + 8;
    fr_expect_no_frame(&f, flags, fr_page(3) + 8, ARMU_FAULT_FETCH, fr_page(3) + 8, 4);
    CHECK_EQ(f.ev.insn, 0);
    fr_give(&f, 3);
    fr_put(&f, fr_page(3) + 8, 0x91000400);   // add x0, x0, #1
    fr_put(&f, fr_page(3) + 12, 0x17fffbfd);  // b page 2 (pc - 0x100c)
    // a branch into a page without a frame
    fr_expect_no_frame(&f, flags, fr_page(2), ARMU_FAULT_FETCH, fr_page(2), 4);
    CHECK_EQ(f.st->x[0], 1);
    // straight-line code that runs across the end of its page into one
    fr_give(&f, 2);
    for (uint64_t a = fr_page(2); a < fr_page(3); a += 4) fr_put(&f, a, 0x91000400);
    fr_put(&f, fr_page(3), 0x14000401);       // b page 4 (pc + 0x1004)
    fr_put(&f, fr_page(3) + 4, kSvc0);
    fr_expect_no_frame(&f, flags, fr_page(4) + 4, ARMU_FAULT_FETCH, fr_page(4) + 4, 4);
    CHECK_EQ(f.st->x[0], 1025);
    fr_give(&f, 4);
    fr_put(&f, fr_page(4) + 4, kSvc0);
    fr_expect_syscall(&f, flags);
    CHECK_EQ(f.st->x[0], 1025);
    CHECK_EQ(f.st->pc, fr_page(4) + 8);
    // the last word of a page, then a page without a frame
    for (uint64_t a = fr_page(4) + 8; a < fr_page(5); a += 4) fr_put(&f, a, 0x91000400);
    f.st->x[0] = 0;
    fr_expect_no_frame(&f, flags, fr_page(5), ARMU_FAULT_FETCH, fr_page(5), 4);
    CHECK_EQ(f.st->x[0], 1022);
    fr_free(&f);
  }
}

// The instruction that met a page without a frame is executed once, from its start, when the page has one.
TEST_CASE("test_an_instruction_that_waited_for_a_frame_completes_once") {
  for (uint32_t flags = 0; flags < 2; flags++) {
    Fr f; fr_new(&f);
    fr_give(&f, 0); fr_give(&f, 2);
    uint64_t v = 0;
    // a store pair with writeback whose second element is in the page without a frame
    fr_put(&f, kBase, 0xa9bf1023);  // stp x3, x4, [x1, #-16]!
    fr_put(&f, kBase + 4, kSvc0);
    f.st->x[1] = fr_page(3) + 8; f.st->x[3] = 0x3333; f.st->x[4] = 0x4444;
    fr_expect_no_frame(&f, flags, kBase, ARMU_FAULT_WRITE, fr_page(3), 8);
    CHECK_EQ(f.st->x[1], fr_page(3) + 8);  // no writeback yet
    fr_give(&f, 3);
    fr_expect_syscall(&f, flags);
    CHECK_EQ(f.st->x[1], fr_page(3) - 8);  // written back once
    REQUIRE_EQ(armu_mem_read(f.e, fr_page(3) - 8, &v, 8), ARMU_OK); CHECK_EQ(v, 0x3333);
    REQUIRE_EQ(armu_mem_read(f.e, fr_page(3), &v, 8), ARMU_OK); CHECK_EQ(v, 0x4444);
    // a load with writeback
    fr_put(&f, kBase, 0xf8408420);  // ldr x0, [x1], #8
    f.st->pc = kBase; f.st->x[0] = 0x1111; f.st->x[1] = fr_page(6) + 0x40;
    fr_expect_no_frame(&f, flags, kBase, ARMU_FAULT_READ, fr_page(6) + 0x40, 8);
    CHECK_EQ(f.st->x[0], 0x1111); CHECK_EQ(f.st->x[1], fr_page(6) + 0x40);
    fr_give(&f, 6);
    v = 0x6666; REQUIRE_EQ(armu_mem_write(f.e, fr_page(6) + 0x40, &v, 8), ARMU_OK);
    fr_expect_syscall(&f, flags);
    CHECK_EQ(f.st->x[0], 0x6666); CHECK_EQ(f.st->x[1], fr_page(6) + 0x48);
    // an atomic: the memory is changed once, and the register gets the value from before
    fr_put(&f, kBase, 0xf8230020);  // ldadd x3, x0, [x1]
    f.st->pc = kBase; f.st->x[0] = 0x1111; f.st->x[1] = fr_page(7) + 0x80; f.st->x[3] = 5;
    fr_expect_no_frame(&f, flags, kBase, ARMU_FAULT_READ, fr_page(7) + 0x80, 8);  // an atomic reads first
    CHECK_EQ(f.st->x[0], 0x1111);
    fr_give(&f, 7);
    v = 10; REQUIRE_EQ(armu_mem_write(f.e, fr_page(7) + 0x80, &v, 8), ARMU_OK);
    fr_expect_syscall(&f, flags);
    CHECK_EQ(f.st->x[0], 10);
    REQUIRE_EQ(armu_mem_read(f.e, fr_page(7) + 0x80, &v, 8), ARMU_OK); CHECK_EQ(v, 15);
    // a compare and swap, and a cache maintenance by address
    fr_put(&f, kBase, 0xc8a07c22);      // cas x0, x2, [x1]
    fr_put(&f, kBase + 4, 0xd50b7b21);  // dc cvau, x1
    fr_put(&f, kBase + 8, kSvc0);
    f.st->pc = kBase; f.st->x[0] = 0; f.st->x[1] = fr_page(8); f.st->x[2] = 9;
    fr_expect_no_frame(&f, flags, kBase, ARMU_FAULT_READ, fr_page(8), 8);
    fr_give(&f, 8);
    fr_expect_syscall(&f, flags);
    REQUIRE_EQ(armu_mem_read(f.e, fr_page(8), &v, 8), ARMU_OK); CHECK_EQ(v, 9);
    f.st->pc = kBase + 4; f.st->x[1] = fr_page(9) + 4;
    fr_expect_no_frame(&f, flags, kBase + 4, ARMU_FAULT_READ, fr_page(9) + 4, 1);
    fr_give(&f, 9);
    fr_expect_syscall(&f, flags);
    fr_free(&f);
  }
}

// The event is no fault of the guest: a load-exclusive and its store-exclusive pair across it.
TEST_CASE("test_the_exclusive_monitor_is_kept_across_a_page_without_a_frame") {
  Fr f; fr_new(&f);
  fr_give(&f, 0); fr_give(&f, 2);
  fr_put(&f, kBase, 0xc85f7c20);       // ldxr x0, [x1]
  fr_put(&f, kBase + 4, 0xf94000c5);   // ldr x5, [x6]
  fr_put(&f, kBase + 8, 0xc8077c28);   // stxr w7, x8, [x1]
  fr_put(&f, kBase + 12, kSvc0);
  f.st->x[1] = fr_page(2); f.st->x[6] = fr_page(3); f.st->x[7] = 9; f.st->x[8] = 0x88;
  fr_expect_no_frame(&f, 0, kBase + 4, ARMU_FAULT_READ, fr_page(3), 8);
  fr_give(&f, 3);
  fr_expect_syscall(&f, 0);
  CHECK_EQ(f.st->x[7], 0);  // the store-exclusive succeeded
  uint64_t v = 0;
  REQUIRE_EQ(armu_mem_read(f.e, fr_page(2), &v, 8), ARMU_OK); CHECK_EQ(v, 0x88);
  fr_free(&f);
}

TEST_CASE("test_host_access_over_a_page_without_a_frame_transfers_nothing") {
  Fr f; fr_new(&f);
  fr_give(&f, 1);
  uint8_t out[32], in[32];
  memset(out, 0x55, sizeof out); memset(in, 0x77, sizeof in);
  CHECK_EQ(armu_mem_read(f.e, fr_page(2) - 16, out, 32), ARMU_ERR_NO_FRAME);
  for (int k = 0; k < 32; k++) CHECK_EQ(out[k], 0x55);
  CHECK_EQ(armu_mem_write(f.e, fr_page(2) - 16, in, 32), ARMU_ERR_NO_FRAME);
  REQUIRE_EQ(armu_mem_read(f.e, fr_page(2) - 16, out, 16), ARMU_OK);
  for (int k = 0; k < 16; k++) CHECK_EQ(out[k], 0);  // nothing of the write reached the page that has a frame
  CHECK_EQ(armu_mem_read(f.e, fr_page(1) - 1, out, 2), ARMU_ERR_NO_FRAME);
  CHECK_EQ(armu_mem_read(f.e, fr_page(kFrPages) - 8, out, 16), ARMU_ERR_NO_FRAME);   // the page without a frame comes first
  fr_give(&f, kFrPages - 1);
  CHECK_EQ(armu_mem_read(f.e, fr_page(kFrPages) - 8, out, 16), ARMU_ERR_UNMAPPED);   // then the end of the region
  CHECK_EQ(armu_mem_read(f.e, kBase - 8, out, 16), ARMU_ERR_UNMAPPED);
  CHECK_EQ(std::string(armu_strerror(ARMU_ERR_NO_FRAME)), "a page of the address range has no frame");
  fr_give(&f, 2);
  REQUIRE_EQ(armu_mem_write(f.e, fr_page(2) - 16, in, 32), ARMU_OK);
  REQUIRE_EQ(armu_mem_read(f.e, fr_page(2) - 16, out, 32), ARMU_OK);
  CHECK_EQ(memcmp(in, out, 32), 0);
  fr_free(&f);
}

// A frame is taken away or replaced while no cpu runs, with armu_code_invalidate for the page: what was decoded from the old frame does not run.
TEST_CASE("test_code_of_a_frame_that_was_taken_away_or_replaced_does_not_run") {
  for (uint32_t flags = 0; flags < 2; flags++) {
    Fr f; fr_new(&f);
    fr_give(&f, 2);
    fr_put(&f, fr_page(2), 0xd2800020);      // movz x0, #1
    fr_put(&f, fr_page(2) + 4, kSvc0);
    f.st->pc = fr_page(2);
    fr_expect_syscall(&f, flags);
    CHECK_EQ(f.st->x[0], 1);
    f.st->pc = fr_page(2);
    fr_expect_syscall(&f, flags);            // decoded, and run again from what was decoded
    // the frame goes: the page has no code to run
    fr_take(&f, 2);
    f.st->pc = fr_page(2); f.st->x[0] = 0;
    fr_expect_no_frame(&f, flags, fr_page(2), ARMU_FAULT_FETCH, fr_page(2), 4);
    CHECK_EQ(f.st->x[0], 0);
    // a frame with other bytes
    fr_give(&f, 2);
    fr_put(&f, fr_page(2), 0xd2800040);      // movz x0, #2
    fr_put(&f, fr_page(2) + 4, kSvc0);
    fr_expect_syscall(&f, flags);
    CHECK_EQ(f.st->x[0], 2);
    // the page gets another frame in one step, filled through the embedder's own pointer
    uint32_t *other = (uint32_t *) aligned_alloc(4096, 4096);
    memset(other, 0, 4096);
    other[0] = 0xd2800060;                   // movz x0, #3
    other[1] = kSvc0;
    free(f.table[2]);
    f.table[2] = other;
    REQUIRE_EQ(armu_code_invalidate(f.e, fr_page(2), kFrPage), ARMU_OK);
    f.st->pc = fr_page(2);
    fr_expect_syscall(&f, flags);
    CHECK_EQ(f.st->x[0], 3);
    CHECK_EQ(f.ev.insn, kSvc0);
    fr_free(&f);
  }
}

// A frame the embedder gives at 4 bytes past an 8-byte boundary: an exclusive or atomic access to it is ARMU_FAULT_ALIGN, an ordinary access works,
// and the memory hook is not called for accesses to the region.
TEST_CASE("test_a_frame_not_aligned_to_8_bytes_refuses_atomics_and_the_hook_is_not_called") {
  Fr f; fr_new(&f);
  fr_give(&f, 0);
  char *raw = (char *) aligned_alloc(4096, 8192);
  memset(raw, 0, 8192);
  f.table[3] = raw + 4;
  fr_put(&f, kBase, 0xc85f7c20);      // ldxr x0, [x1]
  fr_put(&f, kBase + 4, 0xf8220023);  // ldadd x2, x3, [x1]
  fr_put(&f, kBase + 8, 0xb9000423);  // str w3, [x1, #4]
  fr_put(&f, kBase + 12, 0xb9400422); // ldr w2, [x1, #4]
  fr_put(&f, kBase + 16, kSvc0);
  Seen w; memset(&w, 0, sizeof w); w.e = f.e;
  REQUIRE_EQ(armu_mem_set_hook(f.e, hook_cb, &w), ARMU_OK);
  f.st->x[1] = fr_page(3); f.st->x[3] = 0x5a5a5a5a;
  CHECK_EQ(armu_cpu_run(f.c, 0, ARMU_RUN_MEM_HOOK, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_ALIGN);
  CHECK_EQ(f.st->pc, kBase);
  f.st->pc = kBase + 4;
  CHECK_EQ(armu_cpu_run(f.c, 0, ARMU_RUN_MEM_HOOK, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_ALIGN);
  CHECK_EQ(f.st->pc, kBase + 4);
  f.st->pc = kBase + 8;
  fr_expect_syscall(&f, ARMU_RUN_MEM_HOOK);
  CHECK_EQ(f.st->x[2], 0x5a5a5a5a);
  uint32_t in_frame;
  memcpy(&in_frame, raw + 4 + 4, 4);
  CHECK_EQ(in_frame, 0x5a5a5a5a);
  CHECK_EQ(w.calls, 0);
  f.table[3] = NULL;
  fr_free(&f);
  free(raw);
}

TEST_CASE("test_breakpoints_and_the_hostcall_region_with_a_frame_region") {
  Fr f; fr_new(&f);
  // a breakpoint comes before the fetch, also where the page has no frame
  const uint64_t bp = fr_page(1) + 4;
  REQUIRE_EQ(armu_engine_set_breakpoints(f.e, &bp, 1), ARMU_OK);
  f.st->pc = bp;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_BREAKPOINT);
  CHECK_EQ(f.ev.addr, bp);
  REQUIRE_EQ(armu_engine_set_breakpoints(f.e, NULL, 0), ARMU_OK);
  fr_expect_no_frame(&f, 0, bp, ARMU_FAULT_FETCH, bp, 4);
  fr_give(&f, 1);
  fr_put(&f, fr_page(1), 0x91000400);      // add x0, x0, #1
  fr_put(&f, fr_page(1) + 4, 0x91000400);
  fr_put(&f, fr_page(1) + 8, 0xd63f0120);  // blr x9
  fr_put(&f, fr_page(1) + 12, kSvc0);
  // a run with a breakpoint in code of a frame
  REQUIRE_EQ(armu_engine_set_breakpoints(f.e, &bp, 1), ARMU_OK);
  f.st->pc = fr_page(1); f.st->x[9] = kHost + 0x20;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_BREAKPOINT);
  CHECK_EQ(f.st->x[0], 1);
  REQUIRE_EQ(armu_engine_set_breakpoints(f.e, NULL, 0), ARMU_OK);
  // a call into the hostcall region, and the return to the code of the frame
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_HOSTCALL);
  CHECK_EQ(f.ev.addr, kHost + 0x20);
  CHECK_EQ(f.st->pc, fr_page(1) + 12);
  fr_expect_syscall(&f, 0);
  CHECK_EQ(f.st->x[0], 2);
  // block events name the blocks of code in a frame
  f.st->pc = fr_page(1);
  CHECK_EQ(armu_cpu_run(f.c, 0, ARMU_RUN_BLOCK_EVENTS, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_BLOCK);
  CHECK_EQ(f.ev.size, 12);
  // the hostcall region and the frame region do not overlap
  CHECK_EQ(armu_engine_set_hostcall_region(f.e, fr_page(kFrPages) - kFrPage, 2 * kFrPage), ARMU_ERR_ARG);
  CHECK_EQ(armu_engine_set_hostcall_region(f.e, kBase, 4), ARMU_ERR_ARG);
  fr_free(&f);
}

// With ARMU_FRAMES_CLEAN_BIT, bit 0 of a pointer marks a clean frame: a load, a fetch and armu_mem_read use the frame and leave the bit;
// a store, a pair store, a store-exclusive and armu_mem_write clear it before they write, and then write the frame.
static void *fr_clean(void *frame) { return (void *) ((uintptr_t) frame | 1); }
static bool fr_is_clean(Fr *f, int page) { return ((uintptr_t) __atomic_load_n(&f->table[page], __ATOMIC_ACQUIRE) & 1) != 0; }
static void *fr_frame(Fr *f, int page) { return (void *) ((uintptr_t) f->table[page] & ~(uintptr_t) 1); }
TEST_CASE("test_a_store_clears_the_clean_bit_of_its_frame_and_a_load_keeps_it") {
  Fr f; fr_new_prot(&f, ARMU_PROT_R | ARMU_PROT_W | ARMU_PROT_X | ARMU_FRAMES_CLEAN_BIT);
  for (int page = 0; page < 10; page++) fr_give(&f, page);
  const uint32_t code[] = {
      0xf9400020,  // ldr x0, [x1]
      0xf9000040,  // str x0, [x2]
      0xa9000060,  // stp x0, x0, [x3]
      0xc85f7ca6,  // ldxr x6, [x5]
      0xc8077ca6,  // stxr w7, x6, [x5]
      kSvc0};
  for (unsigned k = 0; k < sizeof code / 4; k++) fr_put(&f, kBase + 4 * k, code[k]);
  const uint64_t v = 0x1122334455667788ull;
  for (int page = 1; page < 10; page++) memcpy((char *) f.table[page] + 8, &v, 8);
  // Every page is clean now, the code too: no store reaches it.
  for (int page = 0; page < 10; page++) f.table[page] = fr_clean(f.table[page]);
  f.st->x[1] = fr_page(2) + 8; f.st->x[2] = fr_page(3); f.st->x[3] = fr_page(4); f.st->x[5] = fr_page(6) + 8; f.st->x[7] = 9;
  fr_expect_syscall(&f, 0);
  CHECK_EQ(f.st->x[0], v);
  CHECK_EQ(f.st->x[6], v);
  CHECK_EQ(f.st->x[7], 0);  // the store-exclusive stored
  CHECK_EQ(fr_is_clean(&f, 0), true);
  CHECK_EQ(fr_is_clean(&f, 1), true);
  CHECK_EQ(fr_is_clean(&f, 2), true);
  CHECK_EQ(fr_is_clean(&f, 3), false);
  CHECK_EQ(fr_is_clean(&f, 4), false);
  CHECK_EQ(fr_is_clean(&f, 6), false);
  uint64_t back = 0;
  memcpy(&back, fr_frame(&f, 3), 8);
  CHECK_EQ(back, v);
  memcpy(&back, (char *) fr_frame(&f, 4) + 8, 8);
  CHECK_EQ(back, v);
  // The C functions: a read keeps the bit, a write clears it.
  REQUIRE_EQ(armu_mem_read(f.e, fr_page(8) + 8, &back, 8), ARMU_OK);
  CHECK_EQ(back, v);
  CHECK_EQ(fr_is_clean(&f, 8), true);
  REQUIRE_EQ(armu_mem_write(f.e, fr_page(7) + 4, &v, 8), ARMU_OK);
  CHECK_EQ(fr_is_clean(&f, 7), false);
  memcpy(&back, (char *) fr_frame(&f, 7) + 4, 8);
  CHECK_EQ(back, v);
  // The same program again: the pages it stored to stay as they are, and a page set clean again is cleared again.
  f.table[3] = fr_clean(f.table[3]);
  f.st->pc = kBase;
  fr_expect_syscall(&f, 0);
  CHECK_EQ(fr_is_clean(&f, 3), false);
  CHECK_EQ(fr_is_clean(&f, 2), true);
  for (int page = 0; page < 10; page++) f.table[page] = fr_frame(&f, page);
  fr_free(&f);
}

TEST_CASE("test_map_frames_checks_its_arguments_and_is_the_one_region_of_its_engine") {
  const uint32_t rwx = ARMU_PROT_R | ARMU_PROT_W | ARMU_PROT_X, rw = ARMU_PROT_R | ARMU_PROT_W;
  armu_config cfg = ARMU_CONFIG_INIT; cfg.code_chunk_insns = g_code_chunk;
  armu_engine *e;
  static void *table[kFrPages], *other[kFrPages];
  REQUIRE_EQ(armu_engine_new(&cfg, &e), ARMU_OK);
  CHECK_EQ(armu_mem_map_frames(NULL, kBase, kFrPage, table, rwx), ARMU_ERR_ARG);
  CHECK_EQ(armu_mem_map_frames(e, kBase, kFrPage, NULL, rwx), ARMU_ERR_ARG);
  CHECK_EQ(armu_mem_map_frames(e, kBase + 8, kFrPage, table, rwx), ARMU_ERR_ARG);
  CHECK_EQ(armu_mem_map_frames(e, kBase, kFrPage + 8, table, rwx), ARMU_ERR_ARG);
  CHECK_EQ(armu_mem_map_frames(e, kBase, 0, table, rwx), ARMU_ERR_ARG);
  // every page is readable and writable
  CHECK_EQ(armu_mem_map_frames(e, kBase, kFrPage, table, 0), ARMU_ERR_ARG);
  CHECK_EQ(armu_mem_map_frames(e, kBase, kFrPage, table, ARMU_PROT_R), ARMU_ERR_ARG);
  CHECK_EQ(armu_mem_map_frames(e, kBase, kFrPage, table, ARMU_PROT_R | ARMU_PROT_X), ARMU_ERR_ARG);
  CHECK_EQ(armu_mem_map_frames(e, kBase, kFrPage, table, rwx | 16), ARMU_ERR_ARG);
  // the region ends below 2^55, as a direct region
  CHECK_EQ(armu_mem_map_frames(e, (1ull << 55) - kFrPage, kFrPage, table, rwx), ARMU_ERR_ARG);
  CHECK_EQ(armu_mem_map_frames(e, ~0ull - kFrPage + 1, kFrPage, table, rwx), ARMU_ERR_ARG);
  // not over a mapping or the hostcall region
  REQUIRE_EQ(armu_mem_map(e, kBase + 2 * kFrPage, kFrPage, rw, NULL), ARMU_OK);
  CHECK_EQ(armu_mem_map_frames(e, kBase, kFrPages * kFrPage, table, rwx), ARMU_ERR_ARG);
  REQUIRE_EQ(armu_mem_unmap(e, kBase + 2 * kFrPage, kFrPage), ARMU_OK);
  REQUIRE_EQ(armu_engine_set_hostcall_region(e, kBase + kFrPage, 16), ARMU_OK);
  CHECK_EQ(armu_mem_map_frames(e, kBase, kFrPages * kFrPage, table, rwx), ARMU_ERR_ARG);
  REQUIRE_EQ(armu_engine_set_hostcall_region(e, kHost, kHostSize), ARMU_OK);
  REQUIRE_EQ(armu_mem_map_frames(e, kBase, kFrPages * kFrPage, table, rw), ARMU_OK);
  // the same call again changes nothing; the region is not replaced, grown or joined by a direct region
  REQUIRE_EQ(armu_mem_map_frames(e, kBase, kFrPages * kFrPage, table, rw), ARMU_OK);
  CHECK_EQ(armu_mem_map_frames(e, kBase, kFrPages * kFrPage, other, rw), ARMU_ERR_ARG);
  CHECK_EQ(armu_mem_map_frames(e, kBase, kFrPages * kFrPage, table, rwx), ARMU_ERR_ARG);
  CHECK_EQ(armu_mem_map_frames(e, kBase, kFrPages * kFrPage, table, rw | ARMU_FRAMES_CLEAN_BIT), ARMU_ERR_ARG);
  CHECK_EQ(armu_mem_map_frames(e, kBase, (kFrPages - 1) * kFrPage, table, rw), ARMU_ERR_ARG);
  static char block[4096];
  CHECK_EQ(armu_mem_map_direct(e, kBase, kFrPage, block, rw), ARMU_ERR_ARG);
  CHECK_EQ(armu_mem_map_direct(e, 0x900000, kFrPage, block, rw), ARMU_ERR_ARG);
  // the page map stays outside it
  CHECK_EQ(armu_mem_map(e, kBase + kFrPage, kFrPage, rw, NULL), ARMU_ERR_ARG);
  CHECK_EQ(armu_mem_unmap(e, kBase, kFrPage), ARMU_ERR_ARG);
  CHECK_EQ(armu_mem_protect(e, kBase, kFrPage, rw), ARMU_ERR_ARG);
  REQUIRE_EQ(armu_mem_map(e, kBase + kFrPages * kFrPage, kFrPage, rw, NULL), ARMU_OK);
  // an access across the end of the region into a mapping, and one across a page without a frame into it
  uint64_t v = 0x0102030405060708ull, back = 0;
  CHECK_EQ(armu_mem_read(e, kBase + kFrPages * kFrPage - 4, &back, 8), ARMU_ERR_NO_FRAME);  // the last page has no frame yet
  table[kFrPages - 1] = aligned_alloc(4096, 4096);
  memset(table[kFrPages - 1], 0, 4096);
  REQUIRE_EQ(armu_mem_write(e, kBase + kFrPages * kFrPage - 4, &v, 8), ARMU_OK);
  REQUIRE_EQ(armu_mem_read(e, kBase + kFrPages * kFrPage - 4, &back, 8), ARMU_OK);
  CHECK_EQ(back, v);
  // made without ARMU_PROT_X: no page is executable until armu_mem_region_set_exec says so
  armu_cpu *c;
  armu_event ev;
  REQUIRE_EQ(armu_cpu_new(e, &c), ARMU_OK);
  table[0] = aligned_alloc(4096, 4096);
  memset(table[0], 0, 4096);
  const uint32_t svc = kSvc0;
  REQUIRE_EQ(armu_mem_write(e, kBase, &svc, 4), ARMU_OK);
  armu_cpu_state_ptr(c)->pc = kBase;
  CHECK_EQ(armu_cpu_run(c, 0, 0, &ev), ARMU_OK);
  CHECK_EQ(ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(ev.code, ARMU_FAULT_FETCH | ARMU_FAULT_PROT);
  REQUIRE_EQ(armu_mem_region_set_exec(e, kBase, 2 * kFrPage, 1), ARMU_OK);
  CHECK_EQ(armu_cpu_run(c, 0, 0, &ev), ARMU_OK);
  CHECK_EQ(ev.kind, ARMU_EV_SYSCALL);
  armu_cpu_state_ptr(c)->pc = kBase + kFrPage;   // executable, and without a frame
  CHECK_EQ(armu_cpu_run(c, 0, 0, &ev), ARMU_OK);
  CHECK_EQ(ev.kind, ARMU_EV_NO_FRAME);
  armu_cpu_free(c);
  armu_engine_free(e);
  free(table[0]); free(table[kFrPages - 1]);
  table[0] = table[kFrPages - 1] = NULL;
  // after a direct region there is no frame region
  REQUIRE_EQ(armu_engine_new(&cfg, &e), ARMU_OK);
  REQUIRE_EQ(armu_mem_map_direct(e, kBase, kFrPage, block, rw), ARMU_OK);
  CHECK_EQ(armu_mem_map_frames(e, kBase, kFrPage, table, rw), ARMU_ERR_ARG);
  CHECK_EQ(armu_mem_map_frames(e, 0x900000, kFrPage, table, rw), ARMU_ERR_ARG);
  armu_engine_free(e);
}

// A page gets its frame while a cpu runs on another thread: the cpu finds the frame, with its bytes, at its next access to the page.
TEST_CASE("test_a_frame_given_while_a_cpu_runs_is_found_at_the_next_access" * doctest::skip(kNoHostThreads)) {
  Fr f; fr_new(&f);
  fr_give(&f, 0); fr_give(&f, 1);
  fr_put(&f, kBase, 0xf9400020);      // loop: ldr x0, [x1]      the flag, in page 1
  fr_put(&f, kBase + 4, 0xb4ffffe0);  // cbz x0, loop
  fr_put(&f, kBase + 8, 0xf9400062);  // ldr x2, [x3]            page 5, which had no frame when the run began
  fr_put(&f, kBase + 12, 0xf9000062); // str x2, [x3]
  fr_put(&f, kBase + 16, kSvc0);
  f.st->x[1] = fr_page(1); f.st->x[3] = fr_page(5) + 0x100;
  int32_t run_rc;
  signal_run_start(f.e, f.st, fr_page(1) + 8);
  auto *started = (uint64_t *) (f.table[1]) + 1;
  std::thread t([&] { run_rc = armu_cpu_run(f.c, 0, 0, &f.ev); });
  wait_while([&] { return __atomic_load_n(started, __ATOMIC_ACQUIRE) == 0; });
  uint64_t *frame = (uint64_t *) aligned_alloc(4096, 4096);
  memset(frame, 0, 4096);
  frame[0x100 / 8] = 0x5005;
  __atomic_store_n(&f.table[5], (void *) frame, __ATOMIC_RELEASE);
  __atomic_store_n((uint64_t *) f.table[1], (uint64_t) 1, __ATOMIC_RELEASE);
  t.join();
  CHECK_EQ(run_rc, ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_SYSCALL);
  CHECK_EQ(f.st->x[2], 0x5005);
  fr_free(&f);
}

// A pair of integers is one access where its bytes lie in one frame and two where they lie in two: a load and a store of a pair of
// doublewords and of words (and the sign-extending load), wholly in the last bytes of page 2 and with the second element in page 3, with
// each of the two pages with or without its frame. The run ends once for each page the pair needs and lacks, the first one first, with
// no register written, and the pair is then loaded or stored whole.
TEST_CASE("test_a_pair_in_one_frame_and_across_two_frames") {
  const struct { uint32_t n, word; bool store, sign; } forms[] = {
    {8, 0xa9400c20, false, false},  // ldp x0, x3, [x1]
    {4, 0x29400c20, false, false},  // ldp w0, w3, [x1]
    {4, 0x69400c20, false, true},   // ldpsw x0, x3, [x1]
    {8, 0xa9000c20, true, false},   // stp x0, x3, [x1]
    {4, 0x29000c20, true, false}};  // stp w0, w3, [x1]
  const uint64_t elem[2] = {0x8182838485868788, 0x9192939495969798};
  for (const auto &w : forms) {
    for (int across = 0; across < 2; across++) {
      for (int have = 0; have < 4; have++) {            // bit 0: page 2 has its frame, bit 1: page 3
        for (uint32_t flags = 0; flags < 2; flags++) {  // and with ARMU_RUN_EXACT
          Fr f; fr_new(&f);
          fr_give(&f, 0);
          if (have & 1) fr_give(&f, 2);
          if (have & 2) fr_give(&f, 3);
          const uint64_t addr = fr_page(3) - (across ? w.n : 2 * w.n);
          fr_put(&f, kBase, w.word); fr_put(&f, kBase + 4, kSvc0);
          f.st->x[1] = addr;
          f.st->x[0] = w.store ? elem[0] : 0x1111; f.st->x[3] = w.store ? elem[1] : 0x3333;
          // the elements of a load that lie in the page: written when the page has its frame
          auto fill = [&](int page) {
            if (w.store) return;
            for (int k = 0; k < 2; k++)
              if ((addr + k * w.n) / kFrPage == fr_page(page) / kFrPage) REQUIRE_EQ(armu_mem_write(f.e, addr + k * w.n, &elem[k], w.n), ARMU_OK);
          };
          auto unchanged = [&] {
            if (!w.store) { CHECK_EQ(f.st->x[0], 0x1111); CHECK_EQ(f.st->x[3], 0x3333); }
          };
          if (have & 1) fill(2);
          if (have & 2) fill(3);
          const uint32_t code = w.store ? ARMU_FAULT_WRITE : ARMU_FAULT_READ;
          if (!(have & 1)) {
            fr_expect_no_frame(&f, flags, kBase, code, addr, w.n);
            unchanged();
            fr_give(&f, 2); fill(2);
          }
          if (across && !(have & 2)) {
            fr_expect_no_frame(&f, flags, kBase, code, fr_page(3), w.n);
            unchanged();
            fr_give(&f, 3); fill(3);
          }
          fr_expect_syscall(&f, flags);
          CHECK_EQ(f.st->pc, kBase + 8);
          const uint64_t mask = w.n == 8 ? ~0ull : 0xffffffffull;
          for (int k = 0; k < 2; k++) {
            uint64_t got = 0;
            if (w.store) {
              REQUIRE_EQ(armu_mem_read(f.e, addr + k * w.n, &got, w.n), ARMU_OK);
              CHECK_EQ(got, elem[k] & mask);
            } else {
              got = f.st->x[k ? 3 : 0];
              CHECK_EQ(got, w.sign ? (uint64_t) (int64_t) (int32_t) elem[k] : elem[k] & mask);
            }
          }
          if (w.store) {  // and the bytes around the pair are as they were
            uint8_t before = 1, after = 1;
            REQUIRE_EQ(armu_mem_read(f.e, addr - 1, &before, 1), ARMU_OK);
            CHECK_EQ(before, 0);
            if (across) { REQUIRE_EQ(armu_mem_read(f.e, addr + 2 * w.n, &after, 1), ARMU_OK); CHECK_EQ(after, 0); }
          }
          fr_free(&f);
        }
      }
    }
  }
}

// A pair whose second element lies behind the end of the direct region is two accesses: the first to the region, the second to the
// page map, or a fault that leaves the first element of a store written (a restart writes it again).
TEST_CASE("test_a_pair_across_the_end_of_the_direct_region") {
  Fx f; fx_new(&f);
  const uint64_t end = kBase + kSize;
  put(&f, kBase, 0xa9000c20);      // stp x0, x3, [x1]
  put(&f, kBase + 4, 0xa9401424);  // ldp x4, x5, [x1]
  put(&f, kBase + 8, 0x29000c40);  // stp w0, w3, [x2]
  put(&f, kBase + 12, 0x29401c46); // ldp w6, w7, [x2]
  f.st->x[0] = 0x1010101010101010; f.st->x[3] = 0x3030303030303030; f.st->x[1] = end - 8; f.st->x[2] = end - 4 - 16;
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_WRITE);
  CHECK_EQ(f.ev.addr, end);
  CHECK_EQ(f.ev.size, 8);
  CHECK_EQ(f.st->pc, kBase);
  CHECK_EQ(rd64(&f, end - 8), 0x1010101010101010);
  REQUIRE_EQ(armu_mem_map(f.e, end, 4096, kRW, NULL), ARMU_OK);
  f.st->x[0] = 0x1111111111111111;
  CHECK_EQ(armu_cpu_run(f.c, 2, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
  CHECK_EQ(rd64(&f, end - 8), 0x1111111111111111);
  CHECK_EQ(rd64(&f, end), 0x3030303030303030);
  CHECK_EQ(f.st->x[4], 0x1111111111111111);
  CHECK_EQ(f.st->x[5], 0x3030303030303030);
  // a pair of words that ends 12 bytes before the end of the region is one access, and one with its second word behind the end is two
  CHECK_EQ(armu_cpu_run(f.c, 2, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
  CHECK_EQ(f.st->x[6], 0x11111111);
  CHECK_EQ(f.st->x[7], 0x30303030);
  CHECK_EQ(rd64(&f, end - 4 - 16), 0x3030303011111111);
  f.st->pc = kBase + 8; f.st->x[0] = 0xa0a0a0a0; f.st->x[3] = 0xb0b0b0b0; f.st->x[2] = end - 4;
  CHECK_EQ(armu_cpu_run(f.c, 2, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
  CHECK_EQ(f.st->x[6], 0xa0a0a0a0);
  CHECK_EQ(f.st->x[7], 0xb0b0b0b0);
  CHECK_EQ(rd64(&f, end - 4), 0xb0b0b0b0a0a0a0a0);
  fx_free(&f);
}

// An atomic read-modify-write reads and writes: a direct region that grants one of the two refuses it with the fault of the other,
// and the memory is as it was.
TEST_CASE("test_an_atomic_needs_a_readable_and_writable_direct_region") {
  const struct { uint32_t prot, code; } cases[] = {
    {ARMU_PROT_R | ARMU_PROT_X, ARMU_FAULT_WRITE | ARMU_FAULT_PROT},
    {ARMU_PROT_W | ARMU_PROT_X, ARMU_FAULT_READ | ARMU_FAULT_PROT}};
  for (const auto &c : cases) {
    armu_config cfg = ARMU_CONFIG_INIT; cfg.code_chunk_insns = g_code_chunk;
    armu_engine *e; armu_cpu *cpu; armu_event ev;
    REQUIRE_EQ(armu_engine_new(&cfg, &e), ARMU_OK);
    uint64_t *mem = (uint64_t *) aligned_alloc(4096, kSize);
    memset(mem, 0, kSize);
    const uint32_t code[2] = {0xf8230020, kSvc0};  // ldadd x3, x0, [x1]
    memcpy(mem, code, sizeof code);
    mem[16] = 10;
    REQUIRE_EQ(armu_mem_map_direct(e, kBase, kSize, mem, c.prot), ARMU_OK);
    REQUIRE_EQ(armu_cpu_new(e, &cpu), ARMU_OK);
    armu_cpu_state *st = armu_cpu_state_ptr(cpu);
    st->pc = kBase; st->x[0] = 0x1111; st->x[1] = kBase + 128; st->x[3] = 5;
    CHECK_EQ(armu_cpu_run(cpu, 0, 0, &ev), ARMU_OK);
    CHECK_EQ(ev.kind, ARMU_EV_FAULT);
    CHECK_EQ(ev.code, c.code);
    CHECK_EQ(ev.addr, kBase + 128);
    CHECK_EQ(ev.size, 8);
    CHECK_EQ(st->pc, kBase);
    CHECK_EQ(st->x[0], 0x1111);
    CHECK_EQ(mem[16], 10);
    armu_cpu_free(cpu);
    armu_engine_free(e);
    free(mem);
  }
}

// ---- armu_mem_host_ptr: the host address of guest memory ----

// The guest addresses the tests take: low ones, and ones above 2^36, beyond any host address of a WebAssembly build.
static const uint64_t kHpLow = 0x400000, kHpHigh = 0x1000000000ULL;
static void *const kHpUnset = (void *) 0x1;  // what *host holds before a call, to see a failure set it to NULL

static armu_engine *hp_engine(void) {
  armu_config cfg = ARMU_CONFIG_INIT; cfg.code_chunk_insns = g_code_chunk;
  armu_engine *e = NULL;
  REQUIRE_EQ(armu_engine_new(&cfg, &e), ARMU_OK);
  return e;
}
// The code of armu_mem_host_ptr; *host is NULL after a failure.
static int32_t hp(armu_engine *e, uint64_t addr, uint64_t size, void **host) {
  *host = kHpUnset;
  const int32_t rc = armu_mem_host_ptr(e, addr, size, host);
  if (rc != ARMU_OK) CHECK_EQ(*host, (void *) NULL);
  return rc;
}

TEST_CASE("test_host_ptr_refuses_a_null_argument_size_0_and_an_overflowing_range") {
  armu_engine *e = hp_engine();
  REQUIRE_EQ(armu_mem_map(e, kHpLow, 4096, kRW, NULL), ARMU_OK);
  void *host = kHpUnset;
  CHECK_EQ(armu_mem_host_ptr(NULL, kHpLow, 8, &host), ARMU_ERR_ARG);
  CHECK_EQ(host, (void *) NULL);
  CHECK_EQ(armu_mem_host_ptr(e, kHpLow, 8, NULL), ARMU_ERR_ARG);
  CHECK_EQ(hp(e, kHpLow, 0, &host), ARMU_ERR_ARG);
  CHECK_EQ(hp(e, ~0ULL - 7, 16, &host), ARMU_ERR_ARG);
  CHECK_EQ(hp(e, 4096, ~0ULL, &host), ARMU_ERR_ARG);
  // A range may end at 2^64.
  REQUIRE_EQ(armu_mem_map(e, 0ULL - 4096, 4096, 0, NULL), ARMU_OK);
  CHECK_EQ(hp(e, 0ULL - 4096, 4096, &host), ARMU_OK);
  CHECK_NE(host, (void *) NULL);
  armu_engine_free(e);
}

// The direct region is one range: a range inside it has the host address that the region's host memory gives it; a range that leaves it is
// unmapped where nothing follows and spans two ranges where a page of the page map follows.
TEST_CASE("test_host_ptr_of_the_direct_region") {
  for (const uint64_t lo : {kHpLow, kHpHigh}) {
    CAPTURE(lo);
    armu_engine *e = hp_engine();
    const uint64_t size = 0x10000;
    uint8_t *mem = (uint8_t *) aligned_alloc(4096, size);
    memset(mem, 0, size);
    REQUIRE_EQ(armu_mem_map_direct(e, lo, size, mem, ARMU_PROT_R | ARMU_PROT_X), ARMU_OK);
    void *host = NULL;
    CHECK_EQ(hp(e, lo + 0x10, 16, &host), ARMU_OK);
    CHECK_EQ(host, (void *) (mem + 0x10));
    CHECK_EQ(hp(e, lo, size, &host), ARMU_OK);
    CHECK_EQ(host, (void *) mem);
    CHECK_EQ(hp(e, lo + size - 1, 1, &host), ARMU_OK);
    CHECK_EQ(host, (void *) (mem + size - 1));
    // It ignores prot: the region is not writable, and a store through the pointer is read back.
    const uint64_t v = 0x1122334455667788ULL;
    CHECK_EQ(hp(e, lo + 0x100, 8, &host), ARMU_OK);
    memcpy(host, &v, 8);
    uint64_t back = 0;
    CHECK_EQ(armu_mem_read(e, lo + 0x100, &back, 8), ARMU_OK);
    CHECK_EQ(back, v);
    CHECK_EQ(hp(e, lo + size - 8, 16, &host), ARMU_ERR_UNMAPPED);
    CHECK_EQ(hp(e, lo - 8, 16, &host), ARMU_ERR_UNMAPPED);
    REQUIRE_EQ(armu_mem_map(e, lo + size, 4096, kRW, NULL), ARMU_OK);
    CHECK_EQ(hp(e, lo + size - 8, 16, &host), ARMU_ERR_ARG);
    CHECK_EQ(hp(e, lo + size - 8, 8 + 4096 + 1, &host), ARMU_ERR_UNMAPPED);
    armu_engine_free(e);
    free(mem);
  }
}

// Maps of the caller's memory whose guest and host addresses both continue are one range, whatever their prot; memory that does not
// continue, and memory of the engine of another map, is another range.
TEST_CASE("test_host_ptr_of_the_page_map") {
  for (const uint64_t at : {kHpLow, kHpHigh}) {
    CAPTURE(at);
    armu_engine *e = hp_engine();
    uint8_t *mem = (uint8_t *) aligned_alloc(4096, 3 * 4096);
    uint8_t *other = (uint8_t *) aligned_alloc(4096, 4096);
    memset(mem, 0, 3 * 4096);
    REQUIRE_EQ(armu_mem_map(e, at, 4096, kRW, mem), ARMU_OK);
    REQUIRE_EQ(armu_mem_map(e, at + 4096, 4096, ARMU_PROT_R, mem + 4096), ARMU_OK);
    REQUIRE_EQ(armu_mem_map(e, at + 2 * 4096, 4096, kRW, other), ARMU_OK);
    void *host = NULL;
    CHECK_EQ(hp(e, at + 8, 8, &host), ARMU_OK);
    CHECK_EQ(host, (void *) (mem + 8));
    CHECK_EQ(hp(e, at + 4000, 200, &host), ARMU_OK);
    CHECK_EQ(host, (void *) (mem + 4000));
    CHECK_EQ(hp(e, at, 2 * 4096, &host), ARMU_OK);
    CHECK_EQ(host, (void *) mem);
    CHECK_EQ(hp(e, at + 2 * 4096 - 8, 16, &host), ARMU_ERR_ARG);
    CHECK_EQ(hp(e, at + 2 * 4096, 4096, &host), ARMU_OK);
    CHECK_EQ(host, (void *) other);
    CHECK_EQ(hp(e, at + 3 * 4096 - 8, 16, &host), ARMU_ERR_UNMAPPED);
    CHECK_EQ(hp(e, at - 1, 2, &host), ARMU_ERR_UNMAPPED);
    // Memory of the engine, also without permissions: one range per map, which a store through the pointer reaches.
    const uint64_t own = at + 0x10000;
    REQUIRE_EQ(armu_mem_map(e, own, 2 * 4096, 0, NULL), ARMU_OK);
    REQUIRE_EQ(armu_mem_map(e, own + 2 * 4096, 4096, 0, NULL), ARMU_OK);
    CHECK_EQ(hp(e, own, 2 * 4096, &host), ARMU_OK);
    REQUIRE_NE(host, (void *) NULL);
    const uint64_t v = 0x0102030405060708ULL;
    memcpy((uint8_t *) host + 4092, &v, 8);
    uint64_t back = 0;
    CHECK_EQ(armu_mem_read(e, own + 4092, &back, 8), ARMU_OK);
    CHECK_EQ(back, v);
    CHECK_EQ(hp(e, own + 2 * 4096 - 8, 16, &host), ARMU_ERR_ARG);
    // A protect splits the engine's map in two of one allocation, which are still one range.
    REQUIRE_EQ(armu_mem_protect(e, own + 4096, 4096, ARMU_PROT_R), ARMU_OK);
    void *whole = NULL;
    CHECK_EQ(hp(e, own, 2 * 4096, &whole), ARMU_OK);
    CHECK_EQ(hp(e, own + 4092, 8, &host), ARMU_OK);
    CHECK_EQ(host, (void *) ((uint8_t *) whole + 4092));
    REQUIRE_EQ(armu_mem_unmap(e, at + 4096, 4096), ARMU_OK);
    CHECK_EQ(hp(e, at, 2 * 4096, &host), ARMU_ERR_UNMAPPED);
    armu_engine_free(e);
    free(mem);
    free(other);
  }
}

// A frame region: a range lies in one page with a frame. With the clean bit, the call clears the bit of the page, as a store would.
TEST_CASE("test_host_ptr_of_the_frame_region") {
  for (const uint64_t lo : {kHpLow, kHpHigh}) {
    for (const bool clean : {false, true}) {
      CAPTURE(lo);
      CAPTURE(clean);
      armu_engine *e = hp_engine();
      void *table[4] = {NULL, NULL, NULL, NULL};
      void *frames[2];
      for (int k = 0; k < 2; k++) {
        frames[k] = aligned_alloc(4096, 4096);
        memset(frames[k], 0, 4096);
        table[k] = clean ? (void *) ((uintptr_t) frames[k] | 1) : frames[k];
      }
      REQUIRE_EQ(armu_mem_map_frames(e, lo, 4 * 4096, table, kRW | (clean ? ARMU_FRAMES_CLEAN_BIT : 0)), ARMU_OK);
      void *host = NULL;
      // Two pages, both with frames, refused; a failure leaves the clean bits.
      CHECK_EQ(hp(e, lo + 4096 - 8, 16, &host), ARMU_ERR_ARG);
      CHECK_EQ(hp(e, lo + 2 * 4096, 8, &host), ARMU_ERR_NO_FRAME);
      CHECK_EQ(hp(e, lo + 4096 - 8, 16 + 4096, &host), ARMU_ERR_NO_FRAME);
      CHECK_EQ(hp(e, lo + 4 * 4096 - 8, 16, &host), ARMU_ERR_NO_FRAME);
      CHECK_EQ(hp(e, lo - 8, 16, &host), ARMU_ERR_UNMAPPED);
      CHECK_EQ(table[0], clean ? (void *) ((uintptr_t) frames[0] | 1) : frames[0]);
      CHECK_EQ(table[1], clean ? (void *) ((uintptr_t) frames[1] | 1) : frames[1]);
      CHECK_EQ(hp(e, lo + 16, 32, &host), ARMU_OK);
      CHECK_EQ(host, (void *) ((uint8_t *) frames[0] + 16));
      CHECK_EQ(hp(e, lo + 4096, 4096, &host), ARMU_OK);
      CHECK_EQ(host, frames[1]);
      CHECK_EQ(table[0], frames[0]);
      CHECK_EQ(table[1], frames[1]);
      // A page given its frame later.
      void *late = aligned_alloc(4096, 4096);
      memset(late, 0, 4096);
      __atomic_store_n(&table[3], late, __ATOMIC_RELEASE);
      CHECK_EQ(hp(e, lo + 4 * 4096 - 8, 8, &host), ARMU_OK);
      CHECK_EQ(host, (void *) ((uint8_t *) late + 4096 - 8));
      armu_engine_free(e);
      free(frames[0]);
      free(frames[1]);
      free(late);
    }
  }
}

// A memory hook may take the host address of the access it is told of, as it may read it.
struct HpSeen {
  armu_engine *e;
  int32_t rc;
  void *host;
};
static void hp_hook(void *user, armu_cpu *, uint32_t, uint64_t addr, uint32_t size, uint64_t) {
  HpSeen *w = (HpSeen *) user;
  w->rc = armu_mem_host_ptr(w->e, addr, size, &w->host);
}
TEST_CASE("test_host_ptr_from_a_memory_hook") {
  Fx f; fx_new(&f);
  uint8_t *mem = (uint8_t *) aligned_alloc(4096, 4096);
  memset(mem, 0, 4096);
  REQUIRE_EQ(armu_mem_map(f.e, kHpHigh, 4096, kRW, mem), ARMU_OK);
  HpSeen w = {f.e, -1, NULL};
  REQUIRE_EQ(armu_mem_set_hook(f.e, hp_hook, &w), ARMU_OK);
  put(&f, kBase, 0xf9400422);  // ldr x2, [x1, #8]
  f.st->x[1] = kHpHigh;
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_MEM_HOOK | ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
  CHECK_EQ(w.rc, ARMU_OK);
  CHECK_EQ(w.host, (void *) (mem + 8));
  REQUIRE_EQ(armu_mem_set_hook(f.e, NULL, NULL), ARMU_OK);
  fx_free(&f);
  free(mem);
}

// ---- instruction forms no other test runs, and what the event text, the memory hook and the exclusive monitor show at their edges ----

// ldr (literal) in each of its forms: a word, a doubleword, a sign-extended word, the three SIMD&FP sizes, a target before the instruction,
// the zero register as destination, and prfm (literal), which touches nothing. The address is that of the instruction plus the offset.
TEST_CASE("test_ldr_literal_loads_each_size_from_an_offset_of_pc") {
  Fx f; fx_new(&f);
  const uint32_t code[9] = {0x18000201,   // ldr w1, . + 0x40
                            0x580001e2,   // ldr x2, . + 0x3c
                            0x980001e3,   // ldrsw x3, . + 0x3c: the word at 0x44
                            0x1c0001a4,   // ldr s4, . + 0x34
                            0x5c000185,   // ldr d5, . + 0x30
                            0x9c000166,   // ldr q6, . + 0x2c
                            0xd8100000,   // prfm pldl1keep, . + 0x20000: outside the region, and no fault
                            0x58ffff67,   // ldr x7, . - 20: the words at 8 and 12
                            0x1800011f};  // ldr wzr, . + 0x20
  REQUIRE_EQ(armu_mem_write(f.e, kBase, code, sizeof code), ARMU_OK);
  put64(&f, kBase + 0x40, 0x8877665544332211ULL);
  put64(&f, kBase + 0x48, 0xffeeddccbbaa9900ULL);
  for (int r = 0; r < 8; r++) { f.st->x[r] = ~0ULL; memset(f.st->v[r], 0xff, 16); }
  run_words(&f, 9);
  CHECK_EQ(f.st->x[1], 0x44332211);
  CHECK_EQ(f.st->x[2], 0x8877665544332211ULL);
  CHECK_EQ(f.st->x[3], 0xffffffff88776655ULL);
  CHECK_EQ(vlo(&f, 4), 0x44332211);
  CHECK_EQ(vhi(&f, 4), 0);
  CHECK_EQ(vlo(&f, 5), 0x8877665544332211ULL);
  CHECK_EQ(vhi(&f, 5), 0);
  CHECK_EQ(vlo(&f, 6), 0x8877665544332211ULL);
  CHECK_EQ(vhi(&f, 6), 0xffeeddccbbaa9900ULL);
  CHECK_EQ(f.st->x[7], 0x1c0001a4980001e3ULL);
  CHECK_EQ(f.st->pc, kBase + 36);
  fx_free(&f);
}

// A literal outside mapped memory faults with the address and the size of the load, and writes no register.
TEST_CASE("test_ldr_literal_outside_mapped_memory_faults_with_its_size") {
  const struct { uint32_t word; uint32_t size; } cases[5] = {
    {0x18100000, 4}, {0x58100000, 8}, {0x98100000, 4}, {0x5c100000, 8}, {0x9c100000, 16}};  // ldr w0 / x0 / ldrsw x0 / d0 / q0, . + 0x20000
  for (const auto &c : cases) {
    Fx f; fx_new(&f);
    put(&f, kBase, c.word);
    f.st->x[0] = 0x1111; memset(f.st->v[0], 0x22, 16);
    CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
    CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
    CHECK_EQ(f.ev.code, ARMU_FAULT_READ);
    CHECK_EQ(f.ev.addr, kBase + 0x20000);
    CHECK_EQ(f.ev.size, c.size);
    CHECK_EQ(f.st->pc, kBase);
    CHECK_EQ(f.st->x[0], 0x1111);
    CHECK_EQ(vlo(&f, 0), 0x2222222222222222ULL);
    fx_free(&f);
  }
}

// rev, rev16 and rev32 in both register widths.
TEST_CASE("test_rev_rev16_and_rev32_reverse_bytes_in_their_units") {
  Fx f; fx_new(&f);
  const uint32_t code[5] = {0x5ac00820,   // rev w0, w1
                            0xdac00c22,   // rev x2, x1
                            0x5ac00423,   // rev16 w3, w1
                            0xdac00424,   // rev16 x4, x1
                            0xdac00825};  // rev32 x5, x1
  REQUIRE_EQ(armu_mem_write(f.e, kBase, code, sizeof code), ARMU_OK);
  f.st->x[0] = ~0ULL; f.st->x[3] = ~0ULL;
  f.st->x[1] = 0x0123456789abcdefULL;
  run_words(&f, 5);
  CHECK_EQ(f.st->x[0], 0xefcdab89);
  CHECK_EQ(f.st->x[2], 0xefcdab8967452301ULL);
  CHECK_EQ(f.st->x[3], 0xab89efcd);
  CHECK_EQ(f.st->x[4], 0x23016745ab89efcdULL);
  CHECK_EQ(f.st->x[5], 0x67452301efcdab89ULL);
  fx_free(&f);
}

// clrex forgets the address the load-exclusive marked: the store-exclusive after it stores nothing.
TEST_CASE("test_clrex_clears_the_exclusive_monitor") {
  Fx f; fx_new(&f);
  const uint32_t code[3] = {0xc85f7c20,   // ldxr x0, [x1]
                            0xd503305f,   // clrex
                            0xc8027c23};  // stxr w2, x3, [x1]
  REQUIRE_EQ(armu_mem_write(f.e, kBase, code, sizeof code), ARMU_OK);
  put64(&f, kBase + 0x100, 7);
  f.st->x[1] = kBase + 0x100; f.st->x[3] = 9; f.st->x[2] = 0;
  run_words(&f, 3);
  CHECK_EQ(f.st->x[0], 7);
  CHECK_EQ(f.st->x[2], 1);
  CHECK_EQ(mem64(&f, kBase + 0x100), 7);
  fx_free(&f);
}

TEST_CASE("test_strerror_names_every_code") {
  CHECK_EQ(std::string(armu_strerror(ARMU_OK)), "ok");
  CHECK_EQ(std::string(armu_strerror(ARMU_ERR_ARG)), "bad argument");
  CHECK_EQ(std::string(armu_strerror(ARMU_ERR_SIZE)), "structure size not accepted");
  CHECK_EQ(std::string(armu_strerror(ARMU_ERR_NOMEM)), "out of memory");
  CHECK_EQ(std::string(armu_strerror(ARMU_ERR_BUSY)), "busy");
  CHECK_EQ(std::string(armu_strerror(ARMU_ERR_UNIMPL)), "not implemented");
  CHECK_EQ(std::string(armu_strerror(ARMU_ERR_UNMAPPED)), "address range not mapped");
  CHECK_EQ(std::string(armu_strerror(ARMU_ERR_NO_FRAME)), "a page of the address range has no frame");
  CHECK_EQ(std::string(armu_strerror(ARMU_ERR_FORMAT)), "malformed file or snapshot");
  CHECK_EQ(std::string(armu_strerror(ARMU_ERR_STATE)), "not allowed in this state");
  CHECK_EQ(std::string(armu_strerror(ARMU_ERR_HOST)), "a host function failed");
  CHECK_EQ(std::string(armu_strerror(-99)), "unknown error");
  CHECK_EQ(std::string(armu_strerror(1)), "unknown error");
}

// The event of an undefined instruction names the word the cpu decoded. A guest that stores another word over it in the direct region,
// where a store drops no decoded code, and runs into it without ic ivau runs the old one: the event must not name the new word, which
// did not run, nor call the old one a gap of the decoder.
TEST_CASE("test_an_undefined_event_names_the_word_that_was_decoded") {
  Fx f; fx_new(&f);
  char text[96], first[96];
  put(&f, kBase, 0xb9000083);      // str w3, [x4]
  put(&f, kBase + 4, 0x00000000);  // udf #0
  f.st->x[3] = 0xd503201f;         // nop
  f.st->x[4] = kBase + 4;
  f.st->pc = kBase + 4;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_UNDEFINED);
  CHECK_EQ(f.ev.insn, 0);
  armu_event_text(f.c, first, sizeof first);
  f.st->pc = kBase;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_UNDEFINED);
  CHECK_EQ(f.st->pc, kBase + 4);
  CHECK_EQ(f.ev.insn, 0);          // the word that ran, not the nop that memory holds now
  uint32_t now = 0;
  REQUIRE_EQ(armu_mem_read(f.e, kBase + 4, &now, 4), ARMU_OK);
  CHECK_EQ(now, 0xd503201f);
  armu_event_text(f.c, text, sizeof text);
  CHECK_EQ(std::string(text), first);
  CHECK_EQ(strstr(text, "undecodable") == NULL, 1);
  // once the code is invalidated, the nop runs
  REQUIRE_EQ(armu_code_invalidate(f.e, kBase + 4, 4), ARMU_OK);
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.st->pc, kBase + 8);   // the zero word behind it
  fx_free(&f);
}

// ic ivau ignores the top byte of its address, as the check of that address does: a guest that flushes through a tagged pointer runs
// the code it wrote, not the code that was decoded before.
TEST_CASE("test_ic_ivau_with_a_tagged_address_drops_the_code_at_the_address_without_the_tag") {
  Fx f; fx_new(&f);
  const uint64_t target = kBase + 0x1000;
  const uint32_t code[3] = {0xb9000062,   // str w2, [x3]
                            0xd50b7525,   // ic ivau, x5
                            0xd61f0060};  // br x3
  REQUIRE_EQ(armu_mem_write(f.e, kBase, code, sizeof code), ARMU_OK);
  put(&f, target, 0xd2800021);      // movz x1, #1
  put(&f, target + 4, 0xd4000001);  // svc #0
  f.st->pc = target;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);   // decodes the target
  CHECK_EQ(f.st->x[1], 1);
  f.st->pc = kBase;
  f.st->x[2] = 0xd2800041;          // movz x1, #2
  f.st->x[3] = target;
  f.st->x[5] = 0x0100000000000000ULL | target;
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_SYSCALL);
  CHECK_EQ(f.st->x[1], 2);
  fx_free(&f);
}

// A store-exclusive whose monitor does not hold its address stores nothing, and the memory hook hears of no write; it still faults where
// the store would. With the monitor it is reported once, before it stores. Cache maintenance by address reads nothing and is not reported.
TEST_CASE("test_the_hook_hears_of_a_store_exclusive_only_when_its_monitor_holds_the_address") {
  Fx f; fx_new(&f);
  Seen w; memset(&w, 0, sizeof w); w.e = f.e;
  REQUIRE_EQ(armu_mem_map(f.e, kPg, 4096, kRW, NULL), ARMU_OK);
  REQUIRE_EQ(armu_mem_map(f.e, kPg + 4096, 4096, ARMU_PROT_R, NULL), ARMU_OK);
  REQUIRE_EQ(armu_mem_set_hook(f.e, hook_cb, &w), ARMU_OK);
  const uint32_t code[6] = {0xc8027c23,   // stxr w2, x3, [x1]: no monitor
                            0xc8221023,   // stxp w2, x3, x4, [x1]: no monitor
                            0xd50b7b21,   // dc cvau, x1
                            0xc85f7c20,   // ldxr x0, [x1]
                            0xc8027c23,   // stxr w2, x3, [x1]
                            0xc8027cc3};  // stxr w2, x3, [x6]: no monitor, and a page that is only readable
  REQUIRE_EQ(armu_mem_write(f.e, kBase, code, sizeof code), ARMU_OK);
  f.st->x[1] = kPg + 16; f.st->x[3] = 0x55; f.st->x[4] = 0x66; f.st->x[6] = kPg + 4096; f.st->x[2] = 7;
  CHECK_EQ(armu_cpu_run(f.c, 3, ARMU_RUN_MEM_HOOK | ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
  CHECK_EQ(w.calls, 0);
  CHECK_EQ(f.st->x[2], 1);
  CHECK_EQ(rd64(&f, kPg + 16), 0);
  CHECK_EQ(rd64(&f, kPg + 24), 0);
  CHECK_EQ(armu_cpu_run(f.c, 2, ARMU_RUN_MEM_HOOK | ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(w.calls, 2);
  CHECK_EQ(w.kind[0], ARMU_MEM_HOOK_READ);
  CHECK_EQ(w.kind[1], ARMU_MEM_HOOK_WRITE);
  CHECK_EQ(w.addr[1], kPg + 16);
  CHECK_EQ(w.size[1], 8);
  CHECK_EQ(w.value[1], 0x55);
  CHECK_EQ(w.mem[1], 0);            // before the store
  CHECK_EQ(f.st->x[2], 0);
  CHECK_EQ(rd64(&f, kPg + 16), 0x55);
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_MEM_HOOK | ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_WRITE | ARMU_FAULT_PROT);
  CHECK_EQ(f.ev.addr, kPg + 4096);
  CHECK_EQ(w.calls, 2);
  fx_free(&f);
}

// The hook reads what the instructions before the access wrote in the same run, through a load and through an instruction class (LSE), and
// the run goes on from its own registers after the calls.
struct Regs3 { int calls; uint64_t pc[4], x0[4]; uint8_t v1[4]; };
static void regs_cb(void *user, armu_cpu *c, uint32_t, uint64_t, uint32_t, uint64_t) {
  Regs3 *r = (Regs3 *) user;
  const armu_cpu_state *st = armu_cpu_state_ptr(c);
  if (r->calls < 4) { r->pc[r->calls] = st->pc; r->x0[r->calls] = st->x[0]; r->v1[r->calls] = st->v[1][0]; }
  r->calls++;
}
TEST_CASE("test_the_hook_reads_the_registers_the_run_wrote_before_the_access") {
  Fx f; fx_new(&f);
  Regs3 r; memset(&r, 0, sizeof r);
  REQUIRE_EQ(armu_mem_map(f.e, kPg, 4096, kRW, NULL), ARMU_OK);
  REQUIRE_EQ(armu_mem_set_hook(f.e, regs_cb, &r), ARMU_OK);
  const uint64_t one = 1;
  REQUIRE_EQ(armu_mem_write(f.e, kPg, &one, 8), ARMU_OK);
  const uint32_t code[6] = {0xd2800aa0,   // movz x0, #0x55
                            0x2f00e421,   // movi d1, #0xff
                            0xf9400022,   // ldr x2, [x1]
                            0x91000400,   // add x0, x0, #1
                            0xf8200023,   // ldadd x0, x3, [x1]: a read and a write
                            0xd4000001};  // svc #0
  REQUIRE_EQ(armu_mem_write(f.e, kBase, code, sizeof code), ARMU_OK);
  f.st->pc = kBase; f.st->x[1] = kPg;
  CHECK_EQ(armu_cpu_run(f.c, 0, ARMU_RUN_MEM_HOOK, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_SYSCALL);
  CHECK_EQ(r.calls, 3);
  CHECK_EQ(r.pc[0], kBase + 8);
  CHECK_EQ(r.x0[0], 0x55);
  CHECK_EQ(r.v1[0], 0xff);
  CHECK_EQ(r.pc[1], kBase + 16);
  CHECK_EQ(r.x0[1], 0x56);
  CHECK_EQ(r.pc[2], kBase + 16);
  CHECK_EQ(r.x0[2], 0x56);
  CHECK_EQ(f.st->pc, kBase + 24);
  CHECK_EQ(f.st->x[2], 1);
  CHECK_EQ(f.st->x[3], 1);
  CHECK_EQ(f.st->v[1][0], 0xff);
  CHECK_EQ(mem64(&f, kPg), 0x57);
  fx_free(&f);
}

// armu_cpu_clear_exclusive and armu_event_text on a cpu that runs, here from its own hook callback, do nothing and give the empty text:
// the monitor and the text are the run's.
struct InRun { int calls; size_t text_len; char text[32]; };
static void in_run_cb(void *user, armu_cpu *c, uint32_t, uint64_t, uint32_t, uint64_t) {
  InRun *r = (InRun *) user;
  r->calls++;
  armu_cpu_clear_exclusive(c);
  r->text_len = armu_event_text(c, r->text, sizeof r->text);
}
TEST_CASE("test_clear_exclusive_and_event_text_do_nothing_on_a_cpu_that_runs") {
  Fx f; fx_new(&f);
  InRun r; memset(&r, 0, sizeof r); r.text[0] = 'x';
  char text[32];
  REQUIRE_EQ(armu_mem_map(f.e, kPg, 4096, kRW, NULL), ARMU_OK);
  REQUIRE_EQ(armu_mem_set_hook(f.e, in_run_cb, &r), ARMU_OK);
  put(&f, kBase, 0x00000000);       // udf #0: a fault, so that the cpu has a text
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(armu_event_text(f.c, text, sizeof text) != 0, 1);
  const uint32_t code[3] = {0xc85f7c20,   // ldxr x0, [x1]: the direct region, no call
                            0xf94000a4,   // ldr x4, [x5]: the page map, and the callback
                            0xc8027c23};  // stxr w2, x3, [x1]
  REQUIRE_EQ(armu_mem_write(f.e, kBase, code, sizeof code), ARMU_OK);
  f.st->pc = kBase; f.st->x[1] = kBase + 0x100; f.st->x[5] = kPg; f.st->x[3] = 9; f.st->x[2] = 7;
  CHECK_EQ(armu_cpu_run(f.c, 3, ARMU_RUN_MEM_HOOK | ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(r.calls, 1);
  CHECK_EQ(r.text_len, 0);
  CHECK_EQ(r.text[0], 0);
  CHECK_EQ(f.st->x[2], 0);          // the monitor was kept: the store-exclusive stored
  CHECK_EQ(mem64(&f, kBase + 0x100), 9);
  // outside the run the call clears the monitor
  f.st->pc = kBase;
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  armu_cpu_clear_exclusive(f.c);
  f.st->pc = kBase + 8;
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.st->x[2], 1);
  fx_free(&f);
}

// test_1000_separate_maps_keep_the_memory_bounded while a cpu runs a loop of taken branches, which is a cpu that passes a check point
// only when it is told to. A map does not wait for it; it sends it through a check point, and the maps after that free the layouts the
// cpu has left. Kept for as long as the cpu runs, the layouts of 1000 maps are 24 MB.
TEST_CASE("test_1000_separate_maps_under_a_running_cpu_keep_the_memory_bounded" * doctest::skip(kNoHostThreads)) {
  Fx f; fx_new(&f);
  const uint64_t n = 1000, more = 200;
  uint64_t *mem = (uint64_t *) aligned_alloc(4096, (n + more) * 4096);
  const uint32_t code[3] = {0x91000400,   // add x0, x0, #1
                            0xf9000020,   // str x0, [x1]
                            0x17fffffe};  // b . - 8
  REQUIRE_EQ(armu_mem_write(f.e, kBase, code, sizeof code), ARMU_OK);
  f.st->x[1] = kBase + 0x800;
  armu_event ev;
  armu_cpu *c = f.c;
  std::thread t([c, &ev] { armu_cpu_run(c, 0, 0, &ev); });
  auto *iterations = (uint64_t *) ((char *) f.mem + 0x800);
  wait_while([&] { return __atomic_load_n(iterations, __ATOMIC_RELAXED) == 0; });
  size_t warm = 0;
  for (uint64_t k = 0; k < n; k++) {
    REQUIRE_EQ(armu_mem_map(f.e, kPg + k * 8192, 4096, ARMU_PROT_R, mem + k * 512), ARMU_OK);
    if (k == 9) warm = allocated();
  }
  const size_t limit = warm + 3 * (n + more) * 64;   // an extent is 48 bytes
  uint64_t k = n;
  while (k < n + more && allocated() > limit) {
    const auto previous = __atomic_load_n(iterations, __ATOMIC_RELAXED);
    wait_while([&] { return __atomic_load_n(iterations, __ATOMIC_RELAXED) == previous; });
    REQUIRE_EQ(armu_mem_map(f.e, kPg + k * 8192, 4096, ARMU_PROT_R, mem + k * 512), ARMU_OK);
    k++;
  }
  CHECK_LE(allocated(), limit);
  armu_cpu_request_stop(f.c);
  t.join();
  CHECK_EQ(ev.kind, ARMU_EV_YIELD);
  CHECK_EQ(ev.code, ARMU_YIELD_STOP_REQUEST);
  fx_free(&f);
  free(mem);
}

static void frame_record(Fx *f, uint64_t fp, uint64_t prev, uint64_t lr) { put64(f, fp, prev); put64(f, fp + 8, lr); }

TEST_CASE("test_call_chain_follows_frame_records_to_a_zero_frame_pointer") {
  Fx f; fx_new(&f);
  frame_record(&f, kBase + 0x1000, kBase + 0x1100, kBase + 0x204);
  frame_record(&f, kBase + 0x1100, kBase + 0x1200, kBase + 0x304);
  frame_record(&f, kBase + 0x1200, 0, kBase + 0x404);
  f.st->pc = kBase + 0x100;
  f.st->x[29] = kBase + 0x1000;
  uint64_t chain[8] = {0};
  size_t n = 99;
  REQUIRE_EQ(armu_cpu_call_chain(f.c, chain, 8, &n), ARMU_OK);
  REQUIRE_EQ(n, 4);
  CHECK_EQ(chain[0], kBase + 0x100);
  CHECK_EQ(chain[1], kBase + 0x204);
  CHECK_EQ(chain[2], kBase + 0x304);
  CHECK_EQ(chain[3], kBase + 0x404);
  REQUIRE_EQ(armu_cpu_call_chain(f.c, chain, 2, &n), ARMU_OK);
  CHECK_EQ(n, 2);
  REQUIRE_EQ(armu_cpu_call_chain(f.c, NULL, 0, &n), ARMU_OK);
  CHECK_EQ(n, 0);
  CHECK_EQ(armu_cpu_call_chain(f.c, NULL, 1, &n), ARMU_ERR_ARG);
  CHECK_EQ(armu_cpu_call_chain(f.c, chain, 8, NULL), ARMU_ERR_ARG);
  CHECK_EQ(armu_cpu_call_chain(NULL, chain, 8, &n), ARMU_ERR_ARG);
  fx_free(&f);
}

TEST_CASE("test_call_chain_ends_at_hostile_frame_records") {
  Fx f; fx_new(&f);
  f.st->pc = kBase + 0x100;
  uint64_t chain[16];
  size_t n = 0;
  f.st->x[29] = kBase + 0x1004;
  REQUIRE_EQ(armu_cpu_call_chain(f.c, chain, 16, &n), ARMU_OK);
  CHECK_EQ(n, 1);
  f.st->x[29] = kBase + kSize;
  REQUIRE_EQ(armu_cpu_call_chain(f.c, chain, 16, &n), ARMU_OK);
  CHECK_EQ(n, 1);
  f.st->x[29] = kBase + kSize - 8;
  REQUIRE_EQ(armu_cpu_call_chain(f.c, chain, 16, &n), ARMU_OK);
  CHECK_EQ(n, 1);
  frame_record(&f, kBase + 0x1000, kBase + 0x1100, 0);
  f.st->x[29] = kBase + 0x1000;
  REQUIRE_EQ(armu_cpu_call_chain(f.c, chain, 16, &n), ARMU_OK);
  CHECK_EQ(n, 1);
  frame_record(&f, kBase + 0x1000, kBase + 0x1000, kBase + 0x204);
  REQUIRE_EQ(armu_cpu_call_chain(f.c, chain, 16, &n), ARMU_OK);
  CHECK_EQ(n, 2);
  frame_record(&f, kBase + 0x1000, kBase + 0x1100, kBase + 0x204);
  frame_record(&f, kBase + 0x1100, kBase + 0x1000, kBase + 0x304);
  REQUIRE_EQ(armu_cpu_call_chain(f.c, chain, 16, &n), ARMU_OK);
  CHECK_EQ(n, 3);
  CHECK_EQ(chain[2], kBase + 0x304);
  frame_record(&f, kBase + 0x1100, UINT64_MAX - 7, kBase + 0x304);
  REQUIRE_EQ(armu_cpu_call_chain(f.c, chain, 16, &n), ARMU_OK);
  CHECK_EQ(n, 3);
  for (uint64_t i = 0; i < 64; i++) frame_record(&f, kBase + 0x2000 + 16 * i, kBase + 0x2000 + 16 * (i + 1), kBase + 0x400 + 4 * i);
  f.st->x[29] = kBase + 0x2000;
  REQUIRE_EQ(armu_cpu_call_chain(f.c, chain, 16, &n), ARMU_OK);
  CHECK_EQ(n, 16);
  CHECK_EQ(chain[15], kBase + 0x400 + 4 * 14);
  fx_free(&f);
}

TEST_CASE("test_call_chain_of_a_running_cpu_is_busy" * doctest::skip(kNoHostThreads)) {
  Fx f; fx_new(&f);
  const uint32_t code[3] = {0x91000400,   // add x0, x0, #1
                            0xf9000020,   // str x0, [x1]
                            0x17fffffe};  // b . - 8
  REQUIRE_EQ(armu_mem_write(f.e, kBase, code, sizeof code), ARMU_OK);
  f.st->x[1] = kBase + 0x800;
  armu_event ev;
  armu_cpu *c = f.c;
  std::thread t([c, &ev] { armu_cpu_run(c, 0, 0, &ev); });
  wait_while([&] { return mem64(&f, kBase + 0x800) == 0; });
  uint64_t chain[4];
  size_t n = 7;
  CHECK_EQ(armu_cpu_call_chain(f.c, chain, 4, &n), ARMU_ERR_BUSY);
  CHECK_EQ(n, 0);
  armu_cpu_request_stop(f.c);
  t.join();
  REQUIRE_EQ(armu_cpu_call_chain(f.c, chain, 4, &n), ARMU_OK);
  CHECK_EQ(n, 1);
  CHECK_LT(chain[0], kBase + 12);
  fx_free(&f);
}

// usage: armuser_unit [DOCTEST OPTIONS] [CODE_CHUNK]. CTest runs every test once for each form of decoded pages (cpu.h, armu_config.code_chunk_insns):
// without the argument on whole pages, which is the default, and with 32 on the smallest chunks. What a test expects is the same on both but
// for the bytes of decoded code it counts.
int main(int argc, char **argv) {
  doctest::Context context(argc, argv);
  if (argc > 1 && argv[argc - 1][0] != '-') g_code_chunk = (uint32_t) strtoul(argv[argc - 1], NULL, 10);
  return context.run();
}
