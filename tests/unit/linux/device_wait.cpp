// Tests of the waiting on the devices of the host (include/armuser/linux.h, "Devices of the host"): a read or a write of a character device that the host
// opened by path waits for the host when it answers ARMU_ERRNO_EAGAIN, ppoll, pselect6 and epoll ask the host what the device is ready for, and an ioctl
// that the host answers with ARMU_HOST_NOT_NOW waits and is made again with the same arguments.
#include "page_source.h"

namespace {

constexpr uint64_t kTty = 0x500, kZero = 0x105;   // the device numbers of /dev/tty (major 5) and /dev/zero (major 1)
constexpr uint64_t kORdwr = 2, kONonblock = 04000, kTiocgwinsz = 0x5413, kTcgets = 0x5401;
constexpr int64_t kEagainErrno = 11;

// The host's side of a device: its bytes are f.in, and it is full while f.err_full. A read with no byte answers EAGAIN, as a device with nothing to say does.
int32_t device_read(void *u, int32_t fd, void *buf, size_t n) {
  Fake &f = fk(u);
  if (fd < 3) return kTable.read(u, fd, buf, n);
  if (f.in.empty()) return -ARMU_ERRNO_EAGAIN;
  const size_t k = std::min(n, f.in.size());
  memcpy(buf, f.in.data(), k);
  f.in.erase(0, k);
  return (int32_t) k;
}
int32_t device_write(void *u, int32_t fd, const void *buf, size_t n) {
  Fake &f = fk(u);
  if (fd < 3) return kTable.write(u, fd, buf, n);
  if (f.err_full) return -ARMU_ERRNO_EAGAIN;
  f.err.append((const char *) buf, n);
  return (int32_t) n;
}
int32_t device_poll(void *u, int32_t fd, uint32_t events) {
  Fake &f = fk(u);
  if (fd < 3) return kTable.poll(u, fd, events);
  return (int32_t) (events & ~((f.in.empty() ? (uint32_t) ARMU_HOST_POLL_IN : 0u) | (f.err_full ? (uint32_t) ARMU_HOST_POLL_OUT : 0u)));
}

// A run whose host serves /dev/tty and /dev/zero as devices.
void with_devices(Proc &g, bool flag = true) {
  g.host_devices = flag ? 1 : 0;
  g.host.add("/dev", true);
  g.host.add("/dev/tty", false);
  g.host.files["/dev/tty"].rdev = kTty;
  g.host.add("/dev/zero", false);
  g.host.files["/dev/zero"].rdev = kZero;
  g.table.read = device_read;
  g.table.write = device_write;
  g.table.poll = device_poll;
}

// The first line of a guest: openat(AT_FDCWD, kPath, flags), which is fd 3 of the run.
Guest &open_device(Guest &c, uint64_t flags = kORdwr) { return c.sys(NR_openat, {kAtFdcwd, kPath, flags, 0}); }

}  // namespace

TEST_CASE("test_a_read_of_a_device_that_has_no_byte_waits_for_the_host") {
  Proc g;
  with_devices(g);
  Guest c;
  open_device(c).sys(NR_read, {3, kBuf, 16}, 19).finish();
  g.start(c);
  g.put_str(kPath, "/dev/tty");
  CHECK_EQ(g.step(), ARMU_LINUX_WAIT);
  CHECK_EQ(g.out.timeout_ns, -1);
  g.host.in = "abc";
  CHECK_EQ(g.step(), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 3);
  CHECK_EQ(text(g, kBuf, 3), "abc");
}

TEST_CASE("test_a_read_of_a_device_does_not_wait_without_the_flag_with_o_nonblock_or_for_a_memory_device") {
  Proc off, nonblock, memory;
  with_devices(off, false);
  with_devices(nonblock);
  with_devices(memory);
  Guest c;
  open_device(c).sys(NR_read, {3, kBuf, 16}, 19).finish();
  off.start(c);
  off.put_str(kPath, "/dev/tty");
  CHECK_EQ(off.step(), ARMU_LINUX_EXIT);
  CHECK_EQ(off.x(19), -kEagainErrno);
  Guest d;
  open_device(d, kORdwr | kONonblock).sys(NR_read, {3, kBuf, 16}, 19).finish();
  nonblock.start(d);
  nonblock.put_str(kPath, "/dev/tty");
  CHECK_EQ(nonblock.step(), ARMU_LINUX_EXIT);
  CHECK_EQ(nonblock.x(19), -kEagainErrno);
  memory.start(c);
  memory.put_str(kPath, "/dev/zero");
  CHECK_EQ(memory.step(), ARMU_LINUX_EXIT);
  CHECK_EQ(memory.x(19), -kEagainErrno);
}

