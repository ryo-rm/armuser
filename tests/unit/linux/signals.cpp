// Tests of the calls of the group signals (signals, signalfd and inotify; crates/linux/src/calls/signals.rs and sigevents_state.rs). The tests use
// the host table, assembler and process fixture of linux_fixture.h.
#include "../linux_fixture.h"

namespace {

TEST_CASE("test_kill_asks_the_host_only_for_a_missing_process") {
  Proc g;
  g.table.kill = [](void *, const armu_host_kill_call *call) -> int32_t {
    CHECK_EQ(call->size, sizeof *call);
    CHECK_EQ(call->sender_pid, 100);
    CHECK_EQ(call->sender_uid, 1234);
    CHECK_EQ(call->sender_euid, 42);
    CHECK_EQ(call->sender_cap_kill, 0);
    CHECK_GE(call->pid, 1000);
    if (call->pid == 1000) return 0;
    if (call->pid == 1001) return call->sig == 0 ? 0 : -ARMU_ERRNO_EPERM;
    return -ARMU_ERRNO_ESRCH;
  };
  Guest c;
  c.sys(NR_setresuid, {1234, 42, 42})
      .sys(NR_kill, {1000, 0}, 19)
      .sys(NR_kill, {1000, 9}, 20)
      .sys(NR_kill, {1001, 9}, 21)
      .sys(NR_kill, {1002, 0}, 22)
      .sys(NR_tkill, {1001, 0}, 23)
      .sys(NR_tgkill, {1001, 1001, 9}, 24)
      .sys(NR_tgkill, {100, 1000, 0}, 25)
      .sys(NR_kill, {100, 0}, 26)
      .sys(NR_kill, {uint64_t(-1000), 0}, 27)
      .sys(NR_pidfd_open, {1000, 0}, 28)
      .sys(NR_rt_sigqueueinfo, {1000, 9, kBuf}, 29)
      .sys(NR_rt_tgsigqueueinfo, {1000, 1000, 9, kBuf}, 30)
      .finish();
  g.start(c);
  const int32_t info[32] = {9, 0, -1};  // SI_QUEUE
  g.put(kBuf, info, sizeof info);
  g.run();
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), -kEperm);
  CHECK_EQ(g.x(22), -ARMU_ERRNO_ESRCH);
  CHECK_EQ(g.x(23), 0);
  CHECK_EQ(g.x(24), -kEperm);
  CHECK_EQ(g.x(25), -ARMU_ERRNO_ESRCH);
  CHECK_EQ(g.x(26), 0);
  CHECK_EQ(g.x(27), -ARMU_ERRNO_ESRCH);
  CHECK_EQ(g.x(28), -ARMU_ERRNO_ESRCH);
  CHECK_EQ(g.x(29), -ARMU_ERRNO_ESRCH);
  CHECK_EQ(g.x(30), -ARMU_ERRNO_ESRCH);
}

TEST_CASE("test_kill_reports_both_user_ids_and_the_effective_capability") {
  Proc g;
  g.table.kill = [](void *, const armu_host_kill_call *call) -> int32_t {
    CHECK_EQ(call->sender_uid, 1000);
    CHECK_EQ(call->sender_euid, 0);
    CHECK_EQ(call->sig, 9);
    return call->sender_cap_kill == 1 ? 0 : -ARMU_ERRNO_EPERM;
  };
  Guest c;
  c.sys(NR_setresuid, {1000, 0, 0}, 19)
      .sys(NR_kill, {1000, 9}, 20)
      .sys(NR_capset, {kBuf, kBuf + 8}, 21)
      .sys(NR_kill, {1000, 9}, 22)
      .finish();
  g.start(c);
  const uint32_t caps[8] = {0x20080522, 0, 0, 1u << 5};  // CAP_KILL stays permitted but is no longer effective.
  g.put(kBuf, caps, sizeof caps);
  g.run();
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.x(22), -kEperm);
}

