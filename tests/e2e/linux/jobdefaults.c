#include "job.h"
static volatile int seen;
static void caught(int sig) { seen = sig; }
int main(int argc, char **argv, char **envp) {
  long leader = fork();
  check(leader >= 0);
  if (leader) return status(leader, 0) != 0;
  check(sys(NR_setsid) >= 0);
  int gate[2];
  long child = gated(gate);
  check(!sys(NR_setpgid, child, child));
  for (int sig = 20; sig <= 22; sig++) {
    send(child, sig);
    show("nonorphan stop", status(child, STOPPED) >> 8);
    send(child, CONT);
  }
  token(gate[1]);
  check(status(child, 0) == 0x700);
  for (int sig = 20; sig <= 22; sig++) {
    send(sys(NR_getpid), sig);
    show("orphan passes", sig);
  }
  child = fork();
  if (!child) {
    check(sys(NR_setsid) > 0);
    send(sys(NR_getpid), SIGSTOP);
    return 0;
  }
  show("orphan STOP", status(child, STOPPED) >> 8);
  send(child, CONT);
  check(!status(child, 0));
  child = fork();
  if (!child) {
    check(!sys(NR_setpgid, 0, 0));
    check(!sigaction(20, caught, 0, 0));
    send(sys(NR_getpid), 20);
    check(!sigaction(21, (void *)1, 0, 0));
    send(sys(NR_getpid), 21);
    return seen != 20;
  }
  yes("caught and ignored pass", status(child, STOPPED) == 0);
  return 0;
}
