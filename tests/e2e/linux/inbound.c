// What the server of a stream connection sees of its clients, as the kernel answers it: the wait for a connection, the names of the accepted
// socket, the half-close of each side, a reset by each side, a queue that is full, epoll on the listener and on a connection, and a listener
// that closes with a connection in its queue. Without an argument the program is its own client: a child that connects over the loopback
// address and plays the script of client() below. That is what the kernel recorded, and what the layer answers alone, with connections of
// the run. With the argument "outside" the program has no child, and the embedder is the client: packages/linux/test/inbound.test.ts plays the same
// script through the connections it makes from outside the run (include/armuser/linux.h, "Connections from outside") and expects the same lines.
// Only the server prints. "serve" is a server for the tests of the embedder alone: it sends back what each connection sends, and ends after the
// connection that sent "quit".
#include "sys.h"

enum {
  NR_bind = 200, NR_listen = 201, NR_accept = 202, NR_accept4 = 242,
  AF_INET = 2, SOCK_STREAM = 1, SOCK_NONBLOCK = 04000, SHUT_WR = 1,
  SOL_SOCKET = 1, SO_REUSEADDR = 2, SO_ERROR = 4, SO_LINGER = 13,
  MSG_NOSIGNAL = 0x4000,
  POLLIN = 1, POLLOUT = 4, POLLRDHUP = 0x2000,
  EPOLL_CTL_ADD = 1, EPOLL_CTL_DEL = 2, EPOLLIN = 1, EPOLLRDHUP = 0x2000,
  SERVER_PORT = 7010, SMALL_PORT = 7011,
};
struct sockaddr_in { u16 family; u16 port; u8 addr[4]; u8 zero[8]; };
struct pollfd { int fd; short events, revents; };
struct epoll_event { u32 events, pad; u64 data; };

static char buf[256];
static const int linger[2] = { 1, 0 };

static void res(long r) {
  if (r == -104) say("ECONNRESET"); else result(r);
}
static long shw(const char *what, long r) {
  label(what);
  res(r);
  end();
  return r;
}
static struct sockaddr_in at(u8 first, u16 port) {
  struct sockaddr_in a = { AF_INET, (u16)(port >> 8 | port << 8), { first, 0, 0, first ? 1 : 0 }, { 0 } };
  return a;
}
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
static long send_quiet(long s, const char *bytes, u64 n) { return sys(NR_sendto, s, bytes, n, MSG_NOSIGNAL, 0, 0); }
static void wait_event(const char *what, long ep) {
  struct epoll_event e = { 0, 0, 0 };
  long r = sys(NR_epoll_pwait, ep, &e, 1, -1, 0, 8);
  label(what);
  res(r);
  say(" events ");
  hex(e.events);
  say(" data ");
  hex(e.data);
  end();
}
static long listen_at(u8 first, u16 port, long backlog) {
  long s = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  const int on = 1;
  sys(NR_setsockopt, s, SOL_SOCKET, SO_REUSEADDR, &on, sizeof on);
  struct sockaddr_in a = at(first, port);
  if (sys(NR_bind, s, &a, sizeof a) < 0 || sys(NR_listen, s, backlog) < 0) quit(1);
  return s;
}

