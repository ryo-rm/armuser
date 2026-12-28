#include "memory.h"
#include "page_source.h"

namespace {
constexpr uint64_t kGetSeals = 1034, kAddSeals = 1033, kSealShrink = 2, kSealGrow = 4, kSealWrite = 8;
constexpr int64_t kNotPermitted = -1, kBusy = -16, kBadValue = -22, kNoSys = -38, kNoAccess = -13, kBadAddress = -14;
constexpr uint64_t kAllowSealing = 2, kHugetlb = 4, kNoexecSeal = 8, kSealSeal = 1, kSealExec = 32;
constexpr uint32_t kKilledBySigbus = 7, kKilledBySigsegv = 11;
constexpr uint64_t kPipeRead = 4, kPipeWrite = 5;
constexpr uint64_t kShared = 1;
constexpr uint64_t kAt = kLazyHi - 2 * kPage, kSecond = kAt - 2 * kPage;
// Descriptor 3: a memory file of two pages that takes seals.
void memory_file(Guest &c) { c.sys(NR_memfd_create, {kPath, kAllowSealing}, 0).sys(NR_ftruncate, {3, 2 * kPage}); }
void view(Guest &c, unsigned save = 0, uint64_t prot = 3) { c.sys(NR_mmap, {0, 2 * kPage, prot, kShared, 3, 0}, save); }
void wait_child(Guest &c) { c.sys(NR_wait4, {~0ull, 0, 0, 0}); }
void run(Proc &g, Store &s, const Guest &c, bool framed, uint64_t memory = kSmallMem) {
  g.start(c, memory);
  g.put_str(kPath, "m");
  if (framed) {
    s.fill(g.p);
    REQUIRE_EQ(armu_linux_set_page_source(g.p, Store::give, &s), ARMU_OK);
  }
  g.run();
}
}  // namespace

TEST_CASE("test_two_mappings_of_a_memory_file_and_its_reads_show_the_same_bytes") {
  for (const bool framed : {false, true}) {
    Guest c;
    memory_file(c);
    view(c, 19);
    view(c, 20);
    poke(c, kAt, 0x41);
    c.sys(NR_write, {1, kSecond, 1});
    c.sys(NR_pread64, {3, kBuf, 1, 0}).sys(NR_write, {1, kBuf, 1});
    c.sys(NR_pwrite64, {3, kAt, 1, kPage}).sys(NR_write, {1, kSecond + kPage, 1});
    c.finish();
    Proc g;
    Store s;
    run(g, s, c, framed);
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(19), kAt);
    CHECK_EQ(g.x(20), kSecond);
    CHECK_EQ(g.host.out, "AAA");
  }
}

TEST_CASE("test_a_forked_child_stores_into_a_mapping_of_a_memory_file") {
  for (const bool framed : {false, true}) {
    Guest c;
    memory_file(c);
    view(c);
    c.sys(NR_close, {3});
    c.fork();
    poke(c, kAt + kPage, 0x42);
    c.finish().parent();
    wait_child(c);
    c.sys(NR_write, {1, kAt + kPage, 1}).finish();
    Proc g;
    Store s;
    run(g, s, c, framed);
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.host.out, "B");
  }
}

TEST_CASE("test_a_page_that_ftruncate_takes_from_a_mapped_memory_file_is_sigbus_and_comes_back_as_zeros") {
  for (const bool framed : {false, true}) {
    Guest c;
    memory_file(c);
    view(c);
    poke(c, kAt + kPage, 0x43);
    c.sys(NR_ftruncate, {3, kPage}).sys(NR_ftruncate, {3, 2 * kPage});
    peek(c, kAt + kPage, 19);
    c.sys(NR_ftruncate, {3, kPage});
    c.fork();
    peek(c, kAt + kPage, 21);
    c.finish().parent();
    c.sys(NR_wait4, {~0ull, kBuf, 0, 0});
    c.finish();
    Proc g;
    Store s;
    run(g, s, c, framed);
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(19), 0);
    CHECK_EQ(g.get32(kBuf), kKilledBySigbus);
  }
}

TEST_CASE("test_a_seal_against_writing_is_busy_while_a_mapping_of_a_child_can_be_written") {
  Guest c;
  memory_file(c);
  view(c);
  c.sys(NR_pipe2, {kBuf, 0});
  c.fork();
  c.sys(NR_read, {kPipeRead, kBuf + 16, 1}).finish().parent();
  c.sys(NR_munmap, {kAt, 2 * kPage})
      .sys(NR_fcntl, {3, kAddSeals, kSealWrite}, 19)
      .sys(NR_write, {kPipeWrite, kBuf, 1});
  wait_child(c);
  view(c, 0, 1);   // a view for reading that mprotect could make writable
  c.sys(NR_fcntl, {3, kAddSeals, kSealWrite}, 24)
      .sys(NR_munmap, {kAt, 2 * kPage})
      .sys(NR_fcntl, {3, kAddSeals, kSealWrite}, 20);
  view(c, 21);
  view(c, 22, 1);
  c.sys(NR_mprotect, {kAt, kPage, 3}, 23).finish();
  Proc g;
  Store s;
  run(g, s, c, false);
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(24), kBusy);
  CHECK_EQ(g.x(19), kBusy);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), kNotPermitted);
  CHECK_EQ(g.x(22), kAt);
  CHECK_EQ(g.x(23), kNoAccess);
}

