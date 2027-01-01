// Tests of the Linux layer on its own: hand-assembled guests run through armu_linux with an in-memory host table (linux_fixture.h). The tests of
// each group of system calls are in linux/.
#define DOCTEST_CONFIG_IMPLEMENT
#include "linux_fixture.h"
#include "linux/memory.h"
#include "linux/page_source.h"
#include "thread_wait.h"

TEST_CASE("test_hwcaps_name_the_features_the_core_reports") {
  Proc g;
  Guest c;
  c.finish();
  g.start(c);
  CHECK_EQ(auxv(g, 16) & 0x903, 0x903);   // AT_HWCAP: FP, ASIMD, ATOMICS (FEAT_LSE) and CPUID
  CHECK_EQ(auxv(g, 26) >> 32, 0);         // AT_HWCAP2 is there
}

// HWCAP2_WFXT, the one bit the core reports that Linux 5.10, the release uname gives, does not know (it came with 5.19).
constexpr uint64_t kHwcap2Wfxt = 1ull << 31;

TEST_CASE("test_the_auxiliary_vector_holds_the_hwcaps_of_the_engine_that_the_reported_release_knows") {
  Proc g;
  Guest c;
  c.finish();
  g.start(c);
  uint64_t hw[2] = {0, 0};
  REQUIRE_EQ(armu_engine_hwcaps(g.p->eng, hw, 2), ARMU_OK);
  const uint64_t hwcap = hw[0], hwcap2 = hw[1];
  CHECK_EQ(hwcap2 & kHwcap2Wfxt, kHwcap2Wfxt);   // the core reports it, so the next lines test something
  CHECK_EQ(auxv(g, 16), hwcap);
  CHECK_EQ(auxv(g, 26), hwcap2 & ~kHwcap2Wfxt);
}

// The ID registers are the core's, whatever the release: the guest that asks the hardware's way still sees FEAT_WFxT.
TEST_CASE("test_the_id_registers_show_features_whose_hwcap_the_release_hides") {
  Proc g;
  Guest c;
  c.raw({0xd5380653u}).finish();   // mrs x19, ID_AA64ISAR2_EL1: its field 0 is WFxT
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19) & 0xf, 2);
}

TEST_CASE("test_mmap_fixed_that_wraps_past_the_top_is_refused") {
  Proc g;
  Guest c;
  c.sys(NR_mmap, {0xfffffffffffff000ull, 0x2000, 3, 0x32, ~0ull, 0}, 19).finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEnomem);
}

TEST_CASE("test_mmap_fixed_outside_guest_memory_is_refused") {
  Proc g;
  Guest c;
  c.sys(NR_mmap, {0x1000, 0x1000, 3, 0x32, ~0ull, 0}, 19)                       // below the first guest address
      .sys(NR_mmap, {0xffffffffffff0000ull, 0x10000, 3, 0x32, ~0ull, 0}, 22)     // ends exactly at 2^64
      .sys(NR_mmap, {(1ull << 52) - 0x1000, 0x2000, 3, 0x32, ~0ull, 0}, 23)      // ends above every user address
      .finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEperm);
  CHECK_EQ(g.x(22), -kEnomem);
  CHECK_EQ(g.x(23), -kEnomem);
}

TEST_CASE("test_read_and_write_move_what_fits_when_the_buffer_reaches_past_the_end") {
  Proc g;
  Guest c;
  c.sys(NR_read, {0, kTop - 16, 1 << 20}, 19)    // empty stdin: end of file, not EFAULT
      .sys(NR_write, {1, kTop - 4, 1 << 20}, 20)  // only 4 bytes exist
      .sys(NR_read, {0, 8, 16}, 21)               // below the first guest address
      .sys(NR_write, {1, kTop, 1}, 22)            // nothing exists
      .finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), 4);
  CHECK_EQ(g.x(21), -kEfault);
  CHECK_EQ(g.x(22), -kEfault);
  CHECK_EQ(g.host.out.size(), 4);
}

TEST_CASE("test_getdents64_lists_dot_and_dotdot_then_the_host_entries") {
  Proc g;
  g.host.add("/", true);
  g.host.add("/d", true);
  g.host.add("/d/a", false, "xyz");
  g.host.add("/d/sub", true);
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, kODirectory, 0}, 19)
      .sys(NR_getdents64, {3, kBuf, 4096}, 20)
      .sys(NR_getdents64, {3, kBuf + 2048, 2048}, 21)   // the end of the directory
      .finish();
  g.start(c);
  g.put_str(kPath, "/d");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 3);
  CHECK_EQ(g.x(21), 0);
  // linux_dirent64: d_ino (8), d_off (8), d_reclen (2), d_type (1), d_name
  const char *names[] = {".", "..", "a", "sub"};
  const uint8_t types[] = {4, 4, 8, 4};
  uint64_t at = kBuf;
  for (int i = 0; i < 4; i++) {
    const std::vector<uint8_t> rec = g.get(at, 32);
    const uint16_t reclen = (uint16_t) (rec[16] | rec[17] << 8);
    CHECK_EQ(reclen % 8, 0);
    CHECK_EQ(rec[18], types[i]);
    CHECK_EQ(std::string((const char *) &rec[19]), names[i]);
    CHECK_EQ(g.get64(at + 8), (uint64_t) i + 1);   // d_off
    at += reclen;
  }
  CHECK_EQ(at - kBuf, (uint64_t) g.x(20));
}

TEST_CASE("test_newfstatat_reports_a_file_a_directory_and_a_missing_path") {
  Proc g;
  g.host.add("/d", true);
  g.host.add("/d/a", false, "xyz");
  Guest c;
  c.sys(NR_newfstatat, {kAtFdcwd, kPath, kBuf, 0}, 19)
      .sys(NR_newfstatat, {kAtFdcwd, kPath2, kBuf + 256, 0}, 20)
      .sys(NR_newfstatat, {kAtFdcwd, kPath + 0x80, kBuf + 512, 0}, 21)
      .sys(NR_newfstatat, {kAtFdcwd, kPath, kBuf, 0x40}, 22)    // an unknown flag stops the run
      .finish();
  g.start(c);
  g.put_str(kPath, "/d/a");
  g.put_str(kPath2, "/d");
  g.put_str(kPath + 0x80, "/missing");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented newfstatat flags 0x40");
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), -kEnoent);
  // struct stat: st_mode at 16, st_size at 48
  CHECK_EQ(g.get32(kBuf + 16), 0100644);
  CHECK_EQ(g.get64(kBuf + 48), 3);
  CHECK_EQ(g.get32(kBuf + 256 + 16), 040755);
}

TEST_CASE("test_openat_passes_the_flags_to_the_host_and_refuses_an_unnamed_file") {
  Proc g;
  g.host.add("/f", false, "data");
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, kOCreat | kOExcl | kOWronly, 0644}, 19)   // exists
      .sys(NR_openat, {kAtFdcwd, kPath, kODirectory, 0}, 20)                    // a file
      .sys(NR_openat, {kAtFdcwd, kPath2, kOCreat | kOWronly, 0644}, 21)         // created
      .sys(NR_openat, {kAtFdcwd, kPath + 0x80, 0, 0}, 22)                       // missing
      .sys(NR_openat, {kAtFdcwd, kPath, 020000000, 0}, 23)                      // O_TMPFILE
      .finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.put_str(kPath2, "/new");
  g.put_str(kPath + 0x80, "/missing");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(23), -kEinval);                                              // O_TMPFILE without write access
  CHECK_EQ(g.x(19), -kEexist);
  CHECK_EQ(g.x(20), -kEnotdir);
  CHECK_EQ(g.x(21), 3);
  CHECK_EQ(g.x(22), -kEnoent);
  CHECK_EQ(g.host.files.count("/new"), 1);
  CHECK_EQ(g.host.last_open_flags, ARMU_HOST_O_RDONLY);   // the last open that reached the host was the read-only open of /missing
}

TEST_CASE("test_openat_relative_to_a_directory_fd") {
  Proc g;
  g.host.add("/d", true);
  g.host.add("/d/a", false, "xyz");
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, kODirectory, 0}, 19)
      .sys(NR_openat, {3, kPath2, 0, 0}, 20)
      .sys(NR_read, {4, kBuf, 16}, 21)
      .finish();
  g.start(c);
  g.put_str(kPath, "/d");
  g.put_str(kPath2, "a");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(21), 3);
  CHECK_EQ(memcmp(g.get(kBuf, 3).data(), "xyz", 3), 0);
}

// dup3 judges the two numbers before it looks at either descriptor: the same one twice is EINVAL, whether it is open, past the limit or neither; a new
// number past the limit of the table is EBADF before the old one is looked up.
TEST_CASE("test_dup3_of_one_descriptor_to_itself_is_einval_before_it_is_looked_up") {
  Proc g;
  Guest c;
  c.sys(NR_dup3, {7, 7, 0}, 19)                    // not open
      .sys(NR_dup3, {5000, 5000, 0}, 20)           // past the limit
      .sys(NR_dup3, {1, 1, 0}, 21)                 // open
      .sys(NR_dup3, {7, 7, 0x10}, 22)              // the flags come first
      .sys(NR_dup3, {7, 8, 0}, 23)                 // not open
      .sys(NR_dup3, {7, 5000, 0}, 24)              // the limit comes before the descriptor that is looked up
      .finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEinval);
  CHECK_EQ(g.x(20), -kEinval);
  CHECK_EQ(g.x(21), -kEinval);
  CHECK_EQ(g.x(22), -kEinval);
  CHECK_EQ(g.x(23), -kEbadf);
  CHECK_EQ(g.x(24), -kEbadf);
}

TEST_CASE("test_dup3_and_fcntl_share_the_file_and_set_close_on_exec") {
  Proc g;
  g.host.add("/f", false, "abcdef");
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 19)
      .sys(NR_dup3, {3, 10, kOCloexec}, 20)
      .sys(NR_fcntl, {10, 1, 0}, 21)                   // F_GETFD
      .sys(NR_fcntl, {3, 1, 0}, 22)
      .sys(NR_fcntl, {3, 0, 20}, 23)                  // F_DUPFD from 20
      .sys(NR_dup3, {3, 3, 0}, 24)                   // the same fd
      .sys(NR_read, {3, kBuf, 2}, 25)                 // "ab" through one fd
      .sys(NR_read, {10, kBuf + 8, 2}, 26)             // "cd" through the other: one shared position
      .sys(NR_fcntl, {3, 3, 0}, 27)                   // F_GETFL
      .sys(NR_close, {3}, 28)
      .sys(NR_read, {10, kBuf + 16, 8}, 29)            // still open through the copy
      .sys(NR_fcntl, {10, 1029, 0}, 18)                // F_CANCELLK: a command the layer does not have
      .finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(18), -kEinval);
  CHECK_EQ(g.x(20), 10);
  CHECK_EQ(g.x(21), 1);
  CHECK_EQ(g.x(22), 0);
  CHECK_EQ(g.x(23), 20);
  CHECK_EQ(g.x(24), -kEinval);
  CHECK_EQ(g.x(25), 2);
  CHECK_EQ(g.x(26), 2);
  CHECK_EQ(memcmp(g.get(kBuf + 8, 2).data(), "cd", 2), 0);
  CHECK_EQ(g.x(27), 0400000);   // O_RDONLY | O_LARGEFILE: a 64-bit process opens every file with O_LARGEFILE
  CHECK_EQ(g.x(28), 0);
  CHECK_EQ(g.x(29), 2);
  CHECK_EQ(memcmp(g.get(kBuf + 16, 2).data(), "ef", 2), 0);
}

TEST_CASE("test_brk_and_mmap_hand_out_zeroed_pages_and_munmap_returns_them") {
  Proc g;
  Guest c;
  // Fault in the pages before dirtying them through the engine.
  for (uint64_t at : {kBrk0, kStackLo - 0x6000}) {
    peek(c, at, 10);
    peek(c, at + kPage, 10);
  }
  c.spin();
  c.sys(NR_brk, {0}, 19)
      .sys(NR_brk, {kBrk0 + 0x2000}, 20)
      .sys(NR_brk, {kTop}, 21)                                   // beyond the room: the break stays
      .sys(NR_mmap, {0, 0x3000, 3, 0x22, ~0ull, 0}, 22)          // private anonymous
      .sys(NR_mmap, {0, 0x3000, 3, 0x22, ~0ull, 0}, 23)
      .sys(NR_munmap, {kStackLo - 0x2000, 0x1000}, 24)           // the middle page of the first area
      .sys(NR_mmap, {0, 0x1000, 3, 0x22, ~0ull, 0}, 25)          // the hole is handed out again
      .sys(NR_mmap, {kBrk0, 0x1000, 3, 0x32, ~0ull, 0}, 26)      // fixed, over the brk heap
      .sys(NR_munmap, {0, 0x1000}, 27)                           // no mapping here
      .finish();
  g.start(c);
  to_pause(g, c);
  const std::vector<uint8_t> dirt(0x2000, 0xff);
  g.put(kBrk0, dirt.data(), dirt.size());                        // the brk pages must come back zeroed
  g.put(kStackLo - 0x6000, dirt.data(), dirt.size());
  resume(g);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(27), 0);
  CHECK_EQ(g.x(19), kBrk0);
  CHECK_EQ(g.x(20), kBrk0 + 0x2000);
  CHECK_EQ(g.x(21), kBrk0 + 0x2000);
  CHECK_EQ(g.x(22), kStackLo - 0x3000);
  CHECK_EQ(g.x(23), kStackLo - 0x6000);     // the next area sits right below the first
  CHECK_EQ(g.x(24), 0);
  CHECK_EQ(g.x(25), kStackLo - 0x2000);
  CHECK_EQ(g.x(26), kBrk0);
  CHECK_EQ(g.get64(kBrk0 + 8), 0);
  CHECK_EQ(g.get64(kStackLo - 0x6000 + 8), 0);
}

TEST_CASE("test_readv_and_writev_move_each_element") {
  Proc g;
  g.host.add("/f", false, "abcdefg");
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 19)
      .sys(NR_readv, {3, kIov, 2}, 20)          // 3 bytes and 4 bytes
      .sys(NR_writev, {1, kIov + 32, 3}, 21)     // "ab", an empty element, "cd"
      .finish();
  g.start(c);
  g.put_str(kPath, "/f");
  const uint64_t rd[4] = {kBuf, 3, kBuf + 16, 4};
  g.put(kIov, rd, sizeof rd);
  const uint64_t wr[6] = {kBuf, 2, kBuf, 0, kBuf + 16, 2};
  g.put(kIov + 32, wr, sizeof wr);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), 7);
  CHECK_EQ(g.x(21), 4);
  CHECK_EQ(std::string(g.host.out.c_str()), "abde");   // the second element is empty and "de" are the first bytes of the second read buffer
}

TEST_CASE("test_getrandom_accepts_insecure_and_stops_on_other_flags") {
  Proc g;
  Guest c;
  c.sys(NR_getrandom, {kBuf, 16, 0}, 19)
      .sys(NR_getrandom, {kBuf + 16, 16, 4}, 20)   // GRND_INSECURE
      .sys(NR_getrandom, {kBuf + 32, 16, 3}, 21)   // GRND_NONBLOCK | GRND_RANDOM
      .sys(NR_getrandom, {kBuf + 48, 16, 8}, 0)    // not a flag of this kernel
      .finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented getrandom flags 0x8");
  CHECK_EQ(g.x(19), 16);
  CHECK_EQ(g.x(20), 16);
  CHECK_EQ(g.x(21), 16);
  CHECK_EQ(g.get(kBuf + 16, 1)[0], 0xab);
}

