// What language runtimes ask of a process and the system-call tests did not: the close-on-exec and the non-blocking requests of ioctl, the process
// name, the transparent huge pages switch, names of anonymous memory and the dumpable bit of prctl, and the capability sets.
#include "sys.h"

enum { NR_setresuid = 147, NR_setfsuid = 151 };

enum { FIONREAD = 0x541b, FIONBIO = 0x5421, FIONCLEX = 0x5450, FIOCLEX = 0x5451 };
static void ioctls(void) {
  int p[2], n = -1, one = 1, zero = 0;
  sys(NR_pipe2, p, 0);
  show("FIONREAD of an empty pipe", sys(NR_ioctl, p[0], FIONREAD, &n));
  show("the count", n);
  sys(NR_write, p[1], "hello", 5);
  show("FIONREAD of a pipe with 5 bytes", sys(NR_ioctl, p[0], FIONREAD, &n));
  show("the count", n);
  show("FIONREAD of the write end", sys(NR_ioctl, p[1], FIONREAD, &n));
  show("the count", n);
  show("FIONREAD into a bad address", sys(NR_ioctl, p[0], FIONREAD, 8));
  show("F_GETFD", sys(NR_fcntl, p[0], F_GETFD));
  show("FIOCLEX", sys(NR_ioctl, p[0], FIOCLEX, 0));
  show("F_GETFD after FIOCLEX", sys(NR_fcntl, p[0], F_GETFD));
  show("F_GETFD of the write end", sys(NR_fcntl, p[1], F_GETFD));
  show("FIONCLEX", sys(NR_ioctl, p[0], FIONCLEX, 0));
  show("F_GETFD after FIONCLEX", sys(NR_fcntl, p[0], F_GETFD));
  show("FIOCLEX of a closed descriptor", sys(NR_ioctl, 99, FIOCLEX, 0));
  show_oct("F_GETFL of a pipe", (u64)sys(NR_fcntl, p[0], F_GETFL));
  show("FIONBIO on", sys(NR_ioctl, p[0], FIONBIO, &one));
  show_oct("F_GETFL after FIONBIO on", (u64)sys(NR_fcntl, p[0], F_GETFL));
  char c[8];
  show("read of the pipe with 5 bytes", sys(NR_read, p[0], c, 8));
  show("read of the empty pipe", sys(NR_read, p[0], c, 8));
  show("FIONBIO off", sys(NR_ioctl, p[0], FIONBIO, &zero));
  show_oct("F_GETFL after FIONBIO off", (u64)sys(NR_fcntl, p[0], F_GETFL));
  show("FIONBIO into a bad address", sys(NR_ioctl, p[0], FIONBIO, 8));
  int fd = (int)sys(NR_openat, AT_FDCWD, "/file.txt", 0, 0);
  show("FIONREAD of a file", sys(NR_ioctl, fd, FIONREAD, &n));
  show("the count", n);
  sys(NR_lseek, fd, 4, 0);
  show("FIONREAD of a file at 4", sys(NR_ioctl, fd, FIONREAD, &n));
  show("the count", n);
  sys(NR_lseek, fd, 100, 0);
  show("FIONREAD of a file past its end", sys(NR_ioctl, fd, FIONREAD, &n));
  show("the count", n);
  show("FIOCLEX of a file", sys(NR_ioctl, fd, FIOCLEX, 0));
  show("F_GETFD of a file", sys(NR_fcntl, fd, F_GETFD));
  show("FIONBIO of a file", sys(NR_ioctl, fd, FIONBIO, &one));
  show_oct("F_GETFL of a file after FIONBIO", (u64)sys(NR_fcntl, fd, F_GETFL));
  sys(NR_close, fd);
  fd = (int)sys(NR_openat, AT_FDCWD, "/dir", 0, 0);
  show("FIONREAD of a directory", sys(NR_ioctl, fd, FIONREAD, &n));
  show("FIOCLEX of a directory", sys(NR_ioctl, fd, FIOCLEX, 0));
  sys(NR_close, fd);
}

