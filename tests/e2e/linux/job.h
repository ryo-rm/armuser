#include "sys.h"
enum { CONT = 18, STOPPED = 2, CONTINUED = 8, PEEK = 0x1000000, tgkill = 131 };

static void check(int ok) {
  if (!ok) quit(99);
}
static void send(long pid, int sig) {
  check(pid > 0 && sys(NR_kill, pid, sig) == 0);
}
static int status(long pid, int flags) {
  int word = 0;
  long r = sys(NR_wait4, pid, &word, flags);
  check(r == pid || (r == 0 && (flags & WNOHANG)));
  return word;
}
static int info(int selector, long id, int flags) {
  int si[32] = {0};
  check(sys(NR_waitid, selector, id, si, flags) == 0);
  if (!si[0]) return 0;
  check(si[0] == SIGCHLD && si[4] > 0 && si[5] == sys(NR_getuid));
  return si[2] * 100 + si[6];
}
static void peek(long pid, int flags) {
  int code = info(1, pid, flags | PEEK | WNOHANG);
  say(" "); num(code / 100); say("/"); num(code % 100);
}
static void token(int fd) {
  check(sys(NR_write, fd, "x", 1) == 1);
}
static void take_token(int fd) {
  char b;
  check(sys(NR_read, fd, &b, 1) == 1 && b == 'x');
}
static long gated(int gate[2]) {
  check(sys(NR_pipe2, gate) == 0);
  long child = fork();
  check(child >= 0);
  if (!child) {
    take_token(gate[0]);
    quit(7);
  }
  return child;
}

static int decimal(char *out, long v) {
  int n = v >= 10 ? decimal(out, v / 10) : 0;
  out[n] = (char)('0' + v % 10);
  return n + 1;
}
static long proc(long pid, long tid, const char *file, char *buf, long size) {
  char path[64] = "/proc/";
  int at = 6 + decimal(path + 6, pid);
  if (tid) {
    memcpy(path + at, "/task/", 6);
    at += 6;
    at += decimal(path + at, tid);
  }
  memcpy(path + at, file, len(file) + 1);
  long fd = sys(NR_openat, AT_FDCWD, path);
  check(fd >= 0);
  long n = sys(NR_read, fd, buf, size);
  sys(NR_close, fd);
  check(n > 0);
  return n;
}
static char state(long pid, long tid) {
  char buf[512];
  long n = proc(pid, tid, "/stat", buf, sizeof buf);
  for (long i = n - 3; i > 0; i--) if (buf[i] == ')') return buf[i + 2];
  quit(98);
  return 0;
}
static void until(long pid, long tid, char want) {
  for (;;) {
    char got = state(pid, tid);
    if (got == want) return;
    check(got != 'Z' && got != 'X');
    sys(124);
  }
}
static int contains(const char *buf, long n, const char *word) {
  for (long i = 0; i < n; i++) {
    long j = 0;
    while (word[j] && i+j < n && buf[i+j] == word[j]) j++;
    if (!word[j]) return 1;
  }
  return 0;
}
static int has_status(long pid, const char *word) {
  char buf[4096];
  long n = proc(pid, 0, "/status", buf, sizeof buf);
  return contains(buf, n, word);
}
