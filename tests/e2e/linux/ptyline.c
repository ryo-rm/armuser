#include "pty.h"

enum {
  PARMRK = 8, IUCLC = 512, OLCUC = 2, XTABS = 0x1800, ECHOE = 16, ECHOPRT = 1024, ECHOKE = 2048, EXTPROC = 0x10000,
  ISTRIP = 32, INLCR = 64, IGNCR = 128, ICRNL = 256, IXON = 1024, IUTF8 = 16384,
  OPOST = 1, ONLCR = 4, OCRNL = 8, ONOCR = 16, ONLRET = 32,
  ISIG = 1, ICANON = 2, ECHO = 8, ECHOCTL = 512, ECHOK = 32, ECHONL = 64, NOFLSH = 128, IEXTEN = 32768,
  NR_sched_yield = 124, VTIME = 5, VMIN = 6, VEOL = 11,
};

static long m, s;
static struct termios t;
#define send(fd, str) sys(NR_write, fd, str, sizeof(str) - 1)

static void apply(void) {
  if (ctl(s, TCSETS, &t)) quit(2);
}

static char data[60000];

static long take(long fd, long count) {
  long got = 0;
  while (got < count) {
    long n = sys(NR_read, fd, data + got, count - got);
    if (n <= 0) break;
    got += n;
  }
  return got;
}

// Drain concurrently. Verify the boundaries too, so a retried vector cannot
// duplicate the first element or lose part of the second.
static void transfer(long from, long to, long size, int vector) {
  for (long i = 0; i < size; i++) data[i] = i % 251;
  long pid = fork();
  if (!pid) {
    long count = take(to, size);
    if (count != size) quit(1);
    for (long i = 0; i < size; i++)
      if (data[i] != i % 251) quit(2);
    quit(0);
  }
  if (pid < 0) quit(3);
  struct { char *base; long len; } parts[] = {{data, size - 4}, {data + size - 4, 4}};
  long n = vector ? sys(NR_writev, from, parts, 2) : sys(NR_write, from, data, size);
  show(vector ? "blocking vector" : from == m ? "blocking master" : "blocking slave", n);
  if (n != size) sys(NR_kill, pid, SIGKILL);
  int status = -1;
  sys(NR_wait4, pid, &status, 0, 0);
  yes("delivered in order", !status);
  ctl(m, TCFLSH, 0);
  ctl(s, TCFLSH, 0);
}

// Read through the marker, even if a conversion lost bytes.
static long through_marker(void) {
  long got = 0;
  while (got < (long)sizeof data) {
    long n = sys(NR_read, m, data + got, sizeof data - got);
    if (n <= 0) break;
    got += n;
    if (data[got - 1] == '!') break;
  }
  return got;
}

static void pressure(void) {
  struct termios saved = t;
  t.input = t.output = t.local = 0;
  apply();
  transfer(s, m, 30000, 0);
  transfer(m, s, 60000, 0);
  transfer(s, m, 9004, 1);
  transfer(s, m, 4100, 1);
  transfer(s, m, 8196, 1);
  sys(NR_fcntl, m, F_SETFL, O_NONBLOCK);
  long n = sys(NR_write, m, data, sizeof data);
  yes("bounded pending input", n > 4095 && n < (long)sizeof data);
  show("drained pending", take(s, n) == n);
  sys(NR_fcntl, m, F_SETFL, 0);
  t = saved;
  apply();
  memset(data, '.', 8191);
  data[8191] = '\n';
  long pid = fork();
  if (!pid) {
    show("converted at boundary", sys(NR_write, s, data, 8192));
    send(s, "!");
    quit(0);
  }
  n = through_marker();
  sys(NR_wait4, pid, 0, 0, 0);
  show("converted size", n);
  if (n >= 4) show_text("converted tail", data + n - 4, 4);
  memset(data, 1, 3000);
  data[3000] = '\n';
  sys(NR_write, m, data, 3001);
  show("large line", sys(NR_read, s, data, sizeof data));
  send(s, "!");
  n = through_marker();
  show("expanded echo", n);
  if (n >= 5) show_text("echo tail", data + n - 5, 5);
  memset(data, '.', 4096);
  sys(NR_fcntl, s, F_SETFL, O_NONBLOCK);
  long filled = 0;
  while ((n = sys(NR_write, s, data, 4096)) > 0) filled += n;
  show("full", n);
  send(m, "typed\n");
  events(s, 1, 1);
  receive("behind backlog", s, 16);
  yes("drain backlog", filled <= (long)sizeof data && take(m, filled) == filled);
  // The kernel can release the echo on drain or on the next input.
  // Check the combined stream through a marker written by the slave.
  send(m, "q\n");
  events(s, 1, 1);
  receive("next", s, 16);
  send(s, "!");
  n = through_marker();
  show_text("deferred echo", data, n);
  sys(NR_fcntl, s, F_SETFL, 0);
}

