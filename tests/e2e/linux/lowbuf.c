#include "sys.h"
enum { P = 4096 };
int main(int argc, char **argv, char **envp) {
  long x = 16 << 20, y = 1l << 40;
  // Both moves start with the original mappings of the process.
  long child = sys(NR_clone, SIGCHLD, 0, 0, 0, 0);
  if (!child) {
    sys(NR_mmap, x, 8 * P, 3, 0x32, -1, 0);
    sys(NR_mmap, x + 8 * P, P, 1, 0x32, -1, 0);
    for (int i = 0; i < 8; i++)
      *(volatile int *)(x + i * P) = i + 1;
    yes("keep half", sys(NR_mremap, x, 4 * P, 4 * P, 7, y) == y);
    for (int i = 0; i < 8; i++)
      *(volatile int *)(x + i * P) = i + 11;
    long fd = sys(NR_openat, AT_FDCWD, "/work/k", O_CREAT | O_RDWR, 0644);
    show("write buffer", sys(NR_write, fd, x, 8 * P));
    show("fstat across", sys(NR_fstat, fd, x + 4 * P - 64));
    show("read buffer", sys(NR_pread64, fd, x, 8 * P, 0));
    quit(0);
  }
  int status;
  sys(NR_wait4, child, &status, 0, 0);
  show("child", status);
  sys(NR_mmap, x + 2 * P, P, 1, 0x32, -1, 0);
  sys(NR_mmap, x, P, 3, 0x32, -1, 0);
  sys(NR_mmap, (24 << 20), P, 3, 0x32, -1, 0);
  yes("moved", sys(NR_mremap, (24 << 20), P, P, 3, x + P) == x + P);
  *(volatile int *)x = 1;
  *(volatile int *)(x + P) = 2;
  long fd = sys(NR_openat, AT_FDCWD, "/work/m", O_CREAT | O_RDWR, 0644);
  show("write across", sys(NR_write, fd, x + P - 8, 16));
  show("write whole", sys(NR_pwrite64, fd, x, 2 * P, 0));
  show("read across", sys(NR_pread64, fd, x + P - 8, 16, 0));
  *(volatile int *)x = 1;
  *(volatile int *)(x + P) = 2;
  show("uname across", sys(NR_uname, x + P - 100));
  show("getrandom across", sys(NR_getrandom, x + P - 8, 16, 0));
  show("mincore", sys(NR_mincore, x, 2 * P, x + P - 1));
  char *path = (char *)(x + P - 3);
  memcpy(path, "/file.txt", 10);
  show("open across", sys(NR_openat, AT_FDCWD, path, 0) > 0);
  *(volatile int *)x = 1;
  *(volatile int *)(x + P) = 2;
  long r = sys(NR_mremap, x, 2 * P, 8 * P, 1);
  if (r < 0) {
    show("grow", r);
    return 0;
  }
  show("first", *(volatile int *)r);
  show("second", *(volatile int *)(r + P));
  return 0;
}
