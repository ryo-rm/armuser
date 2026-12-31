// Tests of the datagram sockets of the internet families (crates/linux/src/calls/datagrams_state.rs; host.h, "Datagrams"), with a host table that
// plays the outside: every datagram the layer hands it is kept with its destination, and the test puts the ones that arrive. It uses the addresses
// and constants of sockets.h. The kernel's answers to what a program does with a datagram socket are in tests/e2e/linux/datagram.c; these tests hold
// what the layer asks of a host, what it stops at, and the bounds on what a host answers.
#include "../linux_fixture.h"
#include "datagrams.h"
#include "threads.h"

namespace {

constexpr uint64_t kSendmmsg = 269;
constexpr int64_t kNotNow = 11, kEio = 5;

TEST_CASE("a_datagram_goes_to_the_host_with_its_destination_and_the_answer_comes_with_its_source") {
  Udp g;
  Guest c;
  c.sys(kSocket, {kInet, kDatagram, 0}, 19).sys(kSendto, {3, kOut, 4, 0, kOutside, 16}, 20).sys(kRecvfrom, {3, kIn, 64, 0, kFrom, kFromLength}, 21)
      .sys(kGetsockname, {3, kName, kLength}, 22).finish();
  g.start(c);
  put_addresses(g);
  g.put_str(kOut, "ping");
  const uint32_t length = 16;
  g.put(kFromLength, &length, 4);
  g.put(kLength, &length, 4);
  // The receive waits for the host, which holds what arrives: the layer holds no datagram.
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  CHECK_EQ(g.out.timeout_ns, -1);   // only the host can end the wait
  CHECK_EQ(g.x(19), 3);
  CHECK_EQ(g.x(20), 4);
  CHECK_EQ(g.w.sent.size(), 1);
  CHECK_EQ(g.w.sent[0].first == kPeer, true);   // 16 bytes of address, an IPv4 one as ::ffff:a.b.c.d, and the port, in network order
  CHECK_EQ(std::string(g.w.sent[0].second.c_str()), "ping");
  g.w.only().in.push_back({kPeer, "pong!"});
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(21), 5);
  CHECK_EQ(memcmp(g.get(kIn, 5).data(), "pong!", 5), 0);
  const uint8_t source[8] = {2, 0, 0, 80, 192, 0, 2, 1};
  CHECK_EQ(memcmp(g.get(kFrom, 8).data(), source, 8), 0);
  CHECK_EQ(g.get32(kFromLength), 16);
  // The socket's own name is the unspecified address and a port the layer chose at the send: the address the datagram left from is the host's.
  CHECK_EQ(g.x(22), 0);
  const uint8_t own[8] = {2, 0, 0x80, 0x00, 0, 0, 0, 0};
  CHECK_EQ(memcmp(g.get(kName, 8).data(), own, 8), 0);
  armu_linux_free(g.p);
  g.p = nullptr;
  CHECK_EQ(g.w.only().closed, true);   // the endpoint closes with the socket
}

TEST_CASE("outside_datagrams_omit_unavailable_packet_headers") {
  const uint64_t options[][2] = {
      {0, 6}, {0, 7}, {0, 8}, {0, 11}, {0, 12}, {0, 13}, {0, 18}, {0, 20}, {0, 23}, {0, 25}, {0, 26}, {0, 49},
      {41, 25}, {41, 49}, {41, 51}, {41, 66}, {41, 74},
  };
  for (auto [level, opt] : options) {
    const bool v4 = level == 0;
    const uint64_t family = v4 ? kInet : kInet6, addr = v4 ? kOutside : kOutside6, len = v4 ? 16 : 28;
    CAPTURE(level);
    CAPTURE(opt);
    Udp g;
    Guest c;
    c.sys(kSocket, {family, kDatagram, 0}).sys(kSetsockopt, {3, level, opt, kOne, 4}, 19)
        .sys(kSendto, {3, kOut, 4, 0, addr, len}, 20).sys(kConnect, {3, addr, len}, 21)
        .sys(kSetsockopt, {3, level, opt, kOne, 4}, 22).sys(kSendto, {3, kOut, 4, 0, 0, 0}, 23)
        .sys(kRecvmsg, {3, kHeader, 0}, 24).finish();
    g.start(c);
    put_addresses(g);
    const int value = !(v4 && opt == 49);
    g.put(kOne, &value, 4);
    const uint64_t vector[] = {kIn, 4}, header[] = {0, 0, kVector, 1, kMessage, 64, 0};
    g.put(kVector, vector, sizeof vector);
    g.put(kHeader, header, sizeof header);
    CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
    CHECK_EQ(g.x(19), 0);
    CHECK_EQ(g.x(20), 4);
    CHECK_EQ(g.x(21), 0);
    CHECK_EQ(g.x(22), 0);
    CHECK_EQ(g.x(23), 4);
    CHECK_EQ(g.w.sent.size(), 2);
    if (g.w.sent.empty()) continue;
    g.w.only().in.push_back({g.w.sent.back().first, "pong"});
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(24), 4);
    CHECK_EQ(g.get32(kHeader + 40), 0);
    CHECK_EQ(g.get32(kHeader + 48), 0);
  }
}

