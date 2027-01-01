// Tests of the calls of the group sigevents (signalfd4, rt_sigsuspend, the sigqueue calls and inotify; crates/linux/src/calls/signals.rs and
// sigevents_state.rs). The tests use the host table, assembler and process fixture of linux_fixture.h. The kernel's answers to what a program does
// with these calls are in tests/e2e/linux/sigevents.c. These tests hold what the layer stops at, by name, and the limits on what a guest can make it
// keep.
#include "../linux_fixture.h"
#include "threads.h"

namespace {

// A struct siginfo as rt_sigqueueinfo takes it: si_signo, si_errno, si_code, then si_pid and si_uid at 16 and si_value at 24.
struct SigInfo {
  int32_t signo = 0, error = 0, code = -1, pad = 0;
  int32_t pid = 0, uid = 0;
  uint64_t value = 0;
  uint8_t rest[96] = {};
};

TEST_CASE("process_exit_reports_the_first_queued_siginfo") {
  Proc g;
  static armu_host_process_exit event;
  event = {};
  g.table.process_exit = [](void *, const armu_host_process_exit *e) { event = *e; };
  Guest c;
  c.sys(NR_rt_sigprocmask, {0, kBuf, 0, 8})
      .sys(NR_rt_sigqueueinfo, {100, 40, kBuf + 0x100})
      .sys(NR_kill, {100, 40})
      .sys(NR_rt_sigprocmask, {1, kBuf, 0, 8}).finish();
  g.start(c);
  const uint64_t mask = 1ull << 39;
  SigInfo info;
  info.pid = 345;
  info.uid = 789;
  SUBCASE("SI_QUEUE carries the supplied sender") { info.code = -1; }
  SUBCASE("SI_SIGIO carries I/O data in place of a sender") { info.code = -5; }
  g.put(kBuf, &mask, sizeof mask);
  g.put(kBuf + 0x100, &info, sizeof info);
  REQUIRE_EQ(g.step(), ARMU_LINUX_SIGNAL);
  CHECK_EQ(event.wstatus, 40);
  CHECK_EQ(event.signal_code, info.code);
  CHECK_EQ(event.sender_pid, info.code == -1 ? info.pid : 0);
  CHECK_EQ(event.sender_uid, info.code == -1 ? info.uid : 0);
  CHECK_EQ(event.fault_address, 0);
}

TEST_CASE("process_exit_does_not_report_a_timer_id_as_a_sender") {
  Proc g;
  static armu_host_process_exit event;
  g.table.process_exit = [](void *, const armu_host_process_exit *e) { event = *e; };
  Guest c;
  c.sys(NR_timer_create, {1, 0, kBuf})
      .sys(NR_timer_create, {1, 0, kBuf + 4})
      .sys(NR_timer_settime, {1, 0, kBuf + 32, 0})
      .sys(NR_nanosleep, {kBuf + 64, 0}).finish();
  g.start(c);
  const uint64_t spec[] = {0, 0, 1, 0}, nap[] = {2, 0};
  g.put(kBuf + 32, spec, sizeof spec);
  g.put(kBuf + 64, nap, sizeof nap);
  REQUIRE_EQ(g.step(), ARMU_LINUX_SIGNAL);
  CHECK_EQ(event.wstatus, 14);
  CHECK_EQ(event.signal_code, -2);
  CHECK_EQ(event.sender_pid, 0);
  CHECK_EQ(event.sender_uid, 0);
  CHECK_EQ(event.fault_address, 0);
}

// What the layer does not keep of a siginfo, and the calls that have no source of events, stop the run and name themselves.
TEST_CASE("test_the_sigqueue_calls_stop_by_name_for_what_they_do_not_keep") {
  SigInfo tail_set, fault_code;
  tail_set.rest[8] = 1;
  fault_code.code = 7;
  const char *kept = "with bytes of the siginfo past its value", *layout = "with a positive si_code on a fault, child or I/O signal";
  const struct { bool thread; uint64_t sig; const SigInfo *info; const char *why; } cases[] = {
    {false, 40, &tail_set, kept},
    {false, 11, &fault_code, layout},
    {true, 40, &tail_set, kept},
    {true, 17, &fault_code, layout},
  };
  for (const auto &k : cases) {
    Proc g;
    Guest c;
    if (k.thread) c.sys(NR_rt_tgsigqueueinfo, {100, 100, k.sig, kBuf}, 19);
    else c.sys(NR_rt_sigqueueinfo, {100, k.sig, kBuf}, 19);
    c.finish();
    g.start(c);
    g.put(kBuf, k.info, sizeof(SigInfo));
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_STOP);
    const std::string want = std::string("unimplemented ") + (k.thread ? "rt_tgsigqueueinfo " : "rt_sigqueueinfo ") + k.why;
    CHECK_EQ(std::string(armu_linux_message(g.p)), want.c_str());
  }
}

