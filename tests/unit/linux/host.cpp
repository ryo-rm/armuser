// Tests of what gives the embedder the run back: the budget of a step, a host that does not sleep, and a thread that waits for the host. The tests
// use the host table, assembler and process fixture of linux_fixture.h.
#include <stdlib.h>
#include "../linux_fixture.h"
#include "threads.h"

namespace {

constexpr int64_t kEagain = 11;
constexpr uint64_t kHour = 3600ull * 1000000000ull;

TEST_CASE("test_a_step_returns_within_its_budget_from_a_loop_of_system_calls") {
  Proc g;
  Guest c;
  const size_t top = c.code.size();
  c.sys(NR_write, {1, kPath, 1});
  back(c, top);
  g.start(c);
  g.put_str(kPath, "w");
  const uint64_t budget = 100000;
  CHECK_EQ(g.step(budget), ARMU_LINUX_YIELD);
  const size_t first = g.host.out.size();
  CHECK_LE(1, first);
  CHECK_LE(first, budget / ARMU_LINUX_CALL_COST + 1);   // the bound of linux.h on the system calls of one step
  CHECK_EQ(g.step(budget), ARMU_LINUX_YIELD);
  CHECK_LE(first + 1, g.host.out.size());
  CHECK_LE(g.host.out.size(), 2 * (budget / ARMU_LINUX_CALL_COST + 1));
}

TEST_CASE("test_a_step_returns_within_its_budget_from_a_loop_of_sleeps_and_from_threads_that_all_wait") {
  Proc g;
  Guest c;
  thread(c, 0, kStacks);
  const size_t child = c.code.size();
  c.sys(NR_nanosleep, {kBuf, 0});
  back(c, child);
  c.parent();
  const size_t top = c.code.size();
  c.sys(NR_nanosleep, {kBuf, 0});
  back(c, top);
  g.start(c);
  const uint64_t t[2] = {0, 1000};
  g.put(kBuf, t, 16);
  CHECK_EQ(g.step(100000), ARMU_LINUX_YIELD);   // the host sleeps each time and the clock of the test stands still
  CHECK_LE(1000, g.host.slept_ns);
  CHECK_LE(g.host.slept_ns, 1000 * 100);
}

TEST_CASE("test_a_guest_that_sleeps_returns_the_step_with_the_time_when_the_host_does_not_sleep") {
  Proc g;
  Guest c;
  c.sys(NR_nanosleep, {kBuf, 0}, 19).finish();
  g.start(c);
  g.host.sleep_again = true;
  const uint64_t t[2] = {3600, 0};
  g.put(kBuf, t, 16);
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  CHECK_EQ(g.out.timeout_ns, kHour);
  g.host.now_ns += kHour / 2;
  CHECK_EQ(g.step(100000), ARMU_LINUX_WAIT);    // called again too early: the deadline is judged by the clock
  CHECK_EQ(g.out.timeout_ns, kHour / 2);
  g.host.now_ns += kHour / 2;
  CHECK_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.host.slept_ns, 0);
}

TEST_CASE("test_a_read_of_standard_input_waits_until_the_host_has_bytes_and_sees_the_end") {
  Proc g;
  Guest c;
  c.sys(NR_read, {0, kBuf, 16}, 19).sys(NR_read, {0, kBuf + 16, 16}, 20).finish();
  g.start(c);
  g.host.in_open = true;
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  CHECK_EQ(g.out.timeout_ns, -1);                               // no deadline: only the host can end the wait
  CHECK_EQ(g.step(100000), ARMU_LINUX_WAIT);    // nothing new: the same answer, within the budget
  g.host.in = "hi";
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);         // the second read waits
  CHECK_EQ(g.x(19), 2);
  CHECK_EQ(memcmp(g.get(kBuf, 2).data(), "hi", 2), 0);
  g.host.in_open = false;
  CHECK_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), 0);
}

TEST_CASE("test_a_nonblocking_read_of_standard_input_returns_eagain") {
  Proc g;
  Guest c;
  c.sys(NR_fcntl, {0, 4, 04000}, 19).sys(NR_read, {0, kBuf, 16}, 20).finish();   // F_SETFL, O_NONBLOCK
  g.start(c);
  g.host.in_open = true;
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), -kEagain);
}

TEST_CASE("test_a_write_that_the_host_cannot_take_waits_for_room") {
  Proc g;
  Guest c;
  c.sys(NR_write, {1, kPath, 2}, 19).finish();
  g.start(c);
  g.put_str(kPath, "ab");
  g.host.out_full = true;
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  CHECK_EQ(std::string(g.host.out.c_str()), "");
  g.host.out_full = false;
  CHECK_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 2);
  CHECK_EQ(std::string(g.host.out.c_str()), "ab");
}

constexpr uint64_t kPiece = 1ull << 20, kLazyLen = 4 * kPiece, kLazy = (1ull << 47) - kLazyLen;

Guest& lazy_area(Guest &c) { return c.sys(NR_mmap, {0, kLazyLen, 3, 0x22, ~0ull, 0}); }

