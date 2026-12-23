#include "guest.h"

struct message {
  word name, length, vector, count, control, capacity, flags, transferred;
};

struct sin {
  unsigned short family, port;
  unsigned char addr[4], zero[8];
};
struct sin6 {
  unsigned short family, port;
  word flow;
  unsigned char addr[16];
  word scope;
};
struct pollfd {
  int fd;
  short events, revents;
};

static char pad[70000];
static struct sin loopback(unsigned last, unsigned port) {
  // The address 127.0.0.last, or the wildcard address for 0.
  struct sin a = {2, (unsigned short)(port >> 8 | port << 8), {127, 0, 0, (unsigned char)last}, {0}};
  if (!last) a.addr[0] = 0;
  return a;
}
static int udp(void) { return call(281,2,2,0,0,0,0); }
static int bound(int s, unsigned last, unsigned port) {
  struct sin a = loopback(last, port);
  return call(282,s,&a,16,0,0,0);
}
static int sent(int s, const void *bytes, word n, unsigned last, unsigned port) {
  struct sin a = loopback(last, port);
  return call(290,s,bytes,n,0,&a,16);
}
// The datagrams the socket holds, taken without waiting.
static int queued(int s) {
  int n = 0;
  while (call(292,s,pad,sizeof pad,0x40,0,0) >= 0) ++n;
  return n;
}
// How many datagrams of the size a socket takes until its receive queue is full.
static int takes(int r, int s, word size, unsigned port) {
  for (int i = 0; i < 300; ++i) sent(s, pad, size, 1, port);
  return queued(r);
}
static int ready(int s, short asked) {
  struct pollfd p = {s, asked, 0};
  word none[2] = {0, 0};
  check(call(336,&p,1,none,0,8,0) >= 0);
  return p.revents;
}
static int equal(const char *a, const char *b, word n) {
  for (word i = 0; i < n; ++i)
    if (a[i] != b[i]) return 0;
  return 1;
}

