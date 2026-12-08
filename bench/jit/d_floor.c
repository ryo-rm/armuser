/* (d) Dispatch floor, not one of the three benchmarks: a three-instruction loop (add, subs, b.ne) that does no memory access and a branch every third instruction. */
#include "start.h"
#ifndef N
#define N 300000000UL
#endif
u64 bench(void) {
  u64 n = N, s = 0;
  __asm__ volatile("1: add %1, %1, #1\n subs %0, %0, #1\n b.ne 1b" : "+r"(n), "+r"(s) : : "cc");
  return s;
}