TEST_CASE("test_a_guest_that_does_not_exit_yields_when_the_budget_runs_out") {
  Proc g;
  Guest c;
  c.code.push_back(0x14000000);   // b .
  g.start(c);
  const uint64_t budget = 5000;
  g.step(budget);
  CHECK_EQ(g.result, ARMU_LINUX_YIELD);
  g.step(budget);
  CHECK_EQ(g.result, ARMU_LINUX_YIELD);
}

// linux.h: one call runs at most budget instructions, and the 1024 of armu_cpu_run more for each entry into the core. A guest that counts its own
// instructions shows how many a step ran: each lap is two (add, b). The entries are the slices of the budget, which grow by doubling from 128.
TEST_CASE("test_a_step_runs_no_more_instructions_than_its_budget_and_the_next_step_goes_on") {
  Proc g;
  Guest c;
  c.code.push_back(0x91000673);   // add x19, x19, #1
  c.code.push_back(0x17ffffff);   // b .-4
  g.start(c);
  const uint64_t budget = 5000, entries = 8;   // 128 + 256 + ... + 4096 covers 5000 in 6 slices: 8 is room for the rounding
  g.step(budget);
  CHECK_EQ(g.result, ARMU_LINUX_YIELD);
  const int64_t first = g.x(19);
  CHECK_LE(1, first);
  CHECK_LE(2 * first, (int64_t) (budget + 1024 * entries));
  g.step(budget);
  CHECK_EQ(g.result, ARMU_LINUX_YIELD);
  CHECK_LE(first + 1, g.x(19));                                            // the second step made progress
  CHECK_LE(2 * (g.x(19) - first), (int64_t) (budget + 1024 * entries));
}


TEST_CASE("test_mkdirat_applies_the_umask_and_reports_existing_and_missing_parents") {
  Proc g;
  g.host.add("/", true);
  Guest c;
  c.sys(NR_mkdirat, {kAtFdcwd, kPath, 0777}, 19)
      .sys(NR_mkdirat, {kAtFdcwd, kPath, 0777}, 20)            // exists
      .sys(NR_mkdirat, {kAtFdcwd, kPath2, 0777}, 21)           // the parent is missing
      .sys(NR_umask, {077}, 22)
      .sys(NR_mkdirat, {kAtFdcwd, kPath + 0x80, 0777}, 23)
      .finish();
  g.start(c);
  g.put_str(kPath, "/d");
  g.put_str(kPath2, "/x/y");
  g.put_str(kPath + 0x80, "/e");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), -kEexist);
  CHECK_EQ(g.x(21), -kEnoent);
  CHECK_EQ(g.x(22), 022);   // umask returns the old mask
  CHECK_EQ(g.x(23), 0);
  CHECK_EQ(g.host.last_mkdir_mode, 0700);
  CHECK_EQ(g.host.files.count("/d"), 1);
}

TEST_CASE("test_unlinkat_removes_files_and_with_removedir_directories") {
  Proc g;
  g.host.add("/", true);
  g.host.add("/f", false, "x");
  g.host.add("/d", true);
  g.host.add("/d/g", false);
  Guest c;
  c.sys(NR_unlinkat, {kAtFdcwd, kPath, 0}, 19)
      .sys(NR_unlinkat, {kAtFdcwd, kPath2, 0}, 20)             // a directory without AT_REMOVEDIR
      .sys(NR_unlinkat, {kAtFdcwd, kPath2, 0x200}, 21)         // not empty
      .sys(NR_unlinkat, {kAtFdcwd, kPath + 0x80, 0}, 22)
      .sys(NR_unlinkat, {kAtFdcwd, kPath + 0x80, 0x200}, 23)
      .sys(NR_unlinkat, {kAtFdcwd, kPath, 0x400}, 24)           // not a flag of unlinkat
      .finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.put_str(kPath2, "/d");
  g.put_str(kPath + 0x80, "/d/g");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented unlinkat flags 0x400");
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), -21);   // EISDIR
  CHECK_EQ(g.x(21), -39);   // ENOTEMPTY
  CHECK_EQ(g.x(22), 0);
  CHECK_EQ(g.x(23), -kEnoent);    // /d/g was removed by the call before
  CHECK_EQ(g.host.files.count("/f"), 0);
}

TEST_CASE("test_renameat_and_renameat2_move_a_path") {
  Proc g;
  g.host.add("/", true);
  g.host.add("/a", false, "data");
  g.host.add("/c", false);
  Guest c;
  c.sys(NR_renameat, {kAtFdcwd, kPath, kAtFdcwd, kPath2}, 19)
      .sys(NR_renameat2, {kAtFdcwd, kPath2, kAtFdcwd, kPath, 0}, 20)
      .sys(NR_renameat, {kAtFdcwd, kPath + 0x80, kAtFdcwd, kPath2}, 21)   // missing
      .sys(NR_renameat2, {kAtFdcwd, kPath, kAtFdcwd, kPath2, 2}, 22)      // missing exchange target
      .sys(NR_renameat2, {kAtFdcwd, kPath, kAtFdcwd, kPath + 0xc0, 2}, 0)
      .finish();
  g.start(c);
  g.put_str(kPath, "/a");
  g.put_str(kPath2, "/b");
  g.put_str(kPath + 0x80, "/none");
  g.put_str(kPath + 0xc0, "/c");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented renameat2 flags 0x2 (RENAME_EXCHANGE)");
  CHECK_EQ(g.x(22), -kEnoent);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), -kEnoent);
  CHECK_EQ(std::string(g.host.files.at("/a").data.c_str()), "data");
}

// The calls that change a file's mode, owner, size or names reach the host with what the guest asked for, and a mode loses its type bits.
TEST_CASE("test_chmod_chown_truncate_and_links_reach_the_host") {
  constexpr int64_t NR_symlinkat = 36, NR_linkat = 37, NR_truncate = 45, NR_ftruncate = 46, NR_fchmod = 52, NR_fchmodat = 53, NR_fchownat = 54, NR_fchown = 55;
  Proc g;
  g.host.add("/", true);
  g.host.add("/f", false, "0123456789");
  Guest c;
  c.sys(NR_fchmodat, {kAtFdcwd, kPath, 0170640}, 19)               // the type bits are dropped
      .sys(NR_fchmodat, {kAtFdcwd, kPath + 0x80, 0600}, 20)        // missing
      .sys(NR_fchownat, {kAtFdcwd, kPath, 5, 0xffffffff, 0}, 21)   // the group stays
      .sys(NR_fchownat, {kAtFdcwd, kPath, 5, 6, 0x40000000}, 22)   // a flag no kernel knows
      .sys(NR_truncate, {kPath, 4}, 23)
      .sys(NR_truncate, {kPath, ~0ull}, 24)                        // a negative length
      .sys(NR_symlinkat, {kPath2, kAtFdcwd, kPath + 0x200}, 25)
      .sys(NR_symlinkat, {kPath2, kAtFdcwd, kPath + 0x200}, 26)    // exists
      .sys(NR_linkat, {kAtFdcwd, kPath, kAtFdcwd, kPath + 0x180, 0}, 27)
      .sys(NR_linkat, {kAtFdcwd, kPath, kAtFdcwd, kPath + 0x180, 0}, 28)   // exists
      .sys(NR_openat, {kAtFdcwd, kPath, 2, 0}, 12)
      .sys(NR_fchmod, {3, 07777}, 29)
      .sys(NR_fchown, {3, 1, 2}, 30)
      .sys(NR_ftruncate, {3, 2}, 9)
      .sys(NR_ftruncate, {3, ~0ull}, 10)
      .sys(NR_ftruncate, {99, 0}, 11)                              // not a descriptor
      .finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.put_str(kPath + 0x80, "/none");
  g.put_str(kPath + 0x200, "/s");
  g.put_str(kPath + 0x180, "/h");
  g.put_str(kPath2, "target");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), -kEnoent);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.x(22), -kEinval);
  CHECK_EQ(g.x(23), 0);
  CHECK_EQ(g.x(24), -kEinval);
  CHECK_EQ(g.x(25), 0);
  CHECK_EQ(g.x(26), -kEexist);
  CHECK_EQ(g.x(27), 0);
  CHECK_EQ(g.x(28), -kEexist);
  CHECK_EQ(g.x(29), 0);
  CHECK_EQ(g.host.last_chmod_mode, 07777u);
  CHECK_EQ(g.x(30), 0);
  CHECK_EQ(g.host.last_uid, 1u);
  CHECK_EQ(g.host.last_gid, 2u);
  CHECK_EQ(g.x(9), 0);
  CHECK_EQ(g.x(10), -kEinval);
  CHECK_EQ(g.x(11), -9);
  CHECK_EQ(g.host.files.at("/f").data.size(), 2u);
  CHECK_EQ(std::string(g.host.files.at("/s").data.c_str()), "target");
  CHECK_EQ(g.host.files.at("/h").data.size(), 4u);   // this host copies the file at the time of the link
}

// statfs asks the host and puts its answer in the fields of struct statfs; a descriptor of a pipe answers for itself.
TEST_CASE("test_statfs_reports_the_host_numbers") {
  constexpr int64_t NR_statfs = 43, NR_fstatfs = 44;
  Proc g;
  g.host.add("/", true);
  g.host.add("/f", false);
  Guest c;
  c.sys(NR_statfs, {kPath, kBuf}, 19)
      .sys(NR_statfs, {kPath + 0x80, kBuf + 256}, 20)       // missing
      .sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 12)
      .sys(NR_fstatfs, {3, kBuf + 512}, 21)
      .sys(NR_fstatfs, {99, kBuf + 768}, 22)
      .finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.put_str(kPath + 0x80, "/none");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), -kEnoent);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.x(22), -9);
  CHECK_EQ(g.get64(kBuf), 0x01021994u);
  CHECK_EQ(g.get64(kBuf + 8), 4096u);
  CHECK_EQ(g.get64(kBuf + 16), 100u);   // blocks
  CHECK_EQ(g.get64(kBuf + 24), 40u);    // free
  CHECK_EQ(g.get64(kBuf + 64), 255u);   // f_namelen
  CHECK_EQ(g.get64(kBuf + 512 + 16), 100u);
}

TEST_CASE("test_utimensat_passes_nanoseconds_now_and_omit") {
  Proc g;
  g.host.add("/f", false);
  Guest c;
  c.sys(NR_utimensat, {kAtFdcwd, kPath, kBuf, 0}, 19)         // atime 7.5 s, mtime omitted
      .sys(NR_utimensat, {kAtFdcwd, kPath, 0, 0}, 20)         // both now
      .sys(NR_utimensat, {kAtFdcwd, kPath + 0x80, 0, 0}, 21)  // missing
      .sys(NR_utimensat, {kAtFdcwd, kPath, kBuf + 64, 0}, 22) // tv_nsec out of range
      .finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.put_str(kPath + 0x80, "/none");
  const uint64_t t[4] = {7, 500000000, 0, 0x3ffffffe};          // UTIME_OMIT
  g.put(kBuf, t, sizeof t);
  const uint64_t bad[4] = {1, 1000000000, 0, 0};
  g.put(kBuf + 64, bad, sizeof bad);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), -kEnoent);
  CHECK_EQ(g.x(22), -kEinval);
  CHECK_EQ(g.host.atime_ns, 5000000000ll);   // the second call set both to the host clock
  CHECK_EQ(g.host.mtime_ns, 5000000000ll);
}

TEST_CASE("test_readlinkat_copies_the_target_without_a_terminator") {
  Proc g;
  g.host.add("/l", false, "target");
  g.host.files["/l"].link = true;
  g.host.add("/f", false);
  Guest c;
  c.sys(NR_readlinkat, {kAtFdcwd, kPath, kBuf, 100}, 19)
      .sys(NR_readlinkat, {kAtFdcwd, kPath, kBuf + 128, 3}, 20)    // truncated
      .sys(NR_readlinkat, {kAtFdcwd, kPath2, kBuf + 256, 100}, 21) // not a link
      .sys(NR_readlinkat, {kAtFdcwd, kPath, kBuf, 0}, 22)
      .sys(NR_readlinkat, {kAtFdcwd, kPath, kBuf + 512, 8192}, 23)   // a buffer larger than PATH_MAX still gets the target
      .finish();
  g.start(c);
  g.put_str(kPath, "/l");
  g.put_str(kPath2, "/f");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 6);
  CHECK_EQ(g.x(20), 3);
  CHECK_EQ(g.x(21), -kEinval);
  CHECK_EQ(g.x(22), -kEinval);
  CHECK_EQ(g.x(23), 6);
  CHECK_EQ(g.get(kBuf, 6)[5], 't');
  CHECK_EQ(g.get(kBuf + 128, 3)[2], 'r');
}

TEST_CASE("test_faccessat_checks_existence_and_the_mode_bits") {
  Proc g;
  g.host.add("/f", false);   // mode 0644
  g.host.add("/d", true);    // mode 0755
  Guest c;
  c.sys(NR_faccessat, {kAtFdcwd, kPath, 0}, 19)
      .sys(NR_faccessat, {kAtFdcwd, kPath, 6}, 20)         // R_OK | W_OK
      .sys(NR_faccessat, {kAtFdcwd, kPath, 1}, 21)         // X_OK on a file without an execute bit
      .sys(NR_faccessat, {kAtFdcwd, kPath2, 1}, 22)        // X_OK on a directory
      .sys(NR_faccessat, {kAtFdcwd, kPath + 0x80, 0}, 23)
      .sys(NR_faccessat2, {kAtFdcwd, kPath, 4, 0}, 24)
      .sys(NR_faccessat, {kAtFdcwd, kPath, 8}, 25)         // not a mode bit
      .finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.put_str(kPath2, "/d");
  g.put_str(kPath + 0x80, "/none");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), -13);   // EACCES
  CHECK_EQ(g.x(22), 0);
  CHECK_EQ(g.x(23), -kEnoent);
  CHECK_EQ(g.x(24), 0);
  CHECK_EQ(g.x(25), -kEinval);
}

TEST_CASE("test_getgroups_has_no_supplementary_groups") {
  Proc g;
  Guest c;
  c.sys(NR_getgroups, {0, 0}, 19).sys(NR_getgroups, {4, kBuf}, 20).sys(NR_getgroups, {~0ull, kBuf}, 21).finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), -kEinval);
}

TEST_CASE("test_nanosleep_and_clock_nanosleep_wait_on_the_host") {
  Proc g;
  Guest c;
  c.sys(NR_nanosleep, {kBuf, 0}, 19)                       // 1.5 s
      .sys(NR_nanosleep, {kBuf + 16, 0}, 20)               // tv_nsec out of range
      .sys(NR_clock_nanosleep, {1, 0, kBuf, 0}, 21)        // 1.5 s on the monotonic clock
      .sys(NR_clock_nanosleep, {0, 1, kBuf + 32, 0}, 22)   // absolute: the realtime clock reads 5 s, the deadline is 7 s
      .sys(NR_clock_nanosleep, {0, 1, kBuf + 48, 0}, 23)   // absolute, in the past: no wait
      .finish();
  g.start(c);
  const uint64_t a[2] = {1, 500000000}, b[2] = {0, 1000000000}, d[2] = {7, 0}, e[2] = {3, 0};
  g.put(kBuf, a, 16); g.put(kBuf + 16, b, 16); g.put(kBuf + 32, d, 16); g.put(kBuf + 48, e, 16);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), -kEinval);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.x(22), 0);
  CHECK_EQ(g.x(23), 0);
  CHECK_EQ(g.host.slept_ns, 1500000000ll + 1500000000ll + 2000000000ll);
}

