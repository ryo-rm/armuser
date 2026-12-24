// Memory calls over a range with a hole or with more than one mapping, the bytes a break leaves in its last page, and the address hint of mmap. Each
// is asked of a small mapping and of one large enough that a kernel and the layer may place it elsewhere.
#include "sys.h"

enum { PAGE = 4096, MADV_DONTNEED = 4, MREMAP_MAYMOVE = 1 };

static char *map(void *at, long len, int prot) { return (char *)sys(NR_mmap, at, len, prot, 0x22, -1, 0); }

static void protect_over_a_hole(long pages) {
  static int status, pipes[2];
  char *r = map(0, pages * PAGE, 0);
  sys(NR_munmap, r + 4 * PAGE, PAGE);
  show("mprotect over a hole", sys(NR_mprotect, r, pages * PAGE, 3));
  sys(NR_pipe2, pipes, 0);
  show("write of the first page", sys(NR_write, pipes[1], r, 4));
  r[0] = 42;
  long pid = fork();
  if (pid == 0) {
    show("the child reads", r[0]);
    quit(0);
  }
  sys(NR_wait4, pid, &status, 0, 0);
  show("child status", status);
}

static void discard_over_a_hole(long pages) {
  char *a = map(0, pages * PAGE, 3);
  for (long i = 0; i < pages; i++) a[i * PAGE] = 'x';
  sys(NR_munmap, a + 3 * PAGE, PAGE);
  show("MADV_DONTNEED over a hole", sys(NR_madvise, a, pages * PAGE, MADV_DONTNEED));
  show("page 0", a[0]);
  show("page 2", a[2 * PAGE]);
  show("page 5", a[5 * PAGE]);
  a[5 * PAGE] = 'x';
  show("MADV_DONTNEED from the hole on", sys(NR_madvise, a + 3 * PAGE, 4 * PAGE, MADV_DONTNEED));
  show("page 5", a[5 * PAGE]);
}

static void move_two_mappings(long pages) {
  char *m = map(0, pages * PAGE, 3);
  sys(NR_mprotect, m + PAGE, PAGE, 1);
  show("mremap that grows across two protections", sys(NR_mremap, m, pages * PAGE, 2 * pages * PAGE, MREMAP_MAYMOVE));
  yes("mremap that shrinks across them", sys(NR_mremap, m, pages * PAGE, 2 * PAGE, 0) == (long)m);
}

static void break_within_a_page(void) {
  char *b = (char *)(((u64)sys(NR_brk, 0) + 2 * PAGE - 1) & ~(u64)(PAGE - 1));
  sys(NR_brk, b + 40 * PAGE);
  for (long i = 0; i < 40 * PAGE; i++) b[i] = 'y';
  sys(NR_brk, b + 1842);
  sys(NR_brk, b + 40 * PAGE);
  show("byte below the break that came down", b[1841]);
  show("first byte past it", b[1842]);
  show("last byte of its page", b[PAGE - 1]);
  show("first byte of the next page", b[PAGE]);
}

static void hints(long len, long hole) {
  char *h = map(0, len, 0);
  char *at = h + len / 4;
  sys(NR_munmap, at, hole);
  yes("a hint into a hole is taken", map(at, hole, 3) == at);
  sys(NR_munmap, at, hole);
  yes("an unaligned hint is rounded down to its page", map(at + 123, hole, 3) == at);
  char *other = map(h, PAGE, 3);
  yes("a taken hint is ignored", other != h && (long)other > 0);
}

int main(int argc, char **argv, char **envp) {
  protect_over_a_hole(16);
  protect_over_a_hole(512);
  discard_over_a_hole(8);
  discard_over_a_hole(512);
  move_two_mappings(8);
  move_two_mappings(512);
  break_within_a_page();
  hints(64 * PAGE, 8 * PAGE);
  hints(1024 * PAGE, 8 * PAGE);
  hints(1024 * PAGE, 256 * PAGE);
  yes("a hint past the address space is ignored", (long)map((void *)(1ul << 60), PAGE, 3) > 0);
  yes("a hint below the lowest address is moved up", (long)map((void *)PAGE, PAGE, 3) > 0);
  return 0;
}
