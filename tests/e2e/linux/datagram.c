// What a program sees of datagram sockets of the internet families, as the kernel answers it: what a socket says of itself, a datagram with its
// destination and the answer with its source, the boundaries of datagrams, one that is longer than the buffer, a connected socket, several
// messages in one call, the errors of a send, and the socket of the other family with a mapped address. Then what the resolver of a C library
// does when an answer does not fit a datagram: a stream that is opened by its first send (TCP_FASTOPEN_CONNECT and MSG_FASTOPEN).
// The peer answers each datagram: "two" with two datagrams, "big" with one of 300 bytes, "other" with one from another port and then one from
// its own, and anything else with "re:" and the datagram. Without an argument the program is its own peer: children on the loopback address.
// That is what the kernel recorded. The layer has no datagrams between the processes of a run, so the program runs there with the argument
// "outside": it has no child and sends to 192.0.2.1 (a network reserved for documentation), where the embedder puts a peer that plays the same
// script through the datagram functions of the host (include/armuser/host.h, "Datagrams"), and packages/linux/test/resolve.test.ts expects the same lines.
#include "sys.h"

enum {
  NR_bind = 200, NR_listen = 201, NR_accept = 202, NR_sendmmsg = 269,
  AF_INET = 2, AF_INET6 = 10, SOCK_STREAM = 1, SOCK_DGRAM = 2, SOCK_NONBLOCK = 04000,
  SOL_SOCKET = 1, SO_REUSEADDR = 2, SO_TYPE = 3, SO_ERROR = 4, SO_SNDBUF = 7, SO_RCVBUF = 8, SO_PROTOCOL = 38, SO_DOMAIN = 39,
  IPPROTO_TCP = 6, IPPROTO_UDP = 17, IPPROTO_IPV6 = 41, TCP_NODELAY = 1, TCP_FASTOPEN_CONNECT = 30, IPV6_V6ONLY = 26,
  MSG_DONTWAIT = 0x40, MSG_NOSIGNAL = 0x4000, MSG_FASTOPEN = 0x20000000,
  POLLIN = 1, POLLOUT = 4,
  DATAGRAM_PORT = 7053, STREAM_PORT = 7054,
};
struct sockaddr_in { u16 family; u16 port; u8 addr[4]; u8 zero[8]; };
struct sockaddr_in6 { u16 family; u16 port; u32 flow; u8 addr[16]; u32 scope; };
struct pollfd { int fd; short events, revents; };
struct iovec { void *base; u64 len; };
struct msghdr { void *name; u32 name_len; struct iovec *iov; u64 iov_len; void *control; u64 control_len; int flags; };
struct mmsghdr { struct msghdr msg; u32 len; };

static char buf[512];
static char huge[65536];
static u8 peer[4] = { 127, 0, 0, 1 };