// A process keeps at most 1024 queued instances of real-time signals (a guest that sends without end must not make the layer allocate without end):
// the 1025th instance sent while one is pending is the last that fits, and the next fails with EAGAIN. Taking them gives the room back, and they come in
// the order they were sent.
TEST_CASE("test_the_queue_of_a_real_time_signal_has_a_bound_that_taking_signals_lifts") {
  Proc g;
  Guest c;
  const uint64_t rt = 1ull << 39;   // signal 40
  c.sys(NR_rt_sigprocmask, {0, kBuf, 0, 8}, 0);
  // The first instance is pending, the next 1024 are queued, the one after fails.
  for (int i = 0; i < 1025; i++) c.sys(NR_rt_sigqueueinfo, {100, 40, kBuf + 0x100}, 0);
  c.sys(NR_rt_sigqueueinfo, {100, 40, kBuf + 0x100}, 19)
      .sys(NR_rt_sigtimedwait, {kBuf, kBuf + 0x200, kBuf + 0x400, 8}, 20);   // the first, with a zero timeout
  for (int i = 0; i < 1024; i++) c.sys(NR_rt_sigtimedwait, {kBuf, kBuf + 0x200, kBuf + 0x400, 8}, 0);
  c.sys(NR_rt_sigtimedwait, {kBuf, kBuf + 0x200, kBuf + 0x400, 8}, 21)   // none is left
      .sys(NR_rt_sigqueueinfo, {100, 40, kBuf + 0x100}, 22)              // and there is room again
      .finish();
  g.start(c);
  SigInfo info;
  info.value = 7;
  const uint64_t zero[2] = {0, 0};
  g.put(kBuf, &rt, 8);
  g.put(kBuf + 0x100, &info, sizeof info);
  g.put(kBuf + 0x400, zero, 16);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -11);                 // EAGAIN
  CHECK_EQ(g.x(20), 40);
  CHECK_EQ(g.x(21), -11);
  CHECK_EQ(g.x(22), 0);
  CHECK_EQ(g.get64(kBuf + 0x200 + 24), 7);   // the value of the last one taken
}

// A guest may give any si_code to rt_sigqueueinfo, SI_TIMER (-2) among them, and that does not make its signal a timer's: it is charged and bounded like
// any other, and a standard signal is not queued twice.
TEST_CASE("test_a_forged_si_timer_code_gets_no_exemption_from_the_queue_bound") {
  Proc g;
  Guest c;
  c.sys(NR_rt_sigprocmask, {0, kBuf, 0, 8}, 0);
  for (int i = 0; i < 1025; i++) c.sys(NR_rt_sigqueueinfo, {100, 40, kBuf + 0x100}, 0);
  c.sys(NR_rt_sigqueueinfo, {100, 40, kBuf + 0x100}, 19);   // the real-time signal is bounded
  for (int i = 0; i < 3; i++) c.sys(NR_rt_sigqueueinfo, {100, 10, kBuf + 0x100}, 0);   // SIGUSR1, blocked
  c.sys(NR_rt_sigtimedwait, {kBuf + 0x300, kBuf + 0x200, kBuf + 0x400, 8}, 20)         // one instance of SIGUSR1
      .sys(NR_rt_sigtimedwait, {kBuf + 0x300, kBuf + 0x200, kBuf + 0x400, 8}, 21)      // and no second
      .finish();
  g.start(c);
  SigInfo info;
  info.code = -2;
  const uint64_t blocked = (1ull << 39) | (1ull << 9);
  const uint64_t usr1 = 1ull << 9;
  const uint64_t zero[2] = {0, 0};
  g.put(kBuf, &blocked, 8);
  g.put(kBuf + 0x300, &usr1, 8);
  g.put(kBuf + 0x100, &info, sizeof info);
  g.put(kBuf + 0x400, zero, 16);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -11);   // EAGAIN
  CHECK_EQ(g.x(20), 10);
  CHECK_EQ(g.x(21), -11);
}

