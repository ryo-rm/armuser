// Tests of armu_linux_send_signal and armu_linux_set_wait_for_signal (include/armuser/linux.h, "Signals from outside"). The tests use the host table,
// assembler and process fixture of linux_fixture.h.
#include "../linux_fixture.h"
#include "threads.h"

namespace {

constexpr uint64_t kSigusr1 = 10, kSigkill = 9, kSigtstp = 20;
constexpr uint64_t kFirst = kBuf, kSecond = kBuf + 8;   // the words the two threads of a test wait on
constexpr uint64_t kSaRestart = 0x10000000;
constexpr uint64_t kSeen = kRec;   // what a handler of seen_by_handler stores: signo, si_code, si_pid, si_uid, tid, count; 8 bytes each

// Appends a three-argument handler that stores what it was given at kSeen and counts its calls. Returns the kernel sigaction.
std::vector<uint64_t> seen_by_handler(Guest &c, uint64_t flags) {
  const uint64_t handler = c.here();
  c.mov(9, kSeen);
  c.raw({str(0, 9, 0), ldrw(10, 1, 8), str(10, 9, 8), ldrw(10, 1, 16), str(10, 9, 16), ldrw(10, 1, 20), str(10, 9, 24)});
  c.sys(NR_gettid, {});
  c.mov(9, kSeen);
  c.raw({str(0, 9, 32), ldr(10, 9, 40), 0x9100054au, str(10, 9, 40), kRet});
  return action(c, handler, flags | kSaSiginfo);
}

// A thread that waits for a word nobody writes: nothing in the run and no host event can end the wait.
void wait_alone(Proc &g) {
  Guest c;
  c.sys(NR_futex, {kBuf, kFutexWait, 0, 0}).finish();
  g.start(c);
}

TEST_CASE("test_a_guest_that_waits_for_a_signal_alone_stops_as_a_deadlock_by_default_and_waits_when_the_embedder_asks_for_that") {
  {
    Proc g;
    wait_alone(g);
    CHECK_EQ(g.step(0), ARMU_LINUX_STOP);
    CHECK_EQ(g.out.reason, ARMU_STOP_DEADLOCK);
  }
  Proc g;
  wait_alone(g);
  CHECK_EQ(armu_linux_set_wait_for_signal(nullptr, 1), ARMU_ERR_ARG);
  CHECK_EQ(armu_linux_set_wait_for_signal(g.p, 2), ARMU_ERR_ARG);
  REQUIRE_EQ(armu_linux_set_wait_for_signal(g.p, 1), ARMU_OK);
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  CHECK_EQ(g.out.timeout_ns, -1);
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  REQUIRE_EQ(armu_linux_send_signal(g.p, 0, 0, 15), ARMU_OK);
  CHECK_EQ(g.step(0), ARMU_LINUX_SIGNAL);
  CHECK_EQ(g.out.signal, 15);
}

TEST_CASE("test_the_setting_may_be_taken_back_between_two_steps") {
  Proc g;
  wait_alone(g);
  REQUIRE_EQ(armu_linux_set_wait_for_signal(g.p, 1), ARMU_OK);
  REQUIRE_EQ(g.step(0), ARMU_LINUX_WAIT);
  REQUIRE_EQ(armu_linux_set_wait_for_signal(g.p, 0), ARMU_OK);
  CHECK_EQ(g.step(0), ARMU_LINUX_STOP);
  CHECK_EQ(g.out.reason, ARMU_STOP_DEADLOCK);
}

TEST_CASE("test_the_handler_of_a_signal_from_outside_sees_no_sender") {
  Proc g;
  Guest c;
  c.sys(NR_rt_sigaction, {kSigusr1, kBuf + 0x100, 0, 8})
      .sys(NR_read, {0, kBuf, 16}, 19)
      .sys(NR_read, {0, kBuf, 16}, 20)
      .finish();
  const std::vector<uint64_t> act = seen_by_handler(c, 0);
  g.start(c);
  g.put(kBuf + 0x100, act.data(), 32);
  g.host.in_open = true;
  REQUIRE_EQ(g.step(0), ARMU_LINUX_WAIT);
  REQUIRE_EQ(armu_linux_send_signal(g.p, 0, 0, kSigusr1), ARMU_OK);
  REQUIRE_EQ(g.step(0), ARMU_LINUX_WAIT);
  CHECK_EQ(g.get64(kSeen), kSigusr1);
  CHECK_EQ(g.get32(kSeen + 8), 0);                     // SI_USER
  CHECK_EQ(g.get32(kSeen + 16), 0);
  CHECK_EQ(g.get32(kSeen + 24), 0);
  CHECK_EQ(g.get64(kSeen + 40), 1);
  REQUIRE_EQ(armu_linux_send_signal(g.p, 0, 100, kSigusr1), ARMU_OK);
  REQUIRE_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(g.get32(kSeen + 8), (uint32_t) -6);         // SI_TKILL
  CHECK_EQ(g.get32(kSeen + 16), 0);
  CHECK_EQ(g.get32(kSeen + 24), 0);
  CHECK_EQ(g.get64(kSeen + 32), 100);
  CHECK_EQ(g.get64(kSeen + 40), 2);
  CHECK_EQ(g.x(19), -kEintr);
  CHECK_EQ(g.x(20), -kEintr);
}

// Two threads, each in a futex wait on a word of its own (100 on kFirst, 101 on kSecond), with the handler of SIGUSR1 shared. The thread that took
// the signal has stored kSeen; main's futex result is at kRec + 0x100 and the second thread's at kRec + 0x108. When block is set, main blocks SIGUSR1.
void two_waiting_threads(Proc &g, bool block) {
  Guest c;
  c.sys(NR_rt_sigaction, {kSigusr1, kBuf + 0x100, 0, 8});
  thread(c, 0, kStacks);
  c.sys(NR_futex, {kSecond, kFutexWait, 0, 0});
  store(c, 0, kRec + 0x108);
  c.sys(NR_exit, {0});
  c.parent();
  if (block) c.sys(NR_rt_sigprocmask, {0, kBuf + 0x200, 0, 8});
  c.sys(NR_futex, {kFirst, kFutexWait, 0, 0});
  store(c, 0, kRec + 0x100);
  c.finish();
  const std::vector<uint64_t> act = seen_by_handler(c, 0);
  g.start(c, kMemSize, kWords);
  g.put(kBuf + 0x100, act.data(), 32);
  put_u64(g, kBuf + 0x200, 1ull << (kSigusr1 - 1));
  REQUIRE_EQ(armu_linux_set_wait_for_signal(g.p, 1), ARMU_OK);
  REQUIRE_EQ(g.step(0), ARMU_LINUX_WAIT);
}

TEST_CASE("test_a_signal_for_one_thread_is_taken_by_that_thread") {
  Proc g;
  two_waiting_threads(g, false);
  REQUIRE_EQ(armu_linux_send_signal(g.p, 0, 101, kSigusr1), ARMU_OK);
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  CHECK_EQ(g.get64(kSeen + 32), 101);
  CHECK_EQ(g.get64(kSeen + 40), 1);
  CHECK_EQ(g.get64(kRec + 0x108), (uint64_t) -kEintr);   // the second thread's wait ended and it exited
  CHECK_EQ(g.get64(kRec + 0x100), 0);                     // main's did not
  REQUIRE_EQ(armu_linux_send_signal(g.p, 0, 100, kSigusr1), ARMU_OK);
  CHECK_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(g.get64(kSeen + 32), 100);
  CHECK_EQ(g.get64(kSeen + 40), 2);
  CHECK_EQ(g.get64(kRec + 0x100), (uint64_t) -kEintr);
}

TEST_CASE("test_a_signal_for_the_process_goes_to_a_thread_that_does_not_block_it") {
  Proc g;
  two_waiting_threads(g, true);
  REQUIRE_EQ(armu_linux_send_signal(g.p, 0, 0, kSigusr1), ARMU_OK);
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  CHECK_EQ(g.get64(kSeen + 32), 101);
  CHECK_EQ(g.get64(kSeen + 40), 1);
  CHECK_EQ(g.get32(kSeen + 8), 0);                        // SI_USER
  CHECK_EQ(g.get64(kRec + 0x100), 0);
}

// The signal waits in the pending set while it is blocked, with the wait going on, and the handler runs when the guest unblocks it.
TEST_CASE("test_a_blocked_signal_waits_for_its_unblocking") {
  Proc g;
  Guest c;
  c.sys(NR_rt_sigaction, {kSigusr1, kBuf + 0x100, 0, 8})
      .sys(NR_rt_sigprocmask, {0, kBuf + 0x200, 0, 8})
      .sys(NR_read, {0, kBuf, 16}, 19)
      .sys(NR_rt_sigpending, {kBuf + 0x400, 8})
      .sys(NR_rt_sigprocmask, {1, kBuf + 0x200, 0, 8})
      .finish();
  const std::vector<uint64_t> act = seen_by_handler(c, 0);
  g.start(c);
  g.put(kBuf + 0x100, act.data(), 32);
  put_u64(g, kBuf + 0x200, 1ull << (kSigusr1 - 1));
  g.host.in_open = true;
  REQUIRE_EQ(g.step(0), ARMU_LINUX_WAIT);
  REQUIRE_EQ(armu_linux_send_signal(g.p, 0, 0, kSigusr1), ARMU_OK);
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  CHECK_EQ(g.get64(kSeen + 40), 0);
  g.host.in = "x";
  CHECK_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 1);
  CHECK_EQ(g.get64(kBuf + 0x400), 1ull << (kSigusr1 - 1));
  CHECK_EQ(g.get64(kSeen), kSigusr1);
  CHECK_EQ(g.get64(kSeen + 40), 1);
}

