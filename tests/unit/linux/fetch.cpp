// Tests of contents that are not at hand (include/armuser/linux.h, "Fetch"; host.h, "Fetch first"). It uses the store of page_source.h. Each program
// runs twice after the change to a page source: once on a store that holds every page, and once on a store that has nothing at hand until the
// embedder of the test fetched what armu_linux_fetch_requests listed. The second run must end as the first: the same output, the same registers, the
// same exit, with no system call made twice or by halves.
#include "../linux_fixture.h"
#include "dynamic.h"
#include "memory.h"
#include "page_source.h"

namespace {

// Where the programs of this file keep their data: bss above the stacks of the threads (kStacks) and below the alternate stack (kAlt).
constexpr uint64_t kD = 0xa40000;

// A store whose pages are not at hand until a round brought them: the page source answers ARMU_HOST_FETCH_FIRST for a range with a page it does not
// have, and the layer lists the range.
struct Late {
  Store store;
  bool everything = false;          // the store of an embedder in memory: every page at hand
  std::set<uint64_t> at_hand;       // block << 32 | page
  uint64_t asked_late = 0;          // answers of ARMU_HOST_FETCH_FIRST
  int32_t lost = 0;                 // what the source answers for a page that is not at hand, in place of ARMU_HOST_FETCH_FIRST, when not 0

  static int32_t give(void *user, uint32_t block, uint32_t page, uint32_t count, void *dst) {
    Late &s = *(Late *) user;
    for (uint32_t i = 0; i < count && !s.everything; i++) {
      if (s.at_hand.count((uint64_t) block << 32 | (page + i))) continue;
      s.asked_late++;
      return s.lost != 0 ? s.lost : ARMU_HOST_FETCH_FIRST;
    }
    return Store::give(&s.store, block, page, count, dst);
  }
};

// How the embedder of a test answers a return of ARMU_LINUX_FETCH.
enum class Embedder {
  All,        // fetches every request of the round
  Last,       // fetches only the last request, so that a round leaves some of what was asked for missing
  Forgets,    // fetches every request and lets go of it when the layer has asked for it: it holds one round at a time
  Twice,      // runs again once without fetching, and finds the same list, before it fetches everything
};

std::vector<armu_fetch_request> requests_of(const Proc &g) {
  size_t total = 0;
  REQUIRE_EQ(armu_linux_fetch_requests(g.p, 0, nullptr, 0, &total), ARMU_OK);
  std::vector<armu_fetch_request> r(total);
  REQUIRE_EQ(armu_linux_fetch_requests(g.p, 0, r.data(), r.size(), &total), ARMU_OK);
  return r;
}
std::string path_of(const Proc &g, size_t index) {
  char buf[256] = {};
  size_t n = 0;
  if (armu_linux_fetch_path(g.p, index, buf, sizeof buf, &n) != ARMU_OK) return std::string();
  return std::string(buf, std::min(n, sizeof buf));
}
bool same_list(const std::vector<armu_fetch_request> &a, const std::vector<armu_fetch_request> &b) {
  return a.size() == b.size() && memcmp(a.data(), b.data(), a.size() * sizeof(armu_fetch_request)) == 0;
}

// What a run ended with.
struct Outcome {
  int32_t result = 0, status = 0;
  std::string out, reason;
  std::vector<int64_t> x;
  uint64_t rounds = 0, eviction_rounds = 0, bad_requests = 0, again_differs = 0;
  uint64_t most_resident_at_fetch = 0, evicted = 0;   // the most resident_bytes after a return of ARMU_LINUX_FETCH, and pages_evicted at the end
};

// Runs g to its end, answering every return of ARMU_LINUX_FETCH as `how` says, and checks each list against linux.h: 1 to
// ARMU_FETCH_REQUESTS_MAX requests, each of pages or of a file, with the members of the other kind 0 and with pages that are not at hand.
void fetch_to_end(Proc &g, Late &s, Embedder how, Outcome &o) {
  std::vector<armu_fetch_request> before;
  for (int i = 0; i < 100000; i++) {
    g.run();
    if (how == Embedder::Forgets) s.at_hand.clear();
    if (g.result == ARMU_LINUX_YIELD) continue;
    if (g.result != ARMU_LINUX_FETCH) return;
    const std::vector<armu_fetch_request> r = requests_of(g);
    armu_page_source_totals t = {};
    REQUIRE_EQ(armu_linux_page_source_totals(g.p, &t), ARMU_OK);
    o.most_resident_at_fetch = std::max(o.most_resident_at_fetch, t.resident_bytes);
    o.rounds++;
    if (r.empty() || r.size() > ARMU_FETCH_REQUESTS_MAX) o.bad_requests++;
    if (g.out.fetches != r.size() || g.out.pid <= 0) o.bad_requests++;   // the outcome counts the list and names the process that asked
    for (size_t k = 0; k < r.size(); k++) {
      const armu_fetch_request &q = r[k];
      const bool pages = q.kind == ARMU_FETCH_PAGES && q.count >= 1 && q.count <= ARMU_PAGE_SOURCE_COUNT_MAX && q.fd == -1 && q.path_bytes == 0 &&
                         q.offset == 0 && q.size_bytes == 0 && !s.at_hand.count((uint64_t) q.block << 32 | q.page);
      const bool file = q.kind == ARMU_FETCH_FILE && q.count == 0 && q.size_bytes >= 1 && q.path_bytes == path_of(g, k).size() && q.pid > 0;
      if (!pages && !file) o.bad_requests++;
      if (q.kind == ARMU_FETCH_PAGES && q.pid == 0) o.eviction_rounds++;
    }
    if (how == Embedder::Twice && before.empty()) {
      before = r;
      continue;   // made again without the contents: the same list comes back
    }
    if (how == Embedder::Twice && !same_list(r, before)) o.again_differs++;
    before.clear();
    for (size_t k = how == Embedder::Last ? r.size() - 1 : 0; k < r.size(); k++) {
      if (r[k].kind == ARMU_FETCH_FILE) g.host.late.erase(path_of(g, k));
      for (uint32_t i2 = 0; i2 < r[k].count; i2++) s.at_hand.insert((uint64_t) r[k].block << 32 | (r[k].page + i2));
    }
  }
}

// One program of this file: the code, which begins with a `b .` where the run changes, the host it needs, and the data it puts in guest memory
// while it waits there (pages that hold something go to the source).
struct Program {
  Guest code;
  std::function<void(Proc &)> host, data;
};

// Runs p to its end after the change: on a store that has every page when how is null, else on a late store answered as *how says.
Outcome outcome(const Program &p, const Embedder *how, uint64_t limit = 0) {
  Proc g;
  if (p.host) p.host(g);
  g.start(p.code, kMemSize, 0, kImage);
  to_pause(g, p.code);
  if (p.data) p.data(g);
  Late s;
  s.everything = how == nullptr;
  s.store.fill(g.p);
  REQUIRE_EQ(armu_linux_set_page_source(g.p, Late::give, &s), ARMU_OK);
  if (limit) REQUIRE_EQ(armu_linux_set_resident_limit(g.p, limit), ARMU_OK);
  resume(g);
  Outcome o;
  if (how == nullptr) {
    g.host.late.clear();
    for (g.run(); g.result == ARMU_LINUX_YIELD;) g.run();
  } else {
    fetch_to_end(g, s, *how, o);
  }
  o.result = g.result;
  o.status = g.status;
  o.out = g.host.out;
  o.reason = g.result == ARMU_LINUX_STOP ? armu_linux_message(g.p) : "";
  for (unsigned r = 19; r <= 28; r++) o.x.push_back(g.x(r));
  armu_page_source_totals t = {};
  REQUIRE_EQ(armu_linux_page_source_totals(g.p, &t), ARMU_OK);
  o.evicted = t.pages_evicted;
  CHECK_EQ(s.store.unknown + s.store.too_many, 0);
  return o;
}

// The program on every embedder ends as on the store that has every page, and the late runs had to fetch.
void ends_as_at_hand(const Program &p) {
  const Outcome want = outcome(p, nullptr);
  CHECK_EQ(want.result, ARMU_LINUX_EXIT);
  CHECK_EQ(std::string(want.reason.c_str()), "");
  for (const Embedder how : {Embedder::All, Embedder::Last, Embedder::Forgets, Embedder::Twice}) {
    for (const uint64_t limit : {(uint64_t) 0, 8 * kPage, kPage}) {
      const Outcome got = outcome(p, &how, limit);
      CHECK_EQ(got.result, want.result);
      CHECK_EQ(std::string(got.reason.c_str()), "");
      CHECK_EQ(got.status, want.status);
      CHECK_EQ(got.out == want.out, true);
      CHECK_EQ(got.x == want.x, true);
      CHECK_EQ(got.rounds > 0, true);
      CHECK_EQ(got.bad_requests, 0);
      CHECK_EQ(got.again_differs, 0);
    }
  }
}

// Bytes that are not zero, different on every page, for the pages a program reads.
void pattern(Proc &g, uint64_t addr, uint64_t n, unsigned seed) {
  std::string b(n, 0);
  for (size_t i = 0; i < n; i++) b[i] = (char) (1 + (seed * 31 + (addr + i) / kPage * 7 + i) % 251);
  g.put(addr, b.data(), b.size());
}

}  // namespace