// The client, as the child plays it. Each step waits for what the server does before it, so that the server sees one order of events.
static long connect_to(u16 port, long flags) {
  long s = sys(NR_socket, AF_INET, SOCK_STREAM | flags, 0);
  struct sockaddr_in a = at(127, port);
  sys(NR_connect, s, &a, sizeof a);
  return s;
}
static void read_to_end(long s) {
  while (sys(NR_read, s, buf, sizeof buf) > 0) {}
}
static void client(void) {
  // 1: an exchange, then the end of the client's writing, and what the server still sends.
  long s = connect_to(SERVER_PORT, 0);
  sys(NR_write, s, "ping", 4);
  u64 got = 0;
  while (got < 4) got += (u64)sys(NR_read, s, buf, 4 - got);
  sys(NR_shutdown, s, SHUT_WR);
  read_to_end(s);
  sys(NR_close, s);
  // 2: the server ends its writing first, and the client still sends.
  s = connect_to(SERVER_PORT, 0);
  read_to_end(s);
  sys(NR_write, s, "after", 5);
  sys(NR_close, s);
  // 3: the client resets, once the server has answered its byte.
  s = connect_to(SERVER_PORT, 0);
  sys(NR_write, s, "x", 1);
  sys(NR_read, s, buf, 1);
  sys(NR_setsockopt, s, SOL_SOCKET, SO_LINGER, linger, sizeof linger);
  sys(NR_close, s);
  // 4: the server resets.
  s = connect_to(SERVER_PORT, 0);
  sys(NR_write, s, "x", 1);
  read_to_end(s);
  sys(NR_close, s);
  // 5: the connection that stays, on which the client says when the server may go on.
  long control = connect_to(SERVER_PORT, 0);
  sys(NR_write, control, "e", 1);
  sys(NR_read, control, buf, 1);
  // A queue for one connection: the second connect is not made until the server accepts the first.
  long a = connect_to(SMALL_PORT, 0);
  sys(NR_write, a, "a", 1);
  long b = connect_to(SMALL_PORT, SOCK_NONBLOCK);
  sys(NR_write, control, "go", 2);
  struct pollfd p = { (int)b, POLLOUT, 0 };
  sys(NR_ppoll, &p, 1, 0, 0, 8);
  sys(NR_write, b, "b", 1);
  sys(NR_read, control, buf, 1);
  // A connection that is in the queue when the listener closes.
  long d = connect_to(SMALL_PORT, 0);
  sys(NR_write, control, "end", 3);
  read_to_end(d);
  sys(NR_close, control);
}

// Sends back what each connection sends, one connection after the other.
static void serve(void) {
  long listener = listen_at(0, SERVER_PORT, 8);
  for (int last = 0; !last;) {
    long c = sys(NR_accept, listener, 0, 0);
    for (;;) {
      long r = sys(NR_read, c, buf, sizeof buf);
      label("read");
      if (r < 0) res(r); else text(buf, (u64)r);
      end();
      if (r <= 0) break;
      last = buf[0] == 'q';
      sys(NR_write, c, buf, r);
    }
    sys(NR_close, c);
  }
}

