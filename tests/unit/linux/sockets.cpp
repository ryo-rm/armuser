// Tests of the calls of the group sockets (stream sockets of the local family and of the internet families on the loopback addresses;
// crates/linux/src/calls/sockets_state.rs), and of the connections outside the run, with a host table that plays the outside. The kernel's answers to
// what a program does with these calls are in tests/e2e/linux/sockets.c; these tests hold what the layer stops at, by name, and the limits on what a
// guest can make the layer keep.
#include "../linux_fixture.h"
#include "sockets.h"
#include "threads.h"

namespace {

void socket_stops_with(Guest &c, const char *message) {
  Proc g;
  g.start(c);
  put_addresses(g);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(g.p)), message);
}

// The result of the last call of c, which stored it in x19.
int64_t socket_answer(Guest &c) {
  Proc g;
  g.start(c);
  put_addresses(g);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  return g.x(19);
}

TEST_CASE("tcp_disconnect_resets_the_peer_and_allows_reconnect") {
  Proc g;
  Guest c;
  c.sys(kSocket, {kInet, kStream, 0}).sys(kBind, {3, kLoopback, 16}).sys(kListen, {3, 1})
      .sys(kSocket, {kInet, kStream, 0}).sys(kConnect, {4, kLoopback, 16}, 19).sys(kAccept, {3, 0, 0})
      .sys(NR_write, {5, kLoopback, 1}).sys(kConnect, {4, kAny, 2}, 20)
      .sys(kGetpeername, {4, kName, kLength}, 21).sys(NR_read, {5, kIn, 1}, 22)
      .sys(kConnect, {4, kLoopback, 16}, 23).sys(kAccept, {3, 0, 0})
      .sys(NR_write, {6, kLoopback + 4, 1}).sys(NR_read, {4, kIn, 1}, 24).finish();
  g.start(c);
  put_addresses(g);
  g.run();
  REQUIRE_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), -107);  // ENOTCONN
  CHECK_EQ(g.x(22), -kEconnreset);
  CHECK_EQ(g.x(23), 0);
  CHECK_EQ(g.x(24), 1);
  CHECK_EQ(g.get(kIn, 1)[0], 127);
}

// A datagram socket of an internet family is in linux/datagrams.cpp.
TEST_CASE("a_socket_of_a_kind_the_layer_does_not_have_is_refused") {
  const struct { uint64_t family, type; int64_t result; } cases[] = {
      {kUnix, 4, -94},   // SOCK_RDM: ESOCKTNOSUPPORT
      {kInet, 5, -94},   // SOCK_SEQPACKET of the internet family
      {17, 3, -1},       // AF_PACKET: EPERM
      {kInet, 3, -93},   // SOCK_RAW without a protocol: EPROTONOSUPPORT
      {kInet, 11, -22},  // past the socket types: EINVAL
      {40, 1, -97},      // AF_VSOCK: EAFNOSUPPORT
  };
  for (const auto &k : cases) {
    Guest c;
    c.sys(kSocket, {k.family, k.type, 0}, 19).finish();
    CHECK_EQ(socket_answer(c), k.result);
  }
}

TEST_CASE("a_socketpair_outside_the_local_family_is_refused_as_socket_refuses") {
  const struct { uint64_t family, type, protocol; int64_t result; } cases[] = {
      {kInet, kDatagram, 17, -95},
      {kInet, kDatagram, 6, -93},
      {kInet, kStream, 1, -93},
      {kInet, 3, 0, -93},
      {kInet, 3, 1, -1},    // a raw socket of a protocol: EPERM
      {kInet, 5, 0, -94},
      {40, kStream, 0, -97},
  };
  for (const auto &k : cases) {
    Guest c;
    c.sys(kSocketpair, {k.family, k.type, k.protocol, kBuf}, 19).finish();
    CHECK_EQ(socket_answer(c), k.result);
  }
}

// An address that is neither a loopback address nor the wildcard address is outside the run. The host table of these tests has no stream functions
// (host.h, "Streams"), so a connect there stops by name; a bind there stops on every host.
TEST_CASE("an_address_outside_the_run_stops_bind_and_connect_by_name") {
  Guest bind, connect, connect6;
  bind.sys(kSocket, {kInet, kStream, 0}).sys(kBind, {3, kOutside, 16}).finish();
  socket_stops_with(bind, "unimplemented bind to an address outside the run");
  connect.sys(kSocket, {kInet, kStream, 0}).sys(kConnect, {3, kOutside, 16}).finish();
  socket_stops_with(connect, "unimplemented connect to an address outside the run");
  connect6.sys(kSocket, {kInet6, kStream, 0}).sys(kConnect, {3, kOutside6, 28}).finish();
  socket_stops_with(connect6, "unimplemented connect to an address outside the run");
}

TEST_CASE("every_loopback_address_is_of_the_run") {
  Proc g;
  Guest c;
  c.sys(kSocket, {kInet, kStream, 0}, 19).sys(kBind, {3, kLoopback, 16}, 20).sys(kSocket, {kInet, kStream, 0}, 21).sys(kConnect, {4, kLoopback, 16}, 22).finish();
  g.start(c);
  put_addresses(g);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 3);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(22), -111);   // ECONNREFUSED: the socket at the address does not listen
}

TEST_CASE("invalid_multicast_requests_are_checked_before_option_support") {
  Guest membership, options, group;
  membership.sys(kSocket, {kInet, kStream, 0}).sys(kSetsockopt, {3, 0, 35, kBuf, 8}, 19).finish();   // IP_ADD_MEMBERSHIP
  CHECK_EQ(socket_answer(membership), -22);
  options.sys(kSocket, {kInet, kStream, 0}).sys(kSetsockopt, {3, 0, 4, kBuf, 4}, 19).finish();      // IP_OPTIONS
  CHECK_EQ(socket_answer(options), -92);
  group.sys(kSocket, {kInet6, kStream, 0}).sys(kSetsockopt, {3, 41, 20, kBuf, 20}, 19).finish();    // IPV6_JOIN_GROUP
  CHECK_EQ(socket_answer(group), -71);
}

TEST_CASE("a_receive_that_faults_keeps_the_write_it_could_not_finish") {
  Proc g;
  Guest c;
  const uint64_t iov = kBuf + 0x400, msg = kBuf + 0x440;
  c.sys(kSocketpair, {kUnix, kStream, 0, kBuf + 0x300})
      .sys(NR_write, {3, kBuf, 4}, 19)
      .sys(NR_write, {3, kBuf, 2}, 20)
      .sys(NR_read, {4, kIn, 1}, 21)         // 3 bytes of the first write are left
      .sys(kRecvmsg, {4, msg, 0}, 22)        // 2 bytes fit: EFAULT
      .sys(kRecvmsg, {4, msg + 0x40, 0}, 23) // 4 bytes fit: the 3 of the first write
      .sys(NR_read, {4, kIn, 8}, 24)
      .finish();
  g.start(c);
  const uint64_t ranges[4] = {kIn, 2, 0, 8}, wide[4] = {kIn, 4, 0, 8};
  g.put(iov, ranges, sizeof ranges);
  g.put(iov + 0x20, wide, sizeof wide);
  const uint64_t first[7] = {0, 0, iov, 2, 0, 0, 0}, second[7] = {0, 0, iov + 0x20, 2, 0, 0, 0};
  g.put(msg, first, sizeof first);
  g.put(msg + 0x40, second, sizeof second);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(22), -14);
  CHECK_EQ(g.x(23), 3);
  CHECK_EQ(g.x(24), 2);
}

// The layer keeps where each send ended for a receive that faults, as runs of sends of one length. Sends of lengths that alternate make a run
// each; past 512 runs the later sends count as part of the last one, so that the record stays small beside the bytes.
TEST_CASE("the_ends_of_sends_a_queue_keeps_are_bounded") {
  Proc g;
  Guest c;
  const uint64_t iov = kBuf + 0x400, msg = kBuf + 0x440, in = kBuf + 0x1000;
  c.sys(kSocketpair, {kUnix, kStream, 0, kBuf + 0x300});
  for (int i = 0; i < 300; i++) c.sys(NR_write, {3, kBuf, 1}).sys(NR_write, {3, kBuf, 2});
  c.sys(kRecvmsg, {4, msg, 0}, 19).sys(kRecvfrom, {4, in, 1000, 0x40, 0, 0}, 20).finish();
  g.start(c);
  const uint64_t ranges[4] = {in, 870, 0, 64};
  g.put(iov, ranges, sizeof ranges);
  const uint64_t header[7] = {0, 0, iov, 2, 0, 0, 0};
  g.put(msg, header, sizeof header);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 768);
  CHECK_EQ(g.x(20), 132);
}

TEST_CASE("the_uses_of_a_socket_the_layer_does_not_have_stop_by_name") {
  Guest ancillary;
  // A control message of the IP level on an internet socket, which a kernel may act on.
  ancillary.sys(kSocket, {kInet, kDatagram, 0}).sys(kSendmsg, {3, kMessage, 0}).finish();
  {
    Proc g;
    g.start(ancillary);
    put_addresses(g);
    put_control(g, 16, 0, 1, 0);
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_STOP);
    CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented sendmsg with ancillary data");
  }
}

// MSG_WAITALL asks nothing of a receive that need not wait: the bytes are there, or the peer sends no more.
TEST_CASE("a_receive_with_msg_waitall_that_need_not_wait_gives_what_is_there") {
  Proc g;
  Guest c;
  c.sys(kSocketpair, {kUnix, kStream, 0, kBuf + 0x300})
      .sys(NR_write, {4, kBuf, 4})
      .sys(kRecvfrom, {3, kBuf + 0x10, 4, 0x100, 0, 0}, 19)
      .sys(NR_write, {4, kBuf, 4})
      .sys(kShutdown, {4, 1})
      .sys(kRecvfrom, {3, kBuf + 0x20, 8, 0x100, 0, 0}, 20)
      .sys(kRecvfrom, {3, kBuf + 0x30, 8, 0x100, 0, 0}, 21)
      .finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 4);
  CHECK_EQ(g.x(20), 4);
  CHECK_EQ(g.x(21), 0);
}

TEST_CASE("a_parked_vectored_waitall_keeps_its_socket_and_checks_the_remaining_destination") {
  Proc g;
  Guest c;
  constexpr uint64_t second = 0xa00000, tid = kBuf + 0x80;
  c.sys(NR_mmap, {second, 4096, 3, 0x32, ~0ull, 0}, 21)
      .sys(kSocketpair, {kUnix, kStream, 0, kBuf + 0x300})
      .sys(kSocketpair, {kUnix, kStream, 0, kBuf + 0x308})
      .sys(NR_write, {4, kBuf, 1});
  thread(c, 0, kStacks, tid);
  c.mov(9, kIn);
  c.raw({ldrw(10, 9, 0), 0x34ffffeau});  // cbz w10, .-4: wait for the first byte
  uint64_t peer = 4;
  SUBCASE("replace the descriptor") {
    c.sys(NR_dup3, {5, 3, 0});  // dup2(5, 3)
    c.sys(NR_write, {4, kBuf + 1, 3});  // Complete the pending receive on its original socket.
    peer = 6;
  }
  SUBCASE("unmap the second buffer") { c.sys(NR_munmap, {second, 4096}); }
  SUBCASE("redirect the second buffer") {
    c.mov(10, kIn + 8);
    store(c, 10, kIov + 16);
  }
  SUBCASE("invalidate the vector") { c.sys(NR_mprotect, {kIov, 4096, 0}); }
  c.sys(NR_write, {peer, kBuf + 1, 4}).sys(NR_exit, {0});
  c.parent().sys(kRecvmsg, {3, kMessage, 0x100}, 19)
      .sys(NR_futex, {tid, kFutexWait, 101, 0})
      .sys(kRecvfrom, {3, kIn + 16, 4, 0x40}, 20).finish();
  g.start(c);
  g.put(kBuf, "abcde", 5);
  const uint64_t ranges[] = {kIn, 2, second, 2}, header[] = {0, 0, kIov, 2, 0, 0, 0};
  g.put(kIov, ranges, sizeof ranges);
  g.put(kMessage, header, sizeof header);
  g.run();
  REQUIRE_EQ(g.result, ARMU_LINUX_EXIT);
  REQUIRE_EQ(g.x(21), second);
  if (peer == 6) {
    CHECK_EQ(g.x(19), 4);
    CHECK_EQ(g.get32(kIn), 'a' | ('b' << 8));
    CHECK_EQ(g.get32(second), 'c' | ('d' << 8));
  } else {
    CHECK_EQ(g.x(19), 1);
    CHECK_EQ(g.get32(kIn), 'a');
  }
  CHECK_EQ(g.get32(kIn + 8), 0);
  CHECK_EQ(g.x(20), 4);
  CHECK_EQ(g.get32(kIn + 16), g.get32(kBuf + 1));
}

TEST_CASE("a_peek_leaves_the_bytes_of_a_stream_for_the_next_receive") {
  Proc g;
  Guest c;
  c.sys(kSocketpair, {kUnix, kStream, 0, kBuf + 0x300})
      .sys(NR_write, {4, kBuf, 4}, 0)
      .sys(kRecvfrom, {3, kBuf + 0x10, 2, 2, 0, 0}, 19)     // MSG_PEEK
      .sys(kRecvfrom, {3, kBuf + 0x20, 8, 2, 0, 0}, 20)
      .sys(kRecvfrom, {3, kBuf + 0x30, 8, 0, 0, 0}, 21)
      .sys(kRecvfrom, {3, kBuf + 0x40, 8, 0x41, 0, 0}, 22)  // MSG_DONTWAIT | MSG_OOB
      .finish();
  g.start(c);
  g.put(kBuf, "abcd", 4);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 2);
  CHECK_EQ(g.x(20), 4);
  CHECK_EQ(g.x(21), 4);
  CHECK_EQ(g.get32(kBuf + 0x30), g.get32(kBuf));
  CHECK_EQ(g.x(22), -95);
}

