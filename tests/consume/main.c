/* What a program that takes armuser as a dependency does at least: include a public header, link a library and call it.
   usage: consume VERSION; it fails unless the library and the header it was built with are both version VERSION. */
#include <stdio.h>
#include <string.h>

#include <armuser/cpu.h>
#include <armuser/diagnostics.h>
#include <armuser/paging.h>
#include <armuser/version.h>

int main(int argc, char **argv) {
  uint32_t v = armu_version();
  char text[32];
  snprintf(text, sizeof text, "%u.%u.%u", (unsigned)ARMU_VERSION_MAJOR, (unsigned)ARMU_VERSION_MINOR, (unsigned)ARMU_VERSION_PATCH);
  printf("armuser %s\n", text);
  return v == ARMU_VERSION && argc == 2 && strcmp(text, argv[1]) == 0 ? 0 : 1;
}
