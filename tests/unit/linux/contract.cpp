// Tests of what armu_linux_new takes from its caller (linux.h, armu_linux_config; host.h, "The table"): the version and the size of the two
// structures, the functions a table must have, and the answers of the ones it may leave out.
#include <stdlib.h>
#include "../linux_fixture.h"
#include "dynamic.h"
#include "inbound.h"
#if !defined(__EMSCRIPTEN__)
#include <sys/mman.h>
#include <unistd.h>
#endif

namespace {

// n bytes that end where memory ends: the page behind them cannot be read, so a read past the n bytes ends the test program. Where the platform
// cannot take a page away (the WebAssembly builds) the bytes are an allocation of their own.
struct Edge {
  uint8_t *base = nullptr, *at = nullptr;
  size_t span = 0;
  explicit Edge(size_t n) {
#if !defined(__EMSCRIPTEN__)
    const size_t page = (size_t) sysconf(_SC_PAGESIZE);
    span = (n + page - 1) / page * page + page;
    base = (uint8_t *) mmap(nullptr, span, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANON, -1, 0);
    if (base == MAP_FAILED || mprotect(base + span - page, page, PROT_NONE) != 0) abort();
    at = base + span - page - n;
#else
    base = at = (uint8_t *) malloc(n ? n : 1);
#endif
  }
  ~Edge() {
#if !defined(__EMSCRIPTEN__)
    munmap(base, span);
#else
    free(base);
#endif
  }
};

// The slots of the table's functions, in the order of the structure: every member from read on is one function pointer.
constexpr size_t kFunctions = (sizeof(armu_host) - offsetof(armu_host, read)) / sizeof(void (*)(void));
constexpr size_t kSlotSleep = 15, kSlotLink = 21, kSlotPoll = 24, kSlotConnect = 25;   // the optional ones: these three and every one from connect on
void drop_function(armu_host *table, size_t k) { memset((uint8_t *) table + offsetof(armu_host, read) + k * sizeof(void (*)(void)), 0, sizeof(void (*)(void))); }

armu_linux_config config_of(const armu_host *table) {
  armu_linux_config cfg = ARMU_LINUX_CONFIG_INIT;
  cfg.host = table;
  cfg.memory_bytes = kMemSize;
  return cfg;
}

}  // namespace

TEST_CASE("a_table_without_a_required_function_is_refused_when_the_run_is_made") {
  CHECK_EQ(kFunctions, 37);
  CHECK_EQ(offsetof(armu_host, sock_diag), offsetof(armu_host, process_exit) + sizeof(void *));
  CHECK_EQ(offsetof(armu_host, process_exit), offsetof(armu_host, job_change) + sizeof(void *));
  CHECK_EQ(offsetof(armu_host, job_change), offsetof(armu_host, kill) + sizeof(void *));
  CHECK_EQ(offsetof(armu_host, kill), offsetof(armu_host, mappable) + sizeof(void *));
  CHECK_EQ(offsetof(armu_host, sleep), offsetof(armu_host, read) + kSlotSleep * sizeof(void *));
  CHECK_EQ(offsetof(armu_host, link), offsetof(armu_host, read) + kSlotLink * sizeof(void *));
  CHECK_EQ(offsetof(armu_host, poll), offsetof(armu_host, read) + kSlotPoll * sizeof(void *));
  CHECK_EQ(offsetof(armu_host, connect), offsetof(armu_host, read) + kSlotConnect * sizeof(void *));
  Fake host;
  for (size_t k = 0; k < kFunctions; k++) {
    armu_host table = kTable;
    table.user = &host;
    drop_function(&table, k);
    const armu_linux_config cfg = config_of(&table);
    armu_linux *p = (armu_linux *) &host;
    const bool optional = k == kSlotSleep || k == kSlotLink || k == kSlotPoll || k >= kSlotConnect;
    CHECK_EQ(armu_linux_new(&cfg, &p), optional ? ARMU_OK : ARMU_ERR_ARG);
    CHECK_EQ(p != nullptr, optional);
    armu_linux_free(p);
  }
}

TEST_CASE("job_change_is_optional_and_cannot_reenter_the_run") {
  static armu_linux *run;
  static std::vector<uint32_t> words;
  for (bool old : {true, false}) {
    Proc g;
    words.clear();
    if (old) g.table.size = offsetof(armu_host, job_change);
    g.table.job_change = [](void *, int32_t pid, int32_t pgid, uint32_t word) {
      CHECK_EQ(pid, 100);
      CHECK_EQ(pgid, 100);
      CHECK_EQ(armu_linux_send_signal(run, 0, 0, 18), ARMU_ERR_BUSY);
      words.push_back(word);
    };
    Guest c;
    c.sys(NR_kill, {100, 19}).finish();
    g.start(c);
    run = g.p;
    REQUIRE_EQ(armu_linux_set_wait_for_signal(run, 1), ARMU_OK);
    CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
    CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
    CHECK_EQ(armu_linux_send_signal(run, 0, 0, 18), ARMU_OK);
    CHECK_EQ(words.size(), old ? 0u : 1u);
    CHECK_EQ(g.step(0), ARMU_LINUX_EXIT);
    const std::vector<uint32_t> expected = {0x137f, 0xffff};
    CHECK_EQ(words, old ? std::vector<uint32_t>{} : expected);
  }
}

