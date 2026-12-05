// Tests of the calls of the group queues (POSIX message queues and the removal of extended attributes; crates/linux/src/calls/queues_state.rs). The
// kernel's answers to what a program does with these calls are in tests/e2e/linux/queues.c; these tests hold what the layer stops at, by name, and
// the limits on what a guest can make the layer keep.
#include "../linux_fixture.h"

namespace {

constexpr uint64_t kMqOpen = 180, kMqUnlink = 181, kMqTimedsend = 182, kMqNotify = 184, kMqGetsetattr = 185;
constexpr uint64_t kOCreatRdwr = 0102;

// The call with its first argument taken from the register the descriptor was kept in.
Guest &on_queue(Guest &c, uint64_t nr, unsigned fdreg, std::initializer_list<uint64_t> rest, unsigned save = 0) {
  c.raw({0xaa0003e0u | fdreg << 16});   // mov x0, x(fdreg)
  unsigned r = 1;
  for (uint64_t a : rest) c.mov(r++, a);
  c.mov(8, nr);
  c.raw({0xd4000001u});                 // svc #0
  if (save) c.raw({0xaa0003e0u | save});
  return c;
}

void queue_stops_with(Guest &c, const char *message) {
  Proc g;
  g.start(c);
  g.put_str(kPath, "q");
  const uint64_t attr[8] = {0, 8, 3ull << 20, 0, 0, 0, 0, 0};
  g.put(kPath2, attr, sizeof attr);
  // A sigevent that asks for a thread, with a cookie the call can read.
  const uint64_t event[8] = {kBuf + 0x200, 2ull << 32, 0, 0, 0, 0, 0, 0};
  g.put(kBuf, event, sizeof event);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(g.p)), message);
}

TEST_CASE("mq_open_flags_the_layer_does_not_take_stop_by_name") {
  Guest trunc, mode3;
  trunc.sys(kMqOpen, {kPath, kOCreatRdwr | 01000, 0600, 0}).finish();
  queue_stops_with(trunc, "unimplemented mq_open oflag 01000");
  mode3.sys(kMqOpen, {kPath, 0103, 0600, 0}).finish();
  queue_stops_with(mode3, "unimplemented mq_open of access mode 3 that creates a queue");
}

TEST_CASE("mq_notify_with_a_thread_stops_by_name") {
  Guest c;
  c.sys(kMqOpen, {kPath, kOCreatRdwr, 0600, 0}, 19);
  on_queue(c, kMqNotify, 19, {kBuf}).finish();
  queue_stops_with(c, "unimplemented mq_notify with SIGEV_THREAD");
}

TEST_CASE("a_message_that_notifies_another_process_stops_by_name") {
  Guest c;
  c.sys(kMqOpen, {kPath, kOCreatRdwr, 0600, 0}, 19);
  // The registration is the parent's (a sigevent with no signal and SIGEV_SIGNAL is all zeros past the value).
  on_queue(c, kMqNotify, 19, {kBuf + 0x100});
  c.fork(22);
  on_queue(c, kMqTimedsend, 19, {kBuf, 1, 0, 0}).finish();
  c.parent().sys(NR_wait4, {~0ull, 0, 0, 0}).finish();
  Proc g;
  g.start(c);
  g.put_str(kPath, "q");
  const uint64_t event[2] = {0, 10};   // SIGUSR1, SIGEV_SIGNAL
  g.put(kBuf + 0x100, event, sizeof event);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented mq_timedsend of a message that notifies another process");
}

// The bytes of the messages are charged to the memory of the guest, and given back when the last descriptor of an unlinked queue closes.
TEST_CASE("queued_messages_are_refused_past_the_memory_of_the_guest_and_given_back_at_the_close") {
  Guest c;
  c.sys(NR_setrlimit, {12, kPath2 + 64});   // the queue is larger than RLIMIT_MSGQUEUE lets a user have
  c.sys(kMqOpen, {kPath, kOCreatRdwr, 0600, kPath2}, 19);
  for (unsigned i = 0; i < 6; i++) on_queue(c, kMqTimedsend, 19, {kBuf, 3ull << 20, 0, 0}, 20 + i);   // 18 MiB in a guest of 16 MiB
  c.sys(kMqUnlink, {kPath});
  on_queue(c, NR_close, 19, {});
  c.sys(kMqOpen, {kPath, kOCreatRdwr, 0600, kPath2}, 26);
  on_queue(c, kMqTimedsend, 26, {kBuf, 3ull << 20, 0, 0}, 27).finish();
  Proc g;
  g.start(c, 16ull << 20, 8ull << 20);
  g.put_str(kPath, "q");
  const uint64_t attr[8] = {0, 8, 3ull << 20, 0, 0, 0, 0, 0};
  g.put(kPath2, attr, sizeof attr);
  const uint64_t unlimited[2] = {~0ull, ~0ull};
  g.put(kPath2 + 64, unlimited, sizeof unlimited);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  for (unsigned r = 20; r < 25; r++) CHECK_EQ(g.x(r), 0);
  CHECK_EQ(g.x(25), -kEnomem);
  CHECK_EQ(g.x(27), 0);
}

