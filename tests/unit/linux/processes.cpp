// Tests of the calls of the group processes (processes, threads, scheduling and handles; crates/linux/src/calls/processes.rs and handles_state.rs).
// The tests use the host table, assembler and process fixture of linux_fixture.h.
#include "../linux_fixture.h"
#include "dynamic.h"
#include "threads.h"

namespace {

// One call with the arguments given and the stop the layer makes at it: the oracle shows what the kernel answers, and cannot show what the layer refuses.
void stops_at(uint64_t nr, std::initializer_list<uint64_t> args, uint32_t word, const char *message, bool path = false) {
  Proc g;
  Guest c;
  c.sys(nr, args, 0).finish();
  g.start(c);
  g.put(kBuf, &word, 4);
  if (path) g.put_str(kPath, "bin/x");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(g.p)), message);
}

// Keep the children as zombies so the test needs only two address spaces at a time.
TEST_CASE("test_fork_and_thread_creation_share_the_limit_including_unreaped_children") {
  Proc g;
  Guest c;
  c.mov(22, 1023);
  const size_t loop = c.code.size();
  c.fork(0, 0x4111).finish().parent();  // vfork
  c.raw({0xf10006d6});                  // subs x22, x22, #1
  c.code.push_back(0x54000001u | ((uint32_t) (loop - c.code.size()) & 0x7ffffu) << 5);  // b.ne loop
  c.mov(22, 512);
  const size_t threads = c.code.size();
  thread(c, 18, kStacks).sys(NR_futex, {kBuf, kFutexWait, 0, 0}).spin().parent();
  c.raw({0xf10006d6});
  c.code.push_back(0x54000001u | ((uint32_t) (threads - c.code.size()) & 0x7ffffu) << 5);
  thread(c, 23, kStacks).sys(NR_exit, {0}).parent();
  c.fork(19).sys(NR_exit_group, {0}).parent()
      .sys(NR_wait4, {~0ull, kBuf, 0, 0}, 20)
      .fork(21).sys(NR_exit_group, {0}).parent()
      .finish();
  g.start(c, kSmallMem);
  g.run();
  REQUIRE_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(18), 100 + 1535);
  CHECK_EQ(g.x(23), -kEagain);
  CHECK_EQ(g.x(19), -11);                                                    // EAGAIN
  CHECK_LE(1, g.x(20));                                                       // the child that was waited for
  CHECK_LE(1, g.x(21));                                                       // its place is free again
}

TEST_CASE("test_fork_charges_mapping_and_descriptor_copies_and_releases_them_at_exit") {
  enum Copy { Descriptors, Mappings, Groups };
  for (Copy copy : {Descriptors, Mappings, Groups}) {
    CAPTURE(copy);
    Proc g;
    Guest c;
    // Leave one page of the run's budget, enough for a small fork.
    constexpr uint64_t chunk = 4 << 20;
    c.sys(NR_memfd_create, {kPath, 0}, 19);
    for (int i = 0; i < 4; ++i)
      c.sys(NR_pwrite64, {3, kBuf, i == 3 ? chunk - 4096 : chunk, i * chunk}, 20);
    if (copy == Descriptors) {
      c.sys(NR_dup3, {1, 1023, 0}, 21);
    } else if (copy == Mappings) {
      for (int i = 0; i < 64; ++i)
        c.sys(NR_mmap, {0xd10000ull + i * 8192, 4096, 3, 0x32, ~0ull, 0}, 21);
    } else {
      c.sys(NR_setgroups, {768, kBuf}, 21);
    }
    c.fork(22).finish().parent()
        .sys(NR_wait4, {~0ull, 0, 1, 0}, 23)
        .sys(NR_setgroups, {0, 0})
        .sys(NR_pwrite64, {3, kBuf, 4096, kSmallMem - 4096}, 24)
        .sys(NR_ftruncate, {3, 0})
        .fork(25).finish().parent()
        .sys(NR_wait4, {~0ull, 0, 0, 0}, 26);
    for (int i = 0; i < 4; ++i)
      c.sys(NR_pwrite64, {3, kBuf, chunk, i * chunk}, 27);
    c.finish();
    g.start(c, kSmallMem, 9 << 20);
    g.put_str(kPath, "m");
    g.run();
    REQUIRE_EQ(g.result, ARMU_LINUX_EXIT);
    REQUIRE_EQ(g.x(19), 3);
    REQUIRE_EQ(g.x(20), chunk - 4096);
    REQUIRE_EQ(g.x(21), copy == Descriptors ? 1023 : copy == Mappings ? 0xd10000 + 63 * 8192 : 0);
    CHECK_EQ(g.x(22), -kEnomem);
    CHECK_EQ(g.x(23), -kEchild);
    CHECK_EQ(g.x(24), 4096);
    CHECK_EQ(g.x(25), 101);
    CHECK_EQ(g.x(26), 101);
    CHECK_EQ(g.x(27), chunk);
  }
}

