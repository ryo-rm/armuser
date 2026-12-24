// wait4 and waitid with a resource usage and the options of job control and of clone children, and what a call about another process answers.
#include "sys.h"

enum { NR_sched_getaffinity = 123, NR_ioprio_set = 30, NR_ioprio_get = 31,
  NR_sched_getattr = 275, NR_pidfd_open = 434 };

static long child(int status) {
  long pid = fork();
  if (pid == 0) quit(status);
  return pid;
}

static void usage(const char *what, const u64 *u) {
  label(what);
  say(u[0] != 0x5555555555555555 && u[17] != 0x5555555555555555 ? "filled" : "untouched");
  end();
}

static void waiting(void) {
  static u64 u[18], info[16];
  static int status;
  for (int i = 0; i < 18; i++) u[i] = 0x5555555555555555;
  long pid = child(3);
  show("wait4 with a usage is the child", sys(NR_wait4, pid, &status, 0, u) == pid);
  show("status", status);
  usage("usage", u);
  show("faults and other counters that are not kept are not negative", (long)u[17] >= 0);
  pid = child(4);
  show("wait4 __WALL", sys(NR_wait4, -1, &status, 0x40000000, 0) == pid);
  pid = child(5);
  show("wait4 __WCLONE of an ordinary child", sys(NR_wait4, -1, &status, 0x80000000, 0));
  show("wait4 WCONTINUED and WUNTRACED", sys(NR_wait4, pid, &status, 8 | 2, 0) == pid);
  show("wait4 of a process group that has no child", sys(NR_wait4, -12345, &status, 0, 0));
  for (int i = 0; i < 18; i++) u[i] = 0x5555555555555555;
  pid = child(6);
  show("waitid with a usage", sys(NR_waitid, 1, pid, info, WEXITED, u));
  usage("usage", u);
  pid = child(7);
  long pidfd = sys(NR_pidfd_open, pid, 0);
  show("waitid P_PIDFD", sys(NR_waitid, 3, pidfd, info, WEXITED, 0));
  show("status", ((u32 *)info)[6]);
  show("waitid P_PIDFD of a bad descriptor", sys(NR_waitid, 3, 99, info, WEXITED, 0));
  show("waitid P_PIDFD of a file", sys(NR_waitid, 3, 1, info, WEXITED, 0));
  show("waitid WCONTINUED with no child", sys(NR_waitid, 0, 0, info, 8 | WNOHANG, 0));
}

static void others(void) {
  static int ready[2];
  static char byte;
  sys(NR_pipe2, ready, 0);
  long pid = fork();
  if (pid == 0) {
    sys(NR_close, ready[1]);
    sys(NR_read, ready[0], &byte, 1);
    quit(0);
  }
  static u64 attr[7], mask[16];
  static int prio;
  show("sched_getscheduler of a child", sys(NR_sched_getscheduler, pid));
  show("sched_getparam of a child", sys(NR_sched_getparam, pid, &prio));
  show("sched_getattr of a child", sys(NR_sched_getattr, pid, attr, 56, 0));
  show("sched_getaffinity of a child is some bytes", sys(NR_sched_getaffinity, pid, 128, mask) > 0);
  show("ioprio_get of a child", sys(NR_ioprio_get, 1, pid));
  show("sched_getscheduler of no process", sys(NR_sched_getscheduler, 999999));
  show("sched_getattr of no process", sys(NR_sched_getattr, 999999, attr, 56, 0));
  show("sched_setscheduler SCHED_OTHER of a child", sys(NR_sched_setscheduler, pid, 0, &prio));
  sys(NR_close, ready[1]);
  sys(NR_wait4, pid, 0, 0, 0);
}

static void limits(void) {
  static u64 old[2], lim[2];
  static const int which[] = { 3, 4, 9 };
  for (int i = 0; i < 3; i++) {
    sys(NR_prlimit64, 0, which[i], 0, old);
    lim[0] = 1ul << 30;
    lim[1] = old[1];
    label("lowering the soft limit");
    num(which[i]);
    say(" ");
    result(sys(NR_prlimit64, 0, which[i], lim, 0));
    sys(NR_prlimit64, 0, which[i], 0, old);
    yes(" kept", old[0] == 1ul << 30);
  }
  lim[0] = 1024;
  lim[1] = 1ul << 30;
  show("raising the open files past any table", sys(NR_prlimit64, 0, 7, lim, 0));
}

int main(int argc, char **argv, char **envp) {
  waiting();
  others();
  limits();
  return 0;
}
