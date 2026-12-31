#include "job.h"
int main(int argc, char **argv, char **envp) {
  for (int ignored = 0; ignored < 2; ignored++) {
    int gate[2];
    check(!sys(NR_pipe2, gate));
    long child = fork();
    if (!child) {
      u64 mask = bit(CONT);
      if (ignored) check(!sigaction(CONT, (void *)1, 0, 0));
      else check(!sys(NR_rt_sigprocmask, 0, &mask, 0, 8));
      char b;
      long n = sys(NR_read, gate[0], &b, 1);
      show("read", n);
      show("EINTR", n == -4);
      return n != 1 || b != 'x';
    }
    until(child, 0, 'S');
    say("sleeping"); end();
    send(child, SIGSTOP);
    until(child, 0, 'T');
    say("stopped"); end();
    send(child, CONT);
    token(gate[1]);
    yes(ignored ? "ignored CONT resumed" : "blocked CONT resumed", status(child, 0) == 0);
  }
  return 0;
}
