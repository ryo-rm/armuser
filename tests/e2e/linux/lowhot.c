#include "sys.h"

enum { P = 4096 };
static __attribute__((noinline)) int loop(volatile int *p) {
  for (int i = 0; i < 100000; i++)
    (*p)++;
  return *p;
}
int main(int argc, char **argv, char **envp) {
  long x = 16 << 20, y = 24 << 20;
  if (sys(NR_mmap, x, P, 3, 0x32, -1, 0) != x) return 1;
  show("warm", loop((int *)x));
  if (sys(NR_mremap, x, P, P, 7, y) != y) return 2;
  show("fresh", loop((int *)x));
  show("moved", loop((int *)y));
  show("independent", *(volatile int *)x);
  return 0;
}
