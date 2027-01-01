// Tests of the calls of the group async_events (timers and the sources of events; crates/linux/src/calls/async_events.rs and timers_state.rs). The
// tests use the host table, assembler and process fixture of linux_fixture.h.
#include "../linux_fixture.h"
#include "files.h"

namespace {

constexpr int64_t kItimerVirtual = 1, kItimerProf = 2;
constexpr uint64_t kSigvtalrm = 26, kSigprof = 27;
}  // namespace

TEST_CASE("cpu_clocks_count_executed_instructions_across_budget_boundaries") {
  for (uint64_t budget : {0ull, 1ull, 4097ull}) {
    Proc g;
    g.host.step_ns = 1000000;
    Guest c;
    c.compute(4096);
    c.sys(NR_clock_gettime, {2, kBuf});
    const uint64_t process = c.code.size() + 4096 * 2 - 2;   // the two loop instructions execute 4096 times
    c.sys(NR_clock_gettime, {3, kBuf + 16});
    const uint64_t thread = c.code.size() + 4096 * 2 - 2;
    c.finish();
    g.start(c);
    uint64_t charged = 0;
    do {
      g.step(budget);
      charged += armu_linux_charged(g.p);
    } while (g.result == ARMU_LINUX_YIELD);
    REQUIRE_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.get64(kBuf), 0);
    CHECK_EQ(g.get64(kBuf + 8), process);
    CHECK_EQ(g.get64(kBuf + 16), 0);
    CHECK_EQ(g.get64(kBuf + 24), thread);
    CHECK_EQ(charged, c.code.size() + 4096 * 2 - 2 + 3 * ARMU_LINUX_CALL_COST);
  }
}

// A guest that computes is signalled when the time it asked for has passed, by the signal of the timer, and dies of it when it takes no handler.
TEST_CASE("test_a_spin_is_killed_by_the_signal_of_each_timer_that_counts_the_time_it_runs") {
  for (int64_t which : {kItimerVirtual, kItimerProf}) {
    Proc g;
    Guest c;
    c.sys(NR_setitimer, {(uint64_t) which, kBuf, 0}, 19).spin();
    g.start(c);
    const uint64_t set[4] = {0, 0, 0, 50000};   // 50 ms
    g.put(kBuf, set, 32);
    g.run();
    CHECK_EQ(g.x(19), 0);
    CHECK_EQ(g.result, ARMU_LINUX_SIGNAL);
    CHECK_EQ(g.out.signal, which == kItimerProf ? 27 : 26);
    CHECK_EQ(std::string(armu_linux_message(g.p)), which == kItimerProf ? "the program was killed by signal 27" : "the program was killed by signal 26");
  }
}

// A guest that sleeps does not use the time: the timer does not expire, however long the sleep.
TEST_CASE("test_a_sleep_does_not_use_the_time_of_a_timer_that_counts_the_time_a_process_runs") {
  Proc g;
  g.host.step_ns = 1000;
  Guest c;
  c.sys(NR_setitimer, {kItimerVirtual, kBuf, 0})
      .sys(NR_setitimer, {kItimerProf, kBuf, 0})
      .sys(NR_nanosleep, {kBuf + 32, 0}, 19)    // 10 s
      .sys(NR_getitimer, {kItimerProf, kBuf + 64}, 20)
      .finish();
  g.start(c);
  const uint64_t set[4] = {0, 0, 1, 0}, nap[2] = {10, 0};   // 1 s
  g.put(kBuf, set, 32);
  g.put(kBuf + 32, nap, 16);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_LE(9999000000ll, g.host.slept_ns);   // the clock moved a little while the guest ran
  CHECK_LE(g.host.slept_ns, 10000000000ll);
  CHECK_EQ(g.get64(kBuf + 80), 0);          // still 0 s and some microseconds are left: 1 s less what ran
  CHECK_LE(900000, g.get64(kBuf + 88));
}

