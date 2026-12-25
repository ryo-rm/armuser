#include "../linux_fixture.h"
#include "sockets.h"

namespace {

constexpr uint64_t kSequenced = 5, kPair = kBuf + 0x300, kTime = kBuf + 0x340;
constexpr uint64_t kDontwait = 0x40;
constexpr int64_t kAgain = 11, kMsgsize = 90, kNobufs = 105;
constexpr uint64_t kSolSocket = 1, kRcvtimeo = 20, kSndtimeo = 21;

void put_time(Proc &g, int64_t seconds, int64_t micro) {
  const int64_t time[2] = {seconds, micro};
  g.put(kTime, time, sizeof time);
}

TEST_CASE("the_messages_that_wait_are_charged_to_the_budget_and_given_back_when_they_are_received_or_dropped") {
  Proc g;
  Guest c;
  const uint64_t chunk = 16ull << 20;
  c.sys(kSocketpair, {kUnix, kDatagram, 0, kPair})
      .sys(NR_memfd_create, {kPath, 1}, 0)                       // takes the budget but one page
      .sys(NR_pwrite64, {5, kBuf, chunk, 0}, 0)
      .sys(NR_pwrite64, {5, kBuf, chunk, 1ull << 30}, 0)
      .sys(NR_pwrite64, {5, kBuf, chunk, 2ull << 30}, 0)
      .sys(NR_pwrite64, {5, kBuf, chunk - 4096, 3ull << 30}, 0)
      .sys(kSendto, {3, kBuf, 4096, kDontwait, 0, 0}, 19)
      .sys(kSendto, {3, kBuf, 1024, kDontwait, 0, 0}, 20)
      .sys(kRecvfrom, {4, kBuf, 8, 0, 0, 0}, 21)
      .sys(kSendto, {3, kBuf, 1024, kDontwait, 0, 0}, 22);
  for (int i = 0; i < 12; i++) c.sys(kSendto, {3, kBuf, 0, kDontwait, 0, 0}, 23);
  c.sys(NR_close, {4}, 0)
      .sys(kSocketpair, {kUnix, kSequenced, 0, kPair})
      .sys(kSendto, {4, kBuf, 1024, kDontwait, 0, 0}, 24)
      .finish();
  g.start(c, kMemSize, kChunk);
  g.put_str(kPath, "m");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kNobufs);
  CHECK_EQ(g.x(20), 1024);
  CHECK_EQ(g.x(21), 8);
  CHECK_EQ(g.x(22), 1024);
  CHECK_EQ(g.x(23), -kNobufs);
  CHECK_EQ(g.x(24), 1024);
}

TEST_CASE("a_message_longer_than_the_send_buffer_is_refused_before_it_is_read") {
  Proc g;
  Guest c;
  c.sys(kSocketpair, {kUnix, kDatagram, 0, kPair})
      .sys(kSendto, {3, kBuf, ~0ull, 0, 0, 0}, 19)
      .sys(kSendto, {3, kBuf, 1ull << 40, 0, 0, 0}, 20)
      .sys(kSendmsg, {3, kMessage, 0}, 21)
      .sys(kSendto, {3, kBuf, 1, 0, kBuf, 111}, 22)
      .sys(kSetsockopt, {3, kSolSocket, kRcvtimeo, kTime, 8}, 23)
      .finish();
  g.start(c);
  const uint64_t iov[4] = {kBuf, ~0ull, kBuf, 2}, message[7] = {0, 0, kIov, 2, 0, 0, 0};
  g.put(kIov, iov, sizeof iov);
  g.put(kMessage, message, sizeof message);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kMsgsize);
  CHECK_EQ(g.x(20), -kMsgsize);
  CHECK_EQ(g.x(21), -kEinval);
  CHECK_EQ(g.x(22), -kEinval);
  CHECK_EQ(g.x(23), -kEinval);
}

