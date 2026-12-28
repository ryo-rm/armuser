// Tests of the memory report and of the record of first touches (include/armuser/linux.h, "Memory report" and "First touch"). The tests use the host
// table, assembler and process fixture of linux_fixture.h, and the helpers of memory.h.
#include "../linux_fixture.h"
#include "report.h"
#include "dynamic.h"
#include "memory.h"

namespace {

bool ascending(const std::vector<Map> &all) {
  for (size_t i = 1; i < all.size(); i++)
    if (all[i - 1].m.end > all[i].m.start) return false;
  return true;
}

#ifdef __EMSCRIPTEN__
constexpr bool kWasm = true;
#else
constexpr bool kWasm = false;
#endif
constexpr uint64_t kProtNone = 0, kProtRw = 3, kProtRx = 5, kMapFixed = 0x10, kNoreserve = 0x4000;

}  // namespace

// Every field of the report for the mappings of a guest that maps a file from an offset, maps and cuts anonymous memory, changes a protection, touches
// part of a lazy area and grows the heap.
TEST_CASE("test_the_report_lists_each_mapping_with_what_the_guest_asked_and_what_the_layer_holds") {
  Proc g;
  std::string data(0x3000, 'x');
  g.host.add("/f", false, data);
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 19)
      .sys(NR_mmap, {0, 0x2000, kProtRead, kMapPrivate, 3, 0x1000}, 21)                         // a file, from its second page
      .sys(NR_mmap, {0, 0x3000, kProtRw, kMapPrivate | kMapAnonymous, ~0ull, 0}, 22)            // three pages
      .sys(NR_munmap, {kStackLo - 0x5000 + 0x1000, 0x1000}, 0)                                  // the middle one goes
      .sys(NR_mmap, {kStackLo - 0x9000, 0x4000, kProtNone, kMapPrivate | kMapAnonymous | kMapFixed, ~0ull, 0}, 23)   // a reservation
      .sys(NR_mprotect, {kStackLo - 0x9000, 0x1000, kProtRw}, 0)                                 // its first page becomes usable
      .sys(NR_mmap, {0, 2 * kMiB, kProtRw, kMapPrivate | kMapAnonymous, ~0ull, 0}, 24)          // a lazy area
      .sys(NR_brk, {kBrk0 + 0x3000}, 25);
  poke(c, kLazyHi - 2 * kMiB, 1);
  poke(c, kLazyHi - 2 * kMiB + 5 * kPage, 1);
  poke(c, kLazyHi - kPage, 1);
  c.finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  const std::vector<Map> all = mappings_of(g.p, 0);
  CHECK_EQ(ascending(all), 1);
  const uint64_t file = g.x(21), anon = g.x(22), reserved = g.x(23), lazy = g.x(24);
  CHECK_EQ(file, kStackLo - 0x2000);
  CHECK_EQ(anon, kStackLo - 0x5000);
  CHECK_EQ(reserved, kStackLo - 0x9000);
  CHECK_EQ(lazy, kLazyHi - 2 * kMiB);
  // The program: its one segment, as the file of the program names it.
  const Map image = at(all, 0x400000);
  CHECK_EQ(std::string(image.name.c_str()), "guest");
  CHECK_EQ(image.m.end, 0x401000);
  CHECK_EQ(image.m.prot, kProtRw | 4);
  CHECK_EQ(image.m.offset, 0);
  CHECK_EQ(image.m.rss_bytes, 0x1000);
  CHECK_EQ(image.m.private_dirty_bytes, ARMU_MEMORY_UNKNOWN);
  // A file from its offset: read whole when mapped, and no page of it is told from the file.
  const Map f = at(all, file);
  CHECK_EQ(std::string(f.name.c_str()), "/f");
  CHECK_EQ(f.m.end, file + 0x2000);
  CHECK_EQ(f.m.offset, 0x1000);
  CHECK_EQ(f.m.prot, kProtRead);
  CHECK_EQ(f.m.flags, 0);
  CHECK_EQ(f.m.size_bytes, 0x2000);
  CHECK_EQ(f.m.rss_bytes, 0x2000);
  CHECK_EQ(f.m.private_dirty_bytes, ARMU_MEMORY_UNKNOWN);
  // The three pages that lost the middle one are two mappings, with the memory they hold.
  const Map low = at(all, anon), high = at(all, anon + 0x2000);
  CHECK_EQ(low.m.end, anon + 0x1000);
  CHECK_EQ(high.m.end, anon + 0x3000);
  CHECK_EQ(low.m.prot, kProtRw);
  CHECK_EQ(high.m.prot, kProtRw);
  CHECK_EQ(std::string(low.name.c_str()), "");
  CHECK_EQ(low.m.rss_bytes, 0x1000);
  CHECK_EQ(low.m.private_dirty_bytes, 0x1000);
  CHECK_EQ(at(all, anon + 0x1000).m.end, 0);
  // A reservation whose first page was made usable: two mappings that differ in protection.
  const Map open = at(all, reserved), shut = at(all, reserved + 0x1000);
  CHECK_EQ(open.m.end, reserved + 0x1000);
  CHECK_EQ(open.m.prot, kProtRw);
  CHECK_EQ(shut.m.end, reserved + 0x4000);
  CHECK_EQ(shut.m.prot, kProtNone);
  // A lazy area holds the pages that were touched.
  const Map big = at(all, lazy);
  CHECK_EQ(big.m.size_bytes, 2 * kMiB);
  CHECK_EQ(big.m.rss_bytes, 3 * kPage);
  CHECK_EQ(big.m.private_dirty_bytes, 3 * kPage);
  CHECK_EQ(big.m.prot, kProtRw);
  // The heap and the stack have the names of a kernel.
  const Map heap = at(all, kBrk0);
  CHECK_EQ(std::string(heap.name.c_str()), "[heap]");
  CHECK_EQ(heap.m.end, kBrk0 + 0x3000);
  CHECK_EQ(heap.m.prot, kProtRw);
  const Map stack = at(all, kStackLo);
  CHECK_EQ(std::string(stack.name.c_str()), "[stack]");
  CHECK_EQ(stack.m.end, kTop);
  CHECK_EQ(stack.m.rss_bytes, 8 * kMiB);
  CHECK_EQ(all.size(), 10);
}

