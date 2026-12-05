// TCP_INFO and TCP_CORK of a stream socket of the internet family, as the kernel answers them on the loopback interface, where one process listens and
// connects. This program holds the cases of these two options in crates/linux/src/calls/sockets.rs and sockets_state.rs. A port number is never printed.
// TCP_INFO shows the length, the state and what a quiet loopback connection has none of; the other fields are measurements the layer leaves at zero.
#include "sys.h"

enum {
  NR_bind = 200, NR_listen = 201, NR_accept = 202,
  AF_INET = 2, SOCK_STREAM = 1,
  SOL_SOCKET = 1, SO_TYPE = 3,
  IPPROTO_TCP = 6, TCP_NODELAY = 1, TCP_CORK = 3, TCP_INFO = 11,
  SHUT_WR = 1,
};
struct sockaddr_in { u16 family; u16 port; u8 addr[4]; u8 zero[8]; };

static char buf[256];
static void res(long r) {
  static const char *const names[] = { [92] = "ENOPROTOOPT", [107] = "ENOTCONN" };
  u64 e = -(u64)r;
  if (r < 0 && e < sizeof names / sizeof names[0] && names[e]) say(names[e]); else result(r);
}
static long shw(const char *what, long r) {
  label(what);
  res(r);
  end();
  return r;
}
static void option(const char *what, long fd, int level, int opt) {
  int v = -1;
  u32 n = sizeof v;
  long r = sys(NR_getsockopt, fd, level, opt, &v, &n);
  label(what);
  res(r);
  if (r >= 0) say(" length "), num(n), say(" value "), num(v);
  end();
}
static long set(long fd, int level, int opt, int v) { return sys(NR_setsockopt, fd, level, opt, &v, 4); }

// The TCP_INFO of a socket: its length, its state, and what a quiet loopback connection has none of (no retransmission, no probe, no backoff, nothing
// unacknowledged, lost or retransmitted). The other fields are the kernel's measurements of the connection, which the layer leaves at zero.
static void tcp_info(const char *what, long fd, u32 length) {
  u32 info[128];
  memset(info, 0x55, sizeof info);
  u32 n = length;
  long r = sys(NR_getsockopt, fd, IPPROTO_TCP, TCP_INFO, info, &n);
  label(what);
  res(r);
  if (r < 0) {
    end();
    return;
  }
  say(" length ");
  num(n);
  if (n >= 4) {
    u8 *b = (u8 *)info;
    say(" state ");
    num(b[0]);
    say(" ca_state ");
    num(b[1]);
    say(" retransmits ");
    num(b[2]);
    say(" probes ");
    num(b[3]);
  }
  if (n >= 280) {
    u8 *b = (u8 *)info;
    say(" backoff ");
    num(b[4]);
    // The unacknowledged, selectively acknowledged, lost and retransmitted segments, the forward-acknowledged ones, and all the retransmissions.
    say(" counters");
    for (int i = 6; i <= 10; i++) say(" "), num(info[i]);
    say(" "), num(info[25]);
  }
  end();
}

int main(int argc, char **argv, char **envp) {
  (void)argc;
  (void)argv;
  (void)envp;
  long l = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  // TCP_CORK holds bytes back until it is cleared or a full segment is there: the layer and its hosts never hold bytes back, and keep the option as the
  // kernel does, apart from TCP_NODELAY.
  option("TCP_CORK", l, IPPROTO_TCP, TCP_CORK);
  shw("set TCP_CORK", set(l, IPPROTO_TCP, TCP_CORK, 1));
  option("TCP_CORK", l, IPPROTO_TCP, TCP_CORK);
  option("TCP_NODELAY after TCP_CORK", l, IPPROTO_TCP, TCP_NODELAY);
  shw("set TCP_CORK 5", set(l, IPPROTO_TCP, TCP_CORK, 5));
  option("TCP_CORK 5", l, IPPROTO_TCP, TCP_CORK);
  shw("set TCP_CORK with a length of 2", sys(NR_setsockopt, l, IPPROTO_TCP, TCP_CORK, buf, 2));
  shw("set TCP_CORK 0", set(l, IPPROTO_TCP, TCP_CORK, 0));
  option("TCP_CORK again", l, IPPROTO_TCP, TCP_CORK);
  shw("set TCP_CORK to be inherited", set(l, IPPROTO_TCP, TCP_CORK, 1));
  shw("set TCP_INFO", set(l, IPPROTO_TCP, TCP_INFO, 1));
  tcp_info("TCP_INFO of a socket that is not connected", l, 512);
  struct sockaddr_in at = { AF_INET, 0, { 127, 0, 0, 1 }, { 0 } };
  shw("bind", sys(NR_bind, l, &at, 16));
  shw("listen with a backlog of 1", sys(NR_listen, l, 1));
  struct sockaddr_in me = { 0 };
  u32 n = sizeof me;
  sys(NR_getsockname, l, &me, &n);
  long c = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  tcp_info("TCP_INFO of a new socket", c, 512);
  shw("connect", sys(NR_connect, c, &me, 16));
  long a = sys(NR_accept, l, 0, 0);
  option("TCP_CORK of the accepted socket", a, IPPROTO_TCP, TCP_CORK);
  option("TCP_CORK of the client", c, IPPROTO_TCP, TCP_CORK);
  tcp_info("TCP_INFO of the listener", l, 512);
  tcp_info("TCP_INFO of the client", c, 512);
  tcp_info("TCP_INFO of the accepted socket", a, 512);
  tcp_info("TCP_INFO with a length of 280", c, 280);
  tcp_info("TCP_INFO with a length of 1000", c, 1000);
  tcp_info("TCP_INFO with a length of 100", c, 100);
  tcp_info("TCP_INFO with a length of 4", c, 4);
  tcp_info("TCP_INFO with a length of 3", c, 3);
  tcp_info("TCP_INFO with a length of 0", c, 0);
  tcp_info("TCP_INFO with a negative length", c, (u32)-1);
  shw("shutdown of the writing of the client", sys(NR_shutdown, c, SHUT_WR));
  sleep_ms(100);   // the receiver of a FIN acknowledges it after a delay
  tcp_info("TCP_INFO of the half-closed client", c, 512);
  tcp_info("TCP_INFO of the accepted socket that was told", a, 512);
  shw("shutdown of the writing of the accepted socket", sys(NR_shutdown, a, SHUT_WR));
  sleep_ms(100);
  tcp_info("TCP_INFO of the client when both are done", c, 512);
  tcp_info("TCP_INFO of the accepted socket when both are done", a, 512);
  sys(NR_close, c);
  sys(NR_close, a);
  sys(NR_close, l);
  return 0;
}
