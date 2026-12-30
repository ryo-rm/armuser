#include "sys.h"

enum { F_SETPIPE_SZ = 1031, F_GETPIPE_SZ = 1032 };
static char page[4096];

static void poll_one(int fd) {
  struct { int fd; u16 events, revents; } p = { fd, 0x145, 0 };
  struct timespec zero = { 0 };
  show("poll", sys(NR_ppoll, &p, 1, &zero));
  show("events", p.revents);
}

int main(int argc, char **argv, char **envp) {
  long base = sys(NR_mmap, 0, 8192, 3, 0x22, -1, 0);
  if (base < 0 || sys(NR_munmap, base + 4096, 4096)) return 1;
  long edge = base + 4092;
  int e = sys(NR_eventfd2, 1, O_NONBLOCK);
  u64 v;
  poll_one(e);
  show("zero event", sys(NR_read, e, &v, 0));
  show("fault event", sys(NR_read, e, edge, 8));
  show("after fault", sys(NR_read, e, &v, 8));
  show("empty event", sys(NR_read, e, edge, 8));
  int p[2];
  show("bad flags", sys(NR_pipe2, p, 0153255));
  if (sys(NR_pipe2, p, O_NONBLOCK)) return 2;
  show("map writer", sys(NR_mmap, 0, 4096, 1, 2, p[1], 0));
  show("oversize", sys(NR_fcntl, p[0], F_SETPIPE_SZ, 0x7fffffffffffffff));
  long cap = sys(NR_fcntl, p[0], F_GETPIPE_SZ);
  show("capacity", cap);
  show("fault write", sys(NR_write, p[1], edge, 8));
  show("after write", sys(NR_read, p[0], page, 8));
  long vec[] = { base, 3, base + 4096, 4, base, 3 };
  show("fault writev", sys(NR_writev, p[1], vec, 3));
  show("empty pipe fault", sys(NR_read, p[0], base + 4096, 16));
  show("after writev", sys(NR_read, p[0], page, 16));
  sys(NR_write, p[1], page, 8);
  poll_one(p[0]);
  poll_one(p[1]);
  show("fault read", sys(NR_read, p[0], edge, 8));
  show("after read", sys(NR_read, p[0], page, 8));
  int writes = 0;
  while (sys(NR_write, p[1], page, 100) == 100) ++writes;
  show("hundred byte writes", writes);
  while (sys(NR_read, p[0], page, 4096) > 0) {}
  for (long i = 0; i < cap; i += 4096)
    if (sys(NR_write, p[1], page, 4096) != 4096) return 3;
  show("one byte", sys(NR_read, p[0], page, 1));
  show("full", sys(NR_write, p[1], page, 1));
  poll_one(p[1]);
  show("drain page", sys(NR_read, p[0], page, 4095));
  show("room", sys(NR_write, p[1], page, 1));
  show("merge", sys(NR_write, p[1], page, 1));
  poll_one(p[1]);
  u64 mask = bit(SIGPIPE), pending = 0;
  sys(NR_rt_sigprocmask, 0, &mask, 0, 8);
  sys(NR_close, p[0]);
  show("broken", sys(NR_write, p[1], base + 4096, 8));
  sys(NR_rt_sigpending, &pending, 8);
  yes("SIGPIPE", pending & mask);
  return 0;
}
