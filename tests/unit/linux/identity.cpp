// Tests of the calls of the group identity (user and group ids, capabilities, priorities and limits; crates/linux/src/calls/identity.rs and
// identity_state.rs). The tests use the host table, assembler and process fixture of linux_fixture.h.
#include "../linux_fixture.h"
#include "threads.h"

namespace {

constexpr int64_t kEmfile = 24;

}  // namespace

// The limits a process reads are the stack the layer gave it, its descriptor table, and no limit on the rest. Another process's limits are EPERM.
TEST_CASE("test_prlimit64_reports_the_stack_and_the_descriptor_table_and_refuses_a_process_of_another_id") {
  Proc g;
  Guest c;
  c.sys(NR_prlimit64, {0, 3, 0, kBuf}, 23)              // RLIMIT_STACK
      .sys(NR_prlimit64, {0, 7, 0, kBuf + 16}, 24)      // RLIMIT_NOFILE
      .sys(NR_prlimit64, {0, 16, 0, kBuf + 32}, 25)     // no such resource
      .sys(NR_prlimit64, {5, 3, 0, kBuf}, 26)           // another process
      .finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(26), -1);
  CHECK_EQ(g.x(23), 0);
  CHECK_EQ(g.get64(kBuf), 8 << 20);
  CHECK_EQ(g.get64(kBuf + 8), ~0ull);
  CHECK_EQ(g.x(24), 0);
  CHECK_EQ(g.get64(kBuf + 16), 1024);
  CHECK_EQ(g.get64(kBuf + 24), 1024);
  CHECK_EQ(g.x(25), -kEinval);
}

// The most groups setgroups takes are kept, sorted, and a smaller buffer cannot hold them; one group more is refused before the list is read.
TEST_CASE("test_setgroups_keeps_the_most_a_kernel_takes_and_getgroups_wants_room_for_all") {
  Proc g;
  Guest c;
  c.sys(NR_setgroups, {65536, kBuf}, 23)
      .sys(NR_getgroups, {0, 0}, 24)
      .sys(NR_getgroups, {65535, kBuf + (1 << 20)}, 25)
      .sys(NR_getgroups, {65536, kBuf + (1 << 20)}, 26)
      .sys(NR_setgroups, {65537, kBuf}, 27)
      .finish();
  std::vector<uint32_t> list(65536);
  for (size_t i = 0; i < list.size(); i++) list[i] = (uint32_t) (list.size() - i);   // descending: the kernel sorts them
  g.start(c, kMemSize, 6 << 20);
  g.put(kBuf, list.data(), list.size() * 4);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(23), 0);
  CHECK_EQ(g.x(24), 65536);
  CHECK_EQ(g.x(25), -kEinval);
  CHECK_EQ(g.x(26), 65536);
  CHECK_EQ(g.x(27), -kEinval);
  CHECK_EQ(g.get32(kBuf + (1 << 20)), 1u);
  CHECK_EQ(g.get32(kBuf + (1 << 20) + 4 * 65535), 65536u);
}

// A limit of the address space refuses the call that would pass it, with ENOMEM, and a limit the process raises lets it through again; the descriptor
// limit moves the first descriptor the layer will not give. A limit above the hard limit is invalid.
TEST_CASE("test_setrlimit_of_the_address_space_and_the_descriptors_takes_effect") {
  Proc g;
  Guest c;
  c.sys(NR_mmap, {0, 4 << 20, 3, 0x22, ~0ull, 0}, 20)           // anonymous private, within the memory
      .sys(NR_setrlimit, {9, kBuf}, 21)                            // address space: 20 MB, of which the image, the stack and the mapping take 16
      .sys(NR_mmap, {0, 8 << 20, 3, 0x22, ~0ull, 0}, 22)
      .sys(NR_mmap, {0, 1 << 20, 3, 0x22, ~0ull, 0}, 27)           // what fits is still given
      .sys(NR_setrlimit, {7, kBuf + 16}, 23)                       // descriptors: 4
      .sys(NR_dup, {1}, 24)
      .sys(NR_dup, {1}, 25)
      .sys(NR_setrlimit, {7, kBuf + 32}, 26)                       // a soft limit above the hard one
      .finish();
  g.start(c, kMemSize, 4096);
  const uint64_t as[2] = {20 << 20, ~0ull}, nofile[2] = {4, 1024}, bad[2] = {10, 5};
  g.put(kBuf, as, 16);
  g.put(kBuf + 16, nofile, 16);
  g.put(kBuf + 32, bad, 16);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20) > 0, true);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.x(22), -kEnomem);
  CHECK_EQ(g.x(27) > 0, true);
  CHECK_EQ(g.x(23), 0);
  CHECK_EQ(g.x(24), 3);
  CHECK_EQ(g.x(25), -kEmfile);
  CHECK_EQ(g.x(26), -kEinval);
}

