// Tests of the record of first touches (include/armuser/linux.h, "First touch").
#include "../linux_fixture.h"
#include "threads.h"
#include "memory.h"
#include "report.h"

namespace {

struct Chain {
  armu_first_touch_chain c;
  std::vector<uint64_t> addresses;
};

std::vector<Chain> chains_of(armu_linux *p) {
  armu_first_touch_totals t = {};
  REQUIRE_EQ(armu_linux_first_touch_totals(p, &t), ARMU_OK);
  std::vector<Chain> out;
  for (uint64_t i = 0; i < t.chains; i++) {
    Chain ch = {};
    uint64_t buf[256];
    REQUIRE_EQ(armu_linux_first_touch_chain(p, i, &ch.c, buf, 256), ARMU_OK);
    ch.addresses.assign(buf, buf + std::min<uint32_t>(ch.c.frames, 256));
    out.push_back(ch);
  }
  return out;
}

// The chain of this kind with exactly these addresses, or a chain of nothing.
Chain find(const std::vector<Chain> &all, uint32_t kind, const std::vector<uint64_t> &addresses) {
  for (const Chain &ch : all)
    if (ch.c.kind == kind && ch.addresses == addresses) return ch;
  return Chain{};
}

// A guest of known functions, built with frame records as -fno-omit-frame-pointer builds them: h(x0 = first page, x1 = pages) stores to that many pages,
// f and g call h, and main calls f for 3 pages of a mapping of the direct region, g for 2 more, and h itself for 5 of a lazy area.
struct Frames {
  uint64_t loop_pc, f_calls_h, g_calls_h, main_calls_f, main_calls_g, main_calls_h, mmap_direct, mmap_lazy;
};

Frames build_frames(Guest &c) {
  Frames fr = {};
  const auto bl = [&](uint64_t target) { c.raw({0x94000000u | (uint32_t) ((int64_t) (target - c.here()) / 4) & 0x3ffffffu}); };
  c.raw({0x14000000u});   // b main, patched below
  const uint64_t h = c.here();
  c.raw({0xa9bf7bfdu, 0x910003fdu});   // stp x29, x30, [sp, #-16]!; mov x29, sp
  fr.loop_pc = c.here();
  c.raw({0x3900000au, 0x91400400u, 0xf1000421u, 0x54000001u | (((uint32_t) -3) & 0x7ffffu) << 5});   // strb w10, [x0]; add x0, x0, #0x1000; subs x1, x1, #1; b.ne
  c.raw({0xa8c17bfdu, 0xd65f03c0u});   // ldp x29, x30, [sp], #16; ret
  const uint64_t f = c.here();
  c.raw({0xa9bf7bfdu, 0x910003fdu});
  bl(h);
  fr.f_calls_h = c.here();
  c.raw({0xa8c17bfdu, 0xd65f03c0u});
  const uint64_t g = c.here();
  c.raw({0xa9bf7bfdu, 0x910003fdu});
  bl(h);
  fr.g_calls_h = c.here();
  c.raw({0xa8c17bfdu, 0xd65f03c0u});
  const uint64_t main = c.here();
  c.code[0] |= (uint32_t) ((main - 0x400078) / 4) & 0x3ffffffu;
  c.sys(NR_mmap, {0, 16 * kPage, 3, 0x22, ~0ull, 0}, 19);
  fr.mmap_direct = c.here() - 4;
  c.sys(NR_mmap, {0, 2 * kMiB, 3, 0x22, ~0ull, 0}, 20);
  fr.mmap_lazy = c.here() - 4;
  c.mov(10, 1);
  c.raw({0xaa1303e0u});   // mov x0, x19
  c.mov(1, 3);
  bl(f);
  fr.main_calls_f = c.here();
  c.mov(0, kStackLo - 0x10000 + 3 * kPage);
  c.mov(1, 2);
  bl(g);
  fr.main_calls_g = c.here();
  c.mov(0, kLazyHi - 2 * kMiB);
  c.mov(1, 5);
  bl(h);
  fr.main_calls_h = c.here();
  c.finish();
  return fr;
}

}  // namespace

