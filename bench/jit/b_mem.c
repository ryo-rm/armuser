/* (b) Load/store heavy: build a permutation chain in memory, copy blocks around it, and walk the chain with dependent loads. */
#include "start.h"
#ifndef ROUNDS
#define ROUNDS 200
#endif
enum { M = 1 << 18 }; /* 2 MiB of u64 per array */
u64 bench(void) {
  volatile u64 *a = DATA, *b = DATA + M;
  u64 s = 0;
  for (u64 i = 0; i < M; i++) a[i] = (i * 5 + 1) & (M - 1);
  for (int r = 0; r < ROUNDS; r++) {
    for (u64 i = 0; i < M; i++) b[i] = a[i] + (u64)r;
    for (u64 i = 0; i < M; i++) a[i] = (b[i] - (u64)r) ^ (i & 0);
    u64 p = 0;
    for (u64 i = 0; i < M; i++) { p = a[p]; s += p; }
  }
  return s;
}