// The connections that wait in the queue of a listener are reset when its reading side is shut.
TEST_CASE("a_listener_whose_reading_side_is_shut_accepts_no_more") {
  Proc g;
  Guest c;
  c.sys(kSocket, {kInet, kStream, 0}).sys(kBind, {3, kLoopback, 16}).sys(kListen, {3, 1})
      .sys(kSocket, {kInet, kStream, 0}).sys(kConnect, {4, kLoopback, 16})   // waits in the queue
      .sys(kShutdown, {3, 1}, 19)
      .sys(kShutdown, {3, 0}, 20)
      .sys(kAccept, {3, 0, 0}, 21)
      .sys(kRecvfrom, {4, kBuf, 1, 0, 0, 0}, 22)
      .finish();
  g.start(c);
  put_addresses(g);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), -kEinval);
  CHECK_EQ(g.x(22), -104);   // ECONNRESET
}

// A socket and the bytes that wait in a connection are charged to the memory budget of the layer (the size of guest memory), and go back when the
// socket closes: a guest cannot make the layer hold more than the budget in sockets.
TEST_CASE("sockets_and_what_they_hold_are_charged_to_the_budget_and_given_back_at_the_close") {
  Proc g;
  Guest c;
  const uint64_t chunk = 16ull << 20, held = 65536;
  c.sys(kSocketpair, {kUnix, kStream, 0, kBuf + 0x300}, 19)     // descriptors 3 and 4
      .sys(NR_memfd_create, {kPath, 1}, 0)                       // descriptor 5, which takes the budget but one page
      .sys(NR_pwrite64, {5, kBuf, chunk, 0}, 0)
      .sys(NR_pwrite64, {5, kBuf, chunk, 1ull << 30}, 0)
      .sys(NR_pwrite64, {5, kBuf, chunk, 2ull << 30}, 0)
      .sys(NR_pwrite64, {5, kBuf, chunk - 4096, 3ull << 30}, 20)
      .sys(NR_write, {3, kBuf, held}, 21);                       // more than the page that is left
  // The two sockets took 1024 bytes of that page: it has room for six more, descriptors 6 to 11, and not for a seventh.
  for (int i = 0; i < 6; i++) c.sys(kSocket, {kUnix, kStream, 0}, 22);
  c.sys(kSocket, {kUnix, kStream, 0}, 23)
      .sys(NR_ftruncate, {5, 0}, 0)                              // the pages go back
      .sys(NR_write, {3, kBuf, held}, 24)
      .sys(NR_close, {3}, 0)
      .sys(NR_close, {4}, 0);                                    // with 65536 bytes nobody read
  for (uint64_t fd = 6; fd < 12; fd++) c.sys(NR_close, {fd}, 0);
  c.sys(NR_pwrite64, {5, kBuf, chunk, 0}, 0)
      .sys(NR_pwrite64, {5, kBuf, chunk, 1ull << 30}, 0)
      .sys(NR_pwrite64, {5, kBuf, chunk, 2ull << 30}, 0)
      .sys(NR_pwrite64, {5, kBuf, chunk, 3ull << 30}, 25)        // the whole budget again
      .finish();
  g.start(c, kMemSize, kChunk);
  g.put_str(kPath, "m");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), (int64_t) (chunk - 4096));
  CHECK_EQ(g.x(21), -105);   // ENOBUFS
  CHECK_EQ(g.x(22), 11);
  CHECK_EQ(g.x(23), -105);
  CHECK_EQ(g.x(24), (int64_t) held);
  CHECK_EQ(g.x(25), (int64_t) chunk);
}

// The name of a path listener is the inode number of its file, and the file is found again by its path after a restore (armu_linux_after_restore): a
// host that numbers the files otherwise would make another file the name of a socket, so the run stops by name instead.
constexpr const char *kRestoreStop = "unimplemented restore of a file that was removed, renamed or replaced since the snapshot (the host cannot reopen it by its path)";
void bind_then_restore(Proc &g, bool same_numbers) {
  Guest c;
  c.sys(kSocket, {kUnix, kStream, 0}, 19).sys(kBind, {3, kBuf, 4}, 20);
  const uint64_t spin = c.here();
  c.spin().sys(NR_getpid, {0}, 21).finish();
  g.start(c);
  const uint8_t name[4] = {1, 0, '/', 's'};
  g.put(kBuf, name, sizeof name);
  stop_at_spin(g);
  CHECK_EQ(g.x(20), 0);
  if (!same_numbers) {
    // The restored host has another file under the number of the name.
    const uint64_t number = g.host.files.at("/s").ino;
    g.host.files.erase("/s");
    g.host.add("/other", false);
    g.host.files.at("/other").ino = number;
  }
  CHECK_EQ(armu_linux_after_restore(g.p), ARMU_OK);
  leave_spin(g, spin);
  g.run();
}

TEST_CASE("a_restore_onto_a_host_with_the_file_of_a_name_under_another_number_stops_by_name") {
  Proc g;
  bind_then_restore(g, false);
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(g.p)), kRestoreStop);
}

TEST_CASE("a_restore_onto_a_host_that_keeps_the_numbers_goes_on") {
  Proc g;
  bind_then_restore(g, true);
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_LE(1, g.x(21));
}

// A kernel moves the bytes between a pipe and a socket: the layer stops by name, and does not answer EINVAL.
TEST_CASE("a_splice_of_a_socket_stops_by_name") {
  Guest to_socket, from_socket;
  to_socket.sys(kSocketpair, {kUnix, kStream, 0, kBuf + 0x300}).sys(NR_pipe2, {kBuf + 0x310, 0}).sys(NR_splice, {5, 0, 3, 0, 1, 0}).finish();
  socket_stops_with(to_socket, "unimplemented splice of a socket");
  from_socket.sys(kSocketpair, {kUnix, kStream, 0, kBuf + 0x300}).sys(NR_pipe2, {kBuf + 0x310, 0}).sys(NR_splice, {3, 0, 6, 0, 1, 0}).finish();
  socket_stops_with(from_socket, "unimplemented splice of a socket");
}

// SOCK_PACKET (10) of the internet family is a packet socket, which needs a privilege. The kernel that records the oracle files runs as root.
TEST_CASE("a_socket_of_the_packet_type_is_EPERM") {
  Guest c;
  c.sys(kSocket, {kInet, 10, 0}, 19).finish();
  CHECK_EQ(socket_answer(c), -1);
}

// ---- Connections outside the run (host.h, "Streams"). The host table of these tests plays the outside (sockets.h): connect makes a stream whose
// bytes, state and room the test sets, and every call the layer makes for a stream is counted.
TEST_CASE("a_connect_outside_the_run_goes_to_the_host_and_the_bytes_go_both_ways") {
  Net g;
  Guest c;
  c.sys(kSocket, {kInet, kStream, 0}, 19).sys(kConnect, {3, kOutside, 16}, 20).sys(NR_write, {3, kPath, 4}, 21).sys(NR_read, {3, kIn, 16}, 22)
      .sys(kGetpeername, {3, kName, kLength}, 23).sys(kSocket, {kInet6, kStream, 0}, 24).sys(kConnect, {4, kOutside6, 28}, 25).finish();
  g.start(c);
  put_addresses(g);
  g.put_str(kPath, "ping");
  const uint32_t length = 16;
  g.put(kLength, &length, 4);
  // The read waits for the host, which holds the bytes of the stream: the layer holds none.
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), 4);
  CHECK_EQ(std::string(g.w.only().out.c_str()), "ping");
  g.w.only().in = "pong";
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(22), 4);
  CHECK_EQ(memcmp(g.get(kIn, 4).data(), "pong", 4), 0);
  CHECK_EQ(g.x(23), 0);
  const uint8_t peer[8] = {2, 0, 0, 80, 192, 0, 2, 1};   // the address the guest asked for
  CHECK_EQ(memcmp(g.get(kName, 8).data(), peer, 8), 0);
  // The destination is 16 bytes of address and the port, in network order: an IPv4 address as ::ffff:a.b.c.d.
  CHECK_EQ(g.x(25), 0);
  const uint8_t six[18] = {0x20, 0x01, 0x0d, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 80};
  CHECK_EQ(g.w.name.size(), 18);
  CHECK_EQ(memcmp(g.w.name.data(), six, 18), 0);
  // Both streams close with their sockets, when the run is freed.
  armu_linux_free(g.p);
  g.p = nullptr;
  for (const auto &s : g.w.streams) CHECK_EQ(s.second.closed, true);
  CHECK_EQ(g.w.only().shut, UINT32_MAX);   // a close without a linger of 0 seconds asks for no reset
}

TEST_CASE("a_peek_of_an_outside_connection_leaves_the_bytes_for_the_next_receive") {
  Net g;
  Guest c;
  c.sys(kSocket, {kInet, kStream, 0}, 19).sys(kConnect, {3, kOutside, 16}, 20)
      .sys(kRecvfrom, {3, kIn, 2, 0x42, 0, 0}, 21)            // MSG_PEEK | MSG_DONTWAIT, nothing there
      .sys(kRecvfrom, {3, kIn, 2, 2, 0, 0}, 22)               // MSG_PEEK waits for the host
      .sys(kRecvfrom, {3, kIn + 0x10, 16, 2, 0, 0}, 23)       // MSG_PEEK sees all there is, the end after it
      .sys(73, {kPollfd, 1, 0, 0}, 24)                        // ppoll
      .sys(NR_read, {3, kIn + 0x20, 1}, 25)
      .sys(kRecvfrom, {3, kIn + 0x30, 16, 0, 0, 0}, 26)
      .sys(kRecvfrom, {3, kIn + 0x40, 16, 2, 0, 0}, 27)
      .sys(NR_read, {3, kIn + 0x50, 16}, 28)
      .finish();
  g.start(c);
  put_addresses(g);
  const int32_t pollfd[2] = {3, 1};
  g.put(kPollfd, pollfd, sizeof pollfd);
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  CHECK_EQ(g.x(21), -11);   // EAGAIN
  g.w.only().in = "pong";
  g.w.only().in_end = true;
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(22), 2);
  CHECK_EQ(g.x(23), 4);
  CHECK_EQ(memcmp(g.get(kIn + 0x10, 4).data(), "pong", 4), 0);
  CHECK_EQ(g.x(24), 1);
  CHECK_EQ(g.x(25), 1);
  CHECK_EQ(g.x(26), 3);
  CHECK_EQ(memcmp(g.get(kIn + 0x30, 3).data(), "ong", 3), 0);
  CHECK_EQ(g.x(27), 0);
  CHECK_EQ(g.x(28), 0);
}

TEST_CASE("an_outside_stream_waits_for_the_requested_peek_and_low_water") {
  for (unsigned flags : {0x102u, 2u, 0u}) {
    Net g;
    Guest c;
    c.sys(kSocket, {kInet, kStream, 0}).sys(kConnect, {3, kOutside, 16});
    if (flags != 0x102) c.sys(kSetsockopt, {3, 1, 18, kOne, 4});
    c.sys(kRecvfrom, {3, kIn, 5, flags, 0, 0}, 20);
    if (flags) c.sys(NR_read, {3, kIn + 16, 5}, 21);
    c.finish();
    g.start(c);
    put_addresses(g);
    const int low = 5;
    g.put(kOne, &low, 4);
    REQUIRE_EQ(g.step(), ARMU_LINUX_WAIT);
    g.w.only().in = "ab";
    REQUIRE_EQ(g.step(), ARMU_LINUX_WAIT);
    g.w.only().in += "cde";
    REQUIRE_EQ(g.step(), ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(20), 5);
    CHECK_EQ(text(g, kIn, 5), "abcde");
    if (flags) CHECK_EQ(text(g, kIn + 16, 5), "abcde");
  }
}

TEST_CASE("poll_and_epoll_wait_for_low_water_on_an_outside_stream") {
  for (bool epoll : {false, true}) {
    Net g;
    Guest c;
    c.sys(kSocket, {kInet, kStream, 0}).sys(kConnect, {3, kOutside, 16}).sys(kSetsockopt, {3, 1, 18, kOne, 4});
    if (epoll) c.sys(NR_epoll_create1, {0}).sys(NR_epoll_ctl, {4, 1, 3, kMessage}).sys(NR_epoll_pwait, {4, kIn, 1, ~0ull, 0, 8}, 20);
    else c.sys(NR_ppoll, {kPollfd, 1, 0, 0, 8}, 20);
    c.sys(NR_read, {3, kIn + 32, 5}, 21).finish();
    g.start(c);
    put_addresses(g);
    const int low = 5, pollfd[] = {3, 1};
    const uint64_t event[] = {1, 1};
    g.put(kMessage, event, sizeof event);
    g.put(kPollfd, pollfd, sizeof pollfd);
    g.put(kOne, &low, 4);
    REQUIRE_EQ(g.step(), ARMU_LINUX_WAIT);
    g.w.only().in = "ab";
    REQUIRE_EQ(g.step(), ARMU_LINUX_WAIT);
    CHECK_EQ(g.x(20), 0);
    g.w.only().in += "cde";
    REQUIRE_EQ(g.step(), ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(20), 1);
    CHECK_EQ(g.x(21), 5);
  }
}

TEST_CASE("an_outside_stream_with_a_large_low_water_mark_reports_the_end") {
  for (bool eof : {false, true}) {
    Net g;
    Guest c;
    c.sys(kSocket, {kInet, kStream, 0}).sys(kConnect, {3, kOutside, 16}).sys(kSetsockopt, {3, 1, 18, kOne, 4})
        .sys(NR_ppoll, {kPollfd, 1, 0, 0, 8}, 20).sys(kRecvfrom, {3, kIn, 1, 2, 0, 0}, 21).finish();
    g.start(c);
    put_addresses(g);
    const int low = 65537, pollfd[] = {3, 1};
    g.put(kOne, &low, 4);
    g.put(kPollfd, pollfd, sizeof pollfd);
    REQUIRE_EQ(g.step(), ARMU_LINUX_WAIT);
    g.w.only().in.assign(low - 1, 'x');
    REQUIRE_EQ(g.step(), ARMU_LINUX_WAIT);
    if (eof) g.w.only().in_end = true;
    else g.w.only().in = "y";
    REQUIRE_EQ(g.step(), ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(20), 1);
    CHECK_EQ(g.x(21), 1);
    CHECK_EQ(text(g, kIn, 1), "x");
  }
}

