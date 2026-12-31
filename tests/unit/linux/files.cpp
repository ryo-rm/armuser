// Tests of the calls of the group files (files, descriptors and the file system; crates/linux/src/calls/files.rs). The tests use the host table,
// assembler and process fixture of linux_fixture.h. What the kernel answers for the arguments of these calls is in tests/e2e/linux/files.c; these
// tests are for what the layer stops at, by name.
#include "../linux_fixture.h"
#include "files.h"


namespace {

constexpr int64_t kNrMknodat = 33, kNrFallocate = 47;
constexpr int64_t kNrOpenat2 = 437;
constexpr uint64_t kOAppend = 02000, kORdwr = 2;

}  // namespace

TEST_CASE("rename_distinguishes_distinct_mounts_with_equal_flags") {
  Proc g;
  g.host.add("/a", true);
  g.host.add("/b", true);
  g.host.add("/a/file", false);
  g.table.stat = [](void *u, const char *path, size_t len, uint32_t flags, armu_host_stat *out) -> int32_t {
    const int32_t r = kTable.stat(u, path, len, flags, out);
    if (r == 0 && len >= 2) {
      out->reserved[0] = ARMU_HOST_ST_RDONLY;
      out->reserved[1] = path[1] == 'a' ? 1 : 2;
    }
    return r;
  };
  Guest c;
  c.sys(NR_renameat2, {kAtFdcwd, kPath, kAtFdcwd, kPath2, 0}, 19).finish();
  g.start(c);
  g.put_str(kPath, "/a/file");
  g.put_str(kPath2, "/b/file");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -18);  // EXDEV
}

TEST_CASE("a_hard_link_does_not_cross_into_or_out_of_a_tree_of_the_layer") {
  struct Case { const char *from, *to; int64_t result; };
  const Case cases[] = {
      {"/tmp/f", "/sys/new", -18},           // EXDEV
      {"/tmp/f", "/sys/kernel/new", -18},
      {"/sys/kernel/f", "/tmp/new", -18},
      {"/sys/devices/system/cpu/online", "/tmp/new", -18},
      {"/proc/f", "/tmp/new", -18},
      {"/proc/version", "/tmp/new", -18},
      {"/sys/devices/system/cpu/online", "/sys/new", -30},   // EROFS: the layer's files there are read-only
      {"/sys/kernel/f", "/sys/new", 0},
      {"/tmp/f", "/proc/new", -2},           // procfs answers ENOENT for the name itself
      {"/tmp/f", "/system/new", 0},
      {"/tmp/f", "/dev/new", 0},             // the host's /dev is on the root mount
  };
  for (const Case &q : cases) {
    CAPTURE(std::string(q.from));
    CAPTURE(std::string(q.to));
    Proc g;
    for (const char *dir : {"/", "/tmp", "/sys", "/sys/kernel", "/proc", "/system", "/dev"}) g.host.add(dir, true);
    for (const char *file : {"/tmp/f", "/sys/kernel/f", "/proc/f"}) g.host.add(file, false);
    Guest c;
    c.sys(NR_linkat, {kAtFdcwd, kPath, kAtFdcwd, kPath2, 0}, 19).finish();
    g.start(c);
    g.put_str(kPath, q.from);
    g.put_str(kPath2, q.to);
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(19), q.result);
    CHECK_EQ(g.host.files.count(q.to), q.result == 0);
  }
}

// Recorded on Linux 7.0 arm64. The directory that holds a final "." or ".." is the one that the path before it names.
TEST_CASE("rename_compares_mounts_before_it_refuses_a_final_dot") {
  constexpr int64_t kNoEnt = -2, kBusy = -16, kExist = -17, kRofs = -30, kXdev = -18, kNotDir = -20;
  const char *online = "/sys/devices/system/cpu/online";
  struct Case { const char *from, *to; uint64_t flags; int64_t result; };
  const Case cases[] = {
      {online, "/sys/.", 0, kBusy},
      {online, "/sys/..", 0, kBusy},
      {online, "/sys/.", 1, kExist},   // RENAME_NOREPLACE
      {online, "/sys/x", 0, kRofs},
      {"/sys/f", "/sys/devices/system/cpu/x", 0, kRofs},
      {online, "/tmp/.", 0, kXdev},
      {online, "/tmp/d/..", 0, kXdev},
      {"/tmp/f", "/sys/.", 0, kXdev},
      {"/tmp/f", "/sys/devices/..", 0, kXdev},
      {"/tmp/f", "/proc/.", 0, kXdev},
      {"/sys/.", "/tmp/x", 0, kXdev},
      {"/sys/..", "/tmp/x", 0, kXdev},
      {"/sys/.", "/sys/x", 0, kBusy},
      {"/tmp/.", "/tmp/x", 1, kBusy},
      {"/", "/tmp/x", 0, kBusy},
      {"/", "/sys/x", 0, kXdev},
      {"/tmp/f", "/", 0, kBusy},
      {"/tmp/none", "/tmp/.", 0, kBusy},
      {"/tmp/f/.", "/sys/x", 0, kNotDir},
      {"/tmp/none/.", "/tmp/x", 0, kNoEnt},
      {online, "/tmp/f/.", 0, kNotDir},
      {"/tmp/f", "/tmp/d/none/..", 0, kNoEnt},
  };
  for (const Case &q : cases) {
    CAPTURE(std::string(q.from));
    CAPTURE(std::string(q.to));
    Proc g;
    for (const char *dir : {"/", "/tmp", "/tmp/d", "/sys", "/proc"}) g.host.add(dir, true);
    for (const char *file : {"/tmp/f", "/sys/f"}) g.host.add(file, false);
    Guest c;
    c.sys(NR_renameat2, {kAtFdcwd, kPath, kAtFdcwd, kPath2, q.flags}, 19).finish();
    g.start(c);
    g.put_str(kPath, q.from);
    g.put_str(kPath2, q.to);
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(19), q.result);
  }
}

TEST_CASE("unlink_and_rmdir_refuse_a_final_dot_by_its_kind") {
  struct Case { const char *path; int64_t unlink, rmdir; };
  const Case cases[] = {
      {"/sys/.", -21, -22},    // EISDIR, EINVAL
      {"/sys/..", -21, -39},   // EISDIR, ENOTEMPTY
      {"/tmp/.", -21, -22},
      {"/tmp/..", -21, -39},
      {"/tmp/f/.", -20, -20},  // ENOTDIR
      {"/", -21, -16},         // EISDIR, EBUSY
  };
  for (const Case &q : cases) {
    CAPTURE(std::string(q.path));
    Proc g;
    for (const char *dir : {"/", "/tmp", "/sys"}) g.host.add(dir, true);
    g.host.add("/tmp/f", false);
    Guest c;
    c.sys(NR_unlinkat, {kAtFdcwd, kPath, 0}, 19).sys(NR_unlinkat, {kAtFdcwd, kPath, 0x200}, 20).finish();
    g.start(c);
    g.put_str(kPath, q.path);
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(19), q.unlink);
    CHECK_EQ(g.x(20), q.rmdir);
  }
}

TEST_CASE("a_read_only_mount_follows_the_descriptor_for_changes_to_metadata") {
  Proc g;
  g.host.add("/f", false, "data");
  g.table.fstat = [](void *u, int32_t fd, armu_host_stat *out) -> int32_t {
    const int32_t r = kTable.fstat(u, fd, out);
    if (r == 0 && fd >= 3) out->reserved[0] = ARMU_HOST_ST_RDONLY;
    return r;
  };
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0}, 19)
      .sys(NR_fstatfs, {3, kBuf}, 20)
      .sys(NR_fchmod, {3, 0600}, 21)
      .sys(NR_fchown, {3, 1, 1}, 22)
      .sys(NR_fsetxattr, {3, kPath2, 0, 0, 0}, 23)
      .sys(NR_fremovexattr, {3, kPath2}, 24)
      .finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.put_str(kPath2, "user.test");
  g.run();
  REQUIRE_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 3);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.get64(kBuf + 80), ARMU_HOST_ST_RDONLY);
  for (unsigned reg = 21; reg <= 24; reg++) CHECK_EQ(g.x(reg), -ARMU_ERRNO_EROFS);
}

TEST_CASE("test_fallocate_grows_a_file_and_stops_by_name_on_a_mode_that_belongs_to_a_file_system") {
  Proc g;
  g.host.add("/f", false, "abcd");
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, kORdwr, 0}, 12)
      .sys(kNrFallocate, {3, 0, 0, 10}, 19)
      .sys(kNrFallocate, {3, 16, 0, 10}, 20)   // FALLOC_FL_ZERO_RANGE
      .finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented fallocate a mode other than 0, KEEP_SIZE and PUNCH_HOLE with KEEP_SIZE");
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.host.files.at("/f").data.size(), 10u);
}

TEST_CASE("test_fallocate_stops_by_name_on_a_hole_punched_in_a_file_opened_to_append") {
  Proc g;
  g.host.add("/f", false, "abcd");
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, kORdwr | kOAppend, 0}, 12).sys(kNrFallocate, {3, 3, 0, 2}, 19).finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented fallocate PUNCH_HOLE on a file opened with O_APPEND");
}

