// Starts from hostile core files (include/armuser/diagnostics.h, "Starting from a core file"): each branch of the loader that refuses a core, taken
// by a core that a test makes for it, and each path that accepts one. The rule: a core gives the started run nothing a guest could not have reached
// by running under the configuration of the run, cannot crash, hang or exhaust the host, and a start that fails leaves the run as it was.
#include "core_cases.h"

using namespace core_start;

namespace {

struct Case {
  const char *name;
  std::function<void(Bytes &)> change;   // of the descriptor of the note ARMUSER
  int32_t want;
};

// Edits a field of the nth record of a tag.
std::function<void(Bytes &)> field(uint32_t tag, size_t nth, size_t at, uint64_t v, unsigned n) {
  return [=](Bytes &d) {
    Bytes p = payload_of(d, tag, nth);
    REQUIRE_LE(at + n, p.size());
    put_le(p, at, v, n);
    d = with_record(d, tag, nth, p);
  };
}
std::function<void(Bytes &)> replace(uint32_t tag, const Bytes &p) { return [=](Bytes &d) { d = with_record(d, tag, 0, p); }; }
// The record of a tag renamed to a tag no version uses: the record is not there for the decoder.
std::function<void(Bytes &)> drop(uint32_t tag) {
  return [=](Bytes &d) { d = with_record_as(d, tag, 0, 0x7000, payload_of(d, tag, 0)); };
}

void check_cases(const Bytes &core, const std::vector<Case> &cases, const std::function<void(Run &)> &prepare = nullptr) {
  for (const Case &k : cases) {
    Run s;
    if (prepare) prepare(s);
    const int32_t r = s.start(with_note(core, k.change));
    CHECK_MESSAGE(r == k.want, std::string(k.name), ": ", s.message());
    CHECK_EQ(s.file.outside, 0u);
    if (r == ARMU_OK) {
      resume(s.g);
      CHECK_MESSAGE(ends_within_bounds(s.g), k.name);
    }
  }
}

}  // namespace

