#ifdef ARMUSER_A32_ASSEMBLY
#include "../linux_fixture.h"
#include "page_source.h"
#include "armuser/elf.h"
#include "armuser/mem.h"
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <iterator>
#include <memory>

namespace {
std::string contents(const std::filesystem::path &path) {
  std::ifstream in(path, std::ios::binary);
  REQUIRE_MESSAGE(in.good(), path.string());
  return {std::istreambuf_iterator<char>(in), {}};
}

void run_guest(const std::filesystem::path &path, const std::string &expected, bool foreign = false, const char *message = "", const char *mode = nullptr, bool frames = false, const std::string &expected_err = {}) {
  CAPTURE(path.string());
  Proc g;
  g.host.add("/", true);
  if (foreign) {
    g.host.in = "r";
    g.host.add("/link", false, "/foreign");
    g.host.files.at("/link").link = true;
    g.host.add("/big", false);
    g.host.files.at("/big").huge = 3ULL << 30;
    Guest native;
    const auto other = elf_of(native.finish().code);
    g.host.add("/foreign", false, {other.begin(), other.end()});
    g.host.files.at("/foreign").exec = true;
    if (mode && (*mode == 'y' || *mode == 'i')) {
      g.host.now_ns = (int64_t{1} << 31) * 1000000000;
      g.host.files.at("/foreign").time_ns = g.host.now_ns;
    }
  }
  auto cfg = config_for(&g.table, kMemSize);
  const bool park = frames && path.filename() == "thread";
  if (park) cfg.exact_budget = 1;
  REQUIRE_EQ(armu_linux_new(&cfg, &g.p), ARMU_OK);
  const char *argv[] = {"guest", mode ? mode : "one", mode ? nullptr : "two", nullptr};
  const char *envp[] = {"A32_TEST=yes", nullptr};
  if (path.filename() == "probe-process" || path.filename() == "process") {
    const auto child = contents(path.parent_path() / (path.filename() == "process" ? "time" : "probe-time"));
    g.host.add("/time", false, {child.begin(), child.end()});
    g.host.files.at("/time").exec = true;
  }
  const auto elf = contents(path);
  auto rc = armu_linux_exec(g.p, reinterpret_cast<const uint8_t *>(elf.data()), elf.size(), argv, envp);
  REQUIRE_MESSAGE(rc == ARMU_OK, armu_linux_message(g.p));
  // The parent has cloned its child and entered futex_wait. Both CPUs
  // must keep their own registers and TLS when their engine changes.
  if (park) REQUIRE_EQ(g.step(24), ARMU_LINUX_YIELD);
  SwapStore store;
  if (frames) {
    REQUIRE_EQ(change(g, store), ARMU_OK);
    CHECK_EQ(totals_of(g).resident_bytes, 0);
    REQUIRE_EQ(armu_linux_set_swap_out(g.p, SwapStore::take, &store), ARMU_OK);
    REQUIRE_EQ(armu_linux_set_resident_limit(g.p, 4096), ARMU_OK);
    store.fail = ARMU_HOST_FETCH_FIRST;
    REQUIRE_EQ(g.step(10000), ARMU_LINUX_FETCH);
    store.fail = 0;
  }
  if (foreign && !mode) {
    g.host.fetch_first = 1;
    g.step(200000000);
    REQUIRE_EQ(g.result, ARMU_LINUX_FETCH);
    REQUIRE_EQ(g.host.fetch_asked, 1);
    armu_fetch_request request{};
    size_t count = 0;
    REQUIRE_EQ(armu_linux_fetch_requests(g.p, 0, &request, 1, &count), ARMU_OK);
    REQUIRE_EQ(count, 1);
    CHECK_EQ(request.kind, ARMU_FETCH_FILE);
    CHECK_EQ(request.offset, 4);
    CHECK_EQ(request.size_bytes, 1);
  }
  g.step(200000000);
  INFO(std::string(armu_linux_message(g.p)));
  CAPTURE(g.host.out);
  REQUIRE_EQ(g.result, ARMU_LINUX_EXIT);
  REQUIRE_EQ(g.status, 0);
  CHECK_EQ(g.host.err, expected_err);
  CHECK_EQ(g.host.out, expected);
  if (frames) {
    CHECK_GT(store.asked, 0);
    CHECK_EQ(store.unknown, 0);
    CHECK_GT(totals_of(g).pages_evicted, 0);
    CHECK_LE(totals_of(g).resident_bytes, 4096);
  }
  if (*message) CHECK_EQ(std::string(armu_linux_message(g.p)), message);
}
// A program of tests/e2e/a32/outside that has printed "reading" and waits in read(0) on a standard input that stays open.
constexpr int64_t kInitialPid = 100;

struct Waiting {
  Proc g;
  Waiting(const char *program, const char *mode, const char *first = "reading\n", uint32_t uid = 0) {
    g.host.in_open = true;
    auto cfg = config_for(&g.table, kMemSize);
    cfg.uid = uid;
    REQUIRE_EQ(armu_linux_new(&cfg, &g.p), ARMU_OK);
    const auto elf = contents(std::filesystem::path(ARMUSER_A32_ASSEMBLY) / program);
    const char *argv[] = {program, mode, nullptr};
    const auto rc = armu_linux_exec(g.p, reinterpret_cast<const uint8_t *>(elf.data()), elf.size(), argv, nullptr);
    REQUIRE_MESSAGE(rc == ARMU_OK, armu_linux_message(g.p));
    REQUIRE_EQ(g.step(), ARMU_LINUX_WAIT);
    REQUIRE_EQ(g.host.out, first);
  }
  void signal(uint32_t sig) { REQUIRE_EQ(armu_linux_send_signal(g.p, 0, 0, sig), ARMU_OK); }
  void signal_thread(uint32_t sig) { REQUIRE_EQ(armu_linux_send_signal(g.p, 0, kInitialPid, sig), ARMU_OK); }
};
}