// SIG_IGN, and the signals whose default action is to ignore them, leave the wait as it is: the guest sees nothing of them.
TEST_CASE("test_an_ignored_signal_leaves_the_wait_as_it_is") {
  Proc g;
  Guest c;
  c.sys(NR_rt_sigaction, {kSigusr1, kBuf + 0x100, 0, 8})
      .sys(NR_read, {0, kBuf, 16}, 19)
      .finish();
  g.start(c);
  const uint64_t ignore[4] = {1, 0, 0, 0};
  g.put(kBuf + 0x100, ignore, 32);
  g.host.in_open = true;
  REQUIRE_EQ(g.step(0), ARMU_LINUX_WAIT);
  REQUIRE_EQ(armu_linux_send_signal(g.p, 0, 0, kSigusr1), ARMU_OK);
  REQUIRE_EQ(armu_linux_send_signal(g.p, 0, 100, 17), ARMU_OK);   // SIGCHLD: ignored by default
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  g.host.in = "x";
  CHECK_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 1);
}

TEST_CASE("test_sigkill_ends_a_guest_that_blocks_and_ignores_all") {
  Proc g;
  Guest c;
  c.sys(NR_rt_sigaction, {15, kBuf + 0x200, 0, 8})
      .sys(NR_rt_sigprocmask, {0, kBuf, 0, 8})
      .sys(NR_read, {0, kBuf + 0x100, 16}, 19)
      .finish();
  g.start(c);
  const uint64_t ignore[4] = {1, 0, 0, 0};
  g.put(kBuf + 0x200, ignore, 32);
  put_u64(g, kBuf, ~0ull);
  g.host.in_open = true;
  REQUIRE_EQ(g.step(0), ARMU_LINUX_WAIT);
  REQUIRE_EQ(armu_linux_send_signal(g.p, 0, 0, 15), ARMU_OK);
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  REQUIRE_EQ(armu_linux_send_signal(g.p, 0, 0, kSigkill), ARMU_OK);
  CHECK_EQ(g.step(0), ARMU_LINUX_SIGNAL);
  CHECK_EQ(g.out.signal, kSigkill);
  CHECK_EQ(g.out.pid, 100);
}

