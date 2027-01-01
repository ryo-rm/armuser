// Tests of host calls (linux.h, "Host calls"): a thread that enters the hostcall region, the embedder's answer in its registers, a guest function
// the embedder starts, threads held while others run, signals, exits, fork, the budget, and guest memory by address.
#include "../linux_fixture.h"
#include "dynamic.h"
#include "memory.h"
#include "page_source.h"
#include "threads.h"

namespace {

// The out value of armu_linux_mem_read and armu_linux_mem_write: set to 99 before a call, which writes it only when it returns ARMU_OK.
size_t len = 99;

constexpr uint64_t kRegion = ARMU_LINUX_HOSTCALL_REGION_LO;
// What the addresses of the region mean in these tests: the embedder decides, the layer reads nothing there.
constexpr uint64_t kCall = 16, kReturn = 32, kNest = 48, kFromHandler = 64;
constexpr uint32_t kBlrX16 = 0xd63f0200u, kPushFrame = 0xa9bf7bfdu, kPopFrame = 0xa8c17bfdu;   // stp x29, x30, [sp, #-16]! and ldp x29, x30, [sp], #16

// A call of the address at `slot` of the region, as a compiler calls a function it knows by address.
void hostcall(Guest &c, uint64_t slot) {
  c.mov(16, kRegion + slot);
  c.raw({kBlrX16});
}

// A run with a hostcall region of one page.
struct HostcallProc : Proc {
  HostcallProc() { hostcall_region_size = 4096; }
  armu_linux_hostcall_event ev = {};
  // One step without a budget; the event when it ended in a host call.
  int32_t step(uint64_t budget = 0) {
    result = Proc::step(budget);
    if (result == ARMU_LINUX_HOSTCALL) REQUIRE_EQ(armu_linux_hostcall(p, &ev), ARMU_OK);
    return result;
  }
  // Steps of the budget until one ends for another reason than the budget.
  int32_t step_past_yields(uint64_t budget) {
    for (int i = 0; i < 100000 && step(budget) == ARMU_LINUX_YIELD; i++) {}
    return result;
  }
  armu_cpu_state *state(int64_t tid) { return armu_linux_hostcall_state_ptr(p, tid); }
  uint64_t held_bytes() {
    armu_memory_process m = {};
    REQUIRE_EQ(armu_linux_memory_process(p, 0, &m), ARMU_OK);
    return m.held_bytes;
  }
};

TEST_CASE("a_thread_that_enters_the_hostcall_region_ends_the_step_and_the_embedder_answers_in_its_registers") {
  HostcallProc g;
  Guest c;
  c.mov(0, 40);
  c.mov(1, 2);
  hostcall(c, kCall);
  const uint64_t after = c.here();
  c.raw({kMovX19X0}).finish();
  g.start(c);
  CHECK_EQ(g.step(), ARMU_LINUX_HOSTCALL);
  CHECK_EQ(g.out.kind, 7u);                // the kind of the outcome of a run that has a region, with the process of the event
  CHECK_EQ(g.out.pid, 100);
  CHECK_EQ(g.out.reason | (uint32_t) g.out.code | (uint32_t) g.out.signal | g.out.fetches | g.out.flags, 0);
  CHECK_EQ(g.ev.pid, 100);
  CHECK_EQ(g.ev.tid, 100);
  CHECK_EQ(g.ev.addr, kRegion + kCall);
  armu_cpu_state *st = g.state(100);
  CHECK_EQ(st == g.p->st, 1);              // the registers of the thread itself, not a copy
  CHECK_EQ(st->x[0], 40);
  CHECK_EQ(st->x[1], 2);
  CHECK_EQ(st->pc, after);                 // the core has returned already: pc is x30
  CHECK_EQ(g.state(101) == nullptr, 1);    // no such thread
  st->x[0] = 42;
  CHECK_EQ(g.step(), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 42);
  CHECK_EQ(g.state(100) == nullptr, 1);    // not parked any more
}

TEST_CASE("the_embedder_starts_a_guest_function_on_the_parked_thread_and_gets_the_event_of_its_return") {
  HostcallProc g;
  Guest c;
  hostcall(c, kCall);
  c.raw({kMovX19X0}).finish();
  const uint64_t twice = c.here();
  c.raw({0x8b000000u, kRet});              // add x0, x0, x0; ret
  g.start(c);
  CHECK_EQ(g.step(), ARMU_LINUX_HOSTCALL);
  armu_cpu_state *st = g.state(100);
  const uint64_t pc = st->pc, lr = st->x[30], sp = st->sp;
  st->x[0] = 21;
  st->pc = twice;
  st->x[30] = kRegion + kReturn;
  CHECK_EQ(g.step(), ARMU_LINUX_HOSTCALL);
  CHECK_EQ(g.ev.addr, kRegion + kReturn);
  CHECK_EQ(g.ev.tid, 100);
  st = g.state(100);
  CHECK_EQ(st->x[0], 42);
  CHECK_EQ(st->sp, sp);
  st->pc = pc;
  st->x[30] = lr;
  st->x[0] = 7;                            // the answer of the host call that was waiting meanwhile
  CHECK_EQ(g.step(), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 7);
}

// The embedder's side of a nested call: starts fn(arg) on the parked thread 100 and steps until it returns to kReturn. A host call of kNest that the
// function makes on the way is answered with 100 for an argument of 0, and otherwise with twice what fn returns for one less, which nests the next call
// inside the answer. What is kept for each unfinished call is on this stack. Returns x0, or ~0 if a step ended in something else.
uint64_t call_guest(HostcallProc &g, uint64_t fn, uint64_t arg) {
  armu_cpu_state *st = g.state(100);
  const uint64_t pc = st->pc, lr = st->x[30];
  st->x[0] = arg;
  st->pc = fn;
  st->x[30] = kRegion + kReturn;
  while (g.step() == ARMU_LINUX_HOSTCALL && g.ev.addr == kRegion + kNest) {
    const uint64_t n = g.state(100)->x[0];
    const uint64_t answer = n == 0 ? 100 : 2 * call_guest(g, fn, n - 1);
    g.state(100)->x[0] = answer;
  }
  if (g.result != ARMU_LINUX_HOSTCALL) return ~0ull;
  st = g.state(100);
  st->pc = pc;
  st->x[30] = lr;
  return st->x[0];
}

TEST_CASE("the_host_calls_the_guest_which_calls_the_host_three_deep_on_one_stack") {
  HostcallProc g;
  Guest c;
  hostcall(c, kCall);
  c.raw({kMovX19X0}).finish();
  const uint64_t plus_one = c.here();      // plus_one(n) = host(n) + 1
  c.raw({kPushFrame});
  hostcall(c, kNest);
  c.raw({0x91000400u, kPopFrame, kRet});   // add x0, x0, #1
  g.start(c);
  CHECK_EQ(g.step(), ARMU_LINUX_HOSTCALL);
  const armu_cpu_state parked = *g.state(100);
  // plus_one(2) = host(2) + 1 = 2 * plus_one(1) + 1 = 2 * (2 * plus_one(0) + 1) + 1 = 2 * (2 * 101 + 1) + 1
  CHECK_EQ(call_guest(g, plus_one, 2), 407);
  armu_cpu_state *st = g.state(100);
  CHECK_EQ(st->sp, parked.sp);
  CHECK_EQ(st->pc, parked.pc);
  CHECK_EQ(st->x[30], parked.x[30]);
  CHECK_EQ(memcmp(&st->x[19], &parked.x[19], 11 * 8), 0);   // x19 to x29 are the callee's to keep
  st->x[0] = 3;
  CHECK_EQ(g.step(), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 3);
}

TEST_CASE("a_second_thread_enters_the_region_while_the_first_is_held_and_each_is_answered") {
  HostcallProc g;
  Guest c;
  thread(c, 0, kStacks);
  c.mov(0, 2);
  hostcall(c, kCall);
  store(c, 0, kRec + 8);
  c.sys(NR_exit, {0});
  c.parent();
  c.mov(0, 1);
  hostcall(c, kCall);
  store(c, 0, kRec);
  c.finish();
  g.start(c);
  CHECK_EQ(g.step(), ARMU_LINUX_HOSTCALL);
  CHECK_EQ(g.ev.tid, 100);
  CHECK_EQ(g.state(100)->x[0], 1);
  CHECK_EQ(armu_linux_hostcall_hold(g.p, 100), ARMU_OK);
  CHECK_EQ(g.step(), ARMU_LINUX_HOSTCALL);              // the other thread runs meanwhile, and calls too
  CHECK_EQ(g.ev.tid, 101);
  CHECK_EQ(g.ev.pid, 100);
  CHECK_EQ(g.state(101)->x[0], 2);
  CHECK_EQ(g.state(100)->x[0], 1);                      // the first call is still there
  g.state(101)->x[0] = 22;
  CHECK_EQ(g.step(), ARMU_LINUX_WAIT);                  // the second thread went on and ended: what is left waits for the embedder, no deadlock
  CHECK_EQ(g.out.timeout_ns, -1);
  CHECK_EQ(g.get64(kRec + 8), 22);
  CHECK_EQ(g.step(100000), ARMU_LINUX_WAIT);            // nothing new: the same answer
  g.state(100)->x[0] = 11;
  CHECK_EQ(armu_linux_hostcall_resume(g.p, 100), ARMU_OK);
  CHECK_EQ(g.step(), ARMU_LINUX_EXIT);
  CHECK_EQ(g.get64(kRec), 11);
}

TEST_CASE("a_signal_for_a_parked_thread_is_delivered_when_it_goes_on_and_its_handler_calls_the_host_too") {
  HostcallProc g;
  Guest c;
  c.sys(NR_rt_sigaction, {10, kBuf + 0x100, 0, 8});
  thread(c, 0, kStacks);
  c.sys(NR_tgkill, {100, 100, 10});        // SIGUSR1 for the thread that is parked
  hostcall(c, kCall);                       // tells the test that it was sent
  c.sys(NR_exit, {0});
  c.parent();
  hostcall(c, kCall);
  const uint64_t after = c.here();
  c.raw({kMovX19X0}).finish();
  const uint64_t handler = c.here();
  c.raw({kPushFrame});
  hostcall(c, kFromHandler);
  store(c, 0, kRec);
  c.raw({kPopFrame, kRet});
  const std::vector<uint64_t> act = action(c, handler, 0);
  g.start(c);
  g.put(kBuf + 0x100, act.data(), 32);
  CHECK_EQ(g.step(), ARMU_LINUX_HOSTCALL);
  CHECK_EQ(armu_linux_hostcall_hold(g.p, 100), ARMU_OK);
  CHECK_EQ(g.step(), ARMU_LINUX_HOSTCALL);
  CHECK_EQ(g.ev.tid, 101);                 // the signal is sent, and the parked thread has not moved
  CHECK_EQ(g.state(100)->pc, after);
  g.state(100)->x[0] = 5;
  CHECK_EQ(armu_linux_hostcall_resume(g.p, 100), ARMU_OK);
  CHECK_EQ(g.step(), ARMU_LINUX_HOSTCALL); // the handler runs before the thread's next instruction, and calls the host itself
  CHECK_EQ(g.ev.tid, 100);
  CHECK_EQ(g.ev.addr, kRegion + kFromHandler);
  CHECK_EQ(g.x(19), 0);
  g.state(100)->x[0] = 9;
  CHECK_EQ(g.step(), ARMU_LINUX_EXIT);
  CHECK_EQ(g.get64(kRec), 9);
  CHECK_EQ(g.x(19), 5);                    // the answer of the first call came through the signal frame
}

TEST_CASE("a_held_thread_goes_away_with_its_process_when_another_thread_exits_the_group") {
  HostcallProc g;
  Guest c;
  thread(c, 0, kStacks);
  hostcall(c, kCall);
  c.spin();
  c.parent();
  hostcall(c, kCall);
  c.sys(NR_exit_group, {3});
  g.start(c);
  CHECK_EQ(g.step(), ARMU_LINUX_HOSTCALL);
  CHECK_EQ(armu_linux_hostcall_hold(g.p, 100), ARMU_OK);
  CHECK_EQ(g.step(), ARMU_LINUX_HOSTCALL);
  CHECK_EQ(g.ev.tid, 101);
  CHECK_EQ(armu_linux_hostcall_hold(g.p, 101), ARMU_OK);
  CHECK_EQ(armu_linux_hostcall_hold(g.p, 101), ARMU_OK);       // held already
  CHECK_EQ(armu_linux_hostcall_resume(g.p, 100), ARMU_OK);
  CHECK_EQ(g.step(), ARMU_LINUX_EXIT);
  CHECK_EQ(g.status, 3);
  CHECK_EQ(g.state(101) == nullptr, 1);
  CHECK_EQ(armu_linux_hostcall_resume(g.p, 101), ARMU_ERR_ARG);
  CHECK_EQ(armu_linux_hostcall_hold(g.p, 101), ARMU_ERR_ARG);
}

TEST_CASE("process_exit_reports_the_sender_when_a_child_is_held_in_a_host_call") {
  const struct { uint64_t sig; bool thread; } cases[] = {{9, false}, {15, false}, {9, true}, {15, true}};
  for (auto [sig, thread] : cases) {
    CAPTURE(sig);
    CAPTURE(thread);
    HostcallProc g;
    g.uid = 1234;
    static armu_host_process_exit child;
    child = {};
    g.table.process_exit = [](void *, const armu_host_process_exit *event) {
      if (event->pid == 101) child = *event;
    };
    Guest c;
    c.fork(19);
    hostcall(c, kCall);                       // the child parks and is never answered
    c.spin();
    c.parent();
    c.sys(NR_sched_yield, {});               // the child runs first, as far as its call
    if (thread) c.sys(NR_tgkill, {101, 101, sig});
    else c.sys(NR_kill, {101, sig});
    c.sys(NR_wait4, {101, kBuf + 0x100, 0, 0}, 20).finish();
    g.start(c);
    CHECK_EQ(g.step(), ARMU_LINUX_HOSTCALL);
    CHECK_EQ(g.ev.pid, 101);
    CHECK_EQ(armu_linux_hostcall_hold(g.p, 101), ARMU_OK);
    CHECK_EQ(g.step(), ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(20), 101);
    CHECK_EQ(g.get32(kBuf + 0x100), sig);
    CHECK_EQ(g.state(101) == nullptr, 1);
    CHECK_EQ(child.wstatus, sig);
    CHECK_EQ(child.tid, sig == 9 && !thread ? 0 : 101);
    CHECK_EQ(child.signal_code, thread ? -6 : 0);
    CHECK_EQ(child.sender_pid, 100);
    CHECK_EQ(child.sender_uid, 1234);
    CHECK_EQ(child.fault_address, 0);
  }
}

TEST_CASE("the_child_of_a_fork_has_the_region_and_its_calls_name_its_pid_and_its_memory") {
  HostcallProc g;
  Guest c;
  c.mov(10, 1);
  store(c, 10, kBuf);
  c.fork(19);
  c.mov(10, 2);
  store(c, 10, kBuf);
  c.mov(0, 7);
  hostcall(c, kCall);
  c.mov(8, NR_exit_group);
  c.raw({0xd4000001u});                    // svc #0: exit_group with the answer as the status
  c.parent();
  c.mov(0, 8);
  hostcall(c, kCall);
  c.raw({0xaa0003f4u});                    // mov x20, x0
  c.sys(NR_wait4, {~0ull, kBuf + 0x100, 0, 0}, 21).finish();
  g.start(c);
  CHECK_EQ(g.step(), ARMU_LINUX_HOSTCALL);
  CHECK_EQ(g.ev.pid, 100);
  CHECK_EQ(g.state(100)->x[0], 8);
  CHECK_EQ(armu_linux_hostcall_hold(g.p, 100), ARMU_OK);
  CHECK_EQ(g.step(), ARMU_LINUX_HOSTCALL);
  CHECK_EQ(g.ev.pid, 101);
  CHECK_EQ(g.ev.tid, 101);
  CHECK_EQ(g.ev.addr, kRegion + kCall);
  CHECK_EQ(g.state(101)->x[0], 7);
  uint64_t word = 0;
  len = 99;
  CHECK_EQ(armu_linux_mem_read(g.p, 100, kBuf, &word, 8, &len), ARMU_OK);
  CHECK_EQ(len, (size_t) 8);
  CHECK_EQ(word, 1);
  len = 99;
  CHECK_EQ(armu_linux_mem_read(g.p, 101, kBuf, &word, 8, &len), ARMU_OK);
  CHECK_EQ(len, (size_t) 8);
  CHECK_EQ(word, 2);
  g.state(101)->x[0] = 5;
  CHECK_EQ(g.step(), ARMU_LINUX_WAIT);     // the child exited with the answer; its parent is held
  len = 99;
  CHECK_EQ(armu_linux_mem_read(g.p, 101, kBuf, &word, 8, &len), ARMU_ERR_ARG);
  CHECK_EQ(len, (size_t) 99);
  g.state(100)->x[0] = 6;
  CHECK_EQ(armu_linux_hostcall_resume(g.p, 100), ARMU_OK);
  CHECK_EQ(g.step(), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), 6);
  CHECK_EQ(g.x(21), 101);
  CHECK_EQ(g.get32(kBuf + 0x100), 5 << 8);
}

