/* The guest of the core file tests (tests/e2e/core): it maps a page, writes known words to it and to its stack, and dies of SIGSEGV in crash_here,
   called by outer from _start, with known values in x20 and x21. It has no C library: system calls are made directly. Built with frame pointers
   and debug information, so that a debugger finds the chain of calls and the local variables in the core. */
#define CORE_STACK_WORD 0x5afec0de5afec0deul
#define CORE_PAGE_WORD 0xfeedfacecafebeeful
#define CORE_X20 0x0123456789abcdeful

static long sys6(long n, long a, long b, long c, long d, long e, long f) {
  register long x8 __asm__("x8") = n;
  register long x0 __asm__("x0") = a;
  register long x1 __asm__("x1") = b;
  register long x2 __asm__("x2") = c;
  register long x3 __asm__("x3") = d;
  register long x4 __asm__("x4") = e;
  register long x5 __asm__("x5") = f;
  __asm__ volatile("svc #0" : "+r"(x0) : "r"(x8), "r"(x1), "r"(x2), "r"(x3), "r"(x4), "r"(x5) : "memory");
  return x0;
}

/* A page that is mapped and never touched: a core holds it without contents. */
volatile unsigned long *untouched;

__attribute__((noinline)) void crash_here(volatile unsigned long *page) {
  volatile unsigned long local = CORE_STACK_WORD;
  page[0] = CORE_PAGE_WORD;
  register unsigned long x20 __asm__("x20") = CORE_X20;
  register volatile unsigned long *x21 __asm__("x21") = page;
  register volatile unsigned long *x22 __asm__("x22") = &local;
  /* A store to address 8, below the memory of every process: SIGSEGV. */
  __asm__ volatile("str xzr, [%3]" : : "r"(x20), "r"(x21), "r"(x22), "r"(8ul) : "memory");
}

__attribute__((noinline)) void outer(void) {
  /* mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0) */
  volatile unsigned long *page = (volatile unsigned long *) sys6(222, 0, 4096, 3, 0x22, -1, 0);
  untouched = (volatile unsigned long *) sys6(222, 0, 1 << 20, 3, 0x22, -1, 0);
  crash_here(page);
}

void _start(void) {
  outer();
  sys6(93, 0, 0, 0, 0, 0, 0);
}
