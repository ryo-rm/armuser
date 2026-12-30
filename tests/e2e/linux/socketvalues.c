#include "sys.h"

enum { NR_bind = 200, NR_listen = 201, NR_accept = 202, IP = 0, SOL = 1, TCP = 6, IPV6 = 41 };

static void get(int fd, int level, int opt, int size, const char *label) {
  int v = 0;
  long r = sys(NR_getsockopt, fd, level, opt, &v, &size);
  if (r) show(label, r);
  else { say(label); say(" = "); num(v); end(); }
  show("length", size);
}

static void set(int fd, int level, int opt, int v, int size, const char *label) {
  show(label, sys(NR_setsockopt, fd, level, opt, &v, size));
  get(fd, level, opt, size == 2 ? 2 : 4, "value");
}

int main(int argc, char **argv, char **envp) {
  int udp = sys(NR_socket, 2, 2), udp6 = sys(NR_socket, 10, 2);
  int server = sys(NR_socket, 2, 1), client = sys(NR_socket, 2, 1), tcp6 = sys(NR_socket, 10, 1);
  get(udp, IP, 20, 4, "original destination");
  get(udp6, IPV6, 74, 4, "original destination v6");
  get(udp6, IPV6, 66, 4, "receive traffic class");
  set(udp, IP, 33, 19, 1, "multicast ttl");
  set(udp, IP, 34, 0, 1, "multicast loop");
  set(udp, IP, 1, -1, 4, "tos");
  set(udp, IP, 1, 0, 0, "empty tos");
  set(udp, IP, 1, 257, 2, "short tos");
  set(udp, IP, 1, 256, 4, "large tos");
  set(client, IP, 1, -2, 4, "stream tos");
  u32 group[5] = { 0 };
  show("unicast", sys(NR_setsockopt, udp, IP, 35, group, 12));
  group[0] = 0x2ff;
  show("short join", sys(NR_setsockopt, tcp6, IPV6, 20, group, 19));
  show("stream leave", sys(NR_setsockopt, tcp6, IPV6, 21, group, 20));
  set(server, TCP, 7, -1, 4, "syn retries");
  set(server, TCP, 9, -1, 4, "defer accept");
  set(server, TCP, 18, -1, 4, "negative timeout");
  set(server, TCP, 18, 12345, 4, "user timeout");
  show("reno", sys(NR_setsockopt, server, TCP, 13, "reno", 4));
  get(server, SOL, 18, 4, "low water");
  set(server, SOL, 18, 100, 4, "set low water");
  struct { u16 family, port; u8 ip[4], pad[8]; } addr = { 2, 0, { 127, 0, 0, 1 }, { 0 } };
  u32 size = sizeof addr;
  if (sys(NR_bind, server, &addr, size) || sys(NR_listen, server, 1) || sys(NR_getsockname, server, &addr, &size)
      || sys(NR_connect, client, &addr, size)) return 1;
  int fd = sys(NR_accept, server);
  get(fd, TCP, 18, 4, "accepted timeout");
  get(fd, SOL, 18, 4, "accepted low water");
  char buf[16] = { 0 };
  size = sizeof buf;
  show("congestion", sys(NR_getsockopt, fd, TCP, 13, buf, &size));
  yes("inherited reno", same(buf, "reno"));
  sys(NR_write, client, "abcdefgh", 8);
  struct { int fd; u16 events, revents; } p = { fd, 1, 0 };
  struct timespec zero = { 0 };
  show("below threshold", sys(NR_ppoll, &p, 1, &zero));
  set(fd, SOL, 18, 0, 4, "zero low water");
  show("ready", sys(NR_ppoll, &p, 1, &zero));
  set(fd, SOL, 42, 0, 3, "short peek offset");
  set(fd, SOL, 42, 1, 4, "peek offset");
  show_text("peek", buf, sys(NR_recvfrom, fd, buf, 2, 2));
  show_text("next", buf, sys(NR_recvfrom, fd, buf, 2, 2));
  show("consume", sys(NR_read, fd, buf, 3));
  get(fd, SOL, 42, 4, "offset after read");
  long base = sys(NR_mmap, 0, 8192, 3, 0x22, -1, 0);
  if (base < 0 || sys(NR_munmap, base + 4096, 4096)) return 3;
  long vec[] = { base + 4095, 4096 };
  long msg[] = { 0, 0, (long)vec, 1, 0, 0, 0 };
  show("partial send", sys(NR_sendmsg, client, msg, 0));
  int pair[2];
  if (sys(NR_socketpair, 1, 1, 0, pair)) return 2;
  set(pair[0], SOL, 18, -1, 4, "local negative low water");
  set(pair[0], SOL, 18, 100, 4, "local low water");
  return 0;
}
