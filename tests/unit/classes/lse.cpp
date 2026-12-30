// FEAT_LSE: compare and swap, swap and the atomic load-and-operate instructions. x1 points at the memory word in every test.
#include <string>
#include <thread>
#include "../core_fixture.h"

static const uint64_t kWord = kBase + 0x100;  // the memory the instructions work on
static const uint64_t kPg = 0x10000000;       // a page-path address, outside the direct region

// One instruction at kBase with x0 = x0_in, x2 = x2_in and x1 = addr, on memory holding mem.
static void lse_run(Fx *f, uint32_t word, uint64_t addr, uint64_t mem, uint64_t x0_in, uint64_t x2_in) {
  put(f, kBase, word);
  put64(f, kWord, mem);
  f->st->x[0] = x0_in; f->st->x[1] = addr; f->st->x[2] = x2_in;
  f->st->pc = kBase;
  CHECK_EQ(armu_cpu_run(f->c, 1, ARMU_RUN_EXACT, &f->ev), ARMU_OK);
}

TEST_CASE("test_cas_stores_when_the_memory_equals_the_compare_register") {
  Fx f; fx_new(&f);
  lse_run(&f, 0xc8a07c22, kWord, 0x1111222233334444, 0x1111222233334444, 0xaaaabbbbccccdddd);  // cas x0, x2, [x1]
  CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
  CHECK_EQ(mem64(&f, kWord), 0xaaaabbbbccccdddd);
  CHECK_EQ(f.st->x[0], 0x1111222233334444);
  CHECK_EQ(f.st->x[2], 0xaaaabbbbccccdddd);
  fx_free(&f);
}

TEST_CASE("test_cas_that_fails_returns_the_memory_and_stores_nothing") {
  Fx f; fx_new(&f);
  lse_run(&f, 0xc8a07c22, kWord, 0x1111222233334444, 0x1111222233334445, 0xaaaabbbbccccdddd);  // cas x0, x2, [x1]
  CHECK_EQ(mem64(&f, kWord), 0x1111222233334444);
  CHECK_EQ(f.st->x[0], 0x1111222233334444);
  fx_free(&f);
}

TEST_CASE("test_cas_of_a_narrow_size_compares_and_stores_only_its_bytes_and_zero_extends_the_result") {
  Fx f; fx_new(&f);
  lse_run(&f, 0x08a0fc22, kWord, 0x1111222233334444, 0xffffffffffffff44, 0xaaaabbbbccccdddd);  // caslb w0, w2, [x1]: only the low byte of x0 is compared
  CHECK_EQ(mem64(&f, kWord), 0x11112222333344dd);
  CHECK_EQ(f.st->x[0], 0x44);
  lse_run(&f, 0x48e0fc22, kWord, 0x1111222233334444, 0x4444, 0xaaaabbbbccccdddd);  // casalh w0, w2, [x1]
  CHECK_EQ(mem64(&f, kWord), 0x111122223333dddd);
  CHECK_EQ(f.st->x[0], 0x4444);
  lse_run(&f, 0x88e07c22, kWord, 0x1111222233334444, 0x33334444, 0xaaaabbbbccccdddd);  // casa w0, w2, [x1]
  CHECK_EQ(mem64(&f, kWord), 0x11112222ccccdddd);
  CHECK_EQ(f.st->x[0], 0x33334444);
  lse_run(&f, 0x88e07c22, kWord, 0x1111222233334444, 0xffffffff00000000, 0xaaaabbbbccccdddd);  // casa w0, w2, [x1] that fails: w0 = the memory, upper half cleared
  CHECK_EQ(mem64(&f, kWord), 0x1111222233334444);
  CHECK_EQ(f.st->x[0], 0x33334444);
  fx_free(&f);
}

TEST_CASE("test_cas_with_the_zero_register_compares_with_zero_and_with_sp_as_the_base") {
  Fx f; fx_new(&f);
  lse_run(&f, 0xc8bf7c22, kWord, 0, 0x77, 0x99);  // cas xzr, x2, [x1]
  CHECK_EQ(mem64(&f, kWord), 0x99);
  CHECK_EQ(f.st->x[0], 0x77);
  f.st->sp = kWord;
  lse_run(&f, 0xc8a07fe2, 0, 5, 5, 6);  // cas x0, x2, [sp]
  CHECK_EQ(mem64(&f, kWord), 6);
  fx_free(&f);
}