// The clock of the table stands still and its sleep returns at once: the wait ends when the layer has asked the host to sleep for the whole
// timeout.
TEST_CASE("a_receive_and_a_send_with_a_timeout_end_when_the_layer_has_slept_for_it") {
  for (const uint64_t type : {kStream, kDatagram, kSequenced}) {
    Proc g;
    Guest c;
    c.sys(kSocketpair, {kUnix, type, 0, kPair})
        .sys(kSetsockopt, {3, kSolSocket, kRcvtimeo, kTime, 16}, 19)
        .sys(kRecvfrom, {3, kBuf, 8, 0, 0, 0}, 20)
        .finish();
    g.start(c);
    put_time(g, 5, 0);
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(19), 0);
    CHECK_EQ(g.x(20), -kAgain);
    CHECK_EQ(g.host.slept_ns, 5000000000ll);
  }
  Proc g;
  Guest c;
  c.sys(kSocketpair, {kUnix, kStream, 0, kPair})
      .sys(kSetsockopt, {3, kSolSocket, kSndtimeo, kTime, 16})
      .sys(NR_write, {3, kBuf, 65536}, 19)
      .sys(NR_write, {3, kBuf, 1}, 20)
      .finish();
  g.start(c, kMemSize, kChunk);
  put_time(g, 2, 500000);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 65536);
  CHECK_EQ(g.x(20), -kAgain);
  CHECK_EQ(g.host.slept_ns, 2500000000ll);
}

TEST_CASE("a_send_with_a_timeout_that_went_in_part_returns_the_bytes_that_went") {
  Proc g;
  Guest c;
  c.sys(kSocketpair, {kUnix, kStream, 0, kPair})
      .sys(kSetsockopt, {3, kSolSocket, kSndtimeo, kTime, 16})
      .sys(NR_write, {3, kBuf, 65535}, 19)
      .sys(NR_write, {3, kBuf, 2}, 20)
      .finish();
  g.start(c, kMemSize, kChunk);
  put_time(g, 2, 500000);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 65535);
  CHECK_EQ(g.x(20), 1);
  CHECK_EQ(g.host.slept_ns, 2500000000ll);
}

TEST_CASE("a_timeout_of_negative_seconds_has_passed_already") {
  Proc g;
  Guest c;
  c.sys(kSocketpair, {kUnix, kStream, 0, kPair})
      .sys(kSetsockopt, {3, kSolSocket, kRcvtimeo, kTime, 16}, 19)
      .sys(kRecvfrom, {3, kBuf, 8, 0, 0, 0}, 20)
      .finish();
  g.start(c);
  put_time(g, -1, 0);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), -kAgain);
  CHECK_EQ(g.host.slept_ns, 0);
}

TEST_CASE("a_datagram_of_the_run_and_a_timed_wait_are_part_of_a_snapshot") {
  Proc g;
  g.host.sleep_again = true;
  Guest c;
  c.sys(kSocketpair, {kUnix, kDatagram, 0, kPair})
      .sys(kSendto, {3, kPath, 4, 0, 0, 0})
      .sys(kSetsockopt, {3, kSolSocket, kRcvtimeo, kTime, 16})
      .sys(kRecvfrom, {3, kBuf, 8, 0, 0, 0}, 19)                 // the host does not sleep: the snapshot is taken here
      .sys(kRecvfrom, {4, kBuf + 0x20, 8, 0, 0, 0}, 20)
      .finish();
  g.start(c);
  g.put_str(kPath, "ping");
  put_time(g, 3, 0);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_WAIT);
  CHECK_EQ(armu_linux_after_restore(g.p), ARMU_OK);
  g.host.now_ns += 3000000000ll;
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kAgain);
  CHECK_EQ(g.x(20), 4);
  CHECK_EQ(memcmp(g.get(kBuf + 0x20, 4).data(), "ping", 4), 0);
}

TEST_CASE("what_a_datagram_or_sequenced_packet_socket_does_not_have_stops_by_name") {
  const struct { uint64_t type; const char *message; } cases[] = {
      {kDatagram, "unimplemented connect to a socket of the host"},
      {kSequenced, "unimplemented connect to a socket of the host"},
  };
  for (const auto &k : cases) {
    Proc g;
    g.host.add("/", true);
    g.host.add("/s", false);
    g.host.files["/s"].socket = true;
    Guest c;
    c.sys(kSocket, {kUnix, k.type, 0}).sys(kConnect, {3, kBuf, 2 + 3}).finish();
    g.start(c);
    const uint8_t name[5] = {1, 0, '/', 's', 0};
    g.put(kBuf, name, sizeof name);
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_STOP);
    CHECK_EQ(std::string(armu_linux_message(g.p)), k.message);
  }
  Proc g;
  g.host.add("/", true);
  g.host.add("/f", false, "data");
  Guest c;
  c.sys(kSocketpair, {kUnix, kSequenced, 0, kPair}).sys(NR_openat, {kAtFdcwd, kPath, 0, 0}).sys(NR_sendfile, {3, 5, 0, 4}).finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented sendfile to a datagram or sequenced-packet socket");
}

}  // namespace
