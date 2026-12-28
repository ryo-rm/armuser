#include "core_start.h"
#include "memory.h"
#include "page_source.h"
#include "threads.h"

namespace {
constexpr int64_t kBadAddress = -14, kBadValue = -22;
constexpr uint64_t kPrivate = 0x22, kFixedPrivate = 0x32, kGrowsDown = 0x100, kRlimitStack = 3;
constexpr uint64_t kFilePrivateFixed = 0x12, kReadWriteCreate = 0102;
constexpr uint32_t kSigbus = 7, kSigsegv = 11, kMapErr = 1, kAccErr = 2, kBusErr = 2;
constexpr uint64_t kAt = kLazyHi - 16 * kPage;
constexpr uint32_t kLoadX0FromX9 = 0xf9400120u, kBranchToX9 = 0xd63f0120u;

// A program that handles SIGSEGV and SIGBUS with add_fault_handler and continues behind the faulting instruction; then body.
struct Faulting {
  Guest c;
  Faulting() {
    c.raw({0x14000000u});   // b main, patched below
    const std::vector<uint64_t> act = add_fault_handler(c, 0);
    c.code[0] |= (uint32_t) ((c.here() - 0x400078) / 4) & 0x3ffffffu;
    for (int i = 0; i < 4; i++) {
      c.mov(0, act[i]);
      c.mov(9, kBuf + 0x100 + 8 * i);
      c.raw({str(0, 9, 0)});
    }
    c.sys(NR_rt_sigaction, {kSigsegv, kBuf + 0x100, 0, 8});
    c.sys(NR_rt_sigaction, {kSigbus, kBuf + 0x100, 0, 8});
  }
  // Keeps si_code of the last fault in x(save) and its address in x(save + 1), and forgets them.
  Faulting &fault(unsigned save) {
    c.mov(9, kRec);
    c.raw({ldr(save, 9, 8), ldr(save + 1, 9, 16), str(31, 9, 8), str(31, 9, 16)});
    return *this;
  }
};
void load(Guest &c, uint64_t addr) {
  c.mov(9, addr);
  c.raw({kLoadX0FromX9});
}
void map(Guest &c, uint64_t at, uint64_t pages, uint64_t prot, uint64_t flags = kFixedPrivate, unsigned save = 0) {
  c.sys(NR_mmap, {at, pages * kPage, prot, flags, ~0ull, 0}, save);
}
void run(Proc &g, Store &s, const Guest &c, bool framed) {
  g.start(c, kSmallMem);
  if (framed) {
    s.fill(g.p);
    REQUIRE_EQ(armu_linux_set_page_source(g.p, Store::give, &s), ARMU_OK);
  }
  g.run();
}
}  // namespace

TEST_CASE("test_a_store_into_a_lazy_area_without_write_permission_is_sigsegv_and_the_load_still_reads") {
  for (const bool framed : {false, true}) {
    Faulting f;
    map(f.c, kAt, 2, 3);
    poke(f.c, kAt, 0x41);
    f.c.sys(NR_mprotect, {kAt, kPage, 1});
    peek(f.c, kAt, 19);
    poke(f.c, kAt, 0x42);
    f.fault(20);
    peek(f.c, kAt, 22);
    f.c.sys(NR_mprotect, {kAt, kPage, 3});
    poke(f.c, kAt, 0x43);
    peek(f.c, kAt, 23);
    f.c.finish();
    Proc g;
    Store s;
    run(g, s, f.c, framed);
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(19), 0x41);
    CHECK_EQ(g.x(20), kAccErr);
    CHECK_EQ(g.x(21), kAt);
    CHECK_EQ(g.x(22), 0x41);
    CHECK_EQ(g.x(23), 0x43);
  }
}

TEST_CASE("test_a_guard_page_of_a_small_reservation_faults_on_a_load_and_takes_no_memory") {
  Faulting f;
  map(f.c, 0, 2, 0, kPrivate, 19);
  f.c.raw({0xaa1303e9u, kLoadX0FromX9});   // mov x9, x19; ldr x0, [x9]
  f.fault(20);
  f.c.finish();
  Proc g;
  Store s;
  run(g, s, f.c, false);
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), kAccErr);
  CHECK_EQ(g.x(21), g.x(19));
}

