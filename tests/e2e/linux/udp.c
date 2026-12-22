// What a program sees of datagrams between the sockets of one machine, as the kernel answers them: names, delivery to the address a socket is bound
// to, the source of a datagram, a call that does not wait, a datagram that is peeked, cut or longer than the buffer, a full receive queue, readiness,
// the error a connected socket gets for a port nobody holds, and a receiver in another process that waits for the send of its peer.
#include "sys.h"

enum {
  NR_bind = 200,
  AF_INET = 2, AF_INET6 = 10, SOCK_DGRAM = 2, SOCK_NONBLOCK = 04000,
  SOL_SOCKET = 1, SO_REUSEADDR = 2, SO_ERROR = 4, SO_RCVBUF = 8,
  MSG_PEEK = 2, MSG_TRUNC = 0x20, MSG_DONTWAIT = 0x40,
  POLLIN = 1, POLLOUT = 4, POLLERR = 8,
  FIONREAD = 0x541b,
};
struct sockaddr_in { u16 family; u16 port; u8 addr[4]; u8 zero[8]; };
struct sockaddr_in6 { u16 family; u16 port; u32 flow; u8 addr[16]; u32 scope; };
struct pollfd { int fd; short events, revents; };
struct iovec { void *base; u64 len; };
struct msghdr { void *name; u32 name_len; struct iovec *iov; u64 iov_len; void *control; u64 control_len; int flags; };

static char buf[70000];

