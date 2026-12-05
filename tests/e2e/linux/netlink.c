// The routing netlink socket (NETLINK_ROUTE) as the kernel answers it: the dumps of RTM_GETLINK and RTM_GETADDR that getifaddrs of the C libraries and of Ruby
// (Socket.getifaddrs, which Puma calls at start) and the address sorting of getaddrinfo send. The only interface a guest of the layer has is the loopback
// interface, with 127.0.0.1 and ::1. Every field of the answer is printed (the nested attributes too, by the path of their types), apart from the counters
// and the time stamps, which vary between runs and of which the length (and the number of counters) is printed. This program holds the cases of
// crates/linux/src/calls/netlink_state.rs. A request the layer does not answer (another message type, another netlink protocol) stops it by name, and is
// not here.
#include "sys.h"

enum {
  NR_bind = 200, NR_listen = 201, NR_accept = 202,
  AF_NETLINK = 16, AF_UNIX = 1, SOCK_STREAM = 1, SOCK_DGRAM = 2, SOCK_RAW = 3, SOCK_NONBLOCK = 04000, SOCK_CLOEXEC = 02000000,
  SOL_SOCKET = 1, SO_TYPE = 3, SO_SNDBUF = 7, SO_RCVBUF = 8, SO_PROTOCOL = 38, SO_DOMAIN = 39, SOL_NETLINK = 270,
  MSG_DONTWAIT = 0x40, MSG_TRUNC = 0x20,
  NLM_F_REQUEST = 1, NLM_F_MULTI = 2, NLM_F_ACK = 4, NLM_F_DUMP = 0x300,
  NLMSG_ERROR = 2, NLMSG_DONE = 3, RTM_NEWLINK = 16, RTM_GETLINK = 18, RTM_NEWADDR = 20, RTM_GETADDR = 22,
  POLLIN = 1, POLLOUT = 4,
};
struct nlmsghdr { u32 len; u16 type, flags; u32 seq, pid; };
struct sockaddr_nl { u16 family, pad; u32 pid, groups; };
struct request { struct nlmsghdr h; u8 family, pad[3]; };
struct pollfd { int fd; short events, revents; };
struct iovec { void *base; u64 len; };
struct msghdr { void *name; u32 namelen, pad0; struct iovec *iov; u64 iovlen; void *control; u64 controllen; int flags, pad1; };

static u8 buf[65536];
static u32 own_pid, socket_port;

static void res(long r) {
  static const char *const names[] = { [16] = "EBUSY", [91] = "EPROTOTYPE", [92] = "ENOPROTOOPT", [94] = "ESOCKTNOSUPPORT", [98] = "EADDRINUSE", [111] = "ECONNREFUSED" };
  u64 e = -(u64)r;
  if (r < 0 && e < sizeof names / sizeof names[0] && names[e]) say(names[e]); else result(r);
}
static long shw(const char *what, long r) {
  label(what);
  res(r);
  end();
  return r;
}
static void hexbytes(const u8 *p, u64 n) {
  for (u64 i = 0; i < n; i++) {
    bytes(&"0123456789abcdef"[p[i] >> 4], 1);
    bytes(&"0123456789abcdef"[p[i] & 15], 1);
  }
}
static u32 rd32(const u8 *p) { return (u32)p[0] | (u32)p[1] << 8 | (u32)p[2] << 16 | (u32)p[3] << 24; }
static u16 rd16(const u8 *p) { return (u16)(p[0] | p[1] << 8); }

static long request(long fd, int type, int flags, int family, u32 seq) {
  struct request r = { { sizeof r, (u16)type, (u16)flags, seq, 0 }, (u8)family, { 0 } };
  struct sockaddr_nl to = { AF_NETLINK, 0, 0, 0 };
  return sys(NR_sendto, fd, &r, sizeof r, 0, &to, sizeof to);
}