// One call with the arguments given, and its result.
int64_t answer(uint64_t nr, std::initializer_list<uint64_t> args, uint32_t word = 0) {
  Proc g;
  Guest c;
  c.sys(nr, args, 20).finish();
  g.start(c);
  g.put(kBuf, &word, 4);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  return g.x(20);
}

TEST_CASE("test_sched_setscheduler_to_a_policy_that_needs_privilege_or_would_not_be_kept_is_eperm") {
  CHECK_EQ(answer(NR_sched_setscheduler, {0, 1, kBuf}, 5), -1);            // FIFO, priority 5
  CHECK_EQ(answer(NR_sched_setscheduler, {0, 3, kBuf}), -1);               // BATCH
  CHECK_EQ(answer(NR_sched_setscheduler, {0, 0x40000000, kBuf}), -1);      // SCHED_RESET_ON_FORK
  CHECK_EQ(answer(NR_sched_setscheduler, {1, 0, kBuf}), -3);               // pid 1 is no thread of the run
}

// Policy 7 is SCHED_EXT, which only a kernel built with sched_ext has: the layer is a kernel without it, so the policy does not exist.
TEST_CASE("test_sched_setscheduler_to_policy_7_is_einval") {
  Proc g;
  Guest c;
  c.sys(NR_sched_setscheduler, {0, 7, kBuf}, 20).finish();
  g.start(c);
  const uint32_t priority = 0;
  g.put(kBuf, &priority, 4);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), -kEinval);
}

TEST_CASE("test_sched_setattr_to_what_would_not_be_kept_is_eperm") {
  struct { uint32_t size, policy; uint64_t flags; int32_t nice; uint32_t priority; uint64_t rest[4]; } attr = {56, 0, 0, 0, 0, {}};
  auto run = [&] {
    Proc g;
    Guest c;
    c.sys(NR_sched_setattr, {0, kBuf, 0}, 20).finish();
    g.start(c);
    g.put(kBuf, &attr, sizeof attr);
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    return g.x(20);
  };
  attr.nice = 5;
  CHECK_EQ(run(), -1);
  attr.nice = 0;
  attr.flags = 1;   // SCHED_FLAG_RESET_ON_FORK
  CHECK_EQ(run(), -1);
  attr.flags = 0;
  attr.policy = 2;
  attr.priority = 3;
  CHECK_EQ(run(), -1);
}

TEST_CASE("test_ioprio_of_another_value_is_eperm_and_of_no_process_esrch") {
  CHECK_EQ(answer(NR_ioprio_set, {1, 0, (2 << 13) | 4}), -1);
  CHECK_EQ(answer(NR_ioprio_set, {3, 0, 3 << 13}), -1);
  CHECK_EQ(answer(NR_ioprio_set, {1, 1, 0}), -3);
  CHECK_EQ(answer(NR_ioprio_get, {2, 7, 0}), -3);
}

TEST_CASE("test_calls_about_another_thread_or_no_process_answer_an_errno") {
  CHECK_EQ(answer(NR_get_robust_list, {1, kBuf, kBuf + 8}), -3);
  CHECK_EQ(answer(NR_sched_getattr, {1, kBuf, 56, 0}), -3);
  CHECK_EQ(answer(NR_sched_setaffinity, {1, 8, kBuf}, 1), -3);
  CHECK_EQ(answer(NR_sched_rr_get_interval, {1, kBuf}), -3);
}

// A child of a subreaper's child stays a descendant it can wait for.
TEST_CASE("test_a_child_subreaper_waits_for_the_orphans_of_its_descendants") {
  Proc g;
  Guest c;
  c.sys(NR_prctl, {36, 1, 0, 0, 0}, 19)
      .fork()
      .fork()
      .sys(NR_exit_group, {7})
      .parent()
      .sys(NR_exit_group, {3})
      .parent()
      .sys(NR_wait4, {~0ull, kBuf, 0, 0}, 0)
      .sys(NR_wait4, {~0ull, kBuf + 4, 0, 0}, 0)
      .sys(NR_wait4, {~0ull, kBuf + 8, 0, 0}, 20)
      .finish();
  g.start(c, kSmallMem);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.get32(kBuf) + g.get32(kBuf + 4), (7 + 3) << 8);
  CHECK_EQ(g.x(20), -10);
}

TEST_CASE("test_execveat_stops_on_flags_and_directories_it_does_not_resolve") {
  stops_at(NR_execveat, {1, kPath, 0, 0, 0x1000}, 0, "unimplemented execveat of a descriptor whose file has no path");
  stops_at(NR_execveat, {kAtFdcwd, kPath, 0, 0, 0x100}, 0, "unimplemented execveat flags 0x100 (AT_SYMLINK_NOFOLLOW)");
}

