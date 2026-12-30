// Tests of the calls of the group memory (guest memory; crates/linux/src/calls/memory.rs). The tests use the host table, assembler and process
// fixture of linux_fixture.h.
#include "../linux_fixture.h"
#include "memory.h"
#include "report.h"
#include "threads.h"


namespace {

constexpr uint64_t kNrMsync = 227, kNrMlock = 228, kNrMunlock = 229, kNrMlockall = 230, kNrMunlockall = 231, kNrMlock2 = 284;
constexpr int64_t kSigkill = 9;
const char *const kKilled = "the program was killed by signal 9 (out of memory: it touched more pages than the configured guest memory holds)";

// Guest code: count private anonymous mappings of len bytes; the address of the last is kept in x(save).
void map_many(Guest &c, int count, uint64_t len, unsigned save) {
  for (int i = 0; i < count; i++) c.sys(NR_mmap, {0, len, 3, 0x22, ~0ull, 0}, save);
}
// Guest code: count fixed mappings of one page each, every second page from base up. x0 keeps the result of the last one.
void map_apart(Guest &c, uint64_t base, uint64_t count) {
  c.mov(19, base);
  c.mov(20, count);
  const size_t top = c.code.size();
  c.raw({0xaa1303e0u});   // mov x0, x19
  c.mov(1, 0x1000);
  c.mov(2, 3);
  c.mov(3, 0x32);
  c.mov(4, ~0ull);
  c.mov(5, 0);
  c.mov(8, NR_mmap);
  c.raw({0xd4000001u, 0x91400a73u, 0xf1000694u});   // svc #0; add x19, x19, #0x2000; subs x20, x20, #1
  c.raw({0x54000001u | ((uint32_t) (top - c.code.size()) & 0x7ffff) << 5});   // b.ne top
}
// The free memory that the sysinfo stored at buf reports.
uint64_t free_ram(const Proc &g, uint64_t buf) { return g.get64(buf + 40); }

}  // namespace

// The layer keeps no lock, so MS_INVALIDATE has no locked page to fail over.
TEST_CASE("test_msync_invalidate_succeeds_after_the_errors_of_the_arguments") {
  Proc g;
  Guest c;
  c.sys(kNrMsync, {0x400000, 0x1000, 2 | 8}, 19)  // an unknown flag
      .sys(kNrMsync, {0x400000, 0x1000, 2}, 20)   // MS_INVALIDATE
      .finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), (uint64_t)-22);
  CHECK_EQ(g.x(20), 0);
}

// A lock is a check of the range and of the flags: the layer keeps none and refuses none for its size.
TEST_CASE("test_mlock_family_checks_the_range_and_the_flags") {
  Proc g;
  Guest c;
  c.sys(kNrMlock, {0x400000, 0x1000}, 19)
      .sys(kNrMunlock, {0x400000, 0x1000}, 20)
      .sys(kNrMlock2, {0x400000, 0x1000, 1}, 21)    // MLOCK_ONFAULT
      .sys(kNrMlock2, {0x400000, 0x1000, 2}, 22)    // an unknown flag
      .sys(kNrMlockall, {4}, 23)                    // MCL_ONFAULT alone
      .sys(kNrMlockall, {(1ull << 32) | 3}, 24)     // the flags are an int
      .sys(kNrMunlockall, {}, 25)
      .sys(kNrMlock, {0x1000, 0x1000}, 26)          // below the first guest address
      .finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.x(22), (uint64_t)-22);
  CHECK_EQ(g.x(23), (uint64_t)-22);
  CHECK_EQ(g.x(24), 0);
  CHECK_EQ(g.x(25), 0);
  CHECK_EQ(g.x(26), (uint64_t)-12);
}

TEST_CASE("test_direct_mmap_places_only_eligible_mappings_that_fit") {
  Proc g;
  Guest c;
  const uint64_t fixed = kLazyHi - 512 * kMiB;
  c.sys(NR_mmap, {0, kMiB, 3, 0x22, ~0ull, 0}, 19)
      .sys(NR_mmap, {0, 2 * kMemSize, 3, 0x22, ~0ull, 0}, 20)
      .sys(NR_mmap, {fixed, kMiB, 3, 0x22, ~0ull, 0}, 21)
      .sys(NR_mmap, {fixed, kMiB, 3, 0x100022, ~0ull, 0}, 22)
      .sys(NR_mmap, {fixed, kMiB, 3, 0x100022, ~0ull, 0}, 23)
      .finish();
  SUBCASE("at creation") {
    g.direct_mmap = 1;
    g.start(c);
  }
  SUBCASE("on an existing run") {
    g.start(c);
    CHECK_EQ(armu_linux_set_direct_mmap(nullptr, 1), ARMU_ERR_ARG);
    CHECK_EQ(armu_linux_set_direct_mmap(g.p, 2), ARMU_ERR_ARG);
    REQUIRE_EQ(armu_linux_set_direct_mmap(g.p, 1), ARMU_OK);
  }
  g.run();
  REQUIRE_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), kStackLo - kMiB);
  CHECK_EQ(g.x(20), kLazyHi - 2 * kMemSize);
  CHECK_EQ(g.x(21), fixed);             // the address is a hint, which is free
  CHECK_EQ(g.x(22), -kEexist);
  CHECK_EQ(g.x(23), -kEexist);
}

// A private anonymous mapping of 1 MiB or more is a lazy area: it may be larger than the memory of the process, and holds memory for the pages
// that were touched only. mincore tells them apart.
TEST_CASE("test_a_large_mapping_holds_no_memory_until_its_pages_are_touched") {
  Proc g;
  Guest c;
  const uint64_t len = 256 * kMiB, a = kLazyHi - len;
  c.sys(NR_sysinfo, {kBuf})
      .sys(NR_mmap, {0, len, 3, 0x22, ~0ull, 0}, 19)       // four times the memory of the process
      .sys(NR_sysinfo, {kBuf + 0x100});
  peek(c, a + 5 * kPage, 20);                               // a page nothing wrote reads as zeros
  poke(c, a, 0x11);
  poke(c, a + len - 1, 0x22);
  c.sys(NR_sysinfo, {kBuf + 0x200})
      .sys(NR_mincore, {a, 7 * kPage, kBuf + 0x300}, 21)
      .sys(NR_mincore, {a + len - 2 * kPage, 2 * kPage, kBuf + 0x310}, 22);
  peek(c, a, 23);
  peek(c, a + len - 1, 24);
  c.finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), a);
  CHECK_EQ(free_ram(g, kBuf + 0x100), free_ram(g, kBuf));
  CHECK_EQ(free_ram(g, kBuf + 0x200), free_ram(g, kBuf) - 3 * kPage);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.x(22), 0);
  CHECK_EQ(memcmp(g.get(kBuf + 0x300, 7).data(), "\1\0\0\0\0\1\0", 7), 0);
  CHECK_EQ(memcmp(g.get(kBuf + 0x310, 2).data(), "\0\1", 2), 0);
  CHECK_EQ(g.x(23), 0x11);
  CHECK_EQ(g.x(24), 0x22);
}

// The memory of the process is the limit of the pages it holds: the touch that needs one more kills it, as a kernel kills a process over its limit.
TEST_CASE("test_a_touch_beyond_the_memory_of_the_process_kills_it") {
  Proc g;
  Guest c;
  c.sys(NR_mmap, {0, 64 * kMiB, 3, 0x22, ~0ull, 0}, 19);
  touch_pages(c, kLazyHi - 64 * kMiB, 0);
  c.finish();
  g.start(c, kSmallMem);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_SIGNAL);
  CHECK_EQ(g.out.signal, 9);
  CHECK_EQ(std::string(armu_linux_message(g.p)), kKilled);
}

TEST_CASE("a_signal_frame_on_an_untouched_alternate_stack_reports_why_it_failed") {
  constexpr uint64_t len = 64 * kMiB, base = kLazyHi - len;
  Proc probe;
  Guest query;
  query.sys(NR_mmap, {0, len, 3, 0x22, ~0ull, 0}).sys(NR_sysinfo, {kBuf}).finish();
  probe.start(query, kSmallMem);
  probe.run();
  const uint64_t pages = free_ram(probe, kBuf) / kPage;
  REQUIRE_GT(pages, 0u);
  for (bool fault : {false, true}) {
    for (bool exhausted : {false, true}) {
      CAPTURE(fault);
      CAPTURE(exhausted);
      Proc g;
      static armu_host_process_exit event;
      event = {};
      g.table.process_exit = [](void *, const armu_host_process_exit *e) { event = *e; };
      Guest c;
      c.sys(NR_mmap, {0, len, 3, 0x22, ~0ull, 0}, 19)
          .sys(NR_sigaltstack, {kBuf, 0}, 20)
          .sys(NR_rt_sigaction, {11, kBuf + 32, 0, 8}, 21);
      if (exhausted) touch_pages(c, base, pages);
      c.mov(22, 1);
      if (fault) peek(c, 0x10, 23);
      else c.sys(NR_kill, {100, 11});
      c.finish();
      const auto act = add_fault_handler(c, kSaOnstack);
      g.start(c, kSmallMem);
      const uint64_t stack[] = {exhausted ? kLazyHi - 65536 : 0x1000, 0, 65536};
      g.put(kBuf, stack, sizeof stack);
      g.put(kBuf + 32, act.data(), 32);
      g.run();
      CHECK_EQ(g.x(19), base);
      CHECK_EQ(g.x(20), 0);
      CHECK_EQ(g.x(21), 0);
      CHECK_EQ(g.x(22), 1);
      CHECK_EQ(g.result, ARMU_LINUX_SIGNAL);
      CHECK_EQ(g.out.signal, exhausted ? 9 : 11);
      if (exhausted) CHECK_EQ(std::string(armu_linux_message(g.p)), kKilled);
      CHECK_EQ(event.wstatus, exhausted ? 9 : 11);
      CHECK_EQ(event.signal_code, 0x80);
      CHECK_EQ(event.fault_address, 0u);
    }
  }
}