TEST_CASE("test_a_branch_into_a_lazy_area_without_execute_permission_is_sigsegv") {
  Guest c;
  map(c, kAt, 1, 3);
  c.mov(9, kAt);
  c.mov(10, 0xd65f03c0u);   // ret
  c.raw({0xb900012au, kBranchToX9});   // str w10, [x9]; blr x9
  c.finish();
  Proc g;
  Store s;
  run(g, s, c, false);
  CHECK_EQ(g.result, ARMU_LINUX_SIGNAL);
  CHECK_EQ(g.out.signal, kSigsegv);
}

TEST_CASE("test_code_that_ran_is_not_run_again_after_its_page_loses_execute_permission") {
  for (const bool framed : {false, true}) {
    Guest c;
    map(c, kAt, 1, 3);
    c.mov(9, kAt);
    c.mov(10, 0xd65f03c0u);   // ret
    c.raw({0xb900012au});     // str w10, [x9]
    c.sys(NR_mprotect, {kAt, kPage, 5});
    c.mov(9, kAt);
    c.raw({kBranchToX9});
    c.sys(NR_write, {1, kAt, 4});
    c.sys(NR_mprotect, {kAt, kPage, 3});
    c.mov(9, kAt);
    c.raw({kBranchToX9});
    c.finish();
    Proc g;
    Store s;
    run(g, s, c, framed);
    CHECK_EQ(g.result, ARMU_LINUX_SIGNAL);
    CHECK_EQ(g.out.signal, kSigsegv);
    CHECK_EQ(g.host.out.size(), 4u);
  }
}

TEST_CASE("test_a_system_call_answers_efault_for_memory_the_guest_may_not_write_or_read") {
  for (const bool framed : {false, true}) {
    // In a lazy area and in a mapping of the direct region.
    for (const uint64_t at : {kAt, uint64_t{0}}) {
      Guest c;
      map(c, at, 2, 3, at ? kFixedPrivate : kPrivate, 19);
      const auto with_base = [&](uint64_t nr, uint64_t first, uint64_t third, uint64_t offset, unsigned save) {
        c.mov(0, first);
        c.mov(2, third);
        c.mov(8, nr);
        c.raw({0x91000261u | (uint32_t) offset << 10, 0xd4000001u, 0xaa0003e0u | save});   // add x1, x19, #offset; svc #0; mov x(save), x0
      };
      const auto protect = [&](uint64_t prot) {
        c.mov(1, kPage);
        c.mov(2, prot);
        c.mov(8, NR_mprotect);
        c.raw({0xaa1303e0u, 0xd4000001u});   // mov x0, x19
      };
      protect(1);
      with_base(NR_getrlimit, kRlimitStack, 0, 0, 20);
      with_base(NR_write, 1, 1, 0, 21);
      protect(0);
      with_base(NR_write, 1, 1, 0, 22);
      protect(3);
      with_base(NR_getrlimit, kRlimitStack, 0, 0, 23);
      c.finish();
      Proc g;
      Store s;
      run(g, s, c, framed);
      CHECK_EQ(g.result, ARMU_LINUX_EXIT);
      CHECK_EQ(g.x(20), kBadAddress);
      CHECK_EQ(g.x(21), 1);
      CHECK_EQ(g.x(22), kBadAddress);
      CHECK_EQ(g.x(23), 0);
    }
  }
}

