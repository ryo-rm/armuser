// Tests of the devices of the host (include/armuser/linux.h, "Devices of the host"): the ioctl of a guest on a standard stream or on a character device
// the host opened by path goes to the host table, and the host reaches the memory of the call through armu_linux_ioctl_read and armu_linux_ioctl_write.
#include "page_source.h"

namespace {

constexpr uint64_t kTiocgwinsz = 0x5413, kTcgets = 0x5401, kFionbio = 0x5421, kFioclex = 0x5451;
constexpr uint64_t kTty = 0x500, kZero = 0x105;   // the device numbers of /dev/tty (major 5) and /dev/zero (major 1)
constexpr int64_t kEnotty = 25, kEio = 5;
const uint16_t kWinsize[4] = {24, 80, 0, 0};

// A guest that makes one ioctl on fd 0 and keeps its answer in x19.
Guest ioctl_on_stdin(uint64_t request, uint64_t arg) {
  Guest c;
  c.sys(NR_ioctl, {0, request, arg}, 19).finish();
  return c;
}

}  // namespace

TEST_CASE("test_device_ioctl_goes_to_the_host_which_writes_the_answer_into_guest_memory") {
  Proc g;
  g.host_devices = 1;
  int32_t asked_fd = -1, written = 1;
  armu_host_ioctl_call seen = {};
  g.host.ioctl = [&](int32_t fd, const armu_host_ioctl_call &call) {
    asked_fd = fd;
    seen = call;
    written = armu_linux_ioctl_write(g.p, call.arg, kWinsize, sizeof kWinsize);
    return 0;
  };
  g.start(ioctl_on_stdin(kTiocgwinsz, kBuf));
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(written, 0);
  CHECK_EQ(asked_fd, 0);
  CHECK_EQ(seen.request, kTiocgwinsz);
  CHECK_EQ(seen.arg, kBuf);
  CHECK_EQ(seen.bits, 64u);
  CHECK_GT(seen.pid, 0);
  CHECK_EQ(seen.tid, seen.pid);
  CHECK_EQ(seen.reserved, 0u);
  uint16_t got[4];
  memcpy(got, g.get(kBuf, sizeof got).data(), sizeof got);
  CHECK_EQ(got[0], 24);
  CHECK_EQ(got[1], 80);
}

TEST_CASE("test_device_ioctl_reads_guest_memory_and_returns_the_result_of_the_host") {
  Proc g;
  g.host_devices = 1;
  uint32_t word = 0;
  g.host.ioctl = [&](int32_t, const armu_host_ioctl_call &call) {
    CHECK_EQ(armu_linux_ioctl_read(g.p, call.arg, &word, sizeof word), 0);
    return 7;
  };
  g.start(ioctl_on_stdin(kTcgets, kBuf));
  const uint32_t sent = 0x1234abcd;
  g.put(kBuf, &sent, sizeof sent);
  g.run();
  CHECK_EQ(g.x(19), 7);
  CHECK_EQ(word, sent);
}

TEST_CASE("test_device_ioctl_without_the_flag_is_answered_by_the_layer_and_never_reaches_the_host") {
  Proc g;
  uint32_t calls = 0;
  g.host.ioctl = [&](int32_t, const armu_host_ioctl_call &) { calls++; return 0; };
  g.start(ioctl_on_stdin(kTiocgwinsz, kBuf));
  g.run();
  CHECK_EQ(g.x(19), -kEnotty);
  CHECK_EQ(calls, 0u);
}

TEST_CASE("test_device_ioctl_answers_efault_for_an_address_that_is_no_memory_of_the_process") {
  Proc g;
  g.host_devices = 1;
  int32_t written = 0;
  g.host.ioctl = [&](int32_t, const armu_host_ioctl_call &call) {
    written = armu_linux_ioctl_write(g.p, call.arg, kWinsize, sizeof kWinsize);
    return written;
  };
  g.start(ioctl_on_stdin(kTiocgwinsz, 8));
  g.run();
  CHECK_EQ(written, -kEfault);
  CHECK_EQ(g.x(19), -kEfault);
}