TEST_CASE("test_sysinfo_reports_the_guest_memory") {
  Proc g;
  Guest c;
  c.sys(NR_sysinfo, {kBuf}, 19).finish();
  g.start(c);
  g.host.now_ns += 3000000000ll;
  g.run();
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.get64(kBuf), 3);                 // uptime: the seconds of the monotonic clock since the run began
  CHECK_EQ(g.get64(kBuf + 32), kMemSize);     // totalram
  CHECK_LE(g.get64(kBuf + 40), kMemSize);     // freeram
  CHECK_EQ(g.get(kBuf + 80, 2)[0], 1);        // procs
  CHECK_EQ(g.get32(kBuf + 104), 1);           // mem_unit
}



TEST_CASE("test_munmap_ranges_outside_user_space_return_einval") {
  Proc g;
  Guest c;
  c.sys(NR_munmap, {kStackLo, ~0ull}, 19)
      .sys(NR_munmap, {0xfffffffffffff000ull, 0x2000}, 20)
      .sys(NR_munmap, {0xffffffffffffe000ull, 0x1000}, 21)
      .finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEinval);
  CHECK_EQ(g.x(20), -kEinval);
  CHECK_EQ(g.x(21), -kEinval);
}

TEST_CASE("test_mmap_and_brk_with_huge_arguments_return_errno_and_keep_the_break") {
  Proc g;
  Guest c;
  c.sys(NR_mmap, {0, ~0ull, 3, 0x22, ~0ull, 0}, 19)
      .sys(NR_mmap, {0xfffffffffffff000ull, 0x1000, 3, 0x32, ~0ull, 0}, 20)
      .sys(NR_mmap, {0, 0xfffffffffffff001ull, 3, 0x22, ~0ull, 0}, 21)
      .sys(NR_mmap, {0x1000, 0x1000, 3, 0x32, ~0ull, 0}, 22)   // below the first guest address
      .sys(NR_mmap, {0x20000001, 0x1000, 3, 0x32, ~0ull, 0}, 23)  // not page aligned
      .sys(NR_brk, {~0ull}, 24)
      .sys(NR_brk, {0}, 25)
      .sys(NR_brk, {kStackLo + 1}, 26)
      .finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEnomem);
  CHECK_EQ(g.x(20), -kEnomem);
  CHECK_EQ(g.x(21), -kEnomem);
  CHECK_EQ(g.x(22), -kEperm);
  CHECK_EQ(g.x(23), -kEinval);
  CHECK_EQ(g.x(24), kBrk0);
  CHECK_EQ(g.x(25), kBrk0);
  CHECK_EQ(g.x(26), kBrk0);
}

TEST_CASE("test_read_write_and_vectors_with_lengths_past_the_end_return_what_fits_or_efault") {
  Proc g;
  Guest c;
  c.sys(NR_read, {0, ~0ull, ~0ull}, 19)            // an address that wraps
      .sys(NR_write, {1, ~0ull, 16}, 20)
      .sys(NR_read, {0, kBuf, ~0ull}, 21)          // the buffer does not end inside the address space: EFAULT before any byte moves
      .sys(NR_write, {1, kTop - 8, ~0ull}, 22)
      .sys(NR_readv, {0, kIov, ~0ull}, 23)         // a huge element count
      .sys(NR_writev, {1, kIov, 1025}, 24)
      .sys(NR_writev, {1, kIov, 0}, 25)
      .sys(NR_writev, {1, ~0ull - 7, 2}, 26)       // the iovec array wraps
      .sys(NR_writev, {1, kTop - 16, 2}, 27)       // the second element is outside memory: the vector is read whole first, so nothing moves
      .sys(NR_read, {~0ull, kBuf, 1}, 28)
      .sys(NR_read, {1ull << 40, kBuf, 1}, 29)
      .finish();
  g.start(c);
  const uint64_t iov0[2] = {kTop - 8, ~0ull};
  g.put(kIov, iov0, sizeof iov0);
  const uint64_t last[2] = {kTop - 4, 4};
  g.put(kTop - 16, last, sizeof last);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEfault);
  CHECK_EQ(g.x(20), -kEfault);
  CHECK_EQ(g.x(21), -kEfault);
  CHECK_EQ(g.x(22), -kEfault);
  CHECK_EQ(g.x(23), -kEinval);
  CHECK_EQ(g.x(24), -kEinval);
  CHECK_EQ(g.x(25), 0);
  CHECK_EQ(g.x(26), -kEfault);
  CHECK_EQ(g.x(27), -kEfault);
  CHECK_EQ(g.x(28), -kEbadf);
  CHECK_EQ(g.x(29), 0);  // The low word names the empty standard input.
}

TEST_CASE("test_pointers_at_the_end_of_memory_and_unterminated_paths_return_efault_or_enametoolong") {
  Proc g;
  g.host.add("/", true);
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kTop, 0}, 19)           // the path starts outside memory
      .sys(NR_openat, {kAtFdcwd, ~0ull, 0}, 20)
      .sys(NR_openat, {kAtFdcwd, 0, 0}, 21)
      .sys(NR_openat, {kAtFdcwd, kTop - 1, 0}, 22)    // a non-zero last byte: the terminator would be outside memory
      .sys(NR_openat, {kAtFdcwd, kBuf, 0}, 23)        // 5000 bytes without a terminator
      .sys(NR_newfstatat, {kAtFdcwd, kTop, kBuf, 0}, 24)
      .sys(NR_openat, {kAtFdcwd, kPath2, 0}, 25)      // "/" opens
      .sys(NR_getdents64, {3, kTop - 8, 100}, 26)
      .sys(NR_getdents64, {3, ~0ull - 3, 100}, 27)
      .sys(NR_fstat, {1, kTop - 100}, 28)
      .sys(NR_getcwd, {kTop - 1, 100}, 29)
      .sys(NR_getcwd, {~0ull, 100}, 30)
      .sys(NR_uname, {kTop - 10}, 18)
      .finish();
  g.start(c);
  g.put(kTop - 1, "a", 1);
  const std::string long_path(5000, 'a');
  g.put(kBuf, long_path.data(), long_path.size());
  g.put_str(kPath2, "/");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEfault);
  CHECK_EQ(g.x(20), -kEfault);
  CHECK_EQ(g.x(21), -kEfault);
  CHECK_EQ(g.x(22), -kEfault);
  CHECK_EQ(g.x(23), -kEnametoolong);
  CHECK_EQ(g.x(24), -kEfault);
  CHECK_EQ(g.x(25), 3);
  CHECK_EQ(g.x(26), -kEfault);
  CHECK_EQ(g.x(27), -kEfault);
  CHECK_EQ(g.x(28), -kEfault);
  CHECK_EQ(g.x(29), -kEfault);
  CHECK_EQ(g.x(30), -kEfault);
  CHECK_EQ(g.x(18), -kEfault);
}

TEST_CASE("test_system_calls_with_out_of_range_numbers_return_errno") {
  Proc g;
  g.host.add("/", true);
  g.host.add("/f", false, "x");
  Guest c;
  c.sys(NR_close, {1ull << 40}, 19)
      .sys(NR_dup3, {1, 1ull << 40, 0}, 20)
      .sys(NR_fcntl, {1, 0, ~0ull}, 21)                   // F_DUPFD with a huge minimum
      .sys(NR_rt_sigaction, {~0ull, 0, 0, 8}, 22)
      .sys(NR_rt_sigaction, {2, kTop - 8, 0, 8}, 23)      // the action does not fit
      .sys(NR_rt_sigprocmask, {99, kBuf, 0, 8}, 24)
      .sys(NR_rt_sigprocmask, {0, kTop - 4, 0, 8}, 25)
      .sys(NR_getgroups, {~0ull}, 26)
      .sys(NR_getrandom, {kBuf, ~0ull, 0}, 27)             // the bytes that fit the mapping
      .sys(NR_getrandom, {kTop - 8, 256, 0}, 28)          // the 8 bytes up to the end of memory
      .sys(NR_clock_gettime, {0, kTop - 8}, 29)
      .sys(NR_readlinkat, {kAtFdcwd, kPath, kTop - 1, ~0ull}, 30)
      .sys(NR_getcwd, {kBuf, 0}, 18)
      .finish();
  g.start(c);
  g.put_str(kPath, "/f");
  const uint64_t act[4] = {0, 0, 0, 0};
  g.put(kBuf, act, sizeof act);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);  // close(0)
  CHECK_EQ(g.x(20), 0);  // dup3(1, 0, 0)
  CHECK_EQ(g.x(21), -kEinval);
  CHECK_EQ(g.x(22), -kEinval);
  CHECK_EQ(g.x(23), -kEfault);
  CHECK_EQ(g.x(24), -kEinval);
  CHECK_EQ(g.x(25), -kEfault);
  CHECK_EQ(g.x(26), -kEinval);
  CHECK_EQ(g.x(27), kBrk0 - kBuf);                         // up to the first page that is not mapped
  CHECK_EQ(g.x(28), 8);
  CHECK_EQ(g.x(29), -kEfault);
  CHECK_EQ(g.x(30), -kEinval);   // The signed buffer size is negative.
  CHECK_EQ(g.x(18), -kErange);
}

TEST_CASE("test_sleeps_of_times_that_overflow_do_not_trap") {
  Proc g;
  g.host.add("/", true);
  g.host.add("/f", false, "x");
  Guest c;
  c.sys(NR_clock_nanosleep, {1, 0, kTop - 8}, 22)
      .sys(NR_clock_nanosleep, {0, 1, kIov}, 21)
      .sys(NR_nanosleep, {kIov}, 20)
      .finish();
  g.start(c);
  g.put_str(kPath, "/f");
  const int64_t big[2] = {INT64_MAX, 999999999};
  g.put(kIov, big, sizeof big);
  REQUIRE_EQ(armu_linux_set_wait_for_signal(g.p, 1), ARMU_OK);
  g.run();
  // A time beyond the clock has no deadline. Only an outside signal can end this sleep.
  REQUIRE_EQ(g.result, ARMU_LINUX_WAIT);
  CHECK_EQ(g.out.timeout_ns, -1);
  REQUIRE_EQ(armu_linux_set_wait_for_signal(g.p, 0), ARMU_OK);
  CHECK_EQ(g.step(), ARMU_LINUX_STOP);
  CHECK_EQ(g.out.reason, ARMU_STOP_DEADLOCK);
  CHECK_EQ(g.host.slept_ns, 0);
  CHECK_EQ(g.x(22), -kEfault);
}

TEST_CASE("test_an_unknown_system_call_number_is_enosys") {
  Proc g;
  Guest c;
  c.sys(~0ull, {}, 19).sys(1000, {}, 20).finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), (uint64_t)-38);
  CHECK_EQ(g.x(20), (uint64_t)-38);
}

// The layer has no io_uring: it answers as a kernel that switched it off does, EPERM, whatever the arguments are.
TEST_CASE("test_io_uring_setup_answers_as_a_kernel_with_io_uring_disabled_does") {
  Proc g;
  Guest c;
  c.sys(425, {4, kBuf}, 19).sys(425, {0, 8}, 20).finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -1);
  CHECK_EQ(g.x(20), -1);
}

// The layer reports Linux 5.10 (linux.h). A later call without a backport answers ENOSYS whatever the arguments are, so that a program
// that probes for it goes on without it. The numbers are those of the pinned table: landlock_add_rule (5.13), futex_waitv (5.16),
// cachestat (6.5), fchmodat2 (6.6), mseal (6.10).
TEST_CASE("test_a_call_added_after_the_baseline_kernel_answers_enosys") {
  Proc g;
  Guest c;
  c.sys(NR_landlock_add_rule, {~0ull, 1, kBuf}, 20).sys(NR_futex_waitv, {}, 21).sys(NR_cachestat, {}, 22).sys(NR_fchmodat2, {}, 23).sys(NR_mseal, {}, 24).finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  for (int r = 20; r <= 24; r++) CHECK_EQ(g.x(r), -38);
}

// A call the baseline kernel has but the layer does not implement stops by name, whether its row is out of scope (mount) or todo (inotify_init1). process_madvise
// is the newest of the calls of 5.10: it is not absent.
TEST_CASE("test_a_call_of_the_baseline_kernel_that_the_layer_lacks_answers_an_errno") {
  const struct { uint64_t nr; int result; } cases[] = {
    {NR_mount, -1},
    {NR_inotify_init1, -38},
    {NR_process_madvise, -38},
  };
  for (const auto &k : cases) {
    Proc g;
    Guest c;
    c.sys(k.nr, {}, 19).finish();
    g.start(c);
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(19), k.result);
  }
}

TEST_CASE("test_uname_reports_the_baseline_release") {
  Proc g;
  Guest c;
  c.sys(NR_uname, {kBuf}, 19).finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  const std::vector<uint8_t> release = g.get(kBuf + 2 * 65, 65);
  CHECK_EQ(std::string((const char *) release.data()), "5.10.0");
}

TEST_CASE("uname_machine_follows_personality") {
  Proc g;
  Guest c;
  constexpr uint64_t machine = kBuf + 4 * 65;
  c.sys(NR_personality, {8}, 19)  // PER_LINUX32
      .sys(NR_uname, {kBuf}, 20)
      .sys(NR_personality, {0}, 21)
      .sys(NR_uname, {kBuf + 512}, 22)
      .finish();
  g.start(c);
  g.run();
  REQUIRE_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(text(g, machine, 65), "armv8l");
  CHECK_EQ(g.x(21), 8);
  CHECK_EQ(g.x(22), 0);
  CHECK_EQ(text(g, machine + 512, 65), "aarch64");
}

// Loads a one-segment file after patching it, in a process of its own. Returns the result of armu_linux_exec.
int32_t exec_patched(std::string *message, uint64_t at, uint64_t value, size_t width, uint64_t at2 = 0, uint64_t value2 = 0, size_t width2 = 0) {
  Fake host;
  armu_host table = kTable;
  table.user = &host;
  const armu_linux_config cfg = config_for(&table);
  armu_linux *p = nullptr;
  REQUIRE_EQ(armu_linux_new(&cfg, &p), ARMU_OK);
  Guest c;
  c.finish();
  std::vector<uint8_t> file = elf_of(c.code);
  memcpy(file.data() + at, &value, width);
  memcpy(file.data() + at2, &value2, width2);
  const char *argv[] = {"guest", nullptr};
  const int32_t r = armu_linux_exec(p, file.data(), file.size(), argv, argv + 1);
  *message = armu_linux_message(p);
  armu_linux_free(p);
  Proc read;
  ProgramSource source;
  source.file = file;
  CHECK_EQ(read.exec_source(source), r);
  CHECK_EQ(std::string(armu_linux_message(read.p)), *message);
  CHECK_EQ(source.outside, 0);
  return r;
}

