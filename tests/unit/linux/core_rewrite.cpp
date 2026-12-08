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
