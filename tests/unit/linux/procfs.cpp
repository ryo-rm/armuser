// The tree of /proc, /sys and /dev that the layer answers itself (crates/linux/src/procfs): the mechanics of its directories and links, and the form of each
// generated file with the state of a run fixed. tests/e2e/linux/proctree.c records what a kernel says of the same calls.
#include "../linux_fixture.h"
#include "core_start.h"
#include "page_source.h"
#include "threads.h"
#include <sstream>

namespace {

constexpr uint64_t kOut = 0x900000, kODir = 040000, kONofollow = 0100000, kAtNofollow = 0x100;
constexpr int64_t kEisdir = 21, kEloop = 40;
constexpr uint64_t kChunkOfText = 0x4000;

// Opens the path at kPath and reads it whole into kOut: x19 is the descriptor, x20 the count. It leaves the descriptor open.
Guest &slurp(Guest &c) {
  return c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 19).sys(NR_read, {3, kOut, kChunkOfText}, 20);
}

std::string bytes(const Proc &g, uint64_t addr, int64_t n) {
  REQUIRE_GE(n, 0);
  const std::vector<uint8_t> v = g.get(addr, size_t(n));
  return std::string(v.begin(), v.end());
}

// The text of the file at path, read by a run that does nothing else.
std::string content(const char *path, const std::function<void(Proc &)> &setup = [](Proc &) {}) {
  Proc g;
  setup(g);
  Guest c;
  slurp(c).finish();
  g.start(c, kMemSize, 0x600000);
  g.put_str(kPath, path);
  g.run();
  CHECK_EQ(g.x(19), 3);
  return bytes(g, kOut, g.x(20));
}

// The names of the records of linux_dirent64 in the n bytes at addr.
std::vector<std::string> names(const Proc &g, uint64_t addr, int64_t n) {
  std::vector<std::string> out;
  for (int64_t at = 0; at < n;) {
    const std::vector<uint8_t> head = g.get(addr + at, 19);
    const uint16_t len = uint16_t(head[16] | head[17] << 8);
    REQUIRE_GT(len, 0);
    out.push_back(text(g, addr + at + 19, len - 19));
    at += len;
  }
  return out;
}

bool has(const std::vector<std::string> &all, const char *name) { return std::count(all.begin(), all.end(), name) == 1; }

// The names a listing of path gives.
std::vector<std::string> list(const char *path, const std::function<void(Proc &)> &setup = [](Proc &) {}) {
  Proc g;
  setup(g);
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, kODir, 0}, 19).sys(NR_getdents64, {3, kOut, 4096}, 20).sys(NR_getdents64, {3, kOut + 4096, 4096}, 21).finish();
  g.start(c, kMemSize, 0x600000);
  g.put_str(kPath, path);
  g.run();
  CHECK_EQ(g.x(19), 3);
  std::vector<std::string> all = names(g, kOut, g.x(20));
  for (const std::string &n : names(g, kOut + 4096, g.x(21))) all.push_back(n);
  return all;
}

// The target of the link at path, or the errno of readlinkat.
std::string target(const char *path, const std::function<void(Proc &)> &setup = [](Proc &) {}) {
  Proc g;
  setup(g);
  Guest c;
  c.sys(NR_readlinkat, {kAtFdcwd, kPath, kOut, 256}, 19).finish();
  g.start(c, kMemSize, 0x600000);
  g.put_str(kPath, path);
  g.run();
  return g.x(19) < 0 ? std::to_string(g.x(19)) : bytes(g, kOut, g.x(19));
}

bool contains(const std::string &s, const std::string &part) { return s.find(part) != std::string::npos; }

// Field n of a line of /proc/PID/stat, counted from 1 as proc(5) does, for a name without spaces.
std::string field(const std::string &line, int n) {
  std::istringstream in(line);
  std::string word;
  for (int i = 0; i < n; i++) in >> word;
  return word;
}

constexpr uint64_t kOPath = 010000000, kLockNow = 2 | 4;

// The parent lets the child run to its end, and does not wait for it.
Guest &await_zombie(Guest &c) { return c.sys(NR_sched_yield, {}); }

// The core of a run, on a host whose monotonic clock says now, that reads /proc/uptime after it goes on.
core_start::Bytes uptime_core(int64_t now) {
  Proc g;
  g.host.now_ns = now;
  Guest c;
  c.spin();
  slurp(c).finish();
  g.start(c, kMemSize, 0x600000);
  g.put_str(kPath, "/proc/uptime");
  to_pause(g, c);
  return core_start::core_of(g);
}

std::string uptime_after_a_start(int64_t written_at, int64_t started_at) {
  const core_start::Bytes core = uptime_core(written_at);
  core_start::Started s;
  s.g.host.now_ns = started_at;
  REQUIRE_EQ(s.start(core), ARMU_OK);
  resume(s.g);
  s.g.run();
  return bytes(s.g, kOut, s.g.x(20));
}

}  // namespace

TEST_CASE("test_proc_lists_the_processes_of_the_run_without_a_host_directory") {
  const std::vector<std::string> all = list("/proc");
  CHECK(has(all, "."));
  CHECK(has(all, ".."));
  CHECK(has(all, "100"));
  CHECK(has(all, "self"));
  CHECK(has(all, "thread-self"));
  CHECK(has(all, "meminfo"));
  CHECK(has(all, "mounts"));
  CHECK_FALSE(has(all, "1"));
}

TEST_CASE("test_proc_net_links_to_the_callers_network_directory") {
  const auto setup = [](Proc &g) {
    g.host.add("/", true);
    g.host.add("/proc", true);
    g.host.files["/proc/net"] = Node{false, "outside", g.host.inos++, true};
    g.host.add("/proc/1000", true);
    g.host.add("/proc/1000/net", true);
    g.host.add("/proc/1000/net/unix", false, "outside");
  };
  CHECK_EQ(target("/proc/net", setup), "self/net");
  CHECK(has(list("/proc", setup), "net"));
  CHECK(has(list("/proc/self"), "net"));
  const std::vector<std::string> entries{".", "..", "unix"};
  for (const char *dir : {"/proc/net", "/proc/self/net", "/proc/100/net", "/proc/thread-self/net", "/proc/100/task/100/net"}) {
    CHECK_EQ(list(dir, setup), entries);
    CHECK_EQ(content((std::string(dir) + "/unix").c_str(), setup), content("/proc/100/net/unix"));
  }
  CHECK_EQ(content("/proc/1000/net/unix", setup), "outside");
}

TEST_CASE("test_proc_net_looks_up_unlisted_names_on_the_host") {
  const auto setup = [](Proc &g) {
    g.host.add("/", true);
    g.host.add("/proc", true);
    g.host.add("/proc/100", true);
    g.host.add("/proc/100/net", true);
    g.host.add("/proc/100/net/dev", false, "interfaces");
    g.host.add("/proc/100/net/unix", false, "outside");
  };
  CHECK_EQ(content("/proc/net/dev", setup), "interfaces");
  CHECK_EQ(content("/proc/100/net/dev", setup), "interfaces");
  CHECK_EQ(content("/proc/net/unix", setup), content("/proc/100/net/unix"));
  const std::vector<std::string> entries{".", "..", "unix"};
  CHECK_EQ(list("/proc/net", setup), entries);

  Proc g;
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 19).finish();
  g.start(c);
  g.put_str(kPath, "/proc/net/dev");
  g.run();
  CHECK_EQ(g.x(19), -kEnoent);
}

