#include "sys.h"

enum { NR_personality = 92, NR_unshare = 97, NR_setns = 268, NR_sched_setattr = 274 };

static char stack[16384] __attribute__((aligned(16)));
static u32 tid;
static u64 head[3];

static void sibling(void *arg) {
  u64 address = 0, size = 0;
  show("robust list", sys(100, (long)arg, &address, &size));
  yes("parent head", address == (u64)head && size == sizeof head);
  show("unshare thread", sys(NR_unshare, 0x10000));
}

static void send_ignored(void *arg) {
  sleep_ms(10);
  sys(131, sys(NR_getpid), (long)arg, SIGUSR1);
}

int main(int argc, char **argv, char **envp) {
  show("unshare", sys(NR_unshare, 0));
  for (unsigned bit = 1; bit <= 0x80000; bit <<= 1) {
    if (bit != 0x80 && bit != 0x20000) show("single flag", sys(NR_unshare, bit));
  }
  show("combined flags", sys(NR_unshare, 0x50f00));
  u64 addr, size;
  int child = fork();
  if (!child) quit(0);
  int ids[] = { -1, 0, sys(NR_gettid), child, 2147483647 };
  for (int i = 0; i < 5; i++) {
    show("list", sys(100, ids[i], &addr, &size));
    show("bad pointers", sys(100, ids[i], 0, 0));
  }
  sys(NR_wait4, child);
  show("reaped", sys(100, child, &addr, &size));
  show("regular file", sys(NR_setns, 1, 0));
  u64 args[11] = { 1UL << 63 };
  long pid = sys(NR_clone3, args, sizeof args);
  if (!pid) quit(1);
  show("unknown flag", pid);
  long old = sys(NR_personality, 0xffffffff);
  show("bsd", sys(NR_personality, 6));
  show("short inodes", sys(NR_personality, 0x1000000));
  show("whole seconds", sys(NR_personality, 0x2000000));
  show("combined", sys(NR_personality, 0x3000006));
  show("hpux", sys(NR_personality, 16));
  show("restore", sys(NR_personality, old));
  u32 attr[14] = { sizeof attr, 6 };
  show("empty deadline", sys(NR_sched_setattr, 0, attr, 0));
  int clocks[] = { -1, 1, 8, 9, 11, 2147483647, 3, 4, 5, 6 };
  for (int i = 0; i < 10; i++) show("bad request", sys(NR_clock_nanosleep, clocks[i], 0, 0, 0));
  if (sys(99, head, sizeof head)) return 2;
  tid = 1;
  if (start_thread(stack + sizeof stack, &tid, sibling, (void *)sys(NR_gettid)) < 0) return 3;
  join_thread(&tid);
  u64 mask = bit(SIGUSR1);
  sigaction(SIGUSR1, (void *)1, 0, 0);
  tid = 1;
  if (start_thread(stack + sizeof stack, &tid, send_ignored, (void *)sys(NR_gettid)) < 0) return 4;
  struct timespec timeout = { 0, 50000000 };
  show("ignored", sys(137, &mask, 0, &timeout, 8));
  join_thread(&tid);
  sys(NR_rt_sigprocmask, 0, &mask, 0, 8);
  int info[32] = { SIGUSR1, 17, -1, 0, 123, 456, 789 };
  show("queue", sys(138, sys(NR_getpid), SIGUSR1, info));
  int got[32] = { 0 };
  show("wait", sys(137, &mask, got, &timeout, 8));
  show("errno", got[1]);
  show("value", got[6]);
  int ep = sys(NR_epoll_create1, 0), fd = sys(NR_eventfd2, 0, 0);
  u64 event[2] = { 0x10100000, 1 };
  show("exclusive bits", sys(NR_epoll_ctl, ep, 1, fd, event));
  return 0;
}