// An unlimited stack does not make a program reserve the memory: after execve under RLIM_INFINITY the program still maps more than half of guest memory.
TEST_CASE("test_exec_under_an_unlimited_stack_leaves_the_address_space_to_mmap") {
  Proc g;
  Guest next;
  next.sys(NR_mmap, {0, 40 << 20, 3, 0x22, ~0ull, 0}, 19).finish();
  const std::vector<uint8_t> file = elf_of(next.code);
  g.host.add("/prog", false, std::string(file.begin(), file.end()));
  g.host.files["/prog"].exec = true;
  Guest c;
  c.sys(NR_setrlimit, {3, kBuf}, 20).sys(NR_execve, {kPath2, 0, 0}, 21).finish();
  g.start(c);
  const uint64_t infinity[2] = {~0ull, ~0ull};
  g.put(kBuf, infinity, 16);
  g.put_str(kPath2, "/prog");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19) > 0, true);
}

// A limit the layer only stores would be a wrong answer: lowering one it does not act on stops by name.
TEST_CASE("test_setrlimit_that_lowers_a_limit_the_layer_does_not_enforce_stops_by_name") {
  const struct { uint64_t resource, soft; } cases[] = {
      {0, 1},       // RLIMIT_CPU
      {1, 4},       // RLIMIT_FSIZE
      {2, 4096},    // RLIMIT_DATA
      {6, 5},       // RLIMIT_NPROC
      {11, 0},      // RLIMIT_SIGPENDING
  };
  for (const auto& k : cases) {
    Proc g;
    Guest c;
    c.sys(NR_setrlimit, {k.resource, kBuf}, 20).finish();
    g.start(c);
    const uint64_t value[2] = {k.soft, ~0ull};
    g.put(kBuf, value, 16);
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_STOP);
    CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented prlimit64 that lowers a limit the layer does not enforce");
  }
}

TEST_CASE("test_setrlimit_of_open_files_past_the_table_is_eperm") {
  Proc g;
  Guest c;
  c.sys(NR_setrlimit, {7, kBuf}, 20).finish();
  g.start(c);
  const uint64_t value[2] = {2048, 4096};
  g.put(kBuf, value, 16);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), -1);
}

// A drop from the bounding set takes CAP_SETPCAP, which user 1000 does not have.
TEST_CASE("test_a_drop_from_the_capability_bounding_set_without_the_privilege_is_eperm") {
  Proc g;
  g.uid = 1000;
  Guest c;
  c.sys(NR_prctl, {24, 0, 0, 0, 0}, 19).sys(NR_prctl, {23, 0, 0, 0, 0}, 20).sys(NR_prctl, {24, 41, 0, 0, 0}, 21).finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -1);
  CHECK_EQ(g.x(20), 1);
  CHECK_EQ(g.x(21), -1);
}

// A process without the privilege may signal another only if its real or effective user is the target's real or saved user: kill, tgkill, rt_sigqueueinfo and
// pidfd_send_signal answer EPERM for a child that dropped to user 1000 and signals its parent, which runs as root. Before the drop the same call works.
TEST_CASE("test_a_signal_to_a_process_of_another_user_is_refused_without_the_privilege") {
  Proc g;
  Guest c;
  c.fork();
  c.sys(NR_kill, {100, 0}, 19);                                   // root: allowed
  c.sys(NR_setresuid, {1000, 1000, 1000});
  c.sys(NR_kill, {100, 10}, 20).sys(NR_tgkill, {100, 100, 10}, 21).sys(NR_rt_sigqueueinfo, {100, 10, kBuf}, 22);
  c.sys(NR_pidfd_open, {100, 0}, 23);
  c.sys(NR_pidfd_send_signal, {3, 10, 0, 0}, 24);
  c.mov(9, kBuf + 0x400);
  c.raw({str(19, 9, 0), str(20, 9, 8), str(21, 9, 16), str(22, 9, 24), str(24, 9, 32)});
  c.sys(NR_write, {1, kBuf + 0x400, 40}).finish();
  c.parent().sys(NR_wait4, {~0ull, 0, 0, 0}).finish();
  g.start(c);
  const int32_t code = -1;   // SI_QUEUE
  g.put(kBuf + 8, &code, 4);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.host.out.size(), 40);
  int64_t answers[5];
  memcpy(answers, g.host.out.data(), 40);
  CHECK_EQ(answers[0], 0);
  for (int i = 1; i < 5; i++) CHECK_EQ(answers[i], -1);   // EPERM
}

