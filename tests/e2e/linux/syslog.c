// A datagram socket of the local family (AF_UNIX, SOCK_DGRAM), as the C library's syslog uses one: it connects to /dev/log and goes on when nobody answers.
// This program holds the cases of the datagram socket of the local family in crates/linux/src/calls/datagrams_state.rs. A bind of such a socket, and datagrams
// between sockets, stop the layer by name and are not here.
#include "sys.h"

enum {
  NR_bind = 200, NR_listen = 201, NR_accept = 202,
  AF_UNIX = 1, SOCK_STREAM = 1, SOCK_DGRAM = 2, SOCK_NONBLOCK = 04000, SOCK_CLOEXEC = 02000000,
  SOL_SOCKET = 1, SO_TYPE = 3, SO_ERROR = 4, SO_SNDBUF = 7, SO_RCVBUF = 8, SO_PROTOCOL = 38, SO_DOMAIN = 39,
  IPPROTO_TCP = 6, TCP_NODELAY = 1,
  MSG_DONTWAIT = 0x40, MSG_NOSIGNAL = 0x4000,
  POLLIN = 1, POLLOUT = 4,
};
struct sockaddr_un { u16 family; char path[108]; };
struct pollfd { int fd; short events, revents; };

static char buf[256];
static void res(long r) {
  static const char *const names[] = { [11] = "EAGAIN", [91] = "EPROTOTYPE", [92] = "ENOPROTOOPT", [93] = "EPROTONOSUPPORT", [95] = "EOPNOTSUPP", [107] = "ENOTCONN", [111] = "ECONNREFUSED" };
  u64 e = -(u64)r;
  if (r < 0 && e < sizeof names / sizeof names[0] && names[e]) say(names[e]); else result(r);
}
static long shw(const char *what, long r) {
  label(what);
  res(r);
  end();
  return r;
}
static long bind_un(long fd, const char *path, u64 n) {
  struct sockaddr_un a = { AF_UNIX, { 0 } };
  for (u64 i = 0; i < n && i < sizeof a.path; i++) a.path[i] = path[i];
  return sys(NR_bind, fd, &a, 2 + n);
}
static long connect_un(long fd, const char *path, u64 n) {
  struct sockaddr_un a = { AF_UNIX, { 0 } };
  for (u64 i = 0; i < n && i < sizeof a.path; i++) a.path[i] = path[i];
  return sys(NR_connect, fd, &a, 2 + n);
}
// A sockaddr_un of 111 bytes: the kernel takes 110 at most.
static const char too_long[110] = "/dev/log";
static void name(const char *what, long fd, int peer) {
  struct sockaddr_un a;
  memset(&a, 0x55, sizeof a);
  u32 n = sizeof a;
  long r = sys(peer ? NR_getpeername : NR_getsockname, fd, &a, &n);
  label(what);
  res(r);
  if (r >= 0) say(" length "), num(n), say(" family "), num(a.family);
  end();
}
static void events(const char *what, long fd) {
  struct pollfd p = { (int)fd, POLLIN | POLLOUT, 0 };
  struct timespec t = { 0, 0 };
  long r = sys(NR_ppoll, &p, 1, &t, 0, 0);
  label(what);
  res(r);
  say(" events ");
  hex((u16)p.revents);
  end();
}
static void option(const char *what, long fd, int level, int opt) {
  int v[4] = { -1, -1, -1, -1 };
  u32 n = sizeof v;
  long r = sys(NR_getsockopt, fd, level, opt, v, &n);
  label(what);
  res(r);
  if (r >= 0) say(" length "), num(n), say(" value "), num(v[0]);
  end();
}
static long set(long fd, int level, int opt, int v) { return sys(NR_setsockopt, fd, level, opt, &v, 4); }
static void flags(const char *what, long fd) {
  label(what);
  oct((u64)sys(NR_fcntl, fd, F_GETFL));
  say(" close-on-exec ");
  num(sys(NR_fcntl, fd, F_GETFD));
  end();
}