// A signalfd reads as many records as fit and no more than are pending, whatever size the buffer has.
TEST_CASE("test_a_signalfd_read_is_bounded_by_the_signals_pending_not_by_the_buffer") {
  Proc g;
  Guest c;
  const uint64_t set = (1ull << 9) | (1ull << 11);   // SIGUSR1 and SIGUSR2
  c.sys(NR_rt_sigprocmask, {0, kBuf, 0, 8}, 0)
      .sys(NR_signalfd4, {~0ull, kBuf, 8, 04000}, 19)
      .sys(NR_kill, {100, 10}, 0)
      .sys(NR_kill, {100, 12}, 0)
      .sys(NR_read, {3, kBuf + 0x1000, 1ull << 40}, 20)
      .sys(NR_read, {3, kBuf + 0x1000, 1ull << 40}, 21)
      .finish();
  g.start(c);
  g.put(kBuf, &set, 8);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 3);
  CHECK_EQ(g.x(20), 256);
  CHECK_EQ(g.x(21), -11);
  CHECK_EQ(g.get32(kBuf + 0x1000), 10);
  CHECK_EQ(g.get32(kBuf + 0x1000 + 128), 12);
}

// Every sender meets the same queue. A second instance of a real-time signal waits behind the first, whoever sends it (kill as well as sigqueue), and
// the instances come in the order they were sent. A signal below SIGRTMIN that is already pending is not sent again: the siginfo that waits stays.
TEST_CASE("test_kill_queues_real_time_signals_and_a_pending_standard_signal_keeps_its_first_siginfo") {
  Proc g;
  Guest c;
  const uint64_t set = (1ull << 39) | (1ull << 9);   // signal 40 and SIGUSR1
  c.sys(NR_rt_sigprocmask, {0, kBuf, 0, 8}, 0)
      .sys(NR_kill, {100, 40}, 19)
      .sys(NR_kill, {100, 40}, 20)
      .sys(NR_rt_sigqueueinfo, {100, 40, kBuf + 0x100}, 21)   // the third instance, with the value 7
      .sys(NR_rt_sigqueueinfo, {100, 10, kBuf + 0x100}, 22)
      .sys(NR_kill, {100, 10}, 23)                            // SIGUSR1 waits already
      .sys(NR_rt_sigtimedwait, {kBuf, kBuf + 0x300, kBuf + 0x200, 8}, 24)
      .sys(NR_rt_sigtimedwait, {kBuf, kBuf + 0x400, kBuf + 0x200, 8}, 25)
      .sys(NR_rt_sigtimedwait, {kBuf, kBuf + 0x500, kBuf + 0x200, 8}, 26)
      .sys(NR_rt_sigtimedwait, {kBuf, kBuf + 0x600, kBuf + 0x200, 8}, 27)
      .sys(NR_rt_sigtimedwait, {kBuf, kBuf + 0x700, kBuf + 0x200, 8}, 28)
      .finish();
  g.start(c);
  SigInfo info;
  info.value = 7;
  info.error = 5;
  g.put(kBuf, &set, 8);
  g.put(kBuf + 0x100, &info, sizeof info);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(24), 10);
  CHECK_EQ((int32_t) g.get32(kBuf + 0x300 + 8), -1);        // SI_QUEUE: the siginfo of the first sender
  CHECK_EQ(g.get32(kBuf + 0x300 + 4), 5);
  CHECK_EQ(g.get64(kBuf + 0x300 + 24), 7);
  CHECK_EQ(g.x(25), 40);
  CHECK_EQ(g.get32(kBuf + 0x400 + 8), 0);                   // SI_USER
  CHECK_EQ(g.x(26), 40);
  CHECK_EQ(g.get32(kBuf + 0x500 + 8), 0);
  CHECK_EQ(g.x(27), 40);
  CHECK_EQ((int32_t) g.get32(kBuf + 0x600 + 8), -1);
  CHECK_EQ(g.get64(kBuf + 0x600 + 24), 7);
  CHECK_EQ(g.x(28), -11);
}

