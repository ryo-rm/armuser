// Ancillary data through the 32-bit struct msghdr and struct cmsghdr, whose words are 4 bytes: descriptors and credentials over a socketpair.
#include "guest.h"

typedef struct { void *base; word len; } vec;
typedef struct { word name, namelen; vec *iov; word iovlen; void *control; word controllen, flags; } msg;

static word control[32];
static char data[16];

static int send(int fd, const char *text, word n, word control_len) {
  vec v = { (void *)text, n };
  msg m = { 0, 0, &v, 1, control, control_len, 0 };
  return call(296, fd, &m, 0, 0, 0, 0);
}
static int receive(int fd, word room, msg *m) {
  static vec v = { data, sizeof data };
  *m = (msg){ 0, 0, &v, 1, control, room, 0 };
  memset(control, 0, sizeof control);
  return call(297, fd, m, 0, 0, 0, 0);
}
// An SCM_RIGHTS header with room for n descriptors, of which other is the second.
static void rights(int n, int fd, int other) {
  control[0] = 12 + 4 * n;
  control[1] = 1;
  control[2] = 1;
  control[3] = fd;
  control[4] = other;
}

static int test(void) {
  int s[2], p[2], on = 1;
  msg m;
  check(call(288, 1, 1, 0, s, 0, 0) == 0);
  check(call(359, p, 0, 0, 0, 0, 0) == 0);

  rights(1, p[1], 0);
  check(send(s[0], "a", 1, 16) == 1);
  check(receive(s[1], 64, &m) == 1);
  check(m.flags == 0 && m.controllen == 16 && control[0] == 16 && control[1] == 1 && control[2] == 1);
  int got = control[3];
  check(call(4, got, "xy", 2, 0, 0, 0) == 2);
  check(call(3, p[0], data, 8, 0, 0, 0) == 2 && data[0] == 'x');
  check(call(6, got, 0, 0, 0, 0, 0) == 0);

  rights(2, p[1], p[1]);
  check(send(s[0], "b", 1, 20) == 1);
  check(receive(s[1], 16, &m) == 1);
  check(m.flags == 8 && m.controllen == 16 && control[0] == 16);
  check(call(6, control[3], 0, 0, 0, 0, 0) == 0);

  check(send(s[0], "c", 1, 8) == -22);
  control[0] = 8;
  check(send(s[0], "c", 1, 12) == -22);
  print("descriptors\n");

  check(call(294, s[1], 1, 16, &on, 4, 0) == 0);
  rights(1, p[1], 0);
  check(send(s[0], "d", 1, 16) == 1);
  check(receive(s[1], 64, &m) == 1);
  check(m.flags == 0 && m.controllen == 40);
  check(control[0] == 24 && control[1] == 1 && control[2] == 2);
  check(control[3] == (word)call(20, 0, 0, 0, 0, 0, 0));
  check(control[6] == 16 && control[7] == 1 && control[8] == 1);
  check(call(6, control[9], 0, 0, 0, 0, 0) == 0);
  check(send(s[0], "e", 1, 0) == 1);
  check(receive(s[1], 20, &m) == 1);
  check(m.flags == 8 && m.controllen == 20 && control[0] == 20);
  print("credentials\n");
  return 0;
}
