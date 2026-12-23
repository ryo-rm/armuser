void _start(void) {
  unsigned counts[256];
  for (unsigned i = 0; i < 256; ++i)
    counts[i] = 0;
  unsigned sample = 1;
  for (unsigned i = 0; i < 16000000; ++i) {
    sample = sample * 1664525u + 1013904223u;
    ++counts[sample >> 24];
  }
  register unsigned fd asm("r0") = 1;
  register unsigned *buf asm("r1") = counts;
  register unsigned size asm("r2") = sizeof(counts);
  asm volatile("mov r7, #4\nsvc #0\nmov r0, #0\nmov r7, #1\nsvc #0" : : "r"(fd), "r"(buf), "r"(size) : "memory");
  __builtin_unreachable();
}
