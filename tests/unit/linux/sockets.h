// What the tests of linux/sockets.cpp define and the tests of other groups use.
#pragma once
#include "../linux_fixture.h"

constexpr uint64_t kSocket = 198, kSocketpair = 199, kBind = 200, kListen = 201, kAccept = 202, kConnect = 203, kSendto = 206, kRecvfrom = 207, kSetsockopt = 208, kShutdown = 210, kSendmsg = 211, kRecvmsg = 212,
    kRecvmmsg = 243;
constexpr uint64_t kUnix = 1, kInet = 2, kInet6 = 10, kStream = 1, kDatagram = 2;
// Where the tests keep their addresses: one of the internet family outside the loopback network, the same of the other family, a loopback one.
constexpr uint64_t kOutside = kBuf, kOutside6 = kBuf + 0x40, kLoopback = kBuf + 0x80, kMessage = kBuf + 0x100;
inline void put_addresses(Proc &g) {
  const uint8_t outside[16] = {2, 0, 0, 80, 192, 0, 2, 1};
  const uint8_t outside6[28] = {10, 0, 0, 80, 0, 0, 0, 0, 0x20, 0x01, 0x0d, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1};
  const uint8_t loopback[16] = {2, 0, 0x1f, 0x90, 127, 5, 6, 7};
  g.put(kOutside, outside, sizeof outside);
  g.put(kOutside6, outside6, sizeof outside6);
  g.put(kLoopback, loopback, sizeof loopback);
  // A message of no bytes with 16 bytes of ancillary data.
  const uint64_t message[7] = {0, 0, 0, 0, kBuf + 0x200, 16, 0};
  g.put(kMessage, message, sizeof message);
}
// Puts one control message at the control buffer of kMessage: the length its header says, its level, its type and 4 bytes of data.
inline void put_control(Proc &g, uint64_t length, uint32_t level, uint32_t type, uint32_t data) {
  const uint32_t words[5] = {(uint32_t) length, 0, level, type, data};
  g.put(kBuf + 0x200, words, sizeof words);
  const uint64_t controllen = (length + 7) & ~7ull;
  g.put(kMessage + 40, &controllen, sizeof controllen);
}
// The connections outside the run (host.h, "Streams"): the host table plays the outside, and counts every call the layer makes for a stream.
constexpr uint64_t kPollfd = kBuf + 0x500, kLinger = kBuf + 0x510, kOne = kBuf + 0x520, kIn = kBuf + 0x600, kLength = kBuf + 0x700, kName = kBuf + 0x710, kAny = kBuf + 0x7a0;
constexpr uint64_t kNonblock = 04000, kGetsockopt = 209, kGetsockname = 204, kGetpeername = 205;
constexpr int64_t kEconnreset = 104, kEconnrefused = 111, kEinprogress = 115, kEnetunreach = 101;
struct Stream {
  int32_t state = 0;        // what status answers: 0 made, -ARMU_ERRNO_EAGAIN being made, another errno failed
  std::string in, out;      // the bytes the peer sent and the guest has not read, and the bytes the guest wrote
  bool in_end = false;      // the peer ended its side
  bool full = false;        // a write finds no room
  uint32_t shut = UINT32_MAX;  // the how shutdown was last given; UINT32_MAX: none
  bool closed = false;
};
struct World {
  std::map<int32_t, Stream> streams;
  int32_t next = 100, first_state = 0, refuse = 0;   // the state a new stream starts in, and the errno connect answers at once
  bool first_full = false;                           // a new stream has no room
  int32_t shutdown_answer = 0;                       // what shutdown answers
  std::string name;                                  // the destination of the last connect
  uint32_t kind = 0;                                 // and its kind
  int connects = 0;                                  // the connects that reached the host
  int calls = 0;                                     // calls for a stream fd: read, write, poll, close, status, shutdown
  Stream &only() { return streams.begin()->second; }
};
inline World &world(void *u) { return *(World *) fk(u).outside; }
inline Stream *stream_of(void *u, int32_t fd) {
  World &w = world(u);
  const auto it = w.streams.find(fd);
  if (it == w.streams.end()) return nullptr;
  w.calls++;
  return &it->second;
}
// The process fixture with a host that has the outside.
struct Net : Proc {
  World w;
  Net() {
    host.outside = &w;
    table.connect = [](void *u, uint32_t kind, const void *name, size_t n) -> int32_t {
      World &w = world(u);
      if (kind != ARMU_HOST_STREAM_TCP && kind != ARMU_HOST_STREAM_UNIX) return -ARMU_ERRNO_EINVAL;
      w.kind = kind;
      w.connects++;
      w.name.assign((const char *) name, n);
      if (w.refuse) return -w.refuse;
      w.streams[w.next].state = w.first_state;
      w.streams[w.next].full = w.first_full;
      return w.next++;
    };
    table.connect_status = [](void *u, int32_t fd) -> int32_t {
      Stream *s = stream_of(u, fd);
      return s && !s->closed ? s->state : -ARMU_ERRNO_EBADF;
    };
    table.shutdown = [](void *u, int32_t fd, uint32_t how) -> int32_t {
      Stream *s = stream_of(u, fd);
      if (!s || s->closed) return -ARMU_ERRNO_EBADF;
      s->shut = how;
      return world(u).shutdown_answer;
    };
    table.read = [](void *u, int32_t fd, void *buf, size_t n) -> int32_t {
      Stream *s = stream_of(u, fd);
      if (!s) return kTable.read(u, fd, buf, n);
      if (s->closed) return -ARMU_ERRNO_EBADF;
      if (s->state != 0 && s->in.empty()) return s->state;
      if (s->in.empty()) return s->in_end ? 0 : -ARMU_ERRNO_EAGAIN;
      const size_t k = n < s->in.size() ? n : s->in.size();
      memcpy(buf, s->in.data(), k);
      s->in.erase(0, k);
      return (int32_t) k;
    };
    table.write = [](void *u, int32_t fd, const void *buf, size_t n) -> int32_t {
      Stream *s = stream_of(u, fd);
      if (!s) return kTable.write(u, fd, buf, n);
      if (s->closed) return -ARMU_ERRNO_EBADF;
      if (s->state != 0) return s->state;
      if (s->full) return -ARMU_ERRNO_EAGAIN;
      s->out.append((const char *) buf, n);
      return (int32_t) n;
    };
    table.close = [](void *u, int32_t fd) -> int32_t {
      Stream *s = stream_of(u, fd);
      if (!s) return kTable.close(u, fd);
      s->closed = true;
      return 0;
    };
    table.poll = [](void *u, int32_t fd, uint32_t events) -> int32_t {
      Stream *s = stream_of(u, fd);
      if (!s) return kTable.poll(u, fd, events);
      if (s->state != 0) return (int32_t) (events | ARMU_HOST_POLL_ERR | ARMU_HOST_POLL_HUP);
      return (int32_t) ((!s->in.empty() || s->in_end ? events & ARMU_HOST_POLL_IN : 0) | (s->full ? 0 : events & ARMU_HOST_POLL_OUT) | (s->in_end && s->in.empty() ? ARMU_HOST_POLL_RDHUP : 0));
    };
  }
  void go(Guest &c) {
    start(c);
    put_addresses(*this);
    // A pollfd for descriptor 3 that asks for input and output, and a linger of 0 seconds.
    const int32_t pollfd[2] = {3, 1 | 4}, linger[2] = {1, 0}, one = 1;
    put(kPollfd, pollfd, sizeof pollfd);
    put(kLinger, linger, sizeof linger);
    put(kOne, &one, sizeof one);
    put_str(kPath, "ping");
    run();
  }
  // The run closes its streams when it is freed, which must find the world still there.
  ~Net() {
    armu_linux_free(p);
    p = nullptr;
  }
  // Calls the run again after the test changed what the host has.
  void again() { run(); }
  int32_t revents() const { return (int32_t) (get32(kPollfd + 4) >> 16); }
};
