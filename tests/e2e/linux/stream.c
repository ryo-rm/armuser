// What the client of a stream connection sees of its peer, as the kernel answers it: a port nobody listens at, an exchange with a half-close, a peer
// that resets the connection, a connect that does not wait, and an address that no route leads to. Without an argument the program is its own peer: a child that listens on the
// loopback address and plays the script below. That is what the kernel recorded, and what the layer answers alone, with a connection of the run.
// With the argument "outside" the program has no child and connects to 192.0.2.1 (a network reserved for documentation), where the embedder
// puts a server that plays the same script: the layer then carries each connection on a stream of the host (include/armuser/host.h), and
// packages/linux/test/outside.test.ts expects the same lines. "echo N" makes N round trips of one byte with the server at port 7003 of that address.
#include "sys.h"

enum {
  NR_bind = 200, NR_listen = 201, NR_accept = 202,
  AF_INET = 2, SOCK_STREAM = 1, SOCK_NONBLOCK = 04000, SHUT_WR = 1,
  SOL_SOCKET = 1, SO_REUSEADDR = 2, SO_ERROR = 4, SO_KEEPALIVE = 9, SO_LINGER = 13, IPPROTO_TCP = 6, TCP_NODELAY = 1,
  MSG_PEEK = 2, MSG_DONTWAIT = 0x40, MSG_NOSIGNAL = 0x4000,
  POLLIN = 1, POLLOUT = 4, POLLRDHUP = 0x2000,
  CLOSED_PORT = 7001, SERVER_PORT = 7002, ECHO_PORT = 7003,
};
struct sockaddr_in { u16 family; u16 port; u8 addr[4]; u8 zero[8]; };
struct pollfd { int fd; short events, revents; };

static char buf[256];
static u8 peer[4] = { 127, 0, 0, 1 };

// The errno names of these calls that sys.h does not have.
static void res(long r) {
  static const char *const names[] = { [101] = "ENETUNREACH", [103] = "ECONNABORTED", [104] = "ECONNRESET", [106] = "EISCONN", [114] = "EALREADY", [115] = "EINPROGRESS" };
  u64 e = -(u64)r;
  if (r < 0 && e < sizeof names / sizeof names[0] && names[e]) say(names[e]); else result(r);
}
static long shw(const char *what, long r) {
  label(what);
  res(r);
  end();
  return r;
}
static struct sockaddr_in at(u16 port) {
  struct sockaddr_in a = { AF_INET, (u16)(port >> 8 | port << 8), { peer[0], peer[1], peer[2], peer[3] }, { 0 } };
  return a;
}
static long connect_to(long s, u16 port) {
  struct sockaddr_in a = at(port);
  return sys(NR_connect, s, &a, sizeof a);
}
// SO_ERROR, which the call clears: the errno is shown by its name.
static void pending(const char *what, long s) {
  int e = -1;
  u32 n = sizeof e;
  long r = sys(NR_getsockopt, s, SOL_SOCKET, SO_ERROR, &e, &n);
  shw(what, r < 0 ? r : -e);
}
// The events a wait without a limit reports for the socket.
static void events(const char *what, long s, short asked) {
  struct pollfd p = { (int)s, asked, 0 };
  long r = sys(NR_ppoll, &p, 1, 0, 0, 8);
  label(what);
  res(r);
  say(" events ");
  hex((u64)(u16)p.revents);
  end();
}
static long peek(long s, u64 n, int flags) { return sys(NR_recvfrom, s, buf, n, MSG_PEEK | flags, 0, 0); }
static long send_quiet(long s, const char *bytes, u64 n) { return sys(NR_sendto, s, bytes, n, MSG_NOSIGNAL, 0, 0); }

// The peer: four connections, one after the other.
static void serve(long listener) {
  const int linger[2] = { 1, 0 };
  // The exchange: "ping" is answered with "pong", and the end of the client's writing with "bye" and the end.
  long c = sys(NR_accept, listener, 0, 0);
  u64 got = 0;
  while (got < 4) got += (u64)sys(NR_read, c, buf, 4 - got);
  sys(NR_write, c, "pong", 4);
  while (sys(NR_read, c, buf, sizeof buf) > 0) {}
  sys(NR_write, c, "bye", 3);
  sys(NR_close, c);
  // Two resets: a close that lingers for no time, after the first byte of the client.
  for (int i = 0; i < 2; i++) {
    c = sys(NR_accept, listener, 0, 0);
    sys(NR_read, c, buf, 1);
    sys(NR_setsockopt, c, SOL_SOCKET, SO_LINGER, linger, sizeof linger);
    sys(NR_close, c);
  }
  // A client that connects without waiting: read to its end.
  c = sys(NR_accept, listener, 0, 0);
  while (sys(NR_read, c, buf, sizeof buf) > 0) {}
  sys(NR_close, c);
}

static long count_of(const char *s) {
  long n = 0;
  for (; *s >= '0' && *s <= '9'; s++) n = n * 10 + (*s - '0');
  return n;
}

