// Tests of threads, futexes and faults as signals. The tests use the host table, assembler and process fixture of linux_fixture.h. The first thread
// of the run has tid 100, and every thread or process made later takes the next number.
#include "../linux_fixture.h"
#include "threads.h"

namespace {

constexpr uint64_t kAlt = 0xa00000;           // an alternate signal stack
constexpr int64_t kEnosys = 38, kEtimedout = 110;
constexpr const char *kThreadDeadlock = "deadlock: every thread waits in a system call that nothing in the run can end: futex";

// Appends a handler that stores the tid of the thread it runs in at kRec + 8 * signal.
std::vector<uint64_t> add_tid_handler(Guest &c, uint64_t flags) {
  const uint64_t handler = c.here();
  c.mov(9, kRec);
  c.raw({0x8b000d29u});             // add x9, x9, x0, lsl #3
  c.sys(NR_gettid, {});
  c.raw({str(0, 9, 0), kRet});
  return action(c, handler, flags);
}

constexpr uint64_t kEsrRecord = 0x0000001045535201ull;   // the magic of the esr record and its size, 16

}  // namespace

TEST_CASE("test_a_thread_shares_the_memory_and_has_a_tid_a_stack_and_a_thread_pointer_of_its_own") {
  Proc g;
  Guest c;
  thread(c, 19, kStacks, kBuf, 0x1234);
  c.sys(NR_gettid, {});
  store(c, 0, kBuf + 0x10);
  c.sys(NR_getpid, {});
  store(c, 0, kBuf + 0x18);
  c.raw({0xd53bd040u});                                    // mrs x0, tpidr_el0
  store(c, 0, kBuf + 0x20);
  c.raw({0x910003e0u});                                    // mov x0, sp
  store(c, 0, kBuf + 0x28);
  c.sys(NR_exit, {0});
  c.parent()
      .sys(NR_futex, {kBuf, kFutexWait, 101, 0}, 20)       // pthread_join: wait while the word holds the tid
      .raw({0xd53bd055u})                                  // mrs x21, tpidr_el0
      .sys(NR_gettid, {}, 22)
      .finish();
  g.start(c, kMemSize, kWords);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 101);
  CHECK_EQ(g.x(20), 0);                                    // woken by the exit of the thread
  CHECK_EQ(g.get32(kBuf), 0);                              // CLONE_CHILD_CLEARTID
  CHECK_EQ(g.get64(kBuf + 0x10), 101);
  CHECK_EQ(g.get64(kBuf + 0x18), 100);
  CHECK_EQ(g.get64(kBuf + 0x20), 0x1234);
  CHECK_EQ(g.get64(kBuf + 0x28), kStacks);
  CHECK_EQ(g.x(21), 0);                                    // the thread pointer of the first thread is its own
  CHECK_EQ(g.x(22), 100);
}

TEST_CASE("test_clone_of_a_thread_checks_its_pointers_and_flags_and_stops_by_name_on_what_a_thread_cannot_share") {
  Proc g;
  Guest c;
  c.sys(NR_clone, {kThreadFlags, kStacks, kTop, 0, kBuf}, 19)        // the parent tid pointer is outside guest memory
      .sys(NR_clone, {0x10000, kStacks, 0, 0, 0}, 20)                // CLONE_THREAD without the memory and the handlers
      .sys(NR_clone, {kThreadFlags | 0x20000, kStacks, kBuf, 0, kBuf}, 21)   // CLONE_FS conflicts with CLONE_NEWNS
      .sys(NR_clone, {0x20011, 0, 0, 0, 0})                         // CLONE_NEWNS | SIGCHLD
      .finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented clone flags 0x20000 (CLONE_NEWNS)");
  CHECK_EQ(g.x(19), -kEfault);
  CHECK_EQ(g.x(20), -kEinval);
  CHECK_EQ(g.x(21), -kEinval);
}

TEST_CASE("test_a_loop_of_clones_ends_with_eagain_at_1536_threads") {
  Proc g;
  Guest c;
  c.mov(20, 0);
  const size_t loop = c.code.size();
  c.sys(NR_clone, {kPlainThread, kStacks, 0, 0, 0});
  const size_t to_thread = c.code.size();
  c.raw({0xb4000000u});                                    // cbz x0, thread
  const size_t to_done = c.code.size();
  c.raw({0xb7f80000u, 0x91000694u});                       // tbnz x0, #63, done; add x20, x20, #1
  back(c, loop);
  c.code[to_done] |= (uint32_t) (c.code.size() - to_done) << 5;
  c.raw({kMovX19X0}).finish();
  c.code[to_thread] |= (uint32_t) (c.code.size() - to_thread) << 5;
  c.sys(NR_futex, {kBuf, kFutexWait, 0, 0}).spin();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEagain);
  CHECK_EQ(g.x(20), 1535);
}

TEST_CASE("test_futex_checks_the_value_the_alignment_the_pointers_and_the_operation") {
  Proc g;
  Guest c;
  c.sys(NR_futex, {kBuf, kFutexWait, 1, 0}, 19)                      // the word holds 0
      .sys(NR_futex, {kBuf + 2, kFutexWait, 0, 0}, 20)               // not aligned
      .sys(NR_futex, {kTop, kFutexWait, 0, 0}, 21)                   // outside guest memory
      .sys(NR_futex, {kBuf, kFutexWait, 0, kTop - 8}, 22)            // the timeout does not fit
      .sys(NR_futex, {kBuf, kFutexWait, 0, kBuf + 0x40}, 23)         // tv_nsec out of range
      .sys(NR_futex, {kBuf, kFutexWaitBitset, 0, 0, 0, 0}, 24)       // an empty bitset
      .sys(NR_futex, {kBuf, kFutexWake, 1}, 25)                      // nobody waits
      .sys(NR_futex, {kTop, kFutexWake, 1}, 26)                      // a shared futex is looked up
      .sys(NR_futex, {kTop, kFutexWake | 128, 1}, 27)                // a private one is not
      .sys(NR_futex, {kBuf, kFutexCmpRequeue, 1, 1, kBuf + 8, 5}, 28)   // the word is not 5
      .sys(NR_futex, {kBuf, kFutexRequeue, ~0ull, 1, kBuf + 8, 0}, 18)  // a negative count
      .sys(NR_futex, {kBuf, kFutexRequeue, 1, 1, kBuf + 9, 0}, 14)      // the second address is not aligned
      .sys(NR_futex, {kBuf, 2, 0}, 17)                               // FUTEX_FD
      .sys(NR_futex, {kBuf, kFutexWake | 256, 1}, 16)                // FUTEX_CLOCK_REALTIME on a wake
      .sys(NR_futex, {kBuf, 77, 1}, 15)                              // no such operation
      .sys(NR_futex, {kBuf, 6 | 128, 0}, 13)                         // FUTEX_LOCK_PI
      .finish();
  g.start(c);
  const uint64_t bad[2] = {0, 1000000000};
  g.put(kBuf + 0x40, bad, 16);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(13), -38);
  CHECK_EQ(g.x(19), -kEagain);
  CHECK_EQ(g.x(20), -kEinval);
  CHECK_EQ(g.x(21), -kEfault);
  CHECK_EQ(g.x(22), -kEfault);
  CHECK_EQ(g.x(23), -kEinval);
  CHECK_EQ(g.x(24), -kEinval);
  CHECK_EQ(g.x(25), 0);
  CHECK_EQ(g.x(26), -kEfault);
  CHECK_EQ(g.x(27), 0);
  CHECK_EQ(g.x(28), -kEagain);
  CHECK_EQ(g.x(18), -kEinval);
  CHECK_EQ(g.x(14), -kEinval);
  CHECK_EQ(g.x(17), -kEnosys);
  CHECK_EQ(g.x(16), -kEnosys);
  CHECK_EQ(g.x(15), -kEnosys);
}

