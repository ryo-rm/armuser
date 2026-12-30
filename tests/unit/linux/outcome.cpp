// Tests of what a step returns (include/armuser/linux.h, armu_linux_outcome): the kind of each outcome, the members that belong to it and the
// zero of the others, the 64 bytes, and the flag that tells an ended run.
#include "../linux_fixture.h"
#include "threads.h"

namespace {

// A step into a structure the library must write whole: every byte is 0xff before it, so a member the library leaves alone shows.
armu_linux_outcome filled_by_step(Proc &g, uint64_t budget = 0) {
  armu_linux_outcome o;
  memset(&o, 0xff, sizeof o);
  CHECK_EQ(armu_linux_step(g.p, budget, &o), ARMU_OK);
  return o;
}

}  // namespace

TEST_CASE("the_outcome_is_64_bytes_with_its_reserved_tail_written_as_zero") {
  CHECK_EQ(sizeof(armu_linux_outcome), 64);
  CHECK_EQ(offsetof(armu_linux_outcome, reserved), 40);
  Proc g;
  Guest c;
  c.sys(NR_exit_group, {7});
  g.start(c);
  const armu_linux_outcome o = filled_by_step(g);
  CHECK_EQ(o.reserved[0] | o.reserved[1] | o.reserved[2], 0);
}

TEST_CASE("an_exit_has_its_status_and_the_flag_of_an_ended_run_and_nothing_else") {
  Proc g;
  Guest c;
  c.sys(NR_exit_group, {7});
  g.start(c);
  const armu_linux_outcome o = filled_by_step(g);
  CHECK_EQ(o.kind, ARMU_LINUX_EXIT);
  CHECK_EQ(o.code, 7);
  CHECK_EQ(o.reason | (uint32_t) o.signal | o.fetches, 0);
  CHECK_EQ(o.flags, ARMU_LINUX_ENDED);
  CHECK_EQ(o.timeout_ns | o.pid, 0);
  // The run has ended: every later step gives the same outcome.
  const armu_linux_outcome again = filled_by_step(g);
  CHECK_EQ(memcmp(&o, &again, sizeof o), 0);
}

TEST_CASE("a_yield_has_no_member_but_its_kind_and_no_flag") {
  Proc g;
  Guest c;
  c.spin();
  g.start(c);
  const armu_linux_outcome o = filled_by_step(g, 5000);
  CHECK_EQ(o.kind, ARMU_LINUX_YIELD);
  CHECK_EQ(o.reason | (uint32_t) o.code | (uint32_t) o.signal | o.fetches | o.flags, 0);
  CHECK_EQ(o.timeout_ns | o.pid, 0);
}

// A signal that kills the initial process is an outcome of its own, and no stop: the number is a field, and the text only says where a fault was.
TEST_CASE("a_process_ended_by_a_signal_is_a_signal_outcome_with_its_number_and_pid") {
  Proc g;
  Guest c;
  c.mov(1, 0x10);
  c.raw({ldr(0, 1, 0)}).finish();
  g.start(c);
  const armu_linux_outcome o = filled_by_step(g);
  CHECK_EQ(o.kind, ARMU_LINUX_SIGNAL);
  CHECK_EQ(o.signal, 11);
  CHECK_EQ(o.pid, 100);
  CHECK_EQ(o.flags, ARMU_LINUX_ENDED);       // the layer dumps no core
  CHECK_EQ(o.reason | (uint32_t) o.code | o.fetches, 0);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "the program was killed by signal 11 (data read at 0x10, pc 0x40007c)");
}

TEST_CASE("a_signal_sent_by_the_guest_to_itself_is_a_signal_outcome") {
  Proc g;
  Guest c;
  c.sys(NR_kill, {100, 15}).spin();
  g.start(c);
  const armu_linux_outcome o = filled_by_step(g);
  CHECK_EQ(o.kind, ARMU_LINUX_SIGNAL);
  CHECK_EQ(o.signal, 15);
  CHECK_EQ(o.pid, 100);
}

