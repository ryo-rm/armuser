#include "sys.h"

enum { PAGE = 4096, NR_memfd_create = 279, NR_ftruncate = 46 };

static long view(const char *name, long fd, long at, int flags) {
  long p = sys(NR_mmap, at, PAGE, 3, flags, fd, 0);
  label(name);
  if (p < 0) result(p);
  else say(p == at ? "at hint" : "elsewhere");
  end();
  if (p < 0) quit(1);
  return p;
}

int main(int argc, char **argv, char **envp) {
  long fd = sys(NR_memfd_create, "pages", 0);
  if (fd < 0 || sys(NR_ftruncate, fd, PAGE)) return 1;
  long a = view("shared", fd, 16 << 20, 1);
  long b = view("alias", fd, 24 << 20, 1);
  *(volatile int *)a = 73;
  show("second view", *(volatile int *)b);
  long file = sys(NR_openat, AT_FDCWD, "/file.txt", O_RDWR);
  if (file < 0) return 1;
  view("regular file", file, 32 << 20, 1);
  long c = view("fixed", fd, 40 << 20, 0x11);
  *(volatile int *)c = 29;
  show("first view", *(volatile int *)a);
  show("unmap", sys(NR_munmap, c, PAGE));
  c = view("private", -1, c, 0x22);
  show("fresh", *(volatile int *)c);
  *(volatile int *)c = 17;
  show("independent", *(volatile int *)b);
  return 0;
}
