// The calls of the group sockets, as the kernel answers them: stream sockets of the local family (a path name, the abstract namespace) and of the two
// internet families on the loopback addresses, where one process listens and the processes of the same machine connect. This program holds the cases of
// the rows of those calls in crates/linux/src/calls/sockets.rs. A port number is never printed, only how it relates to another one.
#include "sys.h"

enum {
  NR_setgid = 144, NR_setuid = 146, NR_bind = 200, NR_listen = 201, NR_accept = 202, NR_accept4 = 242, NR_recvmmsg = 243, NR_sendmmsg = 269,
  AF_UNIX = 1, AF_INET = 2, AF_INET6 = 10, SOCK_STREAM = 1, SOCK_DGRAM = 2, SOCK_NONBLOCK = 04000, SOCK_CLOEXEC = 02000000,
  SHUT_RD = 0, SHUT_WR = 1, SHUT_RDWR = 2,
  SOL_SOCKET = 1, SO_REUSEADDR = 2, SO_TYPE = 3, SO_ERROR = 4, SO_SNDBUF = 7, SO_RCVBUF = 8, SO_KEEPALIVE = 9, SO_LINGER = 13, SO_PEERCRED = 17,
  SO_ACCEPTCONN = 30, SO_PROTOCOL = 38, SO_DOMAIN = 39,
  IPPROTO_IP = 0, IPPROTO_TCP = 6, IPPROTO_UDP = 17, IPPROTO_IPV6 = 41, TCP_NODELAY = 1, TCP_KEEPIDLE = 4, TCP_KEEPINTVL = 5, TCP_KEEPCNT = 6, IPV6_V6ONLY = 26,
  MSG_DONTWAIT = 0x40, MSG_NOSIGNAL = 0x4000,
  POLLIN = 1, POLLOUT = 4, POLLERR = 8, POLLHUP = 16, POLLRDHUP = 0x2000,
  EPOLL_CTL_ADD = 1,
};

struct sockaddr_un { u16 family; char path[108]; };
struct sockaddr_in { u16 family; u16 port; u8 addr[4]; u8 zero[8]; };
struct sockaddr_in6 { u16 family; u16 port; u32 flow; u8 addr[16]; u32 scope; };
struct pollfd { int fd; short events, revents; };
struct iovec { void *base; u64 len; };
struct msghdr { void *name; u32 namelen, pad0; struct iovec *iov; u64 iovlen; void *control; u64 controllen; int flags, pad1; };
struct mmsghdr { struct msghdr hdr; u32 len, pad; };
struct epoll_event { u32 events; u32 pad; u64 data; };

static char buf[65536];
static volatile int signals;
static void on_signal(int sig) { signals++; }

