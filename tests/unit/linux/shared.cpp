// Shared anonymous memory (linux.h, "Shared memory"): what the processes of a run see of each other's mappings. Each test that moves bytes runs
// twice: with the whole memory resident, and with a page source (paging.h).
#include "memory.h"
#include "page_source.h"

namespace {
constexpr uint64_t kShared = 0x21, kFixed = 0x10;   // MAP_SHARED | MAP_ANONYMOUS
constexpr uint64_t kAt = kLazyHi - 2 * kPage;       // where the first mapping of two pages lies
constexpr int64_t kNoArgument = 22, kNoMemory = 12, kBadAddress = 14;

void map_shared(Guest &c, uint64_t len, unsigned save = 0, uint64_t prot = 3) { c.sys(NR_mmap, {0, len, prot, kShared, ~0ull, 0}, save); }
void wait_child(Guest &c, uint64_t status = 0) { c.sys(NR_wait4, {~0ull, status, 0, 0}); }
// Runs the program to its end, with a page source when framed says so.
void run(Proc &g, Store &s, const Guest &c, bool framed, uint64_t memory = kSmallMem) {
  g.start(c, memory);
  if (framed) {
    s.fill(g.p);
    REQUIRE_EQ(armu_linux_set_page_source(g.p, Store::give, &s), ARMU_OK);
  }
  g.run();
}
}  // namespace

TEST_CASE("test_a_low_shared_mapping_survives_fork_and_a_private_move") {
  for (const bool framed : {false, true}) {
    Guest c;
    const uint64_t low = 10 * kMiB;
    c.sys(NR_mmap, {low, kPage, 3, kShared | kFixed, ~0ull, 0}, 19);
    poke(c, low, 'a');
    c.sys(NR_mmap, {low + kPage, kPage, 3, 0x32, ~0ull, 0});
    poke(c, low + kPage, 'b');
    c.sys(NR_mremap, {low + kPage, kPage, kPage, 7, kAt}, 20);
    c.fork();
    c.sys(NR_write, {1, low, 1}).sys(NR_write, {1, kAt, 1});
    poke(c, low, 'c');
    poke(c, kAt, 'd');
    c.finish().parent();
    wait_child(c);
    c.sys(NR_write, {1, low, 1}).sys(NR_write, {1, kAt, 1});
    peek(c, low + kPage, 21);
    c.finish();
    Proc g;
    Store s;
    run(g, s, c, framed);
    REQUIRE_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(19), low);
    CHECK_EQ(g.x(20), kAt);
    CHECK_EQ(g.x(21), 0);
    CHECK_EQ(g.host.out, "abcb");
  }
}

TEST_CASE("test_a_forked_child_and_its_parent_see_each_others_stores_in_a_shared_mapping") {
  for (const bool framed : {false, true}) {
    Guest c;
    map_shared(c, 2 * kPage, 19);
    poke(c, kAt, 0x31);
    c.fork();
    c.sys(NR_write, {1, kAt, 1});                // what the parent stored before the fork
    poke(c, kAt, 0x32);
    poke(c, kAt + kPage, 0x33);                  // a page neither had touched
    c.finish().parent();
    wait_child(c);
    c.sys(NR_write, {1, kAt, 1}).sys(NR_write, {1, kAt + kPage, 1}).finish();
    Proc g;
    Store s;
    run(g, s, c, framed);
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(19), kAt);
    CHECK_EQ(g.host.out, "123");
  }
}

TEST_CASE("test_system_calls_reach_a_shared_mapping_of_a_child") {
  for (const bool framed : {false, true}) {
    Guest c;
    map_shared(c, 2 * kPage);
    c.fork().sys(NR_read, {0, kAt + kPage - 4, 8}).finish().parent();   // across the two pages
    wait_child(c);
    c.sys(NR_write, {1, kAt + kPage - 4, 8}).finish();
    Proc g;
    g.host.in = "mapdata!";
    Store s;
    run(g, s, c, framed);
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.host.out, "mapdata!");
  }
}

