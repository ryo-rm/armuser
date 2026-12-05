// What the tests of linux/inbound.cpp define and the tests of other groups use.
#pragma once
#include "../linux_fixture.h"
#include "sockets.h"

// The wildcard address and the two loopback addresses, each at port 8080, and where the guest keeps a second pollfd.
constexpr uint64_t kWild = kBuf + 0x800, kHome = kBuf + 0x820, kHome6 = kBuf + 0x840, kPollfd2 = kBuf + 0x880;
constexpr uint16_t kPort = 8080;
// The process fixture with a guest that serves: the addresses are in its memory, and the length of a name is 28 bytes.
struct Served : Proc {
  void go(Guest &c, uint64_t mem_size = kMemSize, uint64_t bss = 0) {
    start(c, mem_size, bss);
    const uint8_t wild[16] = {2, 0, 0x1f, 0x90}, home[16] = {2, 0, 0x1f, 0x90, 127, 0, 0, 1};
    uint8_t home6[28] = {10, 0, 0x1f, 0x91};
    home6[23] = 1;   // ::1, at port 8081
    put(kWild, wild, sizeof wild);
    put(kHome, home, sizeof home);
    put(kHome6, home6, sizeof home6);
    const uint32_t length = 28;
    put(kLength, &length, 4);
    // The events the guest waits for: input on the listener, input and output on descriptor 4, input on it alone.
    const int32_t pollfd[2] = {3, 1}, pollfd2[4] = {4, 1 | 4, 4, 1}, linger[2] = {1, 0};
    put(kPollfd, pollfd, sizeof pollfd);
    put(kPollfd2, pollfd2, sizeof pollfd2);
    put(kLinger, linger, sizeof linger);
    put_str(kPath, "pong");
    run();
  }
  int32_t connect() { return armu_linux_conn_open(p, kPort); }
  int32_t write(int32_t end, const std::string &bytes) { return armu_linux_conn_write(p, end, bytes.data(), bytes.size()); }
  // What a read of at most n bytes answers: the bytes, or "" with the answer in `answer`.
  int32_t answer = 0;
  std::string got;
  std::string &read(int32_t end, size_t n = 64) {
    got.assign(n, '\0');
    answer = armu_linux_conn_read(p, end, got.data(), n);
    got.resize(answer > 0 ? (size_t) answer : 0);
    return got;
  }
};
// A guest that listens at the wildcard address, port 8080, with the backlog given: descriptor 3.
inline Guest listening(uint64_t backlog = 8, uint64_t address = kWild) {
  Guest c;
  c.sys(kSocket, {kInet, kStream, 0}).sys(kBind, {3, address, 16}).sys(kListen, {3, backlog});
  return c;
}
