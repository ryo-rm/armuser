#include "guest.h"

static volatile word seen;
static char stack[16384] __attribute__((aligned(8)));

static void handler(int sig, word *info, word *uc) {
  word sp = (word)&sig;
  if (sig == 10 && info[0] == 10 && (word)uc == (word)info + 128 &&
      sp >= (word)stack && sp < (word)(stack + sizeof(stack)) &&
      uc[2] == (word)stack && uc[4] == sizeof(stack) && uc[21] && uc[23] &&
      (uc[24] & 31) == 16 && uc[58] == 0x56465001 && uc[59] == 288 &&
      uc[60] == 123 && uc[61] == 456 && uc[130] == 0)
    seen = 1;
}

static volatile word faults, fault_code, fault_addr;

static void segv(int sig, word *info, word *uc) {
  if (sig == 11 && info[0] == 11) {
    faults = faults + 1;
    fault_code = info[2];
    fault_addr = info[3];
    uc[23] += 4;
  }
}

static word swap_word(word where, word value) {
  register word out asm("r1");
  register word data asm("r2") = value;
  register word at asm("r3") = where;
  asm volatile(".inst 0xe1031092" : "=r"(out) : "r"(data), "r"(at) : "memory");
  return out;
}

static word swap_byte(word where, word value) {
  register word out asm("r1");
  register word data asm("r2") = value;
  register word at asm("r3") = where;
  asm volatile(".inst 0xe1431092" : "=r"(out) : "r"(data), "r"(at) : "memory");
  return out;
}

static int test(void) {
  word alt[] = {(word)stack, 0, sizeof(stack)};
  word action[] = {(word)handler, 0x08000004, 0, 0, 0};
  check(call(186,alt,0,0,0,0,0) == 0);
  check(call(174,10,action,0,8,0,0) == 0);
  int pid = call(20,0,0,0,0,0,0);
  asm volatile("vmov d0, %0, %1" :: "r"(123), "r"(456) : "d0");
  check(call(37,pid,10,0,0,0,0) == 0);
  check(seen == 1);
  print("ucontext 128 vfp 232 size 288 d0 123 456\n");
  // The 32-bit siginfo has its union at byte 12.
  word set[2] = {1 << 9, 0}, old[2], si[33], ts[2] = {0, 0}, queued[32] = {10, 0, (word)-1, pid, call(199,0,0,0,0,0,0), 0x1234};
  wide ts64[2] = {0, 0};
  check(call(175,0,set,old,8,0,0) == 0);
  si[32] = 99;
  check(call(37,pid,10,0,0,0,0) == 0);
  check(call(177,set,si,ts,8,0,0) == 10 && si[0] == 10 && si[2] == 0 && si[3] == (word)pid && si[4] == (word)call(199,0,0,0,0,0,0) && si[32] == 99);
  check(call(177,set,si,ts,8,0,0) == -11 && call(177,set,si,ts,4,0,0) == -22);
  check(call(178,pid,10,queued,0,0,0) == 0);
  check(call(177,set,si,ts,8,0,0) == 10 && si[2] == (word)-1 && si[3] == (word)pid && si[5] == 0x1234 && si[32] == 99);
  check(call(363,pid,pid,10,queued,0,0) == 0);
  check(call(177,set,0,ts,8,0,0) == 10);
  check(call(37,pid,10,0,0,0,0) == 0);
  check(call(421,set,si,ts64,8,0,0) == 10 && si[0] == 10 && si[3] == (word)pid && si[32] == 99);
  check(call(421,set,si,ts64,8,0,0) == -11);
  check(call(175,2,old,0,8,0,0) == 0);
  print("sigtimedwait sigqueueinfo ok\n");
  // A kernel with abi.swp = 1 executes SWP and SWPB. Their faults are SIGSEGV with SEGV_ACCERR and change nothing.
  word cell = 7;
  word segv_action[] = {(word)segv, 0x08000004, 0, 0, 0};
  check(call(174,11,segv_action,0,8,0,0) == 0);
  register word out asm("r1") = 99;
  register word value asm("r2") = 5;
  register word where asm("r3") = (word)&cell;
  asm volatile(".inst 0xe1031092" : "+r"(out) : "r"(value), "r"(where) : "memory");
  check(out == 7 && cell == 5 && faults == 0);
  cell = 0x11223344;
  asm volatile(".inst 0xe1431092" : "+r"(out) : "r"(value), "r"(where) : "memory");
  check(out == 0x44 && cell == 0x11223305 && faults == 0);
  out = 99;
  where = (word)&cell + 1;
  asm volatile(".inst 0xe1031092" : "+r"(out) : "r"(value), "r"(where) : "memory");
  check(faults == 1 && fault_code == 2 && fault_addr == where && out == 99 && cell == 0x11223305);
  where = 16;
  asm volatile(".inst 0xe1031092" : "+r"(out) : "r"(value), "r"(where) : "memory");
  check(faults == 2 && fault_code == 2 && fault_addr == 16 && out == 99);
  where = (word)_start;
  asm volatile(".inst 0xe1431092" : "+r"(out) : "r"(value), "r"(where) : "memory");
  check(faults == 3 && fault_code == 2 && fault_addr == (word)_start && out == 99);
  // The first access to a page of a lazy area: the instruction runs again with the page mapped.
  volatile word *lazy = (volatile word *)call(192,0,4 << 20,3,0x22,-1,0);
  check((word)lazy < (word)-4096);
  check(swap_word((word)(lazy + 1024), 5) == 0 && lazy[1024] == 5 && faults == 3);
  check(swap_byte((word)(lazy + 2048) + 1, 5) == 0 && lazy[2048] == 0x500 && faults == 3);
  print("swp swpb ok\n");
  return 0;
}
