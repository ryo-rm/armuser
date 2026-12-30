// One hostile core for each count and length that a start takes from the file (include/armuser/diagnostics.h, "Starting from a core file"): each is
// refused by name, after reads in proportion to the file and with no page of the guest taken.
#include "core_cases.h"
#include <algorithm>

using namespace core_start;

namespace {

constexpr uint64_t kPhdr = 56, kNote = 4, kLoad = 1;
constexpr uint64_t kFree = 1ull << 41;   // no core of these tests has a segment from here to 2^42

struct Segment {
  uint64_t type, offset, vaddr, filesz, memsz;
};

Bytes phdr_of(const Segment &s) {
  Bytes b(kPhdr, 0);
  put_le(b, 0, s.type, 4);
  put_le(b, 4, 4, 4);
  put_le(b, 8, s.offset, 8);
  put_le(b, 16, s.vaddr, 8);
  put_le(b, 32, s.filesz, 8);
  put_le(b, 40, s.memsz, 8);
  return b;
}

// The core with more program headers, all in address order, in a new table at the end of the file.
Bytes with_segments(const Bytes &core, const std::vector<Segment> &more) {
  const uint64_t phoff = core_reader::le(core, 32, 8), n = core_reader::le(core, 56, 2);
  std::vector<Bytes> table;
  for (uint64_t i = 0; i < n; i++) table.emplace_back(core.begin() + phoff + kPhdr * i, core.begin() + phoff + kPhdr * (i + 1));
  for (const Segment &s : more) table.push_back(phdr_of(s));
  const auto key = [](const Bytes &h) { return core_reader::le(h, 0, 4) == kNote ? 0 : core_reader::le(h, 16, 8); };
  std::stable_sort(table.begin(), table.end(), [&](const Bytes &a, const Bytes &b) { return key(a) < key(b); });
  Bytes out = core;
  put_le(out, 32, out.size(), 8);
  put_le(out, 56, table.size(), 2);
  for (const Bytes &h : table) out.insert(out.end(), h.begin(), h.end());
  return out;
}

// An NT_FILE of count mappings of one page from kFree on, each followed by a hole of one and each named name.
Bytes file_note(uint64_t count, const std::string &name, uint64_t pages = 1) {
  Bytes b(16 + 24 * count, 0);
  put_le(b, 0, count, 8);
  put_le(b, 8, 4096, 8);
  for (uint64_t i = 0; i < count; i++) {
    put_le(b, 16 + 24 * i, kFree + 8192 * i, 8);
    put_le(b, 24 + 24 * i, kFree + 8192 * i + 4096 * pages, 8);
  }
  for (uint64_t i = 0; i < count; i++) {
    b.insert(b.end(), name.begin(), name.end());
    b.push_back(0);
  }
  return b;
}
Bytes with_file_note(const Bytes &core, const Bytes &note) { return with_note_of(core, "CORE", kNtFile, [&](Bytes &b) { b = note; }); }

// The descriptor of ARMUSER with count more records of a tag, or one more record of count times the payload.
Bytes with_records(Bytes d, uint32_t tag, const Bytes &payload, size_t count) {
  while (d.size() % 8) d.push_back(0);
  const Bytes one = with_appended({}, tag, payload);
  for (size_t i = 0; i < count; i++) d.insert(d.end(), one.begin(), one.end());
  return d;
}
Bytes repeated(const Bytes &entry, size_t count) {
  Bytes b;
  for (size_t i = 0; i < count; i++) b.insert(b.end(), entry.begin(), entry.end());
  return b;
}

struct Limit {
  const char *name;
  std::function<Bytes()> core;   // made when its row runs: a core is 14 MiB
  int32_t want;
  const char *message;
  uint64_t size = 0;   // the size the start is told, that of the core when 0
};

void check_limits(const std::vector<Limit> &limits) {
  for (const Limit &l : limits) {
    CAPTURE(std::string(l.name));
    const Bytes core = l.core();
    Run s;
    const int32_t r = s.start(core, l.size);
    CHECK_MESSAGE(r == l.want, s.message());
    CHECK_MESSAGE(s.message().find(l.message) != std::string::npos, s.message());
    CHECK_EQ(s.file.outside, 0u);
    CHECK_LE(s.file.read_bytes, 4 * core.size());
    armu_page_source_totals t = {};
    REQUIRE_EQ(armu_linux_page_source_totals(s.g.p, &t), ARMU_OK);
    CHECK_EQ(t.blocks, 0u);
    CHECK_EQ(t.resident_peak_bytes, 0u);
  }
}

const char *const kStructure = "its structure does not check";

}  // namespace