TEST_CASE("test_device_ioctl_accessors_answer_eio_outside_the_ioctl_of_the_host") {
  Proc g;
  g.host_devices = 1;
  g.host.ioctl = [&](int32_t, const armu_host_ioctl_call &) { return 0; };
  g.start(ioctl_on_stdin(kTiocgwinsz, kBuf));
  g.run();
  uint8_t byte = 0;
  CHECK_EQ(armu_linux_ioctl_read(g.p, kBuf, &byte, 1), -kEio);
  CHECK_EQ(armu_linux_ioctl_write(g.p, kBuf, &byte, 1), -kEio);
  CHECK_EQ(armu_linux_ioctl_read(nullptr, kBuf, &byte, 1), -kEio);
}

TEST_CASE("test_device_ioctl_keeps_fioclex_and_fionbio_in_the_layer") {
  Proc g;
  g.host_devices = 1;
  uint32_t calls = 0;
  g.host.ioctl = [&](int32_t, const armu_host_ioctl_call &) { calls++; return 0; };
  Guest c;
  c.sys(NR_ioctl, {0, kFioclex, 0}, 19).sys(NR_ioctl, {0, kFionbio, kBuf}, 20).finish();
  g.start(c);
  const uint32_t on = 1;
  g.put(kBuf, &on, sizeof on);
  g.run();
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(calls, 0u);
}

TEST_CASE("test_device_ioctl_goes_to_a_character_device_opened_by_path_unless_its_major_is_1") {
  Proc g;
  g.host_devices = 1;
  g.host.add("/dev", true);
  g.host.add("/dev/tty", false);
  g.host.files["/dev/tty"].rdev = kTty;
  g.host.add("/dev/zero", false);
  g.host.files["/dev/zero"].rdev = kZero;
  std::vector<int32_t> asked;
  g.host.ioctl = [&](int32_t fd, const armu_host_ioctl_call &) { asked.push_back(fd); return 3; };
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 2, 0}, 19)
      .sys(NR_openat, {kAtFdcwd, kPath2, 2, 0}, 20)
      .sys(NR_ioctl, {3, kTiocgwinsz, kBuf}, 21)
      .sys(NR_ioctl, {4, kTiocgwinsz, kBuf}, 22)
      .finish();
  g.start(c);
  g.put_str(kPath, "/dev/tty");
  g.put_str(kPath2, "/dev/zero");
  g.run();
  CHECK_EQ(g.x(21), 3);
  CHECK_EQ(g.x(22), -kEnotty);
  REQUIRE_EQ(asked.size(), 1u);
  CHECK_GE(asked[0], 3);
}

TEST_CASE("test_device_ioctl_stops_the_run_by_name_on_an_answer_that_is_no_result_and_no_errno") {
  Proc g;
  g.host_devices = 1;
  g.host.ioctl = [&](int32_t, const armu_host_ioctl_call &) { return -5000; };
  g.start(ioctl_on_stdin(kTiocgwinsz, kBuf));
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(g.out.reason, (uint32_t) ARMU_STOP_HOST);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "ioctl: the host answered -5000, which is no result, no errno, ARMU_HOST_NOT_NOW and no ARMU_HOST_FETCH_FIRST");
}

TEST_CASE("test_a_run_with_host_devices_needs_an_ioctl_in_the_host_table") {
  Proc g;
  armu_linux_config cfg = config_for(&g.table);
  armu_linux *run = nullptr;
  cfg.host_devices = 1;
  g.table.ioctl = nullptr;
  CHECK_EQ(armu_linux_new(&cfg, &run), ARMU_ERR_ARG);
  CHECK_EQ(run, nullptr);
  g.table.ioctl = kTable.ioctl;
  cfg.host_devices = 2;
  CHECK_EQ(armu_linux_new(&cfg, &run), ARMU_ERR_ARG);
  cfg.host_devices = 0;
  cfg.reserved2 = 1;
  CHECK_EQ(armu_linux_new(&cfg, &run), ARMU_ERR_ARG);
}