TEST_CASE("test_openat2_with_a_resolve_flag_is_enosys_and_opens_a_file_without_one") {
  Proc g;
  g.host.add("/f", false, "abcd");
  Guest c;
  c.sys(kNrOpenat2, {kAtFdcwd, kPath, kBuf, 24}, 19)
      .sys(kNrOpenat2, {kAtFdcwd, kPath, kBuf + 0x20, 24}, 20)   // RESOLVE_NO_SYMLINKS
      .finish();
  g.start(c);
  g.put_str(kPath, "/f");
  const uint64_t how[3] = {0, 0, 0}, resolving[3] = {0, 0, 4};
  g.put(kBuf, how, sizeof how);
  g.put(kBuf + 0x20, resolving, sizeof resolving);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), -38);
  CHECK_EQ(g.x(19), 3);
}

TEST_CASE("test_mknodat_makes_a_regular_file_and_refuses_a_named_pipe") {
  Proc g;
  g.host.add("/", true);
  Guest c;
  c.sys(kNrMknodat, {kAtFdcwd, kPath, 0100644, 0}, 19)
      .sys(kNrMknodat, {kAtFdcwd, kPath2, 010644, 0}, 20)   // S_IFIFO
      .finish();
  g.start(c);
  g.put_str(kPath, "/n");
  g.put_str(kPath2, "/p");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), -1);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.host.files.count("/n"), 1);
  CHECK_EQ(g.host.files.count("/p"), 0);
}

// O_NOATIME is for the owner of the file and for a process with the privilege to override owners (EPERM otherwise). A file the process creates is its own.
// O_PATH ignores it. The layer keeps no access times, so nothing else changes.
TEST_CASE("test_o_noatime_is_for_the_owner_of_the_file_and_for_a_privileged_process") {
  Proc g;
  g.host.add("/", true);
  g.host.files.at("/").perm = 0777;   // the process becomes a user, whose permission the layer checks: it may create a file here
  g.host.add("/theirs", false);
  g.host.add("/mine", false);
  g.host.files.at("/mine").uid = 1000;
  constexpr uint64_t kONoatime = 01000000, kOPath = 010000000;
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, kONoatime, 0}, 19)                        // root: any file
      .sys(NR_setuid, {1000})
      .sys(NR_openat, {kAtFdcwd, kPath, kONoatime, 0}, 20)                     // another user's file
      .sys(NR_openat, {kAtFdcwd, kPath2, kONoatime, 0}, 21)                    // its own
      .sys(NR_openat, {kAtFdcwd, kPath + 0x40, kOCreat | kOWronly | kONoatime, 0644}, 22)   // one it creates
      .sys(NR_openat, {kAtFdcwd, kPath, kOPath | kONoatime, 0}, 23)            // O_PATH ignores the flag
      .finish();
  g.start(c);
  g.put_str(kPath, "/theirs");
  g.put_str(kPath2, "/mine");
  g.put_str(kPath + 0x40, "/created");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19) >= 3, true);
  CHECK_EQ(g.x(20), -kEperm);
  CHECK_EQ(g.x(21) >= 3, true);
  CHECK_EQ(g.x(22) >= 3, true);
  CHECK_EQ(g.x(23) >= 3, true);
}

// The kernel refuses O_NOATIME before it truncates: another user's file keeps its contents when O_WRONLY|O_TRUNC|O_NOATIME gets EPERM.
TEST_CASE("test_o_noatime_of_another_users_file_is_refused_before_it_truncates") {
  Proc g;
  g.host.add("/", true);
  g.host.add("/theirs", false, "keep");
  g.host.files.at("/theirs").perm = 0666;
  constexpr uint64_t kONoatime = 01000000, kOTrunc = 01000;
  Guest c;
  c.sys(NR_setuid, {1000})
      .sys(NR_openat, {kAtFdcwd, kPath, kOWronly | kOTrunc | kONoatime, 0}, 19)
      .finish();
  g.start(c);
  g.put_str(kPath, "/theirs");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEperm);
  CHECK_EQ(g.host.files.at("/theirs").data == "keep", true);
}

// A file of the host has no holes the layer knows: the kernel's answer for a file system without hole support is data up to the end and one hole at the end, and
// ENXIO from the end on (and for a negative offset, as the recording shows). Anything else a descriptor can be stops by name or answers as its kind does.
TEST_CASE("test_seek_data_and_seek_hole_find_the_data_to_the_end_and_one_hole_there") {
  Proc g;
  g.host.add("/", true);
  g.host.add("/f", false, "abcdef");
  g.host.add("/e", false);
  g.host.add("/d", true);
  constexpr uint64_t kData = 3, kHole = 4, kEnxio = 6, kEspipe = 29;
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 12)
      .sys(NR_lseek, {3, 2, kData}, 13)
      .sys(NR_lseek, {3, 2, kHole}, 14)
      .sys(NR_lseek, {3, 0, 1}, 15)                    // SEEK_CUR: the hole of the last call
      .sys(NR_lseek, {3, 6, kData}, 16)
      .sys(NR_lseek, {3, 6, kHole}, 17)
      .sys(NR_lseek, {3, ~0ull, kData}, 18)            // -1
      .sys(NR_lseek, {3, 0, 1}, 19)                    // the refusals moved nothing
      .sys(NR_openat, {kAtFdcwd, kPath2, 0, 0}, 12)
      .sys(NR_lseek, {4, 0, kData}, 20)                // an empty file
      .sys(NR_openat, {kAtFdcwd, kPath + 0x40, kODirectory, 0}, 12)
      .sys(NR_lseek, {5, 0, kHole}, 21)                // a directory
      .sys(NR_pipe2, {kBuf, 0})
      .sys(NR_lseek, {6, 0, kHole}, 22)                // a pipe
      .finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.put_str(kPath2, "/e");
  g.put_str(kPath + 0x40, "/d");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(13), 2);
  CHECK_EQ(g.x(14), 6);
  CHECK_EQ(g.x(15), 6);
  CHECK_EQ(g.x(16), -(int64_t) kEnxio);
  CHECK_EQ(g.x(17), -(int64_t) kEnxio);
  CHECK_EQ(g.x(18), -(int64_t) kEnxio);
  CHECK_EQ(g.x(19), 6);
  CHECK_EQ(g.x(20), -(int64_t) kEnxio);
  CHECK_EQ(g.x(21), -kEinval);
  CHECK_EQ(g.x(22), -(int64_t) kEspipe);
}

// A call does a bounded piece of work and returns a short count, as a kernel may, so that a step of a run returns within its budget: sendfile and
// copy_file_range move at most 1 MiB, and the caller asks again for the rest.
TEST_CASE("test_sendfile_moves_at_most_one_mebibyte_a_call_and_the_caller_asks_again") {
  Proc g;
  g.host.add("/src", false, std::string(3 << 20, 'x'));
  g.host.add("/dst", false);
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 12)
      .sys(NR_openat, {kAtFdcwd, kPath2, kOWronly, 0}, 13)
      .sys(NR_sendfile, {4, 3, 0, 1ull << 40}, 19)
      .sys(NR_sendfile, {4, 3, 0, 1ull << 40}, 20)
      .sys(NR_sendfile, {4, 3, 0, 1ull << 40}, 21)
      .sys(NR_sendfile, {4, 3, 0, 1ull << 40}, 22)
      .finish();
  g.start(c);
  g.put_str(kPath, "/src");
  g.put_str(kPath2, "/dst");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 1 << 20);
  CHECK_EQ(g.x(20), 1 << 20);
  CHECK_EQ(g.x(21), 1 << 20);
  CHECK_EQ(g.x(22), 0);
  CHECK_EQ(g.host.files.at("/dst").data.size(), 3u << 20);
}

TEST_CASE("linkat_follows_forty_symlinks_but_not_forty_one") {
  Proc g;
  g.host.add("/", true);
  g.host.add("/d", true);
  g.host.add("/d/0", false, "data");
  for (int i = 1; i <= 41; ++i) {
    const auto path = "/d/" + std::to_string(i);
    g.host.add(path, false, "/d/" + std::to_string(i - 1));
    g.host.files.at(path).link = true;
  }
  Guest c;
  c.sys(NR_linkat, {kAtFdcwd, kPath, kAtFdcwd, kPath2, 0x400}, 19)
      .sys(NR_linkat, {kAtFdcwd, kPath + 64, kAtFdcwd, kPath2, 0x400}, 20).finish();
  g.start(c);
  g.put_str(kPath, "/d/41");
  g.put_str(kPath + 64, "/d/40");
  g.put_str(kPath2, "/d/new");
  g.run();
  REQUIRE_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -ARMU_ERRNO_ELOOP);
  CHECK_EQ(g.x(20), 0);
}

TEST_CASE("privileged_truncate_of_proc_text_preserves_its_contents") {
  Proc g;
  Guest c;
  c.sys(NR_truncate, {kPath, 0}, 19).sys(NR_openat, {kAtFdcwd, kPath, 0, 0})
      .sys(NR_read, {3, kBuf, 3}, 20).finish();
  g.start(c);
  g.put_str(kPath, "/proc/net/unix");
  g.run();
  REQUIRE_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), 3);
  CHECK_EQ(memcmp(g.get(kBuf, 3).data(), "Num", 3), 0);
}

