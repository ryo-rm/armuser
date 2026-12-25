// Shared mappings of a file of the host (linux.h, "Shared files"): what mappings, processes and the file calls see of each other, and when the bytes
// reach the host. The host of these tests writes at the position of the descriptor and counts the writes to each file.
#include "memory.h"
#include "page_source.h"

namespace {
constexpr uint64_t kShared = 1, kPrivate = 2, kAt = kLazyHi - 2 * kPage, kWord = kBuf + 64, kAtCwd = ~99ull;
constexpr uint64_t kORdwr = 2, kOTrunc = 01000, kMsSync = 4;
constexpr int64_t kBadAddress = 14, kNoAccess = 13;
constexpr uint32_t kSigsegv = 11, kSigbus = 7;

std::map<std::string, int> file_writes;
bool write_refused = false;
int32_t write_at(void *u, int32_t fd, const void *buf, size_t n) {
  Fake &f = fk(u);
  if (fd < 3) return kTable.write(u, fd, buf, n);
  if (write_refused) return -ARMU_ERRNO_ENOSPC;
  Open &o = f.opens.at(fd);
  std::string &d = f.files.at(o.path).data;
  if (d.size() < o.pos + n) d.resize(o.pos + n);
  d.replace(o.pos, n, (const char *) buf, n);
  o.pos += n;
  file_writes[o.path]++;
  return (int32_t) n;
}

int32_t open_truncating(void *u, const char *path, size_t len, uint32_t flags, uint32_t mode) {
  const int32_t fd = kTable.open(u, path, len, flags, mode);
  if (fd >= 0 && (flags & ARMU_HOST_O_TRUNC)) fk(u).files.at(fk(u).opens.at(fd).path).data.clear();
  return fd;
}

// A run with /data of `size` bytes of 'a'. The word at kWord is "Z".
struct File {
  Proc g;
  Store s;
  explicit File(size_t size = 2 * kPage) {
    file_writes.clear();
    write_refused = false;
    g.table.write = write_at;
    g.table.open = open_truncating;
    g.host.add("/data", false, std::string(size, 'a'));
  }
  void start(const Guest &c, bool framed) {
    g.start(c, kSmallMem);
    g.put_str(kPath, "/data");
    g.put(kWord, "Z", 1);
    if (framed) {
      s.fill(g.p);
      REQUIRE_EQ(armu_linux_set_page_source(g.p, Store::give, &s), ARMU_OK);
    }
  }
  void run(const Guest &c, bool framed) {
    start(c, framed);
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  }
  const std::string &data() { return g.host.files.at("/data").data; }
  int writes() { return file_writes["/data"]; }
};

// openat of /data, which is descriptor 3 in a new run.
void open_data(Guest &c, uint64_t flags = kORdwr) { c.sys(NR_openat, {kAtCwd, kPath, flags, 0}); }
void map_data(Guest &c, uint64_t prot = 3, uint64_t fd = 3, uint64_t len = 2 * kPage) { c.sys(NR_mmap, {0, len, prot, kShared, fd, 0}); }
void msync_data(Guest &c, unsigned save = 0) { c.sys(NR_msync, {kAt, 2 * kPage, kMsSync}, save); }
void wait_child(Guest &c, uint64_t status = 0) { c.sys(NR_wait4, {~0ull, status, 0, 0}); }
// Writes the byte at addr to standard output.
void say_byte(Guest &c, uint64_t addr) { c.sys(NR_write, {1, addr, 1}); }
}  // namespace

TEST_CASE("test_msync_writes_a_stored_page_to_the_file_once") {
  for (const bool framed : {false, true}) {
    File f;
    Guest c;
    open_data(c);
    map_data(c);
    poke(c, kAt + 1, 0x31);
    msync_data(c, 19);
    msync_data(c);
    c.finish();
    f.run(c, framed);
    CHECK_EQ(f.g.x(19), 0);
    CHECK_EQ(f.writes(), 1);
    CHECK_EQ(f.data().substr(0, 3), "a1a");
    CHECK_EQ(f.data().size(), 2 * kPage);
  }
}

TEST_CASE("test_a_store_after_msync_is_written_again") {
  File f;
  Guest c;
  open_data(c);
  map_data(c);
  poke(c, kAt, 0x31);
  msync_data(c);
  poke(c, kAt + 1, 0x32);
  msync_data(c);
  c.finish();
  f.run(c, false);
  CHECK_EQ(f.writes(), 2);
  CHECK_EQ(f.data().substr(0, 2), "12");
}