// The attributes in [p, p + n), each as one line; path names the attributes that contain them. A nested attribute is followed by its own.
// volatile: the types whose payload is counters or time stamps: the length and the count in front of the counters are printed.
static void attributes(const char *path, const u8 *p, u64 n, int level, int family_of_message);
static int nested(int level, int type) {
  if (level == 0) return type == 26 || type == 43 || type == (0x8000 | 62) || type == (0x8000 | 65);   // IFLA_AF_SPEC, IFLA_XDP, and two empty nests
  if (level == 1) return type == 2 || type == 10;   // the families of IFLA_AF_SPEC
  return 0;
}
static void attribute_line(const char *path, int level, int type, int len, const u8 *v, int is_nest) {
  label("attribute");
  say(path);
  num(type);
  say(" length ");
  num(len);
  say(" value ");
  // IFLA_STATS, IFLA_STATS64; inside the family 10: IFLA_INET6_STATS, IFLA_INET6_ICMP6STATS (which begin with the number of their counters)
  if (is_nest) {
    say("nested");
  } else if (level == 0 && (type == 7 || type == 23)) {
    say("counters");
  } else if (level == 2 && type == 3 && len >= 8) {
    say("counters of "), num(rd32(v));
  } else if (level == 2 && type == 6 && len >= 8) {
    say("counters of "), num(rd32(v));
  } else if (level == 2 && type == 5 && len == 16) {   // IFLA_INET6_CACHEINFO: the longest reassembly, and the retransmit timer; the stamp and the reachable time vary
    hexbytes(v, 4), say(" "), hexbytes(v + 12, 4);
  } else {
    hexbytes(v, (u64)len);
  }
  end();
}
static void attributes(const char *path, const u8 *p, u64 n, int level, int family) {
  char sub[64];
  u64 at = 0;
  while (at + 4 <= n) {
    int len = rd16(p + at), type = rd16(p + at + 2);
    if (len < 4 || at + (u64)len > n) {
      label("a bad attribute");
      num(len);
      end();
      return;
    }
    const u8 *v = p + at + 4;
    int used = len - 4;
    if (level == 0 && family == RTM_NEWADDR) {
      // the cache information of an address: the preferred and valid lifetimes; the creation and update stamps vary
      if (type == 6 && used == 16) {
        label("attribute"), say(path), num(type), say(" length "), num(used), say(" value "), hexbytes(v, 8), end();
      } else {
        attribute_line(path, 9, type, used, v, 0);
      }
    } else if (nested(level, type) || (level == 1 && type != 0)) {
      attribute_line(path, level, type, used, v, 1);
      u64 k = 0;
      for (const char *s = path; *s && k < sizeof sub - 8; s++) sub[k++] = *s;
      char tbuf[16];
      int tn = 0, t = type;
      do { tbuf[tn++] = (char)('0' + t % 10); t /= 10; } while (t);
      while (tn) sub[k++] = tbuf[--tn];
      sub[k++] = '/';
      sub[k] = 0;
      attributes(sub, v, (u64)used, level + 1, family);
    } else {
      attribute_line(path, level, type, used, v, 0);
    }
    at += (u64)((len + 3) & ~3);
  }
}