TEST_CASE("the_program_of_an_execve_has_the_region") {
  HostcallProc g;
  Guest prog;
  prog.mov(0, 9);
  hostcall(prog, kCall);
  prog.raw({kMovX19X0}).finish();
  const std::vector<uint8_t> file = elf_of(prog.code);
  g.host.add("/", true);
  g.host.add("/prog", false, std::string(file.begin(), file.end()));
  g.host.files["/prog"].exec = true;
  Guest c;
  c.sys(NR_execve, {kPath, 0, 0}, 19).finish();
  g.start(c);
  g.put_str(kPath, "/prog");
  CHECK_EQ(g.step(), ARMU_LINUX_HOSTCALL);
  CHECK_EQ(g.ev.addr, kRegion + kCall);
  CHECK_EQ(g.state(100)->x[0], 9);
  g.state(100)->x[0] = 4;
  CHECK_EQ(g.step(), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 4);
}

// Linux gives the pid to the thread that calls execve, so the tid of a held first thread is used again by the program that follows.
TEST_CASE("an_execve_by_another_thread_gives_the_tid_of_the_held_first_thread_to_the_new_program") {
  HostcallProc g;
  Guest prog;
  prog.mov(0, 9);
  hostcall(prog, kCall);
  prog.raw({kMovX19X0}).finish();
  const std::vector<uint8_t> file = elf_of(prog.code);
  g.host.add("/", true);
  g.host.add("/prog", false, std::string(file.begin(), file.end()));
  g.host.files["/prog"].exec = true;
  Guest c;
  thread(c, 0, kStacks);
  c.sys(NR_execve, {kPath, 0, 0}, 19).finish();
  c.parent();
  c.mov(0, 5);
  hostcall(c, kCall);
  c.spin();
  g.start(c);
  g.put_str(kPath, "/prog");
  CHECK_EQ(g.step(), ARMU_LINUX_HOSTCALL);
  CHECK_EQ(g.ev.tid, 100);
  CHECK_EQ(g.state(100)->x[0], 5);
  CHECK_EQ(armu_linux_hostcall_hold(g.p, 100), ARMU_OK);
  CHECK_EQ(g.step(), ARMU_LINUX_HOSTCALL);   // the program of the execve, run by the thread that was 101
  CHECK_EQ(g.ev.pid, 100);
  CHECK_EQ(g.ev.tid, 100);
  CHECK_EQ(g.ev.addr, kRegion + kCall);
  CHECK_EQ(g.state(100)->x[0], 9);           // the registers of the new program, not those of the held thread
  g.state(100)->x[0] = 4;
  CHECK_EQ(g.step(), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 4);
}