TEST_CASE("test_fork_and_mremap_keep_the_protection_of_a_lazy_area") {
  for (const bool framed : {false, true}) {
    Faulting f;
    map(f.c, kAt, 1, 3);
    poke(f.c, kAt, 0x41);
    f.c.sys(NR_mprotect, {kAt, kPage, 1});
    f.c.fork();
    poke(f.c, kAt, 0x42);
    f.fault(20);
    f.c.sys(NR_write, {1, kRec + 0x80, 0});
    f.c.mov(9, kBuf + 0x200);
    f.c.raw({str(20, 9, 0)});
    f.c.sys(NR_write, {1, kBuf + 0x200, 1});
    f.c.finish().parent();
    f.c.sys(NR_wait4, {~0ull, 0, 0, 0});
    f.c.sys(NR_mremap, {kAt, kPage, 2 * kPage, 1}, 22);
    f.c.raw({0xaa1603e9u, str(31, 9, 0)});   // mov x9, x22; str xzr, [x9]
    f.fault(23);
    f.c.finish();
    Proc g;
    Store s;
    run(g, s, f.c, framed);
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.host.out, std::string(1, (char) kAccErr));
    CHECK_EQ(g.x(23), kAccErr);
    CHECK_EQ(g.x(24), g.x(22));
  }
}

TEST_CASE("test_a_growsdown_mapping_grows_to_the_page_below_that_is_touched") {
  for (const bool framed : {false, true}) {
    Faulting f;
    map(f.c, kAt - 512 * kPage, 1, 3);
    map(f.c, kAt, 1, 3, kFixedPrivate | kGrowsDown);
    poke(f.c, kAt - 100 * kPage + 8, 0x41);
    peek(f.c, kAt - 100 * kPage + 8, 19);
    peek(f.c, kAt - 50 * kPage, 22);
    // 255 pages would remain to the mapping below.
    load(f.c, kAt - 512 * kPage + 256 * kPage);
    f.fault(20);
    f.c.finish();
    Proc g;
    Store s;
    run(g, s, f.c, framed);
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(19), 0x41);
    CHECK_EQ(g.x(22), 0);
    CHECK_EQ(g.x(20), kMapErr);
    CHECK_EQ(g.x(21), kAt - 256 * kPage);
  }
}

TEST_CASE("test_a_system_call_grows_a_growsdown_mapping_to_the_buffer_it_copies") {
  for (const bool framed : {false, true}) {
    Guest c;
    map(c, kAt, 1, 3, kFixedPrivate | kGrowsDown);
    c.sys(NR_getrlimit, {kRlimitStack, kAt - 8 * kPage}, 19)
        .sys(NR_write, {1, kAt - 20 * kPage, 8}, 20)
        .sys(NR_pipe2, {kBuf, 0});
    c.mov(9, kBuf);
    c.raw({0xb9400137u, 0xb940053bu});   // ldr w23, [x9]; ldr w27, [x9, #4]
    c.raw({0xaa1b03e0u});                // mov x0, x27
    c.mov(1, kRec);
    c.mov(2, 8);
    c.mov(8, NR_write);
    c.raw({0xd4000001u});
    c.raw({0xaa1703e0u});                // mov x0, x23
    c.mov(1, kAt - 40 * kPage);
    c.mov(2, 8);
    c.mov(8, NR_read);
    c.raw({0xd4000001u, 0xaa0003f5u});   // svc #0; mov x21, x0
    c.finish();
    Proc g;
    Store s;
    run(g, s, c, framed);
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(19), 0);
    CHECK_EQ(g.x(20), 8);
    CHECK_EQ(g.x(21), 8);
  }
}

TEST_CASE("test_a_signal_frame_grows_a_growsdown_stack") {
  for (const bool framed : {false, true}) {
    Faulting f;
    map(f.c, kAt, 1, 3, kFixedPrivate | kGrowsDown);
    f.c.mov(9, kAt + 128);
    f.c.raw({0x9100013fu});   // mov sp, x9
    load(f.c, kAt - 512 * kPage);
    f.fault(20);
    f.c.finish();
    Proc g;
    Store s;
    run(g, s, f.c, framed);
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(20), kMapErr);
  }
}

TEST_CASE("test_the_reservation_of_a_loader_for_an_image_stays_in_the_direct_region") {
  // MAP_DENYWRITE, with which the loader of glibc marks the reservation that it maps a library into.
  Guest c;
  map(c, 0, 4, 0, kPrivate | 0x800, 19);
  c.finish();
  Proc g;
  Store s;
  run(g, s, c, false);
  CHECK_LT(g.x(19), kStackLo);
}

