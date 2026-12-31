#include "../linux_fixture.h"

namespace {

constexpr uint64_t kTerm = kBuf + 256, kSize = kBuf + 320, kGroup = kBuf + 352, kMask = kBuf + 384;
constexpr uint64_t kGet = 0x5401, kSet = 0x5402, kWin = 0x5413;
constexpr uint32_t kIn = ARMU_HOST_POLL_IN, kOut = ARMU_HOST_POLL_OUT, kHup = ARMU_HOST_POLL_HUP;

struct Terminal : Proc {
  void load(Guest &c) {
    start(c, kSmallMem);
    REQUIRE_EQ(armu_linux_pty_master_open_stdio(p, 24, 80), 0);
    CHECK(host.closed == std::vector<int32_t>{0, 1, 2});
    put_str(kPath, "/dev/tty");
    put_str(kPath2, "/dev/pts/0");
  }
  void wait() {
    REQUIRE_EQ(step(1000000), ARMU_LINUX_WAIT);
    CHECK_EQ(out.timeout_ns, -1);
  }
  int poll(uint32_t mask = ~0u) { return armu_linux_pty_master_poll(p, 0, mask); }
  int send(const std::string &s) { return armu_linux_pty_master_write(p, 0, s.data(), s.size()); }
  std::string take() {
    char buf[4096];
    const int n = armu_linux_pty_master_read(p, 0, buf, SIZE_MAX);
    REQUIRE_GT(n, 0);
    return std::string(buf, n);
  }
  int close() { return armu_linux_pty_master_close(p, 0); }
};

TEST_CASE("pty_master_controls_the_session_and_echoes_before_a_step") {
  Guest c;
  c.sys(NR_getsid, {0}, 19).sys(NR_getpgid, {0}, 20)
      .sys(NR_openat, {kAtFdcwd, kPath, 2}, 21).sys(NR_openat, {kAtFdcwd, kPath2, 2}, 22);
  for (unsigned fd = 0; fd < 5; ++fd) c.sys(NR_ioctl, {fd, kGet, kTerm}, 23 + fd);
  c.sys(NR_ioctl, {3, kWin, kSize}).sys(NR_ioctl, {4, 0x540f, kGroup})
      .sys(NR_read, {0, kBuf, 32}, 28).sys(NR_write, {2, kBuf, 3}, 29).finish();
  Terminal g;
  g.host.add("/dev/tty", false);
  g.host.files["/dev/tty"].rdev = 0x500;
  g.load(c);
  g.wait();
  CHECK_EQ(g.x(19), 100);
  CHECK_EQ(g.x(20), 100);
  CHECK_EQ(g.x(21), 3);
  CHECK_EQ(g.x(22), 4);
  for (unsigned r = 23; r <= 27; ++r) CHECK_EQ(g.x(r), 0);
  CHECK_EQ(g.get32(kTerm + 12) & 11, 11);
  CHECK_EQ(g.get64(kSize), 24 + (80 << 16));
  CHECK_EQ(g.get32(kGroup), 100);
  CHECK_EQ(g.poll(), kOut);
  char byte;
  CHECK_EQ(armu_linux_pty_master_read(g.p, 0, &byte, 1), -kEagain);
  CHECK_EQ(g.send("hi"), 2);
  CHECK_EQ(g.take(), "hi");
  g.wait();
  CHECK_EQ(g.send("\r"), 1);
  CHECK_EQ(g.take(), "\r\n");
  REQUIRE_EQ(g.step(100000), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(28), 3);
  CHECK_EQ(g.x(29), 3);
  CHECK_EQ(text(g, kBuf, 3), "hi\n");
  CHECK_EQ(g.poll(), kIn | kHup);
  CHECK_EQ(g.take(), "hi\r\n");
  CHECK_EQ(g.poll(), kHup);
  CHECK_EQ(armu_linux_pty_master_read(g.p, 0, &byte, 1), -ARMU_ERRNO_EIO);
  CHECK_EQ(g.send("x"), -ARMU_ERRNO_EIO);
  CHECK_EQ(armu_linux_pty_master_resize(g.p, 0, 42, 80), -ARMU_ERRNO_EIO);
  CHECK_EQ(g.close(), 0);
}

TEST_CASE("pty_master_raw_input_preserves_bytes_and_epoll_edges") {
  Guest c;
  c.sys(NR_ioctl, {0, kSet, kTerm}).sys(NR_epoll_create1, {0}).sys(NR_epoll_ctl, {3, 1, 0, kIov})
      .sys(NR_epoll_pwait, {3, kIov + 32, 1, ~0ull, 0, 8}, 19)
      .sys(NR_epoll_pwait, {3, kIov + 32, 1, 0, 0, 8}, 20)
      .sys(NR_read, {0, kBuf, 3}, 21).sys(NR_epoll_pwait, {3, kIov + 32, 1, ~0ull, 0, 8}, 22)
      .sys(NR_read, {0, kBuf + 3, 4096}, 23).sys(NR_read, {0, kIov + 64, 4096}, 24).finish();
  Terminal g;
  g.load(c);
  const uint8_t min = 1;
  g.put(kTerm + 23, &min, 1);
  const uint32_t events = 0x80000001;
  g.put(kIov, &events, 4);
  g.wait();
  CHECK_EQ(g.send(std::string("\0\3\r", 3)), 3);
  g.wait();
  CHECK_EQ(g.x(19), 1);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), 3);
  CHECK_EQ(g.get32(kBuf), 0x0d0300);
  std::string chunk(4097, 'a');
  for (int i = 0; i < 4; ++i) REQUIRE_EQ(g.send(chunk), 4096);
  REQUIRE_EQ(g.send(chunk), 4095);
  CHECK_EQ(g.poll(), 0);
  CHECK_EQ(g.send("x"), -kEagain);
  REQUIRE_EQ(g.step(100000), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(22), 1);
  CHECK_EQ(g.x(23), 4095);
  CHECK_EQ(g.x(24), 4095);
}