// A timer that is blocked while it expires leaves the signal pending, with the siginfo of the kernel: SI_KERNEL, from no process.
TEST_CASE("test_the_signal_of_a_cpu_timer_has_the_siginfo_of_the_kernel") {
  Proc g;
  Guest c;
  c.sys(NR_rt_sigprocmask, {0, kBuf + 0x100, 0, 8})              // block SIGVTALRM and SIGPROF
      .sys(NR_setitimer, {kItimerProf, kBuf, 0}, 19);
  c.compute(5000000);
  c.sys(NR_getitimer, {kItimerProf, kBuf + 0x80}, 20)
      .sys(NR_rt_sigtimedwait, {kBuf + 0x100, kBuf + 0x200, 0, 8}, 21)
      .finish();
  g.start(c);
  const uint64_t set[4] = {0, 0, 0, 5000}, mask = 3ull << 25;   // 5 ms
  g.put(kBuf, set, 32);
  g.put(kBuf + 0x100, &mask, 8);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(21), kSigprof);
  CHECK_EQ(g.get32(kBuf + 0x200), kSigprof);        // si_signo
  CHECK_EQ(g.get32(kBuf + 0x208), 0x80);            // si_code: SI_KERNEL
  CHECK_EQ(g.get32(kBuf + 0x210), 0);               // si_pid
  CHECK_EQ(g.get64(kBuf + 0x88), 0);                // a timer without an interval is not armed any more
  CHECK_EQ(g.get64(kBuf + 0x98), 0);
}

// getitimer reports the time left, which falls as the guest runs, and the interval, which starts the timer again; setitimer reports the old setting.
TEST_CASE("test_getitimer_reports_the_time_left_and_the_interval_of_each_cpu_timer") {
  Proc g;
  Guest c;
  c.sys(NR_getitimer, {kItimerProf, kBuf + 0x100}, 18)
      .sys(NR_setitimer, {kItimerProf, kBuf, kBuf + 0x120}, 19)    // 2 s, then every 1.5 s
      .sys(NR_getitimer, {kItimerProf, kBuf + 0x140}, 20);
  c.compute(3000000);
  c.sys(NR_getitimer, {kItimerProf, kBuf + 0x160}, 21)
      .sys(NR_getitimer, {kItimerVirtual, kBuf + 0x180}, 22)       // the other timer is its own
      .sys(NR_setitimer, {kItimerProf, kBuf + 0x1c0, kBuf + 0x1a0}, 23)
      .sys(NR_getitimer, {kItimerProf, kBuf + 0x1e0}, 24)
      .finish();
  g.start(c);
  const uint64_t set[4] = {1, 500000, 2, 0}, off[4] = {0, 0, 0, 0};
  g.put(kBuf, set, 32);
  g.put(kBuf + 0x1c0, off, 32);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  for (int r : {18, 19, 20, 21, 22, 23, 24}) CHECK_EQ(g.x(r), 0);
  const auto word = [&](uint64_t at, int i) { return g.get64(kBuf + at + 8 * i); };
  const auto sum = [&](uint64_t at) { return word(at, 0) + word(at, 1) + word(at, 2) + word(at, 3); };
  const auto left = [&](uint64_t at) { return word(at, 2) * 1000000 + word(at, 3); };
  CHECK_EQ(sum(0x100), 0);                              // not armed
  CHECK_EQ(sum(0x120), 0);                              // the old setting of a timer that was not armed
  CHECK_EQ(sum(0x180), 0);                              // the other timer was not touched
  CHECK_EQ(word(0x140, 0) * 1000000 + word(0x140, 1), 1500000);
  CHECK_LE(left(0x140), 2000000);
  CHECK_LE(1900000, left(0x140));
  CHECK_LE(left(0x160) + 1000, left(0x140));            // the loop ran for at least one million instructions
  CHECK_EQ(word(0x160, 0) * 1000000 + word(0x160, 1), 1500000);
  CHECK_EQ(word(0x1a0, 0) * 1000000 + word(0x1a0, 1), 1500000);   // the old setting
  CHECK_LE(1, left(0x1a0));
  CHECK_EQ(sum(0x1e0), 0);                              // cancelled
}

// An interval starts the timer again each time it expires.
TEST_CASE("test_a_cpu_timer_with_an_interval_signals_again") {
  Proc g;
  Guest c;
  c.sys(NR_rt_sigprocmask, {0, kBuf + 0x100, 0, 8})
      .sys(NR_setitimer, {kItimerVirtual, kBuf, 0});          // 5 ms, every 5 ms
  c.compute(5000000);
  c.sys(NR_rt_sigtimedwait, {kBuf + 0x100, kBuf + 0x200, 0, 8}, 19);
  c.compute(5000000);
  c.sys(NR_rt_sigtimedwait, {kBuf + 0x100, kBuf + 0x200, 0, 8}, 20)   // a second expiry, after the first signal was taken
      .finish();
  g.start(c);
  const uint64_t set[4] = {0, 5000, 0, 5000}, mask = 1ull << 25;
  g.put(kBuf, set, 32);
  g.put(kBuf + 0x100, &mask, 8);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), kSigvtalrm);
  CHECK_EQ(g.x(20), kSigvtalrm);
}