TEST_CASE("test_a_view_without_write_permission_does_not_change_the_memory_file") {
  for (const bool framed : {false, true}) {
    Guest c;
    memory_file(c);
    view(c, 0, 3);
    view(c, 0, 1);
    poke(c, kAt, 0x41);
    peek(c, kSecond, 19);                                // puts the page on the page map
    c.sys(NR_pread64, {3, kSecond, 1, 0}, 20);
    c.sys(NR_mprotect, {kAt, kPage, 1});
    c.fork();
    poke(c, kAt, 0x42);
    c.finish().parent();
    c.sys(NR_wait4, {~0ull, kBuf, 0, 0});
    c.sys(NR_mprotect, {kAt, kPage, 3});
    poke(c, kAt, 0x43);
    c.sys(NR_write, {1, kSecond, 1});
    poke(c, kSecond, 0x44);
    c.finish();
    Proc g;
    Store s;
    run(g, s, c, framed);
    CHECK_EQ(g.result, ARMU_LINUX_SIGNAL);
    CHECK_EQ(g.x(20), kBadAddress);
    CHECK_EQ(g.get32(kBuf), kKilledBySigsegv);
    CHECK_EQ(g.host.out, "C");
  }
}

TEST_CASE("test_a_child_stores_into_a_mapped_file_under_dev_shm") {
  Guest c;
  c.sys(NR_openat, {~99ull, kPath, 0102, 0600})          // O_RDWR | O_CREAT
      .sys(NR_ftruncate, {3, 2 * kPage});
  view(c);
  view(c);
  c.fork();
  poke(c, kAt, 0x41);
  c.finish().parent();
  wait_child(c);
  c.sys(NR_write, {1, kSecond, 1}).finish();
  Proc g;
  g.start(c, kSmallMem);
  g.host.add("/tmp", true);
  g.put_str(kPath, "/dev/shm/region");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.host.out, "A");
}

// The instruction cache of the emulated cpu is indexed by physical address (CTR_EL0): maintenance through the address the code was written at
// serves the address it runs at.
TEST_CASE("test_code_written_through_one_view_of_a_memory_file_runs_anew_through_another") {
  const uint64_t ret = 0xd65f03c0ull << 32;
  for (const bool protect : {false, true}) {
    Guest c;
    memory_file(c);
    view(c, 0, 3);
    view(c, 0, protect ? 3 : 5);
    if (protect) c.sys(NR_mprotect, {kSecond, 2 * kPage, 5});
    const auto write_code = [&](uint32_t mov) {
      c.mov(9, kAt);
      c.mov(10, ret | mov);
      c.raw({0xf900012au, 0xd50b7529u, 0xd5033b9fu, 0xd5033fdfu});   // str x10, [x9]; ic ivau, x9; dsb ish; isb
    };
    const auto call = [&](unsigned save) {
      c.mov(9, kSecond);
      c.raw({0xd63f0120u, 0xaa0003e0u | save});   // blr x9; mov x(save), x0
    };
    write_code(0x52800020u);   // mov w0, #1
    call(19);
    write_code(0x52800040u);   // mov w0, #2
    call(20);
    c.finish();
    Proc g;
    Store s;
    run(g, s, c, false);
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(19), 1);
    CHECK_EQ(g.x(20), 2);
  }
}

TEST_CASE("test_the_pages_of_a_mapped_memory_file_are_charged_once_and_freed_with_the_last_view") {
  const uint64_t size = 24 * kMiB, zeros = kLazyHi - 16 * kMiB, first = zeros - size, second = first - size;
  Guest c;
  c.sys(NR_mmap, {0, 16 * kMiB, 3, 0x22, ~0ull, 0})
      .sys(NR_memfd_create, {kPath, 0}, 0)
      .sys(NR_ftruncate, {3, size})
      .sys(NR_mmap, {0, size, 3, kShared, 3, 0}, 0)
      .sys(NR_mmap, {0, size, 3, kShared, 3, 0}, 0);
  touch_pages(c, first, size / kPage);
  touch_pages(c, second, size / kPage);
  c.sys(NR_close, {3})
      .sys(NR_memfd_create, {kPath, 0}, 0)
      .sys(NR_pwrite64, {3, zeros, 16 * kMiB, 0}, 19)
      .sys(NR_ftruncate, {3, 0})
      .sys(NR_munmap, {first, size})
      .sys(NR_munmap, {second, size})
      .sys(NR_pwrite64, {3, zeros, 16 * kMiB, 0}, 20)
      .finish();
  Proc g;
  Store s;
  run(g, s, c, false, 32 * kMiB);
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 8 * kMiB);
  CHECK_EQ(g.x(20), 16 * kMiB);
}