// Plain buffers: a write and a read whose buffers span pages of the source, the read taking from standard input, which a call made twice would
// take from twice.
TEST_CASE("test_a_call_on_plain_buffers_that_are_not_at_hand_runs_once_when_they_are") {
  Program p;
  p.code.spin()
      .sys(NR_write, {1, kD + 100, 2 * kPage + 500}, 19)
      .sys(NR_read, {0, kD + 3 * kPage - 30, 5000}, 20)
      .sys(NR_write, {1, kD + 3 * kPage - 30, 5000}, 21)
      .finish();
  p.data = [](Proc &g) {
    pattern(g, kD, 5 * kPage, 1);
    for (int i = 0; i < 6000; i++) g.host.in.push_back((char) ('a' + i % 26));
  };
  ends_as_at_hand(p);
}

// The calls that take a structure or a name and answer from it: the header and sets of capset, the path of setxattr and the range of
// pkey_mprotect.
TEST_CASE("test_capset_setxattr_and_pkey_mprotect_name_what_they_read") {
  for (const int call : {0, 1, 2, 3}) {
    Program p;
    p.code.sys(NR_mmap, {0, 2 * kMiB, 3, 0x22, ~0ull, 0}, 20).spin();
    if (call == 0) p.code.sys(NR_capset, {kD, kD + 2 * kPage}, 19);
    if (call == 1) p.code.sys(NR_setxattr, {kD + 4 * kPage, kD + 4 * kPage + 64, kD, 1, 0}, 19);
    if (call == 2) p.code.sys(NR_lsetxattr, {kD + 4 * kPage, kD + 4 * kPage + 64, kD, 1, 0}, 19);
    if (call == 3) p.code.sys(NR_pkey_mprotect, {kD, kPage, 3, ~0ull}, 19);
    p.code.finish();
    p.host = [](Proc &g) { g.host.add("/f", false); };
    p.data = [](Proc &g) {
      pattern(g, kD, 6 * kPage, 4);
      const uint32_t header[2] = {0x20080522, 0};
      g.put(kD, header, sizeof header);
      g.put_str(kD + 4 * kPage, "/f");
    };
    ends_as_at_hand(p);
  }
}

TEST_CASE("semaphore_operation_count_does_not_fetch_unrelated_pages") {
  for (unsigned nr : {192u, 193u}) {
    Proc g;
    Guest c;
    c.spin().sys(nr, {0, kD, (1ull << 32) | 1, 0}, 19).finish();
    g.start(c, kMemSize, 0, kImage);
    to_pause(g, c);
    const std::vector<uint8_t> unrelated(kPage, 0xa5);
    g.put(kD + kPage, unrelated.data(), unrelated.size());
    Late s;
    s.store.fill(g.p);
    for (const auto &[key, page] : s.store.pages) {
      if (page != unrelated) s.at_hand.insert(key);
    }
    REQUIRE_EQ(armu_linux_set_page_source(g.p, Late::give, &s), ARMU_OK);
    resume(g);
    g.run();
    REQUIRE_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(19), -ARMU_ERRNO_EINVAL);
  }
}

// Vectors of iovec: the vector lies across two pages, and its buffers in pages of the source far apart; the layer reads the vector to find them.
TEST_CASE("test_vectors_of_iovec_and_their_buffers_are_brought_before_the_call_begins") {
  Program p;
  const uint64_t out = kD + kPage - 16, in = kD + 6 * kPage + 8;
  p.code.spin().sys(NR_writev, {1, out, 3}, 19).sys(NR_readv, {0, in, 2}, 20).sys(NR_writev, {1, in, 2}, 21).finish();
  p.data = [=](Proc &g) {
    pattern(g, kD, 16 * kPage, 2);
    const uint64_t a[6] = {kD + 2 * kPage + 10, 100, kD + 3 * kPage, 5000, kD + 9 * kPage + 4000, 200};
    const uint64_t b[4] = {kD + 11 * kPage + 4090, 20, kD + 14 * kPage, 30};
    g.put(out, a, sizeof a);
    g.put(in, b, sizeof b);
    g.host.in = std::string(64, 'q');
  };
  ends_as_at_hand(p);
}

// A string: a path across two pages of the source, of a file whose own contents are not at hand either.
TEST_CASE("test_a_path_across_two_pages_and_a_file_that_is_not_at_hand_are_fetched_in_rounds") {
  Program p;
  const uint64_t path = kD + 2 * kPage - 7;
  p.code.spin()
      .sys(NR_openat, {kAtFdcwd, path, 0, 0}, 19)
      .sys(NR_read, {3, kD + 4 * kPage + 2000, 64}, 20)
      .sys(NR_write, {1, kD + 4 * kPage + 2000, 26}, 21)
      .finish();
  p.host = [](Proc &g) { g.host.add("/file-with-a-long-name", false, "the contents of the file!\n"); };
  p.data = [=](Proc &g) {
    pattern(g, kD, 6 * kPage, 3);
    g.put_str(path, "/file-with-a-long-name");
    g.host.late.insert("/file-with-a-long-name");
  };
  ends_as_at_hand(p);
}

