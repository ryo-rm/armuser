#include "guest.h"

static int paths(void);

static int same(const char *a, const char *b, word n) {
  for (word i = 0; i < n; ++i)
    if (a[i] != b[i]) return 0;
  return 1;
}

static int test(void) {
  const char *path = "probe";
  word buf[64];
  int fd = call(322,-100,path,0302,0600,0,0);
  check(fd >= 0);
  check(call(33,path,0,0,0,0,0) == 0);
  check(call(334,-100,path,0,0,0,0) == 0);
  check(call(4,fd,"ab",2,0,0,0) == 2);
  check(call(181,fd,"xy",2,-1,2,0) == 2);
  check(call(19,fd,0,2,0,0,0) == 4);
  wide offset;
  check(call(140,fd,0,1,&offset,0,0) == 0 && offset == 1);
  check(call(193,path,-1,9,0,0,0) == 0);
  check(call(19,fd,0,2,0,0,0) == 9);
  check(call(194,fd,-1,6,0,0,0) == 0);
  check(call(194,fd,0,-1,-1,0,0) == -22);
  check(call(225,fd,-1,0,0,6,0) == 0);
  check(call(270,fd,0,0,0,6,0) == 0);
  check(call(270,fd,99,0,0,6,0) == -22);
  check(call(341,fd,2,0,0,6,0) == 0);
  check(call(352,fd,0,6,0,4,0) == 0);
  check(call(352,fd,0,0,0,-1,-1) == -22);
  check(call(196,path,buf,0,0,0,0) == 0 && buf[12] == 10);
  check(call(197,fd,buf,0,0,0,0) == 0 && buf[12] == 10);
  check(call(327,-100,path,buf,0,0,0) == 0 && buf[12] == 10);
  check(call(397,-100,path,0,0x200,buf,0) == 0 && buf[10] == 10);
  print("size 10\n");
  buf[16] = 123;
  check(call(99,path,buf,0,0,0,0) == 0 && buf[1] && buf[16] == 123);
  check(call(100,fd,buf,0,0,0,0) == 0 && buf[9] && buf[16] == 123);
  buf[21] = 456;
  check(call(266,path,84,buf,0,0,0) == 0 && buf[14] && buf[21] == 456);
  check(call(267,fd,84,buf,0,0,0) == 0 && buf[1] && buf[21] == 456);
  check(call(267,fd,-1,buf,0,0,0) == -22);
  check(call(100,fd,-4,0,0,0,0) == -14);
  check(call(191,7,buf,0,0,0,0) == 0 && buf[0] <= buf[1]);
  check(call(369,0,7,0,buf+2,0,0) == 0 && buf[2] == buf[0]);
  // Some kernels omit the obsolete getrlimit entry.
  int legacy = call(76,7,buf,0,0,0,0);
  if (legacy == -38) print("getrlimit ENOSYS\n");
  else check(legacy == 0 && buf[0] == buf[2]);
  check(call(54,fd,0x5451,0,0,0,0) == 0);
  check(call(221,fd,1,0,0,0,0) == 1);
  check(call(54,fd,0x5450,0,0,0,0) == 0);
  check(call(54,fd,0x5421,-4,0,0,0) == -14);
  check(call(6,fd,0,0,0,0,0) == 0);
  check(call(328,-100,path,0,0,0,0) == 0);
  check(call(10,path,0,0,0,0,0) == -2);
  print("statfs limits ioctl ok\n");
  return paths();
}

