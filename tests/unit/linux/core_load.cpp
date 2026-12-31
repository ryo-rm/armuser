// Tests of the reader of core files (include/armuser/elf.h, "Reading a core file"): a core used alone in an engine, and malformed cores, each
// refused with the reader asking for no byte outside the file.
#include "../linux_fixture.h"
#include "../core_reader.h"
#include "page_source.h"
#include <array>
#include <functional>

namespace {

// A file in memory read through armu_elf_core_file_fn: counts the calls and the bytes, and notes a call for bytes outside the file.
struct Blob {
  std::vector<uint8_t> bytes;
  uint64_t calls = 0, read_bytes = 0, outside = 0;
  int32_t fail = 0;   // what the calls return in place of ARMU_OK
  static int32_t read(void *user, uint64_t offset, void *dst, size_t n) {
    Blob &b = *(Blob *) user;
    b.calls++;
    if (b.fail != 0) return b.fail;
    if (offset > b.bytes.size() || n > b.bytes.size() - offset) {
      b.outside++;
      return ARMU_ERR_ARG;
    }
    memcpy(dst, b.bytes.data() + offset, n);
    b.read_bytes += n;
    return ARMU_OK;
  }
};

void put_le(std::vector<uint8_t> &b, uint64_t at, uint64_t v, unsigned n) {
  for (unsigned i = 0; i < n; i++) b[at + i] = (uint8_t) (v >> (8 * i));
}

// Code: x19 = mmap(one page); *(x19) = 0x1122334455667788; spin; then x21 = *(x19) + 1; *(x19) = x21; svc.
constexpr uint64_t kValue = 0x1122334455667788ull;
Guest counter() {
  Guest c;
  c.sys(NR_mmap, {0, 4096, 3, 0x22, ~0ull, 0}, 19);
  put64_at(c, 19, 0, kValue);
  c.spin();
  c.raw({0xf9400275u, 0x910006b5u, 0xf9000275u});   // ldr x21, [x19]; add x21, x21, #1; str x21, [x19]
  return c.sys(NR_getpid, {});
}

std::vector<uint8_t> core_of(Proc &g) {
  core_reader::File f;
  REQUIRE_EQ(armu_linux_core_write(g.p, 100, core_reader::File::sink, &f, nullptr), ARMU_OK);
  return f.bytes;
}

std::vector<uint8_t> waiting_core(Proc &g, const Guest &c) {
  g.start(c);
  to_pause(g, c);
  return core_of(g);
}

int32_t load(const std::vector<uint8_t> &bytes, Blob *seen = nullptr) {
  armu_config cfg = ARMU_CONFIG_INIT;
  armu_engine *e = nullptr;
  REQUIRE_EQ(armu_engine_new(&cfg, &e), ARMU_OK);
  Blob b;
  b.bytes = bytes;
  armu_cpu_state st;
  const int32_t r = armu_elf_core_load(e, bytes.size(), Blob::read, &b, 0, &st);
  armu_engine_free(e);
  CHECK_EQ(b.outside, 0u);
  if (seen) *seen = b;
  return r;
}

}  // namespace

// The core used alone: the memory and the registers of a core in an engine without the Linux layer, which runs on from where the guest stopped.
TEST_CASE("test_a_core_used_alone_runs_on_in_an_engine") {
  Proc g;
  const Guest c = counter();
  const std::vector<uint8_t> core = waiting_core(g, c);
  const uint64_t page = (uint64_t) g.x(19);

  armu_config cfg = ARMU_CONFIG_INIT;
  armu_engine *e = nullptr;
  REQUIRE_EQ(armu_engine_new(&cfg, &e), ARMU_OK);
  armu_cpu *cpu = nullptr;
  REQUIRE_EQ(armu_cpu_new(e, &cpu), ARMU_OK);
  Blob b;
  b.bytes = core;
  armu_cpu_state st;
  memset(&st, 0xa5, sizeof st);
  REQUIRE_EQ(armu_elf_core_load(e, core.size(), Blob::read, &b, 0, &st), ARMU_OK);
  CHECK_EQ(b.outside, 0u);
  CHECK_EQ(st.x[19], page);
  CHECK_EQ(st.pc, g.p->st->pc);
  CHECK_EQ(st.sp, g.p->st->sp);
  for (uint64_t r : st.reserved) CHECK_EQ(r, 0u);
  st.pc += 4;   // past the spin
  *armu_cpu_state_ptr(cpu) = st;
  armu_event ev;
  REQUIRE_EQ(armu_cpu_run(cpu, 1000, 0, &ev), ARMU_OK);
  CHECK_EQ(ev.kind, ARMU_EV_SYSCALL);
  CHECK_EQ(armu_cpu_state_ptr(cpu)->x[21], kValue + 1);
  uint64_t v = 0;
  REQUIRE_EQ(armu_mem_read(e, page, &v, 8), ARMU_OK);
  CHECK_EQ(v, kValue + 1);
  CHECK_EQ(armu_elf_core_load(e, core.size(), Blob::read, &b, 1, &st), ARMU_ERR_ARG);   // one thread
  armu_cpu_free(cpu);
  armu_engine_free(e);
}

// The read function's failure is the answer, and the arguments are checked.
TEST_CASE("test_the_core_reader_returns_the_code_of_the_read_function_and_checks_its_arguments") {
  Proc g;
  const std::vector<uint8_t> core = waiting_core(g, counter());
  armu_config cfg = ARMU_CONFIG_INIT;
  armu_engine *e = nullptr;
  REQUIRE_EQ(armu_engine_new(&cfg, &e), ARMU_OK);
  Blob b;
  b.bytes = core;
  b.fail = ARMU_ERR_HOST;
  armu_cpu_state st;
  CHECK_EQ(armu_elf_core_load(e, core.size(), Blob::read, &b, 0, &st), ARMU_ERR_HOST);
  b.fail = 0;
  CHECK_EQ(armu_elf_core_load(nullptr, core.size(), Blob::read, &b, 0, &st), ARMU_ERR_ARG);
  CHECK_EQ(armu_elf_core_load(e, core.size(), nullptr, &b, 0, &st), ARMU_ERR_ARG);
  CHECK_EQ(armu_elf_core_load(e, core.size(), Blob::read, &b, 0, nullptr), ARMU_ERR_ARG);
  armu_engine_free(e);
}

// Malformed cores: each is refused, and the reader never asks for a byte outside the file.
TEST_CASE("test_malformed_cores_are_refused") {
  Proc g;
  const std::vector<uint8_t> good = waiting_core(g, counter());
  REQUIRE_EQ(load(good), ARMU_OK);
  const core_reader::Core parsed(good);
  REQUIRE(parsed.ok);
  REQUIRE_GE(parsed.phnum, 3u);
  REQUIRE_EQ(parsed.segments[0].type, 4u);   // PT_NOTE, then the PT_LOAD segments
  const uint64_t notes_at = parsed.segments[0].offset;
  const auto ph = [](unsigned i, unsigned field) { return 64 + 56 * (uint64_t) i + field; };
  struct Case {
    const char *name;
    std::function<void(std::vector<uint8_t> &)> change;
    int32_t want;
  };
  const uint64_t last_load = parsed.phnum - 1;
  const std::vector<Case> cases = {
      {"empty file", [](std::vector<uint8_t> &b) { b.clear(); }, ARMU_ERR_FORMAT},
      {"cut in the ELF header", [](std::vector<uint8_t> &b) { b.resize(63); }, ARMU_ERR_FORMAT},
      {"not ELF", [](std::vector<uint8_t> &b) { b[1] = 'X'; }, ARMU_ERR_FORMAT},
      {"another machine", [](std::vector<uint8_t> &b) { put_le(b, 18, 62, 2); }, ARMU_ERR_UNIMPL},
      {"an executable, not a core", [](std::vector<uint8_t> &b) { put_le(b, 16, 2, 2); }, ARMU_ERR_UNIMPL},
      {"32-bit class", [](std::vector<uint8_t> &b) { b[4] = 1; }, ARMU_ERR_UNIMPL},
      {"big endian", [](std::vector<uint8_t> &b) { b[5] = 2; }, ARMU_ERR_UNIMPL},
      {"program header size", [](std::vector<uint8_t> &b) { put_le(b, 54, 32, 2); }, ARMU_ERR_FORMAT},
      {"no program header", [](std::vector<uint8_t> &b) { put_le(b, 56, 0, 2); }, ARMU_ERR_FORMAT},
      {"cut in the program headers", [&](std::vector<uint8_t> &b) { b.resize(64 + 56 * parsed.phnum - 1); }, ARMU_ERR_FORMAT},
      {"program headers past the end", [](std::vector<uint8_t> &b) { put_le(b, 32, ~0ull - 8, 8); }, ARMU_ERR_FORMAT},
      {"cut in the notes", [&](std::vector<uint8_t> &b) { b.resize(notes_at + 20); }, ARMU_ERR_FORMAT},
      {"cut in the contents", [](std::vector<uint8_t> &b) { b.resize(b.size() - 1); }, ARMU_ERR_FORMAT},
      {"overlapping segments", [&](std::vector<uint8_t> &b) { put_le(b, ph(2, 16), parsed.segments[1].vaddr, 8); }, ARMU_ERR_FORMAT},
      {"segments out of order", [&](std::vector<uint8_t> &b) { put_le(b, ph((unsigned) last_load, 16), 0x1000, 8); }, ARMU_ERR_FORMAT},
      {"unaligned segment", [&](std::vector<uint8_t> &b) { put_le(b, ph(1, 16), parsed.segments[1].vaddr + 8, 8); }, ARMU_ERR_FORMAT},
      {"unaligned size", [&](std::vector<uint8_t> &b) { put_le(b, ph(1, 40), parsed.segments[1].memsz - 8, 8); }, ARMU_ERR_FORMAT},
      {"empty segment", [&](std::vector<uint8_t> &b) { put_le(b, ph(1, 40), 0, 8); }, ARMU_ERR_FORMAT},
      {"file size above memory size", [&](std::vector<uint8_t> &b) { put_le(b, ph(1, 32), parsed.segments[1].memsz + 1, 8); put_le(b, ph(1, 40), parsed.segments[1].memsz, 8); }, ARMU_ERR_FORMAT},
      {"segment wraps the address space", [&](std::vector<uint8_t> &b) { put_le(b, ph((unsigned) last_load, 16), ~0ull & ~4095ull, 8); }, ARMU_ERR_FORMAT},
      {"contents past the end", [&](std::vector<uint8_t> &b) { put_le(b, ph(1, 8), ~0ull - 4096, 8); }, ARMU_ERR_FORMAT},
      {"note segment past the end", [&](std::vector<uint8_t> &b) { put_le(b, ph(0, 32), b.size(), 8); }, ARMU_ERR_FORMAT},
      {"note longer than the file", [&](std::vector<uint8_t> &b) { put_le(b, notes_at + 4, 0xffffffffu, 4); }, ARMU_ERR_FORMAT},
      {"note name longer than the file", [&](std::vector<uint8_t> &b) { put_le(b, notes_at, 0xffffffffu, 4); }, ARMU_ERR_FORMAT},
      {"NT_PRSTATUS of another size", [&](std::vector<uint8_t> &b) { put_le(b, notes_at + 4, 388, 4); }, ARMU_ERR_FORMAT},
      {"no thread", [&](std::vector<uint8_t> &b) { put_le(b, notes_at + 8, 99, 4); }, ARMU_ERR_FORMAT},
      {"PN_XNUM without section header", [](std::vector<uint8_t> &b) { put_le(b, 56, 0xffff, 2); put_le(b, 58, 64, 2); put_le(b, 40, b.size(), 8); }, ARMU_ERR_FORMAT},
      {"PN_XNUM with a count past the limit", [](std::vector<uint8_t> &b) {
         put_le(b, 56, 0xffff, 2); put_le(b, 58, 64, 2); put_le(b, 40, b.size() - 64, 8); put_le(b, b.size() - 20, (1u << 24) + 1, 4);
       }, ARMU_ERR_FORMAT},
  };
  for (const Case &k : cases) {
    std::vector<uint8_t> bad = good;
    k.change(bad);
    CHECK_MESSAGE(load(bad) == k.want, std::string(k.name));
  }
}

