// Guest threads on host threads: host threads that call armu_linux_worker_run run the guest code of the threads of a run, while armu_linux_step
// handles every system call and fault. The guest is tests/e2e/guest/threads.c, which the build compiles with the guest compiler. Under Emscripten
// the tests run on pthreads of a shared memory (armuser_linux_workers), and the build without one checks that no worker attaches.
#include <atomic>
#include <chrono>
#include <cstdlib>
#include <fstream>
#include <iterator>
#include <thread>
#include "../thread_wait.h"
#include "../linux_fixture.h"
#include "threads.h"

namespace {

// What the board of a run counted (armu_linux_test_board).
struct Counts {
  uint32_t attached = 0, most = 0;
  uint64_t slices = 0, beside = 0, again = 0;
};
Counts counts_of(const armu_linux *p) {
  Counts c;
  armu_linux_test_board(p, &c.attached, &c.slices, &c.most, &c.beside, &c.again);
  return c;
}

// Host threads in armu_linux_worker_run for as long as the fixture lives. It returns once all n are attached, so a step that follows has them.
// The stop waits for armu_linux_workers_attached to read 0, as an embedder that cannot join its workers does, and then joins them.
struct Workers {
  armu_linux *p;
  std::vector<std::thread> threads;
  std::vector<int32_t> results;
  Workers(armu_linux *run, size_t n) : p(run), results(n, -1) {
    for (size_t i = 0; i < n; i++) threads.emplace_back([this, i] { results[i] = armu_linux_worker_run(p); });
    wait_while([&] { return armu_linux_workers_attached(p) != n; });
  }
  ~Workers() { stop(); }
  void stop() {
    armu_linux_workers_stop(p);
    wait_while([&] { return armu_linux_workers_attached(p) != 0; });
    for (std::thread &t : threads)
      if (t.joinable()) t.join();
  }
};

}  // namespace

TEST_CASE("test_sched_getaffinity_reports_the_processors_of_the_configuration") {
  Proc g;
  armu_linux_config cfg = config_for(&g.table);
  cfg.processors = 4;
  REQUIRE_EQ(armu_linux_new(&cfg, &g.p), ARMU_OK);
  Guest c;
  c.sys(NR_sched_getaffinity, {0, 128, kBuf}, 19).finish();
  const std::vector<uint8_t> file = elf_of(c.code);
  const char *argv[] = {"guest", nullptr};
  REQUIRE_EQ(armu_linux_exec(g.p, file.data(), file.size(), argv, argv + 1), ARMU_OK);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 8);
  CHECK_EQ(g.get64(kBuf), 0xf);
}

TEST_CASE("test_a_configuration_of_more_than_64_processors_is_refused") {
  Fake host;
  armu_host table = kTable;
  table.user = &host;
  armu_linux_config cfg = config_for(&table);
  cfg.processors = 65;
  armu_linux *p = nullptr;
  CHECK_EQ(armu_linux_new(&cfg, &p), ARMU_ERR_ARG);
}

// A WebAssembly build without shared memory has no workers: armu_linux_worker_run answers ARMU_ERR_UNIMPL there, and nothing is attached (linux.h).
#if defined(__EMSCRIPTEN__) && !defined(__EMSCRIPTEN_SHARED_MEMORY__)
TEST_CASE("test_a_webassembly_build_without_shared_memory_attaches_no_worker") {
  Proc g;
  armu_linux_config cfg = config_for(&g.table);
  REQUIRE_EQ(armu_linux_new(&cfg, &g.p), ARMU_OK);
  CHECK_EQ(armu_linux_worker_run(g.p), ARMU_ERR_UNIMPL);
  armu_linux_workers_stop(g.p);
  CHECK_EQ(armu_linux_worker_run(g.p), ARMU_ERR_UNIMPL);
  CHECK_EQ(armu_linux_workers_attached(g.p), 0u);
}
#else
TEST_CASE("test_a_worker_retries_a_load_before_delivering_a_signal_after_a_file_fetch") {
  Proc g;
  constexpr uint64_t far = 16 * 4096;
  g.host.add("/data", false, std::string(far + 4096, 'a'));
  g.host.late.insert("/data");
  g.host.late_from = far;
  Guest c;
  c.sys(NR_openat, {~99ull, kPath, 0, 0});
  c.sys(NR_mmap, {0, far + 4096, 1, 1, 3, 0}, 19);
  c.raw({0x91404274u});  // add x20, x19, #0x10000
  const uint64_t load = c.here();
  c.raw({0x39400295u});  // ldrb w21, [x20]
  c.finish();
  g.start(c);
  g.put_str(kPath, "/data");
  Workers w(g.p, 1);
  REQUIRE_EQ(g.step(), ARMU_LINUX_FETCH);
  REQUIRE_EQ(g.p->st->pc, load);
  // The first touch must ask again before a new turn can deliver SIGTERM.
  REQUIRE_EQ(armu_linux_send_signal(g.p, 0, 0, 15), ARMU_OK);
  REQUIRE_EQ(g.step(), ARMU_LINUX_FETCH);
  CHECK_EQ(g.p->st->pc, load);
  const auto reads = g.host.file_reads;
  g.host.late.clear();
  CHECK_EQ(g.step(), ARMU_LINUX_SIGNAL);
  CHECK_EQ(g.out.signal, 15);
  CHECK_GT(g.host.file_reads, reads);
}