// The pages that three known call chains touch are attributed to those chains, exactly: the program counter of the store, and the return addresses of the
// frame records above it.
TEST_CASE("test_first_touches_are_attributed_to_the_call_chains_that_made_them") {
  Proc g;
  g.first_touch_frames = 8;
  Guest c;
  const Frames fr = build_frames(c);
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  const std::vector<Chain> all = chains_of(g.p);
  const Chain via_f = find(all, ARMU_FIRST_TOUCH_INSN, {fr.loop_pc, fr.f_calls_h, fr.main_calls_f});
  const Chain via_g = find(all, ARMU_FIRST_TOUCH_INSN, {fr.loop_pc, fr.g_calls_h, fr.main_calls_g});
  const Chain bare = find(all, ARMU_FIRST_TOUCH_INSN, {fr.loop_pc, fr.main_calls_h});
  CHECK_EQ(via_f.c.events, 3);
  CHECK_EQ(via_f.c.bytes, 3 * kPage);
  CHECK_EQ(via_g.c.events, 2);
  CHECK_EQ(via_g.c.bytes, 2 * kPage);
  CHECK_EQ(bare.c.events, 5);
  CHECK_EQ(bare.c.bytes, 5 * kPage);
  // The first fetch of the program touches the page of its code, and the stack of a new program is built by the layer, with no thread to blame.
  CHECK_EQ(find(all, ARMU_FIRST_TOUCH_INSN, {0x400078}).c.events, 1);
  const Chain stack = find(all, ARMU_FIRST_TOUCH_CALL, {});
  CHECK_EQ(stack.c.events >= 1 && stack.c.events <= 2, 1);
  // The calls that map are counted with the length they asked for.
  const Chain direct = find(all, ARMU_FIRST_TOUCH_MMAP, {fr.mmap_direct});
  const Chain lazy = find(all, ARMU_FIRST_TOUCH_MMAP, {fr.mmap_lazy});
  CHECK_EQ(direct.c.events, 1);
  CHECK_EQ(direct.c.bytes, 16 * kPage);
  CHECK_EQ(lazy.c.bytes, 2 * kMiB);
  armu_first_touch_totals t = {};
  REQUIRE_EQ(armu_linux_first_touch_totals(g.p, &t), ARMU_OK);
  CHECK_EQ(t.frames, 8);
  CHECK_EQ(t.chains, all.size());
  CHECK_EQ(t.dropped_events, 0);
  CHECK_EQ(t.pages, 3 + 2 + 5 + 1 + stack.c.events);
  // Only what was touched is held: the stack that is held whole without the record, and the 16 pages and the 2 MiB that were mapped.
  armu_memory_run run = {};
  REQUIRE_EQ(armu_linux_memory_run(g.p, &run), ARMU_OK);
  CHECK_EQ(run.held_bytes, t.pages * kPage);
  CHECK_EQ(run.peak_bytes, run.held_bytes);
  CHECK_EQ(at(mappings_of(g.p, 0), kStackLo).m.rss_bytes, stack.c.events * kPage);
}

// The chain ends after the number of frames the run was asked for, the program counter included.
TEST_CASE("test_a_chain_has_at_most_the_frames_it_was_asked_for") {
  Proc g;
  g.first_touch_frames = 2;
  Guest c;
  const Frames fr = build_frames(c);
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  const std::vector<Chain> all = chains_of(g.p);
  CHECK_EQ(find(all, ARMU_FIRST_TOUCH_INSN, {fr.loop_pc, fr.f_calls_h}).c.events, 3);
  CHECK_EQ(find(all, ARMU_FIRST_TOUCH_INSN, {fr.loop_pc, fr.g_calls_h}).c.events, 2);
  CHECK_EQ(find(all, ARMU_FIRST_TOUCH_INSN, {fr.loop_pc, fr.main_calls_h}).c.events, 5);
}