// The core every test of this file edits: it starts, and the run ends as the program does.
TEST_CASE("test_the_rich_core_has_a_record_of_every_tag_and_starts") {
  const Bytes core = rich_core();
  const Bytes d = note_desc(core, "ARMUSER", kArmuserType);
  for (uint32_t tag = kTagThread; tag <= kTagGuards; tag++) {
    const std::vector<Rec> rs = records_of(d);
    const Rec *r = record(rs, tag, 0);
    CAPTURE(tag);
    REQUIRE(r != nullptr);
    if (tag != kTagSched && tag != kTagClock && tag != kTagSigactions && tag != kTagRanges) CHECK_GT(r->len, 0u);
  }
  CHECK_GE(file_of_kind(d, 2), 0);
  CHECK_GE(file_of_kind(d, 3), 0);
  Run s;
  { const int32_t r = s.start(core); REQUIRE_MESSAGE(r == ARMU_OK, s.message()); }
  resume(s.g);
  s.g.run();
  CHECK_EQ(s.g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(s.g.status, 0);
}

// The refusals of the note that only its decoder makes: lists longer than a process has, lengths that are no whole number of entries.
TEST_CASE("test_a_note_of_armuser_that_does_not_decode_is_refused") {
  const Bytes core = rich_core();
  const Bytes thread = payload_of(note_desc(core, "ARMUSER", kArmuserType), kTagThread, 0);
  Bytes vm_many;   // more mappings than a process has
  for (uint64_t i = 0; i < 65531; i++) {
    Bytes e(32, 0);
    put_le(e, 0, 0x100000 + 0x2000 * i, 8);
    put_le(e, 8, 0x101000 + 0x2000 * i, 8);
    vm_many.insert(vm_many.end(), e.begin(), e.end());
  }
  const std::vector<Case> cases = {
      {"more threads than a process has", [&](Bytes &d) { for (int i = 0; i < 1537; i++) d = with_appended(d, kTagThread, Bytes(thread.begin(), thread.begin() + 80)); }, ARMU_ERR_FORMAT},
      {"signal information that is no whole number of entries", [](Bytes &d) { d = with_appended(d, kTagSiginfo, Bytes(41, 0)); }, ARMU_ERR_FORMAT},
      {"more than 64 signal records for one thread", [](Bytes &d) {
         Bytes extra(64 * 40);
         for (unsigned i = 0; i < 64; ++i) {
           put_le(extra, i * 40, 1, 4);
           put_le(extra, i * 40 + 4, i + 1, 4);
         }
         d = with_appended(d, kTagSiginfo, extra);
       }, ARMU_ERR_FORMAT},
      {"more mappings than a process has", [&](Bytes &d) { d = with_record(d, kTagVm, 0, vm_many); }, ARMU_ERR_FORMAT},
      {"descriptors that are no whole number of entries", [](Bytes &d) { d = with_appended(d, kTagFd, Bytes(17, 0)); }, ARMU_ERR_FORMAT},
      {"scheduler counters short of seven", replace(kTagSched, pairs_of({{0, 0}, {0, 0}, {0, 0}})), ARMU_ERR_FORMAT},
      {"pairs that are no whole number of pairs", [](Bytes &d) { Bytes p = payload_of(d, kTagMaps); p.push_back(0); d = with_record(d, kTagMaps, 0, p); }, ARMU_ERR_FORMAT},
      {"a header longer than the descriptor", [](Bytes &d) { put_le(d, 0, d.size() + 1, 4); }, ARMU_ERR_FORMAT},
      {"a descriptor cut in its header", [](Bytes &d) { d.resize(60); }, ARMU_ERR_FORMAT},
      {"a record longer than the descriptor", [](Bytes &d) { put_le(d, records_of(d).back().at + 4, 0x10000, 4); }, ARMU_ERR_FORMAT},
      {"a range list past the five lists", [](Bytes &d) { Bytes p(8, 0); put_le(p, 0, 5, 8); d = with_appended(d, kTagRanges, p); }, ARMU_ERR_FORMAT},
      {"a range list without its number", [](Bytes &d) { d = with_appended(d, kTagRanges, Bytes(4, 0)); }, ARMU_ERR_FORMAT},
      {"a lent page past 2^32 pages of the block", replace(kTagLent, pairs_of({{0x10000000, 1ull << 32}})), ARMU_ERR_FORMAT},
      {"clock pairs short of five", replace(kTagClock, pairs_of({{0, 0}, {0, 0}})), ARMU_ERR_FORMAT},
      {"a second count of tasks", [](Bytes &d) { d = with_appended(d, kTagTasks, pairs_of({{1, 100}})); }, ARMU_ERR_FORMAT},
      {"a zero count of tasks", replace(kTagTasks, pairs_of({{0, 100}})), ARMU_ERR_FORMAT},
      {"a last pid at pid_max", replace(kTagTasks, pairs_of({{1, 1 << 22}})), ARMU_ERR_FORMAT},
      // A later version adds tags: a record of a tag the decoder does not know is skipped.
      {"a record of a tag no version has yet", [](Bytes &d) { d = with_appended(d, 99, Bytes(24, 7)); }, ARMU_OK},
  };
  check_cases(core, cases);
}

// Every record cut short, at each length below its own: the start returns, refuses what does not decode, and a run it starts ends within bounds.
TEST_CASE("test_a_note_of_armuser_with_each_record_cut_short_is_refused_or_runs") {
  const Bytes core = rich_core();
  const Bytes d = note_desc(core, "ARMUSER", kArmuserType);
  const std::vector<Rec> rs = records_of(d);
  REQUIRE_GE(rs.size(), 14u);
  uint64_t starts = 0, refused = 0;
  for (size_t i = 0; i < rs.size(); i++) {
    const Rec &r = rs[i];
    size_t nth = 0;
    for (size_t j = 0; j < i; j++) nth += rs[j].tag == r.tag;
    // Every length up to 200 bytes, then every 8th: the fixed parts of every record lie in the first 136 bytes.
    for (size_t len = 0; len < r.len; len += len < 200 ? 1 : 8) {
      Run s;
      const Bytes cut = with_note(core, [&](Bytes &x) { Bytes p = payload_of(x, r.tag, nth); p.resize(len); x = with_record(x, r.tag, nth, p); });
      const int32_t res = s.start(cut);
      CAPTURE(r.tag);
      CAPTURE(len);
      CHECK_MESSAGE((res == ARMU_OK || res == ARMU_ERR_FORMAT || res == ARMU_ERR_UNIMPL), s.message());
      CHECK_EQ(s.file.outside, 0u);
      starts++;
      refused += res != ARMU_OK;
      if (res == ARMU_OK) {
        resume(s.g);
        CHECK(ends_within_bounds(s.g));
      }
    }
  }
  CHECK_GT(refused, 0u);
  MESSAGE(starts, " cut records, ", refused, " refused");
}

// What the note says of the process against what a process of the layer has, past the decoder.
TEST_CASE("test_a_note_of_armuser_that_names_what_no_process_has_is_refused") {
  const Bytes core = rich_core();
  const Bytes d = note_desc(core, "ARMUSER", kArmuserType);
  const Bytes thread = payload_of(d, kTagThread, 0);
  const int host = file_of_kind(d, 2), pipe = file_of_kind(d, 3);
  REQUIRE_GE(host, 0);
  REQUIRE_GE(pipe, 0);
  Bytes many_lazy;   // more lazy areas than a process has, in order and apart
  for (uint64_t i = 0; i < 65531; i++) {
    const Bytes p = pairs_of({{(1ull << 40) + 0x2000 * i, (1ull << 40) + 0x2000 * i + 0x1000}});
    many_lazy.insert(many_lazy.end(), p.begin(), p.end());
  }
  const auto vm_entry = [](uint64_t start, uint64_t end) {
    Bytes e(32, 0);
    put_le(e, 0, start, 8);
    put_le(e, 8, end, 8);
    return e;
  };
  const std::vector<Case> cases = {
      {"another number of threads than the core", [&](Bytes &d) { Bytes t = thread; put_le(t, 0, 99, 8); d = with_appended(d, kTagThread, t); }, ARMU_ERR_FORMAT},
      {"a thread that waits in a host call", field(kTagThread, 0, 56, 1, 4), ARMU_ERR_UNIMPL},
      {"a thread of a wait no version has", field(kTagThread, 0, 56, 7, 4), ARMU_ERR_UNIMPL},
      {"an eventfd, an epoll set or a socket", field(kTagFile, (size_t) host, 0, 0, 4), ARMU_ERR_UNIMPL},
      {"a file of a kind no version has", field(kTagFile, (size_t) host, 0, 99, 4), ARMU_ERR_UNIMPL},
      {"more lazy areas than a process has", replace(kTagLazy, many_lazy), ARMU_ERR_FORMAT},
      {"lent pages out of order", replace(kTagLent, pairs_of({{(1ull << 40) / 4096 + 1, 0}, {(1ull << 40) / 4096, 1}})), ARMU_ERR_FORMAT},
      {"an empty mapping", replace(kTagVm, vm_entry(0x100000, 0x100000)), ARMU_ERR_FORMAT},
      {"an unaligned mapping", replace(kTagVm, vm_entry(0x100000, 0x100800)), ARMU_ERR_FORMAT},
      {"a mapping past the address space", replace(kTagVm, vm_entry(1ull << 47, (1ull << 47) + 0x1000)), ARMU_ERR_FORMAT},
      {"no program", [](Bytes &d) { Bytes t = payload_of(d, kTagThread, 0); put_le(t, 96, 0, 8); put_le(t, 104, 0, 8); d = with_record(d, kTagThread, 0, t); }, ARMU_ERR_FORMAT},
      {"a pipe out of order", field(kTagFile, (size_t) pipe, 72, 5, 4), ARMU_ERR_FORMAT},
      // sigaltstack gives a stack of MINSIGSTKSZ bytes or more, or none: (0, 0).
      {"an alternate stack smaller than MINSIGSTKSZ", field(kTagThread, 0, 32, 1, 8), ARMU_ERR_FORMAT},
      {"an alternate stack of no size at an address", field(kTagThread, 0, 24, 0x10000, 8), ARMU_ERR_FORMAT},
      // What the start takes when the note leaves it out: the defaults of a new process.
      {"no clock", drop(kTagClock), ARMU_OK},
      {"no task counters", drop(kTagTasks), ARMU_OK},
      {"no signal actions", drop(kTagSigactions), ARMU_OK},
      {"signal actions of another size", [](Bytes &d) { Bytes a = payload_of(d, kTagSigactions); a.resize(64 * 32); d = with_record(d, kTagSigactions, 0, a); }, ARMU_OK},
      // A descriptor named twice: the second wins, as dup2 onto it would have it.
      {"one descriptor named twice", [](Bytes &d) { Bytes f = payload_of(d, kTagFd); const Bytes first(f.begin(), f.begin() + 16); f.insert(f.end(), first.begin(), first.end()); d = with_record(d, kTagFd, 0, f); }, ARMU_OK},
  };
  check_cases(core, cases);
  // More mappings than a process has, each in order and inside a memory of 256 MiB, where 65531 pages fit.
  Bytes many_maps;
  for (uint64_t i = 0; i < 65531; i++) {
    const Bytes p = pairs_of({{0x10000 + 0x1000 * i, 0x11000 + 0x1000 * i}});
    many_maps.insert(many_maps.end(), p.begin(), p.end());
  }
  Run s;
  s.cfg.memory_bytes = 256ull << 20;
  CHECK_EQ(s.start(with_note(core, [&](Bytes &d) { put_le(d, 8, 256ull << 20, 8); d = with_record(d, kTagMaps, 0, many_maps); })), ARMU_ERR_FORMAT);
  CHECK_NE(s.message().find("more mappings than a process has"), std::string::npos);
}

namespace {
// A payload of the record of protected ranges: start, end and bits of each.
Bytes ranges_of(std::initializer_list<std::array<uint64_t, 3>> l) {
  Bytes b(24 * l.size());
  size_t i = 0;
  for (const auto &r : l) {
    for (size_t k = 0; k < 3; k++) put_le(b, i + 8 * k, r[k], 8);
    i += 24;
  }
  return b;
}
constexpr uint64_t kLazyFrom = 1ull << 41, kLazyTo = 1ull << 47, kPastEnd = 8;
}  // namespace

TEST_CASE("test_a_note_of_armuser_with_protected_ranges_no_process_has_is_refused") {
  const Bytes core = rich_core();
  constexpr uint64_t a = kLazyFrom;
  Bytes many;   // more ranges than a process has, in order and apart
  for (uint64_t i = 0; i <= 2 * 65530; i++) {
    const Bytes r = ranges_of({{a + 0x2000 * i, a + 0x1000 + 0x2000 * i, 0}});
    many.insert(many.end(), r.begin(), r.end());
  }
  const std::vector<Case> cases = {
      {"no whole number of ranges", replace(kTagGuards, Bytes(25, 0)), ARMU_ERR_FORMAT},
      {"more ranges than a process has", replace(kTagGuards, many), ARMU_ERR_FORMAT},
      {"an empty range", replace(kTagGuards, ranges_of({{a, a, 0}})), ARMU_ERR_FORMAT},
      {"ranges out of order", replace(kTagGuards, ranges_of({{a + 0x2000, a + 0x3000, 0}, {a, a + 0x1000, 0}})), ARMU_ERR_FORMAT},
      {"ranges that overlap", replace(kTagGuards, ranges_of({{a, a + 0x2000, 0}, {a + 0x1000, a + 0x3000, 1}})), ARMU_ERR_FORMAT},
      {"an unaligned range", replace(kTagGuards, ranges_of({{a, a + 0x800, 0}})), ARMU_ERR_FORMAT},
      {"a range past the lazy areas", replace(kTagGuards, ranges_of({{a, 1ull << 48, 0}})), ARMU_ERR_FORMAT},
      {"a range of every right", replace(kTagGuards, ranges_of({{a, a + 0x1000, 7}})), ARMU_ERR_FORMAT},
      {"bits that are no protection", replace(kTagGuards, ranges_of({{a, a + 0x1000, 16}})), ARMU_ERR_FORMAT},
  };
  check_cases(core, cases);
}

// The pages past the end of a file take no memory, so no page of the block bounds the walk of a segment over them: the range does. A start that
// walks such a segment page by page, 2^35 pages here, hangs; the limit of the case only detects that.
TEST_CASE("test_a_segment_over_a_vast_range_past_the_end_of_a_file_is_passed_in_one_step" * doctest::timeout(20)) {
  const Bytes core = rich_core();
  const uint64_t lazy = last_load(core);
  REQUIRE_GE(lazy, 1ull << 40);
  uint64_t end = 0;
  constexpr uint64_t size = (1ull << 47) - kLazyFrom;
  const Bytes vast = with_segment(with_note(core, replace(kTagGuards, ranges_of({{kLazyFrom, kLazyTo, kPastEnd}}))), lazy, [&](Bytes &b, uint64_t at) {
    put_le(b, at + 16, kLazyFrom, 8);
    put_le(b, at + 32, size, 8);
    put_le(b, at + 40, size, 8);
    end = core_reader::le(b, at + 8, 8) + size;
  });
  Run s;
  const int32_t r = s.start(vast, std::max<uint64_t>(end, vast.size()));
  CHECK_MESSAGE(r == ARMU_OK, s.message());
  CHECK_EQ(s.file.outside, 0u);
}

// Files of the note opened by their path, as the open of the guest gave them: for writing, for reading and writing, with O_PATH alone, a directory,
// and a file the host does not open at the start.
TEST_CASE("test_a_note_of_armuser_reopens_its_files_as_their_open_gave_them") {
  const Bytes core = rich_core();
  const Bytes d = note_desc(core, "ARMUSER", kArmuserType);
  const size_t host = (size_t) file_of_kind(d, 2);
  const auto flags = [&](uint32_t status, uint32_t hflags) {
    return [=](Bytes &x) { Bytes p = payload_of(x, kTagFile, host); put_le(p, 4, status, 4); put_le(p, 8, hflags, 4); x = with_record(x, kTagFile, host, p); };
  };
  const std::vector<Case> cases = {
      {"open for writing", flags(1, 1), ARMU_OK},
      {"open for reading and writing", flags(2, 2), ARMU_OK},
      {"O_PATH alone", flags(010000000, 0), ARMU_OK},
      {"O_PATH with O_APPEND of the host", flags(010000000, ARMU_HOST_O_APPEND), ARMU_ERR_FORMAT},
      {"an access mode the host flags do not have", flags(1, 0), ARMU_ERR_FORMAT},
  };
  check_cases(core, cases);
  // The host does not open /f at the start: it is described by its path, without an identity, so that its first use fails unless the host can prove
  // it is the same file then.
  {
    Run s;
    s.g.host.broken_open = "/f";
    s.g.host.broken_error = -ARMU_ERRNO_EIO;
    { const int32_t r = s.start(core); CHECK_MESSAGE(r == ARMU_OK, s.message()); }
  }
  // A link at the end of a path the open does not follow: the open does not reach a file.
  {
    Run s;
    s.g.host.files["/f"].link = true;
    s.g.host.files["/f"].data = "/g";
    s.g.host.broken_open = "/f";
    s.g.host.broken_error = -ARMU_ERRNO_ELOOP;
    CHECK_EQ(s.start(with_note(core, flags(0, ARMU_HOST_O_NOFOLLOW))), ARMU_ERR_FORMAT);
    CHECK_NE(s.message().find("does not reach"), std::string::npos);
  }
}

// The signal information a note keeps for the process and for each thread: the pending signals of the rich core are delivered with it once unblocked.
TEST_CASE("test_a_note_of_armuser_keeps_the_signal_information_of_the_process_and_of_its_threads") {
  const Bytes core = rich_core();
  const Bytes d = note_desc(core, "ARMUSER", kArmuserType);
  const Bytes infos = payload_of(d, kTagSiginfo);
  REQUIRE_EQ(infos.size(), 80u);
  CHECK_EQ(core_reader::le(infos, 0, 4), 0u);    // SIGUSR1 of the process
  CHECK_EQ(core_reader::le(infos, 4, 4), 10u);
  CHECK_EQ(core_reader::le(infos, 40, 4), 1u);   // SIGUSR2 of thread 0
  CHECK_EQ(core_reader::le(infos, 44, 4), 12u);
  Run s;
  { const int32_t r = s.start(core); REQUIRE_MESSAGE(r == ARMU_OK, s.message()); }
  resume(s.g);
  CHECK(ends_within_bounds(s.g));
}

// The standard notes of a core of another kernel, each malformed: refused as a malformed core, or as one the layer does not start.
TEST_CASE("test_a_foreign_core_with_hostile_standard_notes_is_refused") {
  const Bytes core = foreign(rich_core());
  const Bytes file = note_desc(core, "CORE", kNtFile);
  REQUIRE_GE(core_reader::le(file, 0, 8), 1u);
  struct Fc {
    const char *name;
    std::function<void(Bytes &)> change;
    int32_t want;
  };
  const std::vector<Fc> cases = {
      {"NT_FILE without its count", [](Bytes &b) { b.resize(8); }, ARMU_ERR_FORMAT},
      {"NT_FILE without its page size", [](Bytes &b) { b.resize(12); }, ARMU_ERR_FORMAT},
      {"NT_FILE of a page size that is no power of two", [](Bytes &b) { put_le(b, 8, 4097, 8); }, ARMU_ERR_FORMAT},
      {"NT_FILE of a page size above 1 MiB", [](Bytes &b) { put_le(b, 8, 2u << 20, 8); }, ARMU_ERR_FORMAT},
      {"NT_FILE of more entries than its bytes", [](Bytes &b) { put_le(b, 0, b.size() / 24, 8); }, ARMU_ERR_FORMAT},
      {"NT_FILE of fewer names than entries", [](Bytes &b) { const uint64_t n = core_reader::le(b, 0, 8); b.resize(16 + 24 * n); }, ARMU_ERR_FORMAT},
      {"NT_FILE of an offset past 2^64 bytes", [](Bytes &b) { put_le(b, 16 + 16, 1ull << 60, 8); }, ARMU_ERR_FORMAT},
  };
  for (const Fc &k : cases) {
    Run s;
    const int32_t r = s.start(with_note_of(core, "CORE", kNtFile, k.change));
    CHECK_MESSAGE(r == k.want, std::string(k.name), ": ", s.message());
    CHECK_EQ(s.file.outside, 0u);
  }
}

// The pages a core of another kernel leaves out of a mapping of a file are the file's, each page of it.
TEST_CASE("test_a_foreign_core_takes_every_page_it_left_out_from_its_file") {
  {
    uint64_t mapped = 0;
    const Bytes core = foreign_core_of_two_pages(&mapped);
    Run s;
    { const int32_t r = s.start(core); REQUIRE_MESSAGE(r == ARMU_OK, s.message()); }
    resume(s.g);
    s.g.run();
    CHECK_EQ(s.g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(s.g.status, 'g');
  }
  // An offset near 2^64 in NT_FILE: the page of the second page of the mapping would lie past the largest offset of a file.
  uint64_t mapped = 0;
  const Bytes core = foreign_core_of_two_pages(&mapped);
  Run s;
  const Bytes far = with_note_of(core, "CORE", kNtFile, [&](Bytes &b) {
    for (size_t i = 0; i < core_reader::le(b, 0, 8); i++)
      if (core_reader::le(b, 16 + 24 * i, 8) == mapped) return put_le(b, 32 + 24 * i, ~0ull >> 12, 8);
    FAIL("no entry of the mapping");
  });
  CHECK_EQ(s.start(far), ARMU_ERR_FORMAT);
  CHECK_NE(s.message().find("offset past the largest"), std::string::npos);
}

namespace {

// The descriptor of NT_AUXV with the value of an entry of a type changed, or its type when to_type is set.
std::function<void(Bytes &)> auxv_entry(uint64_t type, uint64_t value, bool to_type = false) {
  return [=](Bytes &b) {
    for (size_t at = 0; at + 16 <= b.size(); at += 16)
      if (core_reader::le(b, at, 8) == type) {
        put_le(b, to_type ? at : at + 8, value, 8);
        return;
      }
    FAIL("no auxiliary vector entry of type ", type);
  };
}

// Starts a run from core; the started run has the process pid when it is not 0, and ends as the program does.
void starts_and_exits(const Bytes &core, const std::string &name, int64_t pid = 0) {
  Run s;
  const int32_t r = s.start(core);
  REQUIRE_MESSAGE(r == ARMU_OK, name, ": ", s.message());
  if (pid != 0) {
    core_reader::File f;
    const int32_t w = armu_linux_core_write(s.g.p, pid, core_reader::File::sink, &f, nullptr);
    CHECK_MESSAGE(w == ARMU_OK, name, " ", w);
  }
  resume(s.g);
  s.g.run();
  CHECK_MESSAGE(s.g.result == ARMU_LINUX_EXIT, name);
  CHECK_MESSAGE(s.g.status == 0, name);
}

}  // namespace

// A core of another kernel without what the layer derives the process from (NT_FILE, NT_PRPSINFO, AT_PHDR): the start derives it from what is left.
TEST_CASE("test_a_foreign_core_without_some_standard_notes_starts_from_the_rest") {
  const Bytes core = foreign(rich_core());
  starts_and_exits(core, "the whole core", 100);
  starts_and_exits(without_notes(core, "CORE", kNtFile), "no NT_FILE: the program is the segment of the entry point");
  starts_and_exits(with_note_of(core, "CORE", kNtAuxv, auxv_entry(3, 0x7777, true)), "no AT_PHDR: the program is the file of the entry point");
  starts_and_exits(with_note_of(core, "CORE", kNtPrpsinfo, [](Bytes &b) { b.resize(100); }), "an NT_PRPSINFO too short to read");
  // Without NT_PRPSINFO, or with one of no pid, the process has the ids of the first NT_PRSTATUS, as its first thread has; a process of no id
  // there either takes the first pid of a run.
  starts_and_exits(without_notes(core, "CORE", kNtPrpsinfo), "no NT_PRPSINFO", 100);
  starts_and_exits(with_note_of(without_notes(core, "CORE", kNtPrpsinfo), "CORE", kNtPrstatus, [](Bytes &b) { put_le(b, 32, 77, 4); }), "no NT_PRPSINFO, pid 77 in NT_PRSTATUS", 77);
  const Bytes no_ids = with_note_of(core, "CORE", kNtPrpsinfo, [](Bytes &b) { for (size_t at = 24; at < 40; at++) b[at] = 0; });
  starts_and_exits(with_note_of(no_ids, "CORE", kNtPrstatus, [](Bytes &b) { put_le(b, 32, 77, 4); }), "an NT_PRPSINFO of no pid", 77);
  starts_and_exits(with_note_of(no_ids, "CORE", kNtPrstatus, [](Bytes &b) { put_le(b, 32, 0, 4); }), "no pid in either note", 100);
  // A second note of a kind: the first counts, as a reader of a kernel's core takes it.
  {
    std::vector<Note> notes = notes_of(core);
    notes.push_back({"CORE", kNtFile, Bytes(5, 0xff)});
    starts_and_exits(with_notes(core, notes), "a second NT_FILE");
  }
  // No segment holds the entry point and no file names it: the start does not know the program.
  {
    Run s;
    CHECK_EQ(s.start(with_note_of(without_notes(core, "CORE", kNtFile), "CORE", kNtAuxv, auxv_entry(9, 0x7000000))), ARMU_ERR_UNIMPL);
    CHECK_NE(s.message().find("entry point"), std::string::npos);
  }
}

TEST_CASE("test_a_core_with_duplicate_process_notes_is_refused") {
  const Bytes core = rich_core();
  for (const auto &note : notes_of(core)) {
    if (note.name != "ARMUSER" && note.type != kNtPrpsinfo) continue;
    auto notes = notes_of(core);
    notes.push_back(note);
    Run s;
    CHECK_EQ(s.start(with_notes(core, notes)), ARMU_ERR_FORMAT);
  }
}

// A core of another kernel of a process that grew its break: the heap of the started run is that segment, and brk answers as in the run that wrote it.
TEST_CASE("test_a_foreign_core_finds_the_heap_among_its_segments") {
  Guest c;
  c.sys(NR_brk, {0}, 19);
  c.raw({0x91404260u});   // add x0, x19, #0x10, lsl #12: 64 KiB more
  c.mov(8, NR_brk);
  c.raw({kSvc});
  put64_at(c, 19, 0x8000, 0x77);
  c.spin();
  c.sys(NR_brk, {0}, 21);
  c.raw({0xcb1302a0u});   // sub x0, x21, x19: what the break grew by
  c.raw({0xd34cfc00u});   // lsr x0, x0, #12: in pages
  c.mov(8, NR_exit_group);
  c.raw({kSvc});
  Proc whole;
  whole.start(c);
  to_pause(whole, c);
  // The program as Linux names it: every segment of its image is a mapping of its file. The image the tests load from memory has a file name only for
  // its first page.
  const Bytes core = with_note_of(foreign(core_of(whole)), "CORE", kNtFile, [](Bytes &b) {
    REQUIRE_EQ(core_reader::le(b, 16, 8), 0x400000u);
    put_le(b, 24, kBrk0, 8);
  });
  resume(whole);
  whole.run();
  REQUIRE_EQ(whole.result, ARMU_LINUX_EXIT);
  REQUIRE_EQ(whole.status, 16);
  Run s;
  { const int32_t r = s.start(core); REQUIRE_MESSAGE(r == ARMU_OK, s.message()); }
  resume(s.g);
  s.g.run();
  CHECK_EQ(s.g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(s.g.status, whole.status);
}

namespace {

// A core of two threads, each at a `b .`.
Bytes two_thread_core() {
  Guest c;
  thread(c, 0, kStacks);
  c.spin();
  c.parent();
  c.mov(10, 1u << 16);
  c.raw({0xd100054au, 0xb5ffffeau});   // sub x10, x10, #1; cbnz x10, back: the new thread reaches its `b .`
  c.spin();
  c.sys(NR_exit_group, {0});
  Proc whole;
  whole.start(c, kMemSize, kWords);
  to_pause(whole, c);
  const Bytes core = core_of(whole);
  REQUIRE_EQ(notes_of(core).size() > 0, true);
  return core;
}

}  // namespace

// The threads of a core of another kernel: each takes its thread id, a thread of none takes the pid, and two threads of one id are refused.
TEST_CASE("test_a_foreign_core_of_two_threads_gives_each_its_id") {
  const Bytes original = two_thread_core();
  const Bytes core = foreign(original);
  const core_reader::Core parsed(core);
  REQUIRE_EQ(parsed.of(core_reader::NT_PRSTATUS).size(), 2u);
  {
    Run s;
    const int32_t r = s.start(core);
    CHECK_MESSAGE(r == ARMU_OK, s.message());
  }
  // The second NT_PRSTATUS of the file names no thread id (0): it takes the pid, which the first thread has.
  const auto second_tid = [&](uint32_t tid) {
    std::vector<Note> notes = notes_of(core);
    int seen = 0;
    for (Note &n : notes)
      if (n.name == "CORE" && n.type == kNtPrstatus && seen++ == 1) put_le(n.desc, 32, tid, 4);
    return with_notes(core, notes);
  };
  const int64_t first = (int64_t) core_reader::prstatus_pid(*parsed.of(core_reader::NT_PRSTATUS)[0]);
  for (const auto &input : {second_tid(1), with_note(original, field(kTagThread, 1, 0, 1, 8))}) {
    Run s;
    CHECK_EQ(s.start(input), ARMU_ERR_FORMAT);
  }
  for (uint32_t tid : {0u, (uint32_t) first}) {
    Run s;
    CAPTURE(tid);
    CHECK_EQ(s.start(second_tid(tid)), ARMU_ERR_FORMAT);
    CHECK_NE(s.message().find("one thread id"), std::string::npos);
  }
  // The reader used alone gives the registers of either thread.
  for (uint32_t i : {0u, 1u}) {
    armu_config cfg = ARMU_CONFIG_INIT;
    armu_engine *e = nullptr;
    REQUIRE_EQ(armu_engine_new(&cfg, &e), ARMU_OK);
    Blob b;
    b.bytes = core;
    armu_cpu_state st;
    CHECK_EQ(armu_elf_core_load(e, core.size(), Blob::read, &b, i, &st), ARMU_OK);
    CHECK_EQ(st.pc, core_reader::prstatus_reg(*parsed.of(core_reader::NT_PRSTATUS)[i], 32));
    armu_engine_free(e);
  }
}

// Segments and counts of a core that a process of the layer does not have: refused before the start walks them.
TEST_CASE("test_a_core_with_segments_or_counts_a_process_does_not_have_is_refused") {
  const Bytes core = rich_core();
  // A segment of 1 GiB in the lazy range, every byte in the file (which is told to be that large): more pages than the block of the run.
  {
    const uint64_t lazy = last_load(core);
    REQUIRE_GE(lazy, 1ull << 40);
    uint64_t end = 0;
    const Bytes big = with_segment(foreign(core), lazy, [&](Bytes &b, uint64_t at) {
      put_le(b, at + 16, (1ull << 47) - (1ull << 30), 8);   // below the end of the lazy range
      put_le(b, at + 32, 1ull << 30, 8);
      put_le(b, at + 40, 1ull << 30, 8);
      end = core_reader::le(b, at + 8, 8) + (1ull << 30);
    });
    Run s;
    CHECK_EQ(s.start(big, std::max<uint64_t>(end, big.size())), ARMU_ERR_UNIMPL);
    CHECK_NE(s.message().find("do not fit the block"), std::string::npos);
    CHECK_EQ(s.file.outside, 0u);
  }
  // A segment below the memory, of a core of another kernel: neither in the memory nor in the lazy range.
  {
    Run s;
    CHECK_EQ(s.start(with_segment(foreign(core), first_load(core), [](Bytes &b, uint64_t at) { put_le(b, at + 16, 0, 8); })), ARMU_ERR_UNIMPL);
    CHECK_NE(s.message().find("lies outside the memory"), std::string::npos);
  }
  // Contents at the largest offsets of a file of 2^64 - 1 bytes: no page lies past 2^64.
  {
    Run s;
    const uint64_t first = first_load(core);
    const Bytes far = with_segment(core, first, [](Bytes &b, uint64_t at) { put_le(b, at + 8, ~0ull - 4095, 8); put_le(b, at + 32, 8, 8); });
    CHECK_EQ(s.start(far, ~0ull), ARMU_ERR_FORMAT);
    CHECK_NE(s.message().find("past the largest offset"), std::string::npos);
    CHECK_EQ(s.file.outside, 0u);
  }
  // More threads than a process of the layer has: 1537 notes NT_PRSTATUS.
  {
    std::vector<Note> notes = notes_of(core);
    const Note prstatus = notes[0];
    REQUIRE_EQ(prstatus.type, kNtPrstatus);
    for (int i = 0; i < 1536; i++) notes.push_back(prstatus);
    Run s;
    CHECK_EQ(s.start(with_notes(core, notes)), ARMU_ERR_FORMAT);
    CHECK_NE(s.message().find("threads"), std::string::npos);
  }
  // More segments than a process of the layer maps: 65547 empty segments in order, numbered with PN_XNUM.
  {
    Bytes b = core;
    const uint64_t phoff = core_reader::le(core, 32, 8), n = 65547;
    const Bytes note(core.begin() + phoff, core.begin() + phoff + 56);   // the PT_NOTE header
    const uint64_t at = b.size();
    b.insert(b.end(), note.begin(), note.end());
    for (uint64_t i = 0; i < n; i++) {
      Bytes ph(56, 0);
      put_le(ph, 0, 1, 4);
      put_le(ph, 16, (1ull << 40) + 4096 * i, 8);
      put_le(ph, 40, 4096, 8);
      b.insert(b.end(), ph.begin(), ph.end());
    }
    Bytes sh(64, 0);
    put_le(sh, 44, n + 1, 4);
    const uint64_t shoff = b.size();
    b.insert(b.end(), sh.begin(), sh.end());
    put_le(b, 32, at, 8);
    put_le(b, 40, shoff, 8);
    put_le(b, 56, 0xffff, 2);
    put_le(b, 58, 64, 2);
    Run s;
    CHECK_EQ(s.start(b), ARMU_ERR_UNIMPL);
    CHECK_NE(s.message().find("segments"), std::string::npos);
  }
  // A note of more than the 64 MiB the layer reads: the last note claims it, past the bytes the file is told to have.
  {
    std::vector<Note> notes;
    for (const Note &n : notes_of(core))
      if (!(n.name == "CORE" && n.type == kNtFile)) notes.push_back(n);
    Bytes b = with_notes(core, notes);
    const uint64_t phoff = core_reader::le(b, 32, 8), filesz = core_reader::le(b, phoff + 32, 8);
    const uint64_t big = (64ull << 20) + 4;
    Bytes h(20, 0);
    put_le(h, 0, 5, 4);
    put_le(h, 4, big, 4);
    put_le(h, 8, kNtFile, 4);
    memcpy(h.data() + 12, "CORE", 4);
    b.insert(b.end(), h.begin(), h.end());
    put_le(b, phoff + 32, filesz + 20 + big, 8);
    put_le(b, phoff + 40, filesz + 20 + big, 8);
    Run s;
    CHECK_EQ(s.start(b, b.size() + big), ARMU_ERR_UNIMPL);
    CHECK_NE(s.message().find("64"), std::string::npos);
    CHECK_EQ(s.file.outside, 0u);
  }
}

// Notes of the reader that it refuses (an NT_FPREGSET or NT_ARM_TLS too short) or does not take for a thread (a name without its NUL, with a NUL
// inside it, or longer than 64 bytes): the reader used alone and the start agree.
TEST_CASE("test_the_core_reader_refuses_short_register_notes_and_names_it_cannot_tell_apart") {
  const Bytes core = rich_core();
  const auto load = [](const Bytes &b) {
    armu_config cfg = ARMU_CONFIG_INIT;
    armu_engine *e = nullptr;
    REQUIRE_EQ(armu_engine_new(&cfg, &e), ARMU_OK);
    Blob f;
    f.bytes = b;
    armu_cpu_state st;
    const int32_t r = armu_elf_core_load(e, b.size(), Blob::read, &f, 0, &st);
    armu_engine_free(e);
    CHECK_EQ(f.outside, 0u);
    return r;
  };
  // The first note NT_PRSTATUS with its name rewritten: namesz and the 8 bytes of the name field.
  const auto prstatus_named = [&](uint32_t namesz, const char (&name)[9]) {
    Bytes b = with_notes(core, notes_of(core));
    const uint64_t phoff = core_reader::le(b, 32, 8), at = core_reader::le(b, phoff + 8, 8);
    REQUIRE_EQ(core_reader::le(b, at + 8, 4), kNtPrstatus);
    put_le(b, at, namesz, 4);
    memcpy(b.data() + at + 12, name, 8);
    return b;
  };
  // Each case makes its core when it runs: a core is 14 MiB, and the cases together do not fit the memory of a WebAssembly build.
  struct Rc {
    const char *name;
    std::function<Bytes()> core;
    int32_t want;
  };
  std::vector<Note> long_name = notes_of(core);
  long_name[0].name = std::string(65, 'C');
  std::vector<Note> other = notes_of(core);
  other.push_back({std::string(64, 'N'), 1, Bytes(8, 0)});
  const std::vector<Rc> cases = {
      {"an NT_FPREGSET of 527 bytes", [&] { return with_note_of(core, "CORE", kNtFpregset, [](Bytes &b) { b.resize(527); }); }, ARMU_ERR_FORMAT},
      {"an NT_ARM_TLS of 7 bytes", [&] { return with_note_of(core, "LINUX", kNtArmTls, [](Bytes &b) { b.resize(7); }); }, ARMU_ERR_FORMAT},
      {"the thread's note named without its NUL", [&] { return prstatus_named(8, "CORE\0\0\0X"); }, ARMU_ERR_FORMAT},
      {"the thread's note named with a NUL inside", [&] { return prstatus_named(8, "CO\0E\0\0\0\0"); }, ARMU_ERR_FORMAT},
      {"the thread's note named by more than 64 bytes", [&] { return with_notes(core, long_name); }, ARMU_ERR_FORMAT},
      {"a note of another name of 64 bytes", [&] { return with_notes(core, other); }, ARMU_OK},
  };
  for (const Rc &k : cases) {
    const Bytes c = k.core();
    CHECK_MESSAGE(load(c) == k.want, k.name);
    Run s;
    CHECK_MESSAGE(s.start(c) == k.want, k.name, ": ", s.message());
  }
  // A program header of a kind the reader does not read: skipped.
  const uint64_t phoff = core_reader::le(core, 32, 8);
  Bytes skipped = core;
  const core_reader::Core parsed(core);
  put_le(skipped, phoff + 56 * (parsed.phnum - 1), 6, 4);   // the last PT_LOAD as PT_PHDR
  CHECK_EQ(load(skipped), ARMU_OK);
  // A read function that answers a positive value: no code of the header, refused as an argument.
  Blob f;
  f.bytes = core;
  f.fail_at = 1;
  f.fail = 1;
  armu_config cfg = ARMU_CONFIG_INIT;
  armu_engine *e = nullptr;
  REQUIRE_EQ(armu_engine_new(&cfg, &e), ARMU_OK);
  armu_cpu_state st;
  CHECK_EQ(armu_elf_core_load(e, core.size(), Blob::read, &f, 0, &st), ARMU_ERR_ARG);
  armu_engine_free(e);
  Run s;
  s.file.fail_at = 1;
  s.file.fail = 1;
  CHECK_EQ(s.start(core), ARMU_ERR_ARG);
}

// A start refused for the state of the run: ended, recording first touches, inside a call on the same run.
TEST_CASE("test_a_start_from_a_core_is_refused_for_the_state_of_the_run") {
  const Bytes core = rich_core();
  {
    Guest g;
    g.sys(NR_exit_group, {3});
    Proc ended;
    ended.start(g);
    ended.run();
    REQUIRE_EQ(ended.result, ARMU_LINUX_EXIT);
    Blob b;
    b.bytes = core;
    CHECK_EQ(armu_linux_exec_core(ended.p, core.size(), Blob::read, &b), ARMU_ERR_STATE);
    CHECK_NE(std::string(armu_linux_message(ended.p)).find("has ended"), std::string::npos);
  }
  {
    Run s;
    s.cfg.first_touch_frames = 4;
    CHECK_EQ(s.start(core), ARMU_ERR_UNIMPL);
    CHECK_NE(s.message().find("first touches"), std::string::npos);
  }
  {
    // The read function calls the layer on the run it reads for: that call is refused, and the start goes on.
    Run s;
    int32_t inner = 0;
    s.file.on_read = [&] {
      if (inner == 0) inner = armu_linux_exec_core(s.g.p, core.size(), Blob::read, &s.file);
    };
    { const int32_t r = s.start(core); CHECK_MESSAGE(r == ARMU_OK, s.message()); }
    CHECK_EQ(inner, ARMU_ERR_BUSY);
  }
  {
    // A core of another machine.
    Bytes other = core;
    put_le(other, 18, 62, 2);
    Run s;
    CHECK_EQ(s.start(other), ARMU_ERR_UNIMPL);
    CHECK_NE(s.message().find("AArch64"), std::string::npos);
  }
}

// A read of the core that fails, at each read the start makes: the start returns the code of the read, and the run is as it was: a second start,
// whose reads succeed, starts it.
TEST_CASE("test_a_start_from_a_core_whose_read_fails_at_any_read_leaves_the_run_as_it_was") {
  const Bytes core = rich_core();
  uint64_t calls = 0;
  {
    Run s;
    REQUIRE_EQ(s.start(core), ARMU_OK);
    calls = s.file.calls;
  }
  REQUIRE_GT(calls, 4u);
  for (uint64_t k = 1; k <= calls; k++) {
    Run s;
    s.file.fail_at = k;
    CAPTURE(k);
    CHECK_EQ(s.start(core), ARMU_ERR_HOST);
    s.file.fail_at = 0;
    s.file.calls = 0;
    { const int32_t r = armu_linux_exec_core(s.g.p, core.size(), Blob::read, &s.file); CHECK_MESSAGE(r == ARMU_OK, s.message()); }
    resume(s.g);
    s.g.run();
    CHECK_EQ(s.g.result, ARMU_LINUX_EXIT);
  }
  MESSAGE(calls, " reads at the start, each failed once");
}

// The reads of a started run that fail when a page is brought in: of the core, through the caller's function, and of a file a core of another
// kernel names, which is gone. The run stops; it does not read another file or crash.
TEST_CASE("test_a_run_started_from_a_core_stops_when_a_page_cannot_be_read") {
  {
    const Bytes core = rich_core();
    Run s;
    REQUIRE_EQ(s.start(core), ARMU_OK);
    s.file.fail_at = s.file.calls + 1;
    resume(s.g);
    s.g.run();
    CHECK_EQ(s.g.result, ARMU_LINUX_STOP);
  }
  {
    uint64_t mapped = 0;
    const Bytes core = foreign_core_of_two_pages(&mapped);
    Run s;
    REQUIRE_EQ(s.start(core), ARMU_OK);
    s.g.host.files.erase("/g");
    resume(s.g);
    s.g.run();
    CHECK_EQ(s.g.result, ARMU_LINUX_STOP);
    CHECK_EQ(s.g.out.reason, (uint32_t) ARMU_STOP_HOST);
  }
}

namespace {

struct FieldRow {
  uint64_t tag, record, at, width, count, stride, value;
  int32_t want;
};
// The rows of core_fields.inc: those of the note ARMUSER (count 1), then those of the standard notes.
const FieldRow kArmuserFields[] = {
#define ARMUSER_FIELD(tag, record, at, width, value, want) {tag, record, at, width, 1, 0, value, want},
#define NOTE_FIELD(type, at, width, count, stride, value, want)
#include "core_fields.inc"
#undef ARMUSER_FIELD
#undef NOTE_FIELD
};
const FieldRow kNoteFields[] = {
#define ARMUSER_FIELD(tag, record, at, width, value, want)
#define NOTE_FIELD(type, at, width, count, stride, value, want) {type, 0, at, width, count, stride, value, want},
#include "core_fields.inc"
#undef ARMUSER_FIELD
#undef NOTE_FIELD
};

// Writes value to the width bytes at at: little endian up to 8 bytes, its low byte in each byte of a wider field.
void put_field(Bytes &b, uint64_t at, uint64_t width, uint64_t value) {
  REQUIRE_LE(at + width, b.size());
  if (width <= 8) put_le(b, at, value, (unsigned) width);
  else for (uint64_t i = 0; i < width; i++) b[at + i] = (uint8_t) value;
}

// The descriptor with the field of a row set to value.
Bytes with_armuser_field(const Bytes &d, const FieldRow &f, uint64_t value) {
  if (f.tag == 0) {
    Bytes out = d;
    put_field(out, f.at, f.width, value);
    return out;
  }
  const size_t nth = f.record >= 100 ? (size_t) file_of_kind(d, (uint32_t) (f.record - 100)) : (size_t) f.record;
  REQUIRE_LT(nth, 1000u);
  Bytes p = payload_of(d, (uint32_t) f.tag, nth);
  uint64_t at = f.at;
  if (f.tag == kTagFile && at == 89) at = 88 + core_reader::le(p, 76, 4);   // the bytes of a pipe follow its path
  put_field(p, at, f.width, value);
  return with_record(d, (uint32_t) f.tag, nth, p);
}

// The core with field i of a row of a standard note set to value.
Bytes with_note_field(const Bytes &core, const FieldRow &f, uint64_t i, uint64_t value) {
  if (f.tag == kNtAuxv) return with_note_of(core, "CORE", kNtAuxv, auxv_entry(f.at, value));
  return with_note_of(core, f.tag == kNtArmTls ? "LINUX" : "CORE", (uint32_t) f.tag, [&](Bytes &b) { put_field(b, f.at + i * f.stride, f.width, value); });
}

// Starts a run from core and checks the answer: a run that starts ends within bounds, and no read leaves the file.
void check_start(const Bytes &core, int32_t want, const std::string &what) {
  Run s;
  const int32_t r = s.start(core);
  CHECK_MESSAGE(r == want, what, ": ", s.message());
  CHECK_EQ(s.file.outside, 0u);
  if (r == ARMU_OK) {
    resume(s.g);
    CHECK_MESSAGE(ends_within_bounds(s.g), what);
  }
}

}  // namespace

TEST_CASE("test_each_field_of_a_core_changed_alone_gives_the_answer_its_row_names") {
  const Bytes core = rich_core();
  const Bytes d = note_desc(core, "ARMUSER", kArmuserType);
  REQUIRE_GT(std::size(kArmuserFields), 100u);
  REQUIRE_GT(std::size(kNoteFields), 20u);
  for (const FieldRow &f : kArmuserFields) {
    const std::string what = "ARMUSER tag " + std::to_string(f.tag) + " offset " + std::to_string(f.at);
    check_start(with_note(core, [&](Bytes &x) { x = with_armuser_field(d, f, f.value); }), f.want, what);
  }
  const Bytes other = foreign(core);
  for (const FieldRow &f : kNoteFields)
    for (uint64_t i = 0; i < f.count; i++) {
      const std::string what = "note " + std::to_string(f.tag) + " offset " + std::to_string(f.at + i * f.stride);
      check_start(with_note_field(other, f, i, f.value), f.want, what);
    }
}

namespace {

// The values a field of width bytes takes at its boundaries: 0, 1, the largest, one below it, the sign bit alone, and the values of the fields
// beside it in the core (before and after).
std::vector<uint64_t> boundary_values(uint64_t width, uint64_t before, uint64_t after) {
  const uint64_t max = width >= 8 ? ~0ull : (1ull << (8 * width)) - 1;
  return {0, 1, max, max - 1, width >= 8 ? 1ull << 63 : 1ull << (8 * width - 1), before & max, after & max};
}

}  // namespace

// Each field the decoders read, at each of its boundary values: the start returns, refused or not, and a run it starts ends within the bounds.
TEST_CASE("test_each_field_of_a_core_at_its_boundary_values_starts_or_is_refused_within_bounds") {
  const Bytes core = rich_core();
  const Bytes d = note_desc(core, "ARMUSER", kArmuserType);
  uint64_t starts = 0, ran = 0;
  const auto start = [&](const Bytes &c, const std::string &what) {
    Run s;
    const int32_t r = s.start(c);
    CHECK_MESSAGE((r == ARMU_OK || r == ARMU_ERR_FORMAT || r == ARMU_ERR_UNIMPL), what, ": ", r, " ", s.message());
    CHECK_EQ(s.file.outside, 0u);
    starts++;
    if (r == ARMU_OK) {
      ran++;
      // A process a guest could have reached: its core can be written.
      armu_memory_process m = {};
      REQUIRE_EQ(armu_linux_memory_process(s.g.p, 0, &m), ARMU_OK);
      core_reader::File out;
      const int32_t w = armu_linux_core_write(s.g.p, m.pid, core_reader::File::sink, &out, nullptr);
      CHECK_MESSAGE(w == ARMU_OK, what, ": the core of the started run: ", w);
      resume(s.g);
      CHECK_MESSAGE(ends_within_bounds(s.g), what);
    }
  };
  const size_t n = std::size(kArmuserFields);
  for (size_t i = 0; i < n; i++) {
    const FieldRow &f = kArmuserFields[i];
    if (f.width > 8) continue;   // a name or a list of bytes: the rows change it
    // The fields beside it: their values in this core, when they are fields of the same record.
    const auto value_of = [&](const FieldRow &g) {
      const Bytes p = g.tag == 0 ? d : payload_of(d, (uint32_t) g.tag, g.record >= 100 ? (size_t) file_of_kind(d, (uint32_t) (g.record - 100)) : (size_t) g.record);
      return g.at + std::min<uint64_t>(g.width, 8) <= p.size() ? core_reader::le(p, g.at, (unsigned) std::min<uint64_t>(g.width, 8)) : 0;
    };
    const uint64_t before = i > 0 && kArmuserFields[i - 1].tag == f.tag ? value_of(kArmuserFields[i - 1]) : 0;
    const uint64_t after = i + 1 < n && kArmuserFields[i + 1].tag == f.tag ? value_of(kArmuserFields[i + 1]) : 0;
    for (uint64_t v : boundary_values(f.width, before, after))
      start(with_note(core, [&](Bytes &x) { x = with_armuser_field(d, f, v); }), "ARMUSER tag " + std::to_string(f.tag) + " offset " + std::to_string(f.at) + " value " + std::to_string(v));
  }
  const Bytes other = foreign(core);
  for (const FieldRow &f : kNoteFields) {
    if (f.width > 8 || f.tag == kNtAuxv) continue;
    for (uint64_t i = 0; i < f.count; i++)
      for (uint64_t v : boundary_values(f.width, 0, 0))
        start(with_note_field(other, f, i, v), "note " + std::to_string(f.tag) + " offset " + std::to_string(f.at + i * f.stride) + " value " + std::to_string(v));
  }
  for (const FieldRow &f : kNoteFields)
    if (f.tag == kNtAuxv)
      for (uint64_t v : boundary_values(8, 0, 0)) start(with_note_field(other, f, 0, v), "auxv type " + std::to_string(f.at) + " value " + std::to_string(v));
  CHECK_GT(ran, 0u);
  MESSAGE(starts, " starts, ", ran, " ran");
}