TEST_CASE("pipe_times_do_not_change_between_stat_calls") {
  Proc g;
  Guest c;
  c.sys(NR_pipe2, {kBuf, 0}).sys(NR_fstat, {3, kBuf + 16}, 19)
      .sys(NR_fstat, {4, kBuf + 160}, 20).finish();
  g.host.step_ns = 1000000;
  g.start(c);
  g.run();
  REQUIRE_EQ(g.result, ARMU_LINUX_EXIT);
  REQUIRE_EQ(g.x(19), 0);
  REQUIRE_EQ(g.x(20), 0);
  CHECK_EQ(g.get(kBuf + 16 + 72, 48), g.get(kBuf + 160 + 72, 48));
}

TEST_CASE("sendfile_checks_the_current_position_for_overflow") {
  Proc g;
  g.host.add("/src", false, "abc");
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}).sys(NR_lseek, {3, 1, 0})
      .sys(NR_sendfile, {1, 3, 0, INT64_MAX}, 19)
      .sys(NR_lseek, {3, 0, 1}, 20).finish();
  g.start(c);
  g.put_str(kPath, "/src");
  g.run();
  REQUIRE_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -ARMU_ERRNO_EINVAL);
  CHECK_EQ(g.x(20), 1);
}

TEST_CASE("copy_file_range_restores_the_input_when_the_output_seek_fails") {
  Proc g;
  g.host.add("/src", false, "abc");
  g.host.add("/dst", false);
  g.table.seek = [](void *u, int32_t fd, int64_t offset, int32_t whence) -> int64_t {
    if (offset == 9 && whence == ARMU_HOST_SEEK_SET) return -ARMU_ERRNO_EIO;
    return kTable.seek(u, fd, offset, whence);
  };
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0})
      .sys(NR_openat, {kAtFdcwd, kPath2, kOWronly, 0})
      .sys(NR_copy_file_range, {3, kBuf, 4, kBuf + 8, 1, 0}, 19)
      .sys(NR_lseek, {3, 0, 1}, 20).finish();
  g.start(c);
  g.put_str(kPath, "/src");
  g.put_str(kPath2, "/dst");
  const uint64_t offsets[] = {1, 9};
  g.put(kBuf, offsets, sizeof offsets);
  g.run();
  REQUIRE_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -ARMU_ERRNO_EIO);
  CHECK_EQ(g.x(20), 0);
}

TEST_CASE("test_copy_file_range_moves_at_most_one_mebibyte_a_call") {
  Proc g;
  g.host.add("/src", false, std::string(3 << 20, 'x'));
  g.host.add("/dst", false);
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 12)
      .sys(NR_openat, {kAtFdcwd, kPath2, kOWronly, 0}, 13)
      .sys(NR_copy_file_range, {3, 0, 4, 0, 1ull << 40, 0}, 19)
      .sys(NR_copy_file_range, {3, 0, 4, 0, 1ull << 40, 0}, 20)
      .finish();
  g.start(c);
  g.put_str(kPath, "/src");
  g.put_str(kPath2, "/dst");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 1 << 20);
  CHECK_EQ(g.x(20), 1 << 20);
  CHECK_EQ(g.host.files.at("/dst").data.size(), 2u << 20);
}

// A hole is made by writing zeros, which the host does not do for free: a range inside the file of more than 1 MiB stops by name instead of holding the
// step for as long as the host takes. A range that reaches the end of the file is cut off and grown again (two truncations), whatever its length.
TEST_CASE("test_fallocate_punch_hole_stops_by_name_beyond_one_mebibyte_inside_a_file") {
  Proc g;
  g.host.add("/f", false, std::string(4 << 20, 'x'));
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 2, 0}, 12).sys(kNrFallocate, {3, 3, 0, (2 << 20)}, 19).finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented fallocate PUNCH_HOLE of more than 1 MiB inside a file");
  CHECK_EQ(g.host.files.at("/f").data == std::string(4 << 20, 'x'), 1);
}

TEST_CASE("test_fallocate_punch_hole_to_the_end_of_a_file_cuts_and_grows_it_again") {
  Proc g;
  g.host.add("/f", false, std::string(4 << 20, 'x'));
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 2, 0}, 12).sys(kNrFallocate, {3, 3, 1 << 20, 1ull << 40}, 19).finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  const std::string &data = g.host.files.at("/f").data;
  CHECK_EQ(data.size(), 4u << 20);
  CHECK_EQ(data.substr(0, 1 << 20) == std::string(1 << 20, 'x'), 1);
  CHECK_EQ(data.substr(1 << 20) == std::string(3 << 20, '\0'), 1);
}

// A host that reports a size no file has (2^63 or more) does not crash the layer.
TEST_CASE("test_fionread_of_a_file_whose_size_the_host_reports_beyond_the_largest_file_does_not_panic") {
  Proc g;
  g.host.add("/f", false, "abcd");
  g.host.files.at("/f").huge = 1ull << 63;
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 12).sys(NR_lseek, {3, 5, 0}, 18).sys(NR_ioctl, {3, 0x541b, kBuf}, 19).finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
}

// No file of the layer has a file system identity (FS_IOC_GETFSUUID, FS_IOC_GETFSSYSFSPATH) or takes an extended attribute.
TEST_CASE("test_the_file_system_identity_requests_are_enotty_and_setting_an_attribute_eopnotsupp") {
  Proc g;
  g.host.add("/f", false, "abcd");
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 12)
      .sys(NR_ioctl, {3, 0x80111500, kBuf}, 19)
      .sys(NR_ioctl, {3, 0x80811501, kBuf}, 20)
      .sys(7, {3, kPath, kBuf, 1, 0}, 21)          // fsetxattr
      .finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -25);
  CHECK_EQ(g.x(20), -25);
  CHECK_EQ(g.x(21), -95);
}

// The host takes times from the year 1678 to 2262 (nanoseconds in an int64_t, with the smallest value for "keep"): a time beyond them stops by name
// instead of wrapping into another time.
TEST_CASE("test_utimensat_stops_by_name_on_a_time_the_host_cannot_hold") {
  Proc g;
  g.host.add("/f", false, "abcd");
  Guest c;
  c.sys(NR_utimensat, {kAtFdcwd, kPath, kBuf, 0}, 19).finish();
  g.start(c);
  g.put_str(kPath, "/f");
  const int64_t times[4] = {0, 0, 10000000000ll, 0};   // the access time is the epoch, the modification time the year 2286
  g.put(kBuf, times, sizeof times);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented utimensat of a time outside the years 1678 to 2262");
}

// A program that is refused after its image was loaded leaves nothing behind: the run takes another program.
TEST_CASE("test_a_refused_program_leaves_the_run_free_for_another") {
  Proc g;
  Guest c;
  c.finish();
  const armu_linux_config cfg = config_for(&g.table, 5 << 20);
  REQUIRE_EQ(armu_linux_new(&cfg, &g.p), ARMU_OK);
  const char *argv[] = {"guest", nullptr};
  // 900 KiB of zeros after the code: the image fits 5 MiB of memory, but leaves no room for the stack. The small one is a page (the image of the
  // other tests, with their buffers, does not fit this memory).
  const std::vector<uint8_t> big = elf_of(c.code, 900 << 10, 0), small = elf_of(c.code, 0, 0);
  CHECK_EQ(armu_linux_exec(g.p, big.data(), big.size(), argv, argv + 1) != ARMU_OK, 1);
  CHECK_EQ(armu_linux_exec(g.p, small.data(), small.size(), argv, argv + 1), ARMU_OK);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
}

// What the layer keeps outside guest memory for a guest is charged to the budget of host memory, which is the size of guest memory: a pipe takes its whole
// capacity (64 KiB) from its making to the close of its last end, and a record lock a record, so that a loop of them ends in an error and not in an
// allocation that fails. The guests below loop in assembly: x19 counts the calls, x22 holds the result of the last one.
TEST_CASE("test_pipes_are_charged_to_the_memory_budget_and_a_loop_of_them_ends_in_enomem") {
  Proc g;
  Guest c;
  c.mov(21, kBss);
  c.mov(19, 0);
  c.raw({0xaa1503e0u,    // L: mov x0, x21
         0xd2800001u,    // mov x1, #0
         0xd2800768u,    // mov x8, #59 (pipe2)
         0xd4000001u,    // svc #0
         0xaa0003f6u,    // mov x22, x0
         0x91000673u,    // add x19, x19, #1
         0xb5000076u,    // cbnz x22, done
         0xf103227fu,    // cmp x19, #200
         0x54ffff0bu});  // b.lt L
  c.finish();
  g.start(c, kSmallMemory, 0x1000, 0);   // an image of two pages: the default one, with the buffers of the other tests, does not fit this memory
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(22), -kEnomem);
  CHECK_LE(g.x(19), 100);
}