// A child that touches too much dies by SIGKILL, and its parent goes on.
TEST_CASE("test_a_child_that_touches_too_much_is_killed_and_its_parent_waits_for_it") {
  Proc g;
  Guest c;
  c.sys(NR_mmap, {0, 64 * kMiB, 3, 0x22, ~0ull, 0}, 19).fork();
  touch_pages(c, kLazyHi - 64 * kMiB, 0);
  c.parent().sys(NR_wait4, {~0ull, kBuf, 0, 0}, 20).sys(NR_sysinfo, {kBuf + 0x100}).finish();
  g.start(c, kSmallMem);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), 101);
  CHECK_EQ(g.get32(kBuf), kSigkill);                        // killed by signal 9
}

// The same inside a system call: a read into pages that have no memory, when none is free.
TEST_CASE("test_a_system_call_that_needs_a_page_beyond_the_memory_kills_the_process") {
  Proc g;
  g.host.in = std::string(16 * kMiB, 'x');
  Guest c;
  c.sys(NR_mmap, {0, 64 * kMiB, 3, 0x22, ~0ull, 0}, 19);
  touch_pages(c, kLazyHi - 13 * kMiB, 13 * kMiB / kPage);   // leaves less than the 1 MiB that a read moves
  c.sys(NR_read, {0, kLazyHi - 64 * kMiB, 16 * kMiB}, 20).finish();
  g.start(c, kSmallMem);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_SIGNAL);
  CHECK_EQ(g.out.signal, 9);
  CHECK_EQ(std::string(armu_linux_message(g.p)), kKilled);
}

// Advice 100 is MADV_HWPOISON, which only a kernel with memory-failure handling obeys: the layer is a kernel without it, so the advice does not exist.
TEST_CASE("test_madvise_advice_100_is_einval") {
  Proc g;
  Guest c;
  const uint64_t a = 0x2000000;   // in the direct region
  c.sys(NR_mmap, {a, 2 * kPage, 3, 0x32, ~0ull, 0}, 19)   // MAP_FIXED, so that the address is known
      .sys(NR_madvise, {a, 2 * kPage, 100}, 20)
      .finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), a);
  CHECK_EQ(g.x(20), -kEinval);
}

// MADV_DONTNEED, munmap of a part and a fixed mapping over a part give the pages back: they are free again, and what stays mapped reads as zeros.
TEST_CASE("test_madvise_munmap_and_a_fixed_mapping_give_the_pages_of_a_lazy_area_back") {
  Proc g;
  Guest c;
  const uint64_t len = 4 * kMiB, a = kLazyHi - len;
  c.sys(NR_mmap, {0, len, 3, 0x22, ~0ull, 0}, 19);
  poke(c, a, 1);
  poke(c, a + kPage, 2);
  poke(c, a + 2 * kMiB, 3);
  poke(c, a + len - kPage, 4);
  c.sys(NR_sysinfo, {kBuf})
      .sys(NR_madvise, {a, 2 * kPage, 4}, 20)               // MADV_DONTNEED: two pages
      .sys(NR_sysinfo, {kBuf + 0x100});
  peek(c, a, 21);                                           // zeros again, in a page that is new
  c.sys(NR_munmap, {a + kMiB, 2 * kMiB}, 22)                // the middle, with one page
      .sys(NR_mincore, {a, len, kBuf + 0x400}, 23)          // across the hole
      .sys(NR_mprotect, {a, len, 1}, 24)
      .sys(NR_mprotect, {a, kMiB, 1}, 25)
      .sys(NR_mmap, {a + len - 2 * kPage, 2 * kPage, 3, 0x32, ~0ull, 0}, 26);   // MAP_FIXED over the last two pages
  peek(c, a + len - kPage, 27);
  c.sys(NR_sysinfo, {kBuf + 0x200}).finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(free_ram(g, kBuf + 0x100), free_ram(g, kBuf) + 2 * kPage);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.x(22), 0);
  CHECK_EQ(g.x(23), -kEnomem);
  CHECK_EQ(g.x(24), -kEnomem);
  CHECK_EQ(g.x(25), 0);
  CHECK_EQ(g.x(26), a + len - 2 * kPage);
  CHECK_EQ(g.x(27), 0);
  // Two pages came back by the advice, one by munmap and one by the fixed mapping; the two reads took one each.
  CHECK_EQ(free_ram(g, kBuf + 0x200), free_ram(g, kBuf) + 2 * kPage);
}

// mremap of a lazy area moves its pages without a copy, gives back the pages it cuts off, and grows in place into free addresses. An area of
// the direct region that grows to 1 MiB becomes a lazy area with its bytes.
TEST_CASE("test_mremap_moves_shrinks_and_grows_a_lazy_area") {
  Proc g;
  Guest c;
  const uint64_t a = kLazyHi - 2 * kMiB, b = kLazyHi - 6 * kMiB, small = kStackLo - kPage;
  c.sys(NR_mmap, {0, 2 * kMiB, 3, 0x22, ~0ull, 0}, 19);
  poke(c, a, 0x5a);
  poke(c, a + 2 * kMiB - kPage, 0x6b);
  c.sys(NR_sysinfo, {kBuf})
      .sys(NR_mremap, {a, 2 * kMiB, 4 * kMiB, 0}, 20)       // nothing is free above it
      .sys(NR_mremap, {a, 2 * kMiB, 4 * kMiB, 1}, 21);      // MREMAP_MAYMOVE
  peek(c, b, 22);
  peek(c, b + 2 * kMiB - kPage, 23);
  c.sys(NR_sysinfo, {kBuf + 0x100})
      .sys(NR_mremap, {b, 4 * kMiB, kMiB, 0}, 24)           // cuts the second touched page off
      .sys(NR_mremap, {b, kMiB, 2 * kMiB, 0}, 25)           // in place
      .sys(NR_sysinfo, {kBuf + 0x200})
      .sys(NR_mmap, {0, kPage, 3, 0x22, ~0ull, 0}, 26);     // an area of the direct region
  poke(c, small, 0x7c);
  c.sys(NR_mremap, {small, kPage, 2 * kMiB, 1}, 27);
  peek(c, a, 28);                                           // it went where the first area was
  c.sys(NR_mremap, {kLazyHi - 3 * kMiB, kPage, 2 * kPage, 1}, 18).finish();   // not mapped
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), a);
  CHECK_EQ(g.x(20), -kEnomem);
  CHECK_EQ(g.x(21), b);
  CHECK_EQ(g.x(22), 0x5a);
  CHECK_EQ(g.x(23), 0x6b);
  CHECK_EQ(free_ram(g, kBuf + 0x100), free_ram(g, kBuf));
  CHECK_EQ(g.x(24), b);
  CHECK_EQ(g.x(25), b);
  CHECK_EQ(free_ram(g, kBuf + 0x200), free_ram(g, kBuf) + kPage);
  CHECK_EQ(g.x(26), small);
  CHECK_EQ(g.x(27), a);
  CHECK_EQ(g.x(28), 0x7c);
  CHECK_EQ(g.x(18), -kEfault);
}

TEST_CASE("test_fixed_moves_do_not_raise_the_peak_even_when_the_source_stays_mapped") {
  for (const uint64_t from : {12 * kMiB, kLazyHi - 8 * kMiB}) {
    for (const uint64_t to : {16 * kMiB, kLazyHi - 16 * kMiB}) {
      for (const int flags : {3, 7}) {
        Guest c;
        c.sys(NR_mmap, {from, kMiB, 3, 0x32, ~0ull, 0});
        touch_pages(c, from, kMiB / kPage);
        c.sys(NR_mremap, {from, kMiB, kMiB, (uint64_t) flags, to}, 19);
        peek(c, to + kPage, 20);
        c.finish();
        Proc g;
        g.start(c);
        armu_memory_process before = {}, after = {};
        REQUIRE_EQ(armu_linux_memory_process(g.p, 0, &before), ARMU_OK);
        g.run();
        REQUIRE_EQ(g.result, ARMU_LINUX_EXIT);
        CHECK_EQ(g.x(19), to);
        CHECK_EQ(g.x(20), 1);
        REQUIRE_EQ(armu_linux_memory_process(g.p, 0, &after), ARMU_OK);
        CHECK_EQ(after.held_bytes, before.held_bytes + kMiB);
        CHECK_EQ(after.peak_bytes, after.held_bytes);
      }
    }
  }
}

TEST_CASE("test_a_refused_fixed_move_preserves_both_mappings_and_the_page_count") {
  const uint64_t from = kLazyHi - 8 * kMiB, to = 16 * kMiB;
  Guest c;
  c.sys(NR_mmap, {from, kPage, 3, 0x32, ~0ull, 0});
  c.sys(NR_mmap, {to, kPage, 3, 0x32, ~0ull, 0});
  poke(c, from, 41);
  poke(c, to, 42);
  c.sys(NR_mremap, {from, kPage, kPage, 7, to}, 19);
  peek(c, from, 20);
  peek(c, to, 21);
  c.sys(NR_mremap, {from, kPage, kPage, 7, to}, 22);
  peek(c, to, 23);
  c.finish();
  Proc g;
  g.start(c);
  armu_memory_process before = {}, after = {};
  REQUIRE_EQ(armu_linux_memory_process(g.p, 0, &before), ARMU_OK);
  armu_linux_test_refuse(1, 0);
  g.run();
  armu_linux_test_refuse(0, 0);
  REQUIRE_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEnomem);
  CHECK_EQ(g.x(20), 41);
  CHECK_EQ(g.x(21), 42);
  CHECK_EQ(g.x(22), to);
  CHECK_EQ(g.x(23), 41);
  REQUIRE_EQ(armu_linux_memory_process(g.p, 0, &after), ARMU_OK);
  CHECK_EQ(after.held_bytes, before.held_bytes + kPage);
  CHECK_EQ(after.peak_bytes, before.held_bytes + 2 * kPage);
}