// One message at m, of at most room bytes; returns its length (aligned), or 0 when it does not fit.
static u64 message(const u8 *m, u64 room) {
  if (room < 16) return 0;
  const struct nlmsghdr *h = (const struct nlmsghdr *)m;
  if (h->len < 16 || h->len > room) {
    label("a bad message");
    num(h->len);
    end();
    return 0;
  }
  label("message");
  say("type ");
  num(h->type);
  say(" flags ");
  hex(h->flags);
  say(" seq ");
  num(h->seq);
  say(h->pid == socket_port ? " to the socket" : " to another port");
  end();
  if (h->type == RTM_NEWLINK && h->len >= 32) {
    label("link");
    say("family ");
    num(m[16]);
    say(" type ");
    num(rd16(m + 18));
    say(" index ");
    num(rd32(m + 20));
    say(" flags ");
    hex(rd32(m + 24));
    say(" change ");
    hex(rd32(m + 28));
    end();
    attributes("", m + 32, h->len - 32, 0, RTM_NEWLINK);
  } else if (h->type == RTM_NEWADDR && h->len >= 24) {
    label("address");
    say("family ");
    num(m[16]);
    say(" prefix ");
    num(m[17]);
    say(" flags ");
    hex(m[18]);
    say(" scope ");
    num(m[19]);
    say(" index ");
    num(rd32(m + 20));
    end();
    attributes("", m + 24, h->len - 24, 0, RTM_NEWADDR);
  } else if (h->type == NLMSG_DONE && h->len >= 20) {
    label("done");
    say("status ");
    num((int)rd32(m + 16));
    end();
  } else if (h->type == NLMSG_ERROR && h->len >= 20) {
    label("error");
    res((int)rd32(m + 16));
    say(" of a message of type ");
    num(rd16(m + 20 + 4));
    end();
  }
  return (u64)((h->len + 3) & ~3);
}
// Receives one datagram of the socket without waiting and prints the messages in it.
static void receive(const char *what, long fd, u64 size, int flags) {
  struct sockaddr_nl me = { 0, 0, 0, 0 };
  u32 me_len = sizeof me;
  sys(NR_getsockname, fd, &me, &me_len);
  socket_port = me.pid;
  struct sockaddr_nl from;
  memset(&from, 0x55, sizeof from);
  u32 fl = sizeof from;
  long n = sys(NR_recvfrom, fd, buf, size, flags | MSG_DONTWAIT, &from, &fl);
  label(what);
  res(n);
  if (n < 0) {
    end();
    return;
  }
  say(" bytes from length ");
  num(fl);
  say(" family ");
  num(from.family);
  say(" port ");
  num(from.pid);
  say(" groups ");
  num(from.groups);
  end();
  u64 at = 0;
  while (at < (u64)n) {
    u64 k = message(buf + at, (u64)n - at);
    if (!k) break;
    at += k;
  }
}
static void events(const char *what, long fd) {
  struct pollfd p = { (int)fd, POLLIN | POLLOUT, 0 };
  struct timespec t = { 0, 0 };
  long r = sys(NR_ppoll, &p, 1, &t, 0, 0);
  label(what);
  res(r);
  say(" events ");
  hex((u64)p.revents);
  end();
}
static void name(const char *what, long fd, int peer) {
  struct sockaddr_nl a;
  memset(&a, 0x55, sizeof a);
  u32 n = sizeof a;
  long r = sys(peer ? NR_getpeername : NR_getsockname, fd, &a, &n);
  label(what);
  res(r);
  if (r >= 0) {
    say(" length ");
    num(n);
    say(" family ");
    num(a.family);
    say(" port ");
    if (a.pid == 0) say("0"); else if (a.pid == own_pid) say("the process"); else if (a.pid == 4242) say("4242"); else say("one the kernel chose");
    say(" groups ");
    num(a.groups);
  }
  end();
}
static void option(const char *what, long fd, int level, int opt) {
  int v = -1;
  u32 n = sizeof v;
  long r = sys(NR_getsockopt, fd, level, opt, &v, &n);
  label(what);
  res(r);
  if (r >= 0) say(" value "), num(v);
  end();
}