TEST_CASE("pty_master_drain_resumes_a_partial_writev") {
  Guest c;
  c.sys(NR_writev, {1, kIov, 2}, 19).finish();
  Terminal g;
  g.load(c);
  const uint64_t parts[] = {kIov + 64, 6000, kIov + 6064, 4000};
  g.put(kIov, parts, sizeof parts);
  const auto bytes = std::string(6000, 'a') + std::string(4000, 'b');
  g.put(kIov + 64, bytes.data(), bytes.size());
  g.wait();
  std::string taken = g.take();
  REQUIRE_EQ(g.step(100000), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 10000);
  taken += g.take();
  taken += g.take();
  CHECK(taken == bytes);
}

TEST_CASE("pty_master_drain_releases_deferred_echo_with_full_pending_input") {
  Guest c;
  c.sys(NR_write, {1, kIov, 8192}, 19).sys(NR_read, {0, kBuf, 4096}, 20).finish();
  Terminal g;
  g.load(c);
  const std::string output(8192, 'o');
  g.put(kIov, output.data(), output.size());
  g.wait();
  REQUIRE_EQ(g.x(19), 8192);
  std::string edits, echo;
  for (int i = 0; i < 2048; ++i) {
    edits += "a\177";
    echo += "a\b \b";
  }
  REQUIRE_EQ(g.send(edits), 4096);
  REQUIRE_EQ(g.send(std::string(4095, 'b')), 4095);
  REQUIRE_EQ(g.send("\177\n" + std::string(4094, 'c')), 4096);
  for (int i = 0; i < 3; ++i) REQUIRE_EQ(g.send(std::string(4096, 'c')), 4096);
  REQUIRE_EQ(g.send("x"), -kEagain);
  for (int i = 0; i < 2; ++i) REQUIRE(g.take() == output.substr(4096 * i, 4096));
  REQUIRE_EQ(g.poll(), kIn);
  for (int i = 0; i < 2; ++i) CHECK(g.take() == echo.substr(4096 * i, 4096));
  CHECK_EQ(g.poll(), kIn | kOut);
  CHECK_EQ(g.send("x"), 1);
  REQUIRE_EQ(g.step(100000), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), 4095);
  CHECK(text(g, kBuf, 4095) == std::string(4094, 'b') + "\n");
}