namespace busy {
armu_linux *run = nullptr;
int32_t result = 0;
}

constexpr uint64_t kSigusr2 = 12, kSigterm = 15, kSigstop = 19;
constexpr uint64_t bit(uint64_t signo) { return 1ull << (signo - 1); }
constexpr uint64_t kBlocked = bit(kSigusr1) | bit(kSigusr2);   // the mask a guest of these tests has when it calls
constexpr uint64_t kKillAndStop = bit(kSigkill) | bit(kSigstop);   // a mask the call is given that blocks nothing: these two cannot be blocked
constexpr uint64_t kWaitMask = kBuf + 8, kPair = kBuf + 16, kInside = kBuf + 32, kAfter = kBuf + 40, kZero = kBuf + 64;

// Blocks SIGUSR1 and SIGUSR2 and sends SIGUSR1 to the process: it is pending, and blocked for the guest.
void pending_usr1(Guest &c) {
  c.sys(NR_rt_sigaction, {kSigusr1, kBuf + 0x100, 0, 8})
      .sys(NR_rt_sigprocmask, {0, kBuf, 0, 8})
      .sys(NR_kill, {100, kSigusr1});
}

// Ends the program after the call with its mask stored at kAfter, and gives it a handler for SIGUSR1 that stores the mask it runs under at kInside, with the
// call's mask at kWaitMask (and the pair of pselect6 at kPair). With nested set, the handler calls ppoll with a zero timeout and a mask of no signal first.
void start_masked_wait(Proc &g, Guest &c, uint64_t mask, bool nested = false) {
  c.sys(NR_rt_sigprocmask, {0, 0, kAfter, 8}).finish();
  const uint64_t handler = c.here();
  if (nested) c.sys(NR_ppoll, {0, 0, kZero, kZero, 8}, 20);
  c.sys(NR_rt_sigprocmask, {0, 0, kInside, 8}).raw({kRet});
  const auto act = action(c, handler, kSaRestart);
  g.start(c);
  g.put(kBuf + 0x100, act.data(), 32);
  const uint64_t words[] = {kBlocked, mask, kWaitMask, 8};
  g.put(kBuf, words, sizeof(words));
}

TEST_CASE("test_a_mask_given_to_ppoll_unblocks_a_pending_signal_for_the_wait_only") {
  Proc g;
  Guest c;
  pending_usr1(c);
  c.sys(NR_ppoll, {0, 0, 0, kWaitMask, 8}, 19);
  start_masked_wait(g, c, kKillAndStop);
  REQUIRE_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEintr);
  CHECK_EQ(g.get64(kInside), bit(kSigusr1));
  CHECK_EQ(g.get64(kAfter), kBlocked);
}

TEST_CASE("test_a_mask_given_to_ppoll_that_blocks_a_pending_signal_leaves_the_call_waiting") {
  Proc g;
  Guest c;
  pending_usr1(c);
  c.sys(NR_ppoll, {0, 0, 0, kWaitMask, 8}, 19);
  start_masked_wait(g, c, bit(kSigusr1));
  REQUIRE_EQ(armu_linux_set_wait_for_signal(g.p, 1), ARMU_OK);
  REQUIRE_EQ(g.step(0), ARMU_LINUX_WAIT);
  CHECK_EQ(g.out.timeout_ns, -1);
  CHECK_EQ(g.get64(kInside), 0);
}

TEST_CASE("test_the_mask_from_before_ppoll_comes_back_when_a_descriptor_is_ready") {
  Proc g;
  Guest c;
  c.sys(NR_rt_sigprocmask, {0, kBuf, 0, 8}).sys(NR_ppoll, {kIov, 1, 0, kWaitMask, 8}, 19);
  start_masked_wait(g, c, 0);
  const uint64_t output = 1 | (4ull << 32);
  g.put(kIov, &output, 8);
  REQUIRE_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 1);
  CHECK_EQ(g.get64(kAfter), kBlocked);
}

TEST_CASE("test_the_mask_from_before_ppoll_comes_back_when_the_timeout_passes") {
  Proc g;
  Guest c;
  pending_usr1(c);
  c.sys(NR_ppoll, {0, 0, kZero, kWaitMask, 8}, 19).sys(NR_rt_sigpending, {kIov, 8});
  start_masked_wait(g, c, bit(kSigusr1));
  REQUIRE_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.get64(kIov), bit(kSigusr1));
  CHECK_EQ(g.get64(kAfter), kBlocked);
}

TEST_CASE("test_the_mask_from_before_ppoll_comes_back_when_the_call_fails_after_it_took_the_mask") {
  Proc g;
  Guest c;
  c.sys(NR_rt_sigprocmask, {0, kBuf, 0, 8}).sys(NR_ppoll, {8, 1, 0, kWaitMask, 8}, 19);
  start_masked_wait(g, c, kKillAndStop);
  REQUIRE_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEfault);
  CHECK_EQ(g.get64(kAfter), kBlocked);
}

