// Tests of the page source of a run (include/armuser/linux.h, "Compact snapshot and the page source"). A native build has no snapshot, so the tests
// change a run and let it go on: that is the run a restore continues.
#include "../linux_fixture.h"
#include "page_source.h"
#include "dynamic.h"
#include "memory.h"

namespace {

// A program that fills pages of its bss, of a mapping of the direct region and of a lazy area, waits, and then writes them out, changes
// some, touches pages that held nothing, maps, unmaps and writes again.
Guest wide_program() {
  Guest c;
  for (uint64_t i = 0; i < 4; i++) put64(c, kData + i * kPage + 8 * i, 0x1111111111111111ull * (i + 1));
  c.sys(NR_mmap, {0, 16 * kPage, 3, 0x22, ~0ull, 0}, 19);
  put64_at(c, 19, 0, 0xa1a2a3a4a5a6a7a8ull);
  put64_at(c, 19, 5 * kPage + 16, 0xb1b2b3b4b5b6b7b8ull);
  c.sys(NR_mmap, {0, 2 * kMiB, 3, 0x22, ~0ull, 0}, 20);
  put64_at(c, 20, 0, 0xc1c2c3c4c5c6c7c8ull);
  put64_at(c, 20, 3 * kPage, 0xd1d2d3d4d5d6d7d8ull);
  put64_at(c, 20, 100 * kPage + 24, 0xe1e2e3e4e5e6e7e8ull);
  c.spin();
  for (uint64_t i = 0; i < 4; i++) c.sys(NR_write, {1, kData + i * kPage + 8 * i, 8});
  emit_at(c, 19, 0, 8);
  emit_at(c, 19, 5 * kPage + 16, 8);
  emit_at(c, 19, 5 * kPage - 4, 4096 + 24);    // from a page that holds zeros into one that holds bytes
  emit_at(c, 20, 0, 8);
  emit_at(c, 20, 3 * kPage - 8, 16);           // two pages of the lazy area, the first without memory
  emit_at(c, 20, 100 * kPage + 24, 8);
  put64(c, kData + 2 * kPage + 16, 0x0102030405060708ull);       // a page of the source, changed
  put64(c, kData + 10 * kPage, 0x1112131415161718ull);          // a page that held nothing
  put64_at(c, 19, 9 * kPage, 0x2122232425262728ull);
  put64_at(c, 20, 200 * kPage, 0x3132333435363738ull);
  c.sys(NR_write, {1, kData + 2 * kPage, 32});
  c.sys(NR_write, {1, kData + 10 * kPage, 8});
  emit_at(c, 19, 9 * kPage, 8);
  emit_at(c, 20, 200 * kPage, 8);
  c.sys(NR_mmap, {0, 4 * kPage, 3, 0x22, ~0ull, 0}, 21);
  put64_at(c, 21, kPage, 0x4142434445464748ull);
  emit_at(c, 21, 0, 2 * kPage);
  c.raw({0xaa1503e0u});                                          // mov x0, x21
  c.mov(1, 4 * kPage);
  c.mov(8, NR_munmap);
  c.raw({0xd4000001u});
  c.raw({0xaa1403e0u});                                          // mov x0, x20
  c.mov(1, kPage);
  c.mov(2, 4);                                                   // MADV_DONTNEED of the first page of the lazy area
  c.mov(8, NR_madvise);
  c.raw({0xd4000001u});
  emit_at(c, 20, 0, 8);
  return c.finish();
}

}  // namespace

// The entry points refuse what linux.h says they refuse, and a refusal leaves the run as it was.
TEST_CASE("test_the_page_source_entries_refuse_what_they_cannot_take") {
  Store s;
  uint8_t pages[2 * 4096];
  armu_page_source_totals t = {};
  uint32_t held = 99;
  CHECK_EQ(armu_linux_block_read(nullptr, 0, 0, 1, pages, &held), ARMU_ERR_ARG);
  CHECK_EQ(armu_linux_set_page_source(nullptr, Store::give, &s), ARMU_ERR_ARG);
  CHECK_EQ(armu_linux_set_resident_limit(nullptr, 0), ARMU_ERR_ARG);
  CHECK_EQ(armu_linux_page_source_totals(nullptr, &t), ARMU_ERR_ARG);
  CHECK_EQ(ARMU_PAGE_SOURCE_COUNT_MAX, 16);
  {
    // Before armu_linux_exec there is no program.
    Proc g;
    const armu_linux_config cfg = config_for(&g.table);
    REQUIRE_EQ(armu_linux_new(&cfg, &g.p), ARMU_OK);
    CHECK_EQ(armu_linux_block_read(g.p, 0, 0, 1, pages, &held), ARMU_ERR_STATE);
    CHECK_EQ(armu_linux_set_page_source(g.p, Store::give, &s), ARMU_ERR_STATE);
  }
  Proc g;
  Guest c;
  c.sys(NR_getpid, {}).spin().finish();
  g.start(c);
  to_pause(g, c);
  const uint32_t all = (uint32_t) (kMemSize / 4096);
  CHECK_EQ(armu_linux_block_read(g.p, 0, 0, 1, nullptr, &held), ARMU_ERR_ARG);
  CHECK_EQ(armu_linux_block_read(g.p, 0, 0, 1, pages, nullptr), ARMU_ERR_ARG);
  CHECK_EQ(armu_linux_block_read(g.p, 1, 0, 1, pages, &held), ARMU_ERR_ARG);        // one process
  CHECK_EQ(armu_linux_block_read(g.p, 0, 0, 0, pages, &held), ARMU_ERR_ARG);
  CHECK_EQ(armu_linux_block_read(g.p, 0, all - 1, 2, pages, &held), ARMU_ERR_ARG);  // past the end of the block
  CHECK_EQ(armu_linux_block_read(g.p, 0, 0xffffffffu, 2, pages, &held), ARMU_ERR_ARG);
  CHECK_EQ(held, 99u);   // a refusal leaves the out value as it was
  CHECK_EQ(armu_linux_block_read(g.p, 0, all - 2, 2, pages, &held), ARMU_OK);
  CHECK_EQ(held, 2u);   // the top of the stack
  CHECK_EQ(armu_linux_block_read(g.p, 0, 0, 2, pages, &held), ARMU_OK);
  CHECK_EQ(held, 0u);   // below the image nothing is mapped
  CHECK_EQ(std::all_of(pages, pages + sizeof pages, [](uint8_t b) { return b == 0; }), true);
  CHECK_EQ(armu_linux_set_page_source(g.p, nullptr, &s), ARMU_ERR_ARG);
  // A run without a page source has no limit to set and counts nothing.
  CHECK_EQ(armu_linux_set_resident_limit(g.p, 16 * 4096), ARMU_ERR_STATE);
  CHECK_EQ(armu_linux_set_resident_limit(g.p, 4097), ARMU_ERR_ARG);
  CHECK_EQ(armu_linux_page_source_totals(g.p, nullptr), ARMU_ERR_ARG);
  t.blocks = 7;
  REQUIRE_EQ(armu_linux_page_source_totals(g.p, &t), ARMU_OK);
  CHECK_EQ(t.blocks + t.resident_bytes + t.resident_peak_bytes + t.resident_limit_bytes + t.source_bytes + t.pages_brought_in + t.pages_evicted + t.source_calls, 0);
  REQUIRE_EQ(change(g, s), ARMU_OK);
  CHECK_EQ(armu_linux_set_page_source(g.p, Store::give, &s), ARMU_ERR_STATE);  // a run takes one page source
  CHECK_EQ(armu_linux_block_read(g.p, 0, 0, 1, pages, &held), ARMU_ERR_STATE);
  CHECK_EQ(armu_linux_set_resident_limit(g.p, 4097), ARMU_ERR_ARG);
  REQUIRE_EQ(armu_linux_set_resident_limit(g.p, 16 * 4096), ARMU_OK);
  CHECK_EQ(totals_of(g).resident_limit_bytes, 16 * 4096);
  REQUIRE_EQ(armu_linux_set_resident_limit(g.p, 0), ARMU_OK);
  resume(g);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  // A run that has ended is not changed.
  Proc over;
  Guest e;
  e.finish();
  over.start(e);
  over.run();
  CHECK_EQ(over.result, ARMU_LINUX_EXIT);
  CHECK_EQ(armu_linux_set_page_source(over.p, Store::give, &s), ARMU_ERR_STATE);
  CHECK_EQ(armu_linux_block_read(over.p, 0, 0, 1, pages, &held), ARMU_ERR_STATE);
}