TEST_CASE("test_mremap_fixed_moves_a_lazy_area_over_what_is_at_the_address") {
  Proc g;
  Guest c;
  const uint64_t a = kLazyHi - 2 * kMiB, to = kLazyHi - 8 * kMiB;
  c.sys(NR_mmap, {0, 2 * kMiB, 3, 0x22, ~0ull, 0}, 19);
  poke(c, a, 0x5a);
  c.sys(NR_mremap, {a, 2 * kMiB, 4 * kMiB, 3, to}, 20);
  peek(c, to, 21);
  poke(c, to + 3 * kMiB, 0x6b);
  c.sys(NR_mremap, {to, 4 * kMiB, kPage, 3, a}, 22);
  peek(c, a, 23);
  c.sys(NR_mremap, {to, kPage, kPage, 1}, 24)
      .sys(NR_mremap, {a, kPage, kPage, 3, kStackLo - kPage}, 25);  // the direct region
  peek(c, kStackLo - kPage, 26);
  c.finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(25), kStackLo - kPage);
  CHECK_EQ(g.x(26), 0x5a);
  CHECK_EQ(g.x(20), to);
  CHECK_EQ(g.x(21), 0x5a);
  CHECK_EQ(g.x(22), a);
  CHECK_EQ(g.x(23), 0x5a);
  CHECK_EQ(g.x(24), -kEfault);
}

// The child of a fork has the touched pages of the lazy areas as its own copies, without the pages of MADV_DONTFORK and with those of
// MADV_WIPEONFORK as zeros.
TEST_CASE("test_fork_copies_the_touched_pages_of_a_lazy_area") {
  Proc g;
  Guest c;
  const uint64_t a = kLazyHi - 2 * kMiB;
  c.sys(NR_mmap, {0, 2 * kMiB, 3, 0x22, ~0ull, 0}, 19)
      .sys(NR_madvise, {a + kMiB, kPage, 18}, 20)           // MADV_WIPEONFORK
      .sys(NR_madvise, {a + kMiB + kPage, kPage, 10}, 21);  // MADV_DONTFORK
  poke(c, a, 0x31);
  poke(c, a + kMiB, 0x32);
  poke(c, a + kMiB + kPage, 0x33);
  c.fork().sys(NR_write, {1, a, 1});                        // the child shows what it has
  poke(c, a, 0x44);
  c.sys(NR_write, {1, a + kMiB, 1}).sys(NR_write, {1, a + kMiB + kPage, 1}).sys(NR_write, {1, a, 1}).sys(NR_exit_group, {0}).parent().sys(NR_wait4, {~0ull, 0, 0, 0}, 22);
  peek(c, a, 23);
  peek(c, a + kMiB, 24);
  peek(c, a + kMiB + kPage, 25);
  c.finish();
  g.start(c, kSmallMem);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.host.out.size(), 3);                           // the page of MADV_DONTFORK is not in the child: EFAULT
  CHECK_EQ(memcmp(g.host.out.data(), "\x31\0\x44", 3), 0);
  CHECK_EQ(g.x(23), 0x31);
  CHECK_EQ(g.x(24), 0x32);
  CHECK_EQ(g.x(25), 0x33);
}

// A system call reads zeros from pages that have no memory without giving them any, and a write to them gives memory to the pages it writes.
TEST_CASE("test_system_calls_reach_a_lazy_area_across_its_pages") {
  Proc g;
  g.host.in = "mapdata!";
  Guest c;
  const uint64_t a = kLazyHi - 2 * kMiB;
  c.sys(NR_mmap, {0, 2 * kMiB, 3, 0x22, ~0ull, 0}, 19)
      .sys(NR_sysinfo, {kBuf})
      .sys(NR_write, {1, a + 16 * kPage, 3 * kPage}, 20)
      .sys(NR_sysinfo, {kBuf + 0x100})
      .sys(NR_read, {0, a + kPage - 2, 2 * kMiB - kPage}, 21)   // room for far more than the host has: the bytes cross a page
      .sys(NR_sysinfo, {kBuf + 0x200})
      .sys(NR_write, {1, a + kPage - 2, 8}, 22)
      .finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), 3 * kPage);
  CHECK_EQ(free_ram(g, kBuf + 0x100), free_ram(g, kBuf));
  CHECK_EQ(g.x(21), 8);
  CHECK_EQ(free_ram(g, kBuf + 0x200), free_ram(g, kBuf) - 2 * kPage);
  CHECK_EQ(g.x(22), 8);
  CHECK_EQ(g.host.out.size(), 3 * kPage + 8);
  CHECK_EQ(g.host.out.find_first_not_of('\0'), 3 * kPage);
  CHECK_EQ(g.host.out.compare(3 * kPage, 8, "mapdata!"), 0);
}

// The pages of the lazy areas are pages of the same memory as the heap: when the heap grows over pages that were lent to a lazy area, their
// contents move to other pages and the heap gets zeros.
TEST_CASE("test_the_heap_grows_over_pages_that_a_lazy_area_holds") {
  Proc g;
  Guest c;
  const uint64_t a = kLazyHi - 8 * kMiB;
  c.sys(NR_mmap, {0, 8 * kMiB, 3, 0x22, ~0ull, 0}, 19);
  touch_pages(c, a, 1200);                                  // more pages than lie below the image, so the rest is taken from above the heap
  c.sys(NR_brk, {kBrk0 + 64 * kPage}, 20);
  peek(c, kBrk0 + kPage, 21);
  poke(c, kBrk0 + kPage, 0xee);
  peek(c, a + 1008 * kPage, 22);
  peek(c, a + 1100 * kPage, 23);
  peek(c, a + 1199 * kPage, 24);
  peek(c, a + 7 * kPage, 25);
  c.finish();
  g.start(c, kSmallMem);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), kBrk0 + 64 * kPage);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.x(22), 1008 & 0xff);
  CHECK_EQ(g.x(23), 1100 & 0xff);
  CHECK_EQ(g.x(24), 1199 & 0xff);
  CHECK_EQ(g.x(25), 7);
}

// A small mapping is an area of the direct region while that has room and free pages, and a lazy area after that: mmap does not fail for memory.
TEST_CASE("test_a_small_mapping_is_lazy_when_the_direct_region_is_full") {
  Proc g;
  Guest c;
  const uint64_t len = kMiB / 2, top = armu::lnx::kGuestLo + kSmallMem, stack_lo = top - kSmallMem / 8;
  c.sys(NR_mmap, {0, len, 3, 0x22, ~0ull, 0}, 19);
  map_many(c, 29, len, 20);   // 15 MiB in all; 6 MiB of addresses lie between the end of the image at 8 MiB and the stack, so 12 of them fit
  poke(c, kLazyHi - len, 0x21);
  peek(c, kLazyHi - len, 21);
  c.finish();
  g.start(c, kSmallMem);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), stack_lo - len);
  CHECK_EQ(g.x(20), kLazyHi - 18 * len);
  CHECK_EQ(g.x(21), 0x21);
}

// ru_maxrss is the most memory the process held, in KiB, and for the children the most that a child held that was waited for.
TEST_CASE("test_getrusage_reports_the_most_memory_held") {
  Proc g;
  Guest c;
  const uint64_t a = kLazyHi - 2 * kMiB;
  c.sys(NR_mmap, {0, 2 * kMiB, 3, 0x22, ~0ull, 0}, 19).sys(NR_getrusage, {0, kBuf}, 20).sys(NR_sysinfo, {kBuf + 0x100}).fork();
  touch_pages(c, a, 256);
  c.sys(NR_exit_group, {0}).parent().sys(NR_wait4, {~0ull, 0, 0, 0}, 21).sys(NR_getrusage, {~0ull, kBuf + 0x200}, 22);
  poke(c, a, 1);
  c.sys(NR_getrusage, {0, kBuf + 0x300}, 23).finish();
  g.start(c, kSmallMem);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  const uint64_t held = (kSmallMem - free_ram(g, kBuf + 0x100)) / 1024;
  CHECK_EQ(g.get64(kBuf + 32), held);
  CHECK_EQ(g.get64(kBuf + 0x200 + 32), held + 1024);        // the child touched 256 pages more
  CHECK_EQ(g.get64(kBuf + 0x300 + 32), held + 4);
}

// A process has at most 65530 lazy areas, the default of vm.max_map_count on Linux: the mapping that would be one more fails, as it does there,
// and so does the munmap that would cut an area in two.
TEST_CASE("test_the_number_of_lazy_areas_is_limited") {
  Proc g;
  Guest c;
  const uint64_t base = kLazyHi - 1024 * kMiB, count = 65530;
  map_apart(c, base, count);
  c.raw({0xaa0003f5u})                                                     // mov x21, x0: the last of them
      .sys(NR_mmap, {base + 2 * count * kPage, kPage, 3, 0x32, ~0ull, 0}, 22)   // one more area
      .sys(NR_mmap, {0, 2 * kMiB, 3, 0x22, ~0ull, 0}, 23)
      .sys(NR_munmap, {base, kPage}, 24)                                   // one area less
      .sys(NR_mmap, {0, 2 * kMiB, 3, 0x22, ~0ull, 0}, 25)                  // and one more again
      .sys(NR_munmap, {kLazyHi - 2 * kMiB + kPage, kPage}, 26)             // would cut it in two
      .sys(NR_munmap, {kLazyHi - 2 * kMiB, kPage}, 27)                     // its first page: still one area
      .sys(NR_mremap, {kLazyHi - 2 * kMiB + 3 * kPage, 3 * kPage, kPage, 0}, 19)   // would cut the middle of the area in two
      .sys(NR_munmap, {base + 2 * kPage, kPage}, 20)                       // one area less
      .sys(NR_mremap, {kLazyHi - 2 * kMiB + 3 * kPage, 2 * kPage, 4 * kPage, 1}, 29)   // moves the middle: the old range would split the area
      .finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(21), base + 2 * (count - 1) * kPage);
  CHECK_EQ(g.x(22), -kEnomem);
  CHECK_EQ(g.x(23), -kEnomem);
  CHECK_EQ(g.x(24), 0);
  CHECK_EQ(g.x(25), kLazyHi - 2 * kMiB);
  CHECK_EQ(g.x(26), -kEnomem);
  CHECK_EQ(g.x(27), 0);
  CHECK_EQ(g.x(19), -kEnomem);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(29), -kEnomem);
}

