// The calls of the group memory (guest memory), as the kernel answers them. MS_INVALIDATE is left out: the layer stops at it by name (a locked page makes it EBUSY). This program holds the cases of crates/linux/src/calls/memory.rs.
#include "sys.h"

enum {
  NR_mlock = 228, NR_munlock = 229, NR_mlockall = 230, NR_munlockall = 231, NR_mlock2 = 284, NR_msync = 227,
  PROT_RW = 3, MAP_PRIVATE = 2, MAP_ANONYMOUS = 0x20,
  MAP_FIXED = 0x10, MAP_FIXED_NOREPLACE = 0x100000, PROT_NONE = 0,
  MAP_SHARED = 1, MAP_NORESERVE = 0x4000, MAP_HUGETLB = 0x40000, HUGE_SHIFT = 26,
  MS_ASYNC = 1, MS_INVALIDATE = 2, MS_SYNC = 4,
  MCL_CURRENT = 1, MCL_FUTURE = 2, MCL_ONFAULT = 4, MLOCK_ONFAULT = 1,
  NR_setuid = 146, MADV_WIPEONFORK = 18, MREMAP_MAYMOVE = 1,
};
#define PG 4096ul

static char *anon(u64 pages) { return (char *)sys(NR_mmap, 0, pages * PG, PROT_RW, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0); }

static void msyncs(void) {
  char *a = anon(3);
  a[0] = 1;
  show("msync MS_SYNC", sys(NR_msync, a, 3 * PG, MS_SYNC));
  show("msync MS_ASYNC", sys(NR_msync, a, 3 * PG, MS_ASYNC));
  show("msync no flag", sys(NR_msync, a, 3 * PG, 0));
  show("msync MS_ASYNC|MS_SYNC", sys(NR_msync, a, 3 * PG, MS_ASYNC | MS_SYNC));
  show("msync an unknown flag", sys(NR_msync, a, 3 * PG, 8 | MS_SYNC));
  show("msync a flag beyond 32 bits", sys(NR_msync, a, 3 * PG, (1ul << 32) | MS_SYNC));
  show("msync an address that is not a page", sys(NR_msync, a + 1, PG, MS_SYNC));
  show("msync 0 bytes", sys(NR_msync, a, 0, MS_SYNC));
  show("msync 0 bytes at an address that is not a page", sys(NR_msync, a + 1, 0, MS_SYNC));
  show("msync 0 bytes at an unmapped address", sys(NR_msync, 0x10000, 0, MS_SYNC));
  show("msync 1 byte", sys(NR_msync, a, 1, MS_SYNC));
  show("msync 0 bytes with MS_ASYNC|MS_SYNC", sys(NR_msync, a, 0, MS_ASYNC | MS_SYNC));
  show("msync 0 bytes with an unknown flag", sys(NR_msync, a, 0, 8));
  show("msync a length that wraps", sys(NR_msync, a, -1ul, MS_SYNC));
  show("msync a length that wraps past the page", sys(NR_msync, a, -4095ul, MS_SYNC));
  show("msync an unmapped page", sys(NR_msync, 0x10000, PG, MS_SYNC));
  show("msync past the end of the address space", sys(NR_msync, -PG, 2 * PG, MS_SYNC));
  show("msync the last page of the address space", sys(NR_msync, -PG, PG, MS_SYNC));
  sys(NR_munmap, a + PG, PG);
  show("msync across a hole", sys(NR_msync, a, 3 * PG, MS_SYNC));
  show("msync the page before the hole", sys(NR_msync, a, PG, MS_SYNC));
  show("msync from the hole", sys(NR_msync, a + PG, 2 * PG, MS_ASYNC));
}