// A run that records first touches keeps its form: the change does not cover it, and says so.
TEST_CASE("test_a_run_that_records_first_touches_takes_no_page_source") {
  Proc g;
  g.first_touch_frames = 4;
  Guest c;
  c.spin().sys(NR_write, {1, 0x400000, 4}).finish();
  g.start(c);
  to_pause(g, c);
  Store s;
  CHECK_EQ(change(g, s), ARMU_ERR_UNIMPL);
  resume(g);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(std::string(g.host.out.c_str()), "\x7f" "ELF");
}

// block_read gives the bytes of the pages that hold something, zeros for the others, and their count.
TEST_CASE("test_block_read_copies_the_pages_that_hold_something") {
  Proc g;
  Guest c;
  put64(c, kData + 8, 0x1122334455667788ull);
  c.spin().finish();
  g.start(c, kMemSize, 0, kImage);
  to_pause(g, c);
  std::vector<uint8_t> group(16 * 4096, 0xee);
  const uint32_t page = (uint32_t) ((kData - armu::lnx::kGuestLo) / 4096);
  uint32_t held = 0;
  CHECK_EQ(armu_linux_block_read(g.p, 0, page, 16, group.data(), &held), ARMU_OK);
  CHECK_EQ(held, 16u);
  uint64_t v = 0;
  memcpy(&v, group.data() + 8, 8);
  CHECK_EQ(v, 0x1122334455667788ull);
  CHECK_EQ(std::all_of(group.begin() + 16, group.end(), [](uint8_t b) { return b == 0; }), true);
  // The image begins in the middle of this group: the pages below it hold nothing.
  const uint32_t first = (uint32_t) ((0x400000 - armu::lnx::kGuestLo) / 4096);
  CHECK_EQ(armu_linux_block_read(g.p, 0, first - 3, 8, group.data(), &held), ARMU_OK);
  CHECK_EQ(held, 5u);
  CHECK_EQ(memcmp(group.data() + 3 * 4096, "\x7f" "ELF", 4), 0);
  CHECK_EQ(std::all_of(group.begin(), group.begin() + 3 * 4096, [](uint8_t b) { return b == 0; }), true);
}

// The changed run goes on to the output of the run that was not changed, and what the memory report says of it is the same before and after.
TEST_CASE("test_a_run_goes_on_from_its_page_source_as_it_would_have_without") {
  const Guest c = wide_program();
  Proc plain;
  plain.start(c, kMemSize, 0, kImage);
  to_pause(plain, c);
  resume(plain);
  plain.run();
  CHECK_EQ(plain.result, ARMU_LINUX_EXIT);
  CHECK_EQ(plain.host.out.size() > 2 * kPage, true);

  Proc g;
  g.start(c, kMemSize, 0, kImage);
  to_pause(g, c);
  armu_memory_process before = {}, after = {};
  REQUIRE_EQ(armu_linux_memory_process(g.p, 0, &before), ARMU_OK);
  Store s;
  REQUIRE_EQ(change(g, s), ARMU_OK);
  REQUIRE_EQ(armu_linux_memory_process(g.p, 0, &after), ARMU_OK);
  CHECK_EQ(after.held_bytes, before.held_bytes);
  CHECK_EQ(after.free_bytes, before.free_bytes);
  CHECK_EQ(after.peak_bytes, before.peak_bytes);
  CHECK_EQ(after.rss_bytes, before.rss_bytes);
  CHECK_EQ(after.mapped_bytes, before.mapped_bytes);
  CHECK_EQ(after.mappings, before.mappings);
  CHECK_EQ(after.code_cache_bytes, 0);   // the decoded code went with the old engine
  armu_page_source_totals t = totals_of(g);
  CHECK_EQ(t.blocks, 1);
  CHECK_EQ(t.resident_bytes, 0);
  CHECK_EQ(t.source_bytes, s.pages.size() * 4096);
  CHECK_EQ(t.pages_brought_in + t.source_calls + t.pages_evicted, 0);
  resume(g);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.status, plain.status);
  CHECK_EQ(g.host.out == plain.host.out, true);
  t = totals_of(g);
  CHECK_EQ(s.unknown + s.too_many, 0);
  CHECK_EQ(t.source_calls, s.calls);
  CHECK_EQ(t.pages_brought_in, s.asked);
  CHECK_EQ(t.pages_brought_in >= 8, 1);
  // The program held about a thousand pages of image and two thousand of stack; it touched a few dozen.
  CHECK_EQ(t.resident_bytes < 64 * kPage, 1);
  CHECK_EQ(t.resident_peak_bytes >= t.resident_bytes, 1);
  CHECK_EQ(t.resident_bytes + t.source_bytes < before.held_bytes, 1);
}