TEST_CASE("test_a_blocking_write_that_the_host_takes_in_part_waits_and_goes_on_until_all_is_written") {
  Proc g;
  Guest c;
  lazy_area(c).sys(NR_write, {1, kLazy, 3 * kPiece}, 19).finish();
  g.start(c);
  g.host.out_room = 1;
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  CHECK_EQ(g.host.out.size(), kPiece);
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  CHECK_EQ(g.host.out.size(), kPiece);
  g.host.out_room = 1;
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  CHECK_EQ(g.host.out.size(), 2 * kPiece);
  g.host.out_room = 1;
  CHECK_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), (int64_t) (3 * kPiece));
  CHECK_EQ(g.host.out.size(), 3 * kPiece);
}

TEST_CASE("test_a_blocking_write_goes_on_with_the_bytes_after_those_that_went_in") {
  Proc g;
  std::string data(2 * kPiece + 3, 'x');
  for (size_t i = 0; i < data.size(); i++) data[i] = (char) (i % 251);
  g.host.add("/in", false, data);
  Guest c;
  lazy_area(c).sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 20).sys(NR_read, {3, kLazy, data.size()}, 21).sys(NR_write, {1, kLazy, data.size()}, 19).finish();
  g.start(c);
  g.put_str(kPath, "/in");
  g.host.out_room = 1;
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  g.host.out_room = 1;
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  g.host.out_room = 1;
  CHECK_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(21), (int64_t) data.size());
  CHECK_EQ(g.x(19), (int64_t) data.size());
  CHECK(g.host.out == data);
}

TEST_CASE("a_host_write_resumes_at_the_next_byte_and_file_offset") {
  for (auto nr : {NR_write, NR_writev, NR_pwrite64, NR_pwritev, NR_pwritev2, NR_sendfile, NR_copy_file_range, NR_splice}) {
    CAPTURE(nr);
    Proc g;
    const bool splice = nr == NR_splice, copy = nr == NR_copy_file_range, send = nr == NR_sendfile;
    const bool positioned = copy || nr == NR_pwrite64 || nr == NR_pwritev || nr == NR_pwritev2;
    const uint64_t piece = send || copy ? 65536 : kPiece;
    const uint64_t n = splice ? 4 : piece + 3;
    std::string data(n, 'x');
    data.replace(n - 3, 3, "end");
    g.host.add("/in", false, data);
    g.host.opens[1] = {"/out", 7};
    g.table.write = [](void *u, int32_t fd, const void *buf, size_t len) -> int32_t {
      Fake &f = fk(u);
      const int32_t r = kTable.write(u, fd, buf, len);
      if (r > 0) {
        Open &o = f.opens.at(fd);
        f.files.at(o.path).data.append(std::to_string(o.pos) + " ");
        o.pos += (size_t) r;
      }
      return r;
    };
    g.host.add("/out", false);
    Guest c;
    lazy_area(c).sys(NR_openat, {kAtFdcwd, kPath, 0});
    if (splice) {
      c.sys(NR_pipe2, {kBuf, 0}).sys(NR_write, {5, kPath2, n}).sys(nr, {4, 0, 1, 0, n, 0}, 19);
    } else if (send) {
      c.sys(nr, {1, 3, 0, n}, 19);
    } else if (copy) {
      c.sys(nr, {3, kIov, 1, kIov + 8, n, 0}, 19);
    } else {
      c.sys(NR_read, {3, kLazy, n});
      const bool vector = nr == NR_writev || nr == NR_pwritev || nr == NR_pwritev2;
      c.sys(nr, {1, vector ? kIov : kLazy, vector ? 1 : n, 31, 0, 0}, 19);
    }
    c.sys(NR_write, {1, kPath, 3}, 20).finish();
    g.start(c);
    g.put_str(kPath, "/in");
    g.put(kPath2, data.data(), 4);
    const uint64_t args[] = {copy ? 0 : kLazy, copy ? 31 : n};
    g.put(kIov, args, sizeof(args));
    g.host.out_room = splice ? 0 : 1;
    REQUIRE_EQ(g.step(), ARMU_LINUX_WAIT);
    CHECK(g.host.out == data.substr(0, splice ? 0 : piece));
    g.host.out_room = INT64_MAX;
    REQUIRE_EQ(g.step(), ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(19), (int64_t) n);
    CHECK_EQ(g.x(20), 3);
    CHECK(g.host.out == data + "/in");
    const uint64_t start = positioned ? 31 : 7;
    const auto offsets = std::to_string(start) + " " + (splice ? "" : std::to_string(start + piece) + " ") + std::to_string(positioned ? 7 : 7 + n) + " ";
    CHECK_EQ(g.host.files.at("/out").data, offsets);
    if (copy) {
      CHECK_EQ(g.get64(kIov), n);
      CHECK_EQ(g.get64(kIov + 8), 31 + n);
    }
  }
}

TEST_CASE("a_failed_seek_on_retry_returns_the_bytes_already_written") {
  Proc g;
  g.host.opens[1] = {"/out", 7};
  Guest c;
  lazy_area(c).sys(NR_pwrite64, {1, kLazy, kPiece + 3, 31}, 19).sys(NR_write, {1, kPath, 3}, 20).finish();
  g.start(c);
  g.put_str(kPath, "end");
  g.host.out_room = 1;
  REQUIRE_EQ(g.step(), ARMU_LINUX_WAIT);
  g.host.seek_fails = true;
  g.host.out_room = INT64_MAX;
  REQUIRE_EQ(g.step(), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), (int64_t) kPiece);
  CHECK_EQ(g.x(20), 3);
  CHECK(g.host.out == std::string(kPiece, '\0') + "end");
}