// Anonymous mappings of one protection that touch are one mapping, as in a kernel, and mappings of one file at consecutive offsets too; a different
// protection, a different offset or a different file is another.
TEST_CASE("test_neighbours_that_a_kernel_holds_as_one_mapping_are_one") {
  Proc g;
  g.host.add("/f", false, std::string(0x3000, 'x'));
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 19)
      .sys(NR_mmap, {0, 0x1000, kProtRw, kMapPrivate | kMapAnonymous, ~0ull, 0}, 20)
      .sys(NR_mmap, {0, 0x1000, kProtRw, kMapPrivate | kMapAnonymous, ~0ull, 0}, 21)
      .sys(NR_mmap, {0, 0x1000, kProtRead, kMapPrivate | kMapAnonymous, ~0ull, 0}, 22)
      .sys(NR_mmap, {0, 0x1000, kProtRead, kMapPrivate, 3, 0x2000}, 23)
      .sys(NR_mmap, {0, 0x1000, kProtRead, kMapPrivate, 3, 0x1000}, 24)
      .sys(NR_mmap, {0, 0x1000, kProtRead, kMapPrivate, 3, 0x0000}, 25)
      .finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  const std::vector<Map> all = mappings_of(g.p, 0);
  CHECK_EQ(g.x(21), kStackLo - 0x2000);
  CHECK_EQ(g.x(22), kStackLo - 0x3000);
  const Map pair = at(all, kStackLo - 0x2000);
  CHECK_EQ(pair.m.end, kStackLo);
  CHECK_EQ(at(all, kStackLo - 0x3000).m.end, kStackLo - 0x2000);   // the read-only page is not part of it
  const Map one_file = at(all, kStackLo - 0x6000);
  CHECK_EQ(one_file.m.end, kStackLo - 0x3000);                      // three pages of /f, offsets 0, 0x1000 and 0x2000, one mapping
  CHECK_EQ(one_file.m.offset, 0);
  CHECK_EQ(std::string(one_file.name.c_str()), "/f");
}