TEST_CASE("a_restored_run_goes_on_from_its_parked_threads_to_the_same_result") {
  HostcallProc g;
  Guest c;
  thread(c, 0, kStacks);
  c.mov(0, 2);
  hostcall(c, kCall);
  store(c, 0, kRec + 8);
  c.sys(NR_exit, {0});
  c.parent();
  c.mov(0, 1);
  hostcall(c, kCall);
  store(c, 0, kRec);
  c.finish();
  g.start(c);
  CHECK_EQ(g.step(), ARMU_LINUX_HOSTCALL);
  CHECK_EQ(armu_linux_hostcall_hold(g.p, 100), ARMU_OK);
  CHECK_EQ(g.step(), ARMU_LINUX_HOSTCALL);
  CHECK_EQ(armu_linux_after_restore(g.p), ARMU_OK);     // one thread held, one reported and not answered yet
  armu_linux_hostcall_event ev = {};
  CHECK_EQ(armu_linux_hostcall(g.p, &ev), ARMU_OK);
  CHECK_EQ(ev.tid, 101);
  CHECK_EQ(g.state(100)->x[0], 1);
  g.state(101)->x[0] = 22;
  CHECK_EQ(g.step(), ARMU_LINUX_WAIT);
  g.state(100)->x[0] = 11;
  CHECK_EQ(armu_linux_hostcall_resume(g.p, 100), ARMU_OK);
  CHECK_EQ(g.step(), ARMU_LINUX_EXIT);
  CHECK_EQ(g.get64(kRec), 11);
  CHECK_EQ(g.get64(kRec + 8), 22);
}

