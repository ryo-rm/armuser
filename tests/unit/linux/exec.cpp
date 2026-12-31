#include "../linux_fixture.h"
#include "dynamic.h"

namespace {

constexpr uint64_t kHostPiece = 256 << 10, kCallerPiece = 64 << 10, kFileSize = 5 * kHostPiece + 123;
constexpr uint64_t kCloneVm = 0x100, kCloneVfork = 0x4000, kSigchld = 17, kExecVfork = kCloneVm | kCloneVfork | kSigchld;

std::vector<uint8_t> big_program() {
  Guest c;
  c.sys(NR_write, {1, 0x400000 + kFileSize - 16, 16}).sys(NR_exit_group, {7});
  std::vector<uint8_t> file = elf_of(c.code);
  file.resize(kFileSize);
  memcpy(file.data() + kFileSize - 16, "the end of file\n", 16);
  const uint64_t size = kFileSize, memory = kBrk0 - 0x400000;
  memcpy(file.data() + 96, &size, 8);
  memcpy(file.data() + 104, &memory, 8);
  return file;
}

// The program with its program header table past the first piece.
std::vector<uint8_t> far_headers(std::vector<uint8_t> file) {
  const uint64_t at = kHostPiece + 8;
  const uint16_t count = file[56];
  file.resize(std::max<size_t>(file.size(), at + 56 * count));
  memcpy(file.data() + at, file.data() + 64, 56 * count);
  memset(file.data() + 64, 0, 56 * count);
  memcpy(file.data() + 32, &at, 8);
  return file;
}

// The program with PT_NULL headers after its own, `count` headers in all, the table at the end of the file.
std::vector<uint8_t> with_headers(std::vector<uint8_t> file, uint16_t count) {
  const uint64_t at = (file.size() + 7) & ~7ull;
  const uint16_t own = file[56];
  file.resize(at + 56 * count);
  memcpy(file.data() + at, file.data() + 64, 56 * own);
  memcpy(file.data() + 32, &at, 8);
  memcpy(file.data() + 56, &count, 2);
  return file;
}

Guest caller() {
  Guest c;
  c.sys(NR_execve, {kPath, 0, 0}, 19);
  c.mov(9, kBuf);
  c.raw({0xf9000133u});                                     // str x19, [x9]
  c.sys(NR_write, {1, kBuf, 8}).sys(NR_exit_group, {3});
  return c;
}

void start_caller(Proc &g, const Guest &c) {
  add_program(g, "/big", big_program());
  g.start(c);
  g.put_str(kPath, "/big");
}

TEST_CASE("installed_host_descriptors_survive_stdio_fork_exec_and_dup") {
  Guest child;
  child.sys(NR_read, {9, kBuf, 3}).sys(NR_write, {9, kBuf, 3}).finish();
  Guest c;
  c.sys(NR_fcntl, {9, 1}, 20).sys(NR_dup, {9}, 21)
      .fork().sys(NR_execve, {kPath, 0, 0}).finish().parent()
      .sys(NR_close, {9}).sys(NR_wait4, {101, kBuf, 0, 0})
      .sys(NR_write, {3, kPath, 1}, 22).sys(NR_close, {3}).finish();
  Proc g;
  add_program(g, "/child", elf_of(child.code));
  g.host.add("/data", false);
  g.host.files["/data"].data = "abc";
  g.host.opens[77] = {"/data"};
  g.start(c);
  g.put_str(kPath, "/child");
  CHECK_EQ(armu_linux_install_fd(g.p, -1, 77), -kEbadf);
  CHECK_EQ(armu_linux_install_fd(g.p, INT32_MAX, 77), -kEbadf);
  CHECK_EQ(armu_linux_install_fd(g.p, 1, 77), -kEexist);
  REQUIRE_EQ(armu_linux_install_fd(g.p, 9, 77), 0);
  CHECK_EQ(armu_linux_install_fd(g.p, 9, 78), -kEexist);
  REQUIRE_EQ(armu_linux_pty_master_open_stdio(g.p, 24, 80), 0);
  REQUIRE_EQ(armu_linux_install_fd(g.p, 10, 78), 0);
  REQUIRE_EQ(g.step(), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), 3);
  CHECK_EQ(g.x(22), 1);
  CHECK_EQ(g.host.files["/data"].data, "abcabc/");
  CHECK_EQ(std::count(g.host.closed.begin(), g.host.closed.end(), 77), 1);
  CHECK_EQ(armu_linux_install_fd(g.p, 5, 79), -kEperm);
}

