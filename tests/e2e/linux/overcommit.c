// Overcommit: a private anonymous mapping far larger than what the program touches is granted, also when the mappings together are larger than the
// memory of the machine. Its pages are zeros until they are written, MADV_DONTNEED and a fixed mapping make them zeros again, mremap keeps what was
// written and fork copies it. Nothing printed depends on how much memory the machine has: no mapping is touched for more than a few pages. The pages
// that mincore is asked about lie megabytes away from every touched page, so that a kernel that backs a touched page with a huge page answers the same.
#include "sys.h"

enum { PROT_RW = 3, MAP_PRIVATE = 2, MAP_FIXED = 0x10, MAP_ANONYMOUS = 0x20, MADV_DONTNEED = 4, MREMAP_MAYMOVE = 1 };
#define PG 4096ul
#define MB (1ul << 20)

static char *map(u64 addr, u64 n, long flags) { return (char *)sys(NR_mmap, addr, n, PROT_RW, MAP_PRIVATE | MAP_ANONYMOUS | flags, -1, 0); }
// A mapping result: an errno, or "mapped".
static void mapped(const char *what, char *at) {
  long r = (long)at;
  label(what);
  if (r < 0 && r > -4096) result(r); else say((u64)r % PG ? "not page-aligned" : "mapped");
  end();
}
static int zero(const char *p, u64 n) {
  for (u64 i = 0; i < n; i++) if (p[i]) return 0;
  return 1;
}
// Whether the page at p is in memory, as mincore tells it.
static long resident(const char *what, char *p) {
  unsigned char vec[1] = {0};
  long r = sys(NR_mincore, p, PG, vec);
  return show(what, r < 0 ? r : vec[0] & 1);
}

static void reserve(void) {
  const u64 n = 256 * MB;
  char *a = map(0, n, 0);
  mapped("a mapping of 256 MiB", a);
  yes("its first and its last byte are zero", a[0] == 0 && a[n - 1] == 0);
  a[0] = 1;
  a[n / 2] = 2;
  a[n - 1] = 3;
  show("the first byte", a[0]);
  show("the middle byte", a[n / 2]);
  show("the last byte", a[n - 1]);
  resident("mincore of the first page, which was written", a);
  resident("mincore of a page that nothing touched", a + 100 * MB);
  // Three more: a gigabyte in all.
  char *b = map(0, n, 0), *c = map(0, n, 0), *d = map(0, n, 0);
  mapped("a second mapping of 256 MiB", b);
  mapped("a third", c);
  mapped("a fourth", d);
  d[n - 1] = 4;
  show("the last byte of the fourth", d[n - 1]);
  show("munmap of the second, the third and the fourth", sys(NR_munmap, b, n) | sys(NR_munmap, c, n) | sys(NR_munmap, d, n));
  show("munmap of 64 MiB in the middle of the first, around the middle byte", sys(NR_munmap, a + 96 * MB, 64 * MB));
  resident("mincore of a page of the hole", a + 100 * MB);
  show("mprotect across the hole", sys(NR_mprotect, a, n, PROT_RW));
  show("mprotect of the part below the hole", sys(NR_mprotect, a, 96 * MB, PROT_RW));
  show("the first byte stays", a[0]);
  show("the last byte stays", a[n - 1]);
  show("munmap of what is left, the hole included", sys(NR_munmap, a, n));
}

static void advice(void) {
  char *a = map(0, 64 * MB, 0);
  for (u64 i = 0; i < 16; i++) a[i * PG] = (char)(i + 1);
  a[48 * MB] = 20;
  show("madvise MADV_DONTNEED of eight written pages", sys(NR_madvise, a, 8 * PG, MADV_DONTNEED));
  yes("they read as zeros", zero(a, 8 * PG));
  show("the page after them keeps its byte", a[8 * PG]);
  show("madvise MADV_DONTNEED of 16 MiB around a written page", sys(NR_madvise, a + 40 * MB, 16 * MB, MADV_DONTNEED));
  resident("mincore of that page", a + 48 * MB);
  show("it reads as zero", a[48 * MB]);
  a[0] = 7;
  show("a page that was given back takes a byte again", a[0]);
  char *f = map((u64)a + 8 * PG, 4 * PG, MAP_FIXED);
  yes("a fixed mapping over four written pages is placed there", f == a + 8 * PG);
  yes("they read as zeros", zero(f, 4 * PG));
  show("the page after them keeps its byte", a[12 * PG]);
  show("the first page keeps its byte", a[0]);
  show("munmap", sys(NR_munmap, a, 64 * MB));
}