TEST_CASE("test_a_shared_growsdown_mapping_is_einval") {
  Guest c;
  map(c, 0, 1, 3, 0x21 | kGrowsDown, 19);
  c.finish();
  Proc g;
  Store s;
  run(g, s, c, false);
  CHECK_EQ((int64_t) g.x(19), kBadValue);
}

TEST_CASE("test_a_lazy_private_file_mapping_is_sigbus_past_the_end_of_its_file") {
  for (const bool framed : {false, true}) {
    Faulting f;
    f.c.sys(NR_openat, {~99ull, kPath, 0102, 0600})   // O_RDWR | O_CREAT: descriptor 3
        .sys(NR_ftruncate, {3, kPage + 8});
    map(f.c, kAt, 1, 0);
    f.c.sys(NR_mmap, {kAt, 4 * kPage, 3, 0x12, 3, 0}, 19);   // MAP_PRIVATE | MAP_FIXED
    peek(f.c, kAt + kPage + 100, 20);
    load(f.c, kAt + 2 * kPage);
    f.fault(21);
    f.c.sys(NR_write, {1, kAt + 2 * kPage, 1}, 23);
    f.c.finish();
    Proc g;
    Store s;
    g.start(f.c, kSmallMem);
    g.host.add("/tmp", true);
    g.put_str(kPath, "/tmp/file");
    if (framed) {
      s.fill(g.p);
      REQUIRE_EQ(armu_linux_set_page_source(g.p, Store::give, &s), ARMU_OK);
    }
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(19), kAt);
    CHECK_EQ(g.x(20), 0);
    CHECK_EQ(g.x(21), kBusErr);
    CHECK_EQ(g.x(22), kAt + 2 * kPage);
    CHECK_EQ((int64_t) g.x(23), kBadAddress);
  }
}

TEST_CASE("test_a_run_started_from_its_core_keeps_the_protection_the_growth_and_the_end_of_file_of_its_mappings") {
  constexpr uint64_t kReadOnly = kAt - 1024 * kPage, kFiled = kAt - 2048 * kPage;
  // The last access after the start and the signal it ends the run with.
  const struct {
    uint64_t at;
    uint32_t word, signal;
  } last[] = {{kReadOnly, 0xf900013fu /* str xzr, [x9] */, kSigsegv}, {kFiled + kPage, kLoadX0FromX9, kSigbus}};
  for (const auto &l : last) {
    Guest c;
    map(c, kReadOnly, 2, 3);
    c.sys(NR_mprotect, {kReadOnly, kPage, 1});
    map(c, kAt, 1, 3, kFixedPrivate | kGrowsDown);
    c.sys(NR_openat, {~99ull, kPath, 0102, 0600})   // O_RDWR | O_CREAT: descriptor 3
        .sys(NR_ftruncate, {3, 8})
        .sys(NR_mmap, {kFiled, 2 * kPage, 3, 0x12, 3, 0})   // MAP_PRIVATE | MAP_FIXED
        .sys(NR_close, {3})
        .spin();
    c.sys(NR_getrlimit, {kRlimitStack, kReadOnly}, 20).sys(NR_write, {1, kFiled + kPage, 1}, 21);
    poke(c, kAt - 8 * kPage, 0x41);
    peek(c, kAt - 8 * kPage, 22);
    c.mov(9, l.at);
    c.raw({l.word});
    c.finish();
    Proc whole;
    whole.start(c, kSmallMem);
    whole.host.add("/tmp", true);
    whole.put_str(kPath, "/tmp/file");
    to_pause(whole, c);
    const core_start::Bytes core = core_start::core_of(whole);
    core_start::Started s;
    s.cfg = config_for(&s.g.table, kSmallMem);
    REQUIRE_EQ(s.start(core), ARMU_OK);
    resume(s.g);
    s.g.run();
    CHECK_EQ(s.g.result, ARMU_LINUX_SIGNAL);
    CHECK_EQ(s.g.out.signal, l.signal);
    CHECK_EQ(s.g.x(20), kBadAddress);
    CHECK_EQ(s.g.x(21), kBadAddress);
    CHECK_EQ(s.g.x(22), 0x41);
  }
}

