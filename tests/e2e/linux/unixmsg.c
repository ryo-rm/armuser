#include "sys.h"

enum {
  NR_bind = 200, NR_listen = 201, NR_accept = 202, NR_accept4 = 242, NR_sendmmsg = 269, NR_recvmmsg = 243,
  AF_UNIX = 1, AF_INET = 2, AF_UNSPEC = 0, SOCK_STREAM = 1, SOCK_DGRAM = 2, SOCK_RAW = 3, SOCK_SEQPACKET = 5,
  SOL_SOCKET = 1, SO_TYPE = 3, SO_SNDBUF = 7, SO_PROTOCOL = 38, SO_DOMAIN = 39, SO_PASSCRED = 16, SO_PEERCRED = 17, SO_ACCEPTCONN = 30, SO_ERROR = 4,
  SO_RCVTIMEO = 20, SO_SNDTIMEO = 21, SO_RCVTIMEO_NEW = 66, SO_SNDTIMEO_NEW = 67,
  SCM_RIGHTS = 1, SCM_CREDENTIALS = 2,
  MSG_OOB = 1, MSG_PEEK = 2, MSG_TRUNC = 0x20, MSG_DONTWAIT = 0x40, MSG_EOR = 0x80, MSG_WAITALL = 0x100, MSG_NOSIGNAL = 0x4000, MSG_MORE = 0x8000,
  SOCK_NONBLOCK = 04000, SHUT_RD = 0, SHUT_WR = 1, SHUT_RDWR = 2, FIONREAD = 0x541b, TIOCOUTQ = 0x5411,
  POLLIN = 1, POLLOUT = 4, POLLERR = 8, POLLHUP = 16, POLLRDHUP = 0x2000,
};
struct sockaddr_un { u16 family; char path[108]; };
struct pollfd { int fd; short events, revents; };
struct iovec { void *base; u64 len; };
struct msghdr { void *name; u32 namelen, pad0; struct iovec *iov; u64 iovlen; void *control; u64 controllen; u32 flags, pad1; };
struct cmsghdr { u64 len; int level, type; };
struct mmsghdr { struct msghdr h; u32 len, pad; };

static char buf[1 << 18];
static struct sockaddr_un from;
static int sigpipes;
static void on_pipe(int sig) { (void)sig; sigpipes++; }
static void on_usr1(int sig) { (void)sig; }

static long un(int type) { return sys(NR_socket, AF_UNIX, type, 0); }
// The address of a path, or of an abstract name when the text begins with @. Answers the length of the address.
static u32 address(struct sockaddr_un *a, const char *name) {
  u32 n = (u32)len(name);
  a->family = AF_UNIX;
  memset(a->path, 0, sizeof a->path);
  memcpy(a->path, name, n);
  if (name[0] == '@') {
    a->path[0] = 0;
    return 2 + n;
  }
  return 2 + n + 1;
}
static long named(int call, long s, const char *name) {
  struct sockaddr_un a;
  u32 n = address(&a, name);
  return sys(call, s, &a, n);
}
static long send(long s, const char *t, u64 n, int flags) { return sys(NR_sendto, s, t, n, flags, 0, 0); }
static long send_to(long s, const char *t, const char *name) {
  struct sockaddr_un a;
  u32 n = address(&a, name);
  return sys(NR_sendto, s, t, len(t), 0, &a, n);
}
static void show_name(const char *what, const struct sockaddr_un *a, u32 n) {
  label(what);
  num(n);
  if (n > 2) {
    say(" ");
    if (a->path[0] == 0) {
      say("@");
      text(a->path + 1, n - 3);
    } else {
      text(a->path, n - 3);
    }
  }
  end();
}
static long receive(const char *what, long s, u64 want, int flags) {
  struct iovec v = { buf, want };
  struct msghdr m = { &from, sizeof from, 0, &v, 1, 0, 0, 0, 0 };
  long r = sys(NR_recvmsg, s, &m, flags);
  say(what);
  say(": ");
  result(r);
  if (r >= 0) {
    say(" \"");
    u64 n = (u64)r < want ? (u64)r : want;
    text(buf, n < 40 ? n : 40);
    say("\" flags ");
    hex(m.flags);
    say(" name ");
    num(m.namelen);
  }
  end();
  return r;
}
static void events(const char *what, long fd) {
  struct pollfd p = { (int)fd, POLLIN | POLLOUT | POLLRDHUP, 0 };
  struct timespec none = { 0, 0 };
  sys(NR_ppoll, &p, 1, &none, 0, 8);
  show_hex(what, (u64)(u16)p.revents);
}
static u32 option(long s, int name) {
  u32 v = 0, n = 4;
  long r = sys(NR_getsockopt, s, SOL_SOCKET, name, &v, &n);
  return r < 0 ? (u32)r : v;
}
static void set_int(long s, int name, int v) { sys(NR_setsockopt, s, SOL_SOCKET, name, &v, 4); }
static long timeout(long s, int name, long sec, long usec) {
  long t[2] = { sec, usec };
  return sys(NR_setsockopt, s, SOL_SOCKET, name, t, 16);
}
static int pair(int type, int *s) { return (int)sys(NR_socketpair, AF_UNIX, type, 0, s); }
static void close_pair(int *s) {
  sys(NR_close, s[0]);
  sys(NR_close, s[1]);
}
static long fill(long s, u64 n, const char *name) {
  struct sockaddr_un a;
  u32 alen = name ? address(&a, name) : 0;
  long count = 0;
  for (;;) {
    long r = sys(NR_sendto, s, buf, n, MSG_DONTWAIT, name ? &a : 0, alen);
    if (r < 0) {
      show("the send that found no room", r);
      return count;
    }
    count++;
  }
}

