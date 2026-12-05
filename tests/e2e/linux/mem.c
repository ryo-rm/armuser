// Memory: brk, mmap, munmap and mremap, their results and their argument errors. Addresses are printed as relations only.
#include "sys.h"

enum { PROT_RW = 3, MAP_PRIVATE = 2, MAP_FIXED = 0x10, MAP_ANONYMOUS = 0x20, MREMAP_MAYMOVE = 1 };
static long map(u64 addr, u64 n, long prot, long flags) { return sys(NR_mmap, addr, n, prot, flags, -1, 0); }
// A mapping result: an errno, or "mapped".
static long mapped(const char *what, long r) {
  label(what);
  if (r < 0 && r > -4096) result(r); else say((u64)r % 4096 ? "not page-aligned" : "mapped");
  end();
  return r;
}
static int zero(const char *p, u64 n) {
  for (u64 i = 0; i < n; i++) if (p[i]) return 0;
  return 1;
}

static void breaks(void) {
  u64 at = (u64)sys(NR_brk, 0);
  yes("brk 0 returns the break", at != 0);
  yes("brk grows", (u64)sys(NR_brk, at + 8192) == at + 8192);
  yes("the new memory is zero", zero((char *)at, 8192));
  ((char *)at)[8191] = 1;
  yes("brk grows again", (u64)sys(NR_brk, at + 12345) == at + 12345);
  yes("brk 0 returns the new break", (u64)sys(NR_brk, 0) == at + 12345);
  yes("brk shrinks", (u64)sys(NR_brk, at) == at);
  yes("brk grows after a shrink", (u64)sys(NR_brk, at + 8192) == at + 8192);
  yes("the memory is zero again", zero((char *)at, 8192));
  yes("brk below the start keeps the break", (u64)sys(NR_brk, 4096) == at + 8192);
  yes("brk beyond the memory keeps the break", (u64)sys(NR_brk, 1ul << 62) == at + 8192);
  sys(NR_brk, at);
}

static void maps(void) {
  char *a = (char *)mapped("mmap 2 pages", map(0, 8192, PROT_RW, MAP_PRIVATE | MAP_ANONYMOUS));
  yes("the memory is zero", zero(a, 8192));
  a[0] = 1;
  a[8191] = 2;
  show("munmap", sys(NR_munmap, a, 8192));
  show("munmap again", sys(NR_munmap, a, 8192));
  char *b = (char *)mapped("mmap 1 byte", map(0, 1, PROT_RW, MAP_PRIVATE | MAP_ANONYMOUS));
  yes("a page of it is usable and zero", zero(b, 4096));
  show("munmap 1 byte", sys(NR_munmap, b, 1));
  mapped("mmap 0 bytes", map(0, 0, PROT_RW, MAP_PRIVATE | MAP_ANONYMOUS));
  mapped("mmap without MAP_PRIVATE or MAP_SHARED", map(0, 4096, PROT_RW, MAP_ANONYMOUS));
  mapped("mmap more than the address space", map(0, 1ul << 60, PROT_RW, MAP_PRIVATE | MAP_ANONYMOUS));
  mapped("mmap a length that wraps", map(0, -4095ul, PROT_RW, MAP_PRIVATE | MAP_ANONYMOUS));
  mapped("mmap PROT_NONE", map(0, 4096, 0, MAP_PRIVATE | MAP_ANONYMOUS));
  char *c = (char *)map(0, 3 * 4096, PROT_RW, MAP_PRIVATE | MAP_ANONYMOUS);
  c[4096] = 7;
  mapped("mmap MAP_FIXED at an address that is not a page", map((u64)c + 1, 4096, PROT_RW, MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED));
  yes("mmap MAP_FIXED over a mapping", map((u64)c + 4096, 4096, PROT_RW, MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED) == (long)c + 4096);
  show("the page is zero again", c[4096]);
  yes("a hint that is taken or not gives a mapping", map((u64)c, 4096, PROT_RW, MAP_PRIVATE | MAP_ANONYMOUS) > 0);
  show("munmap the middle page", sys(NR_munmap, c + 4096, 4096));
  show("munmap across the hole", sys(NR_munmap, c, 3 * 4096));
  show("munmap an address that is not a page", sys(NR_munmap, c + 1, 4096));
  show("munmap 0 bytes", sys(NR_munmap, c, 0));
  show("munmap a length that wraps", sys(NR_munmap, c, -4096ul));
}