// The datagrams between the sockets of one machine, and what a kernel does where they meet the edges: the names, the source, the full queue.
static int datagrams(void) {
  char got[64];
  struct sin from;
  word length;
  int r = udp(), s = udp();
  check(bound(r, 1, 9101) == 0);
  length = 16;
  check(call(286,r,&from,&length,0,0,0) == 0 && length == 16 && from.family == 2 && from.addr[3] == 1 && from.port == 0x8d23);
  check(call(287,r,&from,&length,0,0,0) == -107);
  check(call(292,r,got,64,0x40,0,0) == -11);
  check(sent(s, "ping", 4, 1, 9101) == 4);
  length = 16;
  check(call(286,s,&from,&length,0,0,0) == 0 && from.addr[0] == 0 && (from.port & 0xff) >= 0x80);
  length = 16;
  check(call(292,r,got,64,0,&from,&length) == 4 && equal(got, "ping", 4) && length == 16 && from.addr[3] == 1 && (from.port & 0xff) >= 0x80);
  check(sent(s, got, 0, 1, 9101) == 0 && call(292,r,got,64,0x40,0,0) == 0);
  check(call(55,r,4,04000,0,0,0) == 0 && call(291,r,got,64,0,0,0) == -11);
  check(call(55,r,4,0,0,0,0) == 0);
  int wild = udp(), other = udp(), twin = udp();
  check(bound(wild, 0, 9102) == 0 && sent(s, "two", 3, 2, 9102) == 3 && call(292,wild,got,64,0x40,0,0) == 3);
  check(sent(s, "lost", 4, 2, 9101) == 4 && call(292,r,got,64,0x40,0,0) == -11);
  check(bound(other, 2, 9101) == 0 && sent(s, "mine", 4, 2, 9101) == 4);
  check(call(292,other,got,64,0x40,0,0) == 4 && call(292,r,got,64,0x40,0,0) == -11);
  check(bound(twin, 1, 9101) == -98 && bound(twin, 0, 9101) == -98 && bound(twin, 1, 9102) == -98);
  check(bound(twin, 0, 0) == 0);
  check(bound(twin, 1, 9103) == -22);
  check(sent(s, "hello world", 11, 1, 9101) == 11);
  check(call(292,r,got,5,0x42,0,0) == 5 && equal(got, "hello", 5));
  check(call(292,r,got,0,0x62,0,0) == 11);
  check(call(292,r,got,5,0,0,0) == 5 && equal(got, "hello", 5) && call(292,r,got,64,0x40,0,0) == -11);
  check(sent(s, "hello world", 11, 1, 9101) == 11 && call(292,r,got,5,0x60,0,0) == 11);
  struct message m = {0, 0, 0, 1, 0, 0, 0, 0};
  word vector[2] = {(word)got, 4};
  m.vector = (word)vector;
  check(sent(s, "abcdefgh", 8, 1, 9101) == 8 && call(297,r,&m,0x40,0,0,0) == 4 && m.flags == 0x20);
  check(sent(s, pad, 65507, 1, 9101) == 65507 && sent(s, pad, 65508, 1, 9101) == -90);
  check(call(292,r,pad,65535,0x60,0,0) == 65507);
  check(call(55,r,4,0,0,0,0) == 0);
  // The queue holds as many datagrams as a buffer of 212992 bytes has room for their sizes in a kernel (the size of a datagram of 1 to 325 bytes is 960).
  check(takes(r, s, 1, 9101) == 221);
  check(takes(r, s, 325, 9101) == 221 && takes(r, s, 326, 9101) == 166 && takes(r, s, 645, 9101) == 166 && takes(r, s, 646, 9101) == 92);
  check(takes(r, s, 1669, 9101) == 92 && takes(r, s, 1670, 9101) == 48 && takes(r, s, 3717, 9101) == 48 && takes(r, s, 3718, 9101) == 25);
  check(takes(r, s, 7813, 9101) == 25 && takes(r, s, 7814, 9101) == 12 && takes(r, s, 16789, 9101) == 12 && takes(r, s, 16790, 9101) == 11);
  check(takes(r, s, 52288, 9101) == 4 && takes(r, s, 52289, 9101) == 3 && takes(r, s, 65507, 9101) == 3);
  word size = 16384, back = 0;
  length = 4;
  check(call(294,r,1,8,&size,4,0) == 0 && call(295,r,1,8,&back,&length,0) == 0 && back == 32768);
  check(takes(r, s, 1000, 9101) == 14);
  check(sent(s, "readable", 8, 1, 9101) == 8 && ready(r, 5) == 5);
  check(call(292,r,got,64,0,0,0) == 8 && ready(r, 5) == 4);
  // A socket connected to a port nobody holds is told by the next call.
  int dead = udp();
  struct sin nobody = loopback(1, 9199);
  check(call(283,dead,&nobody,16,0,0,0) == 0);
  length = 16;
  check(call(287,dead,&from,&length,0,0,0) == 0 && from.port == (unsigned short)(9199 >> 8 | 9199 << 8));
  check(call(289,dead,"x",1,0,0,0) == 1 && ready(dead, 5) == 12);
  check(call(289,dead,"x",1,0,0,0) == -111 && call(289,dead,"x",1,0,0,0) == 1);
  check(call(291,dead,got,64,0x40,0,0) == -111 && call(291,dead,got,64,0x40,0,0) == -11);
  check(sent(s, "x", 1, 1, 9199) == 1 && sent(s, "x", 1, 1, 9199) == 1 && call(291,s,got,64,0x40,0,0) == -11);
  struct sin none = {0, 0, {0}, {0}};
  check(call(283,dead,&none,16,0,0,0) == 0);
  length = 16;
  check(call(286,dead,&from,&length,0,0,0) == 0 && from.port == 0);
  // A receiver that waits for a send of another process.
  int w = udp();
  check(bound(w, 1, 9105) == 0);
  int child = call(2,0,0,0,0,0,0);
  if (!child) {
    int t = udp();
    sent(t, "from the child", 14, 1, 9105);
    call(1,0,0,0,0,0,0);
  }
  check(child > 0 && call(292,w,got,64,0,0,0) == 14 && equal(got, "from the child", 14));
  word status;
  check(call(114,child,&status,0,0,0,0) == child && status == 0);
  child = call(2,0,0,0,0,0,0);
  if (!child) {
    int t = udp();
    sent(t, "again", 5, 1, 9105);
    call(1,0,0,0,0,0,0);
  }
  struct pollfd p = {w, 1, 0};
  word limit[2] = {5, 0};
  check(child > 0 && call(336,&p,1,limit,0,8,0) == 1 && p.revents == 1);
  check(call(114,child,&status,0,0,0,0) == child && call(292,w,got,64,0,0,0) == 5);
  // The other family: its wildcard takes what the first sends, as a mapped address.
  int six = call(281,10,2,0,0,0,0);
  struct sin6 b6 = {10, (unsigned short)(9106 >> 8 | 9106 << 8), 0, {0}, 0};
  check(call(282,six,&b6,28,0,0,0) == 0 && sent(s, "v4", 2, 1, 9106) == 2);
  struct sin6 f6;
  length = 28;
  check(call(292,six,got,64,0,&f6,&length) == 2 && length == 28 && f6.addr[10] == 0xff && f6.addr[11] == 0xff && f6.addr[12] == 127 && f6.addr[15] == 1);
  check(bound(udp(), 1, 9106) == -98);
  print("udp names queue 221 92 3 refused\n");
  return 0;
}