// A loop of host calls, each with the count of the calls so far.
size_t counting_loop(Guest &c) {
  c.mov(19, 0);
  const size_t top = c.code.size();
  c.raw({0x91000673u, 0xaa1303e0u});       // add x19, x19, #1; mov x0, x19
  hostcall(c, kCall);
  back(c, top);
  return top;
}

TEST_CASE("every_host_call_is_reported_once_when_the_budget_cuts_the_steps_short") {
  HostcallProc g;
  Guest c;
  counting_loop(c);
  g.start(c);
  CHECK_EQ(g.step_past_yields(1), ARMU_LINUX_HOSTCALL);
  CHECK_EQ(g.state(100)->x[0], 1);
  CHECK_EQ(g.step_past_yields(1), ARMU_LINUX_HOSTCALL);
  CHECK_EQ(g.state(100)->x[0], 2);
  CHECK_EQ(g.step_past_yields(1), ARMU_LINUX_HOSTCALL);
  CHECK_EQ(g.state(100)->x[0], 3);
}

// The host calls a run answers at once until the word at addr is set, at most limit.
uint64_t calls_until_set(HostcallProc &g, uint64_t addr, uint64_t limit) {
  uint64_t calls = 0;
  while (calls < limit && g.get64(addr) == 0 && g.step() == ARMU_LINUX_HOSTCALL) calls++;
  return calls;
}

TEST_CASE("a_thread_that_calls_the_host_in_a_loop_loses_its_turn_as_one_that_makes_system_calls") {
  HostcallProc g;
  Guest c;
  thread(c, 0, kStacks);
  c.mov(10, 1);
  store(c, 10, kRec);
  c.sys(NR_exit, {0});
  c.parent();
  counting_loop(c);
  g.start(c);
  const uint64_t calls = calls_until_set(g, kRec, 100000);
  CHECK_EQ(g.get64(kRec), 1);              // the other thread has run
  CHECK_LE(calls, 256 + 1);                // a turn ends after 256 calls (CALLS_PER_TURN of crates/linux/src/lib.rs)
}

TEST_CASE("the_turns_of_a_held_thread_are_charged_so_a_step_with_a_budget_returns") {
  HostcallProc g;
  Guest c;
  thread(c, 0, kStacks);
  const size_t child = c.code.size();
  c.sys(NR_nanosleep, {kBuf, 0});
  back(c, child);
  c.parent();
  hostcall(c, kCall);
  c.finish();
  g.start(c);
  const uint64_t t[2] = {0, 1000};
  g.put(kBuf, t, 16);
  CHECK_EQ(g.step(), ARMU_LINUX_HOSTCALL);
  CHECK_EQ(armu_linux_hostcall_hold(g.p, 100), ARMU_OK);
  const uint64_t budget = 100000;
  CHECK_EQ(g.step(budget), ARMU_LINUX_YIELD);           // the host sleeps each time and the clock of the test stands still
  CHECK_LE(1000, g.host.slept_ns);
  CHECK_LE(g.host.slept_ns, 1000 * (budget / ARMU_LINUX_CALL_COST));   // each sleep had a charged turn of each thread before it
}

// A step that ends in a host call ran the guest first: an embedder that counts what a guest uses must learn what the step was charged, or a guest
// that computes and calls the host once per step would run far past the embedder's limit.
TEST_CASE("a_step_that_ends_in_a_host_call_reports_the_instructions_it_was_charged_for") {
  HostcallProc g;
  Guest c;
  c.mov(9, 200000);
  const size_t top = c.code.size();
  c.raw({0xf1000529u});                    // subs x9, x9, #1
  c.code.push_back(0x54000001u | (((uint32_t) (top - c.code.size()) & 0x7ffffu) << 5));   // b.ne top
  hostcall(c, kCall);
  c.finish();
  g.start(c);
  CHECK_EQ(armu_linux_charged(g.p), 0);   // no step yet
  CHECK_EQ(g.step(1u << 24), ARMU_LINUX_HOSTCALL);
  const uint64_t charged = armu_linux_charged(g.p);
  CHECK_LE(400000 + ARMU_LINUX_CALL_COST, charged);   // the loop ran 400000 instructions, and the host call costs what a system call does
  CHECK_LE(charged, 2 * 400000 + 1024 + ARMU_LINUX_CALL_COST);   // at most twice what ran, plus the first stretches (linux.h, armu_linux_step)
  CHECK_EQ(g.step(), ARMU_LINUX_EXIT);
  CHECK_EQ(armu_linux_charged(nullptr), 0);
}