TEST_CASE("pty_master_drain_respects_stopped_output") {
  Guest c;
  Terminal g;
  g.load(c.finish());
  REQUIRE_EQ(g.send("a\023b"), 3);
  CHECK_EQ(g.take(), "a");
  CHECK_EQ(g.poll(), kOut);
  char byte;
  CHECK_EQ(armu_linux_pty_master_read(g.p, 0, &byte, 1), -kEagain);
  REQUIRE_EQ(g.send("\021"), 1);
  CHECK_EQ(g.take(), "b");
}

TEST_CASE("pty_master_reopen_clears_hangup") {
  Guest c;
  for (unsigned fd = 0; fd < 3; ++fd) c.sys(NR_close, {fd});
  c.sys(NR_nanosleep, {kBuf, 0}).sys(NR_openat, {kAtFdcwd, kPath2, 2}, 19)
      .sys(NR_read, {0, kBuf, 2}, 20).finish();
  Terminal g;
  g.host.sleep_again = true;
  g.load(c);
  const uint64_t sec = 1;
  g.put(kBuf, &sec, 8);
  REQUIRE_EQ(g.step(100000), ARMU_LINUX_WAIT);
  CHECK_EQ(g.poll(), kOut | kHup);
  char byte;
  CHECK_EQ(armu_linux_pty_master_read(g.p, 0, &byte, 1), -ARMU_ERRNO_EIO);
  CHECK_EQ(g.send("x"), 1);
  CHECK_EQ(g.poll(), kIn | kOut | kHup);
  CHECK_EQ(g.take(), "x");
  CHECK_EQ(armu_linux_pty_master_read(g.p, 0, &byte, 1), -ARMU_ERRNO_EIO);
  g.host.now_ns += 1000000000;
  g.wait();
  CHECK_EQ(g.poll(), kOut);
  CHECK_EQ(g.send("\n"), 1);
  REQUIRE_EQ(g.step(100000), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), 2);
}

TEST_CASE("pty_master_hangup_ends_a_pending_read_then_reads_eof") {
  Guest c;
  c.sys(NR_rt_sigprocmask, {0, kMask, 0, 8}).sys(NR_read, {0, kBuf, 1}, 19)
      .sys(NR_read, {0, kBuf, 1}, 20).sys(NR_write, {1, kBuf, 1}, 21).sys(NR_openat, {kAtFdcwd, kPath2, 2}, 22).finish();
  Terminal g;
  g.load(c);
  const uint64_t mask = 1;
  g.put(kMask, &mask, 8);
  g.wait();
  CHECK_EQ(g.close(), 0);
  REQUIRE_EQ(g.step(100000), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -ARMU_ERRNO_EIO);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), -ARMU_ERRNO_EIO);
  CHECK_EQ(g.x(22), -kEnoent);
}