// The frame of a signal handler, on the thread's stack and on an alternate stack: the signal stays pending until the pages of its frame are
// at hand, and the handler runs once.
TEST_CASE("test_a_signal_waits_for_the_pages_of_its_frame_and_its_handler_runs_once") {
  for (const bool alternate : {false, true}) {
    Program p;
    const uint64_t act = kD + kPage - 16, stack = kD + 2 * kPage + 8, alt = kD + 4 * kPage;
    p.code.spin();
    if (alternate) p.code.sys(NR_sigaltstack, {stack, 0}, 22);
    p.code.sys(NR_rt_sigaction, {10, act, 0, 8}, 19)
        .sys(NR_kill, {100, 10}, 20)
        .sys(NR_kill, {100, 10}, 21)
        .sys(NR_write, {1, kBuf + 0x300, 8}, 23)
        .finish();
    std::vector<uint64_t> a = add_handler(p.code, alternate ? kSaOnstack : 0);
    p.data = [=](Proc &g) {
      pattern(g, kD, 10 * kPage, 4);
      g.put(act, a.data(), 32);
      const uint64_t ss[3] = {alt, 0, 4 * kPage};
      g.put(stack, ss, 24);
      pattern(g, kBuf + 0x200, 8, 5);
      // The stack below sp holds something, so that the frame goes to pages of the source.
      pattern(g, (uint64_t) g.x(31) - 4 * kPage, 4 * kPage - 64, 6);
    };
    ends_as_at_hand(p);
  }
}

// Return from a handler without SA_RESTORER whose frame, on a stack that cannot be executed, spans two pages of the source: the call that the layer
// makes for the trampoline is made again when a page of the frame is not at hand.
TEST_CASE("test_the_return_from_a_handler_without_a_restorer_waits_for_the_pages_of_its_frame") {
  const uint64_t alt = kLazyHi - 16 * kPage, act = kBuf + 0x100, stack = kBuf + 0x200;
  Guest c;
  c.sys(NR_mmap, {alt, 16 * kPage, 3, 0x32, ~0ull, 0}, 19).sys(NR_sigaltstack, {stack, 0}, 22).sys(NR_rt_sigaction, {10, act, 0, 8}, 20);
  c.raw({0x4f00e420u});   // movi v0.16b, #0x21: the part of the frame in its second page holds something
  c.sys(NR_kill, {100, 10}, 21);
  c.mov(23, 77);
  c.finish();
  const uint64_t handler = c.here();
  c.spin();               // the run changes to a source here, with the frame written
  c.raw({0xd65f03c0u});   // ret, to the trampoline in the frame
  for (const Embedder how : {Embedder::All, Embedder::Last, Embedder::Forgets, Embedder::Twice}) {
    for (const uint64_t limit : {(uint64_t) 0, kPage}) {
      Proc g;
      g.start(c, kMemSize);
      const uint64_t sa[4] = {handler, kSaOnstack, 0, 0}, ss[3] = {alt, 0, 16 * kPage};
      g.put(act, sa, 32);
      g.put(stack, ss, 24);
      to_pause(g, c);
      Late s;
      s.store.fill(g.p);
      REQUIRE_EQ(armu_linux_set_page_source(g.p, Late::give, &s), ARMU_OK);
      if (limit) REQUIRE_EQ(armu_linux_set_resident_limit(g.p, limit), ARMU_OK);
      resume(g);
      Outcome o;
      fetch_to_end(g, s, how, o);
      CHECK_EQ(g.result, ARMU_LINUX_EXIT);
      CHECK_EQ(g.x(23), 77);
      CHECK_EQ(o.rounds > 1, true);
      CHECK_EQ(o.bad_requests, 0);
      CHECK_EQ(o.again_differs, 0);
    }
  }
}

// A futex word, and the writes of a thread's exit: the clear-tid word, which the creating thread waits on, and the walk of the robust list, all
// in pages of the source.
TEST_CASE("test_a_futex_word_and_the_writes_of_a_thread_exit_are_at_hand_before_they_are_used") {
  Program p;
  const uint64_t word = kD + 64, tid = kD + kPage + 128, head = kD + 3 * kPage - 8, entry = kD + 5 * kPage + 0x40;
  p.code.spin();
  thread(p.code, 20, kStacks, tid)
      .sys(NR_futex, {word, kFutexWait, 0, 0})
      .sys(NR_set_robust_list, {head, 24})
      .sys(NR_exit, {0})
      .parent();
  p.code.mov(10, 1);
  store(p.code, 10, word);
  p.code.sys(NR_futex, {word, kFutexWake, 1}, 21)
      .sys(NR_futex, {tid, kFutexWait, 101, 0}, 22)
      .sys(NR_write, {1, tid, 4}, 23)
      .sys(NR_write, {1, entry + 8, 4}, 24)
      .finish();
  p.data = [=](Proc &g) {
    pattern(g, kD, 8 * kPage, 7);
    put_u64(g, word, 0);
    put_u32(g, tid, 0);
    robust_head(g, head, entry, 8, 0);
    put_u64(g, entry, head);
    put_u32(g, entry + 8, 101);
  };
  ends_as_at_hand(p);
}

// fork: the child reads the pages of its parent's block and writes its own; the parent's wait writes the status to a page of the source.
TEST_CASE("test_a_child_of_a_fork_fetches_from_the_block_of_its_parent") {
  Program p;
  const uint64_t mine = kD + kPage + 8, status = kD + 3 * kPage + 4;
  p.code.spin().fork(19);
  p.code.mov(10, 0x5555555555555555ull);
  store(p.code, 10, mine);
  p.code.sys(NR_write, {1, kD + kPage, 16}).sys(NR_exit_group, {3}).parent();
  p.code.sys(NR_wait4, {~0ull, status, 0, 0}, 20).sys(NR_write, {1, status, 4}, 21).sys(NR_write, {1, kD + kPage, 16}, 22).finish();
  p.data = [](Proc &g) { pattern(g, kD, 5 * kPage, 8); };
  ends_as_at_hand(p);
}

// execve: the path, the array of arguments and a string each across two pages, and the program file not at hand; the old program stays until
// all of it is.
TEST_CASE("test_execve_has_its_strings_and_its_file_before_the_old_program_goes") {
  Program p;
  const uint64_t path = kD + kPage - 3, argv = kD + 2 * kPage - 8, arg = kD + 3 * kPage - 1;
  p.code.spin().sys(NR_execve, {path, argv, 0}, 25).finish();
  Guest second;
  second.raw({0xd2800020u, 0xf9400be1u, 0xd2800042u}).sys(NR_write, {}, 22).finish();   // write(1, argv[1], 2)
  const std::vector<uint8_t> file = elf_of(second.code);
  p.host = [=](Proc &g) {
    g.host.add("/prog", false, std::string(file.begin(), file.end()));
    g.host.files["/prog"].exec = true;
  };
  p.data = [=](Proc &g) {
    pattern(g, kD, 4 * kPage, 9);
    g.put_str(path, "/prog");
    g.put_str(arg, "hi");
    const uint64_t v[3] = {path, arg, 0};
    g.put(argv, v, 24);
    g.host.late.insert("/prog");
  };
  ends_as_at_hand(p);
}

TEST_CASE("test_execve_of_a_program_that_is_partly_at_hand_asks_for_it_before_the_old_program_goes") {
  Program p;
  p.code.spin().sys(NR_execve, {kPath, 0, 0}, 25).finish();
  Guest second;
  second.sys(NR_exit_group, {7});
  std::vector<uint8_t> file = elf_of(second.code);
  file.resize(5 << 16);
  const uint64_t size = file.size();
  memcpy(file.data() + 96, &size, 8);
  p.host = [=](Proc &g) {
    g.host.add("/big", false, std::string(file.begin(), file.end()));
    g.host.files["/big"].exec = true;
  };
  p.data = [](Proc &g) {
    g.put_str(kPath, "/big");
    g.host.late.insert("/big");
    g.host.late_from = 1 << 16;
  };
  ends_as_at_hand(p);
  const Embedder all = Embedder::All;
  CHECK_LE(1, outcome(p, &all).rounds);
}

