/* What a program that takes armuser as a dependency does at least: include a public header, link a library and call it.
   usage: consume VERSION; it fails unless the library and the header it was built with are both version VERSION. */
#include <stdio.h>
#include <string.h>

#include <armuser/cpu.h>
#include <armuser/diagnostics.h>
#include <armuser/jit.h>
#include <armuser/paging.h>
#include <armuser/version.h>

/* The libraries of a default build hold no compiled code: their targets and pkg-config files define neither macro (jit.h). jit.h declares its
   functions and types all the same: a program compiles against them, and only a call of a function the library lacks fails, at the link. */
#if defined(ARMU_HAS_JIT) || defined(ARMU_HAS_AOT)
#error "a library without compiled code defines ARMU_HAS_JIT or ARMU_HAS_AOT"
#endif
static const armu_jit_config jit_config = ARMU_JIT_CONFIG_INIT;
/* sizeof does not evaluate its operand: the calls are compiled, and never linked. */
enum { DECLARED = sizeof armu_aot_install(NULL, NULL, 0) + sizeof armu_jit_enable(NULL, &jit_config) };

int main(int argc, char **argv) {
  uint32_t v = armu_version();
  char text[32];
  snprintf(text, sizeof text, "%u.%u.%u", (unsigned)ARMU_VERSION_MAJOR, (unsigned)ARMU_VERSION_MINOR, (unsigned)ARMU_VERSION_PATCH);
  printf("armuser %s\n", text);
  if (DECLARED != 8 || jit_config.size != sizeof(armu_jit_config) || jit_config.threshold != 30000) return 1;
  return v == ARMU_VERSION && argc == 2 && strcmp(text, argv[1]) == 0 ? 0 : 1;
}
