#include "sys.h"

enum { NR_epoll_pwait2 = 441, EPOLL_CTL_ADD = 1, EPOLLIN = 1 };
struct event { u32 events, pad; u64 data; };

int main(int argc, char **argv, char **envp) {
  long ep = sys(NR_epoll_create1, 0), fd = sys(NR_eventfd2, 0, O_NONBLOCK);
  struct event watch = { EPOLLIN, 0, 42 }, out = { 0 };
  struct timespec zero = { 0 }, small = { 0, 500000 }, bad = { 0, 1000000000 };
  u64 mask = bit(SIGUSR1), one = 1, after = 0;
  if (sys(NR_epoll_ctl, ep, EPOLL_CTL_ADD, fd, &watch)) return 1;
  show("poll", sys(NR_epoll_pwait2, ep, &out, 1, &zero));
  show("timeout", sys(NR_epoll_pwait2, ep, &out, 1, &small, &mask, 8));
  yes("timeout unchanged", small.sec == 0 && small.nsec == 500000);
  sys(NR_rt_sigprocmask, 0, 0, &after, 8);
  yes("mask restored", !(after & mask));
  show("bad size", sys(NR_epoll_pwait2, ep, &out, 1, &zero, &mask, 4));
  show("bad timeout", sys(NR_epoll_pwait2, -1, &out, 1, &bad));
  show("bad pointer", sys(NR_epoll_pwait2, ep, &out, 1, 1));
  show("too many", sys(NR_epoll_pwait2, ep, &out, 0x7fffffff, &zero));
  show("bad fd", sys(NR_epoll_pwait2, -1, &out, 1, &zero));
  sys(NR_write, fd, &one, 8);
  show("ready", sys(NR_epoll_pwait2, ep, &out, 1, 0, &mask, 8));
  show("events", out.events);
  show("data", out.data);
  return 0;
}