// A value that is not a time is EINVAL for each timer, as it is for the real one; a bad address is EFAULT.
TEST_CASE("test_setitimer_checks_the_value_of_each_timer_that_counts_the_time_a_process_runs") {
  Proc g;
  Guest c;
  c.sys(NR_setitimer, {kItimerVirtual, kBuf, 0}, 19)            // a microsecond count of a million
      .sys(NR_setitimer, {kItimerProf, kBuf + 32, 0}, 20)        // a negative second count
      .sys(NR_setitimer, {kItimerProf, 8, 0}, 21)
      .sys(NR_setitimer, {kItimerProf, kBuf + 64, 8}, 22)
      .sys(NR_getitimer, {3, kBuf}, 23)
      .sys(NR_getitimer, {kItimerVirtual, 8}, 24)
      .finish();
  g.start(c);
  const uint64_t bad_us[4] = {0, 0, 0, 1000000}, bad_s[4] = {0, 0, ~0ull, 0}, none[4] = {0, 0, 0, 0};
  g.put(kBuf, bad_us, 32);
  g.put(kBuf + 32, bad_s, 32);
  g.put(kBuf + 64, none, 32);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEinval);
  CHECK_EQ(g.x(20), -kEinval);
  CHECK_EQ(g.x(21), -kEfault);
  CHECK_EQ(g.x(22), -kEfault);
  CHECK_EQ(g.x(23), -kEinval);
  CHECK_EQ(g.x(24), -kEfault);
}

// ---- epoll

namespace {

// struct epoll_event on AArch64: the events, then the data at 8.
struct EpollEvent {
  uint32_t events, pad = 0;
  uint64_t data;
};
constexpr uint64_t kEpollAdd = 1, kEpollMod = 3;
constexpr uint32_t kEpollIn = 1, kEpollOut = 4, kEpollExclusive = 1u << 28, kEpollOneshot = 1u << 30, kEpollEt = 1u << 31;

}  // namespace

// What an epoll set watches is charged to the budget of host memory, as a pipe or a lock is: a watch is kept while its file lives, whatever the descriptor it
// was added under (closing the descriptor does not end it), so a guest that watches files under many numbers would make the layer allocate without bound.
// EPOLL_CTL_ADD fails with ENOSPC, the answer of a kernel at its limit of watches (max_user_watches), when the budget has no room, and closing the set gives the
// room back. The guest below makes eventfds, and adds each of them under 700 descriptor numbers.
TEST_CASE("test_epoll_watches_are_charged_to_the_memory_budget_and_a_loop_of_them_ends_in_enospc") {
  Proc g;
  Guest c;
  c.sys(NR_epoll_create1, {0});   // descriptor 3
  c.mov(19, 0);
  const size_t outer = c.code.size();
  c.sys(NR_eventfd2, {0, 0}, 23);
  const size_t no_eventfd = c.code.size();
  c.raw({0xb7f80000u | 23});      // tbnz x23, #63, done
  c.mov(24, 100);
  const size_t inner = c.code.size();
  c.raw({0xaa1703e0u, 0xaa1803e1u, 0xd2800002u});   // mov x0, x23; mov x1, x24; mov x2, #0
  c.mov(8, NR_dup3);
  c.raw({0xd4000001u});                             // svc #0: the file again as descriptor x24
  c.raw({0xd2800060u, 0xd2800021u, 0xaa1803e2u});   // mov x0, #3; mov x1, #1 (EPOLL_CTL_ADD); mov x2, x24
  c.mov(3, kBss);
  c.mov(8, NR_epoll_ctl);
  c.raw({0xd4000001u, 0xaa0003f6u});                // svc #0; mov x22, x0
  const size_t refused = c.code.size();
  c.raw({0xb5000000u | 22});                        // cbnz x22, done
  c.raw({0x91000400u | 24 << 5 | 24, 0xf1000000u | 800 << 10 | 24 << 5 | 31});   // add x24, x24, #1; cmp x24, #800
  c.raw({0x54000000u | (((uint32_t) (inner - c.code.size()) & 0x7ffffu) << 5) | 0xb});   // b.lt inner: x24 counts from 100 to 799
  c.raw({0x91000400u | 19 << 5 | 19});             // add x19, x19, #1
  c.raw({0x14000000u | ((uint32_t) (outer - c.code.size()) & 0x3ffffffu)});   // b outer
  const size_t done = c.code.size();
  c.code[no_eventfd] |= ((uint32_t) (done - no_eventfd) & 0x3fffu) << 5;
  c.code[refused] |= ((uint32_t) (done - refused) & 0x7ffffu) << 5;
  c.sys(NR_close, {3})            // the set and its watches go
      .sys(NR_epoll_create1, {0}, 20)
      .sys(NR_epoll_ctl, {3, 1, 100, kBss}, 21)
      .finish();
  g.start(c, kSmallMemory, 0x1000, 0);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(22), -28);   // ENOSPC
  CHECK_LE(g.x(19), 100);
  CHECK_EQ(g.x(20), 3);
  CHECK_EQ(g.x(21), 0);
}