// A lock is set among the locks of its process on its file: the cost of a call does not grow with the locks of the run.
TEST_CASE("test_setting_a_record_lock_among_many_stays_cheap") {
  Proc g;
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, 0x401800, 2, 0}, 12);   // /f as descriptor 3
  c.mov(21, kBss);
  c.mov(23, 40000);
  c.mov(19, 0);
  c.raw({0xd2800060u,    // L: mov x0, #3
         0xd28000c1u,    // mov x1, #6 (F_SETLK)
         0xaa1503e2u,    // mov x2, x21
         0xd2800328u,    // mov x8, #25 (fcntl)
         0x8b130274u,    // add x20, x19, x19: the start of the next lock, so that no two touch
         0xf90006b4u,    // str x20, [x21, #8]
         0xd4000001u,    // svc #0
         0xaa0003f6u,    // mov x22, x0
         0x91000673u,    // add x19, x19, #1
         0xb5000076u,    // cbnz x22, done
         0xeb17027fu,    // cmp x19, x23
         0x54fffeabu});  // b.lt L
  c.finish();
  g.host.add("/f", false, "abcd");
  g.start(c, kMemSize, 0x1000, 0);
  g.put_str(0x401800, "/f");
  uint8_t raw[32] = {1, 0, 0, 0, 0, 0, 0, 0};   // F_WRLCK, SEEK_SET, start 0 (the loop sets it), length 1
  const uint64_t len = 1;
  memcpy(raw + 16, &len, 8);
  g.put(kBss, raw, sizeof raw);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(22), 0);
  CHECK_EQ(g.x(19), 40000);
}

TEST_CASE("test_record_locks_are_charged_to_the_memory_budget_and_a_loop_of_them_ends_in_enolck") {
  Proc g;
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, 0x401800, 2, 0}, 12);   // /f as descriptor 3
  c.mov(21, kBss);
  c.mov(23, 100000);
  c.mov(19, 0);
  c.raw({0xd2800060u,    // L: mov x0, #3
         0xd28000c1u,    // mov x1, #6 (F_SETLK)
         0xaa1503e2u,    // mov x2, x21
         0xd2800328u,    // mov x8, #25 (fcntl)
         0x8b130274u,    // add x20, x19, x19: the start of the next lock, so that no two touch
         0xf90006b4u,    // str x20, [x21, #8]
         0xd4000001u,    // svc #0
         0xaa0003f6u,    // mov x22, x0
         0x91000673u,    // add x19, x19, #1
         0xb5000076u,    // cbnz x22, done
         0xeb17027fu,    // cmp x19, x23
         0x54fffeabu});  // b.lt L
  c.finish();
  g.host.add("/f", false, "abcd");
  g.start(c, kSmallMemory, 0x1000, 0);   // an image of two pages: the default one, with the buffers of the other tests, does not fit this memory
  g.put_str(0x401800, "/f");
  uint8_t raw[32] = {1, 0, 0, 0, 0, 0, 0, 0};   // F_WRLCK, SEEK_SET, start 0 (the loop sets it), length 1
  const uint64_t len = 1;
  memcpy(raw + 16, &len, 8);
  g.put(kBss, raw, sizeof raw);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(22), -37);
  CHECK_LE(g.x(19), 60000);
}

// A process that gave up the privilege is refused what the owner, the group and the mode of the file say (the e2e program identity holds the cases the kernel
// answers; these are the ones through the layer's own host table).
TEST_CASE("test_a_process_that_gave_up_root_is_refused_what_the_modes_and_owners_say") {
  Proc g;
  g.host.add("/", true);
  g.host.files.at("/").perm = 0755;
  g.host.add("/priv", false, "secret");
  g.host.files.at("/priv").perm = 0600;
  g.host.add("/ro", false, "ro");
  g.host.files.at("/ro").perm = 0644;
  g.host.add("/mine", false, "mine");
  g.host.files.at("/mine").perm = 0600;
  g.host.files.at("/mine").uid = 1000;
  Guest c;
  c.sys(NR_setuid, {1000})
      .sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 19)                       // /priv for reading
      .sys(NR_openat, {kAtFdcwd, kPath2, 0, 0}, 20)                      // /ro for reading
      .sys(NR_openat, {kAtFdcwd, kPath2, kOWronly, 0}, 21)               // /ro for writing
      .sys(NR_openat, {kAtFdcwd, kPath + 0x40, 2, 0}, 22)                // /mine for both
      .sys(NR_fchmodat, {kAtFdcwd, kPath, 0777}, 23)                     // a file of root
      .sys(NR_fchmodat, {kAtFdcwd, kPath + 0x40, 0644}, 24)              // its own
      .sys(NR_fchownat, {kAtFdcwd, kPath + 0x40, 0, ~0ull, 0}, 25)       // give it away
      .sys(NR_openat, {kAtFdcwd, kPath + 0x60, kOCreat | kOWronly, 0644}, 26)   // a name in a directory of root
      .sys(NR_unlinkat, {kAtFdcwd, kPath2, 0}, 27)                       // an entry of a directory of root
      .sys(NR_faccessat, {kAtFdcwd, kPath, 4}, 28)
      .finish();
  g.start(c);
  g.put_str(kPath, "/priv");
  g.put_str(kPath2, "/ro");
  g.put_str(kPath + 0x40, "/mine");
  g.put_str(kPath + 0x60, "/new");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -13);   // EACCES
  CHECK_EQ(g.x(20) >= 3, true);
  CHECK_EQ(g.x(21), -13);
  CHECK_EQ(g.x(22) >= 3, true);
  CHECK_EQ(g.x(23), -1);    // EPERM
  CHECK_EQ(g.x(24), 0);
  CHECK_EQ(g.x(25), -1);
  CHECK_EQ(g.x(26), -13);
  CHECK_EQ(g.x(27), -13);
  CHECK_EQ(g.x(28), -13);
  CHECK_EQ(g.host.files.count("/new"), 0u);
  CHECK_EQ(g.host.files.count("/ro"), 1u);
}

// A relative name starts at the working directory and checks the search permission of what it walks from there, not of the directories above it (the e2e
// program identity records the same against a kernel).
TEST_CASE("test_a_relative_name_is_not_checked_against_the_directories_above_the_working_directory") {
  Proc g;
  g.host.add("/", true);
  g.host.files.at("/").perm = 0755;
  g.host.add("/a", true);
  g.host.files.at("/a").perm = 0700;
  g.host.add("/a/sub", true);
  g.host.files.at("/a/sub").perm = 0755;
  g.host.add("/a/sub/f", false, "f");
  g.host.files.at("/a/sub/f").perm = 0644;
  Guest c;
  c.sys(NR_chdir, {kPath}, 18)
      .sys(NR_setuid, {1000})
      .sys(NR_openat, {kAtFdcwd, kPath2, 0, 0}, 19)            // "f" from /a/sub
      .sys(NR_openat, {kAtFdcwd, kPath + 0x40, 0, 0}, 20)      // the whole path through /a
      .sys(NR_openat, {kAtFdcwd, kPath + 0x80, 0, 0}, 21)      // "../x": through /a again
      .finish();
  g.start(c);
  g.put_str(kPath, "/a/sub");
  g.put_str(kPath2, "f");
  g.put_str(kPath + 0x40, "/a/sub/f");
  g.put_str(kPath + 0x80, "../x");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(18), 0);
  CHECK_EQ(g.x(19) >= 3, true);
  CHECK_EQ(g.x(20), -13);   // EACCES
  CHECK_EQ(g.x(21), -13);
}

// Both times omitted asks for nothing: a kernel answers 0 without looking at the file, whoever the caller is.
TEST_CASE("test_utimensat_with_both_times_omitted_is_refused_to_nobody") {
  Proc g;
  g.host.add("/", true);
  g.host.files.at("/").perm = 0755;
  g.host.add("/f", false, "f");
  g.host.files.at("/f").perm = 0644;
  Guest c;
  c.sys(NR_setuid, {1000}).sys(NR_utimensat, {kAtFdcwd, kPath, kBuf, 0}, 19).finish();
  g.start(c);
  g.put_str(kPath, "/f");
  const int64_t times[4] = {0, 0x3ffffffe, 0, 0x3ffffffe};   // UTIME_OMIT twice
  g.put(kBuf, times, sizeof times);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
}

// A slash at the end of a path asks for a directory, and "." and ".." are no names to remove: the layer answers before the host sees the path.
TEST_CASE("test_the_end_of_a_path_means_what_the_kernel_says_for_a_slash_a_dot_and_a_dot_dot") {
  Proc g;
  g.host.add("/", true);
  g.host.add("/f", false, "x");
  g.host.add("/d", true);
  g.host.add("/d/in", true);
  Guest c;
  c.sys(NR_newfstatat, {kAtFdcwd, kPath, kBuf, 0}, 19)                   // "/f/"
      .sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 20)
      .sys(NR_unlinkat, {kAtFdcwd, kPath, 0}, 21)
      .sys(NR_unlinkat, {kAtFdcwd, kPath2, 0}, 22)                       // "/d/"
      .sys(NR_unlinkat, {kAtFdcwd, kPath + 0x40, 0x200}, 23)             // rmdir "/d/in/."
      .sys(NR_unlinkat, {kAtFdcwd, kPath + 0x60, 0x200}, 24)             // rmdir "/d/in/.."
      .sys(NR_openat, {kAtFdcwd, kPath + 0x80, kOCreat | kOWronly, 0644}, 25)   // "/new/"
      .sys(NR_newfstatat, {kAtFdcwd, kPath2, kBuf, 0}, 26)               // "/d/"
      .finish();
  g.start(c);
  g.put_str(kPath, "/f/");
  g.put_str(kPath2, "/d/");
  g.put_str(kPath + 0x40, "/d/in/.");
  g.put_str(kPath + 0x60, "/d/in/..");
  g.put_str(kPath + 0x80, "/new/");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEnotdir);
  CHECK_EQ(g.x(20), -kEnotdir);
  CHECK_EQ(g.x(21), -kEnotdir);
  CHECK_EQ(g.x(22), -21);   // EISDIR
  CHECK_EQ(g.x(23), -kEinval);
  CHECK_EQ(g.x(24), -39);   // ENOTEMPTY
  CHECK_EQ(g.x(25), -21);
  CHECK_EQ(g.x(26), 0);
  CHECK_EQ(g.host.files.count("/new"), 0u);
}