// mmap of a file that is not at hand: the whole range is asked for, and the call leaves nothing behind until it has it.
TEST_CASE("test_mmap_of_a_file_that_is_not_at_hand_maps_nothing_until_it_is") {
  Program p;
  p.code.spin().sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 19).sys(NR_mmap, {0, 4 * kPage, 1, 2, 3, 0}, 20);
  emit_at(p.code, 20, kPage - 4, 8);
  emit_at(p.code, 20, 3 * kPage, 100);
  p.code.sys(NR_lseek, {3, 0, 1}, 21).finish();
  std::string contents(3 * kPage + 100, 0);
  for (size_t i = 0; i < contents.size(); i++) contents[i] = (char) ('A' + i % 23);
  p.host = [=](Proc &g) { g.host.add("/m", false, contents); };
  p.data = [](Proc &g) {
    g.put_str(kPath, "/m");
    g.host.late.insert("/m");
  };
  ends_as_at_hand(p);
}

// A call that names more than one round holds (ARMU_FETCH_REQUESTS_MAX ranges) is made once, after several rounds: what a round brought stays.
TEST_CASE("test_a_call_that_needs_more_than_one_round_runs_once_after_all_of_them") {
  Program p;
  const uint64_t vec = kD;
  p.code.spin().sys(NR_writev, {1, vec, 24}, 19).finish();
  p.data = [=](Proc &g) {
    std::vector<uint64_t> v;
    for (uint64_t i = 0; i < 24; i++) {
      pattern(g, kD + (2 + 2 * i) * kPage, 64, 10 + (unsigned) i);
      v.push_back(kD + (2 + 2 * i) * kPage);
      v.push_back(64);
    }
    g.put(vec, v.data(), v.size() * 8);
  };
  ends_as_at_hand(p);
  const Embedder all = Embedder::All;
  const Outcome o = outcome(p, &all);
  CHECK_EQ(o.rounds >= 3, true);   // the code and the vector, then 24 buffers in two rounds at least
  CHECK_EQ(o.x[0], 24 * 64);
}

// execve of a program with an interpreter, both not at hand: the interpreter is read before the old program goes, through the fd the request
// named, which the layer keeps open while the embedder fetches.
TEST_CASE("test_execve_fetches_the_interpreter_it_names_before_the_old_program_goes") {
  Program p;
  p.code.spin().sys(NR_execve, {kPath, kIov, 0}, 25).finish();
  Guest main;
  main.sys(NR_exit_group, {7});
  const std::vector<uint8_t> prog = dyn_elf(main.code, "/lib/ld.so"), interp = dyn_elf(tracer().code, nullptr);
  p.host = [=](Proc &g) {
    g.host.add("/lib", true);
    add_program(g, "/lib/ld.so", interp);
    add_program(g, "/dyn", prog);
  };
  p.data = [](Proc &g) {
    g.put_str(kPath, "/dyn");
    g.put_str(kPath + 0x40, "dy");
    const uint64_t v[2] = {kPath + 0x40, 0};
    g.put(kIov, v, 16);
    g.host.late.insert("/dyn");
    g.host.late.insert("/lib/ld.so");
  };
  ends_as_at_hand(p);
}

// armu_linux_exec is no step and fetches nothing: an interpreter the host does not have at hand fails the call, and the message names it.
TEST_CASE("test_exec_of_a_program_whose_interpreter_is_not_at_hand_fails_and_names_it") {
  Proc g;
  g.host.add("/lib", true);
  add_program(g, "/lib/ld.so", dyn_elf(tracer().code, nullptr));
  g.host.late.insert("/lib/ld.so");
  Guest c;
  c.finish();
  CHECK_EQ(g.exec_file(dyn_elf(c.code, "/lib/ld.so")), ARMU_ERR_HOST);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "the interpreter /lib/ld.so is not at hand: the host answered ARMU_HOST_FETCH_FIRST, which armu_linux_exec does not fetch (linux.h, \"Fetch\")");
  CHECK_EQ(g.host.closed.size(), 1);   // the fd it was read through is closed
  size_t total = 7;
  REQUIRE_EQ(armu_linux_fetch_requests(g.p, 0, nullptr, 0, &total), ARMU_OK);
  CHECK_EQ(total, 0);
}

namespace {
// Runs g until a return of ARMU_LINUX_FETCH, fetching every list before it, and returns that list; empty if the run ended first.
// With forgets the store lets go of what earlier rounds brought.
// Steps of `budget` instructions, 0 for none.
std::vector<armu_fetch_request> round_where(Proc &g, Late &s, const std::function<bool(const std::vector<armu_fetch_request> &)> &found, bool forgets = false,
                                            uint64_t budget = 0) {
  for (int i = 0; i < 100000; i++) {
    g.step(budget);
    if (forgets) s.at_hand.clear();
    if (g.result == ARMU_LINUX_YIELD) continue;
    if (g.result != ARMU_LINUX_FETCH) break;
    const std::vector<armu_fetch_request> r = requests_of(g);
    if (found(r)) return r;
    for (size_t k = 0; k < r.size(); k++) {
      if (r[k].kind == ARMU_FETCH_FILE) g.host.late.erase(path_of(g, k));
      for (uint32_t j = 0; j < r[k].count; j++) s.at_hand.insert((uint64_t) r[k].block << 32 | (r[k].page + j));
    }
  }
  return {};
}
uint32_t page_of(uint64_t addr) { return (uint32_t) ((addr - armu::lnx::kGuestLo) / kPage); }

// The program of the vector of 24 buffers, changed to a late store: the first lists of its run ask for the code and the vector, the next ones
// for the buffers, a full round of them first.
struct Wide {
  Proc g;
  Late s;
  Wide() {
    Guest c;
    c.spin().sys(NR_writev, {1, kD, 24}, 19).finish();
    g.start(c, kMemSize, 0, kImage);
    to_pause(g, c);
    std::vector<uint64_t> v;
    for (uint64_t i = 0; i < 24; i++) {
      pattern(g, kD + (2 + 2 * i) * kPage, 64, 10 + (unsigned) i);
      v.push_back(kD + (2 + 2 * i) * kPage);
      v.push_back(64);
    }
    g.put(kD, v.data(), v.size() * 8);
    s.store.fill(g.p);
    REQUIRE_EQ(armu_linux_set_page_source(g.p, Late::give, &s), ARMU_OK);
    resume(g);
  }
};
}  // namespace

