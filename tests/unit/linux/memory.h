// What the tests of linux/memory.cpp define and the tests of other groups use.
#pragma once
#include "../linux_fixture.h"

// Lazy areas are placed from this address down (linux.h, "Memory"), so the first one of len bytes is at kLazyHi - len.
constexpr uint64_t kLazyHi = 1ull << 47, kMiB = 1ull << 20, kPage = 4096;
// Guest code: stores the byte value at addr; loads the byte at addr into x(save). x9 and x10 are scratch.
inline void poke(Guest &c, uint64_t addr, unsigned value) {
  c.mov(9, addr);
  c.mov(10, value);
  c.raw({0x3900012au});   // strb w10, [x9]
}
inline void peek(Guest &c, uint64_t addr, unsigned save) {
  c.mov(9, addr);
  c.raw({0x3940012au, 0xaa0a03e0u | save});   // ldrb w10, [x9]; mov x(save), x10
}
// Guest code: stores the low byte of i in the first byte of page i of the area at addr, for i below pages (0 = for ever).
inline void touch_pages(Guest &c, uint64_t addr, uint64_t pages) {
  c.mov(9, addr);
  c.mov(10, 0);
  c.mov(11, pages);
  c.raw({0x3900012au, 0x91400529u, 0x9100054au, 0xf100056bu, 0x54ffff81u});   // strb w10, [x9]; add x9, x9, #0x1000; add x10, x10, #1; subs x11, x11, #1; b.ne
}
// Guest code: a reservation whose pages hold a lazy area. The break goes up to the page below base, a lazy area of `area` bytes is touched whole
// (touch_pages: page i holds the byte i), which takes the lowest free pages of the block, the ones from the break up, and then
// [base, base + reserved) is mapped without access at that very place (MAP_FIXED_NOREPLACE).
inline void reserve_over_a_lazy_area(Guest &c, uint64_t base, uint64_t area, uint64_t reserved) {
  c.sys(NR_brk, {base - kPage});
  c.sys(NR_mmap, {0, area, 3, 0x22, ~0ull, 0});
  touch_pages(c, kLazyHi - area, area / kPage);
  // Small MAP_DENYWRITE reservations stay direct, so opening them exercises the relocation of lent pages.
  constexpr uint64_t chunk = kMiB - kPage;
  for (uint64_t off = 0; off < reserved; off += chunk)
    c.sys(NR_mmap, {base + off, std::min(chunk, reserved - off), 0, 0x22 | 0x100000 | 0x800, ~0ull, 0});
}
// The pages of the lazy area of `area` bytes that no longer hold what touch_pages stored, as the first process reads them.
inline uint64_t damaged_pages(const Proc &g, uint64_t area) {
  uint64_t bad = 0;
  for (uint64_t i = 0; i < area / kPage; i++) bad += g.get(kLazyHi - area + i * kPage, 1)[0] != (i & 0xff);
  return bad;
}
// Guest code: counts the same pages in x12, as the process that runs it reads them. x9 to x14 are scratch.
inline void count_damaged_pages(Guest &c, uint64_t area) {
  c.mov(9, kLazyHi - area);
  c.mov(10, 0);
  c.mov(11, area / kPage);
  c.mov(12, 0);
  // ldrb w13, [x9]; and w14, w10, #0xff; cmp w13, w14; cinc x12, x12, ne; add x9, x9, #0x1000; add x10, x10, #1; subs x11, x11, #1; b.ne
  c.raw({0x3940012du, 0x12001d4eu, 0x6b0e01bfu, 0x9a8c058cu, 0x91400529u, 0x9100054au, 0xf100056bu, 0x54ffff21u});
}
