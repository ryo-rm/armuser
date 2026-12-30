#include "pty.h"

static void settings(const char *what, long fd) {
  struct termios t = {0};
  show(what, ctl(fd, TCGETS2, &t));
  show_text("termios2", (char *)&t, sizeof t);
}

static void name(const char *what, long fd) {
  char link[] = "/proc/self/fd/0", buf[64];
  link[sizeof link - 2] += fd;
  show_text(what, buf, sys(NR_readlinkat, AT_FDCWD, link, buf, sizeof buf));
}

static void directory(void) {
  long d = sys(NR_openat, AT_FDCWD, "/dev/pts", O_DIRECTORY);
  char buf[512];
  long n;
  int found = 0, ptmx = 0;
  while ((n = sys(NR_getdents64, d, buf, sizeof buf)) > 0)
    for (long i = 0; i < n; i += *(u16 *)(buf + i + 16))
      if (same(buf + i + 19, "0")) found = buf[i + 18];
      else if (same(buf + i + 19, "ptmx")) ptmx = buf[i + 18];
  show("type of ptmx", ptmx);
  show("fchdir devpts", sys(NR_fchdir, d));
  show("relative ptmx", sys(NR_faccessat, AT_FDCWD, "ptmx", 0));
  sys(NR_chdir, "/");
  u64 fs[32];
  if (!sys(NR_statfs, "/dev/pts", fs)) show_hex("devpts", fs[0]);
  struct stat st = {0};
  show("ptmx entry", sys(NR_newfstatat, AT_FDCWD, "/dev/pts/ptmx", &st, 0));
  show_hex("ptmx device", st.rdev);
  show("type of 0", found);
  sys(NR_close, d);
}

static void controls(long fd) {
  u8 old[18] = {0}, locked[36] = {0};
  show("TCGETA", ctl(fd, 0x5405, old));
  show_text("termio", (char *)old, sizeof old);
  for (int i = 6; i <= 8; i++) {
    old[9] = i;
    show("TCSETA family", ctl(fd, 0x5400 + i, old));
    struct termios t = {0};
    ctl(fd, TCGETS, &t);
    show("interrupt character", t.cc[0]);
  }
  show("TIOCSBRK", ctl(fd, 0x5427, 0));
  show("TIOCCBRK", ctl(fd, 0x5428, 0));
  show("TIOCGLCKTRMIOS", ctl(fd, 0x5456, locked));
  show_text("locked fields", (char *)locked, sizeof locked);
  show_hex("TIOCGDEV", value(fd, 0x80045432));
}

