#include "sys.h"
enum { P = 4096 };
int main(int argc, char **argv, char **envp) {
  long pid = fork();
  if (!pid) {
    long size = 512 << 10;
    long base = sys(NR_mmap, 0, size, 3, 0x22, -1, 0);
    long top = base + size - P;
    yes("replace last page", sys(NR_mmap, top, P, 3, 0x132, -1, 0) == top);
    sys(NR_munmap, base, size - P);
    for (int i = 1; i <= 32; i++)
      *(volatile int *)(top - i * P) = i;
    for (int i = 0; i < 4; i++) {
      long a = sys(NR_mmap, 0, size, 3, 0x22, -1, 0);
      for (long k = 0; k < size; k += P)
        *(volatile int *)(a + k) = -1;
    }
    int lost = 0;
    for (int i = 1; i <= 32; i++)
      lost += *(volatile int *)(top - i * P) != i;
    show("lost below replacement", lost);
    quit(0);
  }
  int status = -1;
  sys(NR_wait4, pid, &status, 0, 0);
  if (status) return 1;
  long x = 16 << 20, n = 24 << 20;
  long p = sys(NR_mmap, x, P, 3, 0x122, -1, 0);
  yes("at hint", p == x);
  for (int i = 1; i <= 32; i++)
    *(volatile int *)(p - i * P) = i;
  long m = sys(NR_mmap, 0, n, 3, 0x22, -1, 0);
  for (long k = 0; k < n; k += P)
    *(volatile int *)(m + k) = 77;
  int good = 1, z = 1;
  for (int i = 1; i <= 32; i++)
    good &= *(volatile int *)(p - i * P) == i;
  yes("kept", good);
  for (int i = 1; i <= 32; i++)
    *(volatile int *)(p - i * P) = 5;
  for (long k = 0; k < n; k += P)
    z &= *(volatile int *)(m + k) == 77;
  yes("other mapping kept", z);
  long fd = sys(NR_openat, AT_FDCWD, "/file.txt", 0);
  show("read below", sys(NR_read, fd, p - 32 * P, 1));
  return 0;
}
