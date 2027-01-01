// The fixture of the tests of the Linux layer (test_linux.cpp and the groups of linux/): an in-memory host table, an assembler of guests that
// call the kernel, a process that runs one, and the constants and helpers that more than one file uses. A guest keeps the result of each
// system call in x19 and up, and ends with exit_group; the test then reads the registers and guest memory.
#pragma once
#include <string.h>
#include <algorithm>
#include <functional>
#include <initializer_list>
#include <map>
#include <set>
#include <string>
#include <utility>
#include <vector>
#include "linux/process.h"
#include "armuser/paging.h"
#include "armuser/diagnostics.h"
#include <doctest/doctest.h>

enum : uint64_t {
#define ARMU_SYSCALL(nr, name) NR_##name = nr,
#include "linux/generated/syscalls.inc"
#undef ARMU_SYSCALL
};
constexpr uint64_t kPath = 0x800000, kPath2 = 0x800100, kBuf = 0x801000, kIov = 0x803000;
constexpr uint64_t kMemSize = 64ull << 20, kTop = armu::lnx::kGuestLo + kMemSize;
constexpr uint64_t kStackLo = kTop - (8ull << 20);   // the stack takes one eighth of the memory, at most 8 MiB
// The image of a test program ends here unless its bss ends higher: the buffers above (kPath to kIov and what follows them) are its bss, memory the
// program has, as the buffer of every call must be. Nothing is mapped from here to the mmap areas below the stack.
constexpr uint64_t kBrk0 = 0x810000;
// The bss of a test that keeps more there: kWide reaches 0xb00000, past the stacks and buffers that tests have at 0x900000 and 0xa00000, and kChunk
// holds 16 MiB at kBuf, which a test writes to a memory file to use the budget of the run up.
constexpr uint64_t kWide = 0x700000, kChunk = 21ull << 20;

constexpr uint64_t kAtFdcwd = ~99ull;  // -100
constexpr int64_t kEnoent = 2, kEperm = 1, kEfault = 14, kEexist = 17, kEnotdir = 20, kEinval = 22, kEnomem = 12;
// open flags of AArch64 Linux
constexpr uint64_t kOWronly = 1, kOCreat = 0100, kOExcl = 0200, kODirectory = 040000, kOCloexec = 02000000;