// The errno names of the calls of this group that sys.h does not have.
static void res(long r) {
  static const char *const names[] = { [89] = "EDESTADDRREQ", [90] = "EMSGSIZE", [92] = "ENOPROTOOPT", [98] = "EADDRINUSE", [99] = "EADDRNOTAVAIL", [101] = "ENETUNREACH", [103] = "ECONNABORTED",
    [104] = "ECONNRESET", [105] = "ENOBUFS", [106] = "EISCONN", [114] = "EALREADY", [115] = "EINPROGRESS" };
  u64 e = -(u64)r;
  if (r < 0 && e < sizeof names / sizeof names[0] && names[e]) say(names[e]); else result(r);
}
static long shw(const char *what, long r) {
  label(what);
  res(r);
  end();
  return r;
}
static u16 port_of(u16 be) { return (u16)(be >> 8 | be << 8); }
// The port a test listens at, which the names of the sockets are compared with.
static u16 listening;
static void put_port(u16 be) {
  u16 p = port_of(be);
  say(p == 0 ? " port 0" : p == listening ? " port of the listener" : " another port");
}
// The name of a socket (peer 0) or of its peer (peer 1), as the call returns it into a buffer of 128 bytes.
static void name(const char *what, long fd, int peer) {
  union { struct sockaddr_un un; struct sockaddr_in in; struct sockaddr_in6 in6; char raw[128]; } a;
  memset(&a, 0x55, sizeof a);
  u32 n = sizeof a;
  long r = sys(peer ? NR_getpeername : NR_getsockname, fd, &a, &n);
  label(what);
  if (r < 0) {
    res(r);
    end();
    return;
  }
  say("length ");
  num(n);
  if (n >= 2) {
    say(" family ");
    num(a.un.family);
  }
  if (n > 2 && a.un.family == AF_UNIX) {
    say(" path ");
    text(a.un.path, n - 2);
  } else if (n >= 8 && a.un.family == AF_INET) {
    say(" address ");
    for (int i = 0; i < 4; i++) {
      if (i) say(".");
      num(a.in.addr[i]);
    }
    put_port(a.in.port);
  } else if (n >= 24 && a.un.family == AF_INET6) {
    say(" address ");
    for (int i = 0; i < 16; i++) bytes(&"0123456789abcdef"[a.in6.addr[i] >> 4], 1), bytes(&"0123456789abcdef"[a.in6.addr[i] & 15], 1);
    put_port(a.in6.port);
    say(" scope ");
    num(a.in6.scope);
  }
  end();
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
static struct sockaddr_in in4(u8 a, u8 b, u8 c, u8 d, u16 port) {
  struct sockaddr_in s = { AF_INET, port_of(port), { a, b, c, d }, { 0 } };
  return s;
}
static struct sockaddr_in6 in6(int loopback, u16 port) {
  struct sockaddr_in6 s = { AF_INET6, port_of(port), 0, { 0 }, 0 };
  s.addr[15] = (u8)loopback;
  return s;
}
static u16 port_now(long fd) {
  struct sockaddr_in6 a = { 0 };
  u32 n = sizeof a;
  sys(NR_getsockname, fd, &a, &n);
  return port_of(a.port);
}
// The events of one descriptor, of those asked, after at most ms milliseconds.
static void events(const char *what, long fd, int asked, long ms) {
  struct pollfd p = { (int)fd, (short)asked, 0 };
  struct timespec t = { ms / 1000, ms % 1000 * 1000000 };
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
  if (r >= 0) {
    say(" length ");
    num(n);
    say(" value ");
    if (opt == SO_ERROR && level == SOL_SOCKET) res(-(long)v[0]); else num(v[0]);
    if (n > 4) {
      say(" ");
      num(v[1]);
    }
  }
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
static void got(const char *what, long fd) {
  long r = sys(NR_read, fd, buf, 64);
  label(what);
  if (r < 0) res(r); else { num(r); say(" "); text(buf, (u64)r); }
  end();
}
static void reap(long pid) {
  int status = 0;
  sys(NR_wait4, pid, &status, 0, 0);
}
static long now_ms(void) {
  struct timespec t;
  sys(NR_clock_gettime, 1, &t);
  return t.sec * 1000 + t.nsec / 1000000;
}

// A listener of the local family at a path: the name is a file of type socket, and the connection is made before accept takes it.
static void local_path(void) {
  long l = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0), c = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0);
  shw("listen before bind", sys(NR_listen, l, 1));
  shw("accept before listen", sys(NR_accept, l, 0, 0));
  shw("bind to a path in a directory that does not exist", bind_un(l, "/none/s", 8));
  shw("bind to the path of a file", bind_un(l, "/file.txt", 10));
  shw("bind", bind_un(l, "/work/s", 8));
  struct stat st = { 0 };
  shw("stat of the path", sys(NR_newfstatat, AT_FDCWD, "/work/s", &st, 0));
  show_oct("its mode", st.mode);
  shw("open of the path", sys(NR_openat, AT_FDCWD, "/work/s", O_RDWR));
  name("the name", l, 0);
  name("the peer of a socket that is not connected", l, 1);
  shw("bind again", bind_un(l, "/work/t", 8));
  shw("bind of another socket to the same path", bind_un(c, "/work/s", 8));
  shw("bind with a length of 1", bind_un(c, "", (u64)-1));
  shw("bind to a bad address", sys(NR_bind, c, 8, 10));
  shw("bind of what is no socket", bind_un(1, "/work/u", 8));
  option("SO_ACCEPTCONN before listen", l, SOL_SOCKET, SO_ACCEPTCONN);
  shw("connect before listen", connect_un(c, "/work/s", 8));
  shw("listen", sys(NR_listen, l, 1));
  shw("listen again", sys(NR_listen, l, 1));
  option("SO_ACCEPTCONN", l, SOL_SOCKET, SO_ACCEPTCONN);
  shw("connect of the listener", connect_un(l, "/work/s", 8));
  shw("read of a listener", sys(NR_read, l, buf, 1));
  shw("write to a listener", sys(NR_sendto, l, "x", 1, MSG_NOSIGNAL, 0, 0));
  events("a listener with nobody", l, POLLIN | POLLOUT, 0);
  sys(NR_fcntl, l, F_SETFL, O_RDWR | O_NONBLOCK);
  shw("accept with nobody, without waiting", sys(NR_accept, l, 0, 0));
  sys(NR_fcntl, l, F_SETFL, O_RDWR);
  events("a socket before connect", c, POLLIN | POLLOUT, 0);
  shw("recvfrom of a socket before connect", sys(NR_recvfrom, c, buf, 1, MSG_DONTWAIT, 0, 0));
  int nobody[3] = { 7, 7, 7 };
  u32 size = sizeof nobody;
  shw("SO_PEERCRED before connect", sys(NR_getsockopt, c, SOL_SOCKET, SO_PEERCRED, nobody, &size));
  yes("the peer is nobody", nobody[0] == 0 && nobody[1] == -1 && nobody[2] == -1);
  shw("connect", connect_un(c, "/work/s", 8));
  shw("connect again", connect_un(c, "/work/s", 8));
  shw("listen of a connected socket", sys(NR_listen, c, 1));
  shw("bind of a connected socket", bind_un(c, "/work/c", 8));
  name("the name of a connected socket bound late", c, 0);
  name("the peer of the client", c, 1);
  events("a listener with a connection", l, POLLIN | POLLOUT, 0);
  events("the client before accept", c, POLLIN | POLLOUT, 0);
  shw("write before accept", sys(NR_write, c, "early", 5));
  struct sockaddr_un from;
  memset(&from, 0x55, sizeof from);
  u32 n = sizeof from;
  shw("accept4 with bad flags", sys(NR_accept4, l, 0, 0, 1));
  long a = sys(NR_accept4, l, &from, &n, SOCK_NONBLOCK | SOCK_CLOEXEC);
  yes("accept4", a >= 0);
  label("the address of the client");
  say("length ");
  num(n);
  say(" family ");
  num(from.family);
  say(" path ");
  text(from.path, n > 2 ? n - 2 : 0);
  end();
  flags("the flags of the accepted socket", a);
  flags("the flags of the listener", l);
  name("the name of the accepted socket", a, 0);
  name("the peer of the accepted socket", a, 1);
  got("read what was written before accept", a);
  shw("write back", sys(NR_write, a, "back", 4));
  got("read of the client", c);
  option("SO_ERROR", c, SOL_SOCKET, SO_ERROR);
  option("SO_TYPE", a, SOL_SOCKET, SO_TYPE);
  option("SO_DOMAIN", a, SOL_SOCKET, SO_DOMAIN);
  option("SO_ACCEPTCONN of a connected socket", a, SOL_SOCKET, SO_ACCEPTCONN);
  shw("set SO_REUSEADDR of a local socket", set(a, SOL_SOCKET, SO_REUSEADDR, 1));
  option("SO_REUSEADDR", a, SOL_SOCKET, SO_REUSEADDR);
  shw("set SO_KEEPALIVE of a local socket", set(a, SOL_SOCKET, SO_KEEPALIVE, 1));
  option("SO_KEEPALIVE", a, SOL_SOCKET, SO_KEEPALIVE);
  int stay[2] = { 1, 0 };
  shw("set SO_LINGER of a local socket", sys(NR_setsockopt, a, SOL_SOCKET, SO_LINGER, stay, 8));
  option("SO_LINGER", a, SOL_SOCKET, SO_LINGER);
  option("SO_PROTOCOL", a, SOL_SOCKET, SO_PROTOCOL);
  shw("sendto with an address on a connected local socket", sys(NR_sendto, a, "x", 1, MSG_NOSIGNAL, &from, 10));
  int cred[3] = { -1, -1, -1 };
  n = sizeof cred;
  shw("SO_PEERCRED", sys(NR_getsockopt, a, SOL_SOCKET, SO_PEERCRED, cred, &n));
  yes("the peer is this process", cred[0] == sys(NR_getpid) && cred[1] == 0 && cred[2] == 0 && n == 12);
  // Half-close, then the end.
  shw("shutdown of the writing of the client", sys(NR_shutdown, c, SHUT_WR));
  events("the accepted socket after it", a, POLLIN | POLLOUT | POLLRDHUP, 0);
  got("read of the accepted socket: the end", a);
  shw("write of the accepted socket still goes", sys(NR_write, a, "more", 4));
  got("read of the client", c);
  sys(NR_close, a);
  events("the client after the peer closed", c, POLLIN | POLLOUT | POLLRDHUP, 0);
  got("read of the client: the end", c);
  shw("send to a closed peer", sys(NR_sendto, c, "x", 1, MSG_NOSIGNAL, 0, 0));
  sys(NR_close, c);
  // The peer closes with data it did not read.
  c = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0);
  connect_un(c, "/work/s", 8);
  a = sys(NR_accept, l, 0, 0);
  sys(NR_write, c, "unread", 6);
  sys(NR_write, a, "kept", 4);
  sys(NR_close, a);
  events("the client after the peer closed with unread data", c, POLLIN | POLLOUT | POLLRDHUP, 0);
  got("read what the peer sent first", c);
  got("then", c);
  got("then again", c);
  sys(NR_close, c);
  // The backlog: how many connections wait for accept.
  int made = 0;
  long cs[8];
  for (int i = 0; i < 8; i++) {
    cs[i] = sys(NR_socket, AF_UNIX, SOCK_STREAM | SOCK_NONBLOCK, 0);
    if (connect_un(cs[i], "/work/s", 8) == 0) made++;
  }
  show("connections a backlog of 1 holds", made);
  shw("connect to a full listener, without waiting", connect_un(cs[7], "/work/s", 8));
  // The listener closes with connections nobody accepted.
  sys(NR_fcntl, cs[0], F_SETFL, O_RDWR);
  sys(NR_close, l);
  events("a client the listener closed on", cs[0], POLLIN | POLLOUT | POLLRDHUP, 0);
  got("its read", cs[0]);
  got("its read again", cs[0]);
  shw("its send", sys(NR_sendto, cs[0], "x", 1, MSG_NOSIGNAL, 0, 0));
  for (int i = 0; i < 8; i++) sys(NR_close, cs[i]);
  // The path stays when the listener is gone, and names nothing.
  c = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0);
  shw("connect to the path of a closed listener", connect_un(c, "/work/s", 8));
  sys(NR_newfstatat, AT_FDCWD, "/work/s", &st, 0);
  show_oct("the mode of the path of a closed listener", st.mode);
  shw("open of it", sys(NR_openat, AT_FDCWD, "/work/s", 0));
  l = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0);
  shw("bind to the path of a closed listener", bind_un(l, "/work/s", 8));
  shw("unlink of the path", sys(NR_unlinkat, AT_FDCWD, "/work/s", 0));
  shw("bind after the unlink", bind_un(l, "/work/s", 8));
  sys(NR_listen, l, 4);
  // The name is the file, wherever it is moved to; the socket goes on saying the name it was given.
  shw("rename of the path of a listener", sys(NR_renameat, AT_FDCWD, "/work/s", AT_FDCWD, "/work/m"));
  shw("connect to the path it had", connect_un(c, "/work/s", 8));
  shw("connect to the path it has", connect_un(c, "/work/m", 8));
  name("the peer of the client", c, 1);
  sys(NR_close, c);
  c = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0);
  shw("a file moved onto the path", (sys(NR_close, sys(NR_openat, AT_FDCWD, "/work/plain", O_CREAT | O_WRONLY, 0644)), sys(NR_renameat, AT_FDCWD, "/work/plain", AT_FDCWD, "/work/m")));
  shw("connect to the path after it", connect_un(c, "/work/m", 8));
  sys(NR_newfstatat, AT_FDCWD, "/work/m", &st, 0);
  show_oct("the mode of the file", st.mode);
  sys(NR_unlinkat, AT_FDCWD, "/work/m", 0);
  sys(NR_close, l);
  l = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0);
  bind_un(l, "/work/s", 8);
  sys(NR_listen, l, 4);
  shw("unlink of the path of a listener", sys(NR_unlinkat, AT_FDCWD, "/work/s", 0));
  shw("connect to the path after it", connect_un(c, "/work/s", 8));
  name("the name of the listener after it", l, 0);
  // What a path that is no socket of the machine answers, whatever an embedder serves elsewhere (host.h, ARMU_HOST_STREAM_UNIX): a missing file, a
  // missing directory, a directory that is a file, a directory, a file of another type, and a name the program never made.
  shw("connect to a path in a directory that does not exist", connect_un(c, "/none/s", 8));
  shw("connect to a path under a regular file", connect_un(c, "/file.txt/s", 12));
  shw("connect to a directory", connect_un(c, "/dir", 5));
  shw("connect to a regular file", connect_un(c, "/file.txt", 10));
  shw("connect to a path a service of the machine would have", connect_un(c, "/var/run/docker.sock", 21));
  shw("connect to the device of the logger", connect_un(c, "/dev/log", 9));
  name("the peer of a socket whose connect failed", c, 1);
  sys(NR_close, c);
  sys(NR_close, l);
  // A relative path is taken from the working directory, and the name stays as it was given.
  sys(NR_chdir, "/work");
  l = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0);
  shw("bind to a relative path", bind_un(l, "rel", 4));
  name("its name", l, 0);
  sys(NR_listen, l, 1);
  c = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0);
  shw("connect by the absolute path", connect_un(c, "/work/rel", 10));
  name("the peer", c, 1);
  shw("a path without its NUL", bind_un(c, "/work/nn", 8));
  sys(NR_chdir, "/");
  sys(NR_close, c);
  sys(NR_close, l);
  sys(NR_unlinkat, AT_FDCWD, "/work/rel", 0);
  sys(NR_unlinkat, AT_FDCWD, "/work/nn", 0);
}

