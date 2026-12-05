// A guest of known functions that touches known amounts of memory from known call chains, for the record of first touches (include/armuser/linux.h, "First touch";
// packages/linux/test/diagnostics_touch.test.ts). It is built with frame pointers and without optimization, so that every function has its frame record from its first instruction on.
#include "../linux/sys.h"

enum { PROT_RW = 3, MAP_PRIVATE = 2, MAP_ANONYMOUS = 0x20 };
#define PG 4096ul

// Stores to `pages` pages from p, a page apart.
__attribute__((noinline)) void fill(volatile char *p, u64 pages) {
  for (u64 i = 0; i < pages; i++) p[i * PG] = 1;
}
__attribute__((noinline)) void warm_cache(volatile char *p) { fill(p, 7); }
__attribute__((noinline)) void build_index(volatile char *p) { fill(p, 3); }
__attribute__((noinline)) void parse(volatile char *p) {
  build_index(p);
  fill(p + 3 * PG, 2);
}
// The kernel writes the page, for the guest.
__attribute__((noinline)) void slurp(char *p) { sys(NR_read, 0, p, 5); }
__attribute__((noinline)) char *grow(u64 pages) {
  char *end = (char *)sys(NR_brk, 0);
  sys(NR_brk, end + pages * PG);
  return end;
}
__attribute__((noinline)) char *map(u64 bytes) { return (char *)sys(NR_mmap, 0, bytes, PROT_RW, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0); }

__attribute__((noinline)) int main(int argc, char **argv, char **envp) {
  (void)argc;
  (void)argv;
  (void)envp;
  char *small = map(64 * PG);   // a mapping of the direct region
  char *big = map(2 << 20);     // and a lazy area
  warm_cache(small);
  parse(small + 8 * PG);
  fill(big, 11);
  slurp(small + 30 * PG);
  char *heap = grow(5);
  fill(heap, 5);
  sys(NR_write, 1, "done\n", 5);
  return 0;
}
