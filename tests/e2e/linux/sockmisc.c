#include "sys.h"

enum {
  NR_bind = 200, NR_listen = 201, NR_accept = 202, NR_recvmmsg = 243,
  NR_vmsplice = 75, AF_UNIX = 1, AF_INET = 2, SOCK_STREAM = 1, SOCK_DGRAM = 2, SOL_SOCKET = 1, SO_SNDBUF = 7, SO_RCVBUF = 8,
  SHUT_RDWR = 2, MSG_TRUNC = 0x20, MSG_DONTWAIT = 0x40, MSG_PEEK = 2, SOCK_SEQPACKET = 5, SO_PEERCRED = 17, MSG_WAITFORONE = 0x10000,
  TIOCOUTQ = 0x5411, IPPROTO_TCP = 6, TCP_LINGER2 = 8, TCP_WINDOW_CLAMP = 10, TCP_CONGESTION = 13,
  MAP_PRIVATE = 2, MAP_FIXED = 0x10, MAP_ANONYMOUS = 0x20,
};
struct sockaddr_in { u16 family; u16 port; u8 addr[4]; u8 zero[8]; };
struct iovec { void *base; u64 len; };
struct msghdr { void *name; u32 namelen; struct iovec *iov; u64 iovlen; void *control; u64 controllen; int flags; };
struct mmsghdr { struct msghdr hdr; u32 len; };

static char buf[64];

static void smallest(const char *what, int domain, int type) {
  long s = sys(NR_socket, domain, type, 0);
  const int zero = 0;
  int got[2] = { -1, -1 };
  u32 n = 4;
  sys(NR_setsockopt, s, SOL_SOCKET, SO_SNDBUF, &zero, 4);
  sys(NR_setsockopt, s, SOL_SOCKET, SO_RCVBUF, &zero, 4);
  sys(NR_getsockopt, s, SOL_SOCKET, SO_SNDBUF, &got[0], &n);
  sys(NR_getsockopt, s, SOL_SOCKET, SO_RCVBUF, &got[1], &n);
  label(what);
  say("send "), num(got[0]), say(" receive "), num(got[1]);
  end();
  sys(NR_close, s);
}
static void tcp_pair(int *fds) {
  long l = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  struct sockaddr_in at = { AF_INET, 0, { 127, 0, 0, 1 }, { 0 } };
  u32 n = sizeof at;
  sys(NR_bind, l, &at, sizeof at);
  sys(NR_listen, l, 1);
  sys(NR_getsockname, l, &at, &n);
  fds[0] = (int)sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  sys(NR_connect, fds[0], &at, sizeof at);
  fds[1] = (int)sys(NR_accept, l, 0, 0);
  sys(NR_close, l);
}
static void truncated(const char *what, int *fds) {
  sys(NR_write, fds[0], "abcdefgh", 8);
  memset(buf, '.', sizeof buf);
  struct iovec iov = { buf, 3 };
  struct msghdr m = { 0, 0, &iov, 1, 0, 0, -1 };
  label(what);
  say("recvfrom "), result(sys(NR_recvfrom, fds[1], buf, 2, MSG_TRUNC, 0, 0)), say(" buffer "), text(buf, 4);
  say(", recvmsg "), result(sys(NR_recvmsg, fds[1], &m, MSG_TRUNC)), say(" flags "), hex((u64)(u32)m.flags), say(" buffer "), text(buf, 4);
  long left = sys(NR_recvfrom, fds[1], buf, sizeof buf, MSG_DONTWAIT, 0, 0);
  say(", left "), result(left);
  end();
}