// armu_linux_fetch_requests copies from `first` on and never past cap, and says how many there are; the path of a request of a file is copied
// as readlink copies, with its whole length returned.
TEST_CASE("test_the_list_is_read_from_any_index_and_never_past_its_capacity") {
  Wide w;
  const std::vector<armu_fetch_request> full = round_where(w.g, w.s, [](const std::vector<armu_fetch_request> &r) { return r.size() == ARMU_FETCH_REQUESTS_MAX; });
  CHECK_EQ(full.size(), ARMU_FETCH_REQUESTS_MAX);
  armu_fetch_request part[4];
  memset(part, 0xab, sizeof part);
  size_t total = 0;
  CHECK_EQ(armu_linux_fetch_requests(w.g.p, 5, part, 2, &total), ARMU_OK);
  CHECK_EQ(total, ARMU_FETCH_REQUESTS_MAX);
  CHECK_EQ(memcmp(part, &full[5], 2 * sizeof(armu_fetch_request)), 0);
  CHECK_EQ(part[2].kind, 0xababababu);   // nothing past cap
  memset(part, 0xab, sizeof part);
  CHECK_EQ(armu_linux_fetch_requests(w.g.p, 15, part, 4, &total), ARMU_OK);
  CHECK_EQ(memcmp(part, &full[15], sizeof(armu_fetch_request)), 0);
  CHECK_EQ(part[1].kind, 0xababababu);   // what is left is one
  memset(part, 0xab, sizeof part);
  CHECK_EQ(armu_linux_fetch_requests(w.g.p, 99, part, 4, &total), ARMU_OK);
  CHECK_EQ(total, ARMU_FETCH_REQUESTS_MAX);
  CHECK_EQ(part[0].kind, 0xababababu);
  for (size_t k = 0; k < full.size(); k++) CHECK_EQ(full[k].pid, 100);
  size_t len = 99;
  CHECK_EQ(armu_linux_fetch_path(w.g.p, 0, part, sizeof part, &len), ARMU_ERR_ARG);    // a request of pages has no path
  CHECK_EQ(armu_linux_fetch_path(w.g.p, 16, part, sizeof part, &len), ARMU_ERR_ARG);   // no such request
  CHECK_EQ(len, (size_t) 99);   // a refusal leaves the out value as it was

  Proc g;
  g.host.add("/a-file-of-a-long-name", false, "abc");
  g.host.late.insert("/a-file-of-a-long-name");
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 19).sys(NR_read, {3, kBuf, 3}, 20).finish();
  g.start(c);
  g.put_str(kPath, "/a-file-of-a-long-name");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_FETCH);
  char path[8];
  memset(path, '#', sizeof path);
  len = 99;
  CHECK_EQ(armu_linux_fetch_path(g.p, 0, path, 4, &len), ARMU_OK);
  CHECK_EQ(len, (size_t) 22);
  CHECK_EQ(memcmp(path, "/a-f####", 8), 0);
  len = 99;
  CHECK_EQ(armu_linux_fetch_path(g.p, 0, nullptr, 0, &len), ARMU_OK);
  CHECK_EQ(len, (size_t) 22);
  CHECK_EQ(armu_linux_fetch_path(g.p, 0, path, 4, nullptr), ARMU_ERR_ARG);
}

// An access in two pages that both are not at hand is one round, which names both.
TEST_CASE("test_an_access_in_two_pages_asks_for_both_in_one_round") {
  Proc g;
  Guest c;
  c.spin();
  c.mov(9, kD + kPage - 4);
  c.raw({ldr(19, 9, 0)});   // eight bytes, four in each page
  c.finish();
  g.start(c, kMemSize, 0, kImage);
  to_pause(g, c);
  pattern(g, kD, 2 * kPage, 11);
  Late s;
  s.store.fill(g.p);
  for (const auto &kv : s.store.pages)
    if (kv.first != page_of(kD) && kv.first != page_of(kD + kPage)) s.at_hand.insert(kv.first);
  REQUIRE_EQ(armu_linux_set_page_source(g.p, Late::give, &s), ARMU_OK);
  resume(g);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_FETCH);
  const std::vector<armu_fetch_request> r = requests_of(g);
  uint32_t pages = 0;
  for (const armu_fetch_request &q : r) pages += q.count;
  CHECK_EQ(pages, 2);
  CHECK_EQ(r[0].page, page_of(kD));
  s.at_hand.insert(page_of(kD));
  s.at_hand.insert(page_of(kD + kPage));
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  uint64_t want = 0;
  memcpy(&want, (const char *) s.store.pages[page_of(kD)].data() + kPage - 4, 4);
  memcpy((char *) &want + 4, s.store.pages[page_of(kD + kPage)].data(), 4);
  CHECK_EQ(g.x(19), want);
}

// An embedder that could not get what was asked for: a page source that then fails stops the run by name, the call not begun; a host that then
// answers an errno gives the guest that errno.
TEST_CASE("test_contents_the_embedder_cannot_get_stop_the_run_by_name_or_fail_the_call") {
  Wide w;
  const std::vector<armu_fetch_request> r = round_where(w.g, w.s, [](const std::vector<armu_fetch_request> &l) { return l.size() == ARMU_FETCH_REQUESTS_MAX; });
  CHECK_EQ(r.size(), ARMU_FETCH_REQUESTS_MAX);
  w.s.lost = 77;
  w.g.run();
  CHECK_EQ(w.g.result, ARMU_LINUX_STOP);
  const std::string want = "page source: block 0, page " + std::to_string(r[0].page) + ", count 1 returned 77";
  CHECK_EQ(std::string(armu_linux_message(w.g.p)), want.c_str());
  CHECK_EQ(std::string(w.g.host.out.c_str()), "");

  Proc g;
  g.host.add("/f", false, "abc");
  g.host.late.insert("/f");
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 19).sys(NR_read, {3, kBuf, 3}, 20).sys(NR_read, {3, kBuf, 3}, 21).finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_FETCH);
  g.host.late.erase("/f");
  g.host.lost.insert("/f");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), -5);   // EIO
  CHECK_EQ(g.x(21), -5);
  CHECK_EQ(g.host.fetch_asked, 1);
}

// With a resident limit, an eviction takes the pages that arrived from the source and were not stored to without reading them again, and
// asks the embedder for nothing: no call of the source, no return of ARMU_LINUX_FETCH for it. The pages are asked for again when they are
// touched again.
TEST_CASE("test_an_eviction_reads_no_page_and_asks_for_nothing") {
  Proc g;
  Guest c;
  c.spin().sys(NR_write, {1, kD, 32 * kPage}, 19).spin().sys(NR_write, {1, kD, 32 * kPage}, 20).finish();
  g.start(c, kMemSize, 0, kImage);
  to_pause(g, c);
  pattern(g, kD, 32 * kPage, 12);
  Late s;
  s.store.fill(g.p);
  REQUIRE_EQ(armu_linux_set_page_source(g.p, Late::give, &s), ARMU_OK);
  resume(g);
  // To the second `b .`, without a limit: the 32 pages are resident, and the store has let go of them.
  for (int i = 0; i < 1000 && !(i > 0 && at_pause(g, c)); i++) {
    g.step(1000);
    s.at_hand.clear();
    if (g.result != ARMU_LINUX_FETCH) continue;
    for (const armu_fetch_request &q : requests_of(g))
      for (uint32_t j = 0; j < q.count; j++) s.at_hand.insert((uint64_t) q.block << 32 | (q.page + j));
  }
  CHECK_EQ(at_pause(g, c), true);
  CHECK_EQ(g.x(19), 32 * kPage);
  armu_page_source_totals before = {}, t = {};
  REQUIRE_EQ(armu_linux_page_source_totals(g.p, &before), ARMU_OK);
  CHECK_EQ(before.resident_bytes >= 32 * kPage, true);
  REQUIRE_EQ(armu_linux_set_resident_limit(g.p, 4 * kPage), ARMU_OK);
  REQUIRE_EQ(armu_linux_page_source_totals(g.p, &t), ARMU_OK);
  CHECK_EQ(t.resident_bytes <= 4 * kPage, true);
  CHECK_EQ(t.pages_evicted >= 28, true);
  CHECK_EQ(t.source_calls, before.source_calls);
  CHECK_EQ(t.evictions_above_limit, 0);
  resume(g);
  Outcome o;
  fetch_to_end(g, s, Embedder::Forgets, o);
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), 32 * kPage);
  CHECK_EQ(g.host.out.substr(0, 32 * kPage) == g.host.out.substr(32 * kPage), true);
  CHECK_EQ(o.eviction_rounds, 0);
}