TEST_CASE("test_proc_net_link_size_and_shared_unix_inode_and_write_access") {
  Proc g;
  Guest c;
  c.sys(NR_newfstatat, {kAtFdcwd, kPath, kBuf, kAtNofollow}, 19)
      .sys(NR_newfstatat, {kAtFdcwd, kPath2, kBuf + 128, 0}, 20)
      .sys(NR_newfstatat, {kAtFdcwd, kIov, kBuf + 256, 0}, 21)
      .sys(NR_openat, {kAtFdcwd, kPath2, kOWronly, 0}, 22)
      .sys(NR_openat, {kAtFdcwd, kIov, kODir, 0}, 23)
      .finish();
  g.start(c);
  g.put_str(kPath, "/proc/net");
  g.put_str(kPath2, "/proc/net/unix");
  g.put_str(kIov, "/proc/thread-self/net/unix");
  g.run();
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.get64(kBuf + 48), 8);
  CHECK_EQ(g.get64(kBuf + 136), g.get64(kBuf + 264));
  CHECK_EQ(g.x(22), -ARMU_ERRNO_EACCES);
  CHECK_EQ(g.x(23), -kEnotdir);
}

TEST_CASE("test_proc_net_unix_lists_socket_files_once_across_dup_and_close") {
  Proc g;
  Guest c;
  c.sys(NR_socketpair, {1, 1, 0, kBuf})
      .sys(NR_dup, {3})
      .sys(NR_socket, {2, 1, 0})
      .sys(NR_fstat, {3, kBuf + 128})
      .sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 19)
      .sys(NR_read, {7, kOut, 1024}, 20)
      .sys(NR_close, {3})
      .sys(NR_close, {4})
      .sys(NR_lseek, {7, 0, 0})
      .sys(NR_read, {7, kOut + 1024, 1024}, 21)
      .finish();
  g.start(c, kMemSize, 0x600000);
  g.put_str(kPath, "/proc/net/unix");
  g.run();
  REQUIRE_EQ(g.x(19), 7);
  const std::string before = bytes(g, kOut, g.x(20)), after = bytes(g, kOut + 1024, g.x(21));
  CHECK_EQ(std::count(before.begin(), before.end(), '\n'), 3);
  CHECK_EQ(std::count(after.begin(), after.end(), '\n'), 2);
  std::ostringstream suffix;
  suffix << " 0001 03 ";
  suffix.width(5);
  suffix << g.get64(kBuf + 136) << "\n";
  CHECK(contains(after, suffix.str()));
}

TEST_CASE("test_proc_net_unix_asks_the_host_once_per_snapshot") {
  static int calls;
  for (bool old : {true, false}) {
    calls = 0;
    Proc g;
    if (old) g.table.size = offsetof(armu_host, sock_diag);
    g.table.sock_diag = [](void *, uint8_t family, armu_host_sock_rows *rows, armu_host_sock_emit emit) -> int32_t {
      if (family != 1) return 0;
      armu_host_sock_diag s{};
      s.size = sizeof s;
      s.family = family;
      s.type = 1;
      s.state = 10;
      s.inode = 123456;
      s.name_len = 6;
      memcpy(s.name, ++calls == 1 ? "\0one\0x" : "\0two\0x", 6);
      int32_t r = emit(rows, &s);
      if (r) return r;
      s.type = 2;
      s.state = 1;
      s.inode = 123457;
      s.name_len = 4;
      memcpy(s.name, "/ab", 4);
      r = emit(rows, &s);
      if (r) return r;
      s.type = 5;
      s.inode = 0;
      s.name_len = 3;
      r = emit(rows, &s);
      if (r) return r;
      s.state = 7;
      s.inode = 123458;
      s.name_len = 0;
      return emit(rows, &s);
    };
    Guest c;
    c.sys(NR_socket, {1, 2, 0})
        .sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 19)
        .sys(NR_read, {4, kOut, 0})
        .sys(NR_read, {4, kOut, 1}, 20)
        .sys(NR_read, {4, kOut + 1, 1023}, 21)
        .sys(NR_read, {4, kOut + 1024, 1}, 22)
        .sys(NR_lseek, {4, 0, 0})
        .sys(NR_read, {4, kOut + 1024, 1024}, 23)
        .finish();
    g.start(c, kMemSize, 0x600000);
    g.put_str(kPath, "/proc/net/unix");
    g.run();
    REQUIRE_EQ(g.x(19), 4);
    CHECK_EQ(g.x(20), 1);
    CHECK_EQ(g.x(22), 0);
    CHECK_EQ(calls, old ? 0 : 2);
    const std::string first = bytes(g, kOut, 1 + g.x(21));
    CHECK_EQ(std::count(first.begin(), first.end(), '\n'), old ? 2 : 6);
    CHECK_EQ(contains(first, " 00010000 0001 01 123456 @one@x\n"), !old);
    CHECK_EQ(contains(first, " 00000000 0002 03 123457 /ab\n"), !old);
    CHECK_EQ(contains(first, " 00000003 00000000 00000000 0005 02     0 /ab\n"), !old);
    CHECK_EQ(contains(first, " 00000002 00000000 00000000 0005 01 123458\n"), !old);
    CHECK_EQ(contains(bytes(g, kOut + 1024, g.x(23)), " 123456 @two@x\n"), !old);
  }
}

TEST_CASE("test_proc_net_unix_rejects_bad_host_rows_before_copying") {
  static int bad;
  for (bad = 0; bad < 15; ++bad) {
    Proc g;
    g.table.sock_diag = [](void *, uint8_t family, armu_host_sock_rows *rows, armu_host_sock_emit emit) -> int32_t {
      if (family != 1) return 0;
      armu_host_sock_diag s{};
      s.size = sizeof s;
      s.family = family;
      s.type = 1;
      s.state = 1;
      s.name_len = sizeof s.name;
      memset(s.name, 'x', sizeof s.name);
      if (emit(rows, &s)) return -ARMU_ERRNO_EINVAL;
      switch (bad) {
        case 0: s.size = 0; break;
        case 1: s.name_len++; break;
        case 2: s.family = 2; break;
        case 3: emit(rows, nullptr); return 0;
        case 4: s.name[sizeof s.name - 2] = s.name[sizeof s.name - 1] = 0; break;
        case 5: s.name[2] = 0; break;
        case 6: return -ARMU_ERRNO_EACCES;
        case 7: return 1;
        case 8: return 0;
        case 9: s.type = 0; break;
        case 10: s.type = 3; break;
        case 11: s.type = 7; break;
        case 12: s.state = 0; break;
        case 13: s.state = 200; break;
        case 14: s.state = 3; break;
      }
      emit(rows, &s);
      return 0;
    };
    Guest c;
    slurp(c).finish();
    g.start(c, kMemSize, 0x600000);
    g.put_str(kPath, "/proc/net/unix");
    g.run();
    CHECK_EQ(g.x(19), 3);
    if (bad == 8) {
      CHECK(contains(bytes(g, kOut, g.x(20)), std::string(108, 'x')));
    } else {
      CHECK_EQ(g.x(20), bad == 6 ? -ARMU_ERRNO_EACCES : -ARMU_ERRNO_EIO);
      CHECK_EQ(g.get64(kOut), 0);
    }
  }
}

