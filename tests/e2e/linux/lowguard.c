#include "sys.h"
enum { P = 4096 };
static void try(const char *what, long at, int access) {
  long pid = sys(NR_clone, SIGCHLD, 0, 0, 0, 0);
  if (!pid) {
    if (access == 2)
      ((void (*)(void))at)();
    else if (access)
      *(volatile int *)at = 1;
    else
      (void)*(volatile int *)at;
    quit(0);
  }
  int st = 0;
  sys(NR_wait4, pid, &st, 0, 0);
  show(what, st & 127);
}
int main(int argc, char **argv, char **envp) {
  long a = sys(NR_mmap, 0, P, 0, 0x22, -1, 0);
  try("guard anywhere", a, 0);
  long b = sys(NR_mmap, 16 << 20, P, 0, 0x22, -1, 0);
  yes("at hint", b == 16 << 20);
  try("guard at hint", b, 0);
  long c = sys(NR_mmap, 20 << 20, 2 << 20, 3, 0x22, -1, 0);
  yes("at hint", c == 20 << 20);
  sys(NR_mprotect, c, P, 1);
  try("store to read-only", c, 1);
  long d = sys(NR_mmap, 0, 2 << 20, 3, 0x22, -1, 0);
  sys(NR_mprotect, d, P, 1);
  try("store to read-only anywhere", d, 1);
  sys(NR_munmap, c, 2 << 20);
  try("load of unmapped", c, 0);
  try("read-only image", (long)"constant", 1);
  volatile u32 ret = 0xd65f03c0;
  try("execute stack", (long)&ret, 2);
  return 0;
}