TEST_CASE("test_sched_and_affinity_answer_for_the_one_cpu") {
  Proc g;
  Guest c;
  c.sys(NR_sched_setaffinity, {0, 8, kBuf}, 19)         // cpu 0 and a cpu that is not there
      .sys(NR_sched_setaffinity, {0, 8, kBuf + 8}, 20)  // only a cpu that is not there
      .sys(NR_sched_setaffinity, {0, 1ull << 32, kBuf}, 21)   // the size is an unsigned int: 0
      .sys(NR_sched_setaffinity, {~0ull, 8, kBuf}, 22)  // a negative pid
      .sys(NR_getcpu, {kBuf + 16, kBuf + 20, 0}, 23)
      .finish();
  g.start(c);
  const uint64_t two[2] = {3, 2};
  g.put(kBuf, two, 16);
  const uint32_t ones = ~0u;
  g.put(kBuf + 16, &ones, 4);
  g.put(kBuf + 20, &ones, 4);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), -kEinval);
  CHECK_EQ(g.x(21), -kEinval);
  CHECK_EQ(g.x(22), -3);
  CHECK_EQ(g.x(23), 0);
  CHECK_EQ(g.get32(kBuf + 16), 0);
  CHECK_EQ(g.get32(kBuf + 20), 0);
}

TEST_CASE("test_sched_getattr_refuses_a_size_above_a_page") {
  Proc g;
  Guest c;
  c.sys(NR_sched_getattr, {0, kBuf, 4096, 0}, 19).sys(NR_sched_getattr, {0, kBuf, 8192, 0}, 20).finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), -kEinval);
}

TEST_CASE("clone_requires_shared_memory_to_share_signal_handlers") {
  Proc g;
  Guest c;
  c.sys(NR_clone, {0x811, 0}, 19).finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEinval);
}

TEST_CASE("sched_getaffinity_of_a_missing_task_returns_esrch") {
  Proc g;
  Guest c;
  c.sys(NR_sched_getaffinity, {~0ull, 8, kBuf}, 19).finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEsrch);
}

TEST_CASE("clone3_rejects_invalid_flags_and_stacks") {
  Proc g;
  Guest c;
  c.sys(NR_clone3, {kBuf, 64}, 19);
  c.forks.push_back(c.code.size());
  c.code.push_back(0xb5000000u);    // cbnz x0, parent
  c.sys(NR_exit, {0}).parent();
  c.sys(NR_sched_yield, {}).finish();
  g.start(c);
  // clone_args: flags, pidfd, child_tid, parent_tid, exit_signal, stack, stack_size, tls
  uint64_t args[8] = {0x10f00, 0, 0, 0, 0, 0x900000 - 0x10000, 0x10000, 0};
  SUBCASE("thread with an exit signal") { args[4] = 17; }
  SUBCASE("CLONE_DETACHED") { args[0] |= 0x400000; }
  SUBCASE("stack wraps") {
    args[5] = ~0ull;
    args[6] = 1;
  }
  g.put(kBuf, args, sizeof args);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEinval);
}

// A program that armu_linux_exec refused after the loader wrote into the block leaves nothing for the next one: its stack is zero where the refused file
// wrote (an image that reaches into the stack range is refused after it is loaded).
TEST_CASE("test_a_refused_program_leaves_none_of_its_bytes_in_the_stack_of_the_next") {
  Proc g;
  Guest done;
  done.sys(NR_exit_group, {0});
  std::vector<uint8_t> bad = elf_of(done.code);
  const uint64_t at = kStackLo, entry = kStackLo + 0x78;
  memcpy(bad.data() + 80, &at, 8);    // p_vaddr and p_paddr
  memcpy(bad.data() + 88, &at, 8);
  memcpy(bad.data() + 24, &entry, 8); // e_entry
  const armu_linux_config cfg = config_for(&g.table);
  REQUIRE_EQ(armu_linux_new(&cfg, &g.p), ARMU_OK);
  const char *argv[] = {"guest", nullptr};
  CHECK_EQ(armu_linux_exec(g.p, bad.data(), bad.size(), argv, argv + 1) != ARMU_OK, true);
  const std::vector<uint8_t> good = elf_of(done.code);
  REQUIRE_EQ(armu_linux_exec(g.p, good.data(), good.size(), argv, argv + 1), ARMU_OK);
  const std::vector<uint8_t> low = g.get(kStackLo, 256);
  CHECK_EQ(std::all_of(low.begin(), low.end(), [](uint8_t b) { return b == 0; }), true);
}

// The files of /proc and /sys that the layer answers itself (crates/linux/src/procfs/): their layout is the kernel's, which tests/e2e/linux/procfs.c records;
// what that program cannot show is what depends on the process, and what the layer knows only after a call has changed it.
std::string text_at(const Proc &g, uint64_t addr, size_t n) {
  const std::vector<uint8_t> v = g.get(addr, n);
  return std::string(v.begin(), v.end());
}

