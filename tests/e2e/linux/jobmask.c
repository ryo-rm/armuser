#include "sys.h"

static u64 pending(void) {
  u64 set = 0;
  if (sys(NR_rt_sigpending, &set, 8)) quit(1);
  return set;
}

int main(int argc, char **argv, char **envp) {
  (void)argc;
  (void)argv;
  (void)envp;
  long pid = sys(NR_getpid);
  enum { tgkill = 131, cont = 18 };
  u64 stops = bit(20) | bit(21) | bit(22), mask = stops | bit(cont);
  sys(NR_rt_sigprocmask, 0, &mask, 0, 8);
  sys(NR_kill, pid, 20);
  sys(tgkill, pid, pid, 21);
  sys(NR_kill, pid, 22);
  yes("shared and directed stops pending", pending() == stops);
  sys(tgkill, pid, pid, cont);
  yes("directed CONT clears stops", pending() == bit(cont));
  sys(NR_kill, pid, cont);
  sys(NR_kill, pid, 20);
  yes("stop clears both CONTs", pending() == bit(20));
  sigaction(cont, (void *)1, 0, 0);
  u64 only = bit(cont);
  sys(NR_rt_sigprocmask, 1, &only, 0, 8);
  sys(tgkill, pid, pid, cont);
  yes("ignored CONT clears stop", !pending());
  for (int ignored = 0; ignored <= 1; ignored++) {
    if (!ignored) {
      sigaction(cont, 0, 0, 0);
      sys(NR_rt_sigprocmask, 0, &only, 0, 8);
    } else {
      sigaction(cont, (void *)1, 0, 0);
      sys(NR_rt_sigprocmask, 1, &only, 0, 8);
    }
    long child = fork();
    if (!child) {
      sys(NR_kill, sys(NR_getpid), SIGSTOP);
      return pending() == (ignored ? 0 : bit(cont)) ? 0 : 1;
    }
    int word = 0;
    if (child < 0 || sys(NR_wait4, child, &word, 2) != child || word != 0x137f) quit(2);
    sys(NR_kill, child, cont);
    yes(ignored ? "ignored CONT resumed" : "blocked CONT resumed", sys(NR_wait4, child, &word, 0) == child && !word);
  }
  return 0;
}