static void kinds(void) {
  int s[2];
  long d = un(SOCK_DGRAM);
  show("socket datagram", d);
  show("its type", option(d, SO_TYPE));
  show("its domain", option(d, SO_DOMAIN));
  show("its protocol", option(d, SO_PROTOCOL));
  long raw = un(SOCK_RAW);
  show("socket raw", raw);
  show("its type", option(raw, SO_TYPE));
  long q = un(SOCK_SEQPACKET);
  show("socket seqpacket", q);
  show("its type", option(q, SO_TYPE));
  show("accepting", option(q, SO_ACCEPTCONN));
  show("socket of the protocol of the family", sys(NR_socket, AF_UNIX, SOCK_SEQPACKET, 1));
  show("socket of another protocol", sys(NR_socket, AF_UNIX, SOCK_DGRAM, 2));
  show("socket of another type", sys(NR_socket, AF_UNIX, 4, 0));
  show("socketpair datagram", pair(SOCK_DGRAM, s));
  u32 cred[3];
  u32 n = sizeof cred;
  show("SO_PEERCRED", sys(NR_getsockopt, s[0], SOL_SOCKET, SO_PEERCRED, cred, &n));
  yes("of this process", cred[0] == (u32)sys(NR_getpid));
  struct sockaddr_un a;
  n = sizeof a;
  show("getpeername", sys(NR_getpeername, s[0], &a, &n));
  show_name("the name of the peer", &a, n);
  close_pair(s);
  show("socketpair seqpacket", pair(SOCK_SEQPACKET, s));
  show("its type", option(s[1], SO_TYPE));
  close_pair(s);
  show("socketpair raw", pair(SOCK_RAW, s));
  show("its type", option(s[1], SO_TYPE));
  close_pair(s);
  show("socketpair with the flags", pair(SOCK_DGRAM | SOCK_NONBLOCK, s));
  show("read without waiting", sys(NR_read, s[0], buf, 8));
  close_pair(s);
  show("socketpair into a bad address", sys(NR_socketpair, AF_UNIX, SOCK_SEQPACKET, 0, 8));
  sys(NR_close, d);
  sys(NR_close, raw);
  sys(NR_close, q);
}

