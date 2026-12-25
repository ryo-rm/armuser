// Shared mappings of regular files: what a process and its children see of each other's stores and writes, what msync, ftruncate and O_TRUNC do to
// them, and what a mapping of a file opened for reading allows.
#include "sys.h"

enum { PAGE = 4096, MS_ASYNC = 1, MS_INVALIDATE = 2, MS_SYNC = 4, SIGBUS = 7, SIGSEGV = 11, MREMAP_MAYMOVE = 1,
       MADV_DONTNEED = 4, MADV_FREE = 8, MADV_REMOVE = 9, NR_ftruncate = 46 };

struct siginfo {
  int signo, err, code, pad;
  u64 addr;
  char rest[104];
};

static int status;
static struct stat st;

static long open(const char *path, int flags) { return sys(NR_openat, AT_FDCWD, path, flags, 0644); }
static volatile char *map(long len, int prot, long fd, long at) { return (volatile char *)sys(NR_mmap, 0, len, prot, 1, fd, at); }
static void reap(long pid) {
  sys(NR_wait4, pid, &status, 0, 0);
  show("child status", status);
}
static long size_of(long fd) {
  sys(NR_fstat, fd, &st);
  return st.size;
}
// count bytes of the file at offset, as pread gives them.
static void peek(const char *what, long fd, long offset, long count) {
  static char bytes16[16];
  long r = sys(NR_pread64, fd, bytes16, count, offset);
  show_text(what, bytes16, r);
}

static u64 watched;
static void on_fault(int sig, struct siginfo *info, void *context) {
  (void)context;
  show("signal", sig);
  show("si_code", info->code);
  show("si_addr past the byte touched", (long)(info->addr - watched));
  quit(3);
}
// A child that reads, or stores at, the byte at p, and what the kernel does to it.
static void touch(const char *what, volatile char *p, int store) {
  say(what);
  end();
  long pid = fork();
  if (pid == 0) {
    sigaction(SIGBUS, (void *)on_fault, SA_SIGINFO, 0);
    sigaction(SIGSEGV, (void *)on_fault, SA_SIGINFO, 0);
    watched = (u64)p;
    if (store) *p = 's';
    show("read", *p);
    quit(0);
  }
  reap(pid);
}

// The result area of a test harness: a file that the harness and the processes of a test map shared and count in, a forked one through the mapping it
// inherits and an executed one through a mapping of its own.
struct results {
  volatile long passed, failed, broken;
};
static void result_area(void) {
  long fd = open("/work/results", O_CREAT | O_RDWR | O_TRUNC);
  show("ftruncate", sys(NR_ftruncate, fd, PAGE));
  struct results *r = (struct results *)map(PAGE, 3, fd, 0);
  yes("mapped", (long)r > 0);
  sys(NR_close, fd);
  r->passed = 1;
  long pid = fork();
  if (pid == 0) {
    r->passed += 2;
    r->failed = 5;
    quit(0);
  }
  reap(pid);
  pid = fork();
  if (pid == 0) {
    static char *const argv[] = { "/bin/sharedfile", "count", 0 };
    static char *const none[] = { 0 };
    sys(NR_execve, argv[0], argv, none);
    quit(9);
  }
  reap(pid);
  show("passed", r->passed);
  show("failed", r->failed);
  show("broken", r->broken);
  show("munmap", sys(NR_munmap, r, PAGE));
  fd = open("/work/results", 0);
  long counts[3] = { 0 };
  sys(NR_pread64, fd, counts, sizeof counts, 0);
  show("passed in the file", counts[0]);
  show("broken in the file", counts[2]);
  sys(NR_close, fd);
}
static int count(void) {
  long fd = open("/work/results", O_RDWR);
  struct results *r = (struct results *)map(PAGE, 3, fd, 0);
  r->passed += 4;
  r->broken = 7;
  return 0;
}