TEST_CASE("test_munmap_exit_and_fsync_write_a_stored_page_once") {
  for (const uint64_t call : {(uint64_t) NR_munmap, (uint64_t) NR_exit_group, (uint64_t) NR_fsync, (uint64_t) NR_fdatasync}) {
    for (const bool framed : {false, true}) {
      File f;
      Guest c;
      open_data(c);
      map_data(c);
      poke(c, kAt + kPage, 0x33);
      if (call == NR_munmap) c.sys(NR_munmap, {kAt, 2 * kPage});
      if (call == NR_fsync || call == NR_fdatasync) c.sys(call, {3}, 19);
      c.finish();
      f.run(c, framed);
      CAPTURE(call);
      CHECK_EQ(f.writes(), 1);
      CHECK_EQ(f.data()[kPage], '3');
    }
  }
}

TEST_CASE("test_freeing_a_run_writes_its_stored_pages") {
  File f;
  Guest c;
  open_data(c);
  map_data(c);
  poke(c, kAt, 0x34);
  c.spin();
  f.start(c, false);
  f.g.step(1 << 20);
  CHECK_EQ(f.g.result, ARMU_LINUX_YIELD);
  CHECK_EQ(f.writes(), 0);
  armu_linux_free(f.g.p);
  f.g.p = nullptr;
  CHECK_EQ(f.writes(), 1);
  CHECK_EQ(f.data()[0], '4');
}

TEST_CASE("test_reads_of_the_file_see_stores_without_msync") {
  for (const bool framed : {false, true}) {
    File f;
    Guest c;
    open_data(c);
    open_data(c, 0);
    map_data(c);
    poke(c, kAt, 0x35);
    c.sys(NR_pread64, {4, kBuf, 1, 0});
    say_byte(c, kBuf);
    poke(c, kAt, 0x36);
    c.sys(NR_read, {4, kBuf, 1});
    say_byte(c, kBuf);
    poke(c, kAt, 0x37);
    c.sys(NR_mmap, {0, kPage, 1, kPrivate, 4, 0}, 19);
    c.mov(9, kBuf);
    c.raw({0x39400269u});   // ldrb w9, [x19]
    c.mov(10, kBuf);
    c.raw({0x39000149u});        // strb w9, [x10]
    say_byte(c, kBuf);
    c.finish();
    f.run(c, framed);
    CHECK_EQ(f.g.host.out, "567");
  }
}

TEST_CASE("test_a_write_to_the_file_shows_in_its_mappings") {
  for (const bool framed : {false, true}) {
    for (const uint64_t prot : {1ull, 3ull}) {
      File f;
      Guest c;
      open_data(c);
      map_data(c, prot);
      say_byte(c, kAt + 5);
      say_byte(c, kAt + kPage);
      c.sys(NR_pwrite64, {3, kWord, 1, 5});
      c.sys(NR_pwrite64, {3, kWord, 1, kPage});
      say_byte(c, kAt + 5);
      say_byte(c, kAt + kPage);
      c.finish();
      f.run(c, framed);
      CHECK_EQ(f.g.host.out, "aaZZ");
      CHECK_EQ(f.writes(), 2);
    }
  }
}

TEST_CASE("test_a_write_to_a_stored_page_keeps_both") {
  File f;
  Guest c;
  open_data(c);
  map_data(c);
  poke(c, kAt + 1, 0x31);
  c.sys(NR_pwrite64, {3, kWord, 1, 5});
  msync_data(c);
  c.finish();
  f.run(c, false);
  CHECK_EQ(f.data().substr(0, 7), "a1aaaZa");
}

TEST_CASE("test_a_forked_child_shares_a_mapping_of_a_file") {
  for (const bool framed : {false, true}) {
    File f;
    Guest c;
    open_data(c);
    map_data(c);
    c.fork();
    poke(c, kAt, 0x38);
    c.finish().parent();
    wait_child(c);
    say_byte(c, kAt);
    c.finish();
    f.run(c, framed);
    CHECK_EQ(f.g.host.out, "8");
    CHECK_EQ(f.writes(), 1);
    CHECK_EQ(f.data()[0], '8');
  }
}