// Epoll sets that watch each other in layers, every set of a layer watching every set of the next: the number of ways from the top to the bottom
// is the width to the power of the depth, and the number of watches is the width squared times the depth. A call that asks what the top is ready for
// looks at each set once, so it asks the host about standard input once for each set of the bottom layer, not once for each way down.
TEST_CASE("test_the_readiness_of_nested_epoll_sets_is_asked_once_for_each_set_and_not_once_for_each_way_through_them") {
  constexpr uint64_t kWidth = 6, kLayers = 5;   // five sets one inside the other is the deepest nesting epoll_ctl takes
  Proc g;
  Guest c;
  for (uint64_t i = 0; i < kWidth * kLayers; i++) c.sys(NR_epoll_create1, {0});   // descriptors 3 to 32: layer k is 3 + k * kWidth and the kWidth - 1 after it
  for (uint64_t k = 0; k + 1 < kLayers; k++)
    for (uint64_t i = 0; i < kWidth; i++)
      for (uint64_t j = 0; j < kWidth; j++) c.sys(NR_epoll_ctl, {3 + k * kWidth + i, kEpollAdd, 3 + (k + 1) * kWidth + j, kIov}, 19);
  for (uint64_t i = 0; i < kWidth; i++) c.sys(NR_epoll_ctl, {3 + (kLayers - 1) * kWidth + i, kEpollAdd, 0, kIov}, 20);   // the bottom sets watch standard input
  c.sys(NR_epoll_pwait, {3, kIov + 0x100, 4, 0, 0, 8}, 21)
      .sys(NR_ppoll, {kBuf, kWidth, kBuf + 0x100, 0}, 22)   // every set of the top layer, with a timeout of zero
      .finish();
  g.start(c);
  const EpollEvent in = {kEpollIn, 0, 7};
  g.put(kIov, &in, sizeof in);
  uint32_t fds[2 * kWidth];
  for (uint64_t i = 0; i < kWidth; i++) fds[2 * i] = (uint32_t) (3 + i), fds[2 * i + 1] = 1;   // POLLIN
  g.put(kBuf, fds, sizeof fds);
  g.host.in_open = true;   // standard input is open and empty: nothing is ready, so no look ends early
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.x(22), 0);
  CHECK_LE(g.host.polls, 2 * kWidth);   // one look at each bottom set for each of the two calls; the ways down are kWidth to the fourth, 1296
}