// A buffer of one record is enough for getdents64, and a seek to a d_off that an earlier call returned goes on after that entry (seekdir and telldir).
TEST_CASE("test_getdents64_fits_one_record_a_call_and_lseek_goes_back_to_the_d_off_of_an_entry") {
  Proc g;
  g.host.add("/", true);
  g.host.add("/d", true);
  g.host.add("/d/a", false);
  g.host.add("/d/b", false);
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, kODirectory, 0}, 12)
      .sys(NR_getdents64, {3, kBuf, 23}, 19)             // one byte short of "."
      .sys(NR_getdents64, {3, kBuf, 24}, 20)             // "."
      .sys(NR_getdents64, {3, kBuf + 0x40, 24}, 21)      // ".."
      .sys(NR_getdents64, {3, kBuf + 0x80, 24}, 22)      // "a"
      .sys(NR_lseek, {3, 0, 1}, 23)                      // the position is the d_off of "a"
      .sys(NR_lseek, {3, 1, 0}, 24)                      // after "."
      .sys(NR_getdents64, {3, kBuf + 0xc0, 24}, 25)      // ".."
      .sys(NR_lseek, {3, 3, 0}, 26)                      // after "a"
      .sys(NR_getdents64, {3, kBuf + 0x100, 24}, 27)     // "b"
      .sys(NR_getdents64, {3, kBuf + 0x140, 24}, 28)     // the end
      .sys(NR_lseek, {3, ~0ull, 0}, 29)                  // a position below 0
      .sys(NR_lseek, {3, 0, 2}, 30)                      // from the end
      .finish();
  g.start(c);
  g.put_str(kPath, "/d");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEinval);
  CHECK_EQ(g.x(20), 24);
  CHECK_EQ(g.x(21), 24);
  CHECK_EQ(g.x(22), 24);
  CHECK_EQ(g.get(kBuf + 0x80 + 19, 1)[0], 'a');
  CHECK_EQ(g.x(23), 3);
  CHECK_EQ(g.x(24), 1);
  CHECK_EQ(g.x(25), 24);
  CHECK_EQ(g.get(kBuf + 0xc0 + 19, 2)[1], '.');
  CHECK_EQ(g.x(26), 3);
  CHECK_EQ(g.x(27), 24);
  CHECK_EQ(g.get(kBuf + 0x100 + 19, 1)[0], 'b');
  CHECK_EQ(g.x(28), 0);
  CHECK_EQ(g.x(29), -kEinval);
  CHECK_EQ(g.x(30), -kEinval);
}

// A time before 1970 is seconds below zero and nanoseconds in [0, 1e9), in struct stat and in statx.
TEST_CASE("test_stat_reports_a_time_before_1970_with_nanoseconds_in_range") {
  Proc g;
  g.host.add("/f", false, "abcd");
  g.host.files.at("/f").time_ns = -1500000000;   // 1.5 s before the epoch
  Guest c;
  c.sys(NR_newfstatat, {kAtFdcwd, kPath, kBuf, 0}, 19).sys(NR_statx, {kAtFdcwd, kPath, 0, 0x7ff, kBuf + 0x100}, 20).finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.get64(kBuf + 88), (uint64_t) -2);          // st_mtime
  CHECK_EQ(g.get64(kBuf + 96), 500000000);              // st_mtime_nsec
  CHECK_EQ(g.get64(kBuf + 0x100 + 112), (uint64_t) -2);   // stx_mtime.tv_sec
  CHECK_EQ(g.get32(kBuf + 0x100 + 120), 500000000);
}

// F_SETLKW fails with EDEADLK when its wait would close a circle: the caller holds a lock that the holder of the lock in its way waits for. The other
// process still waits, and gets its lock when the first gives its own up.
TEST_CASE("test_f_setlkw_fails_with_edeadlk_when_two_processes_would_wait_for_each_other") {
  Proc g;
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 2, 0})                 // /f as descriptor 3
      .sys(NR_pipe2, {kBuf + 0x600, 0})                     // 4 and 5
      .sys(NR_fcntl, {3, 6, kBuf + 0x100}, 19)              // the parent locks byte 0
      .fork()
      .sys(NR_fcntl, {3, 6, kBuf + 0x120}, 0)               // the child locks byte 1,
      .sys(NR_write, {5, kPath, 1}, 0)                      // says so,
      .sys(NR_fcntl, {3, 7, kBuf + 0x100}, 0)               // and waits for byte 0
      .raw({0xd2800bc8u, 0xd4000001u})                      // mov x8, #94; svc #0: exit_group with the result of the wait
      .parent()
      .sys(NR_read, {4, kBuf + 0x700, 1}, 0)
      .sys(NR_fcntl, {3, 7, kBuf + 0x120}, 20)              // the parent waits for byte 1: one of the two waits cannot end
      .sys(NR_kill, {101, 9}, 0)
      .sys(NR_wait4, {101, kBuf + 0x710, 0, 0}, 21)
      .finish();
  g.host.add("/f", false, "abcd");
  g.start(c);
  g.put_str(kPath, "/f");
  const struct { int16_t type, whence; int32_t pad; int64_t start, len; int64_t pid; } locks[2] = {{1, 0, 0, 0, 1, 0}, {1, 0, 0, 1, 1, 0}};   // F_WRLCK of one byte
  g.put(kBuf + 0x100, &locks[0], 32);
  g.put(kBuf + 0x120, &locks[1], 32);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(21), 101);
  const int64_t parent = g.x(20), child = (int64_t) g.get32(kBuf + 0x710);
  // Whichever asked second got EDEADLK: the parent, and then the child still waited and was killed; or the child, which then exited with the
  // low byte of -35 and left its lock to the parent.
  CHECK_EQ((parent == -35 && child == 9) || (parent == 0 && child == (221 << 8)), true);
}

// A read or a write of a regular file moves the whole count, as a kernel does but at the end of the file, whether the buffer is in the block or in a lazy
// area (a private anonymous mapping of 1 MiB or more): the layer works in pieces inside the call, and a piece is not a short count.
TEST_CASE("test_read_and_write_of_a_file_move_the_whole_count_through_a_buffer_in_a_lazy_area") {
  Proc g;
  const uint64_t len = 4 << 20, area = (1ull << 47) - len;
  std::string data(len, 'x');
  for (size_t i = 0; i < data.size(); i++) data[i] = (char) (i % 251);
  g.host.add("/in", false, data);
  g.host.add("/out", false);
  g.host.add("/out2", false);
  Guest c;
  c.sys(NR_mmap, {0, len, 3, 0x22, ~0ull, 0}, 19)
      .sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 20)           // descriptor 3
      .sys(NR_read, {3, area, 2 * len}, 21)                  // the file ends first: the whole file, then the end
      .sys(NR_read, {3, area, 1}, 22)
      .sys(NR_openat, {kAtFdcwd, kPath2, kOWronly, 0}, 23)   // descriptor 4
      .sys(NR_write, {4, area, len}, 24)
      .sys(NR_openat, {kAtFdcwd, kPath2 + 0x20, kOWronly, 0}, 25)   // descriptor 5
      .sys(NR_pwrite64, {5, area, len, 0}, 26)
      .sys(NR_pread64, {3, area + len - 100, 100, len - 100}, 27)
      .finish();
  g.start(c);
  g.put_str(kPath, "/in");
  g.put_str(kPath2, "/out");
  g.put_str(kPath2 + 0x20, "/out2");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), (int64_t) area);
  CHECK_EQ(g.x(21), (int64_t) len);
  CHECK_EQ(g.x(22), 0);
  CHECK_EQ(g.x(24), (int64_t) len);
  CHECK_EQ(g.x(26), (int64_t) len);
  CHECK_EQ(g.x(27), 100);
  CHECK_EQ(g.host.files.at("/out").data == data, true);
  CHECK_EQ(g.host.files.at("/out2").data == data, true);
  CHECK_EQ(memcmp(g.get(area, 4096).data(), data.data(), 4096), 0);
  CHECK_EQ(memcmp(g.get(area + len - 4096, 4096).data(), data.data() + len - 4096, 4096), 0);
}