enum { PR_SET_NAME = 15, PR_GET_NAME = 16, PR_SET_THP_DISABLE = 41, PR_GET_THP_DISABLE = 42, PR_SET_VMA = 0x53564d41 };
static void named_thread(void *arg);
static void name_of_process(void) {
  char name[16] = { 'x' };
  show("PR_GET_NAME", sys(NR_prctl, PR_GET_NAME, name));
  show_text("the name of the program", name, len(name));
  show("PR_SET_NAME", sys(NR_prctl, PR_SET_NAME, "worker"));
  show("PR_GET_NAME", sys(NR_prctl, PR_GET_NAME, name));
  show_text("the name", name, len(name));
  show("PR_SET_NAME of 20 characters", sys(NR_prctl, PR_SET_NAME, "abcdefghijklmnopqrst"));
  show("PR_GET_NAME", sys(NR_prctl, PR_GET_NAME, name));
  show_text("the name is cut at 15 bytes", name, len(name));
  show("PR_SET_NAME of a bad address", sys(NR_prctl, PR_SET_NAME, 8));
  show("PR_GET_NAME into a bad address", sys(NR_prctl, PR_GET_NAME, 8));
  show("PR_SET_NAME of an empty name", sys(NR_prctl, PR_SET_NAME, ""));
  show("PR_GET_NAME", sys(NR_prctl, PR_GET_NAME, name));
  show_text("the name", name, len(name));
  sys(NR_prctl, PR_SET_NAME, "parent");
  long pid = fork();
  if (pid == 0) {
    char c[16] = { 0 };
    sys(NR_prctl, PR_GET_NAME, c);
    show_text("the child has the name of its parent", c, len(c));
    quit(0);
  }
  int status;
  sys(NR_wait4, pid, &status, 0, 0);
  static u32 tid;
  static char stack[16384] __attribute__((aligned(16)));
  tid = 1;
  sys(NR_prctl, PR_SET_NAME, "main");
  start_thread(stack + sizeof stack, &tid, named_thread, 0);
  join_thread(&tid);
  sys(NR_prctl, PR_GET_NAME, name);
  show_text("the thread did not rename the main thread", name, len(name));
}
static void named_thread(void *arg) {
  char c[16] = { 0 };
  sys(NR_prctl, PR_GET_NAME, c);
  show_text("a thread starts with the name of its creator", c, len(c));
  sys(NR_prctl, PR_SET_NAME, "thread");
  sys(NR_prctl, PR_GET_NAME, c);
  show_text("the thread renamed itself", c, len(c));
}

static void huge_pages(void) {
  show("PR_GET_THP_DISABLE", sys(NR_prctl, PR_GET_THP_DISABLE));
  show("PR_SET_THP_DISABLE 1", sys(NR_prctl, PR_SET_THP_DISABLE, 1));
  show("PR_GET_THP_DISABLE", sys(NR_prctl, PR_GET_THP_DISABLE));
  show("PR_SET_THP_DISABLE 5", sys(NR_prctl, PR_SET_THP_DISABLE, 5));
  show("PR_GET_THP_DISABLE", sys(NR_prctl, PR_GET_THP_DISABLE));
  show("PR_SET_THP_DISABLE with a fourth argument", sys(NR_prctl, PR_SET_THP_DISABLE, 1, 1));
  show("PR_GET_THP_DISABLE with an argument", sys(NR_prctl, PR_GET_THP_DISABLE, 1));
  long pid = fork();
  if (pid == 0) {
    show("the child has the setting of its parent", sys(NR_prctl, PR_GET_THP_DISABLE));
    quit(0);
  }
  int status;
  sys(NR_wait4, pid, &status, 0, 0);
  show("PR_SET_THP_DISABLE 0", sys(NR_prctl, PR_SET_THP_DISABLE, 0));
  show("PR_GET_THP_DISABLE", sys(NR_prctl, PR_GET_THP_DISABLE));
}

