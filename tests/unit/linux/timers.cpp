// Tests of the calls of the group timers (timerfd and POSIX timers; crates/linux/src/calls/async_events.rs and timers_state.rs). The tests use the
// host table, assembler and process fixture of linux_fixture.h. What the kernel answers is in tests/e2e/linux/timers.c; these tests hold what it
// cannot show: the waits against the host's clock, which stands still here, and the stops by name.
#include "../linux_fixture.h"

// A blocking read of a timerfd asks the host to sleep until the timer expires, and then returns the expiry.
TEST_CASE("test_timerfd_read_waits_for_the_host_until_the_time_set") {
  Proc g;
  Guest c;
  c.sys(NR_timerfd_create, {1, 0}, 19)              // the first descriptor is 3
      .sys(NR_timerfd_settime, {3, 0, kBuf, 0}, 20) // 1.5 s from now
      .sys(NR_read, {3, kBuf + 64, 8}, 21)
      .finish();
  g.start(c);
  const uint64_t spec[4] = {0, 0, 1, 500000000};
  g.put(kBuf, spec, 32);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 3);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), 8);
  CHECK_EQ(g.get64(kBuf + 64), 1);
  CHECK_EQ(g.host.slept_ns, 1500000000ll);
}

// A periodic timer that nobody reads while the thread sleeps counts the periods: the host is woken at each, and the read sees all of them.
TEST_CASE("test_a_periodic_timerfd_counts_the_periods_that_passed_during_a_sleep") {
  Proc g;
  Guest c;
  c.sys(NR_timerfd_create, {1, 0}, 19)
      .sys(NR_timerfd_settime, {3, 0, kBuf, 0}, 20)   // every second, the first after one second
      .sys(NR_nanosleep, {kBuf + 32, 0}, 21)          // 3.5 s: the expiries are at 1 s, 2 s and 3 s
      .sys(NR_read, {3, kBuf + 64, 8}, 22)
      .sys(NR_timerfd_gettime, {3, kBuf + 96}, 23)
      .finish();
  g.start(c);
  const uint64_t spec[4] = {1, 0, 1, 0}, nap[2] = {3, 500000000};
  g.put(kBuf, spec, 32);
  g.put(kBuf + 32, nap, 16);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.x(22), 8);
  CHECK_EQ(g.get64(kBuf + 64), 3);
  CHECK_EQ(g.x(23), 0);
  CHECK_EQ(g.get64(kBuf + 96), 1);   // the interval is still one second
}

// A signal of a timer that is blocked and expires again before it is taken is one signal that counts the missed expiries (si_overrun), and
// timer_getoverrun reports them once it is taken.
TEST_CASE("test_a_timer_signal_that_waits_reports_the_expiries_it_missed") {
  Proc g;
  Guest c;
  c.sys(NR_rt_sigprocmask, {0, kBuf, 0, 8})                  // block SIGUSR1
      .sys(NR_timer_create, {1, kBuf + 0x100, kBuf + 0x200}, 19)
      .sys(NR_timer_settime, {0, 0, kBuf + 0x300, 0}, 20)    // after 1 s, then every second
      .sys(NR_nanosleep, {kBuf + 0x340, 0}, 21)              // 3.5 s: three expiries
      .sys(NR_rt_sigtimedwait, {kBuf, kBuf + 0x400, 0, 8}, 22)
      .sys(NR_timer_getoverrun, {0}, 23)
      .sys(NR_timer_delete, {0}, 24)
      .sys(NR_timer_delete, {0}, 25)
      .finish();
  g.start(c);
  const uint64_t mask = 1ull << 9, event[3] = {0xabcd, 10, 0}, spec[4] = {1, 0, 1, 0}, nap[2] = {3, 500000000};
  g.put(kBuf, &mask, 8);
  g.put(kBuf + 0x100, event, 24);
  g.put(kBuf + 0x300, spec, 32);
  g.put(kBuf + 0x340, nap, 16);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.get32(kBuf + 0x200), 0);           // the first id is 0
  CHECK_EQ(g.x(22), 10);
  CHECK_EQ(g.get32(kBuf + 0x408), (uint32_t) -2);   // si_code: SI_TIMER
  CHECK_EQ(g.get32(kBuf + 0x410), 0);           // si_timerid
  CHECK_EQ(g.get32(kBuf + 0x414), 2);           // si_overrun
  CHECK_EQ(g.get64(kBuf + 0x418), 0xabcd);      // si_value
  CHECK_EQ(g.x(23), 2);
  CHECK_EQ(g.x(24), 0);
  CHECK_EQ(g.x(25), -kEinval);
}

