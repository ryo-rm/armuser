// Tests of swap (include/armuser/linux.h, "Swap"): a run with a page source and a resident limit writes the pages it stored to out through the
// embedder's armu_swap_out_fn and reads them back through its page source. It uses the store of page_source.h, whose map of pages is the one keyed
// space that the writes overwrite.
#include "../linux_fixture.h"
#include "dynamic.h"
#include "memory.h"
#include "page_source.h"

namespace {

// Guest code: stores its own address into each 8-byte word of `pages` pages from x(base) on, and the xor of the words of the same pages into x13.
// x9, x11 and x12 are scratch.
void fill_words(Guest &c, unsigned base, uint64_t pages) {
  c.raw({0xaa0003e9u | base << 16});                          // mov x9, x(base)
  c.mov(11, pages * 512);
  c.raw({0xf8008529u, 0xf100056bu, 0x54ffffc1u});             // str x9, [x9], #8; subs x11, x11, #1; b.ne
}
void xor_words(Guest &c, unsigned base, uint64_t pages) {
  c.raw({0xaa0003e9u | base << 16});
  c.mov(11, pages * 512);
  c.raw({0xf840852cu, 0xca0c01adu, 0xf100056bu, 0x54ffffa1u}); // ldr x12, [x9], #8; eor x13, x13, x12; subs x11, x11, #1; b.ne
}

// The regions of the program: pages of the bss that are in the source (x22), pages the break grew by (x19), a small mapping of the direct region
// (x20) and pages of a lazy area (x21). Only the first held anything when the run changed.
constexpr uint64_t kBssPages = 16, kBrkPages = 16, kMapPages = 16, kLazyPages = 24;
void regions(Guest &c) {
  c.mov(22, kData);
  c.sys(NR_brk, {0}, 19);
  c.mov(9, kBrkPages * kPage);
  c.raw({0x8b090260u});                                       // add x0, x19, x9
  c.mov(8, NR_brk);
  c.raw({0xd4000001u});
  c.sys(NR_mmap, {0, kMapPages * kPage, 3, 0x22, ~0ull, 0}, 20);
  c.sys(NR_mmap, {0, 2 * kMiB, 3, 0x22, ~0ull, 0}, 21);
}
void fill_regions(Guest &c) {
  fill_words(c, 22, kBssPages);
  fill_words(c, 19, kBrkPages);
  fill_words(c, 20, kMapPages);
  fill_words(c, 21, kLazyPages);
}
// The xor of every word into x13, then every byte to the output.
void read_regions(Guest &c) {
  c.mov(13, 0);
  xor_words(c, 22, kBssPages);
  xor_words(c, 19, kBrkPages);
  xor_words(c, 20, kMapPages);
  xor_words(c, 21, kLazyPages);
  emit_at(c, 22, 0, kBssPages * kPage);
  emit_at(c, 19, 0, kBrkPages * kPage);
  emit_at(c, 20, 0, kMapPages * kPage);
  emit_at(c, 21, 0, kLazyPages * kPage);
}

// The bss pages hold something before the change, so that they are in the source.
void fill_bss(Proc &g) {
  std::vector<uint8_t> bss(kBssPages * kPage);
  for (size_t i = 0; i < bss.size(); i++) bss[i] = (uint8_t) (1 + (i / kPage * 13 + i) % 251);
  g.put(kData, bss.data(), bss.size());
}

// Steps of `budget` until the run ends, and the most resident_bytes was at a return.
uint64_t run_in_steps(Proc &g, uint32_t budget) {
  uint64_t most = 0;
  for (int step = 0; step < 1000000; step++) {
    g.step(budget);
    most = std::max(most, totals_of(g).resident_bytes);
    if (g.result != ARMU_LINUX_YIELD) break;
  }
  return most;
}

// The same program without a page source, resumed at each pause: what the run with swap must equal.
struct Plain {
  std::string out;
  int32_t status;
  int64_t x13;
};
Plain plain_run(const Guest &c, bool bss) {
  Proc g;
  g.start(c, kMemSize, 0, kImage);
  to_pause(g, c);
  if (bss) fill_bss(g);
  resume(g);
  // Past every later pause of the program as well.
  for (int step = 0; step < 1000000; step++) {
    g.step(1 << 16);
    if (g.result != ARMU_LINUX_YIELD) break;
    if (at_pause(g, c)) resume(g);
  }
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  return {g.host.out, g.status, g.x(13)};
}

}  // namespace