// A system call whose buffer lies in pages that are in the source runs once and whole: the bytes of the host arrive once, in place, beside the
// stored bytes of the same pages, and a read that the host ends early leaves the rest of the buffer as it was stored.
TEST_CASE("test_a_system_call_over_pages_of_the_source_runs_once_and_whole") {
  Proc g;
  Guest c;
  c.spin()
      .sys(NR_read, {0, kData + 100, 3 * kPage}, 19)             // the host has 6000 bytes
      .sys(NR_read, {0, kData + 100, 3 * kPage}, 20)             // and then the end
      .sys(NR_write, {1, kData, 4 * kPage}, 21)
      .sys(NR_pipe2, {kData + 8 * kPage, 0}, 22)
      .sys(NR_write, {4, kData + 4 * kPage + 4000, 5000}, 23)    // out of two pages of the source into the pipe
      .sys(NR_read, {3, kData + 6 * kPage + 4090, 5000}, 24)     // and back over three others
      .sys(NR_write, {1, kData + 6 * kPage, 3 * kPage}, 25)
      .finish();
  g.start(c, kMemSize, 0, kImage);
  to_pause(g, c);
  std::string image(9 * kPage, 'x');
  for (size_t i = 4 * kPage; i < 6 * kPage; i++) image[i] = (char) ('a' + i % 23);
  g.put(kData, image.data(), image.size());
  for (size_t i = 0; i < 6000; i++) g.host.in.push_back((char) ('A' + i % 26));
  const std::string in = g.host.in;
  Store s;
  REQUIRE_EQ(change(g, s), ARMU_OK);
  resume(g);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 6000);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), 4 * kPage);
  CHECK_EQ(g.x(23), 5000);
  CHECK_EQ(g.x(24), 5000);
  std::string want = image.substr(0, 4 * kPage);
  want.replace(100, 6000, in);
  std::string tail = image.substr(6 * kPage, 3 * kPage);
  // The pipe gave its two descriptors in the last of these pages, and the bytes that came back through it then ran over them.
  const int32_t fds[2] = {3, 4};
  tail.replace(2 * kPage, 8, std::string((const char *) fds, 8));
  tail.replace(4090, 5000, image.substr(4 * kPage + 4000, 5000));
  CHECK_EQ(g.host.out.size(), want.size() + tail.size());
  CHECK_EQ(g.host.out.substr(0, want.size()) == want, true);
  CHECK_EQ(g.host.out.substr(want.size()) == tail, true);
  CHECK_EQ(g.host.in.size(), 0);
  CHECK_EQ(s.unknown + s.too_many, 0);
  // The nine pages of data came in neighbours at a time, not one call each.
  CHECK_EQ(totals_of(g).source_calls < totals_of(g).pages_brought_in, 1);
}

// After the change an instruction that touches a page of the region that no mapping holds gets the signal of a kernel, as does one that
// touches a reservation: the direct region let both through.
TEST_CASE("test_after_the_change_an_unmapped_page_of_the_region_faults") {
  Proc g;
  Guest c;
  c.raw({0x14000000u});   // b main, patched below
  const std::vector<uint64_t> act = add_fault_handler(c, 0);
  const uint64_t main = c.here();
  c.code[0] |= (uint32_t) ((main - 0x400078) / 4) & 0x3ffffffu;
  for (int i = 0; i < 4; i++) {
    c.mov(0, act[i]);
    store(c, 0, kBuf + 0x100 + 8 * i);
  }
  c.sys(NR_rt_sigaction, {11, kBuf + 0x100, 0, 8});
  c.sys(NR_mmap, {kStackLo - 4 * kPage, 4 * kPage, 0, 0x32, ~0ull, 0}, 20);   // a reservation, below the stack
  c.spin();
  c.mov(1, kStackLo - 3 * kPage);
  c.raw({ldr(0, 1, 0)});
  c.mov(9, kRec);
  c.raw({ldr(21, 9, 8), ldr(22, 9, 16), ldr(23, 9, 48)});  // si_code, si_addr and the syndrome of the first fault
  c.mov(1, kStackLo - 8 * kPage);                          // below the reservation nothing is mapped
  c.raw({str(0, 1, 0)});
  c.raw({ldr(24, 9, 8), ldr(25, 9, 16), ldr(26, 9, 48)});
  c.sys(NR_mprotect, {kStackLo - 4 * kPage, 4 * kPage, 3}, 27);
  c.mov(1, kStackLo - 3 * kPage);
  c.raw({ldr(28, 1, 0)});                                  // the opened reservation reads as zeros
  c.finish();
  g.start(c);
  to_pause(g, c);
  Store s;
  REQUIRE_EQ(change(g, s), ARMU_OK);
  resume(g);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(21), 2);                                    // SEGV_ACCERR
  CHECK_EQ(g.x(22), kStackLo - 3 * kPage);
  CHECK_EQ(g.x(23), 0x9200000f);                           // a data abort from EL0, a read, a permission fault
  CHECK_EQ(g.x(24), 1);                                    // SEGV_MAPERR
  CHECK_EQ(g.x(25), kStackLo - 8 * kPage);
  CHECK_EQ(g.x(26), 0x92000047);                           // a write, a translation fault
  CHECK_EQ(g.x(27), 0);
  CHECK_EQ(g.x(28), 0);
  CHECK_EQ(s.unknown, 0);
}

// Without a handler the process dies by the signal, and the run says where.
TEST_CASE("test_after_the_change_a_fault_without_a_handler_ends_the_process") {
  Proc g;
  Guest c;
  c.spin();
  c.mov(1, 0x2000000);
  c.raw({ldr(0, 1, 0)});
  c.finish();
  g.start(c);
  to_pause(g, c);
  Store s;
  REQUIRE_EQ(change(g, s), ARMU_OK);
  resume(g);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_SIGNAL);
  CHECK_EQ(g.out.signal, 11);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "the program was killed by signal 11 (data read at 0x2000000, pc 0x400084)");
}

