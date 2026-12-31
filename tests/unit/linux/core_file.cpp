// Tests of the core file of a process (include/armuser/diagnostics.h, "Core file"), read back by the reader of tests/unit/core_reader.h, which shares
// no code with the writer: the headers, the notes and the memory must be what the run reports, also for pages that are not resident or never touched,
// and shapes a guest gives its memory must not break the writer.
#include "../linux_fixture.h"
#include "../core_reader.h"
#include "page_source.h"
#include "core_start.h"
#include "threads.h"

namespace {

using core_reader::Core;
using core_reader::File;
using core_reader::Note;

constexpr uint64_t kLazy = 1ull << 40;   // MAP_FIXED in the range of the lazy areas
constexpr uint64_t kMapFixed = 0x32;     // MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED

// A program that maps 16 pages and writes two of them, maps 2 MiB of which it touches two pages, maps 2 MiB it never touches, and waits.
Guest program() {
  Guest c;
  c.sys(NR_mmap, {0, 16 * 4096, 3, 0x22, ~0ull, 0}, 19);
  put64_at(c, 19, 0, 0x1111222233334444ull);
  put64_at(c, 19, 5 * 4096 + 8, 0x5555666677778888ull);
  c.sys(NR_mmap, {kLazy, 2ull << 20, 3, kMapFixed, ~0ull, 0}, 20);
  put64_at(c, 20, 0, 0x99990000aaaabbbbull);
  put64_at(c, 20, 3 * 4096, 0xccccddddeeeeffffull);
  c.sys(NR_mmap, {kLazy + (4ull << 20), 2ull << 20, 1, kMapFixed, ~0ull, 0}, 21);
  return c.spin().finish();
}

File write_core(Proc &g, int32_t expect = ARMU_OK) {
  File f;
  uint64_t size = 0;
  REQUIRE_EQ(armu_linux_core_write(g.p, 100, File::sink, &f, &size), expect);
  if (expect == ARMU_OK) {
    CHECK(f.ended);
    CHECK(f.in_order);
    CHECK_EQ(size, f.bytes.size());
    CHECK_EQ(f.zero_pieces, 0u);   // a page of zeros is a hole, never a piece
  }
  return f;
}

std::vector<armu_memory_mapping> mappings_of(const Proc &g) {
  size_t total = 0;
  REQUIRE_EQ(armu_linux_memory_mappings(g.p, 0, 0, nullptr, 0, &total), ARMU_OK);
  std::vector<armu_memory_mapping> m(total);
  REQUIRE_EQ(armu_linux_memory_mappings(g.p, 0, 0, m.data(), total, &total), ARMU_OK);
  return m;
}

// Every mapping of the report is a PT_LOAD segment with its protection; one that holds nothing has no contents, the others hold every byte the run
// gives for them. Returns the number of segments.
size_t check_memory(Proc &g, const Core &c) {
  size_t loads = 0;
  for (const auto &s : c.segments) loads += s.type == 1;
  const auto maps = mappings_of(g);
  CHECK_EQ(loads, maps.size());
  for (const armu_memory_mapping &m : maps) {
    const core_reader::Segment *s = c.load_at(m.start);
    REQUIRE(s != nullptr);
    CHECK_EQ(s->vaddr, m.start);
    CHECK_EQ(s->memsz, m.end - m.start);
    const uint32_t flags = (m.prot & 1 ? 4u : 0u) | (m.prot & 2 ? 2u : 0u) | (m.prot & 4 ? 1u : 0u);
    CHECK_EQ(s->flags, flags);
    if (m.rss_bytes == 0) {
      CHECK_EQ(s->filesz, 0u);
      continue;
    }
    REQUIRE_EQ(s->filesz, s->memsz);
    std::vector<uint8_t> want(4096), have(4096);
    for (uint64_t a = m.start; a < m.end; a += 4096) {
      size_t len = 0;
      REQUIRE_EQ(armu_linux_mem_read(g.p, 100, a, want.data(), 4096, &len), ARMU_OK);
      REQUIRE_EQ(len, 4096u);
      REQUIRE(c.read(a, have.data(), 4096));
      CHECK_MESSAGE(want == have, "the page at ", a);
    }
  }
  return loads;
}

const Note &only(const Core &c, uint32_t type) {
  const auto v = c.of(type);
  REQUIRE_EQ(v.size(), 1u);
  return *v[0];
}

}  // namespace