// An in-memory host: stdin, captured output, and a flat map of absolute paths to files and directories.
struct Node { bool dir; std::string data; uint64_t ino; bool link = false, exec = false, socket = false; uint32_t uid = 0, gid = 0; int32_t perm = -1; uint64_t huge = 0; int64_t time_ns = 0; uint64_t rdev = 0; uint32_t links = 1; uint64_t file_identity = UINT64_MAX; };   // huge: the size the host reports when it is not 0; time_ns: its three times   // perm: the permission bits a chmod gave (-1: none yet)   // a link keeps its target in data
struct Open { std::string path; size_t pos = 0, next_entry = 0; };
struct Fake {
  std::string in, out;
  std::map<std::string, Node> files;
  std::map<int32_t, Open> opens;
  int32_t next_fd = 3;
  uint32_t last_open_flags = 0;
  uint64_t polls = 0;            // the times the layer asked what a stream is ready for
  uint64_t stats = 0, readlinks = 0;   // the times the layer asked for what a path is, and for where a link leads
  uint64_t seeks = 0, file_reads = 0;
  std::vector<int32_t> closed;   // the host fds the layer closed, in order
  uint64_t inos = 1;
  int64_t step_ns = 0;   // how far each read of the clock moves it, so that a thread that runs is seen to run
  int64_t now_ns = 5000000000ll, slept_ns = 0, atime_ns = -1, mtime_ns = -1;   // the clock, the sleeps, and the last times set
  uint32_t last_mkdir_mode = 0;
  uint32_t last_chmod_mode = 0, last_uid = 0, last_gid = 0;   // the last mode and owner a chmod or a chown gave
  // "Not now" (host.h): standard input that is open answers ARMU_ERRNO_EAGAIN while it is empty, a full standard output or error answers it to a write,
  // and a host that does not sleep answers it to sleep.
  bool in_open = false, out_full = false, err_full = false, sleep_again = false;
  int64_t out_room = INT64_MAX;
  bool out_broken = false;
  int32_t fetch_first = 0;   // the next reads of a file opened by its path answer ARMU_HOST_FETCH_FIRST (host.h), this many times, and have done nothing
  uint32_t fetch_asked = 0;  // the times they did
  // Files whose contents are not at hand: a read or a write of a descriptor opened on such a path answers ARMU_HOST_FETCH_FIRST until the
  // embedder of the test fetched it (linux/fetch.cpp). A path of `lost` answers ARMU_ERRNO_EIO, as a host does for contents it cannot get.
  std::set<std::string> late, lost;
  size_t late_from = 0;      // the contents of a path of `late` are not at hand from this offset of the file on
  size_t longest_read = 0;   // the most bytes one read of a file opened by its path asked for
  std::string once;          // the file of this path gives each byte past once_from one time: a read that goes back there answers ARMU_ERRNO_EIO
  size_t once_from = 0, once_read = 0;
  std::string failing;       // the read of the file of this path that failing_at counts, from 0, answers ARMU_ERRNO_EIO
  size_t failing_at = SIZE_MAX, failing_reads = 0;
  bool file_again = false;   // a read of a file opened by its path answers ARMU_ERRNO_EAGAIN, which a host must not do (host.h)
  // A path whose open, stat or fstat (of the descriptor opened on it) answers broken_error, which a test sets to a value that is no errno.
  std::string broken_open, broken_stat, broken_fstat;
  int32_t broken_error = 0;
  bool seek_fails = false;   // lseek answers ARMU_ERRNO_EIO
  bool seek_broken = false;  // lseek answers -5000, which is no errno
  bool read_broken = false;  // a read of a file answers -5000, which is no errno
  size_t read_cap = 0;       // when not 0, a read of a file returns at most this many bytes, as host.h lets a host that holds only part of a file
  std::function<void()> during_read;   // called by a read of a file after it filled the buffer, as guest code that runs meanwhile on another cpu
  std::function<void()> during_poll;   // called by each poll, as guest code that runs meanwhile on another cpu
  std::string err;
  std::string arriving;          // bytes that reach standard input during the next write to standard error
  armu_linux *notify = nullptr;   // the run to tell of them, if any
  bool reenter = false;          // the next write to standard error calls the layer on that run, as a host function must not: the answers are kept
  int32_t reentered_run = 0, reentered_connect = 0;
  std::function<int32_t(int32_t, const armu_host_ioctl_call &)> ioctl;   // the ioctl of a device of the host (linux/device.cpp); without it ENOTTY
  std::function<int32_t(int32_t, uint64_t, uint64_t, uint32_t)> mappable;   // may a device be mapped shared (linux/device_mapping.cpp); without it ENODEV
  void *outside = nullptr;       // the world outside the run that the stream functions of linux/sockets.cpp play
  void *datagrams = nullptr;     // the same for the datagram functions of linux/datagrams.cpp

  // A host that serves any path, as one with a real file system does: open, stat and readlink take a path with empty, "." or ".." components, or a
  // relative one, as the same path from the root without them, and record each path they are asked about, as given. A test of a check the layer
  // makes before it asks the host sees from `asked` that the host was never asked. Its open follows a link at the end of the path unless
  // ARMU_HOST_O_NOFOLLOW (ELOOP then), and its stat reports the identity of a file as fstat does, which host.h lets a host do.
  bool any_path = false;
  std::vector<std::string> asked;
  std::string served(const std::string &p) {
    if (!any_path) return p;
    asked.push_back(p);
    std::vector<std::string> parts;
    size_t at = 0;
    while (at <= p.size()) {
      const size_t end = std::min(p.find('/', at), p.size());
      const std::string c = p.substr(at, end - at);
      if (c == "..") { if (!parts.empty()) parts.pop_back(); }
      else if (!c.empty() && c != ".") parts.push_back(c);
      at = end + 1;
    }
    std::string out;
    for (const std::string &c : parts) out += "/" + c;
    return out.empty() ? "/" : out;
  }

  void add(const std::string &path, bool dir, std::string data = "") { files[path] = Node{dir, std::move(data), inos++}; }
  std::vector<std::string> children(const std::string &dir) const {
    std::vector<std::string> names;
    for (const auto &f : files) {
      const std::string prefix = dir == "/" ? "/" : dir + "/";
      if (f.first.size() > prefix.size() && f.first.compare(0, prefix.size(), prefix) == 0 && f.first.find('/', prefix.size()) == std::string::npos)
        names.push_back(f.first.substr(prefix.size()));
    }
    return names;
  }
  static void fill(const Node &n, armu_host_stat *s) {
    *s = {};
    s->ino = n.ino;
    s->file_identity = n.file_identity;   // by default this host allocates inode numbers in increasing order
    s->size = n.huge ? n.huge : n.data.size();
    s->atime_ns = s->mtime_ns = s->ctime_ns = n.time_ns;
    s->mode = n.link ? 0120777 : n.socket ? 0140755 : n.dir ? 040755 : n.exec ? 0100755 : 0100644;
    if (n.perm >= 0) s->mode = (s->mode & 0170000) | (uint32_t) n.perm;
    if (n.rdev) { s->mode = 020666; s->rdev = n.rdev; s->size = 0; }   // a character device
    s->nlink = n.links;
    s->uid = n.uid;
    s->gid = n.gid;
  }
};