TEST_CASE("pty_master_signals_only_the_foreground_group") {
  Guest c;
  c.sys(NR_rt_sigprocmask, {0, kMask, 0, 8}).sys(NR_pipe2, {kIov, 0}).fork()
      .sys(NR_rt_sigtimedwait, {kMask, kBuf, 0, 8}).sys(NR_write, {4, kBuf, 12})
      .sys(NR_rt_sigtimedwait, {kMask, kBuf, 0, 8}).sys(NR_write, {4, kBuf, 12})
      .sys(NR_ioctl, {0, kWin, kSize}).sys(NR_write, {4, kSize, 8}).sys(NR_write, {1, kPath, 1})
      .sys(NR_rt_sigtimedwait, {kMask, kBuf, 0, 8}).sys(NR_write, {4, kBuf, 12})
      .sys(NR_rt_sigtimedwait, {kMask, kBuf, kIov + 32, 8}).sys(NR_write, {4, kBuf, 12}).finish()
      .parent().sys(NR_setpgid, {101, 101}, 19).sys(NR_ioctl, {0, 0x5410, kGroup}, 20)
      .sys(NR_ioctl, {0, 0x540f, kGroup + 4}, 21).sys(NR_write, {2, kPath, 1})
      .sys(NR_wait4, {101, kIov, 0, 0}, 22).sys(NR_close, {4}).sys(NR_read, {3, kBuf, 64}, 23)
      .sys(NR_rt_sigtimedwait, {kMask, 0, kIov + 32, 8}, 24).finish();
  Terminal g;
  g.load(c);
  const uint64_t mask = 3 | (1 << 17) | (1 << 27), child = 101;
  g.put(kMask, &mask, 8);
  g.put(kGroup, &child, 8);
  g.wait();
  CHECK_EQ(g.take(), "/");
  CHECK_EQ(g.send("\3"), 1);
  g.wait();
  CHECK_EQ(g.take(), "^C");
  CHECK_EQ(armu_linux_pty_master_resize(g.p, 0, 43, 123), 0);
  g.wait();
  CHECK_EQ(g.take(), "/");
  CHECK_EQ(armu_linux_pty_master_resize(g.p, 0, 43, 123), 0);
  g.wait();
  CHECK_EQ(g.close(), 0);
  REQUIRE_EQ(g.step(1000000), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.get32(kGroup + 4), child);
  CHECK_EQ(g.x(22), child);
  CHECK_EQ(g.x(23), 56);
  CHECK_EQ(g.get32(kBuf), 2);
  CHECK_EQ(g.get32(kBuf + 12), 28);
  CHECK_EQ(g.get64(kBuf + 24), 43 + (123 << 16));
  CHECK_EQ(g.get32(kBuf + 32), 1);
  CHECK_EQ(g.get32(kBuf + 44), 18);
  for (unsigned at : {8, 20, 40, 52}) CHECK_EQ(g.get32(kBuf + at), 128);
  CHECK_EQ(g.x(24), -kEagain);
}

TEST_CASE("pty_master_background_read_resets_the_stretch_even_when_it_stops_the_job") {
  Guest c;
  c.fork();
  c.code.insert(c.code.end(), 128, 0xd503201f);  // nop, enough to earn a stretch of 256
  c.sys(NR_read, {0, kBuf, 1}).finish()
      .parent().sys(NR_setpgid, {101, 101}).sys(NR_wait4, {101, kIov, 0, 0}).finish();
  Terminal g;
  g.exact_budget = 1;
  static std::vector<uint32_t> words;
  words.clear();
  g.table.job_change = [](void *, int32_t pid, int32_t, uint32_t word) {
    REQUIRE_EQ(pid, 101);
    words.push_back(word);
  };
  g.load(c);
  constexpr uint64_t first = ARMU_LINUX_CALL_COST + 128;
  REQUIRE_EQ(g.step(3 * first), ARMU_LINUX_YIELD);  // fork, setpgid, wait4
  REQUIRE_EQ(g.step(128 + 256 + ARMU_LINUX_CALL_COST), ARMU_LINUX_YIELD);
  REQUIRE(words == std::vector<uint32_t>{0x157f});  // SIGTTIN
  // Resume before the scheduler can rotate away from the child. Its retry stops again.
  REQUIRE_EQ(armu_linux_send_signal(g.p, 101, 0, 18), ARMU_OK);
  REQUIRE_EQ(g.step(first), ARMU_LINUX_YIELD);
  CHECK_EQ(armu_linux_charged(g.p), first);
  CHECK(words == std::vector<uint32_t>{0x157f, 0xffff, 0x157f});
}

