#include "sys.h"

enum { PAGE = 4096, DONTNEED = 4 };

int main(int argc, char **argv, char **envp) {
  if (sys(NR_mmap, 12 << 20, PAGE, 0, 0x22, -1, 0) != 12 << 20) return 1;
  long fd = sys(NR_openat, AT_FDCWD, "/work/data", O_CREAT | O_RDWR, 0644);
  sys(NR_pwrite64, fd, "A", 1, PAGE);
  sys(NR_pwrite64, fd, "B", 1, 2 * PAGE);
  volatile char *p = (volatile char *)sys(NR_mmap, 0x1000000, 2 * PAGE, 3, 2, fd, PAGE);
  p[0] = p[PAGE] = p[PAGE + 1] = 99;
  sys(NR_pwrite64, fd, "C", 1, 2 * PAGE);
  volatile char *s = (volatile char *)sys(NR_mmap, 0x1400000, PAGE, 1, 1, fd, PAGE);
  sys(NR_close, fd);
  sys(NR_mprotect, p + PAGE, PAGE, 1);
  show("unaligned", sys(NR_madvise, p + 1, PAGE, DONTNEED));
  show("wrap", sys(NR_madvise, p, -1, DONTNEED));
  show("discard one byte", sys(NR_madvise, p + PAGE, 1, DONTNEED));
  show("untouched", p[0]);
  show("updated file", p[PAGE]);
  show("tail", p[PAGE + 1]);
  show("discard both", sys(NR_madvise, p, 2 * PAGE, DONTNEED));
  show("offset", p[0]);
  show("shared", sys(NR_madvise, s, PAGE, DONTNEED));
  show("shared byte", s[0]);
  return 0;
}