TEST_CASE("a_run_without_a_region_faults_at_its_addresses_as_before") {
  Proc g;
  Guest c;
  hostcall(c, kCall);
  c.finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_SIGNAL);
  CHECK_EQ(g.out.signal, 11);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "the program was killed by signal 11 (instruction fetch outside mapped memory at pc 0x800000000010)");
  armu_linux_hostcall_event ev = {};
  CHECK_EQ(armu_linux_hostcall(g.p, &ev), ARMU_ERR_ARG);
  CHECK_EQ(armu_linux_hostcall_state_ptr(g.p, 100) == nullptr, 1);
}

TEST_CASE("the_region_ends_at_its_size_and_a_size_past_the_address_space_is_refused") {
  HostcallProc g;
  Guest c;
  hostcall(c, 4096);                       // the first address after a region of one page
  c.finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_SIGNAL);
  CHECK_EQ(g.out.signal, 11);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "the program was killed by signal 11 (instruction fetch outside mapped memory at pc 0x800000001000)");
  Proc h;
  armu_linux *p = nullptr;
  armu_linux_config most = config_for(&h.table);
  most.hostcall_region_size = 1ull << 47;
  CHECK_EQ(armu_linux_new(&most, &p), ARMU_OK);
  armu_linux_free(p);
  armu_linux_config more = config_for(&h.table);
  more.hostcall_region_size = (1ull << 47) + 1;
  CHECK_EQ(armu_linux_new(&more, &p), ARMU_ERR_ARG);
}

TEST_CASE("guest_memory_is_copied_by_address_and_a_short_count_tells_where_it_ends") {
  HostcallProc g;
  Guest c;
  c.sys(NR_mmap, {0, 2 << 20, 3, 0x22, ~0ull, 0}, 19);   // 2 MiB, private and anonymous: a lazy area
  hostcall(c, kCall);
  c.raw({ldr(20, 19, 4088)}).finish();
  g.start(c);
  CHECK_EQ(g.step(), ARMU_LINUX_HOSTCALL);
  const uint64_t area = g.state(100)->x[19], held = g.held_bytes();
  uint8_t in[16], out[16];
  memset(in, 0xff, sizeof in);
  len = 99;
  CHECK_EQ(armu_linux_mem_read(g.p, 100, area + 100, in, 16, &len), ARMU_OK);
  CHECK_EQ(len, (size_t) 16);
  CHECK_EQ(std::count(in, in + 16, 0), 16);                          // never touched: zeros
  CHECK_EQ(g.held_bytes(), held);                                    // and still not touched
  for (int i = 0; i < 16; i++) out[i] = (uint8_t) (i + 1);
  len = 99;
  CHECK_EQ(armu_linux_mem_write(g.p, 100, area + 4088, out, 16, &len), ARMU_OK);   // over the end of a page
  CHECK_EQ(len, (size_t) 16);
  CHECK_EQ(g.held_bytes(), held + 2 * 4096);
  len = 99;
  CHECK_EQ(armu_linux_mem_read(g.p, 100, area + 4088, in, 16, &len), ARMU_OK);
  CHECK_EQ(len, (size_t) 16);
  CHECK_EQ(memcmp(in, out, 16), 0);
  len = 99;
  CHECK_EQ(armu_linux_mem_write(g.p, 100, area + (2 << 20) - 8, out, 16, &len), ARMU_OK);   // the area ends after 8 bytes
  CHECK_EQ(len, (size_t) 8);
  len = 99;
  CHECK_EQ(armu_linux_mem_read(g.p, 100, area + (2 << 20) - 8, in, 16, &len), ARMU_OK);
  CHECK_EQ(len, (size_t) 8);
  len = 99;
  CHECK_EQ(armu_linux_mem_read(g.p, 100, kTop - 4, in, 16, &len), ARMU_OK);      // and so does the direct region
  CHECK_EQ(len, (size_t) 4);
  len = 99;
  CHECK_EQ(armu_linux_mem_read(g.p, 100, 0x1000, in, 16, &len), ARMU_OK);        // below the first guest address
  CHECK_EQ(len, (size_t) 0);
  len = 99;
  CHECK_EQ(armu_linux_mem_read(g.p, 100, ~0ull - 3, in, 16, &len), ARMU_OK);     // no sum wraps
  CHECK_EQ(len, (size_t) 0);
  len = 99;
  CHECK_EQ(armu_linux_mem_read(g.p, 100, area, in, 0, &len), ARMU_OK);
  CHECK_EQ(len, (size_t) 0);
  len = 99;
  CHECK_EQ(armu_linux_mem_read(g.p, 999, area, in, 16, &len), ARMU_ERR_ARG);
  CHECK_EQ(len, (size_t) 99);
  len = 99;
  CHECK_EQ(armu_linux_mem_write(g.p, 999, area, out, 16, &len), ARMU_ERR_ARG);
  CHECK_EQ(len, (size_t) 99);
  len = 99;
  CHECK_EQ(armu_linux_mem_read(g.p, 100, area, nullptr, 16, &len), ARMU_ERR_ARG);
  CHECK_EQ(len, (size_t) 99);
  CHECK_EQ(g.step(), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), 0x0807060504030201ull);                          // the guest reads what was written
}

TEST_CASE("a_write_that_needs_more_pages_than_the_process_may_hold_stops_short_and_kills_nothing") {
  HostcallProc g;
  Guest c;
  c.sys(NR_mmap, {0, 2 * kSmallMem, 3, 0x22, ~0ull, 0}, 19);   // a lazy area twice the memory of the process
  hostcall(c, kCall);
  c.finish();
  g.start(c, kSmallMem);
  CHECK_EQ(g.step(), ARMU_LINUX_HOSTCALL);
  const uint64_t area = g.state(100)->x[19];
  std::vector<uint8_t> ones(2 * kSmallMem, 1);
  len = 99;
  CHECK_EQ(armu_linux_mem_write(g.p, 100, area, ones.data(), ones.size(), &len), ARMU_OK);
  CHECK_LE(4096, len);
  CHECK_LE(len, (size_t) kSmallMem);
  CHECK_EQ(len % 4096, (size_t) 0);                                         // it stopped at a page
  CHECK_EQ(g.step(), ARMU_LINUX_EXIT);                               // the process lives
}