// The entry point refuses what linux.h says it refuses.
TEST_CASE("test_swap_out_is_refused_without_a_page_source") {
  SwapStore s;
  CHECK_EQ(armu_linux_set_swap_out(nullptr, SwapStore::take, &s), ARMU_ERR_ARG);
  Proc g;
  Guest c;
  c.spin().finish();
  g.start(c);
  to_pause(g, c);
  CHECK_EQ(armu_linux_set_swap_out(g.p, SwapStore::take, &s), ARMU_ERR_STATE);   // no page source
  REQUIRE_EQ(change(g, s), ARMU_OK);
  CHECK_EQ(armu_linux_set_swap_out(g.p, nullptr, &s), ARMU_ERR_ARG);
  REQUIRE_EQ(armu_linux_set_swap_out(g.p, SwapStore::take, &s), ARMU_OK);
  REQUIRE_EQ(armu_linux_set_swap_out(g.p, SwapStore::take, &s), ARMU_OK);               // given again: the same store
  const armu_page_source_totals t = totals_of(g);
  CHECK_EQ(t.swap_bytes + t.pages_swapped_out + t.swap_out_failures, 0);
  resume(g);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
}

// A program that stores to four times the resident limit, in pages of the source, of the break, of a small mapping and of a lazy area, reads
// every byte back and ends as the run without a page source does, and the resident pages are at the limit at every return.
TEST_CASE("test_with_swap_a_run_that_needs_more_than_the_limit_gets_every_byte_back") {
  Guest c;
  c.spin();
  regions(c);
  fill_regions(c);
  read_regions(c);
  c.finish();
  const Plain want = plain_run(c, true);
  CHECK_EQ(want.out.size(), (kBssPages + kBrkPages + kMapPages + kLazyPages) * kPage);
  for (const bool swap : {false, true}) {
    Proc g;
    g.start(c, kMemSize, 0, kImage);
    to_pause(g, c);
    fill_bss(g);
    SwapStore s;
    REQUIRE_EQ(change(g, s), ARMU_OK);
    if (swap) REQUIRE_EQ(armu_linux_set_swap_out(g.p, SwapStore::take, &s), ARMU_OK);
    const uint64_t limit = 16 * kPage;
    REQUIRE_EQ(armu_linux_set_resident_limit(g.p, limit), ARMU_OK);
    resume(g);
    const uint64_t most = run_in_steps(g, 4000);
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.status, want.status);
    CHECK_EQ(g.x(13), want.x13);
    CHECK_EQ(g.host.out == want.out, true);
    const armu_page_source_totals t = totals_of(g);
    CHECK_EQ(s.unknown + s.too_many, 0);
    if (!swap) {
      // Without swap the pages the program stored to stay: the resident pages pass the limit and stay above it.
      CHECK_EQ(most > 4 * limit, true);
      CHECK_EQ(t.evictions_above_limit > 0, true);
      CHECK_EQ(t.pages_swapped_out + t.swap_bytes + s.writes, 0);
      continue;
    }
    CHECK_EQ(most <= limit, true);
    CHECK_EQ(t.evictions_above_limit, 0);
    CHECK_EQ(t.resident_peak_bytes > limit, true);              // a step goes above it before it evicts
    CHECK_EQ(t.pages_swapped_out, s.written);
    CHECK_EQ(t.pages_swapped_out >= kBssPages + kBrkPages + kMapPages + kLazyPages, true);
    CHECK_EQ(t.swap_out_failures, 0);
    // The writes go to a block of their own, above the blocks of the source: the stored pages of the snapshot are never written.
    CHECK_EQ(s.blocks.size(), (size_t) 1);
    CHECK_EQ(*s.blocks.begin(), (uint32_t) t.blocks);
  }
}