TEST_CASE("test_a_futex_wait_ends_at_its_timeout_relative_or_at_a_point_of_either_clock") {
  Proc g;
  Guest c;
  c.sys(NR_futex, {kBuf, kFutexWait, 0, kBuf + 0x40}, 19)                           // 1.5 s from now
      .sys(NR_futex, {kBuf, kFutexWaitBitset | 128, 0, kBuf + 0x70, 0, ~0u}, 20)    // two seconds from the start of the run
      .sys(NR_futex, {kBuf, kFutexWaitBitset | 256, 0, kBuf + 0x50, 0, ~0u}, 21)    // the same on the realtime clock
      .sys(NR_futex, {kBuf, kFutexWaitBitset, 0, kBuf + 0x60, 0, ~0u}, 22)          // already expired
      .finish();
  g.start(c);
  const uint64_t a[2] = {1, 500000000}, b[2] = {7, 0}, d[2] = {0, 0}, mono[2] = {2, 0};
  g.put(kBuf + 0x70, mono, 16);
  g.put(kBuf + 0x40, a, 16); g.put(kBuf + 0x50, b, 16); g.put(kBuf + 0x60, d, 16);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEtimedout);
  CHECK_EQ(g.x(20), -kEtimedout);
  CHECK_EQ(g.x(21), -kEtimedout);
  CHECK_EQ(g.x(22), -kEtimedout);
  CHECK_EQ(g.host.slept_ns, 1500000000ll + 2000000000ll + 2000000000ll);
}

TEST_CASE("test_futex_wake_wakes_the_number_asked_for_in_the_order_the_threads_began_to_wait") {
  Proc g;
  Guest c;
  for (uint64_t i = 0; i < 3; i++) {
    thread(c, 0, kStacks + i * 0x10000);
    c.sys(NR_futex, {kBuf, kFutexWait | 128, 0, 0}).sys(NR_write, {1, kBuf + 0x100 + i, 1}).sys(NR_exit, {0}).parent();
  }
  c.sys(NR_sched_yield, {}, 22)                            // the three wait, in the order they were made
      .sys(NR_futex, {kBuf, kFutexWake | 128, 2}, 19)
      .sys(NR_sched_yield, {})
      .sys(NR_write, {1, kBuf + 0x103, 1})
      .sys(NR_futex, {kBuf, kFutexWake, 5}, 20)            // without the private flag: another futex
      .sys(NR_futex, {kBuf, kFutexWake | 128, 5}, 21)
      .sys(NR_sched_yield, {})
      .finish();
  g.start(c);
  g.put_str(kBuf + 0x100, "123-");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(std::string(g.host.out.c_str()), "12-3");
  CHECK_EQ(g.x(19), 2);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), 1);
  CHECK_EQ(g.x(22), 0);
}

// On a word that is not shared, too, a wake or a requeue reaches the waits of its own kind only, with or without the private flag.
TEST_CASE("test_a_futex_wake_takes_no_waiter_of_the_other_kind_on_private_memory") {
  for (const uint64_t flag : {uint64_t(0), uint64_t(128)}) {
    CAPTURE(flag);
    Proc g;
    Guest c;
    thread(c, 0, kStacks);
    c.sys(NR_futex, {kBuf, kFutexWait | flag, 0, 0}).sys(NR_exit, {0}).parent();
    c.sys(NR_sched_yield, {})
        .sys(NR_futex, {kBuf, kFutexWake | (flag ^ 128), 1}, 19)
        .sys(NR_futex, {kBuf, kFutexRequeue | (flag ^ 128), 0, 1, kBuf + 8, 0}, 20)
        .sys(NR_futex, {kBuf, kFutexWake | flag, 1}, 21)
        .sys(NR_sched_yield, {})
        .finish();
    g.start(c);
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(19), 0);
    CHECK_EQ(g.x(20), 0);
    CHECK_EQ(g.x(21), 1);
  }
}

TEST_CASE("test_futex_bitsets_choose_the_waiters_and_cmp_requeue_moves_one_to_another_word") {
  Proc g;
  Guest c;
  const uint64_t bitsets[3] = {1, 2, ~0u};
  for (uint64_t i = 0; i < 3; i++) {
    thread(c, 0, kStacks + i * 0x10000);
    c.sys(NR_futex, {kBuf, kFutexWaitBitset, 0, 0, 0, bitsets[i]}).sys(NR_write, {1, kBuf + 0x100 + i, 1}).sys(NR_exit, {0}).parent();
  }
  c.sys(NR_sched_yield, {})
      .sys(NR_futex, {kBuf, kFutexWakeBitset, 5, 0, 0, 2}, 19)        // the second and the third
      .sys(NR_sched_yield, {})
      .sys(NR_write, {1, kBuf + 0x103, 1})
      .sys(NR_futex, {kBuf, kFutexCmpRequeue, 0, 1, kBuf + 8, 0}, 20) // wakes none and moves the first to the other word
      .sys(NR_futex, {kBuf, kFutexWake, 1}, 21)                       // nobody is left on the first word
      .sys(NR_futex, {kBuf + 8, kFutexWake, 1}, 22)
      .sys(NR_sched_yield, {})
      .finish();
  g.start(c);
  g.put_str(kBuf + 0x100, "123-");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(std::string(g.host.out.c_str()), "23-1");
  CHECK_EQ(g.x(19), 2);
  CHECK_EQ(g.x(20), 1);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.x(22), 1);
}

TEST_CASE("test_futex_requeue_wakes_the_first_waiter_and_moves_the_next") {
  Proc g;
  Guest c;
  for (uint64_t i = 0; i < 2; i++) {
    thread(c, 0, kStacks + i * 0x10000);
    c.sys(NR_futex, {kBuf, kFutexWait, 0, 0}).sys(NR_write, {1, kBuf + 0x100 + i, 1}).sys(NR_exit, {0}).parent();
  }
  c.sys(NR_sched_yield, {})
      .sys(NR_futex, {kBuf, kFutexRequeue, 1, 1, kBuf + 8, 0}, 19)
      .sys(NR_sched_yield, {})
      .sys(NR_write, {1, kBuf + 0x103, 1})
      .sys(NR_futex, {kBuf + 8, kFutexWake, 1}, 20)
      .sys(NR_sched_yield, {})
      .finish();
  g.start(c);
  g.put_str(kBuf + 0x100, "123-");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(std::string(g.host.out.c_str()), "1-2");
  CHECK_EQ(g.x(19), 2);                                    // one woken and one moved
  CHECK_EQ(g.x(20), 1);
}

TEST_CASE("test_exit_ends_one_thread_and_exit_group_ends_them_all") {
  Proc g;                                                  // a thread ends the process while the first thread runs
  Guest c;
  thread(c, 0, kStacks).sys(NR_exit_group, {7}).parent().spin();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.status, 7);
  Proc h;                                                  // the first thread exits and the process goes on
  Guest d;
  thread(d, 0, kStacks).sys(NR_sched_yield, {}).sys(NR_write, {1, kBuf + 0x100, 1}).sys(NR_exit_group, {5}).parent().sys(NR_exit, {3});
  h.start(d);
  h.put_str(kBuf + 0x100, "t");
  h.run();
  CHECK_EQ(h.result, ARMU_LINUX_EXIT);
  CHECK_EQ(h.status, 5);
  CHECK_EQ(std::string(h.host.out.c_str()), "t");
  Proc k;                                                  // the exit of the last thread ends the process
  Guest e;
  thread(e, 0, kStacks).sys(NR_sched_yield, {}).sys(NR_exit, {4}).parent().sys(NR_exit, {3});
  k.start(e);
  k.run();
  CHECK_EQ(k.result, ARMU_LINUX_EXIT);
  CHECK_EQ(k.status, 4);
}

TEST_CASE("test_threads_that_all_wait_for_a_futex_stop_the_run_as_a_deadlock") {
  Proc g;
  Guest c;
  thread(c, 0, kStacks).sys(NR_futex, {kBuf, kFutexWait, 0, 0}).spin().parent().sys(NR_futex, {kBuf + 8, kFutexWait, 0, 0}, 19).finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(g.p)), kThreadDeadlock);
}