TEST_CASE("test_workers_attach_again_once_every_worker_has_returned_from_a_stop") {
  Proc g;
  armu_linux_config cfg = config_for(&g.table);
  REQUIRE_EQ(armu_linux_new(&cfg, &g.p), ARMU_OK);
  CHECK_EQ(armu_linux_workers_attached(nullptr), 0u);
  // A stop with no worker attached asks nothing of the workers that come after it.
  armu_linux_workers_stop(g.p);
  for (int round = 0; round < 3; round++) {
    CAPTURE(round);
    Workers w(g.p, 2);
    CHECK_EQ(armu_linux_workers_attached(g.p), 2u);
    w.stop();
    for (int32_t r : w.results) CHECK_EQ(r, ARMU_OK);
    CHECK_EQ(armu_linux_workers_attached(g.p), 0u);
  }
}

TEST_CASE("test_armu_linux_free_with_a_worker_attached_is_ignored") {
  Proc g;
  armu_linux_config cfg = config_for(&g.table);
  REQUIRE_EQ(armu_linux_new(&cfg, &g.p), ARMU_OK);
  Workers w(g.p, 1);
  armu_linux_free(g.p);
  // The run is still there, with its worker.
  CHECK_EQ(armu_linux_workers_attached(g.p), 1u);
  CHECK_EQ(counts_of(g.p).attached, 1u);
  w.stop();
  CHECK_EQ(w.results[0], ARMU_OK);
}

// The count holds only the threads already inside armu_linux_worker_run (linux.h, armu_linux_workers_attached): threads that come in late, some after
// a stop that found none attached, all return once the embedder stops again until each of its threads has returned, and then the run is freed.
TEST_CASE("test_threads_that_call_armu_linux_worker_run_late_return_to_stops_repeated_until_each_has_returned") {
  Proc g;
  armu_linux_config cfg = config_for(&g.table);
  REQUIRE_EQ(armu_linux_new(&cfg, &g.p), ARMU_OK);
  constexpr int kThreads = 4;
  Progress released, returned;
  std::vector<int32_t> results(kThreads, -1);
  std::vector<std::thread> threads;
  for (int i = 0; i < kThreads; i++)
    threads.emplace_back([&, i] {
      released.wait(i);
      results[i] = armu_linux_worker_run(g.p);
      returned.advance();
    });
  while (returned.load() != kThreads) {
    armu_linux_workers_stop(g.p);
    if (released.load() < kThreads - 1) released.advance();
    returned.wait_until(kThreads, std::chrono::steady_clock::now() + std::chrono::milliseconds(1));
  }
  CHECK_EQ(armu_linux_workers_attached(g.p), 0u);
  armu_linux_free(g.p);
  g.p = nullptr;
  for (std::thread &t : threads) t.join();
  // A call that came while a stop waited for the workers it asked is refused at once, and never attaches.
  for (int32_t r : results) CHECK((r == ARMU_OK || r == ARMU_ERR_STATE));
}
#endif

#ifdef ARMU_THREADS_GUEST

