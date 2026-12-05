// Tests of the handles (pidfd, memfd and flock; crates/linux/src/calls/processes.rs and handles_state.rs): what the oracle program handles.c cannot
// show, the stops by name and the limits. The tests use the host table, assembler and process fixture of linux_fixture.h.
#include "../linux_fixture.h"
#include "memory.h"
#include "report.h"

namespace {

constexpr uint64_t kHandleFirstPid = 100;   // the number of the initial process
constexpr int64_t kHandleNoSpace = 28;

// Runs the guest with a name for a memfd at kPath, and expects the stop with the message.
void handle_stops(const Guest &c, const char *message) {
  Proc g;
  g.start(c);
  g.put_str(kPath, "m");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(g.p)), message);
}

TEST_CASE("test_pidfd_flags_and_arguments_the_layer_does_not_keep_stop_by_name") {
  Guest thread;
  thread.sys(NR_pidfd_open, {kHandleFirstPid, 0x80}, 19).finish();   // PIDFD_THREAD
  handle_stops(thread, "unimplemented pidfd_open flags 0x80 (PIDFD_THREAD)");
  Guest group;
  group.sys(NR_pidfd_open, {kHandleFirstPid, 0}, 19).sys(NR_pidfd_send_signal, {3, 0, 0, 4}).finish();   // PIDFD_SIGNAL_PROCESS_GROUP
  handle_stops(group, "unimplemented pidfd_send_signal flags 0x4 (PIDFD_SIGNAL_PROCESS_GROUP)");
  Guest info;
  info.sys(NR_pidfd_open, {kHandleFirstPid, 0}, 19).sys(NR_pidfd_send_signal, {3, 10, kBuf, 0}).finish();
  handle_stops(info, "unimplemented pidfd_send_signal with a siginfo");
}

TEST_CASE("test_memfd_flags_for_sealing_and_huge_pages_stop_by_name") {
  const struct { uint64_t flags; const char *message; } cases[] = {
    {2, "unimplemented memfd_create flags 0x2 (MFD_ALLOW_SEALING)"},
    {4, "unimplemented memfd_create flags 0x4 (MFD_HUGETLB)"},
    {8, "unimplemented memfd_create flags 0x8 (MFD_NOEXEC_SEAL)"},
  };
  for (const auto &k : cases) {
    Guest c;
    c.sys(NR_memfd_create, {kPath, k.flags}, 19).finish();
    handle_stops(c, k.message);
  }
}

// The reason names the memory file whatever the protection: the mapping would have to follow the file, which other descriptors write.
TEST_CASE("test_a_shared_mapping_of_a_memfd_stops_by_name") {
  for (uint64_t prot : {1, 3}) {
    Guest c;
    c.sys(NR_memfd_create, {kPath, 1}, 19).sys(NR_mmap, {0, 0x1000, prot, 1, 3, 0}, 20).finish();   // MAP_SHARED
    handle_stops(c, "unimplemented mmap a shared mapping of a memory file");
  }
}

// The pages of a memfd are charged to the memory budget of the layer (the size of guest memory): a size set by ftruncate costs nothing until it is
// written, and the pages go back when the last descriptor closes.
TEST_CASE("test_the_pages_of_a_memfd_are_charged_to_the_budget_and_given_back_at_the_close") {
  Proc g;
  Guest c;
  const uint64_t chunk = 16ull << 20;
  c.sys(NR_memfd_create, {kPath, 1}, 19)                      // descriptor 3
      .sys(NR_ftruncate, {3, 1ull << 40}, 20)                 // no cost
      .sys(NR_pwrite64, {3, kBuf, chunk, 0}, 21)
      .sys(NR_pwrite64, {3, kBuf, chunk, 1ull << 30}, 22)
      .sys(NR_pwrite64, {3, kBuf, chunk, 2ull << 30}, 23)
      .sys(NR_pwrite64, {3, kBuf, chunk, 3ull << 30}, 24)     // the budget is used up
      .sys(NR_pwrite64, {3, kBuf, 4096, 4ull << 30}, 25)
      .sys(NR_ftruncate, {3, 0}, 26)                          // the pages go back
      .sys(NR_pwrite64, {3, kBuf, 4096, 4ull << 30}, 27)
      .sys(NR_close, {3}, 0)
      .sys(NR_memfd_create, {kPath, 1}, 28)
      .sys(NR_pwrite64, {3, kBuf, chunk, 0}, 29)
      .finish();
  g.start(c, kMemSize, kChunk);
  g.put_str(kPath, "m");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 3);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), (int64_t) chunk);
  CHECK_EQ(g.x(22), (int64_t) chunk);
  CHECK_EQ(g.x(23), (int64_t) chunk);
  CHECK_EQ(g.x(24), (int64_t) chunk);
  CHECK_EQ(g.x(25), -kHandleNoSpace);
  CHECK_EQ(g.x(26), 0);
  CHECK_EQ(g.x(27), 4096);
  CHECK_EQ(g.x(28), 3);
  CHECK_EQ(g.x(29), (int64_t) chunk);
}

}  // namespace