// A fork gives the child the mappings of the parent, and what either maps or cuts after it is its own.
TEST_CASE("test_a_forked_child_has_the_mappings_of_the_parent_and_shares_nothing_after") {
  Proc g;
  Guest c;
  c.sys(NR_mmap, {0, 0x2000, kProtRw, kMapPrivate | kMapAnonymous, ~0ull, 0}, 19);
  c.fork(22);
  c.sys(NR_mmap, {0, 0x1000, kProtRead, kMapPrivate | kMapAnonymous, ~0ull, 0}, 20)   // the child's own
      .sys(NR_munmap, {kStackLo - 0x2000, 0x1000}, 0)                                      // and a page of what it was given
      .spin();
  c.parent().sys(NR_wait4, {~0ull, 0, 0, 0}).finish();
  g.start(c);
  CHECK_EQ(g.step(200000), ARMU_LINUX_YIELD);
  armu_memory_run run = {};
  REQUIRE_EQ(armu_linux_memory_run(g.p, &run), ARMU_OK);
  CHECK_EQ(run.processes, 2);
  const std::vector<Map> parent = mappings_of(g.p, 0), child = mappings_of(g.p, 1);
  CHECK_EQ(at(parent, kStackLo - 0x2000).m.end, kStackLo);
  CHECK_EQ(at(parent, kStackLo - 0x3000).m.end, 0);       // the child's page is not the parent's
  CHECK_EQ(at(child, kStackLo - 0x2000).m.end, 0);        // the page the child cut is gone from the child
  CHECK_EQ(at(child, kStackLo - 0x1000).m.end, kStackLo);
  CHECK_EQ(at(child, kStackLo - 0x3000).m.prot, kProtRead);
  armu_memory_process pp = {}, pc = {};
  REQUIRE_EQ(armu_linux_memory_process(g.p, 0, &pp), ARMU_OK);
  REQUIRE_EQ(armu_linux_memory_process(g.p, 1, &pc), ARMU_OK);
  CHECK_EQ(pp.mappings, parent.size());
  CHECK_EQ(pc.mappings, child.size());
  CHECK_EQ(pp.pid != pc.pid, 1);
  CHECK_EQ(run.held_bytes, pp.held_bytes + pc.held_bytes);
  CHECK_EQ(run.free_bytes, pp.free_bytes + pc.free_bytes);
}

// The totals of the run and of a process: what was configured, what is held, the peak and what is free; the code the engine decoded.
TEST_CASE("test_the_totals_say_what_is_configured_held_free_and_the_peak") {
  Proc g;
  Guest c;
  c.sys(NR_mmap, {0, 8 * kMiB, kProtRw, kMapPrivate | kMapAnonymous, ~0ull, 0}, 19);   // a lazy area
  touch_pages(c, kLazyHi - 8 * kMiB, 40);
  c.sys(NR_munmap, {kLazyHi - 8 * kMiB, 8 * kMiB}, 0).finish();                          // gone, so held is below the peak
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  armu_memory_run run = {};
  REQUIRE_EQ(armu_linux_memory_run(g.p, &run), ARMU_OK);
  CHECK_EQ(run.processes, 1);
  CHECK_EQ(run.memory_bytes, kMemSize);
  CHECK_EQ(run.held_bytes + run.free_bytes, kMemSize);
  CHECK_EQ(run.peak_bytes, run.held_bytes + 40 * kPage);
  CHECK_EQ(run.code_cache_bytes > 0, 1);
  CHECK_EQ(run.wasm_memory_bytes != 0, kWasm);        // the linear memory of a WebAssembly build, nothing elsewhere
  armu_memory_process proc = {};
  REQUIRE_EQ(armu_linux_memory_process(g.p, 0, &proc), ARMU_OK);
  CHECK_EQ(proc.pid, 100);
  CHECK_EQ(proc.memory_bytes, kMemSize);
  CHECK_EQ(proc.held_bytes, run.held_bytes);
  CHECK_EQ(proc.peak_bytes, run.peak_bytes);
  CHECK_EQ(proc.code_cache_bytes, run.code_cache_bytes);
  CHECK_EQ(proc.rss_bytes, proc.held_bytes);         // image, heap and stack are held whole, and the lazy area went
  CHECK_EQ(proc.mappings, 3);                        // the image, its bss and the stack
}

