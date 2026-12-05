// What the client of a local stream connection sees of its peer, as the kernel answers it: a path with no file, an exchange with a half-close, a peer
// that resets the connection, and a connect that does not wait. Without an argument the program is its own peer: a child that listens at /work/svc and plays the
// script below. That is what the kernel recorded, and what the layer answers alone, with a connection of the run. With the argument "outside" the program has
// no child, and the embedder serves /work/svc as a local socket of its own (include/armuser/host.h, ARMU_HOST_STREAM_UNIX): packages/linux/test/outside.test.ts
// expects the same lines. "serve" is a line protocol for a store the embedder holds, which a program of a guest language speaks in examples/node-program/test/ruby_network.test.ts.
#include "sys.h"

enum { NR_bind = 200, NR_listen = 201, NR_accept = 202, AF_UNIX = 1, SOCK_STREAM = 1, SOCK_NONBLOCK = 04000, SHUT_WR = 1, MSG_NOSIGNAL = 0x4000 };
struct sockaddr_un { u16 family; char path[108]; };
struct pollfd { int fd; short events, revents; };
enum { POLLIN = 1 };

static char buf[256];

static void res(long r) {
  static const char *const names[] = { [104] = "ECONNRESET", [115] = "EINPROGRESS" };
  u64 e = -(u64)r;
  if (r < 0 && e < sizeof names / sizeof names[0] && names[e]) say(names[e]); else result(r);
}
static long shw(const char *what, long r) {
  label(what);
  res(r);
  end();
  return r;
}
// The address at path, with its NUL: the length of the call is the path and its NUL.
static long at(long s, int call, const char *path) {
  struct sockaddr_un a = { AF_UNIX, { 0 } };
  u64 n = len(path) + 1;
  for (u64 i = 0; i < n; i++) a.path[i] = path[i];
  return sys(call, s, &a, 2 + n);
}
static long send_quiet(long s, const char *bytes, u64 n) { return sys(NR_sendto, s, bytes, n, MSG_NOSIGNAL, 0, 0); }

// The peer: three connections, one after the other.
static void serve(long listener) {
  // The exchange: "ping" is answered with "pong", and the end of the client's writing with "bye" and the end.
  long c = sys(NR_accept, listener, 0, 0);
  u64 got = 0;
  while (got < 4) got += (u64)sys(NR_read, c, buf, 4 - got);
  sys(NR_write, c, "pong", 4);
  while (sys(NR_read, c, buf, sizeof buf) > 0) {}
  sys(NR_write, c, "bye", 3);
  sys(NR_close, c);
  // A reset: a close with the byte of the client unread.
  c = sys(NR_accept, listener, 0, 0);
  struct pollfd p = { (int)c, POLLIN, 0 };
  sys(NR_ppoll, &p, 1, 0, 0, 8);
  sys(NR_close, c);
  // A client that connects without waiting: read to its end.
  c = sys(NR_accept, listener, 0, 0);
  while (sys(NR_read, c, buf, sizeof buf) > 0) {}
  sys(NR_close, c);
}

int main(int argc, char **argv, char **envp) {
  (void)envp;
  int outside = argc > 1 && same(argv[1], "outside");
  long child = 0;
  if (!outside) {
    long listener = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0);
    if (at(listener, NR_bind, "/work/svc") < 0 || sys(NR_listen, listener, 8) < 0) return 1;
    child = fork();
    if (child == 0) {
      serve(listener);
      quit(0);
    }
    sys(NR_close, listener);
  }

  // A path nobody serves: no file there.
  long s = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0);
  shw("connect to a path nobody serves", at(s, NR_connect, "/work/none"));
  shw("connect to a path in a directory that is missing", at(s, NR_connect, "/none/svc"));
  u32 room = 110;
  shw("getpeername of a socket that is not connected", sys(NR_getpeername, s, buf, &room));
  sys(NR_close, s);

  // The exchange and the half-close.
  s = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0);
  shw("connect", at(s, NR_connect, "/work/svc"));
  struct sockaddr_un name = { 0, { 0 } };
  u32 n = sizeof name;
  shw("getpeername", sys(NR_getpeername, s, &name, &n));
  show("the length of the peer name", n);
  show("its family", name.family);
  label("its path");
  text(name.path, n - 2);
  end();
  n = sizeof name;
  shw("getsockname", sys(NR_getsockname, s, &name, &n));
  show("the length of its own name", n);
  shw("write", sys(NR_write, s, "ping", 4));
  show_text("read", buf, sys(NR_read, s, buf, sizeof buf));
  shw("shutdown of the writing", sys(NR_shutdown, s, SHUT_WR));
  shw("write after it", send_quiet(s, "x", 1));
  show_text("read after it", buf, sys(NR_read, s, buf, sizeof buf));
  shw("read at the end", sys(NR_read, s, buf, sizeof buf));
  shw("close", sys(NR_close, s));

  // A reset that a read meets.
  s = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0);
  shw("connect to a peer that resets", at(s, NR_connect, "/work/svc"));
  shw("write", sys(NR_write, s, "x", 1));
  shw("read meets the reset", sys(NR_read, s, buf, sizeof buf));
  shw("read after it", sys(NR_read, s, buf, sizeof buf));
  shw("write after it", send_quiet(s, "x", 1));
  sys(NR_close, s);

  // A connect that does not wait: a local connect is made at once.
  s = sys(NR_socket, AF_UNIX, SOCK_STREAM | SOCK_NONBLOCK, 0);
  shw("connect without waiting", at(s, NR_connect, "/work/svc"));
  shw("write", sys(NR_write, s, "y", 1));
  shw("close", sys(NR_close, s));

  if (child) sys(NR_wait4, child, 0, 0, 0);
  return 0;
}