// An action that ignores a signal discards the instances that wait, blocked as they are: SIG_IGN, and SIG_DFL for a signal the default ignores.
TEST_CASE("test_an_action_that_ignores_a_signal_discards_the_pending_one") {
  Proc g;
  Guest c;
  const uint64_t set = (1ull << 9) | (1ull << 16) | (1ull << 39);   // SIGUSR1, SIGCHLD and signal 40
  c.sys(NR_rt_sigprocmask, {0, kBuf, 0, 8}, 0)
      .sys(NR_rt_sigaction, {17, kBuf + 0x100, 0, 8}, 0)            // SIGCHLD gets a handler, so that it can be set back to the default
      .sys(NR_kill, {100, 10}, 0)
      .sys(NR_kill, {100, 17}, 0)
      .sys(NR_kill, {100, 40}, 0)
      .sys(NR_kill, {100, 40}, 0)
      .sys(NR_rt_sigpending, {kBuf + 0x200, 8}, 19)
      .sys(NR_rt_sigaction, {10, kBuf + 0x140, 0, 8}, 20)           // SIG_IGN
      .sys(NR_rt_sigaction, {17, kBuf + 0x180, 0, 8}, 21)           // SIG_DFL
      .sys(NR_rt_sigaction, {40, kBuf + 0x140, 0, 8}, 22)
      .sys(NR_rt_sigpending, {kBuf + 0x208, 8}, 23)
      .sys(NR_rt_sigaction, {40, kBuf + 0x180, 0, 8}, 24)           // the default again: the second instance did not stay behind
      .sys(NR_rt_sigtimedwait, {kBuf, 0, kBuf + 0x300, 8}, 25)
      .finish();
  g.start(c);
  const uint64_t handler[4] = {0x400078, 0x04000000, 0x400078, 0}, ignore[4] = {1, 0, 0, 0};
  g.put(kBuf, &set, 8);
  g.put(kBuf + 0x100, handler, 32);
  g.put(kBuf + 0x140, ignore, 32);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.get64(kBuf + 0x200), set);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.x(22), 0);
  CHECK_EQ(g.get64(kBuf + 0x208), 0);
  CHECK_EQ(g.x(25), -11);
}

// The thread takes a signal sent to it before one sent to its process, as rt_sigtimedwait and a signalfd do. Every frame is made before a handler
// runs, so the handler of the signal taken last runs first.
TEST_CASE("test_a_thread_takes_its_own_signal_before_one_of_its_process") {
  Proc g;
  Guest c;
  c.sys(NR_rt_sigaction, {10, kBuf + 0x100, 0, 8}, 0)
      .sys(NR_rt_sigaction, {12, kBuf + 0x100, 0, 8}, 0)
      .sys(NR_rt_sigprocmask, {0, kBuf, 0, 8}, 0)
      .sys(NR_kill, {100, 10}, 0)              // SIGUSR1 to the process
      .sys(NR_tgkill, {100, 100, 12}, 0)       // SIGUSR2 to the thread
      .sys(NR_rt_sigprocmask, {2, kBuf + 8, 0, 8}, 0)
      .finish();
  // The handler adds the number of its signal to the list at kBuf + 0x400, whose first word counts the entries.
  const uint64_t handler = c.here();
  c.mov(9, kBuf + 0x400);
  c.raw({0xf940012au, 0x9100054au, 0xf900012au, 0xf82a7920u, 0xd65f03c0u});   // ldr x10, [x9]; add x10, x10, #1; str x10, [x9]; str x0, [x9, x10, lsl #3]; ret
  const uint64_t restorer = c.here();
  c.sys(NR_rt_sigreturn, {});
  g.start(c);
  const uint64_t both = (1ull << 9) | (1ull << 11), act[4] = {handler, 0x04000000, restorer, 0};
  g.put(kBuf, &both, 8);
  g.put(kBuf + 0x100, act, 32);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.get64(kBuf + 0x400), 2);
  CHECK_EQ(g.get64(kBuf + 0x408), 10);   // taken second, run first
  CHECK_EQ(g.get64(kBuf + 0x410), 12);
}