static void many(void) {
  int fds[2];
  sys(NR_socketpair, AF_UNIX, SOCK_DGRAM, 0, fds);
  struct iovec iov[2] = { { buf, 4 }, { buf + 8, 4 } };
  struct mmsghdr m[2] = { { { 0, 0, &iov[0], 1, 0, 0, 0 }, 0 }, { { 0, 0, &iov[1], 1, 0, 0, 0 }, 0 } };
  struct timespec bad = { -1, 0 }, worse = { 0, 1000000000 }, none = { 0, 0 }, long_one = { 100, 0 };
  show("recvmmsg with a negative timeout", sys(NR_recvmmsg, fds[1], m, 2, MSG_DONTWAIT, &bad));
  show("recvmmsg with too many nanoseconds", sys(NR_recvmmsg, fds[1], m, 2, MSG_DONTWAIT, &worse));
  show("recvmmsg with a bad timeout of no socket", sys(NR_recvmmsg, -1, m, 2, MSG_DONTWAIT, &bad));
  show("recvmmsg with a timeout outside memory", sys(NR_recvmmsg, fds[1], m, 2, MSG_DONTWAIT, 8));
  show("recvmmsg with a timeout and nothing there", sys(NR_recvmmsg, fds[1], m, 2, MSG_DONTWAIT, &long_one));
  sys(NR_write, fds[0], "one", 3);
  sys(NR_write, fds[0], "two", 3);
  show("recvmmsg with a timeout of zero", sys(NR_recvmmsg, fds[1], m, 2, 0, &none));
  yes("the timeout stays zero", none.sec == 0 && none.nsec == 0);
  show("recvmmsg with a long timeout", sys(NR_recvmmsg, fds[1], m, 1, 0, &long_one));
  yes("the time left is less", long_one.sec < 100);
  struct timespec without_waiting = { 100, 0 }, for_one = { 100, 0 };
  sys(NR_write, fds[0], "one", 3);
  show("recvmmsg that runs out with MSG_DONTWAIT", sys(NR_recvmmsg, fds[1], m, 2, MSG_DONTWAIT, &without_waiting));
  yes("the time left is less", without_waiting.sec < 100);
  sys(NR_write, fds[0], "one", 3);
  show("recvmmsg that runs out with MSG_WAITFORONE", sys(NR_recvmmsg, fds[1], m, 2, MSG_WAITFORONE, &for_one));
  yes("the time left is less", for_one.sec < 100);
}

// Returns once nothing that fd sent is left to acknowledge.
static void acknowledged(long fd) {
  int n = 0;
  while (sys(NR_ioctl, fd, TIOCOUTQ, &n) == 0 && n > 0) sleep_ms(1);
}
static void closed_with_unread(const char *what, int *fds) {
  sys(NR_write, fds[1], "x", 1);
  sys(NR_shutdown, fds[0], SHUT_RDWR);
  label(what);
  say("read "), result(sys(NR_read, fds[1], buf, 4));
  acknowledged(fds[0]);
  sys(NR_close, fds[0]);
  // A reset is an error of the peer, which ppoll reports whatever was asked.
  struct { int fd; short events, revents; } peer = { fds[1], 0, 0 };
  sys(NR_ppoll, &peer, 1, 0, 0, 8);
  say(", after the close "), result(sys(NR_read, fds[1], buf, 4)), say(", again "), result(sys(NR_read, fds[1], buf, 4));
  end();
}

// The bytes on their way, which a kernel counts with what its buffers cost: only none and some are the same on every kernel.
static void unsent(long fd) {
  int n = -1;
  long r = sys(NR_ioctl, fd, TIOCOUTQ, &n);
  if (r < 0) result(r);
  else say(n > 0 ? "some" : n == 0 ? "none" : "negative");
}
static void queued(const char *what, int *fds, int tcp) {
  label(what);
  unsent(fds[0]);
  sys(NR_write, fds[0], "abc", 3);
  // A TCP peer acknowledges the bytes before it reads them.
  if (tcp) acknowledged(fds[0]);
  say(", written "), unsent(fds[0]);
  say(", of the peer "), unsent(fds[1]);
  sys(NR_read, fds[1], buf, sizeof buf);
  say(", read "), unsent(fds[0]);
  sys(NR_write, fds[0], "abc", 3);
  sys(NR_close, fds[1]);
  say(", the peer closed "), unsent(fds[0]);
  end();
  sys(NR_close, fds[0]);
}
static void unsent_counts(void) {
  int fds[2];
  sys(NR_socketpair, AF_UNIX, SOCK_STREAM, 0, fds);
  queued("TIOCOUTQ of a unix stream", fds, 0);
  sys(NR_socketpair, AF_UNIX, SOCK_DGRAM, 0, fds);
  queued("TIOCOUTQ of a unix datagram pair", fds, 0);
  sys(NR_socketpair, AF_UNIX, SOCK_SEQPACKET, 0, fds);
  queued("TIOCOUTQ of a unix seqpacket pair", fds, 0);
  tcp_pair(fds);
  queued("TIOCOUTQ of TCP", fds, 1);
  long u = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0), t = sys(NR_socket, AF_INET, SOCK_STREAM, 0), d = sys(NR_socket, AF_INET, SOCK_DGRAM, 0);
  label("TIOCOUTQ of new sockets");
  unsent(u), say(" "), unsent(t), say(" "), unsent(d);
  end();
  sys(NR_listen, t, 1);
  show("TIOCOUTQ of a TCP listener", sys(NR_ioctl, t, TIOCOUTQ, buf));
  show("TIOCOUTQ to an address outside memory", sys(NR_ioctl, u, TIOCOUTQ, 8));
  sys(NR_close, u), sys(NR_close, t), sys(NR_close, d);
}

