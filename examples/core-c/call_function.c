/* Call a guest function from C, and handle a fault and a host call.

   The engine is a library, not a process: it has no system calls, no loader and no clock. The caller maps memory, puts code in it, sets registers and runs
   until the core reports an event. Everything below is the public API of include/armuser/cpu.h and mem.h.

   The code is three AArch64 functions written as words. The assembly is in the comments. The words are not built from a .s file because the native
   preset has no AArch64 assembler (the one the e2e tests use comes with Emscripten), and a build that needs a second toolchain is a worse first example. */
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "armuser/cpu.h"
#include "armuser/mem.h"

enum { CODE = 0x10000, STACK = 0x20000, PAGE = 4096, EXIT_PC = 0xdead0000, HOST_CALL = 0x70000000 };
static const uint32_t program[] = {
  /* sum_to(n): x0 = 1 + 2 + ... + n */
  0xd2800001, /* mov  x1, #0 */
  0x8b000021, /* 1: add x1, x1, x0 */
  0xf1000400, /*    subs x0, x0, #1 */
  0x54ffffc1, /*    b.ne 1b */
  0xaa0103e0, /* mov  x0, x1 */
  0xd65f03c0, /* ret */
  /* load_word(p): x0 = *p */
  0xf9400000, /* ldr  x0, [x0] */
  0xd65f03c0, /* ret */
  /* plus_host(x, f): x0 = f(x) + 1, where f is an address the guest calls with blr */
  0xa9bf7bfd, /* stp  x29, x30, [sp, #-16]! */
  0xd63f0020, /* blr  x1 */
  0x91000400, /* add  x0, x0, #1 */
  0xa8c17bfd, /* ldp  x29, x30, [sp], #16 */
  0xd65f03c0, /* ret */
};
enum { SUM_TO = CODE, LOAD_WORD = CODE + 6 * 4, PLUS_HOST = CODE + 8 * 4 };

static void check(int32_t err, const char *what) {
  if (err != ARMU_OK) { fprintf(stderr, "%s: %s\n", what, armu_strerror(err)); exit(1); }
}

/* Start a call: the AAPCS64 argument registers are x0 and x1, and the return address is x30. EXIT_PC is in the set of breakpoints, so when the function
   returns there, the run ends with ARMU_EV_BREAKPOINT before anything is fetched. */
static void begin(armu_cpu *cpu, uint64_t entry, uint64_t x0, uint64_t x1) {
  armu_cpu_state *st = armu_cpu_state_ptr(cpu);
  memset(st, 0, sizeof *st);
  st->pc = entry;
  st->sp = STACK + PAGE;
  st->x[0] = x0;
  st->x[1] = x1;
  st->x[30] = EXIT_PC;
}

static const char *name(armu_event ev) { return ev.kind == ARMU_EV_BREAKPOINT ? "exit" : "other"; }

static armu_event run(armu_cpu *cpu) {
  armu_event ev;
  check(armu_cpu_run(cpu, 0, 0, &ev), "armu_cpu_run");
  return ev;
}

int main(void) {
  armu_config cfg = ARMU_CONFIG_INIT;
  armu_engine *engine;
  armu_cpu *cpu;
  check(armu_engine_new(&cfg, &engine), "armu_engine_new");
  check(armu_cpu_new(engine, &cpu), "armu_cpu_new");

  /* Memory. A NULL host pointer asks for zeroed pages that the engine owns. Code is not writable by the guest, but armu_mem_write ignores the permissions. */
  check(armu_mem_map(engine, CODE, PAGE, ARMU_PROT_R | ARMU_PROT_X, NULL), "map code");
  check(armu_mem_map(engine, STACK, PAGE, ARMU_PROT_R | ARMU_PROT_W, NULL), "map stack");
  check(armu_mem_write(engine, CODE, program, sizeof program), "write code");
  check(armu_engine_set_breakpoints(engine, (uint64_t[]){ EXIT_PC }, 1), "breakpoints");
  check(armu_engine_set_hostcall_region(engine, HOST_CALL, PAGE), "hostcall region");

  /* 1. A call. The result is in x0, as for any AArch64 function. */
  begin(cpu, SUM_TO, 100, 0);
  armu_event ev = run(cpu);
  printf("sum_to(100): event %s, x0 = %" PRIu64 "\n", name(ev), armu_cpu_state_ptr(cpu)->x[0]);

  /* 2. A fault. A load from an unmapped address does not stop the program: it is an event that names the access. No register has changed, so
     the host fixes the cause (here, it maps the page and stores a value) and runs again; the instruction is repeated. */
  begin(cpu, LOAD_WORD, 0x50000000, 0);
  ev = run(cpu);
  char text[64];
  armu_event_text(cpu, text, sizeof text);
  printf("load_word(0x50000000): fault %s at 0x%" PRIx64 ", %u bytes, pc = 0x%" PRIx64 ", cause: %s\n",
         ev.kind == ARMU_EV_FAULT && ev.code == ARMU_FAULT_READ ? "read" : "other", ev.addr, ev.size, armu_cpu_state_ptr(cpu)->pc, text);
  uint64_t value = 42;
  check(armu_mem_map(engine, ev.addr & ~(uint64_t) (PAGE - 1), PAGE, ARMU_PROT_R, NULL), "map the page");
  check(armu_mem_write(engine, ev.addr, &value, sizeof value), "write the word");
  ev = run(cpu);
  printf("  after mapping it: event %s, x0 = %" PRIu64 "\n", name(ev), armu_cpu_state_ptr(cpu)->x[0]);

  /* 3. A host call. Any pc inside the hostcall region is an event, not a fetch. The guest called with blr, so x30 holds the return address and the core
     has already moved pc there: the host reads the arguments, writes x0, and runs again to return into the guest. ev.addr says which function was called. */
  begin(cpu, PLUS_HOST, 12, HOST_CALL + 0x10);
  ev = run(cpu);
  armu_cpu_state *st = armu_cpu_state_ptr(cpu);
  printf("plus_host(12): host call at +0x%" PRIx64 " with x0 = %" PRIu64, ev.addr - HOST_CALL, st->x[0]);
  st->x[0] = st->x[0] * st->x[0];
  ev = run(cpu);
  printf(", then event %s, x0 = %" PRIu64 "\n", name(ev), st->x[0]);

  armu_cpu_free(cpu);
  armu_engine_free(engine);
  return 0;
}
