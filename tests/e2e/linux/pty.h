#include "sys.h"

enum {
  TCGETS = 0x5401, TCSETS, TCSETSW, TCSETSF, TCFLSH = 0x540b, TIOCOUTQ = 0x5411,
  TIOCGWINSZ = 0x5413, TIOCSWINSZ, FIONREAD = 0x541b, TIOCPKT = 0x5420,
  TCGETS2 = 0x802c542a, TCSETS2 = 0x402c542b, TCSETSW2, TCSETSF2,
  TIOCGPTN = 0x80045430, TIOCSPTLCK = 0x40045431, TIOCGPKT = 0x80045438,
  TIOCGPTLCK = 0x80045439, TIOCGPTPEER = 0x5441, O_NOCTTY = 0400,
};
struct termios {
  u32 input, output, control, local;
  u8 line, cc[19];
  u32 ispeed, ospeed;
};
#define ctl(fd, req, arg) sys(NR_ioctl, fd, req, arg)

static int value(long fd, u32 req) {
  int v = -1;
  long r = ctl(fd, req, &v);
  return r < 0 ? r : v;
}

static int events(long fd, int mask, int wait) {
  struct { int fd; u16 events, revents; } p = { fd, mask, 0 };
  struct timespec zero = {0};
  long n = sys(NR_ppoll, &p, 1, wait ? 0 : &zero, 0, 8);
  return n < 0 ? n : p.revents;
}

static void receive(const char *what, long fd, int size) {
  char buf[128];
  show_text(what, buf, sys(NR_read, fd, buf, size));
}
