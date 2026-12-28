// With the argument "executed" the program prints what it was started as.
#include "sys.h"

enum {
  NR_preadv2_ = 286, NR_execveat = 281, O_PATH = 010000000, MREMAP_MAYMOVE = 1, MREMAP_FIXED = 2,
  F_SETLK = 6, F_GETLK = 5, F_OFD_GETLK = 36, F_OFD_SETLK = 37, F_OFD_SETLKW = 38, F_SETLEASE = 1024, F_GETLEASE = 1025, F_SETPIPE_SZ = 1031,
  F_RDLCK = 0, F_WRLCK = 1, F_UNLCK = 2,
  NR_sigaltstack = 132, SA_ONSTACK = 0x08000000, PROT_GROWSDOWN = 0x01000000, MAP_PRIVATE = 2, MAP_FIXED = 0x10,
};
struct iovec { void *base; u64 len; };
struct flock { short type, whence; long start, len; int pid; };

static char buf[256];

static long read_file(const char *path) {
  long fd = sys(NR_openat, AT_FDCWD, path, 0);
  if (fd < 0) return fd;
  long n = sys(NR_read, fd, buf, sizeof buf - 1);
  sys(NR_close, fd);
  buf[n < 0 ? 0 : n] = 0;
  return n;
}

static void proc_files(void) {
  show_text("/proc/sys/kernel/tainted", buf, read_file("/proc/sys/kernel/tainted"));
  show_text("/proc/self/uid_map", buf, read_file("/proc/self/uid_map"));
  show_text("/proc/self/gid_map", buf, read_file("/proc/self/gid_map"));
  long n = read_file("/proc/sys/fs/pipe-max-size"), size = 0;
  for (long i = 0; i < n && buf[i] >= '0' && buf[i] <= '9'; i++) size = size * 10 + buf[i] - '0';
  int fds[2];
  sys(NR_pipe2, fds, 0);
  yes("a pipe takes the size of pipe-max-size", size > 0 && sys(NR_fcntl, fds[1], F_SETPIPE_SZ, size) >= size);
}

static void kernel_version(void) {
  struct { char sys[65], node[65], release[65], version[65], machine[65], domain[65]; } names;
  sys(NR_uname, &names);
  long n = read_file("/proc/sys/kernel/version");
  if (n > 0) buf[n - 1] = 0;
  yes("/proc/sys/kernel/version is the version of uname", n > 0 && same(buf, names.version));
}

static void content(const char *what, long fd) {
  long n = sys(NR_pread64, fd, buf, sizeof buf - 1, 0);
  label(what);
  text(buf, (u64)(n < 0 ? 0 : n));
  say(", at "), num(sys(NR_lseek, fd, 0, 1));
  end();
}
static void append(void) {
  long fd = sys(NR_openat, AT_FDCWD, "/work/appended", O_CREAT | O_RDWR, 0644), copy = sys(NR_dup, fd);
  sys(NR_write, fd, "abc", 3);
  sys(NR_lseek, fd, 1, 0);
  show("F_SETFL O_APPEND", sys(NR_fcntl, fd, F_SETFL, O_APPEND));
  yes("the copy has O_APPEND", (sys(NR_fcntl, copy, F_GETFL) & O_APPEND) != 0);
  content("the position stays", fd);
  sys(NR_write, copy, "d", 1);
  content("a write goes to the end", fd);
  sys(NR_lseek, fd, 0, 0);
  sys(NR_pwrite64, fd, "e", 1, 0);
  content("a write at an offset too", fd);
  show("F_SETFL without it", sys(NR_fcntl, fd, F_SETFL, 0));
  sys(NR_write, fd, "X", 1);
  content("a write goes to the position", fd);
  sys(NR_close, fd), sys(NR_close, copy);
  fd = sys(NR_openat, AT_FDCWD, "/work/appended", O_RDWR | O_APPEND);
  sys(NR_fcntl, fd, F_SETFL, 0);
  sys(NR_write, fd, "Y", 1);
  content("a file opened with O_APPEND without it", fd);
  sys(NR_close, fd);
}

static void waits(void) {
  show("wait4 of the process group INT_MIN", sys(NR_wait4, -2147483647 - 1, 0, 0, 0));
}