// casp x4, x5, x6, x7, [x1] and its 32-bit form: the first register of each pair belongs to the lower address.
static void casp_run(Fx *f, uint32_t word, uint64_t c0, uint64_t c1) {
  put(f, kBase, word);
  put64(f, kWord, 0x1111111122222222); put64(f, kWord + 8, 0x3333333344444444);
  f->st->x[1] = kWord; f->st->x[4] = c0; f->st->x[5] = c1; f->st->x[6] = 0xaaaaaaaabbbbbbbb; f->st->x[7] = 0xccccccccdddddddd;
  f->st->pc = kBase;
  CHECK_EQ(armu_cpu_run(f->c, 1, ARMU_RUN_EXACT, &f->ev), ARMU_OK);
}

TEST_CASE("test_casp_compares_and_stores_two_doublewords") {
  Fx f; fx_new(&f);
  casp_run(&f, 0x48247c26, 0x1111111122222222, 0x3333333344444444);  // casp x4, x5, x6, x7, [x1]
  CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
  CHECK_EQ(mem64(&f, kWord), 0xaaaaaaaabbbbbbbb);
  CHECK_EQ(mem64(&f, kWord + 8), 0xccccccccdddddddd);
  CHECK_EQ(f.st->x[4], 0x1111111122222222);
  CHECK_EQ(f.st->x[5], 0x3333333344444444);
  casp_run(&f, 0x48247c26, 0x1111111122222222, 0x3333333344444445);  // the second doubleword differs
  CHECK_EQ(mem64(&f, kWord), 0x1111111122222222);
  CHECK_EQ(mem64(&f, kWord + 8), 0x3333333344444444);
  CHECK_EQ(f.st->x[4], 0x1111111122222222);
  CHECK_EQ(f.st->x[5], 0x3333333344444444);
  fx_free(&f);
}

TEST_CASE("test_casp_of_words_compares_and_stores_two_words") {
  Fx f; fx_new(&f);
  casp_run(&f, 0x0864fc26, 0xffffffff22222222, 0xffffffff11111111);  // caspal w4, w5, w6, w7, [x1]
  CHECK_EQ(mem64(&f, kWord), 0xddddddddbbbbbbbb);
  CHECK_EQ(mem64(&f, kWord + 8), 0x3333333344444444);
  CHECK_EQ(f.st->x[4], 0x22222222);
  CHECK_EQ(f.st->x[5], 0x11111111);
  casp_run(&f, 0x0864fc26, 0x22222222, 0x11111112);  // the second word differs
  CHECK_EQ(mem64(&f, kWord), 0x1111111122222222);
  CHECK_EQ(f.st->x[4], 0x22222222);
  CHECK_EQ(f.st->x[5], 0x11111111);
  fx_free(&f);
}

TEST_CASE("test_casp_with_an_odd_register_is_undefined") {
  Fx f; fx_new(&f);
  char text[64];
  lse_run(&f, 0x48257c26, kWord, 0, 0, 0);  // casp x5, x6, x6, x7, [x1]
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_UNDEFINED);
  armu_event_text(f.c, text, sizeof text);
  CHECK_EQ(std::string(text), "CASP (odd register: UNDEFINED)");
  fx_free(&f);
}

TEST_CASE("test_swp_stores_the_register_and_returns_the_memory") {
  Fx f; fx_new(&f);
  lse_run(&f, 0xf8208022, kWord, 0x1111222233334444, 0xaaaabbbbccccdddd, 0);  // swp x0, x2, [x1]
  CHECK_EQ(mem64(&f, kWord), 0xaaaabbbbccccdddd);
  CHECK_EQ(f.st->x[2], 0x1111222233334444);
  lse_run(&f, 0x38e08022, kWord, 0x1111222233334444, 0xaaaabbbbccccdddd, 0);  // swpalb w0, w2, [x1]
  CHECK_EQ(mem64(&f, kWord), 0x11112222333344dd);
  CHECK_EQ(f.st->x[2], 0x44);
  lse_run(&f, 0x78208022, kWord, 0x1111222233334444, 0xaaaabbbbccccdddd, 0);  // swph w0, w2, [x1]
  CHECK_EQ(mem64(&f, kWord), 0x111122223333dddd);
  CHECK_EQ(f.st->x[2], 0x4444);
  lse_run(&f, 0xb8a08022, kWord, 0x1111222233334444, 0xaaaabbbbccccdddd, 0);  // swpa w0, w2, [x1]
  CHECK_EQ(mem64(&f, kWord), 0x11112222ccccdddd);
  CHECK_EQ(f.st->x[2], 0x33334444);
  fx_free(&f);
}