TEST_CASE("a_waiting_receive_keeps_the_bound_socket_after_close_and_reuse") {
  Udp g;
  Guest c;
  constexpr uint64_t tid = kBuf + 0x380;
  c.sys(kSocket, {kInet, kDatagram, 0}).sys(kBind, {3, kLoopback, 16});
  thread(c, 0, kStacks, tid);
  c.sys(kRecvfrom, {3, kIn, 16, 0, 0, 0}).sys(NR_exit, {0});
  c.parent().sys(NR_sched_yield, {}).sys(NR_close, {3}, 19)
      .sys(kSocket, {kInet, kDatagram, 0}, 20)
      .sys(kSendto, {3, kOut, 4, 0, kLoopback, 16}, 21)
      .sys(NR_futex, {tid, kFutexWait, 101, 0}).finish();
  g.go(c);
  REQUIRE_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), 3);
  CHECK_EQ(g.x(21), 4);
  CHECK_EQ(g.get32(kIn), g.get32(kOut));
}

TEST_CASE("datagrams_keep_their_boundaries_and_one_longer_than_the_buffer_is_cut") {
  Udp g;
  Guest c;
  c.sys(kSocket, {kInet, kDatagram, 0}).sys(kSendto, {3, kOut, 4, 0, kOutside, 16})
      .sys(kRecvfrom, {3, kIn, 3, 0, 0, 0}, 19).sys(kRecvfrom, {3, kIn + 16, 64, 0, 0, 0}, 20)
      .sys(kRecvmsg, {3, kHeader, 0}, 21).sys(kRecvfrom, {3, kIn + 32, 64, 0x40, 0, 0}, 22).finish();
  g.start(c);
  put_addresses(g);
  // A message that receives into 2 bytes, with room for the source.
  const uint64_t vector[2] = {kIn + 48, 2}, header[7] = {kFrom, 16, kVector, 1, 0, 0, 0};
  g.put(kVector, vector, sizeof vector);
  g.put(kHeader, header, sizeof header);
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  g.w.only().in.push_back({kPeer, "first"});
  g.w.only().in.push_back({kPeer, "second"});
  g.w.only().in.push_back({kPeer, "third"});
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 3);                                             // the bytes that fit: the rest of the datagram is gone
  CHECK_EQ(memcmp(g.get(kIn, 3).data(), "fir", 3), 0);
  CHECK_EQ(g.x(20), 6);                                             // the next receive is the next datagram, whole
  CHECK_EQ(memcmp(g.get(kIn + 16, 6).data(), "second", 6), 0);
  CHECK_EQ(g.x(21), 2);
  CHECK_EQ(g.get32(kHeader + 48), 0x20);                            // MSG_TRUNC: the message says that it was cut
  CHECK_EQ(g.get32(kHeader + 8), 16);                               // and has the length of the source
  CHECK_EQ(g.x(22), -kNotNow);
}

// What a host without a network answers is what a kernel without a route answers, and the socket is as it was.
TEST_CASE("a_destination_the_host_does_not_serve_is_a_network_out_of_reach") {
  Udp g;
  g.w.send = -ARMU_ERRNO_ENETUNREACH;
  Guest c;
  c.sys(kSocket, {kInet, kDatagram, 0}).sys(kSendto, {3, kOut, 4, 0, kOutside, 16}, 19).sys(kSendto, {3, kOut, 4, 0, kOutside, 16}, 20).finish();
  g.go(c);
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEnetunreach);
  CHECK_EQ(g.x(20), -kEnetunreach);
  CHECK_EQ(g.w.endpoints.size(), 1);
}