// The child of a fork reads the pages of the block its parent came from, writes its own copies, and costs what is resident: the pages
// that neither touches stay in the source for both.
TEST_CASE("test_a_fork_after_the_change_shares_the_source_and_copies_the_resident_pages") {
  Proc g;
  Guest c;
  c.spin();
  put64(c, kData + 16, 0x5555555555555555ull);                 // page 0: resident and changed in the parent
  c.fork(21);
  c.sys(NR_write, {1, kData, 24});                             // the parent's change is the child's
  c.sys(NR_write, {1, kData + kPage, 8});                      // a page that is in the source for both
  put64(c, kData + kPage, 0x6666666666666666ull);
  put64(c, kData, 0x7777777777777777ull);
  c.sys(NR_write, {1, kData + kPage, 8});
  c.sys(NR_exit_group, {3});
  c.parent();
  c.sys(NR_wait4, {~0ull, kBuf, 0, 0}, 22);
  c.spin();
  c.sys(NR_write, {1, kData, 24});                             // the child's stores did not reach the parent
  c.sys(NR_write, {1, kData + kPage, 8});
  c.finish();
  g.start(c, kMemSize, 0, kImage);
  to_pause(g, c);
  std::vector<uint8_t> image(64 * kPage);
  for (size_t i = 0; i < image.size(); i++) image[i] = (uint8_t) (1 + (i / kPage + i) % 250);
  g.put(kData, image.data(), image.size());
  Store s;
  REQUIRE_EQ(change(g, s), ARMU_OK);
  const armu_page_source_totals at_rest = totals_of(g);
  resume(g);
  to_pause(g, c);
  armu_page_source_totals t = totals_of(g);
  CHECK_EQ(t.blocks, 1);
  // Sixty-four pages of data are in the source; parent and child touched two of them, the code and their stacks.
  CHECK_EQ(t.pages_brought_in < 16, 1);
  CHECK_EQ(t.source_bytes >= at_rest.source_bytes - 16 * kPage, 1);
  CHECK_EQ(t.source_bytes <= at_rest.source_bytes, 1);         // the child is gone, and what it had in the source with it
  CHECK_EQ(t.resident_peak_bytes < 32 * kPage, 1);
  CHECK_EQ(s.unknown + s.too_many, 0);
  resume(g);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  std::string want((const char *) image.data(), 24);
  const uint64_t five = 0x5555555555555555ull, six = 0x6666666666666666ull;
  want.replace(16, 8, std::string((const char *) &five, 8));
  const std::string parent_view = want + std::string((const char *) image.data() + kPage, 8);
  CHECK_EQ(g.host.out == parent_view + std::string((const char *) &six, 8) + parent_view, true);
  // Every call of the child named block 0: no block was added for it.
  CHECK_EQ(std::all_of(s.log.begin(), s.log.end(), [](uint64_t key) { return key >> 32 == 0; }), true);
}

// The exit of a process gives its frames back.
TEST_CASE("test_the_exit_of_a_child_gives_its_frames_back") {
  Proc g;
  Guest c;
  c.spin();
  c.sys(NR_rt_sigprocmask, {0, kBuf, 0, 8});                   // SIGUSR1 waits until the parent asks for it
  c.fork(21);
  c.sys(NR_mmap, {0, 64 * kPage, 3, 0x22, ~0ull, 0}, 19);
  c.raw({0xaa1303e9u});                                        // mov x9, x19
  c.mov(10, 1);
  c.mov(11, 64);
  c.raw({0x3900012au, 0x91400529u, 0xf100056bu, 0x54ffffa1u}); // strb w10, [x9]; add x9, x9, #0x1000; subs x11, x11, #1; b.ne
  c.sys(NR_kill, {100, 10});                                   // SIGUSR1, which the parent waits for: the child has its pages now
  c.sys(NR_exit_group, {0});
  c.parent();
  c.sys(NR_rt_sigtimedwait, {kBuf, 0, 0, 8});
  c.spin();
  c.sys(NR_wait4, {~0ull, 0, 0, 0}, 22);
  c.spin();
  c.finish();
  g.start(c);
  const uint64_t usr1 = 1ull << 9;
  g.put(kBuf, &usr1, 8);
  to_pause(g, c);
  Store s;
  REQUIRE_EQ(change(g, s), ARMU_OK);
  // The signal must wait for the parent to ask for it.
  resume(g);
  to_pause(g, c);
  const armu_page_source_totals with_child = totals_of(g);
  CHECK_EQ(with_child.resident_bytes >= 64 * kPage, 1);
  resume(g);
  to_pause(g, c);
  const armu_page_source_totals alone = totals_of(g);
  CHECK_EQ(alone.resident_bytes < 16 * kPage, 1);
  CHECK_EQ(alone.resident_peak_bytes >= with_child.resident_bytes, 1);
  resume(g);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
}

// execve gives the frames of the old program back and leaves none of its pages in the source: the new program gets frames as it touches pages.
TEST_CASE("test_execve_after_the_change_leaves_nothing_in_the_source") {
  Proc g;
  Guest next;
  put64(next, kBuf, 0x6b6f);   // "ok"
  next.sys(NR_write, {1, kBuf, 2}).spin().sys(NR_write, {1, 0x400001, 3}).finish();
  add_program(g, "/next", elf_of(next.code));
  Guest c;
  c.spin().sys(NR_execve, {kPath, 0, 0}, 19).finish();
  g.start(c, kMemSize, 0, kImage);
  g.put_str(kPath, "/next");
  std::vector<uint8_t> image(64 * kPage, 0x5a);
  g.put(kData, image.data(), image.size());
  to_pause(g, c);
  Store s;
  REQUIRE_EQ(change(g, s), ARMU_OK);
  CHECK_EQ(totals_of(g).source_bytes >= 64 * kPage, 1);
  resume(g);
  to_pause(g, next);
  const armu_page_source_totals t = totals_of(g);
  CHECK_EQ(t.source_bytes, 0);
  CHECK_EQ(t.resident_bytes > 0, 1);
  // The image is what the loader wrote; of the stack the program has the pages it touched.
  armu_memory_process q = {};
  REQUIRE_EQ(armu_linux_memory_process(g.p, 0, &q), ARMU_OK);
  CHECK_EQ(t.resident_bytes < q.held_bytes / 2, 1);
  const uint64_t calls = s.calls;
  resume(g);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(std::string(g.host.out.c_str()), "okELF");
  CHECK_EQ(s.calls, calls);   // the new program asks nothing of the source
  CHECK_EQ(s.unknown, 0);
}

// A source that fails stops the run by name: the layer makes up no page, and no errno or signal the guest did not earn.
TEST_CASE("test_a_page_source_that_fails_stops_the_run_by_name") {
  for (const bool by_call : {false, true}) {
    Proc g;
    g.exact_budget = 1;   // a step of one instruction is one instruction
    Guest c;
    c.spin();
    if (by_call) {
      c.sys(NR_write, {1, kData + 3 * kPage, 8}, 19);
    } else {
      c.mov(9, kData + 3 * kPage);
      c.raw({ldr(19, 9, 0)});
    }
    c.sys(NR_write, {1, 0x400001, 3}).finish();
    g.start(c, kMemSize, 0, kImage);
    to_pause(g, c);
    const uint64_t v = 0x0807060504030201ull;
    g.put(kData + 3 * kPage, &v, 8);
    Store s;
    REQUIRE_EQ(change(g, s), ARMU_OK);
    // The code comes in first; then the store breaks.
    resume(g);
    CHECK_EQ(g.step(1), ARMU_LINUX_YIELD);
    s.fail = by_call ? ARMU_ERR_NOMEM : 77;
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_STOP);
    const uint32_t page = (uint32_t) ((kData + 3 * kPage - armu::lnx::kGuestLo) / 4096);
    const std::string want = "page source: block 0, page " + std::to_string(page) + ", count 1 returned " + std::to_string(s.fail);
    CHECK_EQ(std::string(armu_linux_message(g.p)), want.c_str());
    CHECK_EQ(std::string(g.host.out.c_str()), "");
    // A run that stopped stays stopped.
    s.fail = 0;
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_STOP);
  }
}