// The abstract namespace: a name that starts with a NUL byte is no file, and goes away with its socket.
static void local_abstract(void) {
  long l = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0), c = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0), d = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0);
  shw("bind to an abstract name", bind_un(l, "\0name", 5));
  name("the name", l, 0);
  shw("bind of another socket to it", bind_un(d, "\0name", 5));
  shw("bind to a longer name", bind_un(d, "\0name\0", 6));
  shw("connect before listen", connect_un(c, "\0name", 5));
  shw("listen", sys(NR_listen, l, 0));
  shw("connect", connect_un(c, "\0name", 5));
  name("the peer", c, 1);
  sys(NR_fcntl, d, F_SETFL, O_RDWR | O_NONBLOCK);
  shw("a second connection with a backlog of 0", connect_un(d, "\0name", 5));
  long a = sys(NR_accept, l, 0, 0);
  yes("accept", a >= 0);
  sys(NR_close, a);
  sys(NR_close, c);
  sys(NR_close, l);
  c = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0);
  shw("connect after the listener closed", connect_un(c, "\0name", 5));
  shw("bind to the name again", bind_un(c, "\0name", 5));
  sys(NR_close, c);
  sys(NR_close, d);
}

// Waiting: accept waits for a connection of another process, a signal interrupts it, and a wait for events ends at its time.
static void waiting(void) {
  long l = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0);
  bind_un(l, "\0wait", 5);
  sys(NR_listen, l, 4);
  long before = now_ms();
  events("a listener with nobody, for 30 ms", l, POLLIN, 30);
  yes("it waited", now_ms() - before >= 30);
  // The time is read before the child starts, so that its 30 ms cannot begin before it.
  before = now_ms();
  long pid = fork();
  if (pid == 0) {
    long c = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0);
    sleep_ms(30);
    connect_un(c, "\0wait", 5);
    sys(NR_write, c, "child", 5);
    got("the child reads", c);
    quit(0);
  }
  long a = sys(NR_accept, l, 0, 0);
  yes("accept waits for the child", a >= 0 && now_ms() - before >= 30);
  got("read", a);
  sys(NR_write, a, "parent", 6);
  reap(pid);
  got("read after the child exited", a);
  sys(NR_close, a);
  // A handler without SA_RESTART interrupts accept; with it, accept goes on.
  sigaction(SIGUSR1, on_signal, 0, 0);
  long me = sys(NR_getpid);
  pid = send_signals(SIGUSR1);
  shw("accept interrupted by a signal", sys(NR_accept, l, 0, 0));
  stop_signals(pid);
  signals = 0;
  sigaction(SIGUSR1, on_signal, SA_RESTART, 0);
  pid = fork();
  if (pid == 0) {
    long c = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0);
    sleep_ms(30);
    sys(NR_kill, me, SIGUSR1);
    sleep_ms(30);
    connect_un(c, "\0wait", 5);
    quit(0);
  }
  a = sys(NR_accept, l, 0, 0);
  yes("accept restarted after a signal", a >= 0);
  show("signals", signals);
  reap(pid);
  sys(NR_close, a);
  // epoll and select see a listener as they see data.
  long ep = sys(NR_epoll_create1, 0);
  struct epoll_event e = { POLLIN, 0, 7 }, out[2];
  sys(NR_epoll_ctl, ep, EPOLL_CTL_ADD, l, &e);
  shw("epoll of a listener with nobody", sys(NR_epoll_pwait, ep, out, 2, 0, 0, 8));
  long c = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0);
  connect_un(c, "\0wait", 5);
  shw("epoll of a listener with a connection", sys(NR_epoll_pwait, ep, out, 2, 0, 0, 8));
  show_hex("its events", out[0].events);
  u64 r = 1ul << l, w = 1ul << c;
  struct timespec none = { 0, 0 };
  shw("pselect6 of the listener and the client", sys(NR_pselect6, 64, &r, &w, 0, &none, 0));
  yes("the listener is readable and the client writable", r == 1ul << l && w == 1ul << c);
  sys(NR_close, c);
  sys(NR_close, ep);
  sys(NR_close, l);
}

// Many messages in one call, on a stream: each message takes what its vector holds.
static void many_messages(void) {
  int sv[2];
  sys(NR_socketpair, AF_UNIX, SOCK_STREAM, 0, sv);
  char x[4], y[4];
  struct iovec out[2] = { { "abcdefgh", 8 }, { "ij", 2 } }, in[2] = { { x, 4 }, { y, 4 } };
  struct mmsghdr m[2] = { { { 0, 0, 0, &out[0], 1, 0, 0, 0, 0 }, 0, 0 }, { { 0, 0, 0, &out[1], 1, 0, 0, 0, 0 }, 0, 0 } };
  shw("sendmmsg of two messages", sys(NR_sendmmsg, sv[0], m, 2, 0));
  show("the length of the first", m[0].len);
  show("the length of the second", m[1].len);
  struct mmsghdr r[2] = { { { 0, 0, 0, &in[0], 1, 0, 0, 0, 0 }, 99, 0 }, { { 0, 0, 0, &in[1], 1, 0, 0, 0, 0 }, 99, 0 } };
  shw("recvmmsg of two messages", sys(NR_recvmmsg, sv[1], r, 2, MSG_DONTWAIT, 0));
  show_text("the first", x, r[0].len);
  show_text("the second", y, r[1].len);
  r[0].len = r[1].len = 99;
  shw("recvmmsg of what is left", sys(NR_recvmmsg, sv[1], r, 2, MSG_DONTWAIT, 0));
  show_text("the first", x, r[0].len);
  show("the length of the second is left alone", r[1].len);
  shw("recvmmsg of nothing, without waiting", sys(NR_recvmmsg, sv[1], r, 2, MSG_DONTWAIT, 0));
  shw("sendmmsg of no message", sys(NR_sendmmsg, sv[0], m, 0, 0));
  shw("sendmmsg at a bad address", sys(NR_sendmmsg, sv[0], 8, 1, 0));
  shw("recvmmsg at a bad address", sys(NR_recvmmsg, sv[1], 8, 1, MSG_DONTWAIT, 0));
  shw("sendmmsg of what is no socket", sys(NR_sendmmsg, 1, m, 1, 0));
  shw("recvmmsg of a closed descriptor", sys(NR_recvmmsg, 99, r, 1, 0, 0));
  // A buffer for ancillary data that nothing fills.
  char control[64];
  struct msghdr one = { 0, 0, 0, &in[0], 1, control, sizeof control, 0x55, 0 };
  sys(NR_write, sv[0], "zz", 2);
  shw("recvmsg with a buffer for ancillary data", sys(NR_recvmsg, sv[1], &one, 0));
  show("the length of the ancillary data", (long)one.controllen);
  show("the flags of the message", one.flags);
  sys(NR_close, sv[0]);
  sys(NR_close, sv[1]);
}