static void boundaries(int type) {
  int s[2];
  pair(type, s);
  show("send", send(s[0], "first", 5, 0));
  show("write", sys(NR_write, s[0], "second", 6));
  show("send of nothing", send(s[0], "", 0, 0));
  struct iovec two[2] = { { "ab", 2 }, { "cd", 2 } };
  show("writev", sys(NR_writev, s[0], two, 2));
  show("send with MSG_MORE", send(s[0], "more", 4, MSG_MORE));
  show("send with MSG_EOR", send(s[0], "end", 3, MSG_EOR));
  u32 n = 0;
  sys(NR_ioctl, s[1], FIONREAD, &n);
  show("FIONREAD", n);
  events("events with messages", s[1]);
  receive("peek of part", s[1], 3, MSG_PEEK);
  receive("peek of part with its length", s[1], 3, MSG_PEEK | MSG_TRUNC);
  receive("first", s[1], 64, MSG_WAITALL);
  receive("second cut with its length", s[1], 3, MSG_TRUNC);
  receive("the empty message", s[1], 64, 0);
  struct iovec parts_in[2] = { { buf, 1 }, { buf + 1, 8 } };
  show("readv of one message into two ranges", sys(NR_readv, s[1], parts_in, 2));
  receive("the fifth cut", s[1], 2, 0);
  show("read of the last", sys(NR_read, s[1], buf, 64));
  receive("nothing more", s[1], 64, MSG_DONTWAIT);
  events("events with nothing", s[1]);
  show("send with MSG_OOB", send(s[0], "x", 1, MSG_OOB));
  receive("receive with MSG_OOB", s[1], 1, MSG_OOB);
  send(s[0], "kept", 4, 0);
  show("read of no bytes", sys(NR_read, s[1], buf, 0));
  receive("receive into no room", s[1], 0, 0);
  receive("after it", s[1], 8, MSG_DONTWAIT);
  show("the longest", send(s[0], buf, 212960, MSG_DONTWAIT));
  show("its length", sys(NR_recvfrom, s[1], buf, 8, MSG_TRUNC, 0, 0));
  show("a longer one", send(s[0], buf, 212961, 0));
  show("sendmsg with a bad buffer", send(s[0], (char *)8, 4, 0));
  struct mmsghdr many[2];
  memset(many, 0, sizeof many);
  struct iovec parts[2] = { { "one", 3 }, { "three", 5 } };
  many[0].h.iov = &parts[0];
  many[1].h.iov = &parts[1];
  many[0].h.iovlen = many[1].h.iovlen = 1;
  show("sendmmsg", sys(NR_sendmmsg, s[0], many, 2, 0));
  struct iovec into[2] = { { buf, 16 }, { buf + 16, 16 } };
  many[0].h.iov = &into[0];
  many[1].h.iov = &into[1];
  show("recvmmsg", sys(NR_recvmmsg, s[1], many, 2, 0, 0));
  show("the first length", many[0].len);
  show("the second length", many[1].len);
  close_pair(s);
}