// When more watches are ready than the buffer holds, the calls go round them: a watch that was reported goes behind the ones that were not.
TEST_CASE("test_epoll_pwait_with_a_small_buffer_goes_round_the_ready_watches") {
  Proc g;
  Guest c;
  c.sys(NR_pipe2, {kBuf, 0})                                 // 3 and 4
      .sys(NR_pipe2, {kBuf + 8, 0})                          // 5 and 6
      .sys(NR_write, {4, kPath, 1})
      .sys(NR_write, {6, kPath, 1})
      .sys(NR_epoll_create1, {0})                            // 7
      .sys(NR_epoll_ctl, {7, kEpollAdd, 3, kIov}, 19)
      .sys(NR_epoll_ctl, {7, kEpollAdd, 5, kIov + 16}, 20)
      .sys(NR_epoll_pwait, {7, kIov + 0x100, 1, 0, 0, 8}, 21)
      .sys(NR_epoll_pwait, {7, kIov + 0x110, 1, 0, 0, 8}, 22)
      .sys(NR_epoll_pwait, {7, kIov + 0x120, 1, 0, 0, 8}, 23)
      .sys(NR_epoll_pwait, {7, kIov + 0x130, 2, 0, 0, 8}, 24)
      .finish();
  g.start(c);
  const EpollEvent watches[2] = {{kEpollIn, 0, 1}, {kEpollIn, 0, 2}};
  g.put(kIov, watches, sizeof watches);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(21), 1);
  CHECK_EQ(g.x(22), 1);
  CHECK_EQ(g.x(23), 1);
  CHECK_EQ(g.get64(kIov + 0x108), 1);
  CHECK_EQ(g.get64(kIov + 0x118), 2);   // not the first again
  CHECK_EQ(g.get64(kIov + 0x128), 1);
  CHECK_EQ(g.x(24), 2);                 // both fit: the one that waited longer comes first
  CHECK_EQ(g.get64(kIov + 0x138), 2);
  CHECK_EQ(g.get64(kIov + 0x148), 1);
}

// An edge-triggered watch reports its file once for each wake-up: when it is added or modified and the file is ready, and after each write, also one
// that leaves the file as readable as it was. Between two wake-ups it reports nothing, however ready the file is.
TEST_CASE("test_an_edge_triggered_watch_reports_once_for_each_wake_up_and_epollexclusive_is_checked") {
  Proc g;
  Guest c;
  c.sys(NR_eventfd2, {0, 04000})                              // 3
      .sys(NR_epoll_create1, {0})                             // 4
      .sys(NR_epoll_ctl, {4, kEpollAdd, 3, kIov}, 19)
      .sys(NR_epoll_pwait, {4, kIov + 0x100, 4, 0, 0, 8}, 20) // nothing to read yet
      .sys(NR_write, {3, kBuf, 8})
      .sys(NR_epoll_pwait, {4, kIov + 0x100, 4, 0, 0, 8}, 21)
      .sys(NR_epoll_pwait, {4, kIov + 0x100, 4, 0, 0, 8}, 22)
      .sys(NR_write, {3, kBuf, 8})                            // the counter was readable and still is: an edge all the same
      .sys(NR_epoll_pwait, {4, kIov + 0x100, 4, 0, 0, 8}, 23)
      .sys(NR_epoll_pwait, {4, kIov + 0x100, 4, 0, 0, 8}, 24)
      .sys(NR_epoll_ctl, {4, kEpollMod, 3, kIov}, 25)         // a modified watch reports the level again
      .sys(NR_epoll_pwait, {4, kIov + 0x100, 4, 0, 0, 8}, 26)
      .sys(NR_epoll_ctl, {4, kEpollMod, 3, kIov + 16}, 27)    // EPOLLEXCLUSIVE is for a new watch
      .sys(NR_epoll_create1, {0})                             // 5
      .sys(NR_epoll_ctl, {5, kEpollAdd, 4, kIov + 16}, 28)    // and not for a watch of an epoll set
      .sys(NR_epoll_ctl, {5, kEpollAdd, 3, kIov + 32}, 9)     // nor with EPOLLONESHOT
      .sys(NR_epoll_ctl, {5, kEpollAdd, 3, kIov + 16}, 10)
      .sys(NR_epoll_ctl, {5, kEpollMod, 3, kIov}, 11)         // a watch added with it cannot be modified
      .sys(NR_pipe2, {kBuf + 0x40, 04000})                    // 6 and 7
      .sys(NR_epoll_create1, {0})                             // 8
      .sys(NR_epoll_ctl, {8, kEpollAdd, 7, kIov + 48}, 12)    // the write end, for room
      .sys(NR_epoll_pwait, {8, kIov + 0x200, 4, 0, 0, 8}, 13) // there is room: reported once
      .sys(NR_epoll_pwait, {8, kIov + 0x200, 4, 0, 0, 8}, 14)
      .sys(NR_epoll_ctl, {8, kEpollAdd, 6, kIov + 64}, 15)    // the read end
      .sys(NR_write, {7, kBuf, 1})
      .sys(NR_epoll_pwait, {8, kIov + 0x300, 4, 0, 0, 8}, 16) // bytes arrived: the read end alone, a write is no wake-up for a writer
      .sys(NR_epoll_pwait, {8, kIov + 0x300, 4, 0, 0, 8}, 17)
      .finish();
  g.start(c);
  const EpollEvent watches[5] = {{kEpollIn | kEpollEt, 0, 9}, {kEpollIn | kEpollExclusive, 0, 9}, {kEpollIn | kEpollExclusive | kEpollOneshot, 0, 9},
                                 {kEpollOut | kEpollEt, 0, 2}, {kEpollIn | kEpollEt, 0, 1}};
  g.put(kIov, watches, sizeof watches);
  const uint64_t one = 1;
  g.put(kBuf, &one, 8);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), 1);
  CHECK_EQ(g.x(22), 0);
  CHECK_EQ(g.x(23), 1);
  CHECK_EQ(g.x(24), 0);
  CHECK_EQ(g.x(25), 0);
  CHECK_EQ(g.x(26), 1);
  CHECK_EQ(g.x(27), -kEinval);
  CHECK_EQ(g.x(28), -kEinval);
  CHECK_EQ(g.x(9), -kEinval);
  CHECK_EQ(g.x(10), 0);
  CHECK_EQ(g.x(11), -kEinval);
  CHECK_EQ(g.x(12), 0);
  CHECK_EQ(g.x(13), 1);
  CHECK_EQ(g.get32(kIov + 0x200), kEpollOut);
  CHECK_EQ(g.x(14), 0);
  CHECK_EQ(g.x(15), 0);
  CHECK_EQ(g.x(16), 1);
  CHECK_EQ(g.get32(kIov + 0x300), kEpollIn);
  CHECK_EQ(g.get64(kIov + 0x308), 1);
  CHECK_EQ(g.x(17), 0);
}

