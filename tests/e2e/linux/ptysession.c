#include "pty.h"

enum {
  TIOCSCTTY = 0x540e, TIOCGPGRP, TIOCSPGRP, TIOCNOTTY = 0x5422, TIOCGSID = 0x5429,
  TIOCSIG = 0x40045436,
  HUP = 1, INT = 2, QUIT = 3, CONT = 18, TSTP = 20, TTIN, TTOU, WINCH = 28,
  NOFLSH = 128, TOSTOP = 256, VMIN = 6,
};
static volatile int seen[32];
static volatile int codes[32], senders[32];
static void caught(int sig, int *info, void *context) {
  codes[sig] = info[2];
  senders[sig] = info[4];
  seen[sig]++;
}

static void signals(const char *what) {
  label(what);
  for (int i = 1; i < 32; i++) {
    while (seen[i]) {
      num(i);
      say("@");
      num(codes[i]);
      if (senders[i]) say(senders[i] == sys(NR_getsid, 0) ? "(leader)" : "(other)");
      say(" ");
      seen[i]--;
    }
  }
  say("done");
  end();
}

static int master(void) {
  int m = sys(NR_openat, AT_FDCWD, "/dev/ptmx", O_RDWR | O_NONBLOCK);
  int zero = 0;
  if (ctl(m, TIOCSPTLCK, &zero)) quit(1);
  return m;
}

static void tty(const char *what) {
  int fd = sys(NR_openat, AT_FDCWD, "/dev/tty", O_RDWR | O_NONBLOCK);
  show(what, fd < 0 ? fd : 0);
  if (fd >= 0) {
    struct stat st = {0};
    sys(NR_fstat, fd, &st);
    show_hex("tty device", st.rdev);
    yes("tty session", value(fd, TIOCGSID) == sys(NR_getsid, 0));
    sys(NR_close, fd);
  }
}

static void list_tty(void) {
  int d = sys(NR_openat, AT_FDCWD, "/dev", O_DIRECTORY);
  int missing = d == -2;
  if (missing) {
    // Supply a directory containing tty where the root has no /dev.
    int fd = sys(NR_openat, AT_FDCWD, "/work/tty", O_CREAT, 0600);
    if (fd < 0 || sys(NR_close, fd) || sys(NR_renameat, AT_FDCWD, "/work", AT_FDCWD, "/dev")) quit(5);
    d = sys(NR_openat, AT_FDCWD, "/dev", O_DIRECTORY);
  }
  char buf[512];
  long n, count = 0;
  while ((n = sys(NR_getdents64, d, buf, sizeof buf)) > 0)
    for (long i = 0; i < n; i += *(u16 *)(buf + i + 16))
      if (same(buf + i + 19, "tty")) count++;
  show("tty entries", n < 0 ? n : count);
  sys(NR_close, d);
  if (missing) {
    if (sys(NR_renameat, AT_FDCWD, "/dev", AT_FDCWD, "/work")) quit(5);
    sys(NR_unlinkat, AT_FDCWD, "/work/tty", 0);
  }
}

static void stat_fields(int fg) {
  char b[256];
  int fd = sys(NR_openat, AT_FDCWD, "/proc/self/stat", 0);
  int n = sys(NR_read, fd, b, sizeof b), field = 1, v = 0, sign = 1;
  sys(NR_close, fd);
  for (int i = 0; i < n; i++) {
    if (b[i] == ' ') {
      if (field == 7) show_hex("tty_nr", v);
      if (field == 8) yes("tpgid", sign * v == fg);
      if (++field > 8) return;
      v = 0;
      sign = 1;
    } else if (b[i] == '-') sign = -1;
    else if (b[i] >= '0' && b[i] <= '9') v = v * 10 + b[i] - '0';
  }
}

static void join(int pid) {
  int status = -1;
  while (sys(NR_wait4, pid, &status, 0, 0) == -4) {}
  show("child status", status);
}