TEST_CASE("test_a_write_to_a_device_that_has_no_room_waits_for_the_host") {
  Proc g;
  with_devices(g);
  Guest c;
  open_device(c).sys(NR_write, {3, kPath, 4}, 19).finish();
  g.start(c);
  g.put_str(kPath, "/dev/tty");
  g.host.err_full = true;
  CHECK_EQ(g.step(), ARMU_LINUX_WAIT);
  CHECK_EQ(g.host.err, "");
  g.host.err_full = false;
  CHECK_EQ(g.step(), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 4);
  CHECK_EQ(g.host.err, "/dev");
}

TEST_CASE("test_ppoll_pselect6_and_epoll_see_a_device_not_ready_and_then_ready") {
  Proc g;
  with_devices(g);
  Guest c;
  open_device(c)                                                       // fd 3
      .sys(NR_ppoll, {kIov, 1, kBuf, 0}, 19)                           // a timeout of zero: nothing
      .sys(NR_pselect6, {4, kIov + 0x40, 0, 0, kBuf, 0}, 20)
      .sys(NR_epoll_create1, {0}, 21)                                  // fd 4
      .sys(NR_epoll_ctl, {4, 1, 3, kIov + 0x80}, 22)                   // EPOLL_CTL_ADD
      .sys(NR_epoll_pwait, {4, kIov + 0xc0, 1, 0, 0, 8}, 23)
      .sys(NR_ppoll, {kIov, 1, 0, 0}, 24)                              // no timeout: waits for the host
      .sys(NR_pselect6, {4, kIov + 0x40, 0, 0, 0, 0}, 25)
      .sys(NR_epoll_pwait, {4, kIov + 0xc0, 1, ~0ull, 0, 8}, 26)
      .finish();
  g.start(c);
  g.put_str(kPath, "/dev/tty");
  const uint32_t fds[] = {3, 1}, event[] = {1, 0, 7, 0};               // POLLIN on fd 3; EPOLLIN with the data 7
  const uint64_t zero[2] = {0, 0}, set = 1 << 3;
  g.put(kIov, fds, sizeof fds);
  g.put(kIov + 0x40, &set, 8);
  g.put(kIov + 0x80, event, sizeof event);
  g.put(kBuf, zero, 16);
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  CHECK_EQ(g.out.timeout_ns, -1);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(22), 0);
  CHECK_EQ(g.x(23), 0);
  g.put(kIov + 0x40, &set, 8);
  g.host.in = "x";
  CHECK_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(24), 1);
  CHECK_EQ(g.get32(kIov + 4), 1 | 1 << 16);                            // revents POLLIN
  CHECK_EQ(g.x(25), 1);
  CHECK_EQ(g.get64(kIov + 0x40), set);
  CHECK_EQ(g.x(26), 1);
  CHECK_EQ(g.get32(kIov + 0xc0), 1);
  CHECK_EQ(g.get64(kIov + 0xc8), 7);
}

TEST_CASE("test_a_device_is_always_ready_for_poll_and_cannot_be_watched_by_epoll_without_the_flag") {
  Proc g;
  with_devices(g, false);
  Guest c;
  open_device(c).sys(NR_ppoll, {kIov, 1, kBuf, 0}, 19).sys(NR_epoll_create1, {0}, 20).sys(NR_epoll_ctl, {4, 1, 3, kIov + 0x80}, 21).finish();
  g.start(c);
  g.put_str(kPath, "/dev/tty");
  const uint32_t fds[] = {3, 1}, event[] = {1, 0, 7, 0};
  const uint64_t zero[2] = {0, 0};
  g.put(kIov, fds, sizeof fds);
  g.put(kIov + 0x80, event, sizeof event);
  g.put(kBuf, zero, 16);
  CHECK_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 1);
  CHECK_EQ(g.x(21), -kEperm);
}