// A read into a buffer of a lazy area whose pages are not neighbours in the block fills a copy: only the bytes the read moved go back, so a store
// that guest code on another cpu made meanwhile to the rest of the buffer stays, as on a kernel.
TEST_CASE("test_a_read_through_a_copy_of_a_lazy_buffer_leaves_the_bytes_it_did_not_move") {
  Proc g;
  const uint64_t len = 1 << 20, area = (1ull << 47) - len;
  g.host.add("/in", false, "0123456789abcdef");
  Guest c;
  c.sys(NR_mmap, {0, len, 3, 0x22, ~0ull, 0}, 19)
      .sys(NR_clock_gettime, {1, area + 0x1000}, 20)   // the second page has memory, the first not
      .sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 21)     // descriptor 3
      .sys(NR_read, {3, area + 0xf00, 0x200}, 22)
      .finish();
  g.start(c);
  g.put_str(kPath, "/in");
  const uint64_t stored = 0x5354'4f52'4544'2121ull;
  g.host.during_read = [&] { g.put(area + 0x1080, &stored, 8); };
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), (int64_t) area);
  CHECK_EQ(g.x(22), 16);
  CHECK_EQ(memcmp(g.get(area + 0xf00, 16).data(), "0123456789abcdef", 16), 0);
  CHECK_EQ(g.get64(area + 0x1080), stored);
}

namespace {

constexpr uint64_t kAtEmptyPath = 0x1000, kAtSymlinkNofollow = 0x100;
constexpr uint64_t kFsetfl = 4;

void add_link(Proc &g, const char *path, const char *target) {
  g.host.add(path, false, target);
  g.host.files[path].link = true;
}
void add_dir(Proc &g, const char *path, int32_t perm) {
  g.host.add(path, true);
  g.host.files[path].perm = perm;
}

}  // namespace

// The host lookups of a walk are counted, not timed: a path of 800 names and then 800 ".." makes one lookup for each name before its last and, for a process
// that has to be searched, one more to ask what the directory it leaves allows.
TEST_CASE("test_a_path_with_many_dotdots_costs_host_lookups_in_proportion_to_its_names") {
  for (int user = 0; user < 2; user++) {
    Proc g;
    g.host.add("/", true);
    std::string chain, rel;
    for (int i = 0; i < 800; i++) {
      chain += "/a";
      g.host.add(chain, true);
      rel += "a/";
    }
    for (int i = 0; i < 800; i++) rel += "../";
    rel += "x";
    g.host.add("/x", false, "x");
    Guest c;
    if (user) c.sys(NR_setuid, {1000});
    c.sys(NR_newfstatat, {kAtFdcwd, kPath, kBuf, 0}, 19).finish();
    g.start(c);
    g.put_str(kPath, rel.c_str());
    const uint64_t before = g.host.stats;
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(19), 0);
    CHECK_EQ(g.host.readlinks, 0u);
    // A name looked up once each (800), the directory a ".." leaves asked for once each for a process that is searched (800 more), and the call's own stat.
    CHECK_EQ(g.host.stats - before <= (user ? 1600u : 800u) + 16, true);
  }
}

// What a symbolic link or ".." leads through is searched as the names of the path are: a process that gave up its privilege cannot reach a file through a
// link into a directory it may not search, or out of one by "..", or make a name through a dangling link in a directory it may not write, or make such a
// directory its working directory with a descriptor it opened before. The kernel answers the same (tests/e2e/linux/identity.c, "paths").
TEST_CASE("test_a_link_or_dotdot_does_not_get_a_process_past_a_directory_it_cannot_search") {
  Proc g;
  g.host.add("/", true);
  add_dir(g, "/open", 0755);
  add_dir(g, "/open/closed", 0700);
  g.host.add("/open/x", false, "x");
  g.host.add("/open/closed/f", false, "f");
  add_dir(g, "/secret", 0700);
  g.host.add("/secret/f", false, "f");
  add_dir(g, "/ro", 0555);
  add_link(g, "/l", "/secret/f");
  add_link(g, "/sl", "/secret");
  add_link(g, "/dl", "/ro/new");
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 18)                                  // root: through the link
      .sys(NR_openat, {kAtFdcwd, kPath + 0x40, 010000000, 0}, 29)                // /secret by O_PATH, while the process may
      .sys(NR_setuid, {1000})
      .sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 19)                               // a link to a file in a closed directory
      .sys(NR_openat, {kAtFdcwd, kPath + 0x20, 0, 0}, 20)                        // a link to the closed directory, then a name in it
      .sys(NR_openat, {kAtFdcwd, kPath + 0x60, 0, 0}, 21)                        // into a closed directory and out by ".."
      .sys(NR_openat, {kAtFdcwd, kPath + 0x80, kOCreat | kOWronly, 0644}, 22)    // made through a dangling link into a directory that is not open
      .sys(NR_newfstatat, {kAtFdcwd, kPath, kBuf, 0}, 23)
      .sys(NR_newfstatat, {kAtFdcwd, kPath, kBuf, kAtSymlinkNofollow}, 24)       // the link itself is not followed
      .sys(NR_openat, {kAtFdcwd, kPath + 0xa0, 0, 0}, 25)                        // a path that stays where it may go
      .sys(NR_faccessat, {kAtFdcwd, kPath, 0}, 26)
      .sys(NR_fchdir, {4}, 27)
      .sys(NR_chdir, {kPath + 0x40}, 28)
      .finish();
  g.start(c);
  g.put_str(kPath, "/l");
  g.put_str(kPath + 0x20, "/sl/f");
  g.put_str(kPath + 0x40, "/secret");
  g.put_str(kPath + 0x60, "/open/closed/../x");
  g.put_str(kPath + 0x80, "/dl");
  g.put_str(kPath + 0xa0, "/open/x");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(18) >= 3, true);
  CHECK_EQ(g.x(19), -13);   // EACCES
  CHECK_EQ(g.x(20), -13);
  CHECK_EQ(g.x(21), -13);
  CHECK_EQ(g.x(22), -13);
  CHECK_EQ(g.x(23), -13);
  CHECK_EQ(g.x(24), 0);
  CHECK_EQ(g.x(25) >= 3, true);
  CHECK_EQ(g.x(26), -13);
  CHECK_EQ(g.x(27), -13);
  CHECK_EQ(g.x(28), -13);
  CHECK_EQ(g.host.files.count("/ro/new"), 0u);
}

// linkat with AT_SYMLINK_FOLLOW walks the link as an open does: a file in a directory the process may not search gets no second name.
TEST_CASE("test_linkat_that_follows_a_link_does_not_get_a_process_past_a_directory_it_cannot_search") {
  Proc g;
  g.host.add("/", true);
  add_dir(g, "/pub", 0777);
  add_dir(g, "/secret", 0700);
  g.host.add("/secret/f", false, "f");
  add_link(g, "/pub/l", "/secret/f");
  Guest c;
  c.sys(NR_setuid, {1000})
      .sys(NR_linkat, {kAtFdcwd, kPath, kAtFdcwd, kPath2, 0x400}, 19)
      .finish();
  g.start(c);
  g.put_str(kPath, "/pub/l");
  g.put_str(kPath2, "/pub/mine");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -13);   // EACCES
  CHECK_EQ(g.host.files.count("/pub/mine"), 0u);
}

// ENFILE comes before the host opens anything, as a kernel takes its file slot before the lookup: a name that O_CREAT would make is not made.
TEST_CASE("test_enfile_leaves_the_file_system_as_it_was") {
  Proc g;
  g.host.add("/d", true);
  Guest c;
  const uint64_t chunk = 16ull << 20;
  c.sys(NR_memfd_create, {kPath2, 1}, 18)
      .sys(NR_pwrite64, {3, kBuf, chunk, 0}, 0)
      .sys(NR_pwrite64, {3, kBuf, chunk, 1ull << 30}, 0)
      .sys(NR_pwrite64, {3, kBuf, chunk, 2ull << 30}, 0)
      .sys(NR_pwrite64, {3, kBuf, chunk - (1ull << 20), 3ull << 30}, 0);
  for (int i = 0; i < 400; i++) c.sys(NR_openat, {kAtFdcwd, kPath, kODirectory, 0}, 20);
  c.sys(NR_openat, {kAtFdcwd, kPath + 0x40, kOCreat | kOWronly, 0644}, 21).finish();
  g.start(c, kMemSize, kChunk);
  g.put_str(kPath, "/d");
  g.put_str(kPath2, "m");
  g.put_str(kPath + 0x40, "/new");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), -23);
  CHECK_EQ(g.x(21), -23);
  CHECK_EQ(g.host.files.count("/new"), 0u);
}

// A kernel checks the mode of the file, whether it can be read or written at all, and ESPIPE before the range of the buffer: a count that leaves the
// address space is EFAULT only after them.
TEST_CASE("test_a_huge_count_is_efault_only_after_the_mode_and_the_kind_of_the_file") {
  Proc g;
  g.host.add("/f", false, "x");
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 18)                   // 3: read only
      .sys(NR_openat, {kAtFdcwd, kPath, kOWronly, 0}, 18)         // 4: write only
      .sys(NR_pipe2, {kBuf, 0}, 18)                               // 5, 6
      .sys(NR_epoll_create1, {0}, 18)                             // 7
      .sys(NR_write, {3, kBuf, ~0ull}, 19)
      .sys(NR_read, {4, kBuf, ~0ull}, 20)
      .sys(NR_pread64, {5, kBuf, ~0ull, 0}, 21)
      .sys(NR_write, {7, kBuf, ~0ull}, 22)
      .sys(NR_read, {3, kBuf, ~0ull}, 23)
      .finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -9);    // EBADF
  CHECK_EQ(g.x(20), -9);
  CHECK_EQ(g.x(21), -29);   // ESPIPE
  CHECK_EQ(g.x(22), -22);   // EINVAL
  CHECK_EQ(g.x(23), -14);   // EFAULT
}