// datagram, send and receive come together (host.h): a table that lacks one, or a host of the WebAssembly module that answers ENOSYS to
// one, stops the run by name at the first datagram, not later with a query that went and an answer that cannot come.
TEST_CASE("a_host_without_the_datagram_functions_stops_the_first_datagram_by_name") {
  const char *stop = "unimplemented sendto of a datagram to an address outside the run";
  Guest c;
  c.sys(kSocket, {kInet, kDatagram, 0}).sys(kBind, {3, kAny, 16}, 19).sys(kConnect, {3, kOutside, 16}, 20).sys(kSendto, {3, kOut, 4, 0, kOutside, 16}).finish();
  {
    Proc g;   // the table of the other tests: no datagram functions
    g.start(c);
    put_addresses(g);
    const uint8_t any[16] = {2, 0};
    g.put(kAny, any, sizeof any);
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_STOP);
    CHECK_EQ(std::string(armu_linux_message(g.p)), stop);
    CHECK_EQ(g.x(19), 0);   // a bind and a connect ask the host nothing
    CHECK_EQ(g.x(20), 0);
  }
  for (int missing = 0; missing < 4; missing++) {
    Udp g;
    if (missing == 0) g.table.recvfrom = nullptr;
    if (missing == 1) g.table.sendto = nullptr;
    if (missing == 2) g.w.make = -ARMU_ERRNO_ENOSYS;
    if (missing == 3) g.w.send = -ARMU_ERRNO_ENOSYS;
    g.go(c);
    CHECK_EQ(g.result, ARMU_LINUX_STOP);
    CHECK_EQ(std::string(armu_linux_message(g.p)), stop);
  }
}

// A receive that nothing can end stops by name: the socket has no name, so no socket of the run sends to it, and nobody outside knows of it.
TEST_CASE("a_receive_on_a_socket_nobody_can_reach_and_a_shutdown_stop_by_name") {
  const auto stops = [](Guest &c, const char *message) {
    Udp g;
    g.go(c);
    CHECK_EQ(g.result, ARMU_LINUX_STOP);
    CHECK_EQ(std::string(armu_linux_message(g.p)), message);
    CHECK_EQ(g.w.endpoints.size(), 0);
  };
  Guest receive, shutdown;
  receive.sys(kSocket, {kInet, kDatagram, 0}).sys(kRecvfrom, {3, kIn, 16, 0, 0, 0}).finish();
  stops(receive, "unimplemented recvfrom that waits on a datagram socket that has no name and has sent nothing outside the run");
  shutdown.sys(kSocket, {kInet, kDatagram, 0}).sys(kConnect, {3, kOutside, 16}).sys(kShutdown, {3, 2}).finish();
  stops(shutdown, "unimplemented shutdown of a datagram socket");
}

TEST_CASE("a_host_without_room_or_without_a_datagram_says_not_now") {
  Udp g;
  g.w.send = -ARMU_ERRNO_EAGAIN;
  Guest c;
  c.sys(kSocket, {kInet, kDatagram | kNonblock, 0}).sys(NR_ppoll, {kPollfd, 1, 0, 0, 8}, 19)   // no endpoint yet: a send would make it
      .sys(kSendto, {3, kOut, 4, 0, kOutside, 16}, 20).sys(kRecvfrom, {3, kIn, 16, 0, 0, 0}, 21)
      .sys(kSendto, {3, kOut, 4, 0x4000, kOutside, 16}, 22)
      .sys(NR_fcntl, {3, 4, 2}).sys(kSendto, {3, kOut, 4, 0, kOutside, 16}, 23)                 // without O_NONBLOCK: waits for room
      .sys(NR_ppoll, {kPollfd, 1, 0, 0, 8}, 24).finish();
  g.start(c);
  put_addresses(g);
  g.put_str(kOut, "ping");
  const int32_t pollfd[2] = {3, 1 | 4};
  g.put(kPollfd, pollfd, sizeof pollfd);
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  CHECK_EQ(g.out.timeout_ns, -1);
  CHECK_EQ(g.x(19), 1);
  CHECK_EQ(g.x(20), -kNotNow);
  CHECK_EQ(g.x(21), -kNotNow);
  CHECK_EQ(g.x(22), -kNotNow);
  CHECK_EQ(g.w.sent.size(), 0);
  g.w.send = 0;
  g.w.only().in.push_back({kPeer, "pong"});
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(23), 4);
  CHECK_EQ(g.w.sent.size(), 1);
  CHECK_EQ(g.x(24), 1);
  CHECK_EQ(g.revents(), 1 | 4);   // a datagram has arrived, and the host takes one
}