// The options a kernel keeps for a datagram or a stream socket, and the errno of those it refuses: the value set, the answer of the set, and what a get tells.
struct option {
  word level, name;
  int set, set_result, get, get_result;
};
#define KEPT 0x7fffffff
static int options(int s, const struct option *list, word count) {
  for (word i = 0; i < count; ++i) {
    int value = list[i].set, got = -77;
    word length = 4;
    int r = call(294,s,list[i].level,list[i].name,&value,4,0);
    if (r != list[i].set_result) return 1000 + i;
    got = -77;
    length = 4;
    r = call(295,s,list[i].level,list[i].name,&got,&length,0);
    if (r != list[i].get_result) return 2000 + i;
    if (r == 0 && list[i].get != KEPT && got != list[i].get) return 3000 + i;
  }
  return 0;
}
static const struct option every[] = {
  {1, 5, 1, 0, 1, 0}, {1, 6, 1, 0, 1, 0}, {1, 10, 1, 0, 1, 0}, {1, 11, 1, 0, 1, 0}, {1, 12, 3, 0, 3, 0}, {1, 14, 1, 0, 0, 0},
  {1, 16, 1, -95, 0, -95}, {1, 18, 5, 0, 5, 0}, {1, 19, 1, -92, 1, 0}, {1, 22, 1, -92, 0, -92}, {1, 29, 0, 0, 0, 0}, {1, 31, 1, -92, 0, -92},
  {1, 34, 1, -95, 0, -95}, {1, 40, 1, 0, 1, 0}, {1, 43, 1, 0, 1, 0}, {1, 44, 0, 0, 0, 0}, {1, 45, 1, 0, 1, 0}, {1, 46, 1, 0, 1, 0}, {1, 49, 1, 0, 1, 0},
  {1, 60, 1, 0, 1, 0}, {1, 27, 0, -2, 0, -92}, {1, 28, 1, -92, 0, -107},
  {0, 1, 16, 0, 16, 0}, {0, 2, 10, 0, 10, 0}, {0, 2, 0, -22, 10, 0}, {0, 3, 1, -92, 0, 0}, {0, 6, 0, 0, 0, 0}, {0, 8, 0, 0, 0, 0}, {0, 10, 2, 0, 2, 0},
  {0, 12, 0, 0, 0, 0}, {0, 13, 0, 0, 0, 0}, {0, 14, 1, -92, 0, -107}, {0, 15, 1, 0, 1, 0}, {0, 24, 1, 0, 1, 0},
  {41, 16, 7, -92, 0, -95},
};
static const struct option datagram_only[] = {
  {0, 33, 4, 0, 4, 0}, {0, 34, 0, 0, 0, 0}, {17, 101, 1, 0, 1, 0}, {17, 1, 0, 0, 0, 0},
};
static const struct option stream_only[] = {
  {6, 2, 1000, 0, 1000, 0}, {6, 7, 3, 0, 3, 0}, {6, 8, 5, 0, 5, 0}, {6, 9, 3, 0, 3, 0}, {6, 10, 70000, 0, 70000, 0}, {6, 12, 1, 0, 1, 0},
  {6, 14, 1, -92, 0, -92}, {6, 16, 1, 0, 1, 0}, {6, 17, 1, 0, 0, 0}, {6, 18, 1000, 0, 1000, 0}, {6, 23, 5, 0, 5, 0}, {6, 25, 100, 0, 100, 0},
  {6, 31, 1, -2, KEPT, 0}, {6, 13, 1, -2, KEPT, 0},
};
static const struct option six_only[] = {
  {41, 16, 7, 0, 7, 0}, {41, 18, 3, 0, 3, 0}, {41, 19, 0, 0, 0, 0}, {41, 23, 1, 0, 1, 0}, {41, 49, 0, 0, 0, 0}, {41, 67, 16, 0, 16, 0},
};
static int socket_options(void) {
  int u = udp(), t = call(281,2,1,0,0,0,0), six = call(281,10,2,0,0,0,0);
  int bad = options(u, every, sizeof every / sizeof every[0]);
  check(bad == 0);
  bad = options(u, datagram_only, sizeof datagram_only / sizeof datagram_only[0]);
  check(bad == 0);
  bad = options(t, stream_only, sizeof stream_only / sizeof stream_only[0]);
  check(bad == 0);
  bad = options(six, six_only, sizeof six_only / sizeof six_only[0]);
  check(bad == 0);
  print("options kept and refused\n");
  return 0;
}