static void names(void) {
  long r = un(SOCK_DGRAM), s = un(SOCK_DGRAM);
  struct sockaddr_un a;
  u32 n = sizeof a;
  show("bind of a path", named(NR_bind, r, "/work/d"));
  show("a second bind", named(NR_bind, r, "/work/e"));
  show("bind of a taken path", named(NR_bind, s, "/work/d"));
  show("getsockname", sys(NR_getsockname, r, &a, &n));
  show_name("name", &a, n);
  show("listen", sys(NR_listen, r, 1));
  show("accept", sys(NR_accept, r, 0, 0));
  show("send without a destination", send(s, "x", 1, 0));
  n = sizeof a;
  show("getpeername unconnected", sys(NR_getpeername, s, &a, &n));
  show("sendto from a socket with no name", send_to(s, "anon", "/work/d"));
  receive("receive", r, 64, 0);
  show("bind of an abstract name", named(NR_bind, s, "@s"));
  show("sendto from a named socket", send_to(s, "from s", "/work/d"));
  u32 room = sizeof from;
  show("recvfrom", sys(NR_recvfrom, r, buf, 64, 0, &from, &room));
  show_name("source", &from, room);
  show("connect", named(NR_connect, s, "/work/d"));
  n = sizeof a;
  show("getpeername", sys(NR_getpeername, s, &a, &n));
  show_name("peer", &a, n);
  show("send", send(s, "connected", 9, 0));
  show("sendto elsewhere while connected", send_to(s, "x", "@nobody"));
  receive("receive", r, 64, 0);
  long other = un(SOCK_DGRAM);
  show("bind of another", named(NR_bind, other, "@o"));
  show("sendto a socket connected to another", send_to(other, "no", "@s"));
  show("connect to a socket connected to another", named(NR_connect, other, "@s"));
  show("connect to nothing", named(NR_connect, other, "/work/none"));
  show("connect to a file", named(NR_connect, other, "/work/hello.txt"));
  show("sendto an abstract name nobody has", send_to(other, "x", "@nobody"));
  long st = un(SOCK_STREAM);
  show("a stream of the same abstract name", named(NR_bind, st, "@s"));
  show("its listen", sys(NR_listen, st, 1));
  show("a stream bound to a path", named(NR_bind, un(SOCK_STREAM), "/work/st"));
  show("sendto the path of a stream", send_to(other, "x", "/work/st"));
  show("connect to the path of a stream", named(NR_connect, other, "/work/st"));
  show("a stream connect to the path of a datagram socket", named(NR_connect, un(SOCK_STREAM), "/work/d"));
  show("a seqpacket connect to it", named(NR_connect, un(SOCK_SEQPACKET), "/work/d"));
  show("a seqpacket connect to the stream name", named(NR_connect, un(SOCK_SEQPACKET), "@s"));
  send_to(r, "to s", "@s");
  struct sockaddr_un none = { AF_UNSPEC, { 0 } };
  show("disconnect", sys(NR_connect, s, &none, 2));
  n = sizeof a;
  show("getpeername after it", sys(NR_getpeername, s, &a, &n));
  n = sizeof a;
  show("getsockname after it", sys(NR_getsockname, s, &a, &n));
  show_name("name", &a, n);
  receive("what waited", s, 64, MSG_DONTWAIT);
  show("connect again", named(NR_connect, s, "/work/d"));
  sys(NR_close, r);
  events("events of a sender whose receiver closed", s);
  show("send to a closed receiver", send(s, "x", 1, 0));
  show("send after it", send(s, "x", 1, 0));
  show("sendto the stale file", send_to(s, "x", "/work/d"));
  show("connect to the stale file", named(NR_connect, s, "/work/d"));
  show("bind of the stale file", named(NR_bind, other, "/work/d"));
  long auto1 = un(SOCK_DGRAM), auto2 = un(SOCK_DGRAM);
  u16 family = AF_UNIX;
  show("bind of no name", sys(NR_bind, auto1, &family, 2));
  n = sizeof a;
  sys(NR_getsockname, auto1, &a, &n);
  show("the length of the name", n);
  yes("abstract", a.path[0] == 0);
  show("a second bind of no name", sys(NR_bind, auto1, &family, 2));
  set_int(auto2, SO_PASSCRED, 1);
  show("sendto with SO_PASSCRED and no name", sys(NR_sendto, auto2, "x", 1, 0, &a, n));
  n = sizeof a;
  sys(NR_getsockname, auto2, &a, &n);
  show("the length of its name", n);
  sys(NR_close, s);
  sys(NR_close, other);
  sys(NR_close, st);
}