TEST_CASE("test_each_thread_has_its_signal_mask_and_the_handlers_belong_to_the_process") {
  Proc g;
  Guest c;
  c.sys(NR_rt_sigaction, {10, kBuf + 0x100, 0, 8}).sys(NR_rt_sigaction, {12, kBuf + 0x100, 0, 8});
  thread(c, 0, kStacks);
  const size_t loop = c.code.size();
  c.sys(NR_sched_yield, {});
  back(c, loop);
  c.parent()
      .sys(NR_rt_sigprocmask, {0, kBuf + 0x200, 0, 8})     // the first thread blocks SIGUSR1
      .sys(NR_kill, {100, 10}, 19)                         // to the process: the thread that does not block it takes it
      .sys(NR_tgkill, {100, 100, 12}, 20)                  // to the first thread
      .sys(NR_sched_yield, {})
      .sys(NR_rt_sigprocmask, {0, 0, kBuf + 0x208, 8})
      .sys(NR_tgkill, {100, 999, 10}, 21)                  // no such thread
      .sys(NR_tgkill, {999, 101, 10}, 22)                  // the thread is not in that process
      .sys(NR_tkill, {0, 10}, 23)
      .sys(NR_tkill, {101, 65}, 24)
      .sys(NR_tkill, {101, 0}, 25)                         // signal 0: the thread exists
      .sys(NR_tgkill, {~0ull, 101, 10}, 26)                // a negative process
      .finish();
  const std::vector<uint64_t> act = add_tid_handler(c, 0);
  g.start(c, kMemSize, kWide);
  const uint64_t usr1 = 1 << 9;
  g.put(kBuf + 0x100, act.data(), 32);
  g.put(kBuf + 0x200, &usr1, 8);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.get64(kRec + 8 * 10), 101);                   // the handler of SIGUSR1 ran in the second thread
  CHECK_EQ(g.get64(kRec + 8 * 12), 100);
  CHECK_EQ(g.get64(kBuf + 0x208), usr1);                   // the mask of the first thread, after its handler returned
  CHECK_EQ(g.x(21), -kEsrch);
  CHECK_EQ(g.x(22), -kEsrch);
  CHECK_EQ(g.x(23), -kEinval);
  CHECK_EQ(g.x(24), -kEinval);
  CHECK_EQ(g.x(25), 0);
  CHECK_EQ(g.x(26), -kEinval);
}

TEST_CASE("test_the_small_thread_calls_answer_as_an_old_kernel_does") {
  Proc g;
  Guest c;
  c.sys(NR_sched_yield, {}, 19)
      .sys(NR_membarrier, {0, 0}, 20)
      .sys(NR_rseq, {kBuf, 32, 0, 0}, 21)
      .sys(NR_set_robust_list, {kBuf, 23}, 22)             // not the size of the list head
      .sys(NR_set_robust_list, {kBuf, 24}, 23)
      .sys(NR_set_tid_address, {kBuf}, 24)
      .sys(NR_gettid, {}, 25)
      .finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), -kEnosys);
  CHECK_EQ(g.x(21), -kEnosys);
  CHECK_EQ(g.x(22), -kEinval);
  CHECK_EQ(g.x(23), 0);
  CHECK_EQ(g.x(24), 100);
  CHECK_EQ(g.x(25), 100);
}

TEST_CASE("test_the_exit_of_a_thread_clears_and_wakes_the_word_of_set_tid_address_wherever_it_points") {
  Proc g;
  Guest c;
  thread(c, 0, kStacks).sys(NR_set_tid_address, {kBuf + 0x10});
  store(c, 0, kBuf + 0x18);
  c.sys(NR_exit, {0}).parent().sys(NR_futex, {kBuf + 0x10, kFutexWait, 7, 0}, 19);
  thread(c, 0, kStacks).sys(NR_set_tid_address, {kTop - 2}).sys(NR_exit, {0}).parent();   // a word that does not fit: the exit stores nothing
  thread(c, 0, kStacks).sys(NR_set_tid_address, {8}).sys(NR_exit, {0}).parent();
  c.sys(NR_sched_yield, {}).finish();
  g.start(c, kMemSize, kWords);
  const uint32_t seven = 7;
  g.put(kBuf + 0x10, &seven, 4);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.get32(kBuf + 0x10), 0);
  CHECK_EQ(g.get64(kBuf + 0x18), 101);
}

TEST_CASE("test_the_exit_of_a_thread_marks_the_locks_of_its_robust_list_and_wakes_a_waiter") {
  Proc g;
  Guest c;
  thread(c, 0, kStacks).sys(NR_set_robust_list, {kBuf + 0x400, 24}).sys(NR_exit, {0}).parent()
      .sys(NR_futex, {kBuf + 0x450, kFutexWait, 0x80000065, 0}, 19)   // waits for the lock the thread holds
      .finish();
  g.start(c);
  // The head: the first entry, the offset of the lock word in an entry, the entry of a lock operation under way. The list ends at the head.
  const uint64_t head[3] = {kBuf + 0x440, 16, kBuf + 0x480}, entry[1] = {kBuf + 0x400};
  const uint32_t held = 0x80000065, pending = 0x65;        // tid 101 with FUTEX_WAITERS, and tid 101 alone
  g.put(kBuf + 0x400, head, 24);
  g.put(kBuf + 0x440, entry, 8);
  g.put(kBuf + 0x450, &held, 4);
  g.put(kBuf + 0x490, &pending, 4);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.get32(kBuf + 0x450), 0xc0000000);             // FUTEX_WAITERS | FUTEX_OWNER_DIED
  CHECK_EQ(g.get32(kBuf + 0x490), 0x40000000);
}

TEST_CASE("test_a_robust_list_that_loops_or_points_outside_guest_memory_ends_the_walk") {
  Proc g;
  Guest c;
  const uint64_t heads[5] = {kBuf + 0x400, kBuf + 0x420, kTop - 8, kBuf + 0x440, 8};
  for (uint64_t head : heads) thread(c, 0, kStacks).sys(NR_set_robust_list, {head, 24}).sys(NR_exit, {0}).parent().sys(NR_sched_yield, {});
  c.finish();
  g.start(c);
  const uint64_t loops[3] = {kBuf + 0x480, 8, 0}, self[1] = {kBuf + 0x480};   // an entry that is its own successor, with a lock of another thread
  const uint64_t outside[3] = {kTop, 0, kTop + 1}, wild[3] = {kBuf + 0x4a0, ~0ull - 2, 0}, last[1] = {kBuf + 0x440};
  const uint32_t other = 77;
  g.put(kBuf + 0x400, loops, 24);
  g.put(kBuf + 0x480, self, 8);
  g.put(kBuf + 0x488, &other, 4);
  g.put(kBuf + 0x420, outside, 24);
  g.put(kBuf + 0x440, wild, 24);
  g.put(kBuf + 0x4a0, last, 8);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.get32(kBuf + 0x488), 77);
}

// The rules of the robust list at the exit of a thread (tid 101). The list is guest memory, so each rule is also tried with memory that lies.
// A thread with the list at head exits; the first thread then waits on word for value, for one second, and keeps the result in x19: 0 when the exit
// woke it, -ETIMEDOUT when not, -EAGAIN when the word already differs.
constexpr uint64_t kRobustTimeout = kBuf + 0x4f0;
void robust_exit_and_wait(Proc &g, uint64_t head, uint64_t word, uint32_t value) {
  Guest c;
  thread(c, 0, kStacks).sys(NR_set_robust_list, {head, 24}).sys(NR_exit, {0}).parent()
      .sys(NR_futex, {word, kFutexWait, value, kRobustTimeout}, 19)
      .finish();
  g.start(c);
  const uint64_t one_second[2] = {1, 0};
  g.put(kRobustTimeout, one_second, 16);
}

TEST_CASE("test_the_robust_list_marks_only_the_locks_the_exiting_thread_owns") {
  Proc g;
  robust_exit_and_wait(g, kBuf + 0x400, kBuf + 0x4c0, 0);
  robust_head(g, kBuf + 0x400, kBuf + 0x440, 8, 0);
  put_u64(g, kBuf + 0x440, kBuf + 0x460); put_u32(g, kBuf + 0x448, 101);                  // owned, no waiter
  put_u64(g, kBuf + 0x460, kBuf + 0x480); put_u32(g, kBuf + 0x468, 0x80000000 | 77);      // owned by another thread
  put_u64(g, kBuf + 0x480, kBuf + 0x4a0); put_u32(g, kBuf + 0x488, 0);                    // free
  put_u64(g, kBuf + 0x4a0, kBuf + 0x400); put_u32(g, kBuf + 0x4a8, 0x80000000 | 101);     // owned, with a waiter
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.get32(kBuf + 0x448), 0x40000000);
  CHECK_EQ(g.get32(kBuf + 0x468), 0x80000000 | 77);
  CHECK_EQ(g.get32(kBuf + 0x488), 0);
  CHECK_EQ(g.get32(kBuf + 0x4a8), 0xc0000000);
}