TEST_CASE("test_an_ioctl_that_the_host_answers_not_now_waits_and_is_made_again_with_the_same_arguments") {
  Proc g;
  with_devices(g);
  std::vector<armu_host_ioctl_call> asked;
  std::vector<int32_t> fds;
  g.host.ioctl = [&](int32_t fd, const armu_host_ioctl_call &call) {
    asked.push_back(call);
    fds.push_back(fd);
    return asked.size() < 3 ? ARMU_HOST_NOT_NOW : 5;
  };
  Guest c;
  open_device(c, kORdwr | kONonblock).sys(NR_ioctl, {3, kTiocgwinsz, kBuf}, 19).finish();
  g.start(c);
  g.put_str(kPath, "/dev/tty");
  CHECK_EQ(g.step(), ARMU_LINUX_WAIT);
  CHECK_EQ(asked.size(), 1u);
  CHECK_EQ(g.step(), ARMU_LINUX_WAIT);
  CHECK_EQ(asked.size(), 2u);
  CHECK_EQ(g.step(), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 5);
  REQUIRE_EQ(asked.size(), 3u);
  for (const armu_host_ioctl_call &call : asked) {
    CHECK_EQ(call.request, kTiocgwinsz);
    CHECK_EQ(call.arg, kBuf);
    CHECK_EQ(call.tid, asked[0].tid);
    CHECK_EQ(call.status & kONonblock, kONonblock);
  }
  CHECK_EQ(fds[0], fds[2]);
}

