// A guest of packages/linux/test/jit/restore.test.ts: a compiled store as the first store to a page brought in clean after a restore, then eviction of that page.
// Before the snapshot: X (stored pages), Y (pages only read afterwards) and E (an eviction walk) are written. After the restore, each round:
// rd() loads one word from every page of X and Y (each page is brought in clean, by the helper; the loop goes on in compiled code),
// a system call, then wr() stores to every page of X from a separate compiled function: the first store to a clean frame. Then a walk of
// E with a system call every 64 pages, where the layer enforces the resident limit. A page of X written by wr() must survive eviction;
// a page of Y is dropped and read again. Last: compiled loads and stores at the end of the frame region (lo + size = 0x10010000 for
// memoryBytes 256 MiB) and just below it, which fault or not as the interpreter says. Prints checksums.
#include "../linux/sys.h"

#define PG 4096ul
enum { NX = 256, NY = 256, NE = 4096 };
static u8 X[NX * PG] __attribute__((aligned(4096)));
static u8 Y[NY * PG] __attribute__((aligned(4096)));
static u8 E[NE * PG] __attribute__((aligned(4096)));

__attribute__((noinline)) static u64 rd(const u8 *b, u64 pages, u64 r) {
  u64 h = r;
  for (u64 p = 0; p < pages; p++) h = h * 31 + *(volatile const u64 *)(b + p * PG + ((p * 520 + r * 8) & (PG - 8)));
  return h;
}
__attribute__((noinline)) static void wr(u8 *b, u64 pages, u64 r, u64 h) {
  for (u64 p = 0; p < pages; p++) {
    *(volatile u64 *)(b + p * PG + ((p * 136 + r * 24) & (PG - 8))) = h ^ (p << 32) ^ r;
    *(volatile u8 *)(b + p * PG + PG - 1 - (r & 255)) = (u8)(h + p);
  }
}
__attribute__((noinline)) static u64 walk(const u8 *b, u64 pages, u64 r) {
  u64 h = 0;
  for (u64 p = 0; p < pages; p++) {
    h = h * 31 + b[p * PG + ((r * 64 + p) & (PG - 1))];
    if ((p & 63) == 63) sys(NR_getpid);
  }
  return h;
}

static volatile u64 seg_n, seg_addr;
static void on_segv(int sig, char *si, char *uc) {
  (void)sig;
  seg_n++;
  seg_addr ^= *(u64 *)(si + 16) * (seg_n + 1);
  *(u64 *)(uc + 440) += 4;
}
// The accesses at the end of the region: a load of 8 bytes and a store at lo + size, a load and a store of 1 byte just past it.
__attribute__((noinline)) static u64 edge(u64 r) {
  u64 h = 0, v = 0, end_ = 0x10010000ul;
  for (u64 k = 0; k < 4; k++) {
    __asm__ volatile("mov %0, #0\n ldr %0, [%1]" : "=&r"(v) : "r"(end_) : "memory");
    h = h * 31 + v;
    __asm__ volatile("mov %0, #0\n ldrb %w0, [%1]" : "=&r"(v) : "r"(end_ + 8) : "memory");
    h = h * 31 + v;
    __asm__ volatile("str %0, [%1]" : : "r"(h + r), "r"(end_) : "memory");
    __asm__ volatile("strb %w0, [%1]" : : "r"(h), "r"(end_ + 1) : "memory");
  }
  return h;
}

static u64 fnv(const u8 *p, u64 n) {
  u64 h = 0xcbf29ce484222325ul;
  for (u64 i = 0; i < n; i++) h = (h ^ p[i]) * 0x100000001b3ul;
  return h;
}
static void out(const char *k, u64 v) { say(k); say(" = "); hex(v); end(); }

int main(int argc, char **argv, char **envp) {
  (void)argc; (void)argv; (void)envp;
  for (u64 i = 0; i < NX * PG; i += 8) *(u64 *)(X + i) = i * 0x9e3779b97f4a7c15ul;
  for (u64 i = 0; i < NY * PG; i += 8) *(u64 *)(Y + i) = ~i * 0x2545f4914f6cdd1dul;
  for (u64 i = 0; i < NE * PG; i += 8) *(u64 *)(E + i) = i ^ 0x5851f42d4c957f2dul;
  char in[32];
  long n = sys(NR_read, 0, in, sizeof in);   // the snapshot is taken while this waits
  u64 rounds = 0;
  for (long i = 0; i < n && in[i] >= '0' && in[i] <= '9'; i++) rounds = rounds * 10 + (u64)(in[i] - '0');
  sigaction(11, (void *)on_segv, SA_SIGINFO, 0);
  u64 hx = 0, hy = 0, he = 0, hg = 0;
  for (u64 r = 0; r < rounds; r++) {
    u64 h = rd(X, NX, r);
    hy = hy * 31 + rd(Y, NY, r);
    sys(NR_getpid);
    wr(X, NX, r, h);
    hx = hx * 31 + h;
    sys(NR_getpid);
    he = he * 31 + walk(E, NE, r);
    hy = hy * 31 + rd(Y, NY, r + 1);
    hx = hx * 31 + rd(X, NX, r + 7);
    hg = hg * 31 + edge(r);
  }
  out("x", hx);
  out("y", hy);
  out("e", he);
  out("edge", hg);
  out("segv", seg_n);
  out("segv addr", seg_addr);
  out("fnv X", fnv(X, sizeof X));
  out("fnv Y", fnv(Y, sizeof Y));
  say("done"); end();
  return 0;
}
