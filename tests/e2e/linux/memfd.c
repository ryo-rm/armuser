#include "sys.h"

enum {
  PAGE = 4096, SIGBUS = 7, SIGSEGV = 11, AF_UNIX = 1, SOCK_STREAM = 1, SOL_SOCKET = 1, SCM_RIGHTS = 1, MREMAP_MAYMOVE = 1,
  MADV_DONTNEED = 4, MADV_REMOVE = 9, NR_ftruncate = 46, NR_fallocate = 47, NR_memfd_create = 279, NR_fchmod = 52, NR_msync = 227, NR_splice = 76, SPLICE_F_NONBLOCK = 2,
  F_ADD_SEALS = 1033, F_GET_SEALS = 1034,
  NR_fchown = 55, NR_sync_file_range = 84, NR_readahead = 213, SIGILL = 4, FIONREAD = 0x541b,
  MFD_CLOEXEC = 1, MFD_ALLOW_SEALING = 2, MFD_HUGETLB = 4, MFD_NOEXEC_SEAL = 8, MFD_EXEC = 16,
  SEAL = 1, SHRINK = 2, GROW = 4, WRITE = 8, FUTURE_WRITE = 16, EXEC = 32,
};

struct siginfo {
  int signo, err, code, pad;
  u64 addr;
  char rest[104];
};

static int status;
static struct stat st;
static char buffer[64];

static long memfd(const char *name, u64 flags) { return sys(NR_memfd_create, name, flags); }
static long seals(long fd) { return sys(NR_fcntl, fd, F_GET_SEALS); }
static long add(long fd, long more) { return sys(NR_fcntl, fd, F_ADD_SEALS, more); }
static volatile char *map(long len, int prot, long fd, long at) { return (volatile char *)sys(NR_mmap, 0, len, prot, 1, fd, at); }
static long unmap(volatile char *p, long len) { return sys(NR_munmap, p, len); }
static long size_of(long fd) {
  sys(NR_fstat, fd, &st);
  return st.size;
}
static void reap(long pid) {
  sys(NR_wait4, pid, &status, 0, 0);
  show("child status", status);
}
static void mapped(const char *what, volatile char *p) {
  if ((u64)p > -4096ul) show(what, (long)p); else yes(what, 1);
}
static void peek(const char *what, long fd, long offset, long count) {
  long r = sys(NR_pread64, fd, buffer, count, offset);
  show_text(what, buffer, r);
}

static u64 watched;
static void on_fault(int sig, struct siginfo *info, void *context) {
  (void)context;
  show("signal", sig);
  show("si_code", info->code);
  show("si_addr past the byte touched", (long)(info->addr - watched));
  quit(3);
}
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

static long open_again(long fd, int oflags) {
  static char path[32] = "/proc/self/fd/";
  u64 n = 14;
  if (fd >= 10) path[n++] = (char)('0' + fd / 10);
  path[n++] = (char)('0' + fd % 10);
  path[n] = 0;
  return sys(NR_openat, AT_FDCWD, path, oflags, 0);
}

static void flags(void) {
  static const struct { const char *what; u64 flags; } all[] = {
    { "no flags", 0 }, { "CLOEXEC", MFD_CLOEXEC }, { "ALLOW_SEALING", MFD_ALLOW_SEALING }, { "NOEXEC_SEAL", MFD_NOEXEC_SEAL },
    { "EXEC", MFD_EXEC }, { "EXEC and ALLOW_SEALING", MFD_EXEC | MFD_ALLOW_SEALING },
  };
  for (u64 i = 0; i < sizeof all / sizeof all[0]; i++) {
    say(all[i].what);
    end();
    long fd = memfd("f", all[i].flags);
    yes("a descriptor", fd > 2);
    show("seals", seals(fd));
    sys(NR_fstat, fd, &st);
    show_oct("mode", st.mode);
    show("close-on-exec", sys(NR_fcntl, fd, F_GETFD));
    sys(NR_close, fd);
  }
  show("EXEC and NOEXEC_SEAL", memfd("f", MFD_EXEC | MFD_NOEXEC_SEAL));
  show("a flag that is not defined", memfd("f", 0x20));
  show("a huge page size without HUGETLB", memfd("f", 21 << 26));
}