// ---- clocks

// A clock id is an int. The numbers of the kernel's table that name no clock, and a negative id that names a clock behind a descriptor, are EINVAL;
// a negative id that names the CPU time of the caller is read; and timer_create stops by name for it as it does for the two CPU clocks of the table.
TEST_CASE("test_clock_ids_that_name_no_clock_are_einval_and_the_cpu_clock_of_the_caller_by_its_id_is_read") {
  constexpr uint64_t kOwnCpu = 0xfffffffaull;   // what clock_getcpuclockid gives for the caller: process 0, the clock of scheduled time
  Proc g;
  Guest c;
  c.sys(NR_clock_gettime, {10, kBuf}, 19)
      .sys(NR_clock_gettime, {12, kBuf}, 20)
      .sys(NR_clock_gettime, {15, kBuf}, 21)
      .sys(NR_clock_gettime, {(1ull << 32) | 1, kBuf}, 22)   // the upper half of the register is not part of the id
      .sys(NR_clock_gettime, {0xffffffffull, kBuf}, 23)      // -1: a clock behind descriptor 0, which is no clock
      .sys(NR_clock_gettime, {kOwnCpu, kBuf}, 24)
      .sys(NR_clock_getres, {10, kBuf}, 25)
      .sys(NR_clock_getres, {kOwnCpu, kBuf + 16}, 26)
      .sys(NR_clock_nanosleep, {13, 0, kBuf + 32, 0}, 27)
      .sys(NR_timer_create, {12, 0, kBuf + 64}, 28)
      .finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEinval);
  CHECK_EQ(g.x(20), -kEinval);
  CHECK_EQ(g.x(21), -kEinval);
  CHECK_EQ(g.x(22), 0);
  CHECK_EQ(g.x(23), -kEinval);
  CHECK_EQ(g.x(24), 0);
  CHECK_EQ(g.x(25), -kEinval);
  CHECK_EQ(g.x(26), 0);
  CHECK_EQ(g.get64(kBuf + 24), 1);   // a nanosecond
  CHECK_EQ(g.x(27), -kEinval);
  CHECK_EQ(g.x(28), -kEinval);
  Proc h;
  Guest d;
  d.sys(NR_timer_create, {kOwnCpu, 0, kBuf}, 19).finish();
  h.start(d);
  h.run();
  CHECK_EQ(h.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(h.p)), "unimplemented timer_create with a clock of CPU time");
}

