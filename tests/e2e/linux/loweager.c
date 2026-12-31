#include "sys.h"
enum { P = 4096 };
int main(int argc, char **argv, char **envp) {
  long n = 32 << 20;
  long p = sys(NR_mmap, 8 << 20, n, 3, 0x4022, -1, 0);
  show("heap", p < 0 ? p : 0);
  *(volatile int *)p = 1;
  long q = sys(NR_mmap, 0, n, 3, 0x22, -1, 0);
  show("other", q < 0 ? q : 0);
  for (long i = 0; i < n; i += P)
    *(volatile int *)(q + i) = 1;
  say("touched");
  end();
  sys(NR_munmap, p, n);
  sys(NR_munmap, q, n);
  p = sys(NR_mmap, 8 << 20, n + (8 << 20), 0, 0x4022, -1, 0);
  yes("reserved", p > 0);
  for (long i = 0; i < 12 << 20; i += P)
    *(volatile int *)sys(NR_mmap, 0, P, 3, 0x22, -1, 0) = 3;
  show("open", sys(NR_mprotect, p, n + (8 << 20), 3));
  return 0;
}