TEST_CASE("a_stop_has_a_reason_the_pid_it_concerns_and_the_flag_of_an_ended_run") {
  {
    Proc g;                                  // duplicating a shared mapping with an old size of 0
    Guest c;
    c.sys(NR_mmap, {0, 4096, 3, 0x21, ~0ull, 0}).sys(NR_mremap, {(1ull << 47) - 4096, 0, 4096, 1}).finish();
    g.start(c);
    const armu_linux_outcome o = filled_by_step(g);
    CHECK_EQ(o.kind, ARMU_LINUX_STOP);
    CHECK_EQ(o.reason, ARMU_STOP_UNIMPLEMENTED);
    CHECK_EQ(o.pid, 100);
    CHECK_EQ(o.signal | o.code, 0);
    CHECK_EQ(o.flags, ARMU_LINUX_ENDED);
    CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented mremap with an old size of 0");
  }
  {
    Proc g;                                  // a thread that waits for a word nobody will write
    Guest c;
    c.sys(NR_futex, {kBuf, kFutexWait, 0, 0}).finish();
    g.start(c);
    const armu_linux_outcome o = filled_by_step(g);
    CHECK_EQ(o.kind, ARMU_LINUX_STOP);
    CHECK_EQ(o.reason, ARMU_STOP_DEADLOCK);
  }
}

// The order of calls is the embedder's: a step before exec is no outcome of a run, and the run is not over by it.
TEST_CASE("a_step_of_a_run_without_a_program_is_a_state_error_that_writes_nothing_and_leaves_the_run_open") {
  Proc g;
  const armu_linux_config cfg = config_for(&g.table);
  REQUIRE_EQ(armu_linux_new(&cfg, &g.p), ARMU_OK);
  armu_linux_outcome o, ff;
  memset(&o, 0xff, sizeof o);
  memset(&ff, 0xff, sizeof ff);
  CHECK_EQ(armu_linux_step(g.p, 0, &o), ARMU_ERR_STATE);
  CHECK_EQ(memcmp(&o, &ff, sizeof o), 0);
  Guest c;
  c.sys(NR_exit_group, {5});
  const std::vector<uint8_t> file = elf_of(c.code);
  const char *argv[] = {"guest", nullptr};
  CHECK_EQ(armu_linux_exec(g.p, file.data(), file.size(), argv, argv + 1), ARMU_OK);
  CHECK_EQ(armu_linux_step(g.p, 0, &o), ARMU_OK);
  CHECK_EQ(o.kind, ARMU_LINUX_EXIT);
  CHECK_EQ(o.code, 5);
}

TEST_CASE("a_wait_has_the_time_to_the_deadline_or_minus_one") {
  Proc g;
  Guest c;
  c.sys(NR_nanosleep, {kBuf, 0}, 19).finish();
  g.start(c);
  g.host.sleep_again = true;
  const uint64_t t[2] = {3600, 0};
  g.put(kBuf, t, 16);
  const armu_linux_outcome o = filled_by_step(g);
  CHECK_EQ(o.kind, ARMU_LINUX_WAIT);
  CHECK_EQ(o.timeout_ns, 3600ll * 1000000000ll);
  CHECK_EQ(o.reason | (uint32_t) o.code | (uint32_t) o.signal | o.fetches | o.flags, 0);
  CHECK_EQ(o.pid, 0);
}

TEST_CASE("the_values_of_the_kinds_and_the_flags_are_those_of_the_header_for_good") {
  CHECK_EQ(ARMU_LINUX_EXIT, 1);
  CHECK_EQ(ARMU_LINUX_SIGNAL, 2);
  CHECK_EQ(ARMU_LINUX_STOP, 3);
  CHECK_EQ(ARMU_LINUX_YIELD, 4);
  CHECK_EQ(ARMU_LINUX_WAIT, 5);
  CHECK_EQ(ARMU_LINUX_FETCH, 6);
  CHECK_EQ(ARMU_LINUX_HOSTCALL, 7);
  CHECK_EQ(ARMU_LINUX_CORE_DUMPED, 1);
  CHECK_EQ(ARMU_LINUX_ENDED, 2);
  CHECK_EQ(ARMU_STOP_UNIMPLEMENTED, 1);
  CHECK_EQ(ARMU_STOP_DEADLOCK, 2);
  CHECK_EQ(ARMU_STOP_HOST, 3);
  CHECK_EQ(ARMU_STOP_MEMORY, 4);
  CHECK_EQ(ARMU_STOP_INTERNAL, 5);
}

// A step that has no run to fill is the caller's misuse, no outcome: the handle and the structure are checked, and the structure is left alone.
TEST_CASE("a_step_without_a_handle_or_a_structure_is_a_bad_argument_and_writes_nothing") {
  armu_linux_outcome o;
  memset(&o, 0xff, sizeof o);
  CHECK_EQ(armu_linux_step(nullptr, 0, &o), ARMU_ERR_ARG);
  armu_linux_outcome zero;
  memset(&zero, 0xff, sizeof zero);
  CHECK_EQ(memcmp(&o, &zero, sizeof o), 0);
}