TEST_CASE("test_elf_files_with_wrapping_or_out_of_file_segments_are_refused_with_a_message") {
  std::string m[14];
  const int32_t r0 = exec_patched(&m[0], 96, 0x10000000, 8);          // p_filesz far past the file
  const int32_t r1 = exec_patched(&m[1], 72, ~0ull, 8);               // p_offset at the top
  const int32_t r2 = exec_patched(&m[2], 80, 0xfffffffffffff000ull, 8);   // p_vaddr whose segment wraps
  const int32_t r3 = exec_patched(&m[3], 80, 0xffffffffffffeff0ull, 8);   // ends in the last page
  const int32_t r4 = exec_patched(&m[4], 80, 0x10000000, 8);          // beyond guest memory
  const int32_t r5 = exec_patched(&m[5], 32, ~0ull, 8);               // e_phoff past the file
  const int32_t r6 = exec_patched(&m[6], 56, 0xffff, 2);              // e_phnum past the file
  const int32_t r7 = exec_patched(&m[7], 24, ~0ull, 8);               // e_entry outside the segment
  const int32_t r8 = exec_patched(&m[8], 104, 0, 8);                  // p_memsz 0: no loadable segment
  const int32_t r9 = exec_patched(&m[9], 64, 3, 4);                   // the only segment is PT_INTERP: nothing to load
  const int32_t r10 = exec_patched(&m[10], 16, 3, 2);                 // ET_DYN loads at the base the layer chooses
  const int32_t r11 = exec_patched(&m[11], 112, 0x100000, 8);         // an alignment the base does not meet: only ET_DYN checks it
  const int32_t r12 = exec_patched(&m[12], 16, 3, 2, 112, 0x100000, 8);
  const int32_t r13 = exec_patched(&m[13], 16, 3, 2, 112, 3, 8);      // an alignment that is no power of two: the file states it
  CHECK_EQ(r0, ARMU_ERR_FORMAT);
  CHECK_EQ(r1, ARMU_ERR_FORMAT);
  CHECK_EQ(r2, ARMU_ERR_FORMAT);                // a wrap is a property of the file: no larger memory would load it
  CHECK_EQ(r3, ARMU_ERR_FORMAT);
  CHECK_EQ(r4, ARMU_ERR_NOMEM);
  CHECK_EQ(r5, ARMU_ERR_FORMAT);
  CHECK_EQ(r6, ARMU_ERR_FORMAT);
  CHECK_EQ(r7, ARMU_ERR_FORMAT);
  CHECK_EQ(r8, ARMU_ERR_FORMAT);
  CHECK_EQ(r9, ARMU_ERR_FORMAT);
  CHECK_EQ(r10, ARMU_OK);
  CHECK_EQ(r11, ARMU_OK);                       // ET_EXEC ignores the alignment
  CHECK_EQ(r12, ARMU_OK);                       // the layer places an ET_DYN file at a multiple of its alignment
  CHECK_EQ(r13, ARMU_ERR_FORMAT);               // the layer chooses the base, so a defect of the alignment is one of the file
  CHECK_EQ(std::string(m[0].c_str()), "PT_LOAD segment is outside the file");
  CHECK_EQ(std::string(m[1].c_str()), "PT_LOAD segment is outside the file");
  CHECK_EQ(std::string(m[2].c_str()), "PT_LOAD segment wraps the address space");
  CHECK_EQ(std::string(m[3].c_str()), "PT_LOAD segment wraps the address space");
  CHECK_EQ(std::string(m[4].c_str()), "PT_LOAD segment is outside guest memory");
  CHECK_EQ(std::string(m[5].c_str()), "ELF program header table is missing or outside the file");
  CHECK_EQ(std::string(m[6].c_str()), "ELF program header table is missing or outside the file");
  CHECK_EQ(std::string(m[7].c_str()), "ELF entry point is outside the loaded segments");
  CHECK_EQ(std::string(m[8].c_str()), "ELF file has no PT_LOAD segment");
  CHECK_EQ(std::string(m[9].c_str()), "the interpreter cannot be used: errno 8");   // the segment now holds a PT_INTERP that is no path
}

// The loader on every truncation of a file and on every header byte set to 0, 0x80 and 0xff: it neither crashes nor reports success for an image
// that is not whole pages inside the mapped memory with its entry point inside; an error message is cut to the buffer and ends in a NUL.
TEST_CASE("test_the_elf_loader_refuses_or_places_every_truncated_and_damaged_file") {
  armu_config cfg = ARMU_CONFIG_INIT;
  armu_engine *e = nullptr;
  REQUIRE_EQ(armu_engine_new(&cfg, &e), ARMU_OK);
  REQUIRE_EQ(armu_mem_map(e, 0x400000, 0x10000, ARMU_PROT_R | ARMU_PROT_W | ARMU_PROT_X, nullptr), ARMU_OK);
  Guest c;
  c.finish();
  const std::vector<uint8_t> whole = elf_of(c.code, 0, 0);   // one page, inside the window of the canary
  int bad_code = 0, bad_image = 0, loaded = 0, refused = 0;
  const auto load = [&](const uint8_t *file, size_t n) {
    armu_elf_image im = {};
    char err[64];
    std::vector<uint8_t> canary(0x10000, 0xa5);   // the loader may write only inside the image it reports
    armu_mem_write(e, 0x400000, canary.data(), canary.size());
    const int32_t r = armu_elf_load(e, file, n, 0, &im, err, sizeof err);
    if (r == ARMU_OK) {
      loaded++;
      std::vector<uint8_t> after(0x10000);
      if (armu_mem_read(e, 0x400000, after.data(), after.size()) != ARMU_OK) bad_image++;
      else if (im.lo >= 0x400000 && im.hi <= 0x410000 && im.lo <= im.hi) {
        for (uint64_t a = 0x400000; a < 0x410000; a++) {
          if ((a < im.lo || a >= im.hi) && after[a - 0x400000] != 0xa5) { bad_image++; break; }
        }
      }
      if (!(im.lo < im.hi && im.lo % 4096 == 0 && im.hi % 4096 == 0 && im.lo >= 0x400000 && im.hi <= 0x410000 && im.entry >= im.lo && im.entry < im.hi)) bad_image++;
    } else {
      refused++;
      if (r != ARMU_ERR_FORMAT && r != ARMU_ERR_UNIMPL && r != ARMU_ERR_UNMAPPED) bad_code++;
    }
  };
  for (size_t n = 0; n <= whole.size(); n++) load(whole.data(), n);
  for (size_t at = 0; at < 120; at++) {
    for (const uint8_t v : {0x00, 0x80, 0xff}) {
      std::vector<uint8_t> file = whole;
      file[at] = v;
      load(file.data(), file.size());
    }
  }
  CHECK_EQ(bad_code, 0);
  CHECK_EQ(bad_image, 0);
  CHECK_LE(1, loaded);    // the sweep reaches the success path
  CHECK_LE(1, refused);
  // The message is cut to the buffer: a canary after err_n bytes stays, and a buffer of one byte or more ends in a NUL.
  uint8_t cut[10];
  for (size_t n = 0; n <= 9; n++) {
    memset(cut, 0xaa, sizeof cut);
    armu_elf_image im = {};
    CHECK_EQ(armu_elf_load(e, whole.data(), 10, 0, &im, reinterpret_cast<char *>(cut), n), ARMU_ERR_FORMAT);
    CHECK_EQ(cut[n], 0xaa);
    CHECK_EQ(n == 0 ? cut[0] == 0xaa : memchr(cut, 0, n) != nullptr, 1);   // no room: untouched
  }
  { std::vector<uint8_t> other = whole; other[18] = 62; armu_elf_image im = {}; CHECK_EQ(armu_elf_load(e, other.data(), other.size(), 0, &im, nullptr, 0), ARMU_ERR_UNIMPL); }   // EM_X86_64
  armu_engine_free(e);
}

TEST_CASE("test_a_short_file_and_a_null_file_are_refused") {
  Fake host;
  armu_host table = kTable;
  table.user = &host;
  const armu_linux_config cfg = config_for(&table);
  armu_linux *p = nullptr;
  REQUIRE_EQ(armu_linux_new(&cfg, &p), ARMU_OK);
  const uint8_t tiny[10] = {0x7f, 'E', 'L', 'F'};
  const char *argv[] = {"guest", nullptr};
  const int32_t r = armu_linux_exec(p, tiny, sizeof tiny, argv, argv + 1);
  CHECK_EQ(r, ARMU_ERR_FORMAT);
  CHECK_EQ(std::string(armu_linux_message(p)), "not an ELF file: shorter than the ELF header");
  const int32_t again = armu_linux_exec(p, nullptr, 0, argv, argv + 1);
  CHECK_EQ(again, ARMU_ERR_ARG);
  armu_linux_free(p);
}

TEST_CASE("test_arguments_that_do_not_fit_on_the_stack_are_refused") {
  Fake host;
  armu_host table = kTable;
  table.user = &host;
  const armu_linux_config cfg = config_for(&table, 16ull << 20);   // the stack is 2 MiB
  armu_linux *p = nullptr;
  REQUIRE_EQ(armu_linux_new(&cfg, &p), ARMU_OK);
  Guest c;
  c.finish();
  const std::vector<uint8_t> file = elf_of(c.code);
  const std::vector<const char *> many(2000001, "");       // 2,000,000 strings take 2 MB less a page, their pointers 16 MB: more than the memory above the stack
  std::vector<const char *> argv = many;
  argv.back() = nullptr;
  const char *envp[] = {nullptr};
  const int32_t r = armu_linux_exec(p, file.data(), file.size(), argv.data(), envp);
  CHECK_EQ(r, ARMU_ERR_NOMEM);
  CHECK_EQ(std::string(armu_linux_message(p)), "the arguments and the environment do not fit on the stack");
  armu_linux_outcome o = {};
  CHECK_EQ(armu_linux_step(p, 0, &o), ARMU_ERR_STATE);   // stepped without a program
  armu_linux_free(p);
  armu_linux *q = nullptr;
  REQUIRE_EQ(armu_linux_new(&cfg, &q), ARMU_OK);
  const std::string huge(3 << 20, 'x');                // one string longer than the stack
  const char *one[] = {huge.c_str(), nullptr};
  CHECK_EQ(armu_linux_exec(q, file.data(), file.size(), one, envp), ARMU_ERR_NOMEM);
  armu_linux_free(q);
}

// armu_linux_config.code_chunk_insns is armu_config.code_chunk_insns of the engine of a process: the program runs alike with each, its decoded
// code is smaller in chunks, which are the default, than in whole pages, and no other number makes a process.
TEST_CASE("test_a_process_takes_the_words_of_a_chunk_of_decoded_code") {
  uint64_t held[3] = {0, 0, 0};
  const uint32_t words[3] = {0, ARMU_LINUX_CODE_CHUNK_INSNS_DEFAULT, ARMU_CODE_CHUNK_INSNS_WHOLE_PAGE};
  for (int k = 0; k < 3; k++) {
    Fake host;
    armu_host table = kTable;
    table.user = &host;
    armu_linux *p = nullptr;
    armu_linux_config cfg = config_for(&table);
    cfg.code_chunk_insns = words[k];
    REQUIRE_EQ(armu_linux_new(&cfg, &p), ARMU_OK);
    // Four pages of code of which a branch to the next page runs in each, and the exit in the last.
    Guest c;
    for (int page = 0; page < 3; page++) {
      c.raw({0x14000400});                                  // b to the same place in the next page
      c.code.resize(c.code.size() + 1023, 0xd503201f);      // nop
    }
    c.sys(NR_exit_group, {7});
    const std::vector<uint8_t> file = elf_of(c.code, 0);
    const char *argv[] = {"guest", nullptr};
    REQUIRE_EQ(armu_linux_exec(p, file.data(), file.size(), argv, argv + 1), ARMU_OK);
    armu_linux_outcome o = {};
    CHECK_EQ(armu_linux_step(p, 0, &o), ARMU_OK);
    CHECK_EQ(o.kind, ARMU_LINUX_EXIT);
    CHECK_EQ(o.code, 7);
    held[k] = armu_code_cache_bytes(p->eng);
    armu_linux_free(p);
  }
  CHECK_EQ(held[0], held[1]);                  // the layer's default is chunks of 32 words
  CHECK_EQ(held[1] < held[2], 1);
  CHECK_EQ(held[2] >= 4 * 32 * 1024, 1);       // four whole pages
  CHECK_LE(held[1], 2 * 32 * 1024);            // the chunks that ran, of five pages (the code starts 0x78 into its first page): two blocks at most
  armu_host table = kTable;
  armu_linux *p = nullptr;
  for (uint32_t bad : {1u, 16u, 48u, 2048u}) {
    armu_linux_config cfg = config_for(&table);
    cfg.code_chunk_insns = bad;
    CHECK_EQ(armu_linux_new(&cfg, &p), ARMU_ERR_ARG);
  }
  armu_linux_config too_deep = config_for(&table);
  too_deep.first_touch_frames = 129;
  CHECK_EQ(armu_linux_new(&too_deep, &p), ARMU_ERR_ARG);
  CHECK_EQ((uintptr_t) p, 0);
}

// Zero-length transfers succeed at any address, as Linux does, and armu_mem_write does.
TEST_CASE("test_getrandom_and_readlinkat_with_nothing_to_write_succeed_at_any_address") {
  Proc g;
  g.host.add("/e", false, "");
  g.host.files["/e"].link = true;
  Guest c;
  c.sys(NR_getrandom, {0, 0, 1}, 19)               // the probe some runtimes make: getrandom(NULL, 0, GRND_NONBLOCK)
      .sys(NR_getrandom, {~0ull, 0, 0}, 20)
      .sys(NR_readlinkat, {kAtFdcwd, kPath, 0, 100}, 21)   // an empty target to a null buffer
      .finish();
  g.start(c);
  g.put_str(kPath, "/e");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), 0);
}

TEST_CASE("test_munmap_of_a_range_that_wraps_only_when_rounded_up_to_a_page_returns_einval") {
  Proc g;
  Guest c;
  c.sys(NR_munmap, {0x1000000, ~0ull - 0x1000000}, 19)   // addr + len is 2^64 - 1: it does not wrap, its page end does
      .finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEinval);
}

// An ET_EXEC file with a second PT_LOAD of p_memsz 0 whose p_filesz is 16 and p_vaddr is vaddr.
int32_t exec_with_empty_segment(Proc &g, uint64_t vaddr) {
  Guest c;
  peek(c, vaddr, 10);
  c.finish();
  const std::vector<uint8_t> one = elf_of(c.code);
  std::vector<uint8_t> file(one.begin(), one.begin() + 64);
  file.resize(64 + 2 * 56);
  file.insert(file.end(), one.begin() + 120, one.end());
  const auto put = [&](size_t at, uint64_t v, size_t n) { memcpy(file.data() + at, &v, n); };
  put(24, 0x400000 + 120 + 56, 8);                   // e_entry: the code, which moved by one header
  put(56, 2, 2);                                     // e_phnum
  memcpy(file.data() + 64, one.data() + 64, 56);     // the first segment, which now also covers the new header
  put(96, file.size(), 8); put(104, file.size(), 8);
  put(120, 1, 4); put(124, 4, 4);                    // PT_LOAD, PF_R
  put(128, 0, 8); put(136, vaddr, 8); put(144, vaddr, 8);
  put(152, 16, 8); put(160, 0, 8); put(168, 0x1000, 8);   // p_filesz 16, p_memsz 0
  const armu_linux_config cfg = config_for(&g.table);
  REQUIRE_EQ(armu_linux_new(&cfg, &g.p), ARMU_OK);
  const char *argv[] = {"guest", nullptr};
  return armu_linux_exec(g.p, file.data(), file.size(), argv, argv + 1);
}

TEST_CASE("test_a_segment_with_no_memory_size_is_skipped_and_its_file_bytes_are_not_copied") {
  Proc inside;
  CHECK_EQ(exec_with_empty_segment(inside, 0x800000), ARMU_OK);     // inside guest memory, outside the image
  REQUIRE_EQ(inside.step(), ARMU_LINUX_EXIT);
  const std::vector<uint8_t> at = inside.get(0x800000, 16);
  for (uint8_t b : at) CHECK_EQ(b, 0);
  Proc outside;
  CHECK_EQ(exec_with_empty_segment(outside, 0x10000000), ARMU_OK);  // beyond guest memory
}