// A buffer in a lazy area whose pages have no memory is filled through a copy of a piece at a time, so the copy is no larger than a piece however much the
// guest asks for, and the call goes on to the next piece: the count is that of the host's answers (tests/unit/linux/files.cpp has the same for a file).
TEST_CASE("test_a_read_into_a_lazy_buffer_without_pages_goes_on_in_pieces") {
  Proc g;
  g.host.in = std::string(16 * kMiB, 'x');
  Guest c;
  c.sys(NR_mmap, {0, 64 * kMiB, 3, 0x22, ~0ull, 0}, 19).sys(NR_read, {0, kLazyHi - 64 * kMiB, 16 * kMiB}, 20).finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), 16 * kMiB);
}

// MAP_FIXED_NOREPLACE maps at the address and never over a page that is mapped (EEXIST), in the direct region and in the lazy areas alike. Ruby's YJIT reserves
// its code region this way with PROT_NONE and opens it with mprotect.
TEST_CASE("test_map_fixed_noreplace_maps_only_where_nothing_is_mapped") {
  Proc g;
  constexpr uint64_t kFlags = 0x22 | 0x100000, kBase = 0x2000000;
  Guest c;
  c.sys(NR_mmap, {kBase, 3 * kPage, 3, 0x32, ~0ull, 0})                      // MAP_FIXED
      .sys(NR_mmap, {kBase, 3 * kPage, 3, kFlags, ~0ull, 0}, 12)              // over it
      .sys(NR_mmap, {kBase + kPage, kPage, 3, kFlags, ~0ull, 0}, 13)          // over the middle
      .sys(NR_mmap, {kBase + 2 * kPage, 2 * kPage, 3, kFlags, ~0ull, 0}, 14)  // over the last page and past it
      .sys(NR_mmap, {kBase, kPage, 3, kFlags | 0x10, ~0ull, 0}, 15)           // with MAP_FIXED too
      .sys(NR_mmap, {kBase + 3 * kPage, kPage, 0, kFlags, ~0ull, 0}, 16)      // free, PROT_NONE
      .sys(NR_mprotect, {kBase + 3 * kPage, kPage, 3}, 17)
      .sys(NR_munmap, {kBase + kPage, kPage})
      .sys(NR_mmap, {kBase + kPage, kPage, 3, kFlags, ~0ull, 0}, 18)          // into the hole
      .sys(NR_mmap, {0x400000, kPage, 3, kFlags, ~0ull, 0}, 19)               // over the image
      .sys(NR_mmap, {kStackLo, kPage, 3, kFlags, ~0ull, 0}, 20)               // over the stack
      .sys(NR_mmap, {kBase + 1, kPage, 3, kFlags, ~0ull, 0}, 21)              // not at a page
      .finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  for (int r : {12, 13, 14, 15, 19, 20}) CHECK_EQ(g.x(r), -kEexist);
  CHECK_EQ(g.x(16), kBase + 3 * kPage);
  CHECK_EQ(g.x(17), 0);
  CHECK_EQ(g.x(18), kBase + kPage);
  CHECK_EQ(g.x(21), -kEinval);
}

TEST_CASE("test_map_fixed_noreplace_over_a_lazy_area_is_eexist_and_beside_it_maps") {
  Proc g;
  constexpr uint64_t kFlags = 0x22 | 0x100000, a = kLazyHi - 2 * kMiB, free = kLazyHi - 4 * kMiB;
  Guest c;
  c.sys(NR_mmap, {0, 2 * kMiB, 3, 0x22, ~0ull, 0}, 11)                       // the area at a
      .sys(NR_mmap, {a, 2 * kMiB, 3, kFlags, ~0ull, 0}, 12)
      .sys(NR_mmap, {a + 100 * kPage, kPage, 3, kFlags, ~0ull, 0}, 13)
      .sys(NR_mmap, {free + kMiB, 2 * kMiB, 3, kFlags, ~0ull, 0}, 14)        // reaches into it
      .sys(NR_mmap, {free, 2 * kMiB, 0, kFlags, ~0ull, 0}, 15)               // beside it, PROT_NONE
      .sys(NR_mmap, {free, 2 * kMiB, 0, kFlags, ~0ull, 0}, 16)               // again
      .sys(NR_mprotect, {free, 2 * kMiB, 3}, 17)
      .sys(NR_munmap, {a + 100 * kPage, kPage})
      .sys(NR_mmap, {a + 100 * kPage, kPage, 3, kFlags, ~0ull, 0}, 18)        // into a hole of it
      .finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(11), a);
  for (int r : {12, 13, 14, 16}) CHECK_EQ(g.x(r), -kEexist);
  CHECK_EQ(g.x(15), free);
  CHECK_EQ(g.x(17), 0);
  CHECK_EQ(g.x(18), a + 100 * kPage);
}

// MAP_HUGETLB: no huge page is reserved, so the kernel refuses with ENOMEM what it could map, and with EINVAL what no size of its could (recorded in
// tests/e2e/linux/memory.c). PHP's opcache takes the ENOMEM as the sign to map ordinary pages.
TEST_CASE("test_map_hugetlb_answers_as_a_kernel_with_no_huge_page_reserved") {
  Proc g;
  constexpr uint64_t kPrivate = 0x22 | 0x40000, kShared = 0x21 | 0x40000, kShift = 26;
  Guest c;
  c.sys(NR_mmap, {0, 2 * kMiB, 3, kPrivate, ~0ull, 0}, 11)
      .sys(NR_mmap, {0, 4 * kMiB, 3, kPrivate, ~0ull, 0}, 12)
      .sys(NR_mmap, {0, kPage, 3, kPrivate, ~0ull, 0}, 13)
      .sys(NR_mmap, {0, 2 * kMiB, 3, kShared, ~0ull, 0}, 14)
      .sys(NR_mmap, {0, 2 * kMiB, 3, kPrivate | 16ull << kShift, ~0ull, 0}, 15)    // 64 KiB
      .sys(NR_mmap, {0, 2 * kMiB, 3, kPrivate | 21ull << kShift, ~0ull, 0}, 16)    // 2 MiB
      .sys(NR_mmap, {0, 32 * kMiB, 3, kPrivate | 25ull << kShift, ~0ull, 0}, 17)   // 32 MiB
      .sys(NR_mmap, {0, 1024 * kMiB, 3, kPrivate | 30ull << kShift, ~0ull, 0}, 18) // 1 GiB
      .sys(NR_mmap, {0x40000000, 2 * kMiB, 3, kPrivate | 0x10, ~0ull, 0}, 19)       // MAP_FIXED
      .finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  for (int r = 11; r <= 19; r++) CHECK_EQ(g.x(r), -kEnomem);
}

TEST_CASE("test_map_hugetlb_with_no_size_or_address_that_a_kernel_takes_is_einval") {
  Proc g;
  constexpr uint64_t kPrivate = 0x22 | 0x40000, kShift = 26;
  Guest c;
  c.sys(NR_mmap, {0, 0, 3, kPrivate, ~0ull, 0}, 11)
      .sys(NR_mmap, {0, 512 * kMiB, 3, kPrivate | 29ull << kShift, ~0ull, 0}, 12)
      .sys(NR_mmap, {0, 2 * kMiB, 3, kPrivate | 34ull << kShift, ~0ull, 0}, 13)
      .sys(NR_mmap, {0, 2 * kMiB, 3, kPrivate | 12ull << kShift, ~0ull, 0}, 14)      // the size of an ordinary page
      .sys(NR_mmap, {0x40001000, 2 * kMiB, 3, kPrivate | 0x10, ~0ull, 0}, 15)        // MAP_FIXED, not at a huge page
      .sys(NR_mmap, {0, ~0ull, 3, kPrivate, ~0ull, 0}, 16)                           // a length that wraps
      .sys(NR_mmap, {0, 2 * kMiB, 3, 0x20 | 0x40000, ~0ull, 0}, 17)                  // neither private nor shared
      .sys(NR_mmap, {0, 2 * kMiB, 3, 0x2 | 0x40000, 99, 0}, 18)                      // a descriptor that is not open
      .sys(NR_mmap, {0, 2 * kMiB, 3, 0x2 | 0x40000, 0, 0}, 19)                       // a file that is no file of huge pages
      .sys(NR_mmap, {0, 2 * kMiB, 3, 0x22 | 21ull << kShift, ~0ull, 0}, 20)          // a size without the flag is ignored
      .finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  for (int r : {11, 12, 13, 14, 15, 16, 17, 19}) CHECK_EQ(g.x(r), -kEinval);
  CHECK_EQ(g.x(18), -9);
  CHECK_LE(1, g.x(20));
}

// The kernel maps what MAP_NORESERVE leaves unreserved, and a touch of it is SIGBUS: the layer has no such page, so the mapping is refused.
TEST_CASE("test_map_hugetlb_with_no_reserve_is_enomem") {
  Proc g;
  Guest c;
  c.sys(NR_mmap, {0, 2 * kMiB, 3, 0x22 | 0x40000 | 0x4000, ~0ull, 0}, 19).finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), (uint64_t)-12);
}

// ---- pages of the direct region that no mapping has taken ----