TEST_CASE("arm_eabi_probes") {
  if (const char *root = std::getenv("ARMUSER_A32_SYSCALL_GUESTS")) {
    for (const char *name : {"files", "time", "signals", "polling", "sockets", "process", "ipc"}) {
      const auto binary = std::filesystem::path(root) / name;
      REQUIRE_EQ(contents(binary.string() + ".status"), "0\n");
      run_guest(binary, contents(binary.string() + ".stdout"), false, "", nullptr, false, contents(binary.string() + ".stderr"));
    }
    return;
  }
  const auto dir = std::filesystem::path(ARMUSER_A32_ASSEMBLY);
  SUBCASE("polling") { run_guest(dir / "probe-polling", "select ENOSYS\npipe ready 1\nepoll 2 stride 16\nsignal and timer descriptors ok\n"); }
  SUBCASE("time") { run_guest(dir / "probe-time", "clocks ok invalid timer EINVAL\n"); }
  SUBCASE("sockets") { run_guest(dir / "probe-sockets", "ifreq 32 stream ABC mmsg 2\nudp names queue 221 92 3 refused\noptions kept and refused\n"); }
  SUBCASE("passing") { run_guest(dir / "probe-passing", "descriptors\ncredentials\n"); }
  SUBCASE("process") { run_guest(dir / "probe-process", "clocks ok invalid timer EINVAL\nclocks ok invalid timer EINVAL\nclone 37 vfork 42 fork exec 0\nget_tls ENOSYS\nids robust 12 random 4 tls 1234\n"); }
  SUBCASE("ipc") { run_guest(dir / "probe-ipc", "mq EBADF sem EINVAL\nqueues semaphore shared memory ok\n"); }
  SUBCASE("files") { run_guest(dir / "probe-files", "size 10\ngetrlimit ENOSYS\nstatfs limits ioctl ok\npaths utimes getdents ioctl ok\n"); }
  SUBCASE("signals") { run_guest(dir / "probe-signals", "ucontext 128 vfp 232 size 288 d0 123 456\nsigtimedwait sigqueueinfo ok\nswp swpb ok\n"); }
}

TEST_CASE("arm_eabi_datagram_and_sequenced_packet_sockets") {
  run_guest(std::filesystem::path(ARMUSER_A32_ASSEMBLY) / "probe-messages", "messages of 32 bits ok\n");
}

TEST_CASE("arm_eabi_signals") {
  run_guest(std::filesystem::path(ARMUSER_A32_ASSEMBLY) / "signals", "");
}

TEST_CASE("arm_eabi_assembly") {
  run_guest(std::filesystem::path(ARMUSER_A32_ASSEMBLY) / "thread", "");
  run_guest(std::filesystem::path(ARMUSER_A32_ASSEMBLY) / "hello", "Hello from A32!\n");
  run_guest(std::filesystem::path(ARMUSER_A32_ASSEMBLY) / "hello-low", "Hello from A32!\n");
  run_guest(std::filesystem::path(ARMUSER_A32_ASSEMBLY) / "thumb-hello", "Hello from Thumb!\n");
  run_guest(std::filesystem::path(ARMUSER_A32_ASSEMBLY) / "thumb-preload", "preload\n");
}

TEST_CASE("arm_eabi_mmap_hint_in_a_gap_of_the_image_does_not_stop_the_run") {
  run_guest(std::filesystem::path(ARMUSER_A32_ASSEMBLY) / "hint-gap", "");
}

TEST_CASE("arm_eabi_kuser_retries_a_missing_operand_before_a_pending_signal") {
  Proc g;
  auto cfg = config_for(&g.table, kMemSize);
  cfg.exact_budget = 1;
  REQUIRE_EQ(armu_linux_new(&cfg, &g.p), ARMU_OK);
  const auto elf = contents(std::filesystem::path(ARMUSER_A32_ASSEMBLY) / "hello");
  const char *argv[] = {"hello", nullptr};
  REQUIRE_EQ(armu_linux_exec(g.p, elf.data(), elf.size(), argv, nullptr), ARMU_OK);

  // Compare and replace argc on the initial stack. The helper itself lives on the vector page.
  armu_aarch32_state regs{};
  REQUIRE_EQ(armu_cpu_aarch32_state(g.p->cpu, &regs, 0), ARMU_OK);
  const auto addr = regs.r[13];
  regs.r[0] = 1;
  regs.r[1] = 42;
  regs.r[2] = addr;
  regs.r[15] = 0xffff0fc0;
  REQUIRE_EQ(armu_cpu_aarch32_state(g.p->cpu, &regs, 1), ARMU_OK);
  Store store;
  REQUIRE_EQ(change(g, store), ARMU_OK);
  // Bring in the vector page first so only the operand needs a fetch.
  uint32_t word = 0;
  size_t copied = 0;
  REQUIRE_EQ(armu_linux_mem_read(g.p, kInitialPid, regs.r[15], &word, sizeof word, &copied), ARMU_OK);
  REQUIRE_EQ(copied, sizeof word);
  REQUIRE_EQ(word, 0xef000001);
  store.fail = ARMU_HOST_FETCH_FIRST;
  REQUIRE_EQ(g.step(1), ARMU_LINUX_FETCH);
  REQUIRE_EQ(armu_cpu_aarch32_state(g.p->cpu, &regs, 0), ARMU_OK);
  CHECK_EQ(regs.r[15], 0xffff0fc0);
  CHECK_EQ(regs.r[0], 1);
  REQUIRE_EQ(armu_linux_send_signal(g.p, 0, 0, 10), ARMU_OK);
  store.fail = 0;
  REQUIRE_EQ(g.step(1), ARMU_LINUX_YIELD);
  REQUIRE_EQ(armu_linux_mem_read(g.p, kInitialPid, addr, &word, sizeof word, &copied), ARMU_OK);
  REQUIRE_EQ(copied, sizeof word);
  CHECK_EQ(word, 42);
  REQUIRE_EQ(g.step(), ARMU_LINUX_SIGNAL);
  CHECK_EQ(g.out.signal, 10);
}