// What the layer holds for a mapping of the direct region (linux.h, "Memory report"): the pages it has handed out, which it does whole for a mapping the
// guest can use. A reservation (PROT_NONE, anonymous) hands out none until the guest opens it, as a kernel shows Rss 0 for it, and the memory it
// takes from the run is the same: the guest may reserve more than the run has, as Ruby's code generator reserves 128 MiB of a 64 MiB machine.
TEST_CASE("test_a_reservation_that_the_guest_never_opens_holds_nothing_and_takes_nothing_from_the_run") {
  Proc g;
  constexpr uint64_t kFlags = 0x22 | 0x100000, kBase = 0x1000000, kReserved = 36 * kMiB;
  Guest c;
  // 11 MiB of heap and 16 MiB of a lazy area that is touched leave less than the reservation free.
  c.sys(NR_brk, {kBase - kPage}, 18);
  c.sys(NR_mmap, {0, 16 * kMiB, kProtRw, kMapPrivate | kMapAnonymous, ~0ull, 0}, 19);
  touch_pages(c, kLazyHi - 16 * kMiB, 4096);
  c.sys(NR_mmap, {kBase, kReserved, kProtNone, kFlags, ~0ull, 0}, 21)
      .finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(21), kBase);
  armu_memory_process proc = {};
  REQUIRE_EQ(armu_linux_memory_process(g.p, 0, &proc), ARMU_OK);
  CHECK_EQ(proc.free_bytes < kReserved, 1);
  const std::vector<Map> all = mappings_of(g.p, 0);
  const Map reserved = at(all, kBase);
  CHECK_EQ(reserved.m.end, kBase + kReserved);
  CHECK_EQ(reserved.m.prot, kProtNone);
  CHECK_EQ(reserved.m.size_bytes, kReserved);
  CHECK_EQ(reserved.m.rss_bytes, 0);
  CHECK_EQ(reserved.m.private_dirty_bytes, 0);
  uint64_t rss = 0;
  for (const Map &m : all) rss += m.m.rss_bytes;
  CHECK_EQ(proc.rss_bytes, rss);
  CHECK_EQ(proc.held_bytes, rss);                     // nothing is held that no mapping shows
  CHECK_EQ(proc.held_bytes + proc.free_bytes, kMemSize);
  armu_memory_run run = {};
  REQUIRE_EQ(armu_linux_memory_run(g.p, &run), ARMU_OK);
  CHECK_EQ(run.held_bytes, proc.held_bytes);
}

// A reservation is opened by mprotect, and what is opened is handed out whole, so it is held and counted from then; the call fails with ENOMEM, and
// changes nothing, when the run has not that much free. Cutting a reservation or taking all of it away gives back what was opened and no more.
TEST_CASE("test_opening_a_reservation_takes_the_pages_it_opens_from_the_run") {
  Proc g;
  constexpr uint64_t kFlags = 0x22 | 0x100000, kBase = 0x1000000, kReserved = 36 * kMiB;
  Guest c;
  c.sys(NR_brk, {kBase - kPage}, 18);
  c.sys(NR_mmap, {0, 16 * kMiB, kProtRw, kMapPrivate | kMapAnonymous, ~0ull, 0}, 19);
  touch_pages(c, kLazyHi - 16 * kMiB, 4096);
  c.sys(NR_mmap, {kBase, kReserved, kProtNone, kFlags, ~0ull, 0}, 21)
      .sys(NR_mprotect, {kBase, kReserved, kProtRw}, 22)                    // more than is free
      .sys(NR_mprotect, {kBase + 8 * kPage, 3 * kPage, kProtRw}, 23)        // three pages
      .sys(NR_mprotect, {kBase + 10 * kPage, 2 * kPage, kProtRw}, 24)       // overlaps the three at the last page, and takes one more
      .finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(22), -kEnomem);
  CHECK_EQ(g.x(23), 0);
  CHECK_EQ(g.x(24), 0);
  armu_memory_process proc = {};
  REQUIRE_EQ(armu_linux_memory_process(g.p, 0, &proc), ARMU_OK);
  const std::vector<Map> all = mappings_of(g.p, 0);
  const Map before = at(all, kBase), open = at(all, kBase + 8 * kPage), after = at(all, kBase + 12 * kPage);
  CHECK_EQ(before.m.end, kBase + 8 * kPage);
  CHECK_EQ(before.m.prot, kProtNone);
  CHECK_EQ(before.m.rss_bytes, 0);
  CHECK_EQ(open.m.end, kBase + 12 * kPage);
  CHECK_EQ(open.m.prot, kProtRw);
  CHECK_EQ(open.m.rss_bytes, 4 * kPage);
  CHECK_EQ(open.m.private_dirty_bytes, 4 * kPage);
  CHECK_EQ(after.m.end, kBase + kReserved);
  CHECK_EQ(after.m.prot, kProtNone);
  CHECK_EQ(after.m.rss_bytes, 0);
  // The free pages that the touched lazy area was given lie inside the reservation: opening it moves what they hold, and the area reads as before.
  for (uint64_t i : {8, 9, 10, 11, 12}) CHECK_EQ(g.get(kLazyHi - 16 * kMiB + i * kPage, 1)[0], i);
  uint64_t rss = 0;
  for (const Map &m : all) rss += m.m.rss_bytes;
  CHECK_EQ(proc.rss_bytes, rss);
  CHECK_EQ(proc.held_bytes, rss);
  CHECK_EQ(proc.held_bytes + proc.free_bytes, kMemSize);
}