TEST_CASE("test_load_and_operate_instructions_combine_the_memory_with_the_register") {
  Fx f; fx_new(&f);
  lse_run(&f, 0xf8200022, kWord, 0xfffffffffffffff0, 0x20, 0);  // ldadd x0, x2, [x1]
  CHECK_EQ(mem64(&f, kWord), 0x10);
  CHECK_EQ(f.st->x[2], 0xfffffffffffffff0);
  lse_run(&f, 0x38e00022, kWord, 0x11f0, 0x20, 0);  // ldaddalb w0, w2, [x1]: the carry stays inside the byte
  CHECK_EQ(mem64(&f, kWord), 0x1110);
  CHECK_EQ(f.st->x[2], 0xf0);
  lse_run(&f, 0xb8201022, kWord, 0xffffffffffffffff, 0x0f0f0f0f0f0f0f0f, 0);  // ldclr w0, w2, [x1]
  CHECK_EQ(mem64(&f, kWord), 0xfffffffff0f0f0f0);
  CHECK_EQ(f.st->x[2], 0xffffffff);
  lse_run(&f, 0x78202022, kWord, 0x1234, 0xffff00ff, 0);  // ldeorh w0, w2, [x1]
  CHECK_EQ(mem64(&f, kWord), 0x12cb);
  CHECK_EQ(f.st->x[2], 0x1234);
  lse_run(&f, 0xf8203022, kWord, 0x1000000000000001, 0x0000000000000110, 0);  // ldset x0, x2, [x1]
  CHECK_EQ(mem64(&f, kWord), 0x1000000000000111);
  CHECK_EQ(f.st->x[2], 0x1000000000000001);
  fx_free(&f);
}

TEST_CASE("test_signed_and_unsigned_maximum_and_minimum_compare_at_the_access_size") {
  Fx f; fx_new(&f);
  lse_run(&f, 0x38204022, kWord, 0x80, 0x7f, 0);  // ldsmaxb w0, w2, [x1]: -128 against 127
  CHECK_EQ(mem64(&f, kWord), 0x7f);
  CHECK_EQ(f.st->x[2], 0x80);
  lse_run(&f, 0x38205022, kWord, 0x7f, 0x80, 0);  // ldsminb w0, w2, [x1]
  CHECK_EQ(mem64(&f, kWord), 0x80);
  lse_run(&f, 0xb8205022, kWord, 5, 0xffffffff, 0);  // ldsmin w0, w2, [x1]: 5 against -1
  CHECK_EQ(mem64(&f, kWord), 0xffffffff);
  CHECK_EQ(f.st->x[2], 5);
  lse_run(&f, 0xf8204022, kWord, 0x8000000000000000, 1, 0);  // ldsmax x0, x2, [x1]
  CHECK_EQ(mem64(&f, kWord), 1);
  lse_run(&f, 0x78206022, kWord, 0x8000, 0x7fff, 0);  // ldumaxh w0, w2, [x1]: unsigned, the memory stays
  CHECK_EQ(mem64(&f, kWord), 0x8000);
  CHECK_EQ(f.st->x[2], 0x8000);
  lse_run(&f, 0xf8207022, kWord, 0x8000000000000000, 1, 0);  // ldumin x0, x2, [x1]
  CHECK_EQ(mem64(&f, kWord), 1);
  CHECK_EQ(f.st->x[2], 0x8000000000000000);
  fx_free(&f);
}

TEST_CASE("test_load_and_operate_into_the_zero_register_still_updates_the_memory") {
  Fx f; fx_new(&f);
  lse_run(&f, 0xf820003f, kWord, 40, 2, 0);  // stadd x0, [x1] = ldadd x0, xzr, [x1]
  CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
  CHECK_EQ(mem64(&f, kWord), 42);
  fx_free(&f);
}

// Without FEAT_LSE2 an atomic access must be aligned to its size, a pair to the size of the pair.
static void check_unaligned_atomic_faults(uint32_t word, uint64_t offset, uint32_t size) {
  Fx f; fx_new(&f);
  lse_run(&f, word, kWord + offset, 0x55, 0x55, 0x66);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_ALIGN);
  CHECK_EQ(f.ev.addr, kWord + offset);
  CHECK_EQ(f.ev.size, size);
  CHECK_EQ(f.st->pc, kBase);
  CHECK_EQ(f.st->x[0], 0x55);
  CHECK_EQ(f.st->x[2], 0x66);
  CHECK_EQ(mem64(&f, kWord), 0x55);
  fx_free(&f);
}