TEST_CASE("test_two_descriptors_of_one_file_map_the_same_bytes") {
  File f;
  Guest c;
  open_data(c, 0);
  open_data(c);
  map_data(c, 1, 3, kPage);
  map_data(c, 3, 4, kPage);
  poke(c, kAt, 0x39);
  say_byte(c, kAt + kPage);
  c.finish();
  f.run(c, false);
  CHECK_EQ(f.g.host.out, "9");
  CHECK_EQ(f.data()[0], '9');
}

TEST_CASE("test_ftruncate_below_a_mapped_page_is_sigbus_there") {
  for (const bool framed : {false, true}) {
    File f;
    Guest c;
    open_data(c);
    map_data(c);
    poke(c, kAt + kPage, 0x31);
    poke(c, kAt + 200, 0x32);
    c.sys(NR_ftruncate, {3, 100});
    c.fork();
    peek(c, kAt + kPage, 20);
    c.finish().parent();
    wait_child(c, kBuf + 8);
    c.sys(NR_ftruncate, {3, 2 * kPage});
    peek(c, kAt + 200, 19);
    peek(c, kAt + kPage, 21);
    c.finish();
    f.run(c, framed);
    CHECK_EQ(f.g.get32(kBuf + 8), kSigbus);
    CHECK_EQ(f.g.x(19), 0);
    CHECK_EQ(f.g.x(21), 0);
    CHECK_EQ(f.data()[200], '\0');
    CHECK_EQ(f.data()[kPage], '\0');
    CHECK_EQ(f.data().size(), 2 * kPage);
  }
}

TEST_CASE("test_a_store_past_the_end_of_the_file_does_not_reach_it") {
  File f(100);
  Guest c;
  open_data(c);
  map_data(c);
  poke(c, kAt + 1, 0x31);
  poke(c, kAt + 200, 0x32);
  msync_data(c);
  c.fork();
  peek(c, kAt + kPage, 20);
  c.finish().parent();
  wait_child(c, kBuf + 8);
  c.finish();
  f.run(c, false);
  CHECK_EQ(f.g.get32(kBuf + 8), kSigbus);
  CHECK_EQ(f.data().size(), 100);
  CHECK_EQ(f.data()[1], '1');
}

TEST_CASE("test_o_trunc_of_a_mapped_file_empties_its_mappings") {
  File f;
  Guest c;
  open_data(c);
  map_data(c);
  poke(c, kAt, 0x31);
  open_data(c, kORdwr | kOTrunc);
  c.fork();
  peek(c, kAt, 20);
  c.finish().parent();
  wait_child(c, kBuf + 8);
  c.finish();
  f.run(c, false);
  CHECK_EQ(f.g.get32(kBuf + 8), kSigbus);
  CHECK_EQ(f.data(), "");
}

TEST_CASE("test_a_store_through_a_mapping_without_prot_write_is_sigsegv") {
  for (const bool framed : {false, true}) {
    File f;
    Guest c;
    open_data(c);
    map_data(c, 1);
    c.fork();
    poke(c, kAt, 0x31);
    c.finish().parent();
    wait_child(c, kBuf + 8);
    c.sys(NR_read, {0, kAt, 4}, 19);
    c.finish();
    f.g.host.in = "text";
    f.run(c, framed);
    CHECK_EQ(f.g.get32(kBuf + 8), kSigsegv);
    CHECK_EQ(f.g.x(19), -kBadAddress);
    CHECK_EQ(f.g.host.in, "text");
    CHECK_EQ(f.writes(), 0);
    CHECK_EQ(f.data()[0], 'a');
  }
}

TEST_CASE("test_mprotect_opens_a_mapping_for_stores_as_far_as_its_descriptor_allows") {
  File f;
  Guest c;
  open_data(c, 0);
  open_data(c);
  map_data(c, 1, 3, kPage);
  map_data(c, 1, 4, kPage);
  c.sys(NR_mprotect, {kAt + kPage, kPage, 3}, 19);
  c.sys(NR_mprotect, {kAt, kPage, 3}, 20);
  peek(c, kAt, 21);
  poke(c, kAt, 0x31);
  c.sys(NR_mprotect, {kAt, kPage, 1});
  c.fork();
  poke(c, kAt, 0x32);
  c.finish().parent();
  wait_child(c, kBuf + 8);
  c.finish();
  f.run(c, false);
  CHECK_EQ(f.g.x(19), -kNoAccess);
  CHECK_EQ(f.g.x(20), 0);
  CHECK_EQ(f.g.get32(kBuf + 8), kSigsegv);
  CHECK_EQ(f.data()[0], '1');
}