inline Fake &fk(void *u) { return *(Fake *) u; }

const armu_host kTable = {
  sizeof(armu_host), 0,
  nullptr,
  [](void *u, int32_t fd, void *buf, size_t n) -> int32_t {
    Fake &f = fk(u);
    if (fd == 0 && f.in.empty() && f.in_open) return -ARMU_ERRNO_EAGAIN;
    if (fd == 0) { const size_t k = n < f.in.size() ? n : f.in.size(); memcpy(buf, f.in.data(), k); f.in.erase(0, k); return (int32_t) k; }
    if (f.file_again) return -ARMU_ERRNO_EAGAIN;
    if (f.read_broken) return -5000;
    if (f.fetch_first > 0) { f.fetch_first--; f.fetch_asked++; return ARMU_HOST_FETCH_FIRST; }
    Open &o = f.opens.at(fd);
    f.file_reads++;
    f.longest_read = std::max(f.longest_read, n);
    if (f.late.count(o.path) && o.pos >= f.late_from) { f.fetch_asked++; return ARMU_HOST_FETCH_FIRST; }
    if (f.lost.count(o.path)) return -ARMU_ERRNO_EIO;
    if (o.path == f.failing && f.failing_reads++ == f.failing_at) return -ARMU_ERRNO_EIO;
    if (o.path == f.once && o.pos >= f.once_from && o.pos < f.once_read) return -ARMU_ERRNO_EIO;
    const std::string &d = f.files.at(o.path).data;
    if (f.read_cap && n > f.read_cap) n = f.read_cap;
    const size_t k = o.pos < d.size() ? (n < d.size() - o.pos ? n : d.size() - o.pos) : 0;
    memcpy(buf, d.data() + o.pos, k);
    o.pos += k;
    if (o.path == f.once) f.once_read = std::max(f.once_read, o.pos);
    if (f.during_read) f.during_read();
    return (int32_t) k;
  },
  [](void *u, int32_t fd, const void *buf, size_t n) -> int32_t {
    Fake &f = fk(u);
    if (fd == 1 && f.out_broken) return -ARMU_ERRNO_EPIPE;
    if (fd == 1 && (f.out_full || f.out_room <= 0)) return -ARMU_ERRNO_EAGAIN;
    if (fd == 1) { f.out.append((const char *) buf, n); if (f.out_room != INT64_MAX) f.out_room -= (int64_t) n; return (int32_t) n; }
    if (fd == 2) {
      if (f.reenter) {
        armu_linux_outcome o = {};
        f.reenter = false;
        f.reentered_run = armu_linux_step(f.notify, 0, &o);
        f.reentered_connect = armu_linux_conn_open(f.notify, 8080);
      }
      if (!f.arriving.empty()) {
        f.in += f.arriving;
        f.arriving.clear();
        armu_linux_notify(f.notify);
      }
      if (f.err_full) return -ARMU_ERRNO_EAGAIN;
      f.err.append((const char *) buf, n);
      return (int32_t) n;
    }
    Open &o = f.opens.at(fd);
    if (f.late.count(o.path)) { f.fetch_asked++; return ARMU_HOST_FETCH_FIRST; }
    f.files.at(o.path).data.append((const char *) buf, n);
    return (int32_t) n;
  },
  [](void *u, int32_t fd, int64_t offset, int32_t whence) -> int64_t {
    Fake &f = fk(u);
    f.seeks++;
    if (f.seek_fails) return -ARMU_ERRNO_EIO;
    if (f.seek_broken) return -5000;
    Open &o = f.opens.at(fd);
    const int64_t from = whence == ARMU_HOST_SEEK_CUR ? (int64_t) o.pos : whence == ARMU_HOST_SEEK_END ? (int64_t) f.files.at(o.path).data.size() : 0;
    o.pos = (size_t) (from + offset);
    o.next_entry = 0;
    return from + offset;
  },
  [](void *u, int32_t fd) -> int32_t { fk(u).closed.push_back(fd); fk(u).opens.erase(fd); return 0; },
  [](void *u, const char *path, size_t len, uint32_t flags, uint32_t) -> int32_t {
    Fake &f = fk(u);
    std::string p = f.served(std::string(path, len));
    f.last_open_flags = flags;
    if (!f.broken_open.empty() && p == f.broken_open) return f.broken_error;
    auto it = f.files.find(p);
    for (int hops = 0; f.any_path && it != f.files.end() && it->second.link && hops < 8; hops++) {
      if (flags & ARMU_HOST_O_NOFOLLOW) return -ARMU_ERRNO_ELOOP;
      const std::string &target = it->second.data;
      p = f.served(!target.empty() && target[0] == '/' ? target : p.substr(0, p.rfind('/') + 1) + target);
      it = f.files.find(p);
    }
    if (it == f.files.end()) {
      if (!(flags & ARMU_HOST_O_CREAT)) return -ARMU_ERRNO_ENOENT;
      f.add(p, false);
    } else if (flags & ARMU_HOST_O_EXCL) return -ARMU_ERRNO_EEXIST;
    else if ((flags & ARMU_HOST_O_DIRECTORY) && !it->second.dir) return -ARMU_ERRNO_ENOTDIR;
    f.opens[f.next_fd] = Open{p};
    return f.next_fd++;
  },
  [](void *u, const char *path, size_t len, uint32_t flags, armu_host_stat *out) -> int32_t {
    Fake &f = fk(u);
    f.stats++;
    std::string p = f.served(std::string(path, len));
    if (!f.broken_stat.empty() && p == f.broken_stat) return f.broken_error;
    auto it = f.files.find(p);
    // Without ARMU_HOST_AT_SYMLINK_NOFOLLOW a link at the end is followed (a relative target from the directory of the link), and a link to nothing is not there.
    for (int hops = 0; it != f.files.end() && it->second.link && !(flags & ARMU_HOST_AT_SYMLINK_NOFOLLOW) && hops < 8; hops++) {
      const std::string &target = it->second.data;
      p = !target.empty() && target[0] == '/' ? target : p.substr(0, p.rfind('/') + 1) + target;
      it = f.files.find(p);
    }
    if (it == f.files.end()) return -ARMU_ERRNO_ENOENT;
    Fake::fill(it->second, out);
    if (!f.any_path) out->file_identity = 0;   // only fstat of an open file must report it (host.h)
    return 0;
  },
  [](void *u, int32_t fd, armu_host_stat *out) -> int32_t {
    Fake &f = fk(u);
    if (fd < 3) { *out = {}; out->mode = 010600; return 0; }
    if (!f.broken_fstat.empty() && f.opens.at(fd).path == f.broken_fstat) return f.broken_error;
    Fake::fill(f.files.at(f.opens.at(fd).path), out);
    return 0;
  },
  [](void *u, int32_t fd, void *buf, size_t n) -> int32_t {
    Fake &f = fk(u);
    Open &o = f.opens.at(fd);
    const std::vector<std::string> names = f.children(o.path);
    size_t used = 0;
    for (; o.next_entry < names.size(); o.next_entry++) {
      const std::string &name = names[o.next_entry];
      const Node &node = f.files.at(o.path == "/" ? "/" + name : o.path + "/" + name);
      const uint16_t len = (uint16_t) name.size();
      const uint8_t type = node.dir ? 4 : 8;
      if (used + 11 + len > n) return used ? (int32_t) used : -ARMU_ERRNO_EINVAL;
      memcpy((uint8_t *) buf + used, &node.ino, 8);
      memcpy((uint8_t *) buf + used + 8, &len, 2);
      ((uint8_t *) buf)[used + 10] = type;
      memcpy((uint8_t *) buf + used + 11, name.data(), len);
      used += 11 + len;
    }
    return (int32_t) used;
  },
  [](void *u, int32_t) -> int64_t { Fake &f = fk(u); const int64_t t = f.now_ns; f.now_ns += f.step_ns; return t; },
  [](void *, void *buf, size_t n) -> int32_t { memset(buf, 0xab, n); return 0; },
  [](void *u, const char *path, size_t len, uint32_t mode) -> int32_t {
    Fake &f = fk(u);
    const std::string p(path, len);
    if (f.files.count(p)) return -ARMU_ERRNO_EEXIST;
    if (!f.files.count(p.substr(0, p.rfind('/') ? p.rfind('/') : 1))) return -ARMU_ERRNO_ENOENT;
    f.last_mkdir_mode = mode;
    f.add(p, true);
    return 0;
  },
  [](void *u, const char *path, size_t len, uint32_t flags) -> int32_t {
    Fake &f = fk(u);
    const std::string p(path, len);
    const auto it = f.files.find(p);
    if (it == f.files.end()) return -ARMU_ERRNO_ENOENT;
    if (it->second.dir && !(flags & ARMU_HOST_AT_REMOVEDIR)) return -ARMU_ERRNO_EISDIR;
    if (!it->second.dir && (flags & ARMU_HOST_AT_REMOVEDIR)) return -ARMU_ERRNO_ENOTDIR;
    if (!f.children(p).empty()) return -ARMU_ERRNO_ENOTEMPTY;
    const uint64_t ino = it->second.ino;
    f.files.erase(it);
    for (auto &other : f.files) if (other.second.ino == ino) other.second.links--;   // the other names of the file count one name less
    return 0;
  },
  [](void *u, const char *from, size_t from_len, const char *to, size_t to_len) -> int32_t {
    Fake &f = fk(u);
    const auto it = f.files.find(std::string(from, from_len));
    if (it == f.files.end()) return -ARMU_ERRNO_ENOENT;
    const Node n = it->second;
    f.files.erase(it);
    f.files[std::string(to, to_len)] = n;
    return 0;
  },
  [](void *u, const char *path, size_t len, uint32_t, int64_t atime, int64_t mtime) -> int32_t {
    Fake &f = fk(u);
    if (!f.files.count(std::string(path, len))) return -ARMU_ERRNO_ENOENT;
    f.atime_ns = atime;
    f.mtime_ns = mtime;
    return 0;
  },
  [](void *u, const char *path, size_t len, void *buf, size_t n) -> int32_t {
    Fake &f = fk(u);
    f.readlinks++;
    const auto it = f.files.find(f.served(std::string(path, len)));
    if (it == f.files.end()) return -ARMU_ERRNO_ENOENT;
    if (!it->second.link) return -ARMU_ERRNO_EINVAL;
    const size_t k = it->second.data.size() < n ? it->second.data.size() : n;
    memcpy(buf, it->second.data.data(), k);
    return (int32_t) k;
  },
  [](void *u, int64_t ns) -> int32_t { if (fk(u).sleep_again) return -ARMU_ERRNO_EAGAIN; fk(u).slept_ns += ns; return 0; },
  [](void *u, const char *path, size_t len, uint32_t, uint32_t mode) -> int32_t {
    Fake &f = fk(u);
    const auto it = f.files.find(std::string(path, len));
    if (it == f.files.end()) return -ARMU_ERRNO_ENOENT;
    f.last_chmod_mode = mode;
    it->second.perm = (int32_t) mode;
    return 0;
  },
  [](void *u, int32_t fd, uint32_t mode) -> int32_t { fk(u).last_chmod_mode = mode; return fd < 3 ? -ARMU_ERRNO_EPERM : 0; },
  [](void *u, const char *path, size_t len, uint32_t, uint32_t uid, uint32_t gid) -> int32_t {
    Fake &f = fk(u);
    const auto it = f.files.find(std::string(path, len));
    if (it == f.files.end()) return -ARMU_ERRNO_ENOENT;
    f.last_uid = uid;
    f.last_gid = gid;
    if (uid != ARMU_HOST_ID_KEEP) it->second.uid = uid;
    if (gid != ARMU_HOST_ID_KEEP) it->second.gid = gid;
    return 0;
  },
  [](void *u, int32_t fd, uint32_t uid, uint32_t gid) -> int32_t {
    Fake &f = fk(u);
    f.last_uid = uid;
    f.last_gid = gid;
    const auto open = f.opens.find(fd);
    if (open != f.opens.end()) {
      Node &n = f.files.at(open->second.path);
      if (uid != ARMU_HOST_ID_KEEP) n.uid = uid;
      if (gid != ARMU_HOST_ID_KEEP) n.gid = gid;
    }
    return 0;
  },
  [](void *u, const char *target, size_t target_len, const char *path, size_t len) -> int32_t {
    Fake &f = fk(u);
    const std::string p(path, len);
    if (f.files.count(p)) return -ARMU_ERRNO_EEXIST;
    f.add(p, false, std::string(target, target_len));
    f.files[p].link = true;
    return 0;
  },
  [](void *u, const char *from, size_t from_len, const char *to, size_t to_len) -> int32_t {
    Fake &f = fk(u);
    const auto it = f.files.find(std::string(from, from_len));
    if (it == f.files.end()) return -ARMU_ERRNO_ENOENT;
    if (f.files.count(std::string(to, to_len))) return -ARMU_ERRNO_EEXIST;
    const uint64_t ino = it->second.ino;
    f.files[std::string(to, to_len)] = it->second;
    for (auto &other : f.files) if (other.second.ino == ino) other.second.links++;   // every name of the file counts the new one
    return 0;
  },
  [](void *u, int32_t fd, int64_t size) -> int32_t {
    Fake &f = fk(u);
    if (fd < 3) return -ARMU_ERRNO_EINVAL;
    if (size > 0 && f.late.count(f.opens.at(fd).path)) { f.fetch_asked++; return ARMU_HOST_FETCH_FIRST; }
    f.files.at(f.opens.at(fd).path).data.resize((size_t) size, '\0');
    return 0;
  },
  [](void *u, const char *path, size_t len, armu_host_statfs *out) -> int32_t {
    Fake &f = fk(u);
    if (!f.files.count(std::string(path, len))) return -ARMU_ERRNO_ENOENT;
    *out = {};
    out->type = 0x01021994; out->bsize = out->frsize = 4096; out->blocks = 100; out->bfree = out->bavail = 40; out->files = 10; out->ffree = 5; out->namelen = 255;
    return 0;
  },
  [](void *u, int32_t fd, uint32_t events) -> int32_t {
    Fake &f = fk(u);
    f.polls++;
    if (f.during_poll) f.during_poll();
    const bool waits = fd == 0 ? f.in.empty() && f.in_open : fd == 1 ? f.out_full : f.err_full;
    return (int32_t) (events & ~(waits ? (fd == 0 ? ARMU_HOST_POLL_IN : ARMU_HOST_POLL_OUT) : 0u));
  },
  nullptr, nullptr, nullptr,   // no streams: the tests of linux/sockets.cpp that have an outside fill connect, status and shutdown
  nullptr, nullptr, nullptr,   // no datagrams: the tests of linux/datagrams.cpp fill datagram, send and receive
  [](void *u, int32_t fd, const armu_host_ioctl_call *call) -> int32_t { Fake &f = fk(u); return f.ioctl ? f.ioctl(fd, *call) : -ARMU_ERRNO_ENOTTY; },
  [](void *u, int32_t fd, uint64_t offset, uint64_t len, uint32_t prot) -> int32_t { Fake &f = fk(u); return f.mappable ? f.mappable(fd, offset, len, prot) : -ARMU_ERRNO_ENODEV; },
  nullptr, nullptr, nullptr, nullptr,
};