namespace {
// Loads the first word of each of `pages` pages from kD on into x10 and adds them up in x19.
void load_pages(Guest &c, uint64_t first, uint64_t pages) {
  for (uint64_t i = 0; i < pages; i++) {
    c.mov(9, kD + (first + i) * kPage);
    c.raw({ldr(10, 9, 0), 0x8b0a0273u});   // add x19, x19, x10
  }
}
}  // namespace

// The limit binds while a guest fetches: a step that ends asking for pages evicts as one that yields does, so a guest that reads more pages
// than the limit holds keeps about the limit resident between its steps, and ends as it does with every page at hand.
TEST_CASE("test_the_resident_limit_binds_while_steps_ask_for_pages") {
  Program p;
  p.code.spin();
  load_pages(p.code, 0, 48);
  store(p.code, 19, kD + 60 * kPage);
  p.code.sys(NR_write, {1, kD + 60 * kPage, 8}).finish();
  p.data = [](Proc &g) { pattern(g, kD, 48 * kPage, 14); };
  const Outcome want = outcome(p, nullptr);
  CHECK_EQ(want.result, ARMU_LINUX_EXIT);
  for (const Embedder how : {Embedder::All, Embedder::Last, Embedder::Forgets}) {
    const Outcome got = outcome(p, &how, 4 * kPage);
    CHECK_EQ(std::string(got.reason.c_str()), "");
    CHECK_EQ(got.result, ARMU_LINUX_EXIT);
    CHECK_EQ(got.out == want.out, true);
    CHECK_EQ(got.x == want.x, true);
    CHECK_EQ(got.rounds >= 48, true);
    CHECK_EQ(got.evicted >= 40, true);
    CHECK_EQ(got.most_resident_at_fetch <= 8 * kPage, true);
  }
}

// A page that arrived from the source and was then stored to, by an instruction or by the layer for a system call, holds what the store
// put there through every eviction that follows: it is never taken for a page that holds its stored contents.
TEST_CASE("test_a_page_stored_to_after_it_arrived_survives_the_evictions_that_follow") {
  Program p;
  p.code.spin();
  load_pages(p.code, 0, 2);   // pages 0 and 1 arrive
  p.code.mov(11, 0x5a5a5a5a5a5a5a5aull);
  store(p.code, 11, kD + 8);                                 // an instruction stores to page 0
  p.code.sys(NR_read, {0, kD + kPage + 16, 8}, 20);           // the layer stores to page 1 for read
  load_pages(p.code, 2, 30);                                  // thirty more pages, under a limit of two
  p.code.sys(NR_write, {1, kD, 32}).sys(NR_write, {1, kD + kPage, 32}).finish();
  p.data = [](Proc &g) {
    pattern(g, kD, 32 * kPage, 15);
    g.host.in = "abcdefgh";
  };
  const Outcome want = outcome(p, nullptr);
  CHECK_EQ(want.result, ARMU_LINUX_EXIT);
  CHECK_EQ(want.out.substr(8, 8) == std::string(8, 'Z'), true);
  CHECK_EQ(want.out.substr(32 + 16, 8) == "abcdefgh", true);
  for (const Embedder how : {Embedder::All, Embedder::Forgets}) {
    for (const uint64_t limit : {kPage, 2 * kPage}) {
      const Outcome got = outcome(p, &how, limit);
      CHECK_EQ(std::string(got.reason.c_str()), "");
      CHECK_EQ(got.result, ARMU_LINUX_EXIT);
      CHECK_EQ(got.out == want.out, true);
      CHECK_EQ(got.x == want.x, true);
      CHECK_EQ(got.evicted >= 20, true);
    }
  }
}

// A step that needs a page it already had and one that is not at hand keeps the first through the eviction of its return: an access in two
// pages whose first page is resident, under a limit of one page, with an embedder that holds one round at a time, runs once and ends.
TEST_CASE("test_a_step_keeps_the_pages_it_needs_through_the_eviction_of_its_round") {
  Program p;
  p.code.spin();
  load_pages(p.code, 0, 1);   // page 0 arrives
  p.code.mov(9, kD + kPage - 4);
  p.code.raw({ldr(20, 9, 0)});   // eight bytes, four in page 0 and four in page 1
  load_pages(p.code, 3, 4);
  p.code.mov(9, kD + 2 * kPage - 4);
  p.code.raw({ldr(21, 9, 0)});   // pages 1 and 2
  p.code.finish();
  p.data = [](Proc &g) { pattern(g, kD, 8 * kPage, 16); };
  const Outcome want = outcome(p, nullptr);
  CHECK_EQ(want.result, ARMU_LINUX_EXIT);
  for (const Embedder how : {Embedder::All, Embedder::Last, Embedder::Forgets, Embedder::Twice}) {
    const Outcome got = outcome(p, &how, kPage);
    CHECK_EQ(std::string(got.reason.c_str()), "");
    CHECK_EQ(got.result, ARMU_LINUX_EXIT);
    CHECK_EQ(got.x == want.x, true);
    CHECK_EQ(got.rounds < 100, true);
    CHECK_EQ(got.evicted > 0, true);
  }
}

// A parent that waits in wait4 while its child runs keeps the page of the status at hand: eviction under a limit of one page and an embedder
// that holds one round at a time do not make the write of the status, which the layer makes for the parent, stop the run.
TEST_CASE("test_the_status_a_waiting_parent_gets_lands_in_a_page_it_named") {
  Program p;
  const uint64_t status = kD + kPage + 4;
  p.code.spin().fork(19);
  for (int i = 0; i < 6; i++) p.code.sys(NR_sched_yield, {}).sys(NR_write, {1, kD + 3 * kPage, 8});
  p.code.sys(NR_exit_group, {5}).parent();
  p.code.sys(NR_wait4, {~0ull, status, 0, 0}, 20).sys(NR_write, {1, status, 4}, 21).finish();
  p.data = [](Proc &g) { pattern(g, kD, 4 * kPage, 13); };
  const Outcome want = outcome(p, nullptr);
  const Embedder forgets = Embedder::Forgets;
  const Outcome got = outcome(p, &forgets, kPage);
  CHECK_EQ(std::string(got.reason.c_str()), "");
  CHECK_EQ(got.result, ARMU_LINUX_EXIT);
  CHECK_EQ(got.out == want.out, true);
  CHECK_EQ(got.x == want.x, true);
}

