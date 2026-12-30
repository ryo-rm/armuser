#include "sys.h"

enum { P = 4096, N = 12 };
static u64 rs;
static int rnd(int n) {
  rs ^= rs << 13;
  rs ^= rs >> 7;
  rs ^= rs << 17;
  return (rs >> 11) % n;
}
int main(int argc, char **argv, char **envp) {
  long base[] = {16 << 20, 1l << 40, 24 << 20};
  long fd = sys(NR_openat, AT_FDCWD, "/work/z", O_CREAT | O_RDWR, 0644);
  for (int shared = 0; shared <= 1; shared++) {
    for (int seed = 0; seed < 160; seed++) {
      if (seed >= 120 && seed < 150) continue;
      rs = seed * 0x9E3779B97F4A7C15ull + 1;
      u64 digest = 0;
      for (int a = 0; a < 3; a++)
        sys(NR_munmap, base[a], N * P);
      long mem = sys(279, "p", 0);
      sys(46, mem, N * P);
      for (int k = 0; k < 50; k++) {
        int a = rnd(3), i = rnd(N), n = 1 + rnd(4), b = rnd(3), j = rnd(N), m = 1 + rnd(4);
        if (i + n > N) n = N - i;
        if (j + m > N) m = N - j;
        long x = base[a] + i * P, y = base[b] + j * P, r;
        static const int prots[] = {3, 3, 3, 1, 0};
        int pr = prots[rnd(5)], op = rnd(12);
        switch (op) {
        case 0:
        case 1:
          r = sys(NR_mmap, x, n * P, pr, 0x32, -1, 0);
          break;
        case 2:
          r = shared ? sys(NR_mmap, x, n * P, pr, 0x11, mem, rnd(N - n + 1) * P) : x;
          break;
        case 3:
          r = sys(NR_munmap, x, n * P);
          break;
        case 4:
          r = sys(NR_mprotect, x, n * P, pr);
          break;
        case 5:
        case 6:
        case 7:
          if (j + n > N) y = base[b] + (N - n) * P;
          r = sys(NR_mremap, x, n * P, n * P, op == 7 ? 7 : 3, y);
          break;
        case 8:
          r = sys(NR_mremap, x, n * P, m * P, 0);
          break;
        case 9:
          r = sys(NR_mremap, x, n * P, m * P, 3, y);
          break;
        case 10:
          r = sys(NR_madvise, x, n * P, 4);
          break;
        default:
          r = sys(227, x, n * P, 4);
          break;
        }
        digest = digest * 31 + (r < 0 ? r : r == 0 || r == x || r == y);
        for (int q = 0; q < 3; q++) {
          long v = 3 * k + q + 1;
          sys(NR_pwrite64, fd, &v, 8, 0);
          sys(NR_pread64, fd, base[rnd(3)] + rnd(N) * P, 8, 0);
        }
        for (int w = 0; w < 3; w++)
          for (int h = 0; h < N; h++) {
            long v = -1;
            if (sys(NR_pwrite64, fd, base[w] + h * P, 8, 64) == 8) sys(NR_pread64, fd, &v, 8, 64);
            digest = digest * 31 + v;
          }
      }
      show(shared ? "shared" : "private", digest & 0x7fffffff);
      sys(NR_close, mem);
    }
  }
  return 0;
}