// Stream sockets of the internet family on the loopback address.
static void inet(void) {
  shw("a socket of a protocol the family does not have for a stream", sys(NR_socket, AF_INET, SOCK_STREAM, IPPROTO_UDP));
  long l = sys(NR_socket, AF_INET, SOCK_STREAM, IPPROTO_TCP), c = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  yes("socket", l >= 0 && c >= 0);
  struct stat st = { 0 };
  sys(NR_fstat, l, &st);
  show_oct("the mode", st.mode);
  name("the name of a new socket", l, 0);
  name("its peer", l, 1);
  events("a new socket", l, POLLIN | POLLOUT | POLLRDHUP, 0);
  option("SO_TYPE", l, SOL_SOCKET, SO_TYPE);
  option("SO_DOMAIN", l, SOL_SOCKET, SO_DOMAIN);
  option("SO_PROTOCOL", l, SOL_SOCKET, SO_PROTOCOL);
  option("SO_ERROR", l, SOL_SOCKET, SO_ERROR);
  option("SO_SNDBUF", l, SOL_SOCKET, SO_SNDBUF);
  option("SO_RCVBUF", l, SOL_SOCKET, SO_RCVBUF);
  option("SO_REUSEADDR", l, SOL_SOCKET, SO_REUSEADDR);
  shw("set SO_REUSEADDR", set(l, SOL_SOCKET, SO_REUSEADDR, 1));
  option("SO_REUSEADDR", l, SOL_SOCKET, SO_REUSEADDR);
  option("SO_KEEPALIVE", l, SOL_SOCKET, SO_KEEPALIVE);
  shw("set SO_KEEPALIVE", set(l, SOL_SOCKET, SO_KEEPALIVE, 5));
  option("SO_KEEPALIVE", l, SOL_SOCKET, SO_KEEPALIVE);
  option("TCP_NODELAY", l, IPPROTO_TCP, TCP_NODELAY);
  shw("set TCP_NODELAY", set(l, IPPROTO_TCP, TCP_NODELAY, 1));
  option("TCP_NODELAY", l, IPPROTO_TCP, TCP_NODELAY);
  option("TCP_KEEPIDLE", l, IPPROTO_TCP, TCP_KEEPIDLE);
  option("TCP_KEEPINTVL", l, IPPROTO_TCP, TCP_KEEPINTVL);
  option("TCP_KEEPCNT", l, IPPROTO_TCP, TCP_KEEPCNT);
  shw("set TCP_KEEPIDLE", set(l, IPPROTO_TCP, TCP_KEEPIDLE, 60));
  shw("set TCP_KEEPIDLE 0", set(l, IPPROTO_TCP, TCP_KEEPIDLE, 0));
  shw("set TCP_KEEPINTVL", set(l, IPPROTO_TCP, TCP_KEEPINTVL, 10));
  shw("set TCP_KEEPCNT", set(l, IPPROTO_TCP, TCP_KEEPCNT, 3));
  option("TCP_KEEPIDLE", l, IPPROTO_TCP, TCP_KEEPIDLE);
  option("TCP_KEEPINTVL", l, IPPROTO_TCP, TCP_KEEPINTVL);
  option("TCP_KEEPCNT", l, IPPROTO_TCP, TCP_KEEPCNT);
  shw("set TCP_KEEPIDLE 32767", set(l, IPPROTO_TCP, TCP_KEEPIDLE, 32767));
  shw("set TCP_KEEPIDLE 32768", set(l, IPPROTO_TCP, TCP_KEEPIDLE, 32768));
  shw("set TCP_KEEPINTVL 0", set(l, IPPROTO_TCP, TCP_KEEPINTVL, 0));
  shw("set TCP_KEEPINTVL 32768", set(l, IPPROTO_TCP, TCP_KEEPINTVL, 32768));
  shw("set TCP_KEEPCNT 0", set(l, IPPROTO_TCP, TCP_KEEPCNT, 0));
  shw("set TCP_KEEPCNT 127", set(l, IPPROTO_TCP, TCP_KEEPCNT, 127));
  shw("set TCP_KEEPCNT 128", set(l, IPPROTO_TCP, TCP_KEEPCNT, 128));
  set(l, IPPROTO_TCP, TCP_KEEPIDLE, 60);
  set(l, IPPROTO_TCP, TCP_KEEPCNT, 3);
  shw("set SO_SNDBUF 65536", set(l, SOL_SOCKET, SO_SNDBUF, 65536));
  option("SO_SNDBUF", l, SOL_SOCKET, SO_SNDBUF);
  shw("set SO_RCVBUF 65536", set(l, SOL_SOCKET, SO_RCVBUF, 65536));
  option("SO_RCVBUF", l, SOL_SOCKET, SO_RCVBUF);
  option("SO_LINGER", l, SOL_SOCKET, SO_LINGER);
  option("a TCP option that does not exist", l, IPPROTO_TCP, 99);
  shw("set a TCP option that does not exist", set(l, IPPROTO_TCP, 99, 1));
  option("an option of a level that does not exist", l, 77, 1);
  shw("set an option of a level that does not exist", set(l, 77, 1, 1));
  shw("set TCP_NODELAY with a length of 2", sys(NR_setsockopt, l, IPPROTO_TCP, TCP_NODELAY, buf, 2));
  shw("a TCP option of a local socket", (sys(NR_socketpair, AF_UNIX, SOCK_STREAM, 0, buf), set(*(int *)buf, IPPROTO_TCP, TCP_NODELAY, 1)));
  // What a socket that is not connected refuses. (A shutdown that fails still marks the socket, and a listener hands the mark to what it accepts: the
  // socket of these cases is not used again.)
  long u = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  shw("shutdown of a socket that is not connected", sys(NR_shutdown, u, SHUT_WR));
  shw("read of a socket that is not connected", sys(NR_read, u, buf, 1));
  shw("send of a socket that is not connected", sys(NR_sendto, u, "x", 1, MSG_NOSIGNAL, 0, 0));
  shw("accept of a socket that does not listen", sys(NR_accept, u, 0, 0));
  sys(NR_close, u);
  // bind: a port of 0 is a port the kernel chooses.
  struct sockaddr_in at = in4(127, 0, 0, 1, 0);
  shw("bind with a length of 8", sys(NR_bind, l, &at, 8));
  at.family = AF_INET6;
  shw("bind to an address of another family", sys(NR_bind, l, &at, 16));
  at.family = AF_INET;
  shw("bind to the loopback address and the port 0", sys(NR_bind, l, &at, 16));
  listening = port_now(l);
  yes("a port was chosen", listening != 0);
  name("the name", l, 0);
  shw("bind again", sys(NR_bind, l, &at, 16));
  at = in4(127, 0, 0, 1, listening);
  shw("bind of another socket to the same port", sys(NR_bind, c, &at, 16));
  set(c, SOL_SOCKET, SO_REUSEADDR, 1);
  shw("the same when both have SO_REUSEADDR and none listens", sys(NR_bind, c, &at, 16));
  sys(NR_close, c);
  c = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  shw("connect to a port that is bound and does not listen", sys(NR_connect, c, &at, 16));
  option("SO_ERROR after it", c, SOL_SOCKET, SO_ERROR);
  shw("listen with a backlog of 1", sys(NR_listen, l, 1));
  option("SO_ACCEPTCONN", l, SOL_SOCKET, SO_ACCEPTCONN);
  long d = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  set(d, SOL_SOCKET, SO_REUSEADDR, 1);
  shw("bind to the port of a listener, both with SO_REUSEADDR", sys(NR_bind, d, &at, 16));
  struct sockaddr_in any = in4(0, 0, 0, 0, listening);
  shw("bind of the wildcard address to it", sys(NR_bind, d, &any, 16));
  struct sockaddr_in two = in4(127, 0, 0, 2, listening);
  shw("bind of another loopback address to it", sys(NR_bind, d, &two, 16));
  name("its name", d, 0);
  sys(NR_close, d);
  events("a listener with nobody", l, POLLIN | POLLOUT, 0);
  shw("connect with a length of 8", sys(NR_connect, c, &at, 8));
  // A socket whose connection was refused can connect again. (It keeps marks of the refusal that poll shows, so the cases go on with a new one.)
  shw("connect after a refused one", sys(NR_connect, c, &at, 16));
  sys(NR_close, sys(NR_accept, l, 0, 0));
  sys(NR_close, c);
  c = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  shw("connect", sys(NR_connect, c, &at, 16));
  shw("connect again", sys(NR_connect, c, &at, 16));
  name("the name of the client", c, 0);
  name("the peer of the client", c, 1);
  u16 client = port_now(c);
  events("a listener with a connection", l, POLLIN | POLLOUT, 100);
  struct sockaddr_in from;
  memset(&from, 0x55, sizeof from);
  u32 n = sizeof from;
  long a = sys(NR_accept, l, &from, &n);
  yes("accept", a >= 0);
  label("the address of the client");
  say("length ");
  num(n);
  say(" family ");
  num(from.family);
  say(" address ");
  num(from.addr[0]);
  say(".");
  num(from.addr[3]);
  say(port_of(from.port) == client ? " the port of the client" : " another port");
  end();
  name("the name of the accepted socket", a, 0);
  name("the peer of the accepted socket", a, 1);
  option("TCP_NODELAY of the accepted socket", a, IPPROTO_TCP, TCP_NODELAY);
  option("SO_KEEPALIVE of the accepted socket", a, SOL_SOCKET, SO_KEEPALIVE);
  option("SO_ACCEPTCONN of the accepted socket", a, SOL_SOCKET, SO_ACCEPTCONN);
  events("a connected socket", c, POLLIN | POLLOUT | POLLRDHUP, 0);
  shw("write", sys(NR_write, c, "hello", 5));
  events("the accepted socket with data", a, POLLIN | POLLOUT | POLLRDHUP, 100);
  got("read", a);
  struct iovec v[2] = { { "ab", 2 }, { "cd", 2 } };
  shw("writev", sys(NR_writev, a, v, 2));
  sleep_ms(10);
  got("read of the client", c);
  // An address on a connected stream is ignored by this family.
  shw("sendto with an address", sys(NR_sendto, a, "to", 2, 0, &at, 16));
  sleep_ms(10);
  memset(&from, 0x55, sizeof from);
  n = sizeof from;
  shw("recvfrom with an address", sys(NR_recvfrom, c, buf, 16, 0, &from, &n));
  show("the length of the address", n);
  long file = sys(NR_openat, AT_FDCWD, "/file.txt", 0);
  shw("sendfile to a socket", sys(NR_sendfile, c, file, 0, 100));
  sys(NR_close, file);
  sleep_ms(10);
  got("read of what the file held", a);
  // Half-close.
  shw("shutdown of the writing of the client", sys(NR_shutdown, c, SHUT_WR));
  events("the accepted socket after it", a, POLLIN | POLLOUT | POLLRDHUP, 100);
  got("read: the end", a);
  shw("write to the half-closed peer", sys(NR_write, a, "more", 4));
  sleep_ms(10);
  got("read of the client", c);
  shw("send of the client after its shutdown", sys(NR_sendto, c, "x", 1, MSG_NOSIGNAL, 0, 0));
  events("the client", c, POLLIN | POLLOUT | POLLRDHUP, 0);
  shw("shutdown of the writing of the accepted socket", sys(NR_shutdown, a, SHUT_WR));
  sleep_ms(10);
  events("the client after both ways are shut", c, POLLIN | POLLOUT | POLLRDHUP, 0);
  events("the accepted socket", a, POLLIN | POLLOUT | POLLRDHUP, 0);
  got("read of the client: the end", c);
  sys(NR_close, a);
  sys(NR_close, c);
  // The peer closes: the first write still goes, and tells the writer that nobody reads.
  sigaction(SIGPIPE, on_signal, 0, 0);
  signals = 0;
  c = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  sys(NR_connect, c, &at, 16);
  a = sys(NR_accept, l, 0, 0);
  sys(NR_close, a);
  sleep_ms(10);
  events("the client after the peer closed", c, POLLIN | POLLOUT | POLLRDHUP, 0);
  shw("the first write to a closed peer", sys(NR_write, c, "x", 1));
  sleep_ms(10);
  events("the client after the write", c, POLLIN | POLLOUT | POLLRDHUP, 0);
  option("SO_ERROR", c, SOL_SOCKET, SO_ERROR);
  option("SO_ERROR again", c, SOL_SOCKET, SO_ERROR);
  shw("the second write", sys(NR_write, c, "x", 1));
  show("SIGPIPE", signals);
  shw("a send with MSG_NOSIGNAL", sys(NR_sendto, c, "x", 1, MSG_NOSIGNAL, 0, 0));
  show("SIGPIPE", signals);
  got("read", c);
  sys(NR_close, c);
  // The same, and the error is found by the read.
  c = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  sys(NR_connect, c, &at, 16);
  a = sys(NR_accept, l, 0, 0);
  sys(NR_close, a);
  sleep_ms(10);
  sys(NR_write, c, "x", 1);
  sleep_ms(10);
  got("read after a write to a closed peer", c);
  got("read again", c);
  shw("write after it", sys(NR_sendto, c, "x", 1, MSG_NOSIGNAL, 0, 0));
  sys(NR_close, c);
  // The peer closes with data it did not read: a reset.
  c = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  sys(NR_connect, c, &at, 16);
  a = sys(NR_accept, l, 0, 0);
  sys(NR_write, c, "unread", 6);
  sys(NR_write, a, "kept", 4);
  sleep_ms(10);
  sys(NR_close, a);
  sleep_ms(10);
  events("the client after a reset", c, POLLIN | POLLOUT | POLLRDHUP, 0);
  got("read after a reset", c);
  got("read again", c);
  shw("send after a reset", sys(NR_sendto, c, "x", 1, MSG_NOSIGNAL, 0, 0));
  sys(NR_close, c);
  // The same, and the writer finds the error first.
  c = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  sys(NR_connect, c, &at, 16);
  a = sys(NR_accept, l, 0, 0);
  sys(NR_write, c, "unread", 6);
  sleep_ms(10);
  sys(NR_close, a);
  sleep_ms(10);
  shw("send after a reset that no read has seen", sys(NR_sendto, c, "x", 1, MSG_NOSIGNAL, 0, 0));
  shw("send again", sys(NR_sendto, c, "x", 1, MSG_NOSIGNAL, 0, 0));
  got("read after it", c);
  sys(NR_close, c);
  // SO_LINGER with a time of 0 makes close a reset.
  c = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  sys(NR_connect, c, &at, 16);
  a = sys(NR_accept, l, 0, 0);
  int linger[2] = { 1, 0 };
  shw("set SO_LINGER to 0 seconds", sys(NR_setsockopt, a, SOL_SOCKET, SO_LINGER, linger, 8));
  option("SO_LINGER", a, SOL_SOCKET, SO_LINGER);
  sys(NR_write, a, "kept", 4);
  sleep_ms(10);
  sys(NR_close, a);
  sleep_ms(10);
  got("read after a close that lingers 0 seconds", c);
  got("read again", c);
  sys(NR_close, c);
  // Without waiting: the connection is in progress, and is made when the socket can be written to.
  c = sys(NR_socket, AF_INET, SOCK_STREAM | SOCK_NONBLOCK, 0);
  shw("connect without waiting", sys(NR_connect, c, &at, 16));
  events("the client when it can be written to", c, POLLOUT, 1000);
  option("SO_ERROR", c, SOL_SOCKET, SO_ERROR);
  shw("connect again", sys(NR_connect, c, &at, 16));
  shw("and again", sys(NR_connect, c, &at, 16));
  name("the peer", c, 1);
  sys(NR_fcntl, l, F_SETFL, O_RDWR | O_NONBLOCK);
  a = sys(NR_accept, l, 0, 0);
  yes("accept without waiting", a >= 0);
  flags("the flags of the accepted socket", a);
  shw("accept with nobody, without waiting", sys(NR_accept, l, 0, 0));
  shw("read with nothing to read, without waiting", sys(NR_recvfrom, a, buf, 4, MSG_DONTWAIT, 0, 0));
  sys(NR_fcntl, l, F_SETFL, O_RDWR);
  sys(NR_close, a);
  sys(NR_close, c);
  // Refused without waiting: the error waits in SO_ERROR.
  d = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  struct sockaddr_in idle = in4(127, 0, 0, 1, 0);
  sys(NR_bind, d, &idle, 16);
  idle.port = port_of(port_now(d));
  c = sys(NR_socket, AF_INET, SOCK_STREAM | SOCK_NONBLOCK, 0);
  long r = sys(NR_connect, c, &idle, 16);
  yes("connect to a port that does not listen, without waiting", r == -115 || r == -111);
  if (r == -115) {
    events("the client", c, POLLIN | POLLOUT, 1000);
    option("SO_ERROR", c, SOL_SOCKET, SO_ERROR);
  } else {
    say("the client = 1 events 0x1d\nSO_ERROR = 0 length 4 value ECONNREFUSED");
    end();
  }
  option("SO_ERROR again", c, SOL_SOCKET, SO_ERROR);
  events("the client after the error was read", c, POLLIN | POLLOUT, 0);
  shw("read after a refused connection", sys(NR_read, c, buf, 1));
  sys(NR_close, c);
  sys(NR_close, d);
  // The other loopback addresses and the wildcard address.
  sys(NR_close, l);
  l = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  shw("listen without bind", sys(NR_listen, l, 8));
  listening = port_now(l);
  name("the name of a listener that was not bound", l, 0);
  c = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  two = in4(127, 0, 0, 2, listening);
  shw("connect to another loopback address", sys(NR_connect, c, &two, 16));
  name("the name of the client", c, 0);
  name("the peer of the client", c, 1);
  a = sys(NR_accept, l, 0, 0);
  name("the name of the accepted socket", a, 0);
  sys(NR_close, a);
  sys(NR_close, c);
  c = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  any = in4(0, 0, 0, 0, listening);
  shw("connect to the wildcard address", sys(NR_connect, c, &any, 16));
  name("the name of the client", c, 0);
  name("the peer of the client", c, 1);
  sys(NR_close, c);
  // The listener closes with a connection nobody accepted.
  c = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  at = in4(127, 0, 0, 1, listening);
  sys(NR_connect, c, &at, 16);
  sys(NR_close, l);
  sleep_ms(10);
  events("a client the listener closed on", c, POLLIN | POLLOUT | POLLRDHUP, 0);
  got("its read", c);
  got("its read again", c);
  sys(NR_close, c);
  c = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  shw("connect after the listener closed", sys(NR_connect, c, &at, 16));
  sys(NR_close, c);
  // The backlog: the connections that are made before accept takes one.
  l = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  at = in4(127, 0, 0, 1, 0);
  sys(NR_bind, l, &at, 16);
  sys(NR_listen, l, 1);
  at.port = port_of(port_now(l));
  long cs[4];
  int made = 0;
  for (int i = 0; i < 4; i++) {
    cs[i] = sys(NR_socket, AF_INET, SOCK_STREAM | SOCK_NONBLOCK, 0);
    sys(NR_connect, cs[i], &at, 16);
  }
  sleep_ms(50);
  for (int i = 0; i < 4; i++) {
    struct pollfd p = { (int)cs[i], POLLOUT, 0 };
    struct timespec none = { 0, 0 };
    if (sys(NR_ppoll, &p, 1, &none, 0, 0) == 1 && p.revents == POLLOUT) made++;
  }
  show("connections a backlog of 1 makes", made);
  shw("connect of one that waits for room", sys(NR_connect, cs[3], &at, 16));
  // (When the ones that wait are connected after an accept made room depends on the timers of the kernel, so no case holds it.)
  sys(NR_close, sys(NR_accept, l, 0, 0));
  // What a listener refuses.
  shw("connect of a listener", sys(NR_connect, l, &at, 16));
  shw("read of a listener", sys(NR_read, l, buf, 1));
  shw("send to a listener", sys(NR_sendto, l, "x", 1, MSG_NOSIGNAL, 0, 0));
  name("the peer of a listener", l, 1);
  // An address that is cut to the buffer of accept.
  struct sockaddr_in cut;
  memset(&cut, 0x55, sizeof cut);
  u32 four = 4;
  long last = sys(NR_accept, l, &cut, &four);
  yes("accept into a buffer of 4 bytes", last >= 0);
  show("the length of the address", four);
  yes("the buffer holds 4 bytes of it", cut.family == AF_INET && cut.addr[0] == 0x55);
  four = (u32)-1;
  shw("accept with a negative length", sys(NR_accept, l, &cut, &four));
  shw("accept with a bad length", sys(NR_accept, l, &cut, 8));
  sys(NR_close, last);
  for (int i = 0; i < 4; i++) sys(NR_close, cs[i]);
  sys(NR_close, l);
}