// The core of a process that waits: the header, the notes of its thread and of the process, and its memory as the run reports it.
TEST_CASE("test_a_core_holds_the_registers_notes_and_memory_of_the_process") {
  Proc g;
  const Guest c = program();
  g.start(c);
  to_pause(g, c);
  const uint64_t page = (uint64_t) g.x(19);
  // Registers the reader can tell apart: what the engine reports is what the core must hold.
  for (unsigned i = 0; i < 31; i++) g.p->st->x[i] += 0x0101010100000000ull * (i + 1);
  for (unsigned i = 0; i < 32; i++)
    for (unsigned b = 0; b < 16; b++) g.p->st->v[i][b] = (uint8_t) (i * 16 + b);
  g.p->st->tpidr_el0 = 0x7000123456789000ull;
  g.p->st->fpsr = 0x08000010;
  g.p->st->fpcr = 0x01000000;
  g.p->st->pstate = 0x60000000;
  const File f = write_core(g);
  const Core core(f.bytes);
  REQUIRE_MESSAGE(core.ok, core.why);
  CHECK_EQ(core.type, 4);       // ET_CORE
  CHECK_EQ(core.machine, 183);  // EM_AARCH64
  CHECK_EQ(core.segments[0].type, 4u);   // PT_NOTE first, as a kernel writes it

  const Note &pr = only(core, core_reader::NT_PRSTATUS);
  CHECK_EQ(pr.name, "CORE");
  CHECK_EQ(pr.desc.size(), 392u);
  CHECK_EQ(core_reader::prstatus_pid(pr), 100);
  for (unsigned i = 0; i < 31; i++) CHECK_EQ(core_reader::prstatus_reg(pr, i), g.p->st->x[i]);
  CHECK_EQ(core_reader::prstatus_reg(pr, 31), g.p->st->sp);
  CHECK_EQ(core_reader::prstatus_reg(pr, 32), g.p->st->pc);
  CHECK_EQ(core_reader::prstatus_reg(pr, 33), g.p->st->pstate);
  const Note &fp = only(core, core_reader::NT_FPREGSET);
  REQUIRE_EQ(fp.desc.size(), 528u);
  CHECK_EQ(memcmp(fp.desc.data(), g.p->st->v, 512), 0);
  CHECK_EQ(core_reader::le(fp.desc, 512, 4), g.p->st->fpsr);
  CHECK_EQ(core_reader::le(fp.desc, 516, 4), g.p->st->fpcr);
  const Note &tls = only(core, core_reader::NT_ARM_TLS);
  CHECK_EQ(tls.name, "LINUX");
  CHECK_EQ(core_reader::le(tls.desc, 0, 8), g.p->st->tpidr_el0);

  const Note &ps = only(core, core_reader::NT_PRPSINFO);
  REQUIRE_EQ(ps.desc.size(), 136u);
  CHECK_EQ(core_reader::le(ps.desc, 24, 4), 100u);
  CHECK_EQ(std::string((const char *) ps.desc.data() + 40), "guest");
  CHECK_EQ(std::string((const char *) ps.desc.data() + 56), "guest");
  CHECK(core.of(core_reader::NT_SIGINFO).empty());   // the process lives
  const Note &aux = only(core, core_reader::NT_AUXV);
  for (uint64_t type : {3ull, 6ull, 9ull, 25ull}) {   // AT_PHDR, AT_PAGESZ, AT_ENTRY, AT_RANDOM
    uint64_t found = ~0ull;
    for (size_t at = 0; at + 16 <= aux.desc.size(); at += 16)
      if (core_reader::le(aux.desc, at, 8) == type) found = core_reader::le(aux.desc, at + 8, 8);
    CHECK_EQ(found, auxv(g, type));
  }
  const Note &files = only(core, core_reader::NT_FILE);
  CHECK_EQ(core_reader::le(files.desc, 0, 8), 1u);   // the program's one segment from the file
  CHECK_EQ(core_reader::le(files.desc, 8, 8), 4096u);
  CHECK_EQ(core_reader::le(files.desc, 16, 8), 0x400000u);
  CHECK_EQ(std::string((const char *) files.desc.data() + 40), "guest");

  check_memory(g, core);
  uint64_t v = 0;
  CHECK(core.read(page + 5 * 4096 + 8, &v, 8));
  CHECK_EQ(v, 0x5555666677778888ull);
  CHECK(core.read(kLazy + 3 * 4096, &v, 8));
  CHECK_EQ(v, 0xccccddddeeeeffffull);
  CHECK(core.read(kLazy + 100 * 4096, &v, 8));   // a page of the area that was never touched: a hole
  CHECK_EQ(v, 0u);
  const core_reader::Segment *untouched = core.load_at(kLazy + (4ull << 20));
  REQUIRE(untouched != nullptr);
  CHECK_EQ(untouched->filesz, 0u);
  CHECK_EQ(untouched->flags, 4u);   // PROT_READ
  // The file is small: the stack and the areas are mostly holes.
  CHECK_LT(f.bytes.size() - std::count(f.bytes.begin(), f.bytes.end(), 0), 64 * 4096);
  resume(g);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
}

// With a page source and a small resident limit most pages are in the source: the core holds them all, and leaves the run as resident as it was.
TEST_CASE("test_a_core_reads_pages_in_the_source_without_bringing_them_in") {
  Proc g;
  const Guest c = program();
  g.start(c);
  to_pause(g, c);
  Store s;
  REQUIRE_EQ(change(g, s), ARMU_OK);
  REQUIRE_EQ(armu_linux_set_resident_limit(g.p, 8 * 4096), ARMU_OK);
  const armu_page_source_totals before = totals_of(g);
  REQUIRE_GT(before.source_bytes, 4096u);   // the pages the program wrote
  const uint64_t asked = s.asked;
  const File f = write_core(g);
  const armu_page_source_totals after = totals_of(g);
  CHECK_EQ(after.resident_bytes, before.resident_bytes);
  CHECK_EQ(after.source_bytes, before.source_bytes);
  CHECK_EQ(after.pages_brought_in, before.pages_brought_in);
  CHECK_GT(s.asked, asked);   // the pages came from the source
  const Core core(f.bytes);
  REQUIRE_MESSAGE(core.ok, core.why);
  check_memory(g, core);   // after the comparison of the core, which brings pages in to compare
  // A source that fails or cannot give a page now fails the call and not the run.
  REQUIRE_EQ(armu_linux_set_resident_limit(g.p, 4096), ARMU_OK);
  s.fail = -7;
  write_core(g, ARMU_ERR_HOST);
  s.fail = ARMU_HOST_FETCH_FIRST;
  write_core(g, ARMU_ERR_UNIMPL);
  s.fail = 0;
  resume(g);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
}