// A copy between two files whose output is not at hand moves nothing until it is: the input is not read past what reached the output.
TEST_CASE("test_a_file_copied_into_a_file_that_is_not_at_hand_loses_nothing_of_the_input") {
  for (const bool range : {false, true}) {
    Program p;
    p.code.spin().sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 12).sys(NR_openat, {kAtFdcwd, kPath2, kOWronly, 0}, 13);
    if (range) p.code.sys(NR_copy_file_range, {3, 0, 4, 0, 100, 0}, 19);
    else p.code.sys(NR_sendfile, {4, 3, 0, 100}, 19);
    p.code.sys(NR_openat, {kAtFdcwd, kPath2, 0, 0}, 14).sys(NR_read, {5, kBuf, 64}, 20).sys(NR_write, {1, kBuf, 10}, 21).sys(NR_read, {3, kBuf, 64}, 22).finish();
    p.host = [](Proc &g) {
      g.host.add("/in", false, "0123456789");
      g.host.add("/out", false);
    };
    p.data = [](Proc &g) {
      g.put_str(kPath, "/in");
      g.put_str(kPath2, "/out");
      g.host.late.insert("/out");
    };
    ends_as_at_hand(p);
    const Outcome want = outcome(p, nullptr);
    CHECK_EQ(want.out == "0123456789", true);
    CHECK_EQ(want.x.at(0), 10);   // x19
  }
}

// host.h lets a read return fewer bytes than asked for before the end of the file: mmap of a file goes on reading until the host answers 0.
TEST_CASE("test_mmap_of_a_file_reads_on_after_a_short_answer_of_the_host") {
  Proc g;
  std::string contents(2 * kPage + 100, 0);
  for (size_t i = 0; i < contents.size(); i++) contents[i] = (char) ('a' + i % 26);
  g.host.add("/m", false, contents);
  g.host.read_cap = 1000;
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 12).sys(NR_mmap, {0, 3 * kPage, 1, 2, 3, 0}, 20);
  emit_at(c, 20, 2 * kPage, 100);
  c.finish();
  g.start(c);
  g.put_str(kPath, "/m");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.host.out == contents.substr(2 * kPage), true);
}

// brk that grows a heap whose break is in the middle of a page keeps the rest of that page, which the source holds.
TEST_CASE("test_brk_keeps_the_page_of_an_unaligned_break") {
  Program p;
  const uint64_t heap = 0x400000 + kImage;   // the heap begins where the image ends
  p.code.sys(NR_brk, {heap + 0x123}, 18);
  peek(p.code, heap, 10);   // Fault in the page before the fixture writes through the engine.
  p.code.spin().sys(NR_brk, {heap + 0x3000}, 19).sys(NR_write, {1, heap, 0x1000}, 21).finish();
  p.data = [=](Proc &g) { pattern(g, heap, kPage, 9); };
  ends_as_at_hand(p);
  const Outcome want = outcome(p, nullptr);
  CHECK_EQ(want.x.at(0), heap + 0x3000);   // x19: the break grew
  CHECK_EQ(want.out.size(), 0x1000u);
  CHECK_EQ(want.out.find('\0'), std::string::npos);   // every byte of the pattern is non-zero
}

// truncate and fallocate of a file that is not at hand are made again when it is, and the file ends as it does at hand.
TEST_CASE("test_truncate_and_fallocate_of_a_file_that_is_not_at_hand_are_made_again") {
  for (const bool fall : {false, true}) {
    Program p;
    p.code.spin();
    if (fall) p.code.sys(NR_openat, {kAtFdcwd, kPath, kOWronly, 0}, 12).sys(NR_fallocate, {3, 0, 0, 20}, 19);
    else p.code.sys(NR_truncate, {kPath, 20}, 19);
    p.code.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 14).sys(NR_read, {(fall ? 4u : 3u), kBuf, 64}, 20).sys(NR_write, {1, kBuf, 20}, 21).finish();
    p.host = [](Proc &g) { g.host.add("/t", false, "0123456789"); };
    p.data = [](Proc &g) {
      g.put_str(kPath, "/t");
      g.host.late.insert("/t");
    };
    ends_as_at_hand(p);
    const Outcome want = outcome(p, nullptr);
    CHECK_EQ(want.x.at(1), 20);   // x20
  }
}

// A call at an offset (pread64, pwrite64, copy_file_range with an offset of its own, between two descriptors or within one) asks for the bytes
// at that offset, not at the position of the descriptor, which the call does not move.
TEST_CASE("test_a_call_at_an_offset_asks_for_the_range_at_that_offset") {
  for (const int call : {0, 1, 2, 3}) {
    Proc g;
    g.host.add("/f", false, "0123456789abcdef");
    g.host.add("/o", false);
    Guest c;
    c.sys(NR_openat, {kAtFdcwd, kPath, 2, 0}, 12).sys(NR_openat, {kAtFdcwd, kPath2, 2, 0}, 13);
    if (call == 0) c.sys(NR_pread64, {3, kBuf, 4, 6}, 19);
    if (call == 1) c.sys(NR_pwrite64, {3, kBuf, 4, 6}, 19);
    if (call == 2) c.sys(NR_copy_file_range, {3, kBuf + 0x100, 4, 0, 4, 0}, 19);
    if (call == 3) c.sys(NR_copy_file_range, {3, kBuf + 0x100, 3, kBuf + 0x108, 4, 0}, 19);
    c.finish();
    g.start(c);
    g.put_str(kPath, "/f");
    g.put_str(kPath2, "/o");
    g.put_str(kBuf, "WXYZ");
    const uint64_t at = 6;
    const uint64_t to = 12;
    g.put(kBuf + 0x100, &at, 8);
    g.put(kBuf + 0x108, &to, 8);
    g.host.late.insert("/f");
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_FETCH);
    const std::vector<armu_fetch_request> r = requests_of(g);
    CHECK_EQ(r.size(), 1);
    CHECK_EQ(r.at(0).kind, ARMU_FETCH_FILE);
    CHECK_EQ(r.at(0).offset, 6);
    CHECK_EQ(r.at(0).size_bytes, 4);
    g.host.late.clear();
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(19), 4);
  }
}

// A lazy area borrows the lowest free pages of the block: below the image, and once those are lent, just above the heap. A call that takes
// those pages for the direct region (brk, mmap, mprotect, mremap) moves what the area has there to other free pages, so it names them before
// it runs: after a restore they are in the source.
TEST_CASE("test_a_call_that_takes_the_pages_a_lazy_area_borrows_names_them_first") {
  const uint64_t heap = 0x400000 + kImage, below = (0x400000 - armu::lnx::kGuestLo) / kPage, pages = below + 8;
  std::string big(pages * kPage, 0);
  for (size_t i = 0; i < big.size(); i++) big[i] = (char) (1 + i / kPage % 251 + i % 3);
  for (const int call : {0, 1, 2, 3}) {
    Program p;
    p.code.raw({0x14000003u});   // b over the path, which is in the image before the run changes
    const uint64_t path = p.code.here();
    p.code.raw({0x6769622fu, 0});   // "/big"
    p.code.sys(NR_mmap, {0, 8 * kMiB, 3, 0x22, ~0ull, 0}, 20).sys(NR_openat, {kAtFdcwd, path, 0, 0}, 12);
    p.code.raw({0xaa1403e1u});   // mov x1, x20
    p.code.mov(0, 3);
    p.code.mov(2, pages * kPage);
    p.code.mov(8, NR_read);
    p.code.raw({0xd4000001u});   // the pages of the area, the last ones lent above the heap
    p.code.spin();
    if (call == 0) p.code.sys(NR_brk, {heap + kMiB}, 19);
    if (call == 1) p.code.sys(NR_mmap, {heap, kMiB / 2, 3, 0x32, ~0ull, 0}, 19);   // MAP_FIXED above the break
    if (call == 2) p.code.sys(NR_mmap, {heap, kMiB / 2, 0, 0x32, ~0ull, 0}).sys(NR_mprotect, {heap, kMiB / 2, 3}, 19);
    if (call == 3) p.code.sys(NR_mmap, {heap, kPage, 3, 0x32, ~0ull, 0}).sys(NR_mremap, {heap, kPage, kMiB / 2, 0}, 19);   // grows in place
    emit_at(p.code, 20, (below - 8) * kPage, 16 * kPage);
    p.code.finish();
    p.host = [&](Proc &g) { g.host.add("/big", false, big); };
    ends_as_at_hand(p);
    const Outcome want = outcome(p, nullptr);
    CHECK_EQ(want.out == big.substr((below - 8) * kPage), true);
    CHECK_EQ(want.x.at(0), call == 0 ? heap + kMiB : call == 2 ? 0 : heap);   // x19: the call succeeded
  }
}

