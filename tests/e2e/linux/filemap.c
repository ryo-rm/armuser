// File-backed memory: private mappings of a file, the way the dynamic linker uses them (an offset, a fixed mapping over a reservation, a partial
// unmap), the errors of the arguments, mprotect. Addresses are printed as relations only. A shared mapping of a file stops the layer, so the
// kernel's answer to it is not recorded here.
#include "sys.h"

enum { PROT_READ = 1, PROT_RW = 3, MAP_PRIVATE = 2, MAP_FIXED = 0x10, MAP_ANONYMOUS = 0x20, SEEK_CUR = 1, PAGE = 4096, BIG = 10000 };
static long open(const char *path, long flags, long mode) { return sys(NR_openat, AT_FDCWD, path, flags, mode); }
static long map(u64 addr, u64 n, long prot, long flags, long fd, long off) { return sys(NR_mmap, addr, n, prot, flags, fd, off); }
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
// The byte i of the test file /work/big.
static u8 pattern(u64 i) { return (u8)(i * 7 % 251 + 1); }
static int is_pattern(const char *p, u64 from, u64 n) {
  for (u64 i = 0; i < n; i++) if ((u8)p[i] != pattern(from + i)) return 0;
  return 1;
}

static void make_big(void) {
  static u8 b[BIG];
  for (u64 i = 0; i < BIG; i++) b[i] = pattern(i);
  long fd = open("/work/big", O_CREAT | O_RDWR, 0644);
  show("write the test file", sys(NR_write, fd, b, BIG));
  sys(NR_close, fd);
}

static void small(void) {
  long fd = open("/file.txt", 0, 0);
  char head[4];
  show("read 4 bytes", sys(NR_read, fd, head, 4));
  char *m = (char *)mapped("map the file", map(0, 19, PROT_READ, MAP_PRIVATE, fd, 0));
  show("the position of the file after mmap", sys(NR_lseek, fd, 0, SEEK_CUR));
  show_text("the mapping shows the file", m, 19);
  yes("the rest of the page is zero", zero(m + 19, PAGE - 19));
  sys(NR_close, fd);
  show("a byte after the file is closed", m[4]);
  show("munmap", sys(NR_munmap, m, 19));

  fd = open("/file.txt", 0, 0);
  char *w = (char *)mapped("map the file writable, private, from a read-only descriptor", map(0, 19, PROT_RW, MAP_PRIVATE, fd, 0));
  w[0] = 'X';
  show_text("the mapping shows the change", w, 4);
  char back[4];
  show_text("the file does not", back, sys(NR_pread64, fd, back, 4, 0));
  sys(NR_close, fd);
  sys(NR_munmap, w, 19);
}

static void arguments(void) {
  long fd = open("/file.txt", 0, 0);
  mapped("an offset that is not a page", map(0, 4096, PROT_READ, MAP_PRIVATE, fd, 1));
  mapped("zero bytes", map(0, 0, PROT_READ, MAP_PRIVATE, fd, 0));
  mapped("a descriptor that is not open", map(0, 4096, PROT_READ, MAP_PRIVATE, 99, 0));
  // Which argument is checked first: these calls have two faults each.
  mapped("an offset that is not a page, and a descriptor that is not open", map(0, 4096, PROT_READ, MAP_PRIVATE, 99, 1));
  mapped("zero bytes, and a descriptor that is not open", map(0, 0, PROT_READ, MAP_PRIVATE, 99, 0));
  mapped("an offset that is not a page, and zero bytes", map(0, 0, PROT_READ, MAP_PRIVATE, fd, 1));
  mapped("an offset that is not a page, anonymous", map(0, 4096, PROT_READ, MAP_PRIVATE | MAP_ANONYMOUS, -1, 1));
  mapped("zero bytes, anonymous", map(0, 0, PROT_READ, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0));
  mapped("neither private nor shared, and a descriptor that is not open", map(0, 4096, PROT_READ, 0, 99, 0));
  mapped("an offset past the end of the file", map(0, 4096, PROT_READ, MAP_PRIVATE, fd, 8 * PAGE));
  mapped("an offset and a length that overflow", map(0, 2 * PAGE, PROT_READ, MAP_PRIVATE, fd, -4096));
  long dir = open("/dir", O_DIRECTORY, 0);
  mapped("a directory", map(0, 4096, PROT_READ, MAP_PRIVATE, dir, 0));
  int p[2];
  sys(NR_pipe2, p, 0);
  mapped("a pipe", map(0, 4096, PROT_READ, MAP_PRIVATE, p[0], 0));
  long wr = open("/work/out", O_CREAT | O_WRONLY, 0644);
  mapped("a file open to write only", map(0, 4096, PROT_READ, MAP_PRIVATE, wr, 0));
  mapped("an anonymous mapping ignores the descriptor", map(0, 4096, PROT_READ, MAP_PRIVATE | MAP_ANONYMOUS, wr, 0));
  sys(NR_close, fd);
  sys(NR_close, dir);
}