TEST_CASE("test_a_ppoll_with_a_zero_timeout_fails_with_eintr_when_its_mask_unblocks_a_pending_signal") {
  Proc g;
  Guest c;
  pending_usr1(c);
  c.sys(NR_ppoll, {0, 0, kZero, kWaitMask, 8}, 19);
  start_masked_wait(g, c, kKillAndStop);
  REQUIRE_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEintr);
  CHECK_EQ(g.get64(kInside), bit(kSigusr1));
  CHECK_EQ(g.get64(kAfter), kBlocked);
}

TEST_CASE("test_a_handler_that_calls_ppoll_with_a_mask_does_not_change_the_mask_the_outer_call_gives_back") {
  Proc g;
  Guest c;
  pending_usr1(c);
  c.sys(NR_ppoll, {0, 0, 0, kWaitMask, 8}, 19);
  start_masked_wait(g, c, kKillAndStop, true);
  REQUIRE_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEintr);
  CHECK_EQ(g.get64(kInside), bit(kSigusr1));
  CHECK_EQ(g.get64(kAfter), kBlocked);
}

TEST_CASE("test_a_mask_given_to_pselect6_unblocks_a_pending_signal_for_the_wait_only") {
  Proc g;
  Guest c;
  pending_usr1(c);
  c.sys(NR_pselect6, {0, 0, 0, 0, 0, kPair}, 19);
  start_masked_wait(g, c, bit(kSigterm));
  REQUIRE_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEintr);
  CHECK_EQ(g.get64(kInside), bit(kSigterm) | bit(kSigusr1));
  CHECK_EQ(g.get64(kAfter), kBlocked);
}

TEST_CASE("test_a_pselect6_with_a_zero_timeout_fails_with_eintr_when_its_mask_unblocks_a_pending_signal") {
  Proc g;
  Guest c;
  pending_usr1(c);
  c.sys(NR_pselect6, {0, 0, 0, 0, kZero, kPair}, 19);
  start_masked_wait(g, c, bit(kSigterm));
  REQUIRE_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEintr);
  CHECK_EQ(g.get64(kInside), bit(kSigterm) | bit(kSigusr1));
  CHECK_EQ(g.get64(kAfter), kBlocked);
}

TEST_CASE("test_a_mask_given_to_epoll_pwait_unblocks_a_pending_signal_for_the_wait_only") {
  Proc g;
  Guest c;
  pending_usr1(c);
  c.sys(NR_epoll_create1, {0}).sys(NR_epoll_pwait, {3, kIov, 1, ~0ull, kWaitMask, 8}, 19);
  start_masked_wait(g, c, 0);
  REQUIRE_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEintr);
  CHECK_EQ(g.get64(kInside), bit(kSigusr1));
  CHECK_EQ(g.get64(kAfter), kBlocked);
}

TEST_CASE("test_the_mask_from_before_epoll_pwait_comes_back_when_the_call_fails_after_it_took_the_mask") {
  Proc g;
  Guest c;
  c.sys(NR_rt_sigprocmask, {0, kBuf, 0, 8}).sys(NR_epoll_pwait, {99, kIov, 1, 0, kWaitMask, 8}, 19);
  start_masked_wait(g, c, kKillAndStop);
  REQUIRE_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEbadf);
  CHECK_EQ(g.get64(kAfter), kBlocked);
}

TEST_CASE("test_epoll_pwait_reads_its_mask_before_it_checks_the_number_of_events") {
  Proc g;
  Guest c;
  c.sys(NR_epoll_create1, {0}).sys(NR_epoll_pwait, {3, kIov, 0, 0, 8, 8}, 19);
  start_masked_wait(g, c, 0);
  REQUIRE_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEfault);
}

enum class Wait { pipe_read, wait4, futex, futex_timeout, ppoll, nanosleep, sigsuspend };

// Starts a guest that waits in the call of `kind` with a handler for SIGUSR1 installed with `flags`, and sends it SIGUSR1 once it waits.
void wait_and_send_sigusr1(Proc &g, Wait kind, uint64_t flags) {
  g.host.sleep_again = true;
  Guest c;
  c.sys(NR_rt_sigaction, {kSigusr1, kBuf + 0x100, 0, 8});
  if (kind == Wait::wait4) {
    c.fork();
    c.sys(NR_futex, {kSecond, kFutexWait, 0, 0}).finish();
    c.parent();
  }
  if (kind == Wait::pipe_read) c.sys(NR_pipe2, {kBuf + 0x700, 0});
  switch (kind) {
    case Wait::pipe_read: c.sys(NR_read, {3, kBuf + 0x800, 16}, 19); break;
    case Wait::wait4: c.sys(NR_wait4, {~0ull, kBuf + 0x500, 0, 0}, 19); break;
    case Wait::futex: c.sys(NR_futex, {kFirst, kFutexWait, 0, 0}, 19); break;
    case Wait::futex_timeout: c.sys(NR_futex, {kFirst, kFutexWait, 0, kBuf + 0x400}, 19); break;
    case Wait::ppoll: c.sys(NR_ppoll, {0, 0, kBuf + 0x400, 0}, 19); break;
    case Wait::nanosleep: c.sys(NR_nanosleep, {kBuf + 0x400, kBuf + 0x600}, 19); break;
    case Wait::sigsuspend: c.sys(NR_rt_sigsuspend, {kBuf + 0x440, 8}, 19); break;
  }
  c.finish();
  const std::vector<uint64_t> act = seen_by_handler(c, flags);
  g.start(c);
  g.put(kBuf + 0x100, act.data(), 32);
  const uint64_t ten_seconds[2] = {10, 0};
  g.put(kBuf + 0x400, ten_seconds, 16);
  REQUIRE_EQ(armu_linux_set_wait_for_signal(g.p, 1), ARMU_OK);
  REQUIRE_EQ(g.step(0), ARMU_LINUX_WAIT);
  REQUIRE_EQ(armu_linux_send_signal(g.p, 0, 0, kSigusr1), ARMU_OK);
}