static void shutdowns(int type) {
  int s[2];
  show("kind", type);
  pair(type, s);
  send(s[0], "before", 6, 0);
  show("shutdown of the writing", sys(NR_shutdown, s[0], SHUT_WR));
  show("send after it", send(s[0], "x", 1, 0));
  events("events of the peer", s[1]);
  receive("the peer reads", s[1], 64, MSG_DONTWAIT);
  receive("and again", s[1], 64, MSG_DONTWAIT);
  show("the peer sends", send(s[1], "back", 4, 0));
  receive("receive", s[0], 64, MSG_DONTWAIT);
  show("shutdown of the reading", sys(NR_shutdown, s[0], SHUT_RD));
  events("events", s[0]);
  events("events of the peer", s[1]);
  show("the peer sends to it", send(s[1], "x", 1, 0));
  receive("receive after it", s[0], 64, MSG_DONTWAIT);
  receive("receive that would wait", s[0], 64, 0);
  close_pair(s);
  pair(type, s);
  send(s[0], "unread", 6, 0);
  sys(NR_close, s[1]);
  events("events after a close with unread data", s[0]);
  show("send", send(s[0], "x", 1, 0));
  show("send again", send(s[0], "x", 1, 0));
  receive("receive", s[0], 64, MSG_DONTWAIT);
  sys(NR_close, s[0]);
  pair(type, s);
  send(s[1], "left", 4, 0);
  sys(NR_close, s[1]);
  events("events after the peer closed", s[0]);
  receive("what it left", s[0], 64, MSG_DONTWAIT);
  receive("then", s[0], 64, MSG_DONTWAIT);
  show("send", send(s[0], "x", 1, 0));
  show("SO_ERROR", option(s[0], SO_ERROR));
  sys(NR_close, s[0]);
  pair(type, s);
  send(s[0], "unread", 6, 0);
  send(s[1], "left", 4, 0);
  sys(NR_close, s[1]);
  receive("a reset and a message", s[0], 64, MSG_DONTWAIT);
  receive("then", s[0], 64, MSG_DONTWAIT);
  sys(NR_close, s[0]);
  show("signals of a broken pipe", sigpipes);
}

static void sequenced(void) {
  long l = un(SOCK_SEQPACKET), c = un(SOCK_SEQPACKET);
  struct sockaddr_un a;
  u32 n = sizeof a;
  show("listen without a name", sys(NR_listen, l, 1));
  show("send before connect", send(c, "x", 1, 0));
  show("sendto before connect", send_to(c, "x", "/work/q"));
  receive("receive before connect", c, 8, MSG_DONTWAIT);
  show("connect to nothing", named(NR_connect, c, "/work/q"));
  show("bind", named(NR_bind, l, "/work/q"));
  show("connect before listen", named(NR_connect, c, "/work/q"));
  show("listen", sys(NR_listen, l, 1));
  show("accepting", option(l, SO_ACCEPTCONN));
  events("events of the listener", l);
  show("connect", named(NR_connect, c, "/work/q"));
  show("connect again", named(NR_connect, c, "/work/q"));
  events("events of the listener", l);
  show("send before accept", send(c, "early", 5, 0));
  long s = sys(NR_accept4, l, &a, &n, SOCK_NONBLOCK);
  yes("accept", s >= 0);
  show_name("the name of the client", &a, n);
  receive("receive", s, 64, 0);
  n = sizeof a;
  show("getpeername", sys(NR_getpeername, c, &a, &n));
  show_name("peer", &a, n);
  show("sendto with a name", send_to(c, "named", "/work/none"));
  receive("receive", s, 64, 0);
  show("accept without a connection", sys(NR_accept4, un(SOCK_SEQPACKET), 0, 0, 0));
  send(s, "last", 4, 0);
  sys(NR_close, s);
  events("events after the close of the peer", c);
  receive("what it sent", c, 64, 0);
  receive("the end", c, 64, 0);
  receive("the end without waiting", c, 64, MSG_DONTWAIT);
  show("send after it", send(c, "x", 1, 0));
  show("signals of a broken pipe", sigpipes);
  long c1 = un(SOCK_SEQPACKET), c2 = un(SOCK_SEQPACKET), c3 = un(SOCK_SEQPACKET | SOCK_NONBLOCK);
  show("first connect", named(NR_connect, c1, "/work/q"));
  show("second connect", named(NR_connect, c2, "/work/q"));
  show("third connect", named(NR_connect, c3, "/work/q"));
  show("set SO_SNDTIMEO", timeout(c3, SO_SNDTIMEO, 0, 10000));
  sys(NR_fcntl, c3, F_SETFL, 0);
  show("a connect that waits for room with a timeout", named(NR_connect, c3, "/work/q"));
  send(c1, "unread", 6, 0);
  sys(NR_close, l);
  events("events after the listener closed", c1);
  receive("receive", c1, 8, MSG_DONTWAIT);
  show("send", send(c1, "x", 1, 0));
  sys(NR_close, c);
  sys(NR_close, c1);
  sys(NR_close, c2);
  sys(NR_close, c3);
}

