// A core written from a run that a core started: it describes the same process as the core the run started from, and starts again.
#include "core_cases.h"

using namespace core_start;

namespace {

struct Area {
  uint64_t start, end, offset;
  uint32_t prot, flags;
  std::string name;
  bool operator==(const Area &o) const { return start == o.start && end == o.end && offset == o.offset && prot == o.prot && flags == o.flags && name == o.name; }
};

// The mappings of the memory report of the initial process.
std::vector<Area> areas_of(const Proc &g) {
  size_t total = 0;
  REQUIRE_EQ(armu_linux_memory_mappings(g.p, 0, 0, nullptr, 0, &total), ARMU_OK);
  std::vector<armu_memory_mapping> m(total);
  REQUIRE_EQ(armu_linux_memory_mappings(g.p, 0, 0, m.data(), m.size(), &total), ARMU_OK);
  std::vector<Area> out;
  for (const armu_memory_mapping &a : m) {
    std::string name(a.name_bytes, '\0');
    size_t len = 0;
    REQUIRE_EQ(armu_linux_memory_mapping_name(g.p, 0, a.start, name.data(), name.size(), &len), ARMU_OK);
    out.push_back({a.start, a.end, a.offset, a.prot, a.flags, name});
  }
  return out;
}

// The core of the initial process of a run.
Bytes rewritten(const Proc &g) {
  armu_memory_process m = {};
  REQUIRE_EQ(armu_linux_memory_process(g.p, 0, &m), ARMU_OK);
  core_reader::File f;
  const int32_t r = armu_linux_core_write(g.p, m.pid, core_reader::File::sink, &f, nullptr);
  REQUIRE_MESSAGE(r == ARMU_OK, armu_linux_message(g.p));
  return f.bytes;
}

}  // namespace