static void calls_and_stores(void) {
  long fd = open("/work/data", O_CREAT | O_RDWR | O_TRUNC);
  show("write", sys(NR_write, fd, "abcdefgh", 8));
  volatile char *m = map(2 * PAGE, 3, fd, 0), *ro = map(PAGE, 1, fd, 0);
  show_text("the mapping shows the file", (const char *)m, 8);
  m[0] = 'A';
  peek("pread sees a store", fd, 0, 8);
  show("pwrite", sys(NR_pwrite64, fd, "Z", 1, 2));
  show_text("the mapping shows the write and keeps the store", (const char *)m, 8);
  show_text("so does a mapping for reading", (const char *)ro, 8);
  m[1] = 'B';
  volatile char *private_ = (volatile char *)sys(NR_mmap, 0, PAGE, 3, 2, fd, 0);
  show_text("a private mapping taken now", (const char *)private_, 8);
  private_[0] = 'p';
  peek("and its store stays its own", fd, 0, 8);
  show("msync MS_SYNC", sys(227, m, PAGE, MS_SYNC));
  show("msync MS_ASYNC", sys(227, m, PAGE, MS_ASYNC));
  show("msync MS_INVALIDATE", sys(227, m, PAGE, MS_INVALIDATE));
  show("msync MS_SYNC|MS_ASYNC", sys(227, m, PAGE, MS_SYNC | MS_ASYNC));
  show("msync inside a page", sys(227, m + 1, PAGE, MS_SYNC));
  show("fsync", sys(NR_fsync, fd));
  show("fdatasync", sys(NR_fdatasync, fd));
  m[8] = 'x';
  m[PAGE - 1] = 'y';
  show("a store past the end of the file leaves its size", size_of(fd));
  show("MADV_DONTNEED", sys(NR_madvise, m, PAGE, MADV_DONTNEED));
  show_text("the mapping after it", (const char *)m, 8);
  show("MADV_FREE", sys(NR_madvise, m, PAGE, MADV_FREE));
  show("MADV_REMOVE", sys(NR_madvise, m, PAGE, MADV_REMOVE));
  peek("the file after it", fd, 0, 8);
  touch("a page past the end of the file", m + PAGE, 0);
  show("ftruncate grows the file", sys(NR_ftruncate, fd, PAGE + 4));
  touch("the page then", m + PAGE, 1);
  show("the parent reads the child's store", m[PAGE]);
  peek("and in the file", fd, PAGE, 4);
  show("ftruncate to 4 bytes", sys(NR_ftruncate, fd, 4));
  touch("a page past the new end", m + PAGE, 0);
  show("the byte past the new end of the first page", m[4]);
  m[1] = 'C';
  show("ftruncate back", sys(NR_ftruncate, fd, 8));
  peek("what was cut reads as zeros", fd, 0, 8);
  long to = open("/work/data", O_WRONLY | O_TRUNC);
  show("size after O_TRUNC", size_of(to));
  touch("the first page after O_TRUNC", m, 0);
  show("write", sys(NR_write, to, "new", 3));
  show_text("the mapping shows it", (const char *)m, 3);
  show("munmap", sys(NR_munmap, m, 2 * PAGE));
  sys(NR_munmap, ro, PAGE);
  sys(NR_close, to);
  sys(NR_close, fd);
}

static void maps_line(const volatile char *at) {
  static char all[16384];
  long fd = open("/proc/self/maps", 0), n = 0, r;
  while ((r = sys(NR_read, fd, all + n, sizeof all - 1 - n)) > 0) n += r;
  sys(NR_close, fd);
  for (long i = 0, start = 0; i < n; i++) {
    if (all[i] != '\n') continue;
    u64 lo = 0;
    for (long k = start; all[k] != '-'; k++) lo = lo * 16 + (u64)(all[k] <= '9' ? all[k] - '0' : all[k] - 'a' + 10);
    if (lo == (u64)at) {
      long k = start, path = i;
      while (all[k] != ' ') k++;
      while (all[path - 1] != ' ') path--;
      label("maps line");
      text(all + k + 1, 13);
      say(" ");
      text(all + path, (u64)(i - path));
      end();
    }
    start = i + 1;
  }
}

static void descriptors_and_names(void) {
  long fd = open("/work/named", O_CREAT | O_RDWR | O_TRUNC), rd = open("/work/named", 0);
  sys(NR_ftruncate, fd, 3 * PAGE);
  volatile char *ro = map(PAGE, 1, rd, 0);
  show("a mapping that can be written, of a descriptor for reading", (long)map(PAGE, 3, rd, 0));
  show("mprotect to writing", sys(NR_mprotect, ro, PAGE, 3));
  touch("a store through the mapping for reading", ro, 1);
  show("read into it", sys(NR_read, fd, ro, 4));
  volatile char *m = map(PAGE, 3, fd, PAGE);
  maps_line(m);
  long grown = sys(NR_mremap, m, PAGE, 2 * PAGE, MREMAP_MAYMOVE);
  yes("mremap grows", grown > 0);
  m = (volatile char *)grown;
  m[PAGE] = 'g';
  peek("a store in the grown page", fd, 2 * PAGE, 1);
  show("rename", sys(NR_renameat, AT_FDCWD, "/work/named", AT_FDCWD, "/work/renamed"));
  m[0] = 'r';
  peek("a store after the rename", fd, PAGE, 1);
  show("unlink", sys(NR_unlinkat, AT_FDCWD, "/work/renamed", 0));
  m[1] = 'u';
  peek("a store after the name is gone", fd, PAGE, 2);
  show("write", sys(NR_pwrite64, fd, "w", 1, PAGE));
  show_text("the mapping shows it", (const char *)m, 2);
  sys(NR_close, fd);
  sys(NR_close, rd);
  m[2] = 'c';
  show("msync after the descriptors are closed", sys(227, m, PAGE, MS_SYNC));
}

int main(int argc, char **argv, char **envp) {
  (void)envp;
  if (argc == 2 && same(argv[1], "count")) return count();
  result_area();
  calls_and_stores();
  descriptors_and_names();
  return 0;
}