static void sockets(void) {
  long r = sys(NR_socket, AF_NETLINK, SOCK_RAW, 0);
  yes("a raw netlink socket", r >= 0);
  option("SO_TYPE", r, SOL_SOCKET, SO_TYPE);
  option("SO_DOMAIN", r, SOL_SOCKET, SO_DOMAIN);
  option("SO_PROTOCOL", r, SOL_SOCKET, SO_PROTOCOL);
  option("SO_SNDBUF", r, SOL_SOCKET, SO_SNDBUF);
  option("SO_RCVBUF", r, SOL_SOCKET, SO_RCVBUF);
  option("an option of the level IPPROTO_TCP", r, 6, 1);
  shw("setting it", sys(NR_setsockopt, r, 6, 1, buf, 4));
  name("the name", r, 0);
  name("the peer", r, 1);
  events("a new socket", r);
  shw("listen", sys(NR_listen, r, 1));
  shw("accept", sys(NR_accept, r, 0, 0));
  shw("shutdown", sys(NR_shutdown, r, 2));
  sys(NR_close, r);
  long d = sys(NR_socket, AF_NETLINK, SOCK_DGRAM | SOCK_NONBLOCK | SOCK_CLOEXEC, 0);
  yes("a datagram netlink socket", d >= 0);
  option("SO_TYPE of it", d, SOL_SOCKET, SO_TYPE);
  sys(NR_close, d);
  shw("a stream netlink socket", sys(NR_socket, AF_NETLINK, SOCK_STREAM, 0));
  shw("a netlink socket of the protocol 32", sys(NR_socket, AF_NETLINK, SOCK_RAW, 32));
  shw("a netlink socket of the protocol -1", sys(NR_socket, AF_NETLINK, SOCK_RAW, -1));
}

static void binding(void) {
  long a = sys(NR_socket, AF_NETLINK, SOCK_RAW, 0), b = sys(NR_socket, AF_NETLINK, SOCK_RAW, 0);
  struct sockaddr_nl any = { AF_NETLINK, 0, 0, 0 };
  shw("bind with a length of 8", sys(NR_bind, a, &any, 8));
  any.family = AF_UNIX;
  shw("bind with another family", sys(NR_bind, a, &any, sizeof any));
  any.family = AF_NETLINK;
  shw("bind to the port 0", sys(NR_bind, a, &any, sizeof any));
  name("the name after it", a, 0);
  shw("bind to the port 0 again", sys(NR_bind, a, &any, sizeof any));
  struct sockaddr_nl other = { AF_NETLINK, 0, 4242, 0 };
  shw("bind to another port when bound", sys(NR_bind, a, &other, sizeof other));
  shw("bind of a second socket to the port 0", sys(NR_bind, b, &any, sizeof any));
  name("the name of the second", b, 0);
  struct sockaddr_nl mine = { AF_NETLINK, 0, own_pid, 0 };
  long c = sys(NR_socket, AF_NETLINK, SOCK_RAW, 0);
  shw("bind to the port of the first", sys(NR_bind, c, &mine, sizeof mine));
  mine.pid = 4242;
  shw("bind to a free port", sys(NR_bind, c, &mine, sizeof mine));
  name("the name of the third", c, 0);
  struct sockaddr_nl groups = { AF_NETLINK, 0, 0, 1 | 4 };
  long g = sys(NR_socket, AF_NETLINK, SOCK_RAW, 0);
  shw("bind to groups", sys(NR_bind, g, &groups, sizeof groups));
  name("the name of the fourth", g, 0);
  shw("receive of one that nothing came to", sys(NR_recvfrom, g, buf, 8, MSG_DONTWAIT, 0, 0));
  long u = sys(NR_socket, AF_NETLINK, SOCK_RAW, 0);
  struct request ask = { { 20, RTM_GETLINK, NLM_F_REQUEST | NLM_F_DUMP, 1, 0 }, 0, { 0 } };
  struct sockaddr_nl nobody = { AF_NETLINK, 0, 9999, 0 };
  shw("a request to a port nobody has", sys(NR_sendto, u, &ask, 20, 0, &nobody, sizeof nobody));
  name("the name after it", u, 0);
  shw("a send with a short address", sys(NR_sendto, u, buf, 20, 0, &any, 8));
  struct sockaddr_nl connect = { AF_NETLINK, 0, 0, 0 };
  shw("connect to the kernel", sys(NR_connect, u, &connect, sizeof connect));
  name("the peer after it", u, 1);
  ask.h.seq = 5;
  shw("send without an address", sys(NR_sendto, u, &ask, 20, 0, 0, 0));
  receive("the answer", u, 4096, 0);
  receive("the end", u, 4096, 0);
  sys(NR_close, a), sys(NR_close, b), sys(NR_close, c), sys(NR_close, g), sys(NR_close, u);
}