static void rules_of_seals(void) {
  long plain = memfd("p", 0);
  show("add to a file without ALLOW_SEALING", add(plain, GROW));
  show("its seals", seals(plain));
  long fd = memfd("s", MFD_ALLOW_SEALING);
  show("add nothing", add(fd, 0));
  show("add a bit that is no seal", add(fd, 0x40));
  long pipes[2];
  int p[2];
  sys(NR_pipe2, p, 0);
  pipes[0] = p[0];
  show("seals of a pipe", seals(pipes[0]));
  show("add to a pipe", add(pipes[0], GROW));
  show("add GROW", add(fd, GROW));
  show("add SHRINK", add(fd, SHRINK));
  show("seals", seals(fd));
  show("add SEAL", add(fd, SEAL));
  show("add after SEAL", add(fd, WRITE));
  show("add nothing after SEAL", add(fd, 0));
  show("seals then", seals(fd));
  long x = memfd("x", MFD_ALLOW_SEALING);
  show("add EXEC to a file that may be executed", add(x, EXEC));
  show("seals", seals(x));
  long n = memfd("n", MFD_NOEXEC_SEAL);
  show("add EXEC to a file that may not be executed", add(n, EXEC));
  show("seals", seals(n));
}

static void sizes(void) {
  long fd = memfd("g", MFD_ALLOW_SEALING);
  show("ftruncate", sys(NR_ftruncate, fd, 5000));
  show("add GROW", add(fd, GROW));
  show("ftruncate to the same size", sys(NR_ftruncate, fd, 5000));
  show("ftruncate larger", sys(NR_ftruncate, fd, 5001));
  show("ftruncate smaller", sys(NR_ftruncate, fd, 4999));
  show("pwrite inside", sys(NR_pwrite64, fd, "ab", 2, 100));
  show("pwrite at the end", sys(NR_pwrite64, fd, "ab", 2, 4999));
  show("pwrite that starts inside the first page and ends past it", sys(NR_pwrite64, fd, buffer, 64, 4090));
  static char two[2 * PAGE];
  show("a write of two pages", sys(NR_write, fd, two, 2 * PAGE));
  show("its position", sys(NR_lseek, fd, 0, 1));
  show("size", size_of(fd));
  show("add SHRINK", add(fd, SHRINK));
  show("ftruncate smaller again", sys(NR_ftruncate, fd, 4000));
  long again = open_again(fd, O_RDWR | O_TRUNC);
  show("open with O_TRUNC", again < 0 ? again : 0);
  show("size", size_of(fd));
}

static void writes(void) {
  long fd = memfd("w", MFD_ALLOW_SEALING);
  sys(NR_ftruncate, fd, 2 * PAGE);
  show("write", sys(NR_write, fd, "abcd", 4));
  volatile char *rw = map(PAGE, 3, fd, 0), *ro = map(PAGE, 1, fd, 0), *private_ = (volatile char *)sys(NR_mmap, 0, PAGE, 3, 2, fd, 0);
  show("add WRITE with a mapping that can be written", add(fd, WRITE));
  show("add FUTURE_WRITE", add(fd, FUTURE_WRITE));
  rw[1] = 'B';
  peek("the old mapping still stores", fd, 0, 4);
  show("write", sys(NR_write, fd, "x", 1));
  show("pwrite", sys(NR_pwrite64, fd, "x", 1, 0));
  show("write of no byte", sys(NR_write, fd, "x", 0));
  show("a new mapping that can be written", (long)map(PAGE, 3, fd, 0) < 0 ? (long)map(PAGE, 3, fd, 0) : 1);
  volatile char *later = map(PAGE, 1, fd, 0);
  mapped("a new mapping for reading", later);
  show("mprotect of it to writing", sys(NR_mprotect, later, PAGE, 3));
  show("ftruncate smaller", sys(NR_ftruncate, fd, PAGE));
  show("ftruncate larger", sys(NR_ftruncate, fd, 2 * PAGE));
  show("unmap the writable one", unmap(rw, PAGE));
  show("add WRITE with a mapping for reading", add(fd, WRITE));
  unmap(ro, PAGE);
  show("add WRITE", add(fd, WRITE));
  show("seals", seals(fd));
  volatile char *w = map(PAGE, 1, fd, 0);
  mapped("a mapping for reading", w);
  show("mprotect to writing", sys(NR_mprotect, w, PAGE, 3));
  show("a mapping that can be written", (long)map(PAGE, 3, fd, 0));
  private_[0] = 'P';
  show("a private mapping is written", private_[0]);
  peek("and the file is as it was", fd, 0, 4);
  show("MADV_REMOVE of a mapping for reading", sys(NR_madvise, w, PAGE, MADV_REMOVE));
  show_text("the mapping", (const char *)w, 4);
  unmap(w, PAGE);
  unmap(later, PAGE);
  unmap(private_, PAGE);

  long ro_fd = memfd("r", MFD_ALLOW_SEALING);
  sys(NR_ftruncate, ro_fd, PAGE);
  volatile char *m = map(PAGE, 1, ro_fd, 0);
  show("add WRITE with a mapping for reading of a file open for writing", add(ro_fd, WRITE));
  unmap(m, PAGE);
}

