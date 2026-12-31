#include "sys.h"

enum { PAGE = 4096, MOVE = 1, FIXED = 2, KEEP = 4, BOTH = MOVE | FIXED };
static const long low = 0x1000000, high = 1ul << 42;

static void check(long src, long dst, long fd) {
  yes("fixed move", sys(NR_mremap, src, PAGE, PAGE, BOTH, dst) == dst);
  show("old mapping", sys(NR_mprotect, src, PAGE, 3));
  show("moved byte", *(volatile char *)dst);
  show("read into protected page", sys(NR_pread64, fd, dst, 1, 0));
}

int main(int argc, char **argv, char **envp) {
  long fd = sys(NR_openat, AT_FDCWD, "/file.txt", 0);
  sys(NR_mmap, low, 2 * PAGE, 3, 0x32, -1, 0);
  sys(NR_mmap, high, PAGE, 3, 0x32, -1, 0);
  *(volatile char *)low = 42;
  *(volatile char *)high = 15;
  show("overlap", sys(NR_mremap, low, 2 * PAGE, 2 * PAGE, BOTH, low + PAGE));
  show("fixed alone", sys(NR_mremap, low, PAGE, PAGE, FIXED, high));
  show("keep alone", sys(NR_mremap, low, PAGE, PAGE, KEEP));
  show("fixed keep without move", sys(NR_mremap, low, PAGE, PAGE, FIXED | KEEP, high));
  show("keep and grow", sys(NR_mremap, low, PAGE, 2 * PAGE, MOVE | KEEP));
  show("unknown flag", sys(NR_mremap, low, PAGE, PAGE, 8));
  show("zero old size", sys(NR_mremap, low, 0, PAGE, MOVE));
  show("unaligned target", sys(NR_mremap, low, PAGE, PAGE, BOTH, high + 1));
  show("target wraps", sys(NR_mremap, low, PAGE, PAGE, BOTH, -PAGE));
  show("source wraps", sys(NR_mremap, -PAGE, PAGE, PAGE, BOTH, high));
  show("length wraps", sys(NR_mremap, low, PAGE, -1, MOVE));
  show("above limit", sys(NR_mremap, low, PAGE, PAGE, BOTH, 1ul << 48));
  sys(NR_mprotect, low, PAGE, 1);
  check(low, high, fd);
  check(high, low, fd);
  yes("keep direct", sys(NR_mremap, low, PAGE, PAGE, BOTH | KEEP, high) == high);
  show("direct source", *(volatile char *)low);
  show("lazy destination", *(volatile char *)high);
  yes("keep lazy", sys(NR_mremap, high, PAGE, PAGE, BOTH | KEEP, low) == low);
  show("lazy source", *(volatile char *)high);
  show("direct destination", *(volatile char *)low);
  sys(NR_mprotect, high, PAGE, 3);
  *(volatile char *)high = 31;
  long to = sys(NR_mremap, high, PAGE, PAGE, MOVE | KEEP);
  yes("nonfixed move", to > 0 && to != high);
  if (to > 0) show("new byte", *(volatile char *)to);
  show("old byte", *(volatile char *)high);
  long shared = sys(NR_mmap, 0, PAGE, 3, 0x21, -1, 0);
  *(volatile char *)shared = 17;
  to = sys(NR_mremap, shared, PAGE, PAGE, MOVE | KEEP);
  yes("shared move", to > 0 && to != shared);
  if (to > 0) *(volatile char *)to = 18;
  show("shared source", *(volatile char *)shared);
  sys(NR_mmap, low, PAGE, 3, 0x12, fd, 0);
  *(volatile char *)low = 19;
  to = sys(NR_mremap, low, PAGE, PAGE, MOVE | KEEP);
  yes("private file move", to > 0 && to != low);
  if (to > 0) show("private copy", *(volatile char *)to);
  show("file source", *(volatile char *)low);
  show("unmapped zero source without move", sys(NR_mremap, 0x10000, 0, PAGE, 0));
  show("unmapped zero source", sys(NR_mremap, 1ul << 43, 0, PAGE, MOVE));
  show("wrap old length", sys(NR_mremap, low, -1, PAGE, MOVE));
  show("huge old length", sys(NR_mremap, high, 1ul << 52, PAGE, MOVE));
  to = sys(NR_mremap, high, 1, PAGE, MOVE | KEEP);
  if (to < 0) show("rounded lengths", to);
  else yes("rounded lengths move", to != high);
  return 0;
}
