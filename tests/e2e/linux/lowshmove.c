#include "sys.h"
enum { P = 4096 };
int main(int argc, char **argv, char **envp) {
  long x = 16 << 20, fd = sys(279, "p", 0);
  sys(46, fd, P);
  long s = sys(NR_mmap, x, P, 3, 0x11, fd, 0), v = sys(NR_mmap, 0, P, 3, 1, fd, 0);
  sys(NR_mmap, x + P, P, 3, 0x32, -1, 0);
  *(volatile int *)s = 7;
  long t = sys(NR_mremap, x, 2 * P, P, 3, 24 << 20);
  if (t < 0) {
    show("shrink and move", t);
    return 0;
  }
  show("moved", *(volatile int *)t);
  *(volatile int *)t = 8;
  show("other view", *(volatile int *)v);
  for (int i = 0; i < 2; i++) {
    sys(NR_mmap, x, 2 * P, 3, 0x32, -1, 0);
    sys(NR_mmap, x + i * P, P, 3, 0x11, fd, 0);
    *(volatile int *)(x + (1 - i) * P) = 91;
    long u = sys(NR_mremap, x, 2 * P, 2 * P, 3, 24 << 20);
    if (u < 0) return 1;
    show("private", *(volatile int *)(u + (1 - i) * P));
    *(volatile int *)(u + i * P) = 12 + i;
    show("shared", *(volatile int *)v);
  }
  return 0;
}