static void flags(void) {
  long fd = sys(NR_openat, AT_FDCWD, "/work/flags", O_CREAT | O_RDWR, 0644);
  struct iovec out = { "data", 4 }, in = { buf, 4 };
  show("pwritev2 with RWF_HIPRI | RWF_DSYNC | RWF_SYNC", sys(NR_pwritev2, fd, &out, 1, 0, 0, 7));
  show("preadv2 with RWF_HIPRI", sys(NR_preadv2_, fd, &in, 1, 0, 0, 1));
  show("preadv2 with a flag of no meaning", sys(NR_preadv2_, fd, &in, 1, 0, 0, 0x40000000));
  show("pwritev2 with every flag", sys(NR_pwritev2, fd, &out, 1, 0, 0, -1));
  show("preadv2 with a flag of no meaning at a negative offset", sys(NR_preadv2_, fd, &in, 1, -2, -1, 0x40000000));
  show("preadv2 with a flag of no meaning of no descriptor", sys(NR_preadv2_, 99, &in, 1, 0, 0, 0x40000000));
  show("F_GETLEASE of a file without a lease", sys(NR_fcntl, fd, F_GETLEASE));
  show("F_SETLEASE F_UNLCK without a lease", sys(NR_fcntl, fd, F_SETLEASE, F_UNLCK));
  show("F_GETLEASE of no descriptor", sys(NR_fcntl, 99, F_GETLEASE));
  long path_only = sys(NR_openat, AT_FDCWD, "/bin/gaps", O_PATH);
  show("F_GETLEASE of a descriptor that only names the file", sys(NR_fcntl, path_only, F_GETLEASE));
  show("F_SETLEASE of a descriptor that only names the file", sys(NR_fcntl, path_only, F_SETLEASE, F_UNLCK));
  sys(NR_close, path_only);
  sys(NR_close, fd);
}

static long lock(long fd, int cmd, int type, long start, long n, int pid) {
  struct flock l = { (short)type, 0, start, n, pid };
  return sys(NR_fcntl, fd, cmd, &l);
}
static void held(const char *what, long fd, int cmd, int type) {
  struct flock l = { (short)type, 0, 0, 100, 0 };
  long r = sys(NR_fcntl, fd, cmd, &l);
  label(what);
  result(r);
  say(" type "), num(l.type), say(" start "), num(l.start), say(" length "), num(l.len), say(" pid "), num(l.pid > 0 ? 1 : l.pid);
  end();
}
static void ofd_locks(void) {
  long a = sys(NR_openat, AT_FDCWD, "/work/locked", O_CREAT | O_RDWR, 0644), b = sys(NR_openat, AT_FDCWD, "/work/locked", O_RDWR);
  show("F_OFD_SETLK with a process id", lock(a, F_OFD_SETLK, F_WRLCK, 0, 10, 1));
  show("F_OFD_GETLK with a process id", lock(a, F_OFD_GETLK, F_WRLCK, 0, 10, 1));
  show("F_OFD_SETLK", lock(a, F_OFD_SETLK, F_WRLCK, 0, 10, 0));
  show("the same description again", lock(sys(NR_dup, a), F_OFD_SETLK, F_WRLCK, 0, 10, 0));
  show("another description", lock(b, F_OFD_SETLK, F_RDLCK, 5, 10, 0));
  show("a lock of the process against it", lock(b, F_SETLK, F_RDLCK, 5, 10, 0));
  held("F_OFD_GETLK of another description", b, F_OFD_GETLK, F_WRLCK);
  held("F_OFD_GETLK of the holder", a, F_OFD_GETLK, F_WRLCK);
  held("F_GETLK of the same process", a, F_GETLK, F_WRLCK);
  show("a lock of the process beside it", lock(a, F_SETLK, F_WRLCK, 20, 10, 0));
  held("F_OFD_GETLK against the lock of the process", a, F_OFD_GETLK, F_WRLCK);
  int ready[2];
  sys(NR_pipe2, ready, 0);
  long child = fork();
  if (child == 0) {
    show("the child on the shared description", lock(a, F_OFD_SETLK, F_WRLCK, 0, 10, 0));
    sys(NR_write, ready[1], "r", 1);
    sleep_ms(50);
    lock(a, F_OFD_SETLK, F_UNLCK, 0, 10, 0);
    quit(0);
  }
  sys(NR_read, ready[0], buf, 1);
  show("F_OFD_SETLKW waits until it is free", lock(b, F_OFD_SETLKW, F_WRLCK, 0, 10, 0));
  sys(NR_wait4, child, 0, 0, 0);
  long c = sys(NR_openat, AT_FDCWD, "/work/locked", O_RDWR), d = sys(NR_dup, b);
  sys(NR_close, b);
  show("after one of two descriptors closed", lock(c, F_OFD_SETLK, F_WRLCK, 0, 10, 0));
  sys(NR_close, d);
  show("after the last one closed", lock(c, F_OFD_SETLK, F_WRLCK, 0, 10, 0));
}