TEST_CASE("test_a_read_into_a_buffer_that_runs_into_a_read_only_page_returns_the_bytes_before_it") {
  for (const bool framed : {false, true}) {
    // In a lazy area and in a mapping of the direct region.
    for (const uint64_t at : {kAt, uint64_t{0}}) {
      Guest c;
      c.sys(NR_openat, {~99ull, kPath, 0102, 0600})   // O_RDWR | O_CREAT: descriptor 3
          .sys(NR_ftruncate, {3, 4 * kPage})
          .sys(NR_memfd_create, {kPath, 0})             // descriptor 4
          .sys(NR_ftruncate, {4, kPage})
          .sys(NR_openat, {~99ull, kPath2, 0, 0});      // descriptor 5
      map(c, at, 2, 3, at ? kFixedPrivate : kPrivate, 19);
      c.mov(1, kPage);
      c.mov(2, 1);
      c.mov(8, NR_mprotect);
      c.raw({0x91400660u, 0xd4000001u});   // add x0, x19, #4096; svc #0
      constexpr uint32_t kBufferInX1 = 0x91000261u | 3996u << 10;   // add x1, x19, #3996: 100 bytes before the read-only page
      const auto into = [&](uint64_t nr, uint64_t fd, unsigned save) {
        c.mov(0, fd);
        c.mov(2, 200);
        c.mov(3, 0);
        c.mov(8, nr);
        c.raw({kBufferInX1, 0xd4000001u, 0xaa0003e0u | save});
      };
      into(NR_read, 3, 20);
      c.sys(NR_lseek, {3, 0, 1}, 21);
      into(NR_pread64, 3, 22);
      c.mov(9, kIov);
      c.mov(10, 200);
      c.raw({kBufferInX1, str(1, 9, 0), str(10, 9, 8)});
      c.sys(NR_readv, {3, kIov, 1}, 23);
      c.mov(1, 200);
      c.mov(2, 0);
      c.mov(8, NR_getrandom);
      c.raw({0x91000260u | 3996u << 10, 0xd4000001u, 0xaa0003f8u});   // add x0, x19, #3996; svc #0; mov x24, x0
      into(NR_read, 4, 25);
      into(NR_read, 5, 26);
      c.finish();
      Proc g;
      Store s;
      g.start(c, kSmallMem);
      g.host.add("/tmp", true);
      g.put_str(kPath, "/tmp/file");
      g.put_str(kPath2, "/proc/self/maps");
      if (framed) {
        s.fill(g.p);
        REQUIRE_EQ(armu_linux_set_page_source(g.p, Store::give, &s), ARMU_OK);
      }
      g.run();
      CHECK_EQ(g.result, ARMU_LINUX_EXIT);
      for (const unsigned r : {20, 21, 22, 23, 24, 25, 26}) {
        CAPTURE(r);
        CHECK_EQ(g.x(r), 100);
      }
    }
  }
}

TEST_CASE("test_a_lazy_private_mapping_of_a_memory_file_is_sigbus_past_the_end_of_the_file") {
  for (const bool framed : {false, true}) {
    Faulting f;
    f.c.sys(NR_memfd_create, {kPath, 0})   // descriptor 3
        .sys(NR_ftruncate, {3, kPage + 8});
    f.c.sys(NR_mmap, {kAt, 4 * kPage, 3, 0x12, 3, 0}, 19);   // MAP_PRIVATE | MAP_FIXED
    peek(f.c, kAt + kPage + 100, 20);
    load(f.c, kAt + 2 * kPage);
    f.fault(21);
    f.c.sys(NR_write, {1, kAt + 3 * kPage, 1}, 23);
    f.c.finish();
    Proc g;
    Store s;
    g.start(f.c, kSmallMem);
    g.put_str(kPath, "memory");
    if (framed) {
      s.fill(g.p);
      REQUIRE_EQ(armu_linux_set_page_source(g.p, Store::give, &s), ARMU_OK);
    }
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(19), kAt);
    CHECK_EQ(g.x(20), 0);
    CHECK_EQ(g.x(21), kBusErr);
    CHECK_EQ(g.x(22), kAt + 2 * kPage);
    CHECK_EQ((int64_t) g.x(23), kBadAddress);
  }
}

