// The runtime of the system-call test programs: no C library, so that every system call a program makes is one the program names.
// A program prints one line per observation, "label = value". A failed call prints the name of its errno. Nothing that varies between two kernels
// or two runs is printed: addresses, process ids and times appear only as relations ("yes" or "no").
#ifndef ARMUSER_E2E_LINUX_SYS_H
#define ARMUSER_E2E_LINUX_SYS_H

typedef unsigned long u64;
typedef unsigned int u32;
typedef unsigned short u16;
typedef unsigned char u8;

// The system-call numbers of AArch64 Linux (include/uapi/asm-generic/unistd.h values).
enum {
  NR_preadv = 69, NR_pwritev = 70, NR_preadv2 = 286, NR_pwritev2 = 287, NR_io_uring_setup = 425, NR_fsync = 82, NR_fdatasync = 83, NR_socketpair = 199, NR_shutdown = 210, NR_sched_getparam = 121, NR_sched_getscheduler = 120, NR_sched_setscheduler = 119, NR_sched_get_priority_max = 125, NR_sched_get_priority_min = 126, NR_setsockopt = 208, NR_getsockopt = 209, NR_getsockname = 204, NR_getpeername = 205, NR_sendto = 206, NR_recvfrom = 207, NR_sendmsg = 211, NR_recvmsg = 212, NR_flock = 32, NR_getresuid = 148, NR_getresgid = 150, NR_getgroups = 158, NR_clock_getres = 114, NR_madvise = 233, NR_getrusage = 165, NR_getrlimit = 163, NR_sync = 81, NR_syncfs = 267, NR_close_range = 436, NR_prlimit64 = 261, NR_times = 153, NR_eventfd2 = 19, NR_epoll_create1 = 20, NR_epoll_ctl = 21, NR_epoll_pwait = 22, NR_pselect6 = 72, NR_getitimer = 102, NR_setitimer = 103, NR_capget = 90, NR_capset = 91, NR_setxattr = 5, NR_getxattr = 8, NR_lgetxattr = 9, NR_fgetxattr = 10, NR_listxattr = 11, NR_llistxattr = 12, NR_flistxattr = 13, NR_getcwd = 17, NR_dup = 23, NR_dup3 = 24, NR_fcntl = 25, NR_ioctl = 29, NR_mkdirat = 34, NR_unlinkat = 35, NR_renameat = 38, NR_faccessat = 48,
  NR_statfs = 43, NR_fstatfs = 44, NR_chdir = 49, NR_fchdir = 50, NR_openat = 56, NR_close = 57, NR_pipe2 = 59, NR_getdents64 = 61, NR_lseek = 62, NR_read = 63, NR_write = 64, NR_readv = 65,
  NR_writev = 66, NR_pread64 = 67, NR_pwrite64 = 68, NR_sendfile = 71, NR_ppoll = 73, NR_readlinkat = 78, NR_newfstatat = 79, NR_fstat = 80, NR_utimensat = 88,
  NR_exit = 93, NR_exit_group = 94, NR_waitid = 95, NR_set_tid_address = 96, NR_futex = 98, NR_nanosleep = 101, NR_clock_gettime = 113, NR_clock_nanosleep = 115, NR_kill = 129, NR_rt_sigaction = 134,
  NR_rt_sigprocmask = 135, NR_rt_sigpending = 136, NR_rt_sigreturn = 139, NR_uname = 160, NR_umask = 166, NR_getpid = 172, NR_getppid = 173, NR_gettimeofday = 169, NR_setpgid = 154, NR_getpgid = 155, NR_getsid = 156, NR_setsid = 157, NR_prctl = 167, NR_getuid = 174, NR_geteuid = 175,
  NR_getgid = 176, NR_getegid = 177, NR_gettid = 178, NR_brk = 214, NR_munmap = 215, NR_mremap = 216, NR_clone = 220, NR_execve = 221, NR_mmap = 222, NR_fadvise64 = 223, NR_mprotect = 226,
  NR_socket = 198, NR_connect = 203, NR_mincore = 232, NR_wait4 = 260, NR_renameat2 = 276, NR_copy_file_range = 285, NR_clone3 = 435, NR_faccessat2 = 439, NR_getrandom = 278, NR_statx = 291,
};
enum {
  O_WRONLY = 1, O_RDWR = 2, O_CREAT = 0100, O_EXCL = 0200, O_TRUNC = 01000, O_APPEND = 02000, O_NONBLOCK = 04000, O_DIRECTORY = 040000,
  O_NOFOLLOW = 0100000, O_CLOEXEC = 02000000,
  AT_FDCWD = -100, AT_SYMLINK_NOFOLLOW = 0x100, AT_REMOVEDIR = 0x200, AT_EMPTY_PATH = 0x1000,
  F_DUPFD = 0, F_GETFD = 1, F_SETFD = 2, F_GETFL = 3, F_SETFL = 4, F_DUPFD_CLOEXEC = 1030,
  SIGKILL = 9, SIGUSR1 = 10, SIGUSR2 = 12, SIGPIPE = 13, SIGTERM = 15, SIGCHLD = 17, SIGSTOP = 19,
  SA_SIGINFO = 4, SA_RESTORER = 0x04000000, SA_RESTART = 0x10000000, SA_NODEFER = 0x40000000,
  WNOHANG = 1, WEXITED = 4,
};