TEST_CASE("process_exit_reports_each_wait_status_once_across_exec") {
  static armu_linux *run;
  static std::vector<uint32_t> words;
  for (bool old : {true, false}) {
    Proc g;
    words.clear();
    if (old) g.table.size = offsetof(armu_host, process_exit);
    g.table.process_exit = [](void *, const armu_host_process_exit *event) {
      CHECK_EQ(armu_linux_send_signal(run, 0, 0, 18), ARMU_ERR_BUSY);
      REQUIRE_EQ(event->size, sizeof *event);
      CHECK_EQ(event->pid, words.empty() ? 101 : 100);
      CHECK_EQ(event->tid, 0);
      CHECK_EQ(event->signal_code, 0);
      CHECK_EQ(event->fault_address, 0);
      CHECK_EQ(event->sender_pid, 0);
      CHECK_EQ(event->sender_uid, 0);
      CHECK_EQ(std::string(event->comm), event->pid == 101 ? "big" : "guest");
      CHECK_EQ(std::string(event->thread_comm), "");
      words.push_back(event->wstatus);
    };
    Guest c;
    c.fork().sys(NR_execve, {kPath, 0, 0}).finish().parent()
        .sys(NR_wait4, {101, kBuf, 0, 0}, 19).sys(NR_exit, {12});
    start_caller(g, c);
    run = g.p;
    REQUIRE_EQ(g.step(), ARMU_LINUX_EXIT);
    CHECK_EQ(g.step(), ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(19), 101);
    CHECK_EQ(g.get32(kBuf), 7u << 8);
    const std::vector<uint32_t> expected = {g.get32(kBuf), 12u << 8};
    CHECK_EQ(words, old ? std::vector<uint32_t>{} : expected);
  }
}

TEST_CASE("test_execve_reads_a_large_program_in_pieces") {
  Proc g;
  start_caller(g, caller());
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.status, 7);
  CHECK_EQ(g.host.out, "the end of file\n");
  CHECK_LE(g.host.longest_read, kHostPiece);
}

// Twice: execve reads the file to check it and again into the new program.
TEST_CASE("test_execve_reads_a_large_program_twice_in_few_host_calls") {
  Proc g;
  start_caller(g, caller());
  g.run();
  CHECK_EQ(g.status, 7);
  CHECK_LE(g.host.file_reads, 2 * ((kFileSize + kHostPiece - 1) / kHostPiece) + 2);
  CHECK_LE(g.host.seeks, 2);
}

TEST_CASE("test_execve_reads_a_program_that_the_host_gives_in_short_reads") {
  Proc g;
  g.host.read_cap = 1000;
  start_caller(g, caller());
  g.run();
  CHECK_EQ(g.status, 7);
  CHECK_EQ(g.host.out, "the end of file\n");
}

TEST_CASE("test_execve_of_a_file_that_ends_before_its_segment_is_enoexec") {
  Proc g;
  start_caller(g, caller());
  g.host.files["/big"].data.resize(3 * kHostPiece);
  g.host.files["/big"].huge = kFileSize;
  g.run();
  CHECK_EQ(g.status, 3);
  CHECK_EQ(g.host.out, std::string("\xf8\xff\xff\xff\xff\xff\xff\xff", 8));
}

// Linux kills with SIGSEGV a process whose new program it cannot load once the old one is gone.
TEST_CASE("test_execve_that_cannot_read_the_program_after_the_old_one_is_gone_kills_the_process") {
  Proc g;
  g.host.once = "/big";
  g.host.once_from = kHostPiece;
  start_caller(g, caller());
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_SIGNAL);
  CHECK_EQ(g.out.signal, 11);
  CHECK_EQ(g.host.out, "");
  CHECK_EQ(g.host.opens.size(), 0);
}

TEST_CASE("test_the_parent_of_a_vfork_whose_child_is_killed_in_execve_goes_on") {
  Guest c;
  c.fork(19, kExecVfork).sys(NR_execve, {kPath, 0, 0}).sys(NR_exit_group, {3}).parent();
  c.sys(NR_wait4, {~0ull, kBuf, 0, 0}, 20).sys(NR_write, {1, kBuf, 4}).sys(NR_exit_group, {0});
  Proc g;
  g.host.once = "/big";
  g.host.once_from = kHostPiece;
  start_caller(g, c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.status, 0);
  CHECK_EQ(g.host.out, std::string("\x0b\0\0\0", 4));
}

TEST_CASE("test_a_program_read_through_a_function_is_asked_for_in_pieces_and_runs") {
  Proc g;
  ProgramSource source;
  source.file = big_program();
  REQUIRE_EQ(g.exec_source(source), ARMU_OK);
  g.run();
  CHECK_EQ(g.status, 7);
  CHECK_EQ(g.host.out, "the end of file\n");
  CHECK_LE(source.longest, kCallerPiece);
  CHECK_EQ(source.outside, 0);
}

