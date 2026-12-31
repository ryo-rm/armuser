#include "sys.h"
enum { P = 4096, NR_memfd = 279, NR_ftrunc = 46 };
static int bss[3000];
static volatile int data[3000] = {5};
static char st[65536] __attribute__((aligned(16)));
static volatile u32 tid, go, go2;
static volatile int *low;
static void th(void *a) {
  double d = 1.5;
  __asm__ volatile("fmov d9, %d0" ::"w"(d) : "d9");
  int local = 41;
  go2 = 1;
  sys(NR_futex, &go2, 1, 1);
  while (!go)
    sys(NR_futex, &go, 0, 0, 0);
  double e;
  __asm__ volatile("fmov %d0, d9" : "=w"(e));
  yes("thread keeps registers", e == 1.5 && *(volatile int *)&local == 41);
  show("thread sees low", *low);
  *low = 99;
}
static long wait_for(long pid) {
  int s = 0;
  sys(NR_wait4, pid, &s, 0, 0);
  return s;
}
int main(int argc, char **argv, char **envp) {
  if (argc > 1) {
    show("exec argc", argc);
    show("exec data", data[0]);
    long fd = sys(NR_memfd, "q", 0);
    sys(NR_ftrunc, fd, P);
    show("again", sys(NR_mmap, 12 << 20, P, 3, 1, fd, 0) == 12 << 20);
    return 3;
  }
  long b = (sys(NR_brk, 0) + P - 1) & -P;
  sys(NR_brk, b + 8 * P);
  *(volatile int *)(b + 7 * P) = 77;
  bss[2999] = 3;
  data[2999] = 4;
  long ro = sys(NR_mmap, 0, P, 3, 0x22, -1, 0);
  *(volatile int *)ro = 11;
  sys(NR_mprotect, ro, P, 1);
  long fd = sys(NR_memfd, "p", 0);
  sys(NR_ftrunc, fd, 4 * P);
  tid = 1;
  start_thread(st + sizeof st, (u32 *)&tid, th, 0);
  while (!go2)
    sys(NR_futex, &go2, 0, 0, 0);
  u32 fp = 0x01000000;
  __asm__ volatile("msr fpcr, %0" ::"r"((u64)fp));
  low = (int *)sys(NR_mmap, 16 << 20, P, 3, 1, fd, 0);
  u64 fq;
  __asm__ volatile("mrs %0, fpcr" : "=r"(fq));
  yes("fpcr", fq == fp);
  *low = 21;
  show("bss", bss[2999]);
  show("data", data[2999]);
  show("heap", *(volatile int *)(b + 7 * P));
  show("ro", *(volatile int *)ro);
  go = 1;
  sys(NR_futex, &go, 1, 1);
  join_thread((u32 *)&tid);
  show("low", *low);
  long pm = sys(NR_mmap, 20 << 20, 3 * P, 3, 0x22, -1, 0);
  *(volatile int *)pm = 1;
  *(volatile int *)(pm + 2 * P) = 3;
  long mv = sys(NR_mremap, pm, 3 * P, 3 * P, 3, 24 << 20);
  long pid = sys(NR_clone, SIGCHLD, 0, 0, 0, 0);
  if (!pid) {
    *(volatile int *)mv = 50;
    *low = 60;
    bss[0] = 8;
    int ok = *(volatile int *)(mv + 2 * P) == 3 && *(volatile int *)(b + 7 * P) == 77 && *(volatile int *)ro == 11 &&
             !*(volatile int *)(mv + P);
    sys(NR_brk, b + 20 * P);
    *(volatile int *)(b + 19 * P) = 5;
    quit(ok ? 0 : 1);
  }
  show("child", wait_for(pid));
  show("private", *(volatile int *)mv);
  show("shared", *low);
  show("bss0", bss[0]);
  sys(NR_munmap, low, P);

  pid = sys(NR_clone, 0x4100 | SIGCHLD, 0, 0, 0, 0);
  if (!pid) {
    volatile int *l = (int *)sys(NR_mmap, 28 << 20, P, 3, 1, fd, P);
    *l = 5;
    data[1] = 66;
    char *a[] = {argv[0], "x", 0};
    sys(NR_execve, "/bin/lowswitch", a, envp);
    quit(9);
  }
  show("vfork child", wait_for(pid));
  show("data1", data[1]);
  show("vfork map", *(volatile int *)(28 << 20));
  show("low heap", *(volatile int *)(b + 7 * P));
  show("write ro", sys(NR_pread64, sys(NR_openat, AT_FDCWD, "/file.txt", 0), ro, 1, 0));
  return 0;
}