TEST_CASE("a_close_with_peeked_bytes_nobody_read_asks_the_host_for_a_reset") {
  Net g;
  Guest c;
  c.sys(kSocket, {kInet, kStream, 0}, 19).sys(kConnect, {3, kOutside, 16}, 20).sys(kRecvfrom, {3, kIn, 2, 2, 0, 0}, 21).sys(NR_close, {3}, 22).finish();
  g.start(c);
  put_addresses(g);
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  g.w.only().in = "pong";
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(21), 2);
  CHECK_EQ(g.w.only().shut, ARMU_HOST_SHUT_RESET);
  CHECK_EQ(g.w.only().closed, true);
}

TEST_CASE("a_truncating_receive_of_an_outside_connection_drops_the_bytes_it_counts") {
  Net g;
  Guest c;
  c.sys(kSocket, {kInet, kStream, 0}, 19).sys(kConnect, {3, kOutside, 16}, 20).sys(kRecvfrom, {3, 0, 3, 0x20, 0, 0}, 21).sys(NR_read, {3, kIn, 16}, 22).finish();
  g.start(c);
  put_addresses(g);
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  g.w.only().in = "pong";
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(21), 3);
  CHECK_EQ(g.x(22), 1);
  CHECK_EQ(memcmp(g.get(kIn, 1).data(), "g", 1), 0);
}

// TIOCOUTQ (0x5411) of a connection outside: the table has no way to ask the host. SO_REUSEPORT shares no port.
TEST_CASE("the_send_queue_of_a_connection_outside_is_enotty_and_a_shared_port_is_kept") {
  Net g;
  Guest c;
  c.sys(kSocket, {kInet, kStream, 0}).sys(kConnect, {3, kOutside, 16}).sys(NR_ioctl, {3, 0x5411, kIn}, 19).sys(NR_ioctl, {1, 0x5411, kIn}, 20).finish();
  g.start(c);
  put_addresses(g);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -25);
  CHECK_EQ(g.x(20), -25);   // the standard output is no socket
  Guest port;
  port.sys(kSocket, {kInet, kDatagram, 0}).sys(kSetsockopt, {3, 1, 15, kBuf, 4}, 19).finish();
  CHECK_EQ(socket_answer(port), 0);
}

TEST_CASE("the_destination_of_an_ipv4_connect_is_the_mapped_address_and_the_port") {
  Net g;
  Guest c;
  c.sys(kSocket, {kInet, kStream, 0}).sys(kConnect, {3, kOutside, 16}, 19).finish();
  g.go(c);
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  const uint8_t four[18] = {0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 192, 0, 2, 1, 0, 80};
  CHECK_EQ(g.w.name.size(), 18);
  CHECK_EQ(memcmp(g.w.name.data(), four, 18), 0);
}

// What a host without a network answers is what a kernel without a route answers, to a socket that waits and to one that does not.
TEST_CASE("a_host_without_a_network_fails_the_connect_as_a_kernel_without_a_route_does") {
  Net g;
  g.w.refuse = ARMU_ERRNO_ENETUNREACH;
  Guest c;
  c.sys(kSocket, {kInet, kStream, 0}).sys(kConnect, {3, kOutside, 16}, 19).sys(kSocket, {kInet, kStream | kNonblock, 0}).sys(kConnect, {4, kOutside, 16}, 20)
      .sys(kConnect, {3, kOutside, 16}, 21).finish();
  g.go(c);
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEnetunreach);
  CHECK_EQ(g.x(20), -kEnetunreach);
  CHECK_EQ(g.x(21), -kEnetunreach);   // the socket is as it was, and may try again
  CHECK_EQ(g.w.streams.size(), 0);
}

// A table that has the entry and no streams (the WebAssembly module always has the entry) stops as a table without it.
TEST_CASE("a_host_that_answers_ENOSYS_to_connect_stops_the_run_by_name") {
  Net g;
  g.w.refuse = ARMU_ERRNO_ENOSYS;
  Guest c;
  c.sys(kSocket, {kInet, kStream, 0}).sys(kConnect, {3, kOutside, 16}).finish();
  g.go(c);
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented connect to an address outside the run");
}

TEST_CASE("a_connect_the_host_has_not_made_yet_waits_while_another_thread_runs") {
  Net g;
  g.w.first_state = -ARMU_ERRNO_EAGAIN;
  Guest c;
  thread(c, 0, kStacks);
  c.sys(NR_write, {1, kPath, 1}).sys(NR_exit, {0});
  c.parent();
  c.sys(kSocket, {kInet, kStream, 0}).sys(kConnect, {3, kOutside, 16}, 19).finish();
  g.go(c);
  CHECK_EQ(g.result, ARMU_LINUX_WAIT);
  CHECK_EQ(g.out.timeout_ns, -1);   // only the host can end the wait
  CHECK_EQ(std::string(g.host.out.c_str()), "p");
  CHECK_EQ(g.step(100000), ARMU_LINUX_WAIT);   // nothing new: the same answer, within the budget
  g.w.only().state = 0;
  g.again();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
}

// The layer negates the errno of a host, so a host that answers INT32_MIN or a value no errno has must not abort the module or reach the guest.
TEST_CASE("an_errno_the_host_makes_up_is_an_EIO_and_aborts_nothing") {
  for (const int32_t bad : {INT32_MIN, -5000, -0x7fffffff}) {
    Net g;
    g.w.first_state = bad;
    Guest c;
    c.sys(kSocket, {kInet, kStream, 0}).sys(kConnect, {3, kOutside, 16}, 19).finish();
    g.go(c);
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(19), -5);
  }
}

// connect, status and shutdown come together (host.h): a table that lacks one stops the run by name at the connect, not later in a call that
// quietly does nothing.
TEST_CASE("a_host_with_connect_and_without_shutdown_or_status_stops_the_connect_by_name") {
  for (int missing = 0; missing < 2; missing++) {
    Net g;
    if (missing == 0) g.table.shutdown = nullptr;
    else g.table.connect_status = nullptr;
    Guest c;
    c.sys(kSocket, {kInet, kStream, 0}).sys(kConnect, {3, kOutside, 16}).finish();
    g.go(c);
    CHECK_EQ(g.result, ARMU_LINUX_STOP);
    CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented connect to an address outside the run");
    CHECK_EQ(g.w.streams.size(), 0);
  }
}

// The WebAssembly module always has the three entries, and its host may answer ENOSYS to one of them.
TEST_CASE("a_host_that_answers_ENOSYS_to_shutdown_or_status_stops_the_run_by_name") {
  {
    Net g;
    g.w.shutdown_answer = -ARMU_ERRNO_ENOSYS;
    Guest c;
    c.sys(kSocket, {kInet, kStream, 0}).sys(kConnect, {3, kOutside, 16}).sys(kShutdown, {3, 1}, 19).finish();
    g.go(c);
    CHECK_EQ(g.result, ARMU_LINUX_STOP);
    CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented shutdown of a connection outside the run on a host without shutdown");
  }
  {
    Net g;
    g.w.first_state = -ARMU_ERRNO_ENOSYS;
    Guest c;
    c.sys(kSocket, {kInet, kStream, 0}).sys(kConnect, {3, kOutside, 16}).finish();
    g.go(c);
    CHECK_EQ(g.result, ARMU_LINUX_STOP);
    CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented connect to an address outside the run");
  }
}

TEST_CASE("a_connect_that_waits_fails_with_what_the_host_found") {
  Net g;
  g.w.first_state = -ARMU_ERRNO_EAGAIN;
  Guest c;
  c.sys(kSocket, {kInet, kStream, 0}).sys(kConnect, {3, kOutside, 16}, 19).sys(kGetsockopt, {3, 1, 4, kIn, kLength}, 20).sys(kConnect, {3, kOutside, 16}, 21).finish();
  g.start(c);
  put_addresses(g);
  const uint32_t length = 4;
  g.put(kLength, &length, 4);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_WAIT);
  g.w.only().state = -ARMU_ERRNO_ECONNREFUSED;
  g.w.first_state = 0;
  g.again();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEconnrefused);
  CHECK_EQ(g.get32(kIn), 0);              // the call told the error: SO_ERROR has none left
  CHECK_EQ(g.w.only().closed, true);      // the layer closed the stream that failed
  CHECK_EQ(g.x(21), 0);                   // and the socket connects again, on a stream of its own
  CHECK_EQ(g.w.streams.size(), 2);
}

// EINPROGRESS, then the events and SO_ERROR tell how it ended, as for a connection of the run (tests/e2e/linux/stream.c has the kernel's answers).
TEST_CASE("a_connect_that_does_not_wait_answers_EINPROGRESS_and_the_events_and_SO_ERROR_tell_the_end") {
  for (const int32_t end : {0, -ARMU_ERRNO_ECONNREFUSED}) {
    Net g;
    g.w.first_state = -ARMU_ERRNO_EAGAIN;
    Guest c;
    c.sys(kSocket, {kInet, kStream | kNonblock, 0}).sys(kConnect, {3, kOutside, 16}, 19).sys(kConnect, {3, kOutside, 16}, 20)
        .sys(NR_ppoll, {kPollfd, 1, 0, 0, 8}, 21).sys(kGetsockopt, {3, 1, 4, kIn, kLength}, 22).sys(kConnect, {3, kOutside, 16}, 23).sys(kConnect, {3, kOutside, 16}, 24).finish();
    g.start(c);
    put_addresses(g);
    const int32_t pollfd[2] = {3, 1 | 4};
    const uint32_t length = 4;
    g.put(kPollfd, pollfd, sizeof pollfd);
    g.put(kLength, &length, 4);
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_WAIT);   // in ppoll: a socket that is connecting is ready for nothing
    CHECK_EQ(g.x(19), -kEinprogress);
    CHECK_EQ(g.x(20), -114);              // EALREADY
    g.w.only().state = end;
    g.again();
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(21), 1);
    if (end == 0) {
      CHECK_EQ(g.revents(), 4);           // POLLOUT
      CHECK_EQ(g.get32(kIn), 0);
      CHECK_EQ(g.x(23), 0);               // the next connect says that it is made
      CHECK_EQ(g.x(24), -106);            // EISCONN
    } else {
      CHECK_EQ(g.revents(), 1 | 4 | 8 | 16);   // POLLIN, POLLOUT, POLLERR, POLLHUP
      CHECK_EQ(g.get32(kIn), (uint32_t) kEconnrefused);
      CHECK_EQ(g.w.only().closed, true);
      CHECK_EQ(g.x(23), -103);            // ECONNABORTED: SO_ERROR took the error
      CHECK_EQ(g.x(24), -kEinprogress);   // and the connect after it starts again
    }
  }
}

TEST_CASE("a_read_waits_for_the_host_or_says_EAGAIN_and_sees_the_end") {
  Net g;
  Guest c;
  c.sys(kSocket, {kInet, kStream, 0}).sys(kConnect, {3, kOutside, 16})
      .sys(kRecvfrom, {3, kIn, 16, 0x40, 0, 0}, 19)       // MSG_DONTWAIT
      .sys(NR_read, {3, kIn, 2}, 20).sys(NR_read, {3, kIn + 2, 16}, 21).sys(NR_read, {3, kIn, 16}, 22).sys(NR_read, {3, kIn, 16}, 23)
      .sys(NR_ppoll, {kPollfd, 1, 0, 0, 8}, 24).finish();
  g.go(c);
  CHECK_EQ(g.result, ARMU_LINUX_WAIT);
  CHECK_EQ(g.x(19), -11);
  g.w.only().in = "pong";
  g.w.only().in_end = true;
  g.again();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), 2);
  CHECK_EQ(g.x(21), 2);
  CHECK_EQ(memcmp(g.get(kIn, 4).data(), "pong", 4), 0);
  CHECK_EQ(g.x(22), 0);
  CHECK_EQ(g.x(23), 0);
  CHECK_EQ(g.revents(), 1 | 4);           // readable for the end, writable still
}

// Bytes the guest cannot take stay with the host.
TEST_CASE("a_read_of_an_outside_connection_stops_at_a_page_that_may_only_be_read") {
  Net g;
  Guest c;
  const uint64_t edge = kBuf + 0x1000;
  c.sys(kSocket, {kInet, kStream, 0}).sys(kConnect, {3, kOutside, 16}).sys(NR_mprotect, {edge, 0x1000, 1}, 19)
      .sys(NR_read, {3, edge - 2, 4}, 20).sys(NR_read, {3, edge, 4}, 21).sys(NR_read, {3, kIn, 4}, 22).finish();
  g.start(c);
  put_addresses(g);
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  g.w.only().in = "pong";
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), 2);
  CHECK_EQ(g.x(21), -ARMU_ERRNO_EFAULT);
  CHECK_EQ(g.x(22), 2);
  CHECK_EQ(memcmp(g.get(kIn, 2).data(), "ng", 2), 0);
}