namespace {

// The cores the threads of a test share: ARMUSER_THREADS_CORES, to try a smaller machine on a larger one, else the host's count (0 when unknown).
// A check that depends on the workers and the stepping thread running at once is made only where they have a core each, as in test_threads.cpp.
int cores() {
  const char *v = std::getenv("ARMUSER_THREADS_CORES");
  return v != nullptr && *v != '\0' ? std::atoi(v) : int(std::thread::hardware_concurrency());
}

// What "threads compute" prints: the sum of each thread, and the CPU time of the process by the clock of the test's host, which does not move.
const char kComputed[] = "compute 30065456937504674 30063214671258683 30066306754395360 30066957148619156 cpu 0\n";

std::vector<uint8_t> threads_guest() {
  std::ifstream in(ARMU_THREADS_GUEST, std::ios::binary);
  REQUIRE(in.good());
  return std::vector<uint8_t>(std::istreambuf_iterator<char>(in), std::istreambuf_iterator<char>());
}

// A run of the guest with the arguments, told of 4 processors.
void start_guest(Proc &g, const std::vector<const char *> &args, uint64_t period = 0) {
  armu_linux_config cfg = config_for(&g.table);
  cfg.processors = 4;
  cfg.profile_period = period;
  REQUIRE_EQ(armu_linux_new(&cfg, &g.p), ARMU_OK);
  const std::vector<uint8_t> file = threads_guest();
  std::vector<const char *> argv = args;
  argv.push_back(nullptr);
  const char *envp[] = {nullptr};
  REQUIRE_EQ(armu_linux_exec(g.p, file.data(), file.size(), argv.data(), envp), ARMU_OK);
}

// Runs the guest with the arguments and n workers to its end, and returns what the board counted. took, if given, receives the wall time of the run.
Counts run_guest(Proc &g, const std::vector<const char *> &args, size_t n, std::chrono::duration<double> *took = nullptr) {
  start_guest(g, args);
  Workers w(g.p, n);
  const auto begun = std::chrono::steady_clock::now();
  g.run();
  if (took != nullptr) *took = std::chrono::steady_clock::now() - begun;
  w.stop();
  for (int32_t r : w.results) CHECK_EQ(r, ARMU_OK);
  return counts_of(g.p);
}

}  // namespace

TEST_CASE("test_four_threads_of_arithmetic_on_four_workers_compute_what_they_compute_alone") {
  std::chrono::duration<double> alone_took{}, on_workers_took{};
  Proc alone;
  CHECK_EQ(run_guest(alone, {"threads", "compute"}, 0, &alone_took).slices, 0u);
  CHECK_EQ(alone.result, ARMU_LINUX_EXIT);
  CHECK_EQ(alone.host.out, kComputed);
  Proc on_workers;
  const Counts c = run_guest(on_workers, {"threads", "compute"}, 4, &on_workers_took);
  CHECK_EQ(on_workers.result, ARMU_LINUX_EXIT);
  CHECK_EQ(on_workers.status, 0);
  CHECK_EQ(on_workers.host.out, kComputed);
  CHECK_GE(c.slices, 4u);
  MESSAGE("compute alone ", alone_took.count(), " s, on 4 workers ", on_workers_took.count(), " s: ", alone_took / on_workers_took, "x");
  if (5 <= cores()) {
    CHECK_GE(c.most, 2u);
  } else {
    skipped_for_cores = true;
  }
}

TEST_CASE("test_a_run_whose_workers_leave_and_come_back_between_steps_computes_what_it_computes_alone") {
  // Steps with four workers, steps with none, steps with two: the run goes on with whatever is attached.
  Proc g;
  start_guest(g, {"threads", "compute"});
  uint64_t slices = 0;
  for (size_t n : {size_t(4), size_t(0), size_t(2), size_t(0), size_t(4)}) {
    CAPTURE(n);
    Workers w(g.p, n);
    for (int i = 0; i < 10 && g.step(uint64_t(1) << 18) == ARMU_LINUX_YIELD; i++) {
    }
    w.stop();
    for (int32_t r : w.results) CHECK_EQ(r, ARMU_OK);
    const uint64_t now = counts_of(g.p).slices;
    if (n == 0) CHECK_EQ(now, slices);
    slices = now;
  }
  while (g.step(uint64_t(1) << 20) == ARMU_LINUX_YIELD) {
  }
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.host.out, kComputed);
  CHECK_GT(slices, 0u);
}