// A private mapping of a memory file that grows afterwards: the pages that are then inside the file are there.
static void grown_private(void) {
  long fd = memfd("late", 0);
  sys(NR_ftruncate, fd, PAGE);
  volatile char *p = (volatile char *)sys(NR_mmap, 0, 512 * PAGE, 3, 2, fd, 0);
  int ready[2];
  sys(NR_pipe2, ready, 0);
  long child = fork();
  if (child == 0) {
    char c;
    sys(NR_read, ready[0], &c, 1);
    show("the grown page in a child made before", p[PAGE]);
    quit(0);
  }
  show("ftruncate grows the file of a private mapping", sys(NR_ftruncate, fd, 2 * PAGE));
  sys(NR_write, ready[1], "g", 1);
  reap(child);
  show("the grown page", p[PAGE]);
  touch("the page past the new end", p + 2 * PAGE, 0);
  show("pwrite past the end", sys(NR_pwrite64, fd, "x", 1, 2 * PAGE));
  show("the page it grew the file by", p[2 * PAGE]);
  show("fallocate", sys(NR_fallocate, fd, 0, 0, 4 * PAGE));
  int out[2];
  sys(NR_pipe2, out, 0);
  show("write from a page that fallocate grew the file by", sys(NR_write, out[1], p + 3 * PAGE, 1));
  touch("the page past that", p + 4 * PAGE, 0);
  sys(NR_close, out[0]), sys(NR_close, out[1]), sys(NR_close, ready[0]), sys(NR_close, ready[1]);
  sys(NR_close, fd);
  sys(NR_munmap, p, 512 * PAGE);
}

// The same for a mapping of two pages.
static void grown_small_private(void) {
  long fd = memfd("small", 0);
  sys(NR_ftruncate, fd, PAGE);
  volatile char *p = (volatile char *)sys(NR_mmap, 0, 2 * PAGE, 3, 2, fd, 0);
  p[0] = 's';
  show("pwrite past the end of the file of a small private mapping", sys(NR_pwrite64, fd, "x", 1, PAGE));
  show("the page it grew the file by", p[PAGE]);
  show("what the mapping stored before", p[0]);
  sys(NR_close, fd);
  sys(NR_munmap, p, 2 * PAGE);
}