// The handler ran and the call failed with EINTR, and the guest went on.
void check_ends_with_eintr(Wait kind, uint64_t flags) {
  Proc g;
  wait_and_send_sigusr1(g, kind, flags);
  CHECK_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(g.get64(kSeen + 40), 1);
  CHECK_EQ(g.x(19), -kEintr);
}

// The handler ran and the call was made again: the guest still waits, and SIGKILL ends it.
void check_is_called_again(Wait kind) {
  Proc g;
  wait_and_send_sigusr1(g, kind, kSaRestart);
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  CHECK_EQ(g.get64(kSeen + 40), 1);
  REQUIRE_EQ(armu_linux_send_signal(g.p, 0, 0, kSigkill), ARMU_OK);
  CHECK_EQ(g.step(0), ARMU_LINUX_SIGNAL);
}

// A call that signal(7) lists is made again with SA_RESTART and fails with EINTR without it; every other call fails with EINTR in both cases.
TEST_CASE("test_a_read_of_a_pipe_is_made_again_with_sa_restart_and_fails_with_eintr_without") {
  check_is_called_again(Wait::pipe_read);
  check_ends_with_eintr(Wait::pipe_read, 0);
}

TEST_CASE("test_wait4_is_made_again_with_sa_restart_and_fails_with_eintr_without") {
  check_is_called_again(Wait::wait4);
  check_ends_with_eintr(Wait::wait4, 0);
}

TEST_CASE("test_a_futex_wait_without_timeout_is_made_again_with_sa_restart_and_fails_with_eintr_without") {
  check_is_called_again(Wait::futex);
  check_ends_with_eintr(Wait::futex, 0);
}

TEST_CASE("test_a_futex_wait_with_timeout_fails_with_eintr_even_with_sa_restart") {
  check_ends_with_eintr(Wait::futex_timeout, kSaRestart);
  check_ends_with_eintr(Wait::futex_timeout, 0);
}

TEST_CASE("test_ppoll_fails_with_eintr_even_with_sa_restart") {
  check_ends_with_eintr(Wait::ppoll, kSaRestart);
  check_ends_with_eintr(Wait::ppoll, 0);
}

TEST_CASE("test_rt_sigsuspend_fails_with_eintr_even_with_sa_restart") {
  check_ends_with_eintr(Wait::sigsuspend, kSaRestart);
  check_ends_with_eintr(Wait::sigsuspend, 0);
}

TEST_CASE("test_nanosleep_fails_with_eintr_and_writes_what_remains_even_with_sa_restart") {
  for (const uint64_t flags : {uint64_t(0), kSaRestart}) {
    Proc g;
    wait_and_send_sigusr1(g, Wait::nanosleep, flags);
    CHECK_EQ(g.step(0), ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(19), -kEintr);
    CHECK_EQ(g.get64(kBuf + 0x600), 10);
    CHECK_EQ(g.get64(kBuf + 0x608), 0);
  }
}

// A real-time signal sent again queues again, up to the bound of the process, and a send that finds the queue full is dropped as kill drops it; a
// signal below SIGRTMIN is pending once however often it is sent.
TEST_CASE("test_a_real_time_signal_from_outside_queues_and_a_full_queue_drops_it") {
  constexpr uint64_t kRealTime = 40, kQueued = 1025;   // the first instance is pending, and 1024 are queued
  Proc g;
  Guest c;
  c.sys(NR_rt_sigprocmask, {0, kBuf, 0, 8}).sys(NR_read, {0, kBuf + 0x100, 16});
  for (uint64_t i = 1; i < kQueued; i++) c.sys(NR_rt_sigtimedwait, {kBuf + 0x10, kBuf + 0x200, kBuf + 0x400, 8});
  c.sys(NR_rt_sigtimedwait, {kBuf + 0x10, kBuf + 0x200, kBuf + 0x400, 8}, 19)
      .sys(NR_rt_sigtimedwait, {kBuf + 0x10, kBuf + 0x200, kBuf + 0x400, 8}, 20)
      .sys(NR_rt_sigtimedwait, {kBuf + 0x18, kBuf + 0x300, kBuf + 0x400, 8}, 21)
      .sys(NR_rt_sigtimedwait, {kBuf + 0x18, kBuf + 0x300, kBuf + 0x400, 8}, 22)
      .finish();
  g.start(c);
  put_u64(g, kBuf, (1ull << (kRealTime - 1)) | (1ull << (kSigusr1 - 1)));
  put_u64(g, kBuf + 0x10, 1ull << (kRealTime - 1));
  put_u64(g, kBuf + 0x18, 1ull << (kSigusr1 - 1));
  g.host.in_open = true;
  REQUIRE_EQ(g.step(0), ARMU_LINUX_WAIT);
  for (uint64_t i = 0; i < kQueued + 5; i++) CHECK_EQ(armu_linux_send_signal(g.p, 0, 0, kRealTime), ARMU_OK);
  for (int i = 0; i < 3; i++) CHECK_EQ(armu_linux_send_signal(g.p, 0, 0, kSigusr1), ARMU_OK);
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  g.host.in = "x";
  CHECK_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), kRealTime);
  CHECK_EQ(g.x(20), -kEagain);
  CHECK_EQ(g.x(21), kSigusr1);
  CHECK_EQ(g.x(22), -kEagain);
}

