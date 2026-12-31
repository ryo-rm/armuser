#include "sys.h"
enum { P = 4096 };
int main(int argc, char **argv, char **envp) {
  long b = sys(NR_brk, 0), top = b;
  while (top - b < 32 << 20 && sys(NR_brk, top + (1 << 20)) == top + (1 << 20))
    top += 1 << 20;
  show("heap MiB", (top - b) >> 20);
  sys(NR_brk, b);
  long hint = 32 << 20;
  yes("at hint", sys(NR_mmap, hint, P, 3, 0x22, -1, 0) == hint);
  yes("room after hint", sys(NR_brk, b + (16 << 20)) == b + (16 << 20));
  return 0;
}