static void views(void) {
  long fd = memfd("v", 0);
  sys(NR_ftruncate, fd, 3 * PAGE);
  volatile char *a = map(2 * PAGE, 3, fd, 0), *b = map(2 * PAGE, 3, fd, 0), *c = map(PAGE, 3, fd, PAGE);
  yes("three views", (long)a > 0 && (long)b > 0 && (long)c > 0 && a != b);
  a[0] = 'a';
  a[PAGE] = 'b';
  show("the second view shows the first", b[0]);
  show("and the view from the second page", c[0]);
  peek("and pread", fd, 0, 1);
  show("pwrite", sys(NR_pwrite64, fd, "Z", 1, PAGE));
  show("each view shows the write", a[PAGE] == 'Z' && b[PAGE] == 'Z' && c[0] == 'Z');
  show("msync", sys(NR_msync, a, PAGE, 4));
  show("MADV_DONTNEED", sys(NR_madvise, a, PAGE, MADV_DONTNEED));
  show("the bytes stay", a[0]);
  show("MADV_REMOVE", sys(NR_madvise, a, PAGE, MADV_REMOVE));
  show("the other view reads zeros", b[0]);
  show("ftruncate to a part of a page", sys(NR_ftruncate, fd, 100));
  touch("a page past the end of the file", b + PAGE, 0);
  touch("a store there", c, 1);
  b[99] = 'e';
  b[200] = 'p';
  show("ftruncate grows it", sys(NR_ftruncate, fd, 2 * PAGE));
  show("what was past the end reads as zeros", b[200]);
  show("the byte before stays", b[99]);
  show("the page then", c[0]);
  touch("the second page of the grown file", a + PAGE, 0);
  show("size", size_of(fd));
  show("ftruncate to 3 pages", sys(NR_ftruncate, fd, 3 * PAGE));
  volatile char *e = (volatile char *)sys(NR_mremap, c, PAGE, 2 * PAGE, MREMAP_MAYMOVE);
  yes("mremap grows a view", (long)e > 0);
  e[PAGE] = 'g';
  peek("a store in the grown page", fd, 2 * PAGE, 1);
  show("ftruncate to 2 pages", sys(NR_ftruncate, fd, 2 * PAGE));
  touch("the grown page past the end", e + PAGE, 0);
  sys(NR_close, fd);
  a[1] = 'k';
  show("the views stay after the close", b[1]);
  unmap(a, 2 * PAGE);
  show("and after one of them goes", b[1]);
  unmap(b, 2 * PAGE);
  unmap(e, 2 * PAGE);

  long ro = memfd("o", 0);
  sys(NR_ftruncate, ro, PAGE);
  long r = open_again(ro, 0);
  yes("opened for reading", r > 0);
  show("a mapping that can be written, of it", (long)map(PAGE, 3, r, 0));
  volatile char *only = map(PAGE, 1, r, 0), *both = map(PAGE, 3, ro, 0);
  show("mprotect to writing", sys(NR_mprotect, only, PAGE, 3));
  both[0] = 'q';
  show("the mapping for reading shows a store", only[0]);
  unmap(only, PAGE);
  unmap(both, PAGE);
  sys(NR_close, r);
  sys(NR_close, ro);
  long w = sys(NR_openat, AT_FDCWD, "/work/plain", O_CREAT | O_WRONLY, 0644);
  show("a mapping of a descriptor for writing only", (long)map(PAGE, 1, w, 0));
}

static void maps_line(const volatile char *at) {
  static char all[16384];
  long fd = sys(NR_openat, AT_FDCWD, "/proc/self/maps", 0, 0), n = 0, r;
  while ((r = sys(NR_read, fd, all + n, sizeof all - 1 - n)) > 0) n += r;
  sys(NR_close, fd);
  for (long i = 0, start = 0; i < n; i++) {
    if (all[i] != '\n') continue;
    u64 lo = 0;
    for (long k = start; all[k] != '-'; k++) lo = lo * 16 + (u64)(all[k] <= '9' ? all[k] - '0' : all[k] - 'a' + 10);
    if (lo == (u64)at) {
      long k = start, path = i;
      while (all[k] != ' ') k++;
      while (path > k && all[path - 1] != '/' ) path--;
      label("maps line");
      text(all + k + 1, 13);
      say(" /");
      text(all + path, (u64)(i - path));
      end();
    }
    start = i + 1;
  }
}

struct iovec { void *base; u64 len; };
struct msghdr { void *name; u32 namelen, pad0; struct iovec *iov; u64 iovlen; void *control; u64 controllen; u32 flags, pad1; };
struct cmsg { u64 len; int level, type, fd, pad; };