TEST_CASE("test_a_failed_read_of_a_program_is_err_host_and_leaves_the_run_without_a_program") {
  for (const std::vector<uint8_t> &file : {big_program(), far_headers(big_program())}) {
    ProgramSource all;
    all.file = file;
    { Proc g; REQUIRE_EQ(g.exec_source(all), ARMU_OK); }
    REQUIRE_LE(3, all.reads);
    for (size_t at = 0; at < all.reads; at++) {
      Proc g;
      ProgramSource source;
      source.file = all.file;
      source.fails_at = at;
      CHECK_EQ(g.exec_source(source), ARMU_ERR_HOST);
      CHECK_EQ(source.reads, at + 1);
      CHECK_EQ(std::string(armu_linux_message(g.p)), "armu_linux_exec_read: the program could not be read");
      CHECK_EQ(g.exec_again(source), ARMU_OK);
      g.run();
      CHECK_EQ(g.status, 7);
    }
  }
}

// EIO while there is a program to return to, SIGSEGV after: the new program never runs.
TEST_CASE("test_execve_with_a_read_that_fails_answers_eio_or_kills_the_process") {
  const auto run = [](size_t at, size_t *reads) {
    Proc g;
    g.host.failing = "/big";
    g.host.failing_at = at;
    add_program(g, "/big", far_headers(big_program()));
    g.start(caller());
    g.put_str(kPath, "/big");
    g.run();
    if (reads) *reads = g.host.failing_reads;
    return std::make_pair(g.result == ARMU_LINUX_SIGNAL ? g.out.signal : g.status, g.host.out);
  };
  size_t reads = 0;
  CHECK_EQ(run(SIZE_MAX, &reads), std::make_pair(7, std::string("the end of file\n")));
  std::set<std::pair<int32_t, std::string>> ends;
  for (size_t at = 0; at < reads; at++) ends.insert(run(at, nullptr));
  const std::set<std::pair<int32_t, std::string>> expected = {{3, std::string("\xfb\xff\xff\xff\xff\xff\xff\xff", 8)}, {11, ""}};
  CHECK(ends == expected);
}

TEST_CASE("test_a_read_of_the_interpreter_that_fails_fails_armu_linux_exec") {
  Guest c;
  c.finish();
  Guest exits;
  exits.sys(NR_exit_group, {7});
  std::vector<uint8_t> interp = dyn_elf(exits.code, nullptr);
  interp.resize(kHostPiece);
  interp = far_headers(interp);
  const auto exec = [&](size_t at, size_t *reads) {
    Proc g;
    g.host.add("/lib", true);
    add_program(g, "/lib/ld.so", interp);
    g.host.failing = "/lib/ld.so";
    g.host.failing_at = at;
    const int32_t code = g.exec_file(dyn_elf(c.code, "/lib/ld.so"));
    if (reads) *reads = g.host.failing_reads;
    return code;
  };
  size_t reads = 0;
  REQUIRE_EQ(exec(SIZE_MAX, &reads), ARMU_OK);
  std::set<int32_t> codes;
  for (size_t at = 0; at < reads; at++) codes.insert(exec(at, nullptr));
  CHECK(codes == std::set<int32_t>{ARMU_ERR_HOST});
}

// Linux takes a program header table of at most 65536 bytes.
TEST_CASE("test_execve_takes_a_program_header_table_of_at_most_65536_bytes") {
  Guest exits;
  exits.sys(NR_exit_group, {7});
  const auto run = [](const std::vector<uint8_t> &file) {
    Proc g;
    add_program(g, "/big", file);
    g.start(caller());
    g.put_str(kPath, "/big");
    g.run();
    return std::make_pair(g.status, g.host.out);
  };
  CHECK_EQ(run(with_headers(elf_of(exits.code), 1170)), std::make_pair(7, std::string()));
  CHECK_EQ(run(with_headers(elf_of(exits.code), 1171)), std::make_pair(3, std::string("\xf8\xff\xff\xff\xff\xff\xff\xff", 8)));
}

TEST_CASE("test_armu_linux_exec_read_refuses_what_armu_linux_exec_refuses") {
  Proc g;
  ProgramSource source;
  source.file = big_program();
  g.make(kMemSize);
  const char *argv[] = {"guest", nullptr};
  CHECK_EQ(armu_linux_exec_read(nullptr, 1, source_read, &source, argv, argv + 1), ARMU_ERR_ARG);
  CHECK_EQ(armu_linux_exec_read(g.p, 1, nullptr, nullptr, argv, argv + 1), ARMU_ERR_ARG);
  REQUIRE_EQ(g.exec_again(source), ARMU_OK);
  CHECK_EQ(g.exec_again(source), ARMU_ERR_STATE);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "armu_linux_exec_read: the run has its program already");
}

}  // namespace