TEST_CASE("test_the_robust_list_wakes_one_waiter_of_a_marked_lock_only_when_the_waiters_bit_was_set") {
  Proc g;
  robust_exit_and_wait(g, kBuf + 0x400, kBuf + 0x448, 101);
  robust_head(g, kBuf + 0x400, kBuf + 0x440, 8, 0);
  put_u64(g, kBuf + 0x440, kBuf + 0x400); put_u32(g, kBuf + 0x448, 101);
  g.run();
  CHECK_EQ(g.x(19), -kEtimedout);                          // no waiter was announced: nobody is woken
  CHECK_EQ(g.get32(kBuf + 0x448), 0x40000000);
}

TEST_CASE("test_the_robust_list_marks_a_priority_inheritance_lock_by_bit_0_of_its_entry_and_wakes_nobody") {
  Proc g;
  robust_exit_and_wait(g, kBuf + 0x400, kBuf + 0x448, 0x80000000 | 101);
  robust_head(g, kBuf + 0x400, (kBuf + 0x440) | 1, 8, 0);
  put_u64(g, kBuf + 0x440, kBuf + 0x400); put_u32(g, kBuf + 0x448, 0x80000000 | 101);
  g.run();
  CHECK_EQ(g.x(19), -kEtimedout);
  CHECK_EQ(g.get32(kBuf + 0x448), 0xc0000000);
}

TEST_CASE("test_the_pending_entry_is_handled_after_the_list_and_a_pending_lock_that_is_free_wakes_one_waiter") {
  Proc g;
  robust_exit_and_wait(g, kBuf + 0x400, kBuf + 0x448, 0);
  robust_head(g, kBuf + 0x400, kBuf + 0x400, 8, kBuf + 0x440);   // an empty list and a lock operation under way
  put_u32(g, kBuf + 0x448, 0);                                   // the unlock cleared the word and may not have woken its waiter
  g.run();
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.get32(kBuf + 0x448), 0);
}

TEST_CASE("test_a_pending_priority_inheritance_lock_that_is_free_wakes_nobody") {
  Proc g;
  robust_exit_and_wait(g, kBuf + 0x400, kBuf + 0x448, 0);
  robust_head(g, kBuf + 0x400, kBuf + 0x400, 8, (kBuf + 0x440) | 1);
  put_u32(g, kBuf + 0x448, 0);
  g.run();
  CHECK_EQ(g.x(19), -kEtimedout);
}

TEST_CASE("test_the_offset_of_the_robust_list_may_be_negative") {
  Proc g;
  robust_exit_and_wait(g, kBuf + 0x400, kBuf + 0x430, 0x80000000 | 101);
  robust_head(g, kBuf + 0x400, kBuf + 0x440, ~15ull, 0);        // the lock word is 16 bytes before its entry
  put_u64(g, kBuf + 0x440, kBuf + 0x400); put_u32(g, kBuf + 0x430, 0x80000000 | 101);
  g.run();
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.get32(kBuf + 0x430), 0xc0000000);
}

TEST_CASE("test_a_robust_lock_word_that_is_misaligned_or_outside_memory_is_left_alone") {
  Proc g;
  Guest c;
  thread(c, 0, kStacks).sys(NR_set_robust_list, {kBuf + 0x400, 24}).sys(NR_exit, {0}).parent().sys(NR_sched_yield, {});
  thread(c, 0, kStacks + 0x10000).sys(NR_set_robust_list, {kBuf + 0x420, 24}).sys(NR_exit, {0}).parent().sys(NR_sched_yield, {}).finish();
  g.start(c);
  robust_head(g, kBuf + 0x400, kBuf + 0x440, 1, 0);             // the lock word is at an odd address
  put_u64(g, kBuf + 0x440, kBuf + 0x400); put_u32(g, kBuf + 0x441, 101);
  robust_head(g, kBuf + 0x420, kBuf + 0x460, kTop, 0);          // the lock word is past the end of memory
  put_u64(g, kBuf + 0x460, kBuf + 0x420);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.get32(kBuf + 0x441), 101);
}

TEST_CASE("test_a_cyclic_robust_list_ends_after_marking_each_lock_in_it") {
  Proc g;
  Guest c;
  thread(c, 0, kStacks).sys(NR_set_robust_list, {kBuf + 0x400, 24}).sys(NR_exit, {0}).parent().sys(NR_sched_yield, {}).finish();
  g.start(c);
  robust_head(g, kBuf + 0x400, kBuf + 0x440, 8, 0);
  put_u64(g, kBuf + 0x440, kBuf + 0x460); put_u32(g, kBuf + 0x448, 101);
  put_u64(g, kBuf + 0x460, kBuf + 0x440); put_u32(g, kBuf + 0x468, 101);   // never comes back to the head
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.get32(kBuf + 0x448), 0x40000000);
  CHECK_EQ(g.get32(kBuf + 0x468), 0x40000000);
}

TEST_CASE("test_the_robust_list_walk_stops_at_the_2048th_entry") {
  Proc g;
  Guest c;
  thread(c, 0, kStacks).sys(NR_set_robust_list, {kBuf + 0x400, 24}).sys(NR_exit, {0}).parent().sys(NR_sched_yield, {}).finish();
  g.start(c);
  constexpr uint64_t base = kBuf + 0x1000, count = 2100;   // entries of 16 bytes: the next entry, the lock word
  robust_head(g, kBuf + 0x400, base, 8, 0);
  for (uint64_t i = 0; i < count; i++) {
    put_u64(g, base + 16 * i, i + 1 < count ? base + 16 * (i + 1) : kBuf + 0x400);
    put_u32(g, base + 16 * i + 8, 101);
  }
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.get32(base + 16 * 2047 + 8), 0x40000000);
  CHECK_EQ(g.get32(base + 16 * 2048 + 8), 101);
}

TEST_CASE("test_a_robust_entry_outside_memory_ends_the_walk_after_the_entries_before_it") {
  Proc g;
  Guest c;
  thread(c, 0, kStacks).sys(NR_set_robust_list, {kBuf + 0x400, 24}).sys(NR_exit, {0}).parent().sys(NR_sched_yield, {}).finish();
  g.start(c);
  robust_head(g, kBuf + 0x400, kBuf + 0x440, 8, kTop + 0x1000);   // the pending entry is outside memory too
  put_u64(g, kBuf + 0x440, kTop + 0x1000); put_u32(g, kBuf + 0x448, 101);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.get32(kBuf + 0x448), 0x40000000);
}

TEST_CASE("test_a_sleeping_thread_lets_the_others_run_and_the_host_sleeps_when_all_wait") {
  Proc g;
  Guest c;
  thread(c, 0, kStacks, kBuf + 0x80).sys(NR_nanosleep, {kBuf, 0}).sys(NR_write, {1, kBuf + 0x100, 1}).sys(NR_exit, {0}).parent()
      .sys(NR_write, {1, kBuf + 0x101, 1})
      .sys(NR_futex, {kBuf + 0x80, kFutexWait, 101, 0}, 19)
      .finish();
  g.start(c, kMemSize, kWords);
  const uint64_t t[2] = {1, 500000000};
  g.put(kBuf, t, 16);
  g.put_str(kBuf + 0x100, "tm");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(std::string(g.host.out.c_str()), "mt");
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.host.slept_ns, 1500000000ll);
}

TEST_CASE("test_a_handler_interrupts_a_sleep_which_reports_the_time_left") {
  Proc g;
  Guest c;
  c.sys(NR_rt_sigaction, {10, kBuf + 0x100, 0, 8});
  thread(c, 0, kStacks, kBuf + 0x80).sys(NR_nanosleep, {kBuf, kBuf + 0x90});
  store(c, 0, kBuf + 0xa0);
  c.sys(NR_exit, {0}).parent()
      .sys(NR_sched_yield, {})                             // the thread sleeps
      .sys(NR_tkill, {101, 10}, 19)
      .sys(NR_futex, {kBuf + 0x80, kFutexWait, 101, 0}, 20)
      .finish();
  const std::vector<uint64_t> act = add_tid_handler(c, 0x10000000);   // SA_RESTART: a sleep does not start again
  g.start(c, kMemSize, kWords);
  const uint64_t t[2] = {10, 0};
  g.put(kBuf, t, 16);
  g.put(kBuf + 0x100, act.data(), 32);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.get64(kBuf + 0xa0), -kEintr);
  CHECK_EQ(g.get64(kBuf + 0x90), 10);                      // the clock of the test stands still: all of the time is left
  CHECK_EQ(g.get64(kBuf + 0x98), 0);
  CHECK_EQ(g.get64(kRec + 8 * 10), 101);
  CHECK_EQ(g.host.slept_ns, 0);
}