TEST_CASE("a_stream_send_resumes_after_a_partial_host_write") {
  const uint64_t calls[] = {NR_write, NR_writev, kSendto, kSendmsg, NR_sendmmsg};
  for (auto nr : calls) {
    CAPTURE(nr);
    Net g;
    g.table.write = [](void *u, int32_t fd, const void *buf, size_t n) -> int32_t {
      Stream *s = stream_of(u, fd);
      if (!s) return kTable.write(u, fd, buf, n);
      if (s->full) return -ARMU_ERRNO_EAGAIN;
      if (s->out.empty()) {
        n = n > 2 ? 2 : n;
        s->full = true;
      }
      s->out.append((const char *) buf, n);
      return (int32_t) n;
    };
    Guest c;
    c.sys(kSocket, {kInet, kStream, 0}).sys(kConnect, {3, kOutside, 16});
    if (nr == NR_writev) c.sys(nr, {3, kIov, 2}, 19);
    else if (nr == kSendmsg || nr == NR_sendmmsg) c.sys(nr, {3, kMessage, nr == NR_sendmmsg ? 1ull : 0ull, 0}, 19);
    else c.sys(nr, {3, kPath, 4, 0, 0, 0}, 19);
    c.sys(NR_write, {1, kPath, 4}, 20).finish();
    g.start(c);
    put_addresses(g);
    g.put_str(kPath, "ping");
    const uint64_t parts[] = {kPath, 3, kPath + 3, 1}, msg[] = {0, 0, kIov, 2, 0, 0, 0, 0};
    g.put(kIov, parts, sizeof(parts));
    g.put(kMessage, msg, sizeof(msg));
    REQUIRE_EQ(g.step(), ARMU_LINUX_WAIT);
    CHECK_EQ(g.w.only().out, "pi");
    g.w.only().full = false;
    REQUIRE_EQ(g.step(), ARMU_LINUX_EXIT);
    CHECK_EQ(g.w.only().out, "ping");
    CHECK_EQ(g.x(19), nr == NR_sendmmsg ? 1 : 4);
    if (nr == NR_sendmmsg) CHECK_EQ(g.get32(kMessage + 56), 4u);
    CHECK_EQ(g.x(20), 4);
    CHECK_EQ(g.host.out, "ping");
  }
}

TEST_CASE("a_write_waits_for_room_of_the_host_or_says_EAGAIN") {
  Net g;
  g.w.first_full = true;
  Guest c;
  c.sys(kSocket, {kInet, kStream, 0}).sys(kConnect, {3, kOutside, 16}).sys(kSendto, {3, kPath, 4, 0x40, 0, 0}, 19).sys(NR_ppoll, {kPollfd, 1, 0, 0, 8}, 20)
      .sys(NR_write, {3, kPath, 4}, 21).finish();
  g.start(c);
  put_addresses(g);
  g.put_str(kPath, "ping");
  const int32_t pollfd[2] = {3, 4};
  g.put(kPollfd, pollfd, sizeof pollfd);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_WAIT);     // in ppoll for room
  CHECK_EQ(g.x(19), -11);
  g.w.only().full = false;
  g.again();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), 1);
  CHECK_EQ(g.x(21), 4);
  CHECK_EQ(std::string(g.w.only().out.c_str()), "ping");
}

TEST_CASE("read_shutdown_preserves_unread_bytes_on_an_outside_stream") {
  for (unsigned how : {0u, 2u}) {
    Net g;
    g.w.first_state = -ARMU_ERRNO_EAGAIN;
    Guest c;
    c.sys(kSocket, {kInet, kStream, 0}).sys(kConnect, {3, kOutside, 16})
        .sys(kShutdown, {3, how}, 19)
        .sys(kRecvfrom, {3, kIn, 2, 2, 0, 0}, 20)
        .sys(NR_read, {3, kIn + 8, 8}, 21).sys(NR_read, {3, kIn + 16, 8}, 22).finish();
    g.start(c);
    put_addresses(g);
    REQUIRE_EQ(g.step(), ARMU_LINUX_WAIT);
    g.w.only().in = "abc";
    g.w.only().state = 0;
    REQUIRE_EQ(g.step(), ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(19), 0);
    CHECK_EQ(g.x(20), 2);
    CHECK_EQ(text(g, kIn, 2), "ab");
    CHECK_EQ(g.x(21), 3);
    CHECK_EQ(text(g, kIn + 8, 3), "abc");
    CHECK_EQ(g.x(22), 0);
  }
}

TEST_CASE("a_shutdown_of_the_writing_is_the_half_close_of_the_host_and_reads_go_on") {
  Net g;
  Guest c;
  c.sys(kSocket, {kInet, kStream, 0}).sys(kConnect, {3, kOutside, 16}).sys(NR_write, {3, kPath, 4}).sys(kShutdown, {3, 1}, 19)
      .sys(kSendto, {3, kPath, 4, 0x4000, 0, 0}, 20)      // MSG_NOSIGNAL
      .sys(NR_read, {3, kIn, 16}, 21).sys(NR_read, {3, kIn, 16}, 22).sys(NR_ppoll, {kPollfd, 1, 0, 0, 8}, 23).finish();
  g.w.first_state = 0;
  g.start(c);
  put_addresses(g);
  g.put_str(kPath, "ping");
  const int32_t pollfd[2] = {3, 1 | 4 | 0x2000};
  g.put(kPollfd, pollfd, sizeof pollfd);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_WAIT);     // the read waits for the peer's answer to the end
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.w.only().shut, ARMU_HOST_SHUT_WR);
  CHECK_EQ(g.x(20), -kEpipe);
  CHECK_EQ(std::string(g.w.only().out.c_str()), "ping");
  g.w.only().in = "bye";
  g.w.only().in_end = true;
  g.again();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(21), 3);
  CHECK_EQ(g.x(22), 0);
  CHECK_EQ(g.revents(), 1 | 4 | 16 | 0x2000);   // both directions are over: POLLHUP with POLLIN, POLLOUT and POLLRDHUP
}

// A stream the host reports as failed is told as a connection of the run tells a reset: the errno once, then the end, and EPIPE for a write.
TEST_CASE("a_reset_is_told_once_to_a_read_and_then_the_connection_is_over") {
  Net g;
  Guest c;
  c.sys(kSocket, {kInet, kStream, 0}).sys(kConnect, {3, kOutside, 16}).sys(NR_read, {3, kIn, 16}, 19).sys(NR_read, {3, kIn, 16}, 20)
      .sys(kSendto, {3, kPath, 4, 0x4000, 0, 0}, 21).sys(NR_ppoll, {kPollfd, 1, 0, 0, 8}, 22).finish();
  g.go(c);
  CHECK_EQ(g.result, ARMU_LINUX_WAIT);
  g.w.only().state = -ARMU_ERRNO_ECONNRESET;
  g.again();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEconnreset);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), -kEpipe);
  CHECK_EQ(g.revents(), 1 | 4 | 16);      // what a connection of the run shows after its reset was told
  CHECK_EQ(g.w.only().closed, true);
}

TEST_CASE("a_reset_after_a_partial_waitall_is_told_on_the_next_read") {
  Net g;
  Guest c;
  c.sys(kSocket, {kInet, kStream, 0}).sys(kConnect, {3, kOutside, 16}).sys(kRecvfrom, {3, kIn, 4, 0x100}, 19)
      .sys(NR_read, {3, kIn, 4}, 20).sys(NR_read, {3, kIn, 4}, 21).finish();
  g.go(c);
  REQUIRE_EQ(g.result, ARMU_LINUX_WAIT);
  g.w.only().in = "ab";
  g.again();
  REQUIRE_EQ(g.result, ARMU_LINUX_WAIT);
  g.w.only().state = -ARMU_ERRNO_ECONNRESET;
  g.again();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 2);
  CHECK_EQ(g.x(20), -kEconnreset);
  CHECK_EQ(g.x(21), 0);
}

TEST_CASE("a_reset_is_told_once_to_a_write_that_waited_for_room") {
  Net g;
  g.w.first_full = true;
  Guest c;
  c.sys(kSocket, {kInet, kStream, 0}).sys(kConnect, {3, kOutside, 16}).sys(kSendto, {3, kPath, 4, 0x4000, 0, 0}, 19).sys(kSendto, {3, kPath, 4, 0x4000, 0, 0}, 20)
      .sys(NR_read, {3, kIn, 16}, 21).finish();
  g.go(c);
  CHECK_EQ(g.result, ARMU_LINUX_WAIT);
  g.w.only().state = -ARMU_ERRNO_ECONNRESET;
  g.again();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEconnreset);
  CHECK_EQ(g.x(20), -kEpipe);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.w.only().closed, true);
}

// A write to a stream the host failed with an errno other than a reset is told that errno once, and no SIGPIPE comes with it.
TEST_CASE("a_write_to_a_stream_the_host_failed_with_a_timeout_is_told_the_errno_once_without_a_signal") {
  Net g;
  g.w.first_full = true;
  Guest c;
  c.sys(kSocket, {kInet, kStream, 0}).sys(kConnect, {3, kOutside, 16}).sys(kSendto, {3, kPath, 4, 0, 0, 0}, 19)
      .sys(kSendto, {3, kPath, 4, 0x4000, 0, 0}, 20).finish();
  g.go(c);
  CHECK_EQ(g.result, ARMU_LINUX_WAIT);
  g.w.only().state = -110;   // ETIMEDOUT
  g.again();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -110);
  CHECK_EQ(g.x(20), -kEpipe);
}

TEST_CASE("a_close_that_lingers_for_no_time_asks_the_host_for_a_reset") {
  Net g;
  Guest c;
  c.sys(kSocket, {kInet, kStream, 0}).sys(kConnect, {3, kOutside, 16}).sys(kSetsockopt, {3, 1, 13, kLinger, 8}, 19).sys(NR_close, {3}, 20).finish();
  g.go(c);
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.w.only().shut, ARMU_HOST_SHUT_RESET);
  CHECK_EQ(g.w.only().closed, true);
}

// host.h: the layer accepts TCP_NODELAY and SO_KEEPALIVE and keeps them; the table has no function that would pass them.
TEST_CASE("the_options_of_a_connection_outside_are_taken_and_read_back") {
  Net g;
  Guest c;
  c.sys(kSocket, {kInet, kStream, 0}).sys(kConnect, {3, kOutside, 16}).sys(kSetsockopt, {3, 6, 1, kOne, 4}, 19).sys(kSetsockopt, {3, 1, 9, kOne, 4}, 20)
      .sys(kGetsockopt, {3, 6, 1, kIn, kLength}, 21).sys(kGetsockopt, {3, 1, 9, kIn + 4, kLength}, 22).finish();
  g.start(c);
  put_addresses(g);
  const uint32_t length = 4, one = 1;
  g.put(kLength, &length, 4);
  g.put(kOne, &one, 4);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.get32(kIn), 1);
  CHECK_EQ(g.get32(kIn + 4), 1);
}

// host.h: a stream does not survive a snapshot. After a restore the descriptor is a connection the peer reset, the host is asked nothing for the
// stream it no longer has, and a connection of the run is as it was.
TEST_CASE("after_a_restore_an_outside_connection_is_reset_and_a_connection_of_the_run_goes_on") {
  Net g;
  Guest c;
  c.sys(kSocket, {kInet, kStream, 0}).sys(kBind, {3, kLoopback, 16}).sys(kListen, {3, 1})
      .sys(kSocket, {kInet, kStream, 0}).sys(kConnect, {4, kLoopback, 16}, 19).sys(kAccept, {3, 0, 0}, 20).sys(NR_write, {4, kPath, 4})
      .sys(kSocket, {kInet, kStream, 0}).sys(kConnect, {6, kOutside, 16}, 21)
      .sys(kSocket, {kInet, kStream | kNonblock, 0}).sys(kConnect, {7, kOutside, 16}, 22)
      .sys(NR_read, {6, kIn, 16}, 23)                     // waits for the host: the snapshot is taken here
      .sys(NR_read, {6, kIn, 16}, 24).sys(kSendto, {6, kPath, 4, 0x4000, 0, 0}, 25)
      .sys(kGetsockopt, {7, 1, 4, kIn + 32, kLength}, 26)
      .sys(NR_ioctl, {6, 0x541b, kIn + 48}, 29)           // FIONREAD of a stream that the restore ended: a reset connection has no bytes
      .sys(kGetpeername, {6, kName, kLength}, 30)         // and no peer: TCP_CLOSE
      .sys(NR_read, {5, kIn + 16, 16}, 27)
      .sys(kSocket, {kInet, kStream, 0}).sys(kConnect, {8, kLoopback, 16}, 28).finish();
  g.start(c);
  put_addresses(g);
  g.put_str(kPath, "ping");
  const uint32_t length = 4;
  g.put(kLength, &length, 4);
  g.w.first_state = 0;
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_WAIT);
  CHECK_EQ(g.x(21), 0);
  g.w.streams.at(101).state = -ARMU_ERRNO_EAGAIN;   // the second one was still connecting
  const int calls = g.w.calls;
  CHECK_EQ(armu_linux_after_restore(g.p), ARMU_OK);
  g.again();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(23), -kEconnreset);
  CHECK_EQ(g.x(24), 0);
  CHECK_EQ(g.x(25), -kEpipe);
  CHECK_EQ(g.get32(kIn + 32), (uint32_t) kEconnreset);   // the connect in progress failed the same way
  CHECK_EQ(g.x(27), 4);                                   // the bytes of the connection of the run were in the snapshot
  CHECK_EQ(memcmp(g.get(kIn + 16, 4).data(), "ping", 4), 0);
  CHECK_EQ(g.x(28), 0);                                   // and its listener still listens
  CHECK_EQ(g.x(29), 0);
  CHECK_EQ(g.x(30), -107);                                // ENOTCONN
  armu_linux_free(g.p);
  g.p = nullptr;
  CHECK_EQ(g.w.calls, calls);                             // no call for a stream of the host that is gone, not even close
  CHECK_EQ(g.w.streams.at(100).closed, false);
}