namespace {

// A child of fork reads its lazy area as the parent wrote it when the advice for the fork covers a reservation whose pages hold that area: the pages
// of the range that no mapping has taken are not the range's to drop or to wipe.
void fork_with_advice_over_a_reservation(uint64_t advice) {
  Proc g;
  constexpr uint64_t kBase = 0x900000, kArea = 4 * kMiB, kReserved = 5 * kMiB;
  Guest c;
  reserve_over_a_lazy_area(c, kBase, kArea, kReserved);
  c.sys(NR_madvise, {kBase, kReserved, advice}, 22);
  c.fork(23);
  count_damaged_pages(c, kArea);
  c.raw({0xf81f0fecu});                                    // str x12, [sp, #-16]!
  c.mov(0, 1);
  c.raw({0x910003e1u});                                    // mov x1, sp
  c.mov(2, 8);
  c.mov(8, NR_write);
  c.raw({0xd4000001u});                                    // the child writes its count to standard output
  c.sys(NR_exit_group, {0});
  c.parent().sys(NR_wait4, {~0ull, 0, 0, 0}, 24).finish();
  g.start(c, kSmallMem);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(22), 0);
  CHECK_EQ(g.x(24), g.x(23));
  CHECK_EQ(g.host.out.size(), 8);
  uint64_t in_child = ~0ull;
  memcpy(&in_child, g.host.out.data(), std::min<size_t>(8, g.host.out.size()));
  CHECK_EQ(in_child, 0);
  CHECK_EQ(damaged_pages(g, kArea), 0);
}

}  // namespace

TEST_CASE("test_madv_dontfork_over_a_reservation_leaves_the_lazy_area_in_its_pages_to_the_child") {
  fork_with_advice_over_a_reservation(10);
}

TEST_CASE("test_madv_wipeonfork_over_a_reservation_leaves_the_lazy_area_in_its_pages_to_the_child") {
  fork_with_advice_over_a_reservation(18);
}

// A system call reads and writes only memory that a mapping holds, as a kernel does: a buffer in a reservation that mprotect has not opened, or where
// nothing is mapped, is EFAULT, and no byte moves. The pages at those addresses are free, or hold a lazy area of the process.
TEST_CASE("test_a_call_whose_buffer_no_mapping_holds_fails_with_efault_and_changes_nothing") {
  Proc g;
  constexpr uint64_t kBase = 0x1000000, kArea = 16 * kMiB, kReserved = 36 * kMiB, kGap = kBase + kReserved + kMiB;   // the gap ends at the stack
  g.host.add("/f", false, std::string(2 * kPage, 'f'));
  Guest c;
  reserve_over_a_lazy_area(c, kBase, kArea, kReserved);
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 19);           // descriptor 3
  unsigned r = 20;
  for (uint64_t at : {kBase, kGap}) {
    c.sys(NR_getrandom, {at, 16, 0}, r)
        .sys(NR_read, {3, at + kPage, kPage}, r + 1)
        .sys(NR_clock_gettime, {1, at + 2 * kPage}, r + 2)
        .sys(NR_write, {1, at + 3 * kPage, 16}, r + 3)
        .sys(NR_openat, {kAtFdcwd, at + 4 * kPage, 0, 0}, r + 4);
    r += 5;
  }
  for (unsigned i = 0; i < 5; ++i) peek(c, kGap + i * kPage, 10);   // Back the gap before inspecting it through the engine.
  c.sys(NR_write, {1, kBase - kPage - 8, 16}, 30)          // the last 8 bytes of the heap, then a page that is not the heap's: a short write
      .sys(NR_lseek, {3, 0, 1}, 19)                        // the file was not read
      .finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  for (unsigned reg = 20; reg < 30; reg++) CHECK_EQ(g.x(reg), -kEfault);
  CHECK_EQ(g.x(30), 8);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.host.out.size(), 8);
  CHECK_EQ(damaged_pages(g, kArea), 0);
  const std::vector<uint8_t> gap = g.get(kGap, 5 * kPage);
  CHECK_EQ(std::count(gap.begin(), gap.end(), 0), 5 * kPage);
}

// The same calls reach the pages of the reservation that mprotect opened, and only those.
TEST_CASE("test_a_call_reaches_the_pages_of_a_reservation_that_mprotect_opened") {
  Proc g;
  constexpr uint64_t kBase = 0x1000000, kArea = 16 * kMiB, kReserved = 36 * kMiB, kOpen = kBase + kPage;
  g.host.add("/f", false, std::string(2 * kPage, 'f'));
  Guest c;
  reserve_over_a_lazy_area(c, kBase, kArea, kReserved);
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 19)            // descriptor 3
      .sys(NR_mprotect, {kOpen, 4 * kPage, 3}, 20)
      .sys(NR_getrandom, {kOpen, 16, 0}, 21)
      .sys(NR_read, {3, kOpen + kPage, kPage}, 22)
      .sys(NR_clock_gettime, {1, kOpen + 2 * kPage}, 23)
      .sys(NR_write, {1, kOpen + kPage, 16}, 24)
      .sys(NR_getrandom, {kBase, 16, 0}, 25)               // the page below what was opened
      .sys(NR_write, {1, kOpen + 4 * kPage - 8, 16}, 26)   // runs out of what was opened: a short write
      .sys(NR_read, {3, kOpen + 4 * kPage, kPage}, 27)     // the page above
      .finish();
  g.start(c);
  g.host.now_ns += 5000000000ll;
  g.put_str(kPath, "/f");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), 16);
  CHECK_EQ(g.x(22), kPage);
  CHECK_EQ(g.x(23), 0);
  CHECK_EQ(g.x(24), 16);
  CHECK_EQ(g.x(25), -kEfault);
  CHECK_EQ(g.x(26), 8);
  CHECK_EQ(g.x(27), -kEfault);
  CHECK_EQ(std::string(g.host.out.c_str()), "ffffffffffffffff");       // then the 8 zeros of the short write
  CHECK_EQ(g.host.out.size(), 24);
  CHECK_EQ(g.get(kOpen + kPage, 1)[0], 'f');
  CHECK_EQ(g.get64(kOpen + 2 * kPage), 5);                 // seconds since the run began
  CHECK_EQ(damaged_pages(g, kArea), 0);
}

// execve leaves the new program nothing of what the old one had: a page that a mapping of the old program held reads as zeros, also one that the old
// program gave back before the call, one of its stack, and also at an address where the new program has no mapping, which an instruction of the
// guest can still reach in the direct region (linux.h, "Memory").
TEST_CASE("test_a_new_program_reads_zeros_where_the_program_before_it_had_memory") {
  Proc g;
  Guest next;
  peek(next, kStackLo - kPage, 21);
  peek(next, kBrk0 + kPage, 22);
  peek(next, kStackLo - 3 * kPage, 23);
  peek(next, kStackLo + kPage, 24);                        // far below what a program has on its stack at its start
  next.finish();
  const std::vector<uint8_t> file = elf_of(next.code);
  g.host.add("/prog", false, std::string(file.begin(), file.end()));
  g.host.files["/prog"].exec = true;
  Guest c;
  c.sys(NR_mmap, {0, 3 * kPage, 3, 0x22, ~0ull, 0}, 19);   // the three pages below the stack
  c.sys(NR_brk, {kBrk0 + 2 * kPage});
  poke(c, kStackLo - kPage, 0x5a);
  poke(c, kBrk0 + kPage, 0x5b);
  poke(c, kStackLo - 3 * kPage, 0x5c);
  poke(c, kStackLo + kPage, 0x5d);
  c.sys(NR_munmap, {kStackLo - 3 * kPage, kPage}, 20);     // given back with what it holds: no mapping of either program at the call
  c.sys(NR_execve, {kPath, 0, 0}).finish();
  g.start(c);
  g.put_str(kPath, "/prog");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.x(22), 0);
  CHECK_EQ(g.x(23), 0);
  CHECK_EQ(g.x(24), 0);
}

namespace {
// Where the stack begins in a process of kSmallMem: one eighth of the memory below its top.
constexpr uint64_t kSmallStackLo = armu::lnx::kGuestLo + kSmallMem - kSmallMem / 8;
constexpr uint64_t kMadvDontneed = 4, kMadvWipeonfork = 18;
const char *const kSharedFork = "unimplemented clone of a process with a shared mapping";
}  // namespace

// MADV_WIPEONFORK is a property of the mapping, which the child of a fork has too (madvise(2): only execve ends it): the child of the child reads
// zeros as well, in the direct region and in a lazy area.
TEST_CASE("test_madv_wipeonfork_stays_with_the_child_for_its_own_children") {
  Proc g;
  Guest c;
  const uint64_t lo = kSmallStackLo - kPage, far = kLazyHi - kMiB;
  c.sys(NR_mmap, {0, kPage, 3, 0x22, ~0ull, 0}, 19)
      .sys(NR_mmap, {0, kMiB, 3, 0x22, ~0ull, 0}, 20)
      .sys(NR_madvise, {lo, kPage, kMadvWipeonfork}, 21)
      .sys(NR_madvise, {far, kMiB, kMadvWipeonfork}, 22);
  poke(c, lo, 'A');
  poke(c, far, 'B');
  c.fork();
  c.sys(NR_write, {1, lo, 1}).sys(NR_write, {1, far, 1});
  poke(c, lo, 'c');
  poke(c, far, 'd');
  c.fork();
  c.sys(NR_write, {1, lo, 1}).sys(NR_write, {1, far, 1}).sys(NR_exit_group, {0});
  c.parent();
  c.sys(NR_wait4, {~0ull, 0, 0, 0}).sys(NR_exit_group, {0});
  c.parent();
  c.sys(NR_wait4, {~0ull, 0, 0, 0}).sys(NR_write, {1, lo, 1}).sys(NR_write, {1, far, 1}).finish();
  g.start(c, kSmallMem);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), lo);
  CHECK_EQ(g.x(20), far);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.x(22), 0);
  CHECK_EQ(g.host.out == std::string("\0\0\0\0AB", 6), true);   // the child, its child, the parent
}

// A mapping that mremap moves or grows is the same mapping: a shared one still shows the child what it stores.
TEST_CASE("test_a_shared_mapping_that_mremap_moved_is_still_shared_with_a_child") {
  Proc g;
  Guest c;
  const uint64_t a = kLazyHi - 2 * kPage, to = a - 4 * kPage;
  c.sys(NR_mmap, {0, 2 * kPage, 3, 0x21, ~0ull, 0}, 19)         // at the top: it cannot grow where it is
      .sys(NR_mremap, {a, 2 * kPage, 4 * kPage, 1}, 20)         // MREMAP_MAYMOVE
      .fork();
  poke(c, to, 0x54);
  c.sys(NR_exit_group, {0}).parent().sys(NR_wait4, {~0ull, 0, 0, 0}).sys(NR_write, {1, to, 1}).finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.x(20), to);
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.host.out, "T");
}