// A blocked signal is taken by rt_sigtimedwait that waits for it, and read from a signalfd that has it in its set, with the sender the handler sees.
TEST_CASE("test_rt_sigtimedwait_and_a_signalfd_take_a_signal_from_outside") {
  Proc g;
  Guest c;
  c.sys(NR_rt_sigprocmask, {0, kBuf, 0, 8})
      .sys(NR_rt_sigtimedwait, {kBuf, kBuf + 0x200, 0, 8}, 19)
      .sys(NR_signalfd4, {~0ull, kBuf, 8, 0}, 20)
      .sys(NR_read, {3, kBuf + 0x300, 128}, 21)
      .finish();
  g.start(c);
  put_u64(g, kBuf, 1ull << (kSigusr1 - 1));
  REQUIRE_EQ(armu_linux_set_wait_for_signal(g.p, 1), ARMU_OK);
  REQUIRE_EQ(g.step(0), ARMU_LINUX_WAIT);
  REQUIRE_EQ(armu_linux_send_signal(g.p, 0, 0, kSigusr1), ARMU_OK);
  REQUIRE_EQ(g.step(0), ARMU_LINUX_WAIT);
  CHECK_EQ(g.x(19), kSigusr1);
  CHECK_EQ(g.get32(kBuf + 0x200), kSigusr1);          // si_signo
  CHECK_EQ(g.get32(kBuf + 0x200 + 8), 0);             // si_code: SI_USER
  CHECK_EQ(g.get32(kBuf + 0x200 + 16), 0);            // si_pid
  CHECK_EQ(g.get32(kBuf + 0x200 + 20), 0);            // si_uid
  REQUIRE_EQ(armu_linux_send_signal(g.p, 0, 100, kSigusr1), ARMU_OK);
  CHECK_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(21), 128);
  CHECK_EQ(g.get32(kBuf + 0x300), kSigusr1);          // ssi_signo
  CHECK_EQ(g.get32(kBuf + 0x300 + 8), (uint32_t) -6); // ssi_code: SI_TKILL
  CHECK_EQ(g.get32(kBuf + 0x300 + 12), 0);            // ssi_pid
  CHECK_EQ(g.get32(kBuf + 0x300 + 16), 0);            // ssi_uid
}

// A thread held in a host call takes no handler, and takes a signal that ends its process at once.
TEST_CASE("test_a_thread_held_in_a_host_call_takes_only_a_signal_that_ends_its_process") {
  const auto held = [](Proc &g) {
    g.hostcall_region_size = 4096;
    Guest c;
    c.sys(NR_rt_sigaction, {kSigusr1, kBuf + 0x100, 0, 8});
    c.mov(16, ARMU_LINUX_HOSTCALL_REGION_LO + 16);
    c.raw({0xd63f0200u});   // blr x16
    c.finish();
    const std::vector<uint64_t> act = seen_by_handler(c, 0);
    g.start(c);
    g.put(kBuf + 0x100, act.data(), 32);
    REQUIRE_EQ(g.step(0), ARMU_LINUX_HOSTCALL);
    armu_linux_hostcall_event ev = {};
    REQUIRE_EQ(armu_linux_hostcall(g.p, &ev), ARMU_OK);
    REQUIRE_EQ(armu_linux_hostcall_hold(g.p, 100), ARMU_OK);
    REQUIRE_EQ(g.step(0), ARMU_LINUX_WAIT);
  };
  {
    Proc g;
    held(g);
    REQUIRE_EQ(armu_linux_send_signal(g.p, 0, 0, kSigusr1), ARMU_OK);
    CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
    CHECK_EQ(g.get64(kSeen + 40), 0);
    REQUIRE_EQ(armu_linux_hostcall_resume(g.p, 100), ARMU_OK);
    CHECK_EQ(g.step(0), ARMU_LINUX_EXIT);
    CHECK_EQ(g.get64(kSeen + 40), 1);
  }
  Proc g;
  held(g);
  REQUIRE_EQ(armu_linux_send_signal(g.p, 0, 0, kSigusr1), ARMU_OK);
  REQUIRE_EQ(armu_linux_send_signal(g.p, 0, 0, 15), ARMU_OK);
  CHECK_EQ(g.step(0), ARMU_LINUX_SIGNAL);
  CHECK_EQ(g.out.signal, 15);
  CHECK_EQ(g.get64(kSeen + 40), 0);
  CHECK(armu_linux_hostcall_state_ptr(g.p, 100) == nullptr);
}


// The process that runs with a child (101) that waits for a word nobody writes.
void with_a_waiting_child(Proc &g) {
  Guest c;
  c.fork(19);
  c.sys(NR_futex, {kSecond, kFutexWait, 0, 0});
  c.parent();
  c.sys(NR_futex, {kFirst, kFutexWait, 0, 0}).finish();
  g.start(c);
  REQUIRE_EQ(armu_linux_set_wait_for_signal(g.p, 1), ARMU_OK);
  REQUIRE_EQ(g.step(0), ARMU_LINUX_WAIT);
}