TEST_CASE("test_a_thread_forks_a_process_with_one_thread_and_fork_can_ask_for_the_tid_of_the_child") {
  Proc g;
  Guest c;
  thread(c, 0, kStacks, kBuf + 0x80)
      .sys(NR_clone, {0x01200011, 0, 0, 0, kBuf + 0x70});  // fork of glibc: CLONE_CHILD_SETTID | CLONE_CHILD_CLEARTID | SIGCHLD
  c.forks.push_back(c.code.size());
  c.raw({0xb5000000u})                                     // cbnz x0, parent
      .sys(NR_write, {1, kBuf + 0x70, 1}).sys(NR_exit, {3})   // the only thread of the child: its exit ends the child
      .parent()
      .sys(NR_wait4, {~0ull, kBuf + 0x40, 0, 0});
  store(c, 0, kBuf + 0x48);
  c.sys(NR_exit, {0}).parent().sys(NR_futex, {kBuf + 0x80, kFutexWait, 101, 0}, 19).finish();
  g.start(c, kSmallMem, kWords);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.get64(kBuf + 0x48), 102);
  CHECK_EQ(g.get32(kBuf + 0x40), 3 << 8);
  CHECK_EQ(g.host.out.size(), 1);
  CHECK_EQ((uint8_t) g.host.out[0], 102);                  // the tid of the child is its pid
  CHECK_EQ(g.get64(kBuf + 0x70), 0);                       // the store happened in the copy of the child
}

TEST_CASE("test_execve_from_a_second_thread_leaves_that_thread_alone_with_the_pid_as_its_tid") {
  Proc g;
  Guest second;
  second.sys(NR_gettid, {}, 19).sys(NR_getpid, {}, 20).sys(NR_futex, {kBuf, kFutexWait, 0, 0}, 21).finish();   // waits for a wake nobody can send
  const std::vector<uint8_t> file = elf_of(second.code);
  g.host.add("/prog", false, std::string(file.begin(), file.end()));
  g.host.files["/prog"].exec = true;
  Guest c;
  thread(c, 0, kStacks).sys(NR_execve, {kPath2, 0, 0}).parent().sys(NR_futex, {kBuf, kFutexWait, 0, 0}).spin();
  g.start(c);
  g.put_str(kPath2, "/prog");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(g.p)), kThreadDeadlock);       // one thread is left, and it waits
  CHECK_EQ(g.x(19), 100);
  CHECK_EQ(g.x(20), 100);
}

// kill with the number of a thread that is not the leader signals the process the thread belongs to, as a kernel does (a program that kept gettid() for
// the pid gets away with it).
TEST_CASE("test_kill_with_the_tid_of_a_thread_signals_its_process") {
  Proc g;
  Guest c;
  c.mov(10, 1ull << 9);                           // SIGUSR1 is blocked, so that it stays pending
  store(c, 10, kBuf);
  c.sys(NR_rt_sigprocmask, {0, kBuf, 0, 8});
  thread(c, 0, kStacks).sys(NR_futex, {kBuf + 0x800, kFutexWait, 0, 0}).spin().parent()
      .sys(NR_kill, {101, 0}, 19)
      .sys(NR_kill, {101, 10}, 20)
      .sys(NR_kill, {199, 0}, 22)
      .sys(NR_rt_sigpending, {kBuf + 0x100, 8}, 21)
      .finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(22), -3);                          // ESRCH: no thread has the number
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.get64(kBuf + 0x100), 1ull << 9);
}

// ---- faults as signals ----

TEST_CASE("test_a_read_of_unmapped_memory_runs_the_sigsegv_handler_which_reads_and_changes_the_context") {
  Proc g;
  Guest c;
  c.sys(NR_rt_sigaction, {11, kBuf + 0x100, 0, 8});
  c.mov(1, 0x10);
  const uint64_t at = c.here();
  c.raw({ldr(0, 1, 0), kMovX19X0}).finish();
  const std::vector<uint64_t> act = add_fault_handler(c, 0);
  g.start(c);
  g.put(kBuf + 0x100, act.data(), 32);
  const uint64_t sp = (uint64_t) g.x(31);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.get64(kRec), 11);
  CHECK_EQ(g.get64(kRec + 8), 1);                          // SEGV_MAPERR
  CHECK_EQ(g.get64(kRec + 16), 0x10);                      // si_addr
  CHECK_EQ(g.get64(kRec + 24), 0x10);                      // the fault address of the sigcontext
  CHECK_EQ(g.get64(kRec + 32), at);                        // pc is the faulting instruction
  CHECK_EQ(g.get64(kRec + 40), kEsrRecord);
  CHECK_EQ(g.get64(kRec + 48), 0x92000007);                // a data abort from EL0, a read, a translation fault
  CHECK_EQ(g.get64(kRec + 56), sp - 16 - 4688);            // the frame is on the stack of the thread
  CHECK_EQ(g.x(19), 0x77);                                 // the handler skipped the load and set x0
  CHECK_EQ(g.x(31), sp);
}

TEST_CASE("test_a_write_past_the_end_of_guest_memory_reports_a_write_fault") {
  Proc g;
  Guest c;
  c.sys(NR_rt_sigaction, {11, kBuf + 0x100, 0, 8});
  c.mov(1, kTop - 4);
  c.raw({str(0, 1, 0), kMovX19X0}).finish();               // the last four bytes exist, the next four do not
  const std::vector<uint64_t> act = add_fault_handler(c, 0);
  g.start(c);
  g.put(kBuf + 0x100, act.data(), 32);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.get64(kRec), 11);
  CHECK_EQ(g.get64(kRec + 16), kTop - 4);
  CHECK_EQ(g.get64(kRec + 48), 0x92000047);                // the write bit
  CHECK_EQ(g.x(19), 0x77);
}

TEST_CASE("test_a_fault_with_the_default_action_ends_the_process_by_its_signal") {
  Proc g;                                                  // the initial process: the message names the signal and the fault
  Guest c;
  c.mov(1, 0x10);
  c.raw({ldr(0, 1, 0)}).finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_SIGNAL);
  CHECK_EQ(g.out.signal, 11);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "the program was killed by signal 11 (data read at 0x10, pc 0x40007c)");
  Proc h;                                                  // a child: its parent reads the signal in the wait status
  Guest d;
  d.fork(19).raw({0xd42000e0u}).spin().parent().sys(NR_wait4, {~0ull, kBuf, 0, 0}, 20).finish();   // brk #7
  h.start(d, kSmallMem);
  h.run();
  CHECK_EQ(h.result, ARMU_LINUX_EXIT);
  CHECK_EQ(h.x(20), 101);
  CHECK_EQ(h.get32(kBuf), 5);                              // killed by SIGTRAP
}

TEST_CASE("test_a_fault_whose_signal_is_blocked_or_ignored_ends_the_process_all_the_same") {
  Proc g;
  Guest c;
  c.sys(NR_rt_sigaction, {11, kBuf + 0x100, 0, 8}).sys(NR_rt_sigprocmask, {0, kBuf + 0x200, 0, 8});
  c.mov(1, 0x10);
  c.raw({ldr(0, 1, 0)}).finish();
  const std::vector<uint64_t> act = add_fault_handler(c, 0);
  g.start(c);
  const uint64_t segv = 1 << 10;
  g.put(kBuf + 0x100, act.data(), 32);
  g.put(kBuf + 0x200, &segv, 8);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_SIGNAL);
  CHECK_EQ(g.out.signal, 11);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "the program was killed by signal 11 (data read at 0x10, pc 0x4000b4)");
  CHECK_EQ(g.get64(kRec), 0);                              // the handler did not run
  Proc h;
  Guest d;
  d.sys(NR_rt_sigaction, {7, kBuf + 0x100, 0, 8});
  d.mov(1, kBuf + 1);
  d.raw({0xc85f7c20u}).finish();                           // ldxr x0, [x1]
  h.start(d);
  const uint64_t ignore[4] = {1, 0, 0, 0};
  h.put(kBuf + 0x100, ignore, 32);
  h.run();
  CHECK_EQ(h.result, ARMU_LINUX_SIGNAL);
  CHECK_EQ(h.out.signal, 7);
  CHECK_EQ(std::string(armu_linux_message(h.p)), "the program was killed by signal 7 (unaligned exclusive, atomic or acquire/release access at 0x801001, pc 0x40009c)");
}

