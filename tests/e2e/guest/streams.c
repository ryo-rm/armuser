#include "../linux/sys.h"

enum { NR_splice = 76 };
static char data[65536];
static char large[2 << 20];
static void sleeper(void *unused) {
  sleep_ms(10);
  quit(0);
}

static int readiness(int closed) {
  struct timespec zero = {0, 0};
  struct { int fd; u16 events, result; } p = {1, 4, 0};
  int mask = closed ? 8 | 16 : 0;
  if (sys(NR_ppoll, &p, 1, &zero) != closed || p.result != mask) return 1;
  struct { u32 events, pad; u64 data; } ev = {4, 0, 1};
  long ep = sys(NR_epoll_create1);
  if (sys(NR_epoll_ctl, ep, 1, 1, &ev)) return 2;
  if (sys(NR_epoll_pwait, ep, &ev, 1, 0) != closed || (closed && ev.events != (u32)mask)) return 3;
  u64 writers = 2;
  if (sys(NR_pselect6, 2, 0, &writers, 0, &zero) != closed) return 4;
  return 0;
}

int main(int argc, char **argv, char **envp) {
  const char *mode = argv[1];
  if (same(mode, "writev")) {
    struct { char *base; u64 size; } parts[] = {{data, 1}, {large, sizeof large}};
    long n = sys(NR_writev, 1, parts, 2);
    sys(NR_write, 2, &n, sizeof n);
    return n <= 1 || n >= (long)sizeof large + 1;
  }
  if (same(mode, "sleep")) sys(NR_fcntl, 1, F_SETFL, O_NONBLOCK);
  if (same(mode, "range")) {
    long fd = sys(NR_openat, AT_FDCWD, "/data", 0);
    long at = 1;
    long n = sys(NR_copy_file_range, fd, &at, 1, 0, 131073);
    return n != 131073 || at != 131074 || sys(NR_lseek, fd, 0, 1) != 0;
  }
  if (argc == 2) {
    if (sys(NR_write, 1, data, sizeof data) != sizeof data) return 5;
    if (same(mode, "poll")) return readiness(0);
    if (same(mode, "drain")) {
      struct { int fd; u16 events, result; } p = {1, 4, 0};
      return sys(NR_ppoll, &p, 1, 0) != 1 || p.result != 4;
    }
    if (same(mode, "sleep")) {
      if (sys(NR_write, 1, data, 1) != -11) return 6;
      sleep_ms(10);
      return 0;
    }
    if (same(mode, "thread")) {
      static u64 stack[2048];
      static u32 tid;
      if (start_thread(stack + 2048, &tid, sleeper, 0) < 0) return 7;
      sys(NR_write, 1, data, 1);
      return 8;
    }
  } else {
    if (same(mode, "poll")) return readiness(1);
    if (same(argv[2], "ignore")) sigaction(SIGPIPE, (void *)1, 0, 0);
    if (same(argv[2], "block")) {
      u64 mask = bit(SIGPIPE);
      sys(NR_rt_sigprocmask, 0, &mask, 0, 8);
    }
  }
  long n;
  if (same(mode, "splice")) {
    int pipe[2];
    if (sys(NR_pipe2, pipe, 0) || sys(NR_write, pipe[1], "end", 3) != 3) return 9;
    n = sys(NR_splice, pipe[0], 0, 1, 0, 3, 0);
  } else {
    long fd = sys(NR_openat, AT_FDCWD, "/data", 0);
    n = same(mode, "sendfile") ? sys(NR_sendfile, 1, fd, 0, 3) : sys(NR_copy_file_range, fd, 0, 1, 0, 3, 0);
  }
  if (argc == 2) return n == 3 ? 0 : (int)-n;
  if (n != -32) return 10;
  u64 pending = 0;
  sys(NR_rt_sigpending, &pending, 8);
  return pending != (same(argv[2], "block") ? bit(SIGPIPE) : 0);
}
