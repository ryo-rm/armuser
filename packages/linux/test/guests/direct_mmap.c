#include "../../../../tests/e2e/linux/sys.h"

enum { MiB = 1 << 20, SIZE = 6 * MiB, BASE = 0x10000 + 28 * MiB - SIZE };
static volatile u8 *const base = (volatile u8 *)BASE;
static const u64 offsets[] = { 65536 - 1, 65536, SIZE - 1 };

struct __attribute__((packed)) Word { u64 value; };
static volatile struct Word *crossing(volatile u8 *p) {
  return (volatile struct Word *)(p + 2 * MiB - 4);
}

static int matches(volatile u8 *p, u8 value) {
  for (unsigned i = 0; i < sizeof offsets / sizeof offsets[0]; i++)
    if (p[offsets[i]] != value) return 0;
  return crossing(p)->value == 0x0101010101010101ul * value;
}

static void mark(u8 value) {
  crossing(base)->value = 0x0101010101010101ul * value;
  for (unsigned i = 0; i < sizeof offsets / sizeof offsets[0]; i++) base[offsets[i]] = value;
}

static long map(void) { return sys(NR_mmap, 0, SIZE, 3, 0x22, -1, 0); }

static int move(void) {
  long to = sys(NR_mremap, base, SIZE, SIZE + MiB, 1);
  if (to <= 0 || to == BASE || !matches((volatile u8 *)to, 41) || *(volatile u8 *)(to + SIZE) != 0) return 10;
  if (map() != BASE || !matches(base, 0)) return 11;
  mark(17);
  if (!matches((volatile u8 *)to, 41) || sys(NR_munmap, base, SIZE)) return 12;
  return map() == BASE && matches(base, 0) ? 0 : 13;
}

static void report(void) {
  sys(NR_write, 1, base + offsets[0], 1);
  sys(NR_write, 1, base + offsets[2], 1);
}

int main(int argc, char **argv, char **envp) {
  if (argc > 1 && same(argv[1], "cleared")) return matches(base, 0) ? 0 : 20;
  if (map() != BASE || !matches(base, 0)) return 1;
  mark(41);
  if (argc > 1 && same(argv[1], "move")) return move();
  if (argc > 1 && same(argv[1], "exec")) {
    if (sys(NR_munmap, base, MiB)) return 21;
    char *args[] = {argv[0], "cleared", 0};
    sys(NR_execve, argv[0], args, envp);
    return 22;
  }
  report();
  long pid = fork();
  if (pid == 0) {
    if (!matches(base, 41)) return 2;
    mark(73);
    report();
    for (volatile int i = 0; i < 1000; i++) {}
    return matches(base, 73) ? 0 : 3;
  }
  int status = -1;
  if (pid < 0 || sys(NR_wait4, pid, &status, 0, 0) != pid || status != 0) return 4;
  return matches(base, 41) ? 0 : 5;
}
