#include "job.h"

int main(int argc, char **argv, char **envp) {
  int gate[2];
  long child = gated(gate);
  check(!sys(NR_setpgid, child, child));
  long fd = sys(434, child, O_NONBLOCK);
  check(fd >= 0);
  send(child, SIGSTOP);
  check(info(1, child, STOPPED | PEEK) == 519);
  show("plain", status(child, WNOHANG));
  say("peek"); peek(child, STOPPED); peek(child, STOPPED); end();
  show_hex("stop", status(child, STOPPED));
  show("again", status(child, STOPPED | WNOHANG));
  send(child, CONT);
  say("peek"); peek(child, CONTINUED); end();
  show_hex("continue", status(child, CONTINUED));
  show("again", status(child, CONTINUED | WNOHANG));
  send(child, SIGSTOP);
  show("group stop", info(2, child, STOPPED));
  show("pidfd empty", sys(NR_waitid, 3, fd, 0, CONTINUED));
  send(child, CONT);
  show("pidfd continue", info(3, fd, CONTINUED));
  send(child, SIGSTOP);
  check(info(1, child, STOPPED | PEEK) == 519);
  show("bad stop address", sys(NR_wait4, child, 1, STOPPED));
  show_hex("after fault", status(child, STOPPED | WNOHANG));
  send(child, CONT);
  show("bad continue address", sys(NR_waitid, 1, child, 1, CONTINUED));
  show_hex("after fault", status(child, CONTINUED | WNOHANG));
  token(gate[1]);
  show_hex("exit", status(child, 0));
  show("reaped", sys(NR_wait4, child, 0, WNOHANG));
  return 0;
}
