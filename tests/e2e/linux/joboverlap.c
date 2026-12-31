#include "job.h"
static long pid;
static int results[2], nonblock = WNOHANG;
static u32 tids[2];
static char stacks[2][16384] __attribute__((aligned(16)));
static void waiter(void *arg) {
  long i = (long)arg;
  results[i] = status(pid, (i ? CONTINUED : STOPPED) | nonblock);
}
int main(int argc, char **argv, char **envp) {
  int gate[2];
  pid = gated(gate);
  send(pid, SIGSTOP);
  check(info(1, pid, STOPPED | PEEK) == 519);
  send(pid, CONT);
  say("stop cont");
  peek(pid, STOPPED);
  peek(pid, CONTINUED);
  peek(pid, CONTINUED);
  end();
  send(pid, SIGSTOP);
  check(info(1, pid, STOPPED | PEEK) == 519);
  say("stop cont stop");
  peek(pid, STOPPED | CONTINUED);
  peek(pid, CONTINUED);
  peek(pid, STOPPED);
  end();
  for (long i = 0; i < 2; i++) {
    tids[i] = 1;
    check(start_thread(stacks[i] + sizeof stacks[i], tids + i, waiter, (void *)i) > 0);
  }
  for (int i = 0; i < 2; i++) join_thread(tids + i);
  show_hex("stop waiter", results[0]);
  show_hex("continue waiter", results[1]);
  send(pid, CONT);
  token(gate[1]);
  check(info(1, pid, WEXITED | PEEK) == 107);
  say("exit before wait");
  peek(pid, WEXITED | CONTINUED);
  end();
  show_hex("exit", status(pid, 0));
  pid = gated(gate);
  nonblock = 0;
  for (long i = 0; i < 2; i++) {
    tids[i] = 1;
    long id = start_thread(stacks[i] + sizeof stacks[i], tids + i, waiter, (void *)i);
    check(id > 0);
    until(sys(NR_getpid), id, 'S');
  }
  send(pid, SIGSTOP);
  join_thread(tids);
  send(pid, CONT);
  join_thread(tids + 1);
  show_hex("blocked stop waiter", results[0]);
  show_hex("blocked continue waiter", results[1]);
  token(gate[1]);
  return status(pid, 0) != 0x700;
}