static void metadata(long m, long s) {
  const char *path = "/dev/pts/0";
  struct stat st = {0};
  sys(NR_fstat, s, &st);
  yes("owner", st.uid == sys(NR_geteuid) && st.gid == sys(NR_getegid));
  show("rename from devpts", sys(NR_renameat2, AT_FDCWD, path, AT_FDCWD, "/work/x", 0));
  show("link in devpts", sys(37, AT_FDCWD, path, AT_FDCWD, "/dev/pts/9", 0));
  show("symlink in devpts", sys(36, "x", AT_FDCWD, "/dev/pts/l"));
  show("chmod pts ptmx", sys(53, AT_FDCWD, "/dev/pts/ptmx", 0600));
  sys(NR_newfstatat, AT_FDCWD, "/dev/pts/ptmx", &st, 0);
  show_oct("pts ptmx mode", st.mode);
  show("utimens path", sys(NR_utimensat, AT_FDCWD, path, 0, 0));
  struct timespec times[] = { {11, 0}, {12, 0} };
  show("utimens fd", sys(NR_utimensat, s, 0, times, 0));
  sys(NR_newfstatat, AT_FDCWD, path, &st, 0);
  show("mtime by path", st.mtime);
  show("fchmod", sys(52, s, 0600));
  sys(NR_newfstatat, AT_FDCWD, path, &st, 0);
  show_oct("mode by path", st.mode);
  show("fchown", sys(55, s, 1, 2));
  sys(NR_newfstatat, AT_FDCWD, path, &st, 0);
  show("new uid", st.uid);
  show("new gid", st.gid);
  show("chmod", sys(53, AT_FDCWD, path, 0622));
  show("chown", sys(54, AT_FDCWD, path, 123, -1, 0));
  sys(NR_fstat, s, &st);
  show_oct("mode by fd", st.mode);
  show("final uid", st.uid);
  show("kept gid", st.gid);
  show("unlink as root", sys(NR_unlinkat, AT_FDCWD, path, 0));
  show("create as root", sys(NR_openat, AT_FDCWD, "/dev/pts/file", O_CREAT | O_RDWR, 0600));
  show("mkdir as root", sys(NR_mkdirat, AT_FDCWD, "/dev/pts/dir", 0700));
  show("inject on slave", ctl(s, 0x5412, "z"));
  events(m, 1, 1);
  receive("injected echo", m, 16);
  ctl(s, TCFLSH, 0);
  show("inject on master", ctl(m, 0x5412, "w"));
  receive("injected byte", m, 16);
  show("bad injection", ctl(s, 0x5412, -1));
  show("exclusive", ctl(s, 0x540c, 0));
  show("get exclusive", value(s, 0x80045440));
  show("master exclusive", value(m, 0x80045440));
  long pid = fork();
  if (!pid) {
    if (sys(146, 123)) quit(1);
    show("busy", sys(NR_openat, AT_FDCWD, path, O_RDWR | O_NOCTTY));
    show("unlink", sys(NR_unlinkat, AT_FDCWD, path, 0));
    show("create", sys(NR_openat, AT_FDCWD, "/dev/pts/file", O_CREAT | O_RDWR, 0600));
    show("mkdir", sys(NR_mkdirat, AT_FDCWD, "/dev/pts/dir", 0700));
    show("owner chmod", sys(52, s, 0620));
    show("owner chown", sys(55, s, -1, sys(NR_getegid)));
    show("cannot give away", sys(55, s, 456, -1));
    u32 probes[] = {0x5415, 0x5416, 0x5417, 0x5418, 0x541c, 0x541d, 0x5412, 0x541e, 0x541f};
    for (unsigned i = 0; i < sizeof probes / sizeof *probes; i++) {
      show_hex("probe", probes[i]);
      show("answer", ctl(s, probes[i], &st));
    }
    quit(0);
  }
  sys(NR_wait4, pid, 0, 0, 0);
  show("nonexclusive", ctl(s, 0x540d, 0));
  show("cleared", value(s, 0x80045440));
  sys(55, s, 0, 0);
}

static void hangup(long m, long s) {
  long pid = fork();
  if (!pid) {
    sys(NR_close, m);
    sys(NR_fcntl, s, F_SETFL, 0);
    char byte;
    show("already waiting", sys(NR_read, s, &byte, 1));
    quit(0);
  }
  wait_blocked(pid);
  sys(NR_close, m);
  sys(NR_wait4, pid, 0, 0, 0);
  char path[] = "/proc/self/fd/0";
  path[sizeof path - 2] += s;
  struct stat st;
  show("reopen deleted", sys(NR_openat, AT_FDCWD, path, O_RDWR | O_NOCTTY));
  show("stat deleted", sys(NR_newfstatat, AT_FDCWD, path, &st, 0));
}