TEST_CASE("test_proc_self_status_reports_the_ids_the_name_and_the_threads_of_the_process_as_it_is_now") {
  Proc g;
  Guest c;
  c.sys(NR_setresuid, {1, 2, 3}, 19)
      .sys(NR_prctl, {15, kPath2}, 20)                         // PR_SET_NAME
      .sys(NR_openat, {uint64_t(-100), kPath, 0, 0}, 21)
      .sys(NR_read, {3, kBuf, 2048}, 22)
      .finish();
  g.start(c);
  g.put_str(kPath, "/proc/self/status");
  g.put_str(kPath2, "renamed");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(21), 3);
  const int64_t n = g.x(22);
  CHECK_EQ(n > 0, true);
  const std::string status = text_at(g, kBuf, size_t(n));
  CHECK_EQ(status.rfind("Name:\trenamed\nUmask:\t0022\nState:\tR (running)\nTgid:\t100\nNgid:\t0\nPid:\t100\nPPid:\t1\nTracerPid:\t0\nUid:\t1\t2\t3\t2\n", 0), size_t(0));
  CHECK_EQ(status.find("\nGid:\t0\t0\t0\t0\nFDSize:\t") != std::string::npos, true);
  CHECK_EQ(status.find("\nThreads:\t1\n") != std::string::npos, true);
}

TEST_CASE("test_proc_stat_has_one_cpu_whose_times_follow_the_clock_of_the_run") {
  Proc g;
  g.host.step_ns = 20000000;   // every read of the clock moves it 20 ms: a slice of the guest takes time
  Guest c;
  c.sys(NR_openat, {uint64_t(-100), kPath, 0, 0}, 19).sys(NR_read, {3, kBuf, 1024}, 20).finish();
  g.start(c);
  g.put_str(kPath, "/proc/stat");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  const std::string stat = text_at(g, kBuf, size_t(g.x(20)));
  // The counters of a line, after its name.
  auto counters = [&](const std::string &name) {
    std::vector<unsigned long long> v;
    const size_t at = stat.find(name + " ");
    CHECK_EQ(at != std::string::npos, true);
    const std::string line = stat.substr(at + name.size(), stat.find('\n', at) - at - name.size());
    for (size_t i = 0; i < line.size();) {
      if (line[i] == ' ') { i++; continue; }
      size_t used = 0;
      v.push_back(std::stoull(line.substr(i), &used));
      i += used;
    }
    return v;
  };
  const std::vector<unsigned long long> sum = counters("cpu"), one = counters("cpu0");
  CHECK_EQ(sum.size(), size_t(10));
  CHECK_EQ(sum == one, true);
  CHECK_EQ(stat.compare(0, 5, "cpu  "), 0);
  CHECK_EQ(stat.find("\nbtime ") != std::string::npos, true);
  const unsigned long long user = sum[0], user0 = one[0], idle = sum[3], idle0 = one[3];
  CHECK_EQ(user, user0);
  CHECK_EQ(idle, idle0);
  CHECK_EQ(user >= 1, true);   // the guest ran, and the ticks are 10 ms
  CHECK_EQ(stat.back(), '\n');
}

TEST_CASE("test_the_cpu_lists_of_sys_name_the_one_cpu_and_refuse_a_write_that_a_proc_file_takes_and_fails") {
  Proc g;
  Guest c;
  c.sys(NR_openat, {uint64_t(-100), kPath, 0, 0}, 19)         // possible
      .sys(NR_read, {3, kBuf, 64}, 20)
      .sys(NR_openat, {uint64_t(-100), kPath, 1, 0}, 21)      // possible for writing
      .sys(NR_openat, {uint64_t(-100), kPath2, 1, 0}, 22)     // /proc/stat for writing
      .sys(NR_write, {4, kBuf, 1}, 23)
      .sys(NR_openat, {uint64_t(-100), kPath2, 0x4000, 0}, 24)   // O_DIRECTORY
      .sys(NR_openat, {uint64_t(-100), kPath2, 0300, 0}, 25)      // O_CREAT | O_EXCL
      .sys(NR_newfstatat, {uint64_t(-100), kPath, kBuf + 256, 0}, 26)
      .finish();
  g.start(c);
  g.put_str(kPath, "/sys/devices/system/cpu/possible");
  g.put_str(kPath2, "/proc/stat");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), 2);
  CHECK_EQ(text_at(g, kBuf, 2) == "0\n", true);
  CHECK_EQ(g.x(21), -ARMU_ERRNO_EROFS);
  CHECK_EQ(g.x(22), 4);
  CHECK_EQ(g.x(23), -5);    // EIO
  CHECK_EQ(g.x(24), -20);   // ENOTDIR
  CHECK_EQ(g.x(25), -17);   // EEXIST
  CHECK_EQ(g.x(26), 0);
  CHECK_EQ(g.get32(kBuf + 256 + 16), 0100444u);   // st_mode
  CHECK_EQ(g.get64(kBuf + 256 + 48), 4096u);      // st_size
}

