#include "job.h"
static u32 tid;
static int ready[2], gate[2], replies[2], hold[2];
static char stack[16384] __attribute__((aligned(16)));
static void work(void *arg) {
  long me = sys(NR_gettid);
  check(sys(NR_write, ready[1], &me, sizeof me) == sizeof me);
  take_token(gate[0]);
  token(replies[1]);
  take_token(hold[0]);
}
int main(int argc, char **argv, char **envp) {
  check(!sys(NR_pipe2, gate) && !sys(NR_pipe2, ready) && !sys(NR_pipe2, hold) && !sys(NR_pipe2, replies));
  long child = fork();
  if (!child) {
    check(start_thread(stack + sizeof stack, &tid, work, 0) > 0);
    work(0);
    return 1;
  }
  long other = 0;
  for (int i = 0; i < 2; i++) {
    long id;
    check(sys(NR_read, ready[0], &id, sizeof id) == sizeof id);
    if (id != child) other = id;
  }
  check(other > 0 && !sys(tgkill, child, other, SIGSTOP));
  show_hex("directed STOP", status(child, STOPPED));
  yes("tasks T T", state(child, child) == 'T' && state(child, other) == 'T');
  show("second report", status(child, STOPPED | WNOHANG));
  token(gate[1]);
  token(gate[1]);
  sys(124);
  char b;
  sys(NR_fcntl, replies[0], F_SETFL, O_NONBLOCK);
  show("no reply", sys(NR_read, replies[0], &b, 1));
  sys(NR_fcntl, replies[0], F_SETFL, 0);
  send(child, CONT);
  take_token(replies[0]);
  take_token(replies[0]);
  say("two replies"); end();
  send(child, SIGSTOP);
  show_hex("second stop", status(child, STOPPED));
  check(!sys(tgkill, child, other, SIGKILL));
  show("directed KILL", status(child, 0));
  return 0;
}
