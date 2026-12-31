// Tests of the connections from outside the run (linux.h, "Connections from outside"; crates/linux/src/calls/inbound_state.rs): the test is the
// embedder, which connects to a socket the guest listens at and holds the client's end. It uses the numbers and addresses of sockets.h. What a kernel
// shows the server of such a connection is in tests/e2e/linux/inbound.c.
#include "../linux_fixture.h"
#include "inbound.h"
#include "datagrams.h"

namespace {

constexpr uint64_t kAccept4 = 242;

TEST_CASE("the_embedder_connects_to_a_listener_and_the_bytes_go_both_ways") {
  Served g;
  Guest c = listening();
  c.sys(kAccept, {3, kName, kLength}, 19).sys(NR_read, {4, kIn, 16}, 20).sys(NR_write, {4, kPath, 4}, 21).sys(kGetsockname, {4, kName + 0x20, kLength}, 22)
      .sys(NR_read, {4, kIn + 16, 16}, 23).finish();
  g.go(c);
  // A server alone waits for the embedder: that is no deadlock, and no deadline ends it.
  CHECK_EQ(g.result, ARMU_LINUX_WAIT);
  CHECK_EQ(g.out.timeout_ns, -1);
  CHECK_EQ(armu_linux_conn_open(g.p, 8081), -ARMU_ERRNO_ECONNREFUSED);   // nobody listens there
  const int32_t end = g.connect();
  CHECK_EQ(end, 0);
  CHECK_EQ(armu_linux_conn_poll(g.p, end, ARMU_HOST_POLL_IN | ARMU_HOST_POLL_OUT), ARMU_HOST_POLL_OUT);
  CHECK_EQ(g.read(end).size(), 0);
  CHECK_EQ(g.answer, -ARMU_ERRNO_EAGAIN);
  CHECK_EQ(g.write(end, "ping"), 4);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_WAIT);   // the second read
  CHECK_EQ(g.x(19), 4);
  CHECK_EQ(g.x(20), 4);
  CHECK_EQ(memcmp(g.get(kIn, 4).data(), "ping", 4), 0);
  CHECK_EQ(g.x(21), 4);
  CHECK_EQ(armu_linux_conn_poll(g.p, end, ARMU_HOST_POLL_IN | ARMU_HOST_POLL_OUT), ARMU_HOST_POLL_IN | ARMU_HOST_POLL_OUT);
  char reply[5];
  reply[4] = '!';
  REQUIRE_EQ(armu_linux_conn_read(g.p, end, reply, sizeof reply), 4);
  CHECK_EQ(std::string(reply, sizeof reply), "pong!");
  // The peer is a client of the same machine, at the first port the layer chooses; the socket's own name is the loopback address at its port.
  const uint8_t peer[8] = {2, 0, 0x80, 0x00, 127, 0, 0, 1}, own[8] = {2, 0, 0x1f, 0x90, 127, 0, 0, 1};
  CHECK_EQ(memcmp(g.get(kName, 8).data(), peer, 8), 0);
  CHECK_EQ(g.get32(kLength), 16);
  CHECK_EQ(g.x(22), 0);
  CHECK_EQ(memcmp(g.get(kName + 0x20, 8).data(), own, 8), 0);
  CHECK_EQ(armu_linux_conn_shutdown(g.p, end, ARMU_HOST_SHUT_WR), 0);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(23), 0);
  // The guest is gone, and its socket with it: the end of the stream.
  CHECK_EQ(g.read(end).size(), 0);
  CHECK_EQ(g.answer, 0);
  CHECK_EQ(armu_linux_conn_close(g.p, end), 0);
  // An end that is not open.
  CHECK_EQ(g.write(end, "x"), -ARMU_ERRNO_EBADF);
  CHECK_EQ(armu_linux_conn_poll(g.p, end, ARMU_HOST_POLL_IN), -ARMU_ERRNO_EBADF);
  CHECK_EQ(armu_linux_conn_shutdown(g.p, 7, ARMU_HOST_SHUT_WR), -ARMU_ERRNO_EBADF);
  CHECK_EQ(armu_linux_conn_close(g.p, -1), -ARMU_ERRNO_EBADF);
  CHECK_EQ(armu_linux_conn_open(nullptr, kPort), -ARMU_ERRNO_EINVAL);
}