// With exact_budget the turns of the threads are the same whether or not a step ends asking for pages: an instruction that needs a page that is not
// at hand runs again when it is, and its stretch is charged as in a run that had the page. Two processes compute, read pages of a lazy area that
// are in the source, and write a letter, the amounts differing from round to round; the order of the letters tells where every turn ended.
namespace {
void rounds_that_read(Guest &c, uint64_t seed, uint64_t letter, uint64_t first) {
  for (int i = 0; i < 6; i++) {
    seed = seed * 6364136223846793005ull + 1442695040888963407ull;
    const uint64_t iterations = 200000 + (seed >> 33) % 800000;
    for (int k = 0; k < 8; k++) {
      c.mov(9, iterations / 8);
      c.raw({0xf1000529u, 0x54ffffe1u});            // subs x9, x9, #1; b.ne .-4
      c.mov(9, (first + i * 8 + k) * kPage);
      c.raw({0x8b140129u, 0xf940012au});            // add x9, x9, x20; ldr x10, [x9]
    }
    c.sys(NR_write, {1, letter, 1});
  }
}
std::string letters_with_pages(bool late) {
  Proc g;
  g.exact_budget = 1;
  Guest c;
  c.sys(NR_mmap, {0, 2 * kMiB, 3, 0x22, ~0ull, 0}, 20);
  for (uint64_t i = 0; i < 96; i++) put64_at(c, 20, i * kPage, i + 1);
  c.spin();
  c.fork(19);
  rounds_that_read(c, 1, kD + 1, 48);   // the child writes 'b'
  c.finish();
  c.parent();
  rounds_that_read(c, 7, kD, 0);        // the parent writes 'a'
  c.sys(NR_wait4, {~0ull, 0, 0, 0}).finish();
  g.start(c, kMemSize, 0, kImage);
  to_pause(g, c);
  g.put(kD, "ab", 2);
  Late s;
  s.everything = !late;
  s.store.fill(g.p);
  REQUIRE_EQ(armu_linux_set_page_source(g.p, Late::give, &s), ARMU_OK);
  resume(g);
  uint64_t rounds = 0;
  for (int i = 0; i < 100000; i++) {
    g.run();
    if (g.result != ARMU_LINUX_FETCH) break;
    rounds++;
    for (const armu_fetch_request &q : requests_of(g))
      for (uint32_t k = 0; k < q.count; k++) s.at_hand.insert((uint64_t) q.block << 32 | (q.page + k));
  }
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(rounds > 0, late);
  return g.host.out;
}
}  // namespace

TEST_CASE("test_with_exact_budget_the_turns_are_the_same_whether_or_not_steps_end_asking_for_pages") {
  const std::string at_hand = letters_with_pages(false), fetched = letters_with_pages(true);
  CHECK_EQ(at_hand.size(), 12);
  CHECK_EQ(std::string(fetched.c_str()), at_hand.c_str());
  CHECK_EQ(at_hand.find("ab") != std::string::npos && at_hand.find("ba") != std::string::npos, true);
}

// A signal sent while contents are awaited waits for the contents: the thread that asked repeats its step first, and the signal is acted on after it.
TEST_CASE("test_a_signal_sent_while_contents_are_awaited_is_acted_on_after_the_step_that_asked") {
  Program p;
  p.code.spin().sys(NR_write, {1, kD + 100, 2 * kPage + 500}, 19).spin();
  Proc g;
  g.start(p.code, kMemSize, 0, kImage);
  to_pause(g, p.code);
  Late s;
  // The pages of the program are at hand; only the pages of the buffer are late, so the first return of ARMU_LINUX_FETCH is the write's.
  s.store.fill(g.p);
  for (const auto &page : s.store.pages) s.at_hand.insert(page.first);
  pattern(g, kD, 5 * kPage, 1);
  s.store.fill(g.p);
  REQUIRE_EQ(armu_linux_set_page_source(g.p, Late::give, &s), ARMU_OK);
  resume(g);
  g.run();
  REQUIRE_EQ(g.result, ARMU_LINUX_FETCH);
  CHECK_EQ(g.host.out.size(), 0);
  CHECK_EQ(armu_linux_send_signal(g.p, 0, 0, 9), ARMU_OK);
  for (int i = 0; i < 100 && g.result == ARMU_LINUX_FETCH; i++) {
    for (const armu_fetch_request &q : requests_of(g))
      for (uint32_t k = 0; k < q.count; k++) s.at_hand.insert((uint64_t) q.block << 32 | (q.page + k));
    g.run();
  }
  CHECK_EQ(g.host.out.size(), 2 * kPage + 500);
  CHECK_EQ(g.result, ARMU_LINUX_SIGNAL);
  CHECK_EQ(g.out.signal, 9);
}

namespace {
constexpr uint32_t kOwnerDied = 0x40000000u;
}  // namespace

// The end of a process by a fault walks its robust list: a head and two entries on three pages of the source, under limits that hold fewer
// pages than the walk and the faulting instruction need.
TEST_CASE("test_a_fault_that_ends_a_process_whose_robust_list_is_not_at_hand_ends_it") {
  const uint64_t head = kD, first = kD + kPage, second = kD + 2 * kPage;
  Program p;
  p.code.sys(NR_mmap, {0, 2 * kPage, 3, 0x21, ~0ull, 0}, 20).spin();
  p.code.fork();
  p.code.sys(NR_set_robust_list, {head, 24});
  p.code.mov(10, 101);                          // the tid of the child
  p.code.raw({0xb900028au, 0x9140068bu, 0xb900016au});   // str w10, [x20]; add x11, x20, #0x1000; str w10, [x11]
  poke(p.code, 8, 1);
  p.code.parent().sys(NR_wait4, {~0ull, 0, 0, 0});
  p.code.raw({ldrw(21, 20, 0), 0x9140068bu, ldrw(22, 11, 0)});
  p.code.finish();
  p.data = [=](Proc &g) {
    pattern(g, kD, 3 * kPage, 15);
    robust_head(g, head, first, g.x(20) - first, 0);
    put_u64(g, first, second);
    put_u64(g, second, head);
  };
  const Outcome want = outcome(p, nullptr);
  CHECK_EQ(want.x[2], kOwnerDied);   // x21
  CHECK_EQ(want.x[3], kOwnerDied);   // x22
  ends_as_at_hand(p);
}