// The files are mode 0444: a kernel checks that before the file's own operations, so only the privilege opens them for writing (and then the write fails).
TEST_CASE("test_a_proc_file_is_not_opened_for_writing_without_the_privilege") {
  Proc g;
  Guest c;
  c.sys(NR_setresuid, {1000, 1000, 1000}, 19)
      .sys(NR_openat, {uint64_t(-100), kPath, 1, 0}, 20)         // O_WRONLY
      .sys(NR_openat, {uint64_t(-100), kPath, 2, 0}, 21)         // O_RDWR
      .sys(NR_openat, {uint64_t(-100), kPath, 01000, 0}, 22)     // O_RDONLY | O_TRUNC
      .sys(NR_openat, {uint64_t(-100), kPath, 0, 0}, 23)         // read only is open to everyone
      .finish();
  g.start(c);
  g.put_str(kPath, "/proc/stat");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), -13);   // EACCES
  CHECK_EQ(g.x(21), -13);
  CHECK_EQ(g.x(22), -13);
  CHECK_EQ(g.x(23), 3);
}

// A write of a file of the status of a process fails as a file with no write operation does: EINVAL. /proc/stat is the recorded EIO.
TEST_CASE("test_a_write_to_the_status_of_a_process_is_einval") {
  Proc g;
  Guest c;
  c.sys(NR_openat, {uint64_t(-100), kPath, 1, 0}, 19).sys(NR_write, {3, kBuf, 1}, 20).finish();
  g.start(c);
  g.put_str(kPath, "/proc/self/status");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 3);
  CHECK_EQ(g.x(20), -22);   // EINVAL
}

// The recording on a kernel: /proc/stat maps to EIO, /sys/devices/system/cpu/possible and /proc/self/status to ENODEV.
TEST_CASE("test_the_files_the_layer_answers_cannot_be_mapped") {
  constexpr uint64_t kPath3 = 0x800200;
  Proc g;
  Guest c;
  c.sys(NR_openat, {uint64_t(-100), kPath, 0, 0}, 19)
      .sys(NR_mmap, {0, 0x1000, kProtRead, kMapPrivate, 3, 0}, 20)
      .sys(NR_openat, {uint64_t(-100), kPath2, 0, 0}, 21)
      .sys(NR_mmap, {0, 0x1000, kProtRead, kMapPrivate, 4, 0}, 22)
      .sys(NR_openat, {uint64_t(-100), kPath3, 0, 0}, 23)
      .sys(NR_mmap, {0, 0x1000, kProtRead, kMapPrivate, 5, 0}, 24)
      .finish();
  g.start(c);
  g.put_str(kPath3, "/proc/self/status");
  g.put_str(kPath, "/proc/stat");
  g.put_str(kPath2, "/sys/devices/system/cpu/possible");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), -5);    // EIO
  CHECK_EQ(g.x(22), -19);   // ENODEV
  CHECK_EQ(g.x(24), -19);
}

// A name with a slash after it asks for a directory, and these are files.
TEST_CASE("test_a_proc_file_named_with_a_trailing_slash_is_enotdir") {
  Proc g;
  Guest c;
  c.sys(NR_newfstatat, {uint64_t(-100), kPath, kBuf, 0}, 19)
      .sys(NR_newfstatat, {uint64_t(-100), kPath2, kBuf, 0}, 20)
      .sys(NR_openat, {uint64_t(-100), kPath, 0, 0}, 21)
      .finish();
  g.start(c);
  g.put_str(kPath, "/proc/stat/");
  g.put_str(kPath2, "/proc/self/status/");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -20);   // ENOTDIR
  CHECK_EQ(g.x(20), -20);
  CHECK_EQ(g.x(21), -20);
}

}  // namespace

// waitid reports the real user of the child in si_uid, as it was when the child exited, and P_PID takes no id of 0 or less (EINVAL).
TEST_CASE("test_waitid_reports_the_real_user_of_the_child_and_refuses_a_pid_of_zero") {
  Proc g;
  Guest c;
  c.sys(NR_waitid, {1, 0, kBuf + 0x100, 4, 0}, 19)        // P_PID 0
      .sys(NR_waitid, {1, ~0ull, kBuf + 0x100, 4, 0}, 20)   // P_PID -1
      .fork()
      .sys(NR_setresuid, {1000, 2000, 2000})
      .sys(NR_exit_group, {0})
      .parent()
      .sys(NR_waitid, {0, 0, kBuf + 0x200, 4, 0}, 21)      // P_ALL, WEXITED
      .finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEinval);
  CHECK_EQ(g.x(20), -kEinval);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.get32(kBuf + 0x214), 1000);   // si_uid
}

// linux.h: the child of a vfork runs on the memory of its parent, and the calling thread waits until the child execs or exits.
constexpr uint64_t kVfork = 0x4111;   // CLONE_VM | CLONE_VFORK | SIGCHLD