TEST_CASE("test_a_grown_shared_mapping_of_a_file_shows_the_next_pages") {
  File f;
  Guest c;
  open_data(c);
  map_data(c, 3, 3, kPage);
  c.sys(NR_mremap, {kAt + kPage, kPage, 2 * kPage, 1}, 19);
  c.raw({0x91400669u, 0x5280062au, 0x3900012au});   // add x9, x19, #0x1000; mov w10, #0x31; strb w10, [x9]
  c.finish();
  f.run(c, false);
  CHECK_EQ(f.data()[kPage], '1');
}

TEST_CASE("test_code_written_to_the_file_runs_anew_through_its_mapping") {
  File f;
  Guest c;
  open_data(c);
  map_data(c, 7);
  const auto call = [&](unsigned save) {
    c.mov(9, kAt);
    c.raw({0xd63f0120u, 0xaa0003e0u | save});   // blr x9; mov x(save), x0
  };
  const auto put_code = [&](uint32_t mov) {
    c.mov(9, kBuf);
    c.mov(10, (0xd65f03c0ull << 32) | mov);
    c.raw({0xf900012au});   // str x10, [x9]
    c.sys(NR_pwrite64, {3, kBuf, 8, 0});
  };
  put_code(0x52800020u);   // mov w0, #1
  call(19);
  put_code(0x52800040u);   // mov w0, #2
  call(20);
  c.finish();
  f.run(c, false);
  CHECK_EQ(f.g.x(19), 1);
  CHECK_EQ(f.g.x(20), 2);
}

namespace {
constexpr uint64_t kOAppend = 02000, kTwinPath = kBuf + 128;

// /data2, 'b' all through, with the inode number of /data.
void add_twin(File &f, uint64_t ino, uint64_t identity) {
  f.g.host.add("/data2", false, std::string(2 * kPage, 'b'));
  for (const char *path : {"/data", "/data2"}) {
    Node &n = f.g.host.files.at(path);
    n.ino = ino;
    n.file_identity = identity;
  }
}
void check_stop(const Proc &g, uint32_t reason, const char *part) {
  REQUIRE_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(g.out.reason, reason);
  CHECK_NE(std::string(armu_linux_message(g.p)).find(part), std::string::npos);
}

// A host that has the file from kFar on only once it was asked for.
constexpr uint64_t kFar = 16 * kPage;
bool far_at_hand = false;
int32_t read_far(void *u, int32_t fd, void *buf, size_t n) {
  if (fd >= 3 && !far_at_hand && fk(u).opens.at(fd).pos >= kFar) return ARMU_HOST_FETCH_FIRST;
  return kTable.read(u, fd, buf, n);
}

// The opens of the host that succeed; one more has no name to open.
int opens_left = 0;
int32_t open_counted(void *u, const char *path, size_t len, uint32_t flags, uint32_t mode) {
  if (opens_left == 0) return -ARMU_ERRNO_ENOENT;
  opens_left--;
  return kTable.open(u, path, len, flags, mode);
}
}  // namespace