static char *edge;
static void fault_receive(const char *what, int *fds, const char *first, const char *second, int flags, int split) {
  sys(NR_write, fds[0], first, len(first));
  if (second) sys(NR_write, fds[0], second, len(second));
  struct iovec iov[2] = { { edge, split ? 1 : 2 }, { edge + 1, 1 } };
  struct msghdr m = { 0, 0, iov, split ? 2 : 1, 0, 0, 0 };
  label(what);
  say("recvmsg "), result(sys(NR_recvmsg, fds[1], &m, flags));
  long left = sys(NR_recvfrom, fds[1], buf, sizeof buf, MSG_DONTWAIT, 0, 0);
  say(", left "), result(left);
  if (left > 0) say(" "), text(buf, (u64)left);
  end();
  sys(NR_close, fds[0]), sys(NR_close, fds[1]);
}
// A receive with room for `room` bytes before memory ends, after `sends` sends of 4 bytes.
static void fault_after_sends(const char *what, int *fds, int sends, int room) {
  for (int i = 0; i < sends; i++) sys(NR_write, fds[0], "abcd", 4);
  struct iovec iov = { edge + 1 - room, (u64)room + 4 };
  struct msghdr m = { 0, 0, &iov, 1, 0, 0, 0 };
  label(what);
  say("recvmsg "), result(sys(NR_recvmsg, fds[1], &m, 0));
  say(", left "), result(sys(NR_recvfrom, fds[1], buf, sizeof buf, MSG_DONTWAIT, 0, 0));
  end();
  sys(NR_close, fds[0]), sys(NR_close, fds[1]);
}
// One writev of three ranges is one send.
static void fault_after_writev(const char *what, int *fds) {
  struct iovec out[3] = { { "abcd", 4 }, { "efgh", 4 }, { "ijkl", 4 } };
  sys(NR_writev, fds[0], out, 3);
  struct iovec iov = { edge + 1 - 10, 14 };
  struct msghdr m = { 0, 0, &iov, 1, 0, 0, 0 };
  label(what);
  say("recvmsg "), result(sys(NR_recvmsg, fds[1], &m, 0));
  say(", left "), result(sys(NR_recvfrom, fds[1], buf, sizeof buf, MSG_DONTWAIT, 0, 0));
  end();
  sys(NR_close, fds[0]), sys(NR_close, fds[1]);
}
static void pipe_fault(const char *what, int splice) {
  int fds[2];
  sys(NR_pipe2, fds, 0);
  sys(NR_write, fds[1], "abcdefgh", 8);
  struct iovec iov = { edge - 3, 8 };
  label(what);
  result(splice ? sys(NR_vmsplice, fds[0], &iov, 1, 0) : sys(NR_read, fds[0], edge - 3, 8));
  sys(NR_fcntl, fds[0], F_SETFL, O_NONBLOCK);
  say(", left "), result(sys(NR_read, fds[0], buf, sizeof buf));
  end();
  sys(NR_close, fds[0]), sys(NR_close, fds[1]);
}
static void faults(long prot) {
  long pages = sys(NR_mmap, 0, 8192, 3, 0x22, -1, 0);
  sys(NR_mmap, pages + 4096, 4096, prot, MAP_PRIVATE | MAP_FIXED | MAP_ANONYMOUS, -1, 0);
  edge = (char *)pages + 4095;
  int fds[2];
  sys(NR_socketpair, AF_UNIX, SOCK_STREAM, 0, fds);
  fault_receive("a unix stream into two ranges, one outside memory", fds, "ab", 0, 0, 1);
  sys(NR_socketpair, AF_UNIX, SOCK_STREAM, 0, fds);
  fault_receive("the same with MSG_PEEK", fds, "ab", 0, MSG_PEEK, 1);
  sys(NR_socketpair, AF_UNIX, SOCK_STREAM, 0, fds);
  fault_receive("a unix stream into one range that runs out", fds, "ab", 0, 0, 0);
  sys(NR_socketpair, AF_UNIX, SOCK_STREAM, 0, fds);
  fault_receive("a unix stream of two writes", fds, "a", "b", 0, 1);
  tcp_pair(fds);
  fault_receive("a TCP stream", fds, "ab", 0, 0, 1);
  sys(NR_socketpair, AF_UNIX, SOCK_STREAM, 0, fds);
  fault_after_sends("a unix stream of three sends, room for 10", fds, 3, 10);
  sys(NR_socketpair, AF_UNIX, SOCK_STREAM, 0, fds);
  fault_after_sends("a unix stream of four sends, room for 13", fds, 4, 13);
  sys(NR_socketpair, AF_UNIX, SOCK_STREAM, 0, fds);
  fault_after_writev("a unix stream of a writev of three ranges, room for 10", fds);
  tcp_pair(fds);
  fault_after_sends("a TCP stream of three sends, room for 10", fds, 3, 10);
  sys(NR_socketpair, AF_UNIX, SOCK_DGRAM, 0, fds);
  fault_receive("a unix datagram", fds, "ab", 0, 0, 1);
  sys(NR_socketpair, AF_UNIX, SOCK_SEQPACKET, 0, fds);
  fault_receive("a unix seqpacket", fds, "ab", 0, 0, 1);
  // The layer cuts a read of a pipe at the end of memory, so only a page that is there is recorded.
  if (prot) {
    pipe_fault("a read of a pipe", 0);
    pipe_fault("vmsplice from a pipe", 1);
  }
}

