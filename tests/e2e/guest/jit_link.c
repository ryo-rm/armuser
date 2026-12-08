// A guest of packages/linux/test/jit/restore.test.ts: compiled code that continues in another page's compiled code (LINK, crates/core/src/jit/container.rs)
// in an engine with a frame region, whose base is not 0 (0x10000 for the Linux layer). Four hot functions, each on a page of its own: a0 calls a1 on
// the next page, and b0, 16 pages (64 KiB) past a0, calls b1 on the page after it. A lookup of a link's target that ignored the region's base would
// find the page 64 KiB past the target: b1 for a call to a1, b0 for a return into a0. Prints checksums.
#include "../linux/sys.h"

#define HOT(align) __attribute__((noinline, section(".text.link"), aligned(align)))

// External, so that the functions are emitted in the order they are written: a0, a1 on the next page, b0 on the next 64 KiB boundary, b1.
u64 a1(u64 x);
u64 b1(u64 x);
HOT(65536) u64 a0(u64 r) {
  u64 h = r;
  for (u64 i = 0; i < 64; i++) h = a1(h + i) * 3 + 1;
  return h;
}
HOT(4096) u64 a1(u64 x) { return (x ^ (x >> 11)) + 0x9e3779b97f4a7c15ul; }
HOT(65536) u64 b0(u64 r) {
  u64 h = ~r;
  for (u64 i = 0; i < 64; i++) h = b1(h ^ i) * 5 + 7;
  return h;
}
HOT(4096) u64 b1(u64 x) { return (x << 7 | x >> 57) - 0x2545f4914f6cdd1dul; }

static void out(const char *k, u64 v) { say(k); say(" = "); hex(v); end(); }

int main(int argc, char **argv, char **envp) {
  (void)argc; (void)argv; (void)envp;
  char in[32];
  long n = sys(NR_read, 0, in, sizeof in);   // the snapshot is taken while this waits
  u64 rounds = 0;
  for (long i = 0; i < n && in[i] >= '0' && in[i] <= '9'; i++) rounds = rounds * 10 + (u64)(in[i] - '0');
  u64 ha = 0, hb = 0;
  for (u64 r = 0; r < rounds; r++) {
    ha = ha * 31 + a0(r);
    hb = hb * 31 + b0(r);
  }
  out("a", ha);
  out("b", hb);
  say("done"); end();
  return 0;
}
