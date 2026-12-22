#include "guest.h"

static int test(void) {
  word ts[5];
  ts[2] = 42;
  check(call(78,ts,0,0,0,0,0) == 0 && ts[1] < 1000000 && ts[2] == 42);
  check(call(264,1,ts,0,0,0,0) == 0 && ts[1] < 1000000000 && ts[2] == 42);
  ts[4] = 88;
  check(call(406,1,ts,0,0,0,0) == 0 && ts[2] < 1000000000 && ts[4] == 88);
  check(call(423,0,ts,0,0,0,0) == 0 && ts[2] < 1000000000 && ts[4] == 88);
  wide pair[] = {0,0,0,0};
  check(call(408,-1,pair,0,0,0,0) == -22);
  check(call(409,-1,0,pair,0,0,0) == -22);
  check(call(412,-100,"missing",pair,0,0,0) == -2);
  word timer[] = {0,0,60,0,55};
  check(call(104,0,timer,ts,0,0,0) == 0 && ts[2] == 0 && ts[4] == 88);
  check(call(105,0,ts,0,0,0,0) == 0 && ts[2] > 0 && ts[2] <= 60 && ts[4] == 88);
  timer[2] = 0;
  check(call(104,0,timer,0,0,0,0) == 0);
  check(call(162,timer,0,0,0,0,0) == 0);
  timer[1] = 1000000000;
  check(call(162,timer,0,0,0,0,0) == -22);
  check(call(104,0,timer,0,0,0,0) == -22);
  check(call(105,0,-4,0,0,0,0) == -14);
  timer[1] = 1000000;
  check(call(265,1,0,timer,0,0,0) == 0 && call(265,0,0,timer,0,0,0) == 0 && call(265,1,1,timer,0,0,0) == 0);
  check(call(265,99,0,timer,0,0,0) == -22 && call(265,1,0,0,0,0,0) == -14);
  timer[1] = 1000000000;
  check(call(265,1,0,timer,0,0,0) == -22);
  wide stamp[] = {0,1000000};
  check(call(407,1,0,stamp,0,0,0) == 0 && call(407,1,1,stamp,0,0,0) == 0);
  print("clocks ok invalid timer EINVAL\n");
  return 0;
}