TEST_CASE("arm_eabi_page_source") {
  const auto dir = std::filesystem::path(ARMUSER_A32_ASSEMBLY);
  SUBCASE("kuser and cross-class exec") {
    run_guest(dir / "linux-abi", "", true, "execve between ELF32 and ELF64 is unsupported", nullptr, true);
  }
  SUBCASE("threads") { run_guest(dir / "thread", "", false, "", nullptr, true); }
  SUBCASE("signals") { run_guest(dir / "signals", "", false, "", nullptr, true); }
  SUBCASE("fork and exec") { run_guest(dir / "probe-process", "clocks ok invalid timer EINVAL\nclocks ok invalid timer EINVAL\nclone 37 vfork 42 fork exec 0\nget_tls ENOSYS\nids robust 12 random 4 tls 1234\n", false, "", nullptr, true); }
}

// The expected lines are the rule of signal(7) and of the Arm ABI, not a recording: Linux passes si_signo, SI_USER (0) for kill and SI_TKILL (-6)
// for tgkill, and zero for the pid and uid of a sender outside the guest's pid namespace (pid_namespaces(7)); an interrupted svc leaves the pc after it (4 bytes in ARM state, 2 in Thumb) and a restart leaves it at the svc.
TEST_CASE("arm_eabi_signal_from_outside_gives_the_handler_a_siginfo_in_arm_state") {
  Waiting w("outside-arm", "info");
  w.signal(10);
  REQUIRE_EQ(w.g.step(), ARMU_LINUX_EXIT);
  CHECK_EQ(w.g.status, 0);
  CHECK_EQ(w.g.host.out, "reading\nhandler sig=10 code=0 pid=0 uid=0 thumb=0 pc=svc+4\nread EINTR\n");
}

TEST_CASE("arm_eabi_signal_from_outside_gives_the_handler_a_siginfo_in_thumb_state") {
  Waiting w("outside-thumb", "info");
  w.signal(10);
  REQUIRE_EQ(w.g.step(), ARMU_LINUX_EXIT);
  CHECK_EQ(w.g.status, 0);
  CHECK_EQ(w.g.host.out, "reading\nhandler sig=10 code=0 pid=0 uid=0 thumb=1 pc=svc+2\nread EINTR\n");
}

TEST_CASE("arm_eabi_signal_from_outside_without_siginfo_passes_only_the_number_in_arm_state") {
  Waiting w("outside-arm", "plain");
  w.signal(10);
  REQUIRE_EQ(w.g.step(), ARMU_LINUX_EXIT);
  CHECK_EQ(w.g.status, 0);
  CHECK_EQ(w.g.host.out, "reading\nhandler sig=10\nread EINTR\n");
}

TEST_CASE("arm_eabi_signal_from_outside_without_siginfo_passes_only_the_number_in_thumb_state") {
  Waiting w("outside-thumb", "plain");
  w.signal(10);
  REQUIRE_EQ(w.g.step(), ARMU_LINUX_EXIT);
  CHECK_EQ(w.g.status, 0);
  CHECK_EQ(w.g.host.out, "reading\nhandler sig=10\nread EINTR\n");
}

TEST_CASE("arm_eabi_signal_from_outside_restarts_the_read_with_sa_restart_in_arm_state") {
  Waiting w("outside-arm", "restart");
  w.signal(10);
  REQUIRE_EQ(w.g.step(), ARMU_LINUX_WAIT);
  CHECK_EQ(w.g.host.out, "reading\nhandler sig=10 code=0 pid=0 uid=0 thumb=0 pc=svc+0\n");
  w.g.host.in = "x";
  REQUIRE_EQ(w.g.step(), ARMU_LINUX_EXIT);
  CHECK_EQ(w.g.status, 0);
  CHECK_EQ(w.g.host.out, "reading\nhandler sig=10 code=0 pid=0 uid=0 thumb=0 pc=svc+0\nread 1\n");
}

TEST_CASE("arm_eabi_signal_from_outside_restarts_the_read_with_sa_restart_in_thumb_state") {
  Waiting w("outside-thumb", "restart");
  w.signal(10);
  REQUIRE_EQ(w.g.step(), ARMU_LINUX_WAIT);
  CHECK_EQ(w.g.host.out, "reading\nhandler sig=10 code=0 pid=0 uid=0 thumb=1 pc=svc+0\n");
  w.g.host.in = "x";
  REQUIRE_EQ(w.g.step(), ARMU_LINUX_EXIT);
  CHECK_EQ(w.g.status, 0);
  CHECK_EQ(w.g.host.out, "reading\nhandler sig=10 code=0 pid=0 uid=0 thumb=1 pc=svc+0\nread 1\n");
}

// The calls with a zero timeout and the mask of a 32-bit guest (ppoll_time64, pselect6_time64, epoll_pwait2) as do_poll, core_sys_select and ep_poll answer: the first two fail
// with EINTR when the mask lets a pending signal through, epoll_pwait2 answers 0 and leaves the signal pending, and each gives back the mask from before the call.
TEST_CASE("arm_eabi_a_mask_given_to_a_call_with_a_zero_timeout_lets_a_pending_signal_through_for_the_call_only") {
  for (const char *program : {"outside-arm", "outside-thumb"}) {
    Proc g;
    auto cfg = config_for(&g.table, kMemSize);
    REQUIRE_EQ(armu_linux_new(&cfg, &g.p), ARMU_OK);
    const auto elf = contents(std::filesystem::path(ARMUSER_A32_ASSEMBLY) / program);
    const char *argv[] = {program, "masks", nullptr};
    const auto rc = armu_linux_exec(g.p, reinterpret_cast<const uint8_t *>(elf.data()), elf.size(), argv, nullptr);
    REQUIRE_MESSAGE(rc == ARMU_OK, armu_linux_message(g.p));
    REQUIRE_EQ(g.step(), ARMU_LINUX_EXIT);
    CHECK_EQ(g.status, 0);
    CHECK_EQ(g.host.out,
             "handler sig=10\nppoll_time64 EINTR mask=512\nhandler sig=10\npselect6_time64 EINTR mask=512\nepoll_pwait2 0 mask=512\nhandler sig=10\n");
  }
}