// A sleep takes the clocks of the kernel's timers: the pinned kernel answers EOPNOTSUPP for the raw clock, the coarse clocks and the clock of the CPU time of
// a thread (tests/e2e/linux/async_events.c), whatever the time asked for, and sleeps on the boot-time clock.
TEST_CASE("test_clock_nanosleep_refuses_the_clocks_the_kernel_cannot_sleep_on_with_eopnotsupp") {
  Proc g;
  Guest c;
  c.sys(NR_clock_nanosleep, {3, 0, kBuf, 0}, 19)
      .sys(NR_clock_nanosleep, {4, 0, kBuf, 0}, 20)
      .sys(NR_clock_nanosleep, {5, 0, kBuf, 0}, 21)
      .sys(NR_clock_nanosleep, {6, 1, kBuf, 0}, 22)
      .sys(NR_clock_nanosleep, {7, 0, kBuf, 0}, 24)
      .finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  for (int r : {19, 20, 21, 22}) CHECK_EQ(g.x(r), -95);
  CHECK_EQ(g.x(24), 0);
}

// A host whose clock reads a negative number that is no errno has passed the largest time: the run stops and says so, where a guest would take the
// number for the success of the call.
TEST_CASE("test_a_host_clock_that_wrapped_stops_the_run_by_name") {
  for (uint64_t nr : {(uint64_t) NR_clock_gettime, (uint64_t) NR_gettimeofday}) {
    Proc g;
    Guest c;
    if (nr == NR_clock_gettime) c.sys(nr, {0, kBuf}, 19);
    else c.sys(nr, {kBuf, 0}, 19);
    c.finish();
    g.start(c);
    g.host.now_ns = INT64_MIN + 1000;
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_STOP);
    CHECK_EQ(std::string(armu_linux_message(g.p)), "the clock of the host reads a negative time that is no error (it passed 2^63 ns)");
  }
}

// ITIMER_REAL with an interval keeps its phase: a period that is noticed late is followed by one that ends a whole interval after the time the
// first was due, not after the time it was noticed.
TEST_CASE("test_the_real_interval_timer_is_due_again_a_whole_interval_after_it_was_due") {
  Proc g;
  Guest c;
  c.sys(NR_rt_sigprocmask, {0, kBuf, 0, 8})              // SIGALRM stays pending
      .sys(NR_setitimer, {0, kBuf + 0x100, 0}, 19)       // every 10 ms
      .sys(NR_read, {0, kBuf + 0x200, 1}, 20)            // waits for the host
      .sys(NR_getitimer, {0, kBuf + 0x300}, 21)
      .finish();
  g.start(c);
  const uint64_t alarm = 1ull << 13, every[4] = {0, 10000, 0, 10000};
  g.put(kBuf, &alarm, 8);
  g.put(kBuf + 0x100, every, 32);
  g.host.in_open = true;
  g.host.sleep_again = true;
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  CHECK_EQ(g.out.timeout_ns, -1);                       // blocked SIGALRM cannot end the read
  g.host.now_ns += 13000000;                             // the host comes back 3 ms late
  g.host.in = "x";
  CHECK_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), 1);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.get64(kBuf + 0x300 + 24), 7000);            // it_value in microseconds: due at 20 ms, not at 23 ms
}

// epoll_pwait into a buffer that runs out of guest memory reports the events that fit, as a kernel's, which checks only that the buffer is user
// addresses; a first event that does not fit is EFAULT, and the events not reported stay ready.
TEST_CASE("test_epoll_pwait_into_a_buffer_that_runs_out_of_memory_reports_the_events_that_fit") {
  Proc g;
  Guest c;
  c.sys(NR_epoll_create1, {0})                           // descriptor 3
      .sys(NR_eventfd2, {1, 0})                          // 4 and 5: readable
      .sys(NR_eventfd2, {1, 0})
      .sys(NR_epoll_ctl, {3, kEpollAdd, 4, kIov})
      .sys(NR_epoll_ctl, {3, kEpollAdd, 5, kIov})
      .sys(NR_epoll_pwait, {3, kTop - 8, 4, 0, 0, 8}, 19)
      .sys(NR_epoll_pwait, {3, kTop - 16, 4, 0, 0, 8}, 20)
      .sys(NR_epoll_pwait, {3, kBuf, 4, 0, 0, 8}, 21)
      .finish();
  g.start(c);
  const uint32_t in[4] = {1, 0, 0, 0};   // EPOLLIN
  g.put(kIov, in, sizeof in);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -14);   // EFAULT
  CHECK_EQ(g.x(20), 1);
  CHECK_EQ(g.x(21), 2);
}