// The assembler: just enough instructions to move values into registers and call the kernel.
struct Guest {
  std::vector<uint32_t> code;
  void mov(unsigned reg, uint64_t v) {
    code.push_back(0xd2800000u | (unsigned) (v & 0xffff) << 5 | reg);
    for (unsigned hw = 1; hw < 4; hw++)
      if (v >> (16 * hw) & 0xffff) code.push_back(0xf2800000u | hw << 21 | (unsigned) (v >> (16 * hw) & 0xffff) << 5 | reg);
  }
  // Calls system call nr and keeps the result in x(save), or discards it when save is 0.
  Guest &sys(uint64_t nr, std::initializer_list<uint64_t> args, unsigned save = 0) {
    unsigned r = 0;
    for (uint64_t a : args) mov(r++, a);
    mov(8, nr);
    code.push_back(0xd4000001u);                            // svc #0
    if (save) code.push_back(0xaa0003e0u | save);           // mov x(save), x0
    return *this;
  }
  Guest &finish() { return sys(NR_exit_group, {0}); }
  Guest &raw(std::initializer_list<uint32_t> words) { code.insert(code.end(), words); return *this; }
  uint64_t here() const { return 0x400078 + 4 * code.size(); }   // the address of the next instruction
  // fork, then a branch the parent takes: what follows runs in the child, up to parent(). The parent keeps the pid of the child in x(save).
  Guest &fork(unsigned save = 0, uint64_t flags = 17) {   // SIGCHLD
    sys(NR_clone, {flags, 0}, save);
    forks.push_back(code.size());
    code.push_back(0xb5000000u);    // cbnz x0, parent
    return *this;
  }
  Guest &parent() {
    const size_t from = forks.back();
    forks.pop_back();
    code[from] |= (uint32_t) (code.size() - from) << 5;
    return *this;
  }
  Guest &compute(uint64_t iterations) {
    mov(9, iterations);
    return raw({0xf1000529u, 0x54ffffe1u});   // subs x9, x9, #1; b.ne .-4
  }
  Guest &spin() { return raw({0x14000000u}); }   // b .
  std::vector<size_t> forks;
};