TEST_CASE("test_a_step_with_workers_is_charged_at_most_its_budget") {
  Proc g;
  start_guest(g, {"threads", "compute"});
  Workers w(g.p, 4);
  // Small steps, and steps that leave room for a slice on each worker: each is charged at most its budget, the cost of the last call it handled
  // and what the slices out at its end ran past what they were given, at most 1024 instructions each (armu_cpu_run).
  const uint64_t over = ARMU_LINUX_CALL_COST + 4 * 1024;
  for (uint64_t budget : {uint64_t(10000), uint64_t(5) << 20}) {
    CAPTURE(budget);
    for (int i = 0; i < 50; i++) {
      REQUIRE_EQ(g.step(budget), ARMU_LINUX_YIELD);
      CHECK_GT(armu_linux_charged(g.p), 0u);
      CHECK_LE(armu_linux_charged(g.p), budget + over);
    }
  }
  while (g.step(uint64_t(5) << 20) == ARMU_LINUX_YIELD) CHECK_LE(armu_linux_charged(g.p), (uint64_t(5) << 20) + over);
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.host.out, kComputed);
  if (5 <= cores()) CHECK_GE(counts_of(g.p).most, 2u);
  else skipped_for_cores = true;
}

TEST_CASE("test_the_parts_of_the_threads_guest_print_on_workers_what_they_print_alone") {
  Proc alone, on_workers;
  run_guest(alone, {"threads"}, 0);
  CHECK_GT(run_guest(on_workers, {"threads"}, 4).slices, 0u);
  CHECK_EQ(alone.result, ARMU_LINUX_EXIT);
  CHECK_EQ(on_workers.result, ARMU_LINUX_EXIT);
  CHECK_EQ(on_workers.status, 0);
  CHECK_EQ(on_workers.host.out, alone.host.out);
  CHECK_NE(alone.host.out.find("counter 80000 ids 1 2 3 4\n"), std::string::npos);
}

TEST_CASE("test_the_cpu_time_of_slices_on_workers_is_counted_by_the_host_clock") {
  // Each read of the clock moves it 1 us. A slice counts from the read at its hand-out to a later read at the take of its end, so at least 1 us,
  // and the run counts at most the time the clock moved on each of the 4 workers and the stepping thread.
  Proc g;
  g.host.step_ns = 1000;
  const int64_t begun = g.host.now_ns;
  const Counts c = run_guest(g, {"threads", "compute"}, 4);
  REQUIRE_EQ(g.result, ARMU_LINUX_EXIT);
  const size_t at = g.host.out.find(" cpu ");
  REQUIRE_NE(at, std::string::npos);
  const int64_t cpu = std::stoll(g.host.out.substr(at + 5));
  CHECK_GE(cpu, int64_t(c.slices) * 1000);
  CHECK_LE(cpu, 5 * (g.host.now_ns - begun));
}

TEST_CASE("test_calls_handled_beside_workers_run_while_other_slices_run") {
  // The threads of the count part take a mutex in turns: its futex wakes and the yields are handled while other workers go on.
  Proc g;
  const Counts c = run_guest(g, {"threads", "count"}, 4);
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_NE(g.host.out.find("counter 80000 ids 1 2 3 4\n"), std::string::npos);
  if (5 <= cores()) CHECK_GT(c.beside, 0u);
  else skipped_for_cores = true;
}