TEST_CASE("a_table_without_sleep_is_a_host_that_does_not_sleep") {
  Proc g;
  g.table.sleep = nullptr;
  Guest c;
  c.sys(NR_nanosleep, {kBuf, 0}, 19).finish();
  g.start(c);
  const uint64_t t[2] = {3600, 0};
  g.put(kBuf, t, 16);
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  CHECK_EQ(g.out.timeout_ns, 3600ll * 1000000000ll);
  g.host.now_ns += 3600ll * 1000000000ll;
  CHECK_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
}

TEST_CASE("a_table_without_poll_is_a_host_whose_streams_are_always_ready") {
  Proc g;
  g.table.poll = nullptr;
  Guest c;
  c.sys(NR_ppoll, {kIov, 1, 0, 0}, 19).finish();
  g.start(c);
  const uint32_t fds[] = {0, 1};   // POLLIN on standard input, which is open and has no bytes
  g.put(kIov, fds, sizeof fds);
  g.host.in_open = true;
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 1);
  CHECK_EQ(g.get32(kIov + 4), 1 | 1 << 16);
}

TEST_CASE("a_table_without_link_stops_the_run_by_name_at_a_link") {
  Proc g;
  g.table.link = nullptr;
  g.host.add("/a", false, "x");
  Guest c;
  c.sys(NR_linkat, {kAtFdcwd, kPath, kAtFdcwd, kPath2, 0}, 19).finish();
  g.start(c);
  g.put_str(kPath, "/a");
  g.put_str(kPath2, "/b");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented link (the host has no link, or cannot name a symbolic link itself)");
}

// The run keeps a copy: the caller's table and configuration may go once armu_linux_new has returned.
TEST_CASE("the_run_keeps_its_own_copy_of_the_table") {
  Fake host;
  armu_linux *p = nullptr;
  {
    armu_host table = kTable;
    table.user = &host;
    const armu_linux_config cfg = config_of(&table);
    REQUIRE_EQ(armu_linux_new(&cfg, &p), ARMU_OK);
    memset(&table, 0xee, sizeof table);
  }
  Guest c;
  c.sys(NR_write, {1, kPath, 2}, 19).finish();
  const std::vector<uint8_t> file = elf_of(c.code);
  const char *argv[] = {"guest", nullptr};
  REQUIRE_EQ(armu_linux_exec(p, file.data(), file.size(), argv, argv + 1), ARMU_OK);
  REQUIRE_EQ(armu_mem_write(p->eng, kPath, "ok", 2), ARMU_OK);
  armu_linux_outcome o = {};
  CHECK_EQ(armu_linux_step(p, 0, &o), ARMU_OK);
  CHECK_EQ(o.kind, ARMU_LINUX_EXIT);
  CHECK_EQ(std::string(host.out.c_str()), "ok");
  armu_linux_free(p);
}

TEST_CASE("a_size_below_four_or_inside_a_member_is_refused_and_nothing_behind_it_is_read") {
  Fake host;
  armu_host table = kTable;
  table.user = &host;
  armu_linux *p = (armu_linux *) &host;
  // Four bytes and then nothing: the size alone is read.
  Edge lone(4);
  const uint32_t three = 3;
  memcpy(lone.at, &three, 4);
  CHECK_EQ(armu_linux_new((const armu_linux_config *) lone.at, &p), ARMU_ERR_SIZE);
  CHECK_EQ((uintptr_t) p, 0);
  // The table has a size of its own, read the same way.
  Edge lone_table(4);
  const uint32_t two = 2;
  memcpy(lone_table.at, &two, 4);
  const armu_linux_config cfg = config_of((const armu_host *) lone_table.at);
  p = (armu_linux *) &host;
  CHECK_EQ(armu_linux_new(&cfg, &p), ARMU_ERR_SIZE);
  CHECK_EQ((uintptr_t) p, 0);
  // A configuration that ends inside a member.
  const armu_linux_config whole = config_of(&table);
  const size_t cut = offsetof(armu_linux_config, memory_bytes) + 4;
  Edge inside(cut);
  memcpy(inside.at, &whole, cut);
  const uint32_t cut_size = (uint32_t) cut;
  memcpy(inside.at, &cut_size, 4);
  p = (armu_linux *) &host;
  CHECK_EQ(armu_linux_new((const armu_linux_config *) inside.at, &p), ARMU_ERR_SIZE);
  CHECK_EQ((uintptr_t) p, 0);
}

TEST_CASE("a_shorter_configuration_is_an_older_one_and_nothing_behind_its_size_is_read") {
  Fake host;
  armu_host table = kTable;
  table.user = &host;
  const armu_linux_config whole = config_of(&table);
  // Up to the host table: every other member takes its default, 64 MiB among them.
  const size_t head = offsetof(armu_linux_config, host) + sizeof(void *);
  Edge least(head);
  memcpy(least.at, &whole, head);
  const uint32_t size = (uint32_t) head;
  memcpy(least.at, &size, 4);
  armu_linux *p = nullptr;
  REQUIRE_EQ(armu_linux_new((const armu_linux_config *) least.at, &p), ARMU_OK);
  armu_memory_run total = {};
  REQUIRE_EQ(armu_linux_memory_run(p, &total), ARMU_OK);
  CHECK_EQ(total.memory_bytes, ARMU_LINUX_MEMORY_BYTES_DEFAULT);
  armu_linux_free(p);
  p = (armu_linux *) &host;
  // Too short to hold the host table, and longer than any version is.
  Edge none(4);
  const uint32_t four = 4;
  memcpy(none.at, &four, 4);
  CHECK_EQ(armu_linux_new((const armu_linux_config *) none.at, &p), ARMU_ERR_ARG);
  CHECK_EQ((uintptr_t) p, 0);
  armu_linux *q = (armu_linux *) &host;
  CHECK_EQ(armu_linux_new(nullptr, &q), ARMU_ERR_ARG);
  CHECK_EQ((uintptr_t) q, 0);
  armu_linux_config vast = whole;
  vast.size = 65537;
  CHECK_EQ(armu_linux_new(&vast, &p), ARMU_ERR_SIZE);
}