// The child of a vfork maps into the memory of its parent.
TEST_CASE("test_a_shared_mapping_that_the_child_of_a_vfork_made_stays_with_its_parent") {
  Guest c;
  c.fork(19, 0x4111);   // CLONE_VM | CLONE_VFORK | SIGCHLD
  map_shared(c, 2 * kPage);
  poke(c, kAt, 0x34);
  c.finish().parent();
  wait_child(c);
  c.sys(NR_write, {1, kAt, 1}).finish();
  Proc g;
  g.start(c, kSmallMem);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.host.out, "4");
}

// The object outlives the mapping of the process that made it.
TEST_CASE("test_a_child_keeps_a_shared_mapping_that_its_parent_unmapped") {
  Guest c;
  map_shared(c, 2 * kPage);
  poke(c, kAt, 0x35);
  c.fork();
  for (int i = 0; i < 3; i++) c.sys(NR_sched_yield, {});
  c.sys(NR_write, {1, kAt, 1}).finish().parent();
  c.sys(NR_munmap, {kAt, 2 * kPage}, 19);
  wait_child(c);
  c.finish();
  Proc g;
  g.start(c, kSmallMem);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.host.out, "5");
}

TEST_CASE("test_a_shared_mapping_of_dev_zero_is_shared_with_a_child") {
  Guest c;
  c.sys(NR_openat, {~99ull, kPath, 2, 0}, 19);
  c.sys(NR_mmap, {0, 2 * kPage, 3, 1, 3, 0});
  c.fork();
  poke(c, kAt, 0x36);
  c.finish().parent();
  wait_child(c);
  c.sys(NR_write, {1, kAt, 1}).finish();
  Proc g;
  g.host.add("/dev/zero", false, "");
  g.host.files["/dev/zero"].rdev = 0x105;
  g.start(c, kSmallMem);
  g.put_str(kPath, "/dev/zero");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 3);
  CHECK_EQ(g.host.out, "6");
}

// mremap that grows a shared mapping keeps the object as it was: a page past it is SIGBUS for an instruction and EFAULT for a system call.
TEST_CASE("test_a_page_past_a_shared_object_is_sigbus") {
  for (const bool framed : {false, true}) {
    Guest c;
    map_shared(c, 2 * kPage);
    poke(c, kAt, 0x37);
    const uint64_t to = kAt - 3 * kPage;
    c.sys(NR_mremap, {kAt, 2 * kPage, 3 * kPage, 1}, 19);
    c.sys(NR_write, {1, to, 1});
    c.sys(NR_write, {1, to + 2 * kPage, 1}, 20);
    c.fork();
    peek(c, to + 2 * kPage + 5, 21);
    c.finish().parent();
    wait_child(c, kBuf);
    c.finish();
    Proc g;
    Store s;
    run(g, s, c, framed);
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(19), to);
    CHECK_EQ(g.x(20), -kBadAddress);
    CHECK_EQ(g.host.out, "7");
    CHECK_EQ(g.get32(kBuf), 7);   // killed by SIGBUS
  }
}

TEST_CASE("test_a_child_moves_and_shrinks_a_shared_mapping_that_its_parent_still_reads") {
  Guest c;
  map_shared(c, 2 * kPage);
  poke(c, kAt + kPage, 0x38);
  const uint64_t to = kAt - 3 * kPage;
  c.fork();
  c.sys(NR_mremap, {kAt, 2 * kPage, 3 * kPage, 1});
  c.sys(NR_write, {1, to + kPage, 1});
  poke(c, to, 0x39);
  c.sys(NR_mremap, {to, 3 * kPage, kPage, 0});
  c.sys(NR_write, {1, to, 1}).sys(NR_write, {1, to + kPage, 1}, 19);
  c.sys(NR_write, {1, to, 0}).finish().parent();
  wait_child(c);
  c.sys(NR_write, {1, kAt, 1}).sys(NR_write, {1, kAt + kPage, 1}).finish();
  Proc g;
  g.start(c, kSmallMem);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.host.out, "8998");
}