// ---- Local streams the host serves (host.h, ARMU_HOST_STREAM_UNIX): a connect of an AF_UNIX socket to a path that no file of the guest's file system
// answers for. The table of these tests answers every path with a stream unless w.refuse says what it does not serve.
constexpr uint64_t kSun = kBuf + 0x800, kSunHost = kBuf + 0x880, kSunFile = kBuf + 0x900, kSunAbstract = kBuf + 0x980, kCred = kBuf + 0xa00;
void put_sun(Proc &g, uint64_t at, const char *path, size_t n) {
  uint8_t sun[110] = {1, 0};
  memcpy(sun + 2, path, n);
  g.put(at, sun, sizeof sun);
}
void put_suns(Net &g) {
  put_sun(g, kSun, "/run/kv\0", 8);
  put_sun(g, kSunHost, "/run/host.sock\0", 15);
  put_sun(g, kSunFile, "/run/file\0", 10);
  put_sun(g, kSunAbstract, "\0kv", 3);
  g.host.add("/run", true);
  g.host.add("/run/host.sock", false);
  g.host.files["/run/host.sock"].socket = true;
  g.host.add("/run/file", false);
  const uint32_t length[3] = {16, 12, 16};   // the room for a peer name, for the credentials, and for the own name
  g.put(kLength, length, sizeof length);
}
struct Unix : Net {
  void go(Guest &c) {
    start(c);
    put_addresses(*this);
    put_suns(*this);
    put_str(kPath, "ping");
    run();
  }
};

TEST_CASE("a_host_unix_stream_reports_a_timeout_once_after_the_waitall_prefix") {
  Unix g;
  Guest c;
  c.sys(kSocket, {kUnix, kStream, 0}).sys(kConnect, {3, kSun, 10}).sys(kRecvfrom, {3, kIn, 4, 0x100}, 19)
      .sys(NR_read, {3, kIn + 4, 4}, 20).sys(NR_read, {3, kIn + 4, 4}, 21).finish();
  g.go(c);
  REQUIRE_EQ(g.result, ARMU_LINUX_WAIT);
  g.w.only().in = "ab";
  g.again();
  REQUIRE_EQ(g.result, ARMU_LINUX_WAIT);
  g.w.only().state = -110;   // ETIMEDOUT
  g.again();
  REQUIRE_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 2);
  CHECK_EQ(g.get32(kIn) & 0xffff, 0x6261u);
  CHECK_EQ(g.x(20), -110);
  CHECK_EQ(g.x(21), 0);
}

TEST_CASE("a_connect_to_a_path_no_file_answers_for_goes_to_the_host_as_a_local_stream_named_by_the_path") {
  Unix g;
  Guest c;
  // The write, the half-close, the read to the end, and what the socket shows of itself and of the other side.
  c.sys(kSocket, {kUnix, kStream, 0}).sys(kConnect, {3, kSun, 10}, 19).sys(NR_write, {3, kPath, 4}, 20).sys(kShutdown, {3, 1}, 21).sys(NR_read, {3, kIn, 16}, 22)
      .sys(NR_read, {3, kIn, 16}, 23).sys(kGetpeername, {3, kName, kLength}, 24).sys(kGetsockname, {3, kName + 16, kLength + 8}, 25)
      .sys(kGetsockopt, {3, 1, 17, kCred, kLength + 4}, 26).sys(kConnect, {3, kSun, 10}, 27).finish();
  g.start(c);
  put_addresses(g);
  put_suns(g);
  g.put_str(kPath, "ping");
  CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
  CHECK_EQ(g.w.kind, ARMU_HOST_STREAM_UNIX);
  CHECK_EQ(std::string(g.w.name.c_str()), "/run/kv");
  CHECK_EQ(g.w.name.size(), 7);   // the path without its NUL
  CHECK_EQ(std::string(g.w.only().out.c_str()), "ping");
  CHECK_EQ(g.w.only().shut, ARMU_HOST_SHUT_WR);
  g.w.only().in = "pong";
  g.w.only().in_end = true;
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(22), 4);
  CHECK_EQ(g.x(23), 0);
  CHECK_EQ(g.x(24), 0);
  CHECK_EQ(g.get32(kLength), 10u);   // the peer: AF_UNIX and the path as the guest gave it, with its NUL
  CHECK_EQ(memcmp(g.get(kName, 10).data(), g.get(kSun, 10).data(), 10), 0);
  CHECK_EQ(g.x(25), 0);
  CHECK_EQ(g.get32(kLength + 8), 2u);
  const uint8_t unnamed[2] = {1, 0};   // an unnamed socket of the guest
  CHECK_EQ(memcmp(g.get(kName + 16, 2).data(), unnamed, 2), 0);
  CHECK_EQ(g.x(26), 0);
  CHECK_EQ(g.get32(kCred), 0u);           // SO_PEERCRED: no process of the run, and the overflow user and group
  CHECK_EQ(g.get32(kCred + 4), 65534u);
  CHECK_EQ(g.get32(kCred + 8), 65534u);
  CHECK_EQ(g.x(27), -106);                // connected already
  armu_linux_free(g.p);
  g.p = nullptr;
  CHECK_EQ(g.w.only().closed, true);
}

TEST_CASE("a_path_the_host_does_not_serve_is_what_a_kernel_says_of_a_missing_file_or_of_a_socket_nobody_listens_at") {
  for (const int32_t answer : {ARMU_ERRNO_ENOENT, ARMU_ERRNO_ENETUNREACH}) {
    Unix g;
    g.w.refuse = answer;
    Guest c;
    c.sys(kSocket, {kUnix, kStream, 0}).sys(kConnect, {3, kSun, 10}, 19).sys(kConnect, {3, kSunHost, 17}, 20).finish();
    g.go(c);
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(19), -ARMU_ERRNO_ENOENT);       // no file at the path
    CHECK_EQ(g.x(20), -kEconnrefused);           // a socket file of the host with no listener
    CHECK_EQ(g.w.connects, 2);
    CHECK_EQ(g.w.streams.size(), 0);
  }
  // What the host says of a path it knows is the guest's answer, bounded as every errno of the host.
  Unix g;
  g.w.refuse = ARMU_ERRNO_EACCES;
  Guest c;
  c.sys(kSocket, {kUnix, kStream, 0}).sys(kConnect, {3, kSun, 10}, 19).finish();
  g.go(c);
  CHECK_EQ(g.x(19), -ARMU_ERRNO_EACCES);
}

// A file of the guest's file system that is no socket, an abstract name and a path of the run are never the host's to answer: the host is not asked,
// so a guest that probes the paths of the machine (/var/run/docker.sock, /dev/log) reaches nothing of the host that was not served.
TEST_CASE("only_a_missing_path_or_a_socket_file_of_the_host_is_asked_of_the_host") {
  Unix g;
  Guest c;
  c.sys(kSocket, {kUnix, kStream, 0}).sys(kConnect, {3, kSunFile, 12}, 19).sys(kConnect, {3, kSunAbstract, 5}, 20).finish();
  g.go(c);
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEconnrefused);   // a regular file
  CHECK_EQ(g.x(20), -kEconnrefused);   // an abstract name nobody listens at
  CHECK_EQ(g.w.connects, 0);
}

TEST_CASE("a_table_without_streams_answers_a_missing_path_and_stops_at_a_socket_file_of_the_host") {
  Proc g;
  g.host.add("/run", true);
  g.host.add("/run/host.sock", false);
  g.host.files["/run/host.sock"].socket = true;
  Guest c;
  c.sys(kSocket, {kUnix, kStream, 0}).sys(kConnect, {3, kBuf + 0x800, 10}, 19).sys(kConnect, {3, kBuf + 0x880, 17}, 20).finish();
  g.start(c);
  uint8_t a[110] = {1, 0}, b[110] = {1, 0};
  memcpy(a + 2, "/run/kv\0", 8);
  memcpy(b + 2, "/run/host.sock\0", 15);
  g.put(kBuf + 0x800, a, sizeof a);
  g.put(kBuf + 0x880, b, sizeof b);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(g.x(19), -ARMU_ERRNO_ENOENT);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented connect to a socket of the host");
}

TEST_CASE("a_local_stream_that_the_host_resets_or_refuses_tells_the_guest_as_a_stream_of_the_run_does") {
  {
    Unix g;
    g.w.first_state = -ARMU_ERRNO_ECONNREFUSED;   // the host learns that nobody listens
    Guest c;
    c.sys(kSocket, {kUnix, kStream, 0}).sys(kConnect, {3, kSun, 10}, 19).sys(kConnect, {3, kSun, 10}, 20).finish();
    g.go(c);
    CHECK_EQ(g.x(19), -kEconnrefused);
    CHECK_EQ(g.x(20), -kEconnrefused);   // a socket whose connect was refused tries again, on a stream of its own
    CHECK_EQ(g.w.streams.size(), 2);
    CHECK_EQ(g.w.streams.at(100).closed, true);
  }
  {
    Unix g;
    Guest c;
    c.sys(kSocket, {kUnix, kStream, 0}).sys(kConnect, {3, kSun, 10}, 19).sys(NR_read, {3, kIn, 16}, 20).sys(NR_read, {3, kIn, 16}, 21).sys(kSendto, {3, kPath, 4, 0x4000, 0, 0}, 22).finish();
    g.start(c);
    put_addresses(g);
    put_suns(g);
    g.put_str(kPath, "ping");
    CHECK_EQ(g.step(0), ARMU_LINUX_WAIT);
    g.w.only().state = -ARMU_ERRNO_ECONNRESET;
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(19), 0);
    CHECK_EQ(g.x(20), -kEconnreset);
    CHECK_EQ(g.x(21), 0);
    CHECK_EQ(g.x(22), -kEpipe);
  }
}

TEST_CASE("a_local_stream_the_host_is_still_making_waits_or_is_in_progress_by_the_mode_of_the_socket") {
  Unix g;
  g.w.first_state = -ARMU_ERRNO_EAGAIN;
  Guest c;
  c.sys(kSocket, {kUnix, kStream | kNonblock, 0}).sys(kConnect, {3, kSun, 10}, 19).sys(kConnect, {3, kSun, 10}, 20)
      .sys(kSocket, {kUnix, kStream, 0}).sys(kConnect, {4, kSun, 10}, 21).finish();
  g.go(c);
  CHECK_EQ(g.result, ARMU_LINUX_WAIT);
  CHECK_EQ(g.x(19), -kEinprogress);
  CHECK_EQ(g.x(20), -114);              // EALREADY
  g.w.streams.at(100).state = 0;
  g.w.streams.at(101).state = 0;
  g.again();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(21), 0);
}

TEST_CASE("a_descriptor_in_flight_is_part_of_a_snapshot") {
  Proc g;
  g.host.in_open = true;
  Guest c;
  c.sys(kSocketpair, {kUnix, kStream, 0, kBuf + 0x300}).sys(NR_pipe2, {kBuf + 0x310, 0}).sys(kSendmsg, {3, kMessage, 0}, 19)
      .sys(NR_close, {6})
      .sys(NR_read, {0, kBuf + 0x320, 1}, 20)   // waits for the host: the snapshot is taken here
      .sys(kRecvmsg, {4, kMessage, 0}, 21).sys(NR_write, {6, kPath, 4}, 22).sys(NR_read, {5, kBuf + 0x330, 8}, 23).finish();
  g.start(c);
  put_addresses(g);
  put_control(g, 20, 1, 1, 6);   // the write end of the pipe
  // One byte, without which a stream sends nothing.
  const uint64_t iov[2] = {kPath, 1}, vector[2] = {kIov, 1};
  g.put(kIov, iov, sizeof iov);
  g.put(kMessage + 16, vector, sizeof vector);
  g.put_str(kPath, "ping");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_WAIT);
  CHECK_EQ(armu_linux_after_restore(g.p), ARMU_OK);
  g.host.in = "x";
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(22), 4);
  CHECK_EQ(g.x(23), 4);
}

// A socket that is in flight in its own queue holds that queue: the host file beside it closes when the run finds that nothing can receive them.
TEST_CASE("files_in_a_socket_that_holds_itself_are_closed") {
  for (const bool closes : {true, false}) {
    Proc g;
    g.host.add("/f", false, "x");
    Guest c;
    c.sys(kSocketpair, {kUnix, kStream, 0, kBuf + 0x300}).sys(NR_openat, {kAtFdcwd, kPath, 0}, 19).sys(kSendmsg, {3, kMessage, 0}, 20);
    if (closes) c.sys(NR_close, {3}).sys(NR_close, {4}).sys(NR_close, {5});
    c.finish();
    g.start(c);
    put_addresses(g);
    g.put_str(kPath, "/f");
    // One byte with SCM_RIGHTS of the file and of the socket that receives it.
    const uint64_t iov[2] = {kPath, 1}, vector[2] = {kIov, 1};
    g.put(kIov, iov, sizeof iov);
    g.put(kMessage + 16, vector, sizeof vector);
    put_control(g, 24, 1, 1, 5);
    const uint32_t receiver = 4;
    g.put(kBuf + 0x214, &receiver, sizeof receiver);
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(20), 1);
    const std::vector<int32_t> file = {3};
    if (closes) CHECK_EQ(g.host.closed, file);
    armu_linux_free(g.p);
    g.p = nullptr;
    CHECK_EQ(std::count(g.host.closed.begin(), g.host.closed.end(), 3), 1);
    CHECK_EQ(g.host.opens.size(), 0);
  }
}

TEST_CASE("a_local_stream_of_the_host_carries_no_descriptor_and_does_not_survive_a_snapshot") {
  {
    Unix g;
    Guest c;
    c.sys(kSocket, {kUnix, kStream, 0}).sys(kConnect, {3, kSun, 10}, 19).sys(kSendmsg, {3, kMessage, 0}, 20).finish();
    g.start(c);
    put_addresses(g);
    put_suns(g);
    put_control(g, 20, 1, 1, 0);   // SCM_RIGHTS with standard input
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(20), -109);       // ETOOMANYREFS
  }
  Unix g;
  Guest c;
  c.sys(kSocket, {kUnix, kStream, 0}).sys(kConnect, {3, kSun, 10}, 19).sys(NR_read, {3, kIn, 16}, 20)   // waits for the host: the snapshot is taken here
      .sys(NR_read, {3, kIn, 16}, 21).sys(kSendto, {3, kPath, 4, 0x4000, 0, 0}, 22).finish();
  g.start(c);
  put_addresses(g);
  put_suns(g);
  g.put_str(kPath, "ping");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_WAIT);
  const int calls = g.w.calls;
  CHECK_EQ(armu_linux_after_restore(g.p), ARMU_OK);
  g.again();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), -kEconnreset);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.x(22), -kEpipe);
  armu_linux_free(g.p);
  g.p = nullptr;
  CHECK_EQ(g.w.calls, calls);   // the host is asked nothing for the stream it no longer has, not even close
  CHECK_EQ(g.w.only().closed, false);
}