static void pass(int socket, long fd) {
  struct cmsg c = { 20, SOL_SOCKET, SCM_RIGHTS, (int)fd, 0 };
  struct iovec v = { "f", 1 };
  struct msghdr m = { 0, 0, 0, &v, 1, &c, 24, 0, 0 };
  sys(NR_sendmsg, socket, &m, 0);
}
static long take(int socket) {
  static char byte;
  struct cmsg c = { 0 };
  struct iovec v = { &byte, 1 };
  struct msghdr m = { 0, 0, 0, &v, 1, &c, 24, 0, 0 };
  return sys(NR_recvmsg, socket, &m, 0) == 1 && c.type == SCM_RIGHTS ? c.fd : -1;
}

static void passed_on(void) {
  int s[2], back[2];
  sys(NR_socketpair, AF_UNIX, SOCK_STREAM, 0, s);
  sys(NR_pipe2, back, 0);
  long pid = fork();
  if (pid == 0) {
    long fd = take(s[1]);
    yes("the child has it", fd >= 0);
    volatile char *m = map(PAGE, 3, fd, 0);
    show("the child reads the parent's store", m[0]);
    m[1] = 'c';
    show("the child adds a seal", add(fd, GROW));
    sys(NR_close, fd);
    quit(0);
  }
  long fd = memfd("passed", MFD_ALLOW_SEALING);
  sys(NR_ftruncate, fd, PAGE);
  volatile char *m = map(PAGE, 3, fd, 0);
  m[0] = 'p';
  maps_line(m);
  pass(s[0], fd);
  reap(pid);
  show("the parent reads the child's store", m[1]);
  peek("and in the file", fd, 0, 2);
  volatile char *shared = map(PAGE, 3, fd, 0);
  pid = fork();
  if (pid == 0) {
    m[2] = 'f';
    shared[3] = 'g';
    quit(0);
  }
  reap(pid);
  peek("stores of a forked child", fd, 0, 4);
  show("the seals are those of the file", seals(fd));
  sys(NR_close, fd);
  unmap(m, PAGE);
  unmap(shared, PAGE);
}

static void unlinked(void) {
  long fd = sys(NR_openat, AT_FDCWD, "/work/region", O_CREAT | O_EXCL | O_RDWR, 0600);
  show("unlink", sys(NR_unlinkat, AT_FDCWD, "/work/region", 0));
  sys(NR_ftruncate, fd, PAGE);
  volatile char *a = map(2 * PAGE, 3, fd, 0), *b = map(2 * PAGE, 3, fd, 0);
  a[0] = 'u';
  show("a second view shows a store", b[0]);
  long pid = fork();
  if (pid == 0) {
    a[1] = 'v';
    sys(NR_ftruncate, fd, 2 * PAGE);
    b[PAGE] = 'w';
    quit(0);
  }
  reap(pid);
  show("the child's store", a[1]);
  show("and in the page it grew", a[PAGE]);
  sys(NR_ftruncate, fd, PAGE);
  touch("past the end", b + PAGE, 0);
  unmap(a, 2 * PAGE);
  unmap(b, 2 * PAGE);
  sys(NR_close, fd);
}

