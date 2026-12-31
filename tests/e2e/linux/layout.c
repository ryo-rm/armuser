// The bounds saved at exec belong to the address space, including in a thread with its own stack.
#include "sys.h"

struct phdr { u32 type, flags; u64 offset, vaddr, paddr, filesz, memsz, align; };
extern char __ehdr_start[];
static char buf[8192], stack[16384] __attribute__((aligned(16)));
static u64 fields[53];
static u32 tid;
static u64 stack_lo, stack_hi;

static void read_proc(const char *path) {
  long fd = sys(NR_openat, AT_FDCWD, path, 0);
  long n = sys(NR_read, fd, buf, sizeof buf - 1);
  if (n <= 0) quit(1);
  buf[n] = 0;
  sys(NR_close, fd);
}

static u64 number(char **at, int base) {
  u64 v = 0;
  for (;;) {
    char c = **at;
    int d = c >= '0' && c <= '9' ? c - '0' : c >= 'a' && c <= 'f' ? c - 'a' + 10 : 16;
    if (d >= base) return v;
    v = v * base + d;
    ++*at;
  }
}

static void stat_fields(const char *path, u64 *f) {
  read_proc(path);
  char *p = buf;
  for (int i = 1; i <= 52; i++) {
    f[i] = number(&p, 10);
    while (*p && *p != ' ') p++;
    if (*p) p++;
  }
}

static int contains(const char *name, u64 from, u64 to) {
  for (char *p = buf; *p;) {
    u64 lo = number(&p, 16);
    if (*p != '-') return 0;
    p++;
    u64 hi = number(&p, 16);
    char *last = p;
    while (*p && *p != '\n') {
      if (*p == ' ') last = p + 1;
      p++;
    }
    if (*p) *p++ = 0;
    if (same(last, name) && lo <= from && from < to && to <= hi) {
      if (same(name, "[stack]")) stack_lo = lo, stack_hi = hi;
      return 1;
    }
  }
  return 0;
}

static void thread(void *arg) {
  u64 f[53];
  stat_fields("/proc/thread-self/stat", f);
  int equal = f[1] == (u64)sys(NR_gettid);
  for (int i = 26; i <= 28; i++) equal &= f[i] == fields[i];
  for (int i = 45; i <= 51; i++) equal &= f[i] == fields[i];
  yes("thread shares layout", equal);
  read_proc("/proc/thread-self/maps");
  yes("thread sees initial stack", contains("[stack]", f[28], f[51]));
}

enum { P = 4096 };
static volatile char data[6 * P] __attribute__((aligned(P))) = {1, [P] = 23, [3 * P] = 41};

static void resize(long page, int old, int size, int flags) {
  long r = sys(NR_mremap, page, old * P, size * P, flags);
  say(" ");
  if (r < 0) result(r);
  else say(r == page ? "same" : "moved");
  if (r > 0 && r != page) {
    say(" value ");
    num(*(volatile char *)r);
  }
}

static void probes(int flags) {
  long b = (sys(NR_brk, 0) + P - 1) & -P;
  if (sys(NR_brk, b + 8 * P) != b + 8 * P) quit(1);
  long s = stack_hi - 12 * P;
  *(volatile char *)s = 37;
  *(volatile char *)b = 19;
  long pages[] = {stack_lo - P, 1L << 40, s, b, (long)data};
  const char *names[] = {"gap", "absent", "stack", "heap", "data"};
  show("MAYMOVE", flags);
  for (int i = 0; i < 5; i++) {
    say(names[i]);
    say(" same, blocked, shrink, regrow");
    long a = pages[i];
    resize(a, 1, 1, flags);
    resize(a, 1, 2, flags);
    if (i >= 2) a += 2 * P;
    resize(a, 2, 1, flags);
    resize(a, 1, 2, flags);
    end();
  }
  show("regrown file byte", data[3 * P]);
  say("last heap page with neighbour");
  if (sys(NR_mmap, b + 8 * P, P, 3, 0x32, -1, 0) != b + 8 * P) quit(1);
  *(volatile char *)(b + 7 * P) = 77;
  resize(b + 7 * P, 1, 2, flags);
  end();
  sys(NR_munmap, b + 8 * P, P);
  if (sys(NR_brk, b + 10 * P) != b + 10 * P) quit(1);
  say("last stack page");
  resize(stack_hi - P, 1, 2, flags);
  end();
  say("last heap page");
  resize(b + 9 * P, 1, 2, flags);
  end();
  yes("growth limits brk", sys(NR_brk, b + 12 * P) == b + 10 * P);
}

