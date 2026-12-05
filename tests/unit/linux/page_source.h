// What the tests of linux/page_source.cpp define and the tests of other groups use (swap.cpp, hostcall.cpp).
#pragma once
#include "../linux_fixture.h"
#include "threads.h"
#include "report.h"

// Where the tests keep data: bss of an image that reaches kData + kImage, far from the code and from the buffers of the other tests.
constexpr uint64_t kData = 0x900000, kImage = 0x800000;
// The store of an embedder: the pages armu_linux_block_read gave, without the pages of zeros, and what the layer asked of it.
struct Store {
  std::map<uint64_t, std::vector<uint8_t>> pages;   // block << 32 | page
  uint64_t calls = 0, asked = 0;
  uint64_t unknown = 0;     // pages asked for that the store never got: the layer asks only for pages that are in the source
  uint64_t too_many = 0;    // calls for no page or for more than ARMU_PAGE_SOURCE_COUNT_MAX
  int32_t fail = 0;         // what the next calls return in place of ARMU_OK
  std::vector<uint64_t> log;

  static int32_t give(void *user, uint32_t block, uint32_t page, uint32_t count, void *dst) {
    Store &s = *(Store *) user;
    s.calls++;
    if (count == 0 || count > ARMU_PAGE_SOURCE_COUNT_MAX) s.too_many++;
    if (s.fail != 0) return s.fail;
    for (uint32_t i = 0; i < count; i++) {
      const uint64_t key = (uint64_t) block << 32 | (page + i);
      s.asked++;
      s.log.push_back(key);
      const auto at = s.pages.find(key);
      if (at == s.pages.end()) {
        s.unknown++;
        memset((uint8_t *) dst + 4096 * i, 0, 4096);
      } else {
        memcpy((uint8_t *) dst + 4096 * i, at->second.data(), 4096);
      }
    }
    return ARMU_OK;
  }
  // Step 1: reads every block in groups of 16 pages and keeps the pages that are not zero of the groups that hold something.
  void fill(armu_linux *p) {
    armu_memory_run run = {};
    REQUIRE_EQ(armu_linux_memory_run(p, &run), ARMU_OK);
    std::vector<uint8_t> group(16 * 4096);
    for (uint32_t block = 0; block < run.processes; block++) {
      armu_memory_process q = {};
      REQUIRE_EQ(armu_linux_memory_process(p, block, &q), ARMU_OK);
      const uint32_t total = (uint32_t) (q.memory_bytes / 4096);
      for (uint32_t page = 0; page < total; page += 16) {
        const uint32_t n = std::min<uint32_t>(16, total - page);
        uint32_t held = 0;
        REQUIRE_EQ(armu_linux_block_read(p, block, page, n, group.data(), &held), ARMU_OK);
        if (held == 0) continue;
        for (uint32_t i = 0; i < n; i++) {
          const uint8_t *at = group.data() + 4096 * i;
          if (std::any_of(at, at + 4096, [](uint8_t b) { return b != 0; })) pages[(uint64_t) block << 32 | (page + i)].assign(at, at + 4096);
        }
      }
    }
  }
};
// The store above with a place to write to: a page written to (block, page) is what the source gives for it afterwards.
struct SwapStore : Store {
  uint64_t writes = 0, written = 0;
  int32_t fail_writes = 0;      // what the next writes return in place of ARMU_OK
  std::set<uint32_t> blocks;    // the blocks written to

  static int32_t take(void *user, uint32_t block, uint32_t page, uint32_t count, const void *src) {
    SwapStore &s = *(SwapStore *) user;
    s.writes++;
    if (count == 0 || count > ARMU_PAGE_SOURCE_COUNT_MAX) s.too_many++;
    if (s.fail_writes != 0) return s.fail_writes;
    for (uint32_t i = 0; i < count; i++) {
      const uint8_t *at = (const uint8_t *) src + 4096 * i;
      s.pages[(uint64_t) block << 32 | (page + i)].assign(at, at + 4096);
      s.written++;
    }
    s.blocks.insert(block);
    return ARMU_OK;
  }
};
// Guest code: stores the 64-bit value at addr, or at x(reg) + off. x9 and x10 are scratch.
inline void put64(Guest &c, uint64_t addr, uint64_t value) {
  c.mov(10, value);
  c.mov(9, addr);
  c.raw({str(10, 9, 0)});
}
// The two steps of linux.h on a run at rest.
inline int32_t change(Proc &g, Store &s) {
  s.fill(g.p);
  return armu_linux_set_page_source(g.p, Store::give, &s);
}
inline armu_page_source_totals totals_of(const Proc &g) {
  armu_page_source_totals t = {};
  REQUIRE_EQ(armu_linux_page_source_totals(g.p, &t), ARMU_OK);
  return t;
}
// Runs the first process to a `b .` of its program c, where it waits; resume steps over it. As many steps as it takes: a step is charged
// the stretch it gave a thread, also when the stretch ended at once because a page had to come in.
inline bool at_pause(const Proc &g, const Guest &c) {
  const uint64_t pc = g.p->st->pc, at = (pc - 0x400078) / 4;
  return pc >= 0x400078 && pc % 4 == 0 && at < c.code.size() && c.code[at] == 0x14000000u;
}
inline void to_pause(Proc &g, const Guest &c) {
  for (int step = 0; step < 4096 && !(step > 0 && at_pause(g, c)); step++)
    if (g.step(1 << 16) != ARMU_LINUX_YIELD) break;
  CHECK_EQ(at_pause(g, c), true);
}
inline void resume(Proc &g) { g.p->st->pc += 4; }
inline void put64_at(Guest &c, unsigned reg, uint64_t off, uint64_t value) {
  c.mov(10, value);
  c.mov(9, off);
  c.raw({0x8b000129u | reg << 16, str(10, 9, 0)});   // add x9, x9, x(reg)
}
// Guest code: write(1, x(reg) + off, n).
inline void emit_at(Guest &c, unsigned reg, uint64_t off, uint64_t n) {
  c.mov(1, off);
  c.raw({0x8b000021u | reg << 16});   // add x1, x1, x(reg)
  c.mov(0, 1);
  c.mov(2, n);
  c.mov(8, NR_write);
  c.raw({0xd4000001u});
}