// A kill of every process (pid -1) counts a process it may not signal as found: it answers 0 whenever there is one, where a kill of a group answers EPERM when
// none could be signaled. A group nobody holds is ESRCH before the signal number is looked at, and a group with a member is EINVAL for a signal above 64.
TEST_CASE("test_a_kill_of_every_process_answers_zero_when_every_target_refuses_and_looks_for_the_targets_first") {
  Proc g;
  Guest c;
  c.fork();
  c.sys(NR_setresuid, {1000, 1000, 1000});
  c.sys(NR_kill, {~0ull, 0}, 19).sys(NR_kill, {100, 0}, 20).sys(NR_kill, {~0ull - 99998, 65}, 21).sys(NR_kill, {0, 65}, 22);
  c.mov(9, kBuf + 0x400);
  c.raw({str(19, 9, 0), str(20, 9, 8), str(21, 9, 16), str(22, 9, 24)});
  c.sys(NR_write, {1, kBuf + 0x400, 32}).finish();
  c.parent().sys(NR_wait4, {~0ull, 0, 0, 0}).finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.host.out.size(), 32);
  int64_t answers[4];
  memcpy(answers, g.host.out.data(), 32);
  CHECK_EQ(answers[0], 0);     // pid -1: the parent is a target that refuses
  CHECK_EQ(answers[1], -1);    // pid 100: EPERM
  CHECK_EQ(answers[2], -3);    // the group -99999: ESRCH
  CHECK_EQ(answers[3], -22);   // the caller's group: EINVAL
}

// What a process creates is owned by its file-system ids, and in a directory with the set-group-id bit the group is the directory's and a new directory has the
// bit too (the kernel's rule; the host table gives a new file the owner 0:0 and the layer chowns it). A file that exists keeps its owner.
TEST_CASE("test_what_a_process_creates_belongs_to_its_file_system_ids_and_to_the_group_of_a_set_group_id_directory") {
  Proc g;
  g.host.add("/", true);
  g.host.files.at("/").perm = 0777;   // open to the user the process becomes: the layer checks the permission of a process that gave up its privilege
  g.host.add("/sg", true);
  g.host.files.at("/sg").perm = 02777;
  g.host.files.at("/sg").gid = 77;
  g.host.add("/old", false);
  g.host.files.at("/old").perm = 0666;
  g.host.files.at("/old").uid = 5;
  g.host.files.at("/old").gid = 6;
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, kOCreat | kOWronly, 0644}, 12)                    // as root: owned by 0:0, and no chown
      .sys(NR_setfsuid, {2000}).sys(NR_setfsgid, {200})
      .sys(NR_openat, {kAtFdcwd, kPath + 0x20, kOCreat | kOWronly, 0644}, 13)          // the file-system ids alone
      .sys(NR_setfsuid, {0}).sys(NR_setfsgid, {0})
      .sys(NR_setgid, {100}).sys(NR_setuid, {1000})
      .sys(NR_openat, {kAtFdcwd, kPath + 0x40, kOCreat | kOWronly, 0644}, 14)
      .sys(NR_openat, {kAtFdcwd, kPath + 0x60, kOCreat | kOWronly, 0644}, 15)          // exists
      .sys(NR_mkdirat, {kAtFdcwd, kPath + 0x80, 0755}, 16)
      .sys(NR_symlinkat, {kPath + 0x40, kAtFdcwd, kPath + 0xa0}, 17)
      .sys(NR_mknodat, {kAtFdcwd, kPath + 0xc0, 0100644, 0}, 18)
      .sys(NR_mkdirat, {kAtFdcwd, kPath + 0xe0, 0755}, 19)                             // in the set-group-id directory
      .sys(NR_openat, {kAtFdcwd, kPath + 0x100, kOCreat | kOWronly, 0644}, 20)
      .finish();
  g.start(c);
  g.put_str(kPath, "/r");
  g.put_str(kPath + 0x20, "/f");
  g.put_str(kPath + 0x40, "/new");
  g.put_str(kPath + 0x60, "/old");
  g.put_str(kPath + 0x80, "/d");
  g.put_str(kPath + 0xa0, "/l");
  g.put_str(kPath + 0xc0, "/n");
  g.put_str(kPath + 0xe0, "/sg/d");
  g.put_str(kPath + 0x100, "/sg/f");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  for (int r = 12; r < 21; r++) CHECK_EQ(g.x(r) >= 0, true);
  const auto owner = [&](const char *path, uint32_t uid, uint32_t gid) {
    CHECK_EQ(g.host.files.at(path).uid, uid);
    CHECK_EQ(g.host.files.at(path).gid, gid);
  };
  owner("/r", 0, 0);
  owner("/f", 2000, 200);
  owner("/new", 1000, 100);
  owner("/old", 5, 6);
  owner("/d", 1000, 100);
  owner("/l", 1000, 100);
  owner("/n", 1000, 100);
  owner("/sg/d", 1000, 77);
  owner("/sg/f", 1000, 77);
  CHECK_EQ(g.host.files.at("/sg/d").perm, 02755);   // the mode with the umask, and the bit of the directory it is in
  CHECK_EQ(g.host.files.at("/sg/f").perm, -1);      // a file does not get the bit
  CHECK_EQ(g.host.files.at("/d").perm, -1);         // a directory of a plain one does not either
}