TEST_CASE("a_longer_configuration_is_taken_when_what_this_library_does_not_know_is_zero") {
  Fake host;
  armu_host table = kTable;
  table.user = &host;
  struct { armu_linux_config known; uint64_t later[2]; } newer = {config_of(&table), {0, 0}};
  newer.known.size = sizeof newer;
  armu_linux *p = nullptr;
  CHECK_EQ(armu_linux_new(&newer.known, &p), ARMU_OK);
  armu_linux_free(p);
  newer.later[1] = 1;
  p = (armu_linux *) &host;
  CHECK_EQ(armu_linux_new(&newer.known, &p), ARMU_ERR_SIZE);
  CHECK_EQ((uintptr_t) p, 0);
}

TEST_CASE("a_shorter_table_is_an_older_one_and_nothing_behind_its_size_is_read") {
  Proc g;
  // A table that ends before connect: a host built before the streams came.
  const size_t old = offsetof(armu_host, connect);
  Edge least(old);
  memcpy(least.at, &g.table, old);
  const uint32_t size = (uint32_t) old;
  memcpy(least.at, &size, 4);
  armu_linux_config cfg = config_of((const armu_host *) least.at);
  REQUIRE_EQ(armu_linux_new(&cfg, &g.p), ARMU_OK);
  // It has no streams: a connect outside the run stops by name, as with a table whose connect is NULL.
  Guest c;
  c.sys(kSocket, {kInet, kStream, 0}).sys(kConnect, {3, kBuf, 16}, 19).finish();   // socket(AF_INET, SOCK_STREAM), connect to 192.0.2.1:80
  const std::vector<uint8_t> file = elf_of(c.code);
  const char *argv[] = {"guest", nullptr};
  REQUIRE_EQ(armu_linux_exec(g.p, file.data(), file.size(), argv, argv + 1), ARMU_OK);
  const uint8_t name[16] = {2, 0, 0, 80, 192, 0, 2, 1};
  g.put(kBuf, name, sizeof name);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  // A table that ends inside a function pointer is no size of any version.
  const size_t ragged = sizeof(armu_host) - sizeof(void *) / 2;
  Edge part(ragged);
  memcpy(part.at, &g.table, ragged);
  const uint32_t ragged_size = (uint32_t) ragged;
  memcpy(part.at, &ragged_size, 4);
  cfg = config_of((const armu_host *) part.at);
  armu_linux *p = (armu_linux *) &g.host;
  CHECK_EQ(armu_linux_new(&cfg, &p), ARMU_ERR_SIZE);
  CHECK_EQ((uintptr_t) p, 0);
  // One that ends before statfs lacks a function that every version has.
  const size_t lacking = offsetof(armu_host, statfs);
  Edge shorter(lacking);
  memcpy(shorter.at, &g.table, lacking);
  const uint32_t short_size = (uint32_t) lacking;
  memcpy(shorter.at, &short_size, 4);
  cfg = config_of((const armu_host *) shorter.at);
  p = (armu_linux *) &g.host;
  CHECK_EQ(armu_linux_new(&cfg, &p), ARMU_ERR_ARG);
  CHECK_EQ((uintptr_t) p, 0);
}

TEST_CASE("a_longer_table_is_taken_and_its_later_functions_are_never_called") {
  Proc g;
  struct { armu_host known; void (*later[2])(void); } newer = {g.table, {abort, abort}};
  newer.known.size = sizeof newer;
  const armu_linux_config cfg = config_of(&newer.known);
  REQUIRE_EQ(armu_linux_new(&cfg, &g.p), ARMU_OK);
  Guest c;
  c.finish();
  const std::vector<uint8_t> file = elf_of(c.code);
  const char *argv[] = {"guest", nullptr};
  REQUIRE_EQ(armu_linux_exec(g.p, file.data(), file.size(), argv, argv + 1), ARMU_OK);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
}

// armu_linux_config.memory_bytes: a multiple of 65536 between the two limits, or 0. No block is asked for a value outside them.
TEST_CASE("the_memory_size_has_a_least_and_a_greatest_value_and_a_default") {
  Fake host;
  armu_host table = kTable;
  table.user = &host;
  armu_linux *p = (armu_linux *) &host;
  for (uint64_t bad : {(uint64_t) 12345, (uint64_t) 65536, ARMU_LINUX_MEMORY_BYTES_MIN - 65536, ARMU_LINUX_MEMORY_BYTES_MIN + 4096, ARMU_LINUX_MEMORY_BYTES_MAX + 65536,
                       (uint64_t) 1 << 63, ~(uint64_t) 0 & ~(uint64_t) 65535}) {
    armu_linux_config cfg = config_of(&table);
    cfg.memory_bytes = bad;
    CHECK_EQ(armu_linux_new(&cfg, &p), ARMU_ERR_ARG);
    CHECK_EQ((uintptr_t) p, 0);
  }
  CHECK_EQ(ARMU_LINUX_MEMORY_BYTES_DEFAULT, 64ull << 20);
  for (uint64_t good : {(uint64_t) 0, ARMU_LINUX_MEMORY_BYTES_MIN, ARMU_LINUX_MEMORY_BYTES_DEFAULT}) {
    armu_linux_config cfg = config_of(&table);
    cfg.memory_bytes = good;
    REQUIRE_EQ(armu_linux_new(&cfg, &p), ARMU_OK);
    armu_memory_run total = {};
    REQUIRE_EQ(armu_linux_memory_run(p, &total), ARMU_OK);
    CHECK_EQ(total.memory_bytes, good ? good : ARMU_LINUX_MEMORY_BYTES_DEFAULT);
    armu_linux_free(p);
  }
}