TEST_CASE("a_listener_at_a_loopback_address_of_either_family_is_reached") {
  Served g;
  Guest c = listening(8, kHome);
  c.sys(kSocket, {kInet6, kStream, 0}).sys(kBind, {4, kHome6, 28}).sys(kListen, {4, 8})
      .sys(kAccept, {3, 0, 0}, 19).sys(kAccept, {4, kName, kLength}, 20).finish();
  g.go(c);
  CHECK_EQ(g.result, ARMU_LINUX_WAIT);
  CHECK_EQ(g.connect(), 0);
  CHECK_EQ(armu_linux_conn_open(g.p, 8081), 1);
  CHECK_EQ(armu_linux_conn_open(g.p, 8082), -ARMU_ERRNO_ECONNREFUSED);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 5);
  CHECK_EQ(g.x(20), 6);
  uint8_t peer[28] = {10, 0, 0x80, 0x01};   // the second port the layer chose, at ::1
  peer[23] = 1;
  CHECK_EQ(memcmp(g.get(kName, 28).data(), peer, 28), 0);
}

TEST_CASE("a_full_queue_says_not_now_until_the_guest_accepts") {
  Served g;
  Guest c = listening(0);   // a backlog of 0 holds one connection
  c.sys(kAccept, {3, 0, 0}, 19).sys(NR_read, {4, kIn, 1}, 20).sys(kAccept, {3, 0, 0}, 21).finish();
  g.go(c);
  const int32_t first = g.connect();
  CHECK_EQ(first, 0);
  CHECK_EQ(g.connect(), -ARMU_ERRNO_EAGAIN);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_WAIT);   // accepted, and reading
  CHECK_EQ(g.connect(), 1);
  CHECK_EQ(g.connect(), -ARMU_ERRNO_EAGAIN);
  CHECK_EQ(g.write(first, "x"), 1);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(21), 5);
}

TEST_CASE("a_wait_for_events_on_a_listener_and_on_a_connection_waits_for_the_embedder") {
  Served g;
  Guest c = listening();
  c.sys(NR_ppoll, {kPollfd, 1, 0, 0, 8}, 19).sys(kAccept4, {3, 0, 0, kNonblock}, 20).sys(NR_read, {4, kIn, 16}, 21)
      .sys(NR_ppoll, {kPollfd2, 1, 0, 0, 8}, 22).sys(NR_ppoll, {kPollfd2 + 8, 1, 0, 0, 8}, 23).finish();
  g.go(c);
  CHECK_EQ(g.result, ARMU_LINUX_WAIT);   // nothing in the queue
  const int32_t end = g.connect();
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_WAIT);   // the last wait: nothing to read
  CHECK_EQ(g.x(19), 1);
  CHECK_EQ((int32_t) (g.get32(kPollfd + 4) >> 16), 1);
  CHECK_EQ(g.x(20), 4);
  CHECK_EQ(g.x(21), -11);               // a socket that does not wait says EAGAIN
  CHECK_EQ(g.x(22), 1);
  CHECK_EQ((int32_t) (g.get32(kPollfd2 + 4) >> 16), 4);   // room to write, nothing to read
  CHECK_EQ(g.write(end, "x"), 1);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(23), 1);
  CHECK_EQ((int32_t) (g.get32(kPollfd2 + 12) >> 16), 1);
}