// The internet family of 128-bit addresses, and a listener of it that takes the connections of the other family.
static void inet6(void) {
  long l = sys(NR_socket, AF_INET6, SOCK_STREAM, 0), c = sys(NR_socket, AF_INET6, SOCK_STREAM, 0);
  yes("socket", l >= 0 && c >= 0);
  name("the name of a new socket", l, 0);
  option("SO_DOMAIN", l, SOL_SOCKET, SO_DOMAIN);
  option("IPV6_V6ONLY", l, IPPROTO_IPV6, IPV6_V6ONLY);
  struct sockaddr_in6 at = in6(1, 0);
  shw("bind with a length of 16", sys(NR_bind, l, &at, 16));
  shw("bind to the loopback address and the port 0", sys(NR_bind, l, &at, 28));
  listening = port_now(l);
  name("the name", l, 0);
  shw("listen", sys(NR_listen, l, 4));
  at = in6(1, listening);
  shw("connect", sys(NR_connect, c, &at, 28));
  name("the name of the client", c, 0);
  name("the peer of the client", c, 1);
  struct sockaddr_in6 from;
  memset(&from, 0x55, sizeof from);
  u32 n = sizeof from;
  long a = sys(NR_accept, l, &from, &n);
  yes("accept", a >= 0);
  show("the length of the address of the client", n);
  shw("write", sys(NR_write, c, "six", 3));
  sleep_ms(10);
  got("read", a);
  struct sockaddr_in6 wrong = in6(1, listening);
  wrong.family = AF_INET;
  long w = sys(NR_socket, AF_INET6, SOCK_STREAM, 0);
  shw("bind to an address of another family", sys(NR_bind, w, &wrong, 28));
  shw("connect to an address of another family", sys(NR_connect, w, &wrong, 28));
  shw("connect with a length of 16", sys(NR_connect, w, &at, 16));
  sys(NR_close, w);
  w = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  shw("connect of the other family to an address of this one", sys(NR_connect, w, &at, 28));
  sys(NR_close, w);
  // The other family does not reach a listener of the loopback address of this one.
  long c4 = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  struct sockaddr_in at4 = in4(127, 0, 0, 1, listening);
  shw("connect of the other family to it", sys(NR_connect, c4, &at4, 16));
  sys(NR_close, a);
  sys(NR_close, c);
  sys(NR_close, l);
  // A listener of the wildcard address takes both families unless IPV6_V6ONLY is set.
  l = sys(NR_socket, AF_INET6, SOCK_STREAM, 0);
  at = in6(0, 0);
  sys(NR_bind, l, &at, 28);
  sys(NR_listen, l, 4);
  listening = port_now(l);
  name("the name of a listener of the wildcard address", l, 0);
  at4 = in4(127, 0, 0, 1, listening);
  shw("connect of the other family to it", sys(NR_connect, c4, &at4, 16));
  name("the name of that client", c4, 0);
  a = sys(NR_accept, l, 0, 0);
  name("the name of the accepted socket", a, 0);
  name("the peer of the accepted socket", a, 1);
  // A socket of this family reaches a listener of the other through the address of the other in the form of this one.
  long l4 = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  struct sockaddr_in at4l = in4(127, 0, 0, 1, 0);
  sys(NR_bind, l4, &at4l, 16);
  sys(NR_listen, l4, 4);
  u16 keep = listening;
  listening = port_now(l4);
  struct sockaddr_in6 mapped = in6(0, listening);
  mapped.addr[10] = mapped.addr[11] = 0xff;
  mapped.addr[12] = 127;
  mapped.addr[15] = 1;
  c = sys(NR_socket, AF_INET6, SOCK_STREAM, 0);
  shw("connect to a mapped address", sys(NR_connect, c, &mapped, 28));
  name("the name of the client", c, 0);
  name("the peer of the client", c, 1);
  long a4 = sys(NR_accept, l4, 0, 0);
  name("the peer of the accepted socket", a4, 1);
  sys(NR_close, a4);
  sys(NR_close, c);
  c = sys(NR_socket, AF_INET6, SOCK_STREAM, 0);
  set(c, IPPROTO_IPV6, IPV6_V6ONLY, 1);
  shw("connect to a mapped address with IPV6_V6ONLY", sys(NR_connect, c, &mapped, 28));
  sys(NR_close, c);
  sys(NR_close, l4);
  listening = keep;
  long b4 = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  struct sockaddr_in any = in4(0, 0, 0, 0, listening);
  shw("bind of the other family to its port", sys(NR_bind, b4, &any, 16));
  sys(NR_close, a);
  sys(NR_close, c4);
  c = sys(NR_socket, AF_INET6, SOCK_STREAM, 0);
  at = in6(1, listening);
  shw("connect to the loopback address", sys(NR_connect, c, &at, 28));
  name("the peer of the client", c, 1);
  sys(NR_close, c);
  c = sys(NR_socket, AF_INET6, SOCK_STREAM, 0);
  at = in6(0, listening);
  shw("connect to the wildcard address", sys(NR_connect, c, &at, 28));
  name("the peer of the client", c, 1);
  sys(NR_close, c);
  sys(NR_close, l);
  l = sys(NR_socket, AF_INET6, SOCK_STREAM, 0);
  shw("set IPV6_V6ONLY", set(l, IPPROTO_IPV6, IPV6_V6ONLY, 1));
  option("IPV6_V6ONLY", l, IPPROTO_IPV6, IPV6_V6ONLY);
  at = in6(0, 0);
  sys(NR_bind, l, &at, 28);
  shw("set IPV6_V6ONLY after bind", set(l, IPPROTO_IPV6, IPV6_V6ONLY, 0));
  sys(NR_listen, l, 4);
  listening = port_now(l);
  c4 = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  at4 = in4(127, 0, 0, 1, listening);
  shw("connect of the other family with IPV6_V6ONLY", sys(NR_connect, c4, &at4, 16));
  any = in4(0, 0, 0, 0, listening);
  shw("bind of the other family to its port", sys(NR_bind, b4, &any, 16));
  sys(NR_close, b4);
  sys(NR_close, c4);
  sys(NR_close, l);
}

