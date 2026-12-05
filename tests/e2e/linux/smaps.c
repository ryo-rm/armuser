// The memory report against the smaps of a kernel (linux.h, "Memory report"). The program maps a file, anonymous memory that it cuts and protects, a
// reservation it opens a page of, reservations it never touches and one it opens and touches in part, a MAP_NORESERVE area, an area it touches in part and the heap, and describes its own mappings from /proc/self/smaps: size, protection, offset
// and name of each, and the Rss of the area it touched. Addresses are not printed, since they differ between a kernel and the layer, which keeps no /proc:
// there the program prints the places of its mappings ("region") and packages/linux/test/diagnostics_report.test.ts describes them from the report of the layer in the same words.
// Where the two cannot agree the program says nothing: the size of the stack, the Rss of memory the layer holds whole, and the order of the areas in the address space.
#include "sys.h"

enum { PROT_NONE = 0, PROT_R = 1, PROT_RW = 3, MAP_PRIVATE = 2, MAP_ANONYMOUS = 0x20, MAP_NORESERVE = 0x4000, MAP_FIXED_NOREPLACE = 0x100000 };
#define PG 4096ul

struct region {
  const char *name;
  u64 lo, hi;
  int rss;   // 0: the Rss of the area is not told; 1: it is; 2: it is told of the records that cannot be used (---p), which the layer holds nothing for
};
static struct region regions[12];
static int count;
static void add(const char *name, u64 lo, u64 hi, int rss) {
  regions[count++] = (struct region){ name, lo, hi, rss };
}

static char smaps[1 << 17];