TEST_CASE("test_unaligned_atomic_accesses_fault_and_change_nothing") {
  check_unaligned_atomic_faults(0xc8a07c22, 4, 8);   // cas x0, x2, [x1]
  check_unaligned_atomic_faults(0x88e07c22, 2, 4);   // casa w0, w2, [x1]
  check_unaligned_atomic_faults(0x48e0fc22, 1, 2);   // casalh w0, w2, [x1]
  check_unaligned_atomic_faults(0xf8208022, 1, 8);   // swp x0, x2, [x1]
  check_unaligned_atomic_faults(0xf8200022, 4, 8);   // ldadd x0, x2, [x1]
  check_unaligned_atomic_faults(0x48247c26, 8, 16);  // casp x4, x5, x6, x7, [x1]: 16 bytes
  check_unaligned_atomic_faults(0x0864fc26, 4, 8);   // caspal w4, w5, w6, w7, [x1]: 8 bytes
}

TEST_CASE("test_atomic_access_to_unmapped_memory_is_a_read_fault") {
  Fx f; fx_new(&f);
  lse_run(&f, 0xf8200022, kPg, 0, 1, 2);  // ldadd x0, x2, [x1]
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_READ);
  CHECK_EQ(f.ev.addr, kPg);
  CHECK_EQ(f.ev.size, 8);
  CHECK_EQ(f.st->x[2], 2);
  fx_free(&f);
}

struct Seen {
  int calls;
  uint32_t kind[4], size[4];
  uint64_t addr[4], value[4];
};
static void seen_cb(void *user, armu_cpu *, uint32_t kind, uint64_t addr, uint32_t size, uint64_t value) {
  Seen *w = (Seen *) user;
  const int i = w->calls++ & 3;
  w->kind[i] = kind; w->addr[i] = addr; w->size[i] = size; w->value[i] = value;
}

TEST_CASE("test_cas_on_read_only_memory_faults_even_when_the_compare_fails") {
  Fx f; fx_new(&f);
  Seen w; memset(&w, 0, sizeof w);
  REQUIRE_EQ(armu_mem_map(f.e, kPg, 4096, ARMU_PROT_R, NULL), ARMU_OK);
  REQUIRE_EQ(armu_mem_set_hook(f.e, seen_cb, &w), ARMU_OK);
  put(&f, kBase, 0xc8a07c22);  // cas x0, x2, [x1]: the page holds 0, x0 = 1
  f.st->x[0] = 1; f.st->x[1] = kPg;
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_MEM_HOOK | ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(w.calls, 1);  // the read is reported, the write that faults is not
  CHECK_EQ(w.kind[0], ARMU_MEM_HOOK_READ);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_WRITE | ARMU_FAULT_PROT);
  CHECK_EQ(f.ev.addr, kPg);
  CHECK_EQ(f.st->x[0], 1);
  CHECK_EQ(f.st->pc, kBase);
  fx_free(&f);
}

TEST_CASE("test_hook_sees_the_read_and_then_the_write_of_an_atomic_instruction") {
  Fx f; fx_new(&f);
  Seen w; memset(&w, 0, sizeof w);
  REQUIRE_EQ(armu_mem_map(f.e, kPg, 4096, ARMU_PROT_R | ARMU_PROT_W, NULL), ARMU_OK);
  const uint64_t init = 0x30;
  REQUIRE_EQ(armu_mem_write(f.e, kPg + 8, &init, 8), ARMU_OK);
  REQUIRE_EQ(armu_mem_set_hook(f.e, seen_cb, &w), ARMU_OK);
  put(&f, kBase, 0xf8200022);  // ldadd x0, x2, [x1]
  f.st->x[0] = 0x12; f.st->x[1] = kPg + 8;
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_MEM_HOOK | ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(w.calls, 2);
  CHECK_EQ(w.kind[0], ARMU_MEM_HOOK_READ);
  CHECK_EQ(w.addr[0], kPg + 8);
  CHECK_EQ(w.size[0], 8);
  CHECK_EQ(w.value[0], 0x30);
  CHECK_EQ(w.kind[1], ARMU_MEM_HOOK_WRITE);
  CHECK_EQ(w.value[1], 0x12);  // the register operand: the sum is not known before the access
  CHECK_EQ(f.st->x[2], 0x30);
  fx_free(&f);
}