static inline long sys6(long n, long a, long b, long c, long d, long e, long f) {
  register u64 x8 __asm__("x8") = (u64)n;
  register u64 x0 __asm__("x0") = (u64)a;
  register u64 x1 __asm__("x1") = (u64)b;
  register u64 x2 __asm__("x2") = (u64)c;
  register u64 x3 __asm__("x3") = (u64)d;
  register u64 x4 __asm__("x4") = (u64)e;
  register u64 x5 __asm__("x5") = (u64)f;
  __asm__ volatile("svc #0" : "+r"(x0) : "r"(x8), "r"(x1), "r"(x2), "r"(x3), "r"(x4), "r"(x5) : "memory");
  return (long)x0;
}
// sys(number, arguments...): the arguments left out are 0.
#define sys(...) sys_pad(__VA_ARGS__, 0, 0, 0, 0, 0, 0)
#define sys_pad(n, a, b, c, d, e, f, ...) sys6((long)(n), (long)(a), (long)(b), (long)(c), (long)(d), (long)(e), (long)(f))

// The compiler may call these for a copy or a fill it writes itself.
__attribute__((used, no_builtin)) void *memset(void *d, int c, u64 n) {
  for (u64 i = 0; i < n; i++) ((volatile u8 *)d)[i] = (u8)c;
  return d;
}
__attribute__((used, no_builtin)) void *memcpy(void *d, const void *s, u64 n) {
  for (u64 i = 0; i < n; i++) ((volatile u8 *)d)[i] = ((const u8 *)s)[i];
  return d;
}
static u64 len(const char *s) {
  u64 n = 0;
  while (s[n]) n++;
  return n;
}
static int same(const char *a, const char *b) {
  u64 i = 0;
  while (a[i] && a[i] == b[i]) i++;
  return a[i] == b[i];
}