// A wait with a limit ends at its limit when nothing arrives, which is how a resolver comes to ask again.
TEST_CASE("a_wait_for_a_datagram_ends_at_its_limit") {
  Udp g;
  g.host.step_ns = 1000000;
  Guest c;
  c.sys(kSocket, {kInet, kDatagram, 0}).sys(kSendto, {3, kOut, 4, 0, kOutside, 16}).sys(NR_ppoll, {kPollfd, 1, kTimeout, 0, 8}, 19).finish();
  g.start(c);
  put_addresses(g);
  const int32_t pollfd[2] = {3, 1};
  g.put(kPollfd, pollfd, sizeof pollfd);
  const int64_t limit[2] = {0, 50000000};
  g.put(kTimeout, limit, sizeof limit);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
}

TEST_CASE("a_connected_datagram_socket_sends_to_its_destination_and_takes_only_what_comes_from_it") {
  Udp g;
  Guest c;
  c.sys(kSocket, {kInet, kDatagram, 0}).sys(kConnect, {3, kOutside, 16}, 19).sys(kGetpeername, {3, kName, kLength}, 20)
      .sys(NR_write, {3, kOut, 4}, 21).sys(NR_read, {3, kIn, 16}, 22).sys(kRecvfrom, {3, kIn + 16, 16, 0x40, 0, 0}, 23).finish();
  g.start(c);
  put_addresses(g);
  g.put_str(kOut, "ping");
  const uint32_t length = 16;
  g.put(kLength, &length, 4);
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), 0);
  const uint8_t peer[8] = {2, 0, 0, 80, 192, 0, 2, 1};
  CHECK_EQ(memcmp(g.get(kName, 8).data(), peer, 8), 0);
  CHECK_EQ(g.x(21), 4);
  CHECK_EQ(g.w.sent.size(), 1);
  CHECK_EQ(g.w.sent[0].first == kPeer, true);
  g.w.only().in.push_back({kStranger, "stray"});
  g.w.only().in.push_back({kPeer, "pong"});
  g.w.only().in.push_back({kStranger, "stray"});
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(22), 4);
  CHECK_EQ(memcmp(g.get(kIn, 4).data(), "pong", 4), 0);
  CHECK_EQ(g.x(23), -kNotNow);   // the one after it came from elsewhere too
}

TEST_CASE("a_message_in_parts_is_one_datagram_and_sendmmsg_sends_one_for_each_message") {
  Udp g;
  Guest c;
  c.sys(kSocket, {kInet, kDatagram, 0}).sys(kSendmsg, {3, kHeader, 0}, 19).sys(kSendmmsg, {3, kHeader, 2, 0}, 20).sys(NR_writev, {3, kVector, 2}, 21)
      .sys(kConnect, {3, kOutside, 16}).sys(NR_writev, {3, kVector, 2}, 22).finish();
  g.go(c);
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 4);
  CHECK_EQ(g.x(20), 2);
  CHECK_EQ(g.get32(kHeader + 56), 4);         // the length of each message that went
  CHECK_EQ(g.get32(kHeader + 64 + 56), 2);
  CHECK_EQ(g.x(21), -89);                     // EDESTADDRREQ: a write has no destination before a connect
  CHECK_EQ(g.x(22), 4);
  CHECK_EQ(g.w.sent.size(), 4);
  CHECK_EQ(std::string(g.w.sent[0].second.c_str()), "ping");
  CHECK_EQ(std::string(g.w.sent[1].second.c_str()), "ping");
  CHECK_EQ(std::string(g.w.sent[2].second.c_str()), "pi");
  CHECK_EQ(std::string(g.w.sent[3].second.c_str()), "ping");   // the parts of a writev are one datagram
}

