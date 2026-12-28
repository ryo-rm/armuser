// mrs and msr of system registers that a kernel does not let a program use: each is SIGILL (ILL_ILLOPC at the instruction), which a handler steps over. RNDR
// answers only where AT_HWCAP2 names it, so its line compares the two and prints the same on a CPU with and without it.
#include "sys.h"

static volatile long faults, code, at_pc;
static void on_ill(int sig, int *info, char *uc) {
  (void)sig;
  u64 *pc = (u64 *)(uc + 184 + 31 * 8 + 8);   // the pc of the sigcontext follows sp
  faults++;
  code = info[2];
  at_pc = *(u64 *)(info + 4) == *pc;
  *pc += 4;
}

#define PROBE(what, insn) do { \
    long before = faults; \
    __asm__ volatile(insn : : : "x0"); \
    answer(what, faults != before); \
  } while (0)

static void answer(const char *what, int faulted) {
  label(what);
  if (!faulted) {
    say("answered");
  } else {
    say("SIGILL code "); num(code); say(at_pc ? " at the instruction" : " elsewhere");
  }
  end();
}

int main(int argc, char **argv, char **envp) {
  (void)argc;
  (void)argv;
  sigaction(4, on_ill, SA_SIGINFO, 0);   // SIGILL
  while (*envp) envp++;
  u64 hwcap2 = 0;
  for (u64 *aux = (u64 *)(envp + 1); aux[0]; aux += 2) {
    if (aux[0] == 26) hwcap2 = aux[1];
  }
  PROBE("mrs daif", "mrs x0, daif");
  PROBE("msr daif", "mov x0, #0\n msr daif, x0");
  PROBE("mrs of an implementation defined register", "mrs x0, S3_3_C15_C0_0");
  PROBE("mrs cntpct_el0", "mrs x0, cntpct_el0");
  PROBE("mrs scxtnum_el0", "mrs x0, S3_3_C13_C0_7");
  PROBE("msr ctr_el0", "mov x0, #0\n msr S3_3_C0_C0_1, x0");
  PROBE("msr cntfrq_el0", "mov x0, #0\n msr cntfrq_el0, x0");
  PROBE("mrs cntfrq_el0", "mrs x0, cntfrq_el0");
  PROBE("mrs cntvct_el0", "mrs x0, cntvct_el0");
  long before = faults;
  __asm__ volatile("mrs x0, S3_3_C2_C4_0" : : : "x0");   // RNDR
  yes("rndr answers as AT_HWCAP2 says", (faults == before) == ((hwcap2 >> 16 & 1) != 0));
  return 0;
}
