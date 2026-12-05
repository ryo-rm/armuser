// Tests of the calls of the group signals (signals, signalfd and inotify; crates/linux/src/calls/signals.rs and sigevents_state.rs). The tests use
// the host table, assembler and process fixture of linux_fixture.h.
#include "../linux_fixture.h"

namespace {

// A wait with a timeout of zero takes the pending signal of the set, writes its siginfo, and fails with EAGAIN when none is left. The signal that is not in
// the set stays pending.
TEST_CASE("test_rt_sigtimedwait_takes_a_pending_signal_of_the_set_and_leaves_the_others") {
  Proc g;
  Guest c;
  const uint64_t usr1 = 1ull << 9, usr2 = 1ull << 11, sets[2] = {usr1 | usr2, usr1};
  c.sys(NR_rt_sigprocmask, {0, kBuf, 0, 8}, 0)
      .sys(NR_kill, {100, 10}, 0)
      .sys(NR_kill, {100, 12}, 0)
      .sys(NR_rt_sigtimedwait, {kBuf + 8, kBuf + 0x300, kBuf + 0x100, 8}, 19)
      .sys(NR_rt_sigtimedwait, {kBuf + 8, kBuf + 0x300, kBuf + 0x100, 8}, 20)
      .sys(NR_rt_sigpending, {kBuf + 0x200, 8}, 21)
      .sys(NR_rt_sigtimedwait, {kBuf + 8, kBuf + 0x300, kBuf + 0x100, 4}, 22)
      .finish();
  g.start(c);
  g.put(kBuf, sets, 16);
  const uint64_t zero[2] = {0, 0};
  g.put(kBuf + 0x100, zero, 16);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 10);
  CHECK_EQ(g.x(20), -11);
  CHECK_EQ(g.get64(kBuf + 0x200), usr2);
  CHECK_EQ(g.x(22), -22);
  CHECK_EQ(g.get32(kBuf + 0x300), 10);                     // si_signo
  CHECK_EQ(g.get32(kBuf + 0x300 + 16), 100);               // si_pid: the sender
}

// A signal acted on is charged to the budget: a step of the smallest budget ends with the thread at the first instruction of the handler.
TEST_CASE("test_a_signal_acted_on_is_charged_to_the_budget_and_the_handler_has_not_run_yet") {
  Proc g;
  Guest c;
  c.sys(NR_rt_sigaction, {10, kBuf + 0x100, 0, 8}).sys(NR_kill, {100, 10}).spin();
  const std::vector<uint64_t> act = add_handler(c, 0);
  g.start(c);
  g.put(kBuf + 0x100, act.data(), 32);
  bool at_entry = false;
  for (int i = 0; i < 200 && !at_entry; i++) {
    g.step(1);
    REQUIRE_EQ(g.result, ARMU_LINUX_YIELD);
    at_entry = g.p->st->pc == act[0];
  }
  CHECK(at_entry);
}

}  // namespace