TEST_CASE("test_madv_wipeonfork_goes_with_a_mapping_that_mremap_moved") {
  Proc g;
  Guest c;
  const uint64_t lo = kSmallStackLo - kPage, far = kLazyHi - kMiB;
  const uint64_t lo2 = kSmallStackLo - 3 * kPage, far2 = kLazyHi - 3 * kMiB;
  c.sys(NR_mmap, {0, kPage, 3, 0x22, ~0ull, 0})
      .sys(NR_mmap, {0, kMiB, 3, 0x22, ~0ull, 0})
      .sys(NR_madvise, {lo, kPage, kMadvWipeonfork})
      .sys(NR_madvise, {far, kMiB, kMadvWipeonfork});
  poke(c, lo, 'A');
  poke(c, far, 'B');
  c.sys(NR_mremap, {lo, kPage, 2 * kPage, 1}, 19).sys(NR_mremap, {far, kMiB, 2 * kMiB, 1}, 20);
  c.fork();
  c.sys(NR_write, {1, lo2, 1}).sys(NR_write, {1, far2, 1}).sys(NR_exit_group, {0});
  c.parent();
  c.sys(NR_wait4, {~0ull, 0, 0, 0}).sys(NR_write, {1, lo2, 1}).sys(NR_write, {1, far2, 1}).finish();
  g.start(c, kSmallMem);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), lo2);
  CHECK_EQ(g.x(20), far2);
  CHECK_EQ(g.host.out == std::string("\0\0AB", 4), true);
}

TEST_CASE("test_mremap_tail_stop_still_moves_the_surviving_page") {
  Proc g;
  Guest c;
  const uint64_t from = kLazyHi - kPage, to = kLazyHi - kMiB;
  c.sys(NR_mmap, {from, kPage, 3, 0x32, ~0ull, 0});
  poke(c, from, 0x41);
  c.sys(NR_mremap, {from, 2 * kPage, kPage, 3, to}).finish();
  g.start(c);
  g.run();
  REQUIRE_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(g.out.reason, ARMU_STOP_UNIMPLEMENTED);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented munmap of [0x800000000000, 0x800000001000): outside the mmap areas");
  const auto all = mappings_of(g.p, 0);
  CHECK_EQ(at(all, from).m.end, 0);
  REQUIRE_EQ(at(all, to).m.end, to + kPage);
  CHECK_EQ(g.get32(to), 0x41);
}

TEST_CASE("test_mremap_refill_stop_keeps_the_memfd_destination") {
  Proc g;
  Guest c;
  const uint64_t from = kLazyHi - 3 * kPage, to = kLazyHi - kMiB;
  c.sys(NR_memfd_create, {kPath, 0}).sys(NR_ftruncate, {3, kPage}).sys(NR_mmap, {from, kPage, 3, 0x12, 3, 0});
  poke(c, from, 0x42);
  constexpr uint64_t flags = 7;  // MAYMOVE | FIXED | DONTUNMAP
  SUBCASE("one page") {
    c.sys(NR_mremap, {from, kPage, kPage, flags, to});
  }
  SUBCASE("the stop prevents moving another page beyond a hole") {
    c.sys(NR_mmap, {from + 2 * kPage, kPage, 3, 0x32, ~0ull, 0});
    c.sys(NR_mremap, {from, 3 * kPage, 3 * kPage, flags, to});
  }
  c.finish();
  g.start(c);
  g.put_str(kPath, "m");
  g.run();
  REQUIRE_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(g.out.reason, ARMU_STOP_UNIMPLEMENTED);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented madvise MADV_DONTNEED of a mapping of a file, of the program or of its interpreter");
  const auto all = mappings_of(g.p, 0);
  CHECK_EQ(at(all, from).m.end, from + kPage);
  CHECK_EQ(at(all, from).m.rss_bytes, 0);
  REQUIRE_EQ(at(all, to).m.end, to + kPage);
  CHECK_EQ(at(all, to + 2 * kPage).m.end, 0);
  CHECK_EQ(g.get32(to), 0x42);
}

TEST_CASE("test_madvise_restore_stop_spares_the_anonymous_page") {
  Proc g;
  Guest c;
  const uint64_t file = kStackLo - 2 * kPage, anon = file + kPage;
  g.host.add("/f", false, "x");
  // Both mmap and the refill read the byte and then EOF. Fail the seek back after the second EOF.
  g.host.during_read = [&] { if (g.host.file_reads == 4) g.host.seek_fails = true; };
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0})
      .sys(NR_mmap, {file, kPage, 3, 0x12, 3, 0})
      .sys(NR_mmap, {anon, kPage, 3, 0x32, ~0ull, 0});
  poke(c, file, 'y');
  poke(c, anon, 'z');
  c.sys(NR_madvise, {file, 2 * kPage, kMadvDontneed}).finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.run();
  REQUIRE_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(g.out.reason, ARMU_STOP_HOST);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "mmap: the host did not move the file back to its position");
  CHECK_EQ(g.get32(file), 'x');
  CHECK_EQ(g.get32(anon), 'z');
}

// The pages a mapping of a file grows by would be the next pages of the file, which the layer no longer has a descriptor for: the run stops by
// name where zeros would be a wrong answer.
TEST_CASE("test_mremap_that_grows_a_mapping_of_a_file_stops_by_name") {
  Proc g;
  g.host.add("/f", false, std::string(0x1000, 'x'));
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0})
      .sys(NR_mmap, {0, kPage, 1, 2, 3, 0}, 19)
      .sys(NR_mremap, {kStackLo - kPage, kPage, kPage, 1}, 20)       // the same size: nothing to fill
      .sys(NR_mremap, {kStackLo - kPage, kPage, 2 * kPage, 1}, 21)
      .finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.run();
  CHECK_EQ(g.x(20), kStackLo - kPage);
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented mremap that grows a mapping of a file");
}

// The pages a shared mapping grows by in place are shared memory too: MADV_DONTNEED keeps what they hold.
TEST_CASE("test_a_shared_mapping_that_mremap_grew_in_place_is_shared_to_its_new_end") {
  Proc g;
  Guest c;
  const uint64_t a = kLazyHi - 2 * kPage;
  c.sys(NR_mmap, {0, 2 * kPage, 3, 0x21, ~0ull, 0}, 19).sys(NR_munmap, {a + kPage, kPage}).sys(NR_mremap, {a, kPage, 2 * kPage, 0}, 20);
  poke(c, a + kPage, 0x55);
  c.sys(NR_madvise, {a, 2 * kPage, kMadvDontneed}, 21);
  peek(c, a + kPage, 22);
  c.finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), a);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.x(22), 0x55);
}

// What the layer keeps of a mapping that mremap grows is one range, as it is for a mapping that does not grow: a guest that grows a mapping a page
// at a time does not fill the lists of the advice about a fork, which hold at most MAX_AREAS ranges. x20 counts the calls (more than MAX_AREAS).
TEST_CASE("test_growing_a_mapping_page_by_page_does_not_fill_the_list_of_its_advice") {
  Proc g;
  Guest c;
  const uint64_t a = kLazyHi - 1024 * kMiB;
  c.sys(NR_mmap, {a, kPage, 3, 0x32, ~0ull, 0}, 19)       // MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED, in the range of the lazy areas
      .sys(NR_madvise, {a, kPage, kMadvWipeonfork}, 21);
  c.mov(19, a);
  c.mov(20, kPage);
  c.mov(21, 65536);
  c.raw({0xaa1303e0u,    // L: mov x0, x19
         0xaa1403e1u,    // mov x1, x20
         0x91400682u,    // add x2, x20, #1, lsl #12
         0xd2800003u,    // mov x3, #0
         0xd2801b08u,    // mov x8, #216 (mremap)
         0xd4000001u,    // svc #0
         0xaa0003f6u,    // mov x22, x0
         0x91400694u,    // add x20, x20, #1, lsl #12
         0xf10006b5u,    // subs x21, x21, #1
         0x54fffee1u});  // b.ne L
  c.sys(NR_madvise, {a, kPage, kMadvWipeonfork}, 23).finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(22), a);
  CHECK_EQ(g.x(23), 0);
}

// MADV_DONTFORK takes the pages out of the child, and the advice about them goes with them: a mapping the child places there is a new one, and its
// own child reads it as the kernel gives it.
TEST_CASE("test_a_mapping_the_child_places_where_dontfork_took_a_range_is_not_wiped") {
  Proc g;
  Guest c;
  const uint64_t lo = kSmallStackLo - kPage;
  c.sys(NR_mmap, {0, kPage, 3, 0x22, ~0ull, 0}, 19).sys(NR_madvise, {lo, kPage, 10}, 21).sys(NR_madvise, {lo, kPage, kMadvWipeonfork}, 22);
  c.fork();
  c.sys(NR_mmap, {0, kPage, 3, 0x22, ~0ull, 0});
  poke(c, lo, 'Z');
  c.fork();
  c.sys(NR_write, {1, lo, 1}).sys(NR_exit_group, {0});
  c.parent();
  c.sys(NR_wait4, {~0ull, 0, 0, 0}).sys(NR_exit_group, {0});
  c.parent();
  c.sys(NR_wait4, {~0ull, 0, 0, 0}).finish();
  g.start(c, kSmallMem);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), lo);
  CHECK_EQ(g.host.out == std::string("Z", 1), true);
}