// A datagram socket of the local family that names a peer: the C library's syslog connects one to /dev/log, and goes on when nobody answers. No process of
// the layer's run holds a datagram socket with a name, so every name refuses, as the kernel answers it for a name that has none: the path of what is no
// socket, a name of a stream socket (the wrong type), a name that is not there. A datagram socket that binds, and datagrams between sockets, stop the layer by name.
static long sendto_un(long fd, const char *path, u64 n) {
  struct sockaddr_un a = { AF_UNIX, { 0 } };
  for (u64 i = 0; i < n && i < sizeof a.path; i++) a.path[i] = path[i];
  return sys(NR_sendto, fd, "log", 3, MSG_NOSIGNAL, &a, 2 + n);
}
static void local_datagram(void) {
  long d = sys(NR_socket, AF_UNIX, SOCK_DGRAM, 0);
  yes("a datagram socket of the local family", d >= 0);
  option("SO_TYPE of it", d, SOL_SOCKET, SO_TYPE);
  option("SO_DOMAIN of it", d, SOL_SOCKET, SO_DOMAIN);
  option("SO_PROTOCOL of it", d, SOL_SOCKET, SO_PROTOCOL);
  option("SO_ERROR of it", d, SOL_SOCKET, SO_ERROR);
  option("SO_SNDBUF of it", d, SOL_SOCKET, SO_SNDBUF);
  option("SO_RCVBUF of it", d, SOL_SOCKET, SO_RCVBUF);
  name("the name of it", d, 0);
  name("the peer of it", d, 1);
  events("it", d);
  long e = sys(NR_socket, AF_UNIX, SOCK_DGRAM | SOCK_NONBLOCK | SOCK_CLOEXEC, 1);
  yes("with the flags and the protocol 1", e >= 0);
  flags("its flags", e);
  sys(NR_close, e);
  shw("with the protocol 2", sys(NR_socket, AF_UNIX, SOCK_DGRAM, 2));
  shw("connect to /dev/log", connect_un(d, "/dev/log", 9));
  shw("connect to a path in a directory that does not exist", connect_un(d, "/none/log", 10));
  shw("connect to a path below a file", connect_un(d, "/file.txt/log", 14));
  shw("connect to a file that is no socket", connect_un(d, "/file.txt", 10));
  shw("connect to a directory", connect_un(d, "/dir", 5));
  shw("connect to a link to a file", connect_un(d, "/link", 6));
  shw("connect to an abstract name nobody has", connect_un(d, "\0nobody", 7));
  shw("connect with a length of 1", connect_un(d, "", (u64)-1));
  shw("connect with a length of 2", connect_un(d, "", 0));
  shw("connect with a length of 111", connect_un(d, too_long, 109));
  u16 unspec = 0;
  shw("connect with the family AF_UNSPEC", sys(NR_connect, d, &unspec, 2));
  name("the peer after the refusals", d, 1);
  shw("send with no peer", sys(NR_sendto, d, "x", 1, MSG_NOSIGNAL, 0, 0));
  shw("write with no peer", sys(NR_write, d, "x", 1));
  shw("send to /dev/log", sendto_un(d, "/dev/log", 9));
  shw("send to a file that is no socket", sendto_un(d, "/file.txt", 10));
  name("the name after the sends", d, 0);
  shw("receive without waiting", sys(NR_recvfrom, d, buf, 1, MSG_DONTWAIT, 0, 0));
  events("it after all of them", d);
  shw("listen", sys(NR_listen, d, 1));
  shw("accept", sys(NR_accept, d, 0, 0));
  shw("a TCP option of it", set(d, IPPROTO_TCP, TCP_NODELAY, 1));
  shw("set SO_SNDBUF", set(d, SOL_SOCKET, SO_SNDBUF, 65536));
  option("SO_SNDBUF after it", d, SOL_SOCKET, SO_SNDBUF);
  // A stream socket that has a name: the type is wrong, and once it is closed the name is a file nobody answers at.
  long s = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0), t = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0);
  bind_un(s, "/work/ds", 9);
  bind_un(t, "\0stream", 7);
  sys(NR_listen, s, 1);
  sys(NR_listen, t, 1);
  shw("connect to the path of a stream socket", connect_un(d, "/work/ds", 9));
  shw("send to the path of a stream socket", sendto_un(d, "/work/ds", 9));
  shw("connect to the name of a stream socket in the abstract space", connect_un(d, "\0stream", 7));
  sys(NR_close, s);
  sys(NR_close, t);
  shw("connect to the path of a stream socket that is closed", connect_un(d, "/work/ds", 9));
  shw("connect to the abstract name of one that is closed", connect_un(d, "\0stream", 7));
  sys(NR_close, d);
}

int main(int argc, char **argv, char **envp) {
  (void)argc;
  (void)argv;
  (void)envp;
  local_datagram();
  return 0;
}
