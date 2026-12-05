// FEAT_LRCPC and FEAT_LRCPC2: load-acquire RCpc (LDAPR), the unscaled-offset forms (LDAPUR, LDAPURS, STLUR). x1 points into the memory word in every test.
#include "../core_fixture.h"

static const uint64_t kWord = kBase + 0x100;
static const uint64_t kPg = 0x10000000;  // outside the direct region

// One instruction at kBase with x0 = x0_in and x1 = addr, on memory holding mem.
static void rcpc_run(Fx *f, uint32_t word, uint64_t addr, uint64_t mem, uint64_t x0_in) {
  put(f, kBase, word);
  put64(f, kWord, mem);
  f->st->x[0] = x0_in; f->st->x[1] = addr;
  f->st->pc = kBase;
  CHECK_EQ(armu_cpu_run(f->c, 1, ARMU_RUN_EXACT, &f->ev), ARMU_OK);
}

TEST_CASE("test_ldapr_loads_the_zero_extended_value_of_each_size") {
  Fx f; fx_new(&f);
  rcpc_run(&f, 0xf8bfc020, kWord, 0x8899aabbccddeeff, ~0ull);  // ldapr x0, [x1]
  CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
  CHECK_EQ(f.st->x[0], 0x8899aabbccddeeff);
  rcpc_run(&f, 0xb8bfc020, kWord, 0x8899aabbccddeeff, ~0ull);  // ldapr w0, [x1]
  CHECK_EQ(f.st->x[0], 0xccddeeff);
  rcpc_run(&f, 0x78bfc020, kWord, 0x8899aabbccddeeff, ~0ull);  // ldaprh w0, [x1]
  CHECK_EQ(f.st->x[0], 0xeeff);
  rcpc_run(&f, 0x38bfc020, kWord, 0x8899aabbccddeeff, ~0ull);  // ldaprb w0, [x1]
  CHECK_EQ(f.st->x[0], 0xff);
  fx_free(&f);
}

TEST_CASE("test_ldapur_adds_the_signed_unscaled_offset") {
  Fx f; fx_new(&f);
  rcpc_run(&f, 0xd95f8020, kWord + 8, 0x1122334455667788, 0);  // ldapur x0, [x1, #-8]
  CHECK_EQ(f.st->x[0], 0x1122334455667788);
  rcpc_run(&f, 0x99404020, kWord - 4, 0x1122334455667788, ~0ull);  // ldapur w0, [x1, #4]
  CHECK_EQ(f.st->x[0], 0x55667788);
  fx_free(&f);
}

TEST_CASE("test_ldapur_of_narrow_sizes_zero_extends") {
  Fx f; fx_new(&f);
  rcpc_run(&f, 0x595fe020, kWord + 2, 0x8899aabbccddeeff, ~0ull);  // ldapurh w0, [x1, #-2]
  CHECK_EQ(f.st->x[0], 0xeeff);
  rcpc_run(&f, 0x19401020, kWord, 0x8899aabbccddeeff, ~0ull);  // ldapurb w0, [x1, #1]
  CHECK_EQ(f.st->x[0], 0xee);
  fx_free(&f);
}

TEST_CASE("test_ldapurs_sign_extends_to_the_destination_width") {
  Fx f; fx_new(&f);
  rcpc_run(&f, 0x19dff020, kWord + 1, 0x80, 0x1111111111111111);  // ldapursb w0, [x1, #-1]
  CHECK_EQ(f.st->x[0], 0xffffff80);
  rcpc_run(&f, 0x199ff020, kWord + 1, 0x80, 0x1111111111111111);  // ldapursb x0, [x1, #-1]
  CHECK_EQ(f.st->x[0], 0xffffffffffffff80);
  rcpc_run(&f, 0x59dfe020, kWord + 2, 0x8000, 0x1111111111111111);  // ldapursh w0, [x1, #-2]
  CHECK_EQ(f.st->x[0], 0xffff8000);
  rcpc_run(&f, 0x599fe020, kWord + 2, 0x8000, 0x1111111111111111);  // ldapursh x0, [x1, #-2]
  CHECK_EQ(f.st->x[0], 0xffffffffffff8000);
  rcpc_run(&f, 0x999fc020, kWord + 4, 0x80000000, 0x1111111111111111);  // ldapursw x0, [x1, #-4]
  CHECK_EQ(f.st->x[0], 0xffffffff80000000);
  rcpc_run(&f, 0x19dff020, kWord + 1, 0x7f, 0x1111111111111111);  // a positive byte stays positive
  CHECK_EQ(f.st->x[0], 0x7f);
  fx_free(&f);
}

