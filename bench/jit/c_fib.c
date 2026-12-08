/* (c) Call-heavy recursion. */
#include "start.h"
#ifndef FIBN
#define FIBN 38
#endif
__attribute__((noinline)) static u64 fib(u64 n) { return n < 2 ? n : fib(n - 1) + fib(n - 2); }
u64 bench(void) { return fib(FIBN); }