TEST_CASE("test_proc_appends_host_names_once_and_reads_their_files") {
  const auto setup = [](Proc &g) {
    g.host.add("/", true);
    g.host.add("/proc", true);
    for (const char *name : {"100", "1000", "1001", "self", "thread-self", "stat", "hostfile"})
      g.host.add(std::string("/proc/") + name, name[0] == '1');
    g.host.add("/proc/1000/cmdline", false, std::string("tool\0arg\0", 9));
    g.host.files["/proc/1000/exe"] = Node{false, "/bin/tool", g.host.inos++, true};
    g.host.add("/proc/100/hidden", false);
  };
  auto expected = list("/proc");
  const size_t first = expected.size();
  expected.insert(expected.end(), {"1000", "1001", "hostfile"});
  CHECK_EQ(list("/proc", setup), expected);
  CHECK_EQ(target("/proc/self", setup), "100");
  CHECK_EQ(target("/proc/thread-self", setup), "100/task/100");
  CHECK_EQ(content("/proc/1000/cmdline", setup), std::string("tool\0arg\0", 9));
  CHECK_EQ(target("/proc/1000/exe", setup), "/bin/tool");
  CHECK(has(list("/proc/1000", setup), "cmdline"));

  Proc g;
  setup(g);
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, kODir, 0})
      .sys(NR_lseek, {3, first, 0})
      .sys(NR_getdents64, {3, kOut, 24}, 19)
      .sys(NR_getdents64, {3, kOut + 64, 24}, 20)
      .sys(NR_newfstatat, {kAtFdcwd, kPath2, kBuf, 0}, 21)
      .sys(NR_newfstatat, {kAtFdcwd, kIov, kBuf + 256, 0}, 22)
      .finish();
  g.start(c, kMemSize, 0x600000);
  g.put_str(kPath, "/proc");
  g.put_str(kPath2, "/proc/1000");
  g.put_str(kIov, "/proc/100/hidden");
  g.run();
  CHECK_EQ(names(g, kOut, g.x(19)), std::vector<std::string>{"1000"});
  CHECK_EQ(names(g, kOut + 64, g.x(20)), std::vector<std::string>{"1001"});
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.get64(kOut), g.get64(kBuf + 8));
  CHECK_EQ(g.x(22), -kEnoent);
  CHECK_EQ(g.host.next_fd, 4);
  CHECK(g.host.opens.empty());
}

TEST_CASE("test_a_fork_takes_precedence_over_a_host_pid") {
  Proc g;
  g.host.add("/", true);
  g.host.add("/proc", true);
  g.host.add("/proc/101", true);
  g.host.add("/proc/101/comm", false, "outside");
  g.table.kill = [](void *, const armu_host_kill_call *call) -> int32_t {
    CHECK_EQ(call->pid, 101);
    return -ARMU_ERRNO_EPERM;
  };
  Guest c;
  slurp(c).sys(NR_kill, {101, 0}, 21).fork(22).finish().parent();
  await_zombie(c)
      .sys(NR_kill, {101, 0}, 23)
      .sys(NR_tkill, {101, 0}, 26)
      .sys(NR_tgkill, {101, 101, 0}, 27)
      .sys(NR_openat, {kAtFdcwd, kPath, 0, 0})
      .sys(NR_read, {4, kOut + 64, 64}, 24)
      .sys(NR_openat, {kAtFdcwd, kPath2, kODir, 0})
      .sys(NR_getdents64, {5, kOut + 128, 4096}, 25)
      .finish();
  g.start(c, kSmallMem, 0x600000);
  g.put_str(kPath, "/proc/101/comm");
  g.put_str(kPath2, "/proc");
  g.run();
  CHECK_EQ(bytes(g, kOut, g.x(20)), "outside");
  CHECK_EQ(g.x(21), -kEperm);
  CHECK_EQ(g.x(22), 101);
  CHECK_EQ(g.x(23), 0);
  CHECK_EQ(g.x(26), -ARMU_ERRNO_ESRCH);
  CHECK_EQ(g.x(27), -ARMU_ERRNO_ESRCH);
  CHECK_EQ(bytes(g, kOut + 64, g.x(24)), "guest\n");
  CHECK(has(names(g, kOut + 128, g.x(25)), "101"));
}

TEST_CASE("test_a_directory_of_proc_gives_one_record_to_a_small_buffer_and_goes_on_where_it_was") {
  Proc g;
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, kODir, 0}, 19)
      .sys(NR_getdents64, {3, kOut, 24}, 20)
      .sys(NR_getdents64, {3, kOut + 64, 24}, 21)
      .sys(NR_getdents64, {3, kOut + 128, 32}, 22)
      .sys(NR_getdents64, {3, kOut + 192, 8}, 23)
      .sys(NR_lseek, {3, 0, 0}, 24)
      .sys(NR_getdents64, {3, kOut + 256, 24}, 25)
      .finish();
  g.start(c, kMemSize, 0x600000);
  g.put_str(kPath, "/proc/self/task");
  g.run();
  CHECK_EQ(names(g, kOut, g.x(20)) == std::vector<std::string>{"."}, true);
  CHECK_EQ(names(g, kOut + 64, g.x(21)) == std::vector<std::string>{".."}, true);
  CHECK_EQ(names(g, kOut + 128, g.x(22)) == std::vector<std::string>{"100"}, true);
  CHECK_EQ(g.x(23), 0);
  CHECK_EQ(names(g, kOut + 256, g.x(25)) == std::vector<std::string>{"."}, true);
}

TEST_CASE("test_the_links_of_proc_name_the_process_the_thread_and_its_directories") {
  CHECK_EQ(target("/proc/self"), "100");
  CHECK_EQ(target("/proc/thread-self"), "100/task/100");
  CHECK_EQ(target("/proc/mounts"), "self/mounts");
  CHECK_EQ(target("/proc/self/cwd"), "/");
  CHECK_EQ(target("/proc/self/root"), "/");
  CHECK_EQ(target("/proc/100/fd/1"), "pipe:[2]");
  CHECK_EQ(target("/proc/self/fd/9"), "-2");
  CHECK_EQ(target("/proc/self/status"), "-22");
  CHECK_EQ(target("/proc/1/cwd"), "-2");
}

TEST_CASE("test_proc_self_exe_is_the_file_the_name_of_the_first_program_names") {
  Proc g;
  Guest c;
  c.sys(NR_readlinkat, {kAtFdcwd, kPath, kOut, 256}, 19).finish();
  const std::vector<uint8_t> file = elf_of(c.code, 0x600000);
  g.host.add("/", true);
  g.host.add("/guest", false, std::string(file.begin(), file.end()));
  const armu_linux_config cfg = config_for(&g.table);
  REQUIRE_EQ(armu_linux_new(&cfg, &g.p), ARMU_OK);
  const char *argv[] = {"/guest", nullptr};
  REQUIRE_EQ(armu_linux_exec(g.p, file.data(), file.size(), argv, argv + 1), ARMU_OK);
  g.put_str(kPath, "/proc/self/exe");
  g.run();
  CHECK_EQ(bytes(g, kOut, g.x(19)), "/guest");
}

TEST_CASE("test_proc_self_exe_is_not_there_when_the_first_program_has_no_file") {
  CHECK_EQ(target("/proc/self/exe"), "-2");
}

