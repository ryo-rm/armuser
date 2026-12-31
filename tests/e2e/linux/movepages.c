#include "sys.h"

enum { PAGE = 4096, SIZE = 12 << 20, FILL = 40 << 20, MOVE_FIXED = 3, KEEP = 4 };

static int populate(long at, long size) {
  if (sys(NR_mmap, at, size, 3, 0x32, -1, 0) != at) return 0;
  for (long i = 0; i < size; i += PAGE) *(volatile long *)(at + i) = i + 1;
  return 1;
}

static void move(long from, long to, int flags) {
  for (int pass = 0; pass < 2; pass++) {
    if (!populate(from, SIZE)) quit(1);
    long r = sys(NR_mremap, from, SIZE, SIZE, flags, to);
    if (r < 0) {
      show("move", r);
      sys(NR_munmap, from, SIZE);
      return;
    }
    int good = r == to;
    for (long i = 0; i < SIZE; i += PAGE)
      good &= *(volatile long *)(to + i) == i + 1;
    yes("contents", good);
    if (flags & KEEP) {
      yes("zeros", !*(volatile long *)from && !*(volatile long *)(from + SIZE - PAGE));
      sys(NR_munmap, from, SIZE);
    } else {
      show("source", sys(NR_mprotect, from, PAGE, 3));
    }
    sys(NR_munmap, to, SIZE);
  }
}

int main(int argc, char **argv, char **envp) {
  const long low = 8 << 20, high = 1ul << 40, fill = 1ul << 41;
  if (!populate(fill, FILL)) return 1;
  for (int flags = MOVE_FIXED; flags <= (MOVE_FIXED | KEEP); flags += KEEP) {
    say(flags & KEEP ? "keep\n" : "unmap\n");
    say("direct to lazy\n");
    move(low, high, flags);
    say("lazy to direct\n");
    move(high, low, flags);
    say("direct to direct\n");
    move(low, low + 2 * SIZE, flags);
    say("lazy to lazy\n");
    move(high, high + 2 * SIZE, flags);
  }
  int intact = 1;
  for (long i = 0; i < FILL; i += PAGE) intact &= *(volatile long *)(fill + i) == i + 1;
  yes("other pages", intact);
  return 0;
}