TEST_CASE("test_the_entry_refuses_bad_arguments_an_ended_run_and_a_call_from_a_host_function") {
  {
    Proc g;
    with_a_waiting_child(g);
    CHECK_EQ(armu_linux_send_signal(nullptr, 0, 0, kSigusr1), ARMU_ERR_ARG);
    CHECK_EQ(armu_linux_send_signal(g.p, 0, 0, 65), ARMU_ERR_ARG);
    CHECK_EQ(armu_linux_send_signal(g.p, 0, -1, kSigusr1), ARMU_ERR_ARG);
    CHECK_EQ(armu_linux_send_signal(g.p, 999, 0, kSigusr1), ARMU_ERR_ARG);
    CHECK_EQ(armu_linux_send_signal(g.p, 0, 999, kSigusr1), ARMU_ERR_ARG);
    CHECK_EQ(armu_linux_send_signal(g.p, 0, 101, kSigusr1), ARMU_ERR_ARG);   // a thread of the child, not of the initial process
    CHECK_EQ(armu_linux_send_signal(g.p, 101, 100, kSigusr1), ARMU_ERR_ARG);
    CHECK_EQ(armu_linux_send_signal(g.p, 0, 0, 0), ARMU_OK);
    CHECK_EQ(armu_linux_send_signal(g.p, 100, 100, 0), ARMU_OK);
    CHECK_EQ(armu_linux_send_signal(g.p, 101, 0, 0), ARMU_OK);
    CHECK_EQ(armu_linux_send_signal(g.p, 101, 101, 0), ARMU_OK);
    CHECK_EQ(armu_linux_send_signal(g.p, 999, 0, 0), ARMU_ERR_ARG);
    CHECK_EQ(armu_linux_send_signal(g.p, 0, 999, 0), ARMU_ERR_ARG);
    CHECK_EQ(armu_linux_send_signal(g.p, 0, 0, 64), ARMU_OK);
    CHECK_EQ(g.step(0), ARMU_LINUX_SIGNAL);                        // a process that ends is not a process to send to any more
    CHECK_EQ(armu_linux_send_signal(g.p, 0, 0, kSigusr1), ARMU_ERR_STATE);
  }
  {
    Proc g;
    armu_linux_config cfg = config_for(&g.table, kMemSize);
    REQUIRE_EQ(armu_linux_new(&cfg, &g.p), ARMU_OK);
    CHECK_EQ(armu_linux_send_signal(g.p, 0, 0, kSigusr1), ARMU_ERR_STATE);
  }
  {
    Proc g;
    g.table.write = [](void *, int32_t fd, const void *, size_t n) -> int32_t {
      if (fd == 2) busy::result = armu_linux_send_signal(busy::run, 0, 0, 0);
      return (int32_t) n;
    };
    Guest c;
    c.sys(NR_write, {2, kPath, 1}, 19).finish();
    g.start(c);
    g.put_str(kPath, "x");
    busy::run = g.p;
    CHECK_EQ(g.step(0), ARMU_LINUX_EXIT);
    CHECK_EQ(busy::result, ARMU_ERR_BUSY);
    CHECK_EQ(g.x(19), 1);
  }
}

// kill(2) on a process that has exited and was not waited for succeeds and does nothing: its status stays what it was.
TEST_CASE("test_a_process_that_exited_and_was_not_waited_for_takes_a_signal_without_effect") {
  Proc g;
  Guest c;
  c.sys(NR_rt_sigaction, {kSigusr1, kBuf + 0x100, 0, 8});
  c.fork(19);
  c.sys(NR_exit, {0});
  c.parent();
  c.sys(NR_sched_yield, {});
  c.sys(NR_futex, {kFirst, kFutexWait, 0, 0}, 21)
      .sys(NR_wait4, {101, kBuf + 0x500, 0, 0}, 20)
      .finish();
  const std::vector<uint64_t> act = seen_by_handler(c, 0);
  g.start(c);
  g.put(kBuf + 0x100, act.data(), 32);
  REQUIRE_EQ(armu_linux_set_wait_for_signal(g.p, 1), ARMU_OK);
  REQUIRE_EQ(g.step(0), ARMU_LINUX_WAIT);
  CHECK_EQ(armu_linux_send_signal(g.p, 101, 0, kSigkill), ARMU_OK);
  CHECK_EQ(armu_linux_send_signal(g.p, 101, 101, kSigusr1), ARMU_OK);
  CHECK_EQ(armu_linux_send_signal(g.p, 101, 100, kSigusr1), ARMU_ERR_ARG);
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  CHECK_EQ(g.get64(kSeen + 40), 0);
  REQUIRE_EQ(armu_linux_send_signal(g.p, 0, 0, kSigusr1), ARMU_OK);
  CHECK_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(21), -kEintr);
  CHECK_EQ(g.x(20), 101);
  CHECK_EQ(g.get32(kBuf + 0x500), 0);   // exited with 0, not killed by SIGKILL
}

// Three children (101, 102, 103) of the initial process (group 100) wait for a word nobody writes; 101 and 102 are moved to the group 101, so that 103
// stays in the group 100 with its parent. The parent then waits for 101 and 102 and asks about 103 without waiting (x(22), x(23), x(24)).
void with_a_group_of_two(Proc &g) {
  Guest c;
  for (int i = 0; i < 3; i++) {
    c.fork(19 + i);
    c.sys(NR_futex, {kSecond, kFutexWait, 0, 0}).finish();
    c.parent();
  }
  c.sys(NR_setpgid, {101, 101}).sys(NR_setpgid, {102, 101});
  c.sys(NR_wait4, {101, kBuf + 0x500, 0, 0}, 22).sys(NR_wait4, {102, kBuf + 0x600, 0, 0}, 23).sys(NR_wait4, {103, kBuf + 0x700, 1, 0}, 24).finish();
  g.start(c);
  REQUIRE_EQ(armu_linux_set_wait_for_signal(g.p, 1), ARMU_OK);
  REQUIRE_EQ(g.step(0), ARMU_LINUX_WAIT);
}