TEST_CASE("test_the_stack_limit_counts_the_mapping_that_grows_and_not_those_above_it") {
  Faulting f;
  f.c.mov(9, kBuf);
  f.c.mov(10, 64 * kPage);
  f.c.raw({str(10, 9, 0), str(10, 9, 8)});
  f.c.sys(NR_setrlimit, {kRlimitStack, kBuf});
  map(f.c, kAt, 4, 3, kFixedPrivate | kGrowsDown);
  f.c.sys(NR_mprotect, {kAt, kPage, 1}).sys(NR_mprotect, {kAt + 2 * kPage, kPage, 1});
  // 64 pages from the end of the lowest of the four mappings, then 65.
  peek(f.c, kAt - 63 * kPage, 19);
  f.fault(22);
  load(f.c, kAt - 64 * kPage);
  f.fault(20);
  f.c.finish();
  Proc g;
  Store s;
  run(g, s, f.c, false);
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(22), 0);
  CHECK_EQ(g.x(20), kMapErr);
  CHECK_EQ(g.x(21), kAt - 64 * kPage);
}

TEST_CASE("test_a_hint_inside_the_guard_gap_of_a_growsdown_mapping_is_not_taken") {
  Guest c;
  map(c, kAt, 1, 3, kFixedPrivate | kGrowsDown);
  map(c, kAt - 10 * kPage, 1, 3, kPrivate, 19);
  map(c, kAt - 257 * kPage, 1, 3, kPrivate, 20);
  c.finish();
  Proc g;
  Store s;
  run(g, s, c, false);
  CHECK_NE(g.x(19), kAt - 10 * kPage);
  CHECK_EQ(g.x(20), kAt - 257 * kPage);
}

TEST_CASE("test_mprotect_with_prot_growsdown_reaches_the_start_of_the_growsdown_mapping") {
  constexpr uint64_t kProtGrowsDown = 0x01000000;
  Faulting f;
  map(f.c, kAt, 2, 3, kFixedPrivate | kGrowsDown);
  map(f.c, kAt - 512 * kPage, 1, 3);
  f.c.sys(NR_mprotect, {kAt + kPage, kPage, kProtGrowsDown | 1}, 19)
      .sys(NR_mprotect, {kAt - 512 * kPage, kPage, kProtGrowsDown | 1}, 22)
      .sys(NR_mprotect, {kAt - 1024 * kPage, kPage, kProtGrowsDown | 1}, 23);
  poke(f.c, kAt, 1);
  f.fault(20);
  f.c.finish();
  Proc g;
  Store s;
  run(g, s, f.c, false);
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ((int64_t) g.x(22), kBadValue);
  CHECK_EQ((int64_t) g.x(23), -kEnomem);
  CHECK_EQ(g.x(20), kAccErr);
  CHECK_EQ(g.x(21), kAt);
}