static void remap(void) {
  char *a = map(0, 4 * MB, 0);
  a[0] = 5;
  a[4 * MB - 1] = 6;
  char *b = (char *)sys(NR_mremap, a, 4 * MB, 128 * MB, MREMAP_MAYMOVE);
  mapped("mremap from 4 MiB to 128 MiB", b);
  show("the first byte moved with it", b[0]);
  show("the last byte moved with it", b[4 * MB - 1]);
  yes("the new pages are zero at both ends", b[4 * MB] == 0 && b[128 * MB - 1] == 0);
  b[128 * MB - 1] = 7;
  yes("mremap shrinks to 2 MiB in place", (char *)sys(NR_mremap, b, 128 * MB, 2 * MB, 0) == b);
  show("the first byte stays", b[0]);
  resident("mincore of a page that was cut off", b + 100 * MB);
  char *c = (char *)sys(NR_mremap, b, 2 * MB, 128 * MB, MREMAP_MAYMOVE);
  mapped("mremap grows it to 128 MiB again", c);
  show("the first byte is there", c[0]);
  yes("the last byte is zero again", c[128 * MB - 1] == 0);
  // A mapping of two pages that grows to 16 MiB.
  char *s = map(0, 2 * PG, 0);
  s[0] = 8;
  s[2 * PG - 1] = 9;
  char *t = (char *)sys(NR_mremap, s, 2 * PG, 16 * MB, MREMAP_MAYMOVE);
  mapped("mremap from two pages to 16 MiB", t);
  show("its first byte", t[0]);
  show("the last byte of its second page", t[2 * PG - 1]);
  yes("the rest is zero at both ends", t[2 * PG] == 0 && t[16 * MB - 1] == 0);
  show("mremap of a part that is not mapped", sys(NR_mremap, c + 64 * MB, PG, 2 * PG, 0) < 0 ? 0 : 1);
  show("munmap", sys(NR_munmap, c, 128 * MB) | sys(NR_munmap, t, 16 * MB));
}

// A shared anonymous mapping is granted like a private one, and its pages are zeros until they are written. MADV_DONTNEED keeps what was
// written: the memory is an object of its own, which the mapping shows again.
static void shared(void) {
  const u64 n = 32 * MB;
  char *a = (char *)sys(NR_mmap, 0, n, PROT_RW, 1 | MAP_ANONYMOUS, -1, 0);   // MAP_SHARED
  mapped("a shared anonymous mapping of 32 MiB", a);
  yes("its first and its last byte are zero", a[0] == 0 && a[n - 1] == 0);
  a[0] = 1;
  a[n - 1] = 2;
  resident("mincore of a page of it that nothing touched", a + 16 * MB);
  show("madvise MADV_DONTNEED of all of it", sys(NR_madvise, a, n, MADV_DONTNEED));
  show("the first byte stays", a[0]);
  show("the last byte stays", a[n - 1]);
  char *b = (char *)sys(NR_mremap, a, n, 2 * n, MREMAP_MAYMOVE);
  mapped("mremap grows it to 64 MiB", b);
  show("the first byte is there", b[0]);
  show("the byte that was the last is there", b[n - 1]);
  show("munmap", sys(NR_munmap, b, 2 * n));
}

static void forks(void) {
  const u64 n = 96 * MB;
  char *a = map(0, n, 0);
  a[0] = 1;
  a[n - 1] = 2;
  long pid = fork();
  if (pid == 0) {
    int seen = (a[0] == 1) + 2 * (a[n - 1] == 2) + 4 * (a[n / 2] == 0);
    a[0] = 3;
    a[n / 2] = 4;
    quit(seen + 8 * (a[0] == 3) + 16 * (a[n / 2] == 4));
  }
  int status = 0;
  yes("the child is waited for", sys(NR_wait4, pid, &status, 0, 0) == pid);
  show("what the child saw of the mapping and of its own writes", status >> 8);
  show("the first byte of the parent", a[0]);
  show("the middle byte of the parent", a[n / 2]);
  show("the last byte of the parent", a[n - 1]);
}

int main(int argc, char **argv, char **envp) {
  reserve();
  advice();
  remap();
  forks();
  shared();
  return 0;
}