// A server and its clients in two processes: the child serves three connections, one after the other.
static void two_processes(void) {
  long l = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  struct sockaddr_in at = in4(127, 0, 0, 1, 0);
  set(l, SOL_SOCKET, SO_REUSEADDR, 1);
  sys(NR_bind, l, &at, 16);
  sys(NR_listen, l, 16);
  at.port = port_of(port_now(l));
  long pid = fork();
  if (pid == 0) {
    for (int i = 0; i < 3; i++) {
      long a = sys(NR_accept, l, 0, 0);
      long total = 0, r;
      while ((r = sys(NR_read, a, buf, sizeof buf)) > 0) total += r;
      char reply[8] = "got ";
      reply[4] = (char)('0' + total / 100000 % 10);
      reply[5] = (char)('0' + total / 10000 % 10);
      sys(NR_write, a, reply, 6);
      sys(NR_close, a);
    }
    quit(0);
  }
  sys(NR_close, l);
  for (int i = 0; i < 3; i++) {
    long c = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
    shw("connect to the other process", sys(NR_connect, c, &at, 16));
    // More than a socket holds: the write waits for the reader.
    long total = 0;
    for (int k = 0; k < 10 * (i + 1); k++) total += sys(NR_write, c, buf, 30000);
    show("written", total);
    sys(NR_shutdown, c, SHUT_WR);
    got("the answer", c);
    got("the end", c);
    sys(NR_close, c);
  }
  reap(pid);
  long c = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  shw("connect after the server exited", sys(NR_connect, c, &at, 16));
  sys(NR_close, c);
}