TEST_CASE("each_side_ends_its_writing_and_the_other_goes_on") {
  Served g;
  Guest c = listening();
  c.sys(kAccept, {3, 0, 0}).sys(NR_write, {4, kPath, 4}).sys(kShutdown, {4, 1}, 19)   // SHUT_WR
      .sys(NR_read, {4, kIn, 16}, 20).sys(NR_read, {4, kIn, 16}, 21).sys(NR_close, {4}).sys(kAccept, {3, 0, 0}, 22).finish();
  g.go(c);
  const int32_t end = g.connect();
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_WAIT);
  // The guest ended its writing: its bytes, then the end, and the embedder still writes.
  CHECK_EQ(armu_linux_conn_poll(g.p, end, ARMU_HOST_POLL_IN | ARMU_HOST_POLL_OUT), ARMU_HOST_POLL_IN | ARMU_HOST_POLL_OUT | ARMU_HOST_POLL_RDHUP);
  g.read(end);
  CHECK_EQ(std::string(g.got.c_str()), "pong");
  CHECK_EQ(g.read(end).size(), 0);
  CHECK_EQ(g.answer, 0);
  CHECK_EQ(g.write(end, "late"), 4);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_WAIT);
  CHECK_EQ(g.x(20), 4);
  // The embedder ends its writing: the guest reads the end, and a write here is one after the end.
  CHECK_EQ(armu_linux_conn_shutdown(g.p, end, ARMU_HOST_SHUT_WR), 0);
  CHECK_EQ(g.write(end, "x"), -ARMU_ERRNO_EPIPE);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_WAIT);   // the second accept
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(armu_linux_conn_close(g.p, end), 0);
}

// The embedder ends its reading: the guest's write is taken, and nothing of it reaches the embedder.
TEST_CASE("an_embedder_that_ends_its_reading_still_has_the_guest_write_taken_and_dropped") {
  Served g;
  Guest c = listening();
  c.sys(kAccept, {3, 0, 0}).sys(NR_read, {4, kIn, 16}, 19).sys(NR_write, {4, kPath, 4}, 20).sys(NR_close, {4}).finish();
  g.go(c);
  const int32_t end = g.connect();
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_WAIT);   // the read waits
  CHECK_EQ(armu_linux_conn_shutdown(g.p, end, ARMU_HOST_SHUT_RD), 0);
  CHECK_EQ(g.write(end, "x"), 1);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), 4);
  CHECK_EQ(g.read(end).size(), 0);
  CHECK_EQ(g.answer, 0);
  CHECK_EQ(armu_linux_conn_close(g.p, end), 0);
}

TEST_CASE("a_reset_by_either_side_is_told_to_the_other") {
  Served g;
  Guest c = listening();
  c.sys(kAccept, {3, 0, 0}).sys(kSetsockopt, {4, 1, 13, kLinger, 8}).sys(NR_close, {4})   // SO_LINGER of 0 seconds: the close resets
      .sys(kAccept, {3, 0, 0}, 19).sys(NR_read, {4, kIn, 16}, 20).sys(NR_read, {4, kIn, 16}, 21).sys(kSendto, {4, kPath, 4, 0x4000, 0, 0}, 22).finish();
  g.go(c);
  const int32_t first = g.connect();
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_WAIT);
  // The guest reset the first one: the same answer at every call until the close.
  for (int i = 0; i < 2; i++) {
    CHECK_EQ(g.read(first).size(), 0);
    CHECK_EQ(g.answer, -ARMU_ERRNO_ECONNRESET);
    CHECK_EQ(g.write(first, "x"), -ARMU_ERRNO_ECONNRESET);
  }
  const int32_t events = armu_linux_conn_poll(g.p, first, ARMU_HOST_POLL_IN);
  CHECK_EQ(events & (ARMU_HOST_POLL_ERR | ARMU_HOST_POLL_HUP), ARMU_HOST_POLL_ERR | ARMU_HOST_POLL_HUP);
  CHECK_EQ(armu_linux_conn_close(g.p, first), 0);
  // The embedder resets the second one, which the guest reads.
  const int32_t second = g.connect();
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_WAIT);
  CHECK_EQ(armu_linux_conn_shutdown(g.p, second, ARMU_HOST_SHUT_RESET), 0);
  CHECK_EQ(g.read(second).size(), 0);
  CHECK_EQ(g.answer, -ARMU_ERRNO_ECONNRESET);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), -kEconnreset);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.x(22), -kEpipe);
  CHECK_EQ(armu_linux_conn_close(g.p, second), 0);
}

