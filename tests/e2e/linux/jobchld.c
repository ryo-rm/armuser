#include "job.h"
static void collect(long child, int none) {
  int si[32] = {0};
  struct timespec zero = {0};
  u64 mask = bit(SIGCHLD);
  long got = sys(137, &mask, si, none ? &zero : 0, 8);
  if (none) {
    show("NOCLDSTOP", got);
    return;
  }
  check(got == SIGCHLD);
  say("CHLD "); num(si[2]); say("/"); num(si[6]); end();
  yes("PID UID match", si[4] == child && si[5] == sys(NR_getuid));
}
int main(int argc, char **argv, char **envp) {
  int gate[2];
  u64 mask = bit(SIGCHLD);
  check(!sys(NR_rt_sigprocmask, 0, &mask, 0, 8));
  long child = gated(gate);
  for (int suppress = 0; suppress < 2; suppress++) {
    check(!sigaction(SIGCHLD, 0, suppress, 0));
    send(child, SIGSTOP);
    show_hex("stop", status(child, STOPPED));
    collect(child, suppress);
    send(child, CONT);
    show_hex("continue", status(child, CONTINUED));
    collect(child, suppress);
  }
  token(gate[1]);
  collect(child, 0);
  return status(child, 0) != 0x700;
}