// The core of a program killed by a signal names the signal and the address, and holds the registers at the fault.
TEST_CASE("test_a_core_of_a_killed_process_holds_its_signal") {
  Proc g;
  Guest c;
  c.mov(23, 0xfeedfacecafef00dull);
  c.mov(9, 8);
  c.raw({str(10, 9, 0)});   // a store to address 8: SIGSEGV, SEGV_MAPERR
  g.start(c.finish());
  g.run();
  REQUIRE_EQ(g.result, ARMU_LINUX_SIGNAL);
  const File f = write_core(g);
  const Core core(f.bytes);
  REQUIRE_MESSAGE(core.ok, core.why);
  const Note &pr = only(core, core_reader::NT_PRSTATUS);
  CHECK_EQ(core_reader::le(pr.desc, 0, 4), 11u);   // si_signo
  CHECK_EQ(core_reader::le(pr.desc, 4, 4), 1u);    // si_code SEGV_MAPERR
  CHECK_EQ(core_reader::le(pr.desc, 12, 2), 11u);  // pr_cursig
  CHECK_EQ(core_reader::prstatus_reg(pr, 23), 0xfeedfacecafef00dull);
  CHECK_EQ(core_reader::prstatus_reg(pr, 32), 0x400078 + 4 * (c.code.size() - 4));   // the store, before the exit_group the program never reached
  const Note &si = only(core, core_reader::NT_SIGINFO);
  CHECK_EQ(core_reader::le(si.desc, 0, 4), 11u);
  CHECK_EQ(core_reader::le(si.desc, 8, 4), 1u);
  CHECK_EQ(core_reader::le(si.desc, 16, 8), 8u);   // si_addr
}

TEST_CASE("process_exit_after_a_core_restart_keeps_the_departed_leader_name") {
  Guest c;
  c.sys(NR_prctl, {15, kPath});
  thread(c, 19, kStacks).sys(NR_prctl, {15, kPath2}).sys(NR_futex, {kBuf, kFutexWait, 0, 0}).parent();
  c.sys(NR_exit, {0});
  Proc first;
  first.start(c);
  first.put_str(kPath, "leader");
  first.put_str(kPath2, "sibling");
  REQUIRE_EQ(armu_linux_set_wait_for_signal(first.p, 1), ARMU_OK);
  REQUIRE_EQ(first.step(), ARMU_LINUX_WAIT);
  const auto core = core_start::core_of(first);
  const auto changed = [&](const std::function<void(core_start::Bytes &)> &edit) {
    return core_start::with_note_of(core, "CORE", core_start::kNtPrpsinfo, edit);
  };
  for (const auto &bad : {core_start::without_notes(core, "CORE", core_start::kNtPrpsinfo),
                          changed([](auto &b) { b.resize(55); }),
                          changed([](auto &b) { b.resize(137); }),
                          changed([](auto &b) { std::fill_n(b.begin() + 40, 16, 'x'); }),
                          changed([](auto &b) { core_start::put_le(b, 24, 101, 4); })}) {
    core_start::Started rejected;
    CHECK_EQ(rejected.start(bad), ARMU_ERR_FORMAT);
  }
  core_start::Started s;
  static std::string leader;
  leader.clear();
  s.g.table.process_exit = [](void *, const armu_host_process_exit *event) {
    CHECK_EQ(event->tid, 101);
    CHECK_EQ(event->wstatus, 15);
    CHECK_EQ(std::string(event->thread_comm), "sibling");
    leader = event->comm;
  };
  REQUIRE_EQ(s.start(core), ARMU_OK);
  REQUIRE_EQ(armu_linux_send_signal(s.g.p, 0, 0, 15), ARMU_OK);
  REQUIRE_EQ(s.g.step(), ARMU_LINUX_SIGNAL);
  CHECK_EQ(leader, "leader");
}