static void locks(void) {
  char *a = anon(3);
  show("mlock 3 pages", sys(NR_mlock, a, 3 * PG));
  show("mlock again", sys(NR_mlock, a, PG));
  show("munlock 1 page", sys(NR_munlock, a + PG, PG));
  show("munlock 3 pages", sys(NR_munlock, a, 3 * PG));
  show("munlock pages that are not locked", sys(NR_munlock, a, 3 * PG));
  show("mlock an address that is not a page", sys(NR_mlock, a + 1, 1));
  show("munlock an address that is not a page", sys(NR_munlock, a + 1, 1));
  show("mlock a range that ends inside a page", sys(NR_mlock, a + PG + 5, 2 * PG - 10));
  show("mlock 0 bytes", sys(NR_mlock, a, 0));
  show("munlock 0 bytes", sys(NR_munlock, a, 0));
  show("mlock 0 bytes at an unmapped address", sys(NR_mlock, 0x10000, 0));
  show("munlock 0 bytes at an unmapped address", sys(NR_munlock, 0x10000, 0));
  show("mlock 0 bytes at an address that is not a page", sys(NR_mlock, a + 1, 0));
  show("munlock 0 bytes at an address that is not a page", sys(NR_munlock, a + 1, 0));
  show("mlock 0 bytes at an unmapped address that is not a page", sys(NR_mlock, 0x10001, 0));
  show("mlock past the end of the address space", sys(NR_mlock, -PG, 2 * PG));
  show("munlock past the end of the address space", sys(NR_munlock, -PG, 2 * PG));
  show("mlock the last page of the address space", sys(NR_mlock, -PG, PG));
  show("mlock a length that wraps from an address that is not a page", sys(NR_mlock, a + 1, -PG));
  show("mlock an unmapped page", sys(NR_mlock, 0x10000, PG));
  show("munlock an unmapped page", sys(NR_munlock, 0x10000, PG));
  show("mlock a length that wraps", sys(NR_mlock, a, -1ul));
  show("munlock a length that wraps", sys(NR_munlock, a, -1ul));
  show("mlock a length beyond the address space", sys(NR_mlock, a, 1ul << 60));
  show("munlock a length beyond the address space", sys(NR_munlock, a, 1ul << 60));
  sys(NR_munmap, a + PG, PG);
  show("mlock across a hole", sys(NR_mlock, a, 3 * PG));
  show("munlock across a hole", sys(NR_munlock, a, 3 * PG));
  show("mlock the page before the hole", sys(NR_mlock, a, PG));
  show("munlock the page before the hole", sys(NR_munlock, a, PG));
  char *s = (char *)(u64)sys(NR_brk, 0);
  show("mlock the stack of the process", sys(NR_mlock, (u64)&s & ~(PG - 1), PG));
  show("munlock the stack of the process", sys(NR_munlock, (u64)&s & ~(PG - 1), PG));
}

static void lock2(void) {
  char *a = anon(2);
  show("mlock2 flags 0", sys(NR_mlock2, a, 2 * PG, 0));
  show("mlock2 MLOCK_ONFAULT", sys(NR_mlock2, a, 2 * PG, MLOCK_ONFAULT));
  show("mlock2 flags 2", sys(NR_mlock2, a, 2 * PG, 2));
  show("mlock2 flags 3", sys(NR_mlock2, a, 2 * PG, 3));
  show("mlock2 a flag beyond 32 bits", sys(NR_mlock2, a, 2 * PG, 1ul << 32));
  show("mlock2 0 bytes", sys(NR_mlock2, a, 0, MLOCK_ONFAULT));
  show("mlock2 0 bytes with a bad flag", sys(NR_mlock2, a, 0, 2));
  show("mlock2 an address that is not a page", sys(NR_mlock2, a + 1, 1, MLOCK_ONFAULT));
  show("mlock2 an unmapped page", sys(NR_mlock2, 0x10000, PG, MLOCK_ONFAULT));
  show("mlock2 an unmapped page with a bad flag", sys(NR_mlock2, 0x10000, PG, 2));
  show("munlock after mlock2", sys(NR_munlock, a, 2 * PG));
}

static void lockall(void) {
  show("mlockall 0", sys(NR_mlockall, 0));
  show("mlockall MCL_ONFAULT alone", sys(NR_mlockall, MCL_ONFAULT));
  show("mlockall 8", sys(NR_mlockall, 8));
  show("mlockall a flag beyond 32 bits", sys(NR_mlockall, (1ul << 32) | MCL_CURRENT));
  show("mlockall MCL_CURRENT", sys(NR_mlockall, MCL_CURRENT));
  show("mlockall MCL_FUTURE", sys(NR_mlockall, MCL_FUTURE));
  show("mlockall MCL_CURRENT|MCL_FUTURE", sys(NR_mlockall, MCL_CURRENT | MCL_FUTURE));
  show("mlockall MCL_CURRENT|MCL_ONFAULT", sys(NR_mlockall, MCL_CURRENT | MCL_ONFAULT));
  show("mlockall MCL_FUTURE|MCL_ONFAULT", sys(NR_mlockall, MCL_FUTURE | MCL_ONFAULT));
  show("mlockall all three", sys(NR_mlockall, MCL_CURRENT | MCL_FUTURE | MCL_ONFAULT));
  char *a = anon(2);
  yes("a mapping made under MCL_FUTURE works", (long)a > 0);
  a[0] = 1;
  show("munlock under mlockall", sys(NR_munlock, a, 2 * PG));
  show("mlock under mlockall", sys(NR_mlock, a, 2 * PG));
  show("munlockall", sys(NR_munlockall));
  show("munlockall again", sys(NR_munlockall));
  show("munlockall with arguments", sys(NR_munlockall, 1, 2, 3));
}