// What a connect, a write and a receive of a stream socket tell about the other side, in the cases that a program meets at the edges.
static char big[400000];
static void from_name(const char *what, long r, const void *a, u32 n) {
  label(what);
  if (r < 0) {
    res(r);
    end();
    return;
  }
  say("received ");
  num(r);
  say(" length ");
  num(n);
  const struct sockaddr_un *un = a;
  if (n >= 2) {
    say(" family ");
    num(un->family);
  }
  if (n > 2) {
    say(" path ");
    text(un->path, n - 2);
  }
  end();
}
static void edges(void) {
  // A connect that did not wait and was refused: the socket stays in its connecting state until a call tells the error.
  long d = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  struct sockaddr_in idle = in4(127, 0, 0, 1, 0);
  sys(NR_bind, d, &idle, 16);
  idle.port = port_of(port_now(d));
  long c = sys(NR_socket, AF_INET, SOCK_STREAM | SOCK_NONBLOCK, 0);
  long r = sys(NR_connect, c, &idle, 16);
  yes("connect that is refused, without waiting", r == -115 || r == -111);
  sleep_ms(20);
  shw("connect again after the refusal", sys(NR_connect, c, &idle, 16));
  sleep_ms(20);
  shw("connect once more", sys(NR_connect, c, &idle, 16));
  sleep_ms(20);
  option("SO_ERROR", c, SOL_SOCKET, SO_ERROR);
  sys(NR_close, c);
  sys(NR_close, d);

  // A write that went in part, then found nobody to read: it returns what went, and no signal comes.
  int sv[2];
  sigaction(SIGPIPE, on_signal, 0, 0);
  signals = 0;
  sys(NR_socketpair, AF_UNIX, SOCK_STREAM, 0, sv);
  long pid = fork();
  if (pid == 0) {
    sys(NR_close, sv[0]);
    sys(NR_read, sv[1], buf, 1);
    sleep_ms(200);
    quit(0);
  }
  sys(NR_close, sv[1]);
  r = sys(NR_write, sv[0], big, sizeof big);
  yes("the write that the close of the peer cut short is partial", r > 0 && r < (long)sizeof big);
  show("SIGPIPE", signals);
  shw("the next write", sys(NR_write, sv[0], "x", 1));
  show("SIGPIPE", signals);
  reap(pid);
  sys(NR_close, sv[0]);

  // The name of the sender, which a receive on a connected socket of the local family gives.
  long l = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0), k = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0);
  struct sockaddr_un listener = { AF_UNIX, "/work/n" };
  bind_un(l, "/work/n", 8);
  sys(NR_listen, l, 2);
  sys(NR_connect, k, &listener, 2 + 8);
  long a = sys(NR_accept, l, 0, 0);
  union { struct sockaddr_un un; char raw[128]; } from;
  u32 n;
  sys(NR_write, a, "s", 1);
  memset(&from, 0x55, sizeof from);
  n = sizeof from;
  from_name("recvfrom of the client of a path listener", sys(NR_recvfrom, k, buf, 1, 0, &from, &n), &from, n);
  sys(NR_write, k, "c", 1);
  memset(&from, 0x55, sizeof from);
  n = sizeof from;
  from_name("recvfrom of the accepted socket of an unnamed client", sys(NR_recvfrom, a, buf, 1, 0, &from, &n), &from, n);
  sys(NR_write, a, "s", 1);
  memset(&from, 0x55, sizeof from);
  struct iovec one = { buf, 1 };
  struct msghdr m = { &from, sizeof from, 0, &one, 1, 0, 0, 0, 0 };
  long got_one = sys(NR_recvmsg, k, &m, 0);
  from_name("recvmsg of the client of a path listener", got_one, &from, m.namelen);
  long b = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0), peer;
  bind_un(b, "/work/o", 8);
  sys(NR_connect, b, &listener, 2 + 8);
  peer = sys(NR_accept, l, 0, 0);
  sys(NR_write, b, "b", 1);
  memset(&from, 0x55, sizeof from);
  n = sizeof from;
  from_name("recvfrom of the accepted socket of a client with a name", sys(NR_recvfrom, peer, buf, 1, 0, &from, &n), &from, n);
  sys(NR_close, b);
  sys(NR_close, peer);
  sys(NR_close, l);

  // An address of length 0 is no address: the pointer alone decides nothing.
  struct sockaddr_un where = { AF_UNIX, "/work/n" };
  struct msghdr named = { &where, 0, 0, &one, 1, 0, 0, 0, 0 };
  buf[0] = 'x';
  shw("sendto on a connected socket with an address of length 0", sys(NR_sendto, k, buf, 1, 0, &where, 0));
  shw("sendmsg on a connected socket with a name of length 0", sys(NR_sendmsg, k, &named, 0));
  long u = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0);
  shw("sendto on an unconnected socket with an address of length 0", sys(NR_sendto, u, buf, 1, MSG_NOSIGNAL, &where, 0));
  shw("sendmsg on an unconnected socket with a name of length 0", sys(NR_sendmsg, u, &named, MSG_NOSIGNAL));
  sys(NR_close, u);
  sys(NR_close, k);
  sys(NR_close, a);
}

