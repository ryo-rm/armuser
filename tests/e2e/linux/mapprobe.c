#include "sys.h"

enum { PAGE = 4096, NR_msync = 227, N = 1000000, BATCH = 64 };

static long now(void) {
  struct timespec t;
  if (sys(NR_clock_gettime, 1, &t)) quit(1);
  return t.sec * 1000000000 + t.nsec;
}

static void probe(long start, int timing) {
  u8 vec;
  long count = timing ? N : 1;
  long batch = timing ? BATCH : 1;
  const int calls[] = {NR_msync, NR_mincore, NR_madvise, NR_munmap};
  const char *names[] = {"msync", "mincore", "madvise", "munmap"};
  const long args[] = {1, (long)&vec, 4, 0};
  for (int k = 0; k < 4; k++) {
    long t = now(), result = 0;
    for (long i = 0; i < count; i++) {
      long at = start + (i % 4096) * PAGE;
      result = sys(calls[k], at, PAGE, args[k]);
      if (timing && result != (k == 3 ? 0 : -12)) quit(1);
    }
    show(names[k], timing ? (now() - t) / count : result);
  }
  // Time the successful mappings separately from the calls that free the addresses for reuse.
  long elapsed = 0;
  for (long i = 0; i < count; i += batch) {
    long t = now();
    for (long j = 0; j < batch; j++) {
      long at = start + ((i + j) % 4096) * PAGE;
      long p = sys(NR_mmap, at, PAGE, 3, 0x100022, -1, 0);
      if (!timing) yes("at hint", p == at);
      if (p != at) quit(1);
    }
    elapsed += now() - t;
    if (!timing) show("occupied", sys(NR_mmap, start, PAGE, 3, 0x100022, -1, 0));
    for (long j = 0; j < batch; j++) {
      long r = sys(NR_munmap, start + ((i + j) % 4096) * PAGE, PAGE);
      if (!timing) show("release", r);
      if (r) quit(1);
    }
  }
  if (timing) show("mmap", elapsed / count);
}

int main(int argc, char **argv, char **envp) {
  int timing = argc == 2 && same(argv[1], "time");
  probe(16 << 20, timing);
  probe(1ul << 40, timing);
  if (!timing) {
    show("unaligned", sys(NR_mmap, (16 << 20) + 1, PAGE, 3, 0x100022, -1, 0));
    show("length wraps", sys(NR_munmap, 16 << 20, ~0ul));
    show("outside", sys(NR_munmap, 1ul << 55, PAGE));
  }
  return 0;
}
