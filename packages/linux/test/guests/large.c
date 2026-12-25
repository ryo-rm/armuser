#include "../../../../tests/e2e/linux/sys.h"

__asm__(".section .rodata,\"a\"\n.balign 4096\n.fill 4194304, 8, 0x01234567\n.previous\n");

int main(int argc, char **argv, char **envp) {
  if (argc > 1) {
    sys(NR_execve, argv[1], argv + 1, envp);
    return 111;
  }
  sys(NR_write, 1, "ready\n", 6);
  for (;;) {}
}