// One line of output is one write, so that the lines of two processes do not mix.
static char line[1024];
static u64 line_n;
static void bytes(const char *s, u64 n) {
  for (u64 i = 0; i < n && line_n < sizeof line - 1; i++) line[line_n++] = s[i];
}
static void say(const char *s) { bytes(s, len(s)); }
static void end(void) {
  line[line_n++] = '\n';
  sys(NR_write, 1, line, line_n);
  line_n = 0;
}
static void digits(u64 v, u64 base) {
  char t[32];
  int n = 0;
  do {
    t[n++] = "0123456789abcdef"[v % base];
    v /= base;
  } while (v);
  while (n) bytes(&t[--n], 1);
}
static void num(long v) {
  if (v < 0) {
    say("-");
    digits(-(u64)v, 10);
  } else {
    digits((u64)v, 10);
  }
}
static void hex(u64 v) {
  say("0x");
  digits(v, 16);
}
static void oct(u64 v) {
  say("0");
  digits(v, 8);
}
// Text as the kernel returned it: a byte that is not printable shows as \xx.
static void text(const char *s, u64 n) {
  for (u64 i = 0; i < n; i++) {
    u8 c = (u8)s[i];
    if (c >= 32 && c < 127 && c != '\\') {
      bytes(&s[i], 1);
    } else {
      say("\\");
      bytes(&"0123456789abcdef"[c >> 4], 1);
      bytes(&"0123456789abcdef"[c & 15], 1);
    }
  }
}
static const char *const errno_names[] = {
  [1] = "EPERM", [2] = "ENOENT", [3] = "ESRCH", [4] = "EINTR", [5] = "EIO", [6] = "ENXIO", [7] = "E2BIG", [8] = "ENOEXEC", [9] = "EBADF", [10] = "ECHILD",
  [11] = "EAGAIN", [12] = "ENOMEM", [13] = "EACCES", [14] = "EFAULT", [16] = "EBUSY", [17] = "EEXIST", [18] = "EXDEV", [19] = "ENODEV", [20] = "ENOTDIR",
  [21] = "EISDIR", [22] = "EINVAL", [23] = "ENFILE", [24] = "EMFILE", [25] = "ENOTTY", [26] = "ETXTBSY", [27] = "EFBIG", [28] = "ENOSPC", [29] = "ESPIPE",
  [30] = "EROFS", [31] = "EMLINK", [32] = "EPIPE", [33] = "EDOM", [34] = "ERANGE", [36] = "ENAMETOOLONG", [38] = "ENOSYS", [39] = "ENOTEMPTY", [40] = "ELOOP",
  [61] = "ENODATA", [75] = "EOVERFLOW", [88] = "ENOTSOCK", [93] = "EPROTONOSUPPORT", [95] = "EOPNOTSUPP", [97] = "EAFNOSUPPORT", [107] = "ENOTCONN", [110] = "ETIMEDOUT", [111] = "ECONNREFUSED",
};
// A result of a system call: a number, or the name of the errno.
static void result(long r) {
  u64 e = -(u64)r;
  if (r < 0 && e < sizeof errno_names / sizeof errno_names[0] && errno_names[e]) {
    say(errno_names[e]);
  } else {
    num(r);
  }
}
static void label(const char *what) {
  say(what);
  say(" = ");
}
static long show(const char *what, long r) {
  label(what);
  result(r);
  end();
  return r;
}
static void yes(const char *what, int v) {
  label(what);
  say(v ? "yes" : "no");
  end();
}
static void show_hex(const char *what, u64 v) {
  label(what);
  hex(v);
  end();
}
static void show_oct(const char *what, u64 v) {
  label(what);
  oct(v);
  end();
}
static void show_text(const char *what, const char *s, long n) {
  label(what);
  if (n < 0) result(n); else text(s, (u64)n);
  end();
}

// struct stat of AArch64 Linux.
struct stat {
  u64 dev, ino;
  u32 mode, nlink, uid, gid;
  u64 rdev, pad1;
  long size;
  int blksize, pad2;
  long blocks, atime, atime_ns, mtime, mtime_ns, ctime, ctime_ns;
  u32 unused[2];
};
struct timespec {
  long sec, nsec;
};
// The sigaction of the kernel, and the function a handler returns through.
struct ksigaction {
  void *handler;
  u64 flags;
  void (*restorer)(void);
  u64 mask;
};
void restorer(void);
__asm__(".text\n.global restorer\nrestorer:\n  mov x8, #139\n  svc #0\n");
static long sigaction(int sig, void *handler, u64 flags, u64 mask) {
  struct ksigaction a = { handler, flags | SA_RESTORER, restorer, mask };
  return sys(NR_rt_sigaction, sig, &a, 0, 8);
}
static u64 bit(int sig) { return 1ul << (sig - 1); }