// What the guest wrote before it reset the connection is read first, then the reset (the order the guest's own side of a socket reads in).
TEST_CASE("the_embedder_reads_what_the_guest_wrote_before_its_reset_and_then_the_reset") {
  Served g;
  Guest c = listening();
  c.sys(kAccept, {3, 0, 0}).sys(NR_write, {4, kPath, 4}).sys(kSetsockopt, {4, 1, 13, kLinger, 8}).sys(NR_close, {4}).finish();   // SO_LINGER of 0 seconds
  g.go(c);
  const int32_t end = g.connect();
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  g.read(end, 2);
  CHECK_EQ(std::string(g.got.c_str()), "po");
  g.read(end);
  CHECK_EQ(std::string(g.got.c_str()), "ng");
  CHECK_EQ(g.read(end).size(), 0);
  CHECK_EQ(g.answer, -ARMU_ERRNO_ECONNRESET);
  CHECK_EQ(g.read(end).size(), 0);
  CHECK_EQ(g.answer, -ARMU_ERRNO_ECONNRESET);
  CHECK_EQ(armu_linux_conn_close(g.p, end), 0);
}

TEST_CASE("a_listener_that_closes_resets_the_connection_in_its_queue") {
  Served g;
  Guest c = listening();
  c.sys(kAccept, {3, 0, 0}).sys(NR_read, {4, kIn, 1}).sys(NR_close, {3}).sys(NR_read, {4, kIn, 1}, 19).finish();
  g.go(c);
  const int32_t first = g.connect();
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_WAIT);
  const int32_t queued = g.connect();
  CHECK_EQ(queued, 1);
  CHECK_EQ(g.write(queued, "early"), 5);   // a connection in the queue takes bytes, as a kernel's does
  CHECK_EQ(g.write(first, "x"), 1);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_WAIT);
  CHECK_EQ(g.read(queued).size(), 0);
  CHECK_EQ(g.answer, -ARMU_ERRNO_ECONNRESET);
  CHECK_EQ(g.connect(), -ARMU_ERRNO_ECONNREFUSED);
  CHECK_EQ(armu_linux_conn_close(g.p, first), 0);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
}

TEST_CASE("a_connection_holds_65536_bytes_each_way_and_a_guest_that_wrote_them_waits_for_the_embedder") {
  Served g;
  Guest c = listening();
  c.sys(kAccept, {3, 0, 0}).sys(NR_write, {4, kBuf + 0x1000, 70000}, 19).finish();
  g.go(c, kMemSize, kWide);
  const int32_t end = g.connect();
  const std::string much(70000, 'm');
  CHECK_EQ(g.write(end, much), 65536);
  CHECK_EQ(g.write(end, much), -ARMU_ERRNO_EAGAIN);
  CHECK_EQ(armu_linux_conn_poll(g.p, end, ARMU_HOST_POLL_OUT), 0);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_WAIT);   // the write of the guest filled its direction and waits for room
  CHECK_EQ(g.read(end, 100000).size(), 65536);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 70000);
  // The run is over: the end reads what the guest wrote and then the end of the stream, and nobody listens.
  CHECK_EQ(g.read(end, 100000).size(), 4464);
  CHECK_EQ(g.read(end, 100000).size(), 0);
  CHECK_EQ(g.answer, 0);
  CHECK_EQ(g.write(end, "x"), -ARMU_ERRNO_EPIPE);
  CHECK_EQ(g.connect(), -ARMU_ERRNO_ECONNREFUSED);
}