// The counts at their limits: 2^20 notes are read, one more is refused, and so is a core whose notes are all empty.
TEST_CASE("test_the_core_reader_takes_notes_up_to_the_limit") {
  Proc g;
  const std::vector<uint8_t> good = waiting_core(g, counter());
  const core_reader::Core parsed(good);
  REQUIRE(parsed.ok);
  const core_reader::Segment notes = parsed.segments[0];
  // Moves the notes to the end of the file and pads them with empty notes (12 bytes each, no name) up to `count` notes in all.
  const auto padded = [&](uint64_t count) {
    std::vector<uint8_t> b = good;
    const uint64_t at = b.size();
    b.insert(b.end(), good.begin() + notes.offset, good.begin() + notes.offset + notes.filesz);
    const uint64_t extra = count - parsed.notes.size();
    b.resize(b.size() + 12 * extra, 0);
    put_le(b, 64 + 8, at, 8);
    put_le(b, 64 + 32, b.size() - at, 8);
    return b;
  };
  CHECK_EQ(load(padded(1u << 20)), ARMU_OK);
  CHECK_EQ(load(padded((1u << 20) + 1)), ARMU_ERR_FORMAT);
}

namespace {

// A second run on the same kind of host, started from a core: the fake host of g, a run of its own.
struct Started {
  Proc g;
  Blob file;
  uint32_t uid = 0, gid = 0;   // armu_linux_config.uid and gid of the run
  // size: the size of the file the call is told, core.size() when 0.
  int32_t start(const std::vector<uint8_t> &core, uint64_t memory_bytes = kMemSize, uint64_t size = 0) {
    file.bytes = core;
    armu_linux_config cfg = config_for(&g.table, memory_bytes);
    cfg.uid = uid;
    cfg.gid = gid;
    REQUIRE_EQ(armu_linux_new(&cfg, &g.p), ARMU_OK);
    return armu_linux_exec_core(g.p, size != 0 ? size : core.size(), Blob::read, &file);
  }
};

constexpr uint32_t kMovX0X21 = 0xaa1503e0u, kMovX8Exit = 0xd2800bc8u, kSvc = 0xd4000001u;   // mov x0, x21; mov x8, #94 (exit_group); svc #0


// A core of another kernel that maps /f ("ABCDEFGH") and leaves the page of the mapping out: no note of armuser, and p_filesz 0 for the mapping.
std::vector<uint8_t> foreign_core_of_file() {
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 20);
  c.sys(NR_mmap, {0, 4096, 1, 2, 3, 0}, 19);   // PROT_READ, MAP_PRIVATE, the descriptor 3 just opened
  c.spin();
  c.raw({0xf9400275u, kMovX0X21, kMovX8Exit, kSvc});   // ldr x21, [x19]; exit_group(x21)
  Proc whole;
  whole.host.add("/f", false, "ABCDEFGH");
  whole.start(c);
  whole.put_str(kPath, "/f");
  to_pause(whole, c);
  REQUIRE_EQ(whole.x(20), 3);
  const uint64_t mapped = (uint64_t) whole.x(19);
  std::vector<uint8_t> core = core_of(whole);

  // Unmake the note of armuser and leave the pages of the mapping out.
  const core_reader::Core parsed(core);
  REQUIRE(parsed.ok);
  REQUIRE_EQ(parsed.of(core_reader::NT_FILE).size(), 1u);
  bool unnamed = false;
  for (size_t at = 0; at + 8 <= core.size(); at++)
    if (memcmp(core.data() + at, "ARMUSER", 8) == 0) { core[at] = 'X'; unnamed = true; }
  REQUIRE(unnamed);
  const uint64_t phoff = core_reader::le(core, 32, 8);
  bool left_out = false;
  for (uint64_t i = 0; i < parsed.phnum; i++) {
    const uint64_t at = phoff + 56 * i;
    if (core_reader::le(core, at, 4) == 1 && core_reader::le(core, at + 16, 8) == mapped) { put_le(core, at + 32, 0, 8); left_out = true; }
  }
  REQUIRE(left_out);
  return core;
}

}  // namespace

