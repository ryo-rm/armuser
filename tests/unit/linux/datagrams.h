// What the tests of linux/datagrams.cpp define and the tests of other groups use.
#pragma once
#include "../linux_fixture.h"
#include "sockets.h"

constexpr uint64_t kOut = kBuf + 0x900, kFrom = kBuf + 0x940, kFromLength = kBuf + 0x960, kHeader = kBuf + 0xa00, kVector = kBuf + 0xb00, kTimeout = kBuf + 0xb80;
// 192.0.2.1 port 80 and 192.0.2.7 port 53, as the host table names them: 16 bytes of address and the port.
const std::string kPeer("\0\0\0\0\0\0\0\0\0\0\xff\xff\xc0\0\2\1\0\x50", 18), kStranger("\0\0\0\0\0\0\0\0\0\0\xff\xff\xc0\0\2\7\0\x35", 18);
struct Arrived {
  std::string from, bytes;
};
struct Endpoint {
  std::vector<Arrived> in;   // the datagrams that arrived and the guest has not taken
  bool closed = false;
};
struct Air {
  std::map<int32_t, Endpoint> endpoints;
  std::vector<std::pair<std::string, std::string>> sent;   // the destination and the bytes of each datagram the layer sent, in order
  std::vector<int32_t> sent_from;                          // and the endpoint it left from
  int32_t next = 200;
  int32_t make = 0, send = 0, receive = 0;   // what datagram, send and receive answer instead of doing their work, when not 0
  int32_t length = 0;                        // the length receive reports instead of the datagram's, when not 0
  int calls = 0;                             // calls for an endpoint: send, receive, poll, close
  Endpoint &only() { return endpoints.begin()->second; }
};
inline Air &air(void *u) { return *(Air *) fk(u).datagrams; }
inline Endpoint *endpoint_of(void *u, int32_t fd) {
  Air &w = air(u);
  const auto it = w.endpoints.find(fd);
  if (it == w.endpoints.end()) return nullptr;
  w.calls++;
  return &it->second;
}
// The process fixture with a host that has datagrams.
struct Udp : Proc {
  Air w;
  Udp() {
    host.datagrams = &w;
    table.open_datagram = [](void *u, uint32_t kind) -> int32_t {
      Air &w = air(u);
      if (kind != ARMU_HOST_DATAGRAM_UDP) return -ARMU_ERRNO_ENETUNREACH;
      if (w.make) return w.make;
      w.endpoints[w.next];
      return w.next++;
    };
    table.sendto = [](void *u, int32_t fd, const void *name, size_t name_len, const void *buf, size_t n) -> int32_t {
      Endpoint *e = endpoint_of(u, fd);
      if (!e || e->closed) return -ARMU_ERRNO_EBADF;
      Air &w = air(u);
      if (w.send) return w.send;
      w.sent.emplace_back(std::string((const char *) name, name_len), std::string((const char *) buf, n));
      w.sent_from.push_back(fd);
      return (int32_t) n;
    };
    table.recvfrom = [](void *u, int32_t fd, void *name, size_t name_len, void *buf, size_t n) -> int32_t {
      Endpoint *e = endpoint_of(u, fd);
      if (!e || e->closed) return -ARMU_ERRNO_EBADF;
      Air &w = air(u);
      if (w.receive) return w.receive;
      if (e->in.empty()) return -ARMU_ERRNO_EAGAIN;
      const Arrived d = e->in.front();
      e->in.erase(e->in.begin());
      memcpy(name, d.from.data(), name_len < d.from.size() ? name_len : d.from.size());
      memcpy(buf, d.bytes.data(), n < d.bytes.size() ? n : d.bytes.size());
      return w.length ? w.length : (int32_t) d.bytes.size();
    };
    table.close = [](void *u, int32_t fd) -> int32_t {
      Endpoint *e = endpoint_of(u, fd);
      if (!e) return kTable.close(u, fd);
      e->closed = true;
      return 0;
    };
    table.poll = [](void *u, int32_t fd, uint32_t events) -> int32_t {
      Endpoint *e = endpoint_of(u, fd);
      if (!e) return kTable.poll(u, fd, events);
      return (int32_t) ((e->in.empty() ? 0 : events & ARMU_HOST_POLL_IN) | (air(u).send == -ARMU_ERRNO_EAGAIN ? 0 : events & ARMU_HOST_POLL_OUT));
    };
  }
  void go(Guest &c) {
    start(c);
    put_addresses(*this);
    put_str(kOut, "ping");
    const int32_t pollfd[2] = {3, 1 | 4};
    put(kPollfd, pollfd, sizeof pollfd);
    const uint32_t length = 16;
    put(kFromLength, &length, 4);
    // A message whose name is the outside address and whose vector is "pi" and "ng"; and a vector of two such messages for sendmmsg.
    const uint64_t vector[4] = {kOut, 2, kOut + 2, 2};
    put(kVector, vector, sizeof vector);
    const uint64_t header[16] = {kOutside, 16, kVector, 2, 0, 0, 0, 0, kOutside, 16, kVector, 1, 0, 0, 0, 0};
    put(kHeader, header, sizeof header);
    run();
  }
  // The run closes its endpoints when it is freed, which must find the world still there.
  ~Udp() {
    armu_linux_free(p);
    p = nullptr;
  }
  int32_t revents() const { return (int32_t) (get32(kPollfd + 4) >> 16); }
};