TEST_CASE("arm_eabi_a_handler_without_sa_restorer_returns_in_arm_state") {
  Waiting w("outside-arm", "bare");
  w.signal(10);
  REQUIRE_EQ(w.g.step(), ARMU_LINUX_EXIT);
  CHECK_EQ(w.g.status, 0);
  CHECK_EQ(w.g.host.out, "reading\nhandler sig=10 code=0 pid=0 uid=0 thumb=0 pc=svc+4\nread EINTR\n");
}

TEST_CASE("arm_eabi_a_handler_without_sa_restorer_returns_in_thumb_state") {
  Waiting w("outside-thumb", "bare");
  w.signal(10);
  REQUIRE_EQ(w.g.step(), ARMU_LINUX_EXIT);
  CHECK_EQ(w.g.status, 0);
  CHECK_EQ(w.g.host.out, "reading\nhandler sig=10 code=0 pid=0 uid=0 thumb=1 pc=svc+2\nread EINTR\n");
}

TEST_CASE("arm_eabi_signal_to_a_thread_from_outside_has_si_tkill_in_arm_state") {
  Waiting w("outside-arm", "info");
  w.signal_thread(10);
  REQUIRE_EQ(w.g.step(), ARMU_LINUX_EXIT);
  CHECK_EQ(w.g.host.out, "reading\nhandler sig=10 code=-6 pid=0 uid=0 thumb=0 pc=svc+4\nread EINTR\n");
}

TEST_CASE("arm_eabi_signal_to_a_thread_from_outside_has_si_tkill_in_thumb_state") {
  Waiting w("outside-thumb", "info");
  w.signal_thread(10);
  REQUIRE_EQ(w.g.step(), ARMU_LINUX_EXIT);
  CHECK_EQ(w.g.host.out, "reading\nhandler sig=10 code=-6 pid=0 uid=0 thumb=1 pc=svc+2\nread EINTR\n");
}

TEST_CASE("arm_eabi_signal_from_the_guest_to_itself_gives_the_handler_its_pid_and_uid_in_arm_state") {
  Waiting w("outside-arm", "self", "reading\nself sig=10 code=0 pid=100 uid=1000\n", 1000);
}

TEST_CASE("arm_eabi_signal_from_the_guest_to_itself_gives_the_handler_its_pid_and_uid_in_thumb_state") {
  Waiting w("outside-thumb", "self", "reading\nself sig=10 code=0 pid=100 uid=1000\n", 1000);
}

TEST_CASE("arm_eabi_sigterm_from_outside_ends_a_guest_without_a_handler_in_arm_state") {
  Waiting w("outside-arm", "term");
  w.signal(15);
  REQUIRE_EQ(w.g.step(), ARMU_LINUX_SIGNAL);
  CHECK_EQ(w.g.out.signal, 15);
  CHECK_EQ(w.g.host.out, "reading\n");
}

TEST_CASE("arm_eabi_sigterm_from_outside_ends_a_guest_without_a_handler_in_thumb_state") {
  Waiting w("outside-thumb", "term");
  w.signal(15);
  REQUIRE_EQ(w.g.step(), ARMU_LINUX_SIGNAL);
  CHECK_EQ(w.g.out.signal, 15);
  CHECK_EQ(w.g.host.out, "reading\n");
}

// The signals that the recorder (tests/e2e/a32/syscalls/record.sh outside) sends from outside the pid namespace of the program, in its order, one after each wait. The first of a scenario
// of the table that has two goes to the process, the one of "read from tgkill" to the thread. A restarted read is given a byte after its signal, as the recorder writes it.
namespace {
struct Sent {
  uint32_t sig;
  bool thread;
};
struct Recorded {
  const char *run, *mode;
  std::vector<Sent> sent;
  const char *feed;
  bool reports_end;
};

std::string replay_outside(const std::filesystem::path &program, const Recorded &r) {
  Proc g;
  g.host.in_open = true;
  g.host.sleep_again = true;   // a host that sleeps moves its clock over a timed wait, which would end the timed calls before the signal
  auto cfg = config_for(&g.table, kMemSize);
  REQUIRE_EQ(armu_linux_new(&cfg, &g.p), ARMU_OK);
  REQUIRE_EQ(armu_linux_set_wait_for_signal(g.p, 1), ARMU_OK);
  const auto elf = contents(program);
  const char *argv[] = {"outside", r.mode, nullptr};
  const auto rc = armu_linux_exec(g.p, reinterpret_cast<const uint8_t *>(elf.data()), elf.size(), argv, nullptr);
  REQUIRE_MESSAGE(rc == ARMU_OK, armu_linux_message(g.p));
  INFO(std::string(armu_linux_message(g.p)));
  CAPTURE(g.host.out);
  const auto step = [&] {
    while (g.step() == ARMU_LINUX_YIELD) {}
    return g.result;
  };
  for (const auto &s : r.sent) {
    REQUIRE_EQ(step(), ARMU_LINUX_WAIT);
    REQUIRE_EQ(armu_linux_send_signal(g.p, 0, s.thread ? kInitialPid : 0, s.sig), ARMU_OK);
  }
  if (*r.feed) {
    REQUIRE_EQ(step(), ARMU_LINUX_WAIT);
    g.host.in = r.feed;
  }
  const auto last = step();
  REQUIRE((last == ARMU_LINUX_EXIT || last == ARMU_LINUX_SIGNAL));
  if (!r.reports_end) return g.host.out;
  return g.host.out + (last == ARMU_LINUX_EXIT ? "exit " + std::to_string(g.status) : "signal " + std::to_string(g.out.signal)) + "\n";
}

// In the order of the scenarios of the table: read, wait4 and futex twice (restarted and not), then futex with a timeout, ppoll, pselect6, nanosleep,
// clock_nanosleep, rt_sigsuspend, read from tgkill, and the reads with the signal blocked and with it ignored.
const std::vector<Sent> kTableSignals = {
    {10, false}, {12, false}, {10, false}, {10, false}, {12, false}, {10, false}, {10, false}, {12, false}, {10, false},
    {10, false}, {10, false}, {10, false}, {10, false}, {10, false}, {10, false}, {10, true},
    {10, false}, {12, false}, {10, false}, {12, false}};
}