// The errno names of these calls that sys.h does not have.
static void res(long r) {
  static const char *const names[] = { [89] = "EDESTADDRREQ", [90] = "EMSGSIZE", [92] = "ENOPROTOOPT", [98] = "EADDRINUSE", [101] = "ENETUNREACH", [106] = "EISCONN", [115] = "EINPROGRESS" };
  u64 e = -(u64)r;
  if (r < 0 && e < sizeof names / sizeof names[0] && names[e]) say(names[e]); else result(r);
}
static long shw(const char *what, long r) {
  label(what);
  res(r);
  end();
  return r;
}
static u16 net16(u16 v) { return (u16)(v >> 8 | v << 8); }
static struct sockaddr_in at(u16 port) {
  struct sockaddr_in a = { AF_INET, net16(port), { peer[0], peer[1], peer[2], peer[3] }, { 0 } };
  return a;
}
static void option(const char *what, long s, int level, int name) {
  int v = -1;
  u32 n = sizeof v;
  long r = sys(NR_getsockopt, s, level, name, &v, &n);
  label(what);
  if (r < 0) res(r); else num(v);
  end();
}
// The events a wait without a limit reports for the socket.
static void events(const char *what, long s, short asked) {
  struct pollfd p = { (int)s, asked, 0 };
  struct timespec limit = { 5, 0 };
  long r = sys(NR_ppoll, &p, 1, &limit, 0, 8);
  label(what);
  res(r);
  say(" events ");
  hex((u64)(u16)p.revents);
  end();
}
// Waits for a datagram, for as long as an answer may take: one that is lost shows as a receive that fails.
static void wait_for_input(long s) {
  struct pollfd p = { (int)s, POLLIN, 0 };
  struct timespec limit = { 5, 0 };
  sys(NR_ppoll, &p, 1, &limit, 0, 8);
}
static long send_to(long s, const char *bytes, u64 n, u16 port) {
  struct sockaddr_in a = at(port);
  return sys(NR_sendto, s, bytes, n, 0, &a, sizeof a);
}
// The next datagram, when it has arrived, and whether it came from the port of the peer.
static void receive(const char *what, long s) {
  struct sockaddr_in from = { 0 };
  u32 n = sizeof from;
  wait_for_input(s);
  long r = sys(NR_recvfrom, s, buf, sizeof buf, MSG_DONTWAIT, &from, &n);
  label(what);
  if (r < 0) res(r); else text(buf, (u64)r);
  say(n == sizeof from && from.family == AF_INET && from.port == net16(DATAGRAM_PORT) && from.addr[0] == peer[0] && from.addr[3] == peer[3] ? " from the peer" : " from elsewhere");
  end();
}

// The peer of the datagrams.
static void serve(long s, long other) {
  for (;;) {
    struct sockaddr_in from;
    u32 n = sizeof from;
    long r = sys(NR_recvfrom, s, buf + 3, sizeof buf - 3, 0, &from, &n);
    if (r < 0) return;
    buf[0] = 'r', buf[1] = 'e', buf[2] = ':';
    buf[3 + r] = 0;
    if (same(buf + 3, "two")) {
      sys(NR_sendto, s, "first", 5, 0, &from, n);
      sys(NR_sendto, s, "second", 6, 0, &from, n);
    } else if (same(buf + 3, "big")) {
      memset(huge, 'b', 300);
      sys(NR_sendto, s, huge, 300, 0, &from, n);
    } else if (same(buf + 3, "other")) {
      sys(NR_sendto, other, "stray", 5, 0, &from, n);
      sys(NR_sendto, s, buf, 3 + r, 0, &from, n);
    } else {
      sys(NR_sendto, s, buf, 3 + r, 0, &from, n);
    }
  }
}
// The peer of the stream: one connection, a message of two bytes of length and that many bytes, answered in the same form with "re:" before it.
static void serve_stream(long listener) {
  long c = sys(NR_accept, listener, 0, 0);
  u64 got = 0, want = 2;
  // The length, then the bytes: a client that ends before them gets no answer.
  for (int stage = 0; stage < 2; stage++) {
    for (got = 0; got < want;) {
      long r = sys(NR_read, c, buf + 5 * stage + got, want - got);
      if (r <= 0) {
        sys(NR_close, c);
        return;
      }
      got += (u64)r;
    }
    if (stage == 0) want = ((u64)(u8)buf[0] << 8 | (u8)buf[1]) & 255;
  }
  buf[0] = (char)((want + 3) >> 8), buf[1] = (char)(want + 3), buf[2] = 'r', buf[3] = 'e', buf[4] = ':';
  sys(NR_write, c, buf, want + 5);
  while (sys(NR_read, c, buf, sizeof buf) > 0) {}
  sys(NR_close, c);
}

