#include "job.h"
#include "pty.h"
enum { foreground = 0x5410, get_group = 0x540f, tostop = 256 };
static void continued(int sig) {
  show("handler", sig);
}

static void caught_read(int m, int s, int parent, int restart) {
  int gate[2];
  check(!sys(NR_pipe2, gate));
  int child = fork();
  check(child >= 0);
  if (!child) {
    char line[8];
    check(!sigaction(CONT, continued, restart ? SA_RESTART : 0, 0));
    take_token(gate[0]);
    show(restart ? "restarted read" : "interrupted read", sys(NR_read, s, line, sizeof line));
    quit(0);
  }
  check(!sys(NR_setpgid, child, child));
  check(!ctl(s, foreground, &child));
  token(gate[1]);
  until(child, 0, 'S');
  send(child, SIGSTOP);
  check(status(child, STOPPED) == 0x137f);
  check(!ctl(s, foreground, &parent));
  send(child, CONT);
  int word = status(child, STOPPED);
  show_hex("after CONT", word);
  if ((word & 255) == 0x7f) {
    check(!ctl(s, foreground, &child));
    send(child, CONT);
    check(sys(NR_write, m, "c\n", 2) == 2);
    check(!status(child, 0));
    check(!ctl(s, foreground, &parent));
  }
}

int main(int argc, char **argv, char **envp) {
  long leader = fork();
  check(leader >= 0);
  if (leader) return status(leader, 0) != 0;
  check(sys(NR_setsid) > 0);
  int m = sys(NR_openat, AT_FDCWD, "/dev/ptmx", O_RDWR);
  int zero = 0;
  check(!ctl(m, TIOCSPTLCK, &zero));
  int s = ctl(m, TIOCGPTPEER, O_RDWR);
  struct termios t;
  check(!ctl(s, TCGETS, &t));
  t.local = (t.local & ~8u) | tostop;
  check(!ctl(s, TCSETS, &t));
  int gate[2], ack[2];
  check(!sys(NR_pipe2, gate) && !sys(NR_pipe2, ack));
  int parent = sys(NR_getpid), child = fork();
  if (!child) {
    char line[8];
    take_token(gate[0]);
    check(sys(NR_read, s, line, sizeof line) == 2 && line[0] == 'a');
    token(ack[1]);
    take_token(gate[0]);
    check(sys(NR_read, s, line, sizeof line) == 2 && line[0] == 'b');
    token(ack[1]);
    take_token(gate[0]);
    return sys(NR_write, s, "x", 1) != 1;
  }
  check(!sys(NR_setpgid, child, child));
  check(!sigaction(22, (void *)1, 0, 0));
  check(!ctl(s, foreground, &child));
  token(gate[1]);
  until(child, 0, 'S');
  check(sys(NR_write, m, "\032", 1) == 1);
  show_hex("Ctrl-Z", status(child, STOPPED));
  yes("foreground unchanged", value(s, get_group) == child);
  check(!ctl(s, foreground, &parent));
  send(child, CONT);
  show_hex("bg restart", status(child, STOPPED));
  check(!ctl(s, foreground, &child));
  send(child, CONT);
  check(sys(NR_write, m, "a\n", 2) == 2);
  take_token(ack[0]);
  check(!ctl(s, foreground, &parent));
  token(gate[1]);
  show_hex("background read", status(child, STOPPED));
  check(!ctl(s, foreground, &child));
  send(child, CONT);
  check(sys(NR_write, m, "b\n", 2) == 2);
  take_token(ack[0]);
  check(!ctl(s, foreground, &parent));
  token(gate[1]);
  show_hex("TOSTOP write", status(child, STOPPED));
  check(!ctl(s, foreground, &child));
  send(child, CONT);
  yes("foreground retry", status(child, 0) == 0);
  caught_read(m, s, parent, 0);
  caught_read(m, s, parent, 1);
  return 0;
}
