#include "job.h"

static void membership(int session) {
  long parent = fork();
  if (!parent) {
    int gate[2];
    long child = gated(gate);
    check(!sys(NR_setpgid, child, child));
    send(child, SIGSTOP);
    check(status(child, STOPPED) == 0x137f);
    if (session) check(sys(NR_setsid) > 0);
    else check(!sys(NR_setpgid, child, sys(NR_getpgid, 0)));
    show_hex(session ? "setsid" : "setpgid", status(child, WNOHANG | CONTINUED));
    send(child, SIGKILL);
    quit(status(child, 0) != 9);
  }
  check(status(parent, 0) == 0);
}

static void member(int gate) {
  take_token(gate);
  u64 pending = 0;
  check(!sys(NR_rt_sigpending, &pending, 8));
  quit((!!(pending & bit(1))) | ((!!(pending & bit(CONT))) << 1));
}

static void orphan(int stop) {
  int gate[2], ids[2];
  check(!sys(NR_pipe2, gate) && !sys(NR_pipe2, ids));
  long parent = fork();
  if (!parent) {
    check(sys(NR_setsid) > 0);
    u64 mask = bit(1) | bit(CONT);
    check(!sys(NR_rt_sigprocmask, 0, &mask, 0, 8));
    long a = fork();
    if (!a) member(gate[0]);
    check(!sys(NR_setpgid, a, a));
    long b = fork();
    if (!b) member(gate[0]);
    check(!sys(NR_setpgid, b, a));
    if (stop) {
      send(a, SIGSTOP);
      check(status(a, STOPPED) == 0x137f);
    }
    long both[] = {a, b};
    check(sys(NR_write, ids[1], both, sizeof both) == sizeof both);
    quit(0);
  }
  check(!status(parent, 0));
  long both[2];
  check(sys(NR_read, ids[0], both, sizeof both) == sizeof both);
  token(gate[1]);
  token(gate[1]);
  show(stop ? "stopped member HUP CONT" : "no stopped member", status(both[0], 0) >> 8);
  show(stop ? "running member HUP CONT" : "no stopped peer", status(both[1], 0) >> 8);
}

static void linked(void) {
  int gate[2];
  long child = gated(gate);
  check(!sys(NR_setpgid, child, child));
  int control[2];
  check(!sys(NR_pipe2, control));
  long peer = fork();
  if (!peer) {
    check(!sys(NR_setpgid, 0, child));
    take_token(control[0]);
    quit(0);
  }
  send(child, SIGSTOP);
  check(status(child, STOPPED) == 0x137f);
  token(control[1]);
  check(!status(peer, 0));
  show("still linked", status(child, WNOHANG | CONTINUED));
  send(child, SIGKILL);
  check(status(child, 0) == 9);
}

int main(int argc, char **argv, char **envp) {
  long leader = fork();
  if (leader) return status(leader, 0) != 0;
  check(sys(NR_setsid) > 0 && !sys(NR_prctl, 36, 1));
  linked();
  orphan(1);
  orphan(0);
  membership(1);
  membership(0);
  return 0;
}