TEST_CASE("test_a_core_whose_headers_name_more_than_the_file_or_the_reader_holds_is_refused") {
  const Bytes core = foreign(rich_core());
  const uint64_t notes = core_reader::le(core, 32, 8);
  const auto segments = [&](std::vector<Segment> more) { return [&core, more] { return with_segments(core, more); }; };
  const auto counted = [&](uint32_t count) {
    return [&core, count] {
      Bytes b = core;
      put_le(b, 40, b.size(), 8);
      put_le(b, 56, 0xffff, 2);
      put_le(b, 58, 64, 2);
      Bytes sh(64, 0);
      put_le(sh, 44, count, 4);
      b.insert(b.end(), sh.begin(), sh.end());
      return b;
    };
  };
  const auto note_header = [&](uint32_t namesz, uint32_t descsz) {
    return [&core, notes, namesz, descsz] {
      Bytes b = core;
      const uint64_t at = core_reader::le(b, notes + 8, 8);
      put_le(b, at, namesz, 4);
      put_le(b, at + 4, descsz, 4);
      return b;
    };
  };
  const uint64_t bytes = core_reader::le(core, notes + 32, 8);
  check_limits({
      {"program headers past the end of the file", [&] { Bytes b = core; put_le(b, 56, 0xfffe, 2); put_le(b, 32, b.size() - kPhdr, 8); return b; }, ARMU_ERR_FORMAT, kStructure},
      {"a table of program headers whose end passes 2^64", [&] { Bytes b = core; put_le(b, 32, ~0ull - 8, 8); return b; }, ARMU_ERR_FORMAT, kStructure},
      {"more program headers than the reader takes", counted((1u << 24) + 1), ARMU_ERR_FORMAT, kStructure, 1ull << 40},
      {"a segment whose end passes 2^64", segments({{kLoad, 0, ~0ull - 4095, 0, 8192}}), ARMU_ERR_FORMAT, kStructure},
      {"contents whose end passes 2^64", segments({{kLoad, ~0ull - 7, kFree, 4096, 4096}}), ARMU_ERR_FORMAT, kStructure},
      {"segments that overlap", segments({{kLoad, 0, kFree, 0, 8192}, {kLoad, 0, kFree + 4096, 0, 4096}}), ARMU_ERR_FORMAT, kStructure},
      {"segments whose contents share the bytes of the file", segments({{kLoad, 0, kFree, core.size() & ~4095ull, core.size() & ~4095ull}}), ARMU_ERR_FORMAT, kStructure},
      {"notes named by more headers than their bytes allow", [&] {
         const uint64_t at = core_reader::le(core, notes + 8, 8), first = 12 + 8 + core_reader::le(core, at + 4, 4);
         return with_segments(core, std::vector<Segment>(1024, {kNote, at + first, 0, bytes - first, bytes - first}));
       }, ARMU_ERR_FORMAT, kStructure},
      {"a note of a name longer than its segment", note_header(~0u, 0), ARMU_ERR_FORMAT, kStructure},
      {"a note of a descriptor longer than its segment", note_header(5, ~0u), ARMU_ERR_FORMAT, kStructure},
      {"more notes than the reader takes", [&] {
         const uint64_t size = 12 * ((1ull << 20) + 1);
         Bytes b = with_segments(core, {{kNote, core.size() + 4096, 0, size, size}});
         b.resize(core.size() + 4096 + size, 0);
         return b;
       }, ARMU_ERR_FORMAT, kStructure},
      {"a segment above the memory and the lazy areas", segments({{kLoad, 0, 1ull << 50, 0, 1ull << 50}}), ARMU_ERR_UNIMPL, "lies outside the memory"},
  });
}

TEST_CASE("test_a_core_whose_standard_notes_are_longer_than_their_limits_is_refused") {
  const Bytes core = foreign(rich_core());
  check_limits({
      {"an auxiliary vector of one entry too many", [&] { return with_note_of(core, "CORE", kNtAuxv, [](Bytes &b) { b.resize(1024 + 16, 0); }); }, ARMU_ERR_UNIMPL, "a note of 1040 bytes"},
      {"an NT_FILE whose table is longer than 2^64 bytes", [&] { return with_note_of(core, "CORE", kNtFile, [](Bytes &b) { put_le(b, 0, ~0ull / 24 + 2, 8); }); }, ARMU_ERR_FORMAT, "more mappings than its bytes"},
      {"an NT_FILE of one mapping too many", [&] { return with_file_note(core, file_note(65547, "")); }, ARMU_ERR_UNIMPL, "NT_FILE holds 65547 mappings"},
  });
}