TEST_CASE("test_madvise_keeps_the_bytes_of_a_shared_mapping_and_refuses_what_is_for_private_memory") {
  Guest c;
  map_shared(c, 2 * kPage);
  poke(c, kAt, 0x41);
  c.sys(NR_madvise, {kAt, kPage, 4}, 19);    // MADV_DONTNEED
  c.sys(NR_madvise, {kAt, kPage, 18}, 20);   // MADV_WIPEONFORK
  c.sys(NR_madvise, {kAt, kPage, 8}, 21);    // MADV_FREE
  c.sys(NR_write, {1, kAt, 1});
  c.sys(NR_madvise, {kAt + kPage, kPage, 10}, 22);   // MADV_DONTFORK
  c.fork().sys(NR_write, {1, kAt, 1}).sys(NR_write, {1, kAt + kPage, 1}, 23);
  c.sys(NR_exit_group, {0}).parent();
  wait_child(c);
  c.finish();
  Proc g;
  g.start(c, kSmallMem);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), -kNoArgument);
  CHECK_EQ(g.x(21), -kNoArgument);
  CHECK_EQ(g.x(22), 0);
  CHECK_EQ(g.host.out, "AA");
}

// The pages of shared objects count against the budget of the run, not of the process: a process that touches more than it holds is killed, and
// the pages go back when the last mapping goes.
TEST_CASE("test_a_shared_page_beyond_the_budget_of_the_run_kills_the_process_that_touches_it") {
  const uint64_t len = 2 * kSmallMem, a = kLazyHi - len;
  Guest c;
  map_shared(c, len);
  c.fork();
  touch_pages(c, a, len / kPage);
  c.finish().parent();
  wait_child(c, kBuf);
  c.sys(NR_munmap, {a, len});
  map_shared(c, len);
  touch_pages(c, a, kMiB / kPage);
  c.finish();
  Proc g;
  g.start(c, kSmallMem);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.get32(kBuf), 9);
}

// linux.h: a munmap that the page map refuses changes nothing.
TEST_CASE("test_a_munmap_of_a_shared_mapping_that_the_core_refuses_keeps_it") {
  Guest c;
  map_shared(c, 2 * kPage);
  poke(c, kAt, 0x42);
  c.sys(NR_munmap, {kAt, 2 * kPage}, 19).sys(NR_write, {1, kAt, 1}).sys(NR_munmap, {kAt, 2 * kPage}, 20).finish();
  Proc g;
  g.start(c, kSmallMem);
  armu_linux_test_refuse(1, 0);
  g.run();
  armu_linux_test_refuse(0, 0);
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kNoMemory);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.host.out, "B");
}

// Code that another process wrote into a shared mapping runs as written: when the writer has exited before the reader runs again, and when the
// reader took the permission to execute away while it was written.
TEST_CASE("test_code_another_process_rewrote_in_a_shared_mapping_runs_anew") {
  const uint64_t ret = 0xd65f03c0ull << 32;
  for (const bool protect : {false, true}) {
    Guest c;
    map_shared(c, 2 * kPage, 0, 7);
    const auto write_code = [&](uint32_t mov) {
      c.mov(9, kAt);
      c.mov(10, ret | mov);
      c.raw({0xf900012au, 0xd50b7529u, 0xd5033b9fu, 0xd5033fdfu});   // str x10, [x9]; ic ivau, x9; dsb ish; isb
    };
    const auto call = [&](unsigned save) {
      c.mov(9, kAt);
      c.raw({0xd63f0120u, 0xaa0003e0u | save});   // blr x9; mov x(save), x0
    };
    const auto allow = [&](uint64_t prot) {
      if (protect) c.sys(NR_mprotect, {kAt, 2 * kPage, prot});
    };
    write_code(0x52800020u);   // mov w0, #1
    allow(5);
    call(19);
    allow(3);
    c.fork();
    for (int i = 0; i < 3; i++) c.sys(NR_sched_yield, {});
    write_code(0x52800040u);   // mov w0, #2
    c.finish().parent();
    if (!protect) call(21);    // the parent has run the code after the fork
    wait_child(c);
    allow(5);
    call(20);
    c.finish();
    Proc g;
    g.start(c, kSmallMem);
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(19), 1);
    CHECK_EQ(g.x(20), 2);
  }
}