TEST_CASE("test_an_invalid_signal_probes_the_host_with_zero_before_einval") {
  Proc g;
  static thread_local int probes;
  probes = 0;
  g.table.kill = [](void *, const armu_host_kill_call *call) -> int32_t {
    ++probes;
    CHECK_EQ(call->sig, 0);
    if (call->pid == 1000) return 0;
    if (call->pid == 1001) return -ARMU_ERRNO_EPERM;
    return -ARMU_ERRNO_ESRCH;
  };
  Guest c;
  c.sys(NR_kill, {1000, 65}, 19).sys(NR_tkill, {1001, 65}, 20).sys(NR_tgkill, {1002, 1002, 65}, 21).finish();
  g.start(c);
  g.run();
  CHECK_EQ(probes, 3);
  CHECK_EQ(g.x(19), -kEinval);
  CHECK_EQ(g.x(20), -kEinval);
  CHECK_EQ(g.x(21), -ARMU_ERRNO_ESRCH);
}

TEST_CASE("test_kill_accepts_only_zero_and_negated_linux_errnos") {
  Proc g;
  g.table.kill = [](void *, const armu_host_kill_call *call) -> int32_t {
    if (call->pid == 1000) return 1;
    return call->pid == 1001 ? -4095 : -4096;
  };
  Guest c;
  c.sys(NR_kill, {1000, 9}, 19).sys(NR_kill, {1001, 9}, 20).sys(NR_kill, {1002, 9}, 21).finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.x(19), -ARMU_ERRNO_EIO);
  CHECK_EQ(g.x(20), -4095);
  CHECK_EQ(g.x(21), -ARMU_ERRNO_EIO);
}

TEST_CASE("test_kill_without_a_host_function_answers_esrch") {
  for (bool shorter : {false, true}) {
    Proc g;
    if (shorter) {
      g.table.size = offsetof(armu_host, kill);
      g.table.kill = [](void *, const armu_host_kill_call *) -> int32_t { return 0; };
    }
    Guest c;
    c.sys(NR_kill, {1000, 0}, 19).sys(NR_tkill, {1000, 9}, 20).finish();
    g.start(c);
    g.run();
    CHECK_EQ(g.x(19), -ARMU_ERRNO_ESRCH);
    CHECK_EQ(g.x(20), -ARMU_ERRNO_ESRCH);
  }
}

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

TEST_CASE("test_a_signal_from_outside_ends_a_guest_that_waits_for_standard_input") {
  Proc g;
  Guest c;
  c.sys(NR_read, {0, kBuf, 16}, 19).finish();
  g.start(c);
  g.host.in_open = true;
  REQUIRE_EQ(g.step(0), ARMU_LINUX_WAIT);
  CHECK_EQ(armu_linux_send_signal(g.p, 0, 0, 15), ARMU_OK);
  CHECK_EQ(g.step(0), ARMU_LINUX_SIGNAL);
  CHECK_EQ(g.out.signal, 15);
  CHECK_EQ(g.out.pid, 100);
}

TEST_CASE("test_a_stop_from_outside_holds_a_read_until_continue") {
  Proc g;
  Guest c;
  c.sys(NR_rt_sigaction, {20, kBuf + 0x100, 0, 8}).sys(NR_read, {0, kBuf, 16}, 19).finish();
  const std::vector<uint64_t> act = add_handler(c, 0);
  g.start(c);
  g.put(kBuf + 0x100, act.data(), 32);
  g.host.in_open = true;
  REQUIRE_EQ(g.step(0), ARMU_LINUX_WAIT);
  REQUIRE_EQ(armu_linux_set_wait_for_signal(g.p, 1), ARMU_OK);
  CHECK_EQ(armu_linux_send_signal(g.p, 0, 0, 19), ARMU_OK);
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  CHECK_EQ(armu_linux_send_signal(g.p, 0, 0, 21), ARMU_OK);
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  CHECK_EQ(armu_linux_charged(g.p), 0u);
  CHECK_EQ(armu_linux_send_signal(g.p, 0, 0, 18), ARMU_OK);
  CHECK_EQ(armu_linux_send_signal(g.p, 0, 0, 20), ARMU_OK);
  CHECK_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEintr);
  CHECK_EQ(g.get64(kBuf + 0x300), 20);
}

}  // namespace
