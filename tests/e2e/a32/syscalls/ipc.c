#include "guest.h"

static int test(void) {
  wide ts[] = {0,0};
  word buf;
  check(call(418,-1,&buf,4,0,ts,0) == -9);
  check(call(419,-1,&buf,4,0,ts,0) == -9);
  check(call(420,-1,&buf,1,ts,0,0) == -22);
  print("mq EBADF sem EINVAL\n");
  static word attr[9] = {0,2,4,0,0,0,0,0,91};
  int fd = call(274,"armuser-probe",0302,0600,attr,0,0);
  check(fd >= 0);
  check(call(275,"armuser-probe",0,0,0,0,0) == 0);
  static word sev[16] = {0,0,1};
  check(call(278,fd,sev,0,0,0,0) == 0);
  check(call(276,fd,"abcd",4,3,ts,0) == 0);
  check(call(279,fd,0,attr,0,0,0) == 0 && attr[1] == 2 && attr[2] == 4 && attr[3] == 1 && attr[8] == 91);
  word priority;
  check(call(277,fd,&buf,4,&priority,ts,0) == 4 && priority == 3 && buf == 0x64636261);
  check(call(418,fd,"ABCD",4,1,ts,0) == 0);
  check(call(419,fd,&buf,4,&priority,ts,0) == 4 && priority == 1 && buf == 0x44434241);
  check(call(6,fd,0,0,0,0,0) == 0);

  word ds[23], msg[] = {5,123};
  int q = call(303,0,0600,0,0,0,0);
  check(q >= 0);
  ds[22] = 55;
  int huge = call(301,q,msg,-1,04000,0,0);
  int bad = call(304,q,258,-4,0,0,0);
  int sent = call(301,q,msg,4,04000,0,0);
  int stat = call(304,q,258,ds,0,0,0);
  int set = stat ? -1 : call(304,q,257,ds,0,0,0);
  msg[1] = 0;
  int got = call(302,q,msg,4,-5,04000,0);
  check(call(304,q,256,0,0,0,0) == 0);
  check(huge == -22 && bad == -14);
  check(!sent && !stat && !set && ds[15] == 4 && ds[16] == 1 && ds[22] == 55);
  check(got == 4 && msg[0] == 5 && msg[1] == 123);

  int sem = call(299,0,1,0600,0,0,0);
  check(sem >= 0);
  ds[16] = 55;
  unsigned short op[] = {0,1,04000};
  int inc = call(298,sem,op,1,0,0,0);
  op[1] = 0xffff;
  int dec = call(312,sem,op,1,ts,0,0);
  op[1] = 0;
  int zero = call(420,sem,op,1,ts,0,0);
  stat = call(300,sem,0,258,ds,0,0);
  check(call(300,sem,0,256,0,0,0) == 0);
  check(!inc && !dec && !zero && !stat && ds[13] == 1 && ds[16] == 55);

  int id = call(307,0,4096,0600,0,0,0);
  check(id >= 0);
  ds[21] = 55;
  int addr = call(305,id,0,0,0,0,0);
  stat = call(308,id,258,ds,0,0,0);
  check(call(308,id,256,0,0,0,0) == 0);
  check((word)addr < (word)-4095 && call(306,addr,0,0,0,0,0) == 0);
  check(!stat && ds[9] == 4096 && ds[18] == 1 && ds[21] == 55);
  print("queues semaphore shared memory ok\n");
  return 0;
}
