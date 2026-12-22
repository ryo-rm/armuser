typedef unsigned int u32;
typedef unsigned char u8;
#define N (1u << 20)
static u8 buf[N];
static u32 arr[1u << 15];
void *memset(void *d, int c, unsigned long n) {
  u8 *p = d;
  while (n--) *p++ = (u8)c;
  return d;
}
void *memcpy(void *d, const void *s, unsigned long n) {
  u8 *p = d;
  const u8 *q = s;
  while (n--) *p++ = *q++;
  return d;
}

static u32 seed = 12345;
static u32 rnd(void) { seed = seed * 1664525u + 1013904223u; return seed >> 8; }
static void fill(void) {
  for (u32 i = 0; i < N; i++) {
    u32 r = rnd() & 31;
    buf[i] = r < 26 ? (u8)('a' + r) : r < 30 ? ' ' : '\n';
  }
}

__attribute__((noinline)) static u32 k_bytes(const u8 *p, u32 n) {
  u32 lines = 0, words = 0, in = 0;
  for (u32 i = 0; i < n; i++) {
    u8 c = p[i];
    if (c == '\n') lines++;
    if (c == ' ' || c == '\n' || c == '\t') in = 0; else if (!in) { in = 1; words++; }
  }
  return lines * 31 + words;
}

static u32 rotl(u32 x, u32 r) { return (x << r) | (x >> (32 - r)); }
__attribute__((noinline)) static u32 k_hash(const u8 *p, u32 n) {
  u32 h = 2166136261u;
  for (u32 i = 0; i < n; i++) h = (h ^ p[i]) * 16777619u;
  u32 a = h, b = 0x9e3779b9u, c = 0x85ebca6bu, d = 0xc2b2ae35u;
  for (u32 i = 0; i + 16 <= n; i += 16) {
    u32 w[4];
    for (u32 j = 0; j < 4; j++) w[j] = p[i + 4 * j] | (u32)p[i + 4 * j + 1] << 8 | (u32)p[i + 4 * j + 2] << 16 | (u32)p[i + 4 * j + 3] << 24;
    for (u32 r = 0; r < 4; r++) {
      a += (b ^ (c & (d ^ b))) + w[r]; a = rotl(a, 7) + b;
      d += (a ^ (b & (c ^ a))) + w[(r + 1) & 3]; d = rotl(d, 12) + a;
      c += (d ^ a ^ b) + w[(r + 2) & 3]; c = rotl(c, 17) + d;
      b += (c ^ (d | ~a)) + w[(r + 3) & 3]; b = rotl(b, 22) + c;
    }
  }
  return a ^ b ^ c ^ d;
}

__attribute__((noinline)) static void qs(u32 *a, int lo, int hi) {
  while (hi - lo > 8) {
    u32 p = a[(lo + hi) >> 1]; int i = lo, j = hi;
    while (i <= j) {
      while (a[i] < p) i++;
      while (a[j] > p) j--;
      if (i <= j) { u32 t = a[i]; a[i] = a[j]; a[j] = t; i++; j--; }
    }
    if (j - lo < hi - i) {
      qs(a, lo, j);
      lo = i;
    } else {
      qs(a, i, hi);
      hi = j;
    }
  }
  for (int i = lo + 1; i <= hi; i++) {
    u32 v = a[i];
    int j = i - 1;
    while (j >= lo && a[j] > v) {
      a[j + 1] = a[j];
      j--;
    }
    a[j + 1] = v;
  }
}
__attribute__((noinline)) static u32 k_sort(u32 rounds) {
  u32 s = 0;
  for (u32 r = 0; r < rounds; r++) {
    for (u32 i = 0; i < (1u << 15); i++) arr[i] = rnd();
    qs(arr, 0, (1 << 15) - 1);
    s = s * 31 + arr[r & 1023] + arr[(1 << 15) - 1];
  }
  return s;
}

__attribute__((noinline)) static u32 k_search(const u8 *p, u32 n, const u8 *pat, u32 m) {
  u32 hits = 0;
  for (u32 i = 0; i + m <= n; i++) {
    if (p[i] != pat[0]) continue;
    u32 j = 1;
    while (j < m && p[i + j] == pat[j]) j++;
    if (j == m) hits++;
  }
  return hits;
}

#if defined(__aarch64__)
static long sys(long n, long a, long b, long c) {
  register long x8 __asm__("x8") = n, x0 __asm__("x0") = a, x1 __asm__("x1") = b, x2 __asm__("x2") = c;
  __asm__ volatile("svc #0" : "+r"(x0) : "r"(x8), "r"(x1), "r"(x2) : "memory");
  return x0;
}
#define SYS_write 64
#define SYS_exit 93
#else
static long sys(long n, long a, long b, long c) {
  register long r7 __asm__("r7") = n, r0 __asm__("r0") = a, r1 __asm__("r1") = b, r2 __asm__("r2") = c;
  __asm__ volatile("svc #0" : "+r"(r0) : "r"(r7), "r"(r1), "r"(r2) : "memory");
  return r0;
}
#define SYS_write 4
#define SYS_exit 1
#endif

void _start(void) {
  u32 s = 0;
  fill();
#if K == 1
  for (u32 r = 0; r < 12; r++) s = s * 33 + k_bytes(buf, N - r);
#elif K == 2
  for (u32 r = 0; r < 8; r++) s = s * 33 + k_hash(buf, N - 16 * r);
#elif K == 3
  s = k_sort(24);
#else
  static const u8 pat[] = "ab ca";
  for (u32 r = 0; r < 12; r++) s = s * 33 + k_search(buf, N - r, pat, 5);
#endif
  char out[9];
  for (int i = 0; i < 8; i++) out[i] = "0123456789abcdef"[(s >> (28 - 4 * i)) & 15];
  out[8] = '\n';
  sys(SYS_write, 1, (long)out, 9);
  sys(SYS_exit, 0, 0, 0);
  for (;;) {}
}