TEST_CASE("what_a_connection_from_outside_holds_is_charged_to_the_budget_and_given_back") {
  Served g;
  Guest c = listening();
  // The guest takes the budget but one page with a file in memory (descriptor 4), and later gives it back.
  const uint64_t chunk = 16ull << 20;
  c.sys(NR_memfd_create, {kPath, 1}, 0).sys(NR_pwrite64, {4, kBuf, chunk, 0}, 0).sys(NR_pwrite64, {4, kBuf, chunk, 1ull << 30}, 0)
      .sys(NR_pwrite64, {4, kBuf, chunk, 2ull << 30}, 0).sys(NR_pwrite64, {4, kBuf, chunk - 4096, 3ull << 30}, 19)
      .sys(kAccept, {3, 0, 0}, 20).sys(NR_read, {5, kIn, 1}, 21).sys(NR_ftruncate, {4, 0}, 0).sys(NR_read, {5, kIn, 1}, 22).finish();
  g.go(c, kMemSize, kChunk);
  CHECK_EQ(g.result, ARMU_LINUX_WAIT);
  CHECK_EQ(g.x(19), (int64_t) (chunk - 4096));
  // The page has room for the listener (512 bytes), for three connections (two sockets each) and not for a fourth.
  for (int32_t i = 0; i < 3; i++) CHECK_EQ(g.connect(), i);
  CHECK_EQ(g.connect(), -ARMU_ERRNO_ENOMEM);
  // Two ends close and give 1024 bytes back: a write that does not fit in what is free takes nothing.
  CHECK_EQ(armu_linux_conn_close(g.p, 2), 0);
  CHECK_EQ(armu_linux_conn_close(g.p, 1), 0);
  CHECK_EQ(g.write(0, std::string(4096, 'b')), -ARMU_ERRNO_ENOMEM);
  CHECK_EQ(g.write(0, "x"), 1);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_WAIT);   // the file is empty, and the budget is back
  CHECK_EQ(g.x(21), 1);
  CHECK_EQ(g.write(0, std::string(4096, 'b')), 4096);
}

TEST_CASE("after_a_restore_a_connection_from_outside_is_reset_and_the_listener_still_listens") {
  Served g;
  Guest c = listening();
  c.sys(kAccept, {3, 0, 0}, 19).sys(NR_read, {4, kIn, 16}, 20)   // waits for the embedder: the snapshot is taken here
      .sys(NR_read, {4, kIn, 16}, 21).sys(kAccept, {3, 0, 0}, 22).sys(NR_read, {5, kIn, 16}, 23).sys(kAccept, {3, 0, 0}, 24).finish();
  g.go(c);
  const int32_t held = g.connect();
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_WAIT);
  const int32_t queued = g.connect();   // in the queue of the listener when the snapshot is taken
  CHECK_EQ(queued, 1);
  CHECK_EQ(armu_linux_after_restore(g.p), ARMU_OK);
  // No end is open in the restored run.
  CHECK_EQ(g.write(held, "x"), -ARMU_ERRNO_EBADF);
  CHECK_EQ(armu_linux_conn_close(g.p, queued), -ARMU_ERRNO_EBADF);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_WAIT);   // the last accept
  CHECK_EQ(g.x(20), -kEconnreset);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.x(22), 5);                 // the one that was queued is accepted, and reset too
  CHECK_EQ(g.x(23), -kEconnreset);
  CHECK_EQ(g.connect(), 0);             // the listener is as it was
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(24), 6);
}

}  // namespace

// The two ways a wait ends in the host (an internet listener, a datagram socket that has sent outside) at once in one poll: the run waits for the
// host, and either an embedder's connection or an arriving datagram ends it.
TEST_CASE("a_listener_and_a_datagram_socket_waiting_at_once_wait_for_the_host_and_either_ends_the_wait") {
  for (const bool connect : {true, false}) {
    Udp g;
    Guest c;
    c.sys(kSocket, {kInet, kStream, 0}).sys(kBind, {3, kWild, 16}).sys(kListen, {3, 8}).sys(kSocket, {kInet, kDatagram, 0})
        .sys(kSendto, {4, kOut, 4, 0, kOutside, 16}).sys(NR_ppoll, {kPollfd, 2, 0, 0, 8}, 19).finish();
    g.start(c);
    put_addresses(g);
    const uint8_t wild[16] = {2, 0, 0x1f, 0x90};
    g.put(kWild, wild, sizeof wild);
    g.put_str(kOut, "ping");
    const int32_t pollfd[4] = {3, 1, 4, 1};
    g.put(kPollfd, pollfd, sizeof pollfd);
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_WAIT);
    CHECK_EQ(g.out.timeout_ns, -1);
    if (connect) {
      CHECK_EQ(armu_linux_conn_open(g.p, 8080), 0);
    } else {
      g.w.only().in.push_back({kPeer, "pong"});
    }
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(19), 1);
    CHECK_EQ(g.get32(kPollfd + 4) >> 16, connect ? 1u : 0u);
    CHECK_EQ(g.get32(kPollfd + 12) >> 16, connect ? 0u : 1u);
  }
}