static long fork(void) { return sys(NR_clone, SIGCHLD, 0, 0, 0, 0); }
static void quit(int status) {
  for (;;) sys(NR_exit_group, status);
}
static void sleep_ms(long ms) {
  struct timespec t = { ms / 1000, ms % 1000 * 1000000 };
  sys(NR_nanosleep, &t, 0);
}
// Returns once the process pid sleeps in a call, as its /proc/PID/stat tells; ends the program with 99 when that process has ended.
static void wait_blocked(long pid) {
  char path[32] = "/proc/", digits[20], stat[128];
  u64 n = 6, d = 0;
  for (long v = pid; v; v /= 10) digits[d++] = (char)('0' + v % 10);
  while (d) path[n++] = digits[--d];
  memcpy(path + n, "/stat", 6);
  for (;;) {
    long fd = sys(NR_openat, AT_FDCWD, path, 0, 0);
    if (fd < 0) quit(99);
    long got = sys(NR_read, fd, stat, sizeof stat);
    sys(NR_close, fd);
    for (long i = got - 3; i > 0; i--)
      if (stat[i] == ')') {
        if (stat[i + 2] == 'S') return;
        // A process that ended never sleeps again.
        if (stat[i + 2] == 'Z' || stat[i + 2] == 'X') quit(99);
        break;
      }
    sleep_ms(1);
  }
}
// A child that sends sig to the calling process every 10 ms until stop_signals ends it. A call that a handler is to interrupt is interrupted
// whether the first signal comes before the call or during it; a single signal that came before the call would leave the call waiting for ever,
// so a test with one does not print the same on a machine that is slow for a moment.
static long send_signals(int sig) {
  long to = sys(NR_getpid), pid = fork();
  if (pid == 0) {
    for (;;) {
      sleep_ms(10);
      sys(NR_kill, to, sig);
    }
  }
  return pid;
}
static void stop_signals(long pid) {
  sys(NR_kill, pid, SIGKILL);
  while (sys(NR_wait4, pid, 0, 0, 0) == -4) {}   // a last signal may interrupt the wait
}

// A thread as pthread_create makes it: the memory, the files, the handlers and the signal shares are the creator's, and the tid word at ctid is cleared and
// woken at the exit, which is what a join waits for. start_thread(stack_top, ctid, fn, arg) returns the new tid; the new thread runs fn(arg) and exits.
enum { FUTEX_WAIT = 0, FUTEX_WAKE = 1 };
long start_thread(void *stack, u32 *ctid, void (*fn)(void *), void *arg);
__asm__(".text\n.global start_thread\nstart_thread:\n  mov x4, x1\n  mov x5, x2\n  mov x6, x3\n  mov x1, x0\n  mov x2, #0\n  mov x3, #0\n"
        "  movz x0, #0x0f00\n  movk x0, #0x25, lsl #16\n  mov x8, #220\n  svc #0\n  cbz x0, 1f\n  ret\n"
        "1:\n  mov x29, #0\n  mov x0, x6\n  blr x5\n  mov x0, #0\n  mov x8, #93\n  svc #0\n");
// Waits for the thread whose ctid word is *ctid to exit.
static void join_thread(volatile u32 *ctid) {
  while (*ctid) sys(NR_futex, ctid, FUTEX_WAIT, *ctid, 0);
}

int main(int argc, char **argv, char **envp);
__attribute__((used)) void start_c(long *sp) {
  int argc = (int)sp[0];
  char **argv = (char **)(sp + 1);
  quit(main(argc, argv, argv + argc + 1));
}
// The kernel enters _start with sp at argc, which is 16-byte aligned; bl leaves the return address in x30, so the frame chain ends at 0 in x29.
__asm__(".text\n.global _start\n_start:\n  mov x29, #0\n  mov x0, sp\n  bl start_c\n");
#endif