static void editing(void) {
  struct termios saved = t;
  t.input |= IUTF8;
  t.cc[16] = '|';
  apply();
  send(m, "abc\022d|");
  receive("reprint and VEOL2", s, 32);
  receive("reprint echo", m, 64);
  send(m, "x caf\303\251x\027!\n");
  receive("word with accent", s, 32);
  receive("word echo", m, 64);
  send(m, "a\026\nb\001\177\t\t\177\n");
  receive("quoted newline", s, 32);
  receive("control and tab widths", m, 64);
  send(m, "\200\025b\n");
  receive("kill orphan continuation", s, 32);
  receive("orphan echo", m, 64);
  send(m, "abc");
  receive("prefix", m, 3);
  send(s, "X");
  receive("intervening output", m, 1);
  send(m, "\t\177\n");
  receive("after intervening output", s, 32);
  receive("tab after output", m, 32);
  t.local &= ~ECHOKE;
  apply();
  send(m, "abc\025z\n");
  receive("kill without ECHOKE", s, 32);
  receive("kill fallback", m, 64);
  t.local = saved.local & ~ECHOE;
  apply();
  send(m, "abc def\027x\177\025z\n");
  receive("erase without ECHOE", s, 32);
  receive("word fallback", m, 64);
  t.local = saved.local & ~ECHOCTL;
  apply();
  send(m, "a\001\177\177b\n");
  receive("control width", s, 32);
  receive("without ECHOCTL", m, 64);
  t.local = ICANON | ECHONL | IEXTEN;
  apply();
  send(m, "a\026\nb\n");
  receive("literal line", s, 32);
  receive("ECHONL only", m, 32);
  // Wait for the discipline to consume the hidden character before
  // changing ECHO, using the packet notification of the following STOP.
  int on = 1, off = 0;
  ctl(m, TIOCPKT, &on);
  send(m, "a\023");
  receive("hidden stop", m, 1);
  send(m, "\021");
  receive("hidden start", m, 1);
  ctl(m, TIOCPKT, &off);
  t = saved;
  t.output = 0;
  apply();
  send(m, "\177q\t\177\n");
  receive("hidden input", s, 32);
  receive("erase without OPOST", m, 64);
  t = saved;
  t.output |= XTABS | OLCUC;
  t.input |= IUCLC | PARMRK;
  t.local |= ECHOPRT;
  apply();
  send(s, "a\tb\t\n");
  receive("XTABS and OLCUC", m, 64);
  send(m, "ABC\177\177D\377\n");
  receive("IUCLC and PARMRK", s, 32);
  receive("ECHOPRT", m, 64);
  t = saved;
  t.cc[0] = '\r';
  apply();
  send(m, "ab\rcd\n");
  receive("signal before ICRNL", s, 32);
  receive("signal echo", m, 64);
  for (int i = 0; i < 2; i++) {
    send(m, "\026");
    receive("quote", m, 8);
    if (i) ctl(s, TCSETSF, &t);
    else ctl(s, TCFLSH, 0);
    send(m, "\177z\n");
    receive("quoted after flush", s, 32);
    receive("after flush echo", m, 32);
  }
  send(m, "ab\004cd\n\004");
  receive("before switch", m, 32);
  t.local = ECHO | ECHOCTL;
  apply();
  show("EOF count after switch", value(s, FIONREAD));
  receive("raw EOF marks", s, 32);
  send(m, "a\n");
  receive("raw newline", s, 32);
  receive("raw echo", m, 32);
  t = saved;
  apply();
  ctl(m, TIOCPKT, &on);
  send(m, "x\003");
  receive("interrupt status", m, 1);
  receive("interrupt data", m, 8);
  t.local |= EXTPROC;
  apply();
  receive("EXTPROC on", m, 1);
  send(m, "a\177\003b\n");
  receive("external input", s, 32);
  t = saved;
  apply();
  receive("EXTPROC off", m, 1);
  ctl(m, TIOCPKT, &off);
}