TEST_CASE("pty_master_close_continues_a_stopped_foreground_reader_even_with_hup_and_cont_blocked") {
  Guest c;
  // Keep the child in front after WUNTRACED. Its read is still pinned when the master goes away.
  c.sys(NR_rt_sigprocmask, {0, kMask, 0, 8}).sys(NR_pipe2, {kIov, 0}).fork()
      .sys(NR_read, {0, kBuf, 1})
      .sys(NR_rt_sigtimedwait, {kMask, kBuf, kIov + 32, 8})
      .sys(NR_rt_sigtimedwait, {kMask, kBuf + 128, kIov + 32, 8})
      .sys(NR_write, {4, kBuf, 140}).finish()
      .parent().sys(NR_setpgid, {101, 101}, 19).sys(NR_ioctl, {0, 0x5410, kGroup}, 20)
      .sys(NR_wait4, {101, kIov + 8, 2, 0}, 21).sys(NR_wait4, {101, kIov + 12, 0, 0}, 22)
      .sys(NR_close, {4}).sys(NR_read, {3, kBuf, 140}, 23).sys(NR_rt_sigpending, {kSize, 8}).finish();
  Terminal g;
  g.load(c);
  const uint64_t mask = 1 | (1 << 17);
  const uint32_t child = 101;
  g.put(kMask, &mask, sizeof mask);
  g.put(kGroup, &child, sizeof child);
  g.wait();
  REQUIRE_EQ(g.x(19), 0);
  REQUIRE_EQ(g.x(20), 0);
  REQUIRE_EQ(g.send("\032"), 1);
  g.wait();
  CHECK_EQ(g.take(), "^Z");
  REQUIRE_EQ(g.x(21), child);
  CHECK_EQ(g.get32(kIov + 8), 0x147f);  // SIGTSTP
  REQUIRE_EQ(g.close(), 0);
  REQUIRE_EQ(g.step(1000000), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(22), child);
  CHECK_EQ(g.get32(kIov + 12), 0);
  REQUIRE_EQ(g.x(23), 140);
  CHECK_EQ(g.get32(kBuf), 1);
  CHECK_EQ(g.get32(kBuf + 128), 18);
  CHECK_EQ(g.get32(kBuf + 8), 128);  // SI_KERNEL
  CHECK_EQ(g.get32(kBuf + 136), 128);
  CHECK_EQ(g.get64(kSize) & mask, 0);
}

TEST_CASE("pty_master_input_cannot_resume_a_stopped_reader_that_left_the_session") {
  Guest c;
  // TIOCSPGRP names the child before setsid. Neither its host wait nor its old foreground slot can now wake it.
  c.sys(NR_pipe2, {kIov, 0}).fork()
      .sys(NR_read, {3, kPath, 1}).sys(NR_setsid, {}).sys(NR_read, {0, kBuf, 1}).finish()
      .parent().sys(NR_ioctl, {0, 0x5410, kGroup}, 19).sys(NR_write, {4, kPath, 1})
      .sys(NR_wait4, {101, kIov, 0, 0}).finish();
  Terminal g;
  g.load(c);
  const uint32_t child = 101;
  g.put(kGroup, &child, sizeof child);
  g.wait();
  REQUIRE_EQ(g.x(19), 0);
  REQUIRE_EQ(armu_linux_send_signal(g.p, child, 0, 19), ARMU_OK);
  CHECK_EQ(g.step(1000000), ARMU_LINUX_STOP);
  CHECK_EQ(g.out.reason, ARMU_STOP_DEADLOCK);
}

TEST_CASE("pty_master_resize_reaches_a_new_session_but_close_only_hangs_up_the_attached_session") {
  Guest c;
  c.sys(NR_rt_sigprocmask, {0, kMask, 0, 8}).sys(NR_pipe2, {kIov, 0}).sys(NR_pipe2, {kIov + 8, 0}).fork()
      .sys(NR_read, {3, kPath, 1}).sys(NR_setsid, {}).sys(NR_rt_sigtimedwait, {kMask, kBuf, 0, 8})
      .sys(NR_read, {0, kPath, 1}).sys(NR_rt_sigpending, {kBuf + 128, 8}).sys(NR_write, {6, kBuf, 136}).finish()
      .parent().sys(NR_ioctl, {0, 0x5410, kGroup}, 19).sys(NR_write, {4, kPath, 1})
      .sys(NR_read, {5, kBuf, 136}, 20).finish();
  Terminal g;
  g.load(c);
  const uint64_t mask = 1 | (1 << 17) | (1 << 27);
  const uint32_t child = 101;
  g.put(kMask, &mask, 8);
  g.put(kGroup, &child, 4);
  g.wait();
  REQUIRE_EQ(armu_linux_pty_master_resize(g.p, 0, 25, 80), 0);
  g.wait();
  REQUIRE_EQ(g.close(), 0);
  REQUIRE_EQ(g.step(1000000), ARMU_LINUX_EXIT);
  REQUIRE_EQ(g.x(19), 0);
  REQUIRE_EQ(g.x(20), 136);
  CHECK_EQ(g.get32(kBuf), 28);
  CHECK_EQ(g.get64(kBuf + 128) & mask, 0);
}

