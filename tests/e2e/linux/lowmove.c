#include "sys.h"
enum { P = 4096 };
int main(int argc, char **argv, char **envp) {
  long x = 16 << 20, y = 1l << 40;
  sys(NR_mmap, x, 8 * P, 3, 0x32, -1, 0);
  sys(NR_mmap, x + 8 * P, P, 1, 0x32, -1, 0);
  for (int i = 0; i < 8; i++)
    *(volatile int *)(x + i * P) = i + 1;
  yes("keep half", sys(NR_mremap, x, 4 * P, 4 * P, 7, y) == y);
  for (int i = 0; i < 8; i++)
    *(volatile int *)(x + i * P) = i + 11;
  long r = sys(NR_mremap, x, 8 * P, 16 * P, 1);
  if (r < 0)
    show("grow", r);
  else
    for (int i = 0; i < 8; i++)
      show("page", *(volatile int *)(r + i * P));
  return 0;
}