TEST_CASE("test_the_descriptors_are_listed_and_each_link_says_what_is_open") {
  Proc g;
  g.host.add("/", true);
  g.host.add("/data", false, "hello");
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath2, 0, 0}, 19)                        // 3: /data
      .sys(NR_pipe2, {kBuf + 0x200, 0})                                 // 4 and 5
      .sys(NR_epoll_create1, {0})                                       // 6
      .sys(NR_openat, {kAtFdcwd, kPath, kODir, 0}, 20)                  // 7: /proc/self/fd
      .sys(NR_getdents64, {7, kOut, 4096}, 21)
      .sys(NR_readlinkat, {7, kBuf + 0x100, kOut + 0x1000, 64}, 22)     // "3"
      .sys(NR_readlinkat, {7, kBuf + 0x108, kOut + 0x1100, 64}, 23)     // "4"
      .sys(NR_readlinkat, {7, kBuf + 0x110, kOut + 0x1200, 64}, 24)     // "6"
      .sys(NR_readlinkat, {7, kBuf + 0x118, kOut + 0x1300, 64}, 25)     // "7"
      .finish();
  g.start(c, kMemSize, 0x600000);
  g.put_str(kPath, "/proc/self/fd");
  g.put_str(kPath2, "/data");
  g.put_str(kBuf + 0x100, "3");
  g.put_str(kBuf + 0x108, "4");
  g.put_str(kBuf + 0x110, "6");
  g.put_str(kBuf + 0x118, "7");
  g.run();
  const std::vector<std::string> all = names(g, kOut, g.x(21));
  CHECK_EQ(all == std::vector<std::string>{".", "..", "0", "1", "2", "3", "4", "5", "6", "7"}, true);
  CHECK_EQ(bytes(g, kOut + 0x1000, g.x(22)), "/data");
  CHECK_EQ(bytes(g, kOut + 0x1100, g.x(23)).rfind("pipe:[", 0), size_t(0));
  CHECK_EQ(bytes(g, kOut + 0x1200, g.x(24)), "anon_inode:[eventpoll]");
  CHECK_EQ(bytes(g, kOut + 0x1300, g.x(25)), "/proc/100/fd");
}

TEST_CASE("test_an_open_through_the_link_of_a_descriptor_reaches_the_file_or_a_new_end_of_the_pipe") {
  Proc g;
  g.host.add("/", true);
  g.host.add("/data", false, "hello");
  g.host.add("/dev", true);
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 19)                  // 3: /data
      .sys(NR_openat, {kAtFdcwd, kPath2, 0, 0}, 20)              // 4: /dev/fd/3
      .sys(NR_read, {4, kOut, 16}, 21)
      .sys(NR_pipe2, {kBuf + 0x200, 0})                          // 5 and 6
      .sys(NR_openat, {kAtFdcwd, kBuf + 0x100, 1, 0}, 22)        // 7: the write end again
      .sys(NR_write, {7, kPath, 5}, 23)
      .sys(NR_read, {5, kOut + 0x100, 16}, 24)
      .sys(NR_openat, {kAtFdcwd, kBuf + 0x140, 01101, 0}, 25)    // /dev/stderr, O_WRONLY | O_CREAT | O_TRUNC
      .sys(NR_write, {8, kPath, 5}, 26)
      .finish();
  g.start(c, kMemSize, 0x600000);
  g.put_str(kPath, "/data");
  g.put_str(kPath2, "/dev/fd/3");
  g.put_str(kBuf + 0x100, "/proc/self/fd/6");
  g.put_str(kBuf + 0x140, "/dev/stderr");
  g.run();
  CHECK_EQ(g.x(20), 4);
  CHECK_EQ(bytes(g, kOut, g.x(21)), "hello");
  CHECK_EQ(g.x(22), 7);
  CHECK_EQ(bytes(g, kOut + 0x100, g.x(24)), "/data");
  CHECK_EQ(g.x(25), 8);
  CHECK_EQ(g.host.err, "/data");
}

TEST_CASE("test_stat_of_the_tree_gives_the_type_the_mode_and_the_links_of_a_file") {
  Proc g;
  Guest c;
  c.sys(NR_newfstatat, {kAtFdcwd, kPath, kOut, 0}, 19)
      .sys(NR_newfstatat, {kAtFdcwd, kPath2, kOut + 0x80, kAtNofollow}, 20)
      .sys(NR_newfstatat, {kAtFdcwd, kPath2, kOut + 0x100, 0}, 21)
      .sys(NR_openat, {kAtFdcwd, kPath, 1, 0}, 22)
      .sys(NR_openat, {kAtFdcwd, kPath2, kONofollow, 0}, 23)
      .sys(NR_openat, {kAtFdcwd, kBuf + 0x100, kODir, 0}, 24)
      .sys(NR_read, {3, kOut + 0x200, 8}, 25)
      .finish();
  g.start(c, kMemSize, 0x600000);
  g.put_str(kPath, "/proc");
  g.put_str(kPath2, "/proc/self");
  g.put_str(kBuf + 0x100, "/proc/self/fd");
  g.run();
  CHECK_EQ(g.get32(kOut + 16), 040555u);
  CHECK_EQ(g.get32(kOut + 20), 5u);                // ".", "..", fs, sys and the one process
  CHECK_EQ(g.get32(kOut + 0x80 + 16), 0120777u);
  CHECK_EQ(g.get32(kOut + 0x100 + 16), 040555u);
  CHECK_EQ(g.x(22), -kEisdir);
  CHECK_EQ(g.x(23), -kEloop);
  CHECK_EQ(g.x(24), 3);
  CHECK_EQ(g.x(25), -kEisdir);
}

TEST_CASE("test_a_generated_file_is_read_in_parts_and_from_an_offset") {
  Proc g;
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 19)
      .sys(NR_read, {3, kOut, 5}, 20)
      .sys(NR_read, {3, kOut + 5, 100}, 21)
      .sys(NR_lseek, {3, 2, 0}, 22)
      .sys(NR_read, {3, kOut + 0x100, 4}, 23)
      .sys(NR_pread64, {3, kOut + 0x200, 3, 1}, 24)
      .sys(NR_lseek, {3, 0, 2}, 25)
      .finish();
  g.start(c, kMemSize, 0x600000);
  g.put_str(kPath, "/proc/self/cmdline");
  g.run();
  CHECK_EQ(g.x(20), 5);
  CHECK_EQ(g.x(21), 1);
  CHECK_EQ(bytes(g, kOut, 6), std::string("guest\0", 6));
  CHECK_EQ(bytes(g, kOut + 0x100, g.x(23)), std::string("est\0", 4));
  CHECK_EQ(bytes(g, kOut + 0x200, g.x(24)), "ues");
  CHECK_EQ(g.x(25), -22);
}

TEST_CASE("test_the_files_of_a_process_say_what_it_is") {
  CHECK_EQ(content("/proc/self/comm"), "guest\n");
  CHECK_EQ(content("/proc/self/cmdline"), std::string("guest\0", 6));
  CHECK_EQ(content("/proc/self/cgroup"), "0::/\n");
  CHECK_EQ(content("/proc/self/stat").rfind("100 (guest) R 1 100 100 0 -1 ", 0), size_t(0));
  CHECK(contains(content("/proc/self/status"), "\nCpus_allowed_list:\t0\n"));
  CHECK(contains(content("/proc/self/maps"), "[stack]\n"));
  CHECK(contains(content("/proc/self/limits"), "Max open files            1024                 1024                 files     \n"));
  CHECK(contains(content("/proc/self/mounts"), "proc /proc proc "));
  CHECK_EQ(content("/proc/self/task/100/comm"), "guest\n");
}

TEST_CASE("test_a_thread_is_renamed_by_a_write_to_its_comm") {
  Proc g;
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 1, 0}, 19).sys(NR_write, {3, kPath2, 7}, 20).sys(NR_prctl, {16, kOut}, 21).finish();
  g.start(c, kMemSize, 0x600000);
  g.put_str(kPath, "/proc/self/task/100/comm");
  g.put_str(kPath2, "renamed");
  g.run();
  CHECK_EQ(g.x(20), 7);
  CHECK_EQ(text(g, kOut, 16), "renamed");
}

TEST_CASE("test_meminfo_counts_the_memory_of_the_run_and_what_is_held") {
  const std::string meminfo = content("/proc/meminfo");
  CHECK_EQ(meminfo.rfind("MemTotal:          65536 kB\nMemFree:  ", 0), size_t(0));
  CHECK(contains(meminfo, "\nSwapTotal:             0 kB\n"));
  CHECK(contains(meminfo, "\nSReclaimable:          0 kB\n"));
}