// On an error of armu_linux_exec the reason is there to read (linux.h): also for the errors of the caller.
TEST_CASE("a_second_exec_and_an_exec_without_a_file_name_their_reason") {
  Proc g;
  Guest c;
  c.finish();
  g.start(c);
  const std::vector<uint8_t> file = elf_of(c.code);
  const char *argv[] = {"guest", nullptr};
  CHECK_EQ(armu_linux_exec(g.p, file.data(), file.size(), argv, argv + 1), ARMU_ERR_STATE);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "armu_linux_exec: the run has its program already");
  CHECK_EQ(armu_linux_exec(g.p, nullptr, 0, argv, argv + 1), ARMU_ERR_ARG);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "armu_linux_exec: no file was given");
  CHECK_EQ(armu_linux_exec(nullptr, file.data(), file.size(), argv, argv + 1), ARMU_ERR_ARG);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);   // the program the run has is untouched
}

// The exceptions to "ARMU_OK or a negative code" that linux.h names: a length.
TEST_CASE("the_functions_that_return_something_else_than_a_code_return_a_code_for_a_null_handle") {
  armu_linux_outcome o = {};
  CHECK_EQ(armu_linux_step(nullptr, 0, &o), ARMU_ERR_ARG);
  Proc g;
  Guest c;
  c.finish();
  g.start(c);
  CHECK_EQ(armu_linux_step(g.p, 0, nullptr), ARMU_ERR_ARG);
  char name[8];
  size_t len = 99;
  CHECK_EQ(armu_linux_memory_mapping_name(nullptr, 0, 0, name, sizeof name, &len), ARMU_ERR_ARG);
  armu_memory_mapping stack = {};
  size_t total = 0;
  REQUIRE_EQ(armu_linux_memory_mappings(g.p, 0, 0, nullptr, 0, &total), ARMU_OK);
  REQUIRE_EQ(armu_linux_memory_mappings(g.p, 0, total - 1, &stack, 1, &total), ARMU_OK);
  CHECK_EQ(armu_linux_memory_mapping_name(g.p, 0, stack.start, name, 0, &len), ARMU_OK);
  CHECK_EQ(len, (size_t) 7);   // "[stack]"
}

// "Connections from outside": every failure is a negated ARMU_ERRNO_E* number, so that none is taken for a count or for a connection.
TEST_CASE("every_connection_function_fails_with_a_negated_errno") {
  char byte = 'x';
  CHECK_EQ(armu_linux_conn_open(nullptr, kPort), -ARMU_ERRNO_EINVAL);
  CHECK_EQ(armu_linux_conn_read(nullptr, 0, &byte, 1), -ARMU_ERRNO_EINVAL);
  CHECK_EQ(armu_linux_conn_write(nullptr, 0, &byte, 1), -ARMU_ERRNO_EINVAL);
  CHECK_EQ(armu_linux_conn_poll(nullptr, 0, ARMU_HOST_POLL_IN), -ARMU_ERRNO_EINVAL);
  CHECK_EQ(armu_linux_conn_shutdown(nullptr, 0, ARMU_HOST_SHUT_WR), -ARMU_ERRNO_EINVAL);
  CHECK_EQ(armu_linux_conn_close(nullptr, 0), -ARMU_ERRNO_EINVAL);
  Served g;
  Guest c = listening(1);
  c.sys(kAccept, {3, kName, kLength}, 19).sys(NR_read, {4, kIn, 16}, 20).finish();
  g.go(c);
  CHECK_EQ(armu_linux_conn_open(g.p, kPort + 7), -ARMU_ERRNO_ECONNREFUSED);   // nobody listens there
  const int32_t end = g.connect();
  CHECK_EQ(end, 0);
  CHECK_EQ(armu_linux_conn_read(g.p, end, &byte, 1), -ARMU_ERRNO_EAGAIN);         // the guest has written nothing: "not now"
  CHECK_EQ(armu_linux_conn_read(g.p, end, nullptr, 1), -ARMU_ERRNO_EINVAL);
  CHECK_EQ(armu_linux_conn_write(g.p, end, nullptr, 1), -ARMU_ERRNO_EINVAL);
  CHECK_EQ(armu_linux_conn_shutdown(g.p, end, 4), -ARMU_ERRNO_EINVAL);            // a value that is none of ARMU_HOST_SHUT_*
  for (int32_t closed : {end + 1, -1, 1024}) {
    CHECK_EQ(armu_linux_conn_read(g.p, closed, &byte, 1), -ARMU_ERRNO_EBADF);
    CHECK_EQ(armu_linux_conn_write(g.p, closed, &byte, 1), -ARMU_ERRNO_EBADF);
    CHECK_EQ(armu_linux_conn_poll(g.p, closed, ARMU_HOST_POLL_IN), -ARMU_ERRNO_EBADF);
    CHECK_EQ(armu_linux_conn_shutdown(g.p, closed, ARMU_HOST_SHUT_WR), -ARMU_ERRNO_EBADF);
    CHECK_EQ(armu_linux_conn_close(g.p, closed), -ARMU_ERRNO_EBADF);
  }
  CHECK_EQ(armu_linux_conn_shutdown(g.p, end, ARMU_HOST_SHUT_WR), 0);
  CHECK_EQ(armu_linux_conn_write(g.p, end, &byte, 1), -ARMU_ERRNO_EPIPE);         // after its own end of writing
  CHECK_EQ(armu_linux_conn_shutdown(g.p, end, ARMU_HOST_SHUT_RESET), 0);
  CHECK_EQ(armu_linux_conn_read(g.p, end, &byte, 1), -ARMU_ERRNO_ECONNRESET);
  CHECK_EQ(armu_linux_conn_write(g.p, end, &byte, 1), -ARMU_ERRNO_ECONNRESET);
  CHECK_EQ(armu_linux_conn_close(g.p, end), 0);
}