static void queues(void) {
  int s[2];
  static const u64 sizes[] = { 0, 1, 192, 193, 704, 705, 1728, 1729, 3776, 3777, 7872, 7873, 16064, 16065, 20160, 20161, 65536, 85696, 85697, 98000, 140000 };
  for (u64 i = 0; i < sizeof sizes / sizeof sizes[0]; i++) {
    pair(SOCK_DGRAM, s);
    show("size", (long)sizes[i]);
    show("messages that go", fill(s[0], sizes[i], 0));
    close_pair(s);
  }
  pair(SOCK_SEQPACKET, s);
  show("seqpacket messages of 1 byte", fill(s[0], 1, 0));
  events("events of a sender without room", s[0]);
  u32 n = 0;
  sys(NR_ioctl, s[1], FIONREAD, &n);
  show("FIONREAD sums them", n);
  for (int i = 0; i < 70; i++) sys(NR_read, s[1], buf, 8);
  events("events after 70 receives", s[0]);
  for (int i = 0; i < 139; i++) sys(NR_read, s[1], buf, 8);
  events("events after 139 more", s[0]);
  close_pair(s);
  pair(SOCK_DGRAM, s);
  set_int(s[0], SO_SNDBUF, 4096);
  show("SO_SNDBUF", option(s[0], SO_SNDBUF));
  show("messages that go", fill(s[0], 1, 0));
  show("a message longer than the buffer", send(s[0], buf, 8192 - 31, 0));
  set_int(s[0], SO_SNDBUF, 0);
  show("the smallest SO_SNDBUF", option(s[0], SO_SNDBUF));
  close_pair(s);
  long r = un(SOCK_DGRAM), a = un(SOCK_DGRAM), b = un(SOCK_DGRAM);
  named(NR_bind, r, "@q");
  show("messages from one sender", fill(a, 1, "@q"));
  show("from another", fill(b, 1, "@q"));
  events("events of a sender to a full queue", a);
  show("connect", named(NR_connect, a, "@q"));
  events("events of a connected sender to a full queue", a);
  receive("receive", r, 8, 0);
  events("events after a receive", a);
  show("fill again", send(a, "1", 1, MSG_DONTWAIT));
  show("set SO_SNDTIMEO", timeout(a, SO_SNDTIMEO, 0, 10000));
  show("a send that waits with a timeout", send(a, "x", 1, 0));
  timeout(a, SO_SNDTIMEO, 0, 0);
  long child = fork();
  if (child == 0) {
    sleep_ms(20);
    sys(NR_read, r, buf, 8);
    quit(0);
  }
  show("a send that waits", send(a, "2", 1, 0));
  sys(NR_wait4, child, 0, 0, 0);
  sys(NR_close, r);
  sys(NR_close, a);
  sys(NR_close, b);
}

static void timeouts(int type) {
  int s[2];
  show("kind", type);
  pair(type, s);
  long t[2] = { 9, 9 };
  u32 n = sizeof t;
  show("SO_RCVTIMEO before", sys(NR_getsockopt, s[0], SOL_SOCKET, SO_RCVTIMEO, t, &n));
  show("seconds", t[0]);
  show("set", timeout(s[0], SO_RCVTIMEO, 0, 10000));
  show("receive with a timeout", sys(NR_recvfrom, s[0], buf, 8, 0, 0, 0));
  show("read with a timeout", sys(NR_read, s[0], buf, 8));
  send(s[1], "x", 1, 0);
  show("with data", sys(NR_recvfrom, s[0], buf, 8, 0, 0, 0));
  show("set the new form", timeout(s[0], SO_RCVTIMEO_NEW, 0, 20000));
  n = sizeof t;
  show("get", sys(NR_getsockopt, s[0], SOL_SOCKET, SO_RCVTIMEO_NEW, t, &n));
  yes("at least what was set", t[0] == 0 && t[1] >= 20000);
  sigaction(SIGUSR1, on_usr1, SA_RESTART, 0);
  timeout(s[0], SO_RCVTIMEO, 5, 0);
  long sender = send_signals(SIGUSR1);
  show("a signal during a receive with a timeout", sys(NR_read, s[0], buf, 8));
  stop_signals(sender);
  set_int(s[1], SO_SNDBUF, 4096);
  show("set SO_SNDTIMEO", timeout(s[1], SO_SNDTIMEO, 0, 10000));
  while (send(s[1], buf, 1024, MSG_DONTWAIT) > 0) {}
  show("a send without room", send(s[1], buf, 1024, 0));
  close_pair(s);
}