// The calls that reserve and punch the bytes of a memory file, under each seal that stops one.
static void allocations(void) {
  long fd = memfd("a", MFD_ALLOW_SEALING);
  show("fallocate", sys(NR_fallocate, fd, 0, 0, 5000));
  show("size", size_of(fd));
  show("fallocate that keeps the size", sys(NR_fallocate, fd, 1, 0, 9000));
  show("size", size_of(fd));
  sys(NR_pwrite64, fd, "abcdef", 6, 0);
  show("punch", sys(NR_fallocate, fd, 3, 1, 2));
  sys(NR_pread64, fd, buffer, 6, 0);
  show("first byte", buffer[0]);
  show("punched byte", buffer[1]);
  show("punched byte", buffer[2]);
  show("byte after the hole", buffer[3]);
  show("punch past the end", sys(NR_fallocate, fd, 3, 100000, 10));
  show("size", size_of(fd));
  show("ZERO_RANGE", sys(NR_fallocate, fd, 16, 0, 10));
  show("PUNCH_HOLE without KEEP_SIZE", sys(NR_fallocate, fd, 2, 0, 10));
  show("COLLAPSE_RANGE", sys(NR_fallocate, fd, 8, 0, PAGE));
  show("no length", sys(NR_fallocate, fd, 0, 0, 0));
  show("past the largest size", sys(NR_fallocate, fd, 0, 0x7ffffffffffffffful, 2));
  show("add GROW", add(fd, GROW));
  show("fallocate that grows", sys(NR_fallocate, fd, 0, 0, 5001));
  show("fallocate that keeps the size, past the end", sys(NR_fallocate, fd, 1, 0, 5001));
  show("fallocate inside", sys(NR_fallocate, fd, 0, 0, 100));
  show("punch under GROW", sys(NR_fallocate, fd, 3, 0, 9000));
  show("add FUTURE_WRITE", add(fd, FUTURE_WRITE));
  show("punch under FUTURE_WRITE", sys(NR_fallocate, fd, 3, 0, 10));
  show("fallocate under FUTURE_WRITE", sys(NR_fallocate, fd, 0, 0, 10));
  show("size", size_of(fd));
}

// The calls on a memory file that are those of a regular file.
static void regular_file(void) {
  long fd = memfd("m", MFD_ALLOW_SEALING);
  show("fchmod", sys(NR_fchmod, fd, 0600));
  sys(NR_fstat, fd, &st);
  show_oct("mode", st.mode);
  show("fchmod with the set-id bits", sys(NR_fchmod, fd, 06755));
  show("fchown that changes no owner", sys(NR_fchown, fd, -1, -1));
  sys(NR_fstat, fd, &st);
  show_oct("mode", st.mode);
  show("fchown to the owner it has", sys(NR_fchown, fd, 0, 0));
  long noexec = memfd("n", MFD_NOEXEC_SEAL);
  show("fchmod that adds execution under the seal on it", sys(NR_fchmod, noexec, 0777));
  show("fchmod that does not", sys(NR_fchmod, noexec, 0600));
  sys(NR_fstat, noexec, &st);
  show_oct("mode", st.mode);
  show("fsync", sys(NR_fsync, fd));
  show("fdatasync", sys(NR_fdatasync, fd));
  show("sync_file_range", sys(NR_sync_file_range, fd, 0, 0, 0));
  show("readahead", sys(NR_readahead, fd, 0, 1));
  show("fadvise64", sys(NR_fadvise64, fd, 0, 0, 0));
  show("fadvise64 with no such advice", sys(NR_fadvise64, fd, 0, 0, 9));
  sys(NR_ftruncate, fd, 100);
  sys(NR_lseek, fd, 30, 0);
  int left = 0;
  show("FIONREAD", sys(NR_ioctl, fd, FIONREAD, &left));
  show("bytes left", left);
}

// MADV_REMOVE punches the file: the seals stop it, and code that another view runs is gone too.
static void removal(void) {
  long fd = memfd("h", MFD_ALLOW_SEALING);
  sys(NR_ftruncate, fd, PAGE);
  volatile char *rw = map(PAGE, 3, fd, 0), *ro = map(PAGE, 1, fd, 0);
  rw[0] = 'A';
  show("add FUTURE_WRITE", add(fd, FUTURE_WRITE));
  show("MADV_REMOVE through a view that can be written", sys(NR_madvise, rw, PAGE, MADV_REMOVE));
  show("the byte", rw[0]);
  show("MADV_REMOVE through a view for reading made before", sys(NR_madvise, ro, PAGE, MADV_REMOVE));
  show("the byte", rw[0]);
  unmap(rw, PAGE);
  unmap(ro, PAGE);

  long code = memfd("c", 0);
  sys(NR_ftruncate, code, PAGE);
  volatile u32 *w = (volatile u32 *)map(PAGE, 3, code, 0);
  int (*call)(void) = (int (*)(void))map(PAGE, 5, code, 0);
  w[0] = 0x52800020; // mov w0, #1
  w[1] = 0xd65f03c0; // ret
  __asm__ volatile("ic ivau, %0\n\tdsb ish\n\tisb" : : "r"(w) : "memory");
  say("run through the other view");
  end();
  long pid = fork();
  if (pid == 0) {
    show("returns", call());
    show("MADV_REMOVE", sys(NR_madvise, w, PAGE, MADV_REMOVE));
    show("returns", call());
    quit(0);
  }
  reap(pid);
}