TEST_CASE("the_functions_of_host_calls_refuse_a_thread_or_a_process_that_is_not_there_whatever_the_number") {
  HostcallProc g;
  Guest c;
  hostcall(c, kCall);
  c.finish();
  g.start(c);
  CHECK_EQ(g.step(), ARMU_LINUX_HOSTCALL);
  constexpr int64_t invalid_tids[] = {0, -1, 101, INT64_MIN, INT64_MAX, (1ll << 32) + 100};
  for (const int64_t tid : invalid_tids) {
    CHECK_EQ(armu_linux_hostcall_state_ptr(g.p, tid) == nullptr, 1);
    CHECK_EQ(armu_linux_hostcall_hold(g.p, tid), ARMU_ERR_ARG);
    CHECK_EQ(armu_linux_hostcall_resume(g.p, tid), ARMU_ERR_ARG);
    uint8_t b[8];
    len = 99;
    CHECK_EQ(armu_linux_mem_read(g.p, tid, kBuf, b, 8, &len), ARMU_ERR_ARG);
    CHECK_EQ(len, (size_t) 99);
    len = 99;
    CHECK_EQ(armu_linux_mem_write(g.p, tid, kBuf, b, 8, &len), ARMU_ERR_ARG);
    CHECK_EQ(len, (size_t) 99);
  }
  CHECK_EQ(armu_linux_hostcall(g.p, nullptr), ARMU_ERR_ARG);
  CHECK_EQ(armu_linux_hostcall(nullptr, &g.ev), ARMU_ERR_ARG);
  CHECK_EQ(armu_linux_hostcall_state_ptr(nullptr, 100) == nullptr, 1);
  CHECK_EQ(armu_linux_hostcall_hold(nullptr, 100), ARMU_ERR_ARG);
  CHECK_EQ(armu_linux_hostcall_resume(nullptr, 100), ARMU_ERR_ARG);
  len = 99;
  CHECK_EQ(armu_linux_mem_read(nullptr, 100, kBuf, &g.ev, 8, &len), ARMU_ERR_ARG);
  CHECK_EQ(armu_linux_mem_read(g.p, 100, kBuf, &g.ev, 8, nullptr), ARMU_ERR_ARG);
  CHECK_EQ(armu_linux_mem_write(g.p, 100, kBuf, &g.ev, 8, nullptr), ARMU_ERR_ARG);
  CHECK_EQ(len, (size_t) 99);
  len = 99;
  CHECK_EQ(armu_linux_mem_write(nullptr, 100, kBuf, &g.ev, 8, &len), ARMU_ERR_ARG);
  CHECK_EQ(len, (size_t) 99);
  CHECK_EQ(g.step(), ARMU_LINUX_EXIT);
  CHECK_EQ(armu_linux_hostcall_state_ptr(g.p, 100) == nullptr, 1);   // once the run has ended no thread is parked
  CHECK_EQ(armu_linux_hostcall_resume(g.p, 100), ARMU_ERR_ARG);
}

// With exact_budget the schedule is a function of the instructions and of the answers of the embedder: the same host calls see the other thread at
// the same point however the steps cut the run.
std::vector<uint64_t> counts_at_host_calls(uint64_t budget) {
  HostcallProc g;
  g.exact_budget = 1;
  Guest c;
  thread(c, 0, kStacks);
  c.mov(10, 0);
  const size_t top = c.code.size();
  c.raw({0x9100054au});                    // add x10, x10, #1
  store(c, 10, kRec);
  back(c, top);
  c.parent();
  counting_loop(c);
  g.start(c);
  std::vector<uint64_t> seen;
  while (seen.size() < 600) {
    const int32_t r = g.step(budget);
    if (r == ARMU_LINUX_YIELD) continue;
    if (r != ARMU_LINUX_HOSTCALL) break;
    seen.push_back(g.state(100)->x[0] << 32 | g.get64(kRec));
  }
  return seen;
}

TEST_CASE("with_exact_budget_host_calls_meet_the_other_threads_at_the_same_instructions_whatever_the_steps") {
  const std::vector<uint64_t> whole = counts_at_host_calls(0), small = counts_at_host_calls(1000), odd = counts_at_host_calls(7777);
  CHECK_EQ(whole.size(), (size_t) 600);
  CHECK_EQ(whole == small, true);
  CHECK_EQ(whole == odd, true);
  CHECK_EQ((whole.back() & 0xffffffffu) != 0, true);   // the other thread ran in between: a turn ends after 256 calls
}

// What the embedder's functions answer when a function of the page source calls them on the run it was called from: the run is taken.
struct ReentrantStore : Store {
  armu_linux *run = nullptr;
  int32_t read = 1, write = 1;
  int32_t hostcall = 1, hold = 1, resume = 1;
  bool state = false;
  static int32_t give_and_call(void *user, uint32_t block, uint32_t page, uint32_t count, void *dst) {
    ReentrantStore &s = *(ReentrantStore *) user;
    if (s.run != nullptr) {
      uint64_t word = 0;
      armu_linux_hostcall_event ev = {};
      size_t n = 99;
      s.read = armu_linux_mem_read(s.run, 100, kData, &word, 8, &n);
      s.write = armu_linux_mem_write(s.run, 100, kData, &word, 8, &n);
      s.hostcall = armu_linux_hostcall(s.run, &ev);
      s.hold = armu_linux_hostcall_hold(s.run, 100);
      s.resume = armu_linux_hostcall_resume(s.run, 100);
      s.state = armu_linux_hostcall_state_ptr(s.run, 100) != nullptr;
    }
    return give(user, block, page, count, dst);
  }
};