TEST_CASE("test_stlur_stores_the_low_bytes_of_the_register") {
  Fx f; fx_new(&f);
  rcpc_run(&f, 0xd91f8020, kWord + 8, 0, 0xaabbccddeeff0011);  // stlur x0, [x1, #-8]
  CHECK_EQ(mem64(&f, kWord), 0xaabbccddeeff0011);
  rcpc_run(&f, 0x99004020, kWord, ~0ull, 0xaabbccddeeff0011);  // stlur w0, [x1, #4]
  CHECK_EQ(mem64(&f, kWord), 0xeeff0011ffffffff);
  rcpc_run(&f, 0x59002020, kWord, ~0ull, 0xaabbccddeeff0011);  // stlurh w0, [x1, #2]
  CHECK_EQ(mem64(&f, kWord), 0xffffffff0011ffff);
  rcpc_run(&f, 0x19001020, kWord, ~0ull, 0xaabbccddeeff0011);  // stlurb w0, [x1, #1]
  CHECK_EQ(mem64(&f, kWord), 0xffffffffffff11ff);
  fx_free(&f);
}

TEST_CASE("test_the_zero_register_and_sp") {
  Fx f; fx_new(&f);
  rcpc_run(&f, 0xd900803f, kWord, ~0ull, 5);  // stlur xzr, [x1, #8]
  CHECK_EQ(mem64(&f, kWord), ~0ull);
  CHECK_EQ(mem64(&f, kWord + 8), 0);
  put64(&f, kWord + 8, 0x77);
  put(&f, kBase, 0xd94083e0);  // ldapur x0, [sp, #8]
  f.st->sp = kWord; f.st->x[0] = 1; f.st->pc = kBase;
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.st->x[0], 0x77);
  fx_free(&f);
}

// x1 = base, the access at the effective address eff.
static void check_unaligned_faults(uint32_t word, uint64_t base, uint64_t eff, uint32_t size) {
  Fx f; fx_new(&f);
  rcpc_run(&f, word, base, 0x55, 0x66);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_ALIGN);
  CHECK_EQ(f.ev.addr, eff);
  CHECK_EQ(f.ev.size, size);
  CHECK_EQ(f.st->pc, kBase);
  CHECK_EQ(f.st->x[0], 0x66);
  CHECK_EQ(mem64(&f, kWord), 0x55);
  fx_free(&f);
}

TEST_CASE("test_unaligned_accesses_fault_and_change_nothing") {
  check_unaligned_faults(0xf8bfc020, kWord + 4, kWord + 4, 8);  // ldapr x0, [x1]
  check_unaligned_faults(0xb8bfc020, kWord + 2, kWord + 2, 4);  // ldapr w0, [x1]
  check_unaligned_faults(0x78bfc020, kWord + 1, kWord + 1, 2);  // ldaprh w0, [x1]
  check_unaligned_faults(0x99403020, kWord, kWord + 3, 4);      // ldapur w0, [x1, #3]
  check_unaligned_faults(0xd95f8020, kWord + 4, kWord - 4, 8);  // ldapur x0, [x1, #-8]
  check_unaligned_faults(0xd9001020, kWord, kWord + 1, 8);      // stlur x0, [x1, #1]
}

TEST_CASE("test_ldapur_of_an_unmapped_address_is_a_read_fault_and_stlur_a_write_fault") {
  Fx f; fx_new(&f);
  rcpc_run(&f, 0xd9400020, kPg, 0, 2);  // ldapur x0, [x1]
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_READ);
  CHECK_EQ(f.ev.addr, kPg);
  CHECK_EQ(f.st->x[0], 2);
  rcpc_run(&f, 0xd9000020, kPg, 0, 2);  // stlur x0, [x1]
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_WRITE);
  fx_free(&f);
}

TEST_CASE("test_unallocated_combinations_are_not_decoded") {
  Fx f; fx_new(&f);
  rcpc_run(&f, 0xd9800020, kWord, 0, 0);  // size 64, opc 10: unallocated
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_UNDEFINED);
  rcpc_run(&f, 0x99c00020, kWord, 0, 0);  // size 32, opc 11: unallocated
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_UNDEFINED);
  fx_free(&f);
}

TEST_CASE("test_an_rcpc_access_ends_a_block") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0x91000400);      // add x0, x0, #1
  put(&f, kBase + 4, 0xf8bfc020);  // ldapr x0, [x1]: it can fault
  put(&f, kBase + 8, 0x91000400);
  f.st->x[1] = kWord;
  CHECK_EQ(armu_cpu_run(f.c, 0, ARMU_RUN_BLOCK_EVENTS, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_BLOCK);
  CHECK_EQ(f.ev.size, 8);
  fx_free(&f);
}

TEST_CASE("test_id_register_reports_rcpc2") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0xd5380621);  // mrs x1, ID_AA64ISAR1_EL1
  run_words(&f, 1);
  CHECK_EQ((f.st->x[1] >> 20) & 15, 2);  // LRCPC = 2: FEAT_LRCPC and FEAT_LRCPC2
  fx_free(&f);
}