TEST_CASE("test_madv_populate_is_einval_where_the_protection_does_not_give_the_access") {
  constexpr uint64_t kPopulateRead = 22, kPopulateWrite = 23;
  for (const uint64_t at : {kAt, uint64_t{0}}) {
    Guest c;
    map(c, at, 1, 3, at ? kFixedPrivate : kPrivate, 19);
    const auto call = [&](uint64_t nr, uint64_t third, unsigned save) {
      c.mov(1, kPage);
      c.mov(2, third);
      c.mov(8, nr);
      c.raw({0xaa1303e0u, 0xd4000001u, 0xaa0003e0u | save});   // mov x0, x19; svc #0; mov x(save), x0
    };
    call(NR_mprotect, 1, 20);
    call(NR_madvise, kPopulateRead, 21);
    call(NR_madvise, kPopulateWrite, 22);
    call(NR_mprotect, 0, 20);
    call(NR_madvise, kPopulateRead, 23);
    c.finish();
    Proc g;
    Store s;
    run(g, s, c, false);
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(21), 0);
    CHECK_EQ((int64_t) g.x(22), kBadValue);
    CHECK_EQ((int64_t) g.x(23), kBadValue);
  }
}

TEST_CASE("test_a_page_evicted_inside_a_step_keeps_its_protection_growth_and_end_of_file") {
  constexpr uint64_t kGuard = kAt - 64 * kPage, kGrows = kAt - 2048 * kPage, kFiled = kAt - 4096 * kPage, kSwept = kAt - 8192 * kPage;
  constexpr uint64_t kPages = 64;
  Faulting f;
  map(f.c, kAt, 2, 3);
  poke(f.c, kAt, 0x41);
  poke(f.c, kAt + kPage, 0x42);
  f.c.sys(NR_mprotect, {kAt, kPage, 1}).sys(NR_mprotect, {kAt + kPage, kPage, 0});
  map(f.c, kGuard, 1, 0);
  map(f.c, kGrows, 1, 3, kFixedPrivate | kGrowsDown);
  poke(f.c, kGrows, 0x43);
  f.c.sys(NR_openat, {~99ull, kPath, kReadWriteCreate, 0600})
      .sys(NR_ftruncate, {3, 8})
      .sys(NR_mmap, {kFiled, 2 * kPage, 3, kFilePrivateFixed, 3, 0});
  poke(f.c, kFiled, 0x44);
  map(f.c, kSwept, kPages, 3);
  touch_pages(f.c, kSwept, kPages);
  f.c.spin();
  for (int round = 0; round < 2; round++) {
    f.c.mov(9, kSwept);
    f.c.mov(11, kPages);
    f.c.raw({0xf940012cu, 0x91400529u, 0xf100056bu, 0x54ffffa1u});   // ldr x12, [x9]; add x9, x9, #4096; subs x11, x11, #1; b.ne
  }
  peek(f.c, kAt, 19);
  poke(f.c, kAt, 0x50);
  f.fault(20);
  load(f.c, kAt + kPage);
  f.fault(22);
  load(f.c, kGuard);
  f.fault(24);
  load(f.c, kFiled + kPage);
  f.fault(26);
  peek(f.c, kFiled, 28);
  peek(f.c, kGrows, 29);
  poke(f.c, kGrows - 4 * kPage, 0x45);
  peek(f.c, kGrows - 4 * kPage, 30);
  f.c.finish();
  Proc g;
  g.start(f.c, kSmallMem);
  g.host.add("/tmp", true);
  g.put_str(kPath, "/tmp/file");
  to_pause(g, f.c);
  Store s;
  REQUIRE_EQ(change(g, s), ARMU_OK);
  REQUIRE_EQ(armu_linux_set_resident_limit(g.p, 16 * kPage), ARMU_OK);
  resume(g);
  g.run();   // one step without a budget
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(totals_of(g).pages_brought_in > 2 * kPages, true);
  CHECK_EQ(g.x(19), 0x41);
  CHECK_EQ(g.x(20), kAccErr);
  CHECK_EQ(g.x(21), kAt);
  CHECK_EQ(g.x(22), kAccErr);
  CHECK_EQ(g.x(23), kAt + kPage);
  CHECK_EQ(g.x(24), kAccErr);
  CHECK_EQ(g.x(25), kGuard);
  CHECK_EQ(g.x(26), kBusErr);
  CHECK_EQ(g.x(27), kFiled + kPage);
  CHECK_EQ(g.x(28), 0x44);
  CHECK_EQ(g.x(29), 0x43);
  CHECK_EQ(g.x(30), 0x45);
}