static void send(int *p) { if (sys(NR_write, p[1], "!", 1) != 1) quit(2); }
static void take(int *p) {
  char c;
  long r;
  do r = sys(NR_read, p[0], &c, 1); while (r == -4);
  if (r != 1) quit(3);
}

static void size(int fd, int row) {
  u16 w[4] = { row, 80 };
  show("resize", ctl(fd, TIOCSWINSZ, w));
}

static void line_read(const char *what, int s) {
  char data[32];
  long r;
  do r = sys(NR_read, s, data, sizeof data); while (r == -4);
  show_text(what, data, r);
}

static void ignore_next(int sig) {
  sigaction(sig, (void *)1, 0, 0);
}

static void waiting_read(int m, int s) {
  int child = fork();
  if (!child) {
    receive("foreground at entry", s, 8);
    signals("reader");
    quit(0);
  }
  wait_blocked(child);
  if (sys(NR_setpgid, child, child)) quit(4);
  sys(NR_write, m, "hi\n", 3);
  int info[32];
  sys(NR_waitid, 1, child, info, WEXITED | 0x01000000, 0);
  show("regroup zombie", sys(NR_setpgid, child, 0));
  join(child);
  show("negative pid", sys(NR_setpgid, -5, 0));
  sys(NR_write, m, "q\n", 2);
  child = fork();
  if (!child) {
    sys(NR_setpgid, 0, 0);
    sigaction(TTIN, ignore_next, SA_RESTART, 0);
    receive("background after restart", s, 8);
    quit(0);
  }
  join(child);
  ctl(s, TCFLSH, 0);
}

static void orphan(int m, int s) {
  for (int sig = TSTP; sig <= TTOU; sig++) sigaction(sig, 0, 0, 0);
  sys(NR_write, m, "a\032b\n", 4);
  receive("orphan suspend", s, 8);
  show("orphan TTIN", sys(NR_kill, sys(NR_getpid), TTIN));
  show("orphan TTOU", sys(NR_kill, sys(NR_getpid), TTOU));
}

struct pending_read {
  int fd;
  const char *what;
};

static void reader(void *arg) {
  struct pending_read *r = arg;
  receive(r->what, r->fd, 8);
  receive("new background read", r->fd, 8);
}

static void replace_read(int m, int reopen) {
  static char stack[16384] __attribute__((aligned(16)));
  u32 tid = 1;
  int other = master(), fd = ctl(other, TIOCGPTPEER, O_RDWR);
  struct termios t = {0};
  ctl(fd, TCGETS, &t);
  t.local = 0;
  t.cc[VMIN] = 3;
  if (ctl(fd, TCSETS, &t)) quit(5);
  struct pending_read r = { fd, reopen ? "read across close and reopen" : "read across dup3" };
  long child = start_thread(stack + sizeof stack, &tid, reader, &r);
  if (child < 0) quit(5);
  wait_blocked(child);
  if (reopen) sys(NR_close, fd);
  int replacement = ctl(m, TIOCGPTPEER, O_RDWR | O_NONBLOCK);
  if (reopen) {
    if (replacement != fd) quit(5);
  } else {
    if (sys(NR_dup3, replacement, fd, 0) != fd) quit(5);
    sys(NR_close, replacement);
  }
  sys(NR_write, other, "old", 3);
  join_thread(&tid);
  sys(NR_close, fd);
  sys(NR_close, other);
}