TEST_CASE("test_an_ioctl_on_a_standard_stream_that_the_host_answers_not_now_waits_too") {
  Proc g;
  g.host_devices = 1;
  uint32_t calls = 0;
  g.host.ioctl = [&](int32_t, const armu_host_ioctl_call &) { return ++calls < 2 ? ARMU_HOST_NOT_NOW : 0; };
  Guest c;
  c.sys(NR_ioctl, {0, kTcgets, kBuf}, 19).finish();
  g.start(c);
  CHECK_EQ(g.step(), ARMU_LINUX_WAIT);
  CHECK_EQ(g.step(), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(calls, 2u);
}

namespace {

// An address whose page the guest never touches: it is in the source and not in memory until an accessor reaches it.
constexpr uint64_t kFar = kData + 0x8000;

// A page source that answers ARMU_HOST_FETCH_FIRST for the pages in `late` until the embedder of the test has fetched them.
struct LateSource : Store {
  std::set<uint64_t> late;   // block << 32 | page
  static int32_t give(void *user, uint32_t block, uint32_t page, uint32_t count, void *dst) {
    LateSource &s = *(LateSource *) user;
    for (uint32_t i = 0; i < count; i++)
      if (s.late.count((uint64_t) block << 32 | (page + i))) return ARMU_HOST_FETCH_FIRST;
    return Store::give(&s, block, page, count, dst);
  }
  uint64_t key_of(uint64_t addr) const { return (addr - armu::lnx::kGuestLo) / 4096; }
};

// A guest that makes one ioctl on fd 0, with each page of `far` in the source and not at hand, and a resident limit of one page.
void ioctl_with_late_pages(Proc &g, LateSource &s, const std::vector<uint64_t> &far, uint32_t word) {
  Guest c;
  c.spin().spin().sys(NR_ioctl, {0, kTcgets, kData}, 19).finish();
  g.start(c, kMemSize, 0, kImage);
  for (uint64_t addr : far) g.put(addr, &word, sizeof word);
  to_pause(g, c);
  s.fill(g.p);
  for (uint64_t addr : far) s.late.insert(s.key_of(addr));
  REQUIRE_EQ(armu_linux_set_page_source(g.p, LateSource::give, &s), ARMU_OK);
  REQUIRE_EQ(armu_linux_set_resident_limit(g.p, 4096), ARMU_OK);
  resume(g);
  to_pause(g, c);
  resume(g);
}
std::vector<armu_fetch_request> requests(const Proc &g) {
  size_t total = 0;
  REQUIRE_EQ(armu_linux_fetch_requests(g.p, 0, nullptr, 0, &total), ARMU_OK);
  std::vector<armu_fetch_request> r(total);
  REQUIRE_EQ(armu_linux_fetch_requests(g.p, 0, r.data(), r.size(), &total), ARMU_OK);
  return r;
}

}  // namespace

TEST_CASE("test_an_ioctl_whose_host_met_a_page_not_at_hand_is_made_again_after_the_fetch_and_reads_it") {
  Proc g;
  g.host_devices = 1;
  g.hostcall_region_size = 4096;
  LateSource s;
  uint32_t word = 0, calls = 0;
  int32_t read = 99;
  g.host.ioctl = [&](int32_t, const armu_host_ioctl_call &) {
    calls++;
    read = armu_linux_ioctl_read(g.p, kFar, &word, sizeof word);
    return read < 0 ? read : 7;
  };
  const uint32_t sent = 0x1234abcd;
  ioctl_with_late_pages(g, s, {kFar}, sent);
  g.run();
  REQUIRE_EQ(g.result, ARMU_LINUX_FETCH);
  CHECK_EQ(calls, 1u);
  CHECK_EQ(read, ARMU_HOST_FETCH_FIRST);
  const std::vector<armu_fetch_request> r = requests(g);
  REQUIRE_EQ(r.size(), 1u);
  CHECK_EQ(r[0].kind, (uint32_t) ARMU_FETCH_PAGES);
  CHECK_EQ(r[0].page, s.key_of(kFar));
  s.late.clear();
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(calls, 2u);
  CHECK_EQ(read, 0);
  CHECK_EQ(word, sent);
  CHECK_EQ(g.x(19), 7);
}

TEST_CASE("test_an_ioctl_whose_host_met_a_page_not_at_hand_to_write_is_made_again_after_the_fetch") {
  Proc g;
  g.host_devices = 1;
  g.hostcall_region_size = 4096;
  LateSource s;
  const uint32_t answer = 0x600dcafe;
  uint32_t calls = 0;
  g.host.ioctl = [&](int32_t, const armu_host_ioctl_call &) {
    calls++;
    const int32_t wrote = armu_linux_ioctl_write(g.p, kFar, &answer, sizeof answer);
    return wrote < 0 ? wrote : 3;
  };
  ioctl_with_late_pages(g, s, {kFar}, 1);
  g.run();
  REQUIRE_EQ(g.result, ARMU_LINUX_FETCH);
  s.late.clear();
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(calls, 2u);
  CHECK_EQ(g.x(19), 3);
  CHECK_EQ(g.get32(kFar), answer);
}

TEST_CASE("test_an_ioctl_that_answers_fetch_first_with_no_page_listed_stops_the_run_by_name") {
  Proc g;
  g.host_devices = 1;
  g.host.ioctl = [&](int32_t, const armu_host_ioctl_call &) { return ARMU_HOST_FETCH_FIRST; };
  Guest c;
  c.sys(NR_ioctl, {0, kTcgets, kBuf}, 19).finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(g.out.reason, (uint32_t) ARMU_STOP_HOST);
}

// The host reaches three pages of the source, one accessor call each, under a resident limit of one page: a page that an earlier round read stays until
// the call is done, so every round gets one page further.
TEST_CASE("test_an_ioctl_that_reaches_pages_by_separate_accessor_calls_under_a_resident_limit_gets_further_at_every_round") {
  Proc g;
  g.host_devices = 1;
  g.hostcall_region_size = 4096;
  LateSource s;
  const std::vector<uint64_t> pages = {kFar, kFar + 0x1000, kFar + 0x2000};
  uint32_t word = 0;
  g.host.ioctl = [&](int32_t, const armu_host_ioctl_call &) {
    for (uint64_t addr : pages) {
      const int32_t read = armu_linux_ioctl_read(g.p, addr, &word, sizeof word);
      if (read != 0) return read;
    }
    return 7;
  };
  ioctl_with_late_pages(g, s, pages, 0x1234abcd);
  int rounds = 0;
  for (; rounds < 8; rounds++) {
    g.run();
    if (g.result != ARMU_LINUX_FETCH) break;
    // The embedder gives only the pages it was asked for: a page evicted since is late again.
    for (uint64_t addr : pages) s.late.insert(s.key_of(addr));
    for (const armu_fetch_request &r : requests(g)) s.late.erase(r.page);
  }
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(rounds, 3);
  CHECK_EQ(g.x(19), 7);
}

TEST_CASE("test_a_notify_inside_a_step_wakes_a_thread_that_waits_for_a_device") {
  Proc g;
  with_devices(g);
  Guest c;
  open_device(c);
  thread(c, 0, kStacks).sys(NR_write, {2, kBuf, 1}).sys(NR_exit, {0}).parent().sys(NR_read, {3, kBuf + 0x40, 16}, 19).finish();
  g.start(c);
  g.put_str(kPath, "/dev/tty");
  g.host.err_full = true;
  g.host.arriving = "hi";
  g.host.notify = g.p;
  CHECK_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 2);
  CHECK_EQ(text(g, kBuf + 0x40, 2), "hi");
}

