#include "guest.h"

static int test(void) {
  check(call(199,0,0,0,0,0,0) == call(201,0,0,0,0,0,0));
  check(call(200,0,0,0,0,0,0) == call(202,0,0,0,0,0,0));
  check(call(220,1,4096,0,0,0,0) == -22);
  word status, info[33];
  int pid = call(120,17,0,0,0,0,0);
  if (!pid) return 37;
  check(pid > 0 && call(114,pid,&status,0,0,0,0) == pid && status == (37 << 8));
  static volatile word shared;
  pid = call(190,0,0,0,0,0,0);
  if (!pid) {
    shared = 7;
    call(1,42,0,0,0,0,0);
    __builtin_unreachable();
  }
  check(shared == 7);
  info[32] = 99;
  check(pid > 0 && call(280,1,pid,info,4,0,0) == 0);
  check(info[0] == 17 && info[2] == 1 && info[3] == (word)pid && info[5] == 42 && info[32] == 99);
  check(call(114,pid,&status,0,0,0,0) == -10);
  pid = call(2,0,0,0,0,0,0);
  if (!pid) {
    const char *args[] = {"time",0};
    call(11,"./time",args,0,0,0,0);
    return 127;
  }
  check(pid > 0 && call(114,pid,&status,0,0,0,0) == pid && !status);
  pid = call(190,0,0,0,0,0,0);
  if (!pid) {
    const char *args[] = {"time",0};
    call(11,"./time",args,0,0,0,0);
    call(1,127,0,0,0,0,0);
    __builtin_unreachable();
  }
  check(pid > 0 && call(114,pid,&status,0,0,0,0) == pid && !status);
  // A signal to a process group reaches every process of it.
  int first = call(2,0,0,0,0,0,0);
  if (!first) {
    call(29,0,0,0,0,0,0);
    return 1;
  }
  int second = call(2,0,0,0,0,0,0);
  if (!second) {
    call(29,0,0,0,0,0,0);
    return 1;
  }
  check(first > 0 && second > 0 && call(57,first,first,0,0,0,0) == 0 && call(57,second,first,0,0,0,0) == 0);
  check(call(37,0,0,0,0,0,0) == 0 && call(37,-first,0,0,0,0,0) == 0 && call(37,-first - 100000,0,0,0,0,0) == -3);
  check(call(37,-1,0,0,0,0,0) == 0 && call(37,-first - 100000,65,0,0,0,0) == -3 && call(37,0,65,0,0,0,0) == -22);
  check(call(37,-first,15,0,0,0,0) == 0);
  check(call(114,first,&status,0,0,0,0) == first && status == 15);
  check(call(114,second,&status,0,0,0,0) == second && status == 15);
  check(call(37,-first,0,0,0,0,0) == -3);
  print("clone 37 vfork 42 fork exec 0\n");
  info[18] = 87;
  check(call(77,0,info,0,0,0,0) == 0 && info[1] < 1000000 && info[18] == 87);
  check(call(77,-1,-4,0,0,0,0) == -14);
  info[4] = 99;
  check((word)call(43,info,0,0,0,0,0) < (word)-4095 && info[4] == 99);
  check(call(172,15,"probe",0,0,0,0) == 0);
  check(call(172,16,info,0,0,0,0) == 0 && info[0] == 0x626f7270);
  int fd = call(385,"probe",1,0,0,0,0);
  check(fd >= 0 && call(6,fd,0,0,0,0,0) == 0);
  word head, size;
  check(call(339,0,&head,&size,0,0,0) == 0 && size == 12);
  check(call(384,&head,4,0,0,0,0) == 4);
  check(call(0xf0005,1234,0,0,0,0,0) == 0);
  word tls;
  asm volatile("mrc p15, 0, %0, c13, c0, 3" : "=r"(tls));
  check(tls == 1234);
  check(call(0xf0006,0,0,0,0,0,0) == -38);
  print("get_tls ENOSYS\n");
  int me = call(20,0,0,0,0,0,0);
  pid = call(2,0,0,0,0,0,0);
  if (!pid) {
    if (call(64,0,0,0,0,0,0) != me) return 4;
    if (call(57,0,0,0,0,0,0) != 0 || call(57,0,-1,0,0,0,0) != -22 || call(57,0x7ffffff,0,0,0,0,0) != -3) return 5;
    return 3;
  }
  check(pid > 0 && call(114,pid,&status,0,0,0,0) == pid && status == (3 << 8));
  int mask = call(60,077,0,0,0,0,0);
  check(call(60,mask,0,0,0,0,0) == 077);
  check(call(136,0xffffffff,0,0,0,0,0) == 0 && call(136,0,0,0,0,0,0) == 0);
  info[16] = 77;
  check(call(116,info,0,0,0,0,0) == 0 && info[4] > 0 && info[5] <= info[4] && (info[10] & 0xffff) >= 1 && info[13] >= 1 && info[16] == 77);
  // The 16-bit forms take 0xffff for -1, which leaves the identifier as it is.
  int uid = call(199,0,0,0,0,0,0), gid = call(200,0,0,0,0,0,0);
  word ids[3];
  check(call(213,uid,0,0,0,0,0) == 0 && call(214,gid,0,0,0,0,0) == 0 && call(23,uid,0,0,0,0,0) == 0 && call(46,gid,0,0,0,0,0) == 0);
  check(call(203,-1,-1,0,0,0,0) == 0 && call(204,-1,-1,0,0,0,0) == 0 && call(70,0xffff,0xffff,0,0,0,0) == 0 && call(71,0xffff,0xffff,0,0,0,0) == 0);
  check(call(208,-1,-1,-1,0,0,0) == 0 && call(210,-1,-1,-1,0,0,0) == 0 && call(164,0xffff,0xffff,0xffff,0,0,0) == 0 && call(170,0xffff,0xffff,0xffff,0,0,0) == 0);
  check(call(209,ids,ids+1,ids+2,0,0,0) == 0 && ids[0] == (word)uid && ids[1] == (word)uid && ids[2] == (word)uid);
  check(call(211,ids,ids+1,ids+2,0,0,0) == 0 && ids[0] == (word)gid && ids[1] == (word)gid && ids[2] == (word)gid);
  check(call(215,-1,0,0,0,0,0) == uid && call(216,-1,0,0,0,0,0) == gid && call(138,0xffff,0,0,0,0,0) == uid && call(139,0xffff,0,0,0,0,0) == gid);
  check(call(205,0,0,0,0,0,0) >= 0);
  word cpus[3] = {0, 0, 99};
  check(call(242,0,8,cpus,0,0,0) == 8 && cpus[0] && cpus[2] == 99);
  cpus[1] = 99;
  check(call(242,0,4,cpus,0,0,0) == 4 && cpus[0] && cpus[1] == 99);
  check(call(242,0,2,cpus,0,0,0) == -22 && call(242,0,6,cpus,0,0,0) == -22);
  print("ids robust 12 random 4 tls 1234\n");
  return 0;
}