// Linux appends " (deleted)" to a path, and relative steps make one longer than PATH_MAX.
TEST_CASE("test_a_core_whose_nt_file_names_a_file_by_more_than_path_max_bytes_starts") {
  const Bytes core = foreign(rich_core());
  const std::vector<Segment> pages = [] {
    std::vector<Segment> v;
    for (uint64_t i = 0; i < 2048; i++) v.push_back({kLoad, 0, kFree + 8192 * i, 0, 4096});
    return v;
  }();
  for (const size_t length : {size_t{4097}, size_t{32768}}) {
    CAPTURE(length);
    Run s;
    const int32_t r = s.start(with_segments(with_file_note(core, file_note(1, std::string(length, 'a'), 4096)), pages));
    CHECK_MESSAGE(r == ARMU_OK, s.message());
  }
}

TEST_CASE("test_a_core_whose_note_of_armuser_is_longer_than_its_limits_is_refused") {
  const Bytes core = rich_core();
  const Bytes d = note_desc(core, "ARMUSER", kArmuserType);
  const Bytes file = payload_of(d, kTagFile, (size_t) file_of_kind(d, 2));
  const auto noted = [&](const std::function<Bytes()> &make) { return [&core, make] { return with_note(core, [&](Bytes &x) { x = make(); }); }; };
  const auto one_more = [&](uint32_t tag, const Bytes &entry, size_t count) { return noted([&d, tag, entry, count] { return with_records(d, tag, repeated(entry, count), 1); }); };
  const auto replaced = [&](uint32_t tag, const Bytes &p) { return noted([&d, tag, p] { return with_record(d, tag, 0, p); }); };
  Bytes signal(40, 0), long_name(32 + 4097, 'a'), ranges(8 + 16 * 65531, 0);
  put_le(signal, 0, 1, 4);
  put_le(signal, 4, 1, 4);
  put_le(long_name, 0, kFree, 8);
  put_le(long_name, 8, kFree + 4096, 8);
  put_le(long_name, 16, 0, 8);
  put_le(long_name, 24, 0x201, 4);
  put_le(long_name, 28, 4097, 4);
  const uint64_t pages = kMemSize / 4096;
  const char *const parse = "the note ARMUSER does not parse";
  check_limits({
      {"a record of 2^32 - 1 bytes", noted([&] { Bytes x = d; put_le(x, records_of(d)[0].at + 4, ~0u, 4); return x; }), ARMU_ERR_FORMAT, parse},
      {"one signal record too many", one_more(kTagSiginfo, signal, 64 * 1537), ARMU_ERR_FORMAT, parse},
      {"one file too many", noted([&] { return with_records(d, kTagFile, file, 1024); }), ARMU_ERR_FORMAT, parse},
      {"one descriptor too many", one_more(kTagFd, Bytes(16, 0), 1024), ARMU_ERR_FORMAT, parse},
      {"a mapping named by one byte too many", replaced(kTagVm, long_name), ARMU_ERR_FORMAT, parse},
      {"one range of mappings too many", replaced(kTagRanges, ranges), ARMU_ERR_FORMAT, "more ranges of mappings"},
      {"a path of a file of PATH_MAX bytes", noted([&] {
         Bytes p(file.begin(), file.begin() + 88);
         p.resize(88 + 4096, 'a');
         p[88] = '/';
         put_le(p, 76, 4096, 4);
         put_le(p, 80, 0, 8);
         return with_record(d, kTagFile, (size_t) file_of_kind(d, 2), p);
       }), ARMU_ERR_FORMAT, "a path of PATH_MAX bytes"},
      {"a working directory of PATH_MAX bytes", replaced(kTagCwd, [] { Bytes p(4096, 'a'); p[0] = '/'; return p; }()), ARMU_ERR_FORMAT, "a working directory of PATH_MAX bytes"},
      {"a memory above that of the configuration", noted([&] { Bytes x = d; put_le(x, 8, kMemSize + 65536, 8); return x; }), ARMU_ERR_FORMAT, "more memory than memory_bytes"},
      {"taken pages past the memory", replaced(kTagTaken, pairs_of({{0x10000, kMemSize + 4096}})), ARMU_ERR_FORMAT, "taken pages"},
      {"a lent page past the block", replaced(kTagLent, pairs_of({{core_reader::le(payload_of(d, kTagLazy), 0, 8) / 4096, pages}})), ARMU_ERR_FORMAT, "memory the process cannot have"},
  });
}