TEST_CASE("process_exit_names_the_leader_and_the_thread_that_took_the_signal") {
  static std::thread::id stepping;
  static int calls;
  for (int n : {0, 1, 4}) {
    for (bool leader_exits : {false, true}) {
      CAPTURE(n);
      CAPTURE(leader_exits);
      Proc g;
      calls = 0;
      stepping = std::this_thread::get_id();
      static armu_host_process_exit event;
      g.table.process_exit = [](void *, const armu_host_process_exit *e) {
        CHECK(std::this_thread::get_id() == stepping);
        REQUIRE_EQ(e->size, sizeof *e);
        event = *e;
        ++calls;
      };
      Guest c;
      c.sys(NR_prctl, {15, kPath});   // PR_SET_NAME
      thread(c, 19, kStacks).sys(NR_prctl, {15, kPath2});
      if (leader_exits) c.sys(NR_futex, {kBuf, kFutexWait, 0, 0});
      c.mov(9, 8);
      c.raw({ldr(0, 9, 0)}).parent();
      if (leader_exits) c.sys(NR_exit, {4});
      else c.spin();
      g.start(c);
      g.put_str(kPath, "leader");
      g.put_str(kPath2, "thread-123456789");
      Workers workers(g.p, n);
      if (leader_exits) {
        REQUIRE_EQ(armu_linux_set_wait_for_signal(g.p, 1), ARMU_OK);
        REQUIRE_EQ(g.step(), ARMU_LINUX_WAIT);
        CHECK_EQ(calls, 0);
        REQUIRE_EQ(armu_linux_send_signal(g.p, 0, 101, 11), ARMU_OK);
      }
      REQUIRE_EQ(g.step(), ARMU_LINUX_SIGNAL);
      CHECK_EQ(g.out.signal, 11);
      REQUIRE_EQ(calls, 1);
      CHECK_EQ(event.pid, 100);
      CHECK_EQ(event.tid, 101);
      CHECK_EQ(event.wstatus, 11);
      CHECK_EQ(event.signal_code, leader_exits ? -6 : 1);
      CHECK_EQ(event.fault_address, leader_exits ? 0 : 8);
      CHECK_EQ(event.sender_pid, 0);
      CHECK_EQ(event.sender_uid, 0);
      CHECK_EQ(std::string(event.comm), "leader");
      CHECK_EQ(std::string(event.thread_comm), "thread-12345678");
      if (n) CHECK_GT(counts_of(g.p).slices, 0u);
    }
  }
}

TEST_CASE("test_a_fault_in_a_thread_on_a_worker_ends_the_program_by_sigsegv") {
  Proc g;
  CHECK_GT(run_guest(g, {"threads", "crash"}, 2).slices, 0u);
  CHECK_EQ(g.result, ARMU_LINUX_SIGNAL);
  CHECK_EQ(g.out.signal, 11);
}

namespace {

constexpr uint64_t kLazy = 1ull << 40;   // MAP_FIXED in the range of the lazy areas

// A guest of two threads that each load from one page without memory, after a yield and a byte of their name: the thread writes "c", then the
// process writes "p". The process ends once the thread has loaded.
Guest lazy_page_guest() {
  constexpr uint32_t kLoad = 0xf9400281u;                      // ldr x1, [x20]
  Guest c;
  c.sys(NR_mmap, {kLazy, 4096, 3, 0x32, ~0ull, 0});            // PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_FIXED | MAP_ANONYMOUS
  c.mov(20, kLazy);
  c.fork(0, 0x10f00);                                          // a thread
  c.sys(NR_write, {1, kPath, 1}).sys(NR_sched_yield, {});
  c.raw({kLoad, 0x52800022u, 0xb9000a82u});                    // mov w2, #1; str w2, [x20, #8]
  c.sys(NR_exit, {0});
  c.parent();
  c.sys(NR_sched_yield, {}).sys(NR_write, {1, kPath2, 1});
  c.raw({kLoad, 0xb9400a82u, 0x34ffffe2u}).finish();           // until the thread has loaded: ldr w2, [x20, #8]; cbz w2, .-4
  return c;
}
void start_lazy_page_guest(Proc &g) {
  g.start(lazy_page_guest());
  g.put_str(kPath, "c");
  g.put_str(kPath2, "p");
}

}  // namespace

TEST_CASE("test_threads_on_workers_that_fault_on_one_page_without_memory_both_load_it") {
  constexpr uint64_t kSlice = 1ull << 20;                      // the most one slice is given (lib.rs, SLICE)
  Proc g;
  start_lazy_page_guest(g);
  // Without workers and in steps of one instruction, up to where each thread is at its load.
  while (g.host.out != "cp") REQUIRE_EQ(g.step(1), ARMU_LINUX_YIELD);
  Workers w(g.p, 2);
  // The budget is one slice and a part: each thread gets a slice, and the step waits for both ends, two faults, before it handles one.
  REQUIRE_EQ(g.step(kSlice + 1000), ARMU_LINUX_YIELD);
  g.run();
  w.stop();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.status, 0);
  CHECK_GE(counts_of(g.p).again, 1u);                          // both faulted before the page had memory
}