// The headroom of these limits is its least, 16 pages; with swap every page can go, the changed ones too.
TEST_CASE("test_a_step_that_touches_several_times_the_limit_stays_near_it") {
  Guest c;
  c.spin();
  regions(c);
  fill_regions(c);
  c.mov(13, 0);
  xor_words(c, 22, kBssPages);
  xor_words(c, 19, kBrkPages);
  xor_words(c, 20, kMapPages);
  xor_words(c, 21, kLazyPages);
  c.finish();
  const Plain want = plain_run(c, true);
  for (const uint64_t limit : {kPage, 16 * kPage}) {
    Proc g;
    g.start(c, kMemSize, 0, kImage);
    to_pause(g, c);
    fill_bss(g);
    SwapStore s;
    REQUIRE_EQ(change(g, s), ARMU_OK);
    REQUIRE_EQ(armu_linux_set_swap_out(g.p, SwapStore::take, &s), ARMU_OK);
    REQUIRE_EQ(armu_linux_set_resident_limit(g.p, limit), ARMU_OK);
    resume(g);
    g.run();   // one step without a budget
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(13), want.x13);
    const armu_page_source_totals t = totals_of(g);
    CHECK_EQ(t.resident_peak_bytes <= limit + 16 * kPage, true);
    CHECK_EQ(t.evictions_above_limit, 0);
    CHECK_EQ(t.swap_out_failures, 0);
    CHECK_EQ(s.unknown + s.too_many, 0);
  }
}

TEST_CASE("test_a_swap_out_that_fails_inside_a_step_ends_the_step_with_a_yield") {
  Guest c;
  c.spin();
  regions(c);
  fill_regions(c);
  c.mov(13, 0);
  xor_words(c, 19, kBrkPages);
  xor_words(c, 20, kMapPages);
  xor_words(c, 21, kLazyPages);
  c.finish();
  const Plain want = plain_run(c, false);
  Proc g;
  g.start(c, kMemSize, 0, kImage);
  to_pause(g, c);
  SwapStore s;
  REQUIRE_EQ(change(g, s), ARMU_OK);
  REQUIRE_EQ(armu_linux_set_swap_out(g.p, SwapStore::take, &s), ARMU_OK);
  REQUIRE_EQ(armu_linux_set_resident_limit(g.p, 16 * kPage), ARMU_OK);
  s.fail_writes = 9;
  resume(g);
  CHECK_EQ(g.step(), ARMU_LINUX_YIELD);
  armu_page_source_totals t = totals_of(g);
  CHECK_EQ(t.swap_out_failures > 0, true);
  CHECK_EQ(t.evictions_above_limit > 0, true);
  CHECK_EQ(t.resident_peak_bytes <= (16 + 16) * kPage, true);
  int steps = 1;
  while (g.result == ARMU_LINUX_YIELD && steps < 1000) g.step(), steps++;
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(13), want.x13);
  CHECK_EQ(steps > 1, true);
}

// The counts between two steps: what is written out and not resident is swap_bytes, and it is part of source_bytes.
// A store that takes nothing is offered every dirty page at an eviction, so evictions are spaced further apart as more pages stay above the limit.
TEST_CASE("test_a_swap_out_that_takes_nothing_is_called_in_proportion_to_the_pages") {
  constexpr uint64_t kPages = 768;
  Guest c;
  c.spin();
  c.sys(NR_mmap, {0, kPages * kPage, 3, 0x22, ~0ull, 0}, 20);
  fill_words(c, 20, kPages);
  c.mov(13, 0);
  xor_words(c, 20, kPages);
  c.finish();
  const Plain want = plain_run(c, false);
  Proc g;
  g.start(c, kMemSize, 0, kImage);
  to_pause(g, c);
  SwapStore s;
  REQUIRE_EQ(change(g, s), ARMU_OK);
  REQUIRE_EQ(armu_linux_set_swap_out(g.p, SwapStore::take, &s), ARMU_OK);
  REQUIRE_EQ(armu_linux_set_resident_limit(g.p, 16 * kPage), ARMU_OK);
  s.fail_writes = ARMU_ERR_NOMEM;
  resume(g);
  int steps = 0;
  do g.step(), steps++;
  while (g.result == ARMU_LINUX_YIELD && steps < 1000);
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(13), want.x13);
  CHECK_EQ(s.writes <= 6 * kPages, true);
}