// MAP_FIXED_NOREPLACE: the mapping is made at the address or not at all, and an address range that holds a page of a mapping is EEXIST. Ruby's YJIT reserves its
// code region this way with PROT_NONE and opens it with mprotect. Addresses show only as relations.
static void noreplace(void) {
  const long flags = MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED_NOREPLACE;
  char *a = anon(3);
  show("noreplace over a mapping", sys(NR_mmap, a, 3 * PG, PROT_RW, flags, -1, 0));
  show("noreplace over the middle page", sys(NR_mmap, a + PG, PG, PROT_RW, flags, -1, 0));
  show("noreplace over the last page and past it", sys(NR_mmap, a + 2 * PG, 2 * PG, PROT_RW, flags, -1, 0));
  show("noreplace with MAP_FIXED too over a mapping", sys(NR_mmap, a, PG, PROT_RW, flags | MAP_FIXED, -1, 0));
  a[PG] = 7;
  sys(NR_munmap, a + PG, PG);
  long r = sys(NR_mmap, a + PG, PG, PROT_RW, flags, -1, 0);
  yes("noreplace into a hole maps there", r == (long)(a + PG));
  yes("the page of the hole is zero", a[PG] == 0);
  show("noreplace over the hole and its neighbours", sys(NR_mmap, a, 3 * PG, PROT_RW, flags, -1, 0));
  char *b = anon(8);
  sys(NR_munmap, b, 8 * PG);
  r = sys(NR_mmap, b, 8 * PG, PROT_NONE, flags, -1, 0);
  yes("noreplace at a free address with PROT_NONE", r == (long)b);
  show("the same again", sys(NR_mmap, b, 8 * PG, PROT_NONE, flags, -1, 0));
  show("a page of the range", sys(NR_mmap, b + 3 * PG, PG, PROT_NONE, flags, -1, 0));
  show("mprotect opens the reserved range", sys(NR_mprotect, b, 8 * PG, PROT_RW));
  b[5 * PG] = 9;
  yes("the reserved range is usable", b[5 * PG] == 9);
  show("noreplace at an address that is not a page", sys(NR_mmap, b + 1, PG, PROT_NONE, flags, -1, 0));
  // An area of 2 MiB is kept lazily by the layer: the same answers.
  char *c = anon(512);
  show("noreplace over a large mapping", sys(NR_mmap, c, 512 * PG, PROT_RW, flags, -1, 0));
  show("noreplace over one page of it", sys(NR_mmap, c + 100 * PG, PG, PROT_RW, flags, -1, 0));
  sys(NR_munmap, c, 512 * PG);
  r = sys(NR_mmap, c, 512 * PG, PROT_NONE, flags, -1, 0);
  yes("noreplace at the free address of a large mapping", r == (long)c);
  show("the same again, large", sys(NR_mmap, c, 512 * PG, PROT_NONE, flags, -1, 0));
  show("mprotect opens the large range", sys(NR_mprotect, c, 512 * PG, PROT_RW));
  c[300 * PG] = 3;
  yes("the large range is usable", c[300 * PG] == 3);
  sys(NR_munmap, c + 100 * PG, PG);
  r = sys(NR_mmap, c + 100 * PG, PG, PROT_RW, flags, -1, 0);
  yes("noreplace into a hole of a large mapping", r == (long)(c + 100 * PG));
  show("noreplace over the stack of the process", sys(NR_mmap, (u64)&r & ~(PG - 1), PG, PROT_RW, flags, -1, 0));
  show("noreplace of zero bytes", sys(NR_mmap, b, 0, PROT_RW, flags, -1, 0));
}