// A host function runs inside armu_linux_step, which holds the run: the layer refuses to be entered again from there, by a code, where it can tell.
TEST_CASE("a_host_function_that_calls_the_run_it_is_called_from_is_refused") {
  Proc g;
  Guest c;
  c.sys(NR_write, {2, kPath, 1}, 19).finish();
  g.start(c);
  g.put_str(kPath, "x");
  g.host.notify = g.p;
  g.host.reenter = true;
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 1);
  CHECK_EQ(g.host.reentered_run, ARMU_ERR_BUSY);
  CHECK_EQ(g.host.reentered_connect, -ARMU_ERRNO_EIO);
  CHECK_EQ(armu_linux_conn_open(g.p, 8080), -ARMU_ERRNO_ECONNREFUSED);   // between two calls of the run the function answers: nobody listens
}

// The other calls that act on the run (exec, after_restore, drop_code_cache, free) are refused from a host function too, and the run goes on as if the
// function had not tried: a free from there would take the run from under its own call.
namespace reentry {
armu_linux *run = nullptr;
int32_t exec = 0, restore = 0, drop = 0;
}  // namespace reentry

TEST_CASE("a_host_function_cannot_exec_restore_drop_the_cache_of_or_free_the_run_it_is_called_from") {
  Proc g;
  g.table.write = [](void *u, int32_t fd, const void *buf, size_t n) -> int32_t {
    if (fd != 2) return (int32_t) n;
    const char *argv[] = {"guest", nullptr};
    const uint8_t byte = 0;
    reentry::exec = armu_linux_exec(reentry::run, &byte, 1, argv, argv + 1);
    reentry::restore = armu_linux_after_restore(reentry::run);
    reentry::drop = armu_linux_drop_code_cache(reentry::run);
    armu_linux_free(reentry::run);   // refused: the run is used again below
    (void) u; (void) buf;
    return (int32_t) n;
  };
  Guest c;
  c.sys(NR_write, {2, kPath, 1}, 19).sys(NR_write, {2, kPath, 1}, 20).finish();
  g.start(c);
  g.put_str(kPath, "x");
  reentry::run = g.p;
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 1);
  CHECK_EQ(g.x(20), 1);
  CHECK_EQ(reentry::exec, ARMU_ERR_BUSY);
  CHECK_EQ(reentry::restore, ARMU_ERR_BUSY);
  CHECK_EQ(reentry::drop, ARMU_ERR_BUSY);
  CHECK_EQ(armu_linux_drop_code_cache(g.p), ARMU_OK);   // between two calls of the run they work
}

// A run that has ended takes no program: a success would be a program that never starts.
TEST_CASE("armu_linux_exec_after_the_run_has_ended_is_refused_with_a_message") {
  Proc g;
  Guest c;
  c.finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  const std::vector<uint8_t> file = elf_of(c.code);
  const char *argv[] = {"guest", nullptr};
  CHECK_EQ(armu_linux_exec(g.p, file.data(), file.size(), argv, argv + 1), ARMU_ERR_STATE);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "armu_linux_exec: the run has ended");
}

// armu_linux_exec and armu_linux_after_restore call the host too (random for AT_RANDOM, the clocks): a function called from them that runs, loads,
// restores or frees the same run is refused as from armu_linux_step, and the call that called it goes on.
namespace reentry_load {
armu_linux *run = nullptr;
bool armed = false;
int32_t run_result = 0, exec_result = 0, restore_result = 0, memory_result = 0;
void enter() {
  if (!armed) return;
  armed = false;
  armu_linux_outcome o = {};
  const char *argv[] = {"guest", nullptr};
  const uint8_t byte = 0;
  armu_memory_run totals = {};
  run_result = armu_linux_step(run, 0, &o);
  exec_result = armu_linux_exec(run, &byte, 1, argv, argv + 1);
  restore_result = armu_linux_after_restore(run);
  memory_result = armu_linux_memory_run(run, &totals);
  armu_linux_free(run);   // refused: the run is used again below
}
}  // namespace reentry_load