namespace {

// An address whose page the guest never touches: it is in the source and not in memory until an accessor reaches it.
constexpr uint64_t kFar = kData + 0x8000;

// A page source that tries the accessors of the layer when it is called, as the page source of an embedder may from inside armu_host.ioctl.
struct NestingSource : Store {
  armu_linux *run = nullptr;   // set while the host serves the ioctl
  int32_t nested = 99;         // what armu_linux_ioctl_read answered from inside the source
  static int32_t give(void *user, uint32_t block, uint32_t page, uint32_t count, void *dst) {
    NestingSource &s = *(NestingSource *) user;
    if (s.run != nullptr) {
      uint8_t byte;
      s.nested = armu_linux_ioctl_read(s.run, kFar, &byte, 1);
    }
    return Store::give(&s, block, page, count, dst);
  }
};

// A guest that makes one ioctl, with the page of kFar in the source.
void with_data_in_the_source(Proc &g, NestingSource &s, const uint32_t &word) {
  Guest c;
  c.spin().spin().sys(NR_ioctl, {0, kTcgets, kData}, 19).finish();
  g.start(c, kMemSize, 0, kImage);
  g.put(kFar, &word, sizeof word);
  to_pause(g, c);
  s.fill(g.p);
  REQUIRE_EQ(armu_linux_set_page_source(g.p, NestingSource::give, &s), ARMU_OK);
  REQUIRE_EQ(armu_linux_set_resident_limit(g.p, 4096), ARMU_OK);
  resume(g);
  to_pause(g, c);
  resume(g);
}

}  // namespace

TEST_CASE("test_device_ioctl_accessors_bring_a_page_of_the_source_in_and_answer_eio_to_a_nested_call") {
  Proc g;
  g.host_devices = 1;
  g.hostcall_region_size = 4096;
  NestingSource s;
  uint32_t word = 0;
  int32_t read = 99;
  g.host.ioctl = [&](int32_t, const armu_host_ioctl_call &call) {
    s.run = g.p;
    read = armu_linux_ioctl_read(g.p, kFar, &word, sizeof word);
    s.run = nullptr;
    return 0;
  };
  const uint32_t sent = 0x1234abcd;
  with_data_in_the_source(g, s, sent);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(read, 0);
  CHECK_EQ(word, sent);
  CHECK_EQ(s.nested, -kEio);
}

TEST_CASE("test_device_ioctl_accessors_answer_fetch_first_for_a_page_the_source_does_not_give_and_the_step_ends_asking_for_it") {
  Proc g;
  g.host_devices = 1;
  g.hostcall_region_size = 4096;
  NestingSource s;
  uint32_t word = 0;
  int32_t read = 99;
  g.host.ioctl = [&](int32_t, const armu_host_ioctl_call &call) {
    s.fail = ARMU_HOST_FETCH_FIRST;
    read = armu_linux_ioctl_read(g.p, kFar, &word, sizeof word);
    return read;
  };
  with_data_in_the_source(g, s, 1);
  g.run();
  CHECK_EQ(read, ARMU_HOST_FETCH_FIRST);
  CHECK_EQ(g.result, ARMU_LINUX_FETCH);
}

TEST_CASE("test_a_host_terminal_keeps_the_initial_session_when_it_opens_a_slave") {
  Proc g;
  g.host_devices = 1;
  g.host.add("/dev", true);
  g.host.add("/dev/tty", false);
  g.host.files["/dev/tty"].rdev = kTty;
  g.host.ioctl = [](int32_t, const armu_host_ioctl_call &) { return 7; };
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 2, 0}, 19)
      .sys(NR_ioctl, {3, 0x40045431, kBuf})
      .sys(NR_ioctl, {3, 0x5441, 2}, 20)
      .sys(NR_ioctl, {4, 0x5429, kBuf}, 21)
      .sys(NR_openat, {kAtFdcwd, kPath2, 2, 0}, 22)
      .sys(NR_ioctl, {5, kTiocgwinsz, kBuf}, 23)
      .sys(NR_close, {3})
      .finish();
  g.start(c);
  g.put_str(kPath, "/dev/ptmx");
  g.put_str(kPath2, "/dev/tty");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 3);
  CHECK_EQ(g.x(20), 4);
  CHECK_EQ(g.x(21), -kEnotty);
  CHECK_EQ(g.x(22), 5);
  CHECK_EQ(g.x(23), 7);
}

