// A guest of packages/linux/test/jit/restore.test.ts: loads and stores of every width the compiler inlines (1..16 bytes, pairs, LD4/ST4 structures), inside a page
// and across a page end, to memory written before a snapshot (frames after a restore), to untouched .bss pages, to a large lazy mapping
// (page map) at a stride of 64 pages (the same entry of the remembered pages), and to a mapping made after the restore. Between rounds it
// walks a large buffer so that a small resident limit evicts the hot code page. Prints checksums.
#include "../linux/sys.h"
#include <arm_neon.h>

#define PG 4096ul
enum { SMALL = 64, BIG = 1024, LAZY_PAGES = 2048 };
static u8 small[SMALL * PG] __attribute__((aligned(4096)));
static u8 big[BIG * PG] __attribute__((aligned(4096)));
static u8 ro[BIG * PG] __attribute__((aligned(4096)));
static u8 cw[64 * PG] __attribute__((aligned(4096)));
static u8 *lazy, *late;

static u64 ld(const u8 *p, int n) {
  switch (n) {
    case 1: return *(volatile const u8 *)p;
    case 2: { u16 v; __builtin_memcpy(&v, p, 2); return v; }
    case 4: { u32 v; __builtin_memcpy(&v, p, 4); return v; }
    default: { u64 v; __builtin_memcpy(&v, p, 8); return v; }
  }
}
static void st(u8 *p, int n, u64 v) {
  switch (n) {
    case 1: *(volatile u8 *)p = (u8)v; break;
    case 2: { u16 x = (u16)v; __builtin_memcpy(p, &x, 2); break; }
    case 4: { u32 x = (u32)v; __builtin_memcpy(p, &x, 4); break; }
    default: __builtin_memcpy(p, &v, 8);
  }
}

// The hot code, on a page of its own.
__attribute__((noinline, section(".text.hot"), aligned(4096))) static u64 hot(u8 *base, u64 pages, u64 stride, u64 r) {
  u64 h = r * 0x9e3779b97f4a7c15ul;
  for (u64 p = 0; p < pages; p++) {
    u8 *q = base + p * stride * PG;
    u64 off = (r * 40503 + p * 977) & (PG - 1);
    for (int n = 1; n <= 8; n <<= 1) {
      u64 o = off & ~(u64)(n - 1);
      h = h * 31 + ld(q + o, n);
      st(q + ((o + 64 * n) & (PG - 1) & ~(u64)(n - 1)), n, h);
    }
    // across the end of the page (the next page of the region), unaligned
    h = h * 31 + ld(q + PG - 4, 8);
    st(q + PG - 3, 8, h ^ p);
    // pairs and 16 bytes
    u64 a, b;
    __asm__ volatile("ldp %0, %1, [%2]" : "=r"(a), "=r"(b) : "r"(q + (off & ~15ul)) : "memory");
    h = h * 31 + (a ^ (b << 1));
    __asm__ volatile("stp %0, %1, [%2]" : : "r"(h), "r"(a + p), "r"(q + ((off + 512) & (PG - 1) & ~15ul)) : "memory");
    uint8x16_t v = vld1q_u8(q + (off & ~15ul));
    h = h * 31 + vgetq_lane_u64(vreinterpretq_u64_u8(v), 1);
    vst1q_u8(q + ((off + 1024) & (PG - 1) & ~15ul), vaddq_u8(v, vdupq_n_u8((u8)h)));
    // LD4 / ST4 of 64 bytes, the last of them crossing the page end when off is near it
    uint8x16x4_t s = vld4q_u8(q + (off & ~63ul));
    h = h * 31 + vgetq_lane_u64(vreinterpretq_u64_u8(s.val[3]), 0);
    s.val[0] = veorq_u8(s.val[0], vdupq_n_u8((u8)(h >> 8)));
    vst4q_u8(q + ((off + 2048) & (PG - 1)) + ((p & 1) ? 0 : 32), s);
  }
  return h;
}

// Loads only, over every page of ro (written before the snapshot, never written after): pages a small resident limit can evict.
__attribute__((noinline)) static u64 scan(const u8 *base, u64 pages, u64 r) {
  u64 h = r;
  for (u64 p = 0; p < pages; p++) {
    const u8 *q = base + p * PG;
    u64 off = (r * 2654435761ul + p * 131) & (PG - 1);
    h = h * 31 + ld(q + off, 1) + ld(q + (off & ~1ul), 2) + ld(q + (off & ~3ul), 4) + ld(q + (off & ~7ul), 8);
    if (p + 1 < pages) h = h * 31 + ld(q + PG - 4, 8);
    u64 a, b;
    __asm__ volatile("ldp %0, %1, [%2]" : "=r"(a), "=r"(b) : "r"(q + (off & ~15ul)) : "memory");
    h = h * 31 + (a ^ (b >> 3));
    uint8x16x4_t s = vld4q_u8(q + (off & ~63ul));
    h = h * 31 + vgetq_lane_u64(vreinterpretq_u64_u8(s.val[2]), 1);
  }
  return h;
}