// The change to a page source keeps the threads parked in a host call, held or not, with their registers, and the new engines have the region.
TEST_CASE("a_thread_held_in_a_host_call_stays_parked_across_the_change_to_a_page_source_and_calls_again") {
  HostcallProc g;
  Guest c;
  c.mov(0, 1);
  hostcall(c, kCall);
  put64(c, kData + 8, 0);                  // x10 holds the answer below: the store gives the page its first touch after the change
  c.raw({0xaa0003eau});                    // mov x10, x0
  c.mov(9, kData);
  c.raw({str(10, 9, 0)});
  hostcall(c, kCall);
  c.finish();
  g.start(c, kMemSize, 0, kImage);
  const uint64_t v = 0x1122334455667788ull;
  g.put(kData, &v, 8);
  CHECK_EQ(g.step(), ARMU_LINUX_HOSTCALL);
  CHECK_EQ(armu_linux_hostcall_hold(g.p, 100), ARMU_OK);
  const uint64_t pc = g.state(100)->pc;
  ReentrantStore s;
  CHECK_EQ(armu_linux_set_page_source(g.p, nullptr, nullptr), ARMU_ERR_ARG);
  s.fill(g.p);
  REQUIRE_EQ(armu_linux_set_page_source(g.p, ReentrantStore::give_and_call, &s), ARMU_OK);
  armu_cpu_state *st = g.state(100);
  CHECK_EQ(st != nullptr, 1);              // still parked, and held: a step leaves it
  CHECK_EQ(st->pc, pc);
  CHECK_EQ(st->x[0], 1);
  CHECK_EQ(g.step(100000), ARMU_LINUX_WAIT);
  uint64_t word = 0;
  s.run = g.p;
  len = 99;
  CHECK_EQ(armu_linux_mem_read(g.p, 100, kData, &word, 8, &len), ARMU_OK);   // the copy brings the page in from the source, which calls back
  CHECK_EQ(len, (size_t) 8);
  CHECK_EQ(word, v);
  CHECK_EQ(s.read, ARMU_ERR_BUSY);
  CHECK_EQ(s.write, ARMU_ERR_BUSY);
  CHECK_EQ(s.hostcall, ARMU_ERR_BUSY);
  CHECK_EQ(s.hold, ARMU_ERR_BUSY);
  CHECK_EQ(s.resume, ARMU_ERR_BUSY);
  CHECK_EQ(s.state, false);
  s.run = nullptr;
  g.state(100)->x[0] = 42;
  CHECK_EQ(armu_linux_hostcall_resume(g.p, 100), ARMU_OK);
  CHECK_EQ(g.step(), ARMU_LINUX_HOSTCALL); // the second call enters the region of the new engine
  CHECK_EQ(g.ev.addr, kRegion + kCall);
  len = 99;
  CHECK_EQ(armu_linux_mem_read(g.p, 100, kData, &word, 8, &len), ARMU_OK);
  CHECK_EQ(len, (size_t) 8);
  CHECK_EQ(word, 42);
  CHECK_EQ(g.step(), ARMU_LINUX_EXIT);
  CHECK_EQ(s.unknown + s.too_many, 0);
}

// The copies bring a page of the source in as a system call does; a source that does not give it at once refuses the copy whole, and a write
// writes nothing then. A page the embedder wrote stays resident under the limit, a page it only read goes at the next eviction.
TEST_CASE("with_a_page_source_a_copy_brings_its_pages_in_or_is_refused_whole_and_evicts_as_a_step_does") {
  HostcallProc g;
  Guest c;
  c.spin();
  c.finish();
  g.start(c, kMemSize, 0, kImage);
  std::vector<uint8_t> image(4 * kPage);
  for (size_t i = 0; i < image.size(); i++) image[i] = (uint8_t) (1 + i % 251);
  g.put(kData, image.data(), image.size());
  to_pause(g, c);
  Store s;
  REQUIRE_EQ(change(g, s), ARMU_OK);
  const armu_page_source_totals before = totals_of(g);
  uint8_t in[16] = {}, out[16];
  memset(out, 0xee, sizeof out);
  s.fail = ARMU_HOST_FETCH_FIRST;
  len = 99;
  CHECK_EQ(armu_linux_mem_read(g.p, 100, kData + 8, in, 16, &len), ARMU_ERR_UNIMPL);
  CHECK_EQ(len, (size_t) 99);
  len = 99;
  CHECK_EQ(armu_linux_mem_write(g.p, 100, kData + kPage - 8, out, 16, &len), ARMU_ERR_UNIMPL);
  CHECK_EQ(len, (size_t) 99);
  s.fail = 0;
  len = 99;
  CHECK_EQ(armu_linux_mem_read(g.p, 100, kData + kPage - 8, in, 16, &len), ARMU_OK);
  CHECK_EQ(len, (size_t) 16);
  CHECK_EQ(memcmp(in, image.data() + kPage - 8, 16), 0);         // nothing was written
  len = 99;
  CHECK_EQ(armu_linux_mem_write(g.p, 100, kData + 2 * kPage - 8, out, 8, &len), ARMU_OK);
  CHECK_EQ(len, (size_t) 8);
  len = 99;
  CHECK_EQ(armu_linux_mem_read(g.p, 100, kData + 2 * kPage - 8, in, 8, &len), ARMU_OK);
  CHECK_EQ(len, (size_t) 8);
  CHECK_EQ(memcmp(in, out, 8), 0);
  armu_page_source_totals t = totals_of(g);
  CHECK_EQ(t.pages_brought_in, before.pages_brought_in + 2);     // pages 0 and 1 of the data, each once
  CHECK_EQ(t.resident_bytes, before.resident_bytes + 2 * kPage);
  REQUIRE_EQ(armu_linux_set_resident_limit(g.p, kPage), ARMU_OK);
  t = totals_of(g);
  CHECK_EQ(t.pages_evicted >= 1, 1);                              // the page read alone went; the page written to stays
  len = 99;
  CHECK_EQ(armu_linux_mem_read(g.p, 100, kData + 2 * kPage - 8, in, 8, &len), ARMU_OK);
  CHECK_EQ(len, (size_t) 8);
  CHECK_EQ(memcmp(in, out, 8), 0);
  len = 99;
  CHECK_EQ(armu_linux_mem_read(g.p, 100, kData + 8, in, 8, &len), ARMU_OK);  // and comes back with its bytes
  CHECK_EQ(len, (size_t) 8);
  CHECK_EQ(memcmp(in, image.data() + 8, 8), 0);
  CHECK_EQ(totals_of(g).pages_brought_in, t.pages_brought_in + 1);
  REQUIRE_EQ(armu_linux_set_resident_limit(g.p, kPage), ARMU_OK);
  // A source that fails: the copy is refused, and the run stops by name at its next step.
  s.fail = 5;
  len = 99;
  CHECK_EQ(armu_linux_mem_read(g.p, 100, kData + 8, in, 8, &len), ARMU_ERR_UNIMPL);
  CHECK_EQ(len, (size_t) 99);
  resume(g);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(strstr(armu_linux_message(g.p), "page source: block 0") != nullptr, 1);
}

