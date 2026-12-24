// prctl, personality and capset: the state a process keeps about itself, and what an option or a value the kernel does not take answers.
#include "sys.h"

enum { NR_personality = 92, NR_setuid = 146, NR_execve_ = 221 };

static long ctl(long option, long a, long b) { return sys(NR_prctl, option, a, b, 0, 0); }

static void dumpable(void) {
  show("dumpable at the start", ctl(3, 0, 0));
  show("set dumpable 0", ctl(4, 0, 0));
  show("dumpable", ctl(3, 0, 0));
  show("set dumpable 2", ctl(4, 2, 0));
  show("set dumpable 1", ctl(4, 1, 0));
  show("dumpable", ctl(3, 0, 0));
}

static void flags(void) {
  show("keepcaps", ctl(7, 0, 0));
  show("set keepcaps 1", ctl(8, 1, 0));
  show("keepcaps", ctl(7, 0, 0));
  show("set keepcaps 2", ctl(8, 2, 0));
  show("set keepcaps 0", ctl(8, 0, 0));
  static u32 sub = 7;
  show("get child subreaper", ctl(37, (long)&sub, 0));
  show("child subreaper", sub);
  show("set child subreaper 0", ctl(36, 0, 0));
  show("get timer slack", ctl(30, 0, 0));
  show("set timer slack 1000", ctl(29, 1000, 0));
  show("get timer slack", ctl(30, 0, 0));
  show("set timer slack 0", ctl(29, 0, 0));
  show("get timer slack", ctl(30, 0, 0));
  show("set ptracer none", ctl(0x59616d61, 0, 0));
}

static void capabilities_(void) {
  show("capbset read 0", ctl(23, 0, 0));
  show("capbset read 63", ctl(23, 63, 0));
  show("capbset drop 63", ctl(24, 63, 0));
  show("ambient is set 0", sys(NR_prctl, 47, 1, 0, 0, 0));
  show("ambient lower 0", sys(NR_prctl, 47, 3, 0, 0, 0));
  show("ambient clear all", sys(NR_prctl, 47, 4, 0, 0, 0));
  show("ambient raise 40, not inheritable", sys(NR_prctl, 47, 2, 40, 0, 0));
  show("ambient is set 63", sys(NR_prctl, 47, 1, 63, 0, 0));
  show("ambient of an unknown operation", sys(NR_prctl, 47, 9, 0, 0, 0));
}

static void unknown(void) {
  show("option 1000", ctl(1000, 0, 0));
  show("option -1", ctl(-1, 0, 0));
  show("set seccomp with an unknown mode", ctl(22, 9, 0));
  show("set MDWE with unknown bits", ctl(65, 0x100, 0));
}

static void persona(void) {
  show_hex("personality query", (u64)sys(NR_personality, 0xffffffff));
  show_hex("personality ADDR_NO_RANDOMIZE", (u64)sys(NR_personality, 0x40000));
  show_hex("personality query", (u64)sys(NR_personality, 0xffffffff));
  show_hex("personality PER_LINUX", (u64)sys(NR_personality, 0));
}

static void unprivileged(void) {
  long pid = fork();
  if (pid == 0) {
    sys(NR_setuid, 65534);
    static u32 header[2] = { 0x20080522, 0 };
    static u32 data[6];
    show("unprivileged capset to nothing", sys(NR_capset, header, data));
    data[1] = 1;
    data[0] = 1;
    show("unprivileged capset raising", sys(NR_capset, header, data));
    show("unprivileged capbset drop", ctl(24, 1, 0));
    quit(0);
  }
  sys(NR_wait4, pid, 0, 0, 0);
}

int main(int argc, char **argv, char **envp) {
  dumpable();
  flags();
  capabilities_();
  unknown();
  persona();
  unprivileged();
  return 0;
}
