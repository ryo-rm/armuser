#include "sys.h"
static char b[2048];
static void fields(const char *what, long pid) {
  char path[64];
  int n = 0;
  const char *p = "/proc/";
  while (*p)
    path[n++] = *p++;
  char t[20];
  int k = 0;
  do {
    t[k++] = '0' + pid % 10;
    pid /= 10;
  } while (pid);
  while (k)
    path[n++] = t[--k];
  p = "/stat";
  while (*p)
    path[n++] = *p++;
  path[n] = 0;
  long fd = sys(NR_openat, AT_FDCWD, path, 0);
  long r = sys(NR_read, fd, b, sizeof b - 1);
  sys(NR_close, fd);
  label(what);
  if (r < 0) {
    result(r);
    end();
    return;
  }
  b[r] = 0;
  int f = 1;
  for (char *q = b; *q; q++) {
    if (*q == ' ') {
      f++;
      continue;
    }
    if ((f >= 23 && f <= 30 && f != 24 && f != 25 && f != 29 && f != 30) || (f >= 45 && f <= 52)) {
      int z = *q == '0';
      while (q[1] && q[1] != ' ')
        q++, z = 0;
      say(z ? "0" : "x");
    }
  }
  end();
}
enum { P = 4096 };
static char data[3 * P] __attribute__((aligned(P))) = {7};
int main(int argc, char **argv, char **envp) {

  long x = 16 << 20;
  sys(NR_mmap, x, 3 * P, 3, 0x32, -1, 0);
  sys(NR_munmap, x + P, P);
  *(volatile int *)x = 2;
  *(volatile int *)(x + 2 * P) = 6;
  long t = sys(NR_mremap, x, 3 * P, 3 * P, 5);
  show("move with hole", t < 0 ? t : *(volatile int *)t + *(volatile int *)(t + 2 * P));
  t = sys(NR_mremap, x, 3 * P, 3 * P, 7, 24 << 20);
  show("fixed with hole", t < 0 ? t : *(volatile int *)t + *(volatile int *)(t + 2 * P));
  long r = sys(NR_mremap, data, P, P, 3, 1ul << 40);
  show("data page", r < 0 ? r : *(volatile int *)r);
  long pid;
  long me = sys(NR_getpid);
  pid = sys(NR_clone, 0x4100 | SIGCHLD, 0, 0, 0, 0);
  if (!pid) {
    fields("vfork parent", me);
    quit(0);
  }
  sys(NR_wait4, pid, 0, 0, 0);
  return 0;
}