// MAP_HUGETLB on a kernel with no huge page reserved: what PHP's opcache meets first and answers with a fallback to ordinary pages.
static void hugetlb(void) {
  const long anon_flags = MAP_PRIVATE | MAP_ANONYMOUS | MAP_HUGETLB;
  const u64 mib = 1ul << 20;
  show("hugetlb private, 2 MiB", sys(NR_mmap, 0, 2 * mib, PROT_RW, anon_flags, -1, 0));
  show("hugetlb private, 4 MiB", sys(NR_mmap, 0, 4 * mib, PROT_RW, anon_flags, -1, 0));
  show("hugetlb private, 4 KiB", sys(NR_mmap, 0, PG, PROT_RW, anon_flags, -1, 0));
  show("hugetlb private, 0 bytes", sys(NR_mmap, 0, 0, PROT_RW, anon_flags, -1, 0));
  show("hugetlb shared, 2 MiB", sys(NR_mmap, 0, 2 * mib, PROT_RW, MAP_SHARED | MAP_ANONYMOUS | MAP_HUGETLB, -1, 0));
  show("hugetlb shared, 4 KiB", sys(NR_mmap, 0, PG, PROT_RW, MAP_SHARED | MAP_ANONYMOUS | MAP_HUGETLB, -1, 0));
  show("hugetlb with the size 64 KiB", sys(NR_mmap, 0, 2 * mib, PROT_RW, anon_flags | (16ul << HUGE_SHIFT), -1, 0));
  show("hugetlb with the size 2 MiB", sys(NR_mmap, 0, 2 * mib, PROT_RW, anon_flags | (21ul << HUGE_SHIFT), -1, 0));
  show("hugetlb with the size 32 MiB", sys(NR_mmap, 0, 32 * mib, PROT_RW, anon_flags | (25ul << HUGE_SHIFT), -1, 0));
  show("hugetlb with the size 512 MiB", sys(NR_mmap, 0, 512 * mib, PROT_RW, anon_flags | (29ul << HUGE_SHIFT), -1, 0));
  show("hugetlb with the size 1 GiB", sys(NR_mmap, 0, 1024 * mib, PROT_RW, anon_flags | (30ul << HUGE_SHIFT), -1, 0));
  show("hugetlb with the size 16 GiB", sys(NR_mmap, 0, 16 * 1024 * mib, PROT_RW, anon_flags | (34ul << HUGE_SHIFT), -1, 0));
  show("hugetlb with a size that no page has", sys(NR_mmap, 0, 2 * mib, PROT_RW, anon_flags | (12ul << HUGE_SHIFT), -1, 0));
  yes("a size without MAP_HUGETLB is ignored", sys(NR_mmap, 0, 2 * mib, PROT_RW, MAP_PRIVATE | MAP_ANONYMOUS | (21ul << HUGE_SHIFT), -1, 0) > 0);
  show("hugetlb at a fixed address", sys(NR_mmap, 0x40000000, 2 * mib, PROT_RW, anon_flags | MAP_FIXED, -1, 0));
  show("hugetlb with a length that wraps", sys(NR_mmap, 0, -1ul, PROT_RW, anon_flags, -1, 0));
  show("hugetlb with a descriptor", sys(NR_mmap, 0, 2 * mib, PROT_RW, MAP_PRIVATE | MAP_HUGETLB, 0, 0));
  show("hugetlb at a fixed address that is not a huge page", sys(NR_mmap, 0x40001000, 2 * mib, PROT_RW, anon_flags | MAP_FIXED, -1, 0));
  show("hugetlb with a descriptor that is not open", sys(NR_mmap, 0, 2 * mib, PROT_RW, MAP_PRIVATE | MAP_HUGETLB, 99, 0));
  show("hugetlb with neither private nor shared", sys(NR_mmap, 0, 2 * mib, PROT_RW, MAP_ANONYMOUS | MAP_HUGETLB, -1, 0));
  // MAP_NORESERVE leaves out the reservation, so the kernel maps the area and a touch of it is SIGBUS: the layer stops by name there (tests/unit/linux/memory.cpp).
  char *a = anon(1);
  yes("an ordinary mapping follows", (long)a > 0);
}

// The exit status of the child pid, or -1.
static long status_of(long pid) {
  int status = 0;
  return pid > 0 && sys(NR_wait4, pid, &status, 0, 0) == pid ? (status >> 8) & 0xff : -1;
}