static void jobs(int m, int s) {
  int leader = sys(NR_getpid);
  struct termios t = {0};
  ctl(s, TCGETS, &t);

  int ready[2], go[2];
  sys(NR_pipe2, ready, 0);
  sys(NR_pipe2, go, 0);
  int child = fork();
  if (!child) {
    int me = sys(NR_getpid);
    show("new group", sys(NR_setpgid, 0, 0));
    tty("inherited");
    stat_fields(leader);
    show("nonleader acquire", ctl(s, TIOCSCTTY, 0));
    int m2 = master(), s2 = ctl(m2, TIOCGPTPEER, O_RDWR | O_NONBLOCK);
    t.local |= TOSTOP;
    show("unrelated tcsetattr", ctl(s2, TCSETS, &t));
    show("unrelated write", sys(NR_write, s2, "w", 1));
    receive("unrelated read", s2, 1);
    sys(NR_close, s2);
    sys(NR_close, m2);
    show("without TOSTOP", sys(NR_write, s, "w", 1));
    send(ready);
    take(go);
    receive("empty background read", s, 0);
    show("empty background write", sys(NR_write, s, "", 0));
    signals("empty transfers");
    receive("background read", s, 1);
    show("background write", sys(NR_write, s, "w", 1));
    show("background set", ctl(s, TIOCSPGRP, &me));
    show("background tcsetattr", ctl(s, TCSETS, &t));
    show("background master tcsetattr", ctl(m, TCSETS, &t));
    show("background flush", ctl(s, TCFLSH, 0));
    show("background flow", ctl(s, 0x540a, 1));
    show("background break", ctl(s, 0x5409, 0));
    show("master flush", ctl(m, TCFLSH, 0));
    show("master flow", ctl(m, 0x540a, 1));
    show("master break", ctl(m, 0x5409, 0));
    show("set break", ctl(s, 0x5427, 0));
    show("clear break", ctl(s, 0x5428, 0));
    show("background set fault", ctl(s, TIOCSPGRP, 0));
    signals("background");
    u64 mask = bit(TTIN) | bit(TTOU);
    sys(NR_rt_sigprocmask, 0, &mask, 0, 8);
    receive("blocked read", s, 1);
    show("blocked write", sys(NR_write, s, "b", 1));
    show("blocked set", ctl(s, TIOCSPGRP, &me));
    show("return foreground", ctl(s, TIOCSPGRP, &leader));
    sys(NR_rt_sigprocmask, 1, &mask, 0, 8);
    signals("blocked");
    sigaction(TTIN, (void *)1, 0, 0);
    sigaction(TTOU, (void *)1, 0, 0);
    replace_read(m, 0);
    replace_read(m, 1);
    receive("ignored read", s, 1);
    show("ignored write", sys(NR_write, s, "i", 1));
    show("ignored set", ctl(s, TIOCSPGRP, &me));
    send(ready);
    take(go);
    line_read("foreground line", s);
    signals("foreground");
    show("nonleader detach", ctl(s, TIOCNOTTY, 0));
    tty("detached child");
    stat_fields(-1);
    show("detached slave", value(s, TIOCGPGRP));
    show("detached set", ctl(s, TIOCSPGRP, &me));
    show("detached master set", ctl(m, TIOCSPGRP, &me));
    yes("detached master", value(m, TIOCGSID) == leader);
    show("detach twice", ctl(s, TIOCNOTTY, 0));
    quit(0);
  }
  take(ready);
  t.local |= TOSTOP;
  ctl(s, TCSETS, &t);
  send(go);
  take(ready);
  stat_fields(child);
  yes("changed group", value(m, TIOCGPGRP) == child);
  receive("orphan read", s, 1);
  show("orphan write", sys(NR_write, s, "o", 1));
  show("orphan flush", ctl(s, TCFLSH, 0));
  show("orphan tcsetattr", ctl(s, TCSETS, &t));
  show("orphan flow", ctl(s, 0x540a, 1));
  show("orphan set", ctl(s, TIOCSPGRP, &leader));
  size(m, 24);
  size(s, 24);
  sys(NR_write, m, "a\003b\034c\032d\n", 8);
  send(go);
  join(child);
  signals("leader in background");
  tty("still attached");
  sigaction(TTOU, (void *)1, 0, 0);
  show("restore group", ctl(s, TIOCSPGRP, &leader));
  sigaction(TTOU, caught, SA_SIGINFO, 0);
  t.local |= NOFLSH;
  ctl(s, TCSETS, &t);
  sys(NR_write, m, "x\003y\n", 4);
  line_read("no flush", s);
  size(s, 25);
  size(m, 25);
  signals("foreground leader");
  int peer = fork();
  if (!peer) {
    send(ready);
    take(go);
    signals("another member");
    quit(0);
  }
  take(ready);
  size(s, 26);
  size(m, 26);
  sys(NR_write, m, "x\034y\n", 4);
  line_read("quit without flush", s);
  send(go);
  join(peer);
  signals("leader in same group");
}