TEST_CASE("test_uptime_and_sysinfo_count_from_the_start_of_the_run") {
  Proc g;
  Guest c;
  slurp(c).sys(NR_sysinfo, {kOut + 0x8000}, 21).finish();
  g.host.now_ns = 7000000000000ll;   // the host has been up for two hours
  g.start(c, kMemSize, 0x600000);
  g.put_str(kPath, "/proc/uptime");
  g.run();
  CHECK_EQ(bytes(g, kOut, g.x(20)), "0.00 0.00\n");
  CHECK_EQ(g.get64(kOut + 0x8000), uint64_t(0));
}

TEST_CASE("test_the_system_files_have_their_forms") {
  CHECK_EQ(content("/proc/loadavg"), "0.00 0.00 0.00 1/1 100\n");
  CHECK_EQ(content("/proc/version"), "Linux version 5.10.0 (armuser) #1\n");
  CHECK_EQ(content("/proc/sys/kernel/osrelease"), "5.10.0\n");
  CHECK_EQ(content("/proc/sys/kernel/ostype"), "Linux\n");
  CHECK_EQ(content("/proc/sys/kernel/hostname"), "armuser\n");
  CHECK_EQ(content("/proc/sys/kernel/pid_max"), "4194304\n");
  CHECK_EQ(content("/proc/sys/vm/overcommit_memory"), "0\n");
  CHECK_EQ(content("/proc/sys/vm/max_map_count"), "65530\n");
  CHECK_EQ(content("/proc/sys/kernel/random/uuid"), "abababab-abab-4bab-abab-abababababab\n");
  CHECK(contains(content("/proc/filesystems"), "nodev\tproc\n"));
}

TEST_CASE("test_proc_counts_successful_clones_across_pid_wrap_and_core_restart") {
  using namespace core_start;
  constexpr uint64_t last = (1 << 22) - 1;
  for (bool add_thread : {false, true}) {
    Guest c;
    c.spin().fork(22).finish().parent().sys(NR_wait4, {~0ull, 0, 0, 0}, 23).spin();
    if (add_thread) thread(c, 24, kStacks).sys(NR_exit, {0}).parent();
    slurp(c).sys(NR_openat, {kAtFdcwd, kPath2, 0, 0}).sys(NR_read, {4, kOut + 0x8000, 4096}, 21).finish();
    Proc g;
    g.start(c, kMemSize, 0x600000);
    g.put_str(kPath, "/proc/stat");
    g.put_str(kPath2, "/proc/loadavg");
    to_pause(g, c);
    const Bytes core = with_note(core_of(g), [&](Bytes &d) {
      put_le(d, 48, last, 8);
      put_le(d, 40, 300, 8); // the session holds the first id after wrap
    });
    Started first;
    REQUIRE_EQ(first.start(core), ARMU_OK);
    resume(first.g);
    to_pause(first.g, c);
    REQUIRE_EQ(first.g.x(23), int64_t(last));
    Started second;
    REQUIRE_EQ(second.start(core_of(first.g)), ARMU_OK);
    resume(second.g);
    second.g.run();
    REQUIRE_EQ(second.g.result, ARMU_LINUX_EXIT);
    if (add_thread) CHECK_EQ(second.g.x(24), 301);
    CHECK(contains(bytes(second.g, kOut, second.g.x(20)), add_thread ? "\nprocesses 3\n" : "\nprocesses 2\n"));
    CHECK_EQ(field(bytes(second.g, kOut + 0x8000, second.g.x(21)), 5), add_thread ? "301" : std::to_string(last));
  }
}

TEST_CASE("test_stat_and_cpuinfo_have_one_entry_for_each_configured_processor") {
  Proc g;
  Guest c;
  slurp(c).sys(NR_openat, {kAtFdcwd, kPath2, 0, 0}).sys(NR_read, {4, kOut + 0x8000, 0x4000}, 21).raw({0xd5380016u}).finish();  // mrs x22, midr_el1
  const armu_linux_config base = config_for(&g.table);
  armu_linux_config cfg = base;
  cfg.processors = 3;
  REQUIRE_EQ(armu_linux_new(&cfg, &g.p), ARMU_OK);
  const std::vector<uint8_t> file = elf_of(c.code, 0x600000);
  const char *argv[] = {"guest", nullptr};
  REQUIRE_EQ(armu_linux_exec(g.p, file.data(), file.size(), argv, argv + 1), ARMU_OK);
  g.put_str(kPath, "/proc/stat");
  g.put_str(kPath2, "/proc/cpuinfo");
  g.run();
  const std::string stat = bytes(g, kOut, g.x(20)), cpuinfo = bytes(g, kOut + 0x8000, g.x(21));
  CHECK(contains(stat, "\ncpu2 "));
  CHECK_FALSE(contains(stat, "\ncpu3 "));
  CHECK(contains(stat, "\nprocs_running 1\n"));
  CHECK_EQ(cpuinfo.rfind("processor\t: 0\nBogoMIPS\t: 100.00\nFeatures\t: fp asimd ", 0), size_t(0));
  CHECK(contains(cpuinfo, "\nprocessor\t: 2\n"));
  CHECK_FALSE(contains(cpuinfo, "\nprocessor\t: 3\n"));
  CHECK(contains(cpuinfo, "\nCPU part\t: 0xd03\n"));
  CHECK_EQ(uint64_t(g.x(22)), uint64_t(0x410fd034));
}

TEST_CASE("test_the_parent_reads_the_files_of_a_child_and_lists_it") {
  Proc g;
  Guest c;
  c.sys(NR_pipe2, {kBuf + 0x200, 0})                       // 3 and 4
      .fork(19)
      .sys(NR_read, {3, kBuf + 0x300, 1})                  // the child waits
      .finish()
      .parent()
      .sys(NR_sched_yield, {})
      .sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 20)         // 5
      .sys(NR_read, {5, kOut, 512}, 21)
      .sys(NR_openat, {kAtFdcwd, kPath2, kODir, 0}, 22)    // 6
      .sys(NR_getdents64, {6, kOut + 0x1000, 4096}, 23)
      .sys(NR_write, {4, kPath, 1})
      .finish();
  g.start(c, kSmallMem, 0x600000);
  g.put_str(kPath, "/proc/101/stat");
  g.put_str(kPath2, "/proc");
  g.run();
  CHECK_EQ(g.x(19), 101);
  CHECK_EQ(bytes(g, kOut, g.x(21)).rfind("101 (guest) S 100 100 100 ", 0), size_t(0));
  const std::vector<std::string> all = names(g, kOut + 0x1000, g.x(23));
  CHECK(has(all, "100"));
  CHECK(has(all, "101"));
}

TEST_CASE("test_dev_lists_the_links_the_host_has_nothing_of_the_name_of") {
  const std::vector<std::string> all = list("/dev", [](Proc &g) {
    g.host.add("/", true);
    g.host.add("/tmp", true);
    g.host.add("/dev", true);
    g.host.add("/dev/stdin", false);
    g.host.add("/dev/null", false);
  });
  CHECK(has(all, "null"));
  CHECK(has(all, "stdin"));
  CHECK(has(all, "stdout"));
  CHECK(has(all, "stderr"));
  CHECK(has(all, "fd"));
  CHECK(has(all, "shm"));
}