// With swap a page the embedder wrote is written out at an eviction like one the guest stored to, and a copy reads it back through the source.
TEST_CASE("with_swap_a_page_the_embedder_wrote_is_written_out_and_read_back") {
  HostcallProc g;
  Guest c;
  c.spin();
  c.finish();
  g.start(c, kMemSize, 0, kImage);
  std::vector<uint8_t> image(2 * kPage, 7);
  g.put(kData, image.data(), image.size());
  to_pause(g, c);
  SwapStore s;
  REQUIRE_EQ(change(g, s), ARMU_OK);
  REQUIRE_EQ(armu_linux_set_swap_out(g.p, SwapStore::take, &s), ARMU_OK);
  const uint64_t v[2] = {0x0102030405060708ull, 0x1112131415161718ull};
  len = 99;
  CHECK_EQ(armu_linux_mem_write(g.p, 100, kData + kPage - 8, v, 16, &len), ARMU_OK);   // both pages are stored to
  CHECK_EQ(len, (size_t) 16);
  REQUIRE_EQ(armu_linux_set_resident_limit(g.p, kPage), ARMU_OK);
  CHECK_EQ(s.written >= 1, 1);
  CHECK_EQ(totals_of(g).pages_swapped_out >= 1, 1);
  CHECK_EQ(totals_of(g).resident_bytes, kPage);
  uint64_t back[2] = {};
  len = 99;
  CHECK_EQ(armu_linux_mem_read(g.p, 100, kData + kPage - 8, back, 16, &len), ARMU_OK);
  CHECK_EQ(len, (size_t) 16);
  CHECK_EQ(back[0], v[0]);
  CHECK_EQ(back[1], v[1]);
  len = 99;
  CHECK_EQ(armu_linux_mem_read(g.p, 100, kData + 8, back, 8, &len), ARMU_OK);
  CHECK_EQ(len, (size_t) 8);
  CHECK_EQ(back[0], 0x0707070707070707ull);
  REQUIRE_EQ(armu_linux_set_resident_limit(g.p, 0), ARMU_OK);
  resume(g);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
}

// The turns of the threads that waited before an entry into the region are not counted with those after it, and the count starts again when the
// embedder resumes a thread: "waiting for the host" is returned only when every thread would wait again.
TEST_CASE("a_run_does_not_wait_for_the_embedder_because_of_waits_counted_before_a_long_row_of_host_calls") {
  HostcallProc g;
  Guest c;
  thread(c, 0, kStacks);
  c.mov(20, 300);
  const size_t loop = c.code.size();
  hostcall(c, kCall);
  c.raw({0xf1000694u});                                       // subs x20, x20, #1
  c.raw({0x54000001u | ((uint32_t) (loop - c.code.size()) & 0x7ffff) << 5});   // b.ne loop
  c.finish();
  c.parent();
  c.sys(NR_futex, {kBuf, kFutexWait, 0, 0}).finish();         // the first thread waits for a wake that never comes
  g.start(c, kMemSize, kWords);
  int calls = 0;
  while (g.step() == ARMU_LINUX_HOSTCALL && calls < 400) calls++;
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);                        // after 256 calls in a row the waiting thread has its turn, and the caller goes on
  CHECK_EQ(calls, 300);
}

TEST_CASE("resuming_a_thread_that_was_held_starts_the_count_of_waiting_turns_again") {
  HostcallProc g;
  g.host.sleep_again = true;
  Guest c;
  thread(c, 0, kStacks).sys(NR_nanosleep, {kBuf, 0}).sys(NR_exit, {0}).parent();
  hostcall(c, kCall);
  c.finish();
  g.start(c, kMemSize, kWords);
  const uint64_t nap[2] = {10, 0};
  g.put(kBuf, nap, 16);
  CHECK_EQ(g.step(), ARMU_LINUX_HOSTCALL);
  CHECK_EQ(g.ev.tid, 100);
  CHECK_EQ(armu_linux_hostcall_hold(g.p, 100), ARMU_OK);
  CHECK_EQ(g.step(1), ARMU_LINUX_YIELD);                      // the held thread has its turn, which counts as a wait
  CHECK_EQ(armu_linux_hostcall_resume(g.p, 100), ARMU_OK);
  CHECK_EQ(g.step(), ARMU_LINUX_EXIT);                        // the thread that sleeps does not make the run wait for the embedder: the first thread runs
}

TEST_CASE("the_turn_of_a_held_thread_is_charged_to_the_budget") {
  HostcallProc g;
  Guest c;
  thread(c, 0, kStacks);
  hostcall(c, kCall);
  c.sys(NR_exit, {0});
  c.parent();
  hostcall(c, kCall);
  c.finish();
  g.start(c, kMemSize, kWords);
  CHECK_EQ(g.step(), ARMU_LINUX_HOSTCALL);
  CHECK_EQ(armu_linux_hostcall_hold(g.p, g.ev.tid), ARMU_OK);
  CHECK_EQ(g.step(), ARMU_LINUX_HOSTCALL);
  CHECK_EQ(armu_linux_hostcall_hold(g.p, g.ev.tid), ARMU_OK);
  CHECK_EQ(g.step(), ARMU_LINUX_WAIT);                        // both are held
  CHECK_EQ(g.step(1), ARMU_LINUX_YIELD);                      // one turn of a held thread used the budget
}

}  // namespace

TEST_CASE("a_stopped_host_call_keeps_its_answer_until_continue_or_kill") {
  for (bool kill : {false, true}) {
    HostcallProc g;
    Guest c;
    hostcall(c, kCall);
    c.raw({kMovX19X0}).finish();
    g.start(c);
    REQUIRE_EQ(armu_linux_set_wait_for_signal(g.p, 1), ARMU_OK);
    REQUIRE_EQ(g.step(), ARMU_LINUX_HOSTCALL);
    REQUIRE_EQ(armu_linux_hostcall_hold(g.p, 100), ARMU_OK);
    REQUIRE_EQ(armu_linux_send_signal(g.p, 0, 0, 19), ARMU_OK);
    REQUIRE_EQ(g.step(), ARMU_LINUX_WAIT);
    REQUIRE(g.state(100) != nullptr);
    g.state(100)->x[0] = 42;
    REQUIRE_EQ(armu_linux_hostcall_resume(g.p, 100), ARMU_OK);
    REQUIRE_EQ(g.step(), ARMU_LINUX_WAIT);
    if (kill) REQUIRE_EQ(armu_linux_send_signal(g.p, 0, 0, 9), ARMU_OK);
    REQUIRE_EQ(armu_linux_send_signal(g.p, 0, 0, 18), ARMU_OK);
    REQUIRE_EQ(g.step(), kill ? ARMU_LINUX_SIGNAL : ARMU_LINUX_EXIT);
    if (kill) CHECK_EQ(g.out.signal, 9);
    if (!kill) CHECK_EQ(g.x(19), 42);
  }
}

TEST_CASE("a_held_call_cannot_wake_a_stopped_job") {
  HostcallProc g;
  Guest c;
  hostcall(c, kCall);
  c.finish();
  g.start(c);
  REQUIRE_EQ(g.step(), ARMU_LINUX_HOSTCALL);
  REQUIRE_EQ(armu_linux_hostcall_hold(g.p, 100), ARMU_OK);
  REQUIRE_EQ(armu_linux_send_signal(g.p, 0, 0, 19), ARMU_OK);
  CHECK_EQ(g.step(), ARMU_LINUX_STOP);
  CHECK_EQ(g.out.reason, ARMU_STOP_DEADLOCK);
}