static void flow(void) {
  int on = 1, off = 0;
  sys(NR_fcntl, s, F_SETFL, O_NONBLOCK);
  ctl(m, TIOCPKT, &on);
  show("bad TCXONC", ctl(s, 0x540a, 4));
  show("suspend", ctl(s, 0x540a, 0));
  receive("stop", m, 1);
  show("suspended write", send(s, "q"));
  show("writable", events(s, 4, 0));
  show("resume", ctl(s, 0x540a, 1));
  receive("start", m, 1);
  send(m, "\023");
  receive("IXON stop", m, 1);
  show("IXON write", send(s, "q"));
  send(m, "\021");
  receive("IXON restart", m, 1);
  ctl(m, TIOCPKT, &off);
  for (int i = 2; i <= 3; i++) {
    show("send control", ctl(s, 0x540a, i));
    receive("character", m, 1);
  }
  send(m, "a\023b\021\n");
  events(s, 1, 1);
  receive("IXON", s, 16);
  receive("IXON echo", m, 16);
  sys(NR_fcntl, s, F_SETFL, 0);
}

static void canonical(void) {
  send(m, "ab\177c");
  events(m, 1, 1);
  show("incomplete", events(s, 1, 0));
  show("held", value(s, FIONREAD));
  send(m, "\r");
  receive("line", s, 32);
  events(m, 1, 1);
  receive("erase echo", m, 64);
  send(m, "xyz\025b\001\n");
  receive("kill", s, 32);
  receive("kill and control echo", m, 64);
  t.local = ICANON | ECHONL | IEXTEN;
  t.input = ISTRIP | ICRNL | IGNCR;
  t.cc[VEOL] = ';';
  apply();
  send(m, "\301\rB;c\n");
  receive("strip and ignore", s, 32);
  receive("next line", s, 32);
  receive("newline only", m, 32);
  t.local = ICANON | IEXTEN;
  t.input = INLCR | ICRNL | IUTF8;
  apply();
  send(m, "a\n\303\251\177\r");
  receive("swap and erase", s, 32);
  send(m, "\201\177\r");
  receive("no UTF-8 lead byte", s, 32);
  send(m, "keep-word!  \027\004");
  receive("word and EOF", s, 32);
  send(m, "\004");
  show("EOF poll", events(s, 1, 1));
  show("EOF count", value(s, FIONREAD));
  show("empty EOF", sys(NR_read, s, &t, 1));
  t.input = ICRNL;
  t.local = ICANON | ECHO | ECHOK;
  apply();
  send(m, "ab\025z\n");
  receive("ECHOK", s, 32);
  receive("kill echo", m, 32);
  t.local = ICANON | ISIG | ECHO | ECHOCTL;
  apply();
  send(m, "discard\003keep\n");
  receive("interrupt", s, 32);
  receive("interrupt echo", m, 32);
  t.local = ICANON | ISIG | NOFLSH;
  apply();
  send(m, "stay\034\032!\n");
  receive("no flush", s, 32);
  static char buf[5000];
  memset(buf, 'q', sizeof buf);
  buf[4999] = '\n';
  show("long write", sys(NR_write, m, buf, sizeof buf));
  show("long line", sys(NR_read, s, buf, sizeof buf));
}

static void newlines(void) {
  t.local = ECHO | ECHOCTL;
  t.input = ICRNL;
  t.output = OPOST | ONLCR;
  t.cc[VMIN] = 2;
  t.cc[VTIME] = 0;
  apply();
  send(m, "\r\n");
  receive("mapped and typed newline", s, 2);
  receive("noncanonical echo", m, 4);
}