// The recording of the kernel (record.sh): the program that ran there is the one that runs here, in ARM and in Thumb state, and every line has to match.
TEST_CASE("arm_eabi_signals_from_outside_match_the_recording") {
  const char *configured = std::getenv("ARMUSER_A32_OUTSIDE_GUESTS");
  const std::filesystem::path dir(configured ? configured : "");
  if (dir.empty()) {
    std::cout << "SKIP ARM EABI outside recording directory unspecified\n";
    return;
  }
  const std::vector<Recorded> runs = {
      {"table", "table", kTableSignals, "", true},
      {"info", "info", {{10, false}}, "", true},
      {"plain", "plain", {{10, false}}, "", true},
      {"restart", "restart", {{10, false}}, "x", true},
      {"bare", "bare", {{10, false}}, "", true},
      {"tkill", "info", {{10, true}}, "", true},
      {"term", "term", {{15, false}}, "", true},
      {"masks", "masks", {}, "", false}};
  for (const char *state : {"arm", "thumb"}) {
    for (const auto &r : runs) {
      const std::string name = std::string(state) + "-" + r.run;
      CAPTURE(name);
      REQUIRE_EQ(contents(dir / (name + ".status")), "0\n");
      REQUIRE_EQ(contents(dir / (name + ".stderr")), "");
      CHECK_EQ(replay_outside(dir / (std::string("outside-") + state), r),
               contents(dir / (name + ".stdout")));
    }
  }
}

TEST_CASE("arm_eabi_refuses_core_and_profiling") {
  const auto elf = contents(std::filesystem::path(ARMUSER_A32_ASSEMBLY) / "hello");
  for (int profile : {0, 1, 2, 3}) {
    Proc g;
    auto cfg = config_for(&g.table);
    cfg.hostcall_region_size = profile == 3 ? 0xf001 : 0;
    cfg.profile_period = profile == 1 ? 10 : 0;
    cfg.first_touch_frames = profile == 2 ? 1 : 0;
    REQUIRE_EQ(armu_linux_new(&cfg, &g.p), ARMU_OK);
    const char *args[] = {"/hello", nullptr};
    const auto exec = armu_linux_exec(g.p, elf.data(), elf.size(), args, nullptr);
    if (profile) {
      CHECK_EQ(exec, (profile == 3 ? ARMU_ERR_ARG : ARMU_ERR_UNIMPL));
      CHECK_NE(std::string(armu_linux_message(g.p)).find(profile == 3 ? "hostcall" : "profil"), std::string::npos);
      continue;
    }
    REQUIRE_EQ(exec, ARMU_OK);
    CHECK_EQ(armu_linux_worker_run(g.p), ARMU_ERR_UNIMPL);
    const auto maps = mappings_of(g.p, 0);
    const Map text = at(maps, 0x10000);
    REQUIRE_EQ(text.name, "/hello");
    uint32_t offset = 0;
    memcpy(&offset, elf.data() + 52 + 4, sizeof offset);
    CHECK_EQ(text.m.offset, offset & ~4095u);
    REQUIRE_NE(text.m.offset, 0);
    auto sink = [](void *u, uint64_t, const void *, size_t) -> int32_t { ++*static_cast<int *>(u); return ARMU_OK; };
    int calls = 0;
    uint64_t size = 17;
    CHECK_EQ(armu_linux_core_write(g.p, 100, sink, &calls, &size), ARMU_ERR_UNIMPL);
    CHECK_EQ(size, 17);
    CHECK_EQ(calls, 0);
    g.run();
    CHECK_EQ(g.host.out, "Hello from A32!\n");
  }
}

TEST_CASE("arm_eabi_dynamic_entry") {
  const auto dir = std::filesystem::path(ARMUSER_A32_ASSEMBLY);
  std::string program;
  SUBCASE("ET_EXEC") { program = contents(dir / "dynamic-exec"); }
  SUBCASE("ET_DYN") { program = contents(dir / "pie"); }
  const auto pie = contents(dir / "pie");
  Proc g;
  g.host.add("/", true);
  auto cfg = config_for(&g.table, kMemSize);
  REQUIRE_EQ(armu_linux_new(&cfg, &g.p), ARMU_OK);
  const char *argv[] = {"/pie", nullptr};
  auto start = [&]() { return armu_linux_exec(g.p, program.data(), program.size(), argv, nullptr); };
  REQUIRE_EQ(start(), ARMU_ERR_HOST);
  CHECK_NE(std::string(armu_linux_message(g.p)).find("/ld"), std::string::npos);
  g.host.add("/ld", false, pie);
  g.host.files.at("/ld").exec = true;
  REQUIRE_EQ(start(), ARMU_ERR_FORMAT);
  g.host.add("/ld", false, contents(dir / "loader"));
  g.host.files.at("/ld").exec = true;
  const uint32_t code[] = {0xe3a0002a, 0xe12fff1e};
  g.host.add("/lib.so", false, std::string(4096, 0) + std::string(reinterpret_cast<const char *>(code), sizeof code));
  REQUIRE_EQ(start(), ARMU_OK);
  g.run();
  INFO(std::string(armu_linux_message(g.p)));
  REQUIRE_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.status, 0);
  CHECK_EQ(g.host.out, "Hello from A32!\n");
}