static long map(long pages) { return sys(NR_mmap, 0, pages * 4096, 3, 0x22, -1, 0); }
static void fixed(void) {
  char *from = (char *)map(3), *to = (char *)map(4);
  from[0] = 'a', from[4096] = 'b', from[8192] = 'c', to[0] = 'z', to[8192] = 'y';
  show("MREMAP_FIXED without MREMAP_MAYMOVE", sys(NR_mremap, from, 8192, 8192, MREMAP_FIXED, to));
  show("to an address inside a page", sys(NR_mremap, from, 8192, 8192, 3, to + 1));
  show("onto itself", sys(NR_mremap, from, 8192, 8192, 3, from + 4096));
  show("to the end of the address space", sys(NR_mremap, from, 8192, 8192, 3, 0xfffffffffffff000ul));
  long r = sys(NR_mremap, from, 8192, 8192, 3, to);
  yes("two pages move to the address", r == (long)to);
  label("they hold");
  text(to, 1), say(" "), text(to + 4096, 1), say(", the page above "), text(to + 8192, 1);
  end();
  unsigned char core;
  show("the old pages", sys(NR_mincore, from, 4096, &core));
  show("the page that was not moved", sys(NR_mincore, from + 8192, 4096, &core));
  char *less = (char *)map(2);
  yes("a move to less pages", sys(NR_mremap, to, 8192, 4096, 3, less) == (long)less);
  label("they hold");
  text(less, 1);
  end();
  show("the page it lost", sys(NR_mincore, to + 4096, 4096, &core));
  yes("a move to more pages", sys(NR_mremap, less, 4096, 8192, 3, to) == (long)to);
  label("they hold");
  text(to, 1), say(" "), num(to[4096]);
  end();
}

// In a child, so that a fault does not end the run: the signal that a store to p ends with, 0 for none.
static int stored(char *p) {
  long pid = fork();
  if (pid == 0) {
    *(volatile char *)p = 's';
    quit(0);
  }
  int status = 0;
  sys(NR_wait4, pid, &status, 0, 0);
  return status & 0x7f;
}
// What the page at p holds, what a call answers that reads it and one that writes it, and with a store what that ends with. The layer holds no
// store of the guest to the protection of a small area (linux.h).
static void page_at(const char *what, char *p, int store) {
  unsigned char core;
  long mapped = sys(NR_mincore, p, 4096, &core);
  label(what);
  result(mapped);
  if (mapped == 0) {
    int fds[2];
    sys(NR_pipe2, fds, 0);
    long out = sys(NR_write, fds[1], p, 1);
    say(", write from it "), result(out);
    if (out != 1) sys(NR_write, fds[1], "p", 1);
    say(", read into it "), result(sys(NR_read, fds[0], p + 1, 1));
    if (store) say(", store signal "), num(stored(p + 2));
    if (out == 1) say(", holds "), text(p, 1);
    sys(NR_close, fds[0]), sys(NR_close, fds[1]);
  }
  end();
}
// Areas of 1 MiB and more, which the layer holds to their protection.
enum { MANY = 256 };
static const long PART = MANY * 4096L;
static void protected_moves(void) {
  char *from = (char *)map(2 * MANY), *to = (char *)map(2 * MANY);
  from[0] = 'r', from[PART] = 'n';
  sys(NR_mprotect, from, PART, 1);
  sys(NR_mprotect, from + PART, PART, 0);
  yes("a PROT_READ range moves to the address", sys(NR_mremap, from, PART, PART, 3, to) == (long)to);
  page_at("it arrives", to, 1);
  yes("a PROT_NONE range moves to the address", sys(NR_mremap, from + PART, PART, PART, 3, to + PART) == (long)(to + PART));
  page_at("it arrives", to + PART, 1);
  show("mprotect to read the moved PROT_NONE range", sys(NR_mprotect, to + PART, PART, 1));
  page_at("it then holds", to + PART, 1);
  char *again = (char *)map(2 * MANY);
  sys(NR_mprotect, to + PART, PART, 0);
  yes("both move in one call", sys(NR_mremap, to, 2 * PART, 2 * PART, 3, again) == (long)again);
  page_at("the first", again, 1);
  page_at("the second", again + PART, 1);
}
// The signal that a load from p ends a child with, 0 for none.
static int loaded(char *p) {
  long pid = fork();
  if (pid == 0) quit(*(volatile char *)p == 1);
  int status = 0;
  sys(NR_wait4, pid, &status, 0, 0);
  return status & 0x7f;
}
static void moved_file(void) {
  long fd = sys(NR_openat, AT_FDCWD, "/work/short", O_CREAT | O_RDWR, 0644);
  sys(NR_write, fd, "file", 4);
  char *from = (char *)map(MANY), *to = (char *)map(MANY);
  sys(NR_mmap, from, PART, 3, MAP_PRIVATE | MAP_FIXED, fd, 0);
  yes("a private mapping of a short file moves to the address", sys(NR_mremap, from, PART, PART, 3, to) == (long)to);
  label("it holds");
  text(to, 4), say(", load signal past the end "), num(loaded(to + 4096));
  end();
  sys(NR_close, fd);
}
static volatile int handled;
static void count_signal(int sig) { (void)sig; handled++; }
// A frame on memory that cannot be executed, and a handler that returns through the trampoline of the system: glibc sets no SA_RESTORER.
static void returns_without_restorer(void) {
  struct { void *sp; int flags; u64 size; } stack = { (void *)map(MANY), 0, (u64)PART };
  struct ksigaction act = { count_signal, SA_ONSTACK, 0, 0 };
  sys(NR_sigaltstack, &stack, 0);
  sys(NR_rt_sigaction, SIGUSR1, &act, 0, 8);
  sys(NR_kill, sys(NR_getpid), SIGUSR1);
  show("a handler without a restorer returns from a stack that cannot be executed", handled);
}
// A handler without SA_RESTORER that copies its frame lower on the stack, makes sp the copy and returns through x30.
void moved_handler(int sig);
__asm__(".text\n.global moved_handler\nmoved_handler:\n"
        "  adrp x9, handled\n  ldr w10, [x9, :lo12:handled]\n  add w10, w10, #1\n  str w10, [x9, :lo12:handled]\n"
        "  sub x9, sp, #8192\n  mov x10, sp\n  mov x11, x9\n  mov x12, #586\n"
        "1:\n  ldr x13, [x10], #8\n  str x13, [x11], #8\n  subs x12, x12, #1\n  b.ne 1b\n"
        "  mov sp, x9\n  ret\n");