TEST_CASE("a_foreign_core_detaches_the_external_parent_in_either_standard_note") {
  using namespace core_start;
  Guest c;
  c.spin().sys(NR_getppid, {}, 20).finish();
  Proc first;
  first.start(c);
  to_pause(first, c);
  File file;
  REQUIRE_EQ(armu_linux_core_write(first.p, 100, File::sink, &file, nullptr), ARMU_OK);
  const Bytes core = with_note_of(foreign(file.bytes), "CORE", kNtPrstatus, [](Bytes &d) { put_le(d, 36, 4100, 4); });
  for (const auto &input : {with_note_of(core, "CORE", kNtPrpsinfo, [](Bytes &d) { put_le(d, 28, 4100, 4); }),
                            without_notes(core, "CORE", kNtPrpsinfo)}) {
    Started s;
    REQUIRE_EQ(s.start(input), ARMU_OK);
    resume(s.g);
    s.g.run();
    REQUIRE_EQ(s.g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(s.g.x(20), 1);
  }
}

TEST_CASE("version_one_child_cores_restart_with_and_without_task_counters") {
  using namespace core_start;
  Guest c;
  c.fork(19).spin().sys(NR_getppid, {}, 20).finish().parent().spin();
  Proc first;
  first.start(c);
  to_pause(first, c);
  File file;
  REQUIRE_EQ(armu_linux_core_write(first.p, 101, File::sink, &file, nullptr), ARMU_OK);
  const Bytes counted = with_note(file.bytes, [](Bytes &d) {
    CHECK_EQ(core_reader::le(d, 4, 4), 2u);
    put_le(d, 4, 1, 4);
  });
  // Earlier writers without tag 18 stored the original parent in all process and thread notes.
  const Bytes original = with_note(counted, [](Bytes &d) {
    const auto records = records_of(d);
    const Rec *tasks = record(records, kTagTasks, 0);
    REQUIRE(tasks != nullptr);
    d.erase(d.begin() + tasks->at, d.begin() + tasks->payload + tasks->len);
    put_le(d, 24, 100, 8);
    put_le(d, 68, core_reader::le(d, 68, 4) | 8, 4);  // monotonic_passthrough
  });
  for (const auto &core : {counted, original}) {
    Started s;
    REQUIRE_EQ(s.start(core), ARMU_OK);
    to_pause(s.g, c);
    resume(s.g);
    s.g.run();
    REQUIRE_EQ(s.g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(s.g.x(20), 1);
  }
  for (const auto &bad : {with_note(original, [](Bytes &d) { put_le(d, 24, 102, 8); }),
                          with_note(original, [](Bytes &d) { put_le(d, 4, 2, 4); }),
                          with_note(counted, [](Bytes &d) { put_le(d, 24, 100, 8); })}) {
    Started s;
    CHECK_EQ(s.start(bad), ARMU_ERR_FORMAT);
  }
}

TEST_CASE("a_saturated_itimer_real_cannot_wake_a_thread_after_a_clock_change") {
  Proc first;
  first.host.now_ns = 1000000000000ll;
  Guest c;
  c.sys(NR_setitimer, {0, kBuf, 0}, 19).spin().sys(NR_rt_sigsuspend, {kBuf + 32, 8}).finish();
  first.start(c);
  const uint64_t set[] = {0, 0, 0x7fffffffffffffffull, 0};
  first.put(kBuf, set, sizeof set);
  to_pause(first, c);
  REQUIRE_EQ(first.x(19), 0);
  core_start::Started s;
  s.cfg.monotonic_passthrough = 1;
  s.g.host.now_ns = 42000000000ll;
  REQUIRE_EQ(s.start(core_start::core_of(first)), ARMU_OK);
  resume(s.g);
  REQUIRE_EQ(s.g.step(), ARMU_LINUX_STOP);
  CHECK_EQ(s.g.out.reason, ARMU_STOP_DEADLOCK);
}

TEST_CASE("changing_monotonic_passthrough_at_core_restart_preserves_itimer_real_remaining_time") {
  for (bool passthrough : {false, true}) {
    Proc first;
    first.host.now_ns = 1000000000000ll;
    auto cfg = config_for(&first.table);
    cfg.monotonic_passthrough = passthrough;
    REQUIRE_EQ(armu_linux_new(&cfg, &first.p), ARMU_OK);
    Guest c;
    c.sys(NR_setitimer, {0, kBuf, 0}, 19).spin().sys(NR_getitimer, {0, kBuf + 32}, 20).finish();
    const auto file = elf_of(c.code);
    const char *argv[] = {"guest", nullptr};
    REQUIRE_EQ(armu_linux_exec(first.p, file.data(), file.size(), argv, argv + 1), ARMU_OK);
    const uint64_t set[] = {2, 0, 1, 0};
    first.put(kBuf, set, sizeof set);
    to_pause(first, c);
    REQUIRE_EQ(first.x(19), 0);
    first.host.now_ns += 250000000;
    const auto core = core_start::core_of(first);
    for (bool restore : {false, true}) {
      CAPTURE(passthrough);
      CAPTURE(restore);
      core_start::Started s;
      s.cfg.monotonic_passthrough = restore;
      s.g.host.now_ns = passthrough == restore ? 1000500000000ll : 42000000000ll;
      REQUIRE_EQ(s.start(core), ARMU_OK);
      resume(s.g);
      REQUIRE_EQ(s.g.step(), ARMU_LINUX_EXIT);
      REQUIRE_EQ(s.g.x(20), 0);
      CHECK_EQ(s.g.get64(kBuf + 32), 2u);
      CHECK_EQ(s.g.get64(kBuf + 48), 0u);
      CHECK_EQ(s.g.get64(kBuf + 56), passthrough && restore ? 500000u : 750000u);
    }
  }
}

// A signal sent from outside and blocked by the guest is pending in the core, in the standard note and with its siginfo in the note ARMUSER: a run started
// from the core takes it when the guest unblocks it, and the process it kills shows the same siginfo, no sender.
TEST_CASE("test_a_core_written_with_a_signal_from_outside_pending_delivers_it_when_resumed") {
  constexpr uint64_t kSigusr1 = 10, kSet = kBuf + 0x100;
  Proc whole;
  Guest c;
  put64(c, kSet, 1ull << (kSigusr1 - 1));
  c.sys(NR_rt_sigprocmask, {0, kSet, 0, 8});   // SIG_BLOCK
  c.spin();
  c.sys(NR_rt_sigprocmask, {1, kSet, 0, 8});   // SIG_UNBLOCK
  c.sys(NR_exit_group, {0});
  whole.start(c.finish());
  to_pause(whole, c);
  REQUIRE_EQ(armu_linux_send_signal(whole.p, 0, 0, kSigusr1), ARMU_OK);
  const core_start::Bytes bytes = core_start::core_of(whole);

  const Core core(bytes);
  REQUIRE_MESSAGE(core.ok, core.why);
  const Note &pr = only(core, core_reader::NT_PRSTATUS);
  CHECK_EQ(core_reader::le(pr.desc, 16, 8), 1ull << (kSigusr1 - 1));   // pr_sigpend
  CHECK_EQ(core_reader::le(pr.desc, 24, 8), 1ull << (kSigusr1 - 1));   // pr_sighold
  const core_start::Bytes infos = core_start::payload_of(core_start::note_desc(bytes, "ARMUSER", core_start::kArmuserType), core_start::kTagSiginfo);
  REQUIRE_EQ(infos.size(), 40u);
  CHECK_EQ(core_reader::le(infos, 0, 4), 0u);          // for the process
  CHECK_EQ(core_reader::le(infos, 4, 4), kSigusr1);
  CHECK_EQ(core_reader::le(infos, 8, 4), 0u);          // SI_USER
  CHECK_EQ(core_reader::le(infos, 20, 4), 1u);         // with the sender
  CHECK_EQ(core_reader::le(infos, 24, 4), 0u);         // si_pid
  CHECK_EQ(core_reader::le(infos, 28, 4), 0u);         // si_uid

  core_start::Started s;
  { const int32_t r = s.start(bytes); REQUIRE_MESSAGE(r == ARMU_OK, s.message()); }
  resume(s.g);
  s.g.run();
  REQUIRE_EQ(s.g.result, ARMU_LINUX_SIGNAL);
  CHECK_EQ(s.g.out.signal, (int32_t) kSigusr1);
  const core_start::Bytes killed = core_start::core_of(s.g);
  const Core after(killed);
  REQUIRE_MESSAGE(after.ok, after.why);
  const Note &si = only(after, core_reader::NT_SIGINFO);
  CHECK_EQ(core_reader::le(si.desc, 0, 4), kSigusr1);
  CHECK_EQ(core_reader::le(si.desc, 8, 4), 0u);    // si_code SI_USER
  CHECK_EQ(core_reader::le(si.desc, 16, 4), 0u);   // si_pid
  CHECK_EQ(core_reader::le(si.desc, 20, 4), 0u);   // si_uid
}

namespace {

void restart_pipe_call(uint64_t nr) {
  constexpr uint64_t capacity = 65536;
  const bool writing = nr == NR_write || nr == NR_writev;
  const bool vector = nr == NR_readv || nr == NR_writev;
  const uint64_t data = writing ? kPath : kBuf;
  Guest c;
  c.sys(NR_pipe2, {kBuf + 8, 0});
  if (writing) c.sys(NR_write, {4, kStacks, capacity});
  const uint64_t fd = writing ? 4 : 3;
  thread(c, 19, kStacks).sys(nr, {fd | (1ull << 32), vector ? kIov : data, 1});
  store(c, 0, kRec);
  c.sys(NR_exit, {0}).parent();

  // Only the new host has input, so the peer cannot unblock the pipe until after restart.
  c.sys(NR_ppoll, {kPath2, 1, 0, 0, 8});
  if (writing) c.sys(NR_read, {3, kStacks, capacity}).sys(NR_read, {3, kBuf, 1});
  else c.sys(NR_write, {4, kPath, 1});
  c.sys(NR_exit, {0});

  Proc whole;
  whole.start(c, kMemSize, kWide);
  whole.put_str(kPath, "x");
  put_u64(whole, kPath2, 1ull << 32);   // POLLIN on stdin
  const uint64_t iov[] = {data, 1};
  whole.put(kIov, iov, sizeof iov);
  whole.host.in_open = true;
  REQUIRE_EQ(whole.step(), ARMU_LINUX_WAIT);
  REQUIRE_EQ(whole.get64(kRec), 0u);

  core_start::Started s;
  s.g.host.in = "go";
  const int32_t result = s.start(core_start::core_of(whole));
  REQUIRE_MESSAGE(result == ARMU_OK, s.message());
  REQUIRE_EQ(s.g.step(), ARMU_LINUX_EXIT);
  CHECK_EQ(s.g.get64(kRec), 1u);
  CHECK_EQ(s.g.get64(kBuf), uint64_t('x'));
}

std::string refused_wait(const Guest &c) {
  Proc whole;
  whole.start(c, kMemSize, kWide);
  REQUIRE_EQ(armu_linux_set_wait_for_signal(whole.p, 1), ARMU_OK);
  REQUIRE_EQ(whole.step(), ARMU_LINUX_WAIT);
  core_start::Started s;
  REQUIRE_EQ(s.start(core_start::core_of(whole)), ARMU_ERR_UNIMPL);
  return s.message();
}

}  // namespace

TEST_CASE("core_restarts_a_blocked_pipe_read") { restart_pipe_call(NR_read); }
TEST_CASE("core_restarts_a_blocked_pipe_readv") { restart_pipe_call(NR_readv); }
TEST_CASE("core_restarts_a_blocked_pipe_write") { restart_pipe_call(NR_write); }
TEST_CASE("core_restarts_a_blocked_pipe_writev") { restart_pipe_call(NR_writev); }

TEST_CASE("core_refuses_a_pipe_read_after_descriptor_reuse") {
  Guest c;
  c.sys(NR_pipe2, {kBuf, 0}).sys(NR_dup, {3});   // The same open file remains at 5.
  thread(c, 19, kStacks).sys(NR_read, {3, kPath, 1}).sys(NR_exit, {0}).parent();
  c.sys(NR_sched_yield, {}).sys(NR_dup3, {4, 3, 0}).sys(NR_exit, {0});
  const auto reason = refused_wait(c);
  CHECK(reason.find("thread 101") != std::string::npos);
  CHECK(reason.find("closed or replaced descriptor") != std::string::npos);
}

TEST_CASE("core_refuses_a_partial_pipe_write") {
  Guest c;
  c.sys(NR_pipe2, {kBuf, 0}).sys(NR_write, {4, kStacks, 65537}).finish();
  CHECK(refused_wait(c).find("partial write") != std::string::npos);
}

TEST_CASE("core_marks_only_a_partial_receive_as_unreplayable_before_checking_the_socket") {
  for (bool partial : {false, true}) {
    Guest c;
    c.sys(NR_socketpair, {1, 1, 0, kBuf});
    if (partial) c.sys(NR_write, {4, kPath, 1});
    c.sys(NR_recvfrom, {3, kPath2, 2, 0x100, 0, 0}).finish();   // MSG_WAITALL
    CHECK(refused_wait(c).find(partial ? "thread 100" : "descriptor 3") != std::string::npos);
  }
}

// A core written while a thread waits in ppoll under a mask of its own records the mask the thread had before the call: a run from the core makes the call
// again, and the mask it gives back when the call ends is the one from before.
TEST_CASE("test_a_core_written_while_ppoll_waits_under_a_mask_of_its_own_gives_back_the_mask_from_before_the_call_when_resumed") {
  constexpr uint64_t kSigusr1 = 10, kSigusr2 = 12, kSet = kBuf + 0x100, kWait = kBuf + 0x108, kAfter = kBuf + 0x110, kAction = kBuf + 0x200;
  constexpr uint64_t kBlocked = 1ull << (kSigusr1 - 1) | 1ull << (kSigusr2 - 1);
  Proc whole;
  Guest c;
  c.sys(NR_rt_sigaction, {kSigusr2, kAction, 0, 8}).sys(NR_rt_sigprocmask, {0, kSet, 0, 8}).sys(NR_ppoll, {0, 0, 0, kWait, 8}, 19);
  c.sys(NR_rt_sigprocmask, {0, 0, kAfter, 8}).finish();
  const uint64_t handler = c.here();
  c.raw({kRet});
  const auto act = action(c, handler, 0);
  whole.start(c);
  whole.put(kAction, act.data(), 32);
  put_u64(whole, kSet, kBlocked);
  put_u64(whole, kWait, 0);
  REQUIRE_EQ(armu_linux_set_wait_for_signal(whole.p, 1), ARMU_OK);
  REQUIRE_EQ(whole.step(0), ARMU_LINUX_WAIT);
  const core_start::Bytes bytes = core_start::core_of(whole);

  core_start::Started s;
  { const int32_t r = s.start(bytes); REQUIRE_MESSAGE(r == ARMU_OK, s.message()); }
  REQUIRE_EQ(armu_linux_set_wait_for_signal(s.g.p, 1), ARMU_OK);
  REQUIRE_EQ(s.g.step(0), ARMU_LINUX_WAIT);
  REQUIRE_EQ(armu_linux_send_signal(s.g.p, 0, 0, kSigusr2), ARMU_OK);
  REQUIRE_EQ(s.g.step(0), ARMU_LINUX_EXIT);
  CHECK_EQ(s.g.x(19), -kEintr);
  CHECK_EQ(s.g.get64(kAfter), kBlocked);
}

// Thousands of mappings: each is a segment of its own.
TEST_CASE("test_a_core_of_thousands_of_mappings") {
  Proc g;
  Guest c;
  constexpr uint64_t kPages = 6000;
  c.sys(NR_mmap, {kLazy, kPages * 4096, 3, kMapFixed, ~0ull, 0});
  for (uint64_t i = 0; i < kPages; i += 2) c.sys(NR_mprotect, {kLazy + i * 4096, 4096, 1});
  put64(c, kLazy + 4096, 0x1234);
  c.spin().finish();
  g.start(c);
  to_pause(g, c);
  const File f = write_core(g);
  const Core core(f.bytes);
  REQUIRE_MESSAGE(core.ok, core.why);
  CHECK_GE(check_memory(g, core), kPages);
  uint64_t v = 0;
  CHECK(core.read(kLazy + 4096, &v, 8));
  CHECK_EQ(v, 0x1234u);
}

// What the call refuses, and a sink that fails ends the call with its code.
TEST_CASE("test_the_core_entry_refuses_what_it_cannot_take") {
  Proc g;
  const Guest c = program();
  g.start(c);
  to_pause(g, c);
  File f;
  CHECK_EQ(armu_linux_core_write(nullptr, 100, File::sink, &f, nullptr), ARMU_ERR_ARG);
  CHECK_EQ(armu_linux_core_write(g.p, 100, nullptr, &f, nullptr), ARMU_ERR_ARG);
  CHECK_EQ(armu_linux_core_write(g.p, 101, File::sink, &f, nullptr), ARMU_ERR_ARG);
  CHECK_EQ(f.pieces, 0u);
  f.fail_at = 3;
  CHECK_EQ(armu_linux_core_write(g.p, 100, File::sink, &f, nullptr), ARMU_ERR_HOST);
  CHECK_EQ(f.pieces, 3u);
}

// The writer of elf.h on an engine alone, with no Linux layer: the caller's threads, ranges and notes, and the memory of the engine.
TEST_CASE("test_the_elf_writer_makes_a_core_of_an_engine_alone") {
  armu_engine *e = nullptr;
  const armu_config cfg = ARMU_CONFIG_INIT;
  REQUIRE_EQ(armu_engine_new(&cfg, &e), ARMU_OK);
  REQUIRE_EQ(armu_mem_map(e, 0x10000, 3 * 4096, ARMU_PROT_R | ARMU_PROT_W, nullptr), ARMU_OK);
  const uint64_t word = 0x0badc0ffee0ddf00ull;
  REQUIRE_EQ(armu_mem_write(e, 0x10000 + 2 * 4096 + 16, &word, 8), ARMU_OK);
  armu_cpu_state st[2] = {};
  st[0].pc = 0x10000;
  st[0].sp = 0x13000;
  st[1].x[7] = 77;
  armu_elf_core_thread threads[2] = {};
  threads[0].state = &st[0];
  threads[0].tid = 5;
  threads[0].signal = 6;
  threads[1].state = &st[1];
  threads[1].tid = 6;
  armu_elf_core_range ranges[] = {{0x10000, 3 * 4096, ARMU_PROT_R | ARMU_PROT_W, 0}, {0x20000, 4096, ARMU_PROT_R, ARMU_ELF_CORE_EMPTY}};
  const char own[] = "armuser state";
  armu_elf_core_note notes[] = {{"ARMUSER", own, sizeof own, 0x41, 0}};
  armu_elf_core core = {sizeof(armu_elf_core), 0, threads, 2, ranges, 2, notes, 1, nullptr, nullptr};
  File f;
  uint64_t size = 0;
  REQUIRE_EQ(armu_elf_core_write(e, &core, File::sink, &f, &size), ARMU_OK);
  CHECK_EQ(size, f.bytes.size());
  CHECK_EQ(f.zero_pieces, 0u);
  const Core c(f.bytes);
  REQUIRE_MESSAGE(c.ok, c.why);
  const auto prs = c.of(core_reader::NT_PRSTATUS);
  REQUIRE_EQ(prs.size(), 2u);
  CHECK_EQ(core_reader::prstatus_pid(*prs[0]), 5);
  CHECK_EQ(core_reader::le(prs[0]->desc, 12, 2), 6u);
  CHECK_EQ(core_reader::prstatus_reg(*prs[0], 32), 0x10000u);
  CHECK_EQ(core_reader::prstatus_pid(*prs[1]), 6);
  CHECK_EQ(core_reader::prstatus_reg(*prs[1], 7), 77u);
  // The caller's note follows the NT_PRSTATUS of the first thread.
  CHECK_EQ(c.notes[1].name, "ARMUSER");
  CHECK_EQ(std::string((const char *) c.notes[1].desc.data()), own);
  uint64_t v = 1;
  CHECK(c.read(0x10000 + 2 * 4096 + 16, &v, 8));
  CHECK_EQ(v, word);
  CHECK(c.read(0x10000, &v, 8));   // a hole
  CHECK_EQ(v, 0u);
  CHECK_FALSE(c.read(0x20000, &v, 8));   // no contents
  CHECK_EQ(c.load_at(0x20000)->flags, 4u);

  // A reader of the caller's: one page as zeros, the next from the reader, an error ends the call with it.
  struct Reader {
    int32_t at_error = 0;
    static int32_t read(void *user, uint64_t addr, void *page) {
      Reader &r = *(Reader *) user;
      if (r.at_error && addr == 0x11000) return r.at_error;
      if (addr == 0x10000) return ARMU_ELF_CORE_ZERO;
      memset(page, (int) (addr >> 12), 4096);
      return ARMU_OK;
    }
  } reader;
  core.read = Reader::read;
  core.read_user = &reader;
  File g;
  REQUIRE_EQ(armu_elf_core_write(nullptr, &core, File::sink, &g, nullptr), ARMU_OK);
  const Core cg(g.bytes);
  REQUIRE(cg.ok);
  uint8_t b = 0;
  CHECK(cg.read(0x11000, &b, 1));
  CHECK_EQ(b, 0x11);
  reader.at_error = -77;
  File h;
  CHECK_EQ(armu_elf_core_write(nullptr, &core, File::sink, &h, nullptr), -77);
  reader.at_error = 3;   // no code a reader has: refused
  CHECK_EQ(armu_elf_core_write(nullptr, &core, File::sink, &h, nullptr), ARMU_ERR_ARG);
  core.read = nullptr;

  // What the format cannot hold is refused before a byte is written.
  const auto refused = [&](armu_elf_core bad, int32_t code = ARMU_ERR_ARG) {
    File x;
    CHECK_EQ(armu_elf_core_write(e, &bad, File::sink, &x, nullptr), code);
    CHECK_EQ(x.pieces, 0u);
  };
  armu_elf_core bad = core;
  bad.thread_count = 0;
  refused(bad);
  armu_elf_core_range out_of_order[] = {ranges[1], ranges[0]};
  bad = core;
  bad.ranges = out_of_order;
  refused(bad);
  armu_elf_core_range odd[] = {{0x10000, 100, 1, 0}};
  bad = core;
  bad.ranges = odd;
  bad.range_count = 1;
  refused(bad);
  armu_elf_core_range wraps[] = {{~0xfffull, 0x2000, 1, 0}};
  bad.ranges = wraps;
  refused(bad);
  armu_elf_core_range prot[] = {{0x10000, 4096, 8, 0}};
  bad.ranges = prot;
  refused(bad);
  armu_elf_core_note long_name[] = {{"a name that is much longer than sixty-four bytes, which no reader of notes expects", own, 1, 1, 0}};
  bad = core;
  bad.notes = long_name;
  refused(bad);
  bad = core;
  bad.size = 8;
  refused(bad, ARMU_ERR_SIZE);
  CHECK_EQ(armu_elf_core_write(nullptr, &core, File::sink, &h, nullptr), ARMU_ERR_ARG);   // no engine and no reader
  CHECK_EQ(armu_elf_core_write(e, &core, nullptr, &h, nullptr), ARMU_ERR_ARG);
  armu_engine_free(e);
}

// With 65535 program headers or more the file counts them in section header 0 (PN_XNUM), as the reader expects.
TEST_CASE("test_the_elf_writer_counts_many_segments_with_extended_numbering") {
  armu_cpu_state st = {};
  armu_elf_core_thread thread = {};
  thread.state = &st;
  std::vector<armu_elf_core_range> ranges;
  for (uint64_t i = 0; i < 70000; i++) ranges.push_back({0x100000 + i * 0x2000, 4096, ARMU_PROT_R, ARMU_ELF_CORE_EMPTY});
  armu_elf_core core = {sizeof(armu_elf_core), 0, &thread, 1, ranges.data(), ranges.size(), nullptr, 0, nullptr, nullptr};
  armu_engine *e = nullptr;
  const armu_config cfg = ARMU_CONFIG_INIT;
  REQUIRE_EQ(armu_engine_new(&cfg, &e), ARMU_OK);
  File f;
  REQUIRE_EQ(armu_elf_core_write(e, &core, File::sink, &f, nullptr), ARMU_OK);
  armu_engine_free(e);
  const Core c(f.bytes);
  REQUIRE_MESSAGE(c.ok, c.why);
  CHECK_EQ(core_reader::le(f.bytes, 56, 2), 0xffffu);
  CHECK_EQ(c.phnum, 70001u);
  CHECK_EQ(c.segments.back().vaddr, 0x100000 + 69999 * 0x2000ull);
}

// The status flags an open keeps come back in a run from the core.
TEST_CASE("test_a_run_from_a_core_takes_a_file_opened_with_o_dsync") {
  constexpr uint64_t kODsync = 010000;
  Proc whole;
  whole.host.add("/f", false, "abcd");
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, kOWronly | kODsync, 0});
  c.spin();
  c.sys(NR_fcntl, {3, 3}, 19).finish();   // F_GETFL
  whole.start(c);
  whole.put_str(kPath, "/f");
  to_pause(whole, c);
  const core_start::Bytes bytes = core_start::core_of(whole);

  core_start::Started s;
  s.g.host.add("/f", false, "abcd");
  s.g.host.files.at("/f").ino = whole.host.files.at("/f").ino;
  { const int32_t r = s.start(bytes); REQUIRE_MESSAGE(r == ARMU_OK, s.message()); }
  resume(s.g);
  s.g.run();
  REQUIRE_EQ(s.g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(s.g.x(19) & kODsync, kODsync);
}

// A descriptor of a link itself is no file a run can open again: the core does not carry it, and says so.
TEST_CASE("test_a_core_with_a_descriptor_of_a_link_is_refused_by_that_name") {
  constexpr uint64_t kOPathNofollow = 010000000 | 0100000;
  Proc whole;
  whole.host.add("/l", false, "/f");
  whole.host.files.at("/l").link = true;
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, kOPathNofollow, 0});
  c.spin();
  c.finish();
  whole.start(c);
  whole.put_str(kPath, "/l");
  to_pause(whole, c);
  const core_start::Bytes bytes = core_start::core_of(whole);

  core_start::Started s;
  CHECK_EQ(s.start(bytes) == ARMU_OK, false);
  CHECK_EQ(s.message().find("descriptor 3 is an eventfd") != std::string::npos, true);
}