static void linker(void) {
  long fd = open("/work/big", 0, 0);
  // The second page of the file, and its end inside the last page.
  char *m = (char *)mapped("map from an offset", map(0, BIG - PAGE, PROT_READ, MAP_PRIVATE, fd, PAGE));
  yes("the bytes are those of the file at that offset", is_pattern(m, PAGE, BIG - PAGE));
  yes("the bytes past the end of the file in the last page are zero", zero(m + (BIG - PAGE), 2 * PAGE - (BIG - PAGE)));
  show("munmap", sys(NR_munmap, m, 2 * PAGE));

  // A reservation of three pages, then the file over its second page, as an interpreter lays a library over its address range.
  char *r = (char *)mapped("reserve three pages", map(0, 3 * PAGE, PROT_READ, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0));
  yes("the file goes over the middle page", map((u64)r + PAGE, PAGE, PROT_READ, MAP_PRIVATE | MAP_FIXED, fd, 0) == (long)r + PAGE);
  yes("the first page is still the reservation", zero(r, PAGE));
  yes("the middle page is the file", is_pattern(r + PAGE, 0, PAGE));
  yes("the last page is still the reservation", zero(r + 2 * PAGE, PAGE));
  show("mprotect the whole range", sys(NR_mprotect, r, 3 * PAGE, PROT_READ));
  show("munmap the middle page", sys(NR_munmap, r + PAGE, PAGE));
  show("mprotect across the hole", sys(NR_mprotect, r, 3 * PAGE, PROT_RW));
  show("mprotect the first page", sys(NR_mprotect, r, PAGE, PROT_RW));
  show("mprotect the last page", sys(NR_mprotect, r + 2 * PAGE, PAGE, PROT_READ));
  show("mprotect the hole", sys(NR_mprotect, r + PAGE, PAGE, PROT_READ));
  show("munmap the rest", sys(NR_munmap, r, 3 * PAGE));

  // A mapping of three pages of the file with its middle page unmapped: the outer pages keep their bytes.
  char *t = (char *)mapped("map the file", map(0, BIG, PROT_READ, MAP_PRIVATE, fd, 0));
  show("munmap the middle page", sys(NR_munmap, t + PAGE, PAGE));
  yes("the first page is intact", is_pattern(t, 0, PAGE));
  yes("the last page is intact", is_pattern(t + 2 * PAGE, 2 * PAGE, BIG - 2 * PAGE));
  show("munmap the first page", sys(NR_munmap, t, PAGE));
  show("munmap the last page", sys(NR_munmap, t + 2 * PAGE, PAGE));

  show("mprotect an address that is not a page", sys(NR_mprotect, t + 1, PAGE, PROT_READ));
  show("mprotect 0 bytes", sys(NR_mprotect, t, 0, PROT_READ));
  show("mprotect a length that wraps", sys(NR_mprotect, t, -4096ul, PROT_READ));
  show("mprotect unmapped pages", sys(NR_mprotect, t, 3 * PAGE, PROT_READ));
  sys(NR_close, fd);
}