// A thread that waits for a signal of a timer sleeps on the host until the timer expires.
TEST_CASE("test_rt_sigtimedwait_waits_for_the_host_until_a_timer_signal") {
  Proc g;
  Guest c;
  c.sys(NR_rt_sigprocmask, {0, kBuf, 0, 8})
      .sys(NR_timer_create, {1, kBuf + 0x100, kBuf + 0x200}, 19)
      .sys(NR_timer_settime, {0, 0, kBuf + 0x300, 0}, 20)
      .sys(NR_rt_sigtimedwait, {kBuf, kBuf + 0x400, 0, 8}, 22)
      .finish();
  g.start(c);
  const uint64_t mask = 1ull << 9, event[3] = {0, 10, 0}, spec[4] = {0, 0, 2, 0};
  g.put(kBuf, &mask, 8);
  g.put(kBuf + 0x100, event, 24);
  g.put(kBuf + 0x300, spec, 32);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(22), 10);
  CHECK_EQ(g.host.slept_ns, 2000000000ll);
  CHECK_EQ(g.get32(kBuf + 0x414), 0);   // nothing was missed
}

// A clock the layer cannot give stops the run and names the call: an alarm clock needs a privilege, and a clock of CPU time needs the accounting of the
// time a thread ran against a deadline.
TEST_CASE("test_timerfd_create_with_an_alarm_clock_stops_by_name") {
  Proc g;
  Guest c;
  c.sys(NR_timerfd_create, {8, 0}, 19).finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented timerfd_create clock 8 (CLOCK_REALTIME_ALARM)");
}
TEST_CASE("test_timer_create_with_a_clock_of_cpu_time_stops_by_name") {
  Proc g;
  Guest c;
  c.sys(NR_timer_create, {2, 0, kBuf}, 19).finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented timer_create with a clock of CPU time");
}
TEST_CASE("test_timer_create_with_an_alarm_clock_stops_by_name") {
  Proc g;
  Guest c;
  c.sys(NR_timer_create, {9, 0, kBuf}, 19).finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented timer_create clock 9 (CLOCK_BOOTTIME_ALARM)");
}

// The number of timers of a process is bounded: next() looks at each of them at every turn. The one after the last the layer keeps stops the run.
TEST_CASE("test_timer_create_past_the_number_a_process_may_have_stops_by_name") {
  Proc g;
  Guest c;
  for (int i = 0; i < 4096; i++) c.sys(NR_timer_create, {1, 0, kBuf});
  c.sys(NR_timer_create, {1, 0, kBuf}, 19).sys(NR_timer_delete, {7}).sys(NR_timer_create, {1, 0, kBuf}, 20).finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented timer_create more timers than the layer keeps for one process");
}

// A time that does not fit in the clock is kept as far as it goes: it is neither a trap nor a wrap to a time in the past.
TEST_CASE("test_a_time_beyond_the_clock_is_armed_and_never_expires_at_once") {
  Proc g;
  Guest c;
  c.sys(NR_timerfd_create, {1, 2048}, 19)   // TFD_NONBLOCK
      .sys(NR_timerfd_settime, {3, 0, kBuf, 0}, 20)
      .sys(NR_read, {3, kBuf + 64, 8}, 21)
      .sys(NR_timerfd_settime, {3, 1, kBuf, 0}, 22)   // absolute
      .sys(NR_read, {3, kBuf + 64, 8}, 23)
      .sys(NR_timerfd_gettime, {3, kBuf + 96}, 24)
      .finish();
  g.start(c);
  const uint64_t spec[4] = {0, 0, 0x7fffffffffffffffull, 999999999};
  g.put(kBuf, spec, 32);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), -11);   // EAGAIN
  CHECK_EQ(g.x(22), 0);
  CHECK_EQ(g.x(23), -11);
  CHECK_EQ(g.x(24), 0);
  CHECK_EQ(g.get64(kBuf + 96 + 16) > 1000000, true);
}