TEST_CASE("test_a_controlling_pty_and_host_processes_share_the_directory_listings") {
  Proc g;
  for (const char *path : {"/", "/dev", "/dev/pts", "/proc", "/proc/100", "/proc/1000"}) g.host.add(path, true);
  g.host.add("/dev/tty", false);
  g.host.add("/dev/pts/9", false);
  g.table.kill = [](void *, const armu_host_kill_call *call) -> int32_t {
    CHECK_EQ(call->pid, 1000);
    CHECK_EQ(call->sig, 0);
    return -ARMU_ERRNO_EPERM;
  };
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 2, 0})
      .sys(NR_ioctl, {3, 0x40045431, kBuf})
      .sys(NR_ioctl, {3, 0x5441, 2})
      .sys(NR_ioctl, {4, 0x540f, kBuf}, 19)
      .sys(NR_ioctl, {3, 0x5414, kBuf}, 20)
      .sys(NR_kill, {uint64_t(-100), 0}, 21)
      .sys(NR_kill, {uint64_t(-1000), 0}, 22)
      .sys(NR_kill, {1000, 0}, 23)
      .sys(NR_openat, {kAtFdcwd, kPath2, kODir, 0})
      .sys(NR_getdents64, {5, kOut, 4096}, 24)
      .sys(NR_getdents64, {5, kOut + 12288, 4096}, 27)
      .sys(NR_openat, {kAtFdcwd, kIov, kODir, 0})
      .sys(NR_getdents64, {6, kOut + 4096, 4096}, 25)
      .sys(NR_openat, {kAtFdcwd, kIov + 64, kODir, 0})
      .sys(NR_getdents64, {7, kOut + 8192, 4096}, 26)
      .finish();
  g.start(c, kMemSize, 0x600000);
  g.put_str(kPath, "/dev/ptmx");
  g.put_str(kPath2, "/dev");
  g.put_str(kIov, "/dev/pts");
  g.put_str(kIov + 64, "/proc");
  g.run();
  REQUIRE_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.get32(kBuf), 100);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.x(22), -ARMU_ERRNO_ESRCH);
  CHECK_EQ(g.x(23), -kEperm);
  auto dev = names(g, kOut, g.x(24));
  for (const auto &name : names(g, kOut + 12288, g.x(27))) dev.push_back(name);
  for (const char *name : {"tty", "ptmx", "pts", "fd"}) CHECK(has(dev, name));
  const auto pts = names(g, kOut + 4096, g.x(25));
  CHECK(has(pts, "ptmx"));
  CHECK(has(pts, "0"));
  CHECK_EQ(std::count(pts.begin(), pts.end(), "9"), 0);
  const auto proc = names(g, kOut + 8192, g.x(26));
  for (const char *name : {"100", "1000", "self", "devices"}) CHECK(has(proc, name));
}

TEST_CASE("test_dev_shm_is_where_the_host_keeps_temporary_files") {
  const auto with_tmp = [](Proc &g) {
    g.host.add("/", true);
    g.host.add("/tmp", true);
    g.host.add("/dev", true);
    g.host.add("/tmp/sem", false, "kept");
  };
  CHECK_EQ(content("/dev/shm/sem", with_tmp), "kept");
  CHECK_EQ(target("/dev/shm", [](Proc &g) { g.host.add("/dev", true); }), "-2");
}

TEST_CASE("test_a_link_of_the_host_leads_into_the_tree") {
  const auto with_mtab = [](Proc &g) {
    g.host.add("/", true);
    g.host.add("/etc", true);
    g.host.files["/etc/mtab"] = Node{false, "../proc/self/mounts", g.host.inos++, true};
    g.host.any_path = true;   // a host that follows a link at the end of a path, as one with a real file system does
  };
  CHECK(contains(content("/etc/mtab", with_mtab), "proc /proc proc "));
}

TEST_CASE("test_the_processors_of_sys_are_listed") {
  const std::vector<std::string> all = list("/sys/devices/system/cpu");
  CHECK(has(all, "cpu0"));
  CHECK(has(all, "online"));
  CHECK(has(all, "possible"));
  CHECK(has(all, "present"));
  CHECK_FALSE(has(all, "cpu1"));
  CHECK_EQ(content("/sys/devices/system/cpu/offline"), "\n");
  CHECK(has(list("/sys/devices/system"), "cpu"));
}

TEST_CASE("test_an_open_file_of_the_tree_is_read_on_after_a_restore") {
  Proc g;
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 19)        // 3: cmdline
      .sys(NR_openat, {kAtFdcwd, kPath2, kODir, 0})    // 4: task
      .sys(NR_read, {3, kOut, 2}, 20)
      .sys(NR_getdents64, {4, kOut + 0x100, 24}, 21)
      .sys(NR_sched_yield, {})
      .sys(NR_read, {3, kOut + 2, 16}, 22)
      .sys(NR_getdents64, {4, kOut + 0x200, 24}, 23)
      .finish();
  g.start(c, kMemSize, 0x600000);
  g.put_str(kPath, "/proc/self/cmdline");
  g.put_str(kPath2, "/proc/self/task");
  while (g.x(21) == 0) g.step(1);
  REQUIRE_EQ(armu_linux_after_restore(g.p), ARMU_OK);
  g.run();
  CHECK_EQ(bytes(g, kOut, 6), std::string("guest\0", 6));
  CHECK_EQ(names(g, kOut + 0x200, g.x(23)) == std::vector<std::string>{".."}, true);
}

TEST_CASE("test_the_files_of_a_zombie_say_what_the_child_was") {
  Proc g;
  Guest c;
  c.fork(19).sys(NR_setresgid, {1001, 1001, 1001}).sys(NR_setresuid, {1000, 1000, 1000}).sys(NR_exit_group, {3}).parent();
  await_zombie(c)
      .sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 20)
      .sys(NR_read, {3, kOut, 512}, 21)
      .sys(NR_openat, {kAtFdcwd, kPath2, 0, 0}, 22)
      .sys(NR_read, {4, kOut + 0x1000, 512}, 23)
      .sys(NR_newfstatat, {kAtFdcwd, kBuf + 0x100, kOut + 0x2000, 0}, 24)
      .sys(NR_newfstatat, {kAtFdcwd, kPath, kOut + 0x2100, 0}, 25)
      .finish();
  g.start(c, kSmallMem, 0x600000);
  g.put_str(kPath, "/proc/101/stat");
  g.put_str(kPath2, "/proc/101/status");
  g.put_str(kBuf + 0x100, "/proc/101");
  g.run();
  CHECK_EQ(bytes(g, kOut, g.x(21)),
           "101 (guest) Z 100 100 100 0 -1 4 0 0 0 0 0 0 0 0 20 0 1 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 17 0 0 0 0 0 0 0 0 0 0 0 0 0 768\n");
  CHECK(contains(bytes(g, kOut + 0x1000, g.x(23)), "\nUid:\t1000\t1000\t1000\t1000\nGid:\t1001\t1001\t1001\t1001\n"));
  CHECK_EQ(g.get32(kOut + 0x2000 + 24), 1000u);
  CHECK_EQ(g.get32(kOut + 0x2000 + 28), 1001u);
  CHECK_EQ(g.get32(kOut + 0x2100 + 24), 0u);
}

TEST_CASE("test_the_stat_of_a_zombie_keeps_the_time_it_ran") {
  Proc g;
  Guest c;
  c.fork().compute(5000000).finish().parent();
  c.sys(NR_waitid, {0, 0, 0, 0x01000004, 0});   // WEXITED | WNOWAIT
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 20).sys(NR_read, {3, kOut, 512}, 21).finish();
  g.start(c, kSmallMem, 0x600000);
  g.put_str(kPath, "/proc/101/stat");
  g.run();
  const std::string stat = bytes(g, kOut, g.x(21));
  CHECK_EQ(field(stat, 14), "1");   // utime
  CHECK_EQ(field(stat, 16), "0");   // cutime
}