static void dump(const char *what, long fd, int type, int family) {
  shw(what, request(fd, type, NLM_F_REQUEST | NLM_F_DUMP, family, 77));
  events("after the request", fd);
  receive("receive", fd, sizeof buf, 0);
  events("after it", fd);
  receive("receive again", fd, sizeof buf, 0);
  events("after the end", fd);
  receive("receive once more", fd, sizeof buf, 0);
}
static void dumps(void) {
  long fd = sys(NR_socket, AF_NETLINK, SOCK_RAW | SOCK_CLOEXEC, 0);
  name("an unbound socket", fd, 0);
  dump("RTM_GETLINK", fd, RTM_GETLINK, 0);
  name("the socket after the request", fd, 0);
  dump("RTM_GETADDR of any family", fd, RTM_GETADDR, 0);
  dump("RTM_GETADDR of AF_INET", fd, RTM_GETADDR, 2);
  dump("RTM_GETADDR of AF_INET6", fd, RTM_GETADDR, 10);
  dump("RTM_GETADDR of AF_PACKET", fd, RTM_GETADDR, 17);
  dump("RTM_GETLINK of AF_INET", fd, RTM_GETLINK, 2);
  // Two requests before the answers are read: the kernel serves one dump at a time.
  shw("a first request", request(fd, RTM_GETLINK, NLM_F_REQUEST | NLM_F_DUMP, 0, 1));
  shw("a second request", request(fd, RTM_GETADDR, NLM_F_REQUEST | NLM_F_DUMP, 0, 2));
  receive("the first answer", fd, sizeof buf, 0);
  receive("the next", fd, sizeof buf, 0);
  receive("the next", fd, sizeof buf, 0);
  receive("the next", fd, sizeof buf, 0);
  // Messages the kernel does not answer: that are no request, controls, and too short to hold the family byte.
  shw("a message without NLM_F_REQUEST", request(fd, RTM_GETLINK, NLM_F_DUMP, 0, 3));
  shw("a control message", request(fd, 3, NLM_F_REQUEST | NLM_F_DUMP, 0, 4));
  struct nlmsghdr bare = { 16, RTM_GETLINK, NLM_F_REQUEST | NLM_F_DUMP, 5, 0 };
  shw("a message that is a header alone", sys(NR_sendto, fd, &bare, sizeof bare, 0, 0, 0));
  shw("a datagram of no bytes", sys(NR_sendto, fd, buf, 0, 0, 0, 0));
  shw("a datagram of 3 bytes", sys(NR_sendto, fd, buf, 3, 0, 0, 0));
  receive("nothing came", fd, sizeof buf, 0);
  // Two requests in one datagram.
  struct request two[2] = { { { 20, RTM_GETLINK, NLM_F_REQUEST | NLM_F_DUMP, 8, 0 }, 0, { 0 } }, { { 20, RTM_GETADDR, NLM_F_REQUEST | NLM_F_DUMP, 9, 0 }, 0, { 0 } } };
  shw("two requests in a datagram", sys(NR_sendto, fd, two, sizeof two, 0, 0, 0));
  for (int i = 0; i < 6; i++) receive("receive", fd, sizeof buf, 0);
  // The buffer is short of the message: the rest is dropped, and the flag says so.
  shw("a request", request(fd, RTM_GETLINK, NLM_F_REQUEST | NLM_F_DUMP, 0, 10));
  struct iovec v = { buf, 100 };
  struct sockaddr_nl from;
  struct msghdr m = { &from, sizeof from, 0, &v, 1, 0, 0, 0, 0 };
  long n = sys(NR_recvmsg, fd, &m, MSG_DONTWAIT);
  label("recvmsg of 100 bytes");
  res(n);
  say(" flags ");
  hex((u64)m.flags & MSG_TRUNC);
  end();
  receive("the end of that dump", fd, sizeof buf, 0);
  receive("nothing is left", fd, sizeof buf, 0);
  sys(NR_close, fd);
}