// linux.h: the address a connection leaves from is the host's, so the socket shows the unspecified address and a port of the layer's choosing.
TEST_CASE("the_own_name_of_an_outside_connection_is_the_unspecified_address_and_a_port_the_layer_chooses") {
  Net g;
  Guest c;
  c.sys(kSocket, {kInet, kStream, 0}).sys(kGetsockname, {3, kName, kLength}, 19).sys(kConnect, {3, kOutside, 16}).sys(kGetsockname, {3, kName + 16, kLength}, 20)
      .sys(kSocket, {kInet6, kStream, 0}).sys(kConnect, {4, kOutside6, 28}).sys(kGetsockname, {4, kName + 32, kLength + 4}, 21)
      .sys(kSocket, {kInet, kStream, 0}).sys(kBind, {5, kAny, 16}, 22).sys(kConnect, {5, kOutside, 16}, 23).sys(kGetsockname, {5, kName + 64, kLength}, 24).finish();
  g.start(c);
  put_addresses(g);
  const uint32_t length[2] = {16, 28};
  g.put(kLength, length, sizeof length);
  const uint8_t any[16] = {2, 0, 0x23, 0x28};   // the wildcard address, port 9000: a socket bound to it keeps the port
  g.put(kAny, any, sizeof any);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(22), 0);
  CHECK_EQ(g.x(23), 0);
  CHECK_EQ(memcmp(g.get(kName + 64, 8).data(), any, 8), 0);
  const uint8_t before[8] = {2, 0, 0, 0, 0, 0, 0, 0}, after[8] = {2, 0, 0x80, 0x00, 0, 0, 0, 0};   // port 0, then 32768: the first the layer chooses
  CHECK_EQ(memcmp(g.get(kName, 8).data(), before, 8), 0);
  CHECK_EQ(memcmp(g.get(kName + 16, 8).data(), after, 8), 0);
  uint8_t six[28] = {10, 0, 0x80, 0x01};   // the next port, and the unspecified address of the family
  CHECK_EQ(memcmp(g.get(kName + 32, 28).data(), six, 28), 0);
}

TEST_CASE("what_an_outside_connection_does_not_have_stops_by_name") {
  const auto stops = [](Guest &c, const char *message) {
    Net g;
    g.go(c);
    CHECK_EQ(g.result, ARMU_LINUX_STOP);
    CHECK_EQ(std::string(armu_linux_message(g.p)), message);
  };
  Guest bound, count, file;
  bound.sys(kSocket, {kInet, kStream, 0}).sys(kBind, {3, kLoopback, 16}).sys(kConnect, {3, kOutside, 16}).finish();
  stops(bound, "unimplemented connect of a socket bound to a loopback address to an address outside the run");
  count.sys(kSocket, {kInet, kStream, 0}).sys(kConnect, {3, kOutside, 16}).sys(NR_ioctl, {3, 0x541b, kIn}, 19).finish();
  {
    Net g;
    g.go(count);
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(19), -25);   // FIONREAD: the host does not say how many bytes wait
  }
  file.sys(kSocket, {kInet, kStream, 0}).sys(kConnect, {3, kOutside, 16}).sys(NR_openat, {kAtFdcwd, kPath2, 0}).sys(NR_sendfile, {3, 4, 0, 4}).finish();
  {
    Net g;
    g.host.add("/f", false, "data");
    g.start(file);
    put_addresses(g);
    g.put_str(kPath2, "/f");
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_STOP);
    CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented sendfile to a connection outside the run");
  }
}

}  // namespace

// TCP_CORK is kept and read back as a flag, and a listener hands it to the sockets it accepts, as TCP_NODELAY goes; the layer and its hosts never hold bytes
// back, so nothing else follows from it. TCP_INFO is for reading only.
TEST_CASE("tcp_cork_is_kept_and_read_back_and_tcp_info_cannot_be_set") {
  Proc g;
  Guest c;
  c.sys(kSocket, {kInet, kStream, 0})
      .sys(kGetsockopt, {3, 6, 3, kIn, kLength}, 19)
      .sys(kSetsockopt, {3, 6, 3, kOne, 4}, 20)                   // 1
      .sys(kGetsockopt, {3, 6, 3, kIn + 4, kLength}, 21)
      .sys(kSetsockopt, {3, 6, 3, kOne + 4, 4}, 22)               // 5: any value that is not 0 is on
      .sys(kGetsockopt, {3, 6, 3, kIn + 8, kLength}, 23)
      .sys(kSetsockopt, {3, 6, 3, kOne, 2}, 24)                   // too short
      .sys(kSetsockopt, {3, 6, 3, kOne + 8, 4}, 25)               // 0
      .sys(kGetsockopt, {3, 6, 3, kIn + 12, kLength}, 26)
      .sys(kSetsockopt, {3, 6, 11, kOne, 4}, 27)                  // TCP_INFO
      .finish();
  g.start(c);
  const uint32_t length = 4, values[3] = {1, 5, 0};
  g.put(kLength, &length, 4);
  g.put(kOne, values, sizeof values);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.get32(kIn), 0);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.get32(kIn + 4), 1);
  CHECK_EQ(g.get32(kIn + 8), 1);
  CHECK_EQ(g.x(24), -kEinval);
  CHECK_EQ(g.x(25), 0);
  CHECK_EQ(g.get32(kIn + 12), 0);
  CHECK_EQ(g.x(27), -92);   // ENOPROTOOPT
}

// TCP_INFO: the state of the connection as a kernel reports it, and zeros where the layer has nothing to say. The length is the least of the one asked and
// the size of the structure of the pinned kernel (280 bytes), and a negative one is invalid.
TEST_CASE("tcp_info_tells_the_state_of_a_connection_and_takes_the_length_as_a_kernel_does") {
  constexpr uint64_t kInfo = kBuf + 0x900;   // the records of 280 bytes, one after the other
  Proc g;
  g.host.add("/", true);
  Guest c;
  c.sys(kSocket, {kInet, kStream, 0}).sys(kBind, {3, kLoopback, 16}).sys(kGetsockopt, {3, 6, 11, kInfo, kLength}, 12)   // a socket that is not connected: TCP_CLOSE
      .sys(kListen, {3, 1})
      .sys(kSocket, {kInet, kStream, 0}).sys(kConnect, {4, kLoopback, 16}, 13).sys(kAccept, {3, 0, 0}, 14)
      .sys(kGetsockopt, {3, 6, 11, kInfo + 0x120, kLength}, 15)       // the listener
      .sys(kGetsockopt, {4, 6, 11, kInfo + 0x240, kLength}, 16)       // the client
      .sys(kShutdown, {4, 1})
      .sys(kGetsockopt, {4, 6, 11, kInfo + 0x360, kLength}, 17)       // its writing is shut: FIN_WAIT2
      .sys(kGetsockopt, {5, 6, 11, kInfo + 0x480, kLength}, 18)       // the peer was told: CLOSE_WAIT
      .sys(kShutdown, {5, 1})
      .sys(kGetsockopt, {5, 6, 11, kInfo + 0x5a0, kLength}, 19)       // both ends are done: TCP_CLOSE
      .sys(kGetsockopt, {4, 6, 11, kInfo + 0x6c0, kLength + 0x20}, 20)   // 100 bytes
      .sys(kGetsockopt, {4, 6, 11, kInfo + 0x7e0, kLength + 0x30}, 21)   // 3 bytes
      .sys(kGetsockopt, {4, 6, 11, kInfo + 0x7f0, kLength + 0x40}, 22)   // negative
      .finish();
  g.start(c);
  put_addresses(g);
  const uint32_t length = 512, hundred = 100, three = 3, negative = ~0u;
  g.put(kLength, &length, 4);
  g.put(kLength + 0x20, &hundred, 4);
  g.put(kLength + 0x30, &three, 4);
  g.put(kLength + 0x40, &negative, 4);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(12), 0);
  CHECK_EQ(g.get32(kLength), 280);
  const auto state = [&](uint64_t at) { return g.get(at, 1)[0]; };
  CHECK_EQ(state(kInfo), 7);
  CHECK_EQ(state(kInfo + 0x120), 10);
  CHECK_EQ(state(kInfo + 0x240), 1);
  CHECK_EQ(state(kInfo + 0x360), 5);
  CHECK_EQ(state(kInfo + 0x480), 8);
  CHECK_EQ(state(kInfo + 0x5a0), 7);
  CHECK_EQ(g.get32(kInfo + 0x120 + 7 * 4), 1);   // a listener's tcpi_sacked is the backlog it was given
  CHECK_EQ(g.get32(kInfo + 0x240 + 7 * 4), 0);
  CHECK_EQ(g.get32(kLength + 0x20), 100);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.get32(kLength + 0x30), 3);
  CHECK_EQ(g.x(22), -kEinval);
}

// No datagram socket here has a name: each errno is the one tests/e2e/linux/sockets.c records for what the name is.
TEST_CASE("a_datagram_socket_of_the_local_family_finds_no_peer_at_a_name_nothing_holds") {
  Proc g;
  g.host.add("/", true);
  g.host.add("/f", false);
  g.host.add("/d", true);
  constexpr uint64_t kAddress = kBuf + 0x400, kEagain = 11, kEnotconn = 107, kEnoent = 2;
  const auto at = [&](uint64_t where, const char *path) {
    std::vector<uint8_t> a = {1, 0};
    a.insert(a.end(), path, path + strlen(path) + 1);
    g.put(where, a.data(), a.size());
  };
  Guest c;
  c.sys(kSocket, {kUnix, kDatagram, 0}, 12)
      .sys(kConnect, {3, kAddress, 2 + 9}, 13)            // /dev/log
      .sys(kConnect, {3, kAddress + 0x80, 2 + 3}, 14)     // a file
      .sys(kConnect, {3, kAddress + 0x100, 2 + 3}, 15)    // a directory
      .sys(kConnect, {3, kAddress, 2}, 16)                // no name
      .sys(kSendto, {3, kBuf, 1, 0, 0, 0}, 17)            // no peer
      .sys(kSendto, {3, kBuf, 1, 0, kAddress, 2 + 9}, 18)
      .sys(kGetpeername, {3, kName, kLength}, 19)
      .sys(kRecvfrom, {3, kBuf, 1, 0x40, 0, 0}, 20)       // MSG_DONTWAIT
      .sys(kSocket, {kUnix, kDatagram, 2}, 21)            // a protocol that is not the local one
      .sys(kBind, {3, kAddress + 0x80, 2 + 3}, 22)
      .finish();
  g.start(c);
  at(kAddress, "/dev/log");
  at(kAddress + 0x80, "/f");
  at(kAddress + 0x100, "/d");
  const uint32_t length = 128;
  g.put(kLength, &length, 4);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(22), -98);   // EADDRINUSE
  CHECK_EQ(g.x(12), 3);
  CHECK_EQ(g.x(13), -kEnoent);
  CHECK_EQ(g.x(14), -kEconnrefused);
  CHECK_EQ(g.x(15), -kEconnrefused);
  CHECK_EQ(g.x(16), -kEinval);
  CHECK_EQ(g.x(17), -kEnotconn);
  CHECK_EQ(g.x(18), -kEnoent);
  CHECK_EQ(g.x(19), -kEnotconn);
  CHECK_EQ(g.x(20), -kEagain);
  CHECK_EQ(g.x(21), -93);   // EPROTONOSUPPORT
}

// The kernel takes no sockaddr_un longer than 110 bytes, for a datagram socket as for a stream one.
TEST_CASE("a_datagram_socket_of_the_local_family_refuses_an_address_longer_than_110_bytes") {
  Proc g;
  g.host.add("/", true);
  constexpr uint64_t kAddress = kBuf + 0x400;
  std::vector<uint8_t> a(111, 'x');
  a[0] = 1;
  a[1] = 0;
  Guest c;
  c.sys(kSocket, {kUnix, kDatagram, 0}, 12)
      .sys(kConnect, {3, kAddress, 111}, 13)
      .sys(kSendto, {3, kBuf, 1, 0, kAddress, 111}, 14)
      .finish();
  g.start(c);
  g.put(kAddress, a.data(), a.size());
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(13), -kEinval);
  CHECK_EQ(g.x(14), -kEinval);
}

// The routing netlink socket answers the dumps of RTM_GETLINK and RTM_GETADDR with the one interface the guest has, the loopback interface (the kernel's own
// answers, field by field, are in tests/e2e/linux/netlink.c; here are the shape of the exchange and what stops by name).
namespace {

constexpr uint64_t kNetlink = 16, kRaw = 3, kDontwait = 0x40, kAddr = kBuf + 0x400;
constexpr uint64_t kAsk = kBuf + 0x400, kReply = kBuf + 0x1000;   // the requests, and the room for the answers

// A dump request of the given type for the family, with the sequence number seq, as a 20-byte message at addr.
void put_dump(Proc &g, uint64_t addr, uint16_t type, uint8_t family, uint32_t seq, uint16_t flags = 0x301) {
  uint8_t m[20] = {20, 0, 0, 0};
  memcpy(m + 4, &type, 2);
  memcpy(m + 6, &flags, 2);
  memcpy(m + 8, &seq, 4);
  m[16] = family;
  g.put(addr, m, sizeof m);
}

}  // namespace

