#include "sys.h"

enum { IP = 0, SOL = 1, TCP = 6, IPV6 = 41, STREAM = 1, UDP = 2 };

static void options(int family, int type) {
  int fd = sys(NR_socket, family, type);

  int one = 1, zero = 0;
  for (int opt = 0; opt <= 80; opt++) {
    int v = 0, n = 2;
    if (opt != 1 && opt != 2 && (opt < 6 || opt > 8) && (opt < 10 || opt > 13) && opt != 15 &&
        (opt < 18 || opt > 20) && (opt < 23 || opt > 26) && opt != 33 && opt != 34 && opt != 49) continue;
    num(opt); say(" "); num(sys(NR_setsockopt, fd, IP, opt, &zero, 0));
    say(" "); num(sys(NR_setsockopt, fd, IP, opt, &one, 1));
    say(" "); num(sys(NR_getsockopt, fd, IP, opt, &v, &n)); say(" "); num(n); end();
    sys(NR_setsockopt, fd, IP, opt, &zero, 4);
  }
  if (family == 10) {
    for (int opt = 0; opt <= 80; opt++) {
      if (opt != 49 && opt != 66 && opt != 74) continue;
      show("receive v6", sys(NR_setsockopt, fd, IPV6, opt, &one, 4));
    }
  }
  int ranged[] = { 1, 2, 10, 33, 34, 49, 16, 18, 19, 23, 67 };
  int values[] = { -2, -1, 0, 1, 2, 5, 6, 255, 256 };
  for (int i = 0; i < (family == 2 ? 6 : 11); i++) {
    int level = i < 6 ? IP : IPV6;
    num(ranged[i]);
    for (int j = 0; j < 9; j++) {
      int r = sys(NR_setsockopt, fd, level, ranged[i], &values[j], 4);
      int v = 0, n = 4;
      if (!r) r = sys(NR_getsockopt, fd, level, ranged[i], &v, &n);
      say(" "); num(r ? r : v);
    }
    end();
  }
  int marks[] = { -1, 0, 1, 2, 8191, 8192, 8193, 65537, 2147483647 };
  for (int k = 0; k < 3; k++) {
    int size = k == 1 ? 8192 : 1;
    if (k) sys(NR_setsockopt, fd, SOL, 8, &size, 4);
    for (int i = 0; i < 9; i++) {
      int v = 0, n = 4;
      sys(NR_setsockopt, fd, SOL, 18, &marks[i], 4);
      sys(NR_getsockopt, fd, SOL, 18, &v, &n);
      show("low", v);
    }
  }
  sys(NR_close, fd);
}

static void inherited(int family) {
  int fd = sys(NR_socket, family, STREAM), client = sys(NR_socket, family, STREAM);
  struct { int level, opt, val; } settings[] = {
    { IP, 1, 16 }, { IP, 2, 99 }, { IP, 10, 2 }, { IP, 15, 1 }, { IP, 24, 1 },
    { SOL, 5, 1 }, { SOL, 6, 1 }, { SOL, 10, 1 }, { SOL, 12, 4 }, { SOL, 15, 1 },
    { SOL, 18, 5 }, { SOL, 20, 1 }, { SOL, 21, 1 }, { SOL, 36, 7 }, { SOL, 42, 3 }, { SOL, 46, 12 },
    { TCP, 2, 1000 }, { TCP, 7, 4 }, { TCP, 8, 47 }, { TCP, 16, 1 }, { TCP, 18, 300 }, { TCP, 25, 77 }, { TCP, 30, 1 },
    { IPV6, 16, 22 }, { IPV6, 67, 16 },
  };
  int count = sizeof settings / sizeof settings[0] - (family == 2 ? 2 : 0);
  for (int i = 0; i < count; i++) {
    long v[] = { settings[i].val, 0 };
    show("set", sys(NR_setsockopt, fd, settings[i].level, settings[i].opt, v, 16));
  }
  u8 addr[28] = { family, 0, 0, 0, 127, 0, 0, 1, [23] = 1 };
  int n = family == 2 ? 16 : 28;
  if (sys(200, fd, addr, n) || sys(201, fd, 1) || sys(NR_getsockname, fd, addr, &n) || sys(NR_connect, client, addr, n)) quit(2);
  int peer = sys(202, fd);
  struct { int fd; u16 events, revents; } p = { peer, 0x3ff, 0 };
  struct timespec zero = { 0 };
  sys(NR_ppoll, &p, 1, &zero);
  show("connected poll", p.revents);
  for (int i = 0; i < count; i++) {
    long v[2] = { 0 };
    n = sizeof v;
    int r = sys(NR_getsockopt, peer, settings[i].level, settings[i].opt, v, &n);
    num(settings[i].level); say("/"); num(settings[i].opt); say(" ");
    if (settings[i].level == SOL && (settings[i].opt == 20 || settings[i].opt == 21)) num(!r && v[0] == settings[i].val);
    else num(r ? r : v[0]);
    end();
  }
  sys(NR_close, peer);
  sys(NR_close, fd);
  sys(NR_close, client);
}