TEST_CASE("arm_eabi_interpreter_refusal_precedes_exec") {
  const auto elf = contents(std::filesystem::path(ARMUSER_A32_ASSEMBLY) / "hello");
  auto dynamic = elf;
  // The linker script has one 32-byte program header and a page gap before text.
  REQUIRE_EQ(static_cast<unsigned char>(dynamic[44]), 1);
  dynamic[44] = 2;
  const uint32_t ph[] = {3, 116, 0, 0, 4, 4, 4, 1};
  memcpy(dynamic.data() + 84, ph, sizeof ph);
  memcpy(dynamic.data() + 116, "/ld", 4);
  Proc g;
  auto cfg = config_for(&g.table);
  REQUIRE_EQ(armu_linux_new(&cfg, &g.p), ARMU_OK);
  REQUIRE_EQ(armu_linux_exec(g.p, dynamic.data(), dynamic.size(), nullptr, nullptr), ARMU_ERR_UNIMPL);
  CHECK_NE(std::string(armu_linux_message(g.p)).find("PT_INTERP"), std::string::npos);
  dynamic[16] = 3; // ET_DYN with the same valid PT_INTERP
  CHECK_EQ(armu_linux_exec(g.p, dynamic.data(), dynamic.size(), nullptr, nullptr), ARMU_ERR_UNIMPL);
  dynamic[119] = 'x';
  CHECK_EQ(armu_linux_exec(g.p, dynamic.data(), dynamic.size(), nullptr, nullptr), ARMU_ERR_FORMAT);
  REQUIRE_EQ(armu_linux_exec(g.p, elf.data(), elf.size(), nullptr, nullptr), ARMU_OK);
  g.run();
  CHECK_EQ(g.host.out, "Hello from A32!\n");
}

TEST_CASE("arm_eabi_memory_permissions_and_lazy_faults") {
  const auto elf = contents(std::filesystem::path(ARMUSER_A32_ASSEMBLY) / "memory");
  for (bool framed : {false, true}) {
    CAPTURE(framed);
    for (const char *mode : {"stack", "heap", "read", "write", "1 page"}) {
      CAPTURE(mode);
      Proc g;
      auto cfg = config_for(&g.table, 4 << 20);
      REQUIRE_EQ(armu_linux_new(&cfg, &g.p), ARMU_OK);
      const char *args[] = {"memory", mode, nullptr};
      REQUIRE_EQ(armu_linux_exec(g.p, elf.data(), elf.size(), args, nullptr), ARMU_OK);
      Store store;
      if (framed) REQUIRE_EQ(change(g, store), ARMU_OK);
      g.run();
      if (*mode == '1') {
        REQUIRE_EQ(g.result, ARMU_LINUX_EXIT);
        const auto maps = mappings_of(g.p, 0);
        const auto area = std::find_if(maps.begin(), maps.end(), [](const Map &m) { return m.m.size_bytes == 8 << 20; });
        REQUIRE(area != maps.end());
        CHECK_EQ(area->m.rss_bytes, 4096);
      } else {
        REQUIRE_EQ(g.result, ARMU_LINUX_SIGNAL);
        CHECK_EQ(g.out.signal, *mode == 's' || *mode == 'h' ? 11 : 9);
      }
    }
  }
}

TEST_CASE("arm_eabi_syscall_limits") {
  for (const char *mode : {"fork", "map", "unmap", "protect", "remap", "vector", "child", "text-tid", "bad-tid"}) {
    SUBCASE(mode) {
      run_guest(std::filesystem::path(ARMUSER_A32_ASSEMBLY) / "limits", "", false, "", mode);
    }
  }
}

TEST_CASE("arm_eabi_counters_status_and_svc_immediates") {
  run_guest(std::filesystem::path(ARMUSER_A32_ASSEMBLY) / "system", "");
}

TEST_CASE("arm_eabi_unknown_syscall") {
  run_guest(std::filesystem::path(ARMUSER_A32_ASSEMBLY) / "unknown-call", "", false, "unsupported ARM EABI syscall 65535");
}

TEST_CASE("arm_eabi_syscall_boundaries") {
  for (const char *mode : {"range", "copyout", "link", "futex", "kernel lock", "open", "timer", "span", "mapping", "year 2038", "inode time", "numbers"}) {
    SUBCASE(mode) {
      run_guest(std::filesystem::path(ARMUSER_A32_ASSEMBLY) / "linux-abi", "", true, "", mode);
    }
  }
}

TEST_CASE("arm_eabi_layout_and_cross_class_exec") {
  run_guest(std::filesystem::path(ARMUSER_A32_ASSEMBLY) / "linux-abi", "", true, "execve between ELF32 and ELF64 is unsupported");
  Proc g;
  g.host.add("/foreign", false, contents(std::filesystem::path(ARMUSER_A32_ASSEMBLY) / "hello"));
  g.host.files.at("/foreign").exec = true;
  Guest native;
  g.start(native.sys(NR_execve, {kPath, 0, 0}, 19).finish());
  g.put_str(kPath, "/foreign");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -8);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "execve between ELF32 and ELF64 is unsupported");
}