// execve from a thread that is not the leader leaves that thread alone, with the pid as its tid: the signals it was sent stay, the instances queued for it
// too, and those queued for the leader, which is gone, go with it. The thread and the leader are each sent two instances of a blocked real-time signal
// (values 1 and 2 for the thread, 3 and 4 for the leader), the thread executes a program that takes what is pending: it gets 1 and 2 and then nothing.
TEST_CASE("test_execve_from_a_second_thread_keeps_the_instances_queued_for_it_and_drops_those_of_the_leader") {
  Proc g;
  Guest taker;
  taker.mov(10, 1ull << 39);
  store(taker, 10, kBuf);
  taker.sys(NR_rt_sigtimedwait, {kBuf, kBuf + 0x200, kBuf + 0x500, 8}, 19)
      .sys(NR_rt_sigtimedwait, {kBuf, kBuf + 0x300, kBuf + 0x500, 8}, 20)
      .sys(NR_rt_sigtimedwait, {kBuf, kBuf + 0x400, kBuf + 0x500, 8}, 21)
      .finish();
  const std::vector<uint8_t> file = elf_of(taker.code);
  g.host.add("/prog", false, std::string(file.begin(), file.end()));
  g.host.files["/prog"].exec = true;
  Guest c;
  c.mov(10, 1ull << 39);
  store(c, 10, kBuf);
  c.sys(NR_rt_sigprocmask, {0, kBuf, 0, 8});
  thread(c, 0, kStacks)
      .sys(NR_rt_sigprocmask, {0, kBuf, 0, 8})      // the thread blocks the signal for itself: the mask stays through execve
      .sys(NR_rt_tgsigqueueinfo, {100, 101, 40, kBuf + 0x100})
      .sys(NR_rt_tgsigqueueinfo, {100, 101, 40, kBuf + 0x180})
      .sys(NR_rt_tgsigqueueinfo, {100, 100, 40, kBuf + 0x200})
      .sys(NR_rt_tgsigqueueinfo, {100, 100, 40, kBuf + 0x280})
      .sys(NR_execve, {kPath2, 0, 0})
      .parent()
      .sys(NR_futex, {kBuf + 0x800, kFutexWait, 0, 0})
      .spin();
  g.start(c);
  g.put_str(kPath2, "/prog");
  for (uint64_t i = 0; i < 4; i++) {
    SigInfo info;
    info.value = i + 1;
    g.put(kBuf + 0x100 + 0x80 * i, &info, sizeof info);
  }
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 40);
  CHECK_EQ(g.get64(kBuf + 0x200 + 24), 1);
  CHECK_EQ(g.x(20), 40);
  CHECK_EQ(g.get64(kBuf + 0x300 + 24), 2);
  CHECK_EQ(g.x(21), -11);   // nothing is left: the instances of the leader went with it
}