// The ioctl requests that name an interface, which getifaddrs of the C libraries (the older ones; if_indextoname and if_nametoindex always), Ruby's
// Socket.getifaddrs and the address lists of the language runtimes send: the request answers on any socket the kernel gives a descriptor of, and the
// kernel copies the whole struct ifreq (40 bytes: the name, then a union of 24) back, so what a request does not set is what the caller put there.
struct ifreq { char name[16]; u8 u[24]; };
struct ifconf { int len, pad; void *buf; };
enum {
  AF_INET = 2, AF_INET6 = 10,
  SIOCGIFCONF = 0x8912, SIOCGIFFLAGS = 0x8913, SIOCGIFADDR = 0x8915, SIOCGIFDSTADDR = 0x8917, SIOCGIFBRDADDR = 0x8919, SIOCGIFNETMASK = 0x891b,
  SIOCGIFMETRIC = 0x891d, SIOCGIFMTU = 0x8921, SIOCGIFHWADDR = 0x8927, SIOCGIFNAME = 0x8910, SIOCGIFINDEX = 0x8933, SIOCGIFTXQLEN = 0x8942, SIOCGIFMAP = 0x8970,
};
static void ifreq_line(const char *what, long fd, long request, const char *name, int index) {
  struct ifreq r;
  for (u64 i = 0; i < sizeof r.name; i++) r.name[i] = 0;
  for (int i = 0; i < 24; i++) r.u[i] = 0xaa;
  if (name) for (int i = 0; name[i] && i < 15; i++) r.name[i] = name[i];
  else *(int *)r.u = index;
  label(what);
  long v = sys(NR_ioctl, fd, request, &r);
  res(v);
  if (v >= 0) {
    say(", name ");
    text(r.name, len(r.name));
    say(", union ");
    hexbytes(r.u, 24);
  }
  end();
}
static void conf_line(const char *what, long fd, long size, int with_buffer) {
  static struct ifreq out[4];
  for (int i = 0; i < 4; i++) for (int j = 0; j < 16; j++) out[i].name[j] = 0, out[i].u[j] = 0xaa;
  struct ifconf c = { (int)size, 0, with_buffer ? (void *)out : (void *)0 };
  label(what);
  long v = sys(NR_ioctl, fd, SIOCGIFCONF, &c);
  res(v);
  say(", length ");
  num(c.len);
  if (v >= 0 && with_buffer && c.len >= 40) {
    say(", first ");
    text(out[0].name, len(out[0].name));
    say(" ");
    hexbytes(out[0].u, 16);
  }
  end();
}
static void interfaces(void) {
  long u = sys(NR_socket, AF_INET, SOCK_DGRAM, 0), s = sys(NR_socket, AF_INET, SOCK_STREAM, 0), x = sys(NR_socket, AF_UNIX, SOCK_DGRAM, 0);
  long v6 = sys(NR_socket, AF_INET6, SOCK_DGRAM, 0), nl = sys(NR_socket, AF_NETLINK, SOCK_RAW, 0);
  ifreq_line("the name of the index 1", u, SIOCGIFNAME, 0, 1);
  ifreq_line("the name of the index 0", u, SIOCGIFNAME, 0, 0);
  ifreq_line("the name of the index 2", u, SIOCGIFNAME, 0, 2);
  ifreq_line("the name of the index -1", u, SIOCGIFNAME, 0, -1);
  ifreq_line("the index of lo", u, SIOCGIFINDEX, "lo", 0);
  ifreq_line("the index of eth0", u, SIOCGIFINDEX, "eth0", 0);
  ifreq_line("the index of an empty name", u, SIOCGIFINDEX, "", 0);
  ifreq_line("the flags of lo", u, SIOCGIFFLAGS, "lo", 0);
  ifreq_line("the flags of eth0", u, SIOCGIFFLAGS, "eth0", 0);
  ifreq_line("the address of lo", u, SIOCGIFADDR, "lo", 0);
  ifreq_line("the address of eth0", u, SIOCGIFADDR, "eth0", 0);
  ifreq_line("the destination address of lo", u, SIOCGIFDSTADDR, "lo", 0);
  ifreq_line("the broadcast address of lo", u, SIOCGIFBRDADDR, "lo", 0);
  ifreq_line("the netmask of lo", u, SIOCGIFNETMASK, "lo", 0);
  ifreq_line("the netmask of eth0", u, SIOCGIFNETMASK, "eth0", 0);
  ifreq_line("the metric of lo", u, SIOCGIFMETRIC, "lo", 0);
  ifreq_line("the mtu of lo", u, SIOCGIFMTU, "lo", 0);
  ifreq_line("the mtu of eth0", u, SIOCGIFMTU, "eth0", 0);
  ifreq_line("the hardware address of lo", u, SIOCGIFHWADDR, "lo", 0);
  ifreq_line("the hardware address of eth0", u, SIOCGIFHWADDR, "eth0", 0);
  ifreq_line("the transmit queue length of lo", u, SIOCGIFTXQLEN, "lo", 0);
  ifreq_line("the map of lo", u, SIOCGIFMAP, "lo", 0);
  ifreq_line("the flags of lo, a 15-byte name", u, SIOCGIFFLAGS, "lo123456789abcd", 0);
  ifreq_line("the flags on a stream socket", s, SIOCGIFFLAGS, "lo", 0);
  ifreq_line("the address on a stream socket", s, SIOCGIFADDR, "lo", 0);
  ifreq_line("the name of the index 1 on a stream socket", s, SIOCGIFNAME, 0, 1);
  ifreq_line("the flags on a Unix socket", x, SIOCGIFFLAGS, "lo", 0);
  ifreq_line("the address on a Unix socket", x, SIOCGIFADDR, "lo", 0);
  ifreq_line("the index on a Unix socket", x, SIOCGIFINDEX, "lo", 0);
  ifreq_line("the name on a Unix socket", x, SIOCGIFNAME, 0, 1);
  ifreq_line("the mtu on a Unix socket", x, SIOCGIFMTU, "lo", 0);
  ifreq_line("the hardware address on a Unix socket", x, SIOCGIFHWADDR, "lo", 0);
  ifreq_line("the flags on an IPv6 socket", v6, SIOCGIFFLAGS, "lo", 0);
  ifreq_line("the address on an IPv6 socket", v6, SIOCGIFADDR, "lo", 0);
  ifreq_line("the flags on a netlink socket", nl, SIOCGIFFLAGS, "lo", 0);
  ifreq_line("the address on a netlink socket", nl, SIOCGIFADDR, "lo", 0);
  ifreq_line("the index on a netlink socket", nl, SIOCGIFINDEX, "lo", 0);
  ifreq_line("the flags on a bad descriptor", 99, SIOCGIFFLAGS, "lo", 0);
  ifreq_line("the flags on standard input", 0, SIOCGIFFLAGS, "lo", 0);
  shw("the flags with a bad address", sys(NR_ioctl, u, SIOCGIFFLAGS, 8));
  conf_line("the list, room for one", u, 40, 1);
  conf_line("the list, room for four", u, 160, 1);
  conf_line("the list, room for none", u, 39, 1);
  conf_line("the list, a negative length", u, -1, 1);
  conf_line("the list, no buffer", u, 0, 0);
  conf_line("the list, no buffer and a length", u, 100, 0);
  conf_line("the list on a Unix socket", x, 160, 1);
  conf_line("the list on a stream socket", s, 160, 1);
  conf_line("the list on a netlink socket", nl, 160, 1);
}

int main(int argc, char **argv, char **envp) {
  (void)argc;
  (void)argv;
  (void)envp;
  own_pid = (u32)sys(NR_getpid);
  sockets();
  binding();
  dumps();
  interfaces();
  return 0;
}
