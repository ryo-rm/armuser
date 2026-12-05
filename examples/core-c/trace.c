/* Trace a guest loop and count the instructions it retires.

   Two tools of the run loop (include/armuser/cpu.h):
   - ARMU_RUN_BLOCK_EVENTS reports each block of straight-line code before it runs, with its pc and size. A block ends at a branch, so a loop gives one event
     per iteration.
   - ARMU_RUN_EXACT makes the budget exact: a run with budget 1 executes one instruction and yields. Counting the yields counts the retired instructions.
     Without it the budget is only checked at taken branches and 4 KiB page crossings, so a run may go up to 1024 instructions over. A run with exit
     addresses (armu_engine_set_breakpoints) or block events is exact already, so sections 2 and 3 clear the breakpoints to let the flag do the work. Nothing in the run depends on the host's
     clock, so the count is the same on every run and on every machine: that is what makes a run reproducible.

   The function is count(n): x0 = n, written as words with its assembly in comments (see call_function.c for why). */
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "armuser/cpu.h"
#include "armuser/mem.h"

enum { CODE = 0x10000, PAGE = 4096, EXIT_PC = 0xdead0000 };
static const uint32_t program[] = {
  0xd2800001, /* mov  x1, #0 */
  0x91000421, /* 1: add x1, x1, #1 */
  0xeb00003f, /*    cmp x1, x0 */
  0x54ffffc3, /*    b.lo 1b */
  0xaa0103e0, /* mov  x0, x1 */
  0xd65f03c0, /* ret */
};

static void check(int32_t err, const char *what) {
  if (err != ARMU_OK) { fprintf(stderr, "%s: %s\n", what, armu_strerror(err)); exit(1); }
}

static void begin(armu_cpu *cpu, uint64_t n) {
  armu_cpu_state *st = armu_cpu_state_ptr(cpu);
  memset(st, 0, sizeof *st);
  st->pc = CODE;
  st->x[0] = n;
  st->x[30] = EXIT_PC;
}

/* Run count(n) one instruction at a time and return the number of instructions retired. The run ends on the fetch fault at EXIT_PC, which is not
   mapped, so the ret that jumps there is counted and nothing after it. */
static uint64_t retired(armu_cpu *cpu, uint64_t n) {
  armu_event ev;
  uint64_t count = 0;
  begin(cpu, n);
  for (;;) {
    check(armu_cpu_run(cpu, 1, ARMU_RUN_EXACT, &ev), "armu_cpu_run");
    if (ev.kind != ARMU_EV_YIELD) break;
    count++;
  }
  return ev.kind == ARMU_EV_FAULT && ev.code == ARMU_FAULT_FETCH && armu_cpu_state_ptr(cpu)->pc == EXIT_PC ? count : 0;
}

int main(void) {
  armu_config cfg = ARMU_CONFIG_INIT;
  armu_engine *engine;
  armu_cpu *cpu;
  armu_event ev;
  check(armu_engine_new(&cfg, &engine), "armu_engine_new");
  check(armu_cpu_new(engine, &cpu), "armu_cpu_new");
  check(armu_mem_map(engine, CODE, PAGE, ARMU_PROT_R | ARMU_PROT_X, NULL), "map code");
  check(armu_mem_write(engine, CODE, program, sizeof program), "write code");
  check(armu_engine_set_breakpoints(engine, (uint64_t[]){ EXIT_PC }, 1), "breakpoints");

  /* 1. The blocks of count(3): the entry block with the first iteration, one block per further iteration, and the tail that returns. */
  begin(cpu, 3);
  printf("blocks of count(3):\n");
  for (;;) {
    check(armu_cpu_run(cpu, 0, ARMU_RUN_BLOCK_EVENTS, &ev), "armu_cpu_run");
    if (ev.kind != ARMU_EV_BLOCK) break;
    printf("  pc = +0x%02" PRIx64 ", %u bytes\n", ev.addr - CODE, ev.size);
  }
  printf("  result x0 = %" PRIu64 "\n", armu_cpu_state_ptr(cpu)->x[0]);

  /* The breakpoints made every run above exact. Clear them, so that the budget below is exact only because of ARMU_RUN_EXACT. */
  check(armu_engine_set_breakpoints(engine, NULL, 0), "clear breakpoints");

  /* 2. An exact budget stops between two instructions, with the state of that moment: after 11 instructions of count(1000), three iterations are done
     (1 for the mov, 3 for each iteration) and the add of the fourth, so pc is at its cmp. Without the flag the run would go on to the next taken branch. */
  begin(cpu, 1000);
  check(armu_cpu_run(cpu, 11, ARMU_RUN_EXACT, &ev), "armu_cpu_run");
  armu_cpu_state *st = armu_cpu_state_ptr(cpu);
  printf("budget 11: %s, pc = +0x%" PRIx64 ", x1 = %" PRIu64 "\n", ev.kind == ARMU_EV_YIELD && ev.code == ARMU_YIELD_BUDGET ? "yield" : "other", st->pc - CODE, st->x[1]);

  /* 3. The retired count of count(1000): 1 + 3 * 1000 + 2 = 3003. Two runs from a fresh state give the same number. */
  uint64_t first = retired(cpu, 1000), second = retired(cpu, 1000);
  printf("retired by count(1000): %" PRIu64 " and %" PRIu64 ", %s\n", first, second, first == second ? "equal" : "different");

  armu_cpu_free(cpu);
  armu_engine_free(engine);
  return first == second ? 0 : 1;
}
