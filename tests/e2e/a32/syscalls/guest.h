// Freestanding so the test controls which ABI and syscall numbers are exercised.
typedef unsigned word;
typedef unsigned long long wide;

// Each guest is a single translation unit. Volatile stores keep the compiler
// from replacing these loops with calls back into the same functions.
void *memset(void *dst, int value, __SIZE_TYPE__ n) {
  volatile unsigned char *out = dst;
  for (__SIZE_TYPE__ i = 0; i < n; ++i) out[i] = (unsigned char)value;
  return dst;
}

void *memcpy(void *dst, const void *src, __SIZE_TYPE__ n) {
  volatile unsigned char *out = dst;
  const unsigned char *in = src;
  for (__SIZE_TYPE__ i = 0; i < n; ++i) out[i] = in[i];
  return dst;
}

static inline int invoke(word nr, word a, word b, word c, word d, word e, word f) {
  register word r0 asm("r0") = a;
  register word r1 asm("r1") = b;
  register word r2 asm("r2") = c;
  register word r3 asm("r3") = d;
  register word r4 asm("r4") = e;
  register word r5 asm("r5") = f;
  register word r7 asm("r7") = nr;
  asm volatile("svc 0" : "+r"(r0) : "r"(r1), "r"(r2), "r"(r3), "r"(r4), "r"(r5), "r"(r7) : "memory", "cc");
  return (int)r0;
}
#define call(n,a,b,c,d,e,f) invoke(n,(word)(a),(word)(b),(word)(c),(word)(d),(word)(e),(word)(f))
#define print(s) call(4,1,s,sizeof(s)-1,0,0,0)
#define check(expr) do { if (!(expr)) { print("failed " #expr "\n"); return __LINE__; } } while (0)
static int test(void);
void _start(void) {
  int status = test();
  call(1,status,0,0,0,0,0);
  __builtin_unreachable();
}