TEST_CASE("test_threads_on_workers_touch_a_page_without_memory") {
  Proc g;
  start_lazy_page_guest(g);
  Workers w(g.p, 2);
  g.run();
  w.stop();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.status, 0);
}

TEST_CASE("test_a_worker_returns_through_the_signal_frame_trampoline") {
  Guest c;
  // The test ELF has an executable stack. Return through a frame on a non-executable one.
  c.sys(NR_mmap, {kLazy, 65536, 3, 0x32, ~0ull, 0});
  c.raw({0x9140401fu});   // add sp, x0, #16, lsl #12
  c.sys(NR_rt_sigaction, {10, kBuf, 0, 8}).sys(NR_kill, {100, 10}).finish();
  const uint64_t action[4] = {c.here(), 0, 0, 0};
  store(c, 0, kRec);
  c.raw({kRet});
  Proc g;
  g.start(c);
  g.put(kBuf, action, sizeof action);
  Workers w(g.p, 1);
  REQUIRE_EQ(g.step(), ARMU_LINUX_EXIT);
  CHECK_EQ(g.get64(kRec), 10);
}

TEST_CASE("test_a_signal_from_outside_reaches_a_thread_that_ran_on_a_worker") {
  constexpr uint32_t kSigusr1 = 10;
  Proc g;
  start_guest(g, {"threads", "count"});
  Workers w(g.p, 2);
  for (int i = 0; i < 3; i++) REQUIRE_EQ(g.step(1), ARMU_LINUX_YIELD);
  CHECK_GT(counts_of(g.p).slices, 0u);
  REQUIRE_EQ(armu_linux_send_signal(g.p, 0, 0, kSigusr1), ARMU_OK);
  CHECK_EQ(g.step(1), ARMU_LINUX_SIGNAL);
  CHECK_EQ(g.out.signal, int32_t(kSigusr1));
  w.stop();
  for (int32_t r : w.results) CHECK_EQ(r, ARMU_OK);
}

TEST_CASE("test_a_directed_stop_freezes_siblings_on_workers") {
  for (int n : {1, 4}) {
    Proc g;
    start_guest(g, {"threads", "compute"}, n == 4 ? 10007 : 0);
    Workers w(g.p, n);
    REQUIRE_EQ(armu_linux_set_wait_for_signal(g.p, 1), ARMU_OK);
    do {
      REQUIRE_EQ(g.step(1 << 16), ARMU_LINUX_YIELD);
    } while (armu_linux_send_signal(g.p, 0, 103, 0) == ARMU_ERR_ARG);
    REQUIRE_EQ(armu_linux_send_signal(g.p, 0, 103, 19), ARMU_OK);
    REQUIRE_EQ(g.step(0), ARMU_LINUX_WAIT);
    const auto before = counts_of(g.p).slices;
    CHECK_GT(before, 0u);
    const auto output = g.host.out;
    REQUIRE_EQ(g.step(0), ARMU_LINUX_WAIT);
    CHECK_EQ(counts_of(g.p).slices, before);
    CHECK_EQ(g.host.out, output);
    REQUIRE_EQ(armu_linux_send_signal(g.p, 0, 0, 18), ARMU_OK);
    if (n == 4) {
      REQUIRE_EQ(armu_linux_send_signal(g.p, 0, 102, 9), ARMU_OK);
      CHECK_EQ(g.step(0), ARMU_LINUX_SIGNAL);
      CHECK_EQ(g.out.signal, 9);
    } else {
      CHECK_EQ(g.step(0), ARMU_LINUX_EXIT);
      CHECK_EQ(g.host.out, kComputed);
    }
  }
}