// A page source that answers ARMU_HOST_FETCH_FIRST (linux.h, "Fetch") ends the step with ARMU_LINUX_FETCH, for an instruction and for a system call
// alike: the step has done nothing the guest can see, the list names the page, and when the source has the page the step is made again and
// the program runs to its end as if the page had been at hand.
TEST_CASE("test_a_page_source_that_answers_fetch_first_ends_the_step_and_the_step_is_made_again") {
  for (const bool by_call : {false, true}) {
    Proc g;
    g.exact_budget = 1;
    Guest c;
    c.spin();
    if (by_call) {
      c.sys(NR_write, {1, kData + 3 * kPage, 8}, 19);
    } else {
      c.mov(9, kData + 3 * kPage);
      c.raw({ldr(19, 9, 0)});
    }
    c.sys(NR_write, {1, 0x400001, 3}).finish();
    g.start(c, kMemSize, 0, kImage);
    to_pause(g, c);
    const uint64_t v = 0x0807060504030201ull;
    g.put(kData + 3 * kPage, &v, 8);
    Store s;
    REQUIRE_EQ(change(g, s), ARMU_OK);
    resume(g);
    CHECK_EQ(g.step(1), ARMU_LINUX_YIELD);
    s.fail = ARMU_HOST_FETCH_FIRST;
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_FETCH);
    const uint32_t page = (uint32_t) ((kData + 3 * kPage - armu::lnx::kGuestLo) / 4096);
    armu_fetch_request r[ARMU_FETCH_REQUESTS_MAX] = {};
    size_t total = 0;
    CHECK_EQ(armu_linux_fetch_requests(g.p, 0, r, ARMU_FETCH_REQUESTS_MAX, &total), ARMU_OK);
    CHECK_EQ(total, (size_t) 1);
    CHECK_EQ(r[0].kind, ARMU_FETCH_PAGES);
    CHECK_EQ(r[0].block, 0u);
    CHECK_EQ(r[0].page, page);
    CHECK_EQ(r[0].count, 1u);
    CHECK_EQ(std::string(g.host.out.c_str()), "");   // the call that needed the page has not begun
    char path[8];
    size_t len = 99;
    CHECK_EQ(armu_linux_fetch_path(g.p, 0, path, sizeof path, &len), ARMU_ERR_ARG);   // a request of pages has no path
    CHECK_EQ(len, (size_t) 99);
    // The source has the page now: the step is made again, once.
    s.fail = 0;
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.host.out.size(), by_call ? (size_t) 11 : (size_t) 3);
    CHECK_EQ(memcmp(g.host.out.data(), &v, by_call ? 8 : 0), 0);
    CHECK_EQ(armu_linux_fetch_requests(g.p, 0, nullptr, 0, &total), ARMU_OK);
    CHECK_EQ(total, (size_t) 0);   // after any other result the list is empty
  }
  CHECK_EQ(sizeof(armu_fetch_request), (size_t) 48);
  CHECK_EQ((int) ARMU_LINUX_FETCH, 6);
  size_t len = 99;
  char path[8];
  size_t total = 0;
  CHECK_EQ(armu_linux_fetch_requests(nullptr, 0, nullptr, 0, &total), ARMU_ERR_ARG);
  CHECK_EQ(armu_linux_fetch_path(nullptr, 0, nullptr, 0, nullptr), ARMU_ERR_ARG);
  Proc g;
  Guest c;
  c.finish();
  g.start(c);
  CHECK_EQ(armu_linux_fetch_requests(g.p, 0, nullptr, 0, nullptr), ARMU_ERR_ARG);
  CHECK_EQ(armu_linux_fetch_requests(g.p, 0, nullptr, 1, &total), ARMU_ERR_ARG);
  CHECK_EQ(armu_linux_fetch_path(g.p, 0, nullptr, 1, &len), ARMU_ERR_ARG);
  CHECK_EQ(armu_linux_fetch_path(g.p, 0, path, sizeof path, nullptr), ARMU_ERR_ARG);
  CHECK_EQ(len, (size_t) 99);
}

// The pages a call is named before it runs are those the call touches, not those its count could reach: getdents64 takes at most 64 KiB, and a
// page of the range beyond that stays in the source.
TEST_CASE("test_a_call_names_no_more_than_its_handler_touches") {
  Proc g;
  g.exact_budget = 1;
  g.host.add("/d", true);
  Guest c;
  c.spin().sys(NR_openat, {kAtFdcwd, kPath, kODirectory, 0}, 19).sys(NR_getdents64, {3, kData, 1 << 22}, 20).finish();
  g.start(c, kMemSize, 0, kImage);
  g.put_str(kPath, "/d");
  to_pause(g, c);
  const uint64_t far = kData + 40 * kPage, v = 0x0807060504030201ull;
  g.put(far, &v, 8);
  Store s;
  REQUIRE_EQ(change(g, s), ARMU_OK);
  resume(g);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20) > 0, true);
  const uint64_t key = (far - armu::lnx::kGuestLo) / 4096;
  CHECK_EQ(std::count(s.log.begin(), s.log.end(), key), 0);
}