TEST_CASE("a_same_descriptor_copy_returns_partial_progress_on_a_path_file") {
  Proc g;
  static constexpr uint64_t piece = 65536, dest = 2 * piece;
  g.host.add("/in", false, std::string(piece + 3, 'x'));
  g.table.write = [](void *u, int32_t fd, const void *buf, size_t n) -> int32_t {
    if (fd == 1) return kTable.write(u, fd, buf, n);
    Fake &f = fk(u);
    if (!f.err.empty()) return -ARMU_ERRNO_EAGAIN;
    CHECK_EQ(f.opens.at(fd).pos, dest);
    f.err.append((const char *) buf, n);
    return (int32_t) n;
  };
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 2}).sys(NR_copy_file_range, {3, kBuf, 3, kBuf + 8, piece + 3, 0}, 19).sys(NR_write, {1, kPath, 3}, 20).finish();
  g.start(c);
  g.put_str(kPath, "/in");
  const uint64_t offsets[] = {0, dest};
  g.put(kBuf, offsets, sizeof(offsets));
  REQUIRE_EQ(g.step(), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), (int64_t) piece);
  CHECK_EQ(g.get64(kBuf), piece);
  CHECK_EQ(g.get64(kBuf + 8), dest + piece);
  CHECK(g.host.err == std::string(piece, 'x'));
  CHECK_EQ(g.x(20), 3);
  CHECK_EQ(g.host.out, "/in");
}

TEST_CASE("a_same_descriptor_copy_advances_the_implicit_output_position") {
  Proc g;
  g.host.add("/in", false, "abcd");
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 2}).sys(NR_lseek, {3, 4, 0}).sys(NR_copy_file_range, {3, kBuf, 3, 0, 4, 0}, 19).sys(NR_lseek, {3, 0, 1}, 20).finish();
  g.start(c);
  g.put_str(kPath, "/in");
  const uint64_t from = 0;
  g.put(kBuf, &from, sizeof(from));
  REQUIRE_EQ(g.step(), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 4);
  CHECK_EQ(g.get64(kBuf), 4u);
  CHECK_EQ(g.x(20), 8);
  CHECK_EQ(g.host.files.at("/in").data, "abcdabcd");
}

TEST_CASE("test_writev_counts_the_partial_second_buffer_when_the_host_runs_out_of_room") {
  Proc g;
  Guest c;
  lazy_area(c).sys(NR_writev, {1, kIov, 2}, 19).finish();
  g.start(c);
  const uint64_t iov[] = {kPath, 16, kLazy, 2 * kPiece};
  g.put(kIov, iov, sizeof(iov));
  g.put_str(kPath, "0123456789abcdef");
  g.host.out_room = 17;
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), (int64_t) (16 + kPiece));
  CHECK(g.host.out == "0123456789abcdef" + std::string(kPiece, '\0'));
}

TEST_CASE("test_a_nonblocking_write_that_the_host_takes_in_part_returns_the_count_and_then_eagain") {
  Proc g;
  Guest c;
  lazy_area(c).sys(NR_fcntl, {1, 4, 04000}, 19).sys(NR_write, {1, kLazy, 3 * kPiece}, 20).sys(NR_write, {1, kLazy, 16}, 21).finish();
  g.start(c);
  g.host.out_room = 1;
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), (int64_t) kPiece);
  CHECK_EQ(g.x(21), -kEagain);
  CHECK_EQ(g.host.out.size(), kPiece);
}

TEST_CASE("test_a_signal_that_interrupts_a_blocking_write_after_some_bytes_went_in_gives_the_count") {
  Proc g;
  Guest c;
  lazy_area(c).sys(NR_rt_sigaction, {10, kBuf + 0x100, 0, 8});
  thread(c, 0, kStacks);
  c.sys(NR_sched_yield, {}).sys(NR_sched_yield, {}).sys(NR_sched_yield, {}).sys(NR_tgkill, {100, 100, 10}).sys(NR_exit, {0});
  c.parent().sys(NR_write, {1, kLazy, 3 * kPiece}, 19).finish();
  const std::vector<uint64_t> act = add_handler(c, 0);
  g.start(c, kMemSize, kWide);
  g.put(kBuf + 0x100, act.data(), 32);
  g.host.out_room = 1;
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), (int64_t) kPiece);
  CHECK_EQ(g.get64(kBuf + 0x300), 10);
  CHECK_EQ(g.host.out.size(), kPiece);
}

TEST_CASE("test_a_write_that_the_host_answers_with_epipe_posts_sigpipe_to_the_writing_thread_and_fails") {
  Proc g;
  Guest c;
  c.sys(NR_rt_sigaction, {13, kBuf + 0x100, 0, 8}).sys(NR_write, {1, kPath, 2}, 19).finish();
  const std::vector<uint64_t> act = add_handler(c, 0);
  g.start(c);
  g.put(kBuf + 0x100, act.data(), 32);
  g.put_str(kPath, "ab");
  g.host.out_broken = true;
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEpipe);
  CHECK_EQ(g.get64(kBuf + 0x300), 13);
}

