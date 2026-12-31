#include "memory.h"
#include "page_source.h"
#include "threads.h"

namespace {
constexpr uint64_t kSharedAnonymous = 0x21;
constexpr uint64_t kAt = kLazyHi - 2 * kPage;
constexpr uint64_t kResult = kAt + 0x800;
constexpr uint64_t kLock = kAt + 8;
constexpr uint64_t kPrivateFlag = 128, kWakeOp = 5, kSigkill = 9;
constexpr uint64_t kOpSet = 0, kOpAdd = 1, kOpUnknown = 7, kCmpEq = 0, kCmpLt = 2;
constexpr int64_t kEnosys = 38;
constexpr int64_t kFirstChild = 101;
constexpr uint32_t kWaiters = 0x80000000u, kDied = 0x40000000u;
constexpr uint64_t futex_op(uint64_t op, uint64_t arg, uint64_t cmp, uint64_t with) { return op << 28 | cmp << 24 | arg << 12 | with; }

void map_shared(Guest &c) { c.sys(NR_mmap, {0, 2 * kPage, 3, kSharedAnonymous, ~0ull, 0}); }
void futex_wait(Guest &c, uint64_t at, uint64_t value, unsigned save = 0, uint64_t flags = 0) {
  c.sys(NR_futex, {at, kFutexWait | flags, value, 0}, save);
}
void futex_wake(Guest &c, uint64_t at, uint64_t count, unsigned save = 0, uint64_t flags = 0) {
  c.sys(NR_futex, {at, kFutexWake | flags, count}, save);
}
void wait_child(Guest &c) { c.sys(NR_wait4, {~0ull, 0, 0, 0}); }
void run_the_child_until_it_waits(Guest &c) { c.sys(NR_sched_yield, {}); }
void run(Proc &g, Store &s, const Guest &c, bool framed) {
  g.start(c, kSmallMem);
  if (framed) {
    s.fill(g.p);
    REQUIRE_EQ(armu_linux_set_page_source(g.p, Store::give, &s), ARMU_OK);
  }
  g.run();
}
std::string message(const Proc &g) { return armu_linux_message(g.p); }
}  // namespace

TEST_CASE("test_a_futex_of_shared_memory_wakes_a_waiter_of_another_process") {
  for (const bool framed : {false, true}) {
    Guest c;
    map_shared(c);
    c.fork();
    futex_wake(c, kAt, 1, 19, kPrivateFlag);
    store(c, 19, kResult);
    futex_wake(c, kAt, 1, 19);
    store(c, 19, kResult + 8);
    c.finish().parent();
    futex_wait(c, kAt, 0, 19);
    wait_child(c);
    c.sys(NR_write, {1, kResult, 16}).finish();
    Proc g;
    Store s;
    run(g, s, c, framed);
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(19), 0);
    const uint64_t woken[2] = {0, 1};
    CHECK_EQ(g.host.out, std::string(reinterpret_cast<const char *>(woken), 16));
  }
}

// One process without the page source: the run that the scheduler's trace records (proofs/CMakeLists.txt).
TEST_CASE("test_a_shared_wake_reaches_the_waiter_that_a_private_one_does_not") {
  Guest c;
  map_shared(c);
  c.fork();
  futex_wake(c, kAt, 1, 0, kPrivateFlag);
  futex_wake(c, kAt, 1);
  c.finish().parent();
  futex_wait(c, kAt, 0, 19);
  wait_child(c);
  c.finish();
  Proc g;
  g.start(c, kSmallMem);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
}

TEST_CASE("test_a_private_wait_on_shared_memory_is_not_woken_by_another_process") {
  for (const uint64_t flags : {uint64_t(0), kPrivateFlag}) {
    Guest c;
    map_shared(c);
    c.fork();
    futex_wait(c, kAt, 0, 0, kPrivateFlag);
    c.finish().parent();
    run_the_child_until_it_waits(c);
    futex_wake(c, kAt, 1, 19, flags);
    wait_child(c);
    c.finish();
    Proc g;
    g.start(c, kSmallMem);
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_STOP);
    CHECK_EQ(g.out.reason, ARMU_STOP_DEADLOCK);
    CHECK_EQ(g.x(19), 0);
  }
}

TEST_CASE("test_waits_on_shared_memory_that_no_process_can_end_stop_as_a_deadlock") {
  Guest c;
  map_shared(c);
  c.fork();
  futex_wait(c, kAt, 0);
  c.finish().parent();
  futex_wait(c, kAt + 4, 0);
  c.finish();
  Proc g;
  g.start(c, kSmallMem);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(g.out.reason, ARMU_STOP_DEADLOCK);
  CHECK_EQ(message(g), "deadlock: every thread waits in a system call that nothing in the run can end: futex");
}