static void acquire(int m, int s) {
  int me = sys(NR_getpid), group = -1;
  tty("no controlling terminal");
  stat_fields(-1);
  show("master group", value(m, TIOCGPGRP));
  show("master sid", value(m, TIOCGSID));
  show("unattached negative group", ctl(s, TIOCSPGRP, &group));
  show("unattached set fault", ctl(s, TIOCSPGRP, 0));
  show("master bad pointer", ctl(m, TIOCSPGRP, 0));
  show("slave bad pointer", ctl(s, TIOCGPGRP, 0));
  show("master set", ctl(m, TIOCSPGRP, &me));
  show("slave group", value(s, TIOCGPGRP));
  show("slave sid", value(s, TIOCGSID));
  show("not attached", ctl(s, TIOCNOTTY, 0));
  show("truncate ptmx", sys(45, "/dev/ptmx", 0));
  show("truncate slave", sys(45, "/dev/pts/0", 0));
  show("ftruncate slave", sys(46, s, 0));
  char *args[] = { "/dev/pts/0", 0 };
  show("executable replica", sys(52, s, 0711));
  show("exec slave", sys(NR_execve, args[0], args, 0));
  tty("after exec attempt");
  for (int root = 0; root <= 1; root++) {
    int pid = fork();
    if (pid == 0) {
      sys(NR_setsid);
      int write_only = ctl(m, TIOCGPTPEER, O_WRONLY);
      tty("write-only open");
      if (!root) sys(146, 1000);
      show("write-only acquire", ctl(write_only, TIOCSCTTY, 0));
      tty("explicit write-only");
      quit(0);
    }
    join(pid);
  }
  show("acquire master", ctl(m, TIOCSCTTY, 0));
  stat_fields(me);
  tty("master tty");
  yes("master sid after acquire", value(m, TIOCGSID) == me);
  yes("slave sid after master acquire", value(s, TIOCGSID) == me);
  show("detach master", ctl(m, TIOCNOTTY, 0));
  show("detach via slave", ctl(s, TIOCNOTTY, 0));
  signals("master detach");
  int fd = sys(NR_openat, AT_FDCWD, "/dev/pts/0", O_RDWR | O_NOCTTY);
  int young = fork();
  if (!young) {
    int slave = sys(NR_openat, AT_FDCWD, "/dev/pts/0", O_RDWR);
    tty("nonleader open");
    show("nonleader ioctl", ctl(slave, TIOCSCTTY, 1));
    quit(0);
  }
  join(young);
  tty("noctty by path");
  sys(NR_close, fd);
  fd = sys(NR_openat, AT_FDCWD, "/dev/pts/0", O_RDWR);
  sys(NR_close, fd);
  tty("by path after close");
  int ttyfd = sys(NR_openat, AT_FDCWD, "/dev/tty", O_RDWR);
  if (show("write via tty", sys(NR_write, ttyfd, "test", 4)) == 4) events(m, 1, 1);
  receive("via tty", m, 4);
  sys(NR_close, ttyfd);
  show("same tty", ctl(s, TIOCSCTTY, 0));
  show("signal slave", ctl(s, TIOCSIG, INT));
  show("invalid signal", ctl(m, TIOCSIG, 77));
  show("refuse hangup", ctl(m, TIOCSIG, HUP));
  show("signal foreground", ctl(m, TIOCSIG, INT));
  signals("master signal");
  show("wrong end", ctl(m, TIOCNOTTY, 0));
  show("release", ctl(s, TIOCNOTTY, 0));
  signals("release");
  show("acquire with argument 2", ctl(s, TIOCSCTTY, 2));
  show("release again", ctl(s, TIOCNOTTY, 0));
  signals("second release");
  fd = ctl(m, TIOCGPTPEER, O_RDWR);
  sys(NR_close, fd);
  tty("by peer");
  list_tty();
  yes("slave session", value(s, TIOCGSID) == me);
  yes("master session", value(m, TIOCGSID) == me);
  yes("initial group", value(s, TIOCGPGRP) == me);
  show("get group fault", ctl(s, TIOCGPGRP, -1));
  show("get sid fault", ctl(m, TIOCGSID, 0));
  show("set fault", ctl(s, TIOCSPGRP, 0));
  show("negative group", ctl(s, TIOCSPGRP, &group));
  group = 0;
  show("zero group", ctl(s, TIOCSPGRP, &group));
  group = 2147483647;
  show("missing group", ctl(s, TIOCSPGRP, &group));
  int ready[2], go[2];
  sys(NR_pipe2, ready, 0);
  sys(NR_pipe2, go, 0);
  group = fork();
  if (!group) {
    sys(NR_setsid);
    send(ready);
    take(go);
    quit(0);
  }
  take(ready);
  show("foreign group", ctl(s, TIOCSPGRP, &group));
  send(go);
  join(group);
  group = fork();
  if (!group) {
    take(go);
    quit(0);
  }
  show("pid but no group", ctl(s, TIOCSPGRP, &group));
  yes("empty foreground", value(s, TIOCGPGRP) == group);
  sigaction(TTOU, (void *)1, 0, 0);
  show("restore leader", ctl(s, TIOCSPGRP, &me));
  sigaction(TTOU, caught, SA_SIGINFO, 0);
  send(go);
  join(group);
  show("reaped pid", ctl(s, TIOCSPGRP, &group));
  show("set via master", ctl(m, TIOCSPGRP, &me));
  group = fork();
  if (!group) {
    take(go);
    yes("foreground setsid", sys(NR_setsid) == sys(NR_getpid));
    send(ready);
    take(go);
    signals("foreground after setsid");
    quit(0);
  }
  show("foreground before setsid", ctl(s, TIOCSPGRP, &group));
  send(go);
  take(ready);
  show("signal after setsid", ctl(m, TIOCSIG, INT));
  size(m, 23);
  show("detach after setsid", ctl(s, TIOCNOTTY, 0));
  send(go);
  join(group);
  show("reacquire after detach", ctl(s, TIOCSCTTY, 0));
  int other = master(), second = ctl(other, TIOCGPTPEER, O_RDWR);
  show("second terminal", ctl(second, TIOCSCTTY, 1));
  show("second sid", value(second, TIOCGSID));
  show("second group", value(second, TIOCGPGRP));
  show("release second", ctl(second, TIOCNOTTY, 0));
  sys(NR_close, second);
  sys(NR_close, other);
}