// capget reports what the credentials give, as a kernel does for a process without file capabilities: every capability with effective user 0, the
// permitted ones alone while some id is still 0, and none once every user id is another. A run configured with another user starts with none.
TEST_CASE("test_capget_reports_capabilities_only_while_a_user_id_is_root") {
  Proc g;
  Guest c;
  const uint32_t header[] = {0x20080522, 0};   // _LINUX_CAPABILITY_VERSION_3, this process
  c.sys(NR_capget, {kBuf, kBuf + 0x100}, 19)
      .sys(NR_setresuid, {~0ull, 1000, ~0ull})            // effective user 1000, real and saved 0
      .sys(NR_capget, {kBuf, kBuf + 0x200}, 20)
      .sys(NR_setresuid, {1000, 1000, 1000})
      .sys(NR_capget, {kBuf, kBuf + 0x300}, 21)
      .finish();
  g.start(c);
  g.put(kBuf, header, sizeof header);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19) | g.x(20) | g.x(21), 0);
  CHECK_EQ(g.get32(kBuf + 0x100), 0xffffffffu);   // effective, low
  CHECK_EQ(g.get32(kBuf + 0x104), 0xffffffffu);   // permitted, low
  CHECK_EQ(g.get32(kBuf + 0x200), 0);
  CHECK_EQ(g.get32(kBuf + 0x204), 0xffffffffu);
  CHECK_EQ(g.get32(kBuf + 0x20c), 0);
  CHECK_EQ(g.get32(kBuf + 0x210) != 0, true);   // permitted, high
  for (uint64_t at = 0x300; at < 0x318; at += 4) CHECK_EQ(g.get32(kBuf + at), 0);

  Proc u;
  u.uid = 1000;
  Guest d;
  d.sys(NR_capget, {kBuf, kBuf + 0x100}, 19).finish();
  u.start(d);
  u.put(kBuf, header, sizeof header);
  u.run();
  CHECK_EQ(u.result, ARMU_LINUX_EXIT);
  CHECK_EQ(u.x(19), 0);
  for (uint64_t at = 0x100; at < 0x118; at += 4) CHECK_EQ(u.get32(kBuf + at), 0);
}