static void listener_timeout(int type) {
  long l = un(type);
  show("kind", type);
  named(NR_bind, l, type == SOCK_STREAM ? "@t1" : "@t5");
  sys(NR_listen, l, 1);
  timeout(l, SO_RCVTIMEO, 0, 10000);
  show("accept with a timeout", sys(NR_accept, l, 0, 0));
  sys(NR_close, l);
}

static u64 control_words[32];
#define control ((char *)control_words)
static void passing(int type) {
  int s[2], p[2];
  show("kind", type);
  pair(type, s);
  sys(NR_pipe2, p, 0);
  memset(control, 0, sizeof control_words);
  struct cmsghdr *h = (struct cmsghdr *)control;
  h->len = 20;
  h->level = SOL_SOCKET;
  h->type = SCM_RIGHTS;
  *(int *)(control + 16) = p[1];
  struct iovec v = { "f", 1 };
  struct msghdr m = { 0, 0, 0, &v, 1, control, 24, 0, 0 };
  show("send a descriptor", sys(NR_sendmsg, s[0], &m, 0));
  send(s[0], "g", 1, 0);
  sys(NR_close, p[1]);
  set_int(s[1], SO_PASSCRED, 1);
  memset(control, 0, sizeof control_words);
  struct iovec into = { buf, 8 };
  struct msghdr g = { 0, 0, 0, &into, 1, control, sizeof control_words, 0, 0 };
  show("receive", sys(NR_recvmsg, s[1], &g, 0));
  show("control", (long)g.controllen);
  show("first type", h->type);
  yes("credentials of nobody or of this process", *(int *)(control + 16) == 0 || *(int *)(control + 16) == sys(NR_getpid));
  struct cmsghdr *second = (struct cmsghdr *)(control + 32);
  show("second type", second->type);
  int passed = *(int *)(control + 48);
  show("write through the passed descriptor", sys(NR_write, passed, "through", 7));
  show("read", sys(NR_read, p[0], buf, 16));
  sys(NR_pipe2, p, 0);
  *(int *)(control + 16) = p[1];
  h->len = 20;
  h->level = SOL_SOCKET;
  h->type = SCM_RIGHTS;
  m.controllen = 24;
  show("send another", sys(NR_sendmsg, s[0], &m, 0));
  sys(NR_close, p[1]);
  close_pair(s);
  show("the pipe ends", sys(NR_read, p[0], buf, 8));
}

// Ranges that hold no byte, a peer that closed, a name taken after a connect, and lengths that are not ones.
static void empty_vectors(int type) {
  int s[2];
  show("kind", type);
  pair(type, s);
  struct iovec none = { buf, 0 };
  show("write of nothing", sys(NR_write, s[0], buf, 0));
  show("writev of an empty range", sys(NR_writev, s[0], &none, 1));
  show("writev of no range", sys(NR_writev, s[0], &none, 0));
  receive("receive", s[1], 8, MSG_DONTWAIT);
  receive("receive again", s[1], 8, MSG_DONTWAIT);
  sys(NR_close, s[1]);
  show("writev of nothing to a closed peer", sys(NR_writev, s[0], &none, 1));
  sys(NR_close, s[0]);
}