TEST_CASE("test_the_parent_of_a_vfork_finds_what_the_child_stored_before_it_exited") {
  Proc g;
  Guest c;
  c.fork(19, kVfork).mov(10, 7);
  store(c, 10, kBuf + 0x300);
  c.sys(NR_exit_group, {3}).parent().sys(NR_wait4, {~0ull, kBuf + 0x400, 0, 0}, 20).finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.get32(kBuf + 0x300), 7);
  CHECK_EQ(g.x(20), g.x(19));
  CHECK_EQ(g.get32(kBuf + 0x400), 3u << 8);
}

TEST_CASE("test_the_parent_of_a_vfork_waits_for_the_child") {
  Proc g;
  Guest c;
  c.fork(19, kVfork);
  for (int i = 0; i < 3; i++) c.sys(NR_sched_yield, {});
  c.sys(NR_write, {1, kBuf + 0x100, 1}).sys(NR_exit_group, {0}).parent().sys(NR_write, {1, kBuf + 0x101, 1}).finish();
  g.start(c);
  g.put(kBuf + 0x100, "cp", 2);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.host.out, "cp");
}

// The lent space is the parent's program: a step that ends while the child still runs leaves the run with its program.
TEST_CASE("test_a_step_that_ends_inside_a_vfork_is_followed_by_a_step_that_reaches_the_exit") {
  Proc g;
  Guest c;
  c.fork(19, kVfork);
  for (int i = 0; i < 200; i++) c.sys(NR_sched_yield, {});
  c.sys(NR_exit_group, {0}).parent().sys(NR_exit_group, {5}).finish();
  g.start(c);
  CHECK_EQ(g.step(20), ARMU_LINUX_YIELD);
  armu_linux_outcome o = {};
  CHECK_EQ(armu_linux_step(g.p, 0, &o), ARMU_OK);
  CHECK_EQ(o.kind, ARMU_LINUX_EXIT);
  CHECK_EQ(o.code, 5);
}

TEST_CASE("test_a_failed_execve_in_the_child_of_a_vfork_is_told_through_memory") {
  Proc g;
  Guest c;
  c.fork(19, kVfork).sys(NR_execve, {kPath, 0, 0}, 11);
  store(c, 11, kBuf + 0x300);
  c.sys(NR_exit_group, {127}).parent().sys(NR_wait4, {~0ull, kBuf + 0x400, 0, 0}).finish();
  g.start(c);
  g.put_str(kPath, "/nope");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.get32(kBuf + 0x300), (uint32_t) -2);   // ENOENT
  CHECK_EQ(g.get32(kBuf + 0x400), 127u << 8);
}

// A parent with another thread cannot lend its memory (its cpus are in the machine): the child has a copy and the caller waits as well.
TEST_CASE("test_the_child_of_a_vfork_of_a_process_with_two_threads_has_a_copy_and_the_caller_waits") {
  Proc g;
  Guest c;
  thread(c, 21, kStacks);
  c.sys(NR_futex, {kBuf + 0x500, kFutexWait, 0}).parent();   // the thread waits for ever
  c.fork(19, kVfork).mov(10, 7);
  store(c, 10, kBuf + 0x300);
  for (int i = 0; i < 3; i++) c.sys(NR_sched_yield, {});
  c.sys(NR_write, {1, kBuf + 0x100, 1}).sys(NR_exit_group, {0}).parent().sys(NR_write, {1, kBuf + 0x101, 1}).finish();
  g.start(c);
  g.put(kBuf + 0x100, "cp", 2);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.host.out, "cp");
  CHECK_EQ(g.get32(kBuf + 0x300), 0);   // what the child stored is in its copy
}

TEST_CASE("test_a_thread_in_the_child_of_a_vfork_stops_by_name") {
  Proc g;
  Guest c;
  c.fork(19, kVfork);
  thread(c, 21, kStacks);
  c.parent().sys(NR_exit_group, {0}).parent().finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented clone of a thread in the child of a vfork");
}

// waitid(2): an options value with none of WEXITED, WSTOPPED and WCONTINUED waits for nothing, which is EINVAL whatever else it holds (WNOHANG).
TEST_CASE("test_waitid_without_an_event_to_wait_for_is_einval") {
  Proc g;
  Guest c;
  c.sys(NR_waitid, {0, 0, kBuf + 0x100, 0, 0}, 19)       // P_ALL, no options
      .sys(NR_waitid, {0, 0, kBuf + 0x100, 1, 0}, 20)    // WNOHANG alone
      .sys(NR_waitid, {1, 5, kBuf + 0x100, 1, 0}, 21)    // P_PID of no child
      .sys(NR_waitid, {2, 5, kBuf + 0x100, 0, 0}, 22)    // P_PGID, which the layer does not wait for, is judged after the options
      .finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEinval);
  CHECK_EQ(g.x(20), -kEinval);
  CHECK_EQ(g.x(21), -kEinval);
  CHECK_EQ(g.x(22), -kEinval);
}