// MADV_WIPEONFORK is kept by the mapping: the child of a fork reads zeros, and so does the child of that child, which wrote to the memory again
// before it forked. A mapping that mremap moved keeps it too. Each case runs on a page (the layer keeps it in its direct region) and on 2 MiB
// (a lazy area there).
static void wipe_on_fork(u64 pages, const char *what) {
  char *a = anon(pages);
  show(what, sys(NR_madvise, a, pages * PG, MADV_WIPEONFORK));
  a[0] = 1;
  long pid = fork();
  if (pid == 0) {
    long seen = a[0];
    a[0] = 2;
    long grandchild = fork();
    if (grandchild == 0) quit(a[0]);
    quit((int)(seen | status_of(grandchild) << 4));
  }
  show("the bytes the child and its child read", status_of(pid));
  show("the parent keeps its byte", a[0]);
  // The part that moves is the first of two parts, so that it cannot grow where it is.
  char *b = anon(2 * pages);
  sys(NR_madvise, b, pages * PG, MADV_WIPEONFORK);
  b[0] = 3;
  char *c = (char *)sys(NR_mremap, b, pages * PG, 2 * pages * PG, MREMAP_MAYMOVE);
  yes("mremap moved the mapping", (long)c > 0 && c != b);
  show("its byte moved with it", c[0]);
  pid = fork();
  if (pid == 0) quit(c[0]);
  show("the byte the child reads after the move", status_of(pid));
  show("the parent keeps its byte after the move", c[0]);
}

// mincore of a reservation (PROT_NONE, private, anonymous) that nothing has opened: no page is in memory.
static void reservation(void) {
  unsigned char vec[16];
  for (int i = 0; i < 16; i++) vec[i] = 0xff;
  char *a = (char *)sys(NR_mmap, 0, 16 * PG, PROT_NONE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
  show("mincore of a reservation", sys(NR_mincore, a, 16 * PG, vec));
  long in_memory = 0;
  for (int i = 0; i < 16; i++) in_memory += vec[i] & 1;
  show("its pages in memory", in_memory);
}

// A shared mapping at a fixed address inside the heap goes when the break comes down past it: after the break has grown again the range is heap,
// and the process forks.
static void heap_mapping(void) {
  char *brk = (char *)(u64)sys(NR_brk, 0);
  char *base = (char *)(((u64)brk + PG - 1) & ~(PG - 1));
  yes("the break grows", (char *)(u64)sys(NR_brk, base + 8 * PG) == base + 8 * PG);
  yes("a shared mapping inside the heap", (char *)(u64)sys(NR_mmap, base + PG, PG, PROT_RW, MAP_SHARED | MAP_ANONYMOUS | MAP_FIXED, -1, 0) == base + PG);
  base[PG] = 5;
  yes("the break comes down", (char *)(u64)sys(NR_brk, brk) == brk);
  yes("the break grows again", (char *)(u64)sys(NR_brk, base + 8 * PG) == base + 8 * PG);
  show("the page where the mapping was", base[PG]);
  long pid = fork();
  if (pid == 0) quit(9);
  show("a fork after it", status_of(pid));
  sys(NR_brk, brk);
}

// A process without privilege may lock RLIMIT_MEMLOCK bytes, 8 MiB: one call for more is ENOMEM, also where the range is not mapped or wraps.
static void unprivileged_lock(void) {
  long pid = fork();
  if (pid == 0) {
    char *a = (char *)sys(NR_mmap, 0, 16ul << 20, PROT_RW, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    show("mlock 16 MiB as the first user", sys(NR_mlock, a, 16ul << 20));
    sys(NR_munlock, a, 16ul << 20);
    show("setuid", sys(NR_setuid, 1000));
    show("mlock a page without privilege", sys(NR_mlock, a, PG));
    show("mlock 16 MiB without privilege", sys(NR_mlock, a, 16ul << 20));
    show("mlock2 16 MiB without privilege", sys(NR_mlock2, a, 16ul << 20, MLOCK_ONFAULT));
    show("mlock one byte more than 8 MiB without privilege", sys(NR_mlock, a + PG, (8ul << 20) + 1));
    show("mlock a length that wraps without privilege", sys(NR_mlock, a + PG + 1, -PG));
    show("mlock 16 MiB that are not mapped without privilege", sys(NR_mlock, 0x10000, 16ul << 20));
    show("munlock 16 MiB without privilege", sys(NR_munlock, a, 16ul << 20));
    quit(0);
  }
  status_of(pid);
}

int main(int argc, char **argv, char **envp) {
  (void)argc;
  (void)argv;
  (void)envp;
  wipe_on_fork(1, "madvise MADV_WIPEONFORK of a page");
  wipe_on_fork(512, "madvise MADV_WIPEONFORK of 2 MiB");
  reservation();
  heap_mapping();
  unprivileged_lock();
  msyncs();
  locks();
  lock2();
  lockall();
  noreplace();
  hugetlb();
  return 0;
}