TEST_CASE("test_a_new_process_sees_zeroed_memory_below_the_image") {
  Guest c;
  for (uint64_t at : {armu::lnx::kGuestLo, (uint64_t) 0x300000})
    for (uint64_t off = 0; off < kMiB; off += kPage) peek(c, at + off, 10);
  c.finish();
  {
    Proc a;
    a.start(c);
    REQUIRE_EQ(a.step(), ARMU_LINUX_EXIT);
    const std::vector<uint8_t> dirt(1 << 20, 0xab);
    a.put(armu::lnx::kGuestLo, dirt.data(), dirt.size());
    a.put(0x300000, dirt.data(), dirt.size());
  }
  Proc b;
  b.start(c);
  REQUIRE_EQ(b.step(), ARMU_LINUX_EXIT);
  for (uint64_t at : {armu::lnx::kGuestLo, (uint64_t) 0x300000}) {
    const std::vector<uint8_t> v = b.get(at, 1 << 20);
    size_t dirty = 0;
    for (uint8_t x : v) dirty += x != 0;
    CHECK_EQ(dirty, 0);
  }
}

// ---- pipes, processes and signals ----

constexpr uint64_t kONonblock = 04000;
constexpr const char *kDeadlock = "deadlock: every thread waits in a system call that nothing in the run can end: read";


TEST_CASE("test_a_pipe_carries_bytes_in_order_and_ends_when_its_write_end_closes") {
  Proc g;
  Guest c;
  c.sys(NR_pipe2, {kBuf, 0}, 19)
      .sys(NR_write, {4, kPath, 5}, 20)
      .sys(NR_read, {3, kBuf + 16, 3}, 21)
      .sys(NR_read, {3, kBuf + 32, 64}, 22)        // the two bytes left
      .sys(NR_fstat, {3, kBuf + 0x100}, 23)
      .sys(NR_lseek, {3, 0, 0}, 24)
      .sys(NR_read, {4, kBuf + 48, 1}, 25)         // the write end does not read
      .sys(NR_write, {3, kPath, 1}, 26)            // the read end does not write
      .sys(NR_dup, {4}, 27)
      .sys(NR_close, {4}, 28)
      .sys(NR_write, {5, kPath, 1}, 29)            // the duplicate keeps the write end open
      .sys(NR_close, {5}, 0)
      .sys(NR_read, {3, kBuf + 48, 8}, 30)         // the byte, then the end of the data
      .sys(NR_read, {3, kBuf + 56, 8}, 20)
      .finish();
  g.start(c);
  g.put_str(kPath, "hello");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.get32(kBuf), 3);
  CHECK_EQ(g.get32(kBuf + 4), 4);
  CHECK_EQ(g.x(21), 3);
  CHECK_EQ(g.x(22), 2);
  { const std::string t = text(g, kBuf + 16, 4); CHECK_EQ(std::string(t.c_str()), "hel"); }
  { const std::string t = text(g, kBuf + 32, 3); CHECK_EQ(std::string(t.c_str()), "lo"); }
  CHECK_EQ(g.x(23), 0);
  CHECK_EQ(g.get32(kBuf + 0x100 + 16), 010600);    // st_mode: a FIFO
  CHECK_EQ(g.x(24), -kEspipe);
  CHECK_EQ(g.x(25), -kEbadf);
  CHECK_EQ(g.x(26), -kEbadf);
  CHECK_EQ(g.x(27), 5);
  CHECK_EQ(g.x(29), 1);
  CHECK_EQ(g.x(30), 1);
  CHECK_EQ(g.x(20), 0);
}

TEST_CASE("test_a_nonblocking_pipe_returns_eagain_and_a_short_write_goes_in_whole_or_not_at_all") {
  Proc g;
  Guest c;
  c.sys(NR_pipe2, {kBuf, kONonblock | kOCloexec}, 19)
      .sys(NR_read, {3, kBuf + 16, 8}, 20)             // empty
      .sys(NR_write, {4, 0x900000, 1ull << 40}, 21)    // takes what the pipe holds: 65536 bytes
      .sys(NR_write, {4, kPath, 1}, 22)                // full
      .sys(NR_read, {3, kTop - 4, 1ull << 40}, 23)     // only 4 bytes of buffer exist
      .sys(NR_write, {4, kPath, 4096}, 24)             // the fault left the first page in the pipe
      .sys(NR_write, {4, kPath, 4097}, 25)             // no slot for a larger write either
      .sys(NR_fcntl, {3, 1}, 26)                       // F_GETFD: close-on-exec
      .sys(NR_fcntl, {3, 3}, 27)                       // F_GETFL: O_NONBLOCK
      .sys(NR_fcntl, {3, 4, 0}, 28)                    // F_SETFL: blocking again
      .sys(NR_fcntl, {3, 3}, 29)
      .finish();
  g.start(c, kMemSize, kWide);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), -kEagain);
  CHECK_EQ(g.x(21), 65536);
  CHECK_EQ(g.x(22), -kEagain);
  CHECK_EQ(g.x(23), -kEfault);
  CHECK_EQ(g.x(24), -kEagain);
  CHECK_EQ(g.x(25), -kEagain);
  CHECK_EQ(g.x(26), 1);
  CHECK_EQ(g.x(27), kONonblock);
  CHECK_EQ(g.x(28), 0);
  CHECK_EQ(g.x(29), 0);
}

TEST_CASE("test_pipe_faults_do_not_enqueue_partial_pages") {
  Proc g;
  Guest c;
  c.sys(NR_pipe2, {0, 0}, 19)
      .sys(NR_pipe2, {kTop - 4, 0}, 20)                // the two fds do not fit
      .sys(NR_pipe2, {kBuf, kONonblock}, 21)           // the failed calls left no fd behind: 3 and 4
      .sys(NR_write, {4, 8, 5}, 22)                    // below the first guest address
      .sys(NR_write, {4, ~0ull - 2, 16}, 23)           // wraps past 2^64
      .sys(NR_write, {4, kTop - 2, 16}, 24)            // two bytes exist
      .sys(NR_read, {3, 8, 16}, 25)
      .sys(NR_read, {3, ~0ull - 2, 16}, 26)
      .sys(NR_writev, {4, kIov, 3}, 27)                // the second element faults in the first page
      .sys(NR_writev, {4, kTop - 8, 2}, 28)            // the vector itself is outside memory
      .sys(NR_readv, {3, kIov + 0x100, 2}, 29)
      .sys(NR_sendfile, {4, 3, 0, 16}, 30)             // a pipe is no input of sendfile
      .finish();
  g.start(c);
  const uint64_t iov[] = {kPath, 3, 8, 4, kPath, 3, /* readv */ kBuf + 64, 2, kBuf + 96, 64};
  g.put(kIov, iov, 48);
  g.put(kIov + 0x100, iov + 6, 32);
  g.put_str(kPath, "abc");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEfault);
  CHECK_EQ(g.x(20), -kEfault);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.get32(kBuf), 3);
  CHECK_EQ(g.get32(kBuf + 4), 4);
  CHECK_EQ(g.x(22), -kEfault);
  CHECK_EQ(g.x(23), -kEfault);
  CHECK_EQ(g.x(24), -kEfault);
  CHECK_EQ(g.x(25), -kEagain);                         // empty pipe, before the copy
  CHECK_EQ(g.x(26), -kEfault);
  CHECK_EQ(g.x(27), -kEfault);
  CHECK_EQ(g.x(28), -kEfault);
  CHECK_EQ(g.x(29), -kEagain);
  CHECK_EQ(g.x(30), -kEinval);
}

TEST_CASE("test_ppoll_reports_pipes_and_host_files_and_checks_its_arguments") {
  Proc g;
  Guest c;
  c.sys(NR_pipe2, {kBuf, 0}, 0)
      .sys(NR_ppoll, {kIov, 4, kBuf + 0x100, 0}, 19)       // an empty pipe: only its write end and the host file are ready
      .sys(NR_write, {4, kPath, 1}, 0)
      .sys(NR_close, {4}, 0)
      .sys(NR_ppoll, {kIov + 0x100, 2, 0, 0}, 20)          // a byte and no writer: readable and hung up; fd 4 is closed
      .sys(NR_ppoll, {kIov + 0x100, 0, kBuf + 0x100, 0}, 21)
      .sys(NR_ppoll, {8, 1, 0, 0}, 22)
      .sys(NR_ppoll, {kTop - 8, 2, 0, 0}, 23)
      .sys(NR_ppoll, {kIov, 1ull << 61, kBuf + 0x100, 0}, 24)  // nfds is an unsigned int, so this polls no entries
      .sys(NR_ppoll, {kIov + 0x200, 1, 8, 0}, 25)          // nothing ready and the timeout is outside memory
      .sys(NR_ppoll, {kIov + 0x200, 1, kBuf + 0x110, 0}, 26)
      .sys(NR_ppoll, {kIov, 0xffffffff, 0, 0}, 27)         // exceeds the descriptor limit
      .finish();
  g.start(c);
  // struct pollfd: fd, events, revents. POLLIN is 1, POLLOUT 4.
  const uint32_t fds[] = {3, 1, 4, 4, 1, 4 | 1, 0xffffffff, 1}, later[] = {3, 1, 4, 4}, quiet[] = {0xffffffff, 1};
  const uint64_t one_second[] = {1, 0};
  g.put(kIov, fds, sizeof fds);
  g.put(kIov + 0x100, later, sizeof later);
  g.put(kIov + 0x200, quiet, sizeof quiet);
  g.put(kBuf + 0x110, one_second, 16);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(26), 0);                                    // nothing was ready: the host slept up to the one second of the timeout
  CHECK_EQ(g.host.slept_ns, 1000000000ll);
  CHECK_EQ(g.x(19), 2);
  CHECK_EQ(g.get32(kIov + 4), 1);                          // revents 0
  CHECK_EQ(g.get32(kIov + 12), 4 | 4 << 16);               // POLLOUT
  CHECK_EQ(g.get32(kIov + 20), 5 | 5 << 16);                // a host file: what was asked for
  CHECK_EQ(g.get32(kIov + 28), 1);
  CHECK_EQ(g.x(20), 2);
  CHECK_EQ(g.get32(kIov + 0x104), 1 | (1 | 16) << 16);     // POLLIN | POLLHUP
  CHECK_EQ(g.get32(kIov + 0x10c), 4 | 32 << 16);           // POLLNVAL
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.x(22), -kEfault);
  CHECK_EQ(g.x(23), -kEfault);
  CHECK_EQ(g.x(24), 0);
  CHECK_EQ(g.x(25), -kEfault);
  CHECK_EQ(g.x(27), -kEinval);
}

TEST_CASE("test_pipe2_rejects_unknown_flags_and_stops_for_packet_mode") {
  Proc g;
  Guest c;
  c.sys(NR_pipe2, {kBuf, 040000}, 19)                   // O_DIRECTORY
      .sys(NR_pipe2, {kBuf, 0200000}, 20).finish();    // O_DIRECT: packet mode
  g.start(c);
  g.run();
  CHECK_EQ(g.x(19), -kEinval);
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented pipe2 flags 0200000 (O_DIRECT)");
}

TEST_CASE("test_a_write_to_a_pipe_without_a_reader_fails_with_epipe_when_sigpipe_is_ignored") {
  Proc g;
  Guest c;
  c.sys(NR_rt_sigaction, {13, kBuf + 0x100, 0, 8}, 19)
      .sys(NR_pipe2, {kBuf, 0}, 0)
      .sys(NR_close, {3}, 0)
      .sys(NR_write, {4, kPath, 1}, 20)
      .sys(NR_writev, {4, kIov, 1}, 21)
      .finish();
  g.start(c);
  const uint64_t ignore[] = {1, 0, 0, 0}, iov[] = {kPath, 1};   // SIG_IGN
  g.put(kBuf + 0x100, ignore, 32);
  g.put(kIov, iov, 16);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), -kEpipe);
  CHECK_EQ(g.x(21), -kEpipe);
}

TEST_CASE("test_sigpipe_ends_a_process_that_keeps_its_default_action") {
  Proc g;
  Guest c;
  c.sys(NR_pipe2, {kBuf, 0}, 0).sys(NR_close, {3}, 0).sys(NR_write, {4, kPath, 1}, 20).finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_SIGNAL);
  CHECK_EQ(g.out.signal, 13);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "the program was killed by signal 13");
}

TEST_CASE("test_a_process_that_waits_for_its_own_pipe_stops_as_a_deadlock") {
  Proc g;
  Guest c;
  c.sys(NR_pipe2, {kBuf, 0}, 0).sys(NR_read, {3, kBuf + 16, 1}, 20).finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(g.p)), kDeadlock);
}

TEST_CASE("test_fork_copies_the_memory_and_shares_the_position_of_an_open_file") {
  Proc g;
  g.host.add("/f", false, "abcdef");
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 0)
      .fork(19)
      .sys(NR_read, {3, kBuf, 3}, 0)                   // the child: "abc" lands in its own memory
      .sys(NR_getppid, {}, 0)
      .sys(NR_exit_group, {})                          // exits with the pid of its parent
      .parent()
      .sys(NR_wait4, {~0ull, kBuf + 0x100, 0, 0}, 20)
      .sys(NR_read, {3, kBuf + 0x200, 8}, 21)          // continues where the child stopped
      .sys(NR_getpid, {}, 22)
      .sys(NR_wait4, {~0ull, 0, 0, 0}, 23)
      .finish();
  g.start(c, kSmallMem);
  g.put_str(kPath, "/f");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 101);
  CHECK_EQ(g.x(20), 101);
  CHECK_EQ(g.get32(kBuf + 0x100), 100 << 8);           // the wait status of exit(100)
  CHECK_EQ(g.x(21), 3);
  { const std::string t = text(g, kBuf + 0x200, 4); CHECK_EQ(std::string(t.c_str()), "def"); }
  CHECK_EQ(g.get32(kBuf), 0);
  CHECK_EQ(g.x(22), 100);
  CHECK_EQ(g.x(23), -kEchild);
}

// A child's time goes to the parent once, when the parent waits for it.
TEST_CASE("test_the_time_of_a_child_is_added_to_the_children_of_its_parent_once_when_it_is_waited_for") {
  Proc g;
  g.host.step_ns = 1000000;
  Guest c;
  c.sys(NR_getrusage, {~0ull, kBuf}, 19)                // no child has been waited for
      .fork()
      .sys(NR_exit_group, {0})
      .parent()
      .sys(NR_getrusage, {~0ull, kBuf + 0x100}, 20)      // a child that has not been waited for adds nothing
      .sys(NR_wait4, {~0ull, 0, 0, 0}, 21)
      .sys(NR_getrusage, {~0ull, kBuf + 0x200}, 22)
      .sys(NR_wait4, {~0ull, 0, 0, 0}, 23)               // no child is left: nothing more is added
      .sys(NR_getrusage, {~0ull, kBuf + 0x300}, 24)
      .finish();
  g.start(c, kSmallMem);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(23), -kEchild);
  const auto micro = [&](uint64_t at) { return g.get64(at) * 1000000 + g.get64(at + 8); };
  CHECK_EQ(micro(kBuf), 0);
  CHECK_EQ(micro(kBuf + 0x100), 0);
  CHECK_LE(1000, micro(kBuf + 0x200));                    // the child ran for at least one step of the clock
  CHECK_EQ(micro(kBuf + 0x300), micro(kBuf + 0x200));
}

TEST_CASE("test_a_reader_waits_for_the_writer_and_sees_the_end_when_the_last_write_end_closes") {
  Proc g;
  Guest c;
  c.sys(NR_pipe2, {kBuf, 0}, 0)
      .fork()
      .sys(NR_close, {3}, 0)
      .sys(NR_write, {4, 0x900000, 200000}, 0)         // more than the pipe holds: waits for the reader
      .sys(NR_exit_group, {})                          // exits with the low byte of the count written
      .parent()
      .sys(NR_close, {4}, 0)
      .sys(NR_read, {3, 0xa00000, 65536}, 19)
      .sys(NR_read, {3, 0xa00000, 65536}, 20)
      .sys(NR_read, {3, 0xa00000, 65536}, 21)
      .sys(NR_read, {3, 0xa00000, 65536}, 22)
      .sys(NR_read, {3, 0xa00000, 65536}, 23)          // the child exited: the end of the data
      .sys(NR_wait4, {101, kBuf + 0x100, 0, 0}, 24)
      .finish();
  g.start(c, kSmallMem, kWide);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19) + g.x(20) + g.x(21) + g.x(22), 200000);
  CHECK_EQ(g.x(23), 0);
  CHECK_EQ(g.x(24), 101);
  CHECK_EQ(g.get32(kBuf + 0x100), (200000 & 0xff) << 8);
}