// The table has no call for the length of a datagram that waits: the layer takes the datagram to tell it, and the receive finds it there.
TEST_CASE("the_length_of_the_next_datagram_is_told_and_the_datagram_waits_for_the_receive") {
  Udp g;
  Guest c;
  c.sys(kSocket, {kInet, kDatagram, 0}).sys(NR_ioctl, {3, 0x541b, kIn}, 19).sys(kSendto, {3, kOut, 4, 0, kOutside, 16}).sys(NR_ioctl, {3, 0x541b, kIn + 4}, 20)
      .sys(kRecvfrom, {3, kIn + 16, 16, 0, 0, 0}, 21).sys(NR_ioctl, {3, 0x541b, kIn + 8}, 22).sys(NR_ppoll, {kPollfd, 1, 0, 0, 8}, 23)
      .sys(kRecvfrom, {3, kIn + 32, 16, 0, kFrom, kFromLength}, 24).sys(NR_ioctl, {3, 0x541b, kIn + 12}, 25).finish();
  g.start(c);
  put_addresses(g);
  const int32_t pollfd[2] = {3, 1}, mark[4] = {-1, -1, -1, -1};
  g.put(kPollfd, pollfd, sizeof pollfd);
  g.put(kIn, mark, sizeof mark);
  const uint32_t length = 16;
  g.put(kFromLength, &length, 4);
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.get32(kIn), 0);        // a socket that sent nothing
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.get32(kIn + 4), 0);    // nothing has arrived
  g.w.only().in.push_back({kPeer, "pong!"});
  g.w.only().in.push_back({kPeer, "x"});
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(21), 5);
  CHECK_EQ(g.get32(kIn + 8), 1);    // the length of the next one, which the layer now holds
  CHECK_EQ(g.w.only().in.size(), 0);
  CHECK_EQ(g.x(23), 1);             // and a wait finds
  CHECK_EQ(g.x(24), 1);
  CHECK_EQ(g.get(kIn + 32, 1)[0], 'x');
  const uint8_t source[8] = {2, 0, 0, 80, 192, 0, 2, 1};
  CHECK_EQ(memcmp(g.get(kFrom, 8).data(), source, 8), 0);
  CHECK_EQ(g.get32(kIn + 12), 0);
}

// A resolver asks for the errors of the path on its datagram socket: the option is kept, and a stream has none.
TEST_CASE("IP_RECVERR_is_kept_on_a_datagram_socket") {
  Udp g;
  Guest c;
  c.sys(kSocket, {kInet, kDatagram, 0}).sys(kSetsockopt, {3, 0, 11, kOne, 4}, 19).sys(kGetsockopt, {3, 0, 11, kIn, kLength}, 20)
      .sys(kSocket, {kInet, kStream, 0}).sys(kSetsockopt, {4, 0, 11, kOne, 4}, 21).finish();
  g.start(c);
  const int32_t one = 1;
  g.put(kOne, &one, sizeof one);
  const uint32_t length = 4;
  g.put(kLength, &length, 4);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.get32(kIn), 1);
}

// host.h: an endpoint is a cache. After a restore the layer asks nothing of the endpoint it held, not even its close, and the socket goes on
// with a new one: the datagram that was on its way is lost, and the next one arrives.
TEST_CASE("after_a_restore_a_datagram_socket_goes_on_with_a_new_endpoint") {
  Udp g;
  Guest c;
  c.sys(kSocket, {kInet, kDatagram, 0}).sys(kBind, {3, kAny, 16}).sys(kSendto, {3, kOut, 4, 0, kOutside, 16}, 19)
      .sys(kRecvfrom, {3, kIn, 16, 0, kFrom, kFromLength}, 20)   // waits for the host: the snapshot is taken here
      .sys(kSendto, {3, kOut, 2, 0, kOutside, 16}, 21).sys(kGetsockname, {3, kName, kLength}, 22).finish();
  g.start(c);
  put_addresses(g);
  g.put_str(kOut, "ping");
  const uint8_t any[16] = {2, 0, 0x30, 0x39};
  g.put(kAny, any, sizeof any);
  const uint32_t length = 16;
  g.put(kFromLength, &length, 4);
  g.put(kLength, &length, 4);
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  CHECK_EQ(g.x(19), 4);
  g.w.endpoints.at(200).in.push_back({kPeer, "lost"});   // an answer the old host had and the guest had not taken
  const int calls = g.w.calls;
  CHECK_EQ(armu_linux_after_restore(g.p), ARMU_OK);
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);   // the receive asks the new endpoint, where nothing has arrived
  CHECK_EQ(g.w.endpoints.size(), 2);
  g.w.endpoints.at(201).in.push_back({kPeer, "pong"});
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), 4);
  CHECK_EQ(memcmp(g.get(kIn, 4).data(), "pong", 4), 0);
  CHECK_EQ(g.x(21), 2);
  CHECK_EQ(g.w.sent_from.back(), 201);
  CHECK_EQ(memcmp(g.get(kName, 4).data(), any, 4), 0);   // the name of the socket was in the snapshot
  armu_linux_free(g.p);
  g.p = nullptr;
  CHECK_EQ(g.w.endpoints.at(200).closed, false);          // no call for the endpoint of the host that is gone, not even close
  CHECK_EQ(g.w.endpoints.at(200).in.size(), 1);
  CHECK_EQ(g.w.endpoints.at(201).closed, true);
  CHECK_LE(calls, g.w.calls);
}