static void returns_from_a_moved_frame(void) {
  struct { void *sp; int flags; u64 size; } stack = { (void *)map(MANY), 0, (u64)PART };
  struct ksigaction act = { moved_handler, SA_ONSTACK, 0, 0 };
  sys(NR_sigaltstack, &stack, 0);
  sys(NR_rt_sigaction, SIGUSR1, &act, 0, 8);
  handled = 0;
  sys(NR_kill, sys(NR_getpid), SIGUSR1);
  show("a handler that moved its frame and sp returns", handled);
}
// PROT_GROWSDOWN on the stack of the process, which is what a library that needs an executable stack asks for.
static void stack_protection(void) {
  volatile char here = 1;
  u64 page = (u64)&here & ~4095ul;
  show("mprotect PROT_GROWSDOWN of the stack", sys(NR_mprotect, page, 4096, PROT_GROWSDOWN | 3));
  show("and with PROT_EXEC", sys(NR_mprotect, page, 4096, PROT_GROWSDOWN | 7));
  show("the stack is as it was", here);
}
// A read with nothing to copy does not touch its buffer.
static void reads_at_the_end(void) {
  char *only = (char *)sys(NR_mmap, 0, 4096, 1, 0x22, -1, 0), *none = (char *)sys(NR_mmap, 0, 4096, 0, 0x22, -1, 0);
  long fd = sys(NR_openat, AT_FDCWD, "/work/empty", O_CREAT | O_RDWR, 0644);
  show("read of an empty file into a page that may only be read", sys(NR_read, fd, only, 16));
  show("into a page of no access", sys(NR_read, fd, none, 16));
  show("pread64 into a page that may only be read", sys(NR_pread64, fd, only, 16, 0));
  sys(NR_write, fd, "abc", 3);
  show("read at the end of a file", sys(NR_read, fd, only, 16));
  show("pread64 past the end", sys(NR_pread64, fd, none, 16, 100));
  show("pread64 before the end", sys(NR_pread64, fd, only, 16, 0));
  sys(NR_lseek, fd, 0, 0);
  show("read before the end", sys(NR_read, fd, only, 16));
  sys(NR_close, fd);
  int fds[2];
  sys(NR_pipe2, fds, 0);
  sys(NR_close, fds[1]);
  show("read of a pipe with no writer into a page of no access", sys(NR_read, fds[0], none, 16));
  sys(NR_close, fds[0]);
  long dir = sys(NR_openat, AT_FDCWD, "/work", O_DIRECTORY);
  show("getdents64 into a page that may only be read", sys(NR_getdents64, dir, only, 4096));
  static char entries[1024];
  while (sys(NR_getdents64, dir, entries, sizeof entries) > 0) {}
  show("getdents64 after the last entry into it", sys(NR_getdents64, dir, only, 4096));
  show("into a page of no access", sys(NR_getdents64, dir, none, 4096));
  sys(NR_close, dir);
}
// MADV_POPULATE_READ asks for PROT_READ itself, MADV_POPULATE_WRITE for PROT_WRITE.
static void populate(const char *what, long pages, int prot) {
  char *at = (char *)sys(NR_mmap, 0, pages * 4096, prot, 0x22, -1, 0);
  label(what);
  say("read "), result(sys(NR_madvise, at, pages * 4096, 22));
  say(", write "), result(sys(NR_madvise, at, pages * 4096, 23));
  end();
}
static void entries_into_no_access(void) {
  char *none = (char *)sys(NR_mmap, 0, 4096, 0, 0x22, -1, 0);
  long dir = sys(NR_openat, AT_FDCWD, "/bin", O_DIRECTORY);
  show("getdents64 of less than a record into a page of no access", sys(NR_getdents64, dir, none, 10));
  show("getdents64 of more into it", sys(NR_getdents64, dir, none, 4096));
  sys(NR_close, dir);
}
static void holed_move(const char *what, long pages) {
  long part = pages * 4096;
  char *from = (char *)map(3 * pages), *to = (char *)map(3 * pages);
  from[0] = 'a', from[2 * part] = 'c';
  to[0] = 'x', to[part] = 'y', to[2 * part] = 'z';
  sys(NR_mprotect, from + 2 * part, part, 1);
  sys(NR_munmap, from + part, part);
  label(what);
  end();
  yes("moves to the address", sys(NR_mremap, from, 3 * part, 3 * part, 3, to) == (long)to);
  page_at("the first part", to, pages == MANY);
  page_at("at the hole", to + part, pages == MANY);
  page_at("the last part", to + 2 * part, pages == MANY);
  page_at("the old first part", from, pages == MANY);
  page_at("the old last part", from + 2 * part, pages == MANY);
  show("a move that begins in a hole", sys(NR_mremap, from + part, part, part, 3, to));
  page_at("the target of it", to, pages == MANY);
}