// PR_SET_VMA gives a name to a range of anonymous memory, which a runtime does for its heaps.
static void names_of_memory(void) {
  enum { ANON_NAME = 0, PROT_RW = 3, MAP_PRIVATE = 2, MAP_ANONYMOUS = 0x20 };
  char *a = (char *)sys(NR_mmap, 0, 8192, PROT_RW, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
  show("PR_SET_VMA a name", sys(NR_prctl, PR_SET_VMA, ANON_NAME, a, 8192, "heap"));
  show("PR_SET_VMA the name of a page", sys(NR_prctl, PR_SET_VMA, ANON_NAME, a, 4096, "page"));
  show("PR_SET_VMA no name", sys(NR_prctl, PR_SET_VMA, ANON_NAME, a, 8192, 0));
  show("PR_SET_VMA an empty name", sys(NR_prctl, PR_SET_VMA, ANON_NAME, a, 8192, ""));
  show("PR_SET_VMA a length of 0", sys(NR_prctl, PR_SET_VMA, ANON_NAME, a, 0, "x"));
  show("PR_SET_VMA a length that is no multiple of the page", sys(NR_prctl, PR_SET_VMA, ANON_NAME, a, 100, "x"));
  show("PR_SET_VMA an address that is no multiple of the page", sys(NR_prctl, PR_SET_VMA, ANON_NAME, a + 1, 4096, "x"));
  show("PR_SET_VMA beyond the mapping", sys(NR_prctl, PR_SET_VMA, ANON_NAME, a, 12288, "x"));
  show("PR_SET_VMA unmapped memory", sys(NR_prctl, PR_SET_VMA, ANON_NAME, 0x10000, 4096, "x"));
  show("PR_SET_VMA another option", sys(NR_prctl, PR_SET_VMA, 1, a, 4096, "x"));
  show("PR_SET_VMA a name with a control character", sys(NR_prctl, PR_SET_VMA, ANON_NAME, a, 4096, "a\1b"));
  show("PR_SET_VMA a name with a bracket", sys(NR_prctl, PR_SET_VMA, ANON_NAME, a, 4096, "a[b"));
  show("PR_SET_VMA a name with a space", sys(NR_prctl, PR_SET_VMA, ANON_NAME, a, 4096, "a b"));
  show("PR_SET_VMA a name of a bad address", sys(NR_prctl, PR_SET_VMA, ANON_NAME, a, 4096, 8));
  static char long_name[100];
  for (int i = 0; i < 99; i++) long_name[i] = 'n';
  show("PR_SET_VMA a name of 99 characters", sys(NR_prctl, PR_SET_VMA, ANON_NAME, a, 4096, long_name));
  long_name[79] = 0;
  show("PR_SET_VMA a name of 79 characters", sys(NR_prctl, PR_SET_VMA, ANON_NAME, a, 4096, long_name));
  show("PR_SET_VMA the program", sys(NR_prctl, PR_SET_VMA, ANON_NAME, (u64)(void *)main & ~4095ul, 4096, "x"));
  sys(NR_munmap, a, 4096);
  show("PR_SET_VMA a mapping with a hole", sys(NR_prctl, PR_SET_VMA, ANON_NAME, a, 8192, "x"));
}

// The capabilities of the process: a version, then one or two groups of effective, permitted and inheritable sets.
struct cap_header { u32 version; int pid; };
struct cap_data { u32 effective, permitted, inheritable; };
static void capability_sets(void) {
  struct cap_header h = { 0x20080522, 0 };
  struct cap_data d[2] = { { 7, 7, 7 }, { 7, 7, 7 } };
  show("capget", sys(NR_capget, &h, d));
  show_hex("effective, low", d[0].effective);
  show_hex("permitted, low", d[0].permitted);
  show_hex("inheritable, low", d[0].inheritable);
  show_hex("effective, high", d[1].effective);
  show_hex("permitted, high", d[1].permitted);
  show_hex("inheritable, high", d[1].inheritable);
  show("capget without a buffer", sys(NR_capget, &h, 0));
  h.pid = (int)sys(NR_getpid);
  show("capget of this process by its number", sys(NR_capget, &h, d));
  h.pid = -1;
  show("capget of process -1", sys(NR_capget, &h, d));
  h.pid = 99999;
  show("capget of a process that does not exist", sys(NR_capget, &h, d));
  h.pid = 0;
  h.version = 0x19980330;
  d[0].effective = d[0].permitted = d[0].inheritable = 7;
  d[1].effective = 7;
  show("capget of version 1", sys(NR_capget, &h, d));
  show_hex("effective", d[0].effective);
  show_hex("permitted", d[0].permitted);
  show_hex("the second group is not written", d[1].effective);
  h.version = 0x20071026;
  show("capget of version 2", sys(NR_capget, &h, d));
  show_hex("the version it answers with", h.version);
  h.version = 5;
  show("capget of an unknown version", sys(NR_capget, &h, d));
  show_hex("the version it names", h.version);
  h.version = 5;
  show("capget of an unknown version without a buffer", sys(NR_capget, &h, 0));
  show_hex("the version it names", h.version);
  show("capget with a bad header", sys(NR_capget, 8, d));
  h.version = 0x20080522;
  show("capget into a bad buffer", sys(NR_capget, &h, 8));
  // The sets follow the user ids: a child that keeps user 0 only as its real and saved ids keeps the permitted set, and one that has no id 0 left
  // has no capability. The file-system user takes the capabilities of files out of the effective set when it is another, and gives them back
  // from the permitted set when it is 0.
  long pid = fork();
  if (pid == 0) {
    sys(NR_setfsuid, 65534);
    sys(NR_capget, &h, d);
    show_hex("effective, low, of file-system user 65534", d[0].effective);
    show_hex("effective, high, of file-system user 65534", d[1].effective);
    sys(NR_setfsuid, 0);
    sys(NR_capget, &h, d);
    show_hex("effective, low, of file-system user 0 again", d[0].effective);
    sys(NR_setresuid, -1, 65534, -1);
    sys(NR_capget, &h, d);
    show_hex("effective, low, of effective user 65534", d[0].effective);
    show_hex("permitted, low, of effective user 65534", d[0].permitted);
    sys(NR_setfsuid, 0);
    sys(NR_capget, &h, d);
    show_hex("effective, low, of effective user 65534 and file-system user 0", d[0].effective);
    show_hex("effective, high, of effective user 65534 and file-system user 0", d[1].effective);
    sys(NR_setresuid, 65534, 65534, 65534);
    sys(NR_capget, &h, d);
    show_hex("effective, low, of user 65534", d[0].effective);
    show_hex("permitted, low, of user 65534", d[0].permitted);
    show_hex("permitted, high, of user 65534", d[1].permitted);
    quit(0);
  }
  int status;
  sys(NR_wait4, pid, &status, 0, 0);
}

// The clocks of the time a process and a thread have run: they only grow, grow while the program computes and not while it sleeps, and start from
// zero in a new process.
static long cpu_ns(int clock) {
  struct timespec t = { -1, -1 };
  if (sys(NR_clock_gettime, clock, &t) != 0) return -1;
  return t.sec * 1000000000 + t.nsec;
}
static void cpu_clocks(void) {
  show("CLOCK_PROCESS_CPUTIME_ID", cpu_ns(2) >= 0 ? 0 : -1);
  show("CLOCK_THREAD_CPUTIME_ID", cpu_ns(3) >= 0 ? 0 : -1);
  yes("a program has run for less than a second so far", cpu_ns(2) < 1000000000);
  long before = cpu_ns(2), thread_before = cpu_ns(3);
  volatile u64 x = 0;
  for (u64 i = 0; i < 20000000; i++) x += i;
  long after = cpu_ns(2);
  yes("the process clock grew while the program computed", after > before);
  yes("the thread clock grew too", cpu_ns(3) > thread_before);
  yes("the process clock counts the time of its thread", after - before >= cpu_ns(3) - thread_before - 1000000);
  struct timespec nap = { 0, 100000000 };
  before = cpu_ns(2);
  sys(NR_nanosleep, &nap, 0);
  yes("it grew by less than the time of a nap while the program slept", cpu_ns(2) - before < 50000000);
  long pid = fork();
  if (pid == 0) {
    yes("a new process starts again from zero", cpu_ns(2) < after);
    quit(0);
  }
  int status;
  sys(NR_wait4, pid, &status, 0, 0);
  show("CLOCK_PROCESS_CPUTIME_ID into a bad address", sys(NR_clock_gettime, 2, 8));
  show("CLOCK_THREAD_CPUTIME_ID into a bad address", sys(NR_clock_gettime, 3, 8));
}

// A shared mapping, as a runtime makes for memory it hands to another thread: anonymous, or a file read through the mapping. One that can be written
// of a file stops the layer, so the kernel's answer is recorded only for the refusal that comes first.
static void shared_mappings(void) {
  enum { PROT_READ_ = 1, PROT_RW = 3, MAP_SHARED = 1, MAP_PRIVATE = 2, MAP_SHARED_VALIDATE = 3, MAP_ANONYMOUS = 0x20, MADV_DONTNEED = 4 };
  char *a = (char *)sys(NR_mmap, 0, 8192, PROT_RW, MAP_SHARED | MAP_ANONYMOUS, -1, 0);
  yes("a shared anonymous mapping", (long)a > 0);
  yes("it reads as zeros", a[0] == 0 && a[8191] == 0);
  a[100] = 'x';
  yes("it keeps what is written", a[100] == 'x');
  // The memory of a shared anonymous mapping is the memory of a file of the kernel: giving the pages back does not empty it.
  show("MADV_DONTNEED over a shared anonymous mapping", sys(NR_madvise, a, 8192, MADV_DONTNEED));
  yes("it still holds what was written", a[100] == 'x');
  show("munmap", sys(NR_munmap, a, 8192));
  int fd = (int)sys(NR_openat, AT_FDCWD, "/file.txt", 0, 0);
  char *f = (char *)sys(NR_mmap, 0, 4096, PROT_READ_, MAP_SHARED, fd, 0);
  yes("a shared mapping of a file for reading", (long)f > 0);
  show_text("the file", f, 8);
  show("a shared mapping that can be written of a file open for reading", sys(NR_mmap, 0, 4096, PROT_RW, MAP_SHARED, fd, 0));
  char *v = (char *)sys(NR_mmap, 0, 4096, PROT_READ_, MAP_SHARED_VALIDATE, fd, 0);
  yes("a shared mapping that is validated", (long)v > 0);
  show("a mapping of neither kind", sys(NR_mmap, 0, 4096, PROT_READ_, 0, fd, 0));
  // A child of a fork has its own copy of a shared mapping that nothing can write.
  long pid = fork();
  if (pid == 0) {
    show_text("the child reads the file through the mapping", f, 3);
    quit(0);
  }
  int status;
  sys(NR_wait4, pid, &status, 0, 0);
  sys(NR_munmap, f, 4096);
  sys(NR_munmap, v, 4096);
}

// io_uring is switched off on the machine that recorded this (the oracle sets kernel.io_uring_disabled to 2): the layer has none, and answers as that does.
static void io_uring(void) {
  u32 params[30] = { 0 };
  show("io_uring_setup", sys(NR_io_uring_setup, 4, params));
  show("io_uring_setup of no entries", sys(NR_io_uring_setup, 0, params));
  show("io_uring_setup with parameters at a bad address", sys(NR_io_uring_setup, 4, 8));
}

// The ids of the process, the resolution of the clocks, and advice about memory.
static void ids_and_resolutions(void) {
  u32 r = 7, e = 7, v = 7;
  show("getresuid", sys(NR_getresuid, &r, &e, &v));
  show("the ids", (long)(r + e + v));
  show("getresgid", sys(NR_getresgid, &r, &e, &v));
  show("the ids", (long)(r + e + v));
  show("getresuid into a bad address", sys(NR_getresuid, 8, &e, &v));
  show("getresuid into a second bad address", sys(NR_getresuid, &r, 8, &v));
  show("getresuid into a third bad address", sys(NR_getresuid, &r, &e, 8));
  u32 groups[4] = { 7, 7, 7, 7 };
  show("getgroups", sys(NR_getgroups, 4, groups));
  show("getgroups of a size that is zero", sys(NR_getgroups, 0, 0));
  show("getgroups of a negative size", sys(NR_getgroups, -1, groups));
  static const int clocks[] = { 0, 1, 2, 3, 4, 5, 6, 7 };
  static const char *const names[] = { "CLOCK_REALTIME", "CLOCK_MONOTONIC", "CLOCK_PROCESS_CPUTIME_ID", "CLOCK_THREAD_CPUTIME_ID", "CLOCK_MONOTONIC_RAW", "CLOCK_REALTIME_COARSE", "CLOCK_MONOTONIC_COARSE", "CLOCK_BOOTTIME" };
  for (int i = 0; i < 8; i++) {
    struct timespec t = { -1, -1 };
    label(names[i]);
    result(sys(NR_clock_getres, clocks[i], &t));
    say(" is ");
    num(t.sec);
    say(" s ");
    num(t.nsec);
    say(" ns");
    end();
  }
  struct timespec t = { 5, 5 };
  show("clock_getres without a buffer", sys(NR_clock_getres, 1, 0));
  show("clock_getres of a clock that does not exist", sys(NR_clock_getres, 100, &t));
  show("clock_getres into a bad address", sys(NR_clock_getres, 1, 8));
}

// madvise: the advice of the values 0 to 23 over a mapped range, the ones that change memory, and the errors. Not 100 (MADV_HWPOISON), which a kernel
// with memory-failure handling obeys, and the page then raises SIGBUS.
static void advice(void) {
  enum { PROT_RW = 3, MAP_PRIVATE = 2, MAP_ANONYMOUS = 0x20, MADV_DONTNEED = 4 };
  char *a = (char *)sys(NR_mmap, 0, 16384, PROT_RW, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
  // The advice that changes what a fork gives the child (10, 11, 18, 19) and DONTNEED_LOCKED (24) are not here: the layer stops at them, by name.
  static const int tried[] = { 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 12, 13, 14, 15, 16, 17, 20, 21, 22, 23 };
  for (unsigned k = 0; k < sizeof tried / sizeof tried[0]; k++) {
    int i = tried[k];
    label("madvise advice ");
    num(i);
    say(" = ");
    result(sys(NR_madvise, a, 8192, i));
    end();
  }
  show("madvise advice -1", sys(NR_madvise, a, 8192, -1));
  a[10] = 'x';
  a[5000] = 'y';
  a[9000] = 'z';
  show("MADV_DONTNEED over the first two pages", sys(NR_madvise, a, 8192, MADV_DONTNEED));
  yes("the first page reads as zeros", a[10] == 0);
  yes("the second page reads as zeros", a[5000] == 0);
  yes("the third page is as it was", a[9000] == 'z');
  show("madvise of an address that is not a page", sys(NR_madvise, a + 1, 4096, 0));
  show("madvise of a length of 0", sys(NR_madvise, a, 0, 0));
  show("madvise of a length of 1", sys(NR_madvise, a, 1, 0));
  show("madvise of a length of 0 with advice that does not exist", sys(NR_madvise, a, 0, -1));
  show("madvise of unmapped memory", sys(NR_madvise, 0x10000, 4096, 0));
  show("madvise of a length that wraps", sys(NR_madvise, a, ~0ul, 0));
  show("MADV_FREE of a mapping", sys(NR_madvise, a, 4096, 8));
  // What a fork gives the child: the second page is left out, the third is wiped, the others are copied.
  a[0] = 'p';
  a[4096] = 'q';
  a[8192] = 'r';
  sys(NR_madvise, a + 4096, 4096, 10);
  sys(NR_madvise, a + 8192, 4096, 18);
  long pid = fork();
  if (pid == 0) {
    yes("the child has the first page", a[0] == 'p');
    show("the child has not the second page", sys(NR_madvise, a + 4096, 4096, 0));
    yes("the third page is zero in the child", a[8192] == 0);
    quit(0);
  }
  int status;
  sys(NR_wait4, pid, &status, 0, 0);
  yes("the parent keeps its pages", a[4096] == 'q' && a[8192] == 'r');
  show("MADV_DOFORK", sys(NR_madvise, a + 4096, 4096, 11));
  show("MADV_KEEPONFORK", sys(NR_madvise, a + 8192, 4096, 19));
  pid = fork();
  if (pid == 0) {
    yes("the second and third pages are in the child now", a[4096] == 'q' && a[8192] == 'r');
    quit(0);
  }
  sys(NR_wait4, pid, &status, 0, 0);
}

// Vectored reads and writes at an offset: what a database makes of a page write.
struct iovec { const void *base; u64 len; };
static void vectors_at_offset(void) {
  int fd = (int)sys(NR_openat, AT_FDCWD, "/work/vecs", O_CREAT | O_RDWR, 0644);
  struct iovec w[3] = { { "ab", 2 }, { "", 0 }, { "cde", 3 } };
  show("pwritev at 4", sys(NR_pwritev, fd, w, 3, 4));
  show("the position did not move", sys(NR_lseek, fd, 0, 1));
  char all[16];
  long n = sys(NR_pread64, fd, all, 16, 0);
  show("the size", n);
  show_text("the file", all, n);
  char a[2], b[8];
  struct iovec r[2] = { { a, 2 }, { b, 8 } };
  show("preadv at 5", sys(NR_preadv, fd, r, 2, 5));
  show_text("part 1", a, 2);
  show("preadv past the end", sys(NR_preadv, fd, r, 2, 100));
  show("pwritev2 at the position", sys(NR_pwritev2, fd, w, 3, -1, 0, 0));
  show("the position moved", sys(NR_lseek, fd, 0, 1));
  show("pwritev2 at 0", sys(NR_pwritev2, fd, w, 1, 0, 0, 0));
  show("the position stayed", sys(NR_lseek, fd, 0, 1));
  sys(NR_lseek, fd, 0, 0);
  show("preadv2 at the position", sys(NR_preadv2, fd, r, 2, -1, 0, 0));
  show("the position moved", sys(NR_lseek, fd, 0, 1));
  show("preadv2 at 1", sys(NR_preadv2, fd, r, 2, 1, 0, 0));
  show_text("part 1", a, 2);
  show("pwritev2 with RWF_NOAPPEND", sys(NR_pwritev2, fd, w, 1, 0, 0, 0x20));
  show("pwritev at a negative offset", sys(NR_pwritev, fd, w, 3, -2));
  show("pwritev2 at an offset below -1", sys(NR_pwritev2, fd, w, 3, -2, 0, 0));
  show("pwritev with too many parts", sys(NR_pwritev, fd, w, 2000, 0));
  show("pwritev of a bad vector", sys(NR_pwritev, fd, 8, 1, 0));
  show("pwritev of a closed descriptor", sys(NR_pwritev, 99, w, 3, 0));
  show("pwritev of a descriptor open for reading", sys(NR_pwritev, (int)sys(NR_openat, AT_FDCWD, "/file.txt", 0, 0), w, 3, 0));
  int p[2];
  sys(NR_pipe2, p, 0);
  show("pwritev to a pipe", sys(NR_pwritev, p[1], w, 3, 0));
  show("pwritev2 to a pipe without an offset", sys(NR_pwritev2, p[1], w, 3, -1, 0, 0));
  show("preadv from a pipe", sys(NR_preadv, p[0], r, 2, 0));
  sys(NR_close, fd);
}

// fsync and fdatasync: a file is flushed, what has no data to flush is refused.
static void syncs(void) {
  int fd = (int)sys(NR_openat, AT_FDCWD, "/work/synced", O_CREAT | O_RDWR, 0644);
  sys(NR_write, fd, "data", 4);
  show("fsync of a file", sys(NR_fsync, fd));
  show("fdatasync of a file", sys(NR_fdatasync, fd));
  int ro = (int)sys(NR_openat, AT_FDCWD, "/file.txt", 0, 0);
  show("fsync of a file open for reading", sys(NR_fsync, ro));
  int dir = (int)sys(NR_openat, AT_FDCWD, "/dir", O_DIRECTORY, 0);
  show("fsync of a directory", sys(NR_fsync, dir));
  show("fsync of a closed descriptor", sys(NR_fsync, 99));
  show("fdatasync of a closed descriptor", sys(NR_fdatasync, 99));
  int p[2];
  sys(NR_pipe2, p, 0);
  show("fsync of a pipe", sys(NR_fsync, p[0]));
  show("fdatasync of a pipe", sys(NR_fdatasync, p[1]));
  int ev = (int)sys(NR_eventfd2, 0, 0);
  show("fsync of an eventfd", sys(NR_fsync, ev));
  int path = (int)sys(NR_openat, AT_FDCWD, "/file.txt", 010000000, 0);
  show("fsync of a descriptor that names a path", sys(NR_fsync, path));
}

// The counter of the processor, which a program reads for the time: mrs of CNTFRQ_EL0 and CNTVCT_EL0. Linux lets a program read the virtual counter and
// not the physical one, which raises SIGILL.
static u64 counter(void) {
  u64 v;
  __asm__ volatile("mrs %0, cntvct_el0" : "=r"(v));
  return v;
}
static void counters(void) {
  u64 frequency;
  __asm__ volatile("mrs %0, cntfrq_el0" : "=r"(frequency));
  yes("the counter has a frequency", frequency >= 1000000);
  u64 a = counter();
  sleep_ms(20);
  u64 b = counter();
  yes("the virtual counter advances", b > a);
  yes("it advanced by at least the 20 ms of the sleep", (b - a) >= frequency / 1000 * 20);
  yes("and by less than 2 seconds", (b - a) < frequency * 2);
}

// The scheduling parameters of a process: the ordinary policy and the priority 0.
static void scheduling(void) {
  int priority = 7;
  show("sched_getparam of this process", sys(NR_sched_getparam, 0, &priority));
  show("the priority", priority);
  priority = 7;
  show("sched_getparam by the process number", sys(NR_sched_getparam, sys(NR_getpid), &priority));
  show("the priority", priority);
  show("sched_getparam without a buffer", sys(NR_sched_getparam, 0, 0));
  show("sched_getparam into a bad address", sys(NR_sched_getparam, 0, 8));
  show("sched_getparam of a negative process", sys(NR_sched_getparam, -1, &priority));
  show("sched_getscheduler of this process", sys(NR_sched_getscheduler, 0));
  show("sched_getscheduler by the process number", sys(NR_sched_getscheduler, sys(NR_getpid)));
  show("sched_getscheduler of a negative process", sys(NR_sched_getscheduler, -1));
  show("sched_get_priority_max of SCHED_OTHER", sys(NR_sched_get_priority_max, 0));
  show("sched_get_priority_min of SCHED_OTHER", sys(NR_sched_get_priority_min, 0));
  show("sched_get_priority_max of SCHED_FIFO", sys(NR_sched_get_priority_max, 1));
  show("sched_get_priority_min of SCHED_FIFO", sys(NR_sched_get_priority_min, 1));
  show("sched_get_priority_max of SCHED_RR", sys(NR_sched_get_priority_max, 2));
  show("sched_get_priority_max of SCHED_BATCH", sys(NR_sched_get_priority_max, 3));
  show("sched_get_priority_max of SCHED_IDLE", sys(NR_sched_get_priority_max, 5));
  show("sched_get_priority_max of SCHED_DEADLINE", sys(NR_sched_get_priority_max, 6));
  show("sched_get_priority_max of a policy that does not exist", sys(NR_sched_get_priority_max, 7));
  show("sched_get_priority_min of a negative policy", sys(NR_sched_get_priority_min, -1));
}

int main(int argc, char **argv, char **envp) {
  ioctls();
  name_of_process();
  huge_pages();
  names_of_memory();
  capability_sets();
  cpu_clocks();
  shared_mappings();
  io_uring();
  ids_and_resolutions();
  advice();
  vectors_at_offset();
  syncs();
  counters();
  scheduling();
  return 0;
}