TEST_CASE("test_an_unaligned_exclusive_load_runs_the_sigbus_handler") {
  Proc g;
  Guest c;
  c.sys(NR_rt_sigaction, {7, kBuf + 0x100, 0, 8});
  c.mov(1, kBuf + 1);
  const uint64_t at = c.here();
  c.raw({0xc85f7c20u, kMovX19X0}).finish();                // ldxr x0, [x1]
  const std::vector<uint64_t> act = add_fault_handler(c, 0);
  g.start(c);
  g.put(kBuf + 0x100, act.data(), 32);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.get64(kRec), 7);
  CHECK_EQ(g.get64(kRec + 8), 1);                          // BUS_ADRALN
  CHECK_EQ(g.get64(kRec + 16), kBuf + 1);
  CHECK_EQ(g.get64(kRec + 32), at);
  CHECK_EQ(g.get64(kRec + 48), 0x92000021);                // a data abort from EL0, an alignment fault
  CHECK_EQ(g.x(19), 0x77);
}

TEST_CASE("test_brk_runs_the_sigtrap_handler_and_an_undefined_instruction_the_sigill_handler") {
  Proc g;
  Guest c;
  c.sys(NR_rt_sigaction, {5, kBuf + 0x100, 0, 8}).sys(NR_rt_sigaction, {4, kBuf + 0x100, 0, 8});
  const uint64_t brk = c.here();
  c.raw({0xd42000e0u, kMovX19X0});                         // brk #7
  c.mov(9, kRec);
  c.raw({ldr(20, 9, 0), ldr(21, 9, 8), ldr(22, 9, 16), ldr(23, 9, 40)});   // what the handler saw of the brk
  const uint64_t udf = c.here();
  c.raw({0x00000000u, 0xaa0003f8u});                       // udf #0; mov x24, x0
  const uint64_t unallocated = c.here();
  c.raw({0x02000000u, 0xaa0003f9u}).finish();              // a word no instruction owns; mov x25, x0
  const std::vector<uint64_t> act = add_fault_handler(c, 0);
  g.start(c);
  g.put(kBuf + 0x100, act.data(), 32);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0x77);
  CHECK_EQ(g.x(20), 5);
  CHECK_EQ(g.x(21), 1);                                    // TRAP_BRKPT
  CHECK_EQ(g.x(22), brk);                                  // si_addr is the instruction
  CHECK_EQ(g.x(23), 0);                                    // no esr record: the reserved area ends after the fpsimd record
  CHECK_EQ(g.x(24), 0x77);
  CHECK_EQ(g.x(25), 0x77);
  CHECK_EQ(g.get64(kRec), 4);
  CHECK_EQ(g.get64(kRec + 8), 1);                          // ILL_ILLOPC
  CHECK_EQ(g.get64(kRec + 16), unallocated);
  CHECK_EQ(g.get64(kRec + 24), 0);                         // no data address: the sigcontext says 0
  CHECK_EQ(g.get64(kRec + 32), unallocated);
  CHECK_EQ(g.get64(kRec + 48), 0x02000000);                // the esr record: exception class 0 with IL
  CHECK_EQ(udf + 8, unallocated);
}

TEST_CASE("test_an_undefined_instruction_ends_the_process_by_sigill_and_so_does_one_of_a_feature_the_core_lacks") {
  Proc g;
  Guest c;
  c.raw({0x00000000u}).finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_SIGNAL);
  CHECK_EQ(g.out.signal, 4);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "the program was killed by signal 4 (UDF (permanently undefined) (0x00000000) at pc 0x400078)");
  Proc h;                                                  // an instruction of FEAT_PAuth, which the engine does not report, with no handler: killed by SIGILL, the word and pc in the reason
  Guest d;
  d.raw({0xdac10000u}).finish();                           // pacia x0, x0
  h.start(d);
  h.run();
  CHECK_EQ(h.result, ARMU_LINUX_SIGNAL);
  CHECK_EQ(h.out.signal, 4);
  CHECK_EQ(std::string(armu_linux_message(h.p)), "the program was killed by signal 4 (outside the feature list of the core (0xdac10000) at pc 0x400078)");
}

TEST_CASE("test_an_instruction_of_a_feature_the_core_lacks_runs_the_sigill_handler_as_on_a_cpu_without_it") {
  Proc h;
  Guest d;
  d.sys(NR_rt_sigaction, {4, kBuf + 0x100, 0, 8});
  const uint64_t at = d.here();
  d.raw({0xdac10000u, kMovX19X0}).finish();                // pacia x0, x0; mov x19, x0 (the handler sets x0)
  const std::vector<uint64_t> act = add_fault_handler(d, 0);
  h.start(d);
  h.put(kBuf + 0x100, act.data(), 32);
  h.run();
  CHECK_EQ(h.result, ARMU_LINUX_EXIT);
  CHECK_EQ(h.get64(kRec), 4);
  CHECK_EQ(h.get64(kRec + 8), 1);                          // ILL_ILLOPC
  CHECK_EQ(h.get64(kRec + 16), at);                        // si_addr is the instruction
  CHECK_EQ(h.get64(kRec + 32), at);
  CHECK_EQ(h.x(19), 0x77);                                 // the handler moved pc past the instruction
}

TEST_CASE("test_a_reserved_form_of_an_instruction_the_core_has_runs_the_sigill_handler") {
  Proc h;
  Guest d;
  d.sys(NR_rt_sigaction, {4, kBuf + 0x100, 0, 8});
  const uint64_t at = d.here();
  d.raw({0x0e009442u, kMovX19X0}).finish();                // sdot with the size field of bytes: a reserved encoding, undefined on every CPU
  const std::vector<uint64_t> act = add_fault_handler(d, 0);
  h.start(d);
  h.put(kBuf + 0x100, act.data(), 32);
  h.run();
  CHECK_EQ(h.result, ARMU_LINUX_EXIT);
  CHECK_EQ(h.get64(kRec), 4);
  CHECK_EQ(h.get64(kRec + 8), 1);                          // ILL_ILLOPC
  CHECK_EQ(h.get64(kRec + 16), at);
  CHECK_EQ(h.x(19), 0x77);                                 // the handler moved pc past the instruction
}

TEST_CASE("test_a_fault_is_delivered_to_the_thread_that_faulted") {
  Proc g;
  Guest c;
  c.sys(NR_rt_sigaction, {11, kBuf + 0x100, 0, 8});
  thread(c, 0, kStacks, kBuf + 0x80);
  c.mov(1, 0x10);
  c.raw({ldr(0, 1, 0)});
  store(c, 0, kBuf + 0x88);
  c.sys(NR_exit, {0}).parent().sys(NR_futex, {kBuf + 0x80, kFutexWait, 101, 0}, 19).finish();
  const std::vector<uint64_t> act = add_fault_handler(c, 0);
  g.start(c, kMemSize, kWords);
  g.put(kBuf + 0x100, act.data(), 32);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.get64(kRec + 56), kStacks - 16 - 4688);       // the handler ran on the stack of the second thread
  CHECK_EQ(g.get64(kBuf + 0x88), 0x77);
  CHECK_EQ(g.x(19), 0);
}

TEST_CASE("test_a_handler_with_sa_onstack_runs_on_the_alternate_stack_when_the_stack_is_gone") {
  Proc g;
  Guest c;
  c.sys(NR_sigaltstack, {kBuf + 0x500, 0}, 19)
      .sys(NR_rt_sigaction, {11, kBuf + 0x100, 0, 8})
      .sys(NR_sigaltstack, {0, kBuf + 0x540}, 20)
      .raw({0xd2800001u, 0x9100003fu, ldr(0, 1, 0), kMovX19X0})   // mov x1, #0; mov sp, x1; ldr x0, [x1]
      .raw({0x910003f5u})                                         // mov x21, sp
      .finish();
  const std::vector<uint64_t> act = add_fault_handler(c, kSaOnstack);
  g.start(c, kMemSize, kWide);
  const uint64_t stack[3] = {kAlt, 0, 0x4000};
  g.put(kBuf + 0x500, stack, 24);
  g.put(kBuf + 0x100, act.data(), 32);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0x77);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), 0);                                    // sp of the interrupted code came back
  CHECK_EQ(g.get64(kBuf + 0x540), kAlt);
  CHECK_EQ(g.get32(kBuf + 0x548), 0);
  CHECK_EQ(g.get64(kBuf + 0x550), 0x4000);
  CHECK_EQ(g.get64(kRec + 56), kAlt + 0x4000 - 16 - 4688); // the frame is at the top of the alternate stack
  CHECK_EQ(g.get64(kRec + 64), kAlt);                      // uc_stack
}