// A run started from a core has the capability sets of the process that wrote it, and a note cannot give a user other than 0 any.
TEST_CASE("test_a_core_keeps_the_capability_sets_and_gives_a_user_other_than_0_none") {
  constexpr uint64_t kCapget = 90, kCapset = 91, kHeader = kBuf, kData = kBuf + 0x40, kRead = kBuf + 0x80;
  constexpr uint32_t kTagCaps = 16;
  Proc whole;
  Guest c;
  put64(c, kHeader, 0x20080522);              // version 3, the calling process
  put64(c, kData, 0x3ull << 32);              // permitted 3, nothing effective or inheritable
  c.sys(kCapset, {kHeader, kData}, 19);
  c.spin();
  c.sys(kCapget, {kHeader, kRead}, 20);
  c.sys(NR_exit_group, {0});
  whole.start(c.finish());
  to_pause(whole, c);
  REQUIRE_EQ(whole.x(19), 0);
  const core_start::Bytes core = core_start::core_of(whole);

  core_start::Started s;
  { const int32_t r = s.start(core); REQUIRE_MESSAGE(r == ARMU_OK, s.message()); }
  resume(s.g);
  s.g.run();
  REQUIRE_EQ(s.g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(s.g.get32(kRead), 0u);       // effective
  CHECK_EQ(s.g.get32(kRead + 4), 3u);   // permitted
  CHECK_EQ(s.g.get32(kRead + 16), 0u);  // permitted, the capabilities from 32 on

  // The same program run by user 1000, whose note is given every set.
  Proc user;
  user.uid = 1000;
  user.start(c);
  to_pause(user, c);
  const core_start::Bytes all = core_start::with_note(core_start::core_of(user), [&](core_start::Bytes &d) {
    core_start::Bytes p(44, 0xff);
    d = core_start::with_appended(d, kTagCaps, p);
  });
  core_start::Started other;
  other.cfg.uid = 1000;
  { const int32_t r = other.start(all); REQUIRE_MESSAGE(r == ARMU_OK, other.message()); }
  resume(other.g);
  other.g.run();
  REQUIRE_EQ(other.g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(other.g.get32(kRead), 0u);
  CHECK_EQ(other.g.get32(kRead + 4), 0u);
}