// A static ET_EXEC file with one PT_LOAD segment at 0x400000 of at least `least` bytes in memory: the code, then bss bytes of zeros, then zeros up to
// kBrk0. The entry point is 0x400078.
inline std::vector<uint8_t> elf_of(const std::vector<uint32_t> &code, uint64_t bss = 0, uint64_t least = kBrk0 - 0x400000) {
  uint8_t h[120] = {0x7f, 'E', 'L', 'F', 2, 1, 1};
  const auto put = [&](size_t at, uint64_t v, size_t n) { memcpy(h + at, &v, n); };
  put(16, 2, 2); put(18, 183, 2); put(20, 1, 4);   // ET_EXEC, EM_AARCH64, EV_CURRENT
  put(24, 0x400078, 8); put(32, 64, 8);            // e_entry, e_phoff
  put(52, 64, 2); put(54, 56, 2); put(56, 1, 2);   // e_ehsize, e_phentsize, e_phnum
  put(64, 1, 4); put(68, 7, 4);                    // PT_LOAD, PF_R | PF_W | PF_X
  put(80, 0x400000, 8); put(88, 0x400000, 8);      // p_vaddr, p_paddr
  const uint64_t size = 120 + code.size() * 4;
  put(96, size, 8); put(104, std::max(size + bss, least), 8); put(112, 0x1000, 8);
  std::vector<uint8_t> file(h, h + sizeof h);
  file.resize(size);
  memcpy(file.data() + 120, code.data(), code.size() * 4);
  return file;
}