int main(int argc, char **argv, char **envp) {
  if (argc > 1) {
    long *p = (long *)envp;
    while (*p) p++;
    for (p++; p[0] != 0; p += 2) {
      if (p[0] == 31) show_text("AT_EXECFN", (char *)p[1], (long)len((char *)p[1]));
    }
    show_text("comm", buf, read_file("/proc/self/comm"));
    return 0;
  }
  proc_files();
  kernel_version();
  append();
  waits();
  flags();
  ofd_locks();
  fixed();
  protected_moves();
  moved_file();
  returns_without_restorer();
  returns_from_a_moved_frame();
  stack_protection();
  reads_at_the_end();
  populate("populate a page that may only be written", 1, 2);
  populate("one that may only be executed", 1, 4);
  populate("one of no access", 1, 0);
  populate("many pages that may only be written", MANY, 2);
  populate("many that may only be executed", MANY, 4);
  populate("many that may be read", MANY, 1);
  entries_into_no_access();
  holed_move("small areas with a hole", 2);
  holed_move("large areas with a hole", MANY);
  char *args[] = { "gaps", "executed", 0 }, *none[] = { 0 };
  long fd = sys(NR_openat, AT_FDCWD, "/bin/gaps", O_PATH);
  show("execveat of an empty path without AT_EMPTY_PATH", sys(NR_execveat, fd, "", args, none, 0));
  show("execveat of no descriptor", sys(NR_execveat, 99, "", args, none, AT_EMPTY_PATH));
  show("execveat of a directory", sys(NR_execveat, sys(NR_openat, AT_FDCWD, "/bin", O_PATH), "", args, none, AT_EMPTY_PATH));
  sys(NR_dup3, fd, 40, 0);
  show("execveat of the descriptor", sys(NR_execveat, 40, "", args, none, AT_EMPTY_PATH));
  return 1;
}