TEST_CASE("test_files_the_host_does_not_tell_apart_are_copies") {
  for (const auto &[ino, identity] : {std::pair<uint64_t, uint64_t>{7, 0}, {0, UINT64_MAX}}) {
    CAPTURE(ino);
    File f;
    add_twin(f, ino, identity);
    Guest c;
    open_data(c, 0);
    c.sys(NR_openat, {kAtCwd, kTwinPath, 0, 0});
    c.sys(NR_mmap, {0, kPage, 1, kShared, 3, 0}, 19);
    c.sys(NR_mmap, {0, kPage, 1, kShared, 4, 0}, 20);
    c.raw({0x39400269u});   // ldrb w9, [x19]
    c.mov(10, kBuf);
    c.raw({0x39000149u, 0x39400289u});   // strb w9, [x10]; ldrb w9, [x20]
    c.mov(10, kBuf + 1);
    c.raw({0x39000149u});   // strb w9, [x10]
    c.sys(NR_write, {1, kBuf, 2});
    c.finish();
    f.start(c, false);
    f.g.put_str(kTwinPath, "/data2");
    f.g.run();
    CHECK_EQ(f.g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(f.g.host.out, "ab");
  }
}

TEST_CASE("test_a_writable_mapping_of_a_file_the_host_does_not_name_stops") {
  for (const auto &[ino, identity] : {std::pair<uint64_t, uint64_t>{7, 0}, {0, UINT64_MAX}}) {
    CAPTURE(ino);
    File f;
    add_twin(f, ino, identity);
    Guest c;
    open_data(c);
    map_data(c);
    c.finish();
    f.start(c, false);
    f.g.run();
    check_stop(f.g, ARMU_STOP_UNIMPLEMENTED, "a shared mapping of a file that can be written");
  }
}

TEST_CASE("test_a_write_back_refused_at_the_end_of_the_run_stops_it") {
  for (const bool killed : {false, true}) {
    CAPTURE(killed);
    File f;
    Guest c;
    open_data(c);
    map_data(c);
    poke(c, kAt, 0x31);
    if (killed) peek(c, 0, 19);
    c.finish();
    f.start(c, false);
    write_refused = true;
    f.g.run();
    check_stop(f.g, ARMU_STOP_HOST, "a write back of a shared mapping");
  }
}

TEST_CASE("test_a_call_on_a_page_the_host_has_to_fetch_is_made_again") {
  for (const uint64_t call : {(uint64_t) NR_write, (uint64_t) NR_read, (uint64_t) NR_getrandom}) {
    for (const bool framed : {false, true}) {
      CAPTURE(call);
      CAPTURE(framed);
      File f(17 * kPage);
      f.g.table.read = read_far;
      far_at_hand = false;
      Guest c;
      open_data(c);
      c.sys(NR_mmap, {0, 17 * kPage, 3, kShared, 3, 0}, 19);
      c.raw({0x91404274u});   // add x20, x19, #0x10000
      if (call == NR_getrandom) {
        c.raw({0xaa1403e0u});   // mov x0, x20
        c.mov(1, 1);
        c.mov(2, 0);
      } else {
        c.mov(0, call == NR_write ? 1 : 0);
        c.raw({0xaa1403e1u});   // mov x1, x20
        c.mov(2, 1);
      }
      c.mov(8, call);
      c.raw({0xd4000001u, 0xaa0003f5u});   // svc #0; mov x21, x0
      c.finish();
      f.g.host.in = "i";
      f.start(c, framed);
      f.g.run();
      REQUIRE_EQ(f.g.result, ARMU_LINUX_FETCH);
      far_at_hand = true;
      f.g.run();
      CHECK_EQ(f.g.result, ARMU_LINUX_EXIT);
      CHECK_EQ(f.g.x(21), 1);
      if (call == NR_write) CHECK_EQ(f.g.host.out, "a");
    }
  }
}

TEST_CASE("test_a_page_of_a_file_that_a_restore_cannot_open_stops_the_run") {
  for (const bool stored : {false, true}) {
    CAPTURE(stored);
    File f;
    Guest c;
    open_data(c);
    map_data(c, stored ? 3 : 1);
    if (stored) poke(c, kAt, 0x31);
    const uint64_t at = c.here();
    c.spin();
    if (!stored) peek(c, kAt, 19);
    c.finish();
    f.start(c, false);
    stop_at_spin(f.g);
    forget_handles(f.g);
    f.g.host.files.at("/data").file_identity = 0;
    REQUIRE_EQ(armu_linux_after_restore(f.g.p), ARMU_OK);
    leave_spin(f.g, at);
    f.g.run();
    check_stop(f.g, ARMU_STOP_UNIMPLEMENTED, "persistent host file identity");
  }
}

TEST_CASE("test_a_mapping_without_prot_write_of_an_appending_descriptor_needs_no_name") {
  File f;
  f.g.table.open = open_counted;
  opens_left = 1;
  Guest c;
  open_data(c, kORdwr | kOAppend);
  map_data(c, 1);
  say_byte(c, kAt);
  c.sys(NR_mprotect, {kAt, kPage, 3});
  c.finish();
  f.start(c, false);
  f.g.run();
  CHECK_EQ(f.g.host.out, "a");
  check_stop(f.g, ARMU_STOP_UNIMPLEMENTED, "PROT_WRITE over a shared mapping of a file");
}

TEST_CASE("test_an_appending_descriptor_joins_a_file_that_is_written_through_another") {
  for (const bool writer_first : {false, true}) {
    CAPTURE(writer_first);
    File f;
    f.g.table.open = open_counted;
    opens_left = 2;
    Guest c;
    open_data(c);
    open_data(c, kORdwr | kOAppend);
    map_data(c, writer_first ? 3 : 1, writer_first ? 3 : 4);
    map_data(c, writer_first ? 1 : 3, writer_first ? 4 : 3);
    poke(c, writer_first ? kAt : kAt - 2 * kPage, 0x31);
    c.finish();
    f.start(c, false);
    f.g.run();
    CHECK_EQ(f.g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(f.data().substr(0, 2), "1a");
    CHECK_EQ(f.data().size(), 2 * kPage);
  }
}

TEST_CASE("test_a_robust_lock_in_a_file_is_marked_when_the_run_ends") {
  File f;
  Guest c;
  open_data(c);
  map_data(c);
  c.sys(NR_set_robust_list, {kBuf, 24});
  c.mov(10, kBuf);
  c.mov(9, kAt);
  c.raw({0xf900012au});   // str x10, [x9]
  constexpr uint64_t kRunPid = 100;
  c.mov(10, kRunPid);
  c.mov(9, kAt + 8);
  c.raw({0xb900012au});   // str w10, [x9]
  c.finish();
  f.start(c, false);
  const uint64_t head[3] = {kAt, 8, 0};
  f.g.put(kBuf, head, sizeof head);
  f.g.run();
  CHECK_EQ(f.g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(f.data().substr(8, 4), std::string("\0\0\0\x40", 4));
}

namespace {
// A store that has every page but one, which is never at hand.
struct AllBut {
  Store *store;
  uint32_t missing;
  static int32_t give(void *user, uint32_t block, uint32_t page, uint32_t count, void *dst) {
    AllBut &s = *(AllBut *) user;
    if (page <= s.missing && s.missing < page + count) return ARMU_HOST_FETCH_FIRST;
    return Store::give(s.store, block, page, count, dst);
  }
};
}  // namespace

// The layer ends the first process for lack of memory. The mark in a shared file needs the head of the robust list: where its page is not at
// hand the run stops and says so.
TEST_CASE("test_the_end_of_the_first_process_for_lack_of_memory_needs_its_robust_list_at_hand") {
  constexpr uint64_t kHead = kData, kEntry = kData + 64, kRunPid = 100, kArea = 64 * kMiB;
  for (const bool at_hand : {true, false}) {
    CAPTURE(at_hand);
    File f;
    Guest c;
    open_data(c);
    map_data(c);
    c.spin().sys(NR_set_robust_list, {kHead, 24});
    c.mov(10, kRunPid);
    c.mov(9, kAt + 8);
    c.raw({0xb900012au});   // str w10, [x9]
    c.sys(NR_mmap, {0, kArea, 3, 0x22, ~0ull, 0});
    touch_pages(c, kAt - kArea, 0);
    c.finish();
    f.g.start(c, kSmallMem, 0, kImage);
    f.g.put_str(kPath, "/data");
    const uint64_t head[3] = {kEntry, kAt + 8 - kEntry, 0};
    f.g.put(kHead, head, sizeof head);
    f.g.put(kEntry, &kHead, sizeof kHead);
    to_pause(f.g, c);
    f.s.fill(f.g.p);
    AllBut source{&f.s, at_hand ? ~0u : (uint32_t) ((kHead - armu::lnx::kGuestLo) / kPage)};
    REQUIRE_EQ(armu_linux_set_page_source(f.g.p, AllBut::give, &source), ARMU_OK);
    resume(f.g);
    f.g.run();
    if (at_hand) {
      CHECK_EQ(f.g.result, ARMU_LINUX_SIGNAL);
      CHECK_EQ(f.data().substr(8, 4), std::string("\0\0\0\x40", 4));
    } else {
      CHECK_EQ(f.g.result, ARMU_LINUX_STOP);
      CHECK_EQ(f.g.out.reason, ARMU_STOP_UNIMPLEMENTED);
      CHECK_EQ(std::string(armu_linux_message(f.g.p)), "the end of a process whose robust list is not at hand (linux.h, \"Fetch\")");
    }
  }
}