// A process that ends holds no registration: the next one to ask is not told that the queue is taken.
TEST_CASE("a_process_that_ends_gives_up_its_notification") {
  Guest c;
  c.sys(kMqOpen, {kPath, kOCreatRdwr, 0600, 0}, 19);
  c.fork(22);
  on_queue(c, kMqNotify, 19, {kBuf}, 20).finish();
  c.parent().sys(NR_wait4, {~0ull, 0, 0, 0});
  on_queue(c, kMqNotify, 19, {kBuf}, 21).finish();
  Proc g;
  g.start(c);
  g.put_str(kPath, "q");
  const uint64_t event[2] = {0, 10};
  g.put(kBuf, event, sizeof event);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(21), 0);
}

// mq_getattr(3): a new attribute with a flag other than O_NONBLOCK is invalid, and nothing changes.
TEST_CASE("a_new_attribute_with_a_flag_other_than_nonblock_is_invalid") {
  Guest c;
  c.sys(kMqOpen, {kPath, kOCreatRdwr, 0600, 0}, 19);
  on_queue(c, kMqGetsetattr, 19, {kBuf, 0}, 20);            // flags O_CREAT
  on_queue(c, kMqGetsetattr, 19, {kBuf + 0x100, 0}, 21).finish();   // flags 0
  Proc g;
  g.start(c);
  g.put_str(kPath, "q");
  const uint64_t bad[8] = {kOCreatRdwr, 0, 0, 0, 0, 0, 0, 0}, good[8] = {};
  g.put(kBuf, bad, sizeof bad);
  g.put(kBuf + 0x100, good, sizeof good);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), -kEinval);
  CHECK_EQ(g.x(21), 0);
}

// RLIMIT_MSGQUEUE counts maxmsg * (8 + msgsize) of every queue: a queue past it stops the run by name, and a queue that is removed gives its bytes back.
TEST_CASE("a_queue_past_the_limit_on_the_bytes_of_queues_stops_by_name") {
  Guest c;
  c.sys(kMqOpen, {kPath, kOCreatRdwr, 0600, kPath2}, 19);    // 100 * (8 + 4000) = 400800
  c.sys(kMqUnlink, {kPath});
  on_queue(c, NR_close, 19, {});
  c.sys(kMqOpen, {kPath, kOCreatRdwr, 0600, kPath2}, 20);    // the first gave its bytes back
  c.sys(kMqOpen, {kBuf, kOCreatRdwr, 0600, kPath2}, 21);                                 // 801600: within 819200
  c.sys(kMqOpen, {kBuf + 0x40, kOCreatRdwr, 0600, kPath2}, 22).finish();   // 1202400: stops
  Proc g;
  g.start(c);
  g.put_str(kPath, "q");
  g.put_str(kBuf, "r");
  g.put_str(kBuf + 0x40, "s");
  const uint64_t attr[8] = {0, 100, 4000, 0, 0, 0, 0, 0};
  g.put(kPath2, attr, sizeof attr);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented mq_open of a queue past RLIMIT_MSGQUEUE");
  CHECK_EQ(g.x(20) > 0, true);
  CHECK_EQ(g.x(21) > 0, true);
}

// The close of another open file of a queue leaves a registration in place: it goes with the file that made it.
TEST_CASE("closing_another_open_file_of_a_queue_keeps_the_registration") {
  Guest c;
  c.sys(kMqOpen, {kPath, kOCreatRdwr, 0600, 0}, 19);
  c.sys(kMqOpen, {kPath, kOCreatRdwr, 0600, 0}, 20);
  on_queue(c, kMqNotify, 19, {kBuf}, 21);
  on_queue(c, NR_close, 20, {});
  on_queue(c, kMqNotify, 19, {kBuf}, 22).finish();          // taken: the registration is still there
  Proc g;
  g.start(c);
  g.put_str(kPath, "q");
  const uint64_t event[2] = {0, 10};
  g.put(kBuf, event, sizeof event);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.x(22), -16);                                   // EBUSY
}