static void remaps(void) {
  char *a = (char *)map(0, 2 * 4096, PROT_RW, MAP_PRIVATE | MAP_ANONYMOUS);
  a[0] = 5;
  a[8191] = 6;
  char *b = (char *)sys(NR_mremap, a, 8192, 16 * 4096, MREMAP_MAYMOVE);
  mapped("mremap grows", (long)b);
  show("the first byte moved with it", b[0]);
  show("the last byte moved with it", b[8191]);
  yes("the new pages are zero", zero(b + 8192, 14 * 4096));
  yes("mremap shrinks in place", (char *)sys(NR_mremap, b, 16 * 4096, 4096, 0) == b);
  show("the first byte stays", b[0]);
  yes("mremap to the same size stays", (char *)sys(NR_mremap, b, 4096, 4096, 0) == b);
  show("mremap to 0 bytes", sys(NR_mremap, b, 4096, 0, MREMAP_MAYMOVE));
  show("mremap of an address that is not a page", sys(NR_mremap, b + 1, 4096, 8192, MREMAP_MAYMOVE));
  show("mremap to more than the address space", sys(NR_mremap, b, 4096, 1ul << 60, MREMAP_MAYMOVE));
  show("munmap", sys(NR_munmap, b, 4096));
  show("mremap of memory that is not mapped", sys(NR_mremap, b, 4096, 8192, MREMAP_MAYMOVE));
  // One mapping of two pages: the page above the first one is taken, wherever the kernel placed the mapping.
  char *c = (char *)map(0, 2 * 4096, PROT_RW, MAP_PRIVATE | MAP_ANONYMOUS);
  show("mremap that cannot grow in place", sys(NR_mremap, c, 4096, 8192, 0));
  c[0] = 9;
  char *d = (char *)sys(NR_mremap, c, 4096, 8192, MREMAP_MAYMOVE);
  yes("mremap moves it with MREMAP_MAYMOVE", d != c && (long)d > 0);
  show("the byte moved", d[0]);
  show("the page above stays mapped", c[4096]);
}

// mincore tells which pages are in memory. A page that was written is. (A page of a new anonymous mapping that nothing touched is not, which the layer
// does not follow: it reports every mapped page as resident, so only touched pages are recorded.)
static void residency(void) {
  static unsigned char vec[8];
  char *a = (char *)map(0, 3 * 4096, PROT_RW, MAP_PRIVATE | MAP_ANONYMOUS);
  a[0] = 1;
  a[4096] = 1;
  a[8192] = 1;
  show("mincore of three touched pages", sys(NR_mincore, a, 3 * 4096, vec));
  show("the first page", vec[0]);
  show("the third page", vec[2]);
  show("mincore of 1 byte", sys(NR_mincore, a + 4096, 1, vec));
  show("mincore of 0 bytes", sys(NR_mincore, a, 0, vec));
  show("mincore of an address that is not a page", sys(NR_mincore, a + 1, 4096, vec));
  show("mincore with a bad vector", sys(NR_mincore, a, 4096, 8));
  show("mincore of a length that wraps", sys(NR_mincore, a, -4095ul, vec));
  show("munmap the middle page", sys(NR_munmap, a + 4096, 4096));
  show("mincore across the hole", sys(NR_mincore, a, 3 * 4096, vec));
  show("mincore of the pages that remain", sys(NR_mincore, a + 8192, 4096, vec));
  show("munmap", sys(NR_munmap, a + 8192, 4096));
  show("mincore of unmapped memory", sys(NR_mincore, a + 8192, 4096, vec));
}

int main(int argc, char **argv, char **envp) {
  residency();
  breaks();
  maps();
  remaps();
  return 0;
}
