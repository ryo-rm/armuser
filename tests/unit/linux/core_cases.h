// The cores the tests of starts from core files edit (core_hostile.cpp, core_paths.cpp) and the host of the runs they start.
#pragma once
#include "core_start.h"
#include "threads.h"

namespace core_start {

inline constexpr uint32_t kMovX0X23 = 0xaa1703e0u, kMovX1X23 = 0xaa1703e1u, kSvc = 0xd4000001u;
inline constexpr uint64_t kSet = kBuf + 0x100;

// The host of the runs of these tests: /f of 8 bytes, /g of two pages, and the directory /d.
inline void host_of(Proc &g) {
  g.host.add("/f", false, "ABCDEFGH");
  g.host.add("/g", false, std::string(8192, 'g'));
  g.host.add("/d", true);
}

// A core whose note ARMUSER has a record of every tag with an entry in each list: /f open for reading and /d as a directory, a pipe with a byte
// in it, /g mapped (a mapping with a name), 2 MiB mapped and touched (a lazy area and a lent page), SIGUSR1 pending for the process and SIGUSR2
// for the thread, both blocked, and the working directory /d. The program then exits with 0.
inline Guest rich_guest() {
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 20);
  c.sys(NR_openat, {kAtFdcwd, kPath2, 0x4000, 0}, 24);   // O_DIRECTORY
  c.sys(NR_pipe2, {kBuf, 0});
  c.mov(0, 6);   // the write end, after the descriptors 3 of /f and 4 of /d: 5 and 6 are the pipe
  c.mov(1, kPath);
  c.mov(2, 1);
  c.mov(8, NR_write);
  c.raw({kSvc});
  c.sys(NR_openat, {kAtFdcwd, kPath + 0x20, 0, 0}, 25);   // /g
  c.sys(NR_mmap, {0, 8192, 1, 2, 7, 0}, 19);
  c.sys(NR_mmap, {0, 2u << 20, 3, 0x22, ~0ull, 0}, 22);
  put64_at(c, 22, 0, 0x5a5a);
  put64(c, kSet, 1u << 9 | 1u << 11);
  c.sys(NR_rt_sigprocmask, {0, kSet, 0, 8});
  c.sys(NR_getpid, {}, 23);
  c.raw({kMovX0X23});
  c.mov(1, 10);
  c.mov(8, NR_kill);
  c.raw({kSvc});
  c.raw({kMovX0X23, kMovX1X23});
  c.mov(2, 12);
  c.mov(8, NR_tgkill);
  c.raw({kSvc});
  c.sys(NR_chdir, {kPath2});
  c.spin();
  c.sys(NR_exit_group, {0});
  return c;
}

inline Bytes rich_core() {
  const Guest c = rich_guest();
  Proc whole;
  host_of(whole);
  whole.start(c);
  whole.put_str(kPath, "/f");
  whole.put_str(kPath2, "/d");
  whole.put_str(kPath + 0x20, "/g");
  to_pause(whole, c);
  REQUIRE_EQ(whole.x(20), 3);
  REQUIRE_EQ(whole.x(24), 4);
  REQUIRE_EQ(whole.x(25), 7);
  return core_of(whole);
}

// A run of the host of these tests started from core.
struct Run : Started {
  Run() { host_of(g); }
};

// The index among the records of a tag of the first file record of a kind (0 to 3), and -1 for none.
inline int file_of_kind(const Bytes &d, uint32_t kind) {
  int n = 0;
  for (const Rec &r : records_of(d)) {
    if (r.tag != kTagFile) continue;
    if (core_reader::le(d, r.payload, 4) == kind) return n;
    n++;
  }
  return -1;
}

// A core of another kernel that maps the two pages of /g, both left out of the core (p_filesz 0); mapped is where.
inline Bytes foreign_core_of_two_pages(uint64_t *mapped) {
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 20);
  c.sys(NR_mmap, {0, 8192, 1, 2, 3, 0}, 19);
  c.spin();
  c.raw({ldr(21, 19, 4096)});   // ldr x21, [x19, #4096]: the second page
  c.raw({0xaa1503e0u});         // mov x0, x21
  c.mov(8, NR_exit_group);
  c.raw({kSvc});
  Proc whole;
  host_of(whole);
  whole.start(c);
  whole.put_str(kPath, "/g");
  to_pause(whole, c);
  *mapped = (uint64_t) whole.x(19);
  Bytes core = foreign(core_of(whole));
  const core_reader::Core parsed(core);
  REQUIRE(parsed.ok);
  const uint64_t phoff = core_reader::le(core, 32, 8);
  bool left_out = false;
  for (uint64_t i = 0; i < parsed.phnum; i++) {
    const uint64_t at = phoff + 56 * i;
    if (core_reader::le(core, at, 4) == 1 && core_reader::le(core, at + 16, 8) == *mapped) { put_le(core, at + 32, 0, 8); left_out = true; }
  }
  REQUIRE(left_out);
  return core;
}

// The core with the program header of its PT_LOAD segment at vaddr changed by edit (the header as 56 bytes of the file).
inline Bytes with_segment(const Bytes &core, uint64_t vaddr, const std::function<void(Bytes &, uint64_t)> &edit) {
  Bytes out = core;
  const core_reader::Core parsed(core);
  REQUIRE(parsed.ok);
  const uint64_t phoff = core_reader::le(core, 32, 8);
  for (uint64_t i = 0; i < parsed.phnum; i++) {
    const uint64_t at = phoff + 56 * i;
    if (core_reader::le(core, at, 4) == 1 && core_reader::le(core, at + 16, 8) == vaddr) {
      edit(out, at);
      return out;
    }
  }
  FAIL("no segment at ", vaddr);
  return out;
}
inline uint64_t last_load(const Bytes &core) {
  const core_reader::Core parsed(core);
  uint64_t v = 0;
  for (const core_reader::Segment &s : parsed.segments)
    if (s.type == 1) v = s.vaddr;
  return v;
}
inline uint64_t first_load(const Bytes &core) {
  const core_reader::Core parsed(core);
  for (const core_reader::Segment &s : parsed.segments)
    if (s.type == 1) return s.vaddr;
  return 0;
}

}  // namespace core_start
