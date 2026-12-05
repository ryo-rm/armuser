/* A small Unicorn program, written against the Unicorn-compatible header of armuser.

   It is the program one writes first with Unicorn: map memory, write code, hook, start, read registers. Only the include line differs from a program
   for Unicorn itself; it links the armuser library "armuser_unicorn_compat" instead of libunicorn.

   What differs from Unicorn, for someone porting: see the list at the top of include/armuser/compat/unicorn.h. */
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include "armuser/compat/unicorn.h"

#define BASE 0x10000

/* mov x0, #5; mov x1, #7; mul x2, x0, x1; add x2, x2, #1 */
static const uint32_t code[] = { 0xd28000a0, 0xd28000e1, 0x9b017c02, 0x91000442 };

static void check(uc_err err, const char *what) {
  if (err != UC_ERR_OK) { fprintf(stderr, "%s: %s\n", what, uc_strerror(err)); exit(1); }
}

/* UC_HOOK_CODE: called before each instruction, with its address and size. */
static void on_code(uc_engine *uc, uint64_t address, uint32_t size, void *user_data) {
  uint64_t x2;
  (void) user_data;
  uc_reg_read(uc, UC_ARM64_REG_X2, &x2);
  printf("  0x%" PRIx64 ": %u bytes, x2 = %" PRIu64 "\n", address, size, x2);
}

int main(void) {
  uc_engine *uc;
  uc_hook hook;
  uint64_t x2;

  check(uc_open(UC_ARCH_ARM64, UC_MODE_LITTLE_ENDIAN, &uc), "uc_open");
  check(uc_mem_map(uc, BASE, 0x1000, UC_PROT_ALL), "uc_mem_map");
  check(uc_mem_write(uc, BASE, code, sizeof code), "uc_mem_write");
  check(uc_hook_add(uc, &hook, UC_HOOK_CODE, (void *) on_code, NULL, BASE, BASE + sizeof code - 1), "uc_hook_add");

  /* Run until pc reaches the end of the code. As in Unicorn, `until` is an address and the instruction there is not executed. */
  printf("run:\n");
  check(uc_emu_start(uc, BASE, BASE + sizeof code, 0, 0), "uc_emu_start");
  check(uc_reg_read(uc, UC_ARM64_REG_X2, &x2), "uc_reg_read");
  printf("x2 = %" PRIu64 "\n", x2);

  /* A hook stays until it is deleted: remove it so that the next run is quiet. */
  check(uc_hook_del(uc, hook), "uc_hook_del");

  /* A memory error comes back as an error code, as in Unicorn; pc is the failing instruction. */
  uint32_t load = 0xf9400000; /* ldr x0, [x0] */
  uint64_t unmapped = 0x50000000, pc;
  check(uc_mem_write(uc, BASE, &load, sizeof load), "uc_mem_write");
  check(uc_reg_write(uc, UC_ARM64_REG_X0, &unmapped), "uc_reg_write");
  uc_err err = uc_emu_start(uc, BASE, BASE + 4, 0, 0);
  uc_reg_read(uc, UC_ARM64_REG_PC, &pc);
  printf("load from 0x%" PRIx64 ": %s, pc = 0x%" PRIx64 "\n", unmapped, uc_strerror(err), pc);

  check(uc_close(uc), "uc_close");
  return 0;
}