static void dead_peers(void) {
  int s[2];
  pair(SOCK_DGRAM, s);
  named(NR_bind, s[1], "@dead");
  sys(NR_close, s[0]);
  long third = un(SOCK_DGRAM);
  show("sendto a socket whose peer closed", send_to(third, "x", "@dead"));
  show("connect to it", named(NR_connect, third, "@dead"));
  sys(NR_close, third);
  sys(NR_close, s[1]);
  pair(SOCK_DGRAM, s);
  send(s[1], "stale", 5, 0);
  sys(NR_close, s[1]);
  show("send to the closed peer", send(s[0], "x", 1, 0));
  receive("what the closed peer sent", s[0], 8, MSG_DONTWAIT);
  sys(NR_close, s[0]);
  pair(SOCK_DGRAM, s);
  long c = un(SOCK_DGRAM);
  named(NR_bind, c, "@elsewhere");
  show("connect away from the pair", named(NR_connect, s[0], "@elsewhere"));
  show("bind of the former peer", named(NR_bind, s[1], "@former"));
  struct sockaddr_un a;
  u32 n = sizeof a;
  sys(NR_getpeername, s[0], &a, &n);
  show_name("peer", &a, n);
  sys(NR_close, c);
  close_pair(s);
}

static void lengths(int type) {
  int s[2];
  show("kind", type);
  pair(type, s);
  struct iovec two[2] = { { buf, ~0ull }, { buf, 2 } };
  struct msghdr m = { 0, 0, 0, two, 2, 0, 0, 0, 0 };
  show("sendmsg with a negative range", sys(NR_sendmsg, s[0], &m, MSG_DONTWAIT));
  show("recvmsg with a negative range", sys(NR_recvmsg, s[1], &m, MSG_DONTWAIT));
  m.iovlen = 1;
  show("sendmsg with one negative range", sys(NR_sendmsg, s[0], &m, MSG_DONTWAIT));
  show("recvmsg with one negative range", sys(NR_recvmsg, s[1], &m, MSG_DONTWAIT));
  struct sockaddr_un a;
  u32 n = address(&a, "@nobody");
  show("sendto with an address too long", sys(NR_sendto, s[0], "x", 1, 0, &a, 200));
  show("sendto with a bad address", sys(NR_sendto, s[0], "x", 1, 0, 8, n));
  show("sendto with a short address", sys(NR_sendto, s[0], "x", 1, 0, &a, 1));
  struct iovec v = { "y", 1 };
  struct msghdr named_message = { &a, 200, 0, &v, 1, 0, 0, 0, 0 };
  show("sendmsg with a name too long", sys(NR_sendmsg, s[0], &named_message, 0));
  named_message.name = (void *)8;
  show("sendmsg with a bad name", sys(NR_sendmsg, s[0], &named_message, 0));
  named_message.name = &a;
  named_message.namelen = ~0u;
  show("sendmsg with a negative name length", sys(NR_sendmsg, s[0], &named_message, 0));
  close_pair(s);
}

static void credential_names(int type) {
  int s[2];
  show("kind", type);
  pair(type, s);
  set_int(s[0], SO_PASSCRED, 1);
  send(s[0], "x", 1, 0);
  struct sockaddr_un a;
  u32 n = sizeof a;
  sys(NR_getsockname, s[0], &a, &n);
  show("the length of the sender's name", n);
  close_pair(s);
}

int main(int argc, char **argv, char **envp) {
  (void)argc; (void)argv; (void)envp;
  sigaction(SIGPIPE, on_pipe, 0, 0);
  kinds();
  boundaries(SOCK_DGRAM);
  boundaries(SOCK_SEQPACKET);
  names();
  shutdowns(SOCK_DGRAM);
  shutdowns(SOCK_SEQPACKET);
  sequenced();
  queues();
  timeouts(SOCK_STREAM);
  timeouts(SOCK_DGRAM);
  timeouts(SOCK_SEQPACKET);
  listener_timeout(SOCK_STREAM);
  listener_timeout(SOCK_SEQPACKET);
  passing(SOCK_DGRAM);
  passing(SOCK_SEQPACKET);
  empty_vectors(SOCK_DGRAM);
  empty_vectors(SOCK_SEQPACKET);
  dead_peers();
  lengths(SOCK_DGRAM);
  lengths(SOCK_SEQPACKET);
  credential_names(SOCK_DGRAM);
  credential_names(SOCK_SEQPACKET);
  return 0;
}