// rt_sigreturn refuses the frames a kernel refuses: one whose reserved area does not start with the fpsimd record, and one at an sp that is not a
// multiple of 16. The process ends as SIGSEGV ends it. A frame it takes gives PSTATE.DIT back with the flags.
TEST_CASE("test_sigreturn_refuses_a_frame_without_its_fpsimd_record_or_at_an_odd_sp_and_restores_dit") {
  const uint64_t frame = 0x900000, dit = 1ull << 24;
  const uint32_t fpsimd[4] = {0x46508001u, 528, 0, 0};
  for (int k = 0; k < 3; k++) {
    Proc g;
    static armu_host_process_exit event;
    g.table.process_exit = [](void *, const armu_host_process_exit *e) { event = *e; };
    Guest c;
    c.mov(0, frame + (k == 1 ? 8 : 0));
    c.raw({0x9100001fu});                     // mov sp, x0
    c.sys(NR_rt_sigreturn, {});
    const uint64_t resume = c.here();
    c.raw({0xd53b42b3u});                     // mrs x19, dit
    c.finish();
    g.start(c, kMemSize, kWide);
    uint64_t hw[2] = {0, 0};
    REQUIRE_EQ(armu_engine_hwcaps(g.p->eng, hw, 2), ARMU_OK);
    const uint64_t hwcap = hw[0], hwcap2 = hw[1];
    CHECK_EQ(hwcap & dit, dit);               // HWCAP_DIT is bit 24 too: the engine has the feature, so the last case tests something
    std::vector<uint8_t> f(4688);
    const uint64_t sp = kBuf + 0x1000;
    memcpy(&f[128 + 184 + 248], &sp, 8);      // sigcontext: sp, pc, pstate
    memcpy(&f[128 + 184 + 256], &resume, 8);
    memcpy(&f[128 + 184 + 264], &dit, 8);
    if (k != 0) memcpy(&f[128 + 464], fpsimd, 16);
    g.put(frame + (k == 1 ? 8 : 0), f.data(), f.size());
    g.run();
    if (k == 2) {
      CHECK_EQ(g.result, ARMU_LINUX_EXIT);
      CHECK_EQ(g.x(19), (int64_t) dit);
    } else {
      CHECK_EQ(g.result, ARMU_LINUX_SIGNAL);
      CHECK_EQ(g.out.signal, 11);
      CHECK_EQ(event.signal_code, 0x80);
      CHECK_EQ(std::string(armu_linux_message(g.p)), "the program was killed by signal 11");
    }
  }
}

}  // namespace

// A signal the kernel sends (the signal of an interval timer: SI_KERNEL) has no sender: si_pid and si_uid are 0, whoever the receiver is. The signal of
// a child that ended says the child's pid and its real user, not the user the parent runs as.
TEST_CASE("test_the_siginfo_of_a_signal_of_the_kernel_has_no_user_and_that_of_a_child_has_the_user_of_the_child") {
  {
    Proc g;
    g.uid = 1000;
    g.host.step_ns = 1000;
    Guest c;
    c.sys(NR_rt_sigprocmask, {0, kBuf + 0x100, 0, 8})              // block SIGALRM
        .sys(NR_setitimer, {0, kBuf, 0}, 19)
        .sys(NR_rt_sigtimedwait, {kBuf + 0x100, kBuf + 0x200, 0, 8}, 21)
        .finish();
    g.start(c);
    const uint64_t set[4] = {0, 0, 0, 5000}, mask = 1ull << 13;   // 5 ms
    g.put(kBuf, set, 32);
    g.put(kBuf + 0x100, &mask, 8);
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(21), 14);
    CHECK_EQ(g.get32(kBuf + 0x208), 0x80);   // SI_KERNEL
    CHECK_EQ(g.get32(kBuf + 0x210), 0);      // si_pid
    CHECK_EQ(g.get32(kBuf + 0x214), 0);      // si_uid
  }
  {
    Proc g;
    Guest c;
    c.mov(10, 1ull << 16);                    // SIGCHLD, blocked before the child can end: a default action would drop it
    store(c, 10, kBuf + 0x100);
    c.sys(NR_rt_sigprocmask, {0, kBuf + 0x100, 0, 8});
    c.fork(19).sys(NR_setuid, {1000}).finish().parent();
    c.sys(NR_wait4, {~0ull, 0, 0, 0})                                   // the child has ended, whoever runs first
        .sys(NR_rt_sigtimedwait, {kBuf + 0x100, kBuf + 0x200, kBuf + 0x500, 8}, 21)
        .finish();
    g.start(c);
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(21), 17);
    CHECK_EQ(g.get32(kBuf + 0x210), (uint32_t) g.x(19));   // si_pid: the child
    CHECK_EQ(g.get32(kBuf + 0x214), 1000);                 // si_uid: its real user, and not the user of the parent, which is root
  }
}