// A configuration of a run with the table and the guest memory, every other member at its default.
inline armu_linux_config config_for(const armu_host *table, uint64_t memory_bytes = kMemSize) {
  armu_linux_config c = ARMU_LINUX_CONFIG_INIT;
  c.host = table;
  c.memory_bytes = memory_bytes;
  return c;
}

struct ProgramSource {
  std::vector<uint8_t> file;
  size_t reads = 0, fails_at = SIZE_MAX, longest = 0, outside = 0;
};
inline int32_t source_read(void *u, uint64_t offset, void *dst, size_t n) {
  ProgramSource &s = *(ProgramSource *) u;
  s.longest = std::max(s.longest, n);
  if (s.reads++ == s.fails_at) return ARMU_ERR_HOST;
  if (offset > s.file.size() || n > s.file.size() - offset) { s.outside++; return ARMU_ERR_ARG; }
  memcpy(dst, s.file.data() + offset, n);
  return ARMU_OK;
}

struct Proc {
  Fake host;
  armu_host table = kTable;
  armu_linux *p = nullptr;
  int32_t result = 0, status = -1;   // the kind and the code of the outcome of the last step
  armu_linux_outcome out = {};
  uint32_t first_touch_frames = 0;   // armu_linux_config.first_touch_frames of the run that start makes
  uint64_t direct_mmap = 0;
  uint32_t uid = 0;                  // armu_linux_config.uid
  uint32_t exact_budget = 0;         // armu_linux_config.exact_budget
  uint64_t hostcall_region_size = 0; // armu_linux_config.hostcall_region_size
  uint32_t host_devices = 0;         // armu_linux_config.host_devices