TEST_CASE("pty_master_close_does_not_signal_again_on_session_leader_exit") {
  Guest c;
  // A child takes the terminal so the initial process can wait for the leader's exit.
  c.sys(NR_rt_sigprocmask, {0, kMask, 0, 8}).sys(NR_pipe2, {kIov, 0}).sys(NR_pipe2, {kIov + 8, 0})
      .fork().sys(NR_setsid, {}).sys(NR_ioctl, {0, 0x540e, 1}).fork()
      .sys(NR_rt_sigtimedwait, {kMask, kBuf, 0, 8}).sys(NR_rt_sigtimedwait, {kMask, kBuf + 128, 0, 8})
      // Consume both signals before letting the leader exit, then wait for its parent to reap it.
      .sys(NR_write, {4, kPath, 1}).sys(NR_read, {5, kPath, 1})
      .sys(NR_rt_sigpending, {kBuf + 256, 8}).sys(NR_write, {4, kBuf, 264}).finish()
      .parent().sys(NR_read, {3, kPath, 1}).finish()
      .parent().sys(NR_wait4, {101, kIov, 0, 0}, 19).sys(NR_write, {6, kPath, 1})
      .sys(NR_read, {3, kBuf, 264}, 20).finish();
  Terminal g;
  g.load(c);
  const uint64_t mask = 1 | (1 << 17);
  g.put(kMask, &mask, 8);
  g.wait();
  REQUIRE_EQ(g.close(), 0);
  REQUIRE_EQ(g.step(1000000), ARMU_LINUX_EXIT);
  REQUIRE_EQ(g.x(19), 101);
  REQUIRE_EQ(g.x(20), 264);
  CHECK_EQ(g.get32(kBuf), 1);
  CHECK_EQ(g.get32(kBuf + 128), 18);
  CHECK_EQ(g.get64(kBuf + 256) & mask, 0);
}

TEST_CASE("pty_master_rejects_conflicts_and_invalid_calls_without_consuming_startup") {
  CHECK_EQ(armu_linux_pty_master_open_stdio(nullptr, 1, 1), -kEinval);
  Proc empty;
  empty.make(kSmallMem);
  CHECK_EQ(armu_linux_pty_master_open_stdio(empty.p, 1, 1), -kEperm);
  Guest c;
  Terminal g;
  g.host_devices = 1;
  g.start(c.finish(), kSmallMem);
  auto open = [&]() { return armu_linux_pty_master_open_stdio(g.p, 24, 80); };
  CHECK_EQ(armu_linux_pty_master_open_stdio(g.p, 0, 1), -kEinval);
  CHECK_EQ(armu_linux_pty_master_open_stdio(g.p, 1, 65536), -kEinval);
  g.host.broken_stat = "/dev/tty";
  g.host.broken_error = -kEacces;
  CHECK_EQ(open(), -ARMU_ERRNO_EIO);
  g.host.broken_stat.clear();
  g.host.add("/dev/tty", false);
  g.host.files["/dev/tty"].rdev = 0x500;
  CHECK_EQ(open(), -kEinval);
  CHECK(strstr(armu_linux_message(g.p), "host_devices") != nullptr);
  CHECK(strstr(armu_linux_message(g.p), "/dev/tty") != nullptr);
  CHECK(g.host.closed.empty());
  g.host.files.erase("/dev/tty");
  REQUIRE_EQ(open(), 0);
  CHECK_EQ(open(), -kEexist);
  CHECK_EQ(armu_linux_pty_master_resize(g.p, 0, UINT32_MAX, 1), -kEinval);
  CHECK_EQ(armu_linux_pty_master_write(g.p, 0, nullptr, 0), 0);
  CHECK_EQ(armu_linux_pty_master_read(g.p, 0, nullptr, 0), 0);
  CHECK_EQ(armu_linux_pty_master_write(g.p, 0, nullptr, 1), -kEinval);
  CHECK_EQ(armu_linux_pty_master_read(g.p, 0, nullptr, 1), -kEinval);
  CHECK_EQ(armu_linux_pty_master_read(g.p, -1, nullptr, 1), -kEbadf);
  CHECK_EQ(armu_linux_pty_master_poll(g.p, 1, 0), -kEbadf);
  CHECK_EQ(g.close(), 0);
  CHECK_EQ(g.close(), -kEbadf);
  CHECK_EQ(open(), -kEexist);
  g.step(100000);
  CHECK_EQ(open(), -kEperm);
}