TEST_CASE("arm_eabi_dynamic_recordings") {
  const char *configured = std::getenv("ARMUSER_A32_DYN_GUESTS");
  if (!configured || !*configured) {
    std::cout << "SKIP ARM EABI dynamic recordings directory unspecified\n";
    return;
  }
  const std::filesystem::path dir(configured);
  for (const std::string name : {"hello", "unwind", "math", "lookup", "auxv", "thread", "contention"}) {
    CAPTURE(name);
    Proc g;
    for (auto path : {"/", "/lib", "/lib/arm-linux-gnueabihf"}) g.host.add(path, true);
    std::ifstream objects(dir / (name + ".objects"));
    REQUIRE(objects.good());
    std::string path;
    while (std::getline(objects, path)) {
      REQUIRE((path == "/lib/ld-linux-armhf.so.3" || path.starts_with("/lib/arm-linux-gnueabihf/")));
      const auto file = std::filesystem::path(path).filename();
      REQUIRE((!file.empty() && file != "." && file != ".."));
      g.host.add(path, false, contents(dir / "lib" / file));
      g.host.files.at(path).exec = true;
    }
    const auto program = "./" + name;
    const auto elf = contents(dir / name);
    const char *argv[] = {program.c_str(), nullptr};
    const char *envp[] = {"LC_ALL=C", "LD_LIBRARY_PATH=/lib/arm-linux-gnueabihf", nullptr};
    auto cfg = config_for(&g.table);
    REQUIRE_EQ(armu_linux_new(&cfg, &g.p), ARMU_OK);
    const auto rc = armu_linux_exec(g.p, elf.data(), elf.size(), argv, envp);
    REQUIRE_MESSAGE(rc == ARMU_OK, armu_linux_message(g.p));
    g.step(200000000);
    INFO(std::string(armu_linux_message(g.p)));
    CAPTURE(g.host.err);
    REQUIRE_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(std::to_string(g.status) + "\n", contents(dir / (name + ".status")));
    CHECK_EQ(g.host.err, contents(dir / (name + ".objects")));
    auto expected = contents(dir / (name + ".stdout"));
    if (name == "auxv") {
      // Only the final capability words are CPU-specific. Require both
      // complete lines, including the bits absent on the emulated CPU.
      const std::string hardware = "AT_HWCAP=01f7b0d6 AT_HWCAP2=0000005f\n";
      REQUIRE(expected.ends_with(hardware));
      expected.replace(expected.size() - hardware.size(), hardware.size(), "AT_HWCAP=01c7b0d6 AT_HWCAP2=0000001f\n");
    }
    CHECK_EQ(g.host.out, expected);
  }
}

TEST_CASE("arm_eabi_pi_recordings") {
  const char *configured = std::getenv("ARMUSER_A32_GUESTS");
  const std::filesystem::path dir(configured ? configured : "");
  if (dir.empty()) {
    std::cout << "SKIP ARM EABI recordings directory unspecified\n";
    return;
  }
  for (const char *name : {"hello-arm", "hello-thumb", "work-arm", "work-thumb"}) {
    run_guest(dir / name, contents(dir / (std::string(name) + ".stdout")));
  }
}

TEST_CASE("arm_eabi_refuses_elf32_core") {
  auto elf = contents(std::filesystem::path(ARMUSER_A32_ASSEMBLY) / "hello");
  elf[16] = 4;
  Proc g;
  auto cfg = config_for(&g.table);
  REQUIRE_EQ(armu_linux_new(&cfg, &g.p), ARMU_OK);
  auto read = [](void *data, uint64_t off, void *dst, size_t n) -> int32_t {
    const auto &bytes = *static_cast<decltype(elf) *>(data);
    if (off > bytes.size() || n > bytes.size() - off) return ARMU_ERR_HOST;
    memcpy(dst, bytes.data() + off, n);
    return ARMU_OK;
  };
  CHECK_EQ(armu_linux_exec_core(g.p, elf.size(), read, &elf), ARMU_ERR_UNIMPL);
}

TEST_CASE("arm_eabi_standalone_elf_and_direct_map") {
  const auto elf = contents(std::filesystem::path(ARMUSER_A32_ASSEMBLY) / "hello");
  alignas(4096) uint8_t page[4096] = {};
  armu_engine *e = nullptr;
  REQUIRE_EQ(armu_engine_new_aarch32(&e), ARMU_OK);
  std::unique_ptr<armu_engine, decltype(&armu_engine_free)> engine(e, armu_engine_free);
  const uint64_t pc = 0x10000;
  REQUIRE_EQ(armu_mem_map_direct(e, pc, sizeof page, page, ARMU_PROT_R | ARMU_PROT_X), ARMU_OK);

  SUBCASE("the standalone ELF64 loader refuses the ARM executable") {
    armu_elf_image image{};
    image.entry = 77;
    char err[128] = {};
    CHECK_EQ(armu_elf_load(e, elf.data(), elf.size(), 0, &image, err, sizeof err), ARMU_ERR_UNIMPL);
    CHECK_EQ(image.entry, 77);
    CHECK_NE(err[0], 0);
  }

  SUBCASE("a stopped CPU sees a replaced instruction after invalidation") {
    uint64_t features = ~0ull;
    REQUIRE_EQ(armu_engine_features(e, &features, 1), ARMU_OK);
    CHECK_EQ(features, 0);
    armu_cpu *c = nullptr;
    REQUIRE_EQ(armu_cpu_new(e, &c), ARMU_OK);
    std::unique_ptr<armu_cpu, decltype(&armu_cpu_free)> cpu(c, armu_cpu_free);
    CHECK_EQ(armu_cpu_state_ptr(c), nullptr);
    // mov r0, #7 then svc #0
    const uint8_t code[] = {7, 0, 0xa0, 0xe3, 0, 0, 0, 0xef};
    memcpy(page, code, sizeof code);
    armu_aarch32_state regs{};
    regs.cpsr = 0x10;
    regs.r[15] = pc;
    REQUIRE_EQ(armu_cpu_aarch32_state(c, &regs, 1), ARMU_OK);
    armu_event ev{};
    armu_cpu_request_stop(c);
    REQUIRE_EQ(armu_cpu_run(c, 2, ARMU_RUN_EXACT, &ev), ARMU_OK);
    CHECK_EQ(ev.kind, ARMU_EV_YIELD);
    CHECK_EQ(ev.code, ARMU_YIELD_STOP_REQUEST);
    CHECK_EQ(ev.ran, 0);
    REQUIRE_EQ(armu_engine_set_breakpoints(e, &pc, 1), ARMU_OK);
    REQUIRE_EQ(armu_cpu_run(c, 2, ARMU_RUN_EXACT, &ev), ARMU_OK);
    CHECK_EQ(ev.kind, ARMU_EV_BREAKPOINT);
    CHECK_EQ(ev.ran, 0);
    REQUIRE_EQ(armu_engine_set_breakpoints(e, nullptr, 0), ARMU_OK);
    const auto run = [&](unsigned result) {
      REQUIRE_EQ(armu_cpu_run(c, 2, ARMU_RUN_EXACT, &ev), ARMU_OK);
      CHECK_EQ(ev.kind, ARMU_EV_SYSCALL);
      CHECK_EQ(ev.ran, 2);
      REQUIRE_EQ(armu_cpu_aarch32_state(c, &regs, 0), ARMU_OK);
      CHECK_EQ(regs.r[0], result);
      CHECK_EQ(regs.r[15], pc + 8);
    };
    run(7);
    page[0] = 42;
    REQUIRE_EQ(armu_code_invalidate(e, pc, 4), ARMU_OK);
    regs.r[15] = pc;
    REQUIRE_EQ(armu_cpu_aarch32_state(c, &regs, 1), ARMU_OK);
    run(42);

    regs.r[15] = pc + sizeof page;
    REQUIRE_EQ(armu_cpu_aarch32_state(c, &regs, 1), ARMU_OK);
    REQUIRE_EQ(armu_cpu_run(c, 1, ARMU_RUN_EXACT, &ev), ARMU_OK);
    CHECK_EQ(ev.kind, ARMU_EV_FAULT);
    CHECK_EQ(ev.code, ARMU_FAULT_FETCH);
    CHECK_EQ(ev.addr, pc + sizeof page);
    CHECK_EQ(ev.ran, 0);
  }
}