// Write, start, write: the run the first core started has the areas of the process that wrote it, and the second core has the same areas, registers
// and note as the first.
TEST_CASE("test_a_core_written_from_a_run_started_from_a_core_describes_the_same_process") {
  const Guest c = rich_guest();
  Proc whole;
  host_of(whole);
  whole.start(c);
  whole.put_str(kPath, "/f");
  whole.put_str(kPath2, "/d");
  whole.put_str(kPath + 0x20, "/g");
  to_pause(whole, c);
  const std::vector<Area> original = areas_of(whole);
  const Bytes first = core_of(whole);
  Run s;
  { const int32_t r = s.start(first); REQUIRE_MESSAGE(r == ARMU_OK, s.message()); }
  CHECK_EQ(areas_of(s.g).size(), original.size());
  CHECK(areas_of(s.g) == original);
  const Bytes second = rewritten(s.g);
  const core_reader::Core a(first), b(second);
  REQUIRE(a.ok);
  REQUIRE(b.ok);
  CHECK_EQ(note_desc(first, "CORE", kNtPrstatus), note_desc(second, "CORE", kNtPrstatus));
  CHECK_EQ(note_desc(first, "CORE", kNtFpregset), note_desc(second, "CORE", kNtFpregset));
  CHECK_EQ(note_desc(first, "CORE", kNtFile), note_desc(second, "CORE", kNtFile));
  CHECK_EQ(payload_of(note_desc(first, "ARMUSER", kArmuserType), kTagVm), payload_of(note_desc(second, "ARMUSER", kArmuserType), kTagVm));
  CHECK_EQ(payload_of(note_desc(first, "ARMUSER", kArmuserType), kTagMaps), payload_of(note_desc(second, "ARMUSER", kArmuserType), kTagMaps));
  // The second core starts a run as the first did, and that run ends as the program does.
  Run t;
  { const int32_t r = t.start(second); REQUIRE_MESSAGE(r == ARMU_OK, t.message()); }
  CHECK(areas_of(t.g) == original);
  resume(t.g);
  t.g.run();
  CHECK_EQ(t.g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(t.g.status, 0);
}

// A name of 16 bytes without a NUL, in NT_PRPSINFO of a core of another kernel and in the thread record of the note: the started thread has the
// first 15 bytes and a NUL, as PR_SET_NAME leaves a name, and the core written from it says so.
TEST_CASE("test_a_name_of_16_bytes_without_a_nul_starts_a_thread_named_by_its_first_15") {
  const Bytes core = rich_core();
  const std::string sixteen(16, 'n');
  const Bytes foreign_named = with_note_of(foreign(core), "CORE", kNtPrpsinfo, [&](Bytes &b) { memcpy(b.data() + 40, sixteen.data(), 16); });
  const Bytes note_named = with_note(core, [&](Bytes &d) {
    Bytes t = payload_of(d, kTagThread, 0);
    memcpy(t.data() + 64, sixteen.data(), 16);
    d = with_record(d, kTagThread, 0, t);
  });
  for (const Bytes &named : {foreign_named, note_named}) {
    Run s;
    { const int32_t r = s.start(named); REQUIRE_MESSAGE(r == ARMU_OK, s.message()); }
    const Bytes t = payload_of(note_desc(rewritten(s.g), "ARMUSER", kArmuserType), kTagThread, 0);
    CHECK_EQ(std::string(t.begin() + 64, t.begin() + 80), std::string(15, 'n') + '\0');
  }
}

TEST_CASE("test_a_core_after_mremap_with_a_stack_hole_hint_resumes") {
  constexpr uint64_t page = 4096, src = 0x1000000, hole = kTop - 12 * page;
  Guest c;
  c.sys(NR_mmap, {src, page, 3, 0x32, ~0ull, 0});
  put64(c, src, 'x');
  c.sys(NR_munmap, {hole, page}, 22);
  c.sys(NR_mremap, {src, page, page, 5, hole}, 23).spin();
  c.mov(0, 1);
  c.raw({kMovX1X23});
  c.mov(2, 1);
  c.mov(8, NR_write);
  c.raw({kSvc}).finish();

  Proc whole;
  whole.start(c);
  to_pause(whole, c);
  REQUIRE_EQ(whole.x(22), 0);
  REQUIRE_GT(whole.x(23), 0);
  CHECK_NE(whole.x(23), hole);
  const Bytes core = core_of(whole);
  resume(whole);
  whole.run();
  REQUIRE_EQ(whole.host.out, "x");

  Started s;
  const int32_t r = s.start(core);
  REQUIRE_MESSAGE(r == ARMU_OK, s.message());
  resume(s.g);
  s.g.run();
  CHECK_EQ(s.g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(s.g.status, 0);
  CHECK_EQ(s.g.host.out, whole.host.out);
}

TEST_CASE("test_a_core_with_one_file_range_across_an_image_gap_resumes") {
  Guest c;
  c.code.resize(14);  // room for a second program header
  c.sys(NR_write, {1, 0x402000, 3});
  c.sys(NR_exit_group, {0});
  Bytes elf = elf_of(c.code, 0, 4096);
  put_le(elf, 24, 0x4000b0, 8);
  put_le(elf, 56, 2, 2);
  memcpy(elf.data() + 120, elf.data() + 64, 56);
  put_le(elf, 128, 4096, 8);
  put_le(elf, 136, 0x402000, 8);
  put_le(elf, 152, 3, 8);
  elf.resize(4096);
  elf.insert(elf.end(), {'o', 'k', '\n'});
  Proc whole;
  REQUIRE_EQ(whole.exec_file(elf), ARMU_OK);
  REQUIRE_EQ(armu_linux_set_wait_for_signal(whole.p, 1), ARMU_OK);
  REQUIRE_EQ(armu_linux_send_signal(whole.p, 0, 0, 19), ARMU_OK);
  REQUIRE_EQ(whole.step(), ARMU_LINUX_WAIT);
  const Bytes core = core_of(whole);
  const Bytes original = note_desc(core, "ARMUSER", kArmuserType);
  const Bytes files = payload_of(original, kTagRanges);
  REQUIRE_EQ(files.size(), 40u);
  // The old loader held the entire image, including the page between the two segments.
  Bytes span = files;
  span.erase(span.begin() + 16, span.begin() + 32);
  const Bytes old = with_note(core, [&](Bytes &d) {
    d = with_record(d, kTagTaken, 0, pairs_of({{0x400000, 0x3000}, {kStackLo, kTop - kStackLo}}));
    d = with_record(d, kTagRanges, 0, span);
  });
  Started s;
  REQUIRE_EQ(s.start(old), ARMU_OK);
  CHECK_EQ(payload_of(note_desc(rewritten(s.g), "ARMUSER", kArmuserType), kTagRanges), files);
  REQUIRE_EQ(armu_linux_send_signal(s.g.p, 0, 0, 18), ARMU_OK);
  s.g.run();
  CHECK_EQ(s.g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(s.g.status, 0);
  CHECK_EQ(s.g.host.out, "ok\n");

  Started missing;
  CHECK_EQ(missing.start(with_note(core, [&](Bytes &d) { d = with_record(d, kTagRanges, 0, span); })), ARMU_ERR_FORMAT);
  for (unsigned list : {3u, 4u}) {
    CAPTURE(list);
    // The old madvise also treated the span as contiguous. Keep the advice only on the mapped pages.
    Bytes range = span;
    put_le(range, 0, list, 8);
    const auto advise = [&](Bytes &d) { d = with_record(d, kTagRanges, list, range); };
    Started advice;
    REQUIRE_EQ(advice.start(with_note(old, advise)), ARMU_OK);
    Bytes split = files;
    put_le(split, 0, list, 8);
    const Bytes note = note_desc(rewritten(advice.g), "ARMUSER", kArmuserType);
    CHECK_EQ(payload_of(note, kTagRanges, list), split);
    CHECK_EQ(payload_of(note, kTagTaken), payload_of(original, kTagTaken));
    REQUIRE_EQ(armu_linux_send_signal(advice.g.p, 0, 0, 18), ARMU_OK);
    CHECK_EQ(advice.g.step(), ARMU_LINUX_EXIT);
    CHECK_EQ(advice.g.host.out, "ok\n");

    // Only the old loader's padding can be skipped, never an unmapped page past the image.
    Started current;
    CHECK_EQ(current.start(with_note(core, advise)), ARMU_ERR_FORMAT);
    put_le(range, 16, 0x404000, 8);
    Started past;
    CHECK_EQ(past.start(with_note(old, advise)), ARMU_ERR_FORMAT);
  }
}