TEST_CASE("a_host_function_called_by_exec_or_after_restore_cannot_run_load_restore_or_free_the_run") {
  Proc g;
  g.table.random = [](void *, void *buf, size_t n) -> int32_t { memset(buf, 0xab, n); reentry_load::enter(); return 0; };
  g.table.clock = [](void *u, int32_t) -> int64_t { reentry_load::enter(); return fk(u).now_ns; };
  Guest c;
  c.sys(NR_write, {1, kPath, 2}, 19).finish();
  const armu_linux_config cfg = config_of(&g.table);
  REQUIRE_EQ(armu_linux_new(&cfg, &g.p), ARMU_OK);
  reentry_load::run = g.p;
  reentry_load::armed = true;
  const std::vector<uint8_t> file = elf_of(c.code);
  const char *argv[] = {"guest", nullptr};
  CHECK_EQ(armu_linux_exec(g.p, file.data(), file.size(), argv, argv + 1), ARMU_OK);
  CHECK_EQ(reentry_load::armed, false);
  CHECK_EQ(reentry_load::run_result, ARMU_ERR_BUSY);
  CHECK_EQ(reentry_load::exec_result, ARMU_ERR_BUSY);
  CHECK_EQ(reentry_load::restore_result, ARMU_ERR_BUSY);
  CHECK_EQ(reentry_load::memory_result, ARMU_ERR_BUSY);
  reentry_load::run_result = reentry_load::exec_result = reentry_load::restore_result = reentry_load::memory_result = 0;
  reentry_load::armed = true;
  CHECK_EQ(armu_linux_after_restore(g.p), ARMU_OK);
  CHECK_EQ(reentry_load::armed, false);
  CHECK_EQ(reentry_load::run_result, ARMU_ERR_BUSY);
  CHECK_EQ(reentry_load::exec_result, ARMU_ERR_BUSY);
  CHECK_EQ(reentry_load::restore_result, ARMU_ERR_BUSY);
  CHECK_EQ(reentry_load::memory_result, ARMU_ERR_BUSY);
  g.put_str(kPath, "ok");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(std::string(g.host.out.c_str()), "ok");
}

// armu_linux_free closes the files the processes hold, through the host: a close that frees or runs the run again is refused as from
// armu_linux_step, since the run is being taken apart under it.
namespace reentry_free {
armu_linux *run = nullptr;
int32_t run_result = 0;
}  // namespace reentry_free

TEST_CASE("a_host_close_called_by_armu_linux_free_cannot_run_or_free_the_run_again") {
  Proc g;
  g.table.close = [](void *u, int32_t fd) -> int32_t {
    fk(u).closed.push_back(fd);
    if (reentry_free::run) {
      armu_linux_outcome o = {};
      reentry_free::run_result = armu_linux_step(reentry_free::run, 0, &o);
      armu_linux_free(reentry_free::run);
    }
    return 0;
  };
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 19).finish();   // the file stays open to the end
  g.host.add("/f", false, "x");
  g.start(c);
  g.put_str(kPath, "/f");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 3);
  reentry_free::run = g.p;
  armu_linux_free(g.p);
  g.p = nullptr;
  reentry_free::run = nullptr;
  CHECK_EQ(reentry_free::run_result, ARMU_ERR_BUSY);
}

// The reports read the run, which armu_linux_step holds while a host function runs: from there they are refused, and the two readers of a single
// value answer as for a run that has nothing to say.
namespace reentry_report {
armu_linux *run = nullptr;
int32_t memory_run = 0, memory_process = 0, mappings = 0, name = 0, touch_totals = 0, touch_chain = 0;
std::string reason = "unset";
}  // namespace reentry_report

TEST_CASE("the_memory_and_first_touch_reports_are_refused_from_a_host_function") {
  Proc g;
  g.table.write = [](void *u, int32_t fd, const void *buf, size_t n) -> int32_t {
    if (fd != 2) return (int32_t) n;
    armu_linux *p = reentry_report::run;
    armu_memory_run r = {};
    armu_memory_process q = {};
    armu_memory_mapping m = {};
    armu_first_touch_totals t = {};
    armu_first_touch_chain ch = {};
    size_t total = 0;
    char text[8];
    uint64_t address = 0;
    reentry_report::memory_run = armu_linux_memory_run(p, &r);
    reentry_report::memory_process = armu_linux_memory_process(p, 0, &q);
    reentry_report::mappings = armu_linux_memory_mappings(p, 0, 0, &m, 1, &total);
    size_t len = 0;
    reentry_report::name = armu_linux_memory_mapping_name(p, 0, 0x400000, text, sizeof text, &len);
    reentry_report::touch_totals = armu_linux_first_touch_totals(p, &t);
    reentry_report::touch_chain = armu_linux_first_touch_chain(p, 0, &ch, &address, 1);
    reentry_report::reason = armu_linux_message(p);
    (void) u; (void) buf;
    return (int32_t) n;
  };
  Guest c;
  c.sys(NR_write, {2, kPath, 1}, 19).finish();
  g.start(c);
  g.put_str(kPath, "x");
  reentry_report::run = g.p;
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(reentry_report::memory_run, ARMU_ERR_BUSY);
  CHECK_EQ(reentry_report::memory_process, ARMU_ERR_BUSY);
  CHECK_EQ(reentry_report::mappings, ARMU_ERR_BUSY);
  CHECK_EQ(reentry_report::name, ARMU_ERR_BUSY);
  CHECK_EQ(reentry_report::touch_totals, ARMU_ERR_BUSY);
  CHECK_EQ(reentry_report::touch_chain, ARMU_ERR_BUSY);
  CHECK_EQ(std::string(reentry_report::reason.c_str()), "");
  armu_memory_run r = {};
  CHECK_EQ(armu_linux_memory_run(g.p, &r), ARMU_OK);   // between two calls of the run it answers
}

// The last member of the configuration ends where the structure does, so a member that a newer header adds makes the structure longer and an older
// library sees it; the structure begins with its size, which is how a library tells the version of its caller.
TEST_CASE("the_configuration_ends_with_its_last_member_and_begins_with_its_size") {
  CHECK_EQ(offsetof(armu_linux_config, reported_memory_bytes), 96 + 2 * sizeof(void *));
  CHECK_EQ(offsetof(armu_linux_config, monotonic_passthrough), offsetof(armu_linux_config, reported_memory_bytes) + 8);
  CHECK_EQ(sizeof(armu_linux_config), offsetof(armu_linux_config, monotonic_passthrough) + 8);
  CHECK_EQ(offsetof(armu_linux_config, size), 0);
  CHECK_EQ(offsetof(armu_linux_config, hostcall_region_size), 40);
  CHECK_EQ(offsetof(armu_linux_config, processors), 48);
  CHECK_EQ(offsetof(armu_linux_config, profile_period), 56);
  CHECK_EQ(offsetof(armu_linux_config, profile_limit), 64);
  CHECK_EQ(offsetof(armu_linux_config, direct_mmap), 72);
  CHECK_EQ(offsetof(armu_linux_config, host_devices), 80);
}