int main(int argc, char **argv, char **envp) {
  (void)envp;
  int outside = argc > 1 && (same(argv[1], "outside") || same(argv[1], "echo"));
  if (outside) peer[0] = 192, peer[1] = 0, peer[2] = 2, peer[3] = 1;
  if (argc > 2 && same(argv[1], "echo")) {
    long s = sys(NR_socket, AF_INET, SOCK_STREAM, 0), n = count_of(argv[2]), done = 0;
    shw("connect to the echo server", connect_to(s, ECHO_PORT));
    while (done < n && sys(NR_write, s, "e", 1) == 1 && sys(NR_read, s, buf, 1) == 1) done++;
    show("round trips", done);
    return 0;
  }
  long child = 0;
  if (!outside) {
    long listener = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
    const int on = 1;
    sys(NR_setsockopt, listener, SOL_SOCKET, SO_REUSEADDR, &on, sizeof on);
    struct sockaddr_in a = at(SERVER_PORT);
    if (sys(NR_bind, listener, &a, sizeof a) < 0 || sys(NR_listen, listener, 8) < 0) return 1;
    child = fork();
    if (child == 0) {
      serve(listener);
      quit(0);
    }
    sys(NR_close, listener);
  }

  // An address no route leads to: the machine of the recording has no network but its loopback interface, and the embedder lists no such
  // destination.
  struct sockaddr_in nowhere = { AF_INET, 9 << 8, { 192, 0, 2, 1 }, { 0 } };
  long s = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  shw("connect to an address without a route", sys(NR_connect, s, &nowhere, sizeof nowhere));
  pending("the error it leaves", s);
  shw("connect again", sys(NR_connect, s, &nowhere, sizeof nowhere));
  sys(NR_close, s);
  s = sys(NR_socket, AF_INET, SOCK_STREAM | SOCK_NONBLOCK, 0);
  shw("connect to an address without a route without waiting", sys(NR_connect, s, &nowhere, sizeof nowhere));
  pending("the error it leaves", s);
  sys(NR_close, s);

  // A port nobody listens at.
  s = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  shw("connect to a closed port", connect_to(s, CLOSED_PORT));
  pending("the error it leaves", s);
  sys(NR_close, s);
  s = sys(NR_socket, AF_INET, SOCK_STREAM | SOCK_NONBLOCK, 0);
  shw("connect to a closed port without waiting", connect_to(s, CLOSED_PORT));
  events("the wait for it", s, POLLIN | POLLOUT);
  pending("the error it leaves", s);
  pending("the error after it was read", s);
  events("the wait after the error was read", s, POLLIN | POLLOUT);
  sys(NR_close, s);

  // The exchange and the half-close.
  s = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  shw("connect", connect_to(s, SERVER_PORT));
  struct sockaddr_in name;
  u32 n = sizeof name;
  memset(&name, 0, sizeof name);
  shw("getpeername", sys(NR_getpeername, s, &name, &n));
  struct sockaddr_in asked = at(SERVER_PORT);
  yes("the peer is the address of the connect", name.port == asked.port && name.addr[0] == peer[0] && name.addr[3] == peer[3]);
  const int on = 1;
  shw("TCP_NODELAY", sys(NR_setsockopt, s, IPPROTO_TCP, TCP_NODELAY, &on, sizeof on));
  shw("SO_KEEPALIVE", sys(NR_setsockopt, s, SOL_SOCKET, SO_KEEPALIVE, &on, sizeof on));
  shw("write", sys(NR_write, s, "ping", 4));
  show_text("peek at part of the answer", buf, peek(s, 2, 0));
  show_text("peek at all of it", buf, peek(s, sizeof buf, 0));
  events("the wait after a peek", s, POLLIN);
  show_text("read", buf, sys(NR_read, s, buf, sizeof buf));
  shw("peek with nothing there", peek(s, sizeof buf, MSG_DONTWAIT));
  shw("shutdown of the writing", sys(NR_shutdown, s, SHUT_WR));
  shw("write after it", send_quiet(s, "x", 1));
  show_text("peek after it", buf, peek(s, sizeof buf, 0));
  show_text("read after it", buf, sys(NR_read, s, buf, sizeof buf));
  shw("peek at the end", peek(s, sizeof buf, 0));
  shw("read at the end", sys(NR_read, s, buf, sizeof buf));
  events("the wait at the end", s, POLLIN | POLLOUT | POLLRDHUP);
  pending("the error at the end", s);
  shw("close", sys(NR_close, s));

  // A reset that a read meets.
  s = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  shw("connect to a peer that resets", connect_to(s, SERVER_PORT));
  shw("write", sys(NR_write, s, "x", 1));
  shw("read meets the reset", sys(NR_read, s, buf, sizeof buf));
  shw("read after it", sys(NR_read, s, buf, sizeof buf));
  shw("write after it", send_quiet(s, "x", 1));
  events("the wait after it", s, POLLIN | POLLOUT | POLLRDHUP);
  pending("the error after it", s);
  sys(NR_close, s);

  // A reset that a wait meets.
  s = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  shw("connect to a peer that resets", connect_to(s, SERVER_PORT));
  shw("write", sys(NR_write, s, "x", 1));
  events("the wait meets the reset", s, POLLIN);
  pending("the error it leaves", s);
  shw("read after it", sys(NR_read, s, buf, sizeof buf));
  shw("write after it", send_quiet(s, "x", 1));
  sys(NR_close, s);

  // A connect that does not wait, to a peer that listens.
  s = sys(NR_socket, AF_INET, SOCK_STREAM | SOCK_NONBLOCK, 0);
  shw("connect without waiting", connect_to(s, SERVER_PORT));
  events("the wait for it", s, POLLOUT);
  pending("the error it leaves", s);
  shw("connect again", connect_to(s, SERVER_PORT));
  shw("connect a third time", connect_to(s, SERVER_PORT));
  shw("write", sys(NR_write, s, "y", 1));
  shw("close", sys(NR_close, s));

  if (child) sys(NR_wait4, child, 0, 0, 0);
  return 0;
}