TEST_CASE("test_a_write_that_the_host_answers_with_epipe_ends_the_process_by_sigpipe_when_the_action_is_the_default") {
  Proc g;
  Guest c;
  c.sys(NR_write, {1, kPath, 2}, 19).sys(NR_write, {1, kPath, 2}, 20).finish();
  g.start(c);
  g.put_str(kPath, "ab");
  g.host.out_broken = true;
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_SIGNAL);
  CHECK_EQ(g.out.signal, 13);
}

TEST_CASE("test_a_write_that_the_host_answers_with_epipe_after_some_bytes_returns_them_and_posts_sigpipe") {
  Proc g;
  Guest c;
  lazy_area(c).sys(NR_rt_sigaction, {13, kBuf + 0x100, 0, 8}).sys(NR_write, {1, kLazy, 2 * kPiece}, 19).sys(NR_write, {1, kPath, 2}, 20).finish();
  const std::vector<uint64_t> act = add_handler(c, 0);
  g.start(c);
  g.put(kBuf + 0x100, act.data(), 32);
  g.put_str(kPath, "ab");
  g.host.out_room = 1;
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  g.host.out_broken = true;
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), (int64_t) kPiece);
  CHECK_EQ(g.x(20), -kEpipe);
  CHECK_EQ(g.get64(kBuf + 0x300), 13);
}

TEST_CASE("test_ppoll_pselect6_and_epoll_see_standard_input_not_ready_and_then_ready") {
  Proc g;
  Guest c;
  c.sys(NR_ppoll, {kIov, 1, kBuf, 0}, 19)                              // a timeout of zero: nothing
      .sys(NR_pselect6, {1, kIov + 0x40, 0, 0, kBuf, 0}, 20)
      .sys(NR_epoll_create1, {0}, 21)                                  // fd 3
      .sys(NR_epoll_ctl, {3, 1, 0, kIov + 0x80}, 22)                   // EPOLL_CTL_ADD
      .sys(NR_epoll_pwait, {3, kIov + 0xc0, 1, 0, 0, 8}, 23)
      .sys(NR_ppoll, {kIov, 1, 0, 0}, 24)                              // no timeout: waits for the host
      .sys(NR_pselect6, {1, kIov + 0x40, 0, 0, 0, 0}, 25)
      .sys(NR_epoll_pwait, {3, kIov + 0xc0, 1, ~0ull, 0, 8}, 26)
      .finish();
  g.start(c);
  const uint32_t fds[] = {0, 1}, event[] = {1, 0, 7, 0};               // POLLIN on fd 0; EPOLLIN with the data 7
  const uint64_t zero[2] = {0, 0}, set = 1;
  g.put(kIov, fds, sizeof fds);
  g.put(kIov + 0x40, &set, 8);
  g.put(kIov + 0x80, event, sizeof event);
  g.put(kBuf, zero, 16);
  g.host.in_open = true;
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  CHECK_EQ(g.out.timeout_ns, -1);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.get64(kIov + 0x40), 0);                                   // select left the set empty
  CHECK_EQ(g.x(22), 0);
  CHECK_EQ(g.x(23), 0);
  g.put(kIov + 0x40, &set, 8);
  g.host.in = "x";
  CHECK_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(24), 1);
  CHECK_EQ(g.get32(kIov + 4), 1 | 1 << 16);                            // revents POLLIN
  CHECK_EQ(g.x(25), 1);
  CHECK_EQ(g.get64(kIov + 0x40), 1);
  CHECK_EQ(g.x(26), 1);
  CHECK_EQ(g.get32(kIov + 0xc0), 1);
  CHECK_EQ(g.get64(kIov + 0xc8), 7);
}

// The first thread reads standard input and waits; the second writes to standard error, which is full, and during that write the host gets the
// bytes the first one waits for. Both threads have then waited in a row, and only the notify tells the layer that the first one was asked too early.
Guest reader_and_writer() {
  Guest c;
  thread(c, 0, kStacks).sys(NR_write, {2, kPath, 1}).sys(NR_exit, {0}).parent()
      .sys(NR_read, {0, kBuf, 16}, 19)
      .sys(NR_write, {1, kBuf, 2})
      .finish();
  return c;
}

TEST_CASE("test_a_notify_inside_a_step_makes_a_thread_that_already_waited_ask_again") {
  Proc g;
  g.start(reader_and_writer());
  g.put_str(kPath, "e");
  g.host.in_open = g.host.err_full = true;
  g.host.arriving = "hi";
  g.host.notify = g.p;
  CHECK_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(std::string(g.host.out.c_str()), "hi");
}

TEST_CASE("test_without_a_notify_the_step_returns_and_the_next_one_asks_again") {
  Proc g;
  g.start(reader_and_writer());
  g.put_str(kPath, "e");
  g.host.in_open = g.host.err_full = true;
  g.host.arriving = "hi";
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  CHECK_EQ(std::string(g.host.out.c_str()), "");
  CHECK_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(std::string(g.host.out.c_str()), "hi");
}

TEST_CASE("test_after_restore_asks_the_host_of_the_restored_run_again") {
  Proc g;
  Guest c;
  thread(c, 0, kStacks).sys(NR_futex, {kBuf + 0x80, kFutexWait, 0, 0}).sys(NR_exit, {0}).parent()
      .sys(NR_read, {0, kBuf, 16}, 19)
      .finish();
  g.start(c, kMemSize, kWords);
  g.host.in_open = true;
  // The budget ends the step after the reader has waited and before the other thread has had its turn: half a round of waiting turns is counted.
  CHECK_EQ(g.step(2 * (ARMU_LINUX_CALL_COST + 128)), ARMU_LINUX_YIELD);   // two system calls, each after a first stretch of 128
  CHECK_EQ(armu_linux_after_restore(g.p), ARMU_OK);
  g.host.in = "new";                                                   // the host of the restored run has the bytes
  CHECK_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 3);
}

}  // namespace