// A broken chain shortens the walk and nothing else: a frame pointer that is not aligned, one that points outside guest memory, one at a record whose return
// address is zero and one at a record that points at itself give the program counter and the frames before the break, and the guest runs on.
TEST_CASE("test_a_broken_frame_chain_ends_the_walk_and_the_guest_runs_on") {
  Proc g;
  g.first_touch_frames = 16;
  Guest c;
  const uint64_t area = kStackLo - 0x10000;
  c.sys(NR_mmap, {0, 16 * kPage, 3, 0x22, ~0ull, 0}, 19);
  c.mov(29, 0x1001);                          // not aligned
  poke(c, area, 1);
  const uint64_t odd = c.here() - 4;
  c.mov(29, 0x20000000);                      // outside guest memory
  poke(c, area + kPage, 1);
  const uint64_t outside = c.here() - 4;
  c.mov(29, area);                            // a record of the page the first poke wrote: its return address is zero
  poke(c, area + 2 * kPage, 1);
  const uint64_t zero_lr = c.here() - 4;
  c.mov(9, area + 0x800);
  c.mov(11, area + 0x800);                    // a record whose caller is itself, with a return address
  c.mov(12, 0x400100);
  c.raw({0xa900312bu});                       // stp x11, x12, [x9]
  c.mov(29, area + 0x800);
  poke(c, area + 3 * kPage, 1);
  const uint64_t loops = c.here() - 4;
  c.finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  const std::vector<Chain> all = chains_of(g.p);
  CHECK_EQ(find(all, ARMU_FIRST_TOUCH_INSN, {odd}).c.events, 1);
  CHECK_EQ(find(all, ARMU_FIRST_TOUCH_INSN, {outside}).c.events, 1);
  CHECK_EQ(find(all, ARMU_FIRST_TOUCH_INSN, {zero_lr}).c.events, 1);
  CHECK_EQ(find(all, ARMU_FIRST_TOUCH_INSN, {loops, 0x400100}).c.events, 1);
}

// More distinct chains than the record keeps are counted and not kept: the totals say how many events fell outside it, and the pages add up.
TEST_CASE("test_the_record_is_bounded_and_says_what_did_not_fit") {
  Proc g;
  g.first_touch_frames = 4;
  Guest c;
  const uint64_t extra = 100, pages = 16384 + extra;
  c.sys(NR_mmap, {0, 16 * kPage, 3, 0x22, ~0ull, 0}, 19);
  c.sys(NR_mmap, {0, pages * kPage, 3, 0x22, ~0ull, 0}, 20);
  c.mov(10, 1);
  c.mov(0, kLazyHi - pages * kPage);
  c.mov(1, pages);
  c.mov(2, 1);
  c.mov(3, armu::lnx::kGuestLo + (88ull << 20) - 16 * kPage);   // the mapping of 16 pages, the first below the stack of a run of 96 MiB
  c.raw({0xaa0303fdu});                       // mov x29, x3: a frame record in memory that the loop changes
  const uint64_t top = c.here();
  c.raw({0xf9000462u, 0x3900000au, 0x91400400u, 0x91000442u, 0xf1000421u});   // str x2, [x3, #8]; strb w10, [x0]; add x0, x0, #0x1000; add x2, x2, #1; subs x1, x1, #1
  c.raw({0x54000001u | (((uint32_t) -5) & 0x7ffffu) << 5});                    // b.ne top
  c.finish();
  g.start(c, 96ull << 20);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  armu_first_touch_totals t = {};
  REQUIRE_EQ(armu_linux_first_touch_totals(g.p, &t), ARMU_OK);
  CHECK_EQ(t.chains, t.chains_max);
  const std::vector<Chain> all = chains_of(g.p);
  uint64_t kept = 0, loop_chains = 0;
  for (const Chain &ch : all) {
    if (ch.c.kind <= ARMU_FIRST_TOUCH_CALL) kept += ch.c.events;
    if (ch.c.kind == ARMU_FIRST_TOUCH_INSN && ch.addresses.size() == 2 && ch.addresses[0] == top + 4) loop_chains++;
  }
  CHECK_EQ(loop_chains + t.dropped_events >= pages, 1);
  CHECK_EQ(t.dropped_events > 0, 1);
  CHECK_EQ(t.dropped_bytes, t.dropped_events * kPage);
  CHECK_EQ(kept + t.dropped_events, t.pages);
}

// A block page that is lent to a lazy area is not at its own address in the direct region: an access there is a fault, and the page is held once.
TEST_CASE("test_a_page_lent_to_a_lazy_area_is_not_also_shown_at_its_own_address") {
  Proc g;
  g.first_touch_frames = 8;
  Guest c;
  c.sys(NR_mmap, {0, 2 * kMiB, 3, 0x22, ~0ull, 0}, 20);
  c.mov(10, 1);
  poke(c, kLazyHi - 2 * kMiB, 1);   // the first free page of the block is lent to it
  c.mov(1, armu::lnx::kGuestLo);
  c.raw({ldr(0, 1, 0)}).finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_SIGNAL);
  CHECK_EQ(g.out.signal, 11);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "the program was killed by signal 11 (data read at 0x10000, pc 0x4000cc)");
  armu_first_touch_totals t = {};
  REQUIRE_EQ(armu_linux_first_touch_totals(g.p, &t), ARMU_OK);
  armu_memory_run run = {};
  REQUIRE_EQ(armu_linux_memory_run(g.p, &run), ARMU_OK);
  CHECK_EQ(run.held_bytes, t.pages * kPage);
}

