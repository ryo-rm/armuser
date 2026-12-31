#include "job.h"
int main(int argc, char **argv, char **envp) {
  int input[2], output[2];
  check(!sys(NR_pipe2, input) && !sys(NR_pipe2, output));
  long child = fork();
  if (!child) {
    token(output[1]);
    take_token(input[0]);
    token(output[1]);
    return 0;
  }
  take_token(output[0]);
  say("before"); end();
  until(child, 0, 'S');
  send(child, SIGSTOP);
  until(child, 0, 'T');
  yes("STOP stat T", state(child, 0) == 'T');
  yes("status T", has_status(child, "State:\tT (stopped)"));
  token(input[1]);
  sys(124);
  char b;
  sys(NR_fcntl, output[0], F_SETFL, O_NONBLOCK);
  show("output", sys(NR_read, output[0], &b, 1));
  sys(NR_fcntl, output[0], F_SETFL, 0);
  send(child, CONT);
  take_token(output[0]);
  yes("CONT after", status(child, 0) == 0);
  return 0;
}