// The smallest round trip: a run written at a point and started again from its core ends as the run that went on.
TEST_CASE("test_a_run_started_from_its_core_goes_on_as_the_run_that_wrote_it") {
  Guest c = counter();
  c.code.pop_back();   // the svc of getpid: the program exits with x21 instead
  c.raw({kMovX0X21, kMovX8Exit, kSvc});
  Proc whole;
  whole.start(c);
  to_pause(whole, c);
  const std::vector<uint8_t> core = core_of(whole);
  resume(whole);
  whole.run();
  REQUIRE_EQ(whole.result, ARMU_LINUX_EXIT);

  Started s;
  { const int32_t r = s.start(core); REQUIRE_MESSAGE(r == ARMU_OK, std::string(armu_linux_message(s.g.p))); }
  const uint64_t read_at_start = s.file.read_bytes;
  CHECK_LT(read_at_start, 64u * 1024);   // the headers and the notes: no page of memory
  CHECK(s.g.host.closed.empty());   // the standard streams of the run are those of the process from the core, which a host that closes them would lose
  resume(s.g);
  s.g.run();
  CHECK_EQ(s.g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(s.g.status, whole.status);
  CHECK_EQ(s.g.status, (int32_t) ((kValue + 1) & 0xff));
  CHECK_EQ(s.file.outside, 0u);
  // The run has the source of its core and no other.
  armu_page_source_totals t = {};
  REQUIRE_EQ(armu_linux_page_source_totals(s.g.p, &t), ARMU_OK);
  CHECK_EQ(t.blocks, 1u);
  CHECK_GT(t.pages_brought_in, 0u);
  CHECK_EQ(armu_linux_set_page_source(s.g.p, Store::give, nullptr), ARMU_ERR_STATE);
  CHECK_EQ(armu_linux_set_swap_out(s.g.p, SwapStore::take, nullptr), ARMU_ERR_STATE);
}

// A run that has its program takes no core, and a core that fails the reader leaves the run without one, ready for a program.
TEST_CASE("test_a_start_from_a_core_is_refused_where_a_program_would_be") {
  Proc whole;
  const std::vector<uint8_t> core = waiting_core(whole, counter());
  Blob b;
  b.bytes = core;
  CHECK_EQ(armu_linux_exec_core(whole.p, core.size(), Blob::read, &b), ARMU_ERR_STATE);
  CHECK_EQ(armu_linux_exec_core(nullptr, core.size(), Blob::read, &b), ARMU_ERR_ARG);
  Started s;
  std::vector<uint8_t> bad = core;
  bad.resize(100);
  CHECK_EQ(s.start(bad), ARMU_ERR_FORMAT);
  CHECK_EQ(armu_linux_exec_core(s.g.p, core.size(), nullptr, &b), ARMU_ERR_ARG);
  REQUIRE_EQ(armu_linux_exec_core(s.g.p, core.size(), Blob::read, &b), ARMU_OK);
}

// Pages on demand: a core of 16 MiB of written memory starts under a resident limit of 32 pages and reads only the pages the run touches.
TEST_CASE("test_a_run_started_from_a_large_core_reads_only_the_pages_it_touches") {
  constexpr uint64_t kPages = 4096;
  Guest c;
  c.sys(NR_mmap, {0, kPages * 4096, 3, 0x22, ~0ull, 0}, 19);
  c.raw({0xaa1303f6u});   // mov x22, x19
  c.mov(20, kPages);
  c.raw({0xf9000274u, 0x91400673u, 0xf1000694u, 0x54ffffa1u});   // loop: str x20, [x19]; add x19, x19, #4096; subs x20, x20, #1; b.ne loop
  c.spin();
  c.raw({0xf94002d5u, kMovX0X21, kMovX8Exit, kSvc});   // ldr x21, [x22]; exit_group(x21)
  Proc whole;
  whole.start(c);
  to_pause(whole, c);
  const std::vector<uint8_t> core = core_of(whole);
  CHECK_GT(core.size(), kPages * 4096);

  Started s;
  { const int32_t r = s.start(core); REQUIRE_MESSAGE(r == ARMU_OK, std::string(armu_linux_message(s.g.p))); }
  REQUIRE_EQ(armu_linux_set_resident_limit(s.g.p, 32 * 4096), ARMU_OK);
  const uint64_t calls_at_start = s.file.calls, read_at_start = s.file.read_bytes;
  resume(s.g);
  s.g.run();
  CHECK_EQ(s.g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(s.g.status, (int32_t) (kPages & 0xff));
  CHECK_EQ(s.g.p->st->x[21], kPages);
  armu_page_source_totals t = {};
  REQUIRE_EQ(armu_linux_page_source_totals(s.g.p, &t), ARMU_OK);
  CHECK_LT(t.pages_brought_in, 16u);
  CHECK_LE(t.resident_peak_bytes, 32u * 4096);
  CHECK_EQ(s.file.read_bytes - read_at_start, t.pages_brought_in * 4096);   // one read of the file for each page brought in
  CHECK_LT(s.file.calls - calls_at_start, 16u);
  MESSAGE("core ", core.size(), " bytes; read at start ", read_at_start, "; pages brought in ", t.pages_brought_in);
}

// A core of another kernel: no note ARMUSER, and a mapping of a file whose pages the core leaves out (p_filesz 0), as gcore leaves out the
// pages of a file it can read again. The run brings them in from the file that NT_FILE names, in the filesystem of the run.
TEST_CASE("test_a_foreign_core_takes_the_pages_it_left_out_from_the_files_it_names") {
  const std::vector<uint8_t> core = foreign_core_of_file();

  Started s;
  s.g.host.add("/f", false, "ABCDEFGH");
  { const int32_t r = s.start(core); REQUIRE_MESSAGE(r == ARMU_OK, std::string(armu_linux_message(s.g.p))); }
  resume(s.g);
  s.g.run();
  CHECK_EQ(s.g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(s.g.p->st->x[21], 0x4847464544434241ull);
  CHECK_EQ(s.g.status, 0x41);
  // The standard streams of the host stand in for the descriptors the core does not describe.
}

// A note of armuser that its size, version or records do not fit is refused, as any malformed core is.
TEST_CASE("test_a_core_with_a_malformed_note_of_armuser_is_refused") {
  Proc whole;
  const std::vector<uint8_t> core = waiting_core(whole, counter());
  size_t at = 0;
  for (size_t i = 0; i + 8 <= core.size(); i++)
    if (memcmp(core.data() + i, "ARMUSER", 8) == 0) { at = i; break; }
  REQUIRE_NE(at, 0u);
  const size_t desc = at + 8;   // the name is 8 bytes with its NUL, already a multiple of 4
  for (const std::pair<size_t, uint64_t> &k : std::vector<std::pair<size_t, uint64_t>>{{0, 7}, {0, 1u << 30}, {4, 0}, {8, 1}, {8, ~0ull}}) {
    std::vector<uint8_t> bad = core;
    put_le(bad, desc + k.first, k.second, k.first == 8 ? 8 : 4);
    Started s;
    CAPTURE(k.first);
    CAPTURE(k.second);
    CHECK_EQ(s.start(bad), ARMU_ERR_FORMAT);
    CHECK_EQ(s.file.outside, 0u);
  }
  // A later version is read as far as this one knows it: its header and records grow at their ends.
  std::vector<uint8_t> later = core;
  put_le(later, desc + 4, 99, 4);
  Started s;
  CHECK_EQ(s.start(later), ARMU_OK);
}

// A core holds one process: one with a child, running or exited and not waited for, is refused by name, as what else a start does not carry is.
TEST_CASE("test_a_core_of_a_process_with_a_child_is_refused_by_name") {
  Guest c;
  c.sys(NR_clone, {17, 0, 0, 0, 0}, 19);   // fork: SIGCHLD
  c.raw({0xb5000073u, 0xd2800ba8u, kSvc});   // cbnz x19, parent; the child: exit(x0)
  c.spin();
  Proc whole;
  whole.start(c);
  for (int i = 0; i < 8; i++) whole.step(1 << 16);
  const std::vector<uint8_t> core = core_of(whole);
  Started s;
  CHECK_EQ(s.start(core), ARMU_ERR_UNIMPL);
  CHECK_NE(std::string(armu_linux_message(s.g.p)).find("child processes"), std::string::npos);
  CHECK_EQ(s.file.outside, 0u);
}

// A core keeps the paths of the working directory and of the open files, so one that lost its name is not carried: whatever has the name at the
// start is another.
TEST_CASE("test_a_core_of_a_process_whose_working_directory_was_removed_is_refused_by_name") {
  Guest c;
  c.sys(NR_chdir, {kPath}, 20).sys(NR_unlinkat, {kAtFdcwd, kPath, 0x200}, 21);
  c.spin();
  Proc whole;
  whole.host.add("/g", true);
  whole.start(c);
  whole.put_str(kPath, "/g");
  whole.step(1 << 16);
  REQUIRE_EQ(whole.x(21), 0);
  const std::vector<uint8_t> core = core_of(whole);
  Started s;
  s.g.host.add("/g", true);
  CHECK_EQ(s.start(core), ARMU_ERR_UNIMPL);
  CHECK_NE(std::string(armu_linux_message(s.g.p)).find("whose name was removed"), std::string::npos);
}

TEST_CASE("test_a_core_of_a_process_with_a_removed_file_open_is_refused_by_name") {
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 19).sys(NR_unlinkat, {kAtFdcwd, kPath, 0}, 21);
  c.spin();
  Proc whole;
  whole.host.add("/f", false, "old");
  whole.start(c);
  whole.put_str(kPath, "/f");
  whole.step(1 << 16);
  REQUIRE_EQ(whole.x(21), 0);
  const std::vector<uint8_t> core = core_of(whole);
  Started s;
  s.g.host.add("/f", false, "other");
  CHECK_EQ(s.start(core), ARMU_ERR_UNIMPL);
  CHECK_NE(std::string(armu_linux_message(s.g.p)).find("whose name was removed"), std::string::npos);
}

namespace {

using Bytes = std::vector<uint8_t>;
constexpr uint32_t kTagThread = 1, kTagCwd = 4, kTagMaps = 5, kTagRanges = 7, kTagTaken = 8, kTagLazy = 9, kTagLent = 10, kTagFile = 11, kTagFd = 12, kTagSched = 13;

struct Rec {
  size_t at, payload, len;
};
// The records of the descriptor of the note ARMUSER: after the header, whose size its first word gives.
std::vector<Rec> records_of(const Bytes &d) {
  std::vector<Rec> v;
  size_t at = (size_t) core_reader::le(d, 0, 4);
  while (at + 8 <= d.size()) {
    const size_t len = (size_t) core_reader::le(d, at + 4, 4);
    v.push_back({at, at + 8, len});
    at = (at + 8 + len + 7) & ~(size_t) 7;
  }
  return v;
}
Bytes pairs_of(std::initializer_list<std::pair<uint64_t, uint64_t>> l) {
  Bytes b(16 * l.size());
  size_t i = 0;
  for (const auto &p : l) { put_le(b, 16 * i, p.first, 8); put_le(b, 16 * i + 8, p.second, 8); i++; }
  return b;
}
// The payload of the nth record of a tag, whole.
Bytes payload_of(const Bytes &d, uint32_t tag, size_t nth = 0) {
  size_t seen = 0;
  for (const Rec &r : records_of(d))
    if (core_reader::le(d, r.at, 4) == tag && seen++ == nth) return Bytes(d.begin() + r.payload, d.begin() + r.payload + r.len);
  FAIL("no such record");
  return {};
}
// The descriptor with the nth record of a tag replaced by one of another payload.
Bytes with_record(const Bytes &d, uint32_t tag, size_t nth, const Bytes &payload) {
  size_t seen = 0;
  for (const Rec &r : records_of(d)) {
    if (core_reader::le(d, r.at, 4) != tag || seen++ != nth) continue;
    Bytes rec(8, 0);
    put_le(rec, 0, tag, 4);
    put_le(rec, 4, payload.size(), 4);
    rec.insert(rec.end(), payload.begin(), payload.end());
    while (rec.size() % 8) rec.push_back(0);
    Bytes out(d.begin(), d.begin() + r.at);
    out.insert(out.end(), rec.begin(), rec.end());
    out.insert(out.end(), d.begin() + ((r.payload + r.len + 7) & ~(size_t) 7), d.end());
    return out;
  }
  FAIL("no such record");
  return d;
}
// The descriptor with a record of a tag and payload added at its end.
Bytes with_appended(const Bytes &d, uint32_t tag, const Bytes &payload) {
  Bytes out = d;
  while (out.size() % 8) out.push_back(0);
  Bytes rec(8, 0);
  put_le(rec, 0, tag, 4);
  put_le(rec, 4, payload.size(), 4);
  rec.insert(rec.end(), payload.begin(), payload.end());
  while (rec.size() % 8) rec.push_back(0);
  out.insert(out.end(), rec.begin(), rec.end());
  return out;
}
// The core with the descriptor of its note ARMUSER changed by edit: the notes move to the end of the file, with the new descriptor.
Bytes with_note_of(const Bytes &core, const char *name, uint32_t type, const std::function<void(Bytes &)> &edit) {
  const core_reader::Core parsed(core);
  REQUIRE(parsed.ok);
  REQUIRE_EQ(parsed.segments[0].type, 4u);
  Bytes blob;
  bool found = false;
  const auto word = [&](uint32_t v) { for (int i = 0; i < 4; i++) blob.push_back((uint8_t) (v >> (8 * i))); };
  const auto pad4 = [&] { while (blob.size() % 4) blob.push_back(0); };
  for (const core_reader::Note &n : parsed.notes) {
    Bytes desc = n.desc;
    if (n.name == name && n.type == type) { edit(desc); found = true; }
    word((uint32_t) n.name.size() + 1);
    word((uint32_t) desc.size());
    word(n.type);
    blob.insert(blob.end(), n.name.begin(), n.name.end());
    blob.push_back(0);
    pad4();
    blob.insert(blob.end(), desc.begin(), desc.end());
    pad4();
  }
  REQUIRE(found);
  Bytes out = core;
  const uint64_t at = out.size(), phoff = core_reader::le(core, 32, 8);
  out.insert(out.end(), blob.begin(), blob.end());
  put_le(out, phoff + 8, at, 8);
  put_le(out, phoff + 32, blob.size(), 8);
  put_le(out, phoff + 40, blob.size(), 8);
  return out;
}
Bytes with_note(const Bytes &core, const std::function<void(Bytes &)> &edit) {
  const core_reader::Core parsed(core);
  REQUIRE(parsed.ok);
  for (const core_reader::Note &n : parsed.notes)
    if (n.name == "ARMUSER") return with_note_of(core, "ARMUSER", n.type, edit);
  FAIL("no note ARMUSER");
  return core;
}

TEST_CASE("test_a_core_of_a_stopped_job_needs_continue_and_checks_the_job_record") {
  Proc g;
  Guest c;
  c.sys(NR_kill, {100, 19}).finish();
  g.start(c);
  REQUIRE_EQ(armu_linux_set_wait_for_signal(g.p, 1), ARMU_OK);
  REQUIRE_EQ(g.step(0), ARMU_LINUX_WAIT);
  const Bytes core = core_of(g);
  Started s;
  REQUIRE_EQ(s.start(core), ARMU_OK);
  REQUIRE_EQ(armu_linux_set_wait_for_signal(s.g.p, 1), ARMU_OK);
  CHECK_EQ(s.g.step(0), ARMU_LINUX_WAIT);
  CHECK_EQ(armu_linux_send_signal(s.g.p, 0, 0, 18), ARMU_OK);
  CHECK_EQ(s.g.step(0), ARMU_LINUX_EXIT);
  for (const Bytes &bad : {Bytes{19}, Bytes{18, 0, 0, 0}, Bytes{23, 0, 0, 0}, Bytes{19, 0, 0, 0}}) {
    const auto changed = with_note(core, [&](Bytes &d) {
      d = bad == Bytes{19, 0, 0, 0} ? with_appended(d, 17, bad) : with_record(d, 17, 0, bad);
    });
    Started refused;
    CHECK_EQ(refused.start(changed), ARMU_ERR_FORMAT);
  }
}

// Where a core holds an open file: /f opened for reading, and a pipe with a byte in it.
Bytes core_with_file_and_pipe(Proc &g, bool pipe) {
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 20);
  if (pipe) c.sys(NR_pipe2, {kBuf, 0}, 21);
  c.spin();
  c.sys(NR_exit_group, {0});
  g.host.add("/f", false, "ABCDEFGH");
  g.start(c);
  g.put_str(kPath, "/f");
  to_pause(g, c);
  return core_of(g);
}

}  // namespace

// The note of a core is the file's: what it names that the layer would never have made is refused, and refused as a malformed core (a note that
// names a host descriptor or a file the guest was not given, ids and mappings the layer's arithmetic would fail on, a size above the configuration).
TEST_CASE("test_a_note_of_armuser_with_hostile_contents_is_refused") {
  Proc g;
  const Bytes core = waiting_core(g, counter());
  const Bytes desc = [&] { Bytes d; with_note(core, [&](Bytes &x) { d = x; }); return d; }();
  REQUIRE_MESSAGE(core_reader::le(desc, 0, 4) + 8 <= desc.size(), "the header is smaller than the note");
  const uint32_t first_tag = (uint32_t) core_reader::le(desc, core_reader::le(desc, 0, 4), 4);
  REQUIRE_MESSAGE((first_tag >= 1 && first_tag <= 14), "the first record follows the header the note names");
  const auto put = [](uint64_t at, uint64_t v, unsigned n) { return [=](Bytes &d) { put_le(d, at, v, n); }; };
  // The header: memory_bytes at 8, pid 16, ppid 24, pgid 32, sid 40, next_pid 48, uid 56, gid 60, umask 64, flags 68, brk_lo 72, brk 80, stack_lo 88, pending 96.
  struct Case {
    const char *name;
    std::function<void(Bytes &)> change;
    int32_t want;
  };
  const auto record = [](uint32_t tag, size_t nth, const std::function<void(Bytes &)> &f) {
    return [=](Bytes &d) { Bytes p = payload_of(d, tag, nth); f(p); d = with_record(d, tag, nth, p); };
  };
  const auto replace = [](uint32_t tag, const Bytes &p) { return [=](Bytes &d) { d = with_record(d, tag, 0, p); }; };
  const auto text = [](const char *s) { return Bytes(s, s + strlen(s)); };
  // The record of the list `which` of ranges (0 files, 1 shared, 2 shared read-only, 3 MADV_DONTFORK, 4 MADV_WIPEONFORK) with the pairs r.
  const auto ranges = [](uint64_t which, const Bytes &r) {
    return [=](Bytes &d) { Bytes p(8, 0); put_le(p, 0, which, 8); p.insert(p.end(), r.begin(), r.end()); d = with_record(d, kTagRanges, which, p); };
  };
  const std::vector<Case> cases = {
      {"a stream of the host the run does not have", record(kTagFile, 0, [](Bytes &p) { put_le(p, 12, 7, 4); }), ARMU_ERR_FORMAT},
      {"a working directory with ..", replace(kTagCwd, text("/a/../..")), ARMU_ERR_FORMAT},
      {"a working directory with an empty component", replace(kTagCwd, text("/a//b")), ARMU_ERR_FORMAT},
      {"a working directory that is relative", replace(kTagCwd, text("a")), ARMU_ERR_FORMAT},
      {"a descriptor above the limit", record(kTagFd, 0, [](Bytes &p) { put_le(p, 0, 1u << 30, 4); }), ARMU_ERR_FORMAT},
      {"a descriptor of a file the note does not hold", record(kTagFd, 0, [](Bytes &p) { put_le(p, 8, 99, 4); }), ARMU_ERR_FORMAT},
      {"taken pages unaligned", replace(kTagTaken, pairs_of({{1, 4096}})), ARMU_ERR_FORMAT},
      {"taken pages outside the memory", replace(kTagTaken, pairs_of({{0x10000000000ull, 4096}})), ARMU_ERR_FORMAT},
      // Runs that overlap would make the start take the number of runs times their pages: the runs are in order and apart, as the layer writes them.
      {"taken pages named twice", record(kTagTaken, 0, [](Bytes &p) { const Bytes first(p.begin(), p.begin() + 16); p.insert(p.end(), first.begin(), first.end()); }), ARMU_ERR_FORMAT},
      {"lazy areas that overlap", replace(kTagLazy, pairs_of({{1ull << 40, (1ull << 40) + 0x2000}, {1ull << 40, (1ull << 40) + 0x2000}})), ARMU_ERR_FORMAT},
      {"a lazy area in the direct region", replace(kTagLazy, pairs_of({{0x1000, 0x3000}})), ARMU_ERR_FORMAT},
      {"a lent page of no lazy area", replace(kTagLent, pairs_of({{5, 0xffffffffull}})), ARMU_ERR_FORMAT},
      {"mappings out of order", replace(kTagMaps, pairs_of({{0x200000, 0x201000}, {0x100000, 0x101000}})), ARMU_ERR_FORMAT},
      {"mappings that overlap", replace(kTagMaps, pairs_of({{0x100000, 0x102000}, {0x101000, 0x103000}})), ARMU_ERR_FORMAT},
      {"mappings outside the memory", replace(kTagMaps, pairs_of({{0x100000, kTop + 0x1000}})), ARMU_ERR_FORMAT},
      {"a thread of tid 0", record(kTagThread, 0, [](Bytes &p) { put_le(p, 0, 0, 8); }), ARMU_ERR_FORMAT},
      {"a pid of 0", put(16, 0, 8), ARMU_ERR_FORMAT},
      {"its own parent", put(24, 100, 8), ARMU_ERR_FORMAT},
      {"a missing parent", put(24, 101, 8), ARMU_ERR_FORMAT},
      {"a pid above pid_t", put(16, 1ull << 40, 8), ARMU_ERR_FORMAT},
      {"a next pid above pid_t", put(48, 0x7fffffffffffffffull, 8), ARMU_ERR_FORMAT},
      {"a break below its start", put(72, ~0ull, 8), ARMU_ERR_FORMAT},
      {"a stack above the memory", put(88, ~0ull, 8), ARMU_ERR_FORMAT},
      {"a writable shared range", ranges(1, pairs_of({{0x100000, 0x101000}})), ARMU_ERR_UNIMPL},
      // A shared mapping that cannot be written yet is one the start does not carry either, whatever the flags of the note say.
      {"a read-only shared range", ranges(2, pairs_of({{0x100000, 0x101000}})), ARMU_ERR_UNIMPL},
      // The other lists name pages the process has mapped, in order and apart, as madvise and mmap leave them.
      {"a range of MADV_WIPEONFORK past the memory", ranges(4, pairs_of({{armu::lnx::kGuestLo, kTop + 0x1000}})), ARMU_ERR_FORMAT},
      {"a range of MADV_DONTFORK where nothing is mapped", ranges(3, pairs_of({{1ull << 41, (1ull << 41) + 0x1000}})), ARMU_ERR_FORMAT},
      {"a range of a file unaligned", ranges(0, pairs_of({{armu::lnx::kGuestLo + 1, armu::lnx::kGuestLo + 0x1000}})), ARMU_ERR_FORMAT},
      {"an empty range", ranges(4, pairs_of({{armu::lnx::kGuestLo + 0x1000, armu::lnx::kGuestLo + 0x1000}})), ARMU_ERR_FORMAT},
      {"ranges out of order", ranges(4, pairs_of({{armu::lnx::kGuestLo + 0x1000, armu::lnx::kGuestLo + 0x2000}, {armu::lnx::kGuestLo, armu::lnx::kGuestLo + 0x1000}})), ARMU_ERR_FORMAT},
      // Ids stay below the pid_max of Linux (2^22), as every id the layer gives does: a robust futex holds a tid in 30 bits, and a pid_t is signed.
      {"a pid at pid_max", put(16, 1u << 22, 8), ARMU_ERR_FORMAT},
      {"a next pid of the largest pid_t", put(48, 0x7fffffff, 8), ARMU_ERR_FORMAT},
      {"a thread id past what a robust futex holds", record(kTagThread, 0, [](Bytes &p) { put_le(p, 0, 0x40000000, 8); }), ARMU_ERR_FORMAT},
  };
  for (const Case &k : cases) {
    Started s;
    CHECK_MESSAGE(s.start(with_note(core, k.change)) == k.want, std::string(k.name));
    CHECK_EQ(s.file.outside, 0u);
  }
  // A note of a size above the memory of the configuration is refused, one of a smaller size is taken.
  Started big;
  CHECK_EQ(big.start(core, kMemSize / 2), ARMU_ERR_FORMAT);
}

// The header of the note holds the pending signals of the process: a start takes them, as it takes the rest of the header.
TEST_CASE("test_a_note_of_armuser_with_pending_signals_in_its_header_starts") {
  Proc g;
  const Bytes core = waiting_core(g, counter());
  for (uint64_t pending : {1ull, 1ull << 13, 1ull << 63}) {
    Started s;
    CAPTURE(pending);
    const int32_t r = s.start(with_note(core, [&](Bytes &d) { put_le(d, 96, pending, 8); }));
    CHECK_MESSAGE(r == ARMU_OK, std::string(armu_linux_message(s.g.p)));
  }
}

// The counters of the scheduler in the note are clamped to what the scheduler itself keeps: a run started with the largest values still ends.
TEST_CASE("test_the_scheduler_counters_of_a_note_of_armuser_are_clamped") {
  Guest c = counter();
  c.code.pop_back();
  c.raw({kMovX0X21, kMovX8Exit, kSvc});
  Proc whole;
  const Bytes core = waiting_core(whole, c);
  Started s;
  const Bytes sched = pairs_of({{~0ull, ~0ull}, {~0ull, ~0ull}, {~0ull, 0}, {0, 0}});
  { const int32_t r = s.start(with_note(core, [&](Bytes &d) { d = with_record(d, kTagSched, 0, sched); })); REQUIRE_MESSAGE(r == ARMU_OK, std::string(armu_linux_message(s.g.p))); }
  resume(s.g);
  s.g.run();
  CHECK_EQ(s.g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(s.g.status, (int32_t) ((kValue + 1) & 0xff));
}

// The files of the note: a path that is not normalized is refused, as the host contract has it, and so is a pipe that holds more than a pipe.
TEST_CASE("test_a_note_of_armuser_with_hostile_files_is_refused") {
  Proc g;
  const Bytes core = core_with_file_and_pipe(g, true);
  const auto file_with = [](size_t nth, const std::function<void(Bytes &)> &f) {
    return [=](Bytes &d) { Bytes p = payload_of(d, kTagFile, nth); f(p); d = with_record(d, kTagFile, nth, p); };
  };
  // The record of a file: 88 bytes, then its path, then the bytes of a pipe.
  const auto path = [](const std::string &s) {
    return [=](Bytes &p) { p.resize(88); put_le(p, 76, s.size(), 4); put_le(p, 80, 0, 8); p.insert(p.end(), s.begin(), s.end()); };
  };
  size_t host_at = 99, pipe_at = 99, n = 0;
  Bytes d;
  with_note(core, [&](Bytes &x) { d = x; });
  for (const Rec &r : records_of(d)) {
    if (core_reader::le(d, r.at, 4) != kTagFile) continue;
    const uint64_t kind = core_reader::le(d, r.payload, 4);
    if (kind == 2) host_at = n;
    if (kind == 3 && pipe_at == 99) pipe_at = n;
    n++;
  }
  REQUIRE_NE(host_at, 99u);
  REQUIRE_NE(pipe_at, 99u);
  struct Case {
    const char *name;
    std::function<void(Bytes &)> change;
    int32_t want;
  };
  const std::vector<Case> cases = {
      {"a path with ..", file_with(host_at, path("/../etc/passwd")), ARMU_ERR_FORMAT},
      {"a path with .", file_with(host_at, path("/./f")), ARMU_ERR_FORMAT},
      {"a path with an empty component", file_with(host_at, path("//f")), ARMU_ERR_FORMAT},
      {"a path with a trailing slash", file_with(host_at, path("/f/")), ARMU_ERR_FORMAT},
      {"a relative path", file_with(host_at, path("f")), ARMU_ERR_FORMAT},
      {"a path with a NUL", file_with(host_at, path(std::string("/f\0g", 4))), ARMU_ERR_FORMAT},
      {"an access mode of 3, which the layer never passes to a host", file_with(host_at, [](Bytes &p) { put_le(p, 8, 3, 4); }), ARMU_ERR_FORMAT},
      {"a host flag the layer never keeps", file_with(host_at, [](Bytes &p) { put_le(p, 8, 1u << 20, 4); }), ARMU_ERR_FORMAT},
      {"a pipe that holds more than a pipe", file_with(pipe_at, [](Bytes &p) { p.resize(88); put_le(p, 76, 0, 4); put_le(p, 80, 1 << 20, 8); p.resize(88 + (1 << 20), 'x'); }), ARMU_ERR_FORMAT},
      // A file that is not there, which no open would give.
      {"a file that is not there", file_with(host_at, path("/g")), ARMU_ERR_FORMAT},
      // The status flags of a file are those its open or pipe2 gave, changed only as F_SETFL changes them.
      {"a pipe end of the access mode 2, which pipe2 never gives", file_with(pipe_at, [](Bytes &p) { put_le(p, 4, 2, 4); }), ARMU_ERR_FORMAT},
      {"a host file with O_APPEND that it was opened without", file_with(host_at, [](Bytes &p) { put_le(p, 4, core_reader::le(p, 4, 4) | 02000, 4); }), ARMU_ERR_FORMAT},
      {"a host file with O_PATH and an access mode", file_with(host_at, [](Bytes &p) { put_le(p, 4, 010000002, 4); put_le(p, 8, 2, 4); }), ARMU_ERR_FORMAT},
      // What the note lists is bounded by what a process has, before the start makes anything of it: no more open files or descriptors than 1024.
      {"more open files than a process has descriptors", [&](Bytes &d) {
         Bytes end(88, 0);   // the read end of the first pipe, again
         put_le(end, 0, 3, 4);
         put_le(end, 72, 0, 4);
         for (int i = 0; i < 1025; i++) d = with_appended(d, kTagFile, end);
       }, ARMU_ERR_FORMAT},
      {"more descriptors than a process has", [](Bytes &d) { d = with_appended(d, kTagFd, Bytes(16 * 1025, 0)); }, ARMU_ERR_FORMAT},
  };
  for (const Case &k : cases) {
    Started s;
    s.g.host.add("/f", false, "ABCDEFGH");
    CHECK_MESSAGE(s.start(with_note(core, k.change)) == k.want, std::string(k.name));
  }
  // A path of PATH_MAX bytes or more is refused before it is walked, as a path the guest gives is.
  {
    std::string long_path;
    while (long_path.size() < 4096) long_path += "/a";
    Started s;
    s.g.host.add("/f", false, "ABCDEFGH");
    CHECK_EQ(s.start(with_note(core, file_with(host_at, path(long_path)))), ARMU_ERR_FORMAT);
    CHECK_NE(std::string(armu_linux_message(s.g.p)).find("PATH_MAX"), std::string::npos);
    CHECK_LT(s.g.host.stats, 16u);
  }
  Started ok;
  ok.g.host.add("/f", false, "ABCDEFGH");
  CHECK_EQ(ok.start(core), ARMU_OK);
}

// A core cannot make the process what no guest can make it: SIGKILL stays unblockable and without an action, whatever the note says.
TEST_CASE("test_a_note_of_armuser_cannot_block_or_ignore_sigkill") {
  Guest c;
  c.spin();
  c.sys(NR_getpid, {}, 19);
  c.raw({0xaa1303e0u});   // mov x0, x19
  c.mov(1, 9);
  c.mov(8, NR_kill);
  c.raw({kSvc});
  c.sys(NR_exit_group, {7});
  Proc whole;
  whole.start(c);
  to_pause(whole, c);
  const Bytes core = core_of(whole);
  const Bytes hostile = with_note(core, [&](Bytes &d) {
    Bytes t = payload_of(d, kTagThread, 0);
    put_le(t, 8, 1ull << 8 | 1ull << 18, 8);   // the signal mask of the thread
    d = with_record(d, kTagThread, 0, t);
    Bytes a = payload_of(d, 2, 0);
    put_le(a, 9 * 32, 1, 8);    // SIG_IGN for 9
    put_le(a, 19 * 32, 1, 8);   // and for 19
    d = with_record(d, 2, 0, a);
  });
  Started s;
  { const int32_t r = s.start(hostile); REQUIRE_MESSAGE(r == ARMU_OK, std::string(armu_linux_message(s.g.p))); }
  resume(s.g);
  s.g.run();
  CHECK_EQ(s.g.result, ARMU_LINUX_SIGNAL);
  CHECK_EQ(s.g.out.signal, 9);
}

// A core of another kernel whose memory lies in the lazy range (a mapping of 1 MiB or more): the pages the core holds are in the run, not zeros.
TEST_CASE("test_a_foreign_core_keeps_the_pages_it_holds_of_a_lazy_area") {
  Guest c;
  c.sys(NR_mmap, {0, 2u << 20, 3, 0x22, ~0ull, 0}, 19);
  put64_at(c, 19, 0, kValue);
  c.spin();
  c.raw({0xf9400275u, kMovX0X21, kMovX8Exit, kSvc});   // ldr x21, [x19]; exit_group(x21)
  Proc whole;
  whole.start(c);
  to_pause(whole, c);
  Bytes core = core_of(whole);
  REQUIRE_GE((uint64_t) whole.x(19), 1ull << 40);
  bool unnamed = false;
  for (size_t at = 0; at + 8 <= core.size(); at++)
    if (memcmp(core.data() + at, "ARMUSER", 8) == 0) { core[at] = 'X'; unnamed = true; }
  REQUIRE(unnamed);
  Started s;
  { const int32_t r = s.start(core); REQUIRE_MESSAGE(r == ARMU_OK, std::string(armu_linux_message(s.g.p))); }
  resume(s.g);
  s.g.run();
  CHECK_EQ(s.g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(s.g.p->st->x[21], kValue);
}

// The rule of the tests below: a core gives the run nothing that a guest could not have reached by running, and cannot crash, hang or exhaust the host.

// The user and group of the run are those of the configuration: a note that names others (root, say) is refused, as one of another memory size is.
TEST_CASE("test_a_note_of_armuser_cannot_name_another_user_than_the_configuration") {
  Proc whole;
  whole.uid = 1000;
  const Bytes core = waiting_core(whole, counter());
  { Started s; s.uid = 1000; CHECK_EQ(s.start(core), ARMU_OK); }
  { Started s; s.uid = 1000; CHECK_EQ(s.start(with_note(core, [](Bytes &d) { put_le(d, 56, 0, 4); })), ARMU_ERR_FORMAT); }   // uid 0
  { Started s; s.uid = 1000; CHECK_EQ(s.start(with_note(core, [](Bytes &d) { put_le(d, 60, 5, 4); })), ARMU_ERR_FORMAT); }   // gid 5
  { Started s; s.uid = 1001; CHECK_EQ(s.start(core), ARMU_ERR_FORMAT); }   // a core of another user than the run's
}

// The pages a core of another kernel takes from a file are the pages the process could read: a file it may not open is refused, and so is a file
// that is another file when a page is touched.
TEST_CASE("test_a_foreign_core_takes_only_pages_of_files_the_process_may_read_and_that_stay_the_same") {
  const std::vector<uint8_t> core = foreign_core_of_file();
  {
    Started s;
    s.uid = 1000;
    s.g.host.add("/f", false, "ABCDEFGH");
    s.g.host.files["/f"].perm = 0600;   // of the user 0
    CHECK_EQ(s.start(core), ARMU_ERR_FORMAT);
  }
  {
    Started s;
    s.uid = 1000;
    s.g.host.add("/f", false, "ABCDEFGH");
    s.g.host.files["/f"].perm = 0644;
    CHECK_EQ(s.start(core), ARMU_OK);
  }
  {
    // Another file at the path before the first touch, as a rename in a directory the guest may write gives.
    Started s;
    s.g.host.add("/f", false, "ABCDEFGH");
    { const int32_t r = s.start(core); REQUIRE_MESSAGE(r == ARMU_OK, std::string(armu_linux_message(s.g.p))); }
    s.g.host.add("/f", false, "SECRET!!");
    resume(s.g);
    s.g.run();
    CHECK_EQ(s.g.result, ARMU_LINUX_STOP);
    CHECK_EQ(s.g.out.reason, (uint32_t) ARMU_STOP_HOST);
    CHECK_NE(s.g.p->st->x[21], 0x2121544552434553ull);
  }
  {
    // A file of the same inode number and another identity (one of another device, a link to which the guest puts at the path): another file.
    Started s;
    s.g.host.add("/f", false, "ABCDEFGH");
    s.g.host.files["/f"].file_identity = 1;
    { const int32_t r = s.start(core); REQUIRE_MESSAGE(r == ARMU_OK, std::string(armu_linux_message(s.g.p))); }
    s.g.host.files["/f"].data = "SECRET!!";
    s.g.host.files["/f"].file_identity = 2;
    resume(s.g);
    s.g.run();
    CHECK_EQ(s.g.result, ARMU_LINUX_STOP);
    CHECK_EQ(s.g.out.reason, (uint32_t) ARMU_STOP_HOST);
    CHECK_NE(s.g.p->st->x[21], 0x2121544552434553ull);
  }
  {
    // A host that cannot prove the identity of the file cannot show it is the same file when a page is touched: the read fails.
    Started s;
    s.g.host.add("/f", false, "ABCDEFGH");
    s.g.host.files["/f"].file_identity = 0;
    { const int32_t r = s.start(core); REQUIRE_MESSAGE(r == ARMU_OK, std::string(armu_linux_message(s.g.p))); }
    resume(s.g);
    s.g.run();
    CHECK_EQ(s.g.result, ARMU_LINUX_STOP);
    CHECK_EQ(s.g.out.reason, (uint32_t) ARMU_STOP_HOST);
  }
}

// A core of another kernel whose NT_FILE the layer would scan for each segment: more entries than segments, an empty entry and entries that
// overlap are refused, so that no core makes the start take longer than its size.
TEST_CASE("test_a_foreign_core_with_a_hostile_nt_file_is_refused") {
  const std::vector<uint8_t> core = foreign_core_of_file();
  using Entry = std::array<uint64_t, 3>;
  const auto file_note = [&](const std::vector<Entry> &entries) {
    return [=](Bytes &d) {
      d.assign(16 + 24 * entries.size() + entries.size() + 1, 0);   // the names are empty
      put_le(d, 0, entries.size(), 8);
      put_le(d, 8, 4096, 8);
      for (size_t i = 0; i < entries.size(); i++)
        for (unsigned k = 0; k < 3; k++) put_le(d, 16 + 24 * i + 8 * k, entries[i][k], 8);
    };
  };
  struct Case {
    const char *name;
    std::vector<Entry> entries;
    int32_t want;
  };
  const std::vector<Case> cases = {
      {"more entries than a process has segments", std::vector<Entry>(70000, Entry{2 * 4096, 4096, 0}), ARMU_ERR_UNIMPL},
      {"an empty entry", {Entry{8 * 4096, 8 * 4096, 0}}, ARMU_ERR_FORMAT},
      {"an entry that ends before it starts", {Entry{8 * 4096, 4 * 4096, 0}}, ARMU_ERR_FORMAT},
      {"entries that overlap", {Entry{4 * 4096, 8 * 4096, 0}, Entry{6 * 4096, 10 * 4096, 0}}, ARMU_ERR_FORMAT},
  };
  for (const Case &k : cases) {
    Started s;
    s.g.host.add("/f", false, "ABCDEFGH");
    CHECK_MESSAGE(s.start(with_note_of(core, "CORE", core_reader::NT_FILE, file_note(k.entries))) == k.want, std::string(k.name));
  }
  for (const std::string name : {"", "/f"}) {
    Started s;
    s.g.host.add("/f", false, "ABCDEFGH");
    const auto malformed = with_note_of(core, "CORE", core_reader::NT_FILE, [&](Bytes &d) {
      file_note({Entry{4 * 4096, 8 * 4096, 0}})(d);
      d.resize(40);
      d.insert(d.end(), name.begin(), name.end());
    });
    CHECK_EQ(s.start(malformed), ARMU_ERR_FORMAT);
  }
}

// What the note keeps in lists is bounded by what a process has, and its numbers by what the layer does arithmetic on.
TEST_CASE("test_a_note_of_armuser_with_state_a_process_cannot_have_is_refused") {
  Proc g;
  const Bytes core = waiting_core(g, counter());
  constexpr uint32_t kTagVm = 6, kTagClock = 14;
  Bytes many_ranges(8, 0);   // the list 0, then more pairs than a process has mappings
  for (uint64_t i = 0; i < 65531; i++) { Bytes r = pairs_of({{0x100000 + 0x2000 * i, 0x101000 + 0x2000 * i}}); many_ranges.insert(many_ranges.end(), r.begin(), r.end()); }
  Bytes long_name(32, 0);   // start, end, offset, bits (a name), and the length of a name longer than a path
  put_le(long_name, 0, 0x100000, 8);
  put_le(long_name, 8, 0x101000, 8);
  put_le(long_name, 24, 0x200, 4);
  put_le(long_name, 28, 5000, 4);
  long_name.resize(32 + 5000, 'n');
  while (long_name.size() % 8) long_name.push_back(0);
  const auto replace = [](uint32_t tag, const Bytes &p) { return [=](Bytes &d) { d = with_record(d, tag, 0, p); }; };
  const auto status_flipped = [](Bytes &d) {
    Bytes p = payload_of(d, kTagFile, 0);
    put_le(p, 4, core_reader::le(p, 4, 4) ^ 2, 4);   // the access mode of a standard stream, which is the run's
    d = with_record(d, kTagFile, 0, p);
  };
  struct Case {
    const char *name;
    std::function<void(Bytes &)> change;
    int32_t want;
  };
  const auto stream_status = [](uint32_t flag) {
    return [=](Bytes &d) {
      Bytes p = payload_of(d, kTagFile, 0);
      put_le(p, 4, core_reader::le(p, 4, 4) | flag, 4);
      d = with_record(d, kTagFile, 0, p);
    };
  };
  Bytes infos;   // more signal information than 64 signals of the process and of 1536 threads
  for (int i = 0; i < 64 * 1537 + 1; i++) { Bytes e(40, 0); put_le(e, 4, 1, 4); infos.insert(infos.end(), e.begin(), e.end()); }
  const std::vector<Case> cases = {
      {"a stream whose access mode is not the run's", status_flipped, ARMU_ERR_FORMAT},
      {"a stream with O_PATH, which F_SETFL cannot set", stream_status(010000000), ARMU_ERR_FORMAT},
      {"a stream with O_DIRECT, which F_SETFL of the layer does not set", stream_status(0200000), ARMU_ERR_FORMAT},
      {"more signal information than a process has", [&](Bytes &d) { d = with_appended(d, 3, infos); }, ARMU_ERR_FORMAT},
      {"a lent page number whose address passes 2^64", replace(kTagLent, pairs_of({{0x000fffffffffffffull, 0}})), ARMU_ERR_FORMAT},
      {"a cpu time that is negative as a clock", replace(kTagClock, pairs_of({{1000, 1ull << 63}, {0, 0}, {0, 0}, {0, 0}, {0, 0}})), ARMU_ERR_FORMAT},
      {"more ranges than a process has mappings", replace(kTagRanges, many_ranges), ARMU_ERR_FORMAT},
      {"a mapping named by more than a path", replace(kTagVm, long_name), ARMU_ERR_FORMAT},
  };
  for (const Case &k : cases) {
    Started s;
    CHECK_MESSAGE(s.start(with_note(core, k.change)) == k.want, std::string(k.name));
    CHECK_EQ(s.file.outside, 0u);
  }
  // An auxiliary vector longer than the layer writes: refused, as the copy of every fork would be as long.
  Started a;
  CHECK_EQ(a.start(with_note_of(core, "CORE", core_reader::NT_AUXV, [](Bytes &d) { d.resize(1 << 20, 0); })), ARMU_ERR_UNIMPL);
}

// The pages of a core in the lazy range belong to the areas the note maps: a page where it maps nothing is refused, not given a place in the block.
TEST_CASE("test_a_note_of_armuser_with_pages_where_it_maps_nothing_is_refused") {
  Guest c;
  c.sys(NR_mmap, {0, 2u << 20, 3, 0x22, ~0ull, 0}, 19);
  put64_at(c, 19, 0, kValue);
  c.spin();
  const Bytes core = [&] { Proc whole; whole.start(c); to_pause(whole, c); return core_of(whole); }();
  constexpr uint32_t kTagLazyAreas = 9;
  Started ok;
  CHECK_EQ(ok.start(core), ARMU_OK);
  Started s;
  CHECK_EQ(s.start(with_note(core, [](Bytes &d) { d = with_record(d, kTagLent, 0, Bytes()); d = with_record(d, kTagLazyAreas, 0, Bytes()); })), ARMU_ERR_FORMAT);
}

// The segments of a core with the note lie in the memory or in the lazy areas of the note: one outside both is refused, at once and without a step
// for each of its pages (a segment of 2^40 bytes above the lazy range, whose bytes the file of 2^41 bytes would hold).
TEST_CASE("test_a_note_of_armuser_with_a_segment_outside_the_memory_is_refused") {
  Proc whole;
  Bytes core = waiting_core(whole, counter());
  const core_reader::Core parsed(core);
  REQUIRE(parsed.ok);
  const uint64_t at = core_reader::le(core, 32, 8) + 56 * (parsed.phnum - 1);
  REQUIRE_EQ(core_reader::le(core, at, 4), 1u);   // the last program header is a PT_LOAD segment
  put_le(core, at + 8, 0, 8);           // p_offset
  put_le(core, at + 16, 1ull << 48, 8);  // p_vaddr
  put_le(core, at + 32, 1ull << 40, 8);  // p_filesz
  put_le(core, at + 40, 1ull << 40, 8);  // p_memsz
  Started s;
  CHECK_EQ(s.start(core, kMemSize, 1ull << 41), ARMU_ERR_FORMAT);
  CHECK_EQ(s.file.outside, 0u);
}

// The registers of a core are those a cpu of the engine can hold (cpu.h), which msr and a run of the guest keep them to: an FPCR or FPSR bit the
// engine does not implement, or DIT in an engine without FEAT_DIT, is refused by the start and by the reader used alone, not by the first step.
TEST_CASE("test_a_core_with_registers_the_engine_does_not_implement_is_refused") {
  Proc whole;
  const Bytes core = waiting_core(whole, counter());
  const auto fp = [&](uint64_t at, uint32_t v) {
    return with_note_of(core, "CORE", core_reader::NT_FPREGSET, [=](Bytes &d) { put_le(d, at, v, 4); });
  };
  struct Case {
    const char *name;
    Bytes core;
  };
  const std::vector<Case> cases = {
      {"FPCR.IOE, a trap the engine does not take", fp(516, 1u << 8)},
      {"FPCR.AH of FEAT_AFP", fp(516, 1u << 1)},
      {"an FPSR bit outside the flags", fp(512, 1u << 31)},
  };
  for (const Case &k : cases) {
    Started s;
    CHECK_MESSAGE(s.start(k.core) == ARMU_ERR_UNIMPL, std::string(k.name));
    CHECK_MESSAGE(load(k.core) == ARMU_ERR_UNIMPL, std::string(k.name));
  }
  // DIT (pstate bit 24 of NT_PRSTATUS) in an engine of the base features, which have no FEAT_DIT.
  const Bytes dit = with_note_of(core, "CORE", core_reader::NT_PRSTATUS, [](Bytes &d) { put_le(d, 112 + 8 * 33, 1ull << 24, 8); });
  std::vector<uint64_t> base(armu_feature_words());
  REQUIRE_EQ(armu_features_base(base.data(), base.size()), ARMU_OK);
  armu_config cfg = ARMU_CONFIG_INIT;
  cfg.features = base.data();
  cfg.feature_words = (uint32_t) base.size();
  armu_engine *e = nullptr;
  REQUIRE_EQ(armu_engine_new(&cfg, &e), ARMU_OK);
  Blob b;
  b.bytes = dit;
  armu_cpu_state st;
  CHECK_EQ(armu_elf_core_load(e, dit.size(), Blob::read, &b, 0, &st), ARMU_ERR_UNIMPL);
  armu_engine_free(e);
  CHECK_EQ(load(dit), ARMU_OK);   // an engine with FEAT_DIT holds it
}

// A refused call takes nothing from the run: the second call on a run that started from a core, and one on a run with a page source of its own,
// leave the page source as it was.
TEST_CASE("test_a_refused_start_from_a_core_leaves_the_page_source_of_the_run") {
  Guest c = counter();
  c.code.pop_back();
  c.raw({kMovX0X21, kMovX8Exit, kSvc});
  Proc whole;
  const Bytes core = waiting_core(whole, c);
  {
    Started s;
    REQUIRE_EQ(s.start(core), ARMU_OK);
    CHECK_EQ(armu_linux_exec_core(s.g.p, core.size(), Blob::read, &s.file), ARMU_ERR_STATE);
    resume(s.g);
    s.g.run();
    CHECK_EQ(s.g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(s.g.status, (int32_t) ((kValue + 1) & 0xff));
  }
  {
    Proc g;
    Store store;
    g.start(counter());
    REQUIRE_EQ(change(g, store), ARMU_OK);
    Blob b;
    b.bytes = core;
    CHECK_EQ(armu_linux_exec_core(g.p, core.size(), Blob::read, &b), ARMU_ERR_STATE);
    CHECK_EQ(armu_linux_set_page_source(g.p, Store::give, &store), ARMU_ERR_STATE);   // the page source of the embedder is still there
  }
}

TEST_CASE("thread_cpu_time_continues_from_the_core") {
  Guest c;
  c.sys(NR_getpid, {}).sys(NR_clock_gettime, {3, kBuf});
  c.spin();
  c.sys(NR_clock_gettime, {3, kBuf + 16}).finish();
  Proc first;
  first.host.step_ns = 1000000;
  const Bytes core = waiting_core(first, c);
  REQUIRE_GT(first.get64(kBuf + 8), 0u);
  Started s;
  REQUIRE_EQ(s.start(core), ARMU_OK);
  resume(s.g);
  s.g.run();
  REQUIRE_EQ(s.g.result, ARMU_LINUX_EXIT);
  CHECK_GE(s.g.get64(kBuf + 24), first.get64(kBuf + 8));
}

TEST_CASE("monotonic_time_and_absolute_sleep_continue_from_the_core") {
  Guest c;
  c.sys(NR_clock_gettime, {1, kBuf});
  c.spin();
  c.sys(NR_clock_gettime, {1, kBuf + 16})
      .sys(NR_futex, {kBuf + 128, 9, 0, kBuf, 0, 1}, 20)   // FUTEX_WAIT_BITSET at the pre-core reading
      .sys(NR_timerfd_create, {1, 0})
      .sys(NR_timerfd_settime, {3, 1, kBuf + 48, 0})
      .sys(NR_timerfd_gettime, {3, kBuf + 80}, 21)
      .sys(NR_close, {3})
      .sys(NR_clock_nanosleep, {1, 1, kBuf + 64, 0}, 19).finish();
  Proc first;
  first.start(c);
  first.host.now_ns += 3000000000ll;
  const uint64_t deadline[] = {0, 0, 3, 200000000};
  first.put(kBuf + 48, deadline, sizeof deadline);
  to_pause(first, c);
  REQUIRE_EQ(first.get64(kBuf), 3u);
  first.host.now_ns += 7000000;
  const Bytes core = core_of(first);
  Started s;
  s.g.host.now_ns = 1000000000;
  REQUIRE_EQ(s.start(core), ARMU_OK);
  resume(s.g);
  s.g.run();
  REQUIRE_EQ(s.g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(s.g.get64(kBuf + 16), first.get64(kBuf));
  CHECK_EQ(s.g.get64(kBuf + 24), 7000000u);
  CHECK_EQ(s.g.x(19), 0);
  CHECK_EQ(s.g.x(20), -110);
  CHECK_EQ(s.g.x(21), 0);
  CHECK_EQ(s.g.get64(kBuf + 96), 0u);
  CHECK_EQ(s.g.get64(kBuf + 104), 193000000u);
  CHECK_EQ(s.g.host.slept_ns, 193000000ll);

  const Bytes old = with_note(core, [](Bytes &d) {
    d = with_record(d, 14, 0, pairs_of({{8007000000ull, 0}, {0, 0}, {0, 0}, {0, 0}, {0, 0}}));
  });
  Started legacy;
  REQUIRE_EQ(legacy.start(old), ARMU_OK);
  resume(legacy.g);
  legacy.g.run();
  CHECK_EQ(legacy.g.get64(kBuf + 16), 8u);
  CHECK_EQ(legacy.g.get64(kBuf + 24), 7000000u);

  Started malformed;
  CHECK_EQ(malformed.start(with_note(core, [](Bytes &d) {
    d = with_record(d, 14, 0, pairs_of({{1000, 0}, {0, 0}, {0, 0}, {0, 0}, {0, 0}, {1001, 0}}));
  })), ARMU_ERR_FORMAT);
}

// A start that fails leaves the run as it was: the monotonic clock a note carries is the guest's only once the start has succeeded.
TEST_CASE("test_a_start_from_a_core_that_fails_leaves_the_clock_of_the_run") {
  Proc whole;
  const Bytes core = waiting_core(whole, counter());
  Started s;
  constexpr uint32_t kTagClock = 14, kTagCwd2 = 4;
  const Bytes hostile = with_note(core, [&](Bytes &d) {
    d = with_record(d, kTagClock, 0, pairs_of({{1000000000000000000ull, 0}, {0, 0}, {0, 0}, {0, 0}, {0, 0}}));
    d = with_record(d, kTagCwd2, 0, Bytes{'a'});
  });
  CHECK_EQ(s.start(hostile), ARMU_ERR_FORMAT);
  Guest g;
  g.sys(NR_clock_gettime, {1, kBuf});
  g.sys(NR_exit_group, {0});
  const std::vector<uint8_t> elf = elf_of(g.code, 0, kBrk0 - 0x400000);
  const char *argv[] = {"guest", nullptr};
  REQUIRE_EQ(armu_linux_exec(s.g.p, elf.data(), elf.size(), argv, argv + 1), ARMU_OK);
  s.g.run();
  CHECK_EQ(s.g.result, ARMU_LINUX_EXIT);
  CHECK_LT(s.g.get64(kBuf), 1000000u);   // seconds: the clock of the host, not 10^9 s ahead
}

// The working directory of a note is one the process could have made its own with chdir: a directory, that its user may reach and search, of
// fewer than PATH_MAX bytes. The root, where every process starts, needs nothing.
TEST_CASE("test_a_note_of_armuser_names_only_a_working_directory_chdir_would_give") {
  Proc whole;
  const Bytes core = waiting_core(whole, counter());
  constexpr uint32_t kUser = 2000;
  const auto with_cwd = [&](const std::string &cwd) {
    return with_note(core, [&](Bytes &d) { put_le(d, 56, kUser, 4); d = with_record(d, kTagCwd, 0, Bytes(cwd.begin(), cwd.end())); });
  };
  const auto host_of = [](Started &s, int32_t home_perm) {
    s.uid = kUser;
    s.g.host.add("/home", true);
    s.g.host.add("/home/alice", true);
    s.g.host.files["/home/alice"].uid = 1000;
    s.g.host.files["/home/alice"].perm = home_perm;
    s.g.host.add("/home/alice/pub", true);
    s.g.host.add("/home/alice/pub/notes", false, "x");
  };
  struct Case {
    const char *name;
    std::string cwd;
    int32_t home_perm;
    int32_t want;
  };
  std::string long_cwd;
  while (long_cwd.size() < 4096) long_cwd += "/a";
  const std::vector<Case> cases = {
      {"the root", "/", 0700, ARMU_OK},
      {"a directory the user may reach", "/home/alice/pub", 0755, ARMU_OK},
      {"a directory under one the user may not search", "/home/alice/pub", 0700, ARMU_ERR_FORMAT},
      {"a file", "/home/alice/pub/notes", 0755, ARMU_ERR_FORMAT},
      {"a directory that is not there", "/home/bob", 0755, ARMU_ERR_FORMAT},
      {"a path of PATH_MAX bytes or more", long_cwd, 0755, ARMU_ERR_FORMAT},
  };
  for (const Case &k : cases) {
    Started s;
    host_of(s, k.home_perm);
    const int32_t r = s.start(with_cwd(k.cwd));
    const std::string why = std::string(k.name) + ": " + armu_linux_message(s.g.p);
    CHECK_MESSAGE(r == k.want, why);
  }
}

// A file the note names by its path is the file the path names at the start, after the checks of an open: its inode, identity and kind are
// what the host says then, not what the note says, and a name the guest changes later to reach another file fails the first use.
TEST_CASE("test_a_note_of_armuser_names_its_files_as_the_host_has_them_at_the_start") {
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 20);
  c.spin();
  c.sys(NR_read, {3, kBuf, 8}, 21);
  c.sys(NR_exit_group, {0});
  Proc whole;
  whole.uid = 1000;
  whole.host.add("/f", false, "ABCDEFGH");
  whole.start(c);
  whole.put_str(kPath, "/f");
  to_pause(whole, c);
  REQUIRE_EQ(whole.x(20), 3);
  const Bytes core = core_of(whole);
  const auto host_of = [](Started &s) {
    s.uid = 1000;
    s.g.host.add("/f", false, "ABCDEFGH");
    s.g.host.add("/secret", false, "SECRET!!");
    s.g.host.files["/secret"].perm = 0600;   // of the user 0
    return s.g.host.files["/secret"].ino;
  };
  // The note names the inode of /secret and no identity, a regular file or a directory (bits): what a guest learns with stat and puts in a core
  // it makes.
  const auto hostile = [&](uint64_t ino, uint32_t bits) {
    return with_note(core, [&](Bytes &d) {
      size_t nth = 0;
      for (const Rec &r : records_of(d)) {
        if (core_reader::le(d, r.at, 4) != kTagFile) continue;
        if (core_reader::le(d, r.payload, 4) == 2) {
          Bytes p = payload_of(d, kTagFile, nth);
          put_le(p, 24, ino, 8);
          put_le(p, 40, bits, 4);
          d = with_record(d, kTagFile, nth, p);
          return;
        }
        nth++;
      }
      FAIL("no file opened by its path");
    });
  };
  {
    // The kind is the host's: a read of the regular file reads it.
    Started s;
    const uint64_t secret = host_of(s);
    { const int32_t r = s.start(hostile(secret, 2)); REQUIRE_MESSAGE(r == ARMU_OK, std::string(armu_linux_message(s.g.p))); }
    resume(s.g);
    s.g.run();
    CHECK_EQ(s.g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(s.g.x(21), 8);
    CHECK_EQ(text(s.g, kBuf, 8), "ABCDEFGH");
  }
  {
    // The path names /secret before the first use, as a link the guest makes in a directory it may write does: the open there finds another file.
    Started s;
    const uint64_t secret = host_of(s);
    { const int32_t r = s.start(hostile(secret, 0)); REQUIRE_MESSAGE(r == ARMU_OK, std::string(armu_linux_message(s.g.p))); }
    s.g.host.files["/f"] = s.g.host.files["/secret"];
    resume(s.g);
    s.g.run();
    CHECK_NE(s.g.x(21), 8);
    CHECK_NE(text(s.g, kBuf, 8), "SECRET!!");
  }
}

// A start that fails leaves the run as it was: the status flags a note gives a standard stream are the stream's only once the start has succeeded.
TEST_CASE("test_a_start_from_a_core_that_fails_leaves_the_status_of_the_standard_streams") {
  Proc whole;
  const Bytes core = waiting_core(whole, counter());
  Guest g;
  g.sys(NR_fcntl, {0, 3}, 19);   // F_GETFL of each standard stream
  g.sys(NR_fcntl, {1, 3}, 20);
  g.sys(NR_fcntl, {2, 3}, 21);
  g.sys(NR_exit_group, {0});
  Proc fresh;
  fresh.start(g);
  fresh.run();
  REQUIRE_EQ(fresh.result, ARMU_LINUX_EXIT);

  const Bytes hostile = with_note(core, [&](Bytes &d) {
    for (size_t nth = 0; nth < 3; nth++) {
      Bytes p = payload_of(d, kTagFile, nth);
      if (core_reader::le(p, 0, 4) != 1) continue;
      put_le(p, 4, core_reader::le(p, 4, 4) | 04000 | 02000, 4);   // O_NONBLOCK and O_APPEND, which F_SETFL sets
      d = with_record(d, kTagFile, nth, p);
    }
    Bytes fd(16, 0);
    put_le(fd, 0, 5000, 4);   // a descriptor above the limit: the start fails after the files
    d = with_appended(d, kTagFd, fd);
  });
  Started s;
  CHECK_EQ(s.start(hostile), ARMU_ERR_FORMAT);
  const std::vector<uint8_t> elf = elf_of(g.code, 0, kBrk0 - 0x400000);
  const char *argv[] = {"guest", nullptr};
  REQUIRE_EQ(armu_linux_exec(s.g.p, elf.data(), elf.size(), argv, argv + 1), ARMU_OK);
  s.g.run();
  REQUIRE_EQ(s.g.result, ARMU_LINUX_EXIT);
  for (unsigned r : {19u, 20u, 21u}) CHECK_EQ(s.g.x(r), fresh.x(r));
}

TEST_CASE("test_restart_with_more_than_256_threads") {
  Guest c;
  c.mov(22, 300);
  const size_t loop = c.code.size();
  thread(c, 19, kStacks).sys(NR_futex, {kBuf, kFutexWait, 0, 0}).spin().parent();
  c.raw({0xf10006d6});  // subs x22, x22, #1
  c.code.push_back(0x54000001u | ((uint32_t) (loop - c.code.size()) & 0x7ffffu) << 5);
  c.spin().fork(20).finish().parent().finish();
  Proc whole;
  const Bytes core = waiting_core(whole, c);
  REQUIRE_EQ(whole.x(19), 400);
  Started s;
  REQUIRE_EQ(s.start(core), ARMU_OK);
  resume(s.g);
  s.g.run();
  REQUIRE_EQ(s.g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(s.g.x(20), 401);
}

TEST_CASE("test_a_child_core_restarts_without_its_parent") {
  Guest c;
  c.fork(19).spin().sys(NR_getppid, {}, 20).finish().parent().spin();
  Proc g;
  g.start(c);
  to_pause(g, c);
  core_reader::File f;
  REQUIRE_EQ(armu_linux_core_write(g.p, 101, core_reader::File::sink, &f, nullptr), ARMU_OK);
  Started s;
  REQUIRE_EQ(s.start(f.bytes), ARMU_OK);
  to_pause(s.g, c);
  resume(s.g);
  s.g.run();
  REQUIRE_EQ(s.g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(s.g.x(20), 1);
}

TEST_CASE("test_a_low_restored_cursor_skips_reserved_pids") {
  Guest c;
  c.spin().fork(19).finish().parent().finish();
  Proc whole;
  const Bytes core = with_note(waiting_core(whole, c), [](Bytes &d) {
    put_le(d, 24, 0, 8);
    put_le(d, 48, 1, 8);
  });
  Started s;
  REQUIRE_EQ(s.start(core), ARMU_OK);
  resume(s.g);
  s.g.run();
  REQUIRE_EQ(s.g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(s.g.x(19), 101);
}

TEST_CASE("test_a_live_thread_at_pid_max_does_not_advance_the_restored_cursor_past_the_limit") {
  Guest c;
  c.spin();
  thread(c, 19, kStacks).sys(NR_futex, {kBuf, kFutexWait, 0, 0}).spin().parent();
  c.spin().fork(20).finish().parent().finish();
  Proc whole;
  const Bytes core = with_note(waiting_core(whole, c), [&](Bytes &d) { put_le(d, 48, (1 << 22) - 1, 8); });
  Started first;
  REQUIRE_EQ(first.start(core), ARMU_OK);
  resume(first.g);
  to_pause(first.g, c);
  REQUIRE_EQ(first.g.x(19), (1 << 22) - 1);
  Started second;
  REQUIRE_EQ(second.start(core_of(first.g)), ARMU_OK);
  resume(second.g);
  second.g.run();
  REQUIRE_EQ(second.g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(second.g.x(20), 300);
}

// Earlier writers could leave the allocation cursor exactly at pid_max after handing out the last id.
TEST_CASE("test_restart_at_pid_max_skips_a_live_thread") {
  Guest c;
  c.spin().fork(19).finish().parent().finish();
  Proc whole;
  const Bytes core = with_note(waiting_core(whole, c), [&](Bytes &d) {
    put_le(d, 48, 1 << 22, 8);
    Bytes t = payload_of(d, kTagThread, 0);
    put_le(t, 0, 300, 8);
    d = with_record(d, kTagThread, 0, t);
  });
  Started s;
  REQUIRE_EQ(s.start(core), ARMU_OK);
  resume(s.g);
  s.g.run();
  REQUIRE_EQ(s.g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(s.g.x(19), 301);
}

TEST_CASE("test_pid_wrap_survives_core_restart_and_skips_live_ids") {
  constexpr int64_t last = (1 << 22) - 1;
  Guest c;
  c.spin().fork(19).finish().parent().sys(NR_wait4, {~0ull, 0, 0, 0}, 20).spin();
  thread(c, 21, kStacks).sys(NR_exit, {0}).parent();
  c.fork(22).finish().parent().finish();
  Proc whole;
  const Bytes core = with_note(waiting_core(whole, c), [&](Bytes &d) {
    put_le(d, 48, last, 8);
    put_le(d, 32, 300, 8);  // the group still holds the first id after wrap
  });
  Started first;
  REQUIRE_EQ(first.start(core), ARMU_OK);
  resume(first.g);
  to_pause(first.g, c);
  CHECK_EQ(first.g.x(19), last);
  CHECK_EQ(first.g.x(20), last);
  Started second;
  REQUIRE_EQ(second.start(core_of(first.g)), ARMU_OK);
  resume(second.g);
  second.g.run();
  REQUIRE_EQ(second.g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(second.g.x(21), 301);
  CHECK_EQ(second.g.x(22), 302);
}

// A core of a process that is not the first of its run, as a fork leaves: the started run is that process. It forks and waits for its child, and
// then dies of a fault: the outcome names its pid, and its core holds the signal that killed it.
TEST_CASE("test_a_run_started_from_a_core_of_another_pid_ends_as_that_pid") {
  constexpr uint64_t kPid = 4242;
  Guest c;
  c.spin();
  c.fork().sys(NR_exit, {0}).parent();
  c.sys(NR_wait4, {~0ull, 0, 0, 0});
  c.mov(9, 0);
  c.raw({ldr(0, 9, 0)});   // a load from page 0: SIGSEGV
  Proc whole;
  const Bytes core = with_note(waiting_core(whole, c), [&](Bytes &d) {
    put_le(d, 16, kPid, 8);       // the pid
    put_le(d, 48, kPid + 1, 8);   // the next pid
    Bytes t = payload_of(d, kTagThread, 0);
    put_le(t, 0, kPid, 8);        // the tid of its thread
    d = with_record(d, kTagThread, 0, t);
  });
  Started s;
  { const int32_t r = s.start(core); REQUIRE_MESSAGE(r == ARMU_OK, std::string(armu_linux_message(s.g.p))); }
  resume(s.g);
  s.g.run();
  REQUIRE_EQ(s.g.result, ARMU_LINUX_SIGNAL);
  CHECK_EQ(s.g.out.signal, 11);
  CHECK_EQ(s.g.out.pid, (int64_t) kPid);
  core_reader::File f;
  REQUIRE_EQ(armu_linux_core_write(s.g.p, kPid, core_reader::File::sink, &f, nullptr), ARMU_OK);
  const core_reader::Core written(f.bytes);
  REQUIRE(written.ok);
  REQUIRE_FALSE(written.of(core_reader::NT_PRSTATUS).empty());
  CHECK_EQ(core_reader::le(written.of(core_reader::NT_PRSTATUS)[0]->desc, 12, 2), 11u);   // pr_cursig
}

// A core of two threads: the second waits for the word at kBuf, which the first has just set, and the first is at the call that waits for the word
// at kBuf + 8, which the second sets and wakes once its wait ends. Every thread of a started run makes its call again: the first waits, the second
// finds its word changed and wakes it, and the run ends, whatever count of waiting turns the note gives.
TEST_CASE("test_a_run_started_from_a_core_ends_whatever_count_of_waiting_turns_its_note_gives") {
  Guest c;
  thread(c, 0, kStacks);
  c.sys(NR_futex, {kBuf, kFutexWait, 0, 0});
  c.mov(11, 1);
  store(c, 11, kBuf + 8);
  c.sys(NR_futex, {kBuf + 8, kFutexWake, 1}).sys(NR_exit, {0}).parent();
  c.mov(10, 1u << 20);   // longer than a slice: the second thread waits before the first goes on
  const uint64_t loop = c.here();
  c.raw({0xd100054au, 0xb5ffffeau});   // sub x10, x10, #1; cbnz x10, back to the sub
  c.mov(11, 1);
  store(c, 11, kBuf);
  c.sys(NR_futex, {kBuf + 8, kFutexWait, 0, 0});
  const uint64_t svc = c.here() - 4;
  c.sys(NR_exit_group, {5});
  Proc whole;
  whole.exact_budget = 1;
  whole.start(c, kMemSize, kWords);
  // Steps that leave the first thread near the end of its count, then one instruction at a time up to its call.
  for (int i = 0; i < 4096 && (whole.p->st->pc < loop || whole.x(10) > 1024); i++) REQUIRE_EQ(whole.step(1 << 10), ARMU_LINUX_YIELD);
  for (int i = 0; i < 4096 && whole.p->st->pc != svc; i++) REQUIRE_EQ(whole.step(1), ARMU_LINUX_YIELD);
  REQUIRE_EQ(whole.p->st->pc, svc);
  const Bytes core = with_note(core_of(whole), [&](Bytes &d) {
    Bytes p = payload_of(d, kTagSched, 0);
    put_le(p, 24, 1, 8);   // one thread waits
    d = with_record(d, kTagSched, 0, p);
  });
  Started s;
  { const int32_t r = s.start(core); REQUIRE_MESSAGE(r == ARMU_OK, std::string(armu_linux_message(s.g.p))); }
  // The code and the words are brought in first, so that no page that comes in ends the count before the first thread waits.
  for (uint64_t at : {uint64_t(svc & ~4095ull), kBuf}) {
    std::vector<uint8_t> page(4096);
    size_t len = 0;
    REQUIRE_EQ(armu_linux_mem_read(s.g.p, 100, at, page.data(), page.size(), &len), ARMU_OK);
  }
  s.g.run();
  CHECK_MESSAGE(s.g.result == ARMU_LINUX_EXIT, std::string(armu_linux_message(s.g.p)));
  CHECK_EQ(s.g.status, 5);
}

// A core of another kernel names ids a Linux process has: below the pid_max of Linux (2^22) and not negative.
TEST_CASE("test_a_foreign_core_with_ids_past_pid_max_is_refused") {
  Proc whole;
  Bytes core = waiting_core(whole, counter());
  for (size_t at = 0; at + 8 <= core.size(); at++)
    if (memcmp(core.data() + at, "ARMUSER", 8) == 0) core[at] = 'X';
  {
    Started ok;
    const int32_t r = ok.start(core);
    REQUIRE_MESSAGE(r == ARMU_OK, std::string(armu_linux_message(ok.g.p)));
  }
  const auto in_note = [&](uint32_t type, uint64_t at, uint64_t v) { return with_note_of(core, "CORE", type, [=](Bytes &d) { put_le(d, at, v, 4); }); };
  struct Case {
    const char *name;
    Bytes core;
  };
  const std::vector<Case> cases = {
      {"a pid of the largest pid_t", in_note(core_reader::NT_PRPSINFO, 24, 0x7fffffff)},
      {"a zero pid with other ids present", in_note(core_reader::NT_PRPSINFO, 24, 0)},
      {"a negative pid", in_note(core_reader::NT_PRPSINFO, 24, 0xffffffff)},
      {"its own parent", in_note(core_reader::NT_PRPSINFO, 28, 100)},
      {"a parent past pid_max", in_note(core_reader::NT_PRPSINFO, 28, 1 << 22)},
      {"a negative parent", in_note(core_reader::NT_PRPSINFO, 28, 0xffffffff)},
      {"a thread id past what a robust futex holds", in_note(core_reader::NT_PRSTATUS, 32, 0x40000000)},
  };
  for (const Case &k : cases) {
    Started s;
    CHECK_MESSAGE(s.start(k.core) == ARMU_ERR_FORMAT, std::string(k.name));
  }
}

// The name of a thread in the note ends at its first NUL and leaves the last byte zero, as PR_SET_NAME leaves it: PR_GET_NAME gives a string.
TEST_CASE("test_the_thread_name_of_a_note_of_armuser_is_a_string") {
  Guest c;
  c.spin();
  c.sys(NR_prctl, {16, kBuf, 0, 0, 0});   // PR_GET_NAME
  c.mov(9, kBuf);
  c.raw({0x39403d20u, kMovX8Exit, kSvc});   // ldrb w0, [x9, #15]; exit_group(x0)
  Proc whole;
  const Bytes core = waiting_core(whole, c);
  for (const std::string name : {std::string(16, 'A'), std::string("AB\0", 3) + std::string(13, 'C')}) {
    CAPTURE(name);
    Started s;
    const Bytes named = with_note(core, [&](Bytes &d) {
      Bytes t = payload_of(d, kTagThread, 0);
      std::copy(name.begin(), name.end(), t.begin() + 64);   // the name of the thread
      d = with_record(d, kTagThread, 0, t);
    });
    { const int32_t r = s.start(named); REQUIRE_MESSAGE(r == ARMU_OK, std::string(armu_linux_message(s.g.p))); }
    resume(s.g);
    s.g.run();
    REQUIRE_EQ(s.g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(s.g.status, 0);
  }
}

TEST_CASE("test_a_job_killed_while_stopped_does_not_replay_kill_from_its_core") {
  Proc g;
  Guest c;
  c.sys(NR_kill, {100, 19}).finish();
  g.start(c);
  REQUIRE_EQ(armu_linux_set_wait_for_signal(g.p, 1), ARMU_OK);
  REQUIRE_EQ(g.step(), ARMU_LINUX_WAIT);
  for (int tid : {0, 100}) REQUIRE_EQ(armu_linux_send_signal(g.p, 0, tid, 9), ARMU_OK);
  REQUIRE_EQ(g.step(), ARMU_LINUX_SIGNAL);
  CHECK_EQ(g.out.signal, 9);
  const auto core = core_of(g);
  Started s;
  REQUIRE_EQ(s.start(core), ARMU_OK);
  CHECK_EQ(s.g.step(), ARMU_LINUX_EXIT);
}