// With a resident limit the pages that still equal their stored contents lose their frames between two steps, the changed ones stay, and
// an evicted page comes back with its bytes when the guest touches it again.
TEST_CASE("test_a_resident_limit_evicts_the_pages_that_hold_their_stored_contents") {
  Proc g;
  Guest c;
  c.spin();
  c.sys(NR_write, {1, kData, 64 * kPage}, 19);
  put64(c, kData + 5 * kPage + 8, 0x1234567812345678ull);
  put64(c, kData + 40 * kPage, 0x0f0e0d0c0b0a0908ull);
  c.spin();
  c.sys(NR_write, {1, kData, 64 * kPage}, 20);
  c.spin();
  c.finish();
  g.start(c, kMemSize, 0, kImage);
  to_pause(g, c);
  std::string image(64 * kPage, 0);
  for (size_t i = 0; i < image.size(); i++) image[i] = (char) (1 + (i / kPage * 7 + i) % 251);
  g.put(kData, image.data(), image.size());
  Store s;
  REQUIRE_EQ(change(g, s), ARMU_OK);
  resume(g);
  to_pause(g, c);
  CHECK_EQ(g.x(19), 64 * kPage);
  CHECK_EQ(g.host.out.size(), image.size());
  CHECK_EQ(g.host.out == image, true);
  armu_page_source_totals t = totals_of(g);
  CHECK_EQ(t.resident_bytes >= 64 * kPage, 1);
  CHECK_EQ(t.pages_evicted, 0);
  const uint64_t limit = 8 * kPage, over = (t.resident_bytes - limit) / kPage, calls = t.source_calls;
  // The pages came from the source and nothing stored to them since: they go without a call of the source, which would fail now.
  s.fail = 5;
  REQUIRE_EQ(armu_linux_set_resident_limit(g.p, limit), ARMU_OK);   // evicts at the call
  s.fail = 0;
  t = totals_of(g);
  CHECK_EQ(t.source_calls, calls);
  CHECK_EQ(t.resident_limit_bytes, limit);
  CHECK_EQ(t.pages_evicted, over);                          // as many as were above the limit, and no more
  CHECK_EQ(t.resident_bytes, limit);
  CHECK_EQ(t.resident_peak_bytes >= 64 * kPage, 1);
  const uint64_t evicted = t.pages_evicted, brought = t.pages_brought_in;
  g.host.out.clear();
  resume(g);
  to_pause(g, c);                                              // evicts at the end of the step
  std::string changed = image;
  const uint64_t a = 0x1234567812345678ull, b = 0x0f0e0d0c0b0a0908ull;
  changed.replace(5 * kPage + 8, 8, std::string((const char *) &a, 8));
  changed.replace(40 * kPage, 8, std::string((const char *) &b, 8));
  CHECK_EQ(g.host.out == changed, true);
  t = totals_of(g);
  CHECK_EQ(t.pages_brought_in >= brought + 48, 1);          // the evicted pages came back
  CHECK_EQ(t.pages_evicted >= evicted + 48, 1);
  CHECK_EQ(t.resident_bytes <= limit, 1);
  CHECK_EQ(t.resident_bytes >= 2 * kPage, 1);               // the two changed pages are kept nowhere else
  CHECK_EQ(s.unknown + s.too_many, 0);
  // No limit again: nothing more is evicted.
  REQUIRE_EQ(armu_linux_set_resident_limit(g.p, 0), ARMU_OK);
  resume(g);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(totals_of(g).pages_evicted, t.pages_evicted);
}

// Where the changed pages alone are more than the limit, an eviction comes again only when a sixteenth of the limit, at least 16 pages, has
// been added, not at every page.
TEST_CASE("test_inside_a_step_the_pages_that_hold_their_stored_contents_are_evicted") {
  constexpr uint64_t kPages = 256;
  for (const bool store : {false, true}) {
    Guest c;
    c.spin();
    c.mov(9, kData);
    c.mov(11, kPages);
    if (store) c.raw({0xf9000129u});                                     // str x9, [x9]
    else c.raw({0xf940012cu});                                           // ldr x12, [x9]
    c.raw({0x91400529u, 0xf100056bu, 0x54ffffa1u});                      // add x9, x9, #4096; subs x11, x11, #1; b.ne
    c.finish();
    Proc g;
    g.start(c, kMemSize, 0, kImage);
    to_pause(g, c);
    const std::string image(kPages * kPage, 1);
    g.put(kData, image.data(), image.size());
    Store s;
    REQUIRE_EQ(change(g, s), ARMU_OK);
    const uint64_t limit = 64 * kPage;
    REQUIRE_EQ(armu_linux_set_resident_limit(g.p, limit), ARMU_OK);
    resume(g);
    g.run();   // one step without a budget
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    const armu_page_source_totals t = totals_of(g);
    if (!store) {
      CHECK_EQ(t.resident_peak_bytes <= limit + 16 * kPage, true);
      CHECK_EQ(t.evictions_above_limit, 0);
    } else {
      CHECK_EQ(t.resident_bytes >= kPages * kPage, true);
      CHECK_EQ(t.evictions_above_limit > 0, true);
      CHECK_EQ(t.evictions_above_limit <= kPages / 16, true);
    }
  }
}

// A thread that waits inside a system call goes on after the change with its registers, and its call ends as it would have.
TEST_CASE("test_a_thread_that_waits_keeps_its_registers_across_the_change") {
  Proc g;
  g.host.in_open = true;
  Guest c;
  c.mov(19, 0x1111);
  c.mov(27, 0x2727);
  c.sys(NR_read, {0, kBuf, 4}, 20);     // waits for the host
  c.raw({0x8b1b0273u});                 // add x19, x19, x27
  c.sys(NR_write, {1, kBuf, 4});
  c.finish();
  g.start(c);
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  Store s;
  REQUIRE_EQ(change(g, s), ARMU_OK);
  g.host.in = "pong";
  armu_linux_notify(g.p);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0x1111 + 0x2727);
  CHECK_EQ(g.x(20), 4);
  CHECK_EQ(std::string(g.host.out.c_str()), "pong");
}

// Every thread of a process gets a cpu of the new engine with its registers: a thread parked in a futex wait goes on from its call with the
// registers, the stack and the thread pointer it had.
TEST_CASE("test_the_threads_of_a_process_keep_their_registers_across_the_change") {
  Proc g;
  g.host.in_open = true;
  Guest c;
  thread(c, 19, kStacks, kBuf, 0x1234);
  c.mov(25, 0xbbb);
  c.sys(NR_futex, {kBuf + 0x40, kFutexWait, 0, 0}, 26);
  store(c, 25, kBuf + 0x10);
  store(c, 26, kBuf + 0x18);
  c.raw({0xd53bd040u});                                    // mrs x0, tpidr_el0
  store(c, 0, kBuf + 0x20);
  c.raw({0x910003e0u});                                    // mov x0, sp
  store(c, 0, kBuf + 0x28);
  c.sys(NR_exit, {0});
  c.parent()
      .sys(NR_read, {0, kBuf + 0x80, 4}, 20)               // waits for the host while the thread waits for its futex
      .sys(NR_futex, {kBuf + 0x40, kFutexWake, 1}, 21)
      .sys(NR_futex, {kBuf, kFutexWait, 101, 0}, 22)       // pthread_join
      .sys(NR_write, {1, kBuf + 0x10, 0x20})
      .finish();
  g.start(c, kMemSize, kWords);
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  Store s;
  REQUIRE_EQ(change(g, s), ARMU_OK);
  g.host.in = "go!!";
  armu_linux_notify(g.p);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 101);
  CHECK_EQ(g.x(20), 4);
  CHECK_EQ(g.x(21), 1);                                    // the wake found the thread
  const uint64_t want[4] = {0xbbb, 0, 0x1234, kStacks};
  CHECK_EQ(g.host.out == std::string((const char *) want, sizeof want), true);
  CHECK_EQ(s.unknown, 0);
}