// A loader reserves the whole span before mapping a file whose last segment will be placed at a different offset.
static void span(void) {
  enum { MAP_DENYWRITE = 0x800, SPAN = 192 * PAGE, USED = 3 << 20 };
  long fd = open("/work/big", 0, 0);
  char *r = (char *)map(0, SPAN, 0, MAP_PRIVATE | MAP_ANONYMOUS | MAP_DENYWRITE, -1, 0);
  volatile char *other = (volatile char *)map(0, USED, PROT_RW, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
  for (long i = 0; i < USED; i += PAGE) other[i] = 1;
  long at = mapped("map a short file over the reserved span", map((u64)r, SPAN, PROT_READ, MAP_PRIVATE | MAP_FIXED | MAP_DENYWRITE, fd, 0));
  yes("the file fits at the reserved address", at == (long)r && at > 0 && is_pattern(r, 0, BIG));
  unsigned char resident = 0;
  long rc = sys(NR_mincore, r + SPAN - PAGE, PAGE, &resident);
  show("mincore of the page past the file", rc < 0 ? rc : resident & 1);
  sys(NR_munmap, r, SPAN);
  sys(NR_munmap, other, USED);
  sys(NR_close, fd);
}

enum { MREMAP_MAYMOVE = 1, MREMAP_FIXED = 2 };
// mremap to an address of the caller's choice moves a mapping of a file, and several mappings whose size stays.
static void moved_to(const char *what, char *from, u64 old, u64 new) {
  char *to = (char *)map(0, 2 * PAGE, PROT_READ, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
  long r = sys(NR_mremap, from, old, new, MREMAP_MAYMOVE | MREMAP_FIXED, to);
  label(what);
  if (r != (long)to) result(r);
  else say("moved, first "), num(to[0]), say(", second "), num(new > PAGE ? to[PAGE] : 0);
  end();
}
static void moves(void) {
  int fd = (int)sys(NR_openat, AT_FDCWD, "/work/moves", O_RDWR | O_CREAT, 0644);
  static char page[PAGE];
  for (int i = 1; i <= 2; i++) {
    memset(page, i, PAGE);
    sys(NR_write, fd, page, PAGE);
  }
  moved_to("a mapping of a file moves", (char *)map(0, 2 * PAGE, PROT_READ, MAP_PRIVATE, fd, 0), 2 * PAGE, 2 * PAGE);
  moved_to("a mapping of a file shrinks as it moves", (char *)map(0, 2 * PAGE, PROT_READ, MAP_PRIVATE, fd, 0), 2 * PAGE, PAGE);
  char *two = (char *)map(0, 2 * PAGE, PROT_RW, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
  two[0] = 3, two[PAGE] = 4;
  sys(NR_mprotect, two + PAGE, PAGE, PROT_READ);
  moved_to("two mappings move", two, 2 * PAGE, 2 * PAGE);
  char *three = (char *)map(0, 3 * PAGE, PROT_RW, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
  three[0] = 5, three[PAGE] = 6;
  sys(NR_mprotect, three + PAGE, 2 * PAGE, PROT_READ);
  moved_to("two mappings move and shrink", three, 3 * PAGE, 2 * PAGE);
  char *kept = (char *)map(0, 3 * PAGE, PROT_RW, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
  kept[0] = 7, kept[PAGE] = 8;
  sys(NR_mprotect, kept + 2 * PAGE, PAGE, PROT_READ);
  moved_to("a mapping shrinks as it moves and loses the one behind it", kept, 3 * PAGE, 2 * PAGE);
  show("the page it lost", sys(NR_mprotect, kept + 2 * PAGE, PAGE, PROT_READ));
  sys(NR_close, fd);
}

int main(int argc, char **argv, char **envp) {
  make_big();
  small();
  arguments();
  linker();
  span();
  moves();
  return 0;
}
