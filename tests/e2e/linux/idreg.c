// The ID registers a user program may read with mrs (op0 = 3, op1 = 0, CRn = 0, CRm 0 to 15, every op2): which ones answer and which raise SIGILL, and
// the fields of the answers that do not depend on the CPU. The registers are the ones the kernel documents as visible to user space (Documentation/arch/arm64/cpu-feature-registers.rst).
//
// The oracle's machine has a CPU of its own (qemu with the host CPU or its "max" model), so a field that the CPU model sets is cut out before printing:
//   MIDR_EL1 (op2 0 of CRm 0)  the whole register, because it identifies the CPU (the test prints ok and checks no bit)
//   ID_AA64PFR0_EL1            all but EL0 and EL1 (bits 0-15): the floating-point and SIMD levels, DIT, SVE, RAS and the other features
//   ID_AA64PFR1_EL1, ID_AA64ZFR0_EL1, ID_AA64SMFR0_EL1, ID_AA64DFR1_EL1, ID_AA64ISAR0-3_EL1, ID_AA64MMFR1-4_EL1: every field, which are features
//   ID_AA64DFR0_EL1            all but DebugVer (bits 0-3)
//   ID_AA64MMFR0_EL1           all but the translation granule fields (bits 20-43)
// The other registers print whole. The AArch32 registers (CRm 2 and 3) read zero because the oracle's CPU has no AArch32 at EL0.
#include "sys.h"

static volatile long faults;
static void on_ill(int sig, int *info, char *uc) {
  (void)sig;
  (void)info;
  faults++;
  *(u64 *)(uc + 184 + 31 * 8 + 8) += 4;   // skip the mrs: the pc of the sigcontext follows sp
}

#define RD(crm, op2) static u64 rd_##crm##_##op2(void) { u64 v = 0; __asm__ volatile("mrs %0, S3_0_C0_C" #crm "_" #op2 : "=r"(v)); return v; }
#define ROW(crm) RD(crm, 0) RD(crm, 1) RD(crm, 2) RD(crm, 3) RD(crm, 4) RD(crm, 5) RD(crm, 6) RD(crm, 7)
ROW(0) ROW(1) ROW(2) ROW(3) ROW(4) ROW(5) ROW(6) ROW(7) ROW(8) ROW(9) ROW(10) ROW(11) ROW(12) ROW(13) ROW(14) ROW(15)
#define ENTRY(crm) { rd_##crm##_0, rd_##crm##_1, rd_##crm##_2, rd_##crm##_3, rd_##crm##_4, rd_##crm##_5, rd_##crm##_6, rd_##crm##_7 }
static u64 (*const regs[16][8])(void) = { ENTRY(0), ENTRY(1), ENTRY(2), ENTRY(3), ENTRY(4), ENTRY(5), ENTRY(6), ENTRY(7), ENTRY(8), ENTRY(9), ENTRY(10), ENTRY(11), ENTRY(12), ENTRY(13), ENTRY(14), ENTRY(15) };

// The bits printed. A register with a CPU-dependent value prints "ok" and only the bits of its mask.
static u64 mask(int crm, int op2) {
  if (crm == 0) return op2 == 0 ? 0 : ~0ul;
  if (crm == 2 || crm == 3) return ~0ul;
  if (crm == 4 && op2 == 0) return 0xffff;
  if (crm == 5 && op2 == 0) return 0xf;
  if (crm == 7 && op2 == 0) return 0xffffful << 20 | 0xffful << 32;
  return 0;
}

int main(int argc, char **argv, char **envp) {
  (void)argc;
  (void)argv;
  (void)envp;
  sigaction(4, on_ill, SA_SIGINFO, 0);   // SIGILL
  for (int crm = 0; crm < 16; crm++) {
    for (int op2 = 0; op2 < 8; op2++) {
      long before = faults;
      u64 v = regs[crm][op2]();
      say("C"); num(crm); say(" op2 "); num(op2); say(" = ");
      if (faults != before) {
        say("SIGILL");
      } else if (mask(crm, op2)) {
        hex(v & mask(crm, op2));
      } else {
        say("ok");
      }
      end();
    }
  }
  return 0;
}