// A descriptor that was not opened for writing shares nothing: the mapping is zero memory with no object, which nothing can make writable.
TEST_CASE("test_a_shared_mapping_of_dev_zero_opened_to_read_is_zero_memory_that_stays_read_only") {
  Guest c;
  c.sys(NR_openat, {~99ull, kPath, 0, 0});
  c.sys(NR_mmap, {kAt, 2 * kPage, 1, 1 | kFixed, 3, kPage});
  c.sys(NR_write, {1, kAt + kPage, 1}, 19);
  c.sys(NR_madvise, {kAt, kPage, 8}, 20);    // MADV_FREE
  c.sys(NR_mprotect, {kAt, kPage, 3}, 21);
  c.sys(NR_madvise, {kAt, kPage, 9}, 22);    // MADV_REMOVE
  c.finish();
  Proc g;
  g.host.add("/dev/zero", false, "");
  g.host.files["/dev/zero"].rdev = 0x105;
  g.start(c, kSmallMem);
  g.put_str(kPath, "/dev/zero");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 1);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), -13);   // EACCES
  CHECK_EQ(g.x(22), -13);
}

TEST_CASE("test_madvise_populate_refuses_a_page_past_a_shared_object_and_remove_zeroes_it") {
  Guest c;
  map_shared(c, 2 * kPage);
  poke(c, kAt, 0x43);
  const uint64_t to = kAt - 3 * kPage;
  c.sys(NR_mremap, {kAt, 2 * kPage, 3 * kPage, 1});
  c.sys(NR_madvise, {to, 2 * kPage, 22}, 19);               // MADV_POPULATE_READ inside the object
  c.sys(NR_madvise, {to + 2 * kPage, kPage, 22}, 20);
  c.sys(NR_madvise, {to, 3 * kPage, 23}, 21);               // MADV_POPULATE_WRITE
  c.sys(NR_madvise, {to, kPage, 9}, 22);                    // MADV_REMOVE
  c.sys(NR_write, {1, to, 1});
  c.finish();
  Proc g;
  g.start(c, kSmallMem);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), -kBadAddress);
  CHECK_EQ(g.x(21), -kBadAddress);
  CHECK_EQ(g.x(22), 0);
  CHECK_EQ(g.host.out, std::string(1, '\0'));
}

// diagnostics.h, "First touch": a shared page is counted like a private one, whether an instruction or a system call touches it first.
TEST_CASE("test_the_first_touch_of_a_shared_page_is_recorded") {
  const uint64_t len = 4 * kMiB, a = kLazyHi - len;
  uint64_t pages[2] = {0, 0};
  for (const bool shared : {false, true}) {
    Guest c;
    c.sys(NR_mmap, {0, len, 3, shared ? kShared : 0x22, ~0ull, 0});
    touch_pages(c, a, 100);
    c.sys(NR_read, {0, a + 200 * kPage, 8});
    c.finish();
    Proc g;
    g.first_touch_frames = 4;
    g.host.in = "mapdata!";
    g.start(c, kSmallMem);
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    armu_first_touch_totals totals{};
    REQUIRE_EQ(armu_linux_first_touch_totals(g.p, &totals), ARMU_OK);
    pages[shared] = totals.pages;
  }
  CHECK_EQ(pages[1], pages[0]);
}

TEST_CASE("test_a_fixed_shared_mapping_in_the_direct_region_still_stops_a_fork_by_name") {
  Guest c;
  c.sys(NR_brk, {kBrk0 + 4 * kPage});
  c.sys(NR_mmap, {kBrk0 + kPage, kPage, 3, kShared | kFixed, ~0ull, 0}, 19);
  c.fork().finish().parent().finish();
  Proc g;
  g.start(c, kSmallMem);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented clone of a process with a shared mapping");
  CHECK_EQ(g.x(19), kBrk0 + kPage);
}