TEST_CASE("test_a_forked_child_sees_zeroes_where_nothing_is_mapped") {
  Proc g;
  Guest c;
  c.fork();
  c.mov(9, 0x900000);                                  // between the heap and the mmap areas: no call reaches it, an instruction does
  c.mov(10, 0x64);
  c.raw({0x3900012au})                                 // strb w10, [x9]: the first child dirties its memory there
      .sys(NR_exit_group, {0})
      .parent()
      .sys(NR_wait4, {~0ull, 0, 0, 0}, 19)
      .fork();
  c.mov(9, 0x900000);
  c.raw({0x39400120u})                                 // ldrb w0, [x9]: the second child exits with what it finds at the same place
      .sys(NR_exit_group, {})
      .parent()
      .sys(NR_wait4, {~0ull, kBuf + 0x100, 0, 0}, 20)
      .finish();
  g.start(c, kSmallMem);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 101);
  CHECK_EQ(g.x(20), 102);
  CHECK_EQ(g.get32(kBuf + 0x100), 0);
}

TEST_CASE("test_wait4_and_waitid_report_children_and_bad_arguments") {
  Proc g;
  Guest c;
  c.sys(NR_wait4, {~0ull, kBuf, 0, 0}, 19)                 // no child
      .fork()
      .sys(NR_exit_group, {3})
      .parent()
      .sys(NR_wait4, {~0ull, kBuf, 1, 0}, 20)              // WNOHANG: the child has not run yet
      .sys(NR_wait4, {102, kBuf, 0, 0}, 21)                // not a child
      .sys(NR_wait4, {101, 8, 0, 0}, 22)                   // the child is reaped before the status store faults
      .sys(NR_wait4, {101, kBuf, 0, 0}, 23)
      .fork()
      .sys(NR_exit_group, {5})
      .parent()
      .sys(NR_waitid, {1, 102, kBuf + 0x100, 4, 0}, 24)    // P_PID, WEXITED
      .sys(NR_waitid, {0, 0, kBuf + 0x200, 4, 0}, 25)      // P_ALL: no child is left
      .sys(NR_wait4, {~0ull, kBuf, 0x40000000, 0}, 26)     // __WALL
      .sys(NR_wait4, {~0ull, kBuf, 0x100, 0}, 27)          // no such option
      .finish();
  g.start(c, kSmallMem);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(26), -kEchild);
  CHECK_EQ(g.x(27), -kEinval);
  CHECK_EQ(g.x(19), -kEchild);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), -kEchild);
  CHECK_EQ(g.x(22), -kEfault);
  CHECK_EQ(g.x(23), -kEchild);
  CHECK_EQ(g.get32(kBuf), 0);
  CHECK_EQ(g.x(24), 0);
  CHECK_EQ(g.get32(kBuf + 0x100), 17);                     // si_signo: SIGCHLD
  CHECK_EQ(g.get32(kBuf + 0x108), 1);                      // si_code: CLD_EXITED
  CHECK_EQ(g.get32(kBuf + 0x110), 102);                    // si_pid
  CHECK_EQ(g.get32(kBuf + 0x118), 5);                      // si_status
  CHECK_EQ(g.x(25), -kEchild);
}

TEST_CASE("test_clone_makes_processes_and_stops_by_name_on_flags_it_does_not_know") {
  Proc g;
  Guest c;
  c.fork(19, 0x4111)                                       // vfork: CLONE_VM | CLONE_VFORK | SIGCHLD
      .sys(NR_exit_group, {9})
      .parent()
      .sys(NR_wait4, {~0ull, kBuf, 0, 0}, 20)
      .sys(NR_clone, {0x211, 0x900000, 0, 0, 0}, 21)       // CLONE_FS | SIGCHLD: a process that shares the working directory
      .finish();
  g.start(c, kSmallMem);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented clone flags 0x211: only fork, vfork and threads");
  CHECK_EQ(g.x(19), 101);
  CHECK_EQ(g.x(20), 101);
  CHECK_EQ(g.get32(kBuf), 9 << 8);
}

TEST_CASE("test_kill_ends_a_waiting_child_and_checks_its_arguments") {
  Proc g;
  Guest c;
  c.sys(NR_pipe2, {kBuf, 0}, 0)
      .fork()
      .sys(NR_read, {3, kBuf + 16, 1}, 0)                  // the child waits for a byte that never comes
      .sys(NR_exit_group, {1})
      .parent()
      .sys(NR_kill, {101, 0}, 19)                          // signal 0: the process exists
      .sys(NR_kill, {101, 15}, 20)
      .sys(NR_wait4, {101, kBuf + 0x100, 0, 0}, 21)
      .sys(NR_kill, {101, 15}, 22)                         // gone
      .sys(NR_kill, {100, 65}, 23)
      .sys(NR_kill, {100, 28}, 24)                         // SIGWINCH to itself: ignored by default
      .sys(NR_kill, {0, 0}, 25)                            // the group of the caller exists
      .sys(NR_kill, {~5000ull, 0}, 26)                     // -5001: no such group
      .finish();
  g.start(c, kSmallMem);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(25), 0);
  CHECK_EQ(g.x(26), -kEsrch);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), 101);
  CHECK_EQ(g.get32(kBuf + 0x100), 15);                     // the wait status of a process SIGTERM ended
  CHECK_EQ(g.x(22), -kEsrch);
  CHECK_EQ(g.x(23), -kEinval);
  CHECK_EQ(g.x(24), 0);
}

TEST_CASE("test_the_exit_of_the_initial_process_ends_the_run_and_two_processes_share_the_budget") {
  Proc g;
  Guest c;
  c.fork().spin().parent().sys(NR_getpid, {}, 19).spin();
  g.start(c, kSmallMem);
  CHECK_EQ(g.step(5000), ARMU_LINUX_YIELD);   // both processes spin
  CHECK_EQ(g.x(19), 100);
  Proc h;
  Guest d;
  d.fork().spin().parent().sys(NR_exit_group, {6});
  h.start(d, kSmallMem);
  h.run();
  CHECK_EQ(h.result, ARMU_LINUX_EXIT);
  CHECK_EQ(h.status, 6);
}

TEST_CASE("test_processes_take_turns_under_a_small_budget") {
  Proc g;
  Guest c;
  c.fork().sys(NR_write, {1, kBuf, 1}, 0).spin().parent().spin();
  g.start(c, kSmallMem);
  // 600 steps of 5000 instructions are more than two slices of a thread that only computes: the child must get its turn.
  for (int i = 0; i < 600 && g.host.out.empty(); i++) CHECK_EQ(g.step(5000), ARMU_LINUX_YIELD);
  CHECK_EQ(g.host.out.size(), 1);
}

TEST_CASE("test_a_file_opened_by_its_path_never_waits_for_the_host") {
  Proc g;
  g.host.add("/f", false, "abc");
  g.host.file_again = true;
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 19)
      .sys(NR_read, {3, kBuf, 3}, 20)
      .finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), -kEagain);
}

TEST_CASE("test_a_readv_that_stops_at_not_now_leaves_no_wait_behind") {
  Proc g;
  g.host.in = "abc";
  g.host.in_open = true;
  Guest c;
  c.sys(NR_readv, {0, kIov, 2}, 19)                        // the first element is filled, the host has no more
      .sys(NR_ppoll, {kIov + 0x200, 1, kBuf + 0x110, 0}, 20)
      .finish();
  g.start(c);
  const uint64_t rd[4] = {kBuf, 3, kBuf + 16, 4};
  g.put(kIov, rd, sizeof rd);
  const uint32_t quiet[] = {0xffffffff, 1};
  const uint64_t one_second[] = {1, 0};
  g.put(kIov + 0x200, quiet, sizeof quiet);
  g.put(kBuf + 0x110, one_second, 16);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 3);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.host.slept_ns, 1000000000ll);                 // the timeout was waited for, not found expired
}


TEST_CASE("test_a_signal_handler_runs_on_a_frame_and_returns_to_the_interrupted_code") {
  Proc g;
  Guest c;
  c.sys(NR_rt_sigaction, {10, kBuf + 0x100, 0, 8}, 19)
      .sys(NR_kill, {100, 10}, 20)                         // SIGUSR1 to itself: the handler runs before the next instruction
      .sys(NR_rt_sigprocmask, {0, 0, kBuf + 0x200, 8}, 21) // the mask after the handler
      .sys(NR_getpid, {}, 22)
      .finish();
  const std::vector<uint64_t> act = add_handler(c, 0);
  g.start(c);
  g.put(kBuf + 0x100, act.data(), 32);
  g.put(kBuf + 0x200, act.data(), 8);
  const uint64_t sp = (uint64_t) g.x(31);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), 0);                                    // x0 of the interrupted code came back
  CHECK_EQ(g.get64(kBuf + 0x300), 10);
  CHECK_EQ(g.get64(kBuf + 0x200), 0);
  CHECK_EQ(g.x(22), 100);
  CHECK_EQ(g.x(31), sp);
}

TEST_CASE("test_sigchld_interrupts_a_waiting_read_and_the_child_is_still_there_to_wait_for") {
  Proc g;
  Guest c;
  c.sys(NR_rt_sigaction, {17, kBuf + 0x100, 0, 8}, 0)
      .sys(NR_pipe2, {kBuf, 0}, 0)
      .fork()
      .sys(NR_exit_group, {4})
      .parent()
      .sys(NR_read, {3, kBuf + 16, 1}, 19)                 // waits; the exit of the child interrupts it
      .sys(NR_wait4, {~0ull, kBuf + 0x200, 0, 0}, 20)
      .finish();
  const std::vector<uint64_t> act = add_handler(c, 0);
  g.start(c, kSmallMem);
  g.put(kBuf + 0x100, act.data(), 32);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEintr);
  CHECK_EQ(g.get64(kBuf + 0x300), 17);
  CHECK_EQ(g.x(20), 101);
  CHECK_EQ(g.get32(kBuf + 0x200), 4 << 8);
}

TEST_CASE("test_a_handler_with_sa_restart_lets_the_waiting_call_run_again") {
  Proc g;
  Guest c;
  c.sys(NR_rt_sigaction, {17, kBuf + 0x100, 0, 8}, 0)
      .sys(NR_pipe2, {kBuf, 0}, 0)
      .fork()
      .sys(NR_exit_group, {4})
      .parent()
      .sys(NR_read, {3, kBuf + 16, 1}, 19)                 // runs again after the handler, and nobody else can write: a deadlock
      .finish();
  const std::vector<uint64_t> act = add_handler(c, 0x10000000);   // SA_RESTART
  g.start(c, kSmallMem);
  g.put(kBuf + 0x100, act.data(), 32);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(g.p)), kDeadlock);
  CHECK_EQ(g.get64(kBuf + 0x300), 17);
}

TEST_CASE("test_a_partly_done_pipe_write_ends_at_a_handler_even_with_sa_restart_and_the_handler_writes_its_own_bytes") {
  Proc g;
  Guest c;
  c.sys(NR_rt_sigaction, {10, kBuf + 0x100, 0, 8}, 0)
      .sys(NR_pipe2, {kBuf, 0}, 0)
      .fork()
      .sys(NR_close, {3}, 0)
      .sys(NR_write, {4, 0x900000, 200000}, 0)         // fills the pipe, waits, and moves more when the reader makes room
      .raw({0xd34cfc00u})                              // lsr x0, x0, #12
      .sys(NR_exit_group, {})                          // exits with the count written in units of 4096
      .parent()
      .sys(NR_close, {4}, 0)
      .sys(NR_read, {3, 0xa00000, 1}, 0)               // the writer fills the pipe meanwhile
      .sys(NR_kill, {101, 10}, 0)
      .sys(NR_read, {3, 0xa10000, 65536}, 19)
      .sys(NR_read, {3, 0xa20000, 65536}, 20)
      .sys(NR_read, {3, 0xa30000, 65536}, 21)
      .sys(NR_read, {3, 0xa40000, 65536}, 22)
      .sys(NR_read, {3, 0xa50000, 65536}, 23)
      .sys(NR_read, {3, 0xa60000, 65536}, 24)
      .sys(NR_wait4, {101, kBuf + 0x200, 0, 0}, 25)
      .finish();
  const uint64_t bytes = c.here();                         // ZZZ, kept in the code
  c.raw({0x5a5a5a5au});
  const uint64_t handler = c.here();                       // writes them to the pipe and returns
  c.sys(NR_write, {4, bytes, 3}, 0).raw({0xd65f03c0u});
  const uint64_t restorer = c.here();
  c.sys(NR_rt_sigreturn, {});
  g.start(c, kSmallMem, kWide);
  const uint64_t act[] = {handler, 0x10000000 | 0x04000000, restorer, 0};   // SA_RESTART | SA_RESTORER
  g.put(kBuf + 0x100, act, 32);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  int64_t total = 1;
  for (unsigned r = 19; r <= 24; r++) total += g.x(r);
  size_t zs = 0;
  for (uint8_t b : g.get(0xa00000, 0x70000)) zs += b == 'Z';
  CHECK_EQ(zs, 3);                                         // the bytes of the handler came through, each once
  CHECK_LE(total, 200000);                                 // no byte went twice
  CHECK_EQ((total - 3) >> 12, (g.get32(kBuf + 0x200) >> 8) & 0xff);   // the call returned the bytes that moved
}

TEST_CASE("test_a_process_that_a_signal_ends_at_its_turn_lets_the_others_see_the_end_of_a_pipe") {
  Proc g;
  Guest c;
  c.sys(NR_pipe2, {kBuf, 0}, 0)
      .fork()                                              // A (101): waits for the end of the pipe
      .sys(NR_close, {4}, 0)
      .sys(NR_read, {3, kBuf + 32, 1}, 0)
      .sys(NR_exit_group, {5})
      .parent()
      .fork()                                              // M (102): leaves C (103) without a parent, and C keeps the write end
      .fork()
      .sys(NR_close, {3}, 0)
      .spin()
      .parent()
      .sys(NR_exit_group, {0})
      .parent()
      .sys(NR_wait4, {102, 0, 0, 0}, 0)
      .sys(NR_close, {3}, 0)
      .sys(NR_close, {4}, 0)
      .sys(NR_kill, {103, 9}, 0)
      .sys(NR_wait4, {101, kBuf + 0x200, 0, 0}, 19)        // C ends at its turn, with nobody to tell: A can now read the end of the pipe
      .finish();
  g.start(c, kSmallMem);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 101);
  CHECK_EQ(g.get32(kBuf + 0x200), 5 << 8);
}