// The file-system user changes the effective set as capabilities(7) says: the capabilities of files leave it when the file-system user is another
// than 0, and come back from the permitted set when it is 0 again, under any effective user.
TEST_CASE("test_capget_follows_the_file_system_user") {
  Proc g;
  Guest c;
  const uint32_t header[] = {0x20080522, 0};
  c.sys(NR_setfsuid, {2000})
      .sys(NR_capget, {kBuf, kBuf + 0x100}, 19)
      .sys(NR_setfsuid, {0})
      .sys(NR_capget, {kBuf, kBuf + 0x200}, 20)
      .sys(NR_setresuid, {~0ull, 1000, ~0ull})   // the file-system user follows the effective one
      .sys(NR_setfsuid, {0})
      .sys(NR_capget, {kBuf, kBuf + 0x300}, 21)
      .finish();
  g.start(c);
  g.put(kBuf, header, sizeof header);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19) | g.x(20) | g.x(21), 0);
  // CHOWN, DAC_OVERRIDE, DAC_READ_SEARCH, FOWNER, FSETID, LINUX_IMMUTABLE, MKNOD, and MAC_OVERRIDE in the high word.
  CHECK_EQ(g.get32(kBuf + 0x100), ~0x0800021fu);   // effective, low
  CHECK_EQ(g.get32(kBuf + 0x10c), 0x1feu);         // effective, high
  CHECK_EQ(g.get32(kBuf + 0x104), 0xffffffffu);    // permitted, low
  CHECK_EQ(g.get32(kBuf + 0x200), 0xffffffffu);
  CHECK_EQ(g.get32(kBuf + 0x20c), 0x1ffu);
  CHECK_EQ(g.get32(kBuf + 0x300), 0x0800021fu);
  CHECK_EQ(g.get32(kBuf + 0x30c), 0x1u);
}

// pidfd_getfd needs the privilege, or a caller whose real user is the real, effective and saved user of the target, and the same for the group (ptrace
// access with the real ids): a target that kept the saved user 0 is refused to a process that has dropped to 1000 altogether, and so is the root process.
TEST_CASE("test_pidfd_getfd_refuses_a_target_that_kept_a_saved_user_the_caller_lacks") {
  Proc g;
  Guest c;
  c.fork()                                                        // 101: effective and real user 1000, saved user 0
      .sys(NR_setresuid, {1000, 1000, 0})
      .sys(NR_futex, {kBuf + 0x800, 0, 0})
      .parent()
      .fork()                                                     // 102: the caller
      .sys(NR_setresuid, {1000, 1000, 1000})
      .sys(NR_sched_yield, {}).sys(NR_sched_yield, {})
      .sys(NR_pidfd_open, {101, 0})                                // descriptor 3
      .sys(NR_pidfd_getfd, {3, 1, 0}, 19)
      .sys(NR_pidfd_open, {100, 0})                                // 4
      .sys(NR_pidfd_getfd, {4, 1, 0}, 20);
  c.mov(9, kBuf + 0x400);
  c.raw({str(19, 9, 0), str(20, 9, 8)});
  c.sys(NR_write, {1, kBuf + 0x400, 16}).finish();
  c.parent().sys(NR_wait4, {102, 0, 0, 0}).finish();
  g.start(c, kSmallMem);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.host.out.size(), 16);
  int64_t answers[2];
  memcpy(answers, g.host.out.data(), 16);
  CHECK_EQ(answers[0], -kEperm);
  CHECK_EQ(answers[1], -kEperm);
}

// A target that never changed its ids is allowed to a caller of the same user. The run starts as the user 1000: a target that dropped from root would
// have lost its dumpable attribute, which the layer does not model.
TEST_CASE("test_pidfd_getfd_gives_a_descriptor_of_a_target_of_the_same_user") {
  Proc g;
  g.uid = 1000;
  Guest c;
  c.fork()                                                        // 101: the target
      .sys(NR_futex, {kBuf + 0x800, 0, 0})
      .parent()
      .fork()                                                     // 102: the caller
      .sys(NR_sched_yield, {}).sys(NR_sched_yield, {})
      .sys(NR_pidfd_open, {101, 0})                                // descriptor 3
      .sys(NR_pidfd_getfd, {3, 1, 0}, 19);
  c.mov(9, kBuf + 0x400);
  c.raw({str(19, 9, 0)});
  c.sys(NR_write, {1, kBuf + 0x400, 8}).finish();
  c.parent().sys(NR_wait4, {102, 0, 0, 0}).finish();
  g.start(c, kSmallMem);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.host.out.size(), 8);
  int64_t answer;
  memcpy(&answer, g.host.out.data(), 8);
  CHECK_LE(0, answer);
}