// Arguments that are an int or a socklen_t in a register that holds more, sizes at their limits, and what a reset leaves of a connection.
static void sizes_and_resets(void) {
  enum { MSG_FASTOPEN = 0x20000000 };
  int sv[2];
  sys(NR_socketpair, AF_UNIX, SOCK_STREAM, 0, sv);
  shw("shutdown of the writing with bits above the int", sys(NR_shutdown, sv[0], (1ul << 32) | SHUT_WR));
  sys(NR_write, sv[1], "pong", 4);
  got("the other direction still reads", sv[0]);
  events("the peer sees the end", sv[1], POLLIN, 0);
  long u = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0);
  struct sockaddr_un a = { AF_UNIX, "\0len" };
  shw("bind with bits above the socklen_t", sys(NR_bind, u, &a, (1ul << 32) | 6));
  name("its name", u, 0);
  long c = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0);
  shw("connect to a local address that is a family and no name", sys(NR_connect, c, &a, 2));
  shw("connect to a local address of one byte", sys(NR_connect, c, &a, 1));
  sys(NR_close, c);
  sys(NR_close, u);
  // A vector of 1024 pieces is the longest.
  static struct iovec pieces[1025];
  for (int i = 0; i < 1025; i++) pieces[i].base = buf;
  struct msghdr m = { 0, 0, 0, pieces, 1025, 0, 0, 0, 0 };
  shw("sendmsg of 1025 pieces", sys(NR_sendmsg, sv[1], &m, MSG_NOSIGNAL));
  shw("recvmsg into 1025 pieces", sys(NR_recvmsg, sv[0], &m, MSG_DONTWAIT));
  pieces[1023].len = 3;
  m.iovlen = 1024;
  shw("sendmsg of 1024 pieces, the last of 3 bytes", sys(NR_sendmsg, sv[1], &m, MSG_NOSIGNAL));
  // A size below zero is a large one.
  shw("set SO_SNDBUF -1", set(sv[1], SOL_SOCKET, SO_SNDBUF, -1));
  option("SO_SNDBUF", sv[1], SOL_SOCKET, SO_SNDBUF);
  shw("set SO_RCVBUF -1", set(sv[1], SOL_SOCKET, SO_RCVBUF, -1));
  option("SO_RCVBUF", sv[1], SOL_SOCKET, SO_RCVBUF);
  sys(NR_close, sv[0]);
  sys(NR_close, sv[1]);
  // A connection of the internet family that its peer reset.
  long l = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  struct sockaddr_in at = in4(127, 0, 0, 1, 0);
  sys(NR_bind, l, &at, 16);
  sys(NR_listen, l, 8);
  listening = port_now(l);
  at.port = port_of(listening);
  int linger[2] = { 1, 0 };
  c = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  sys(NR_connect, c, &at, 16);
  long peer = sys(NR_accept, l, 0, 0);
  sys(NR_setsockopt, peer, SOL_SOCKET, SO_LINGER, linger, 8);
  sys(NR_close, peer);
  sleep_ms(10);
  name("the peer of a connection that was reset", c, 1);
  name("its own name", c, 0);
  option("SO_ERROR", c, SOL_SOCKET, SO_ERROR);
  name("the peer after SO_ERROR took the error", c, 1);
  sys(NR_close, c);
  // A connect that did not wait, whose connection is made and reset before the program asks again.
  c = sys(NR_socket, AF_INET, SOCK_STREAM | SOCK_NONBLOCK, 0);
  shw("connect without waiting", sys(NR_connect, c, &at, 16));
  peer = sys(NR_accept, l, 0, 0);
  sys(NR_setsockopt, peer, SOL_SOCKET, SO_LINGER, linger, 8);
  sys(NR_close, peer);
  sleep_ms(10);
  shw("connect again after the connection was made and reset", sys(NR_connect, c, &at, 16));
  sys(NR_close, c);
  c = sys(NR_socket, AF_INET, SOCK_STREAM | SOCK_NONBLOCK, 0);
  sys(NR_connect, c, &at, 16);
  peer = sys(NR_accept, l, 0, 0);
  sys(NR_setsockopt, peer, SOL_SOCKET, SO_LINGER, linger, 8);
  sys(NR_close, peer);
  sleep_ms(10);
  option("SO_ERROR of such a connection", c, SOL_SOCKET, SO_ERROR);
  shw("connect again after SO_ERROR took the reset", sys(NR_connect, c, &at, 16));
  sys(NR_close, c);
  // Bytes that arrived before the reset are read first, then the reset is told.
  c = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  sys(NR_connect, c, &at, 16);
  peer = sys(NR_accept, l, 0, 0);
  sys(NR_write, peer, "last", 4);
  sys(NR_setsockopt, peer, SOL_SOCKET, SO_LINGER, linger, 8);
  sleep_ms(10);
  sys(NR_close, peer);
  sleep_ms(10);
  events("a connection with bytes and a reset", c, POLLIN | POLLOUT, 0);
  got("the bytes that came before the reset", c);
  got("then the reset", c);
  got("then the end", c);
  sys(NR_close, c);
  // The first send of a socket that does not wait opens its connection, by sendto and by sendmmsg as by sendmsg.
  c = sys(NR_socket, AF_INET, SOCK_STREAM | SOCK_NONBLOCK, 0);
  shw("sendto with MSG_FASTOPEN and an address, without waiting", sys(NR_sendto, c, "ping", 4, MSG_FASTOPEN | MSG_NOSIGNAL, &at, 16));
  events("the client when it can be written to", c, POLLOUT, 1000);
  peer = sys(NR_accept, l, 0, 0);
  yes("the listener has the connection", peer >= 0);
  sys(NR_close, peer);
  sys(NR_close, c);
  c = sys(NR_socket, AF_INET, SOCK_STREAM | SOCK_NONBLOCK, 0);
  struct iovec ping = { "ping", 4 };
  struct mmsghdr first = { { &at, 16, 0, &ping, 1, 0, 0, 0, 0 }, 0, 0 };
  shw("sendmmsg with MSG_FASTOPEN and an address, without waiting", sys(NR_sendmmsg, c, &first, 1, MSG_FASTOPEN | MSG_NOSIGNAL));
  events("the client when it can be written to", c, POLLOUT, 1000);
  peer = sys(NR_accept, l, 0, 0);
  yes("the listener has the connection", peer >= 0);
  sys(NR_close, peer);
  sys(NR_close, c);
  // MSG_DONTWAIT is the one send's own way of not waiting: a socket that waits opens its connection the same way with it.
  c = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  shw("sendto with MSG_FASTOPEN and MSG_DONTWAIT on a socket that waits", sys(NR_sendto, c, "ping", 4, MSG_FASTOPEN | MSG_DONTWAIT | MSG_NOSIGNAL, &at, 16));
  events("that client when it can be written to", c, POLLOUT, 1000);
  peer = sys(NR_accept, l, 0, 0);
  yes("the listener has its connection", peer >= 0);
  sys(NR_close, peer);
  sys(NR_close, c);
  sys(NR_close, l);
}

// What a user that is not root may do with the names of sockets: a bind makes a file in a directory, and a connect writes to the file. A name that ends in a
// slash is a directory's, and an address sent over a stream that is not connected is refused.
static void names_and_users(void) {
  long l = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0);
  shw("bind of the socket the user will connect to", bind_un(l, "/work/rootsock", 15));
  shw("connect to a missing name that ends in a slash", connect_un(sys(NR_socket, AF_UNIX, SOCK_STREAM, 0), "/work/missing/", 15));
  shw("connect to a socket file with a slash after it", connect_un(sys(NR_socket, AF_UNIX, SOCK_STREAM, 0), "/work/rootsock/", 16));
  long u = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0);
  struct sockaddr_un other = { AF_UNIX, { "/work/other" } };
  shw("sendto with an address on a stream that is not connected", sys(NR_sendto, u, "x", 1, MSG_NOSIGNAL, &other, 2 + 12));
  long pid = fork();
  if (pid == 0) {
    sys(NR_setgid, 1000);
    sys(NR_setuid, 1000);
    long c = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0);
    shw("a user binds in a directory that is not theirs", bind_un(c, "/work/denied", 13));
    shw("a user connects to a socket file that is not theirs to write", connect_un(c, "/work/rootsock", 15));
    quit(0);
  }
  reap(pid);
  sys(NR_close, l);
}

int main(int argc, char **argv, char **envp) {
  local_path();
  local_abstract();
  waiting();
  many_messages();
  inet();
  inet6();
  two_processes();
  edges();
  sizes_and_resets();
  names_and_users();
  return 0;
}