int main(int argc, char **argv, char **envp) {
  const int flags = O_RDWR | O_NONBLOCK | O_NOCTTY;
  long m = sys(NR_openat, AT_FDCWD, "/dev/ptmx", flags);
  if (m < 0) return show("master", m);
  struct stat st = {0};
  sys(NR_fstat, m, &st);
  show_hex("master device", st.rdev);
  show("index", value(m, TIOCGPTN));
  show("locked", value(m, TIOCGPTLCK));
  name("master", m);
  directory();
  show("locked open", sys(NR_openat, AT_FDCWD, "/dev/pts/0", flags));
  show("initial poll", events(m, 7, 0));
  receive("initial read", m, 1);
  long peer = show("locked peer", ctl(m, TIOCGPTPEER, flags));
  if (peer >= 0) sys(NR_close, peer);
  show("bad pointer", ctl(m, TIOCSPTLCK, -1));
  int lock = 0;
  show("unlock", ctl(m, TIOCSPTLCK, &lock));
  show("unlocked", value(m, TIOCGPTLCK));
  long s = sys(NR_openat, AT_FDCWD, "/dev/pts/0", flags);
  if (s < 0) return show("slave", s);
  name("slave", s);
  sys(NR_fstat, s, &st);
  show_hex("slave device", st.rdev);
  show_oct("slave mode", st.mode);
  show("slave index", value(s, TIOCGPTN));
  show("slave lock", value(s, TIOCGPTLCK));
  show("slave peer", ctl(s, TIOCGPTPEER, flags));
  show("unknown", ctl(s, 0x54fe, 0));
  show("bad address", ctl(m, TCGETS, -1));
  show("truncate", sys(46, s, 0));
  show("seek", sys(NR_lseek, m));
  show("pread", sys(NR_pread64, s, &st, 1, 0));
  u64 size = 0x0001000200500018, got = 0;
  show("resize", ctl(m, TIOCSWINSZ, &size));
  show("size", ctl(s, TIOCGWINSZ, &got));
  yes("shared size", got == size);
  metadata(m, s);
  settings("master", m);
  settings("slave", s);
  sys(NR_close, s);
  receive("closed slave", m, 1);
  show("write without slave", sys(NR_write, m, "x", 1));
  while (value(m, FIONREAD) == 0) {}
  receive("echo without slave", m, 1);
  receive("after echo", m, 1);
  s = ctl(m, TIOCGPTPEER, flags);
  struct termios t = {0};
  ctl(m, TCGETS, &t);
  t.local = t.output = t.input = 0;
  show("set on master", ctl(m, TCSETSW, &t));
  settings("slave after master set", s);
  show("set on slave", ctl(s, TCSETSF, &t));
  settings("master after slave set", m);
  peer = ctl(m, TIOCGPTPEER, flags | O_CLOEXEC);
  show("peer cloexec", sys(NR_fcntl, peer, F_GETFD));
  show_oct("peer flags", sys(NR_fcntl, peer, F_GETFL));
  show("peer read fault", sys(NR_write, peer, -1, 1));
  show("peer input fault", ctl(peer, TCSETS2, -1));
  show("empty", events(s, 7, 0));
  long ep = sys(NR_epoll_create1, 0);
  u64 ev[2] = { 0x80000001, 4 };
  show("watch", sys(NR_epoll_ctl, ep, 1, s, ev));
  show("write", sys(NR_write, m, "a\r\0b", 4));
  show("edge", sys(NR_epoll_pwait, ep, ev, 1, -1, 0, 8));
  show("no edge", sys(NR_epoll_pwait, ep, ev, 1, 0, 0, 8));
  show("input", value(s, FIONREAD));
  show("outq", value(m, TIOCOUTQ));
  ev[0] = 0x80000004;
  sys(NR_epoll_ctl, ep, 1, m, ev);
  show("initial writable edge", sys(NR_epoll_pwait, ep, ev, 1, 0, 0, 8));
  receive("raw", peer, 8);
  show("writable after read", sys(NR_epoll_pwait, ep, ev, 1, 0, 0, 8));
  show("reply", sys(NR_write, s, "x\ny", 3));
  show("ready", events(m, 1, 1));
  sys(NR_close, s);
  show("one left", events(m, 7, 0));
  sys(NR_close, peer);
  show("last closed", events(m, 7, 0));
  receive("drain", m, 8);
  receive("after drain", m, 1);
  show("drained poll", events(m, 7, 0));
  show("close edge", sys(NR_epoll_pwait, ep, ev, 1, 0, 0, 8));
  s = ctl(m, TIOCGPTPEER, flags);
  sys(NR_close, s);
  show("second close edge", sys(NR_epoll_pwait, ep, ev, 1, 0, 0, 8));
  s = ctl(m, TIOCGPTPEER, flags);
  show("reopened", events(m, 7, 0));
  controls(m);
  controls(s);
  hangup(m, s);
  directory();
  show("gone", sys(NR_openat, AT_FDCWD, "/dev/pts/0", flags));
  show("hung poll", events(s, 7, 0));
  show("hung read", sys(NR_read, s, &got, 1));
  show("hung write", sys(NR_write, s, "a", 1));
  show("hung ioctl", ctl(s, TCGETS, &t));
  long again = sys(NR_openat, AT_FDCWD, "/dev/ptmx", flags);
  show("while slave open", value(again, TIOCGPTN));
  sys(NR_close, s);
  show("reused", value(sys(NR_openat, AT_FDCWD, "/dev/ptmx", flags), TIOCGPTN));
  return 0;
}