TEST_CASE("a_netlink_socket_answers_the_dumps_of_links_and_addresses_with_the_loopback_interface") {
  Proc g;
  Guest c;
  c.sys(kSocket, {kNetlink, kRaw, 0}, 12)
      .sys(kSendto, {3, kAsk, 20, 0, 0, 0}, 13)                                   // RTM_GETLINK
      .sys(kRecvfrom, {3, kReply, 2048, kDontwait, 0, 0}, 14)
      .sys(kRecvfrom, {3, kReply + 0x800, 2048, kDontwait, 0, 0}, 15)             // the end of the dump
      .sys(kRecvfrom, {3, kReply + 0x1000, 2048, kDontwait, 0, 0}, 16)            // nothing more
      .sys(kSendto, {3, kAsk + 0x20, 20, 0, 0, 0}, 17)                            // RTM_GETADDR of any family
      .sys(kRecvfrom, {3, kReply + 0x1800, 2048, kDontwait, 0, 0}, 18)
      .sys(kRecvfrom, {3, kReply + 0x2000, 2048, kDontwait, 0, 0}, 19)
      .sys(kSendto, {3, kAsk + 0x40, 20, 0, 0, 0}, 20)                            // RTM_GETADDR of AF_INET6
      .sys(kRecvfrom, {3, kReply + 0x2800, 2048, kDontwait, 0, 0}, 21)
      .sys(kRecvfrom, {3, kReply + 0x3000, 2048, kDontwait, 0, 0}, 22)
      .sys(kSendto, {3, kAsk, 20, 0, 0, 0}, 23)                                   // two dumps before the answers are read
      .sys(kSendto, {3, kAsk + 0x20, 20, 0, 0, 0}, 24)
      .sys(kRecvfrom, {3, kReply + 0x3800, 2048, kDontwait, 0, 0}, 25)
      .sys(kRecvfrom, {3, kReply + 0x4000, 2048, kDontwait, 0, 0}, 26)            // the refusal of the second
      .sys(kRecvfrom, {3, kReply + 0x4800, 2048, kDontwait, 0, 0}, 27)            // the end of the first
      .sys(kGetsockname, {3, kName, kLength}, 28)
      .finish();
  g.start(c, kMemSize, 1 << 20);
  put_dump(g, kAsk, 18, 0, 77);
  put_dump(g, kAsk + 0x20, 22, 0, 78);
  put_dump(g, kAsk + 0x40, 22, 10, 79);
  const uint32_t length = 16;
  g.put(kLength, &length, 4);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(12), 3);
  CHECK_EQ(g.x(13), 20);
  const uint32_t port = g.get32(kName + 4);   // the port the first request gave the socket: the process id
  CHECK_EQ(port != 0, true);
  // One RTM_NEWLINK (type 16) of the interface lo, multi-part, for the port of the socket and the request; then the end of the dump.
  CHECK_EQ(g.x(14), 1468);
  CHECK_EQ(g.get32(kReply), 1468);
  CHECK_EQ(g.get(kReply + 4, 2)[0], 16);
  CHECK_EQ(g.get(kReply + 6, 2)[0], 2);
  CHECK_EQ(g.get32(kReply + 8), 77);
  CHECK_EQ(g.get32(kReply + 12), port);
  CHECK_EQ(g.get(kReply + 18, 2)[0] | g.get(kReply + 19, 2)[0] << 8, 772);   // ARPHRD_LOOPBACK
  CHECK_EQ(g.get32(kReply + 20), 1);
  CHECK_EQ(g.get32(kReply + 24), 0x10049);
  CHECK_EQ(memcmp(g.get(kReply + 36, 3).data(), "lo", 3), 0);
  CHECK_EQ(g.x(15), 20);
  CHECK_EQ(g.get(kReply + 0x800 + 4, 2)[0], 3);   // NLMSG_DONE
  CHECK_EQ(g.get32(kReply + 0x800 + 8), 77);
  CHECK_EQ(g.x(16), -kEagain);
  // The addresses: 127.0.0.1/8 and ::1/128, and the end of the dump in a datagram of its own; for IPv6 alone the end follows in the same datagram.
  CHECK_EQ(g.x(17), 20);
  CHECK_EQ(g.x(18), 156);
  CHECK_EQ(g.x(19), 20);
  CHECK_EQ(g.x(20), 20);
  CHECK_EQ(g.x(21), 100);
  CHECK_EQ(g.x(22), -kEagain);
  // The second of two requests is refused while the first dump runs, after the first answer and before the end of its dump.
  CHECK_EQ(g.x(23), 20);
  CHECK_EQ(g.x(24), 20);
  CHECK_EQ(g.x(25), 1468);
  CHECK_EQ(g.x(26), 40);
  CHECK_EQ(g.get(kReply + 0x4000 + 4, 2)[0], 2);                          // NLMSG_ERROR
  CHECK_EQ(g.get32(kReply + 0x4000 + 16), (uint32_t) -16);                // EBUSY
  CHECK_EQ(g.x(27), 20);
  CHECK_EQ(g.get(kReply + 0x4800 + 4, 2)[0], 3);
  CHECK_EQ(g.x(28), 0);
  CHECK_EQ(g.get32(kLength), 12);
}

TEST_CASE("a_netlink_socket_has_the_names_and_errors_a_kernel_gives_also_for_what_it_cannot_answer") {
  const struct { uint64_t kind, protocol; int64_t answer; } sockets[] = {{1, 0, -94}, {3, 32, -93}, {3, ~0ull, -93}};
  for (const auto &t : sockets) {
    Proc g;
    Guest c;
    c.sys(kSocket, {kNetlink, t.kind, t.protocol}, 12).finish();
    g.start(c);
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(12), t.answer);   // ESOCKTNOSUPPORT, EPROTONOSUPPORT
  }
  {
    Guest other;
    other.sys(kSocket, {kNetlink, kRaw, 9}, 19).finish();   // NETLINK_AUDIT
    CHECK_EQ(socket_answer(other), -93);
  }
  {
    // A request the layer cannot answer is answered with an error message: a question with EOPNOTSUPP, a change with EPERM.
    Proc g;
    Guest c;
    c.sys(kSocket, {kNetlink, kRaw, 0})
        .sys(kSendto, {3, kAsk, 20, 0, 0, 0}, 13)
        .sys(kRecvfrom, {3, kReply, 2048, 0, 0, 0}, 14)
        .sys(kSendto, {3, kAsk + 0x20, 20, 0, 0, 0}, 15)
        .sys(kRecvfrom, {3, kReply + 0x100, 2048, 0, 0, 0}, 16)
        .finish();
    g.start(c);
    put_dump(g, kAsk, 26, 0, 1);         // RTM_GETROUTE
    put_dump(g, kAsk + 0x20, 16, 0, 2);  // RTM_NEWLINK
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(13), 20);
    CHECK_EQ(g.get32(kReply + 16), static_cast<uint32_t>(-95));
    CHECK_EQ(g.get32(kReply + 0x100 + 16), static_cast<uint32_t>(-1));
  }
  {
    // Not requests, controls, a header alone and a request for the family byte it lacks get no answer; a datagram with nothing in it is ENODATA; a port nobody has refuses.
    Proc g;
    Guest c;
    c.sys(kSocket, {kNetlink, kRaw, 0}, 12)
        .sys(kSendto, {3, kAsk, 20, 0, 0, 0}, 13)           // not a request
        .sys(kSendto, {3, kAsk + 0x20, 20, 0, 0, 0}, 14)    // a control message
        .sys(kSendto, {3, kAsk + 0x40, 16, 0, 0, 0}, 15)    // a header alone
        .sys(kSendto, {3, kAsk, 0, 0, 0, 0}, 16)
        .sys(kRecvfrom, {3, kReply, 2048, kDontwait, 0, 0}, 17)
        .sys(kSendto, {3, kAsk, 20, 0, kAsk + 0x80, 12}, 18)   // to the port 9999
        .sys(kSendto, {3, kAsk, 20, 0, kAsk + 0x80, 8}, 19)    // a short address
        .sys(kGetsockname, {3, kName, kLength}, 20)
        .sys(kGetsockopt, {3, 1, 3, kIn, kLength + 0x20}, 21)   // SO_TYPE
        .sys(kGetsockopt, {3, 6, 1, kIn, kLength + 0x20}, 22)   // an option of IPPROTO_TCP
        .sys(kShutdown, {3, 2}, 23)
        .sys(kListen, {3, 1}, 24)
        .finish();
    g.start(c);
    put_dump(g, kAsk, 18, 0, 1, 0x300);
    put_dump(g, kAsk + 0x20, 3, 0, 2);
    put_dump(g, kAsk + 0x40, 18, 0, 3);
    const uint8_t port[12] = {16, 0, 0, 0, 0x0f, 0x27, 0, 0};   // 9999
    g.put(kAsk + 0x80, port, sizeof port);
    const uint32_t length = 16;
    g.put(kLength, &length, 4);
    g.put(kLength + 0x20, &length, 4);
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(13), 20);
    CHECK_EQ(g.x(14), 20);
    CHECK_EQ(g.x(15), 16);
    CHECK_EQ(g.x(16), -61);     // ENODATA
    CHECK_EQ(g.x(17), -kEagain);
    CHECK_EQ(g.x(18), -kEconnrefused);
    CHECK_EQ(g.x(19), -kEinval);
    CHECK_EQ(g.x(20), 0);
    CHECK_EQ(g.get32(kLength), 12);
    CHECK_EQ(g.get(kName + 4, 1)[0] != 0 || g.get(kName + 5, 1)[0] != 0 || g.get(kName + 6, 1)[0] != 0, true);   // the socket was given a port
    CHECK_EQ(g.x(21), 0);
    CHECK_EQ(g.get32(kIn), 3);   // SOCK_RAW
    CHECK_EQ(g.x(22), -92);      // ENOPROTOOPT
    CHECK_EQ(g.x(23), -95);      // EOPNOTSUPP
    CHECK_EQ(g.x(24), -95);
  }
}

// The requests of ioctl that name an interface answer for the one interface the netlink dumps describe, on a socket of any family (the kernel's own answers,
// byte for byte, are in tests/e2e/linux/netlink.c).
TEST_CASE("the_ioctl_requests_that_name_an_interface_answer_for_lo_and_say_no_device_for_any_other") {
  constexpr uint64_t kIfr = kBuf + 0x2000;   // the struct ifreq of request k is at kIfr + 0x40 * k
  Proc g;
  Guest c;
  c.sys(kSocket, {kInet, kDatagram, 0}, 12);
  const uint64_t requests[] = {0x8910, 0x8933, 0x8913, 0x8915, 0x891b, 0x8921, 0x8927, 0x8933, 0x8910, 0x8942, 0x8915};
  for (int k = 0; k < 11; k++) c.sys(NR_ioctl, {3, requests[k], kIfr + 0x40 * k}, 13 + k);
  c.sys(NR_ioctl, {3, 0x8912, kIfr + 0x800}, 24)                      // SIOCGIFCONF with room for four
      .sys(kSocket, {kUnix, kDatagram, 0}, 25)
      .sys(NR_ioctl, {4, 0x8913, kIfr + 0x40 * 2}, 26)                // the flags on a Unix socket
      .sys(NR_ioctl, {4, 0x8915, kIfr + 0x40 * 3}, 27)                // the address on a Unix socket: ENOTTY
      .sys(NR_ioctl, {99, 0x8913, kIfr + 0x40 * 2}, 28)
      .sys(NR_ioctl, {3, 0x8913, 8}, 29)                              // a bad address
      .finish();
  g.start(c);
  const auto ifreq = [&](int k, const char *name, uint32_t number) {
    uint8_t r[40] = {};
    if (name) memcpy(r, name, strlen(name));
    else memcpy(r + 16, &number, 4);
    g.put(kIfr + 0x40 * k, r, sizeof r);
  };
  ifreq(0, nullptr, 1);
  ifreq(1, "lo", 0);
  ifreq(2, "lo", 0);
  ifreq(3, "lo", 0);
  ifreq(4, "lo", 0);
  ifreq(5, "lo", 0);
  ifreq(6, "lo", 0);
  ifreq(7, "eth0", 0);
  ifreq(8, nullptr, 2);
  ifreq(9, "lo", 0);
  ifreq(10, "eth0", 0);
  const uint64_t conf[2] = {160, kIfr + 0x900};   // ifc_len and ifc_buf
  g.put(kIfr + 0x800, conf, 16);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(13), 0);
  CHECK_EQ(memcmp(g.get(kIfr, 3).data(), "lo", 3), 0);        // the name of the index 1
  CHECK_EQ(g.x(14), 0);
  CHECK_EQ(g.get32(kIfr + 0x40 + 16), 1);                     // the index of lo
  CHECK_EQ(g.x(15), 0);
  CHECK_EQ(g.get(kIfr + 0x80 + 16, 1)[0], 0x49);              // IFF_UP | IFF_LOOPBACK | IFF_RUNNING
  CHECK_EQ(g.get(kIfr + 0x80 + 17, 1)[0], 0);
  CHECK_EQ(g.x(16), 0);
  CHECK_EQ(g.get32(kIfr + 0xc0 + 16), 2);                     // AF_INET
  CHECK_EQ(g.get32(kIfr + 0xc0 + 20), 0x0100007f);            // 127.0.0.1
  CHECK_EQ(g.x(17), 0);
  CHECK_EQ(g.get32(kIfr + 0x100 + 20), 0x000000ff);           // 255.0.0.0
  CHECK_EQ(g.x(18), 0);
  CHECK_EQ(g.get32(kIfr + 0x140 + 16), 65536);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.get32(kIfr + 0x180 + 16), 772);                  // ARPHRD_LOOPBACK, and an all-zero address
  CHECK_EQ(g.x(20), -19);                                     // ENODEV
  CHECK_EQ(g.x(21), -19);
  CHECK_EQ(g.x(22), 0);
  CHECK_EQ(g.get32(kIfr + 0x240 + 16), 1000);                 // the length of the transmit queue
  CHECK_EQ(g.x(23), -19);
  CHECK_EQ(g.x(24), 0);
  CHECK_EQ(g.get32(kIfr + 0x800), 40);                        // one struct ifreq
  CHECK_EQ(memcmp(g.get(kIfr + 0x900, 3).data(), "lo", 3), 0);
  CHECK_EQ(g.get32(kIfr + 0x900 + 20), 0x0100007f);
  CHECK_EQ(g.x(25), 4);
  CHECK_EQ(g.x(26), 0);
  CHECK_EQ(g.x(27), -25);                                     // ENOTTY
  CHECK_EQ(g.x(28), -9);
  CHECK_EQ(g.x(29), -14);
  Guest set;                                                  // the empty name names no interface
  set.sys(kSocket, {kInet, kDatagram, 0}).sys(NR_ioctl, {3, 0x8914, kIfr}, 19).finish();
  CHECK_EQ(socket_answer(set), -19);
}