static void steal(int m, int s) {
  int leader = sys(NR_getpid);
  for (int root = 0; root <= 1; root++) {
    int pid = fork();
    if (!pid) {
      sys(NR_setsid);
      tty("setsid");
      if (!root) sys(146, 1000);
      yes("outside session", value(m, TIOCGSID) == leader);
      show("outside slave", value(s, TIOCGSID));
      show("outside set", ctl(m, TIOCSPGRP, &leader));
      show("outside release", ctl(s, TIOCNOTTY, 0));
      show("busy", ctl(s, TIOCSCTTY, 0));
      show("steal with 2", ctl(s, TIOCSCTTY, 2));
      show("steal", ctl(s, TIOCSCTTY, 1));
      tty("after steal");
      quit(0);
    }
    join(pid);
    tty("old leader");
    signals("old leader signals");
  }
  show("reuse", ctl(s, TIOCSCTTY, 0));
}

static void hangup(int close_master) {
  int m = master(), s = ctl(m, TIOCGPTPEER, O_RDWR);
  int ready[2], go[2];
  sys(NR_pipe2, ready, 0);
  sys(NR_pipe2, go, 0);
  int child = fork();
  if (!child) {
    sys(NR_close, m);
    sys(NR_setpgid, 0, 0);
    send(ready);
    take(go);
    signals("foreground child hangup");
    tty("child after hangup");
    quit(0);
  }
  take(ready);
  show("child foreground", ctl(s, TIOCSPGRP, &child));
  if (close_master) sys(NR_close, m);
  else show("leader detaches", ctl(s, TIOCNOTTY, 0));
  send(go);
  join(child);
  signals("background leader hangup");
  sys(NR_close, s);
  if (!close_master) sys(NR_close, m);
}