TEST_CASE("test_the_files_of_a_process_are_opened_by_one_whose_filesystem_ids_are_its_own") {
  Proc g;
  Guest c;
  c.sys(NR_pipe2, {kBuf + 0x200, 0})   // 3 and 4
      .fork()
      .sys(NR_setresuid, {1000, 1000, 1000})
      .sys(NR_setresgid, {0, 0, 0})
      .sys(NR_read, {3, kBuf + 0x300, 1})
      .finish()
      .parent()
      .sys(NR_sched_yield, {})
      .sys(NR_setresuid, {~0ull, 1000, ~0ull})
      .sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 20)
      .sys(NR_read, {5, kOut, 64}, 21)
      .sys(NR_write, {4, kPath, 1})
      .finish();
  g.start(c, kSmallMem, 0x600000);
  g.put_str(kPath, "/proc/101/environ");
  g.run();
  CHECK_EQ(g.x(20), 5);
  CHECK_EQ(g.x(21), 0);
}

TEST_CASE("test_a_second_thread_has_its_directory_under_task") {
  Proc g;
  Guest c;
  c.sys(NR_pipe2, {kBuf + 0x200, 0});   // 3 and 4
  thread(c, 19, kStacks).sys(NR_read, {3, kBuf + 0x300, 1}).parent();   // it waits
  c.sys(NR_sched_yield, {});
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 20).sys(NR_read, {5, kOut, 512}, 21).finish();
  g.start(c, kSmallMem, 0x600000);
  g.put_str(kPath, "/proc/self/task/101/stat");
  g.run();
  CHECK_EQ(bytes(g, kOut, g.x(21)).rfind("101 (guest) S ", 0), size_t(0));
}

TEST_CASE("test_uptime_of_a_run_started_from_a_core_counts_from_its_start_on_a_host_whose_clock_is_behind") {
  CHECK_EQ(uptime_after_a_start(500000000000000ll, 5000000000ll), "0.00 0.00\n");
}

TEST_CASE("test_uptime_of_a_run_started_from_a_core_counts_from_its_start_on_a_host_whose_clock_is_ahead") {
  Proc g;
  const core_start::Bytes core = uptime_core(5000000000ll);
  core_start::Started s;
  s.g.host.now_ns = 500000000000000ll;
  REQUIRE_EQ(s.start(core), ARMU_OK);
  s.g.host.now_ns += 2000000000ll;
  resume(s.g);
  s.g.run();
  CHECK_EQ(bytes(s.g, kOut, s.g.x(20)).rfind("2.00 ", 0), size_t(0));
}

TEST_CASE("test_proc_self_exe_of_a_relative_name_stays_after_chdir") {
  Proc g;
  Guest c;
  c.sys(NR_chdir, {kPath2}).sys(NR_readlinkat, {kAtFdcwd, kPath, kOut, 256}, 19).finish();
  const std::vector<uint8_t> file = elf_of(c.code, 0x600000);
  g.host.add("/", true);
  g.host.add("/d", true);
  g.host.add("/d/guest", false, std::string(file.begin(), file.end()));
  const armu_linux_config cfg = config_for(&g.table);
  REQUIRE_EQ(armu_linux_new(&cfg, &g.p), ARMU_OK);
  const char *argv[] = {"d/guest", nullptr};
  REQUIRE_EQ(armu_linux_exec(g.p, file.data(), file.size(), argv, argv + 1), ARMU_OK);
  g.put_str(kPath, "/proc/self/exe");
  g.put_str(kPath2, "/d");
  g.run();
  CHECK_EQ(bytes(g, kOut, g.x(19)), "/d/guest");
}

TEST_CASE("test_a_link_is_followed_however_the_path_to_it_is_spelled") {
  Proc g;
  g.host.add("/", true);
  g.host.add("/data", false, "hello");
  g.host.add("/dev", true);
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 19)     // //dev//fd/1
      .sys(NR_openat, {kAtFdcwd, kPath2, 0, 0}, 20)   // //proc/self/cwd/data
      .sys(NR_openat, {kAtFdcwd, kBuf, 0, 0}, 21)     // /./proc/self/cwd/data
      .finish();
  g.start(c, kMemSize, 0x600000);
  g.put_str(kPath, "//dev//fd/1");
  g.put_str(kPath2, "//proc/self/cwd/data");
  g.put_str(kBuf, "/./proc/self/cwd/data");
  g.run();
  CHECK_EQ(g.x(19), 3);
  CHECK_EQ(g.x(20), 4);
  CHECK_EQ(g.x(21), 5);
}

TEST_CASE("test_a_memfd_opened_again_has_its_own_offset_and_access") {
  Proc g;
  Guest c;
  c.sys(NR_memfd_create, {kPath2, 0})                       // 3
      .sys(NR_write, {3, kBuf, 5})
      .sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 19)          // 4: to read
      .sys(NR_read, {4, kOut, 16}, 20)
      .sys(NR_write, {4, kBuf, 1}, 21)
      .sys(NR_openat, {kAtFdcwd, kPath, 1, 0}, 22)          // 5: to write
      .sys(NR_read, {5, kOut + 0x100, 16}, 23)
      .sys(NR_write, {5, kBuf + 0x100, 1}, 24)
      .sys(NR_mmap, {0, 4096, 1, 2, 5, 0}, 29)
      .sys(NR_flock, {3, kLockNow})
      .sys(NR_flock, {4, kLockNow}, 25)
      .sys(NR_lseek, {3, 0, 1}, 26)
      .sys(NR_close, {3})
      .sys(NR_close, {5})
      .sys(NR_pread64, {4, kOut + 0x200, 16, 0}, 27)
      .sys(NR_ftruncate, {4, 0}, 28)
      .finish();
  g.start(c, kMemSize, 0x600000);
  g.put_str(kPath, "/proc/self/fd/3");
  g.put_str(kPath2, "m");
  g.put_str(kBuf, "hello");
  g.put_str(kBuf + 0x100, "J");
  g.run();
  CHECK_EQ(bytes(g, kOut, g.x(20)), "hello");
  CHECK_EQ(g.x(21), -9);
  CHECK_EQ(g.x(22), 5);
  CHECK_EQ(g.x(23), -9);
  CHECK_EQ(g.x(24), 1);
  CHECK_EQ(g.x(29), -13);
  CHECK_EQ(g.x(25), -11);
  CHECK_EQ(g.x(26), 5);
  CHECK_EQ(bytes(g, kOut + 0x200, g.x(27)), "Jello");
  CHECK_EQ(g.x(28), -22);
}

TEST_CASE("test_a_directory_listing_charges_the_memory_budget_until_rewind") {
  Proc g;
  g.host.add("/", true);
  g.host.add("/proc", true);
  g.host.add("/proc/1000", true);
  Guest c;
  const uint64_t chunk = 16ull << 20;
  const uint64_t last = kMemSize - 4096;
  c.sys(NR_memfd_create, {kPath2, 0})                      // 3
      .sys(NR_pwrite64, {3, kBuf, chunk, 0})
      .sys(NR_pwrite64, {3, kBuf, chunk, chunk})
      .sys(NR_pwrite64, {3, kBuf, chunk, 2 * chunk})
      .sys(NR_pwrite64, {3, kBuf, chunk, 3 * chunk}, 19)   // the budget is used up
      .sys(NR_openat, {kAtFdcwd, kPath, kODir, 0})         // 4
      .sys(NR_getdents64, {4, kOut, 4096}, 20)
      .sys(NR_ftruncate, {3, last})
      .sys(NR_getdents64, {4, kOut, 4096}, 21)
      .sys(NR_pwrite64, {3, kBuf, 4096, last}, 22)
      .sys(NR_lseek, {4, 0, 0}, 23)
      .sys(NR_pwrite64, {3, kBuf, 4096, last}, 24)
      .finish();
  g.start(c, kMemSize, kChunk);
  g.put_str(kPath, "/proc");
  g.put_str(kPath2, "m");
  g.run();
  CHECK_EQ(g.x(19), int64_t(chunk));
  CHECK_EQ(g.x(20), -ARMU_ERRNO_ENOMEM);
  CHECK(has(names(g, kOut, g.x(21)), "1000"));
  CHECK_EQ(g.x(22), -ARMU_ERRNO_ENOSPC);
  CHECK_EQ(g.x(23), 0);
  CHECK_EQ(g.x(24), 4096);
}