// A page of the block that holds a page of a lazy area gives its place to a mapping of the direct region that takes it. In the source the
// lazy page is known by that place, so it comes in before it moves, and reads as it was stored, in this process and in a child.
TEST_CASE("test_a_mapping_that_takes_the_place_of_stored_lazy_pages_keeps_their_bytes") {
  Proc g;
  constexpr uint64_t kBase = 0x1000000, kArea = 16 * kMiB, kReserved = 36 * kMiB;   // the area is more than the pages below the image
  Guest c;
  reserve_over_a_lazy_area(c, kBase, kArea, kReserved);
  c.spin();
  c.sys(NR_mprotect, {kBase, 64 * kPage, 3}, 19);          // the reservation opens over 64 pages that the lazy area holds
  count_damaged_pages(c, kArea);
  c.raw({0xaa0c03f4u});                                    // mov x20, x12
  poke(c, kBase + 5 * kPage, 7);
  peek(c, kBase + 5 * kPage, 21);
  peek(c, kBase + 6 * kPage, 22);                          // an opened page reads as zeros, not as the lazy page that lay there
  c.spin();
  c.fork(23);
  count_damaged_pages(c, kArea);
  c.raw({0xaa0c03e0u});                                    // mov x0, x12
  c.mov(8, NR_exit_group);
  c.raw({0xd4000001u});
  c.parent();
  c.sys(NR_wait4, {~0ull, kBuf, 0, 0}, 24);
  c.mov(9, kBuf);
  c.raw({ldrw(25, 9, 0)});
  count_damaged_pages(c, kArea);
  c.finish();
  g.start(c);
  to_pause(g, c);
  Store s;
  REQUIRE_EQ(change(g, s), ARMU_OK);
  const armu_page_source_totals at_rest = totals_of(g);
  CHECK_EQ(at_rest.source_bytes >= kArea - 16 * kPage, 1); // every page of the area but the sixteen that hold the byte 0
  resume(g);
  to_pause(g, c);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), 7);
  CHECK_EQ(g.x(22), 0);
  // With a limit of nothing every page that still equals its stored contents goes; the pages that moved are kept nowhere else and stay.
  REQUIRE_EQ(armu_linux_set_resident_limit(g.p, 0), ARMU_OK);
  REQUIRE_EQ(armu_linux_set_resident_limit(g.p, kPage), ARMU_OK);
  armu_page_source_totals t = totals_of(g);
  CHECK_EQ(t.pages_evicted >= 3900, 1);
  CHECK_EQ(t.resident_bytes >= 64 * kPage, 1);
  CHECK_EQ(t.resident_bytes <= 128 * kPage, 1);
  REQUIRE_EQ(armu_linux_set_resident_limit(g.p, 0), ARMU_OK);
  resume(g);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(25), 0);                                    // the child read every page as it was stored
  CHECK_EQ(g.x(12), 0);                                    // and so does the parent after the eviction
  CHECK_EQ(s.unknown + s.too_many, 0);
}

// execve of a program with an interpreter after the change: the loader writes both files through the engine, into frames.
TEST_CASE("test_execve_of_a_dynamic_program_after_the_change_loads_into_frames") {
  Proc g;
  Guest ic;
  ic.sys(NR_brk, {0}, 19);
  ic.raw({0xd2800020u, 0xf94007e1u, 0xd2800042u}).sys(NR_write, {}, 21).finish();   // mov x0, #1; ldr x1, [sp, #8]; mov x2, #2: two bytes of argv[0]
  g.host.add("/lib", true);
  add_program(g, "/lib/ld.so", dyn_elf(ic.code, nullptr));
  Guest mc;
  mc.sys(NR_exit_group, {7});
  add_program(g, "/prog", dyn_elf(mc.code, "/lib/ld.so"));
  Guest c;
  c.spin().sys(NR_execve, {kPath, kIov, 0}, 19).finish();
  g.start(c);
  g.put_str(kPath, "/prog");
  const uint64_t argv[2] = {kPath, 0};
  g.put(kIov, argv, sizeof argv);
  to_pause(g, c);
  Store s;
  REQUIRE_EQ(change(g, s), ARMU_OK);
  resume(g);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.status, 0);
  CHECK_EQ(std::string(g.host.out.c_str()), "/p");
  CHECK_EQ(totals_of(g).source_bytes, 0);
  CHECK_EQ(s.unknown, 0);
}

namespace {
// A program with a lazy area (x20) whose first eight pages hold something when the run changes at the first `b .`; after the change it writes
// them out, which brings them in, writes a page of its own, and waits at a second `b .`; then `then` follows.
Guest lazy_program(const std::function<void(Guest &)> &then) {
  Guest c;
  c.sys(NR_mmap, {0, 2 * kMiB, 3, 0x22, ~0ull, 0}, 20);
  for (uint64_t i = 0; i < 8; i++) put64_at(c, 20, i * kPage + 8 * i, 0x0101010101010101ull * (i + 1));
  c.spin();
  emit_at(c, 20, 0, 8 * kPage);
  put64_at(c, 20, 100 * kPage, 7);   // a page that is in no source, which no eviction takes
  c.spin();
  then(c);
  return c.finish();
}
// Runs c to its second `b .`, changed to a page source at the first.
void to_second_pause(Proc &g, const Guest &c, Store &s) {
  g.start(c, kMemSize, 0, kImage);
  to_pause(g, c);
  REQUIRE_EQ(change(g, s), ARMU_OK);
  resume(g);
  to_pause(g, c);
}
}  // namespace

// An eviction whose unmap the core refuses leaves that page resident, on the page map, with its frame, and stops nothing: the next eviction
// may take it, and the guest reads its bytes all the same.
TEST_CASE("test_an_eviction_the_core_refuses_to_unmap_keeps_the_page_resident") {
  const Guest c = lazy_program([](Guest &c) { emit_at(c, 20, 0, 8 * kPage); });
  armu_page_source_totals t[2] = {};
  std::string out[2];
  for (uint32_t refused = 0; refused < 2; refused++) {
    Proc g;
    Store s;
    to_second_pause(g, c, s);
    armu_linux_test_refuse(refused, 0);
    REQUIRE_EQ(armu_linux_set_resident_limit(g.p, kPage), ARMU_OK);
    armu_linux_test_refuse(0, 0);
    t[refused] = totals_of(g);
    resume(g);
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    out[refused] = g.host.out;
  }
  CHECK_EQ(t[0].resident_bytes, kPage);   // every page that could go went, the page of its own stayed
  CHECK_EQ(t[0].pages_evicted >= 8, true);
  CHECK_EQ(t[1].pages_evicted, t[0].pages_evicted - 1);
  CHECK_EQ(t[1].resident_bytes, t[0].resident_bytes + kPage);
  CHECK_EQ(out[0].size(), 16 * kPage);
  CHECK_EQ(out[1] == out[0], true);
}