// A name that ends in "." or ".." is looked up in a directory that has to be there, and is no name to make: mkdir answers ENOENT where the directory is not
// there, ENOTDIR for a file, and EEXIST for a directory. An empty path names the working directory for AT_EMPTY_PATH (no descriptor is given for it).
TEST_CASE("test_mkdir_of_a_name_with_a_dot_after_it_and_an_empty_path_for_the_working_directory") {
  Proc g;
  g.host.add("/", true);
  g.host.add("/d", true);
  g.host.add("/f", false, "f");
  Guest c;
  c.sys(NR_mkdirat, {kAtFdcwd, kPath, 0755}, 19)                 // "/new/."
      .sys(NR_mkdirat, {kAtFdcwd, kPath + 0x20, 0755}, 20)       // "/d/."
      .sys(NR_mkdirat, {kAtFdcwd, kPath + 0x40, 0755}, 21)       // "/f/."
      .sys(NR_mkdirat, {kAtFdcwd, kPath + 0x60, 0755}, 22)       // "/d/.."
      .sys(NR_mkdirat, {kAtFdcwd, kPath + 0x80, 0755}, 23)       // "/made/": a slash after a new name makes it
      .sys(NR_chdir, {kPath + 0x20}, 24)
      .sys(NR_newfstatat, {kAtFdcwd, kBuf + 0x800, kBuf, kAtEmptyPath}, 25)
      .sys(NR_fchownat, {kAtFdcwd, kBuf + 0x800, 5, ~0ull, kAtEmptyPath}, 26)
      .finish();
  g.start(c);
  g.put_str(kPath, "/new/.");
  g.put_str(kPath + 0x20, "/d/.");
  g.put_str(kPath + 0x40, "/f/.");
  g.put_str(kPath + 0x60, "/d/..");
  g.put_str(kPath + 0x80, "/made/");
  g.put_str(kBuf + 0x800, "");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEnoent);
  CHECK_EQ(g.x(20), -kEexist);
  CHECK_EQ(g.x(21), -kEnotdir);
  CHECK_EQ(g.x(22), -kEexist);
  CHECK_EQ(g.x(23), 0);
  CHECK_EQ(g.host.files.count("/new"), 0u);
  CHECK_EQ(g.host.files.count("/made"), 1u);
  CHECK_EQ(g.x(25), 0);
  CHECK_EQ(g.get32(kBuf + 16) & 0170000, 040000u);   // st_mode: the working directory
  CHECK_EQ(g.x(26), 0);
  CHECK_EQ(g.host.files.at("/d").uid, 5u);
}

// vmsplice checks its vector as readv does, before a byte moves: a length with the sign bit set is EINVAL, a range past the address space EFAULT.
TEST_CASE("test_vmsplice_checks_the_vector_before_it_moves_a_byte") {
  Proc g;
  Guest c;
  c.sys(NR_pipe2, {kBuf + 0x800, 0})
      .sys(NR_vmsplice, {4, kIov, 1, 0}, 19)            // a length of 1 << 63
      .sys(NR_vmsplice, {4, kIov + 16, 1, 0}, 20)       // a range that ends past the address space
      .sys(NR_vmsplice, {4, kIov + 32, 1, 0}, 21)       // an element that is fine
      .sys(NR_vmsplice, {4, kIov, 1025, 0}, 22)         // more elements than a vector has
      .finish();
  g.start(c);
  const uint64_t vec[6] = {kBuf, 1ull << 63, 1ull << 47, (1ull << 47) + 1, kBuf, 4};
  g.put(kIov, vec, sizeof vec);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEinval);
  CHECK_EQ(g.x(20), -kEfault);
  CHECK_EQ(g.x(21), 4);
  CHECK_EQ(g.x(22), -kEinval);
}

// Two names of one file are one file for copy_file_range: a copy over itself that overlaps is EINVAL by the inode, whatever the path; sendfile to a file
// opened to append is EINVAL, as splice has it (the kernel does not append in its direct copy).
TEST_CASE("test_copy_file_range_knows_a_file_by_its_inode_and_sendfile_refuses_to_append") {
  Proc g;
  g.host.add("/a", false, "abcdefgh");
  g.host.files["/b"] = g.host.files["/a"];   // a hard link: the same inode under another name
  g.host.add("/in", false, "xyz");
  g.host.add("/out", false);
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 2, 0})                           // 3: /a
      .sys(NR_openat, {kAtFdcwd, kPath + 0x20, 2, 0})                  // 4: /b
      .sys(NR_copy_file_range, {3, kBuf, 4, kBuf + 8, 4, 0}, 19)       // from 0 to 2 in the same file, by two names: they overlap
      .sys(NR_copy_file_range, {3, kBuf, 4, kBuf + 16, 4, 0}, 20)      // from 0 to 4: they do not
      .sys(NR_openat, {kAtFdcwd, kPath + 0x40, 0, 0})                  // 5: /in
      .sys(NR_openat, {kAtFdcwd, kPath + 0x60, kOWronly | 02000, 0})   // 6: /out to append
      .sys(NR_openat, {kAtFdcwd, kPath + 0x60, kOWronly, 0})           // 7: /out
      .sys(NR_sendfile, {6, 5, 0, 3}, 21)
      .sys(NR_sendfile, {7, 5, 0, 3}, 22)
      .finish();
  g.start(c);
  g.put_str(kPath, "/a");
  g.put_str(kPath + 0x20, "/b");
  g.put_str(kPath + 0x40, "/in");
  g.put_str(kPath + 0x60, "/out");
  const uint64_t offsets[3] = {0, 2, 4};
  g.put(kBuf, &offsets[0], 8);
  g.put(kBuf + 8, &offsets[1], 8);
  g.put(kBuf + 16, &offsets[2], 8);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEinval);
  CHECK_EQ(g.x(20), 4);
  CHECK_EQ(g.x(21), -kEinval);
  CHECK_EQ(g.x(22), 3);
  CHECK_EQ(std::string(g.host.files.at("/out").data.c_str()), "xyz");
}

// A memory file opened to append (F_SETFL) writes at the end, whatever the position.
TEST_CASE("test_a_memory_file_set_to_append_writes_at_its_end") {
  Proc g;
  Guest c;
  c.sys(NR_memfd_create, {kPath, 0}, 19)
      .sys(NR_write, {3, kPath + 0x20, 3})
      .sys(NR_lseek, {3, 0, 0})
      .sys(NR_fcntl, {3, kFsetfl, 02000}, 20)
      .sys(NR_write, {3, kPath + 0x30, 1}, 21)
      .sys(NR_lseek, {3, 0, 0})
      .sys(NR_read, {3, kBuf, 16}, 22)
      .finish();
  g.start(c);
  g.put_str(kPath, "m");
  g.put_str(kPath + 0x20, "abc");
  g.put_str(kPath + 0x30, "d");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), 1);
  CHECK_EQ(g.x(22), 4);
  CHECK_EQ(memcmp(g.get(kBuf, 4).data(), "abcd", 4), 0);
}

// sync_file_range and readahead: the arguments and the file decide, as the kernel answers (tests/e2e/linux/files.c has the recorded cases).
TEST_CASE("test_sync_file_range_and_readahead_answer_for_the_arguments_and_the_kind_of_file") {
  Proc g;
  g.host.add("/f", false, "file");
  g.host.add("/d", true);
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 2, 0})                           // 3: a file
      .sys(NR_openat, {kAtFdcwd, kPath + 0x20, kODirectory, 0})        // 4: a directory
      .sys(NR_pipe2, {kBuf, 0})                                        // 5 and 6
      .sys(NR_openat, {kAtFdcwd, kPath, kOWronly, 0})                  // 7: a file for writing only
      .sys(NR_sync_file_range, {3, 0, 0, 0}, 19)
      .sys(NR_sync_file_range, {3, 0, 4096, 7}, 20)
      .sys(NR_sync_file_range, {3, 0, 4096, 8}, 21)
      .sys(NR_sync_file_range, {3, ~0ull, 4096, 1}, 22)
      .sys(NR_sync_file_range, {3, 0, ~0ull, 1}, 23)
      .sys(NR_sync_file_range, {3, 0x7fffffffffffffffull, 1, 1}, 24)
      .sys(NR_sync_file_range, {99, 0, 0, 0}, 25)
      .sys(NR_sync_file_range, {4, 0, 0, 0}, 26)
      .sys(NR_sync_file_range, {5, 0, 0, 0}, 27)
      .sys(NR_readahead, {3, 0, 4096}, 28)
      .sys(NR_readahead, {7, 0, 4096}, 29)
      .sys(NR_readahead, {4, 0, 4096}, 30)
      .sys(NR_readahead, {5, 0, 4096}, 15)
      .sys(NR_readahead, {99, 0, 4096}, 16)
      .finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.put_str(kPath + 0x20, "/d");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), -kEinval);
  CHECK_EQ(g.x(22), -kEinval);
  CHECK_EQ(g.x(23), -kEinval);
  CHECK_EQ(g.x(24), -kEinval);
  CHECK_EQ(g.x(25), -9);    // EBADF
  CHECK_EQ(g.x(26), 0);
  CHECK_EQ(g.x(27), -29);   // ESPIPE
  CHECK_EQ(g.x(28), 0);
  CHECK_EQ(g.x(29), -9);
  CHECK_EQ(g.x(30), -kEinval);
  CHECK_EQ(g.x(15), -kEinval);
  CHECK_EQ(g.x(16), -9);
}