static void splice_refusals(void) {
  int p[2];
  sys(NR_pipe2, p, 0);
  sys(NR_write, p[1], "abcd", 4);
  long mem = memfd("s", 0), file = sys(NR_openat, AT_FDCWD, "/work/splice", O_CREAT | O_RDWR, 0644);
  long off = -1;
  show("splice to a memory file at a negative offset", sys(NR_splice, p[0], 0, mem, &off, 2, 0));
  off = 0x7ffffffffffffffeL;
  show("splice to a memory file past the largest offset", sys(NR_splice, p[0], 0, mem, &off, 3, 0));
  show("splice to a file past the largest offset", sys(NR_splice, p[0], 0, file, &off, 3, 0));
  off = -1;
  show("splice from a memory file at a negative offset", sys(NR_splice, mem, &off, p[1], 0, 2, 0));
  off = 0x7ffffffffffffffeL;
  show("splice from a memory file past the largest offset", sys(NR_splice, mem, &off, p[1], 0, 3, 0));
  show("splice from a file past the largest offset", sys(NR_splice, file, &off, p[1], 0, 3, 0));
  show("splice a negative length", sys(NR_splice, p[0], 0, file, 0, -1, 0));
  show("splice to a memory file with an offset for the pipe", sys(NR_splice, p[0], &off, mem, 0, 2, 0));
  show("splice from a memory file with an offset for the pipe", sys(NR_splice, mem, 0, p[1], &off, 2, 0));
  show("splice to a memory file with an offset that is no memory", sys(NR_splice, p[0], 0, mem, 8, 2, 0));
  show("splice from an empty memory file", sys(NR_splice, mem, 0, p[1], 0, 2, 0));
  show_text("the pipe is as it was", buffer, sys(NR_read, p[0], buffer, 8));
  show("splice out of an empty pipe to a memory file without waiting", sys(NR_splice, p[0], 0, mem, 0, 2, SPLICE_F_NONBLOCK));
  sys(NR_lseek, mem, 1, 0);
  sys(NR_lseek, file, 1, 0);
  long longest = 0x7fffffffffffffffL;
  show("splice the longest length to a memory file past its start", sys(NR_splice, p[0], 0, mem, 0, longest, SPLICE_F_NONBLOCK));
  show("splice the longest length from a memory file past its start", sys(NR_splice, mem, 0, p[1], 0, longest, SPLICE_F_NONBLOCK));
  show("splice the longest length to a file past its start", sys(NR_splice, p[0], 0, file, 0, longest, SPLICE_F_NONBLOCK));
  show("splice the longest length from a file past its start", sys(NR_splice, file, 0, p[1], 0, longest, SPLICE_F_NONBLOCK));
  sys(NR_lseek, mem, 0, 0);
  sys(NR_fcntl, mem, F_SETFL, O_APPEND);
  show("splice to a memory file that appends", sys(NR_splice, p[0], 0, mem, 0, 2, 0));
  show("splice to a memory file that appends with an offset that is no memory", sys(NR_splice, p[0], 0, mem, 8, 2, 0));
  sys(NR_fcntl, mem, F_SETFL, 0);
  sys(NR_close, p[1]);
  show("splice out of a pipe with no writer to a memory file", sys(NR_splice, p[0], 0, mem, 0, 2, 0));
  sys(NR_close, p[0]);
  sys(NR_close, mem);
  sys(NR_close, file);
}

int main(int argc, char **argv, char **envp) {
  (void)argc;
  (void)argv;
  (void)envp;
  flags();
  rules_of_seals();
  sizes();
  writes();
  views();
  grown_private();
  grown_small_private();
  passed_on();
  unlinked();
  allocations();
  regular_file();
  removal();
  splice_refusals();
  return 0;
}