TEST_CASE("test_kill_overtakes_a_worker_exit_group_posted_before_a_job_stop") {
  for (bool kill : {false, true}) {
    Proc g;
    Guest c;
    c.fork(0, 0x10f00).sys(NR_exit, {0}).parent().sys(NR_exit_group, {42});
    g.start(c);
    REQUIRE_EQ(armu_linux_set_wait_for_signal(g.p, 1), ARMU_OK);
    REQUIRE_EQ(g.step(128), ARMU_LINUX_YIELD);  // clone
    Workers w(g.p, 1);
    // The branch and three instructions through svc exhaust the budget. The
    // worker has returned the parent's cpu but the sibling has the next turn.
    REQUIRE_EQ(g.step(4), ARMU_LINUX_YIELD);
    REQUIRE_EQ(g.p->st->pc, c.here());
    REQUIRE_EQ(g.x(8), NR_exit_group);
    REQUIRE_EQ(counts_of(g.p).slices, 1u);
    REQUIRE_EQ(armu_linux_send_signal(g.p, 0, 101, 19), ARMU_OK);
    REQUIRE_EQ(g.step(), ARMU_LINUX_WAIT);
    REQUIRE_EQ(g.p->st->pc, c.here());
    REQUIRE_EQ(counts_of(g.p).slices, 1u);
    REQUIRE_EQ(armu_linux_send_signal(g.p, 0, 0, 18), ARMU_OK);
    if (kill) REQUIRE_EQ(armu_linux_send_signal(g.p, 0, 100, 9), ARMU_OK);
    CHECK_EQ(g.step(), kill ? ARMU_LINUX_SIGNAL : ARMU_LINUX_EXIT);
    if (kill) CHECK_EQ(g.out.signal, 9);
    else CHECK_EQ(g.status, 42);
  }
}

TEST_CASE("test_a_worker_job_stops_and_a_kill_wins_over_continue") {
  Proc g;
  start_guest(g, {"threads", "count"});
  Workers w(g.p, 1);
  REQUIRE_EQ(armu_linux_set_wait_for_signal(g.p, 1), ARMU_OK);
  for (int i = 0; i < 3; i++) REQUIRE_EQ(g.step(1), ARMU_LINUX_YIELD);
  REQUIRE_EQ(armu_linux_send_signal(g.p, 0, 0, 19), ARMU_OK);
  REQUIRE_EQ(g.step(1), ARMU_LINUX_YIELD);
  const auto before = counts_of(g.p).slices;
  for (int i = 0; i < 2; i++) {
    REQUIRE_EQ(g.step(1), ARMU_LINUX_WAIT);
    CHECK_EQ(g.out.timeout_ns, -1);
    CHECK_EQ(armu_linux_charged(g.p), 0u);
    CHECK_EQ(counts_of(g.p).slices, before);
  }
  REQUIRE_EQ(armu_linux_send_signal(g.p, 0, 0, 9), ARMU_OK);
  REQUIRE_EQ(armu_linux_send_signal(g.p, 0, 0, 18), ARMU_OK);
  CHECK_EQ(g.step(1), ARMU_LINUX_SIGNAL);
  CHECK_EQ(g.out.signal, 9);
}

TEST_CASE("test_threads_that_all_wait_with_workers_attached_stop_as_a_deadlock") {
  Proc g;
  CHECK_GT(run_guest(g, {"threads", "deadlock"}, 2).slices, 0u);
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(g.out.reason, ARMU_STOP_DEADLOCK);
}

TEST_CASE("test_threads_stuck_in_a_call_that_runs_again_on_workers_stop_as_a_deadlock") {
  // Three threads in ppoll for nothing on two workers. The run settles within one step of 64K instructions, which the start of the guest and a
  // few rounds of turns take a small part of. A run that hands a thread in such a call to a worker turns while the call of another, handled with
  // the workers stopped, stops that slice before it reaches its own call, and is charged its steps whole.
  for (int round = 0; round < 20; round++) {
    CAPTURE(round);
    Proc g;
    start_guest(g, {"threads", "stuck"});
    Workers w(g.p, 2);
    g.step(uint64_t(1) << 16);
    w.stop();
    CHECK_EQ(g.result, ARMU_LINUX_STOP);
    CHECK_EQ(g.out.reason, ARMU_STOP_DEADLOCK);
  }
}

TEST_CASE("test_threads_stuck_in_a_call_that_runs_again_on_workers_stop_as_a_deadlock_in_a_step_without_a_budget") {
  Proc g;
  CHECK_GT(run_guest(g, {"threads", "stuck"}, 2).slices, 0u);
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(g.out.reason, ARMU_STOP_DEADLOCK);
}