// The embedder drops the decoded code between two steps (linux.h, armu_linux_drop_code_cache): what runs on is decoded again and gives the same results.
TEST_CASE("test_dropping_the_decoded_code_between_steps_does_not_change_the_run") {
  Proc g;
  Guest c;
  c.sys(NR_write, {1, kPath, 1}).sys(NR_write, {1, kPath, 1}).sys(NR_write, {1, kPath, 1}).finish();
  g.start(c);
  g.put_str(kPath, "w");
  CHECK_EQ(armu_linux_drop_code_cache(nullptr), ARMU_ERR_ARG);
  CHECK_EQ(g.step(1), ARMU_LINUX_YIELD);
  for (int i = 0; i < 4; i++) {
    CHECK_EQ(armu_linux_drop_code_cache(g.p), ARMU_OK);
    const int32_t r = g.step(1);
    CHECK_EQ(r == ARMU_LINUX_YIELD || r == ARMU_LINUX_EXIT, true);
    if (r == ARMU_LINUX_EXIT) break;
  }
  CHECK_EQ(armu_linux_drop_code_cache(g.p), ARMU_OK);
  CHECK_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(g.status, 0);
  CHECK_EQ(std::string(g.host.out.c_str()), "www");
}

// An edge-triggered watch of a stream of the host. The host tells what the stream is ready for and nothing of what arrives, so the edges are the
// ones the layer can see: the stream became ready after an epoll_pwait saw that it was not, and the guest read from it since the last report.
TEST_CASE("test_an_edge_triggered_watch_of_standard_input_reports_when_it_becomes_ready_and_again_after_a_read") {
  Proc g;
  Guest c;
  c.sys(NR_epoll_create1, {0})                                  // 3
      .sys(NR_epoll_ctl, {3, 1, 0, kIov}, 19)                   // EPOLL_CTL_ADD of standard input, EPOLLIN | EPOLLET
      .sys(NR_epoll_pwait, {3, kIov + 0x100, 1, 0, 0, 8}, 20)   // nothing yet
      .sys(NR_write, {2, kPath, 1})                             // bytes arrive during this write
      .sys(NR_epoll_pwait, {3, kIov + 0x100, 1, 0, 0, 8}, 21)
      .sys(NR_epoll_pwait, {3, kIov + 0x100, 1, 0, 0, 8}, 22)   // still readable, and nothing happened
      .sys(NR_read, {0, kBuf, 1}, 23)                           // one of the two bytes
      .sys(NR_epoll_pwait, {3, kIov + 0x100, 1, 0, 0, 8}, 24)   // the guest read: reported again while a byte is left
      .sys(NR_epoll_pwait, {3, kIov + 0x100, 1, 0, 0, 8}, 25)
      .sys(NR_read, {0, kBuf, 1}, 26)
      .sys(NR_epoll_pwait, {3, kIov + 0x100, 1, 0, 0, 8}, 27)   // empty
      .finish();
  g.start(c);
  const uint32_t event[] = {1u | 1u << 31, 0, 7, 0};
  g.put(kIov, event, sizeof event);
  g.host.in_open = true;
  g.host.arriving = "ab";
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), 1);
  CHECK_EQ(g.x(22), 0);
  CHECK_EQ(g.x(23), 1);
  CHECK_EQ(g.x(24), 1);
  CHECK_EQ(g.x(25), 0);
  CHECK_EQ(g.x(26), 1);
  CHECK_EQ(g.x(27), 0);
}

// With armu_linux_config.exact_budget the threads of a run take turns at the same instructions whatever the steps of the embedder are: a step that cuts a
// stretch short does not change where the turn of the thread ends. Two processes write a letter each after a long stretch of computing, the amounts
// differing from round to round, so that the order of the letters tells where every turn ended. The output of a run in one step, in steps of 777
// instructions and in steps of 12345 is the same. Without the option every process still writes its nine letters, and linux.h promises no more.
namespace {

// n rounds of an amount of computing and a write of the byte at letter (kBuf).
void rounds_of_computing(Guest &c, uint64_t seed, uint64_t letter) {
  for (int i = 0; i < 9; i++) {
    seed = seed * 6364136223846793005ull + 1442695040888963407ull;
    const uint64_t iterations = 400000 + (seed >> 33) % 1600000;   // 0.8 to 4 million instructions
    // Faults the thread goes on after come in the middle of stretches, where a step's budget may have cut them: each is charged to the turn as
    // the whole stretch, or the turn would end at another instruction for another step. Many of them, so that a drift shows in the order of the letters.
    for (int k = 0; k < 40; k++) {
      c.mov(9, iterations / 40);
      c.raw({0xf1000529u, 0x54ffffe1u});   // subs x9, x9, #1; b.ne .-4
      c.raw({0xd53be040u});                // mrs x0, cntvct_el0
    }
    c.sys(NR_write, {1, letter, 1});
  }
}

std::string output_of_two_writers(uint64_t budget, uint32_t exact_budget) {
  Proc g;
  g.exact_budget = exact_budget;
  Guest c;
  c.fork(19);
  rounds_of_computing(c, 1, kBuf + 1);   // the child writes 'b'
  c.finish();
  c.parent();
  rounds_of_computing(c, 7, kBuf);       // the parent writes 'a'
  c.sys(NR_wait4, {~0ull, 0, 0, 0}).finish();
  g.start(c);
  g.put(kBuf, "ab", 2);
  int32_t result = 0;
  do {
    result = g.step(budget);
  } while (result == ARMU_LINUX_YIELD);
  CHECK_EQ(result, ARMU_LINUX_EXIT);
  return g.host.out;
}

}  // namespace

