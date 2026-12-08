// The pages a start from a core takes from the files a core of another kernel names, and the segments the reader used alone loads: what the block of
// the run cannot hold is refused, a host that fails to give a page stops the run, and a segment the process could not read is loaded as it was.
#include "core_cases.h"

using namespace core_start;

namespace {

// NT_FILE with one more mapping, [start, end) of path at offset 0, after the others.
std::function<void(Bytes &)> with_file_mapping(uint64_t start, uint64_t end, const std::string &path) {
  return [=](Bytes &b) {
    const uint64_t n = core_reader::le(b, 0, 8);
    Bytes out(b.begin(), b.begin() + 16 + 24 * n);
    put_le(out, 0, n + 1, 8);
    Bytes entry(24, 0);
    put_le(entry, 0, start, 8);
    put_le(entry, 8, end, 8);
    out.insert(out.end(), entry.begin(), entry.end());
    out.insert(out.end(), b.begin() + 16 + 24 * n, b.end());
    out.insert(out.end(), path.begin(), path.end());
    out.push_back(0);
    b = out;
  };
}

}  // namespace

// A mapping of NT_FILE of 1 GiB in the lazy range, none of its pages in the core: the pages the start would take from the file do not fit the block.
TEST_CASE("test_a_foreign_core_naming_a_file_mapping_larger_than_the_block_is_refused") {
  const Bytes core = foreign(rich_core());
  const uint64_t lazy = last_load(core);
  REQUIRE_GE(lazy, 1ull << 40);
  const uint64_t at_end = (1ull << 47) - (1ull << 30);   // below the end of the lazy range
  const Bytes big = with_note_of(with_segment(core, lazy, [&](Bytes &b, uint64_t at) {
    put_le(b, at + 16, at_end, 8);
    put_le(b, at + 32, 0, 8);
    put_le(b, at + 40, 1ull << 30, 8);
  }), "CORE", kNtFile, with_file_mapping(at_end, at_end + (1ull << 30), "/g"));
  Run s;
  CHECK_MESSAGE(s.start(big) == ARMU_ERR_UNIMPL, s.message());
  CHECK_MESSAGE(s.message().find("the pages of the file /g do not fit the block") != std::string::npos, s.message());
  CHECK_EQ(s.file.outside, 0u);
}

// A host whose seek or read of the file fails when the run touches a page the core left out: the run stops, by the host, and reads nothing else.
TEST_CASE("test_a_run_started_from_a_core_stops_when_the_host_cannot_seek_or_read_the_file_of_a_page") {
  for (int how = 0; how < 3; how++) {
    CAPTURE(how);
    uint64_t mapped = 0;
    const Bytes core = foreign_core_of_two_pages(&mapped);
    Run s;
    REQUIRE_EQ(s.start(core), ARMU_OK);
    if (how == 0) s.g.host.seek_fails = true;
    if (how == 1) s.g.host.seek_broken = true;
    if (how == 2) s.g.host.read_broken = true;
    resume(s.g);
    s.g.run();
    CHECK_EQ(s.g.result, ARMU_LINUX_STOP);
    CHECK_EQ(s.g.out.reason, (uint32_t) ARMU_STOP_HOST);
  }
}

// A segment of the core without PF_R, PF_W or PF_X, holding bytes: the reader used alone maps it without access, as mprotect left it, and its bytes
// are the core's.
TEST_CASE("test_the_core_reader_loads_a_segment_without_pf_r_with_no_access_and_its_bytes") {
  const Bytes core = rich_core();
  const core_reader::Core parsed(core);
  REQUIRE(parsed.ok);
  uint64_t vaddr = 0, offset = 0;
  for (const core_reader::Segment &seg : parsed.segments)
    if (seg.type == 1 && seg.filesz != 0 && vaddr == 0) (vaddr = seg.vaddr, offset = seg.offset);
  REQUIRE_NE(vaddr, 0u);
  const Bytes none = with_segment(core, vaddr, [](Bytes &b, uint64_t at) { put_le(b, at + 4, 0, 4); });
  armu_config cfg = ARMU_CONFIG_INIT;
  armu_engine *e = nullptr;
  REQUIRE_EQ(armu_engine_new(&cfg, &e), ARMU_OK);
  Blob f;
  f.bytes = none;
  armu_cpu_state st;
  const int32_t r = armu_elf_core_load(e, none.size(), Blob::read, &f, 0, &st);
  CHECK_EQ(r, ARMU_OK);
  uint8_t first[16] = {};
  CHECK_EQ(armu_mem_read(e, vaddr, first, sizeof first), ARMU_OK);
  CHECK_EQ(memcmp(first, none.data() + offset, sizeof first), 0);
  armu_engine_free(e);
}