static int test(void) {
  int inet = call(281,2,1,0,0,0,0);
  check(inet >= 0);
  word req[9];
  req[8] = 123;
  word conf[] = {32,(word)req,456};
  check(call(54,inet,0x8912,conf,0,0,0) == 0 && conf[0] == 32 && conf[2] == 456 && req[8] == 123);
  req[0] = 0x6f6c;
  check(call(54,inet,0x8933,req,0,0,0) == 0 && req[4] && req[8] == 123);
  check(call(282,-1,0,0,0,0,0) == -9);
  check(call(283,-1,0,0,0,0,0) == -9);
  check(call(284,-1,0,0,0,0,0) == -9);
  check(call(285,-1,0,0,0,0,0) == -9);
  check(call(366,-1,0,0,0,0,0) == -9);

  int pair[2];
  check(call(288,1,1,0,pair,0,0) == 0);
  int a = pair[0], b = pair[1];
  word len = 32;
  check(call(286,a,req,&len,0,0,0) == 0 && len == 2);
  check(call(287,a,req,&len,0,0,0) == 0 && len == 2);
  word one = 1;
  len = 4;
  check(call(294,a,1,9,&one,4,0) == 0);
  check(call(295,a,1,3,&one,&len,0) == 0 && one == 1 && len == 4);
  char ch;
  check(call(289,a,"A",1,0,0,0) == 1);
  check(call(291,b,&ch,1,0,0,0) == 1 && ch == 'A');
  check(call(290,a,"B",1,0,0,0) == 1);
  check(call(292,b,&ch,1,0,0,0) == 1 && ch == 'B');
  word out[] = {(word)"C",1};
  word in[] = {(word)&ch,1};
  struct message tx[2], rx[2];
  for (int i = 0; i < 2; ++i) {
    tx[i] = (struct message){0,0,(word)out,1,0,0,0,0};
    rx[i] = (struct message){0,0,(word)in,1,(word)req,32,0,0};
  }
  check(call(296,a,-8,0,0,0,0) == -14);
  word control[] = {11,1,1,0};
  tx[0].control = (word)control;
  tx[0].capacity = 16;
  check(call(296,a,tx,0,0,0,0) == -22);
  tx[0].control = (word)-4;
  check(call(296,a,tx,0,0,0,0) == -14);
  tx[0].control = tx[0].capacity = 0;
  check(call(296,a,tx,0,0,0,0) == 1);
  check(call(297,b,rx,0,0,0,0) == 1 && ch == 'C' && rx[0].capacity == 0);
  check(call(374,a,tx,2,0,0,0) == 2 && tx[0].transferred == 1 && tx[1].transferred == 1);
  check(call(365,b,rx,2,64,0,0) == 2 && rx[0].transferred == 1 && rx[1].transferred == 1);
  check(call(417,b,rx,1,64,0,0) == -11);
  check(call(293,a,1,0,0,0,0) == 0);
  print("ifreq 32 stream ABC mmsg 2\n");
  int bad = datagrams();
  if (bad) return bad;
  return socket_options();
}