TEST_CASE("test_a_newline_in_the_name_of_a_mapped_file_is_escaped_in_maps") {
  Proc g;
  g.host.add("/", true);
  g.host.add("/a\nb", false, "data");
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath2, 0, 0})                // 3
      .sys(NR_mmap, {0, 4096, 1, 2, 3, 0})
      .sys(NR_openat, {kAtFdcwd, kPath, 0, 0})              // 4
      .sys(NR_read, {4, kOut, kChunkOfText}, 20)
      .finish();
  g.start(c, kMemSize, 0x600000);
  g.put_str(kPath, "/proc/self/maps");
  g.put_str(kPath2, "/a\nb");
  g.run();
  CHECK(contains(bytes(g, kOut, g.x(20)), "/a\\012b\n"));
}

TEST_CASE("test_the_inode_numbers_of_the_tree_fit_32_bits") {
  Proc g;
  Guest c;
  c.sys(NR_newfstatat, {kAtFdcwd, kPath, kOut, 0})
      .sys(NR_newfstatat, {kAtFdcwd, kPath2, kOut + 0x80, 0})
      .sys(NR_openat, {kAtFdcwd, kPath, 0, 0})
      .sys(NR_fstat, {3, kOut + 0x100})
      .finish();
  g.start(c, kMemSize, 0x600000);
  g.put_str(kPath, "/proc/self/status");
  g.put_str(kPath2, "/proc/self/stat");
  g.run();
  CHECK_EQ(g.get64(kOut + 8) >> 32, uint64_t(0));
  CHECK_EQ(g.get64(kOut + 0x80 + 8) >> 32, uint64_t(0));
  CHECK_NE(g.get64(kOut + 8), g.get64(kOut + 0x80 + 8));
  CHECK_EQ(g.get64(kOut + 8), g.get64(kOut + 0x100 + 8));
}

TEST_CASE("test_status_has_no_peak_of_the_mapped_size") {
  CHECK_FALSE(contains(content("/proc/self/status"), "VmPeak"));
}

TEST_CASE("test_the_allowed_processors_are_shown_in_groups_of_32") {
  Proc g;
  Guest c;
  slurp(c).finish();
  armu_linux_config cfg = config_for(&g.table);
  cfg.processors = 40;
  REQUIRE_EQ(armu_linux_new(&cfg, &g.p), ARMU_OK);
  const std::vector<uint8_t> file = elf_of(c.code, 0x600000);
  const char *argv[] = {"guest", nullptr};
  REQUIRE_EQ(armu_linux_exec(g.p, file.data(), file.size(), argv, argv + 1), ARMU_OK);
  g.put_str(kPath, "/proc/self/status");
  g.run();
  CHECK(contains(bytes(g, kOut, g.x(20)), "\nCpus_allowed:\tff,ffffffff\nCpus_allowed_list:\t0-39\n"));
}

TEST_CASE("test_a_limit_without_a_unit_ends_its_row_after_the_hard_limit") {
  CHECK(contains(content("/proc/self/limits"), "Max nice priority         0                    0                    \n"));
}

TEST_CASE("test_the_pipe_of_a_standard_stream_and_a_pipe_of_the_guest_have_different_names") {
  Proc g;
  Guest c;
  c.sys(NR_pipe2, {kBuf + 0x200, 0})   // 3 and 4
      .sys(NR_readlinkat, {kAtFdcwd, kPath, kOut, 64}, 19)
      .sys(NR_readlinkat, {kAtFdcwd, kPath2, kOut + 0x100, 64}, 20)
      .finish();
  g.start(c, kMemSize, 0x600000);
  g.put_str(kPath, "/proc/self/fd/0");
  g.put_str(kPath2, "/proc/self/fd/3");
  g.run();
  CHECK_NE(bytes(g, kOut, g.x(19)), bytes(g, kOut + 0x100, g.x(20)));
}

TEST_CASE("test_o_path_on_the_link_of_a_pipe_gives_no_end_of_it") {
  Proc g;
  Guest c;
  c.sys(NR_pipe2, {kBuf + 0x200, 0})                       // 3 and 4
      .sys(NR_openat, {kAtFdcwd, kPath, kOPath, 0}, 19)    // 5
      .sys(NR_fcntl, {5, 3, 0}, 20)
      .sys(NR_close, {3})
      .sys(NR_write, {4, kPath, 1})                        // no reader is left
      .finish();
  g.start(c, kMemSize, 0x600000);
  g.put_str(kPath, "/proc/self/fd/3");
  g.run();
  CHECK_EQ(g.x(19), 5);
  CHECK_EQ(g.x(20), int64_t(kOPath));
  CHECK_EQ(g.result, ARMU_LINUX_SIGNAL);
}

TEST_CASE("test_the_owner_of_a_file_of_proc_may_set_its_times") {
  Proc g;
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0})            // 3
      .sys(NR_utimensat, {3, 0, 0, 0}, 19)
      .sys(NR_setresuid, {1000, 1000, 1000})
      .sys(NR_utimensat, {3, 0, 0, 0}, 20)
      .finish();
  g.start(c, kMemSize, 0x600000);
  g.put_str(kPath, "/proc/meminfo");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), -13);
}

TEST_CASE("test_a_process_that_cleared_dumpable_is_not_read_by_another_of_the_same_user") {
  Proc g;
  Guest c;
  c.sys(NR_pipe2, {kBuf + 0x200, 0})   // 3 and 4
      .fork()
      .sys(NR_setresgid, {1000, 1000, 1000})
      .sys(NR_setresuid, {1000, 1000, 1000})
      .sys(NR_prctl, {4, 0, 0, 0, 0})   // PR_SET_DUMPABLE
      .sys(NR_read, {3, kBuf + 0x300, 1})
      .finish()
      .parent()
      .sys(NR_sched_yield, {})
      .sys(NR_setresgid, {1000, 1000, 1000})
      .sys(NR_setresuid, {1000, 1000, 1000})
      .sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 20)   // 5
      .sys(NR_read, {5, kOut, 64}, 21)
      .sys(NR_write, {4, kPath, 1})
      .finish();
  g.start(c, kSmallMem, 0x600000);
  g.put_str(kPath, "/proc/101/environ");
  g.run();
  CHECK_EQ(g.x(20), 5);
  CHECK_EQ(g.x(21), -13);
}

TEST_CASE("test_a_descriptor_of_a_symbolic_link_reads_as_its_path_and_is_not_opened") {
  Proc g;
  g.host.add("/", true);
  g.host.files["/l"] = Node{false, "target", g.host.inos++, true};
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath2, kOPath | kONofollow, 0}, 19)   // 3
      .sys(NR_readlinkat, {kAtFdcwd, kPath, kOut, 256}, 20)
      .sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 21)
      .finish();
  g.start(c, kMemSize, 0x600000);
  g.put_str(kPath, "/proc/self/fd/3");
  g.put_str(kPath2, "/l");
  g.run();
  CHECK_EQ(g.x(19), 3);
  CHECK_EQ(bytes(g, kOut, g.x(20)), "/l");
  CHECK_EQ(g.x(21), -kEloop);
}