// kill, tkill and tgkill look for the target before they judge the number of the signal: a target that is not there is ESRCH, one that is there takes
// EINVAL for a number above 64.
TEST_CASE("test_a_signal_above_64_is_esrch_for_a_target_that_does_not_exist_and_einval_for_one_that_does") {
  Proc g;
  Guest c;
  c.fork()
      .sys(NR_exit_group, {0})
      .parent()
      .sys(NR_sched_yield, {}).sys(NR_sched_yield, {}).sys(NR_sched_yield, {})
      .sys(NR_kill, {99999, 65}, 19)
      .sys(NR_tkill, {99999, 65}, 20)
      .sys(NR_tgkill, {100, 99999, 65}, 21)
      .sys(NR_tgkill, {99999, 100, 65}, 22)
      .sys(NR_kill, {100, 65}, 23)
      .sys(NR_tkill, {100, 65}, 24)
      .sys(NR_tgkill, {100, 100, 65}, 25)
      .sys(NR_kill, {101, 65}, 26)                         // a child that exited and was not waited for is still there
      .sys(NR_tkill, {0, 65}, 27)                          // the ids come first
      .finish();
  g.start(c, kSmallMem);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEsrch);
  CHECK_EQ(g.x(20), -kEsrch);
  CHECK_EQ(g.x(21), -kEsrch);
  CHECK_EQ(g.x(22), -kEsrch);
  CHECK_EQ(g.x(23), -kEinval);
  CHECK_EQ(g.x(24), -kEinval);
  CHECK_EQ(g.x(25), -kEinval);
  CHECK_EQ(g.x(26), -kEinval);
  CHECK_EQ(g.x(27), -kEinval);
}

// A child that exited stays in the table of a kernel until it is waited for, so getpgid and getsid still answer for it, and say ESRCH once it is gone.
TEST_CASE("test_getpgid_and_getsid_answer_for_a_child_that_exited_until_it_is_waited_for") {
  Proc g;
  Guest c;
  c.fork()
      .sys(NR_exit_group, {0})
      .parent()
      .sys(NR_sched_yield, {}).sys(NR_sched_yield, {}).sys(NR_sched_yield, {})
      .sys(NR_getpgid, {101}, 19)
      .sys(NR_getsid, {101}, 20)
      .sys(NR_getpgid, {0}, 21)
      .sys(NR_getsid, {0}, 22)
      .sys(NR_wait4, {101, 0, 0, 0}, 23)
      .sys(NR_getpgid, {101}, 24)
      .sys(NR_getsid, {101}, 25)
      .finish();
  g.start(c, kSmallMem);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(23), 101);
  CHECK_LT(0, g.x(21));
  CHECK_LT(0, g.x(22));
  CHECK_EQ(g.x(19), g.x(21));
  CHECK_EQ(g.x(20), g.x(22));
  CHECK_EQ(g.x(24), -kEsrch);
  CHECK_EQ(g.x(25), -kEsrch);
}

// The wait for the child of a vfork is killable: a signal whose default action ends the parent ends it, without the child having to exec or exit. Here the
// child holds what the parent would wake it with, so a parent that waits on stalls the run (a deadlock) where a kernel's ends.
TEST_CASE("test_a_signal_that_ends_the_process_ends_the_parent_that_waits_for_the_child_of_a_vfork") {
  uint64_t sig = 0;
  SUBCASE("SIGKILL") { sig = 9; }
  SUBCASE("SIGTERM") { sig = 15; }
  Proc g;
  Guest c;
  c.fork(19, kVfork)
      .sys(NR_kill, {100, sig})
      .sys(NR_futex, {kBuf + 0x500, kFutexWait, 0})
      .spin()
      .parent()
      .sys(NR_exit_group, {0});
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_SIGNAL);
  CHECK_EQ(g.out.signal, (int32_t) sig);
}

// The same for a parent that is not the initial process: the process ends as killed, its parent waits for it, and the child of the vfork, which holds
// its memory, is left behind.
TEST_CASE("test_the_parent_of_a_vfork_that_is_killed_is_waited_for_with_the_signal") {
  Proc g;
  Guest c;
  c.fork(19)
      .fork(20, kVfork)
      .sys(NR_kill, {101, 9})
      .sys(NR_futex, {kBuf + 0x500, kFutexWait, 0})
      .spin()
      .parent()
      .sys(NR_exit_group, {0})
      .parent()
      .sys(NR_wait4, {101, kBuf + 0x400, 0, 0}, 21)
      .finish();
  g.start(c, kSmallMem);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(21), 101);
  CHECK_EQ(g.get32(kBuf + 0x400), 9);
}