// A memfd is a regular file to a kernel, so the calls that need a file with an offset or a map on it work there. The layer has no path for them and says so.
TEST_CASE("test_calls_on_a_memfd_that_the_layer_does_not_serve_stop_by_name") {
  const struct { int nr; std::vector<uint64_t> args; const char *message; } cases[] = {
    {NR_sendfile, {1, 3, 0, 4}, "unimplemented sendfile of a memfd"},
    {NR_sendfile, {3, 0, 0, 4}, "unimplemented sendfile of a memfd"},
    {NR_copy_file_range, {3, 0, 1, 0, 4, 0}, "unimplemented copy_file_range of a memfd"},
    {NR_preadv, {3, kBuf, 1, 0}, "unimplemented preadv of a memfd"},
    {NR_pwritev, {3, kBuf, 1, 0}, "unimplemented pwritev of a memfd"},
    {NR_preadv2, {3, kBuf, 1, 0, 0, 0}, "unimplemented preadv2 of a memfd"},
    {NR_pwritev2, {3, kBuf, 1, 0, 0, 0}, "unimplemented pwritev2 of a memfd"},
  };
  for (const auto &k : cases) {
    Guest c;
    c.sys(NR_memfd_create, {kPath, 1}, 19);
    unsigned r = 0;
    for (uint64_t a : k.args) c.mov(r++, a);
    c.mov(8, k.nr);
    c.code.push_back(0xd4000001u);                          // svc #0
    c.finish();
    handle_stops(c, k.message);
  }
}

// A private mapping of a memfd is a copy of the file's pages whatever its protection: one made without access is no reservation (linux.h, "Memory
// report"), so it holds its pages from the start, the pages of the block at its address that held a lazy area move away, and what mprotect opens
// reads as the file.
TEST_CASE("test_a_mapping_of_a_memfd_made_without_access_holds_the_bytes_of_the_file") {
  Proc g;
  constexpr uint64_t kBase = 0x1000000, kArea = 16 * kMiB;
  Guest c;
  c.sys(NR_brk, {kBase - kPage});
  c.sys(NR_mmap, {0, kArea, 3, 0x22, ~0ull, 0});
  touch_pages(c, kLazyHi - kArea, kArea / kPage);          // the pages from the break up hold the lazy area
  c.sys(NR_memfd_create, {kPath, 1}, 19)                   // descriptor 3
      .sys(NR_write, {3, kBuf, 64}, 20)
      .sys(NR_mmap, {kBase, kPage, 0, 0x12, 3, 0}, 21)     // PROT_NONE, MAP_PRIVATE | MAP_FIXED
      .sys(NR_mprotect, {kBase, kPage, 1}, 22)
      .sys(NR_write, {1, kBase, 64}, 23)
      .finish();
  g.start(c);
  g.put_str(kPath, "m");
  const std::string bytes = "the sixty-four bytes that the memory file holds at its beginning";
  g.put(kBuf, bytes.data(), 64);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), 64);
  CHECK_EQ(g.x(21), kBase);
  CHECK_EQ(g.x(22), 0);
  CHECK_EQ(g.x(23), 64);
  CHECK_EQ(std::string(g.host.out.c_str()), bytes.c_str());
  CHECK_EQ(damaged_pages(g, kArea), 0);
  CHECK_EQ(at(mappings_of(g.p, 0), kBase).m.rss_bytes, kPage);
}