TEST_CASE("test_swap_bytes_count_the_written_pages_that_have_no_frame") {
  Guest c;
  c.spin();
  regions(c);
  fill_regions(c);
  c.spin();
  read_regions(c);
  c.finish();
  Proc g;
  g.start(c, kMemSize, 0, kImage);
  to_pause(g, c);
  SwapStore s;
  REQUIRE_EQ(change(g, s), ARMU_OK);
  REQUIRE_EQ(armu_linux_set_swap_out(g.p, SwapStore::take, &s), ARMU_OK);
  REQUIRE_EQ(armu_linux_set_resident_limit(g.p, 8 * kPage), ARMU_OK);
  resume(g);
  to_pause(g, c);
  armu_page_source_totals t = totals_of(g);
  CHECK_EQ(t.resident_bytes <= 8 * kPage, true);
  // At least the pages that were filled and are not resident are written out; nothing was in the source before but the image and the stack.
  const uint64_t filled = (kBssPages + kBrkPages + kMapPages + kLazyPages) * kPage;
  CHECK_EQ(t.swap_bytes >= filled - 8 * kPage, true);
  CHECK_EQ(t.swap_bytes <= t.source_bytes, true);
  // No limit: the pages come back as they are touched and stay; the ones not touched stay written out.
  REQUIRE_EQ(armu_linux_set_resident_limit(g.p, 0), ARMU_OK);
  resume(g);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  t = totals_of(g);
  CHECK_EQ(t.resident_bytes >= filled, true);
}

// A fork after pages were written out: the child reads what its parent wrote out, its own stores and writes go to a block of its own, and
// the parent reads its pages as they were. The block of a child that ended serves the next child.
TEST_CASE("test_a_fork_after_pages_were_written_out_copies_them_for_the_child") {
  Guest c;
  c.spin();
  regions(c);
  fill_regions(c);
  for (int child = 0; child < 2; child++) {
    c.fork(23);
    read_regions(c);
    fill_words(c, 21, 4);                                      // the child changes pages of the lazy area
    fill_words(c, 19, 4);
    c.sys(NR_exit_group, {(uint64_t) (3 + child)});
    c.parent();
    c.sys(NR_wait4, {~0ull, kBuf, 0, 0}, 24);
  }
  read_regions(c);
  c.finish();
  const Plain want = plain_run(c, true);
  Proc g;
  g.start(c, kMemSize, 0, kImage);
  to_pause(g, c);
  fill_bss(g);
  SwapStore s;
  REQUIRE_EQ(change(g, s), ARMU_OK);
  REQUIRE_EQ(armu_linux_set_swap_out(g.p, SwapStore::take, &s), ARMU_OK);
  const uint64_t limit = 16 * kPage;
  REQUIRE_EQ(armu_linux_set_resident_limit(g.p, limit), ARMU_OK);
  resume(g);
  const uint64_t most = run_in_steps(g, 4000);
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.host.out == want.out, true);
  CHECK_EQ(g.x(13), want.x13);
  CHECK_EQ(g.status, want.status);
  CHECK_EQ(most <= limit, true);
  CHECK_EQ(s.unknown + s.too_many, 0);
  // The parent's block, and one for the children: the second child had the block of the first.
  const uint32_t blocks = (uint32_t) totals_of(g).blocks;
  CHECK_EQ(s.blocks == std::set<uint32_t>({blocks, blocks + 1}), true);
}