TEST_CASE("test_unmapping_a_reservation_gives_back_only_what_was_opened") {
  Proc g;
  constexpr uint64_t kFlags = 0x22 | 0x100000, kBase = 0x1000000, kReserved = 8 * kMiB;
  Guest c;
  c.sys(NR_mmap, {kBase, kReserved, kProtNone, kFlags, ~0ull, 0}, 20)
      .sys(NR_mprotect, {kBase + kPage, 2 * kPage, kProtRw}, 21)
      .sys(NR_munmap, {kBase, kReserved}, 22)
      .finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.x(22), 0);
  armu_memory_process proc = {};
  REQUIRE_EQ(armu_linux_memory_process(g.p, 0, &proc), ARMU_OK);
  CHECK_EQ(proc.held_bytes, kBrk0 - 0x400000 + 8 * kMiB);   // the image and the stack
  CHECK_EQ(proc.free_bytes, kMemSize - proc.held_bytes);
  CHECK_EQ(mappings_of(g.p, 0).size(), 3);
}

// MAP_NORESERVE changes nothing the layer can see: a mapping of a MiB or more is a lazy area that holds what is touched, a smaller one is handed out
// whole, as any mapping the guest can use is.
TEST_CASE("test_map_noreserve_holds_what_a_mapping_of_its_kind_holds") {
  Proc g;
  Guest c;
  c.sys(NR_mmap, {0, 2 * kMiB, kProtRw, kMapPrivate | kMapAnonymous | kNoreserve, ~0ull, 0}, 19)
      .sys(NR_mmap, {0, 8 * kPage, kProtRw, kMapPrivate | kMapAnonymous | kNoreserve, ~0ull, 0}, 20);
  poke(c, kLazyHi - 2 * kMiB, 1);
  poke(c, kLazyHi - 2 * kMiB + 7 * kPage, 1);
  c.finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  const std::vector<Map> all = mappings_of(g.p, 0);
  CHECK_EQ(at(all, g.x(19)).m.rss_bytes, 2 * kPage);
  CHECK_EQ(at(all, g.x(20)).m.rss_bytes, 8 * kPage);
}