// The layer bounds what a host answers: an errno no errno has is EIO, and a length is never more than the buffer the guest gave, whatever the
// host says the datagram was.
TEST_CASE("what_the_host_answers_to_a_receive_is_bounded") {
  for (const int32_t bad : {INT32_MIN, -5000, -0x7fffffff}) {
    Udp g;
    Guest c;
    c.sys(kSocket, {kInet, kDatagram | kNonblock, 0}).sys(kSendto, {3, kOut, 4, 0, kOutside, 16}).sys(kRecvfrom, {3, kIn, 16, 0, 0, 0}, 19).finish();
    g.w.receive = bad;
    g.go(c);
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(19), -kEio);
  }
  for (const int32_t length : {INT32_MAX, 70000, 9}) {
    Udp g;
    Guest c;
    c.sys(kSocket, {kInet, kDatagram, 0}).sys(kSendto, {3, kOut, 4, 0, kOutside, 16}).sys(kRecvfrom, {3, kIn, 8, 0, 0, 0}, 19).finish();
    g.start(c);
    put_addresses(g);
    const uint8_t mark[16] = {7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7};
    g.put(kIn, mark, sizeof mark);
    CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
    g.w.length = length;
    g.w.only().in.push_back({kPeer, "abc"});
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(19), 8);
    CHECK_EQ(memcmp(g.get(kIn + 8, 8).data(), mark, 8), 0);   // nothing beyond the buffer of the guest
  }
}

// The resolver of a C library sends a long query on a stream that the send itself opens (tests/e2e/linux/datagram.c has the kernel's answers).
TEST_CASE("a_send_with_MSG_FASTOPEN_is_the_connect_of_a_stream_that_does_not_wait") {
  constexpr uint64_t kFastopen = 0x20000000, kTcp = 6, kFastopenConnect = 30;
  {
    Net g;
    g.w.first_state = -ARMU_ERRNO_EAGAIN;
    Guest c;
    c.sys(kSocket, {kInet, kStream | kNonblock, 0}).sys(kSetsockopt, {3, kTcp, kFastopenConnect, kOne, 4}, 19).sys(kSendmsg, {3, kHeader, kFastopen | 0x4000}, 20)
        .sys(NR_ppoll, {kPollfd, 1, 0, 0, 8}, 21).sys(kSendmsg, {3, kHeader + 64, 0x4000}, 22).finish();
    g.start(c);
    put_addresses(g);
    g.put_str(kOut, "ping");
    const int32_t pollfd[2] = {3, 4}, one = 1;
    g.put(kPollfd, pollfd, sizeof pollfd);
    g.put(kOne, &one, sizeof one);
    const uint64_t vector[2] = {kOut, 4}, header[16] = {kOutside, 16, kVector, 1, 0, 0, 0, 0, 0, 0, kVector, 1, 0, 0, 0, 0};
    g.put(kVector, vector, sizeof vector);
    g.put(kHeader, header, sizeof header);
    CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
    CHECK_EQ(g.x(19), 0);
    CHECK_EQ(g.x(20), -kEinprogress);
    CHECK_EQ(std::string(g.w.only().out.c_str()), "");   // no byte went with the connect
    g.w.only().state = 0;
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(21), 1);
    CHECK_EQ(g.x(22), 4);
    CHECK_EQ(std::string(g.w.only().out.c_str()), "ping");
  }
  const auto stops = [](Guest &c, const char *message) {
    Net g;
    g.start(c);
    put_addresses(g);
    const int32_t one = 1;
    g.put(kOne, &one, sizeof one);
    const uint64_t vector[2] = {kOut, 4}, header[7] = {kOutside, 16, kVector, 1, 0, 0, 0};
    g.put(kVector, vector, sizeof vector);
    g.put(kHeader, header, sizeof header);
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_STOP);
    CHECK_EQ(std::string(armu_linux_message(g.p)), message);
  };
  Guest waits, connect;
  waits.sys(kSocket, {kInet, kStream, 0}).sys(kSendmsg, {3, kHeader, kFastopen}).finish();
  stops(waits, "unimplemented sendmsg with MSG_FASTOPEN on a socket that waits");
  connect.sys(kSocket, {kInet, kStream, 0}).sys(kSetsockopt, {3, kTcp, kFastopenConnect, kOne, 4}).sys(kConnect, {3, kOutside, 16}).finish();
  stops(connect, "unimplemented connect of a socket with TCP_FASTOPEN_CONNECT");
}