// The copy that a private mapping gets when its file grows may not take the memory the guest still has to have: no call asked for it.
TEST_CASE("test_a_memory_file_that_grows_under_a_private_mapping_leaves_a_quarter_of_the_memory_free") {
  const uint64_t size = 28 * kMiB, chunk = 4 * kMiB, view = kLazyHi - size, buffer = view - chunk, other = buffer - chunk;
  Guest c;
  c.sys(NR_memfd_create, {kPath, 0}, 0)
      .sys(NR_mmap, {0, size, 1, 2, 3, 0}, 19)
      .sys(NR_mmap, {0, chunk, 3, 0x22, ~0ull, 0})
      .sys(NR_mmap, {0, chunk, 3, 0x22, ~0ull, 0});
  poke(c, buffer, 0x41);
  for (uint64_t at = 0; at < size; at += chunk) c.sys(NR_pwrite64, {3, buffer, chunk, at}, 20);
  touch_pages(c, other, chunk / kPage);
  peek(c, view, 21);
  c.fork();
  peek(c, view + size - chunk, 22);
  c.finish().parent();
  c.sys(NR_wait4, {~0ull, kBuf, 0, 0});
  c.finish();
  Proc g;
  Store s;
  run(g, s, c, false, 32 * kMiB);
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), view);
  CHECK_EQ(g.x(20), chunk);
  CHECK_EQ(g.x(21), 0x41);
  CHECK_EQ(g.get32(kBuf), kKilledBySigbus);   // a page there was no memory for
}

TEST_CASE("test_memfd_create_gives_the_seals_its_flags_ask_for") {
  Guest c;
  c.sys(NR_memfd_create, {kPath, 0}, 0)
      .sys(NR_memfd_create, {kPath, kAllowSealing}, 0)
      .sys(NR_memfd_create, {kPath, kNoexecSeal}, 0)
      .sys(NR_fcntl, {3, kGetSeals}, 19).sys(NR_fcntl, {4, kGetSeals}, 20).sys(NR_fcntl, {5, kGetSeals}, 21)
      .sys(NR_memfd_create, {kPath, kHugetlb}, 22)
      .finish();
  Proc g;
  g.start(c);
  g.put_str(kPath, "m");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), kSealSeal);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), kSealExec);
  CHECK_EQ(g.x(22), kNoSys);
}

TEST_CASE("test_seals_refuse_the_calls_that_would_change_the_file") {
  Guest c;
  c.sys(NR_memfd_create, {kPath, kAllowSealing}, 0)
      .sys(NR_ftruncate, {3, 100})
      .sys(NR_fcntl, {3, kAddSeals, kSealShrink | kSealGrow}, 19)
      .sys(NR_ftruncate, {3, 101}, 20).sys(NR_ftruncate, {3, 99}, 21)
      .sys(NR_pwrite64, {3, kBuf, 4, 99}, 22)
      .sys(NR_pwrite64, {3, kBuf, 4, 0}, 23)
      .sys(NR_fcntl, {3, kAddSeals, kSealWrite}, 24)
      .sys(NR_pwrite64, {3, kBuf, 4, 0}, 25)
      .sys(NR_fcntl, {3, kAddSeals, 0x40}, 26)
      .finish();
  Proc g;
  g.start(c);
  g.put_str(kPath, "m");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), kNotPermitted);
  CHECK_EQ(g.x(21), kNotPermitted);
  CHECK_EQ(g.x(22), kNotPermitted);
  CHECK_EQ(g.x(23), 4);
  CHECK_EQ(g.x(24), 0);
  CHECK_EQ(g.x(25), kNotPermitted);
  CHECK_EQ(g.x(26), kBadValue);
}

// A file of a tmpfs holds the seal against seals and no other.
TEST_CASE("test_a_file_of_a_tmpfs_has_the_seal_against_adding_seals") {
  constexpr uint64_t kDir = kPath + 0x80;
  Guest c;
  c.sys(NR_openat, {~99ull, kPath, 0102, 0600})          // O_RDWR | O_CREAT: descriptor 3
      .sys(NR_fcntl, {3, kGetSeals}, 19)
      .sys(NR_fcntl, {3, kAddSeals, kSealGrow}, 20)
      .sys(NR_fcntl, {3, kAddSeals, 0x40}, 21)
      .sys(NR_openat, {~99ull, kPath, 0, 0})             // descriptor 4, for reading
      .sys(NR_fcntl, {4, kGetSeals}, 22)
      .sys(NR_fcntl, {4, kAddSeals, kSealGrow}, 23)
      .sys(NR_openat, {~99ull, kDir, 0, 0})              // descriptor 5, the directory
      .sys(NR_fcntl, {5, kGetSeals}, 24)
      .sys(NR_fcntl, {1, kGetSeals}, 25)
      .finish();
  Proc g;
  g.start(c);
  g.host.add("/tmp", true);
  g.put_str(kPath, "/tmp/region");
  g.put_str(kDir, "/tmp");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), kSealSeal);
  CHECK_EQ(g.x(20), kNotPermitted);
  CHECK_EQ(g.x(21), kBadValue);
  CHECK_EQ(g.x(22), kSealSeal);
  CHECK_EQ(g.x(23), kNotPermitted);
  CHECK_EQ(g.x(24), kBadValue);
  CHECK_EQ(g.x(25), kBadValue);
}