TEST_CASE("test_a_wait_in_the_parent_is_ended_by_a_child_that_has_waited_itself") {
  Guest c;
  map_shared(c);
  c.fork();
  futex_wait(c, kAt, 0);
  futex_wake(c, kAt + 4, 1, 19);
  store(c, 19, kResult);
  c.finish().parent();
  run_the_child_until_it_waits(c);
  futex_wake(c, kAt, 1, 19);
  futex_wait(c, kAt + 4, 0, 20);
  wait_child(c);
  c.sys(NR_write, {1, kResult, 8}).finish();
  Proc g;
  g.start(c, kSmallMem);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 1);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.host.out, std::string("\x01\0\0\0\0\0\0\0", 8));
}

TEST_CASE("test_a_shared_futex_is_one_at_the_address_a_mapping_moved_to") {
  for (const bool framed : {false, true}) {
    Guest c;
    map_shared(c);
    c.fork();
    c.sys(NR_mremap, {kAt, 2 * kPage, 16 * kPage, 1 /* MREMAP_MAYMOVE */, 0}, 19);
    c.raw({0x91004260u, 0xd2800001u, 0xd2800002u, 0xd2800003u});   // add x0, x19, #16; FUTEX_WAIT of the value 0 without a timeout
    c.mov(8, NR_futex);
    c.raw({0xd4000001u});
    c.finish().parent();
    run_the_child_until_it_waits(c);
    futex_wake(c, kAt + 16, 1, 19);
    wait_child(c);
    c.finish();
    Proc g;
    Store s;
    run(g, s, c, framed);
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(19), 1);
  }
}

TEST_CASE("test_a_shared_futex_is_one_for_two_mappings_of_a_file") {
  for (const bool framed : {false, true}) {
    Guest c;
    c.sys(NR_openat, {~99ull, kPath, 2, 0});
    c.sys(NR_mmap, {0, 2 * kPage, 3, 1, 3, 0});
    c.fork();
    c.sys(NR_mmap, {0, kPage, 3, 1, 3, kPage}, 19);
    c.raw({0xaa1303e0u, 0xd2800001u, 0xd2800002u, 0xd2800003u});   // mov x0, x19; FUTEX_WAIT of the value 0 without a timeout
    c.mov(8, NR_futex);
    c.raw({0xd4000001u});
    c.finish().parent();
    run_the_child_until_it_waits(c);
    futex_wake(c, kAt + kPage, 1, 19);
    wait_child(c);
    c.finish();
    Proc g;
    Store s;
    g.host.add("/data", false, std::string(2 * kPage, '\0'));
    g.start(c, kSmallMem);
    g.put_str(kPath, "/data");
    if (framed) {
      s.fill(g.p);
      REQUIRE_EQ(armu_linux_set_page_source(g.p, Store::give, &s), ARMU_OK);
    }
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(19), 1);
  }
}

TEST_CASE("test_a_requeue_moves_the_waiters_of_other_processes") {
  Guest c;
  map_shared(c);
  for (int i = 0; i < 2; i++) {
    c.fork();
    futex_wait(c, kAt, 0);
    c.finish().parent();
  }
  run_the_child_until_it_waits(c);
  c.sys(NR_futex, {kAt, kFutexCmpRequeue, 1, 1, kAt + 64, 0}, 19);
  futex_wake(c, kAt, 2, 20);
  futex_wake(c, kAt + 64, 2, 21);
  wait_child(c);
  wait_child(c);
  c.finish();
  Proc g;
  g.start(c, kSmallMem);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 2);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), 1);
}

TEST_CASE("test_futex_wake_op_changes_the_second_word_and_wakes_on_both") {
  Guest c;
  map_shared(c);
  c.fork();
  futex_wait(c, kAt, 0);
  c.finish().parent();
  c.fork();
  futex_wait(c, kAt + 8, 0);
  c.finish().parent();
  run_the_child_until_it_waits(c);
  c.sys(NR_futex, {kAt, kWakeOp, 1, 1, kAt + 8, futex_op(kOpSet, 5, kCmpEq, 0)}, 19);
  c.sys(NR_write, {1, kAt + 8, 4});
  c.sys(NR_futex, {kAt, kWakeOp, 1, 1, kAt + 8, futex_op(kOpAdd, 3, kCmpLt, 0)}, 20);
  c.sys(NR_write, {1, kAt + 8, 4});
  c.sys(NR_futex, {kAt, kWakeOp, 1, 1, kAt + 8, futex_op(kOpUnknown, 0, kCmpEq, 0)}, 21);
  c.sys(NR_futex, {kAt, kWakeOp, 1, 1, 8, 0}, 22);
  wait_child(c);
  wait_child(c);
  c.finish();
  Proc g;
  g.start(c, kSmallMem);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 2);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), -kEnosys);
  CHECK_EQ(g.x(22), -kEfault);
  CHECK_EQ(g.host.out, std::string("\x05\0\0\0\x08\0\0\0", 8));
}