// The stop of a deadlock names the calls the threads wait in, whatever they are: a guest stuck in rt_sigsuspend, or in epoll_pwait on an eventfd nobody
// writes, is not pointed at a pipe or a child.
TEST_CASE("test_the_stop_of_a_deadlock_names_the_calls_the_threads_wait_in") {
  {
    Proc g;
    Guest c;
    c.sys(NR_rt_sigsuspend, {kBuf, 8}).finish();
    g.start(c);
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_STOP);
    CHECK_EQ(std::string(armu_linux_message(g.p)), "deadlock: every thread waits in a system call that nothing in the run can end: rt_sigsuspend");
  }
  {
    Proc g;
    Guest c;
    c.sys(NR_eventfd2, {0, 0})                              // 3
        .sys(NR_epoll_create1, {0})                         // 4
        .sys(NR_epoll_ctl, {4, 1, 3, kBuf + 0x100})
        .sys(NR_epoll_pwait, {4, kBuf + 0x200, 1, ~0ull, 0, 8})
        .finish();
    g.start(c);
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_STOP);
    CHECK_EQ(std::string(armu_linux_message(g.p)), "deadlock: every thread waits in a system call that nothing in the run can end: epoll_pwait");
  }
}

// rt_sigqueueinfo and rt_tgsigqueueinfo give a code that only the kernel may give (zero or above, SI_TKILL) to the calling thread alone: the id they compare
// is that of the thread, the pid argument of the first and the tid argument of the second. The ids of rt_tgsigqueueinfo are checked before that.
TEST_CASE("test_a_code_of_the_kernel_goes_to_the_calling_thread_alone") {
  Proc g;
  SigInfo user, queued;
  user.code = 0;   // SI_USER
  Guest c;
  thread(c, 21, kStacks);
  c.sys(NR_rt_sigqueueinfo, {100, 0, kBuf + 0x100}, 19);                  // the thread 101 is not the thread 100
  store(c, 19, kBuf + 0x400);
  c.sys(NR_rt_tgsigqueueinfo, {101, 100, 0, kBuf + 0x100}, 19);
  store(c, 19, kBuf + 0x408);
  c.sys(NR_rt_tgsigqueueinfo, {100, 101, 0, kBuf + 0x100}, 19);           // itself
  store(c, 19, kBuf + 0x410);
  c.sys(NR_futex, {kBuf + 0x800, kFutexWait, 0}).parent();
  c.sys(NR_rt_tgsigqueueinfo, {100, 101, 0, kBuf + 0x100}, 19)            // the sibling
      .sys(NR_rt_tgsigqueueinfo, {100, 100, 0, kBuf + 0x100}, 20)         // itself
      .sys(NR_rt_tgsigqueueinfo, {~0ull, 5, 0, kBuf + 0x100}, 22)         // the ids come first
      .sys(NR_rt_tgsigqueueinfo, {100, 0, 0, kBuf + 0x100}, 23)
      .sys(NR_rt_tgsigqueueinfo, {0, 100, 0, kBuf + 0x100}, 24)
      .sys(NR_rt_sigqueueinfo, {100, 0, kBuf + 0x100}, 25)                // itself
      .sys(NR_rt_sigqueueinfo, {101, 0, kBuf + 0x100}, 26)                // the other thread
      .sys(NR_rt_tgsigqueueinfo, {100, 101, 0, kBuf + 0x200}, 27);        // SI_QUEUE goes to any thread
  for (int i = 0; i < 6; i++) c.sys(NR_sched_yield, {});
  c.finish();
  g.start(c);
  g.put(kBuf + 0x100, &user, sizeof user);
  g.put(kBuf + 0x200, &queued, sizeof queued);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEperm);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(22), -kEinval);
  CHECK_EQ(g.x(23), -kEinval);
  CHECK_EQ(g.x(24), -kEinval);
  CHECK_EQ(g.x(25), 0);
  CHECK_EQ(g.x(26), -kEperm);
  CHECK_EQ(g.x(27), 0);
  CHECK_EQ((int64_t) g.get64(kBuf + 0x400), -kEperm);
  CHECK_EQ((int64_t) g.get64(kBuf + 0x408), -kEperm);
  CHECK_EQ((int64_t) g.get64(kBuf + 0x410), 0);
}