int main(int argc, char **argv, char **envp) {
  (void)envp;
  int outside = argc > 1 && same(argv[1], "outside");
  if (outside) peer[0] = 192, peer[1] = 0, peer[2] = 2, peer[3] = 1;
  long child = 0, stream_child = 0;
  const int on = 1, off = 0;
  if (!outside) {
    long s = sys(NR_socket, AF_INET, SOCK_DGRAM, 0), other = sys(NR_socket, AF_INET, SOCK_DGRAM, 0);
    struct sockaddr_in a = at(DATAGRAM_PORT);
    if (sys(NR_bind, s, &a, sizeof a) < 0) return 1;
    child = fork();
    if (child == 0) {
      serve(s, other);
      quit(0);
    }
    sys(NR_close, s);
    sys(NR_close, other);
    long listener = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
    sys(NR_setsockopt, listener, SOL_SOCKET, SO_REUSEADDR, &on, sizeof on);
    a = at(STREAM_PORT);
    if (sys(NR_bind, listener, &a, sizeof a) < 0 || sys(NR_listen, listener, 8) < 0) return 1;
    stream_child = fork();
    if (stream_child == 0) {
      serve_stream(listener);
      quit(0);
    }
    sys(NR_close, listener);
  }

  // What a socket says of itself.
  shw("a datagram socket with the protocol of streams", sys(NR_socket, AF_INET, SOCK_DGRAM, IPPROTO_TCP));
  long s = sys(NR_socket, AF_INET, SOCK_DGRAM | SOCK_NONBLOCK, IPPROTO_UDP);
  yes("a datagram socket", s >= 0);
  option("SO_TYPE", s, SOL_SOCKET, SO_TYPE);
  option("SO_PROTOCOL", s, SOL_SOCKET, SO_PROTOCOL);
  option("SO_DOMAIN", s, SOL_SOCKET, SO_DOMAIN);
  option("SO_SNDBUF", s, SOL_SOCKET, SO_SNDBUF);
  option("SO_RCVBUF", s, SOL_SOCKET, SO_RCVBUF);
  option("SO_ERROR", s, SOL_SOCKET, SO_ERROR);
  option("an option of streams", s, IPPROTO_TCP, TCP_NODELAY);
  shw("set an option of streams", sys(NR_setsockopt, s, IPPROTO_TCP, TCP_NODELAY, &on, sizeof on));
  shw("listen", sys(NR_listen, s, 1));
  shw("accept", sys(NR_accept, s, 0, 0));
  struct sockaddr_in name = { 0 };
  u32 n = sizeof name;
  shw("getsockname of a new socket", sys(NR_getsockname, s, &name, &n));
  yes("it has no address and no port", n == sizeof name && name.family == AF_INET && name.port == 0 && name.addr[0] == 0);
  n = sizeof name;
  shw("getpeername of a new socket", sys(NR_getpeername, s, &name, &n));
  events("the wait of a new socket", s, POLLIN | POLLOUT);
  shw("receive without waiting", sys(NR_recvfrom, s, buf, sizeof buf, 0, 0, 0));

  // The name: the wildcard address and a port the kernel chooses, as a resolver binds.
  struct sockaddr_in any = { AF_INET, 0, { 0 }, { 0 } };
  shw("bind to the wildcard address", sys(NR_bind, s, &any, sizeof any));
  n = sizeof name;
  sys(NR_getsockname, s, &name, &n);
  yes("it has a port", name.port != 0 && name.addr[0] == 0);
  shw("bind again", sys(NR_bind, s, &any, sizeof any));
  // A send that names no destination fails, and gives the socket its port all the same.
  long fresh = sys(NR_socket, AF_INET, SOCK_DGRAM, 0);
  shw("send without a destination", sys(NR_sendto, fresh, "x", 1, 0, 0, 0));
  shw("write without a destination", sys(NR_write, fresh, "x", 1));
  n = sizeof name;
  sys(NR_getsockname, fresh, &name, &n);
  yes("the socket has a port after it", name.port != 0);
  shw("bind after it", sys(NR_bind, fresh, &any, sizeof any));
  sys(NR_close, fresh);

  // The errors of a send.
  struct sockaddr_in to = at(0);
  shw("send to the port 0", sys(NR_sendto, s, "x", 1, 0, &to, sizeof to));
  to = at(DATAGRAM_PORT);
  shw("send with half an address", sys(NR_sendto, s, "x", 1, 0, &to, 8));
  struct sockaddr_in6 six = { AF_INET6, net16(DATAGRAM_PORT), 0, { 0 }, 0 };
  shw("send to an address of the other family", sys(NR_sendto, s, "x", 1, 0, &six, sizeof six));
  shw("send more than a datagram holds", sys(NR_sendto, s, huge, 65508, 0, &to, sizeof to));
  struct sockaddr_in nowhere = { AF_INET, 9 << 8, { 192, 0, 2, 9 }, { 0 } };
  shw("send to an address without a route", sys(NR_sendto, s, "x", 1, 0, &nowhere, sizeof nowhere));
  option("the error it leaves", s, SOL_SOCKET, SO_ERROR);

  // A datagram and its answer.
  shw("send", send_to(s, "hello", 5, DATAGRAM_PORT));
  receive("receive", s);
  shw("receive again without waiting", sys(NR_recvfrom, s, buf, sizeof buf, 0, 0, 0));
  // Two answers stay two.
  shw("send", send_to(s, "two", 3, DATAGRAM_PORT));
  receive("receive the first", s);
  receive("receive the second", s);
  // An answer longer than the buffer: the rest is dropped, and the message says so.
  shw("send", send_to(s, "big", 3, DATAGRAM_PORT));
  wait_for_input(s);
  struct iovec part = { buf, 16 };
  struct sockaddr_in from = { 0 };
  struct msghdr m = { &from, sizeof from, &part, 1, 0, 0, 0 };
  shw("recvmsg into 16 bytes", sys(NR_recvmsg, s, &m, MSG_DONTWAIT));
  show_hex("its flags", (u64)(u32)m.flags);
  show("the length of its source", m.name_len);
  shw("receive the rest without waiting", sys(NR_recvfrom, s, buf, sizeof buf, 0, 0, 0));
  // A message in two parts with its destination, and two messages in one call.
  struct iovec parts[2] = { { "ab", 2 }, { "cd", 2 } };
  struct msghdr out = { &to, sizeof to, parts, 2, 0, 0, 0 };
  shw("sendmsg of two parts", sys(NR_sendmsg, s, &out, 0));
  receive("receive", s);
  struct iovec one = { "1", 1 }, two = { "22", 2 };
  struct mmsghdr several[2] = { { { &to, sizeof to, &one, 1, 0, 0, 0 }, 0 }, { { &to, sizeof to, &two, 1, 0, 0, 0 }, 0 } };
  shw("sendmmsg of two messages", sys(NR_sendmmsg, s, several, 2, 0));
  show("the length of the first", several[0].len);
  show("the length of the second", several[1].len);
  receive("receive", s);
  receive("receive", s);

  // A connected socket: the destination is kept, and only its datagrams arrive.
  long c = sys(NR_socket, AF_INET, SOCK_DGRAM, 0);
  shw("connect", sys(NR_connect, c, &to, sizeof to));
  n = sizeof name;
  shw("getpeername", sys(NR_getpeername, c, &name, &n));
  yes("the peer is the address of the connect", name.port == to.port && name.addr[0] == peer[0] && name.addr[3] == peer[3]);
  n = sizeof name;
  sys(NR_getsockname, c, &name, &n);
  yes("the socket has a port", name.port != 0);
  events("the wait of a connected socket", c, POLLIN | POLLOUT);
  shw("write", sys(NR_write, c, "w", 1));
  wait_for_input(c);
  show_text("read", buf, sys(NR_recvfrom, c, buf, sizeof buf, MSG_DONTWAIT, 0, 0));
  shw("send without a destination", sys(NR_sendto, c, "s", 1, 0, 0, 0));
  receive("receive", c);
  shw("send to the destination again", send_to(c, "t", 1, DATAGRAM_PORT));
  receive("receive", c);
  shw("write", sys(NR_write, c, "other", 5));
  receive("receive", c);
  shw("receive the stray one without waiting", sys(NR_recvfrom, c, buf, sizeof buf, MSG_DONTWAIT, 0, 0));
  shw("connect again", sys(NR_connect, c, &to, sizeof to));
  struct sockaddr_in none = { 0, 0, { 0 }, { 0 } };
  shw("connect to no family", sys(NR_connect, c, &none, sizeof none));
  n = sizeof name;
  shw("getpeername after it", sys(NR_getpeername, c, &name, &n));
  shw("write after it", sys(NR_write, c, "x", 1));
  sys(NR_close, c);

  // The socket of the other family reaches the peer by its mapped address, as a resolver does that has name servers of both families.
  long v = sys(NR_socket, AF_INET6, SOCK_DGRAM, 0);
  struct sockaddr_in6 any6 = { AF_INET6, 0, 0, { 0 }, 0 };
  shw("bind of the other family", sys(NR_bind, v, &any6, sizeof any6));
  shw("clear IPV6_V6ONLY", sys(NR_setsockopt, v, IPPROTO_IPV6, IPV6_V6ONLY, &off, sizeof off));
  struct sockaddr_in6 mapped = { AF_INET6, net16(DATAGRAM_PORT), 0, { 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, peer[0], peer[1], peer[2], peer[3] }, 0 };
  shw("send to the mapped address", sys(NR_sendto, v, "six", 3, 0, &mapped, sizeof mapped));
  wait_for_input(v);
  struct sockaddr_in6 from6 = { 0 };
  n = sizeof from6;
  show_text("receive", buf, sys(NR_recvfrom, v, buf, sizeof buf, MSG_DONTWAIT, &from6, &n));
  yes("the source is the mapped address", n == sizeof from6 && from6.family == AF_INET6 && from6.port == mapped.port && from6.addr[10] == 0xff && from6.addr[12] == peer[0] && from6.addr[15] == peer[3]);
  shw("send to an address of the other family", sys(NR_sendto, v, "x", 1, 0, &to, sizeof to));
  sys(NR_close, v);

  shw("close", sys(NR_close, s));

  // The stream of a resolver: the first send names the peer and opens the connection, which a socket that does not wait learns of later.
  long t = sys(NR_socket, AF_INET, SOCK_STREAM | SOCK_NONBLOCK, 0);
  shw("TCP_FASTOPEN_CONNECT", sys(NR_setsockopt, t, IPPROTO_TCP, TCP_FASTOPEN_CONNECT, &on, sizeof on));
  option("TCP_FASTOPEN_CONNECT read back", t, IPPROTO_TCP, TCP_FASTOPEN_CONNECT);
  struct sockaddr_in stream = at(STREAM_PORT);
  char length[2] = { 0, 5 };
  struct iovec query[2] = { { length, 2 }, { "query", 5 } };
  struct msghdr first = { &stream, sizeof stream, query, 2, 0, 0, 0 };
  shw("the send that opens the connection", sys(NR_sendmsg, t, &first, MSG_FASTOPEN | MSG_NOSIGNAL));
  events("the wait for it", t, POLLOUT);
  option("the error it leaves", t, SOL_SOCKET, SO_ERROR);
  struct msghdr next = { 0, 0, query, 2, 0, 0, 0 };
  shw("the send on the connection", sys(NR_sendmsg, t, &next, MSG_NOSIGNAL));
  wait_for_input(t);
  char answer_length[2] = { 0, 0 };
  struct iovec answer[2] = { { answer_length, 2 }, { buf, sizeof buf } };
  struct msghdr back = { 0, 0, answer, 2, 0, 0, 0 };
  long r = sys(NR_recvmsg, t, &back, MSG_DONTWAIT);
  shw("the answer", r);
  show("its length", (long)((u64)(u8)answer_length[0] << 8 | (u8)answer_length[1]));
  show_text("its bytes", buf, r > 2 ? r - 2 : 0);
  shw("close", sys(NR_close, t));

  // A peer that was not reached is not waited for.
  if (child) sys(NR_kill, child, SIGKILL), sys(NR_wait4, child, 0, 0, 0);
  if (stream_child) sys(NR_kill, stream_child, SIGKILL), sys(NR_wait4, stream_child, 0, 0, 0);
  return 0;
}