// The functions never write past the buffer they are given, and refuse what is not theirs.
TEST_CASE("test_the_report_functions_bound_their_writes_and_refuse_bad_arguments") {
  Proc g;
  Guest c;
  c.sys(NR_mmap, {0, 0x1000, kProtRead, kMapPrivate | kMapAnonymous, ~0ull, 0}, 19).finish();
  g.start(c);
  g.run();
  armu_memory_mapping out[3];
  memset(out, 0xee, sizeof out);
  size_t total = 0;
  CHECK_EQ(armu_linux_memory_mappings(g.p, 0, 2, out, 1, &total), ARMU_OK);
  CHECK_EQ(total, 4);
  CHECK_EQ(out[0].start, kStackLo - 0x1000);   // the third of four: the image and its bss, this page, the stack
  CHECK_EQ(out[1].start, 0xeeeeeeeeeeeeeeeeull);   // untouched
  CHECK_EQ(armu_linux_memory_mappings(g.p, 0, 9, out, 3, &total), ARMU_OK);
  CHECK_EQ(total, 4);                          // a first past the end writes nothing
  CHECK_EQ(out[0].start, kStackLo - 0x1000);
  CHECK_EQ(armu_linux_memory_mappings(g.p, 1, 0, out, 3, &total), ARMU_ERR_ARG);
  CHECK_EQ(armu_linux_memory_mappings(nullptr, 0, 0, out, 3, &total), ARMU_ERR_ARG);
  CHECK_EQ(armu_linux_memory_mappings(g.p, 0, 0, nullptr, 3, &total), ARMU_ERR_ARG);
  CHECK_EQ(armu_linux_memory_mappings(g.p, 0, 0, out, 3, nullptr), ARMU_ERR_ARG);
  CHECK_EQ(armu_linux_memory_process(g.p, 1, nullptr), ARMU_ERR_ARG);
  armu_memory_process proc;
  CHECK_EQ(armu_linux_memory_process(g.p, 1, &proc), ARMU_ERR_ARG);
  CHECK_EQ(armu_linux_memory_run(nullptr, nullptr), ARMU_ERR_ARG);
  char name[3] = {'#', '#', '#'};
  size_t len = 99;
  CHECK_EQ(armu_linux_memory_mapping_name(g.p, 0, 0x400000, name, 3, &len), ARMU_OK);   // "guest" is longer than the buffer: its length, and 3 bytes
  CHECK_EQ(len, (size_t) 5);
  CHECK_EQ(memcmp(name, "gue", 3), 0);
  len = 99;
  CHECK_EQ(armu_linux_memory_mapping_name(g.p, 0, 0x400000, nullptr, 0, &len), ARMU_OK);
  CHECK_EQ(len, (size_t) 5);
  len = 99;
  CHECK_EQ(armu_linux_memory_mapping_name(g.p, 0, 0x402000, name, 3, &len), ARMU_ERR_ARG);   // no mapping starts there
  CHECK_EQ(armu_linux_memory_mapping_name(g.p, 5, 0x400000, name, 3, &len), ARMU_ERR_ARG);
  CHECK_EQ(len, (size_t) 99);   // a refusal leaves the out value as it was
  CHECK_EQ(armu_linux_memory_mapping_name(g.p, 0, 0x400000, name, 3, nullptr), ARMU_ERR_ARG);
}

// A reservation is not memory of the guest: the pages of it that nothing has taken may be lent to a lazy area, so MADV_DONTNEED over the reservation
// zeroes the pages that a mapping holds and leaves those of the lazy area alone.
TEST_CASE("test_giving_back_a_reservation_leaves_the_lazy_area_in_its_pages_alone") {
  Proc g;
  constexpr uint64_t kFlags = 0x22 | 0x100000, kBase = 0x1000000, kReserved = 36 * kMiB;
  Guest c;
  c.sys(NR_brk, {kBase - kPage}, 18);
  c.sys(NR_mmap, {0, 16 * kMiB, kProtRw, kMapPrivate | kMapAnonymous, ~0ull, 0}, 19);
  touch_pages(c, kLazyHi - 16 * kMiB, 4096);
  c.sys(NR_mmap, {kBase, kReserved, kProtNone, kFlags, ~0ull, 0}, 21)
      .sys(NR_madvise, {kBase, kReserved, 4}, 22)
      .finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(22), 0);
  for (uint64_t i = 0; i < 4096; i++)
    if (g.get(kLazyHi - 16 * kMiB + i * kPage, 1)[0] != (i & 0xff)) CHECK_EQ(i, ~0ull);   // a page of the area that lies in the reservation
}

