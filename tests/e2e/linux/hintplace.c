#include "sys.h"

enum { PAGE = 4096, ANON = 0x22, FIXED = 0x10 };

static void hint(const char *what, u64 addr, long len, long prot, long flags, long fd) {
  long r = sys(NR_mmap, addr, len, prot, flags, fd, 0);
  label(what);
  if (r < 0) result(r);
  else say((u64)r == (addr & -4096ul) ? "at hint" : "elsewhere");
  end();
  if (r >= 0) sys(NR_munmap, r, len);
}

static void forms(u64 at, long fd) {
  hint("small", at, PAGE, 3, ANON, -1);
  hint("large", at, 2 << 20, 3, ANON, -1);
  hint("reservation", at, PAGE, 0, ANON, -1);
  hint("shared", at, PAGE, 3, 0x21, -1);
  hint("grows down", at, PAGE, 3, ANON | 0x100, -1);
  hint("file", at, PAGE, 1, 2, fd);
}

int main(int argc, char **argv, char **envp) {
  long fd = sys(NR_openat, AT_FDCWD, "/file.txt", 0);
  forms(0x1000000, fd);
  forms(0x90000000, fd);
  sys(NR_close, fd);
  hint("unaligned", 0x90000017, PAGE, 3, ANON, -1);
  hint("above limit", 1ul << 60, PAGE, 3, ANON, -1);
  hint("wrap", -PAGE, 2 * PAGE, 3, ANON, -1);
  long at = sys(NR_mmap, 0xebad6000, PAGE, 3, ANON | FIXED, -1, 0);
  if (at != 0xebad6000) return 1;
  volatile char *p = (volatile char *)at;
  *p = 42;
  hint("occupied", at - PAGE, 2 * PAGE, 3, ANON, -1);
  show("fixed byte", *p);
  return 0;
}