// The frame that the layer writes for a signal handler is charged to no call: the sigreturn that follows does not get its pages.
TEST_CASE("test_the_frame_of_a_signal_handler_is_not_charged_to_the_next_call") {
  Proc g;
  g.first_touch_frames = 8;
  Guest c;
  c.raw({0x14000000u});   // b main, patched below
  const uint64_t handler = c.here();
  c.raw({kRet});
  const uint64_t restorer = c.here();
  c.sys(NR_rt_sigreturn, {});
  const uint64_t main = c.here();
  c.code[0] |= (uint32_t) ((main - 0x400078) / 4) & 0x3ffffffu;
  const uint64_t area = kStackLo - kPage;   // where the first mapping of a page goes
  c.sys(NR_mmap, {0, kPage, 3, 0x22, ~0ull, 0}, 19);
  const uint64_t act[4] = {handler, 0x04000000, restorer, 0};
  for (int i = 0; i < 4; i++) {
    c.mov(0, act[i]);
    store(c, 0, area + 8 * i);
  }
  c.sys(NR_rt_sigaction, {10, area, 0, 8});
  c.sys(NR_kill, {100, 10}, 0);
  c.finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  uint64_t charged = 0, empty = 0;
  for (const Chain &ch : chains_of(g.p)) {
    if (ch.c.kind != ARMU_FIRST_TOUCH_CALL) continue;
    (ch.addresses.empty() ? empty : charged) += ch.c.events;
  }
  CHECK_EQ(charged, 0);
  CHECK_EQ(empty >= 2, 1);
}

// With first touches recorded an access by an instruction to a page of a reservation that mprotect has not opened is the fault of a kernel: SIGSEGV
// with SEGV_ACCERR, a permission fault, where an address that no mapping holds is SEGV_MAPERR.
TEST_CASE("test_an_access_to_a_reservation_is_the_fault_of_a_mapping_without_access") {
  Proc g;
  g.first_touch_frames = 8;
  Guest c;
  c.raw({0x14000000u});   // b main, patched below
  const std::vector<uint64_t> act = add_fault_handler(c, 0);
  const uint64_t main = c.here();
  c.code[0] |= (uint32_t) ((main - 0x400078) / 4) & 0x3ffffffu;
  for (int i = 0; i < 4; i++) {
    c.mov(0, act[i]);
    store(c, 0, kBuf + 0x100 + 8 * i);
  }
  c.sys(NR_rt_sigaction, {11, kBuf + 0x100, 0, 8});
  c.sys(NR_mmap, {kStackLo - 4 * kPage, 4 * kPage, 0, 0x32, ~0ull, 0}, 20);   // a reservation, below the stack
  c.mov(1, kStackLo - 3 * kPage);
  c.raw({ldr(0, 1, 0)});
  c.mov(9, kRec);
  c.raw({ldr(21, 9, 8), ldr(22, 9, 16), ldr(23, 9, 48)});  // si_code, si_addr and the syndrome of the first fault
  c.mov(1, kStackLo - 8 * kPage);                          // below the reservation nothing is mapped
  c.raw({ldr(0, 1, 0)});
  c.finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), kStackLo - 4 * kPage);
  CHECK_EQ(g.x(21), 2);                                    // SEGV_ACCERR
  CHECK_EQ(g.x(22), kStackLo - 3 * kPage);
  CHECK_EQ(g.x(23), 0x9200000f);                           // a data abort from EL0, a read, a permission fault
  CHECK_EQ(g.get64(kRec + 8), 1);                          // SEGV_MAPERR
  CHECK_EQ(g.get64(kRec + 48), 0x92000007);
}

// The totals end in four words that are zero, the place of later counters.
TEST_CASE("test_the_totals_are_80_bytes_and_their_reserved_words_are_zero") {
  CHECK_EQ(sizeof(armu_first_touch_totals), (size_t) 80);
  Proc g;
  g.first_touch_frames = 4;
  Guest c;
  c.finish();
  g.start(c);
  armu_first_touch_totals t;
  memset(&t, 0xee, sizeof t);
  REQUIRE_EQ(armu_linux_first_touch_totals(g.p, &t), ARMU_OK);
  CHECK_EQ(t.pad, 0u);
  for (const uint64_t word : t.reserved) CHECK_EQ(word, 0u);
}
