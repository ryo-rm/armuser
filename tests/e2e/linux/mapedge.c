#include "sys.h"

enum { PAGE = 4096, NR_msync = 227, NR_memfd_create = 279, NR_ftruncate = 46 };

static long place(const char *what, long at, long size, int flags, long fd) {
  long p = sys(NR_mmap, at, size, 3, flags, fd, 0);
  label(what);
  if (p < 0) result(p);
  else say(p == at ? "at hint" : "elsewhere");
  end();
  return p;
}

int main(int argc, char **argv, char **envp) {
  long fd = sys(NR_memfd_create, "pages", 0);
  if (fd < 0 || sys(NR_ftruncate, fd, PAGE)) return 1;
  long a = place("shared", 544 << 20, PAGE, 1, fd);
  long b = place("alias", 768 << 20, PAGE, 1, fd);
  if (a < 0 || b < 0) return 1;
  *(volatile int *)a = 73;
  show("second view", *(volatile int *)b);
  fd = sys(NR_openat, AT_FDCWD, "/file.txt", O_RDWR);
  if (fd < 0) return 1;
  a = place("regular file", 640 << 20, PAGE, 1, fd);
  if (a < 0) return 1;
  long page = (64 << 20) + 65536;
  show("unmapped", sys(NR_msync, page, PAGE, 1));
  long p = place("first page", page, PAGE, 0x22, -1);
  if (p < 0) return 1;
  *(volatile int *)p = 19;
  show("mapped", sys(NR_msync, page, PAGE, 1));
  show("first word", *(volatile int *)p);
  show("unmap", sys(NR_munmap, p, PAGE));
  place("fixed first page", page, PAGE, 0x100022, -1);
  long lo = 0x6fe70000, size = 0x7639c000 - lo;
  p = place("fixed", lo, size, 0x32, -1);
  if (p != lo) return 1;
  *(volatile int *)(p + size - 4) = 37;
  show("last word", *(volatile int *)(p + size - 4));
  return 0;
}