// ppoll writes the revents of each entry and nothing else, as a kernel does: a store that guest code on another cpu made meanwhile to the fd or the
// events of an entry stays.
TEST_CASE("test_ppoll_writes_only_the_revents_of_its_entries") {
  Proc g;
  Guest c;
  c.sys(NR_ppoll, {kBuf + 0x100, 2, kBuf + 0x200, 0}, 19).finish();   // POLLOUT of standard output and error, without waiting
  g.start(c);
  const uint16_t table[8] = {1, 0, 4, 0, 2, 0, 4, 0};   // struct pollfd: fd, events, revents
  g.put(kBuf + 0x100, table, sizeof table);
  const uint16_t events = 5;   // POLLIN | POLLOUT
  g.host.during_poll = [&] { g.put(kBuf + 0x10c, &events, 2); };
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 2);
  const uint16_t want[8] = {1, 0, 4, 4, 2, 0, 5, 4};
  CHECK_EQ(memcmp(g.get(kBuf + 0x100, sizeof want).data(), want, sizeof want), 0);
}

// A write of at most PIPE_BUF bytes needs room for all of it, so the write end of a pipe is writable only while PIPE_BUF bytes fit, as on a kernel,
// where a pipe that has no free page is not writable. A reader that makes that room again wakes an edge-triggered writer: one that filled the pipe
// with small records until EAGAIN hears of the room once the pipe is drained.
TEST_CASE("test_the_write_end_of_a_pipe_is_writable_while_pipe_buf_bytes_fit_and_a_drain_wakes_an_edge_triggered_writer") {
  Proc g;
  Guest c;
  c.sys(NR_pipe2, {kBuf, 0x800}, 0)                         // O_NONBLOCK: 3 reads, 4 writes
      .sys(NR_epoll_create1, {0}, 0)                        // 5
      .sys(NR_epoll_ctl, {5, kEpollAdd, 4, kIov}, 0)
      .sys(NR_epoll_pwait, {5, kIov + 0x100, 4, 0, 0, 8}, 19);   // the new watch: reported once
  const size_t top = c.code.size();
  c.sys(NR_write, {4, kBss, 100}, 0);
  c.raw({0xb6f80000u | ((uint32_t) (top - c.code.size()) & 0x3fffu) << 5});   // tbz x0, #63, top: write until a write fails
  c.raw({0xaa0003f4u});                                     // mov x20, x0
  c.sys(NR_ppoll, {kBuf + 0x100, 1, kBuf + 0x200, 0}, 21)   // POLLOUT of the write end, without waiting
      .sys(NR_epoll_pwait, {5, kIov + 0x100, 4, 0, 0, 8}, 22)
      .sys(NR_read, {3, kBss, 65536}, 23)
      .sys(NR_epoll_pwait, {5, kIov + 0x100, 4, 0, 0, 8}, 24)
      .finish();
  g.start(c);
  const EpollEvent out = {kEpollOut | kEpollEt, 0, 4};
  g.put(kIov, &out, sizeof out);
  const uint32_t fd[2] = {4, 4};   // fd 4, POLLOUT
  g.put(kBuf + 0x100, fd, sizeof fd);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 1);
  CHECK_EQ(g.x(20), -11);   // EAGAIN
  CHECK_EQ(g.x(21), 0);     // less than PIPE_BUF bytes of room: not writable
  CHECK_EQ(g.x(22), 0);
  CHECK_EQ(g.x(23), 16 * 4000);   // each page holds forty complete writes
  CHECK_EQ(g.x(24), 1);
}

// A timer that comes due between the turns of two processes that wait ends the wait of its process: the run is not stopped as a deadlock.
TEST_CASE("test_a_timer_that_fires_between_the_turns_of_two_waiting_processes_is_no_deadlock") {
  for (uint64_t us = 1; us <= 64; us++) {
    CAPTURE(us);
    Proc g;
    g.host.step_ns = 1000;
    Guest c;
    c.fork(19).sys(NR_setitimer, {0, kBuf, 0}).sys(NR_rt_sigsuspend, {kBuf + 0x100, 8}).finish().parent();
    c.sys(NR_wait4, {~0ull, kBuf + 0x200, 0, 0}, 20).finish();
    g.start(c);
    const uint64_t set[4] = {0, 0, 0, us};   // once, after `us` microseconds; the mask at kBuf + 0x100 is empty
    g.put(kBuf, set, 32);
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.get32(kBuf + 0x200) & 0x7f, 14);   // the child died of SIGALRM
  }
}