  Proc() { table.user = &host; }
  ~Proc() { armu_linux_free(p); }
  // Makes the process and loads the file as the program. Returns the result of armu_linux_exec.
  int32_t exec_file(const std::vector<uint8_t> &file, uint64_t mem_size = kMemSize) {
    make(mem_size);
    const char *argv[] = {"guest", nullptr};
    return armu_linux_exec(p, file.data(), file.size(), argv, argv + 1);
  }
  int32_t exec_source(ProgramSource &source, uint64_t mem_size = kMemSize) {
    make(mem_size);
    return exec_again(source);
  }
  int32_t exec_again(ProgramSource &source) {
    const char *argv[] = {"guest", nullptr};
    return armu_linux_exec_read(p, source.file.size(), source_read, &source, argv, argv + 1);
  }
  void make(uint64_t mem_size) {
    armu_linux_config cfg = config_for(&table, mem_size);
    cfg.uid = uid;
    cfg.first_touch_frames = first_touch_frames;
    cfg.exact_budget = exact_budget;
    cfg.direct_mmap = direct_mmap;
    cfg.hostcall_region_size = hostcall_region_size;
    cfg.host_devices = host_devices;
    REQUIRE_EQ(armu_linux_new(&cfg, &p), ARMU_OK);
  }
  void start(const Guest &g, uint64_t mem_size = kMemSize, uint64_t bss = 0, uint64_t least = kBrk0 - 0x400000) { REQUIRE_EQ(exec_file(elf_of(g.code, bss, least), mem_size), ARMU_OK); }
  void put(uint64_t addr, const void *data, size_t n) { REQUIRE_EQ(armu_mem_write(p->eng, addr, data, n), ARMU_OK); }
  void put_str(uint64_t addr, const char *s) { put(addr, s, strlen(s) + 1); }
  // One step: the outcome is out, and its kind is returned.
  int32_t step(uint64_t budget = 0) {
    REQUIRE_EQ(armu_linux_step(p, budget, &out), ARMU_OK);
    status = out.code;
    return result = (int32_t) out.kind;
  }
  void run() { step(); }
  int64_t x(unsigned r) const { return (int64_t) (r == 31 ? p->st->sp : p->st->x[r]); }  // register 31 is sp: x has 31 elements
  std::vector<uint8_t> get(uint64_t addr, size_t n) const {
    std::vector<uint8_t> v(n);
    REQUIRE_EQ(armu_mem_read(p->eng, addr, v.data(), n), ARMU_OK);
    return v;
  }
  uint64_t get64(uint64_t addr) const { uint64_t v; memcpy(&v, get(addr, 8).data(), 8); return v; }
  uint32_t get32(uint64_t addr) const { uint32_t v; memcpy(&v, get(addr, 4).data(), 4); return v; }
};