TEST_CASE("test_with_exact_budget_the_turns_of_the_threads_are_the_same_whatever_the_steps_of_the_embedder_are") {
  const std::string whole = output_of_two_writers(0, 1);
  CHECK_EQ(whole.size(), 18);
  // Named, so that each lives as long as the check that reads it.
  const std::string small = output_of_two_writers(777, 1), odd = output_of_two_writers(12345, 1);
  CHECK_EQ(std::string(small.c_str()), whole.c_str());
  CHECK_EQ(std::string(odd.c_str()), whole.c_str());
  // Both processes got turns before either was done, or the test would not see where a turn ends.
  CHECK_EQ(whole.find("ab") != std::string::npos && whole.find("ba") != std::string::npos, true);
}

TEST_CASE("test_without_exact_budget_every_process_writes_what_it_writes_whatever_the_steps_are") {
  for (uint64_t budget : {0ull, 777ull, 12345ull}) {
    std::string out = output_of_two_writers(budget, 0);
    CHECK_EQ(out.size(), 18);
    std::sort(out.begin(), out.end());
    CHECK_EQ(std::string(out.c_str()), "aaaaaaaaabbbbbbbbb");   // the interleaving may differ between step sizes (linux.h, "The turns")
  }
}

TEST_CASE("test_exact_budget_other_than_0_and_1_is_refused") {
  Fake host;
  armu_host table = kTable;
  table.user = &host;
  armu_linux *p = nullptr;
  armu_linux_config cfg = config_for(&table);
  cfg.exact_budget = 2;
  CHECK_EQ(armu_linux_new(&cfg, &p), ARMU_ERR_ARG);
  CHECK_EQ(p == nullptr, true);
}

// The layer reads the clock of the host twice around each piece of a thread that runs (the time it ran) and for nothing else when no timer is armed:
// the end of a step does not read it again to remember where it stood, since the guest's clock remembers the last value it gave out. A host whose clock
// moves at each reading (the memory host of @armuser/linux) would show the number of steps in the times a guest sees.
TEST_CASE("test_a_step_reads_the_clock_around_what_it_ran_and_not_once_more_when_it_ends") {
  Proc g;
  g.host.step_ns = 1000;
  Guest c;
  c.spin();
  g.start(c);
  const int64_t start = g.host.now_ns;
  CHECK_EQ(g.step(100), ARMU_LINUX_YIELD);
  CHECK_EQ(g.host.now_ns - start, 2 * 1000);
}

// A timerfd that is open and not armed gives the scheduler nothing to look at: it does not read the clock between two stretches either.
TEST_CASE("test_a_disarmed_timerfd_does_not_make_the_scheduler_read_the_clock") {
  Proc g;
  Guest c;
  c.sys(NR_timerfd_create, {1, 0}, 19);
  c.spin();
  g.start(c);
  CHECK_EQ(g.step(100000), ARMU_LINUX_YIELD);
  CHECK_EQ(g.x(19), 3);
  g.host.step_ns = 1000;
  const int64_t start = g.host.now_ns;
  CHECK_EQ(g.step(100), ARMU_LINUX_YIELD);
  CHECK_EQ(g.host.now_ns - start, 2 * 1000);
}

// A host that answers ARMU_HOST_FETCH_FIRST (host.h, "Fetch first") for a file opened by its path ends the step with ARMU_LINUX_FETCH; the list
// names the host fd, the path and the range of the call; the call has done nothing, and when the embedder has the contents the call is made
// again, once, from its start.
TEST_CASE("test_a_host_that_answers_fetch_first_for_a_file_has_the_call_made_again") {
  Proc g;
  g.host.add("/f", false, "abc");
  g.host.fetch_first = 1;
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 19).sys(NR_read, {3, kBuf, 3}, 20).sys(NR_write, {1, kBuf, 3}, 21).finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_FETCH);
  armu_fetch_request r[ARMU_FETCH_REQUESTS_MAX] = {};
  size_t total = 0;
  CHECK_EQ(armu_linux_fetch_requests(g.p, 0, r, ARMU_FETCH_REQUESTS_MAX, &total), ARMU_OK);
  CHECK_EQ(total, (size_t) 1);
  CHECK_EQ(r[0].kind, ARMU_FETCH_FILE);
  CHECK_EQ(r[0].offset, 0u);
  CHECK_EQ(r[0].size_bytes, 3u);
  CHECK_EQ(r[0].path_bytes, 2u);
  char path[8] = {};
  size_t len = 0;
  CHECK_EQ(armu_linux_fetch_path(g.p, 0, path, sizeof path, &len), ARMU_OK);
  CHECK_EQ(len, (size_t) 2);
  CHECK_EQ(std::string(path), "/f");
  CHECK_EQ(std::string(g.host.out.c_str()), "");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), 3);
  CHECK_EQ(std::string(g.host.out.c_str()), "abc");
  CHECK_EQ(g.host.fetch_asked, 1u);
}

