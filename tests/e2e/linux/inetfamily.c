#include "sys.h"

enum { NR_bind = 200, NR_listen = 201, NR_accept = 202, IP = 0, IPV6 = 41, STREAM = 1, INET = 2, INET6 = 10, UDP = 2 };
struct addr { u16 family, port; u32 flow; u8 ip[16]; u32 scope; };

static void traffic(int family, int type) {
  static const int ip[] = { 6, 7, 8, 11, 12, 13, 18, 20, 23, 25, 26, 49 };
  static const int ipv6[] = { 25, 49, 51, 66, 74 };
  const int *opts = family == INET ? ip : ipv6;
  int count = (family == INET ? sizeof ip : sizeof ipv6) / sizeof *opts;
  int level = family == INET ? IP : IPV6;
  int server = sys(NR_socket, family, type), n = family == INET ? 16 : 28;
  u8 addr[28] = { family, [23] = 1 };
  u8 outside[28] = { family, [8] = 0x20, [9] = 1, [10] = 0xd, [11] = 0xb8, [23] = 1 };
  if (family == INET) {
    addr[4] = 127, addr[7] = 1;
    outside[4] = 192, outside[6] = 2, outside[7] = 1;
  }
  if (sys(NR_bind, server, addr, n) || sys(NR_getsockname, server, addr, &n) || (type == STREAM && sys(NR_listen, server, 1))) quit(6);
  for (int i = 0; i < count; i++) {
    int opt = opts[i], value = !(level == IP && opt == 49);
    if (level == IP && opt == 25 && type == STREAM) continue;
    int fd = sys(NR_socket, family, type);
    say(type == UDP ? "udp " : "tcp "); num(level); say("/"); num(opt);
    say(" set "); num(sys(NR_setsockopt, fd, level, opt, &value, 4));
    if (type == UDP) {
      // Port zero tests an outside destination without needing a route.
      say(" outside port zero "); num(sys(NR_sendto, fd, "a", 1, 0, outside, n));
      say(" sendto "); num(sys(NR_sendto, fd, "a", 1, 0, addr, n));
    }
    long connected = sys(NR_connect, fd, addr, n);
    say(" connect "); num(connected);
    say(" send "); num(sys(NR_sendto, fd, "b", 1, 0x4000, 0, 0));
    end();
    if (type == STREAM && !connected) sys(NR_close, sys(NR_accept, server));
    sys(NR_close, fd);
  }
  sys(NR_close, server);
}

int main(int argc, char **argv, char **envp) {
  struct addr v6 = { .family = INET6, .ip = { [15] = 1 } };
  struct addr mapped = { .family = INET6, .ip = { [10] = 255, 255, 127, 0, 0, 1 } };
  struct addr any = { .family = INET }, out, unspec = { 0 };
  int fd = sys(NR_socket, INET, UDP), len = sizeof out;
  show("bind unspecified", sys(NR_bind, fd, &unspec, 16));
  show("zero port", sys(NR_connect, fd, &any, 16));
  show("peer", sys(NR_getpeername, fd, &out, &len));
  show("disconnect", sys(NR_connect, fd, &unspec, 16));
  sys(NR_getsockname, fd, &out, &len);
  show("port after disconnect", out.port);
  fd = sys(NR_socket, INET6, UDP);
  mapped.port = 1234;
  show("mapped connect", sys(NR_connect, fd, &mapped, sizeof mapped));
  v6.port = 1234;
  show("native send", sys(NR_sendto, fd, "x", 1, 0, &v6, sizeof v6));
  fd = sys(NR_socket, INET6, UDP);
  show("connect native", sys(NR_connect, fd, &v6, sizeof v6));
  show("reconnect mapped", sys(NR_connect, fd, &mapped, sizeof mapped));
  show("send native", sys(NR_sendto, fd, "x", 1, 0, &v6, sizeof v6));
  mapped.port = v6.port = 0;
  for (int family = 2; family <= 10; family += 8) {
    for (int type = 1; type <= 2; type++) {
      for (int i = 0; i < 2; i++) {
        fd = sys(NR_socket, family, type);
        unspec.flow = i ? 0x0100007f : 0;
        show("unspecified bind", sys(NR_bind, fd, &unspec, family == 2 ? 16 : 28));
        struct { int fd; u16 events, revents; } p = { fd, 0x3ff, 0 };
        struct timespec zero = { 0 };
        sys(NR_ppoll, &p, 1, &zero);
        show("poll", p.revents);
        sys(NR_close, fd);
      }
    }
  }
  struct addr dest = { .family = INET6, .port = 1234 };
  fd = sys(NR_socket, INET6, UDP);
  show("bind mapped", sys(NR_bind, fd, &mapped, sizeof mapped));
  show("send any", sys(NR_sendto, fd, "x", 1, 0, &dest, sizeof dest));
  show("connect any", sys(NR_connect, fd, &dest, sizeof dest));
  for (int type = 1; type <= 2; type++) {
    for (int i = 0; i < 2; i++) {
      struct addr local = i ? mapped : v6, remote = i ? v6 : mapped;
      fd = sys(NR_socket, INET6, type);
      if (sys(NR_bind, fd, &local, sizeof local)) return 1;
      show("cross family connect", sys(NR_connect, fd, &remote, sizeof remote));
      if (type == UDP) {
        remote.port = 1234;
        show("cross family send", sys(NR_sendto, fd, "x", 1, 0, &remote, sizeof remote));
      }
      sys(NR_close, fd);
    }
  }
  traffic(INET, STREAM);
  traffic(INET, UDP);
  traffic(INET6, STREAM);
  traffic(INET6, UDP);
  return 0;
}