TEST_CASE("arm_eabi_hostcall") {
  Proc g;
  auto cfg = config_for(&g.table);
  cfg.hostcall_region_size = 8;
  REQUIRE_EQ(armu_linux_new(&cfg, &g.p), ARMU_OK);
  const auto elf = contents(std::filesystem::path(ARMUSER_A32_ASSEMBLY) / "hostcall");
  REQUIRE_EQ(armu_linux_exec(g.p, elf.data(), elf.size(), nullptr, nullptr), ARMU_OK);
  Store store;
  for (bool thumb : {false, true}) {
    g.step(10000);
    INFO(armu_linux_message(g.p));
    REQUIRE_EQ(g.result, ARMU_LINUX_HOSTCALL);
    armu_linux_hostcall_event e{};
    REQUIRE_EQ(armu_linux_hostcall(g.p, &e), ARMU_OK);
    CHECK_EQ(e.addr, ARMU_LINUX_HOSTCALL_REGION_LO32 + (thumb ? 4 : 2));
    auto *s = armu_linux_hostcall_state_ptr(g.p, e.tid);
    REQUIRE_NE(s, nullptr);
    CHECK_EQ(s->pc, s->x[14] & ~1ull);
    CHECK_EQ(s->pstate & 32, thumb ? 32 : 0);
    if (!thumb) {
      for (unsigned i = 0; i < 4; ++i) CHECK_EQ(s->x[i], i + 1);
      uint32_t fifth = 0;
      size_t n = 0;
      REQUIRE_EQ(armu_linux_mem_read(g.p, e.pid, s->sp, &fifth, sizeof fifth, &n), ARMU_OK);
      REQUIRE_EQ(n, sizeof fifth);
      CHECK_EQ(fifth, 5);
      s->x[0] = s->x[0] + s->x[1] + s->x[2] + s->x[3] + fifth;
      s->v[15][15] = 77;
    } else {
      CHECK_EQ(s->x[0], 15);
      CHECK_EQ(s->v[15][15], 77);
      REQUIRE_EQ(armu_linux_hostcall_hold(g.p, e.tid), ARMU_OK);
      s->x[0] = 42;
      g.step(10000);
      REQUIRE_EQ(g.result, ARMU_LINUX_WAIT);
      REQUIRE_EQ(armu_linux_set_page_source(g.p, nullptr, &store), ARMU_ERR_ARG);
      REQUIRE_EQ(armu_linux_hostcall_state_ptr(g.p, e.tid), s);
      REQUIRE_EQ(change(g, store), ARMU_OK);
      uint32_t version = 0;
      size_t copied = 0;
      REQUIRE_EQ(armu_linux_mem_read(g.p, e.pid, 0xffff0ffc, &version, sizeof version, &copied), ARMU_OK);
      CHECK_EQ(copied, sizeof version);
      CHECK_EQ(version, 5);
      REQUIRE_EQ(armu_linux_mem_write(g.p, e.pid, 0xffff0ffc, &version, sizeof version, &copied), ARMU_OK);
      CHECK_EQ(copied, 0);
      s = armu_linux_hostcall_state_ptr(g.p, e.tid);
      REQUIRE_NE(s, nullptr);
      CHECK_EQ(s->x[0], 42);
      REQUIRE_EQ(armu_linux_set_wait_for_signal(g.p, 1), ARMU_OK);
      REQUIRE_EQ(armu_linux_send_signal(g.p, 0, 0, 19), ARMU_OK);
      REQUIRE_EQ(g.step(), ARMU_LINUX_WAIT);
      REQUIRE_EQ(armu_linux_hostcall_resume(g.p, e.tid), ARMU_OK);
      CHECK_EQ(armu_linux_hostcall_state_ptr(g.p, e.tid), nullptr);
      REQUIRE_EQ(g.step(), ARMU_LINUX_WAIT);
      armu_aarch32_state regs{};
      REQUIRE_EQ(armu_cpu_aarch32_state(g.p->cpu, &regs, 0), ARMU_OK);
      CHECK_EQ(regs.r[0], 15);
      REQUIRE_EQ(armu_linux_send_signal(g.p, 0, 0, 18), ARMU_OK);
    }
  }
  g.step(10000);
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.status, 0);
}
#endif
