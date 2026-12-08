/* (a) Integer loop: xorshift state, data-dependent branches, shifts, rotates and multiplies; no memory access. */
#include "start.h"
#ifndef N
#define N 60000000UL
#endif
u64 bench(void) {
  u64 x = 88172645463325252UL, s = 0;
  for (u64 i = 0; i < N; i++) {
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    if (x & 1) s += x;
    else s ^= i * 3;
    if ((x & 6) == 2) s = (s << 1) | (s >> 63);
    else if ((x & 6) == 4) s -= i;
  }
  return s;
}