TEST_CASE("test_a_waiting_pty_read_keeps_its_interbyte_timer_after_vtime_is_cleared") {
  Proc g;
  g.host.add("/dev", true);
  g.host.in_open = g.host.sleep_again = true;
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 2, 0})
      .sys(NR_ioctl, {3, 0x40045431, kBuf})
      .sys(NR_ioctl, {3, 0x5441, 2})
      .sys(NR_ioctl, {4, 0x5402, kBuf})
      .sys(NR_write, {3, kPath2, 1})
      .fork()
      .sys(NR_read, {0, kPath2, 1})
      .sys(NR_ioctl, {4, 0x5402, kBuf + 64})
      .sys(NR_write, {3, kPath2, 1})
      .sys(NR_read, {0, kPath2, 1})
      .sys(NR_write, {3, kPath2, 1})
      .finish()
      .parent()
      .sys(NR_read, {4, kBuf, 3}, 19)
      .finish();
  g.start(c, kSmallMem);
  g.put_str(kPath, "/dev/ptmx");
  g.put_str(kPath2, "a");
  uint8_t settings[36] = {};
  settings[22] = 1;  // VTIME
  settings[23] = 3;  // VMIN
  g.put(kBuf, settings, sizeof settings);
  settings[0] = 128;  // IGNCR
  settings[22] = 0;
  g.put(kBuf + 64, settings, sizeof settings);
  REQUIRE_EQ(g.step(), ARMU_LINUX_WAIT);
  CHECK_EQ(g.out.timeout_ns, 100000000);
  g.host.now_ns += 50000000;
  g.host.in = "b";
  REQUIRE_EQ(g.step(), ARMU_LINUX_WAIT);
  CHECK_EQ(g.out.timeout_ns, 100000000);
  g.host.now_ns += 50000000;
  g.host.in = "\r";
  REQUIRE_EQ(g.step(), ARMU_LINUX_WAIT);
  CHECK_EQ(g.out.timeout_ns, 50000000);
  g.host.now_ns = 0;
  REQUIRE_EQ(armu_linux_after_restore(g.p), ARMU_OK);
  REQUIRE_EQ(g.step(), ARMU_LINUX_WAIT);
  CHECK_EQ(g.out.timeout_ns, 50000000);
  g.host.now_ns += 50000000;
  REQUIRE_EQ(g.step(), ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 2);
  CHECK_EQ(text(g, kBuf, 2), "ab");
}

TEST_CASE("test_the_controlling_pty_covers_a_host_file_at_dev_tty") {
  Proc g;
  g.host.add("/dev", true);
  g.host.add("/dev/tty", false);
  g.host.files["/dev/tty"].perm = 0755;
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 2, 0})
      .sys(NR_ioctl, {3, 0x40045431, kBuf})
      .sys(NR_ioctl, {3, 0x5441, 2})
      .sys(NR_openat, {kAtFdcwd, kPath2, 2, 0}, 19)
      .sys(NR_ioctl, {5, 0x5429, kBuf}, 20)
      .sys(NR_faccessat, {kAtFdcwd, kPath2, 1}, 23)
      .sys(NR_fchmodat, {kAtFdcwd, kPath2, 0600}, 21)
      .sys(NR_newfstatat, {kAtFdcwd, kPath2, kBuf, 0}, 22)
      .finish();
  g.start(c);
  g.put_str(kPath, "/dev/ptmx");
  g.put_str(kPath2, "/dev/tty");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 5);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.x(22), 0);
  CHECK_EQ(g.x(23), -13);
  CHECK_EQ(g.get32(kBuf + 16), 020600u);
  CHECK_EQ(g.host.files["/dev/tty"].perm, 0755);
}