TEST_CASE("test_a_pipe_write_that_moved_bytes_returns_them_when_the_last_reader_closes") {
  Proc g;
  Guest c;
  c.sys(NR_rt_sigaction, {13, kBuf + 0x100, 0, 8}, 0)
      .sys(NR_pipe2, {kBuf, 0}, 0)
      .fork()
      .sys(NR_close, {3}, 0)
      .sys(NR_write, {4, 0x900000, 200000}, 0)         // 65536 bytes go in, then the reader closes
      .raw({0xd34cfc00u})                              // lsr x0, x0, #12: 16 for 65536, and a large number for -EPIPE
      .sys(NR_exit_group, {})
      .parent()
      .sys(NR_close, {4}, 0)
      .sys(NR_read, {3, 0xa00000, 1}, 0)
      .sys(NR_close, {3}, 0)
      .sys(NR_wait4, {101, kBuf + 0x200, 0, 0}, 19)
      .finish();
  g.start(c, kSmallMem, kWide);
  const uint64_t ignore[] = {1, 0, 0, 0};                  // SIGPIPE is ignored
  g.put(kBuf + 0x100, ignore, 32);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 101);
  CHECK_EQ(g.get32(kBuf + 0x200), 16 << 8);
}

TEST_CASE("test_a_parent_that_ignores_sigchld_has_no_child_to_wait_for") {
  Proc g;
  Guest c;
  c.sys(NR_rt_sigaction, {17, kBuf + 0x100, 0, 8}, 0)
      .fork()
      .sys(NR_exit_group, {4})
      .parent()
      .sys(NR_wait4, {~0ull, kBuf, 0, 0}, 19)              // waits until the child is gone
      .finish();
  g.start(c, kSmallMem);
  const uint64_t ignore[] = {1, 0, 0, 0};
  g.put(kBuf + 0x100, ignore, 32);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEchild);
}

// The layer gives no tag bits of a fault address: the flag that asks for them is read back cleared, which tells a program so.
TEST_CASE("test_sa_expose_tagbits_is_read_back_cleared") {
  Proc g;
  Guest c;
  c.sys(NR_rt_sigaction, {10, kBuf + 0x100, 0, 8}, 19).sys(NR_rt_sigaction, {10, 0, kBuf + 0x200, 8}, 20).finish();
  const std::vector<uint64_t> act = add_handler(c, 0x800);        // SA_EXPOSE_TAGBITS
  g.start(c);
  g.put(kBuf + 0x100, act.data(), 32);
  g.run();
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.get64(kBuf + 0x208), 0x04000000);
}

TEST_CASE("test_a_stopped_job_without_a_signal_source_deadlocks") {
  Proc h;
  Guest d;
  d.sys(NR_kill, {100, 19}, 20).finish();                  // SIGSTOP
  h.start(d);
  h.run();
  CHECK_EQ(h.result, ARMU_LINUX_STOP);
  CHECK_EQ(h.out.reason, (uint32_t) ARMU_STOP_DEADLOCK);
}

TEST_CASE("test_only_a_nonorphaned_job_stops_on_default_job_control_signals") {
  for (uint64_t sig : {20, 21, 22}) {
    Proc g;
    Guest c;
    c.sys(NR_kill, {0, sig}).sys(NR_write, {1, kBuf, 1}).fork().sys(NR_setpgid, {0, 0}).sys(NR_kill, {0, sig}).finish()
        .parent().sys(NR_wait4, {~0ull, 0, 0, 0}).finish();
    g.start(c);
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_STOP);
    CHECK_EQ(g.out.reason, (uint32_t) ARMU_STOP_DEADLOCK);
    CHECK_EQ(g.host.out.size(), 1u);
  }
}

TEST_CASE("test_a_signal_frame_that_does_not_fit_and_a_return_without_a_frame_end_the_process") {
  Proc g;
  Guest c;
  c.sys(NR_rt_sigaction, {10, kBuf + 0x100, 0, 8}, 0)
      .raw({0xd280001fu | 0, 0x9100001fu})                 // mov x0, #0; mov sp, x0: no stack
      .sys(NR_kill, {100, 10}, 20)
      .finish();
  const std::vector<uint64_t> act = add_handler(c, 0);
  g.start(c);
  g.put(kBuf + 0x100, act.data(), 32);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_SIGNAL);
  CHECK_EQ(g.out.signal, 11);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "the program was killed by signal 11");
  Proc h;
  Guest d;
  d.raw({0xd2800000u, 0x9100001fu}).sys(NR_rt_sigreturn, {}).finish();
  h.start(d);
  h.run();
  CHECK_EQ(h.result, ARMU_LINUX_SIGNAL);
  CHECK_EQ(h.out.signal, 11);
  CHECK_EQ(std::string(armu_linux_message(h.p)), "the program was killed by signal 11");
}

// rt_sigreturn restores FPCR as an msr writes it: the bits the core implements. A trap enable that a handler put in the frame is dropped, as on a CPU
// without trapped exceptions, and the process runs on.
TEST_CASE("test_sigreturn_restores_the_implemented_fpcr_bits_of_the_frame") {
  const uint64_t frame = 0x900000;
  Proc g;
  Guest c;
  c.mov(0, frame);
  c.raw({0x9100001fu});                     // mov sp, x0
  c.sys(NR_rt_sigreturn, {});
  const uint64_t resume = c.here();
  c.raw({0xd53b4413u});                     // mrs x19, fpcr
  c.finish();
  g.start(c, kMemSize, kWide);
  std::vector<uint8_t> f(4688);
  const uint64_t sp = kBuf + 0x1000;
  const uint32_t fpsimd[4] = {0x46508001u, 528, 0, 0x01c09f00u};   // magic, size, fpsr, fpcr: FZ, toward zero, and every trap enable
  memcpy(&f[128 + 184 + 248], &sp, 8);      // sigcontext: sp, pc
  memcpy(&f[128 + 184 + 256], &resume, 8);
  memcpy(&f[128 + 464], fpsimd, 16);
  g.put(frame, f.data(), f.size());
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0x01c00000);
}

// The program execve loads in the tests: it reports its pid, the state of fds 3 and 4, and writes two bytes of argv[1].
Guest second_program() {
  Guest c;
  c.sys(NR_getpid, {}, 19)
      .sys(NR_fcntl, {3, 1}, 20)                           // F_GETFD
      .sys(NR_fcntl, {4, 1}, 21)
      .raw({0xd2800020u, 0xf9400be1u, 0xd2800042u})        // mov x0, #1; ldr x1, [sp, #16]; mov x2, #2
      .sys(NR_write, {}, 22)
      .sys(NR_rt_sigaction, {10, 0, kBuf, 8}, 23)
      .sys(NR_rt_sigaction, {12, 0, kBuf + 32, 8}, 24)
      .finish();
  return c;
}

TEST_CASE("test_execve_replaces_the_program_and_keeps_the_pid_and_the_fds_without_close_on_exec") {
  Proc g;
  const std::vector<uint8_t> file = elf_of(second_program().code);
  g.host.add("/f", false, "abcdef");
  g.host.add("/prog", false, std::string(file.begin(), file.end()));
  g.host.files["/prog"].exec = true;
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 0)             // fd 3
      .sys(NR_openat, {kAtFdcwd, kPath, kOCloexec, 0}, 0)  // fd 4, closed by execve
      .sys(NR_rt_sigaction, {10, kBuf + 0x100, 0, 8}, 0)   // a handler: back to the default in the new program
      .sys(NR_rt_sigaction, {12, kBuf + 0x200, 0, 8}, 0)   // ignored: stays ignored
      .sys(NR_execve, {kPath2, kIov, 0}, 25)
      .finish();
  const std::vector<uint64_t> act = add_handler(c, 0);
  g.start(c);
  g.put_str(kPath, "/f");
  g.put_str(kPath2, "/prog");
  g.put_str(kPath2 + 0x40, "hi");
  const uint64_t argv[] = {kPath2, kPath2 + 0x40, 0}, ignore[] = {1, 0, 0, 0};
  g.put(kIov, argv, 24);
  g.put(kBuf + 0x100, act.data(), 32);
  g.put(kBuf + 0x200, ignore, 32);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 100);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), -kEbadf);
  CHECK_EQ(g.x(22), 2);
  CHECK_EQ(std::string(g.host.out.c_str()), "hi");
  CHECK_EQ(g.get64(kBuf), 0);                              // SIG_DFL
  CHECK_EQ(g.get64(kBuf + 32), 1);                         // SIG_IGN
  CHECK_EQ(g.x(25), 0);                                    // the registers of the old program are gone
}

TEST_CASE("test_execve_with_bad_paths_files_and_argument_arrays_returns_errno") {
  Proc g;
  g.host.add("/plain", false, "\x7f" "ELF");
  g.host.add("/text", false, "hello");
  g.host.files["/text"].exec = true;
  g.host.add("/dir", true);
  Guest c;
  c.sys(NR_execve, {kPath, 0, 0}, 19)                      // missing
      .sys(NR_execve, {kPath + 0x20, 0, 0}, 20)            // no execute permission
      .sys(NR_execve, {kPath + 0x40, 0, 0}, 21)            // not an ELF file
      .sys(NR_execve, {kPath + 0x60, 0, 0}, 22)            // a directory
      .sys(NR_execve, {0, 0, 0}, 23)
      .sys(NR_execve, {kPath + 0x40, 8, 0}, 24)            // argv outside memory
      .sys(NR_execve, {kPath + 0x40, kTop - 8, 0}, 25)     // argv runs off the end of memory without a null
      .sys(NR_execve, {kPath + 0x40, kIov, 0}, 26)         // an argument string outside memory
      .sys(NR_execve, {kPath + 0x40, kIov + 16, 0}, 27)    // one argument of 131072 bytes
      .sys(NR_execve, {kPath + 0x40, kIov + 32, 0}, 28)    // more bytes of arguments than a quarter of the stack
      .sys(NR_execve, {kPath + 0x40, 0, kIov + 32}, 29)    // the same as the environment
      .finish();
  g.start(c, kMemSize, kWide);
  g.put_str(kPath, "/missing");
  g.put_str(kPath + 0x20, "/plain");
  g.put_str(kPath + 0x40, "/text");
  g.put_str(kPath + 0x60, "/dir");
  const std::string big(131072, 'a'), most(131071, 'b');
  g.put(0x900000, big.data(), big.size());
  g.put(0xa00000, most.data(), most.size());               // the byte after it is 0
  std::vector<uint64_t> arrays = {~0ull, 0, 0x900000, 0};
  arrays.insert(arrays.end(), 17, 0xa00000);               // 17 * 131080 bytes: over 2 MiB
  arrays.push_back(0);
  g.put(kIov, arrays.data(), arrays.size() * 8);
  const uint64_t last = kPath;
  g.put(kTop - 8, &last, 8);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEnoent);
  CHECK_EQ(g.x(20), -kEacces);
  CHECK_EQ(g.x(21), -kEnoexec);
  CHECK_EQ(g.x(22), -kEacces);
  CHECK_EQ(g.x(23), -kEfault);
  CHECK_EQ(g.x(24), -kEfault);
  CHECK_EQ(g.x(25), -kEfault);
  CHECK_EQ(g.x(26), -kEfault);
  CHECK_EQ(g.x(27), -kE2big);
  CHECK_EQ(g.x(28), -kE2big);
  CHECK_EQ(g.x(29), -kE2big);
}

TEST_CASE("test_execve_of_a_script_fails_without_its_interpreter_and_of_a_broken_elf_file_fails_with_enoexec") {
  Proc g;
  g.host.add("/script", false, "#!/bin/sh\n");
  g.host.files["/script"].exec = true;
  Guest c;
  c.sys(NR_execve, {kPath, 0, 0}, 19).sys(NR_write, {1, kPath, 4}, 0).finish();
  g.start(c);
  g.put_str(kPath, "/script");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -2);   // ENOENT: the interpreter the first line names is no file, and the caller goes on
  // A file that binfmt_elf of a kernel does not take is ENOEXEC before the old program is gone, and the caller goes on: it writes "/bad" to say so. A
  // segment that has no room in guest memory is ENOMEM.
  Guest done;
  done.sys(NR_exit_group, {0});
  const auto put16 = [](std::vector<uint8_t> &f, size_t at, uint16_t v) { memcpy(f.data() + at, &v, 2); };
  const auto put64 = [](std::vector<uint8_t> &f, size_t at, uint64_t v) { memcpy(f.data() + at, &v, 8); };
  std::vector<uint8_t> machine = elf_of(done.code), object = elf_of(done.code), table = elf_of(done.code), far = elf_of(done.code);
  put16(machine, 18, 62);                  // x86-64
  put16(object, 16, 1);                    // ET_REL
  put64(table, 32, 100000);                // the header table is outside the file
  put64(far, 80, 1ull << 40);              // the segment is at an address no guest memory has
  put64(far, 88, 1ull << 40);
  put64(far, 24, (1ull << 40) + 0x78);
  const struct { const char *name; std::vector<uint8_t> file; int64_t errno_; } cases[] = {
      {"/short", {0x7f, 'E', 'L', 'F'}, -kEnoexec}, {"/machine", machine, -kEnoexec}, {"/object", object, -kEnoexec},
      {"/table", table, -kEnoexec}, {"/far", far, -kEnomem}};
  for (const auto &k : cases) {
    Proc h;
    h.host.add(k.name, false, std::string(k.file.begin(), k.file.end()));
    h.host.files[k.name].exec = true;
    Guest d;
    d.sys(NR_execve, {kPath, 0, 0}, 19).sys(NR_write, {1, kPath, 2}, 0).finish();
    h.start(d);
    h.put_str(kPath, k.name);
    h.run();
    CHECK_EQ(h.result, ARMU_LINUX_EXIT);
    CHECK_EQ(h.x(19), k.errno_);
    CHECK_EQ(h.host.out.size(), 2u);   // the old program wrote after the call: it was not replaced
  }
}

TEST_CASE("test_mremap_moves_grows_and_shrinks_an_area_and_checks_its_arguments") {
  Proc g;
  const uint64_t a = kStackLo - 0x1000, b = kStackLo - 0x4000;
  Guest c;
  c.sys(NR_mmap, {0, 0x1000, 3, 0x22, ~0ull, 0}, 19)       // a, right below the stack
      .sys(NR_write, {1, kPath, 0}, 0)
      .sys(NR_read, {0, a, 8}, 0)                          // "mapdata!" into the area
      .sys(NR_mremap, {a, 0x1000, 0x3000, 1}, 20)          // MREMAP_MAYMOVE: nothing is free above, so it moves to b
      .sys(NR_mremap, {b, 0x3000, 0x1000, 0}, 21)          // shrinks in place
      .sys(NR_mremap, {b, 0x1000, 0x2000, 0}, 22)          // grows in place into the pages it gave back
      .sys(NR_mremap, {b, 0x2000, 0x5000, 0}, 23)          // cannot grow in place
      .sys(NR_mremap, {a, 0x1000, 0x2000, 1}, 24)          // a is no longer mapped
      .sys(NR_mremap, {b + 1, 0x1000, 0x2000, 1}, 25)
      .sys(NR_mremap, {b, 0x1000, 0, 1}, 26)
      .sys(NR_mremap, {b, ~0ull, 0x2000, 1}, 27)           // the old range wraps
      .sys(NR_mremap, {b, 0x1000, ~0ull, 1}, 28)
      .sys(NR_mremap, {b, 0x1000, 0x2000, 2}, 29)          // MREMAP_FIXED without MREMAP_MAYMOVE
      .finish();
  g.start(c);
  g.host.in = "mapdata!";
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(29), -kEinval);
  CHECK_EQ(g.x(19), a);
  CHECK_EQ(g.x(20), b);
  { const std::string t = text(g, b, 9); CHECK_EQ(std::string(t.c_str()), "mapdata!"); }
  CHECK_EQ(g.x(21), b);
  CHECK_EQ(g.x(22), b);
  CHECK_EQ(g.x(23), -kEnomem);
  CHECK_EQ(g.x(24), -kEfault);
  CHECK_EQ(g.x(25), -kEinval);
  CHECK_EQ(g.x(26), -kEinval);
  CHECK_EQ(g.x(27), -kEinval);
  CHECK_EQ(g.x(28), -kEinval);   // larger than any address space
}