// sendto and sendmmsg with MSG_FASTOPEN are the same connect as sendmsg's, or the same stop by name: they do not fail with EPIPE and SIGPIPE.
TEST_CASE("sendto_and_sendmmsg_with_MSG_FASTOPEN_connect_a_stream_that_does_not_wait_and_stop_by_name_on_one_that_waits") {
  constexpr uint64_t kFastopen = 0x20000000;
  const auto run = [](Guest &c, bool stops, const char *message) {
    Net g;
    g.w.first_state = -ARMU_ERRNO_EAGAIN;
    g.start(c);
    put_addresses(g);
    g.put_str(kOut, "ping");
    const uint64_t vector[2] = {kOut, 4}, header[7] = {kOutside, 16, kVector, 1, 0, 0, 0};
    g.put(kVector, vector, sizeof vector);
    g.put(kHeader, header, sizeof header);
    g.run();
    if (stops) {
      CHECK_EQ(g.result, ARMU_LINUX_STOP);
      CHECK_EQ(std::string(armu_linux_message(g.p)), message);
    } else {
      CHECK_EQ(g.result, ARMU_LINUX_EXIT);
      CHECK_EQ(g.x(19), -kEinprogress);
      CHECK_EQ(g.w.connects, 1);
    }
  };
  Guest to, many, waits, waits_many;
  to.sys(kSocket, {kInet, kStream | kNonblock, 0}).sys(kSendto, {3, kOut, 4, kFastopen, kOutside, 16}, 19).finish();
  run(to, false, "");
  many.sys(kSocket, {kInet, kStream | kNonblock, 0}).sys(kSendmmsg, {3, kHeader, 1, kFastopen}, 19).finish();
  run(many, false, "");
  waits.sys(kSocket, {kInet, kStream, 0}).sys(kSendto, {3, kOut, 4, kFastopen, kOutside, 16}, 19).finish();
  run(waits, true, "unimplemented sendto with MSG_FASTOPEN on a socket that waits");
  waits_many.sys(kSocket, {kInet, kStream, 0}).sys(kSendmmsg, {3, kHeader, 1, kFastopen}, 19).finish();
  run(waits_many, true, "unimplemented sendmmsg with MSG_FASTOPEN on a socket that waits");
}