static int paths(void) {
  char out[64], here[256], there[256];
  word buf[64], first[64], times[4];
  wide from = 0, to = 0;
  check(call(39,"dir",0700,0,0,0,0) == 0);
  check(call(39,"dir",0700,0,0,0,0) == -17);
  check(call(323,-100,"dir/sub",0700,0,0,0) == 0);
  check(call(14,"dir/node",0100600,0,0,0,0) == 0);
  check(call(324,-100,"dir/node2",0100600,0,0,0) == 0);
  int fd = call(322,-100,"dir/f",0302,0600,0,0);
  check(fd >= 0 && call(4,fd,"hello",5,0,0,0) == 5);
  check(call(9,"dir/f","dir/g",0,0,0,0) == 0);
  check(call(196,"dir/f",buf,0,0,0,0) == 0 && buf[5] == 2);
  check(call(330,-100,"dir/f",-100,"dir/h",0,0) == 0);
  check(call(83,"f","dir/s",0,0,0,0) == 0);
  check(call(331,"f",-100,"dir/t",0,0,0) == 0);
  out[1] = 'x';
  check(call(85,"dir/s",out,64,0,0,0) == 1 && out[0] == 'f' && out[1] == 'x');
  check(call(85,"dir/t",out,64,0,0,0) == 1 && out[0] == 'f');
  check(call(85,"dir/f",out,64,0,0,0) == -22);
  check(call(85,"dir/s",out,-1,0,0,0) == -22 && call(85,"dir/s",out,0,0,0,0) == -22);
  check(call(38,"dir/g","dir/i",0,0,0,0) == 0);
  check(call(33,"dir/g",0,0,0,0,0) == -2);
  check(call(382,-100,"dir/i",-100,"dir/j",0,0) == 0);
  check(call(382,-100,"dir/j",-100,"dir/f",1,0) == -17);
  check(call(329,-100,"dir/j",-100,"dir/k",0,0) == 0);
  check(call(15,"dir/f",0640,0,0,0,0) == 0);
  check(call(94,fd,0600,0,0,0,0) == 0);
  check(call(333,-100,"dir/f",0644,0,0,0) == 0);
  check(call(196,"dir/f",first,0,0,0,0) == 0 && (first[4] & 0777) == 0644);
  check(call(24,0,0,0,0,0,0) == call(199,0,0,0,0,0,0) && call(47,0,0,0,0,0,0) == call(200,0,0,0,0,0,0));
  check(call(49,0,0,0,0,0,0) == call(201,0,0,0,0,0,0) && call(50,0,0,0,0,0,0) == call(202,0,0,0,0,0,0));
  // A 16-bit identifier of 0xffff leaves the field as it is.
  check(call(182,"dir/f",0xffff,0xffff,0,0,0) == 0);
  check(call(16,"dir/f",0xffff,0xffff,0,0,0) == 0);
  check(call(95,fd,0xffff,0xffff,0,0,0) == 0);
  check(call(212,"dir/f",-1,-1,0,0,0) == 0);
  check(call(198,"dir/f",-1,-1,0,0,0) == 0);
  check(call(207,fd,-1,-1,0,0,0) == 0);
  check(call(325,-100,"dir/f",-1,-1,0,0) == 0);
  check(call(196,"dir/f",buf,0,0,0,0) == 0 && buf[6] == first[6] && buf[7] == first[7]);
  check(call(182,"dir/f",call(24,0,0,0,0,0,0),0xffff,0,0,0) == 0);
  times[0] = 1000; times[1] = 500; times[2] = 2000; times[3] = 0;
  check(call(348,-100,"dir/f",times,0,0,0) == 0);
  times[1] = 1000000000;
  check(call(348,-100,"dir/f",times,0,0,0) == -22);
  check(call(348,-100,"dir/f",0,0,0,0) == 0);
  check(call(229,"dir/f","user.probe",out,64,0,0) == -61 && call(230,"dir/f","security.selinux",out,64,0,0) == -61);
  check(call(229,"dir/f","bogus.probe",out,64,0,0) == -95 && call(230,"dir/missing","user.probe",out,64,0,0) == -2);
  // A kernel with a vm.mmap_min_addr of 4096 maps the pages below the image, and refuses the one below them.
  check(call(192,0,4096,3,0x32,-1,0) == -1);
  check(call(192,0x1000,4096,3,0x32,-1,0) == 0x1000 && call(192,0xf000,4096,3,0x32,-1,0) == 0xf000);
  *(volatile word *)0xf000 = 7;
  check(*(volatile word *)0xf000 == 7 && *(volatile word *)0x1000 == 0);
  // The legacy lengths are signed words.
  check(call(92,"dir/f",1,0,0,0,0) == 0);
  check(call(196,"dir/f",buf,0,0,0,0) == 0 && buf[12] == 1);
  check(call(92,"dir/f",-1,0,0,0,0) == -22);
  check(call(93,fd,3,0,0,0,0) == 0);
  check(call(197,fd,buf,0,0,0,0) == 0 && buf[12] == 3);
  check(call(93,fd,-1,0,0,0,0) == -22);
  check(call(118,fd,0,0,0,0,0) == 0 && call(148,fd,0,0,0,0,0) == 0);
  check(call(118,-1,0,0,0,0,0) == -9 && call(148,-1,0,0,0,0,0) == -9);
  check(call(143,fd,2,0,0,0,0) == 0 && call(143,fd,8,0,0,0,0) == 0 && call(143,-1,2,0,0,0,0) == -9);
  check(call(93,fd,0,0,0,0,0) == 0 && call(19,fd,0,0,0,0,0) == 0 && call(4,fd,"hello",5,0,0,0) == 5);
  int copy = call(322,-100,"dir/copy",0302,0600,0,0);
  check(copy >= 0 && call(19,fd,1,0,0,0,0) == 1 && call(239,copy,fd,0,4,0,0) == 4);
  check(call(180,copy,out,4,0,0,0) == 4 && same(out,"ello",4));
  int status = call(5,"/proc/self/status",0,0,0,0,0);
  check(status >= 0 && call(239,copy,status,0,4,0,0) == -22);
  check(call(391,status,0,copy,0,4,0) == -18);
  check(call(6,status,0,0,0,0,0) == 0);
  int range = call(322,-100,"dir/range",0302,0600,0,0);
  check(range >= 0 && call(391,fd,&from,range,&to,5,1) == -22);
  check(call(391,fd,&from,range,&to,5,0) == 5 && from == 5 && to == 5);
  check(call(180,range,out,5,0,0,0) == 5 && same(out,"hello",5));
  int top = call(322,-100,".",040000,0,0,0);
  int base = call(183,here,256,0,0,0,0);
  check(top >= 0 && base > 1 && here[base - 1] == 0);
  check(call(183,there,1,0,0,0,0) == -34);
  check(call(12,"dir",0,0,0,0,0) == 0);
  int length = call(183,there,256,0,0,0,0);
  check(length >= 5 && there[length-5] == '/' && there[length-4] == 'd' && there[length-3] == 'i' && there[length-2] == 'r' && there[length-1] == 0);
  check(call(33,"f",0,0,0,0,0) == 0);
  // utimes takes microseconds (a million of them are no fraction of a second, where a million nanoseconds are one), getdents has the records with the type in their last byte, and a request of a tape drive is no request of a file.
  word stamps[4] = {1000, 500000, 2000, 250000};
  check(call(269,"f",stamps,0,0,0,0) == 0);
  stamps[3] = 1000000;
  check(call(269,"f",stamps,0,0,0,0) == -22 && call(269,"f",0,0,0,0,0) == 0);
  stamps[3] = 250000;
  check(call(269,"missing",stamps,0,0,0,0) == -2);
  int listing = call(322,-100,".",040000,0,0,0);
  static char entries[1024];
  int got = call(141,listing,entries,sizeof entries,0,0,0);
  int dot = 0, file = 0, sub = 0;
  for (int at = 0; at < got;) {
    unsigned reclen = *(unsigned short *)(entries + at + 8);
    const char *name = entries + at + 10;
    char kind = entries[at + reclen - 1];
    dot |= same(name, ".", 2) && kind == 4 && reclen == 16;
    file |= same(name, "f", 2) && kind == 8 && reclen == 16;
    sub |= same(name, "sub", 4) && kind == 4 && reclen == 16;
    at += reclen;
  }
  check(got > 0 && dot && file && sub && call(141,listing,entries,sizeof entries,0,0,0) == 0 && call(6,listing,0,0,0,0,0) == 0);
  int pair[2];
  check(call(359,pair,0,0,0,0,0) == 0 && call(54,pair[0],0x801c6d02,entries,0,0,0) == -25 && call(54,fd,0x801c6d02,entries,0,0,0) == -25);
  check(call(6,pair[0],0,0,0,0,0) == 0 && call(6,pair[1],0,0,0,0,0) == 0);
  check(call(12,"f",0,0,0,0,0) == -20 && call(12,"missing",0,0,0,0,0) == -2);
  check(call(133,fd,0,0,0,0,0) == -20 && call(133,-1,0,0,0,0,0) == -9);
  check(call(133,top,0,0,0,0,0) == 0);
  int again = call(183,there,256,0,0,0,0);
  check(again == base && same(here,there,again));
  check(call(6,top,0,0,0,0,0) == 0 && call(6,copy,0,0,0,0,0) == 0 && call(6,range,0,0,0,0,0) == 0 && call(6,fd,0,0,0,0,0) == 0);
  check(call(40,"dir",0,0,0,0,0) == -39);
  check(call(40,"dir/sub",0,0,0,0,0) == 0);
  static const char *const names[] = {"dir/node","dir/node2","dir/f","dir/h","dir/s","dir/t","dir/k","dir/copy","dir/range"};
  for (word i = 0; i < sizeof(names) / sizeof(names[0]); ++i) check(call(10,names[i],0,0,0,0,0) == 0);
  check(call(40,"dir",0,0,0,0,0) == 0);
  print("paths utimes getdents ioctl ok\n");
  return 0;
}
