#include "job.h"
#include "pty.h"

static int master, ids[2], gate[2], ack[2];
static long shell;
static void input(const char *s) {
  check(sys(NR_write, master, s, len(s)) == (long)len(s));
}

static int through(const char *marker, const char *word) {
  char buf[4096];
  long n = 0;
  while (n < (long)sizeof buf) {
    check(sys(NR_read, master, buf + n, 1) == 1);
    n++;
    if (n >= (long)len(marker) && contains(buf + n - len(marker), len(marker), marker)) return contains(buf, n, word);
  }
  quit(98);
  return 0;
}
static int prompt(const char *word) {
  return through("READY>", word);
}
static void foreground(long group) {
  while (value(master, 0x540f) != group) sys(124);
}
static long background(const char *cmd) {
  input(cmd);
  long pid = 0;
  for (;;) {
    char c;
    check(sys(NR_read, ids[0], &c, 1) == 1);
    if (c == '\n') break;
    check(c >= '0' && c <= '9' && pid < 10000000);
    pid = pid * 10 + c - '0';
  }
  check(pid > 1);
  return pid;
}
static void command(const char *s) {
  input(s);
  through("SENT!", "");
}
static void connect_fd(long fd, int dest) {
  if (fd != dest) check(sys(24, fd, dest) == dest);
}
static void start_shell(void) {
  check(sys(NR_setsid) > 0);
  long slave = ctl(master, TIOCGPTPEER, O_RDWR);
  check(slave >= 0);
  struct termios t;
  check(!ctl(slave, TCGETS, &t));
  t.local &= ~8u;
  check(!ctl(slave, TCSETS, &t));
  for (int i = 0; i < 3; i++) connect_fd(slave, i);
  sys(NR_close, master);
  connect_fd(ids[1], 8);
  connect_fd(gate[0], 7);
  connect_fd(ack[1], 9);
  const char *args[] = {"sh", "-i", 0};
  const char *env[] = {"PATH=/bin", "PS1=READY>", "TERM=dumb", 0};
  sys(NR_execve, "/bin/busybox", args, env);
  quit(97);
}

int main(int argc, char **argv, char **envp) {
  if (argc > 1) {
    token(9);
    take_token(7);
    token(9);
    take_token(7);
    return 7;
  }
  master = sys(NR_openat, AT_FDCWD, "/dev/ptmx", O_RDWR);
  int zero = 0;
  check(master >= 0 && !ctl(master, TIOCSPTLCK, &zero));
  check(!sys(NR_pipe2, ids) && !sys(NR_pipe2, gate) && !sys(NR_pipe2, ack));
  shell = fork();
  if (!shell) start_shell();
  prompt("");
  long cat = background("cat & echo $! >&8\n");
  until(cat, 0, 'T');
  yes("cat & T", state(cat, 0) == 'T');
  input("jobs; echo LISTED!\n");
  yes("jobs stopped", through("LISTED!", "Stopped"));
  input("fg; echo BACK!\n");
  foreground(cat);
  until(cat, 0, 'S');
  input("copied line\n");
  through("copied line", "");
  say("fg copied line"); end();
  until(cat, 0, 'S');
  input("\032");
  through("BACK!", "");
  yes("Ctrl-Z stopped", state(cat, 0) == 'T');
  foreground(shell);
  command("bg; echo SENT!\n");
  until(cat, 0, 'T');
  say("bg TTIN"); end();
  input("fg; echo CLOSED!\n");
  foreground(cat);
  until(cat, 0, 'S');
  input("\004");
  through("CLOSED!", "");
  say("fg EOF"); end();
  background("/bin/jobshell helper & p=$!; echo $p >&8\n");
  take_token(ack[0]);
  input("echo WAITING!; wait $p; echo result=$?; echo DONE!\n");
  through("WAITING!", "");
  token(gate[1]);
  take_token(ack[0]);
  token(gate[1]);
  yes("wait 7", through("DONE!", "result=7"));
  long child = background("/bin/jobshell helper & p=$!; echo $p >&8\n");
  take_token(ack[0]);
  command("kill -STOP $p; echo SENT!\n");
  until(child, 0, 'T');
  say("kill -STOP T"); end();
  token(gate[1]);
  command("kill -CONT $p; echo SENT!\n");
  take_token(ack[0]);
  say("kill -CONT running"); end();
  command("kill -STOP $p; echo SENT!\n");
  until(child, 0, 'T');
  say("stopped again"); end();
  command("jobs; echo SENT!\n");
  // Clear the shell's cached stop before wait. The CONT from bg cannot override KILL.
  input("kill -9 $p; bg; wait $p; echo result=$?; echo DONE!\n");
  yes("kill -9 wait 137", through("DONE!", "result=137"));
  input("exit 0\n");
  return status(shell, 0) != 0;
}
