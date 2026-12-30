#include "job.h"
static void continued(int sig) {
  quit(sig);
}

int main(int argc, char **argv, char **envp) {
  int gate[2];
  long child = gated(gate);
  until(child, 0, 'S');
  send(child, SIGSTOP);
  until(child, 0, 'T');
  send(child, SIGTERM);
  yes("TERM pending T", state(child, 0) == 'T' && has_status(child, "ShdPnd:\t0000000000004000"));
  token(gate[1]);
  send(child, CONT);
  show("CONT death", status(child, 0));
  for (int directed = 0; directed <= 1; directed++) {
    child = fork();
    check(child >= 0);
    if (!child) {
      check(!sigaction(CONT, continued, 0, bit(SIGTERM)));
      send(sys(NR_getpid), SIGSTOP);
      quit(1);
    }
    check(status(child, STOPPED) == 0x137f);
    send(child, SIGTERM);
    if (directed) check(!sys(tgkill, child, child, CONT));
    else send(child, CONT);
    show_hex(directed ? "TERM before directed CONT" : "TERM before CONT", status(child, 0));
  }
  child = gated(gate);
  send(child, SIGSTOP);
  until(child, 0, 'T');
  send(child, SIGKILL);
  int word = status(child, 0);
  show("KILL death", word);
  show("shell", 128 + word);
  return 0;
}