static int hex_digit(char c) { return (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f'); }
static u64 parse_hex(const char **p) {
  u64 v = 0;
  for (; hex_digit(**p); (*p)++) v = v * 16 + (u64)(**p <= '9' ? **p - '0' : **p - 'a' + 10);
  return v;
}

// One record of smaps: where, the protection, the offset, the name and the Rss.
struct record {
  u64 lo, hi, offset, rss_kb;
  char perms[5];
  const char *name;
  u64 name_len;
};
static struct record records[256];
static int nrecords;

static int named(const struct record *m, const char *name) {
  u64 n = len(name);
  if (m->name_len != n) return 0;
  for (u64 i = 0; i < n; i++)
    if (m->name[i] != name[i]) return 0;
  return 1;
}

// Splits the text into records. A line that starts with hex digits and a dash begins one; "Rss:" gives its Rss.
static void split(void) {
  for (const char *l = smaps; *l;) {
    const char *e = l;
    while (*e && *e != '\n') e++;
    const char *q = l;
    u64 lo = parse_hex(&q);
    if (q != l && *q == '-' && nrecords < 256) {
      struct record *m = &records[nrecords++];
      m->lo = lo;
      q++;
      m->hi = parse_hex(&q);
      q++;
      for (int k = 0; k < 4; k++) m->perms[k] = *q++;
      q++;
      m->offset = parse_hex(&q);
      // The device and the inode, then blanks, then the name if there is one.
      for (int fields = 0; fields < 2; fields++) {
        while (q < e && *q == ' ') q++;
        while (q < e && *q != ' ') q++;
      }
      while (q < e && *q == ' ') q++;
      m->name = q;
      m->name_len = (u64)(e - q);
    } else if (nrecords && l[0] == 'R' && l[1] == 's' && l[2] == 's' && l[3] == ':') {
      const char *f = l + 4;
      while (*f == ' ') f++;
      u64 v = 0;
      while (*f >= '0' && *f <= '9') v = v * 10 + (u64)(*f++ - '0');
      records[nrecords - 1].rss_kb = v;
    }
    l = *e ? e + 1 : e;
  }
}

static void describe(const char *label, const struct record *m, int size, int rss) {
  say(label);
  say(" ");
  say(m->perms);
  if (size) {
    say(" ");
    num((long)((m->hi - m->lo) / 1024));
    say("kB off=");
    hex(m->offset);
  }
  if (m->name_len) {
    say(" ");
    bytes(m->name, m->name_len);
  }
  if (rss == 1 || (rss == 2 && m->perms[0] == '-' && m->perms[1] == '-' && m->perms[2] == '-')) {
    say(" rss=");
    num((long)m->rss_kb);
    say("kB");
  }
  end();
}

int main(int argc, char **argv, char **envp) {
  (void)argc;
  (void)argv;
  (void)envp;
  // The area that is touched in part comes first, so that nothing that follows is adjacent to it with the same protection.
  char *lazy = (char *)sys(NR_mmap, 0, 256 * PG, PROT_RW, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
  lazy[0] = 1;
  lazy[5 * PG] = 1;
  lazy[255 * PG] = 1;
  add("area", (u64)lazy, (u64)lazy + 256 * PG, 1);
  long fd = sys(NR_openat, AT_FDCWD, "/file.txt", 0, 0);
  char *file = (char *)sys(NR_mmap, 0, 2 * PG, PROT_R, MAP_PRIVATE, fd, 0);
  add("file", (u64)file, (u64)file + 2 * PG, 0);
  char *anon = (char *)sys(NR_mmap, 0, 3 * PG, PROT_RW, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
  sys(NR_munmap, anon + PG, PG);
  add("cut", (u64)anon, (u64)anon + 3 * PG, 0);
  char *reserved = (char *)sys(NR_mmap, 0, 4 * PG, PROT_NONE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
  sys(NR_mprotect, reserved, PG, PROT_RW);
  add("reserved", (u64)reserved, (u64)reserved + 4 * PG, 0);
  // Reservations in the direct region of the layer (a kernel puts them there as anywhere): one that is never touched, as Ruby's code generator reserves
  // its code region, which a kernel shows with Rss 0 and the layer takes nothing for; one opened in part and touched in part, whose usable pages the layer holds
  // whole, so that only the rest says its Rss.
  char *idle = (char *)sys(NR_mmap, 0x2900000, 1024 * PG, PROT_NONE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED_NOREPLACE, -1, 0);
  add("idle", (u64)idle, (u64)idle + 1024 * PG, 1);
  char *opened = (char *)sys(NR_mmap, 0x3000000, 1024 * PG, PROT_NONE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED_NOREPLACE, -1, 0);
  sys(NR_mprotect, opened, 8 * PG, PROT_RW);
  opened[PG] = 1;
  opened[6 * PG] = 1;
  add("opened", (u64)opened, (u64)opened + 1024 * PG, 2);
  // Between two areas of one protection, so that a kernel does not hold them as one; the second has no reserve and holds what is touched.
  sys(NR_mmap, 0, 768 * PG, PROT_R, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
  char *spare = (char *)sys(NR_mmap, 0, 512 * PG, PROT_RW, MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE, -1, 0);
  spare[2 * PG] = 1;
  spare[300 * PG] = 1;
  add("noreserve", (u64)spare, (u64)spare + 512 * PG, 1);
  u64 heap = (u64)sys(NR_brk, 0);
  sys(NR_brk, heap + 3 * PG);
  extern char __ehdr_start, _end;
  add("image", (u64)&__ehdr_start, ((u64)&_end + PG - 1) & ~(PG - 1), 0);
  long smaps_fd = sys(NR_openat, AT_FDCWD, "/proc/self/smaps", 0, 0);
  if (smaps_fd < 0) {
    // No /proc here: the places of the mappings, for the test that reads the report of the layer.
    for (int i = 0; i < count; i++) {
      say("region ");
      say(regions[i].name);
      say(" ");
      hex(regions[i].lo);
      say(" ");
      hex(regions[i].hi);
      say(regions[i].rss == 2 ? " rss0" : regions[i].rss ? " rss" : "");
      end();
    }
    return 0;
  }
  long n = 0, got;
  while ((got = sys(NR_read, smaps_fd, smaps + n, sizeof smaps - (u64)n - 1)) > 0) n += got;
  smaps[n] = 0;
  split();
  for (int i = 0; i < count; i++)
    for (int k = 0; k < nrecords; k++)
      if (records[k].lo >= regions[i].lo && records[k].hi <= regions[i].hi) describe(regions[i].name, &records[k], 1, regions[i].rss);
  for (int k = 0; k < nrecords; k++) {
    if (named(&records[k], "[heap]")) describe("heap", &records[k], 1, 0);
    if (named(&records[k], "[stack]")) describe("stack", &records[k], 0, 0);
  }
  return 0;
}