TEST_CASE("test_a_negative_pid_sends_to_every_process_of_that_group_and_to_no_other") {
  Proc g;
  with_a_group_of_two(g);
  REQUIRE_EQ(armu_linux_send_signal(g.p, -101, 0, kSigusr1), ARMU_OK);
  CHECK_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(22), 101);
  CHECK_EQ(g.x(23), 102);
  CHECK_EQ(g.x(24), 0);                  // 103 is in another group and still waits
  CHECK_EQ(g.get32(kBuf + 0x500), kSigusr1);
  CHECK_EQ(g.get32(kBuf + 0x600), kSigusr1);
}

TEST_CASE("test_the_group_of_the_initial_process_is_the_group_100") {
  Proc g;
  with_a_group_of_two(g);
  REQUIRE_EQ(armu_linux_send_signal(g.p, -100, 0, 15), ARMU_OK);   // the parent and 103
  CHECK_EQ(g.step(0), ARMU_LINUX_SIGNAL);
  CHECK_EQ(g.out.signal, 15);
}

TEST_CASE("test_a_negative_pid_that_names_no_group_or_no_process_to_signal_is_refused") {
  Proc g;
  with_a_group_of_two(g);
  CHECK_EQ(armu_linux_send_signal(g.p, -999, 0, kSigusr1), ARMU_ERR_ARG);   // no such group
  CHECK_EQ(armu_linux_send_signal(g.p, -1, 0, kSigusr1), ARMU_ERR_ARG);     // every process: not offered
  CHECK_EQ(armu_linux_send_signal(g.p, INT64_MIN, 0, kSigusr1), ARMU_ERR_ARG);
  CHECK_EQ(armu_linux_send_signal(g.p, -101, 101, kSigusr1), ARMU_ERR_ARG); // a thread names a process, not a group
  CHECK_EQ(armu_linux_send_signal(g.p, -101, 0, 65), ARMU_ERR_ARG);
  CHECK_EQ(armu_linux_send_signal(g.p, -101, 0, 0), ARMU_OK);               // 0 tells whether the group exists
  CHECK_EQ(armu_linux_send_signal(g.p, -999, 0, 0), ARMU_ERR_ARG);
  CHECK_EQ(armu_linux_send_signal(g.p, -101, 0, 19), ARMU_OK);
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
}

TEST_CASE("test_each_member_of_an_orphaned_group_uses_its_own_disposition") {
  Proc g;
  Guest c;
  c.sys(NR_rt_sigaction, {kSigtstp, kBuf + 0x100, 0, 8});
  c.fork(19);
  c.sys(NR_rt_sigaction, {kSigtstp, kBuf + 0x200, 0, 8}).sys(NR_futex, {kSecond, kFutexWait, 0, 0}).finish();   // the zeroed action at kBuf + 0x200 is SIG_DFL
  c.parent();
  c.sys(NR_futex, {kFirst, kFutexWait, 0, 0}, 21).finish();
  const std::vector<uint64_t> act = seen_by_handler(c, 0);
  g.start(c);
  g.put(kBuf + 0x100, act.data(), 32);
  REQUIRE_EQ(armu_linux_set_wait_for_signal(g.p, 1), ARMU_OK);
  REQUIRE_EQ(g.step(0), ARMU_LINUX_WAIT);
  CHECK_EQ(armu_linux_send_signal(g.p, -100, 0, kSigtstp), ARMU_OK);
  CHECK_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_NE(g.get64(kSeen + 40), 0);
}

// kill(2) to a group whose members have all exited and were not waited for succeeds and does nothing.
TEST_CASE("test_a_group_whose_processes_all_exited_and_were_not_waited_for_takes_a_signal_without_effect") {
  Proc g;
  Guest c;
  c.fork(19);
  c.sys(NR_setpgid, {0, 0}).sys(NR_exit, {0});
  c.parent();
  c.sys(NR_sched_yield, {}).sys(NR_futex, {kFirst, kFutexWait, 0, 0}, 21).finish();
  g.start(c);
  REQUIRE_EQ(armu_linux_set_wait_for_signal(g.p, 1), ARMU_OK);
  REQUIRE_EQ(g.step(0), ARMU_LINUX_WAIT);
  CHECK_EQ(armu_linux_send_signal(g.p, -101, 0, kSigkill), ARMU_OK);
  CHECK_EQ(armu_linux_send_signal(g.p, -101, 0, 0), ARMU_OK);
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
}

}  // namespace

TEST_CASE("test_a_stopped_job_does_not_take_the_turn_at_the_call_limit") {
  Proc g;
  Guest c;
  c.fork().sys(NR_kill, {101, 19}).sys(NR_write, {1, kPath, 1}).finish().parent();
  c.sys(NR_sched_yield, {});
  for (int i = 0; i < 256; ++i) c.sys(NR_getpid, {});
  const auto limit = c.here();
  c.sys(NR_write, {1, kPath2, 1}).sys(NR_wait4, {101, 0, 0, 0}).finish();
  g.start(c);
  g.put_str(kPath, "c");
  g.put_str(kPath2, "p");
  while (g.p->st->pc != limit) REQUIRE_EQ(g.step(128), ARMU_LINUX_YIELD);
  REQUIRE_EQ(armu_linux_send_signal(g.p, 101, 0, 18), ARMU_OK);
  CHECK_EQ(g.step(), ARMU_LINUX_EXIT);
  CHECK_EQ(g.host.out, "pc");
}