TEST_CASE("test_a_notify_inside_a_step_wakes_a_thread_that_waits_for_an_ioctl") {
  Proc g;
  with_devices(g);
  g.host.ioctl = [&](int32_t, const armu_host_ioctl_call &) { return g.host.in.empty() ? ARMU_HOST_NOT_NOW : 5; };
  Guest c;
  open_device(c);
  thread(c, 0, kStacks).sys(NR_write, {2, kBuf, 1}).sys(NR_exit, {0}).parent().sys(NR_ioctl, {3, kTiocgwinsz, kBuf + 0x40}, 19).finish();
  g.start(c);
  g.put_str(kPath, "/dev/tty");
  g.host.err_full = true;
  g.host.arriving = "hi";
  g.host.notify = g.p;
  CHECK_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 5);
}

namespace {

constexpr uint64_t kSigusr1 = 10, kSaRestart = 0x10000000, kHandlerSaw = kBuf + 0x300;

// A guest that waits in an ioctl of the device, which the host answers ARMU_HOST_NOT_NOW, with a handler for SIGUSR1 installed with `flags`; the signal is
// sent once it waits. `asked` counts the calls of the host.
void signal_during_an_ioctl_wait(Proc &g, uint64_t flags, uint32_t &asked) {
  with_devices(g);
  g.host.ioctl = [&](int32_t, const armu_host_ioctl_call &) {
    asked++;
    return ARMU_HOST_NOT_NOW;
  };
  Guest c;
  c.sys(NR_rt_sigaction, {kSigusr1, kBuf + 0x100, 0, 8});
  open_device(c).sys(NR_ioctl, {3, kTiocgwinsz, kBuf + 0x40}, 19).finish();
  const std::vector<uint64_t> act = add_handler(c, flags);
  g.start(c);
  g.put_str(kPath, "/dev/tty");
  g.put(kBuf + 0x100, act.data(), 32);
  REQUIRE_EQ(armu_linux_set_wait_for_signal(g.p, 1), ARMU_OK);
  REQUIRE_EQ(g.step(0), ARMU_LINUX_WAIT);
  REQUIRE_EQ(asked, 1u);
  REQUIRE_EQ(armu_linux_send_signal(g.p, 0, 0, kSigusr1), ARMU_OK);
}

}  // namespace

TEST_CASE("test_a_signal_ends_an_ioctl_wait_with_eintr_without_sa_restart") {
  Proc g;
  uint32_t asked = 0;
  signal_during_an_ioctl_wait(g, 0, asked);
  CHECK_EQ(g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(g.get64(kHandlerSaw), kSigusr1);
  CHECK_EQ(g.x(19), -kEintr);
  CHECK_EQ(asked, 2u);
}

TEST_CASE("test_a_signal_during_an_ioctl_wait_with_sa_restart_makes_the_ioctl_again_after_the_handler") {
  Proc g;
  uint32_t asked = 0;
  signal_during_an_ioctl_wait(g, kSaRestart, asked);
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  CHECK_EQ(g.get64(kHandlerSaw), kSigusr1);
  CHECK_EQ(asked, 3u);
}