int main(int argc, char **argv, char **envp) {
  if (argc == 1) {
    char *args[] = { argv[0], "two", 0 }, *env[] = { "A=b", "C=de", 0 };
    return sys(NR_execve, argv[0], args, env);
  }
  long hint = 4 << 20, n = 2 << 20;
  long m = sys(NR_mmap, hint, n, 3, 0x22, -1, 0);
  label("below PIE");
  say(m == hint ? "at hint" : "elsewhere");
  end();
  u64 brk = sys(NR_brk, 0);
  yes("grow break", (u64)sys(NR_brk, brk + 4097) == brk + 4097);
  stat_fields("/proc/self/stat", fields);
  u64 *f = fields, base = (u64)__ehdr_start, count = 0;
  struct phdr *ph = 0;
  for (u64 *a = (u64 *)(envp + 3); *a; a += 2) {
    if (*a == 3) ph = (struct phdr *)a[1];
    if (*a == 5) count = a[1];
  }
  u64 text_start = 0, code = 0, data = 0, end = 0;
  for (u64 i = 0; i < count; i++) {
    if (ph[i].type != 1) continue;
    data = base + ph[i].vaddr;
    end = data + ph[i].filesz;
    if (ph[i].flags & 1) { text_start = data; code = end; }
  }
  yes("start code", f[26] == text_start);
  yes("end code", f[27] == code);
  yes("data bounds", f[45] == data && f[46] == end);
  yes("initial break", end <= f[47] && f[47] <= brk && !(f[47] % 4096));
  yes("initial sp", f[28] == (u64)(argv - 1));
  yes("argv bounds", f[48] == (u64)argv[0] && f[49] == (u64)argv[1] + len(argv[1]) + 1);
  yes("env bounds", f[49] == f[50] && f[50] == (u64)envp[0] && f[51] == (u64)envp[1] + len(envp[1]) + 1);
  read_proc("/proc/self/maps");
  yes("stack holds sp and strings", contains("[stack]", f[28], f[51]));
  read_proc("/proc/self/maps");
  yes("heap covers growth", contains("[heap]", brk, brk + 4097));
  tid = 1;
  if (start_thread(stack + sizeof stack, &tid, thread, 0) < 0) return 1;
  join_thread(&tid);
  for (int flags = 0; flags <= 1; flags++) {
    long pid = fork();
    if (!pid) {
      probes(flags);
      quit(0);
    }
    int status = -1;
    sys(NR_wait4, pid, &status, 0, 0);
    show("probe status", status);
  }
  long high = 1L << 40;
  yes("move heap page", sys(NR_mremap, brk, P, P, 3, high) == high);
  yes("move it back", sys(NR_mremap, high, P, P, 3, brk) == (long)brk);
  read_proc("/proc/self/maps");
  yes("back in heap", contains("[heap]", brk, brk + P));
  yes("keep at hint", sys(NR_mremap, m, P, P, 5, high) == high);

  long hole = stack_hi - 12 * P;
  *(volatile char *)hole = 17;
  show("unmap stack page", sys(NR_munmap, hole, P));
  read_proc("/proc/self/maps");
  yes("lower piece labelled stack", contains("[stack]", hole - P, hole));
  read_proc("/proc/self/maps");
  yes("upper piece labelled stack", contains("[stack]", f[28], f[51]));
  show("stack fault reads", *(volatile char *)hole);
  *(volatile char *)hole = 42;
  show("regrown stack byte", *(volatile char *)hole);

  long pid = fork();
  if (!pid) {
    if (sys(NR_munmap, hole - P, 2 * P) || sys(NR_mmap, hole - P, P, 3, 0x32, -1, 0) != hole - P) quit(1);
    *(volatile char *)hole = 1;
    quit(0);
  }
  int status = -1;
  if (pid < 0 || sys(NR_wait4, pid, &status, 0, 0) != pid) return 1;
  yes("stack fault beside private page gets SIGSEGV", (status & 0x7f) == 11);

  if (sys(NR_munmap, hole, P)) return 1;
  long moved = sys(NR_mremap, m + P, P, P, 5, hole);
  if (moved < 0) return 1;
  yes("keep at stack hole hint", moved == hole);
  return 0;
}