// /dev/zero maps as memory of zeros, and so do the pages that growing the mapping adds.
TEST_CASE("test_mremap_grows_a_mapping_of_dev_zero_with_zeros") {
  Proc g;
  g.host.add("/dev/zero", false);
  g.host.files["/dev/zero"].rdev = 0x105;
  Guest c;
  const uint64_t to = kStackLo - 3 * kPage;
  c.sys(NR_openat, {kAtFdcwd, kPath, 2, 0})
      .sys(NR_mmap, {0, kPage, 3, 2, 3, 0}, 19);
  poke(c, kStackLo - kPage, 'Q');
  c.sys(NR_mremap, {kStackLo - kPage, kPage, 2 * kPage, 1}, 20);
  peek(c, to, 21);
  peek(c, to + kPage, 22);
  c.finish();
  g.start(c);
  g.put_str(kPath, "/dev/zero");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), to);
  CHECK_EQ(g.x(21), 'Q');
  CHECK_EQ(g.x(22), 0);
}

TEST_CASE("test_fixed_private_file_mapping_past_eof_stays_direct_when_it_fits") {
  Proc g;
  Guest c;
  g.host.add("/f", false, "x");
  const uint64_t at = kStackLo - 2 * kPage;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 19)
      .sys(NR_mmap, {0, 2 * kPage, 0, 0x822, ~0ull, 0}, 20)   // MAP_DENYWRITE keeps the reservation direct
      .sys(NR_mmap, {at, 2 * kPage, 1, 0x812, 3, 0}, 21)
      .sys(NR_mmap, {0, kPage, 3, 0x22, ~0ull, 0}, 22)
      .sys(NR_mincore, {at, 2 * kPage, kBuf}, 23);
  peek(c, at + kPage, 24);
  c.sys(NR_mmap, {kTop, kPage, 3, 0x32, ~0ull, 0}, 25);
  peek(c, at + kPage, 26);
  c.finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.run();
  REQUIRE_EQ(g.result, ARMU_LINUX_SIGNAL);
  CHECK_EQ(g.out.signal, 7);   // SIGBUS once the mapping at kTop switches the process to paged
  CHECK_EQ(g.x(19), 3);
  CHECK_EQ(g.x(20), at);
  CHECK_EQ(g.x(21), at);
  CHECK_EQ(g.get32(at), 'x');
  CHECK_EQ(g.x(22), at - kPage);
  CHECK_EQ(g.x(23), 0);
  CHECK_EQ(memcmp(g.get(kBuf, 2).data(), "\1\0", 2), 0);
  CHECK_EQ(g.x(24), 0);
  CHECK_EQ(g.x(25), kTop);
}

TEST_CASE("test_mmap_at_the_direct_end_switches_the_stack_and_future_mappings") {
  Proc g;
  Guest c;
  const uint64_t across = (1ull << 30) - kPage;
  c.sys(NR_mmap, {kTop, kPage, 3, 0x32, ~0ull, 0}, 19)
      .sys(NR_mmap, {across, 2 * kPage, 3, 0x100022, ~0ull, 0}, 20)
      .sys(NR_mmap, {kTop - kPage, 2 * kPage, 3, 0x100022, ~0ull, 0}, 21)
      .sys(NR_mmap, {kTop - kPage, 2 * kPage, 3, 0x22, ~0ull, 0}, 22)
      .sys(kNrMsync, {kTop - kPage, 2 * kPage, 1}, 23)
      .finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), kTop);
  CHECK_EQ(g.x(20), across);
  CHECK_EQ(g.x(21), (uint64_t)-17);   // MAP_FIXED_NOREPLACE meets the stack
  CHECK_EQ(g.x(22), kLazyHi - 2 * kPage);
  CHECK_EQ(g.x(23), 0);              // the stack and the adjacent page are both paged
}

TEST_CASE("test_mmap_at_a_fixed_address_the_layer_has_no_place_for_stops_by_name") {
  for (const bool stack : {false, true}) {
    Proc g;
    Guest c;
    c.sys(NR_mmap, {stack ? kTop - kPage : 1ull << 47, stack ? 2 * kPage : kPage, 3, 0x32, ~0ull, 0}, 19).finish();
    g.start(c);
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_STOP);
    const char *reason = stack ? "unimplemented mmap over the heap or stack"
                               : "unimplemented mmap MAP_FIXED at [0x800000000000, 0x800000001000): at a fixed address outside the direct region and the lazy areas";
    CHECK_EQ(std::string(armu_linux_message(g.p)), reason);
  }
}

// brk that comes down unmaps what was mapped inside the heap, as a kernel does: nothing of a shared mapping there is left to stop a fork after the
// break has grown over the range again.
TEST_CASE("test_a_break_that_comes_down_takes_the_mappings_inside_the_heap_with_it") {
  Proc g;
  Guest c;
  c.sys(NR_brk, {kBrk0 + 8 * kPage})
      .sys(NR_mmap, {kBrk0 + kPage, kPage, 3, 0x31, ~0ull, 0}, 19)   // MAP_SHARED | MAP_ANONYMOUS | MAP_FIXED
      .sys(NR_brk, {kBrk0})
      .sys(NR_brk, {kBrk0 + 8 * kPage})
      .fork(20)
      .sys(NR_exit_group, {0})
      .parent()
      .sys(NR_wait4, {~0ull, 0, 0, 0}, 21)
      .finish();
  g.start(c, kSmallMem);
  g.run();
  CHECK_EQ(g.x(19), kBrk0 + kPage);
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(21), g.x(20));
}

// mincore of a reservation that mprotect has not opened: no page of it is in memory, as the memory report says (rss_bytes 0) and as a kernel
// answers for pages nothing touched. Opened, its pages are taken and in memory.
TEST_CASE("test_mincore_reports_no_page_of_an_unopened_reservation") {
  Proc g;
  Guest c;
  const uint64_t a = kStackLo - 16 * kPage;
  c.sys(NR_mmap, {a, 16 * kPage, 0, 0x32, ~0ull, 0}, 19)
      .sys(NR_mincore, {a, 16 * kPage, kBuf}, 20)
      .sys(NR_mprotect, {a + 4 * kPage, 2 * kPage, 3}, 21)
      .sys(NR_mincore, {a, 16 * kPage, kBuf + 0x200}, 23);
  poke(c, a + 4 * kPage, 1);
  poke(c, a + 5 * kPage, 2);
  c.sys(NR_mincore, {a, 16 * kPage, kBuf + 0x100}, 22)
      .finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), a);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(22), 0);
  CHECK_EQ(g.get(kBuf, 16) == std::vector<uint8_t>(16, 0), true);
  CHECK_EQ(g.x(23), 0);
  CHECK_EQ(g.get(kBuf + 0x200, 16) == std::vector<uint8_t>(16, 0), true);
  CHECK_EQ(memcmp(g.get(kBuf + 0x100, 16).data(), "\0\0\0\0\1\1\0\0\0\0\0\0\0\0\0\0", 16), 0);
}

// mincore over a lazy area larger than one piece of its work (65536 pages): the pages that were touched, wherever they lie in the pieces.
TEST_CASE("test_mincore_of_a_large_lazy_area_reports_the_touched_pages_of_every_piece") {
  Proc g;
  Guest c;
  const uint64_t pages = 3 * 65536 + 5, len = pages * kPage, a = kLazyHi - len;
  const uint64_t touched[] = {0, 65535, 65536, 131071, 2 * 65536 + 7, pages - 1};
  // The vector takes a byte for each page: it is the heap.
  c.sys(NR_brk, {kBrk0 + pages + kPage}).sys(NR_mmap, {0, len, 3, 0x22, ~0ull, 0}, 19);
  for (uint64_t t : touched) poke(c, a + t * kPage, 1);
  c.sys(NR_mincore, {a, len, kBrk0}, 20).finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), a);
  CHECK_EQ(g.x(20), 0);
  const std::vector<uint8_t> v = g.get(kBrk0, pages);
  uint64_t set = 0;
  for (uint8_t x : v) set += x;
  CHECK_EQ(set, 6);
  for (uint64_t t : touched) CHECK_EQ(v[t], 1);
}

// A shared anonymous mapping is granted whatever its size, like a private one (linux.h: mmap fails for the address space, not for memory). It
// keeps its contents over MADV_DONTNEED and across a fork.
TEST_CASE("test_a_shared_anonymous_mapping_larger_than_the_free_memory_is_granted_as_a_lazy_area") {
  const uint64_t len = 2 * kSmallMem, a = kLazyHi - len;
  Proc g;
  Guest c;
  c.sys(NR_mmap, {0, len, 3, 0x21, ~0ull, 0}, 19);
  poke(c, a + 5 * kPage, 0x66);
  c.sys(NR_madvise, {a, len, kMadvDontneed}, 20);
  peek(c, a + 5 * kPage, 21);
  c.fork().sys(NR_write, {1, a + 5 * kPage, 1}).sys(NR_exit_group, {0}).parent().sys(NR_wait4, {~0ull, 0, 0, 0}).finish();
  g.start(c, kSmallMem);
  g.run();
  CHECK_EQ(g.x(19), a);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), 0x66);
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.host.out, "f");
}

// A system call that writes to a page of a lazy area when no page is free kills the process in that call (linux.h, "Memory"), also when the write
// is made after the call was dispatched, as the status of wait4 is: the call does not return an error for a later call to die of.
TEST_CASE("test_wait4_that_stores_its_status_where_no_page_is_free_kills_the_process_in_that_call") {
  const uint64_t len = 64 * kMiB, a = kLazyHi - len;
  uint64_t free_pages = 0;
  for (int pass = 0; pass < 2; pass++) {
    Proc g;
    Guest c;
    c.fork().sys(NR_exit_group, {0}).parent();
    c.sys(NR_mmap, {0, len, 3, 0x22, ~0ull, 0}, 19);
    if (pass == 0) {
      c.sys(NR_sysinfo, {kBuf}).finish();
    } else {
      touch_pages(c, a, free_pages);                     // every free page of the block is now a page of the area
      c.mov(20, 7);
      c.sys(NR_wait4, {~0ull, a + len - kPage, 0, 0}, 20);   // the status goes to a page that has no memory
      c.finish();
    }
    g.start(c, kSmallMem);
    g.run();
    if (pass == 0) {
      CHECK_EQ(g.result, ARMU_LINUX_EXIT);
      free_pages = free_ram(g, kBuf) / kPage;
      CHECK_EQ(free_pages > 0, true);
    } else {
      CHECK_EQ(g.result, ARMU_LINUX_SIGNAL);
      CHECK_EQ(g.out.signal, 9);
      CHECK_EQ(std::string(armu_linux_message(g.p)), kKilled);
      CHECK_EQ(g.x(20), 7);                              // the call never returned
    }
  }
}