static void local_inheritance(int type) {
  int fd = sys(NR_socket, 1, type), client = sys(NR_socket, 1, type);
  u8 addr[] = { 1, 0, 0, 'l', 'o', 'c', 'a', 'l', type };
  int opts[] = { 16, 18, 34, 42 }, value = 3;
  for (int i = 0; i < 4; i++) show("local set", sys(NR_setsockopt, fd, SOL, opts[i], &value, 4));
  if (sys(200, fd, addr, sizeof addr) || sys(201, fd, 1) || sys(NR_connect, client, addr, sizeof addr)) quit(5);
  int peer = sys(202, fd);
  for (int i = 0; i < 4; i++) {
    int n = 4, v = 0;
    int r = sys(NR_getsockopt, peer, SOL, opts[i], &v, &n);
    num(opts[i]); say(" "); num(r ? r : v); end();
  }
  sys(NR_close, peer);
  sys(NR_close, fd);
  sys(NR_close, client);
}

static void offsets(int family, int type) {
  int pair[2];
  if (family == 1) {
    if (sys(NR_socketpair, 1, type, 0, pair)) quit(3);
  } else {
    pair[0] = sys(NR_socket, family, UDP);
    pair[1] = sys(NR_socket, family, UDP);
    u8 addr[28] = { family, 0, 0, 0, 127, 0, 0, 1, [23] = 1 };
    int n = family == 2 ? 16 : 28;
    if (sys(200, pair[0], addr, n) || sys(NR_getsockname, pair[0], addr, &n) || sys(NR_connect, pair[1], addr, n)) quit(4);
  }
  if (family != 1) {
    int opts[] = { 6, 7, 8, 12, 13, 18, 20, 23, 25, 26, 49, 51, 66, 74 }, one = 1, ttl = 77, tos = 16;
    for (int i = family == 2 ? 0 : 10; i < (family == 2 ? 10 : 14); i++) {
      show("ancillary", sys(NR_setsockopt, pair[0], family == 2 ? IP : IPV6, opts[i], &one, 4));
    }
    sys(NR_setsockopt, pair[1], family == 2 ? IP : IPV6, family == 2 ? 2 : 16, &ttl, 4);
    sys(NR_setsockopt, pair[1], family == 2 ? IP : IPV6, family == 2 ? 1 : 67, &tos, 4);
    sys(NR_write, pair[1], "x", 1);
    long control[32] = { 0 }, msg[] = { 0, 0, 0, 0, (long)control, sizeof control, 0 };
    show("recvmsg", sys(NR_recvmsg, pair[0], msg, 64));
    for (int i = 0; i + 16 <= msg[5] && i + 16 <= (int)sizeof control;) {
      long n = control[i/8];
      if (n < 16 || n > (long)sizeof control - i) break;
      int kind = control[i/8+1] >> 32;
      num(kind); say(" "); num(n);
      if (kind == 1 || kind == 2 || kind == 52 || kind == 67) { say(" "); num(control[i/8+2] & 255); }
      end();
      i += (n + 7) & ~7;
    }
  }
  int off = 1;
  show("offset", sys(NR_setsockopt, pair[0], SOL, 42, &off, 4));
  sys(NR_write, pair[1], "abc", 3);
  sys(NR_write, pair[1], "defg", 4);
  struct { int fd; u16 events, revents; } p = { pair[0], 0x3ff, 0 };
  struct timespec zero = { 0 };
  sys(NR_ppoll, &p, 1, &zero);
  show("poll", p.revents);
  for (int i = 0; i < 5; i++) {
    char buf[4];
    int n = 4;
    int got = sys(NR_recvfrom, pair[0], buf, 2, i == 2 ? 64 : 66);
    show("receive", got);
    for (int j = 0; j < got && j < 2; j++) show("byte", buf[j]);
    show("get", sys(NR_getsockopt, pair[0], SOL, 42, &off, &n));
    show("position", off);
  }
  sys(NR_close, pair[0]);
  sys(NR_close, pair[1]);
}

int main(int argc, char **argv, char **envp) {
  for (int family = 2; family <= 10; family += 8) {
    options(family, STREAM);
    options(family, UDP);
    inherited(family);
    offsets(family, UDP);
  }
  local_inheritance(STREAM);
  local_inheritance(5);
  offsets(1, STREAM);
  offsets(1, UDP);
  offsets(1, 5);
  return 0;
}