// A host that answers ARMU_HOST_FETCH_FIRST for anything but a file opened by its path breaks host.h: the run stops by name, and the layer asks
// the host nothing more about the descriptor (no seek of a standard stream).
TEST_CASE("test_a_host_that_answers_fetch_first_for_no_file_stops_the_run_by_name") {
  for (const int which : {0, 1}) {
    Proc g;
    if (which == 0) g.table.read = [](void *, int32_t, void *, size_t) -> int32_t { return ARMU_HOST_FETCH_FIRST; };
    else g.table.write = [](void *, int32_t, const void *, size_t) -> int32_t { return ARMU_HOST_FETCH_FIRST; };
    g.table.seek = [](void *, int32_t, int64_t, int32_t) -> int64_t { abort(); };
    Guest c;
    if (which == 0) c.sys(NR_read, {0, kBuf, 16}, 19);
    else c.sys(NR_write, {1, 0x400001, 3}, 19);
    c.finish();
    g.start(c);
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_STOP);
    const std::string want = std::string("host ") + (which == 0 ? "read" : "write") +
      " answered ARMU_HOST_FETCH_FIRST for host fd " + (which == 0 ? "0" : "1") + ", which is no file opened by its path (host.h, \"Fetch first\")";
    CHECK_EQ(std::string(armu_linux_message(g.p)), want.c_str());
  }
}

// The structures the layer passes to stat, fstat and statfs end in room for later members, which it leaves at 0 when it calls (host.h).
TEST_CASE("test_the_stat_structures_are_96_bytes_with_a_reserved_tail") {
  CHECK_EQ(sizeof(armu_host_stat), 96);
  CHECK_EQ(sizeof(armu_host_statfs), 96);
  CHECK_EQ(offsetof(armu_host_stat, file_identity), 64);
  CHECK_EQ(offsetof(armu_host_stat, reserved), 72);
  CHECK_EQ(offsetof(armu_host_statfs, reserved), 64);
}

TEST_CASE("a_restored_regular_file_requires_the_same_inode_and_a_persistent_identity_before_modification") {
  const char *unknown = "unimplemented restore of a regular file without a persistent host file identity";
  const char *replaced = "unimplemented restore of a file that was removed, renamed or replaced since the snapshot (the host cannot reopen it by its path)";
  uint64_t before = 7, after = 7;
  bool same_inode = true;
  bool change_times = false;
  const char *failure = nullptr;
  SUBCASE("the host reports the same generation") {}
  SUBCASE("the host guarantees its inode cannot be reused") { before = after = UINT64_MAX; }
  SUBCASE("the replacement has the same inode and another generation") { after = 8; failure = replaced; }
  SUBCASE("a descriptor time change also checks the generation") { change_times = true; after = 8; failure = replaced; }
  SUBCASE("the replacement has another inode and the same generation") { same_inode = false; failure = replaced; }
  SUBCASE("the old host writes only the original stat fields") { before = 0; failure = unknown; }
  SUBCASE("the new host writes only the original stat fields") { after = 0; failure = unknown; }
  SUBCASE("both hosts write only the original stat fields") { before = after = 0; failure = unknown; }

  Proc g;
  g.host.add("/file", false, "A");
  Node &file = g.host.files.at("/file");
  file.file_identity = before;
  g.table.fstat = [](void *u, int32_t fd, armu_host_stat *out) -> int32_t {
    armu_host_stat st = {};
    const int32_t r = kTable.fstat(u, fd, &st);
    if (r == 0) {
      // A callback compiled against the old ABI writes only bytes 0 through 63.
      memcpy(out, &st, offsetof(armu_host_stat, file_identity));
      if (st.file_identity != 0) out->file_identity = st.file_identity;
    }
    return r;
  };
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 2, 0}, 19)
      .sys(NR_read, {3, kBuf, 1}, 20)
      .sys(NR_write, {3, kBuf, 1}, 21);
  const uint64_t spin = c.here();
  c.spin();
  if (change_times) c.sys(NR_utimensat, {3, 0, 0, 0}, 22);
  else c.sys(NR_write, {3, kBuf, 1}, 22);
  c.sys(NR_close, {3}, 23).finish();
  g.start(c);
  g.put_str(kPath, "/file");
  stop_at_spin(g);
  REQUIRE_EQ(g.x(19), 3);
  REQUIRE_EQ(g.x(20), 1);
  REQUIRE_EQ(g.x(21), 1);
  REQUIRE_EQ(file.data, "AA");

  forget_handles(g);
  file.file_identity = after;
  if (!same_inode) file.ino++;
  file.data = "current";
  const int32_t candidate = g.host.next_fd;
  const uint64_t seeks = g.host.seeks;
  REQUIRE_EQ(armu_linux_after_restore(g.p), ARMU_OK);
  REQUIRE_EQ(g.host.next_fd, candidate);
  leave_spin(g, spin);
  g.run();
  if (failure) {
    CHECK_EQ(g.result, ARMU_LINUX_STOP);
    CHECK_EQ(g.out.reason, ARMU_STOP_UNIMPLEMENTED);
    CHECK_EQ(std::string(armu_linux_message(g.p)), failure);
    CHECK_EQ(file.data, "current");
    CHECK_EQ(g.host.seeks, seeks);
    CHECK_EQ(g.host.atime_ns, -1);
    CHECK_EQ(g.host.mtime_ns, -1);
  } else {
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(22), 1);
    CHECK_EQ(g.x(23), 0);
    CHECK_EQ(file.data, "currentA");
    CHECK_EQ(g.host.seeks, seeks + 1);
  }
  REQUIRE_EQ(g.host.closed.size(), 1);
  CHECK_EQ(g.host.closed.front(), candidate);
  CHECK(g.host.opens.empty());
}