// The exit of a thread stores a zero in its clear-child-tid word. Where the word is in a page of a lazy area that has no memory, the page reads
// as zero already and takes none.
TEST_CASE("test_the_exit_of_a_thread_takes_no_page_for_a_tid_word_that_reads_as_zero") {
  Proc g;
  Guest c;
  const uint64_t a = kLazyHi - kMiB;
  c.sys(NR_mmap, {0, kMiB, 3, 0x22, ~0ull, 0}, 19);
  thread(c, 0, kStacks);
  c.sys(NR_set_tid_address, {a + 8 * kPage}).sys(NR_exit, {0}).parent();
  c.sys(NR_sysinfo, {kBuf}).sys(NR_sched_yield, {}).sys(NR_sched_yield, {}).sys(NR_sysinfo, {kBuf + 0x100}).sys(NR_mincore, {a + 8 * kPage, kPage, kBuf + 0x200}, 20).finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(free_ram(g, kBuf + 0x100), free_ram(g, kBuf));
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.get(kBuf + 0x200, 1)[0], 0);
}

// Mappings that touch are one area for the layer, as they are one mapping for a kernel: a program that maps page after page keeps every call as
// cheap as its first.
TEST_CASE("test_calls_over_many_adjacent_mappings_stay_cheap") {
  Proc g;
  Guest c;
  const uint64_t count = 12000, span = count * kPage;
  c.mov(20, count);
  size_t top = c.code.size();
  c.sys(NR_mmap, {0, kPage, 0, 0x22, ~0ull, 0}, 19);         // a reservation: no page is taken, each one lies right below the one before
  c.raw({0xf1000694u});                                      // subs x20, x20, #1
  c.raw({0x54000001u | ((uint32_t) (top - c.code.size()) & 0x7ffff) << 5});   // b.ne top
  c.mov(20, 100);
  top = c.code.size();
  c.sys(NR_mprotect, {kLazyHi - span, span, 0}, 21);
  c.raw({0xf1000694u});
  c.raw({0x54000001u | ((uint32_t) (top - c.code.size()) & 0x7ffff) << 5});
  c.finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), kLazyHi - span);
  CHECK_EQ(g.x(21), 0);
}

// mprotect over a page inside a mapping makes three mappings of it, and a process has about 65530 mappings at most, as on a kernel (vm.max_map_count):
// the call that would pass that fails with ENOMEM, so that a guest cannot make the layer keep a record per page of a lazy area without bound. A
// mapping whose pages get their old protection back is one again, and can be split again. The passes are a private mapping, a shared one that
// cannot be written yet, whose pages are also kept apart as the shared memory a fork would have to share, and a private one that mmap with
// MAP_FIXED cuts instead of mprotect: a kernel refuses a mapping once the process has more than the limit.
TEST_CASE("test_mprotect_or_mmap_that_would_pass_65530_mappings_fails_with_enomem") {
  for (int pass = 0; pass < 3; pass++) {
    Proc g;
    Guest c;
    const uint64_t len = 1ull << 30, a = kLazyHi - len, tries = 40000;
    const uint64_t prot = pass == 1 ? 1 : 3, other = pass == 1 ? 3 : 1;
    c.sys(NR_mmap, {0, len, prot, pass == 1 ? 0x21ull : 0x22ull, ~0ull, 0}, 19);
    c.mov(20, tries);
    const size_t top = c.code.size();
    c.raw({0xaa1303e0u});   // mov x0, x19
    c.mov(1, kPage);
    c.mov(2, other);
    if (pass == 2) {
      c.mov(3, 0x32);       // MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED
      c.mov(4, ~0ull);
      c.mov(5, 0);
    }
    c.mov(8, pass == 2 ? NR_mmap : NR_mprotect);
    c.raw({0xd4000001u});   // svc #0
    if (pass == 2) c.raw({0xeb13001fu});   // cmp x0, x19: the mapping is where it was asked for
    const size_t refused = c.code.size();
    c.raw({pass == 2 ? 0x54000001u : 0xb5000000u});   // b.ne out, or cbnz x0, out
    c.raw({0x91400a73u, 0xf1000694u});   // add x19, x19, #0x2000; subs x20, x20, #1
    c.raw({0x54000001u | ((uint32_t) (top - c.code.size()) & 0x7ffff) << 5});   // b.ne top
    c.code[refused] |= (uint32_t) (c.code.size() - refused) << 5;
    c.raw({0xaa0003f5u});   // mov x21, x0
    c.sys(NR_mprotect, {a, len, prot}, 22)          // the whole mapping as it was: one mapping again
        .sys(NR_mprotect, {a + 4 * kPage, kPage, other}, 23)
        .finish();
    g.start(c);
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(21), -12);   // ENOMEM
    CHECK_LE(32700, tries - g.x(20));
    CHECK_LE(tries - g.x(20), 32780);   // the pieces of the program are not counted
    CHECK_EQ(g.x(22), 0);
    CHECK_EQ(g.x(23), 0);
  }
}

#ifndef __EMSCRIPTEN__
// A process has at most 65530 areas in the direct region, the count a kernel allows by default (vm.max_map_count): the mapping that would be one
// more fails with ENOMEM, and so does an unmap that would cut an area in two. The areas are reservations a page apart, so the test takes no memory
// but needs 512 MiB of addresses, more than the WebAssembly build of the tests has.
TEST_CASE("test_the_direct_region_holds_at_most_65530_areas") {
  Proc g;
  Guest c;
  const uint64_t base = 0x1000000, most = 65530;
  c.mov(19, base);
  c.mov(20, most);
  const size_t top = c.code.size();
  c.raw({0xaa1303e0u});   // mov x0, x19
  c.mov(1, 0x1000);
  c.mov(2, 0);
  c.mov(3, 0x832);   // MAP_DENYWRITE keeps the reservations direct
  c.mov(4, ~0ull);
  c.mov(5, 0);
  c.mov(8, NR_mmap);
  c.raw({0xd4000001u, 0x91400a73u, 0xf1000694u});   // svc #0; add x19, x19, #0x2000; subs x20, x20, #1
  c.raw({0x54000001u | ((uint32_t) (top - c.code.size()) & 0x7ffff) << 5});   // b.ne top
  c.raw({0xaa0003f5u});                             // mov x21, x0: the last one that fits
  const uint64_t last = base + 2 * (most - 1) * kPage;
  c.sys(NR_mmap, {last + 2 * kPage, kPage, 0, 0x832, ~0ull, 0}, 22)   // one more area
      .sys(NR_mmap, {last + kPage, kPage, 0, 0x832, ~0ull, 0}, 23)    // touches the last one: no new area
      .sys(NR_mmap, {last + 2 * kPage, kPage, 0, 0x832, ~0ull, 0}, 24)
      .sys(NR_munmap, {last + kPage, kPage}, 25)                     // would cut the last area in two
      .sys(NR_munmap, {base, kPage}, 26)                             // one area fewer
      .sys(NR_munmap, {last + kPage, kPage}, 27)
      .finish();
  g.start(c, 1ull << 30);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(21), last);
  CHECK_EQ(g.x(22), -kEnomem);
  CHECK_EQ(g.x(23), last + kPage);
  CHECK_EQ(g.x(24), last + 2 * kPage);
  CHECK_EQ(g.x(25), -kEnomem);
  CHECK_EQ(g.x(26), 0);
  CHECK_EQ(g.x(27), 0);
}
#endif

// A process without privilege may lock at most RLIMIT_MEMLOCK bytes, 8 MiB as getrlimit reports: one call for more is ENOMEM, before the range
// is looked at. The first user has no such limit.
TEST_CASE("test_mlock_of_more_than_rlimit_memlock_is_enomem_for_a_process_without_privilege") {
  Proc g;
  Guest c;
  const uint64_t len = 16 * kMiB, a = kLazyHi - len;
  c.sys(NR_mmap, {0, len, 3, 0x22, ~0ull, 0}, 19)
      .sys(kNrMlock, {a, len}, 20)                  // the first user: no limit
      .sys(NR_setuid, {1000}, 21)
      .sys(kNrMlock, {a, len}, 22)
      .sys(kNrMlock2, {a, len, 1}, 23)
      .sys(kNrMlock, {a, 8 * kMiB}, 24)             // the limit itself
      .sys(kNrMlock, {a, 8 * kMiB + 1}, 25)         // grows to one page more
      .sys(kNrMlock, {a + 1, ~0ull - kPage}, 26)    // ENOMEM for the size before EINVAL for the end
      .finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.x(22), -kEnomem);
  CHECK_EQ(g.x(23), -kEnomem);
  CHECK_EQ(g.x(24), 0);
  CHECK_EQ(g.x(25), -kEnomem);
  CHECK_EQ(g.x(26), -kEnomem);
}

// A program that lowers RLIMIT_MEMLOCK keeps the limit: the layer enforces it on the next mlock and does not stop the run.
TEST_CASE("test_a_lowered_rlimit_memlock_is_kept_and_enforced_by_mlock") {
  Proc g;
  Guest c;
  const uint64_t len = 16 * kMiB, a = kLazyHi - len;
  c.sys(NR_mmap, {0, len, 3, 0x22, ~0ull, 0}, 19)
      .sys(NR_setuid, {1000}, 20)
      .sys(NR_setrlimit, {8, kBuf}, 21)             // RLIMIT_MEMLOCK to two pages
      .sys(kNrMlock, {a, 2 * kPage}, 22)
      .sys(kNrMlock, {a, 3 * kPage}, 23)
      .finish();
  g.start(c);
  const uint64_t value[2] = {2 * kPage, 2 * kPage};
  g.put(kBuf, value, 16);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.x(22), 0);
  CHECK_EQ(g.x(23), -kEnomem);
}