// A write that fails keeps the page resident and is counted, and the run goes on to the same end; a source that fails for a page that was
// written stops the run by name.
TEST_CASE("test_a_swap_out_that_fails_keeps_the_page_and_a_read_back_that_fails_stops_the_run") {
  Guest c;
  c.spin();
  regions(c);
  fill_regions(c);
  c.spin();
  read_regions(c);
  c.finish();
  const Plain want = plain_run(c, false);
  {
    Proc g;
    g.start(c, kMemSize, 0, kImage);
    to_pause(g, c);
    SwapStore s;
    REQUIRE_EQ(change(g, s), ARMU_OK);
    REQUIRE_EQ(armu_linux_set_swap_out(g.p, SwapStore::take, &s), ARMU_OK);
    REQUIRE_EQ(armu_linux_set_resident_limit(g.p, 8 * kPage), ARMU_OK);
    s.fail_writes = 9;
    resume(g);
    to_pause(g, c);
    armu_page_source_totals t = totals_of(g);
    CHECK_EQ(t.pages_swapped_out, 0);
    CHECK_EQ(t.swap_out_failures > 0, true);
    CHECK_EQ(t.evictions_above_limit > 0, true);
    CHECK_EQ(t.resident_bytes > 32 * kPage, true);
    // The store works again: the next eviction writes the pages out.
    s.fail_writes = 0;
    resume(g);
    run_in_steps(g, 4000);
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.host.out == want.out, true);
    CHECK_EQ(g.x(13), want.x13);
    t = totals_of(g);
    CHECK_EQ(t.pages_swapped_out > 0, true);
  }
  {
    Proc g;
    g.start(c, kMemSize, 0, kImage);
    to_pause(g, c);
    SwapStore s;
    REQUIRE_EQ(change(g, s), ARMU_OK);
    REQUIRE_EQ(armu_linux_set_swap_out(g.p, SwapStore::take, &s), ARMU_OK);
    REQUIRE_EQ(armu_linux_set_resident_limit(g.p, 8 * kPage), ARMU_OK);
    resume(g);
    to_pause(g, c);
    CHECK_EQ(totals_of(g).swap_bytes > 0, true);
    s.fail = 77;
    resume(g);
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_STOP);
    const std::string why = armu_linux_message(g.p);
    const std::string want_why = "page source: block " + std::to_string(totals_of(g).blocks) + ", page ";
    CHECK_EQ(why.compare(0, want_why.size(), want_why), 0);
    CHECK_EQ(why.find("returned 77") != std::string::npos, true);
  }
}

// execve gives the written pages of the old program up with its frames: nothing of it is written out afterwards.
TEST_CASE("test_execve_after_pages_were_written_out_leaves_none") {
  Proc g;
  Guest next;
  next.sys(NR_write, {1, 0x400001, 3}).finish();
  add_program(g, "/next", elf_of(next.code));
  Guest c;
  c.spin();
  regions(c);
  fill_regions(c);
  c.spin();
  c.sys(NR_execve, {kPath, 0, 0}, 19).finish();
  g.start(c, kMemSize, 0, kImage);
  g.put_str(kPath, "/next");
  to_pause(g, c);
  SwapStore s;
  REQUIRE_EQ(change(g, s), ARMU_OK);
  REQUIRE_EQ(armu_linux_set_swap_out(g.p, SwapStore::take, &s), ARMU_OK);
  REQUIRE_EQ(armu_linux_set_resident_limit(g.p, 8 * kPage), ARMU_OK);
  resume(g);
  to_pause(g, c);
  CHECK_EQ(totals_of(g).swap_bytes > 0, true);
  // No limit from here on, so that the pages of the next program stay resident and what is left written out is the old program's.
  REQUIRE_EQ(armu_linux_set_resident_limit(g.p, 0), ARMU_OK);
  resume(g);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(std::string(g.host.out.c_str()), "ELF");
  const armu_page_source_totals t = totals_of(g);
  CHECK_EQ(t.swap_bytes, 0);
  CHECK_EQ(t.source_bytes, 0);
}
