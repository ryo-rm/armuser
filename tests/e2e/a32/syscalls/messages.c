#include "guest.h"

enum { SO_RCVTIMEO = 20, SO_RCVTIMEO_NEW = 66 };
struct message {
  word name, length, vector, count, control, capacity, flags, transferred;
};
struct local {
  unsigned short family;
  char path[16];
};
struct rights {
  word length, level, type;
  int fd;
};

static int equal(const char *a, const char *b, word n) {
  for (word i = 0; i < n; ++i)
    if (a[i] != b[i]) return 0;
  return 1;
}

static int test(void) {
  int pair[2], passed[2], got = 0;
  char buf[32];
  check(call(288,1,2,0,pair,0,0) == 0);
  word out[4] = {(word) "ab", 2, (word) "cd", 2};
  word in[4] = {(word) buf, 1, (word) (buf + 1), 8};
  struct message send = {0, 0, (word) out, 2, 0, 0, 0, 0};
  struct message take = {0, 0, (word) in, 2, 0, 0, 77, 0};
  check(call(296,pair[0],&send,0,0,0,0) == 4);
  check(call(297,pair[1],&take,0,0,0,0) == 4 && take.flags == 0 && equal(buf, "abcd", 4));
  check(call(290,pair[0],"first",5,0,0,0) == 5);
  check(call(4,pair[0],"second",6,0,0,0) == 6);
  check(call(292,pair[1],buf,3,0x20,0,0) == 5);
  check(call(145,pair[1],in,2,0,0,0) == 6 && equal(buf, "second", 6));
  check(call(359,passed,0,0,0,0,0) == 0);
  struct rights control = {16, 1, 1, passed[1]};
  send.control = (word) &control;
  send.capacity = 16;
  check(call(296,pair[0],&send,0,0,0,0) == 4);
  struct rights received = {0, 0, 0, -1};
  take.control = (word) &received;
  take.capacity = 16;
  check(call(297,pair[1],&take,0,0,0,0) == 4 && take.capacity == 16 && received.length == 16 && received.type == 1);
  check(call(4,received.fd,"x",1,0,0,0) == 1 && call(3,passed[0],buf,8,0,0,0) == 1 && buf[0] == 'x');
  struct message many[2] = {{0, 0, (word) out, 1, 0, 0, 0, 0}, {0, 0, (word) out, 2, 0, 0, 0, 0}};
  check(call(374,pair[0],many,2,0,0,0) == 2 && many[0].transferred == 2 && many[1].transferred == 4);
  many[0].vector = many[1].vector = (word) in;
  many[0].count = many[1].count = 2;
  many[0].transferred = many[1].transferred = 0;
  check(call(365,pair[1],many,2,0x40,0,0) == 2 && many[0].transferred == 2 && many[1].transferred == 4);
  int narrow[2] = {0, 10000}, back[2] = {9, 9};
  word length = sizeof back;
  check(call(294,pair[1],1,SO_RCVTIMEO,narrow,sizeof narrow,0) == 0);
  check(call(292,pair[1],buf,8,0,0,0) == -11);
  check(call(295,pair[1],1,SO_RCVTIMEO,back,&length,0) == 0 && length == 8 && back[0] == 0 && back[1] >= 10000);
  long long wider[2] = {0, 20000}, again[2] = {9, 9};
  check(call(294,pair[1],1,SO_RCVTIMEO_NEW,wider,sizeof wider,0) == 0);
  check(call(292,pair[1],buf,8,0,0,0) == -11);
  length = sizeof again;
  check(call(295,pair[1],1,SO_RCVTIMEO_NEW,again,&length,0) == 0 && length == 16 && again[0] == 0 && again[1] >= 20000);
  struct local name = {1, "\0messages32"};
  int server = call(281,1,5,0,0,0,0), client = call(281,1,5,0,0,0,0);
  check(call(282,server,&name,13,0,0,0) == 0 && call(284,server,1,0,0,0,0) == 0);
  check(call(283,client,&name,13,0,0,0) == 0);
  got = call(285,server,0,0,0,0,0);
  check(got >= 0 && call(4,client,"hi",2,0,0,0) == 2 && call(3,got,buf,8,0,0,0) == 2);
  print("messages of 32 bits ok\n");
  return 0;
}