TEST_CASE("pty_master_budget_returns_after_both_ends_close") {
  Guest c;
  c.sys(NR_rt_sigprocmask, {0, kMask, 0, 8});
  for (int i = 0; i < 256; ++i) c.sys(NR_openat, {kAtFdcwd, kPath, 2}, 19);
  c.sys(NR_read, {0, kBuf, 1}).sys(NR_openat, {kAtFdcwd, kPath, 2}, 20)
      .sys(NR_close, {0}).sys(NR_close, {1}).sys(NR_close, {2})
      .sys(NR_openat, {kAtFdcwd, kPath, 2}, 21).sys(NR_openat, {kAtFdcwd, kPath, 2}, 22).finish();
  Terminal g;
  g.load(c);
  g.put_str(kPath, "/dev/ptmx");
  const uint64_t mask = 1;
  g.put(kMask, &mask, 8);
  g.wait();
  CHECK_EQ(g.close(), 0);
  REQUIRE_EQ(g.step(100000), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -ARMU_ERRNO_ENOSPC);
  CHECK_EQ(g.x(20), -ARMU_ERRNO_ENOSPC);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.x(22), -ARMU_ERRNO_ENOSPC);
}

TEST_CASE("pty_master_guest_only_read_still_deadlocks") {
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 2}, 19).sys(NR_read, {3, kBuf, 1}).finish();
  Proc g;
  g.start(c, kSmallMem);
  g.put_str(kPath, "/dev/ptmx");
  CHECK_EQ(g.step(100000), ARMU_LINUX_STOP);
  CHECK_EQ(g.out.reason, ARMU_STOP_DEADLOCK);
}

TEST_CASE("pty_master_guards_host_callbacks_and_nonblocking_writes") {
  Guest c;
  c.sys(NR_fcntl, {1, 4, 04000}).sys(NR_write, {2, kIov, 9000}, 19).sys(NR_write, {1, kIov, 1}, 20).finish();
  Terminal g;
  g.table.close = [](void *u, int32_t fd) -> int32_t {
    auto &host = fk(u);
    host.reentered_run = armu_linux_pty_master_poll(host.notify, 0, 0);
    return kTable.close(u, fd);
  };
  g.start(c, kSmallMem);
  g.host.notify = g.p;
  REQUIRE_EQ(armu_linux_pty_master_open_stdio(g.p, 1, 65535), 0);
  CHECK_EQ(g.host.reentered_run, -ARMU_ERRNO_EIO);
  REQUIRE_EQ(g.step(100000), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 8192);
  CHECK_EQ(g.x(20), -kEagain);
}