// A zombie that passes to a subreaper is one of its children that exited: it is told. 100 is the subreaper, 101 its child, 102 the grandchild that
// exits over a zombie, 103.
TEST_CASE("test_a_child_subreaper_gets_sigchld_for_a_zombie_it_adopts") {
  Proc g;
  Guest c;
  c.sys(NR_prctl, {36, 1, 0, 0, 0}).sys(NR_rt_sigprocmask, {0, kBuf, 0, 8}).sys(NR_pipe2, {kBuf + 0x100, 0});   // 3 and 4
  c.fork();
  c.fork();
  c.fork();
  c.sys(NR_exit_group, {0}).parent();
  c.sys(NR_waitid, {0, 0, 0, 0x01000004, 0}).finish().parent();   // WEXITED | WNOWAIT: the zombie stays
  c.sys(NR_read, {3, kBuf + 0x200, 1}).finish().parent();         // 101 lives until the subreaper has been told
  c.sys(NR_rt_sigtimedwait, {kBuf, kBuf + 0x300, 0, 8}, 19).sys(NR_write, {4, kBuf, 1}).finish();
  g.start(c, kSmallMem);
  const uint64_t sigchld = 1ull << 16;
  g.put(kBuf, &sigchld, 8);
  g.run();
  REQUIRE_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 17);
  CHECK_EQ(g.get32(kBuf + 0x310), 103u);   // si_pid
}

// A subreaper that ignores SIGCHLD keeps no zombie, an adopted one included.
TEST_CASE("test_a_child_subreaper_that_ignores_sigchld_does_not_keep_an_adopted_zombie") {
  Proc g;
  Guest c;
  c.sys(NR_prctl, {36, 1, 0, 0, 0}).sys(NR_rt_sigaction, {17, kBuf, 0, 8});
  c.fork();
  c.sys(NR_rt_sigaction, {17, kBuf + 0x40, 0, 8});     // the default again, so that the zombie below stays
  c.fork();
  c.fork();
  c.sys(NR_exit_group, {0}).parent();
  c.sys(NR_waitid, {0, 0, 0, 0x01000004, 0}).finish().parent();
  c.sys(NR_wait4, {~0ull, 0, 0, 0}).finish().parent();
  c.sys(NR_wait4, {~0ull, 0, 0, 0}, 19).finish();
  g.start(c, kSmallMem);
  const uint64_t ignore = 1;                           // SIG_IGN, in an action of zeros
  g.put(kBuf, &ignore, 8);
  g.run();
  REQUIRE_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -10);
}

// A pidfd that does not block makes waitid answer EAGAIN where a child still runs, and 0 with WNOHANG.
TEST_CASE("test_waitid_on_a_pidfd_that_does_not_block_is_eagain_while_the_child_runs") {
  Proc g;
  Guest c;
  c.sys(NR_pipe2, {kBuf + 0x100, 0});                  // 3 and 4
  c.fork();
  c.sys(NR_read, {3, kBuf + 0x200, 1}).finish().parent();
  c.sys(NR_pidfd_open, {101, 04000})                   // 5, PIDFD_NONBLOCK
      .sys(NR_waitid, {3, 5, kBuf + 0x300, 4, 0}, 19)
      .sys(NR_waitid, {3, 5, kBuf + 0x300, 5, 0}, 20)  // with WNOHANG
      .sys(NR_write, {4, kBuf, 1})
      .sys(NR_wait4, {101, 0, 0, 0})
      .finish();
  g.start(c, kSmallMem);
  g.run();
  REQUIRE_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -11);
  CHECK_EQ(g.x(20), 0);
}

// The options of wait4 and the arguments of waitid are ints: the upper half of a register does not count.
TEST_CASE("test_wait_arguments_are_taken_as_32_bits") {
  Proc g;
  Guest c;
  c.fork();
  c.sys(NR_exit_group, {0}).parent();
  c.sys(NR_waitid, {0xffffffff00000000ull, 0, 0, 0xffffffff01000004ull, 0}, 19)
      .sys(NR_wait4, {~0ull, 0, 0xffffffff40000000ull, 0}, 20)
      .finish();
  g.start(c, kSmallMem);
  g.run();
  REQUIRE_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), 101);
}

TEST_CASE("test_a_stopped_vfork_child_keeps_the_parent_parked") {
  Proc g;
  Guest c;
  c.fork(19, kVfork);
  c.sys(NR_kill, {101, 19}).sys(NR_write, {1, kBuf, 1}).finish();
  c.parent().sys(NR_write, {1, kBuf + 1, 1}).finish();
  g.start(c);
  g.put(kBuf, "cp", 2);
  REQUIRE_EQ(armu_linux_set_wait_for_signal(g.p, 1), ARMU_OK);
  REQUIRE_EQ(g.step(0), ARMU_LINUX_WAIT);
  REQUIRE_EQ(armu_linux_send_signal(g.p, 100, 0, 18), ARMU_OK);
  REQUIRE_EQ(g.step(0), ARMU_LINUX_WAIT);
  CHECK(g.host.out.empty());
  REQUIRE_EQ(armu_linux_send_signal(g.p, 101, 0, 18), ARMU_OK);
  REQUIRE_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(g.host.out, "cp");
}