// The value of an entry of the auxiliary vector on the initial stack (it follows argc, argv and envp), or ~0 when the vector has no such entry.
inline uint64_t auxv(const Proc &g, uint64_t type) {
  uint64_t at = g.p->st->sp + 8;
  for (int vectors = 0; vectors < 2; at += 8) vectors += g.get64(at) == 0;   // past the null words that end argv and envp
  for (; g.get64(at) != 0; at += 16)
    if (g.get64(at) == type) return g.get64(at + 8);
  return ~0ull;
}

// Guest inputs that a careless port would turn into a trap or an overflow: each must come back as an errno or a named stop.
constexpr int64_t kEbadf = 9, kEnametoolong = 36, kErange = 34;
constexpr uint64_t kSmallMem = 16ull << 20;   // the memory of each process in the tests that fork
constexpr int64_t kEsrch = 3, kEintr = 4, kE2big = 7, kEnoexec = 8, kEchild = 10, kEagain = 11, kEacces = 13, kEspipe = 29, kEpipe = 32;
// The n bytes of guest memory at addr as a string that ends at the first NUL.
inline std::string text(const Proc &g, uint64_t addr, size_t n) {
  const std::vector<uint8_t> v = g.get(addr, n);
  return std::string((const char *) v.data(), strnlen((const char *) v.data(), n));
}
// Appends a handler that stores its first argument, the signal number, at kBuf + 0x300, and the restorer it returns through.
// Returns the kernel sigaction: handler, flags, restorer, mask.
inline std::vector<uint64_t> add_handler(Guest &c, uint64_t flags) {
  const uint64_t handler = c.here();
  c.mov(9, kBuf + 0x300);
  c.raw({0xf9000120u, 0xd65f03c0u});                       // str x0, [x9]; ret
  const uint64_t restorer = c.here();
  c.sys(NR_rt_sigreturn, {});
  return {handler, flags | 0x04000000, restorer, 0};       // SA_RESTORER
}
// A snapshot copies memory, not the host: the restored run has a host with no handle but the standard streams (here: the fake forgets its handles).
inline void forget_handles(Proc &g) {
  g.host.opens.clear();
  g.host.next_fd = 3;
}
// Runs until the guest reaches its spin at addr, stops it there as the budget of a slice does, and lets go of the spin so that it continues.
inline void stop_at_spin(Proc &g) {
  g.step(100000);
  CHECK_EQ(g.result, ARMU_LINUX_YIELD);
}
inline void leave_spin(Proc &g, uint64_t at) {
  const uint32_t nop = 0xd503201f;
  g.put(at, &nop, 4);
}