TEST_CASE("terminal_sendfile_accepts_memory_files_and_can_supply_a_pipe") {
  Guest c;
  c.sys(NR_memfd_create, {kPath, 0}).sys(NR_write, {3, kBuf, 3})
      .sys(NR_sendfile, {1, 3, kSize, 3}, 19)
      .sys(NR_pipe2, {kIov, 0}).sys(NR_sendfile, {5, 0, 0, 8}, 20)
      .sys(NR_read, {4, kBuf, 8}, 21).finish();
  Terminal g;
  g.load(c);
  g.put_str(kBuf, "ab\n");
  REQUIRE_EQ(g.send("x\r"), 2);
  CHECK_EQ(g.take(), "x\r\n");
  REQUIRE_EQ(g.step(100000), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 3);
  CHECK_EQ(g.get64(kSize), 3);
  CHECK_EQ(g.x(20), 2);
  CHECK_EQ(g.x(21), 2);
  CHECK_EQ(text(g, kBuf, 2), "x\n");
  CHECK_EQ(g.take(), "ab\r\n");
}

TEST_CASE("terminal_sendfile_and_splice_use_the_line_discipline") {
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0}).sys(NR_pipe2, {kIov, 0})
      .sys(NR_sendfile, {1, 3, 0, 3}, 19)
      .sys(NR_splice, {0, 0, 5, 0, 8, 0}, 20)
      .sys(NR_splice, {4, 0, 1, 0, 8, 2}, 21)
      .sys(NR_sendfile, {1, 0, 0, 3}, 22)
      .sys(NR_sendfile, {1, 0, kSize, 3}, 23).finish();
  Terminal g;
  g.host.add("/data", false);
  g.host.files["/data"].data = "ab\n";
  g.load(c);
  g.put_str(kPath, "/data");
  REQUIRE_EQ(g.send("xy\r"), 3);
  CHECK_EQ(g.take(), "xy\r\n");
  REQUIRE_EQ(g.step(100000), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 3);
  CHECK_EQ(g.x(20), 3);
  CHECK_EQ(g.x(21), 3);
  CHECK_EQ(g.x(22), -kEinval);
  CHECK_EQ(g.x(23), -29);  // ESPIPE
  CHECK_EQ(g.take(), "ab\r\nxy\r\n");
}

TEST_CASE("pty_master_attributes_match_guest_ioctls_and_release_pending_input") {
  Guest c;
  c.sys(NR_ioctl, {0, 0x802c542a, kTerm}, 19).sys(NR_read, {0, kBuf, 8}, 20).finish();
  Terminal g;
  g.load(c);
  armu_linux_termios2 t{};
  CHECK_EQ(armu_linux_pty_master_getattr(g.p, 1, nullptr), -kEbadf);
  CHECK_EQ(armu_linux_pty_master_setattr(g.p, 0, nullptr), -kEinval);
  REQUIRE_EQ(armu_linux_pty_master_getattr(g.p, 0, &t), 0);
  CHECK_EQ(t.c_iflag, 0x500);
  CHECK_EQ(t.c_lflag, 0x8a3b);
  CHECK_EQ(t.c_ispeed, 38400);
  CHECK_EQ(t.c_cc[6], 1);
  t.c_lflag &= ~8u;
  t.c_cflag = 0x10f;
  t.c_ospeed = 123;
  t.c_cc[18] = 99;
  REQUIRE_EQ(armu_linux_pty_master_setattr(g.p, 0, &t), 0);
  CHECK_EQ(g.send("abc"), 3);
  CHECK_EQ(g.poll(), kOut);
  g.wait();
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.get32(kTerm + 8), 0xbf);
  CHECK_EQ(g.get32(kTerm + 12), 0x8a33);
  CHECK_EQ(g.get32(kTerm + 32) >> 24, 99);
  CHECK_EQ(g.get32(kTerm + 40), 38400);
  t.c_lflag &= ~2u;
  REQUIRE_EQ(armu_linux_pty_master_setattr(g.p, 0, &t), 0);
  REQUIRE_EQ(g.step(100000), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), 3);
  CHECK_EQ(text(g, kBuf, 3), "abc");
  CHECK_EQ(armu_linux_pty_master_setattr(g.p, 0, &t), -ARMU_ERRNO_EIO);
  CHECK_EQ(g.close(), 0);
  CHECK_EQ(armu_linux_pty_master_getattr(g.p, 0, &t), -kEbadf);
}

}  // namespace