TEST_CASE("the_table_begins_with_its_size_and_a_reserved_word_that_must_be_zero") {
  CHECK_EQ(offsetof(armu_host, size), 0);
  Fake host;
  armu_host table = kTable;
  table.user = &host;
  table.reserved = 1;
  const armu_linux_config cfg = config_of(&table);
  armu_linux *p = (armu_linux *) &host;
  CHECK_EQ(armu_linux_new(&cfg, &p), ARMU_ERR_ARG);
  CHECK_EQ((uintptr_t) p, 0);
}

TEST_CASE("direct_mmap_is_validated_only_when_the_configuration_includes_it") {
  Proc g;
  auto cfg = config_of(&g.table);
  cfg.direct_mmap = 2;
  CHECK_EQ(armu_linux_new(&cfg, &g.p), ARMU_ERR_ARG);
  cfg.size = offsetof(armu_linux_config, direct_mmap);
  REQUIRE_EQ(armu_linux_new(&cfg, &g.p), ARMU_OK);
}

TEST_CASE("host_devices_is_validated_only_when_the_configuration_includes_it") {
  Proc g;
  g.table.ioctl = nullptr;
  auto cfg = config_of(&g.table);
  cfg.host_devices = 1;
  CHECK_EQ(armu_linux_new(&cfg, &g.p), ARMU_ERR_ARG);
  cfg.size = offsetof(armu_linux_config, host_devices);
  REQUIRE_EQ(armu_linux_new(&cfg, &g.p), ARMU_OK);
}

TEST_CASE("monotonic_passthrough_sets_the_origin_of_uptime_and_absolute_deadlines") {
  for (bool old : {true, false}) {
    Proc g;
    g.table.sleep = nullptr;
    g.table.clock = [](void *u, int32_t id) -> int64_t { return id == ARMU_HOST_CLOCK_REALTIME ? 100000000000ll : fk(u).now_ns; };
    auto cfg = config_of(&g.table);
    cfg.monotonic_passthrough = 2;
    CHECK_EQ(armu_linux_new(&cfg, &g.p), ARMU_ERR_ARG);
    cfg.monotonic_passthrough = 1;
    if (old) cfg.size = offsetof(armu_linux_config, monotonic_passthrough);
    REQUIRE_EQ(armu_linux_new(&cfg, &g.p), ARMU_OK);
    Guest c;
    c.sys(NR_clock_gettime, {1, kBuf})
        .sys(NR_clock_gettime, {7, kBuf + 16})
        .sys(NR_clock_gettime, {0, kBuf + 32})
        .sys(NR_sysinfo, {kBuf + 64})
        .sys(NR_openat, {kAtFdcwd, kPath, 0, 0})
        .sys(NR_read, {3, kBuf + 256, 64}, 19)
        .sys(NR_openat, {kAtFdcwd, kPath2, 0, 0})
        .sys(NR_read, {4, kBuf + 512, 1024}, 20)
        .sys(NR_timerfd_create, {1, 0})
        .sys(NR_timerfd_settime, {5, 1, kIov, 0}, 21)
        .sys(NR_timerfd_gettime, {5, kIov + 32}, 22)
        .sys(NR_clock_nanosleep, {7, 1, kIov + 16, 0})
        .finish();
    const auto file = elf_of(c.code);
    const char *argv[] = {"guest", nullptr};
    REQUIRE_EQ(armu_linux_exec(g.p, file.data(), file.size(), argv, argv + 1), ARMU_OK);
    g.put_str(kPath, "/proc/uptime");
    g.put_str(kPath2, "/proc/stat");
    const uint64_t spec[4] = {0, 0, 7, 0};
    g.put(kIov, spec, sizeof spec);
    REQUIRE_EQ(g.step(), ARMU_LINUX_WAIT);
    const uint64_t up = old ? 0 : 5;
    CHECK_EQ(g.get64(kBuf), up);
    CHECK_EQ(g.get64(kBuf + 16), up);
    CHECK_EQ(g.get64(kBuf + 32), 100);
    CHECK_EQ(g.get64(kBuf + 64), up);
    REQUIRE_GT(g.x(19), 0);
    REQUIRE_GT(g.x(20), 0);
    const auto uptime = g.get(kBuf + 256, g.x(19)), stat = g.get(kBuf + 512, g.x(20));
    CHECK_EQ(std::string(uptime.begin(), uptime.end()), old ? "0.00 0.00\n" : "5.00 5.00\n");
    CHECK_NE(std::string(stat.begin(), stat.end()).find(old ? "btime 100\n" : "btime 95\n"), std::string::npos);
    CHECK_EQ(g.x(21), 0);
    CHECK_EQ(g.x(22), 0);
    CHECK_EQ(g.get64(kIov + 48), 7 - up);
    CHECK_EQ(g.out.timeout_ns, (7 - up) * 1000000000ll);
  }
}