TEST_CASE("a_restored_directory_is_checked_before_openat_can_truncate_its_child") {
  Proc g;
  g.host.add("/dir", true);
  g.host.add("/dir/file", false, "contents");
  Node &dir = g.host.files.at("/dir");
  dir.file_identity = 12;
  uint64_t after = 12;
  const char *failure = nullptr;
  SUBCASE("the directory has the same generation") {}
  SUBCASE("the directory has another generation") {
    after = 13;
    failure = "unimplemented restore of a file that was removed, renamed or replaced since the snapshot (the host cannot reopen it by its path)";
  }
  SUBCASE("the new host cannot identify the directory") {
    after = 0;
    failure = "unimplemented restore of a directory without a persistent host file identity";
  }
  g.table.open = [](void *u, const char *path, size_t len, uint32_t flags, uint32_t mode) -> int32_t {
    const int32_t fd = kTable.open(u, path, len, flags, mode);
    if (fd >= 0 && (flags & ARMU_HOST_O_TRUNC)) fk(u).files.at(std::string(path, len)).data.clear();
    return fd;
  };
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, kODirectory, 0}, 19);
  const uint64_t spin = c.here();
  c.spin().sys(NR_openat, {3, kPath2, kOWronly | 01000, 0}, 20).finish();   // O_TRUNC
  g.start(c);
  g.put_str(kPath, "/dir");
  g.put_str(kPath2, "file");
  stop_at_spin(g);
  REQUIRE_EQ(g.x(19), 3);
  forget_handles(g);
  dir.file_identity = after;
  REQUIRE_EQ(armu_linux_after_restore(g.p), ARMU_OK);
  leave_spin(g, spin);
  g.run();
  if (failure) {
    CHECK_EQ(g.result, ARMU_LINUX_STOP);
    CHECK_EQ(g.out.reason, ARMU_STOP_UNIMPLEMENTED);
    CHECK_EQ(std::string(armu_linux_message(g.p)), failure);
    CHECK_EQ(g.host.files.at("/dir/file").data, "contents");
    REQUIRE_EQ(g.host.closed.size(), 1);
    CHECK_EQ(g.host.closed.front(), 3);
    CHECK_EQ(g.host.next_fd, 4);   // the candidate directory was the only open
  } else {
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(20), 4);
    CHECK(g.host.files.at("/dir/file").data.empty());
  }
}

namespace {
int dirty_tails = 0;   // calls that found a non-zero word in the reserved tail
int tail_calls = 0;    // calls the three hooks took
template <class S> void leave_dirt(S *out) {
  tail_calls++;
  for (uint64_t w : out->reserved) if (w) dirty_tails++;
  for (uint64_t &w : out->reserved) w = ~0ull;
}
}  // namespace

TEST_CASE("test_the_layer_zeroes_the_reserved_tail_before_every_stat_fstat_and_statfs") {
  Proc g;
  g.host.add("/d", true);
  g.host.add("/d/a", false, "xyz");
  g.table.stat = [](void *u, const char *path, size_t len, uint32_t flags, armu_host_stat *out) -> int32_t {
    CHECK_EQ(out->file_identity, 0);
    const int32_t r = kTable.stat(u, path, len, flags, out);
    out->file_identity = 99;
    leave_dirt(out);
    return r;
  };
  g.table.fstat = [](void *u, int32_t fd, armu_host_stat *out) -> int32_t {
    CHECK_EQ(out->file_identity, 0);
    const int32_t r = kTable.fstat(u, fd, out);
    out->file_identity = 99;
    leave_dirt(out);
    return r;
  };
  g.table.statfs = [](void *u, const char *path, size_t len, armu_host_statfs *out) -> int32_t {
    const int32_t r = kTable.statfs(u, path, len, out);
    leave_dirt(out);
    return r;
  };
  dirty_tails = 0;
  tail_calls = 0;
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath + 64, 0x41, 0644}, 23)   // O_CREAT of "/d/": two stats on one structure
      .sys(NR_newfstatat, {kAtFdcwd, kPath, kBuf, 0}, 19)
      .sys(NR_newfstatat, {kAtFdcwd, kPath, kBuf, 0}, 20)
      .sys(80, {1, kBuf + 256}, 21)                // fstat of standard output
      .sys(43, {kPath, kBuf + 512}, 22)            // statfs
      .finish();
  g.start(c);
  g.put_str(kPath, "/d/a");
  g.put_str(kPath + 64, "/d/");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(23), -ARMU_ERRNO_EISDIR);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.x(22), 0);
  CHECK_GE(tail_calls, 6);
  CHECK_EQ(dirty_tails, 0);
}