constexpr uint64_t kMqTimedreceive = 183;
constexpr uint64_t kOWronlyQ = 1, kONonblockQ = 04000, kORdwrQ = 2;

// mq_timedreceive: the oldest message of the highest priority, its length and priority back; a buffer smaller than a message is EMSGSIZE, an empty queue
// EAGAIN for a descriptor that does not wait and ETIMEDOUT at a time that has passed, a write-only descriptor EBADF, and a message that a bad address cannot
// take is gone (the kernel's rows are in tests/e2e/linux/queues.c).
TEST_CASE("mq_timedreceive_returns_the_messages_by_priority_and_refuses_what_the_kernel_refuses") {
  Proc g;
  Guest c;
  c.sys(kMqOpen, {kPath, kOCreatRdwr, 0600, kPath2}, 19);                           // blocking, the queue holds messages of 64 bytes
  c.sys(kMqOpen, {kPath, kORdwrQ | kONonblockQ, 0, 0}, 24);                          // the same queue, no waiting
  c.sys(kMqOpen, {kPath, kOWronlyQ, 0, 0}, 25);                                      // the same queue, for writing
  on_queue(c, kMqTimedsend, 19, {kBuf, 5, 1, 0}, 0);                                 // "hello" at 1
  on_queue(c, kMqTimedsend, 19, {kBuf + 0x20, 3, 7, 0}, 0);                          // "abc" at 7
  on_queue(c, kMqTimedreceive, 19, {kBuf + 0x100, 63, 0, 0}, 20);                    // a buffer smaller than a message
  on_queue(c, kMqTimedreceive, 19, {kBuf + 0x100, 64, kBuf + 0x200, 0}, 21);         // "abc" first
  on_queue(c, kMqTimedreceive, 19, {kBuf + 0x110, 64, kBuf + 0x208, 0}, 22);        // then "hello"
  on_queue(c, kMqTimedreceive, 24, {kBuf + 0x100, 64, 0, 0}, 23);                    // empty, and no waiting
  on_queue(c, kMqTimedreceive, 25, {kBuf + 0x100, 64, 0, 0}, 26);                    // a write-only descriptor
  on_queue(c, kMqTimedsend, 19, {kBuf, 5, 1, 0}, 0);
  on_queue(c, kMqTimedreceive, 19, {kTop, 64, 0, 0}, 27);                            // a bad buffer: the message is lost all the same
  on_queue(c, kMqTimedreceive, 24, {kBuf + 0x100, 64, 0, 0}, 28);
  on_queue(c, kMqTimedreceive, 19, {kBuf + 0x100, 64, 0, kBuf + 0x300}, 29);         // empty, and the time given has passed
  c.sys(kMqUnlink, {kPath}).finish();
  g.start(c);
  g.put_str(kPath, "q");
  g.put_str(kBuf, "hello");
  g.put_str(kBuf + 0x20, "abc");
  const uint64_t attr[8] = {0, 8, 64, 0, 0, 0, 0, 0};
  g.put(kPath2, attr, sizeof attr);
  const int64_t past[2] = {1, 0};   // 1 s after 1970
  g.put(kBuf + 0x300, past, sizeof past);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), -90);   // EMSGSIZE
  CHECK_EQ(g.x(21), 3);
  CHECK_EQ(g.x(22), 5);
  CHECK_EQ(memcmp(g.get(kBuf + 0x100, 4).data(), "abc", 4), 0);
  CHECK_EQ(memcmp(g.get(kBuf + 0x110, 6).data(), "hello", 6), 0);
  CHECK_EQ(g.get32(kBuf + 0x200), 7u);
  CHECK_EQ(g.get32(kBuf + 0x208), 1u);
  CHECK_EQ(g.x(23), -11);   // EAGAIN
  CHECK_EQ(g.x(26), -9);    // EBADF
  CHECK_EQ(g.x(27), -14);   // EFAULT
  CHECK_EQ(g.x(28), -11);
  CHECK_EQ(g.x(29), -110);  // ETIMEDOUT
}