static void leader_exit(int separate) {
  int m = master(), ready[2], go[2], done[2], leave[2];
  sys(NR_pipe2, leave, 0);
  sys(NR_pipe2, ready, 0);
  sys(NR_pipe2, go, 0);
  sys(NR_pipe2, done, 0);
  int leader = fork();
  if (!leader) {
    sys(NR_setsid);
    int s = ctl(m, TIOCGPTPEER, O_RDWR);
    if (separate == 2) sys(NR_close, m);
    int member = fork();
    if (member) {
      take(ready);
      if (separate) show("set child foreground", ctl(s, TIOCSPGRP, &member));
      if (separate == 2) {
        send(done);
        take(leave);
        signals("leader before exit");
      }
      quit(0);
    }
    if (separate) sys(NR_setpgid, 0, 0);
    send(ready);
    take(go);
    signals("leader exited");
    tty("after leader exit");
    show("orphan sid", value(s, TIOCGSID));
    send(done);
    quit(0);
  }
  if (separate == 2) {
    take(done);
    sys(NR_close, m);
    send(leave);
  }
  join(leader);
  send(go);
  take(done);
  if (separate == 2) return;
  show("released master sid", value(m, TIOCGSID));
  sys(NR_close, m);
}

// The bits of the minor number above bit 7 go above the major.
static void high_minor(void) {
  int pid = fork();
  if (!pid) {
    sys(NR_setsid);
    int m = master();
    for (int i = 0; i < 256; i++) m = master();
    int s = ctl(m, TIOCGPTPEER, O_RDWR);
    struct stat st = {0};
    sys(NR_fstat, s, &st);
    show("high index", value(m, TIOCGPTN));
    show_hex("high slave device", st.rdev);
    show_hex("high TIOCGDEV", value(s, 0x80045432));
    stat_fields(sys(NR_getpid));
    quit(0);
  }
  join(pid);
}

int main(int argc, char **argv, char **envp) {
  int list[] = { HUP, INT, QUIT, CONT, TSTP, TTIN, TTOU, WINCH };
  for (int i = 0; i < 8; i++) sigaction(list[i], caught, SA_SIGINFO, ~0ul);
  int pid = fork();
  if (!pid) {
    yes("session leader", sys(NR_setsid) == sys(NR_getpid));
    int m = master(), s = ctl(m, TIOCGPTPEER, O_RDWR | O_NOCTTY);
    acquire(m, s);
    waiting_read(m, s);
    jobs(m, s);
    steal(m, s);
    int locked = 1;
    ctl(m, TIOCSPTLCK, &locked);
    tty("locked tty");
    sys(NR_close, m);
    signals("master close");
    tty("after close");
    sys(NR_close, s);
    hangup(0);
    hangup(1);
    m = master();
    s = ctl(m, TIOCGPTPEER, O_RDWR);
    int w = ctl(m, TIOCGPTPEER, O_WRONLY);
    if (sys(146, 1000)) quit(5);
    show("own write-only tty", ctl(w, TIOCSCTTY, 0));
    orphan(m, s);
    quit(0);
  }
  join(pid);
  high_minor();
  leader_exit(0);
  leader_exit(1);
  leader_exit(2);
  return 0;
}