// The file a bind makes for a name belongs to the process that binds, as the socket of a kernel does.
TEST_CASE("the_file_a_bind_makes_belongs_to_the_process_that_binds") {
  Proc g;
  g.host.add("/", true);
  g.host.files["/"].uid = 1000;   // the directory is the user's: a bind needs to write in it
  Guest c;
  c.sys(NR_setgid, {100}).sys(NR_setuid, {1000}).sys(kSocket, {kUnix, kStream, 0}).sys(kBind, {3, kAddr, 2 + 3}, 12).finish();
  g.start(c);
  const uint8_t name[] = {1, 0, '/', 's', 0};
  g.put(kAddr, name, sizeof name);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(12), 0);
  CHECK_EQ(g.host.files.at("/s").uid, 1000u);
  CHECK_EQ(g.host.files.at("/s").gid, 100u);
}

// TCP_INFO of a connection outside the run, which the host carries: connected, as the host says it is (the connect in progress is TCP_SYN_SENT until then).
TEST_CASE("tcp_info_of_a_connection_outside_the_run_follows_the_host") {
  Net g;
  Guest c;
  c.sys(kSocket, {kInet, kStream, 0}).sys(kConnect, {3, kOutside, 16}, 19).sys(kGetsockopt, {3, 6, 11, kIn, kLength}, 20).finish();
  g.start(c);
  put_addresses(g);
  const uint32_t length = 280;
  g.put(kLength, &length, 4);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.get32(kLength), 280);
  CHECK_EQ(g.get(kIn, 1)[0], 1);   // TCP_ESTABLISHED
}

// ---- Edges of the socket calls: permissions of bind and connect, the answers of the host for paths, the names of local sockets after a restore, connects that waited, int arguments

namespace {

// A sockaddr_un of the path, with its NUL, at addr; returns its length.
uint64_t put_path_name(Proc &g, uint64_t addr, const char *path) {
  std::vector<uint8_t> raw = {1, 0};
  raw.insert(raw.end(), path, path + strlen(path) + 1);
  g.put(addr, raw.data(), raw.size());
  return raw.size();
}

}  // namespace

// bind makes a file, so it needs write permission on the directory; connect to a file needs write permission on the file, as a kernel checks them.
TEST_CASE("a_bind_needs_write_permission_on_its_directory_and_a_connect_needs_write_permission_on_the_file") {
  Proc g;
  g.host.add("/", true);
  g.host.add("/d", true);   // root's, and closed to others for writing
  g.host.add("/w", true);   // the guest's
  g.host.files["/w"].uid = 1000;
  g.host.add("/w/root.sock", false);
  g.host.files["/w/root.sock"].perm = 0600;
  Guest c;
  c.sys(NR_setuid, {1000})
      .sys(kSocket, {kUnix, kStream, 0})
      .sys(kBind, {3, kBuf, 7}, 19)
      .sys(kSocket, {kUnix, kStream, 0})
      .sys(kConnect, {4, kBuf + 0x40, 15}, 20)
      .sys(kSocket, {kUnix, kStream, 0})
      .sys(kBind, {5, kBuf + 0x80, 7}, 21)
      .finish();
  g.start(c);
  CHECK_EQ(put_path_name(g, kBuf, "/d/s"), 7);
  CHECK_EQ(put_path_name(g, kBuf + 0x40, "/w/root.sock"), 15);
  CHECK_EQ(put_path_name(g, kBuf + 0x80, "/w/s"), 7);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -13);   // EACCES
  CHECK_EQ(g.x(20), -13);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.host.files.count("/d/s"), 0);
}

// What the host answers to the calls the socket calls make for a path is bounded as every answer of the host is: a value that is no errno is EIO.
TEST_CASE("an_errno_the_host_makes_up_for_the_file_of_a_name_is_an_EIO_in_bind_connect_and_a_datagram_send") {
  Proc g;
  g.host.add("/", true);
  g.host.broken_error = -5000;
  g.host.broken_open = "/b";
  g.host.broken_stat = "/c";
  Guest c;
  c.sys(kSocket, {kUnix, kStream, 0}).sys(kBind, {3, kBuf, 5}, 19)
      .sys(kSocket, {kUnix, kStream, 0}).sys(kConnect, {4, kBuf + 0x40, 5}, 20)
      .sys(kSocket, {kUnix, kDatagram, 0}).sys(kSendto, {5, kBuf, 1, 0, kBuf + 0x40, 5}, 21)
      .finish();
  g.start(c);
  put_path_name(g, kBuf, "/b");
  put_path_name(g, kBuf + 0x40, "/c");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -5);
  CHECK_EQ(g.x(20), -5);
  CHECK_EQ(g.x(21), -5);
}

// A bind that cannot finish (the host cannot describe the file it made) leaves no file behind: the name is free for the next try.
TEST_CASE("a_bind_that_fails_after_the_file_was_made_removes_the_file") {
  Proc g;
  g.host.add("/", true);
  g.host.broken_error = -5;
  g.host.broken_fstat = "/f";
  Guest c;
  c.sys(kSocket, {kUnix, kStream, 0}).sys(kBind, {3, kBuf, 5}, 19).finish();
  g.start(c);
  put_path_name(g, kBuf, "/f");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -5);
  CHECK_EQ(g.host.files.count("/f"), 0);
}

// The name of a socket is its file, wherever the file is: a file that was moved is found again after a restore.
TEST_CASE("a_socket_file_that_was_renamed_is_the_name_after_a_restore_and_the_run_goes_on") {
  Proc g;
  g.host.add("/", true);
  g.host.add("/d", true);
  Guest c;
  c.sys(kSocket, {kUnix, kStream, 0}, 19).sys(kBind, {3, kBuf, 2 + 5}, 20).sys(NR_renameat2, {kAtFdcwd, kPath, kAtFdcwd, kPath2, 0}, 21);
  const uint64_t spin = c.here();
  c.spin().sys(NR_getpid, {0}, 23).finish();
  g.start(c);
  put_path_name(g, kBuf, "/d/s");
  g.put_str(kPath, "/d/s");
  g.put_str(kPath2, "/d/t");
  stop_at_spin(g);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(armu_linux_after_restore(g.p), ARMU_OK);
  leave_spin(g, spin);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_LE(1, g.x(23));
}

// A blocking connect that follows a connect of the same socket that did not wait, and found the queue of the listener full, waits for room, as a
// blocking connect on a socket in SYN_SENT does; it is not an error of the socket (EALREADY).
TEST_CASE("a_blocking_connect_after_one_that_parked_on_a_full_listener_waits_for_the_listener") {
  Guest c;
  c.sys(kSocket, {kInet, kStream, 0})
      .sys(kBind, {3, kLoopback, 16})
      .sys(kListen, {3, 0})                       // room for one connection
      .sys(kSocket, {kInet, kStream | 0x800, 0})  // SOCK_NONBLOCK
      .sys(kConnect, {4, kLoopback, 16}, 19)
      .sys(kSocket, {kInet, kStream | 0x800, 0})
      .sys(kConnect, {5, kLoopback, 16}, 20)      // no room: in progress
      .sys(NR_fcntl, {5, 4, 0}, 21)               // F_SETFL: blocking now
      .sys(kConnect, {5, kLoopback, 16}, 22)
      .finish();
  socket_stops_with(c, "deadlock: every thread waits in a system call that nothing in the run can end: connect");
}

// MSG_DONTWAIT is the flag of the call for a socket that does not wait: a send with MSG_FASTOPEN on a blocking socket does not wait with it.
TEST_CASE("a_send_with_msg_fastopen_and_msg_dontwait_on_a_blocking_socket_is_the_one_of_a_socket_that_does_not_wait") {
  Proc g;
  Guest c;
  c.sys(kSocket, {kInet, kStream, 0})
      .sys(kBind, {3, kLoopback, 16})
      .sys(kListen, {3, 5})
      .sys(kSocket, {kInet, kStream, 0})
      .sys(kSendto, {4, kBuf, 1, 0x20000000 | 0x40, kLoopback, 16}, 19)   // MSG_FASTOPEN | MSG_DONTWAIT
      .finish();
  g.start(c);
  put_addresses(g);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -115);   // EINPROGRESS: the connection is made, no byte went
}

// An int argument is the low half of its register: what a caller leaves in the upper half does not change what the call does.
TEST_CASE("the_upper_half_of_the_register_of_an_int_argument_of_a_socket_call_is_not_looked_at") {
  Proc g;
  const uint64_t junk = 0xabcd0000ull << 32;
  Guest c;
  c.sys(kSocket, {kUnix | junk, kStream | junk, 0 | junk}, 19)                        // domain, type and protocol are ints
      .sys(kSetsockopt, {3, 1, 13, kLinger, 4 | (1ull << 32)}, 20)                       // SO_LINGER takes 8 bytes: 4 is EINVAL
      .sys(kSocketpair, {kUnix | junk, kStream | junk, 0 | junk, kBuf + 0x300}, 21)
      .sys(kShutdown, {3 | junk, 2}, 22)                                                 // an unconnected stream
      .finish();
  g.start(c);
  const uint32_t linger[2] = {1, 5};
  g.put(kLinger, linger, 8);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 3);
  CHECK_EQ(g.x(20), -22);   // EINVAL
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.x(22), -107);  // ENOTCONN: the descriptor is the socket, whatever the upper half of its register holds
}

// An address on a send over a stream that is not connected: the local family answers EOPNOTSUPP (tests/e2e/linux/unixstream.c), and EISCONN once it is.
TEST_CASE("a_send_with_an_address_on_an_unconnected_local_stream_is_EOPNOTSUPP") {
  Proc g;
  Guest c;
  c.sys(kSocket, {kUnix, kStream, 0}).sys(kSendto, {3, kBuf, 1, 0, kBuf + 0x40, 7}, 19).finish();
  g.start(c);
  put_path_name(g, kBuf + 0x40, "/x");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -95);
}

// A path the host is asked for is the place the file is, which the links of its directories lead to, and a name that ends in a slash is no name of a
// socket that nobody made as a file.
TEST_CASE("a_connect_to_a_path_of_the_host_asks_for_the_physical_path_and_refuses_a_slash_after_a_missing_name") {
  Unix g;
  g.host.add("/var", true);
  g.host.add("/var/run", false, "/run");
  g.host.files["/var/run"].link = true;
  Guest c;
  c.sys(kSocket, {kUnix, kStream, 0}).sys(kConnect, {3, kBuf + 0xb00, 2 + 12}, 19)    // /var/run/kv
      .sys(kSocket, {kUnix, kStream, 0}).sys(kConnect, {4, kBuf + 0xb80, 2 + 9}, 20)   // /run/kv/
      .finish();
  g.start(c);
  put_addresses(g);
  put_suns(g);
  put_path_name(g, kBuf + 0xb00, "/var/run/kv");
  put_path_name(g, kBuf + 0xb80, "/run/kv/");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(std::string(g.w.name.c_str()), "/run/kv");
  CHECK_EQ(g.w.connects, 1);
  CHECK_EQ(g.x(20), -ARMU_ERRNO_ENOENT);
}

// A second name that link gives the file of a socket is a name of the socket too: when the first one is removed, the file is found again by the
// second after a restore, and the run goes on.
TEST_CASE("a_socket_file_linked_and_unlinked_is_the_name_after_a_restore_and_the_run_goes_on") {
  Proc g;
  g.host.add("/", true);
  g.host.add("/d", true);
  Guest c;
  c.sys(kSocket, {kUnix, kStream, 0}, 19).sys(kBind, {3, kBuf, 2 + 5}, 20).sys(kListen, {3, 1})
      .sys(NR_linkat, {kAtFdcwd, kPath, kAtFdcwd, kPath2, 0}, 21).sys(NR_unlinkat, {kAtFdcwd, kPath, 0}, 22);
  const uint64_t spin = c.here();
  c.spin().sys(kSocket, {kUnix, kStream, 0}).sys(kConnect, {4, kBuf + 0x100, 2 + 5}, 23).finish();
  g.start(c);
  put_path_name(g, kBuf, "/d/s");
  put_path_name(g, kBuf + 0x100, "/d/t");
  g.put_str(kPath, "/d/s");
  g.put_str(kPath2, "/d/t");
  stop_at_spin(g);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.x(22), 0);
  CHECK_EQ(armu_linux_after_restore(g.p), ARMU_OK);
  leave_spin(g, spin);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(23), 0);
}

// A host that fails the shutdown of a stream (EBADF, ENOTCONN) tells the guest that errno: the call did not succeed.
TEST_CASE("a_host_that_fails_shutdown_gives_the_guest_its_errno") {
  Net g;
  g.w.shutdown_answer = -ARMU_ERRNO_ENOTCONN;
  Guest c;
  c.sys(kSocket, {kInet, kStream, 0}).sys(kConnect, {3, kOutside, 16}).sys(kShutdown, {3, 1}, 19).finish();
  g.go(c);
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -ARMU_ERRNO_ENOTCONN);
}