int main(int argc, char **argv, char **envp) {
  (void)envp;
  if (argc > 1 && same(argv[1], "serve")) {
    serve();
    return 0;
  }
  int outside = argc > 1 && same(argv[1], "outside");
  // The first listener is at the wildcard address, the second at the loopback address with room for one connection.
  long listener = listen_at(0, SERVER_PORT, 8), small = listen_at(127, SMALL_PORT, 0);
  long child = 0;
  if (!outside) {
    child = fork();
    if (child == 0) {
      sys(NR_close, listener);
      sys(NR_close, small);
      client();
      quit(0);
    }
  }

  // 1
  events("the wait for a connection", listener, POLLIN);
  struct sockaddr_in name;
  u32 n = sizeof name;
  memset(&name, 0, sizeof name);
  long c = sys(NR_accept, listener, &name, &n);
  yes("accept", c >= 0);
  u16 port = (u16)(name.port >> 8 | name.port << 8);
  yes("the peer is at the loopback address", n == sizeof name && name.family == AF_INET && name.addr[0] == 127 && name.addr[3] == 1);
  yes("the peer's port is one the system chose", port >= 32768 && port <= 60999);
  struct sockaddr_in peer;
  n = sizeof peer;
  shw("getpeername", sys(NR_getpeername, c, &peer, &n));
  yes("it is the name accept gave", peer.port == name.port && peer.addr[0] == name.addr[0]);
  n = sizeof name;
  shw("getsockname", sys(NR_getsockname, c, &name, &n));
  yes("the socket is at the loopback address and the port of the listener", name.addr[0] == 127 && name.addr[3] == 1 && name.port == at(0, SERVER_PORT).port);
  show_text("read", buf, sys(NR_read, c, buf, sizeof buf));
  shw("write", sys(NR_write, c, "pong", 4));
  shw("read at the end of the client's writing", sys(NR_read, c, buf, sizeof buf));
  events("the wait after it", c, POLLIN | POLLOUT | POLLRDHUP);
  shw("write after it", sys(NR_write, c, "bye", 3));
  shw("close", sys(NR_close, c));

  // 2
  c = sys(NR_accept, listener, 0, 0);
  shw("write", sys(NR_write, c, "first", 5));
  shw("shutdown of the writing", sys(NR_shutdown, c, SHUT_WR));
  show_text("read after it", buf, sys(NR_read, c, buf, sizeof buf));
  shw("read at the end", sys(NR_read, c, buf, sizeof buf));
  shw("write after the shutdown", send_quiet(c, "x", 1));
  sys(NR_close, c);

  // 3
  c = sys(NR_accept, listener, 0, 0);
  show_text("read", buf, sys(NR_read, c, buf, sizeof buf));
  shw("write", sys(NR_write, c, "k", 1));
  events("the wait meets the reset", c, POLLIN);
  pending("the error it leaves", c);
  shw("read after it", sys(NR_read, c, buf, sizeof buf));
  shw("write after it", send_quiet(c, "x", 1));
  sys(NR_close, c);

  // 4
  c = sys(NR_accept, listener, 0, 0);
  show_text("read", buf, sys(NR_read, c, buf, sizeof buf));
  shw("SO_LINGER of no time", sys(NR_setsockopt, c, SOL_SOCKET, SO_LINGER, linger, sizeof linger));
  shw("close that resets", sys(NR_close, c));

  // 5
  long ep = sys(NR_epoll_create1, 0);
  struct epoll_event e = { EPOLLIN, 0, 1 };
  shw("epoll of the listener", sys(NR_epoll_ctl, ep, EPOLL_CTL_ADD, listener, &e));
  wait_event("the wait for a connection", ep);
  long control = sys(NR_accept4, listener, 0, 0, SOCK_NONBLOCK);
  yes("accept4", control >= 0);
  shw("no more of the listener", sys(NR_epoll_ctl, ep, EPOLL_CTL_DEL, listener, 0));
  e.events = EPOLLIN | EPOLLRDHUP, e.data = 2;
  shw("epoll of the connection", sys(NR_epoll_ctl, ep, EPOLL_CTL_ADD, control, &e));
  wait_event("the wait for bytes", ep);
  show_text("read", buf, sys(NR_read, control, buf, sizeof buf));
  shw("read with nothing there", sys(NR_read, control, buf, sizeof buf));
  shw("write", sys(NR_write, control, "k", 1));

  // The queue for one connection.
  wait_event("the wait for the word of the client", ep);
  show_text("read", buf, sys(NR_read, control, buf, sizeof buf));
  long a = sys(NR_accept, small, 0, 0);
  show_text("read of the first", buf, sys(NR_read, a, buf, sizeof buf));
  long b = sys(NR_accept, small, 0, 0);
  show_text("read of the second", buf, sys(NR_read, b, buf, sizeof buf));
  shw("write", sys(NR_write, control, "k", 1));

  // The listener closes with a connection in its queue.
  wait_event("the wait for the word of the client", ep);
  show_text("read", buf, sys(NR_read, control, buf, sizeof buf));
  shw("close of the listener", sys(NR_close, small));
  wait_event("the wait for the end", ep);
  shw("read at the end", sys(NR_read, control, buf, sizeof buf));

  if (child) sys(NR_wait4, child, 0, 0, 0);
  return 0;
}