TEST_CASE("test_sigaltstack_reports_the_stack_in_use_and_refuses_to_change_it_from_its_handler") {
  Proc g;
  Guest c;
  c.sys(NR_sigaltstack, {kBuf + 0x500, 0})
      .sys(NR_rt_sigaction, {10, kBuf + 0x100, 0, 8})
      .sys(NR_kill, {100, 10})
      .sys(NR_sigaltstack, {0, kBuf + 0x5a0}, 19)
      .finish();
  const uint64_t handler = c.here();
  c.sys(NR_sigaltstack, {0, kBuf + 0x560}).sys(NR_sigaltstack, {kBuf + 0x500, 0});
  store(c, 0, kBuf + 0x580);
  c.raw({kRet});
  const std::vector<uint64_t> act = action(c, handler, kSaOnstack);
  g.start(c, kMemSize, kWide);
  const uint64_t stack[3] = {kAlt, 0, 0x4000};
  g.put(kBuf + 0x500, stack, 24);
  g.put(kBuf + 0x100, act.data(), 32);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.get64(kBuf + 0x580), -kEperm);
  CHECK_EQ(g.get32(kBuf + 0x568), 1);                      // SS_ONSTACK inside the handler
  CHECK_EQ(g.get32(kBuf + 0x5a8), 0);                      // and not after it
  CHECK_EQ(g.get64(kBuf + 0x5a0), kAlt);
}

TEST_CASE("sigaltstack_autodisarm_is_disabled_in_the_handler_and_restored_by_sigreturn") {
  Proc g;
  Guest c;
  c.sys(NR_sigaltstack, {kBuf + 0x500, 0})
      .sys(NR_rt_sigaction, {10, kBuf + 0x100, 0, 8})
      .sys(NR_kill, {100, 10}).sys(NR_sigaltstack, {0, kBuf + 0x5a0}).finish();
  const uint64_t handler = c.here();
  c.sys(NR_sigaltstack, {0, kBuf + 0x560}).raw({kRet});
  const auto act = action(c, handler, kSaOnstack);
  g.start(c, kMemSize, kWide);
  const uint64_t stack[3] = {kAlt, 1ull << 31, 0x4000};
  g.put(kBuf + 0x500, stack, sizeof stack);
  g.put(kBuf + 0x100, act.data(), 32);
  g.run();
  REQUIRE_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.get32(kBuf + 0x568), 2);
  CHECK_EQ(g.get32(kBuf + 0x5a8), 1u << 31);
  CHECK_EQ(g.get64(kBuf + 0x5a0), kAlt);
  CHECK_EQ(g.get64(kBuf + 0x5b0), 0x4000);
}

TEST_CASE("test_sigaltstack_checks_its_pointers_its_size_and_its_flags") {
  Proc g;
  Guest c;
  c.sys(NR_sigaltstack, {kTop - 8, 0}, 19)
      .sys(NR_sigaltstack, {kBuf + 0x500, 0}, 20)          // 5119 bytes: below the minimum
      .sys(NR_sigaltstack, {kBuf + 0x520, 0}, 21)          // an unknown flag
      .sys(NR_sigaltstack, {0, kTop - 8}, 22)
      .sys(NR_sigaltstack, {kBuf + 0x540, 0}, 23)          // SS_DISABLE
      .sys(NR_sigaltstack, {0, kBuf + 0x580}, 24)
      .sys(NR_sigaltstack, {kBuf + 0x560, 0}, 25)          // SS_AUTODISARM
      .finish();
  g.start(c);
  const uint64_t small[3] = {kAlt, 0, 5119}, flag[3] = {kAlt, 4, 0x4000}, off[3] = {kAlt, 2, 0}, disarm[3] = {kAlt, 1ull << 31, 0x4000};
  g.put(kBuf + 0x500, small, 24); g.put(kBuf + 0x520, flag, 24); g.put(kBuf + 0x540, off, 24); g.put(kBuf + 0x560, disarm, 24);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(25), 0);
  CHECK_EQ(g.x(19), -kEfault);
  CHECK_EQ(g.x(20), -kEnomem);
  CHECK_EQ(g.x(21), -kEinval);
  CHECK_EQ(g.x(22), -kEfault);
  CHECK_EQ(g.x(23), 0);
  CHECK_EQ(g.x(24), 0);
  CHECK_EQ(g.get32(kBuf + 0x588), 2);                      // SS_DISABLE
}

TEST_CASE("test_an_alternate_stack_outside_guest_memory_or_that_wraps_ends_the_process_as_sigsegv") {
  const uint64_t stacks[2][3] = {{0x1000, 0, 0x2000}, {~0ull - 0x100, 0, 0x2000}};
  for (const auto &stack : stacks) {
    Proc g;
    Guest c;
    c.sys(NR_sigaltstack, {kBuf + 0x500, 0}, 19).sys(NR_rt_sigaction, {10, kBuf + 0x100, 0, 8}).sys(NR_kill, {100, 10}).finish();
    const std::vector<uint64_t> act = add_handler(c, kSaOnstack);
    g.start(c);
    g.put(kBuf + 0x500, stack, 24);
    g.put(kBuf + 0x100, act.data(), 32);
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_SIGNAL);
    CHECK_EQ(g.out.signal, 11);
    CHECK_EQ(std::string(armu_linux_message(g.p)), "the program was killed by signal 11");
    CHECK_EQ(g.x(19), 0);
  }
}

TEST_CASE("test_a_handler_with_sa_resethand_runs_once") {
  Proc g;
  Guest c;
  c.sys(NR_rt_sigaction, {10, kBuf + 0x100, 0, 8})
      .sys(NR_kill, {100, 10})
      .sys(NR_rt_sigaction, {10, 0, kBuf + 0x200, 8}, 19)
      .sys(NR_kill, {100, 10})
      .finish();
  const std::vector<uint64_t> act = add_handler(c, kSaResethand);
  g.start(c);
  g.put(kBuf + 0x100, act.data(), 32);
  g.put(kBuf + 0x200, act.data(), 8);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_SIGNAL);
  CHECK_EQ(g.out.signal, 10);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "the program was killed by signal 10");
  CHECK_EQ(g.get64(kBuf + 0x300), 10);                     // the handler ran for the first signal
  CHECK_EQ(g.get64(kBuf + 0x200), 0);                      // and the action is the default again
}

TEST_CASE("test_a_handler_that_interrupts_wait4_runs_its_first_system_call_once") {
  Proc g;
  Guest c;
  const size_t over = c.code.size();
  c.raw({0x14000000u});                                    // b over the handler
  const uint64_t handler = c.here();
  c.sys(NR_write, {1, kBuf + 0x200, 1}).raw({kRet});
  const std::vector<uint64_t> act = action(c, handler, 0);
  c.code[over] |= (uint32_t) (c.code.size() - over);
  c.sys(NR_rt_sigaction, {10, kBuf + 0x100, 0, 8})
      .fork()
      .sys(NR_sched_yield, {})
      .sys(NR_sched_yield, {})
      .sys(NR_sched_yield, {})
      .sys(NR_sched_yield, {})
      .sys(NR_sched_yield, {})
      .sys(NR_sched_yield, {})
      .sys(NR_kill, {100, 10})                             // the parent waits and the child is still alive: the next try of wait4 meets the signal
      .sys(NR_sched_yield, {})
      .sys(NR_sched_yield, {})
      .sys(NR_exit_group, {0})
      .parent()
      .sys(NR_wait4, {~0ull, 0, 0, 0}, 19)
      .sys(NR_wait4, {~0ull, 0, 0, 0}, 20)
      .finish();
  g.start(c);
  g.put(kBuf + 0x100, act.data(), 32);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.host.out.size(), 1);                          // one write by the handler
  CHECK_EQ(g.x(19), -4);                                   // EINTR: the handler ran in the wait
  CHECK_EQ(g.x(20), 101);                                  // the child is reaped once
}