// A timer that is set again or deleted takes back its own signal and no other. A SIGALRM that kill sent after the timer's was taken stays pending,
// and a queued instance of the timer's number that waited behind the timer's becomes the pending one.
TEST_CASE("test_a_timer_that_is_set_again_or_deleted_takes_back_only_its_own_signal") {
  Proc g;
  Guest c;
  const uint64_t set = (1ull << 13) | (1ull << 39);              // SIGALRM and signal 40
  c.sys(NR_rt_sigprocmask, {0, kBuf, 0, 8})
      .sys(NR_timer_create, {1, 0, kBuf + 0x200}, 19)            // timer 0: SIGALRM
      .sys(NR_timer_settime, {0, 0, kBuf + 0x300, 0}, 20)        // once, after 1 s
      .sys(NR_nanosleep, {kBuf + 0x340, 0}, 0)                   // 2 s
      .sys(NR_rt_sigtimedwait, {kBuf, kBuf + 0x400, kBuf + 0x380, 8}, 21)   // the timer's signal is taken
      .sys(NR_kill, {100, 14}, 0)                                // and another SIGALRM arrives
      .sys(NR_timer_settime, {0, 0, kBuf + 0x3c0, 0}, 22)        // disarmed
      .sys(NR_rt_sigpending, {kBuf + 0x500, 8}, 0)
      .sys(NR_timer_delete, {0}, 23)
      .sys(NR_rt_sigpending, {kBuf + 0x508, 8}, 0)
      .sys(NR_timer_create, {1, kBuf + 0x100, kBuf + 0x200}, 24) // timer 1: signal 40
      .sys(NR_timer_settime, {1, 0, kBuf + 0x300, 0}, 25)
      .sys(NR_nanosleep, {kBuf + 0x340, 0}, 0)                   // its signal waits
      .sys(NR_rt_sigqueueinfo, {100, 40, kBuf + 0x600}, 26)      // an instance behind it
      .sys(NR_timer_delete, {1}, 27)
      .sys(NR_rt_sigtimedwait, {kBuf + 0x8, kBuf + 0x700, kBuf + 0x380, 8}, 28)
      .sys(NR_rt_sigtimedwait, {kBuf + 0x8, kBuf + 0x780, kBuf + 0x380, 8}, 9)
      .finish();
  g.start(c);
  const uint64_t rt = 1ull << 39, once[4] = {0, 0, 1, 0}, nap[2] = {2, 0};
  const struct { uint64_t value; int32_t signo, notify; uint8_t rest[48]; } event = {9, 40, 0, {}};
  struct { int32_t signo = 0, error = 0, code = -1, pad = 0, pid = 0, uid = 0; uint64_t value = 5; uint8_t rest[96] = {}; } info;
  g.put(kBuf, &set, 8);
  g.put(kBuf + 8, &rt, 8);
  g.put(kBuf + 0x100, &event, sizeof event);
  g.put(kBuf + 0x300, once, 32);
  g.put(kBuf + 0x340, nap, 16);
  g.put(kBuf + 0x600, &info, sizeof info);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(21), 14);
  CHECK_EQ((int32_t) g.get32(kBuf + 0x400 + 8), -2);     // SI_TIMER
  CHECK_EQ(g.x(22), 0);
  CHECK_EQ(g.get64(kBuf + 0x500), 1ull << 13);           // the SIGALRM of kill is not the timer's
  CHECK_EQ(g.x(23), 0);
  CHECK_EQ(g.get64(kBuf + 0x508), 1ull << 13);
  CHECK_EQ(g.x(26), 0);
  CHECK_EQ(g.x(27), 0);
  CHECK_EQ(g.x(28), 40);
  CHECK_EQ((int32_t) g.get32(kBuf + 0x700 + 8), -1);     // SI_QUEUE: the instance that waited behind the timer's
  CHECK_EQ(g.get64(kBuf + 0x700 + 24), 5);
  CHECK_EQ(g.x(9), -11);
}

// execve ends the POSIX timers of the process, and the signal of a timer that waits goes with its timer, as timer_delete takes it back: what the
// new program finds is the instance another sender left (tests/e2e/linux/timers.c, after execve).
TEST_CASE("test_execve_takes_back_the_waiting_signals_of_the_timers_it_ends") {
  Proc g;
  Guest next;
  next.mov(0, kBuf);
  next.mov(1, 1ull << 39);
  next.raw({0xf9000001u})                                          // str x1, [x0]: the set of signal 40
      .sys(NR_rt_sigtimedwait, {kBuf, kBuf + 0x100, kBuf + 0x200, 8}, 19)
      .sys(NR_rt_sigtimedwait, {kBuf, kBuf + 0x180, kBuf + 0x200, 8}, 20)
      .finish();
  const std::vector<uint8_t> file = elf_of(next.code);
  g.host.add("/prog", false, std::string(file.begin(), file.end()));
  g.host.files["/prog"].exec = true;
  Guest c;
  c.sys(NR_rt_sigprocmask, {0, kBuf, 0, 8})                        // signal 40 blocked, which execve keeps
      .sys(NR_timer_create, {1, kBuf + 0x100, kBuf + 0x200}, 0)
      .sys(NR_timer_settime, {0, 0, kBuf + 0x300, 0}, 0)           // once, after 1 s
      .sys(NR_nanosleep, {kBuf + 0x340, 0}, 0)                     // its signal waits
      .sys(NR_rt_sigqueueinfo, {100, 40, kBuf + 0x600}, 0)         // an instance behind it
      .sys(NR_execve, {kPath, kIov, 0}, 0)
      .finish();
  g.start(c);
  const uint64_t rt = 1ull << 39, once[4] = {0, 0, 1, 0}, nap[2] = {2, 0}, argv[2] = {kPath, 0};
  const struct { uint64_t value; int32_t signo, notify; uint8_t rest[48]; } event = {9, 40, 0, {}};
  struct { int32_t signo = 0, error = 0, code = -1, pad = 0, pid = 0, uid = 0; uint64_t value = 5; uint8_t rest[96] = {}; } info;
  g.put(kBuf, &rt, 8);
  g.put(kBuf + 0x100, &event, sizeof event);
  g.put(kBuf + 0x300, once, 32);
  g.put(kBuf + 0x340, nap, 16);
  g.put(kBuf + 0x600, &info, sizeof info);
  g.put_str(kPath, "/prog");
  g.put(kIov, argv, 16);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 40);
  CHECK_EQ((int32_t) g.get32(kBuf + 0x100 + 8), -1);     // SI_QUEUE: the timer's own instance is gone
  CHECK_EQ(g.get64(kBuf + 0x100 + 24), 5);
  CHECK_EQ(g.x(20), -11);                                // and nothing else waits
}