// removexattr, lremovexattr and fremovexattr of a process without the privilege: the kernel's order of answers (tests/e2e/linux/identity.c holds its rows):
// a file of the user is ENODATA (there is none), a file the user may not write EACCES, a sticky directory of another user and a file that is no regular
// file or directory EPERM, the trusted and security names EPERM; root passes them all.
TEST_CASE("removexattr_asks_a_process_without_the_privilege_for_the_permission_of_the_file") {
  for (int user = 0; user < 2; user++) {
    Proc g;
    g.host.add("/", true);
    g.host.add("/mine", false, "m");
    g.host.files["/mine"].perm = 0600;
    g.host.files["/mine"].uid = 1000;
    g.host.add("/other", false, "o");
    g.host.files["/other"].perm = 0644;
    g.host.add("/sticky", true);
    g.host.files["/sticky"].perm = 01777;
    g.host.add("/closed", true);
    g.host.files["/closed"].perm = 0700;
    g.host.add("/closed/f", false, "f");
    Guest c;
    if (user) c.sys(NR_setgid, {1000}).sys(NR_setuid, {1000});
    c.sys(NR_openat, {kAtFdcwd, kPath + 0x20, 0, 0}, 0);                              // /other for reading: descriptor 3
    c.sys(NR_removexattr, {kPath, kPath2}, 19)                                        // /mine user.x
        .sys(NR_removexattr, {kPath + 0x20, kPath2}, 20)                              // /other user.x
        .sys(NR_removexattr, {kPath + 0x40, kPath2}, 21)                              // /sticky user.x
        .sys(NR_removexattr, {kPath + 0x60, kPath2}, 22)                              // /closed/f user.x
        .sys(NR_removexattr, {kPath, kPath2 + 0x20}, 23)                              // /mine trusted.x
        .sys(NR_removexattr, {kPath, kPath2 + 0x40}, 24)                              // /mine security.x
        .sys(NR_removexattr, {kPath, kPath2 + 0x60}, 25)                              // /mine nonsense.x
        .sys(NR_fremovexattr, {3, kPath2}, 26)                                        // /other user.x by a descriptor
        .finish();
    g.start(c);
    g.put_str(kPath, "/mine");
    g.put_str(kPath + 0x20, "/other");
    g.put_str(kPath + 0x40, "/sticky");
    g.put_str(kPath + 0x60, "/closed/f");
    g.put_str(kPath2, "user.x");
    g.put_str(kPath2 + 0x20, "trusted.x");
    g.put_str(kPath2 + 0x40, "security.x");
    g.put_str(kPath2 + 0x60, "nonsense.x");
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(19), -61);                   // ENODATA
    CHECK_EQ(g.x(20), user ? -13 : -61);      // EACCES
    CHECK_EQ(g.x(21), user ? -1 : -61);       // EPERM
    CHECK_EQ(g.x(22), user ? -13 : -61);
    CHECK_EQ(g.x(23), user ? -1 : -61);
    CHECK_EQ(g.x(24), user ? -1 : -61);
    CHECK_EQ(g.x(25), -95);                   // EOPNOTSUPP
    CHECK_EQ(g.x(26), user ? -13 : -61);
  }
}

}  // namespace

// mq_timedsend and mq_timedreceive wait until an absolute time of real time: after a restore that time is judged on the new host's clock, as for
// clock_nanosleep, so a wait whose time has passed there ends at once with ETIMEDOUT.
TEST_CASE("mq_timed_calls_wait_for_an_absolute_time_of_real_time_on_the_clock_of_a_restored_run") {
  for (const bool send : {false, true}) {
    Proc g;
    g.host.sleep_again = true;
    Guest c;
    c.sys(kMqOpen, {kPath, kOCreatRdwr, 0600, kPath2}, 19);   // the queue holds one message of 64 bytes
    if (send) {
      on_queue(c, kMqTimedsend, 19, {kBuf, 5, 1, 0}, 0);      // full now
      on_queue(c, kMqTimedsend, 19, {kBuf, 5, 1, kBuf + 0x300}, 20);
    } else {
      on_queue(c, kMqTimedreceive, 19, {kBuf + 0x100, 64, 0, kBuf + 0x300}, 20);
    }
    c.finish();
    g.start(c);
    g.put_str(kPath, "q");
    g.put_str(kBuf, "hello");
    const uint64_t attr[8] = {0, 1, 64, 0, 0, 0, 0, 0};
    g.put(kPath2, attr, sizeof attr);
    const int64_t until[2] = {15, 0};   // ten seconds after the clock of the run
    g.put(kBuf + 0x300, until, sizeof until);
    CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
    g.host.now_ns += 3600ll * 1000000000ll;
    CHECK_EQ(armu_linux_after_restore(g.p), ARMU_OK);
    g.step(0);
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(20), -110);   // ETIMEDOUT
  }
}