TEST_CASE("test_after_restore_opens_a_file_again_at_the_position_the_layer_kept") {
  Proc g;
  g.host.add("/f", false, "abcdef");
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0}, 19).sys(NR_read, {3, kBuf, 3}, 20);
  const uint64_t spin = c.here();
  c.spin().sys(NR_read, {3, kBuf + 8, 3}, 21).sys(NR_lseek, {3, 1, 0}, 22).sys(NR_read, {3, kBuf + 16, 2}, 23).finish();
  g.start(c);
  g.put_str(kPath, "/f");
  stop_at_spin(g);
  forget_handles(g);
  CHECK_EQ(armu_linux_after_restore(g.p), ARMU_OK);
  leave_spin(g, spin);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), 3);
  CHECK_EQ(g.x(21), 3);
  const std::vector<uint8_t> second = g.get(kBuf + 8, 4), seeked = g.get(kBuf + 16, 3);
  CHECK_EQ(std::string((const char *) second.data()), "def");   // the second three bytes, not the first three again
  CHECK_EQ(g.x(22), 1);
  CHECK_EQ(std::string((const char *) seeked.data()), "bc");   // a seek after the restore works on the new handle
  CHECK_EQ(g.host.last_open_flags, ARMU_HOST_O_RDONLY);
}

// A file that cannot be put back at its position (the host fails the seek) is not the file the process had: the run stops by name, as for a file
// that cannot be opened again, and the guest is not given an EIO the process never earned.
TEST_CASE("test_after_restore_a_file_that_cannot_be_put_back_at_its_position_stops_the_run_by_name") {
  Proc g;
  g.host.add("/f", false, "abcdef");
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0}, 19).sys(NR_read, {3, kBuf, 3}, 20);
  const uint64_t spin = c.here();
  c.spin().sys(NR_read, {3, kBuf + 8, 3}, 21).finish();
  g.start(c);
  g.put_str(kPath, "/f");
  stop_at_spin(g);
  forget_handles(g);
  CHECK_EQ(armu_linux_after_restore(g.p), ARMU_OK);
  g.host.seek_fails = true;
  leave_spin(g, spin);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented restore of a file that was removed, renamed or replaced since the snapshot (the host cannot reopen it by its path)");
}

TEST_CASE("test_after_restore_does_not_create_or_truncate_the_file_again") {
  Proc g;
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, kOWronly | kOCreat | 01000, 0644}, 19).sys(NR_write, {3, kBuf, 2}, 20);
  const uint64_t spin = c.here();
  c.spin().sys(NR_write, {3, kBuf + 2, 2}, 21).finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.put(kBuf, "abcd", 4);
  stop_at_spin(g);
  CHECK_EQ(g.host.last_open_flags, ARMU_HOST_O_WRONLY | ARMU_HOST_O_CREAT | ARMU_HOST_O_TRUNC);
  forget_handles(g);
  CHECK_EQ(armu_linux_after_restore(g.p), ARMU_OK);
  leave_spin(g, spin);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.host.last_open_flags, ARMU_HOST_O_WRONLY);
  CHECK_EQ(std::string(g.host.files.at("/f").data.c_str()), "abcd");
}

TEST_CASE("test_after_restore_continues_a_directory_where_the_listing_stood") {
  Proc g;
  g.host.add("/", true);
  g.host.add("/d", true);
  g.host.add("/d/a", false);
  g.host.add("/d/b", false);
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, kODirectory}, 19).sys(NR_getdents64, {3, kBuf, 2048}, 20);
  const uint64_t spin = c.here();
  c.spin().sys(NR_getdents64, {3, kBuf, 2048}, 21).finish();
  g.start(c);
  g.put_str(kPath, "/d");
  stop_at_spin(g);
  forget_handles(g);
  CHECK_EQ(armu_linux_after_restore(g.p), ARMU_OK);
  leave_spin(g, spin);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_LE(1, g.x(20));
  CHECK_EQ(g.x(21), 0);   // the end of the directory, not the entries again
}

TEST_CASE("test_after_restore_does_not_close_a_handle_of_the_snapshotted_run") {
  Proc g;
  g.host.add("/f", false, "abc");
  g.host.add("/g", false, "xyz");
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0}, 19);
  const uint64_t spin = c.here();
  c.spin().sys(NR_openat, {kAtFdcwd, kPath2, 0}, 20).finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.put_str(kPath2, "/g");
  stop_at_spin(g);
  forget_handles(g);
  CHECK_EQ(armu_linux_after_restore(g.p), ARMU_OK);
  leave_spin(g, spin);
  g.run();
  CHECK_EQ(g.x(19), 3);
  CHECK_EQ(g.x(20), 4);   // the guest fds
  armu_linux_free(g.p);
  g.p = nullptr;
  // /g got the host fd 3 of the new host. The old fd 3 of /f is the layer's to forget, not to close: it would close /g.
  CHECK_EQ(std::count(g.host.closed.begin(), g.host.closed.end(), 3), 1);
}

TEST_CASE("test_the_monotonic_clock_goes_on_after_a_restore_whatever_the_new_host_reads") {
  Proc g;
  Guest c;
  c.sys(NR_clock_gettime, {1, kBuf});
  const uint64_t spin = c.here();
  c.spin().sys(NR_clock_gettime, {1, kBuf + 16}).finish();
  g.start(c);
  g.host.now_ns += 5000000000ll;
  stop_at_spin(g);
  g.host.now_ns = 1000000000ll;   // the new host's clock has another origin
  CHECK_EQ(armu_linux_after_restore(g.p), ARMU_OK);
  leave_spin(g, spin);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.get64(kBuf), 5);        // seconds, nanoseconds: 5 s before
  CHECK_EQ(g.get64(kBuf + 16), 5);   // and 5 s after: the clock did not go back to 1 s
  CHECK_EQ(g.get64(kBuf + 24), 0);
}

// linux.h: a thread that sleeps across a restore sleeps the time it had left, whatever the clock of the new host reads.
TEST_CASE("test_a_sleeping_thread_keeps_its_time_across_a_restore_onto_a_host_whose_clock_is_ahead") {
  Proc g;
  Guest c;
  c.sys(NR_nanosleep, {kBuf, 0}, 19).finish();
  g.start(c);
  g.host.sleep_again = true;
  const uint64_t t[2] = {10, 0};
  g.put(kBuf, t, 16);
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  CHECK_EQ(g.out.timeout_ns, 10000000000ll);
  forget_handles(g);
  g.host.now_ns += 3600ll * 1000000000ll;   // the new host's clock is an hour ahead
  CHECK_EQ(armu_linux_after_restore(g.p), ARMU_OK);
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);   // no timeout fires early
  CHECK_LE(g.out.timeout_ns, 10000000000ll);
  CHECK_LE(9000000000ll, g.out.timeout_ns);
}

TEST_CASE("test_a_run_that_has_exited_returns_the_same_result_for_every_later_call") {
  Proc g;
  Guest c;
  c.sys(NR_exit_group, {7});
  g.start(c);
  CHECK_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(g.status, 7);
  g.status = -1;
  CHECK_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(g.status, 7);
  g.status = -1;
  CHECK_EQ(g.step(10), ARMU_LINUX_EXIT);
  CHECK_EQ(g.status, 7);
}

// To the guest a restore sets the clock of real time, which the new host reads an hour later: what was set for an absolute time of that clock expires
// there (a timerfd, a sleep), a timerfd that asked for it is canceled, and the monotonic clock goes on as before.
TEST_CASE("test_after_restore_what_waits_for_an_absolute_time_of_real_time_waits_for_it_on_the_new_clock") {
  Proc g;
  Guest c;
  c.sys(NR_timerfd_create, {0, 04000}, 19)                // CLOCK_REALTIME, TFD_NONBLOCK: descriptor 3
      .sys(NR_timerfd_settime, {3, 1, kBuf, 0}, 20)       // TFD_TIMER_ABSTIME, 15 s: ten seconds from now
      .sys(NR_timerfd_create, {0, 04000}, 21)             // descriptor 4
      .sys(NR_timerfd_settime, {4, 3, kBuf, 0}, 22)       // with TFD_TIMER_CANCEL_ON_SET
      .sys(NR_timerfd_create, {1, 04000}, 23)             // descriptor 5, on the monotonic clock
      .sys(NR_timerfd_settime, {5, 1, kBuf, 0}, 24);
  const uint64_t spin = c.here();
  c.spin().sys(NR_read, {3, kBuf + 0x100, 8}, 25).sys(NR_read, {4, kBuf + 0x110, 8}, 26).sys(NR_read, {4, kBuf + 0x110, 8}, 27)
      .sys(NR_read, {5, kBuf + 0x120, 8}, 28).finish();
  g.start(c);
  const uint64_t spec[4] = {0, 0, 15, 0};
  g.put(kBuf, spec, 32);
  stop_at_spin(g);
  CHECK_EQ(g.x(20), 0);
  g.host.now_ns += 3600ll * 1000000000ll;
  CHECK_EQ(armu_linux_after_restore(g.p), ARMU_OK);
  leave_spin(g, spin);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(25), 8);        // expired: its time is long past on the new clock
  CHECK_EQ(g.get64(kBuf + 0x100), 1);
  CHECK_EQ(g.x(26), -125);     // ECANCELED
  CHECK_EQ(g.x(27), 8);        // once; then what expired
  CHECK_EQ(g.x(28), -11);      // the monotonic one has ten seconds to go
}

// A timerfd that was canceled by a restore is readable to poll, as it is to read (timerfd_create(2)): a watcher of a clock change wakes.
TEST_CASE("test_after_restore_a_canceled_timerfd_polls_as_readable") {
  Proc g;
  Guest c;
  c.sys(NR_timerfd_create, {0, 04000}, 19)                // CLOCK_REALTIME, TFD_NONBLOCK: descriptor 3
      .sys(NR_timerfd_settime, {3, 3, kBuf, 0}, 20);      // TFD_TIMER_ABSTIME | TFD_TIMER_CANCEL_ON_SET, 1000000 s: far away
  const uint64_t spin = c.here();
  c.spin().sys(NR_ppoll, {kBuf + 0x100, 1, kBuf + 0x200, 0, 8}, 21).sys(NR_read, {3, kBuf + 0x110, 8}, 22).finish();
  g.start(c);
  const uint64_t spec[4] = {0, 0, 1000000, 0};
  g.put(kBuf, spec, 32);
  const uint64_t pfd = 3 | (1ull << 32);                  // fd 3, POLLIN, revents 0
  g.put(kBuf + 0x100, &pfd, 8);
  const uint64_t none[2] = {0, 0};
  g.put(kBuf + 0x200, none, 16);
  stop_at_spin(g);
  CHECK_EQ(g.x(20), 0);
  g.host.now_ns += 3600ll * 1000000000ll;
  CHECK_EQ(armu_linux_after_restore(g.p), ARMU_OK);
  leave_spin(g, spin);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(21), 1);        // ready at once, with a timeout of zero
  CHECK_EQ(g.get64(kBuf + 0x100) >> 48, 1);   // revents: POLLIN
  CHECK_EQ(g.x(22), -125);     // and the read says why
}

TEST_CASE("test_after_restore_a_sleep_until_an_absolute_time_of_real_time_ends_at_that_time_on_the_new_clock") {
  Proc g;
  g.host.sleep_again = true;
  Guest c;
  c.sys(NR_clock_nanosleep, {0, 1, kBuf, 0}, 19).finish();   // until 15 s of real time
  g.start(c);
  const uint64_t until[2] = {15, 0};
  g.put(kBuf, until, 16);
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  g.host.now_ns += 3600ll * 1000000000ll;
  CHECK_EQ(armu_linux_after_restore(g.p), ARMU_OK);
  g.step(0);
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
}

TEST_CASE("test_after_restore_refuses_a_null_process") {
  CHECK_EQ(armu_linux_after_restore(nullptr), ARMU_ERR_ARG);
}

TEST_CASE("test_a_structure_that_straddles_the_end_or_wraps_is_refused_whole_and_the_last_byte_is_reachable") {
  Proc g;
  g.host.add("/f", false);
  Guest c;
  c.sys(NR_clock_gettime, {0, kTop - 24}, 19)            // fits, and stops short of the bytes checked at the end
      .sys(NR_clock_gettime, {0, kTop - 8}, 20)          // half of it is outside
      .sys(NR_utimensat, {kAtFdcwd, kPath, kTop - 32, 0}, 21)   // two timespecs that end at the end
      .sys(NR_utimensat, {kAtFdcwd, kPath, kTop - 16, 0}, 22)   // the second one is outside
      .sys(NR_utimensat, {kAtFdcwd, kPath, ~0ull - 3, 0}, 23)   // the range wraps past 2^64
      .sys(NR_ppoll, {~0ull - 3, 1, 0, 0}, 24)
      .sys(NR_write, {1, kTop - 1, 1}, 25)               // the last byte of memory
      .sys(NR_write, {1, kTop - 1, 0}, 26)               // an empty range at the same place
      .sys(NR_write, {1, ~0ull, 0}, 27)                  // and far outside
      .finish();
  g.start(c);
  g.put_str(kPath, "/f");
  const uint8_t sentinel[8] = {1, 1, 1, 1, 0, 0, 0, 0};   // also a valid tv_nsec
  g.put(kTop - 8, sentinel, sizeof sentinel);
  const uint8_t zeros[32] = {};
  g.put(kTop - 32, zeros, 24);                           // the two timespecs read at kTop - 32, the second one valid
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), -kEfault);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.x(22), -kEfault);
  CHECK_EQ(g.x(23), -kEfault);
  CHECK_EQ(g.x(24), -kEfault);
  CHECK_EQ(g.x(25), 1);
  CHECK_EQ(g.x(26), 0);
  CHECK_EQ(g.x(27), 0);
  CHECK_EQ(g.host.out.size(), 1);
  CHECK_EQ(g.get64(kTop - 8), 0x01010101ull);   // the refused call copied nothing
}

int main(int argc, char **argv) {
  doctest::Context context(argc, argv);
  return thread_test_result(context.run());
}

// A rename looks its source up before it looks at where it goes.
TEST_CASE("test_a_rename_of_a_missing_file_onto_proc_is_enoent") {
  Proc g;
  Guest c;
  c.sys(NR_renameat, {kAtFdcwd, kPath, kAtFdcwd, kPath + 0x20}, 19).finish();
  g.start(c);
  g.put_str(kPath, "/none");
  g.put_str(kPath + 0x20, "/proc");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -ARMU_ERRNO_ENOENT);
}

// A renamed directory is opened again by its new path: a host that refuses answers the call, and the next use asks again.
TEST_CASE("test_a_renamed_directory_the_host_does_not_open_again_answers_the_error_and_is_opened_at_the_next_use") {
  Proc g;
  g.host.add("/d", true);
  g.host.broken_open = "/e";
  g.host.broken_error = -ARMU_ERRNO_EMFILE;
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, kODirectory, 0}, 19)
      .sys(NR_renameat, {kAtFdcwd, kPath, kAtFdcwd, kPath + 0x20}, 20)
      .sys(NR_fstat, {3, kBuf}, 21);
  const uint64_t spin = c.here();
  c.spin()
      .sys(NR_fstat, {3, kBuf}, 22)
      .finish();
  g.start(c);
  g.put_str(kPath, "/d");
  g.put_str(kPath + 0x20, "/e");
  stop_at_spin(g);
  CHECK_EQ(g.x(21), -ARMU_ERRNO_EMFILE);
  g.host.broken_open.clear();
  leave_spin(g, spin);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(22), 0);
  CHECK_EQ(g.host.opens.size(), 1u);
  CHECK_EQ(g.host.opens.begin()->second.path, "/e");
}