namespace {
void take_robust_lock(Guest &c) {
  c.sys(NR_set_robust_list, {kBuf, 24});
  c.mov(10, kBuf);
  store(c, 10, kAt);
  c.mov(10, kWaiters | kFirstChild);
  c.mov(9, kLock);
  c.raw({0xb900012au});   // str w10, [x9]
  c.sys(NR_sched_yield, {});
}
void wait_for_the_owner(Guest &c) {
  run_the_child_until_it_waits(c);
  futex_wait(c, kLock, kWaiters | kFirstChild, 19);
  c.sys(NR_write, {1, kLock, 4});
  wait_child(c);
  c.finish();
}
void give_the_head(Proc &g) { robust_head(g, kBuf, kAt, kLock - kAt, 0); }
constexpr uint32_t kHandedOnWord = kWaiters | kDied;
const std::string kHandedOn(reinterpret_cast<const char *>(&kHandedOnWord), sizeof kHandedOnWord);
}  // namespace

TEST_CASE("test_the_robust_locks_of_a_process_that_ends_are_handed_on") {
  enum class End { exit_group, exit, kill, fault, exec };
  Guest second;
  second.finish();
  const std::vector<uint8_t> file = elf_of(second.code);
  for (const End end : {End::exit_group, End::exit, End::kill, End::fault, End::exec}) {
    CAPTURE(int(end));
    Guest c;
    map_shared(c);
    c.fork();
    take_robust_lock(c);
    if (end == End::exit_group) c.finish();
    if (end == End::exit) c.sys(NR_exit, {0});
    if (end == End::kill) c.sys(NR_kill, {kFirstChild, kSigkill});
    if (end == End::fault) poke(c, 8, 1);
    if (end == End::exec) c.sys(NR_execve, {kPath, 0, 0});
    c.parent();
    wait_for_the_owner(c);
    Proc g;
    g.host.add("/prog", false, std::string(file.begin(), file.end()));
    g.host.files["/prog"].exec = true;
    g.start(c, kSmallMem);
    g.put_str(kPath, "/prog");
    give_the_head(g);
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(19), 0);
    CHECK_EQ(g.host.out, kHandedOn);
  }
}

TEST_CASE("test_wake_and_requeue_settle_a_stopped_futex_wait_only_once") {
  for (bool early : {false, true}) {
    for (bool requeue : {false, true}) {
      Guest c;
      map_shared(c);
      c.fork();
      c.sys(NR_futex, {kAt, kFutexWait, 0, kBuf}, 19);
      store(c, 19, kResult);
      c.finish().parent();
      c.sys(NR_read, {0, kBuf + 32, 1});
      if (requeue) {
        c.sys(NR_futex, {kAt, 3, 0, 1, kLock}, 20);
        futex_wake(c, kLock, 1, 19);
      } else {
        futex_wake(c, kAt, 1, 19);
      }
      wait_child(c);
      c.sys(NR_write, {1, kResult, 8}).finish();
      Proc g;
      g.start(c, kSmallMem);
      const uint64_t timeout[2] = {1, 0};
      g.put(kBuf, timeout, sizeof timeout);
      g.host.in_open = true;
      g.host.sleep_again = true;
      REQUIRE_EQ(armu_linux_set_wait_for_signal(g.p, 1), ARMU_OK);
      REQUIRE_EQ(g.step(0), ARMU_LINUX_WAIT);
      REQUIRE_EQ(armu_linux_send_signal(g.p, kFirstChild, 0, 19), ARMU_OK);
      REQUIRE_EQ(g.step(0), ARMU_LINUX_WAIT);
      CHECK_EQ(g.out.timeout_ns, -1);
      if (!early) g.host.now_ns += 2000000000ll;
      g.host.in = "x";
      REQUIRE_EQ(g.step(0), ARMU_LINUX_WAIT);
      if (early) g.host.now_ns += 2000000000ll;
      REQUIRE_EQ(armu_linux_send_signal(g.p, kFirstChild, 0, 18), ARMU_OK);
      REQUIRE_EQ(g.step(0), ARMU_LINUX_EXIT);
      CHECK_EQ(g.x(19), early ? 1 : 0);
      if (requeue) CHECK_EQ(g.x(20), early ? 1 : 0);
      const int64_t result = early ? 0 : -110;
      CHECK_EQ(g.host.out, std::string(reinterpret_cast<const char *>(&result), sizeof result));
    }
  }
}