// Moving a reservation moves no page of it: what lies in its untaken pages (a lent page of a lazy area, or what a mapping left) is not copied, the new one
// takes nothing from the run, and what the guest opens in it reads as zeros.
TEST_CASE("test_moving_a_reservation_copies_nothing_and_takes_nothing") {
  Proc g;
  constexpr uint64_t kFlags = 0x22 | 0x100000, kBase = 0x1000000, kReserved = 64 * kPage;
  Guest c;
  c.sys(NR_brk, {kBase - kPage}, 18);
  c.sys(NR_mmap, {0, 16 * kMiB, kProtRw, kMapPrivate | kMapAnonymous, ~0ull, 0}, 19);
  touch_pages(c, kLazyHi - 16 * kMiB, 4096);
  c.sys(NR_mmap, {kBase, kReserved, kProtNone, kFlags, ~0ull, 0}, 21)
      .sys(NR_mmap, {kBase + kReserved, kPage, kProtRw, kMapPrivate | kMapAnonymous | kMapFixed, ~0ull, 0}, 22)   // nothing above it is free
      .sys(NR_mremap, {kBase, kReserved, 2 * kReserved, 1}, 23)
      .finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(22), kBase + kReserved);
  const uint64_t to = g.x(23);
  CHECK_EQ(to != kBase, 1);
  CHECK_EQ(to < (1ull << 40), 1);
  armu_memory_process before = {};
  REQUIRE_EQ(armu_linux_memory_process(g.p, 0, &before), ARMU_OK);
  const Map moved = at(mappings_of(g.p, 0), to);
  CHECK_EQ(moved.m.end, to + 2 * kReserved);
  CHECK_EQ(moved.m.rss_bytes, 0);
  for (uint64_t i = 0; i < 4096; i++)
    if (g.get(kLazyHi - 16 * kMiB + i * kPage, 1)[0] != (i & 0xff)) CHECK_EQ(i, ~0ull);   // a page of the area that lies in the reservation
}

// A mapping at a fixed address inside the heap is a mapping of its own, as in a kernel, which cuts the heap around it: the report lists the heap
// as the parts beside it, and counts no address twice. A break that comes down takes the mapping with it.
TEST_CASE("test_the_report_cuts_the_heap_around_a_mapping_inside_it") {
  for (int shrink = 0; shrink < 2; shrink++) {
    Proc g;
    Guest c;
    c.sys(NR_brk, {kBrk0 + 16 * kPage}).sys(NR_mmap, {kBrk0 + 4 * kPage, kPage, kProtRead, kMapPrivate | kMapAnonymous | kMapFixed, ~0ull, 0}, 19);
    if (shrink) c.sys(NR_brk, {kBrk0 + 2 * kPage});
    c.finish();
    g.start(c);
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(g.x(19), kBrk0 + 4 * kPage);
    const std::vector<Map> all = mappings_of(g.p, 0);
    CHECK_EQ(ascending(all), 1);
    const Map low = at(all, kBrk0), inside = at(all, kBrk0 + 4 * kPage), high = at(all, kBrk0 + 5 * kPage);
    CHECK_EQ(std::string(low.name.c_str()), "[heap]");
    CHECK_EQ(low.m.end, kBrk0 + (shrink ? 2 : 4) * kPage);
    CHECK_EQ(inside.m.end, shrink ? 0 : kBrk0 + 5 * kPage);
    CHECK_EQ(high.m.end, shrink ? 0 : kBrk0 + 16 * kPage);
    if (!shrink) {
      CHECK_EQ(std::string(inside.name.c_str()), "");
      CHECK_EQ(inside.m.prot, kProtRead);
      CHECK_EQ(std::string(high.name.c_str()), "[heap]");
    }
    armu_memory_process totals;
    REQUIRE_EQ(armu_linux_memory_process(g.p, 0, &totals), ARMU_OK);
    uint64_t sum = 0;
    for (const Map &m : all) sum += m.m.end - m.m.start;
    CHECK_EQ(totals.mapped_bytes, sum);
  }
}

// The totals of the run and of a process end in words that are zero, the place of later counters.
TEST_CASE("test_the_totals_of_the_run_and_of_a_process_have_a_reserved_tail_of_zeros") {
  CHECK_EQ(sizeof(armu_memory_run), (size_t) 96);
  CHECK_EQ(sizeof(armu_memory_process), (size_t) 104);
  Proc g;
  Guest c;
  c.finish();
  g.start(c);
  armu_memory_run run;
  memset(&run, 0xee, sizeof run);
  REQUIRE_EQ(armu_linux_memory_run(g.p, &run), ARMU_OK);
  for (const uint64_t word : run.reserved) CHECK_EQ(word, 0u);
  armu_memory_process proc;
  memset(&proc, 0xee, sizeof proc);
  REQUIRE_EQ(armu_linux_memory_process(g.p, 0, &proc), ARMU_OK);
  for (const uint64_t word : proc.reserved) CHECK_EQ(word, 0u);
}