// A change of owner clears the set-user-id bit of a file that is no directory, and the set-group-id bit when the group may execute it, whoever asks and
// whatever the ids (also -1 and -1); a directory keeps its bits. A bit that means mandatory locking (no group execute) stays.
TEST_CASE("test_chown_clears_the_set_user_id_and_set_group_id_bits_of_a_file") {
  Proc g;
  g.host.add("/", true);
  g.host.add("/a", false, "a");
  g.host.files["/a"].perm = 06755;
  g.host.add("/b", false, "b");
  g.host.files["/b"].perm = 06644;
  g.host.add("/d", true);
  g.host.files["/d"].perm = 06755;
  g.host.add("/c", false, "c");
  g.host.files["/c"].perm = 04755;
  Guest c;
  c.sys(NR_fchownat, {kAtFdcwd, kPath, 5, ~0ull, 0}, 19)
      .sys(NR_fchownat, {kAtFdcwd, kPath + 0x20, 5, ~0ull, 0}, 20)
      .sys(NR_fchownat, {kAtFdcwd, kPath + 0x40, 5, ~0ull, 0}, 21)
      .sys(NR_fchownat, {kAtFdcwd, kPath + 0x60, ~0ull, ~0ull, 0}, 22)
      .finish();
  g.start(c);
  g.put_str(kPath, "/a");
  g.put_str(kPath + 0x20, "/b");
  g.put_str(kPath + 0x40, "/d");
  g.put_str(kPath + 0x60, "/c");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.host.files.at("/a").perm, 0755);    // both bits go: the group may execute it
  CHECK_EQ(g.host.files.at("/b").perm, 02644);   // the set-group-id bit without group execute stays, the set-user-id bit goes
  CHECK_EQ(g.host.files.at("/d").perm, 06755);   // a directory
  CHECK_EQ(g.host.files.at("/c").perm, 0755);    // no owner is named: the bit goes all the same
}

// An open file holds host memory (its path, and for a directory the records of the host that getdents64 has not returned yet), so it counts against the
// budget of the run, as the bytes of a memory file do: a run whose budget is used up has no more files, ENFILE, and the file gives its share back when it closes.
TEST_CASE("test_open_files_are_charged_to_the_budget_of_host_memory_and_give_it_back_at_the_close") {
  Proc g;
  g.host.add("/d", true);
  Guest c;
  const uint64_t chunk = 16ull << 20;
  c.sys(NR_memfd_create, {kPath2, 1}, 18)                       // descriptor 3
      .sys(NR_pwrite64, {3, kBuf, chunk, 0}, 0)
      .sys(NR_pwrite64, {3, kBuf, chunk, 1ull << 30}, 0)
      .sys(NR_pwrite64, {3, kBuf, chunk, 2ull << 30}, 0)
      .sys(NR_pwrite64, {3, kBuf, chunk - (1ull << 20), 3ull << 30}, 0)   // 1 MiB of the budget is left
      .sys(NR_openat, {kAtFdcwd, kPath, kODirectory, 0}, 19);   // the first directory opens
  for (int i = 0; i < 400; i++) c.sys(NR_openat, {kAtFdcwd, kPath, kODirectory, 0}, 20);   // 1 MiB is no more than 400 directories
  c.sys(NR_close_range, {4, ~0ull, 0}, 21)                       // the share of each goes back
      .sys(NR_openat, {kAtFdcwd, kPath, kODirectory, 0}, 22)
      .finish();
  g.start(c, kMemSize, kChunk);
  g.put_str(kPath, "/d");
  g.put_str(kPath2, "m");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 4);
  CHECK_EQ(g.x(20), -23);   // ENFILE
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.x(22), 4);
}

// A buffer of getdents64 that runs out of guest memory takes the records that lie in memory, as a kernel's, which checks only that the buffer is
// user addresses; one whose first record does not is EFAULT. The records left over come with the next call.
TEST_CASE("test_getdents64_into_a_buffer_that_runs_out_of_memory_takes_the_records_that_fit") {
  Proc g;
  g.host.add("/", true);
  g.host.add("/d", true);
  g.host.add("/d/a", false);
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, kODirectory, 0}, 12)
      .sys(NR_getdents64, {3, kTop - 16, 4096}, 19)      // no record fits
      .sys(NR_getdents64, {3, kTop - 56, 4096}, 20)      // "." and "..", and not "a"
      .sys(NR_getdents64, {3, kBuf, 4096}, 21)           // "a"
      .finish();
  g.start(c);
  g.put_str(kPath, "/d");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEfault);
  CHECK_EQ(g.x(20), 48);
  CHECK_EQ(g.get(kTop - 56 + 24 + 19, 2)[1], '.');
  CHECK_EQ(g.x(21), 24);
  CHECK_EQ(g.get(kBuf + 19, 1)[0], 'a');
}

// host.h: a host returns a negated errno, no value below -4095. A read that answers one is EIO for the guest, not a count.
TEST_CASE("test_a_read_that_the_host_answers_with_no_errno_is_eio") {
  Proc g;
  g.host.add("/f", false, "abcd");
  g.host.read_broken = true;
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 12).sys(NR_read, {3, kBuf, 4}, 19).finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -5);
}

// host.h: no value below -4095 is an errno. An lseek that the host answers with one is EIO for the guest, as for every call that returns the host's answer.
TEST_CASE("test_an_lseek_that_the_host_answers_with_no_errno_is_eio") {
  Proc g;
  g.host.add("/f", false, "abcd");
  g.host.seek_broken = true;
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 12).sys(NR_lseek, {3, 1, 0}, 19).finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -5);
}

// The layer sends no SIGIO: a descriptor that a kernel would signal for cannot be asked to.
TEST_CASE("test_o_async_on_a_pipe_a_socket_or_a_stream_stops_by_name") {
  constexpr uint64_t kOAsync = 020000, kFioasync = 0x5452;
  const char *set = "unimplemented fcntl F_SETFL that turns on O_ASYNC, which sends no SIGIO";
  const char *request = "unimplemented ioctl FIOASYNC that turns on O_ASYNC, which sends no SIGIO";
  const struct { uint64_t nr, a0, a1, a2; const char *message; } cases[] = {
      {NR_fcntl, 3, 4, kOAsync, set},           // a pipe
      {NR_fcntl, 5, 4, kOAsync, set},           // a socket
      {NR_fcntl, 1, 4, kOAsync | 1, set},       // a standard stream
      {NR_ioctl, 5, kFioasync, kBuf, request},
  };
  for (const auto &k : cases) {
    Proc g;
    Guest c;
    c.sys(NR_pipe2, {kBuf + 0x100, 0}).sys(NR_socketpair, {1, 1, 0, kBuf + 0x200}).sys(k.nr, {k.a0, k.a1, k.a2}).finish();
    g.start(c);
    const uint32_t on = 1;
    g.put(kBuf, &on, 4);
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_STOP);
    CHECK_EQ(std::string(armu_linux_message(g.p)), k.message);
  }
}

TEST_CASE("test_o_append_of_a_file_the_layer_cannot_open_again_stops_by_name") {
  const struct { uint64_t nr, a0, a1, a2, a3, a4; const char *message; } cases[] = {
      {NR_unlinkat, kAtFdcwd, kPath, 0, 0, 0, "unimplemented fcntl F_SETFL that changes O_APPEND of a file without a name that leads to it"},
      {NR_mmap, 0, 0x1000, 3, 1, 3, "unimplemented fcntl F_SETFL that changes O_APPEND of a file mapped through the descriptor"},
  };
  for (const auto &k : cases) {
    Proc g;
    g.host.add("/f", false, "abc");
    Guest c;
    c.sys(NR_openat, {kAtFdcwd, kPath, 2, 0}).sys(k.nr, {k.a0, k.a1, k.a2, k.a3, k.a4, 0}).sys(NR_fcntl, {3, 4, 02000}).finish();
    g.start(c);
    g.put_str(kPath, "/f");
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_STOP);
    CHECK_EQ(std::string(armu_linux_message(g.p)), k.message);
  }
}

// fchownat with an empty path on a descriptor of a link itself changes the owner of the link.
TEST_CASE("test_fchownat_of_a_descriptor_of_a_link_changes_the_link") {
  Proc g;
  g.host.add("/l", false, "/f");
  g.host.files.at("/l").link = true;
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 010000000 | 0100000, 0})   // O_PATH | O_NOFOLLOW
      .sys(NR_fchownat, {3, kPath + 0x40, 5, 6, 0x1000}, 19)    // AT_EMPTY_PATH
      .finish();
  g.start(c);
  g.put_str(kPath, "/l");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.host.files.at("/l").uid, 5u);
  CHECK_EQ(g.host.files.at("/l").gid, 6u);
}