TEST_CASE("test_word_pair_hook") {
  for (bool casp : {false, true}) {
    Fx f; fx_new(&f);
    Seen w{};
    REQUIRE_EQ(armu_mem_map(f.e, kPg, 4096, ARMU_PROT_R | ARMU_PROT_W, NULL), ARMU_OK);
    REQUIRE_EQ(armu_mem_set_hook(f.e, seen_cb, &w), ARMU_OK);
    f.st->x[3] = kPg;
    f.st->x[6] = 0xffffffff00000005ull;
    f.st->x[7] = 0x1234567800000006ull;
    if (casp) {
      put(&f, kBase, 0x08247c66);  // casp w4, w5, w6, w7, [x3]
    } else {
      put(&f, kBase, 0x887f0861);      // ldxp w1, w2, [x3]
      put(&f, kBase + 4, 0x88241c66);  // stxp w4, w6, w7, [x3]
    }
    REQUIRE_EQ(armu_cpu_run(f.c, casp ? 1 : 2, ARMU_RUN_MEM_HOOK | ARMU_RUN_EXACT, &f.ev), ARMU_OK);
    REQUIRE_EQ(w.calls, 2);
    CHECK_EQ(w.kind[1], ARMU_MEM_HOOK_WRITE);
    CHECK_EQ(w.size[1], 8);
    uint64_t stored = 0;
    REQUIRE_EQ(armu_mem_read(f.e, kPg, &stored, 8), ARMU_OK);
    CHECK_EQ(stored, 0x600000005ull);
    CHECK_EQ(w.value[1], stored);
    fx_free(&f);
  }
}

TEST_CASE("test_an_atomic_instruction_ends_a_block") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0x91000400);      // add x0, x0, #1
  put(&f, kBase + 4, 0xf8200022);  // ldadd x0, x2, [x1]: it can fault
  put(&f, kBase + 8, 0x91000400);
  f.st->x[1] = kWord;
  CHECK_EQ(armu_cpu_run(f.c, 0, ARMU_RUN_BLOCK_EVENTS, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_BLOCK);
  CHECK_EQ(f.ev.size, 8);
  fx_free(&f);
}

// Each of two cpus adds 1 to one counter with ldadd and to another with a compare-and-swap retry loop, x0 times.
static void put_counting_loop(Fx *f) {
  const uint32_t words[10] = {
      0xf8660023,  // 0: ldaddl x6, x3, [x1]
      0xf9400422,  //    ldr x2, [x1, #8]
      0xaa0203e3,  // 1: mov x3, x2
      0x91000444,  //    add x4, x2, #1
      0xc8e2fca4,  //    casal x2, x4, [x5]
      0xeb03005f,  //    cmp x2, x3
      0x54ffff81,  //    b.ne 1b
      0xf1000400,  //    subs x0, x0, #1
      0x54ffff01,  //    b.ne 0b
      0xd4000001,  //    svc #0
  };
  for (int i = 0; i < 10; i++) put(f, kBase + 4 * i, words[i]);
}
static void set_counting_registers(armu_cpu_state *st, uint64_t n) {
  st->pc = kBase; st->x[0] = n; st->x[1] = kWord; st->x[5] = kWord + 8; st->x[6] = 1;
}

TEST_CASE("test_atomic_updates_of_two_cpus_do_not_lose_an_update" * doctest::skip(kNoHostThreads)) {
  Fx f; fx_new(&f);
  const uint64_t n = 200000;
  armu_cpu *second;
  armu_event ev2;
  REQUIRE_EQ(armu_cpu_new(f.e, &second), ARMU_OK);
  put_counting_loop(&f);
  set_counting_registers(f.st, n);
  set_counting_registers(armu_cpu_state_ptr(second), n);
  std::thread t([&] { armu_cpu_run(second, 0, 0, &ev2); });
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  t.join();
  CHECK_EQ(f.ev.kind, ARMU_EV_SYSCALL);
  CHECK_EQ(ev2.kind, ARMU_EV_SYSCALL);
  CHECK_EQ(mem64(&f, kWord), 2 * n);
  CHECK_EQ(mem64(&f, kWord + 8), 2 * n);
  armu_cpu_free(second);
  fx_free(&f);
}

TEST_CASE("test_id_register_reports_the_atomic_instructions") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0xd5380600);  // mrs x0, ID_AA64ISAR0_EL1
  run_words(&f, 1);
  CHECK_EQ((f.st->x[0] >> 20) & 15, 2);  // Atomic = 2: FEAT_LSE
  fx_free(&f);
}