static void raw(void) {
  t.local = t.input = 0;
  t.output = OPOST | ONOCR | ONLRET;
  t.cc[VMIN] = t.cc[VTIME] = 0;
  apply();
  send(s, "\rA\r\rB\n\rC");
  receive("column", m, 32);
  t.output = OPOST | OCRNL | ONLCR;
  apply();
  send(s, "a\rb\n");
  receive("output", m, 32);
  char buf[8];
  show("immediate", sys(NR_read, s, buf, 8));
  t.cc[VTIME] = 1;
  apply();
  show("timeout", sys(NR_read, s, buf, 8));
  t.cc[VMIN] = 3;
  apply();
  send(m, "hi");
  show("timed poll", events(s, 1, 1));
  receive("interbyte timeout", s, 8);
  t.cc[VTIME] = 0;
  apply();
  send(m, "ab");
  receive("short request", s, 1);
  show("below minimum", events(s, 1, 0));
  sys(NR_fcntl, s, F_SETFL, O_NONBLOCK);
  receive("nonblocking", s, 4);
  receive("empty", s, 4);
  sys(NR_fcntl, s, F_SETFL, 0);
  send(m, "abc");
  show("at minimum", events(s, 1, 1));
  receive("minimum", s, 8);
  for (int min = 0; min <= 1; min++) {
    int reader = fork();
    if (!reader) {
      receive("minimum at entry", s, 3);
      quit(0);
    }
    wait_blocked(reader);
    t.cc[VMIN] = min;
    apply();
    if (min) send(m, "a");
    sys(NR_sched_yield);
    if (min) send(m, "bc");
    else send(m, "abc");
    sys(NR_wait4, reader, 0, 0, 0);
    ctl(s, TCFLSH, 0);
    t.cc[VMIN] = 3;
    apply();
  }
  send(m, "xyz");
  events(s, 1, 1);
  t.local = ICANON;
  apply();
  receive("pending on canonical switch", s, 8);
  t.local = 0;
  apply();
  send(m, "xyz");
  events(s, 1, 1);
  show("flush on set", ctl(m, TCSETSF2, &t));
  show("left", value(s, FIONREAD));
  static char large[4100];
  memset(large, 'x', sizeof large);
  show("raw write", sys(NR_write, m, large, sizeof large));
  while (value(s, FIONREAD) < 4095) {}
  show("raw queued", value(s, FIONREAD));
  t.local = ICANON;
  apply();
  send(m, "\177");
  show("committed", sys(NR_read, s, large, sizeof large));
  send(m, "\n");
  receive("next record", s, 16);
  t.local = 0;
  apply();
}

static void packets(void) {
  int on = 1, off = 0;
  show("packet on slave", ctl(s, TIOCPKT, &on));
  show("get on slave", value(s, TIOCGPKT));
  show("packet", ctl(m, TIOCPKT, &on));
  show("enabled", value(m, TIOCGPKT));
  send(s, "out");
  events(m, 1, 1);
  show("data count", value(m, FIONREAD));
  receive("header", m, 1);
  receive("data", m, 16);
  send(m, "xyz");
  events(s, 1, 1);
  show("flush input", ctl(s, TCFLSH, 0));
  show("flushed", value(s, FIONREAD));
  show("status poll", events(m, 7, 0));
  u64 except = bit(m + 1);
  struct timespec zero = {0};
  show("packet exception", sys(NR_pselect6, m + 1, 0, 0, &except, &zero, 0));
  receive("flush read", m, 16);
  show("status cleared", events(m, 3, 0));
  show("flush output", ctl(s, TCFLSH, 1));
  receive("flush write", m, 16);
  show("both", ctl(s, TCFLSH, 2));
  receive("combined", m, 16);
  show("invalid", ctl(s, TCFLSH, 3));
  t.input |= IXON;
  show("set2", ctl(s, TCSETSW2, &t));
  u8 status = 0;
  show("standard stop", sys(NR_read, m, &status, 1) == 1 ? status : -1);
  t.input = 0;
  show("set2 now", ctl(s, TCSETS2, &t));
  receive("no stop", m, 16);
  show("disable", ctl(m, TIOCPKT, &off));
  show("disabled", value(m, TIOCGPKT));
  send(s, "bye");
  events(m, 1, 1);
  show("flush after delivery", ctl(s, TCFLSH, 1));
  show("delivered", value(m, FIONREAD));
  show("master flush", ctl(m, TCFLSH, 0));
  show("output remaining", value(m, FIONREAD));
}

int main(int argc, char **argv, char **envp) {
  int zero = 0;
  m = sys(NR_openat, AT_FDCWD, "/dev/ptmx", O_RDWR | O_NOCTTY);
  if (ctl(m, TIOCSPTLCK, &zero)) return 1;
  s = ctl(m, TIOCGPTPEER, O_RDWR | O_NOCTTY);
  if (ctl(s, TCGETS2, &t)) return 1;
  editing();
  flow();
  pressure();
  canonical();
  raw();
  packets();
  newlines();
  return 0;
}