TEST_CASE("sysinfo_uses_only_the_reported_memory_included_in_the_configuration") {
  for (bool old : {true, false}) {
    Proc g;
    auto cfg = config_of(&g.table);
    cfg.reported_memory_bytes = 8ull << 30;
    if (old) cfg.size = offsetof(armu_linux_config, reported_memory_bytes);
    REQUIRE_EQ(armu_linux_new(&cfg, &g.p), ARMU_OK);
    Guest c;
    c.sys(NR_sysinfo, {kBuf}, 19).finish();
    const auto file = elf_of(c.code);
    const char *argv[] = {"guest", nullptr};
    REQUIRE_EQ(armu_linux_exec(g.p, file.data(), file.size(), argv, argv + 1), ARMU_OK);
    g.run();
    REQUIRE_EQ(g.x(19), 0);
    armu_memory_run report = {};
    REQUIRE_EQ(armu_linux_memory_run(g.p, &report), ARMU_OK);
    const uint64_t total = old ? kMemSize : cfg.reported_memory_bytes;
    CHECK_EQ(g.get64(kBuf + 32), total);
    CHECK_EQ(g.get64(kBuf + 40), total - report.held_bytes);
    CHECK_EQ(report.memory_bytes, kMemSize);
  }
}

TEST_CASE("the_initializers_set_the_size_and_leave_the_rest_zero") {
  armu_linux_config c = ARMU_LINUX_CONFIG_INIT;
  CHECK_EQ(c.size, sizeof c);
  CHECK_EQ(c.direct_mmap, 0);
  CHECK_EQ(c.reported_memory_bytes, 0);
  CHECK_EQ(c.monotonic_passthrough, 0);
  CHECK_EQ((uintptr_t) c.host, 0);
  armu_host h = ARMU_HOST_INIT;
  CHECK_EQ(h.size, sizeof h);
  CHECK_EQ((uintptr_t) h.read, 0);
}

// What armu_linux_exec returns for a file it will not load (linux.h): a malformed file, a well-formed one of a kind this build does not run, and an interpreter
// the host does not have each have a code of their own.
TEST_CASE("an_exec_of_bytes_that_are_no_elf_file_is_a_format_error") {
  Proc g;
  CHECK_EQ(g.exec_file(std::vector<uint8_t>(100, 'x')), ARMU_ERR_FORMAT);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "not an ELF file: bad magic");
}

TEST_CASE("an_exec_of_a_well_formed_file_of_another_machine_class_or_type_is_unimplemented") {
  Guest c;
  c.finish();
  const std::vector<uint8_t> whole = elf_of(c.code);
  const struct { size_t at, width; uint64_t value; const char *what; } cases[] = {
    {18, 2, 62, "x86-64"}, {4, 1, 1, "ELFCLASS32"}, {5, 1, 2, "big-endian"}, {16, 2, 1, "ET_REL"},
  };
  for (const auto &k : cases) {
    Proc g;
    std::vector<uint8_t> file = whole;
    memcpy(file.data() + k.at, &k.value, k.width);
    INFO(k.what);
    CHECK_EQ(g.exec_file(file), ARMU_ERR_UNIMPL);
  }
}

TEST_CASE("an_exec_whose_interpreter_the_host_does_not_have_is_a_host_error_that_names_the_interpreter") {
  Proc g;
  Guest c;
  c.finish();
  CHECK_EQ(g.exec_file(dyn_elf(c.code, "/lib/missing.so")), ARMU_ERR_HOST);
  CHECK_NE(std::string(armu_linux_message(g.p)).find("/lib/missing.so"), std::string::npos);
}

TEST_CASE("an_exec_whose_interpreter_is_a_malformed_elf_file_is_a_format_error") {
  Proc g;
  g.host.add("/lib", true);
  std::vector<uint8_t> interp = dyn_elf(tracer().code, nullptr);
  memset(interp.data() + 104, 0, 8);   // p_memsz 0: no loadable segment
  add_program(g, "/lib/ld.so", interp);
  Guest c;
  c.finish();
  CHECK_EQ(g.exec_file(dyn_elf(c.code, "/lib/ld.so")), ARMU_ERR_FORMAT);
}

// The flags of the table are the values Linux uses on arm64, so a host that passes them to a system call, or compares them with its own, needs no table of names.
TEST_CASE("the_flags_of_the_table_are_the_values_of_linux_for_arm64") {
  CHECK_EQ(ARMU_HOST_O_RDONLY, 0);
  CHECK_EQ(ARMU_HOST_O_WRONLY, 1);
  CHECK_EQ(ARMU_HOST_O_RDWR, 2);
  CHECK_EQ(ARMU_HOST_O_ACCMODE, 3);
  CHECK_EQ(ARMU_HOST_O_CREAT, 0100);
  CHECK_EQ(ARMU_HOST_O_EXCL, 0200);
  CHECK_EQ(ARMU_HOST_O_TRUNC, 01000);
  CHECK_EQ(ARMU_HOST_O_APPEND, 02000);
  CHECK_EQ(ARMU_HOST_O_DIRECTORY, 040000);
  CHECK_EQ(ARMU_HOST_O_NOFOLLOW, 0100000);
  CHECK_EQ(ARMU_HOST_AT_SYMLINK_NOFOLLOW, 0x100);
  CHECK_EQ(ARMU_HOST_AT_REMOVEDIR, 0x200);
  CHECK_EQ(ARMU_HOST_SHUT_RD, 0);
  CHECK_EQ(ARMU_HOST_SHUT_WR, 1);
  CHECK_EQ(ARMU_HOST_SHUT_RDWR, 2);
  CHECK_EQ(ARMU_HOST_SHUT_RESET, 3);
}