// Pages of a lazy area that munmap or MADV_DONTNEED drop leave the page map before their frames are freed; where the core refuses, the frames
// stay and the run stops by name, since the page map still names them.
TEST_CASE("test_a_drop_of_lazy_pages_the_core_refuses_to_unmap_stops_the_run_by_name") {
  for (const bool advise : {false, true}) {
    const Guest c = lazy_program([&](Guest &c) {
      c.raw({0xaa1403e0u});   // mov x0, x20
      c.mov(1, 4 * kPage);
      c.mov(2, 4);            // MADV_DONTNEED (for munmap, a third argument it does not read)
      c.mov(8, advise ? NR_madvise : NR_munmap);
      c.raw({0xd4000001u});
      c.sys(NR_write, {1, 0x400001, 3});
    });
    Proc g;
    Store s;
    to_second_pause(g, c, s);
    armu_linux_test_refuse(1, 0);
    resume(g);
    g.run();
    armu_linux_test_refuse(0, 0);
    CHECK_EQ(g.result, ARMU_LINUX_STOP);
    CHECK_EQ(std::string(armu_linux_message(g.p)), "page source: the page map of the core has no memory for a page");
    CHECK_EQ(g.host.out.size(), 8 * kPage);   // nothing after the call
  }
}

// execve takes the frames of the lazy areas of the old program off the page map before it frees them; where the core refuses, the run stops by
// name and the new program does not start.
TEST_CASE("test_an_execve_whose_reset_the_core_refuses_to_unmap_stops_the_run_by_name") {
  Guest second;
  second.sys(NR_write, {1, 0x400001, 3}).finish();
  const std::vector<uint8_t> file = elf_of(second.code);
  const Guest c = lazy_program([](Guest &c) { c.sys(NR_execve, {kPath, 0, 0}, 25); });
  Proc g;
  g.host.add("/prog", false, std::string(file.begin(), file.end()));
  g.host.files["/prog"].exec = true;
  Store s;
  g.start(c, kMemSize, 0, kImage);
  g.put_str(kPath, "/prog");
  to_pause(g, c);
  REQUIRE_EQ(change(g, s), ARMU_OK);
  resume(g);
  to_pause(g, c);
  armu_linux_test_refuse(1, 0);
  resume(g);
  g.run();
  armu_linux_test_refuse(0, 0);
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "execve of /prog: page source: the page map of the core has no memory for a page");
  CHECK_EQ(g.out.reason, ARMU_STOP_HOST);   // a failure of the page map is the host's, not a feature the layer lacks
  CHECK_EQ(g.host.out.size(), 8 * kPage);
}

// An allocator that has no frame stops the run by name, where a page comes in for an instruction and where a fork copies the resident pages.
TEST_CASE("test_a_frame_the_allocator_does_not_give_stops_the_run_by_name") {
  for (const bool by_fork : {false, true}) {
    const Guest c = lazy_program([&](Guest &c) {
      if (by_fork) c.fork(19).sys(NR_exit_group, {0}).parent();
      else put64_at(c, 20, 40 * kPage, 1);
      c.sys(NR_write, {1, 0x400001, 3});
    });
    Proc g;
    Store s;
    to_second_pause(g, c, s);
    armu_linux_test_refuse(0, by_fork ? 3 : 1);
    resume(g);
    g.run();
    armu_linux_test_refuse(0, 0);
    CHECK_EQ(g.result, ARMU_LINUX_STOP);
    CHECK_EQ(std::string(armu_linux_message(g.p)), "page source: no memory for a frame");
    CHECK_EQ(g.out.reason, ARMU_STOP_MEMORY);
    CHECK_EQ(g.host.out.size(), 8 * kPage);
  }
}

// mremap of a lazy area resizes and moves it without reading its pages, so the call names none of the stored pages it holds.
TEST_CASE("test_mremap_of_a_stored_lazy_area_brings_in_no_page") {
  Proc g;
  g.exact_budget = 1;
  Guest c;
  c.sys(NR_mmap, {0, 2 * kMiB, 3, 0x22, ~0ull, 0}, 20);
  for (uint64_t i = 0; i < 8; i++) put64_at(c, 20, i * kPage + 8 * i, 0x0101010101010101ull * (i + 1));
  c.spin();
  c.raw({0xaa1403e0u});   // mov x0, x20
  c.mov(1, 2 * kMiB);
  c.mov(2, 4 * kMiB);
  c.mov(3, 1);            // MREMAP_MAYMOVE
  c.mov(8, NR_mremap);
  c.raw({0xd4000001u});   // svc #0
  c.raw({0xaa0003f5u});   // mov x21, x0
  c.finish();
  g.start(c, kMemSize, 0, kImage);
  to_pause(g, c);
  Store s;
  REQUIRE_EQ(change(g, s), ARMU_OK);
  resume(g);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ((int64_t) g.x(21) > 0, true);
  CHECK_EQ(s.pages.size() >= 8, true);   // the pages are stored
  CHECK_EQ(s.log.size() <= 1, true);        // the page of the code is the only one the run asked for, not one of the area
}

// mremap that moves a lazy area takes its frames off the page map at the old addresses before it shows them at the new ones; where the core refuses,
// the run stops by name and no frame is mapped at two addresses, one of which the next munmap would free under the other.
TEST_CASE("test_a_move_of_lazy_pages_the_core_refuses_to_unmap_stops_the_run_by_name") {
  const Guest c = lazy_program([](Guest &c) {
    c.raw({0xaa1403e0u});                // mov x0, x20: the area ends at the top of the lazy addresses, so it cannot grow in place and moves
    c.mov(1, 2 * kMiB);
    c.mov(2, 4 * kMiB);
    c.mov(3, 1);                         // MREMAP_MAYMOVE
    c.mov(8, NR_mremap);
    c.raw({0xd4000001u, 0xaa0003f5u});   // svc #0; mov x21, x0
    c.sys(NR_write, {1, 0x400001, 3});
  });
  Proc g;
  Store s;
  to_second_pause(g, c, s);
  CHECK_EQ(g.x(20) + 2 * kMiB, 1ull << 47);
  armu_linux_test_refuse(1, 0);
  resume(g);
  g.run();
  armu_linux_test_refuse(0, 0);
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "mremap: the page map of the core has no memory for the pages that move");
  CHECK_EQ(g.host.out.size(), 8 * kPage);   // nothing after the call
}

// The totals end in four words that are zero, the place of later counters.
TEST_CASE("test_the_totals_are_128_bytes_and_their_reserved_words_are_zero") {
  CHECK_EQ(sizeof(armu_page_source_totals), (size_t) 128);
  Proc g;
  Guest c;
  c.finish();
  g.start(c);
  armu_page_source_totals t;
  memset(&t, 0xee, sizeof t);
  REQUIRE_EQ(armu_linux_page_source_totals(g.p, &t), ARMU_OK);
  for (const uint64_t word : t.reserved) CHECK_EQ(word, 0u);
}