TEST_CASE("test_a_branch_to_a_misaligned_pc_runs_the_sigbus_handler_with_no_data_address") {
  Proc g;
  Guest c;
  c.sys(NR_rt_sigaction, {7, kBuf + 0x100, 0, 8});
  c.mov(1, kBuf + 2);
  c.raw({0xd61f0020u});                                    // br x1
  // The handler cannot resume at a pc it does not own: it stores what it saw and ends the process.
  const uint64_t handler = c.here();
  c.mov(9, kRec);
  c.raw({str(0, 9, 0), ldrw(10, 1, 8), str(10, 9, 8), ldr(10, 1, 16), str(10, 9, 16), ldr(10, 2, 176), str(10, 9, 24), ldr(10, 2, 992), str(10, 9, 40), ldr(10, 2, 1000), str(10, 9, 48)});
  c.sys(NR_exit_group, {0});
  const std::vector<uint64_t> act = action(c, handler, kSaSiginfo);
  g.start(c);
  g.put(kBuf + 0x100, act.data(), 32);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.get64(kRec), 7);
  CHECK_EQ(g.get64(kRec + 8), 1);                          // BUS_ADRALN
  CHECK_EQ(g.get64(kRec + 16), kBuf + 2);                  // si_addr is the target
  CHECK_EQ(g.get64(kRec + 24), 0);                         // the sigcontext has no data address
  CHECK_EQ(g.get64(kRec + 48), 0x8a000000);                // an instruction-class alignment fault
}

TEST_CASE("test_a_store_exclusive_fails_after_another_thread_of_the_process_had_the_turn") {
  Proc g;
  Guest c;
  // The second thread changes the word and stores the old value back, then sets a flag. The first thread has loaded the word exclusively and
  // spins until its slice ends, so the other thread runs between its load and its store with no system call of the first one in between.
  thread(c, 0, kStacks);
  c.mov(9, kBuf + 0x200);
  c.mov(10, 5);
  c.raw({str(10, 9, 0), str(31, 9, 0)});                   // str x10, [x9]; str xzr, [x9]
  c.mov(10, 1);
  c.raw({str(10, 9, 8)});
  c.sys(NR_exit, {0}).parent();
  c.mov(9, kBuf + 0x200);
  c.mov(3, 9);
  c.raw({0xc85f7d21u,                                      // ldxr x1, [x9]
         ldr(10, 9, 8), 0xb4ffffeau,                       // ldr x10, [x9, #8]; cbz x10, the ldr
         0xc8027d23u,                                      // stxr w2, x3, [x9]
         0xaa0203e0u});                                    // mov x0, x2
  c.mov(8, NR_exit_group);
  c.raw({0xd4000001u});
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.status, 1);                                   // the store failed, as after a thread switch of a kernel
  CHECK_EQ(g.get64(kBuf + 0x200), 0);
}

// A waiter that FUTEX_REQUEUE moves joins the end of the queue of the word it goes to, behind the threads that wait there already.
TEST_CASE("test_a_requeued_waiter_wakes_after_the_threads_that_waited_on_the_target_before_it") {
  Proc g;
  Guest c;
  for (uint64_t i = 0; i < 2; i++) {
    thread(c, 0, kStacks + i * 0x10000);
    c.sys(NR_futex, {kBuf + 8 * i, kFutexWait, 0, 0}).sys(NR_write, {1, kBuf + 0x100 + i, 1}).sys(NR_exit, {0}).parent();
  }
  c.sys(NR_sched_yield, {})
      .sys(NR_futex, {kBuf, kFutexRequeue, 0, 1, kBuf + 8, 0}, 19)   // wakes none, moves the first thread to the word of the second
      .sys(NR_futex, {kBuf + 8, kFutexWake, 1}, 20)
      .sys(NR_sched_yield, {})
      .sys(NR_write, {1, kBuf + 0x103, 1})
      .sys(NR_futex, {kBuf + 8, kFutexWake, 1}, 21)
      .sys(NR_sched_yield, {})
      .finish();
  g.start(c);
  g.put_str(kBuf + 0x100, "123-");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(std::string(g.host.out.c_str()), "2-1");
  CHECK_EQ(g.x(19), 1);
  CHECK_EQ(g.x(20), 1);
  CHECK_EQ(g.x(21), 1);
}

// A thread that reads the counter of the processor in a loop faults at every read, and the layer answers each fault in place. The faults count
// towards its slice, so the thread that would end the loop gets its turn.
TEST_CASE("test_a_thread_that_reads_the_counter_in_a_loop_loses_its_turn") {
  Proc g;
  Guest c;
  thread(c, 0, kStacks);
  c.mov(9, kBuf + 0x200);
  c.mov(10, 1);
  c.raw({str(10, 9, 8)});
  c.sys(NR_exit, {0}).parent();
  c.mov(9, kBuf + 0x200);
  c.raw({0xd53be04bu,                                      // mrs x11, cntvct_el0
         ldr(10, 9, 8), 0xb4ffffcau});                     // ldr x10, [x9, #8]; cbz x10, the mrs
  c.finish();
  g.start(c);
  g.step(400000000);    // a budget, so that a loop that never ends fails the test and does not hang it
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.get64(kBuf + 0x208), 1);
}

// The count of turns that ended waiting decides when the run stops as a deadlock: it starts again from none whenever something may have changed
// for the threads that waited before. A count that is not restarted adds a turn that was taken before the change to those taken after it.

TEST_CASE("test_a_thread_woken_by_an_exit_is_not_a_deadlock_because_of_the_waits_counted_before_it") {
  Proc g;
  Guest c;
  thread(c, 0, kStacks, kBuf).sys(NR_exit, {0}).parent();                                         // 101: its exit clears kBuf and wakes the waiter
  thread(c, 0, kStacks + 0x10000).sys(NR_futex, {kBuf + 8, kFutexWait, 0, 0}).spin().parent();    // 102 waits for ever
  c.sys(NR_futex, {kBuf, kFutexWait, 101, 0}).finish();
  g.start(c, kMemSize, kWords);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
}

TEST_CASE("test_a_thread_that_computes_for_longer_than_a_slice_keeps_a_waiting_thread_from_being_a_deadlock") {
  Proc g;
  Guest c;
  thread(c, 0, kStacks).mov(9, 3000000);
  const size_t loop = c.code.size();
  c.raw({0xf1000529u});                                                                            // subs x9, x9, #1
  c.raw({0x54000001u | ((uint32_t) (loop - c.code.size()) & 0x7ffff) << 5});                       // b.ne loop
  c.sys(NR_futex, {kBuf, kFutexWake, 1}).sys(NR_exit, {0}).parent();
  c.sys(NR_futex, {kBuf, kFutexWait, 0, 0}).finish();
  g.start(c, kMemSize, kWords);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
}

TEST_CASE("test_threads_that_wait_in_turns_are_a_deadlock_the_turn_after_the_last_one_waited") {
  Proc g;
  Guest c;
  thread(c, 0, kStacks).sys(NR_futex, {kBuf, kFutexWait, 0, 0}).spin().parent();
  thread(c, 0, kStacks + 0x10000).sys(NR_futex, {kBuf + 8, kFutexWait, 0, 0}).spin().parent();
  c.sys(NR_sched_yield, {}).sys(NR_futex, {kBuf + 16, kFutexWake, 1}).sys(NR_futex, {kBuf + 24, kFutexWait, 0, 0}).finish();   // the others wait first, then this thread makes a call and waits
  g.start(c, kMemSize, kWords);
  for (int i = 0; i < 50; i++) {                                                                   // a budget: a run that never stops fails the test and does not hang it
    g.step(100000);
    if (g.result != ARMU_LINUX_YIELD) break;
  }
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(g.p)), kThreadDeadlock);
}

// A step with a budget returns when the budget is used up, and the turn of a parked thread is charged: with every thread asleep and a host that does
// not sleep, a step of the smallest budget returns after one turn, not after the turns of all the threads.
TEST_CASE("test_the_turn_of_a_parked_thread_is_charged_to_the_budget") {
  Proc g;
  g.host.sleep_again = true;
  Guest c;
  thread(c, 0, kStacks).sys(NR_nanosleep, {kBuf, 0}).sys(NR_exit, {0}).parent();
  c.sys(NR_nanosleep, {kBuf, 0}).finish();
  g.start(c, kMemSize, kWords);
  const uint64_t nap[2] = {10, 0};
  g.put(kBuf, nap, 16);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_WAIT);                      // both asleep, and the host does not sleep
  g.step(1);
  CHECK_EQ(g.result, ARMU_LINUX_YIELD);
}