static void peer_of(const char *what, long s) {
  int cred[3] = { -2, -2, -2 };
  u32 n = sizeof cred;
  long r = sys(NR_getsockopt, s, SOL_SOCKET, SO_PEERCRED, cred, &n);
  label(what);
  result(r);
  say(" the process "), say(cred[0] == sys(NR_getpid) ? "itself" : cred[0] == 0 ? "0" : "another");
  say(" user "), num(cred[1]), say(" group "), num(cred[2]);
  end();
}
static void listener_cred(void) {
  long s = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0);
  struct { u16 family; char name[8]; } at = { AF_UNIX, "\0peercr" };
  sys(NR_bind, s, &at, sizeof at);
  peer_of("SO_PEERCRED before listen", s);
  sys(NR_listen, s, 1);
  peer_of("SO_PEERCRED of a listener", s);
  sys(NR_close, s);
}

static void option(const char *what, long s, int name, int value) {
  int got = -7;
  u32 n = 4;
  long set = sys(NR_setsockopt, s, IPPROTO_TCP, name, &value, 4);
  sys(NR_getsockopt, s, IPPROTO_TCP, name, &got, &n);
  label(what);
  num(value), say(": "), result(set), say(" then "), num(got);
  end();
}
static void congestion(const char *what, long s, const char *set, u32 room) {
  if (set) show(what, sys(NR_setsockopt, s, IPPROTO_TCP, TCP_CONGESTION, set, len(set)));
  char name[32];
  memset(name, '.', sizeof name);
  u32 n = room;
  long r = sys(NR_getsockopt, s, IPPROTO_TCP, TCP_CONGESTION, name, &n);
  label(what);
  result(r), say(" length "), num(n), say(" "), text(name, 20);
  end();
}
static void tcp_options(void) {
  long s = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  int got = -7;
  u32 n = 4;
  sys(NR_getsockopt, s, IPPROTO_TCP, TCP_LINGER2, &got, &n);
  label("TCP_LINGER2 of a new socket"), num(got), end();
  const int lingers[] = { 59, 120, 121, -1, -1234, 0 };
  for (u64 i = 0; i < sizeof lingers / sizeof *lingers; i++) option("TCP_LINGER2", s, TCP_LINGER2, lingers[i]);
  const int clamps[] = { 1, 1151, 1152, 100000, 0 };
  for (u64 i = 0; i < sizeof clamps / sizeof *clamps; i++) option("TCP_WINDOW_CLAMP of a new socket", s, TCP_WINDOW_CLAMP, clamps[i]);
  int fds[2];
  tcp_pair(fds);
  for (u64 i = 0; i < sizeof clamps / sizeof *clamps; i++) option("TCP_WINDOW_CLAMP of a connection", fds[0], TCP_WINDOW_CLAMP, clamps[i]);
  congestion("the congestion control reno", s, "reno", 16);
  congestion("cubic into more room", s, "cubic", 21);
  congestion("into three bytes", s, 0, 3);
  congestion("a congestion control no kernel has", s, "nothing", 16);
  sys(NR_close, s), sys(NR_close, fds[0]), sys(NR_close, fds[1]);
}

int main(int argc, char **argv, char **envp) {
  (void)argc;
  (void)argv;
  (void)envp;
  smallest("unix stream", AF_UNIX, SOCK_STREAM);
  smallest("unix datagram", AF_UNIX, SOCK_DGRAM);
  smallest("TCP", AF_INET, SOCK_STREAM);
  smallest("UDP", AF_INET, SOCK_DGRAM);
  int fds[2];
  sys(NR_socketpair, AF_UNIX, SOCK_STREAM, 0, fds);
  truncated("MSG_TRUNC on a unix stream", fds);
  tcp_pair(fds);
  truncated("MSG_TRUNC on a TCP stream", fds);
  many();
  sys(NR_socketpair, AF_UNIX, SOCK_STREAM, 0, fds);
  closed_with_unread("a unix peer closed with unread data", fds);
  tcp_pair(fds);
  closed_with_unread("a TCP peer closed with unread data", fds);
  unsent_counts();
  faults(0);
  say("into a page that may only be read"), end();
  faults(1);
  listener_cred();
  tcp_options();
  return 0;
}
