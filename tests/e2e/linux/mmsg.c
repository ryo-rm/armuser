#include "sys.h"

enum { NR_bind = 200, NR_recvmmsg = 243, NR_sendmmsg = 269, MSG_WAITFORONE = 0x10000, MSG_DONTWAIT = 0x40 };
struct iovec { void *base; u64 len; };
struct mmsghdr {
  void *name; u64 namelen; struct iovec *iov; u64 iovlen; void *control; u64 controllen, flags;
  u32 len, pad;
};
static char full[65536];

int main(int argc, char **argv, char **envp) {
  int p[2];
  if (sys(NR_socketpair, 1, 1, 0, p)) return 1;
  char buf[4] = { 0 };
  struct iovec v[] = { { buf, 1 }, { buf + 1, 3 } };
  struct mmsghdr m[] = { { .iov = v, .iovlen = 1 }, { .iov = v + 1, .iovlen = 1 } };
  struct timespec bad = { 0, 1000000000 }, zero = { 0 }, span = { 30, 0 };
  show("bad timeout first", sys(NR_recvmmsg, -1, m, 2, 0, &bad));
  show("bad address", sys(NR_recvmmsg, p[0], m, 2, MSG_DONTWAIT, 1));
  sys(NR_write, p[1], "abcd", 4);
  show("zero timeout", sys(NR_recvmmsg, p[0], m, 2, 0, &zero));
  show("single byte", m[0].len);
  show("remaining", sys(NR_read, p[0], buf + 1, 3));
  sys(NR_write, p[1], "a", 1);
  long pid = fork();
  if (!pid) {
    sleep_ms(10);
    sys(NR_write, p[1], "bcd", 3);
    quit(0);
  }
  show("wait for second", sys(NR_recvmmsg, p[0], m, 2, 0, &span));
  yes("time left", span.sec >= 0 && span.sec < 30);
  show("second length", m[1].len);
  show_text("received", buf, 4);
  sys(NR_wait4, pid);
  sys(NR_write, p[1], "x", 1);
  m[1].len = 99;
  show("wait for one", sys(NR_recvmmsg, p[0], m, 2, MSG_WAITFORONE));
  show("untouched", m[1].len);
  v[0] = (struct iovec){ full, sizeof full };
  pid = fork();
  if (!pid) {
    sleep_ms(10);
    sys(NR_read, p[0], full, sizeof full);
    quit(0);
  }
  show("send both", sys(NR_sendmmsg, p[1], m, 2, 0));
  show("first sent", m[0].len);
  show("second sent", m[1].len);
  sys(NR_wait4, pid);
  if (sys(NR_socketpair, 1, 1, 0, p)) return 3;
  sys(NR_write, p[0], "unread", 6);
  sys(NR_write, p[1], "a", 1);
  pid = fork();
  if (!pid) {
    // Close with unread data only after the first slot has taken its byte.
    int queued;
    while (!sys(NR_ioctl, p[0], 0x541b, &queued) && queued) sleep_ms(1);
    quit(0);
  }
  sys(NR_close, p[1]);
  v[0] = (struct iovec){ buf, 1 };
  show("batch before reset", sys(NR_recvmmsg, p[0], m, 2, 0));
  show("reset", sys(NR_read, p[0], buf, 1));
  show("EOF", sys(NR_read, p[0], buf, 1));
  sys(NR_wait4, pid);
  struct { u16 family, port; u8 ip[4], pad[8]; } addr = { 2, 0, { 127, 0, 0, 1 }, { 0 } };
  u32 size = sizeof addr;
  int rx = sys(NR_socket, 2, 2), tx = sys(NR_socket, 2, 2);
  if (sys(NR_bind, rx, &addr, size) || sys(NR_getsockname, rx, &addr, &size) || sys(NR_connect, tx, &addr, size)) return 2;
  show("send datagrams", sys(NR_sendmmsg, tx, m, 2, 0));
  m[0].len = m[1].len = 99;
  show("receive datagrams", sys(NR_recvmmsg, rx, m, 2, MSG_WAITFORONE, &span));
  show("first datagram", m[0].len);
  show("second datagram", m[1].len);
  return 0;
}