static void res(long r) {
  static const char *const names[] = { [90] = "EMSGSIZE", [98] = "EADDRINUSE", [99] = "EADDRNOTAVAIL" };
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
static struct sockaddr_in at(u8 last, u16 port) {
  // The address 127.0.0.last, or the wildcard address for 0.
  struct sockaddr_in a = { AF_INET, net16(port), { 127, 0, 0, last }, { 0 } };
  if (!last) a.addr[0] = 0;
  return a;
}
static long udp(void) { return sys(NR_socket, AF_INET, SOCK_DGRAM, 0); }
static long bind_to(long s, u8 last, u16 port) {
  struct sockaddr_in a = at(last, port);
  return sys(NR_bind, s, &a, sizeof a);
}
static long send_to(long s, const char *bytes, u64 n, u8 last, u16 port) {
  struct sockaddr_in a = at(last, port);
  return sys(NR_sendto, s, bytes, n, 0, &a, sizeof a);
}
// A receive that does not wait, and the source it saw.
static long take(const char *what, long s, u64 room, int flags) {
  struct sockaddr_in from = { 0 };
  u32 n = sizeof from;
  long r = sys(NR_recvfrom, s, buf, room, flags | MSG_DONTWAIT, &from, &n);
  label(what);
  if (r < 0) res(r); else if (flags & MSG_TRUNC) num(r); else text(buf, (u64)r);
  if (r >= 0) {
    say(" from ");
    num(from.addr[0]); say("."); num(from.addr[3]);
    say(from.port >= net16(32768) || from.port == 0 ? " ephemeral" : " fixed");
  }
  end();
  return r;
}
static long count(long s) {
  long n = 0;
  while (sys(NR_recvfrom, s, buf, sizeof buf, MSG_DONTWAIT, 0, 0) >= 0) n++;
  return n;
}
static void events(const char *what, long s, short asked) {
  struct pollfd p = { (int)s, asked, 0 };
  struct timespec zero = { 0, 0 };
  long r = sys(NR_ppoll, &p, 1, &zero, 0, 8);
  label(what);
  res(r);
  say(" events ");
  hex((u64)(u16)p.revents);
  end();
}
static void name_of(const char *what, long s, int peer) {
  struct sockaddr_in a = { 0 };
  u32 n = sizeof a;
  long r = sys(peer ? NR_getpeername : NR_getsockname, s, &a, &n);
  label(what);
  if (r < 0) { res(r); } else { num(a.addr[0]); say("."); num(a.addr[3]); say(a.port >= net16(32768) ? " ephemeral" : a.port ? " fixed" : " none"); }
  end();
}

int main(int argc, char **argv, char **envp) {
  (void)argc, (void)argv, (void)envp;
  long r = udp(), s = udp();
  shw("bind receiver", bind_to(r, 1, 9101));
  name_of("receiver name", r, 0);
  shw("peer of a socket that is not connected", sys(NR_getpeername, r, buf, &(u32){ 16 }));
  take("receive from nothing", r, 64, 0);
  shw("send", send_to(s, "ping", 4, 1, 9101));
  name_of("sender name", s, 0);
  take("receive", r, 64, 0);
  shw("send an empty datagram", send_to(s, "", 0, 1, 9101));
  take("receive an empty datagram", r, 64, 0);

  // Only the socket bound to the address takes the datagram; one bound to the wildcard address takes any address of the machine.
  long any = udp();
  shw("bind to the wildcard", bind_to(any, 0, 9102));
  name_of("wildcard name", any, 0);
  shw("send to 127.0.0.2", send_to(s, "two", 3, 2, 9102));
  take("wildcard receives", any, 64, 0);
  shw("send to 127.0.0.2 where a socket is bound to 127.0.0.1", send_to(s, "lost", 4, 2, 9101));
  take("nothing for the other address", r, 64, 0);
  long other = udp();
  shw("bind to 127.0.0.2 the port of 127.0.0.1", bind_to(other, 2, 9101));
  shw("send to 127.0.0.2", send_to(s, "mine", 4, 2, 9101));
  take("the socket of 127.0.0.2 receives", other, 64, 0);
  take("the socket of 127.0.0.1 does not", r, 64, 0);
  long twin = udp();
  shw("bind to a taken address", bind_to(twin, 1, 9101));
  long chosen = udp();
  shw("bind to port 0", bind_to(chosen, 1, 0));
  name_of("chosen name", chosen, 0);
  shw("bind again", bind_to(chosen, 1, 9103));
  long reuse1 = udp(), reuse2 = udp(), one = 1;
  sys(NR_setsockopt, reuse1, SOL_SOCKET, SO_REUSEADDR, &one, 4);
  sys(NR_setsockopt, reuse2, SOL_SOCKET, SO_REUSEADDR, &one, 4);
  shw("bind with SO_REUSEADDR", bind_to(reuse1, 1, 9104));
  shw("bind the same with SO_REUSEADDR", bind_to(reuse2, 1, 9104));
  shw("send to the shared address", send_to(s, "x", 1, 1, 9104));
  take("the first socket", reuse1, 64, 0);
  take("the last socket", reuse2, 64, 0);

  // Sizes: peek, a buffer that is too small, and the whole length.
  send_to(s, "hello world", 11, 1, 9101);
  events("readable", r, POLLIN | POLLOUT);
  { u32 n = 0; long k = sys(NR_ioctl, r, FIONREAD, &n); label("bytes waiting"); res(k); say(" "); num(n); end(); }
  take("peek", r, 5, MSG_PEEK);
  take("peek the length", r, 0, MSG_PEEK | MSG_TRUNC);
  take("receive into a short buffer", r, 5, 0);
  take("then nothing", r, 64, 0);
  send_to(s, "hello world", 11, 1, 9101);
  take("the whole length", r, 5, MSG_TRUNC);
  { struct msghdr m = { 0 }; struct iovec v = { buf, 4 }; m.iov = &v; m.iov_len = 1;
    send_to(s, "abcdefgh", 8, 1, 9101);
    long k = sys(NR_recvmsg, r, &m, MSG_DONTWAIT); label("recvmsg"); res(k); say(" flags "); hex((u64)m.flags); end(); }
  shw("the longest datagram", send_to(s, buf, 65507, 1, 9101));
  shw("one byte more", send_to(s, buf, 65508, 1, 9101));
  take("receive it whole", r, 65535, MSG_TRUNC);

  // A queue that is full drops what comes, and the send does not fail.
  long sent = 0, small = 0;
  for (int i = 0; i < 400; i++) if (send_to(s, buf, 1, 1, 9101) == 1) sent++;
  small = count(r);
  // The size a kernel charges for a datagram of one byte differs between builds of it (from 896 to 960 bytes): the count of those is only bounded.
  label("one byte, sent"); num(sent); end();
  yes("one byte, some are dropped", small < sent);
  yes("one byte, more than two hundred are kept", small > 200);
  for (int i = 0; i < 200; i++) send_to(s, buf, 1000, 1, 9101);
  label("1000 bytes, queued"); num(count(r)); end();
  for (int i = 0; i < 20; i++) send_to(s, buf, 60000, 1, 9101);
  label("60000 bytes, queued"); num(count(r)); end();
  { int size = 4096; sys(NR_setsockopt, r, SOL_SOCKET, SO_RCVBUF, &size, 4);
    for (int i = 0; i < 40; i++) send_to(s, buf, 1, 1, 9101);
    long few = count(r); yes("one byte with a buffer of 4096, fewer are kept", few >= 5 && few <= 12); }

  // A connected socket takes only what its destination sends.
  long c = udp();
  struct sockaddr_in to = at(1, 9101);
  shw("connect", sys(NR_connect, c, &to, sizeof to));
  name_of("connected name", c, 0);
  name_of("peer", c, 1);
  shw("write", sys(NR_write, c, "to you", 6));
  take("the receiver gets it", r, 64, 0);
  long stranger = udp();
  struct sockaddr_in cn = { 0 };
  u32 cl = sizeof cn;
  sys(NR_getsockname, c, &cn, &cl);
  sys(NR_sendto, stranger, "who", 3, 0, &cn, sizeof cn);
  take("a stranger is dropped", c, 64, 0);

  // A port nobody holds: the first send goes, and the error comes with the next call.
  long dead = udp();
  struct sockaddr_in nobody = at(1, 9199);
  shw("connect to a port nobody holds", sys(NR_connect, dead, &nobody, sizeof nobody));
  shw("first send", sys(NR_write, dead, "x", 1));
  events("the error is pending", dead, POLLIN | POLLOUT);
  shw("second send", sys(NR_write, dead, "x", 1));
  shw("third send", sys(NR_write, dead, "x", 1));
  take("the receive finds the error", dead, 64, 0);
  take("then nothing", dead, 64, 0);
  shw("a send to a port nobody holds without a connect", send_to(s, "x", 1, 1, 9199));
  shw("again", send_to(s, "x", 1, 1, 9199));
  take("and no error", s, 64, 0);
  { int e = -1; u32 n = 4; long k = sys(NR_getsockopt, dead, SOL_SOCKET, SO_ERROR, &e, &n); label("SO_ERROR"); res(k); say(" "); num(e); end(); }
  { struct sockaddr_in none = { 0 }; shw("disconnect", sys(NR_connect, dead, &none, sizeof none)); }
  name_of("name after the disconnect", dead, 0);

  // A receiver that waits for a send of another process, and a wait that ends with the first datagram.
  long w = udp();
  bind_to(w, 1, 9105);
  long child = fork();
  if (child == 0) {
    long t = udp();
    send_to(t, "from the child", 14, 1, 9105);
    quit(0);
  }
  { struct sockaddr_in from = { 0 }; u32 n = sizeof from;
    long k = sys(NR_recvfrom, w, buf, 64, 0, &from, &n);
    label("a receive that waits"); if (k < 0) res(k); else text(buf, (u64)k); end(); }
  sys(NR_wait4, child, 0, 0, 0);
  { struct pollfd p = { (int)w, POLLIN, 0 };
    long pid = fork();
    if (pid == 0) { long t = udp(); send_to(t, "again", 5, 1, 9105); quit(0); }
    struct timespec limit = { 5, 0 };
    long k = sys(NR_ppoll, &p, 1, &limit, 0, 8);
    label("a poll that waits"); res(k); say(" events "); hex((u64)(u16)p.revents); end();
    sys(NR_wait4, pid, 0, 0, 0); }
  take("the datagram", w, 64, 0);

  // The wildcard of the other family takes the datagrams of the first, and a socket of that family has the name of its own.
  long v6 = sys(NR_socket, AF_INET6, SOCK_DGRAM, 0);
  struct sockaddr_in6 b6 = { AF_INET6, net16(9106), 0, { 0 }, 0 };
  shw("bind a socket of AF_INET6", sys(NR_bind, v6, &b6, sizeof b6));
  shw("send to it from AF_INET", send_to(s, "v4", 2, 1, 9106));
  { struct sockaddr_in6 f = { 0 }; u32 n = sizeof f;
    long k = sys(NR_recvfrom, v6, buf, 64, MSG_DONTWAIT, &f, &n);
    label("AF_INET6 receives"); if (k < 0) res(k); else text(buf, (u64)k);
    say(f.addr[10] == 0xff && f.addr[11] == 0xff && f.addr[12] == 127 && f.addr[15] == 1 ? " from a mapped address" : " from elsewhere"); end(); }
  long w4 = udp();
  shw("AF_INET on the port of the AF_INET6 wildcard", bind_to(w4, 1, 9106));
  return 0;
}