// The arguments that are an int or a socklen_t are the low 32 bits of their register; the size of a send buffer that is negative reads as a large one; a
// vector of more than 1024 entries is EMSGSIZE; a local address of no byte is EINVAL (a kernel's answers, recorded by tests/e2e/linux/sockets.c).
TEST_CASE("socket_calls_read_int_arguments_as_32_bits_and_answer_the_errors_of_a_kernel_for_sizes") {
  constexpr uint64_t kHigh = 1ull << 32, kSoSndbuf = 7, kSolSocket = 1;
  Guest c;
  const int32_t minus_one = -1;
  c.sys(kSocketpair, {kUnix, kStream, 0, kBuf + 0x300}, 18)
      .sys(kShutdown, {3, kHigh | 1, 0}, 19)                              // SHUT_WR, with a register that holds more
      .sys(NR_write, {4, kOut, 4}, 25)                                    // the peer still writes: SHUT_RDWR would end our reads
      .sys(NR_read, {3, kIn + 16, 16}, 26)
      .sys(kSocket, {kUnix, kStream, 0}, 20)
      .sys(kConnect, {5, kBuf + 0x400, 2}, 21)                            // an address that is a family and no name
      .sys(kSendmsg, {3, kHeader, 0x4000}, 22)                            // 1025 entries
      .sys(kSetsockopt, {4, kSolSocket, kSoSndbuf, kOne, 4}, 23)          // -1
      .sys(kGetsockopt, {4, kSolSocket, kSoSndbuf, kIn, kLength}, 24)
      .finish();
  Proc g;
  g.start(c);
  const uint8_t family[2] = {1, 0};
  g.put(kBuf + 0x400, family, 2);
  const uint64_t header[7] = {0, 0, kVector, 1025, 0, 0, 0};
  g.put(kHeader, header, sizeof header);
  g.put(kOne, &minus_one, 4);
  g.put(kOut, "pong", 4);
  const uint32_t length = 4;
  g.put(kLength, &length, 4);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(21), -22);
  CHECK_EQ(g.x(22), -90);
  CHECK_EQ(g.x(23), 0);
  CHECK_EQ(g.x(24), 0);
  CHECK_EQ(g.x(25), 4);
  CHECK_EQ(g.x(26), 4);
  CHECK_EQ(memcmp(g.get(kIn + 16, 4).data(), "pong", 4), 0);
  CHECK_EQ(g.get32(kIn), 2 * 4194304);
}

}  // namespace

// The length of a piece of a message is the guest's 64 bits, whatever the width of a size_t of the build: a piece of 2^32 + 3 bytes is a piece of that many (the
// datagram goes into it whole), not one of 3 bytes with the rest of the datagram in the next piece.
TEST_CASE("a_piece_of_a_message_longer_than_four_gibibytes_takes_the_whole_datagram_on_every_build") {
  Udp g;
  Guest c;
  c.sys(kSocket, {kInet, kDatagram, 0}).sys(kSendto, {3, kOut, 4, 0, kOutside, 16})
      .sys(NR_mmap, {0, 5ull << 30, 3, 0x22, ~0ull, 0}, 19);   // lazily mapped: nothing is held until it is written
  store(c, 19, kVector);
  c.mov(10, (1ull << 32) + 3);
  store(c, 10, kVector + 8);
  c.sys(kRecvmsg, {3, kHeader, 0}, 21).finish();
  g.start(c);
  put_addresses(g);
  const uint64_t second[2] = {kIn + 0x80, 16}, header[7] = {0, 0, kVector, 2, 0, 0, 0};
  g.put(kVector + 16, second, sizeof second);
  g.put(kHeader, header, sizeof header);
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  g.w.only().in.push_back({kPeer, "first"});
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_LE(1, g.x(19));
  CHECK_EQ(g.x(21), 5);
  CHECK_EQ(memcmp(g.get((uint64_t) g.x(19), 5).data(), "first", 5), 0);
  CHECK_EQ(g.get(kIn + 0x80, 1)[0], 0);   // the next piece is not touched
}

// A receive into a buffer that runs out of guest memory takes a datagram that fits before the end, as a kernel's copy does, and loses one that
// does not with EFAULT; a buffer with no byte in memory is EFAULT before a datagram is taken.
TEST_CASE("a_receive_into_a_buffer_that_runs_out_of_memory_takes_a_datagram_that_fits") {
  Udp g;
  Guest c;
  c.sys(kSocket, {kInet, kDatagram, 0}).sys(kSendto, {3, kOut, 4, 0, kOutside, 16})
      .sys(kRecvfrom, {3, kTop - 8, 64, 0, 0, 0}, 19).sys(kRecvfrom, {3, kTop - 8, 64, 0, 0, 0}, 20)
      .sys(kRecvfrom, {3, kTop, 64, 0, 0, 0}, 21).sys(kRecvfrom, {3, kIn, 64, 0, 0, 0}, 22).finish();
  g.start(c);
  put_addresses(g);
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  g.w.only().in.push_back({kPeer, "pong!"});
  g.w.only().in.push_back({kPeer, "longer than eight"});
  g.w.only().in.push_back({kPeer, "third"});
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 5);
  CHECK_EQ(memcmp(g.get(kTop - 8, 5).data(), "pong!", 5), 0);
  CHECK_EQ(g.x(20), -kEfault);
  CHECK_EQ(g.x(21), -kEfault);
  CHECK_EQ(g.x(22), 5);
  CHECK_EQ(memcmp(g.get(kIn, 5).data(), "third", 5), 0);
}