// One load, then one 4-byte store inside the page, per page of cw: a page brought in clean by the load and written only by this store.
__attribute__((noinline)) static u64 poke(u8 *base, u64 pages, u64 r) {
  u64 h = r;
  for (u64 p = 0; p < pages; p++) {
    u8 *q = base + p * PG;
    h = h * 31 + ld(q + 8 * ((r + p) & 255), 8);
    st(q + 2048 + 4 * (r & 255), 4, h);
  }
  return h;
}

// Compiled loads from an unmapped address: the helper raises SIGSEGV, whose handler records pc and fault address and skips the load.
static volatile u64 seg_n, seg_pc_sum, seg_addr_sum;
static void on_segv(int sig, char *si, char *uc) {
  (void)sig;
  seg_n++;
  seg_addr_sum += *(u64 *)(si + 16);
  seg_pc_sum += *(u64 *)(uc + 440);
  *(u64 *)(uc + 440) += 4;
}
__attribute__((noinline)) static void faulty(u64 r) {
  for (u64 k = 0; k < 4; k++) {
    u64 v;
    __asm__ volatile("ldr %0, [%1]" : "=r"(v) : "r"(0x10 + 8 * ((r + k) & 7)) : "memory");
  }
}

static u64 fnv(const u8 *p, u64 n) {
  u64 h = 0xcbf29ce484222325ul;
  for (u64 i = 0; i < n; i++) h = (h ^ p[i]) * 0x100000001b3ul;
  return h;
}
static void out(const char *k, u64 v) { say(k); say(" = "); hex(v); end(); }

int main(int argc, char **argv, char **envp) {
  (void)argc; (void)argv; (void)envp;
  // Before the snapshot: the first 48 pages of small and all of big written, a lazy mapping of 8 MiB with every 64th page written.
  for (u64 i = 0; i < 48 * PG; i++) small[i] = (u8)(i * 7 + (i >> 12));
  for (u64 i = 0; i < BIG * PG; i += 8) st(big + i, 8, i * 0x5851f42d4c957f2dul);
  for (u64 i = 0; i < 64 * PG; i += 8) st(cw + i, 8, i ^ 0x1234567);
  for (u64 i = 0; i < BIG * PG; i += 8) st(ro + i, 8, ~i * 0x2545f4914f6cdd1dul);
  lazy = (u8 *)sys(NR_mmap, 0, LAZY_PAGES * PG, 3, 0x22, -1, 0);
  for (u64 p = 0; p < LAZY_PAGES; p += 64) lazy[p * PG + 5] = (u8)p;
  char in[32];
  long n = sys(NR_read, 0, in, sizeof in);   // the snapshot is taken while this waits
  u64 rounds = 0;
  for (long i = 0; i < n && in[i] >= '0' && in[i] <= '9'; i++) rounds = rounds * 10 + (u64)(in[i] - '0');
  sigaction(11, (void *)on_segv, SA_SIGINFO, 0);
  late = (u8 *)sys(NR_mmap, 0, 64 * PG, 3, 0x22, -1, 0);
  u64 hs = 0, hl = 0, ht = 0, hr = 0, hc = 0, walk = 0;
  for (u64 r = 0; r < rounds; r++) {
    hs ^= hot(small, SMALL - 1, 1, r);           // written and untouched pages of the image
    hl ^= hot(lazy, LAZY_PAGES / 64 - 1, 64, r);  // page map, every page on the same entry of the remembered pages
    ht ^= hot(late, 63, 1, r);                    // a mapping made after the restore
    hc ^= poke(cw, 64, r);
    faulty(r);
    hr ^= scan(ro, BIG, r);
    sys(NR_getpid);   // a system call between the scans: where the layer enforces the resident limit
    for (u64 p = 0; p < BIG; p++) { walk = walk * 31 + big[p * PG + (r & 4095)]; big[p * PG + ((r * 8) & 4095)] ^= (u8)walk; }
  }
  out("small", hs);
  out("lazy", hl);
  out("late", ht);
  out("walk", walk);
  out("ro", hr);
  out("cw", hc);
  out("fnv cw", fnv(cw, sizeof cw));
  out("segv", seg_n);
  out("segv pc", seg_pc_sum - seg_n * (u64)faulty);
  out("segv addr", seg_addr_sum);
  out("fnv small", fnv(small, sizeof small));
  out("fnv big", fnv(big, sizeof big));
  u64 hz = 0;
  for (u64 p = 0; p < LAZY_PAGES; p++) hz = hz * 31 + fnv(lazy + p * PG, PG);
  out("fnv lazy", hz);
  out("fnv late", fnv(late, 64 * PG));
  say("done"); end();
  return 0;
}
