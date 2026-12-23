#include "guest.h"

static int test(void) {
  word pipefd[2];
  check(call(42,pipefd,0,0,0,0,0) == 0);
  int fd = call(41,pipefd[0],0,0,0,0,0);
  check(fd >= 0 && fd < 32);
  check(call(63,fd,fd,0,0,0,0) == fd);
  check(call(63,fd,20,0,0,0,0) == 20);
  check(call(358,fd,21,0,0,0,0) == 21);
  check(call(4,pipefd[1],"x",1,0,0,0) == 1);
  check(call(359,pipefd,0,0,0,0,0) == 0);
  check(call(359,-4,0,0,0,0,0) == -14);
  word set[2] = {1u << fd, 42};
  word ts[5] = {0,0,0,0,99};
  word args[] = {fd+1,(word)set,0,0,(word)ts};
  int legacy = call(82,args,0,0,0,0,0);
  if (legacy == -38) print("select ENOSYS\n");
  else check(legacy == 1);
  check(call(142,fd+1,set,0,0,ts,0) == 1 && set[1] == 42);
  wide mask = 0;
  word sig[] = {(word)&mask,8};
  check(call(335,fd+1,set,0,0,ts,sig) == 1);
  check(call(413,fd+1,set,0,0,ts,sig) == 1 && set[0] == (1u << fd));
  word pollfd[] = {fd,1};
  check(call(168,pollfd,1,0,0,0,0) == 1 && pollfd[1] == 65537);
  check(call(168,pollfd,-1,0,0,0,0) == -22);
  ts[2] = 77;
  check(call(336,pollfd,1,ts,0,0,0) == 1 && ts[2] == 77);
  ts[2] = 0;
  check(call(414,pollfd,1,ts,0,0,0) == 1 && ts[4] == 99);
  print("pipe ready 1\n");

  check(call(250,0,0,0,0,0,0) == -22);
  int ep = call(250,1,0,0,0,0,0);
  check(ep >= 0 && call(357,0,0,0,0,0,0) >= 0);
  int event = call(351,1,0,0,0,0,0);
  check(event >= 0 && call(356,1,0,0,0,0,0) >= 0);
  word ev[8] = {1,0,123,456};
  check(call(251,ep,1,event,ev,0,0) == 0);
  ev[2] = 789;
  check(call(251,ep,1,fd,ev,0,0) == 0);
  check(call(252,ep,ev,2,0,0,0) == 2);
  check(ev[0] == 1 && ev[4] == 1 && ev[2]+ev[6] == 912 && ev[3] == 456 && ev[7] == 456);
  check(call(346,ep,ev,2,0,&mask,8) == 2);
  check(call(441,ep,ev,2,ts,&mask,8) == 2);
  check(call(441,ep,ev,2,-4,0,0) == -14);
  ts[2] = 1000000000;
  check(call(441,ep,ev,2,ts,0,0) == -22);
  ts[2] = 0;
  print("epoll 2 stride 16\n");

  check(call(349,-1,&mask,8,0,0,0) >= 0);
  check(call(355,-1,&mask,8,0,0,0) >= 0);
  int t = call(350,1,0,0,0,0,0);
  check(t >= 0);
  word saved[9];
  saved[4] = 77;
  check(call(353,t,0,ts,saved,0,0) == 0 && saved[4] == 77);
  check(call(354,t,saved,0,0,0,0) == 0 && saved[3] == 0 && saved[4] == 77);
  wide pair[4] = {0,0,0,0};
  saved[8] = 99;
  check(call(411,t,0,pair,saved,0,0) == 0 && saved[8] == 99);
  check(call(410,t,saved,0,0,0,0) == 0 && saved[7] == 0 && saved[8] == 99);
  print("signal and timer descriptors ok\n");
  return 0;
}