TEST_CASE("test_steps_of_one_instruction_on_workers_are_each_charged_one_slice_or_one_call") {
  // A budget of 1 is less than any charge: each step ends after the first iteration it charges, a slice of one instruction (charged what it ran,
  // at most 1024 more) or a call, and the slice it handed out runs out before it returns.
  Proc g;
  start_guest(g, {"threads", "count"});
  Workers w(g.p, 4);
  for (int i = 0; i < 3000; i++) {
    CAPTURE(i);
    REQUIRE_EQ(g.step(1), ARMU_LINUX_YIELD);
    CHECK_GT(armu_linux_charged(g.p), 0u);
    CHECK_LE(armu_linux_charged(g.p), 1 + ARMU_LINUX_CALL_COST);
  }
  CHECK_GT(counts_of(g.p).slices, 0u);
}

TEST_CASE("test_a_slice_on_a_worker_is_charged_what_it_ran_past_what_it_was_given") {
  // A slice of one instruction runs on to the core's next check of its budget (armu_cpu_run), at most 1024 instructions more, and a step of
  // budget 1 that handed it out is charged all it ran: neither the slice it gave nor ARMU_LINUX_CALL_COST.
  Proc g;
  start_guest(g, {"threads", "compute"});
  Workers w(g.p, 4);
  int past = 0;
  for (int i = 0; i < 3000; i++) {
    CAPTURE(i);
    REQUIRE_EQ(g.step(1), ARMU_LINUX_YIELD);
    const uint64_t charged = armu_linux_charged(g.p);
    CHECK_LE(charged, 1 + 1024);
    if (charged > 1 && charged != ARMU_LINUX_CALL_COST) past++;
  }
  CHECK_GT(past, 0);
}

TEST_CASE("test_the_threads_of_a_run_on_a_worker_take_their_turns_in_the_same_order_with_a_profile") {
  Guest c;
  build_turns(c);
  const std::vector<uint8_t> file = elf_of(c.code, kWords);
  constexpr size_t kRoundInstructions = 2 * 2500 + 13;
  constexpr size_t kSlice = 1u << 20;
  constexpr size_t kRounds = 1000;
  std::string before_wait;
  size_t done = 0;
  for (size_t instructions = kSlice; instructions < kRounds * kRoundInstructions; instructions += kSlice) {
    const size_t rounds = instructions / kRoundInstructions;
    for (char id : {'0', '1', '2'}) before_wait.append(rounds - done, id);
    done = rounds;
  }
  before_wait.append(kRounds - done, '0');
  for (int profiled : {0, 1}) {
    CAPTURE(profiled);
    Proc g;
    armu_linux_config cfg = config_for(&g.table);
    cfg.profile_period = profiled ? 10007 : 0;
    REQUIRE_EQ(armu_linux_new(&cfg, &g.p), ARMU_OK);
    const char *argv[] = {"guest", nullptr};
    REQUIRE_EQ(armu_linux_exec(g.p, file.data(), file.size(), argv, argv + 1), ARMU_OK);
    // Handling the second clone can stop the first child at any instruction checkpoint on a worker.
    for (uint64_t i : {1u, 2u}) {
      REQUIRE_EQ(g.step(ARMU_LINUX_CALL_COST), ARMU_LINUX_YIELD);
      REQUIRE_NE(g.get32(kBuf + 8 * i), 0u);
    }
    Workers w(g.p, 1);
    g.run();
    w.stop();
    REQUIRE_EQ(g.result, ARMU_LINUX_EXIT);
    for (int32_t r : w.results) CHECK_EQ(r, ARMU_OK);
    CHECK_GT(counts_of(g.p).slices, profiled ? 100u : 0u);
    const auto &out = g.host.out;
    REQUIRE_EQ(out.size(), 3 * kRounds);
    CHECK_EQ(out.substr(0, before_wait.size()), before_wait);
    // The parent's futex wait can interrupt a child on the worker before its sibling exits.
    for (char id : {'0', '1', '2'}) CHECK_EQ(std::count(out.begin(), out.end(), id), kRounds);
  }
}

#endif
