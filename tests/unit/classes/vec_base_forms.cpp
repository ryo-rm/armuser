// Forms of the base decoder that the tests of the classes do not reach: FCSEL on singles and doubles, the scalar DUP of an element, INS from a general register, BIT,
// the narrowing forms that fill the upper half of the destination (SQXTN2, UQXTN2, SQXTUN2, SQSHRN2, UQRSHRN2, SQSHRUN2), SUQADD and USQADD on 64-bit lanes, and the
// address and size that a structure load or store of several registers reports when it faults. The expected values are worked out from the instruction definitions.
#include "../core_fixture.h"

namespace {

const uint32_t kQc = 1u << 27;

void set_v(Fx *f, int r, uint64_t lo, uint64_t hi) { memcpy(f->st->v[r], &lo, 8); memcpy(f->st->v[r] + 8, &hi, 8); }
void run1(Fx *f, uint32_t word) {
  put(f, kBase, word);
  f->st->pc = kBase;
  run_words(f, 1);
}

}  // namespace

TEST_CASE("test_fcsel_takes_the_first_register_when_the_condition_holds_and_changes_no_bit_of_it") {
  Fx f; fx_new(&f);
  const uint64_t kSnanS = 0x7f800001, kSnanD = 0x7ff0000000000001;
  set_v(&f, 0, ~0ull, ~0ull); set_v(&f, 1, 0xaaaaaaaa00000000 | kSnanS, ~0ull); set_v(&f, 2, 0xbbbbbbbb3f800000, ~0ull);
  f.st->pstate = 0x40000000;   // Z: eq holds
  run1(&f, 0x1e220c20);        // fcsel s0, s1, s2, eq
  CHECK_EQ(vlo(&f, 0), kSnanS);   // a signalling NaN is moved as it is, and the rest of the register is cleared
  CHECK_EQ(vhi(&f, 0), 0);
  CHECK_EQ(f.st->fpsr, 0);
  f.st->pstate = 0;
  run1(&f, 0x1e220c20);
  CHECK_EQ(vlo(&f, 0), 0x3f800000);
  CHECK_EQ(vhi(&f, 0), 0);
  set_v(&f, 0, ~0ull, ~0ull); set_v(&f, 1, kSnanD, ~0ull); set_v(&f, 2, 0xc000000000000000, ~0ull);
  run1(&f, 0x1e621c20);        // fcsel d0, d1, d2, ne: Z is clear
  CHECK_EQ(vlo(&f, 0), kSnanD);
  CHECK_EQ(vhi(&f, 0), 0);
  CHECK_EQ(f.st->fpsr, 0);
  f.st->pstate = 0x40000000;
  run1(&f, 0x1e621c20);
  CHECK_EQ(vlo(&f, 0), 0xc000000000000000);
  CHECK_EQ(vhi(&f, 0), 0);
  CHECK_EQ(f.st->pstate, 0x40000000);
  fx_free(&f);
}

TEST_CASE("test_scalar_dup_moves_one_element_and_clears_the_rest") {
  Fx f; fx_new(&f);
  set_v(&f, 1, 0x0706050403020100, 0x0f0e0d0c0b0a0908);
  set_v(&f, 0, ~0ull, ~0ull);
  run1(&f, 0x5e0b0420);   // mov b0, v1.b[5]
  CHECK_EQ(vlo(&f, 0), 0x05);  CHECK_EQ(vhi(&f, 0), 0);
  set_v(&f, 0, ~0ull, ~0ull);
  run1(&f, 0x5e0e0420);   // mov h0, v1.h[3]
  CHECK_EQ(vlo(&f, 0), 0x0706);  CHECK_EQ(vhi(&f, 0), 0);
  set_v(&f, 0, ~0ull, ~0ull);
  run1(&f, 0x5e140420);   // mov s0, v1.s[2]
  CHECK_EQ(vlo(&f, 0), 0x0b0a0908);  CHECK_EQ(vhi(&f, 0), 0);
  set_v(&f, 0, ~0ull, ~0ull);
  run1(&f, 0x5e180420);   // mov d0, v1.d[1]
  CHECK_EQ(vlo(&f, 0), 0x0f0e0d0c0b0a0908);  CHECK_EQ(vhi(&f, 0), 0);
  fx_free(&f);
}

TEST_CASE("test_ins_from_a_general_register_writes_one_element_and_keeps_the_others") {
  Fx f; fx_new(&f);
  f.st->x[1] = 0x1122334455667788;
  set_v(&f, 0, 0, 0);
  run1(&f, 0x4e1f1c20);   // mov v0.b[15], w1
  CHECK_EQ(vlo(&f, 0), 0);  CHECK_EQ(vhi(&f, 0), 0x8800000000000000);
  run1(&f, 0x4e0a1c20);   // mov v0.h[2], w1
  CHECK_EQ(vlo(&f, 0), 0x0000778800000000);  CHECK_EQ(vhi(&f, 0), 0x8800000000000000);
  run1(&f, 0x4e0c1c20);   // mov v0.s[1], w1
  CHECK_EQ(vlo(&f, 0), 0x5566778800000000);  CHECK_EQ(vhi(&f, 0), 0x8800000000000000);
  run1(&f, 0x4e181c20);   // mov v0.d[1], x1
  CHECK_EQ(vlo(&f, 0), 0x5566778800000000);  CHECK_EQ(vhi(&f, 0), 0x1122334455667788);
  fx_free(&f);
}

TEST_CASE("test_bit_inserts_the_bits_of_the_first_source_where_the_second_is_set") {
  Fx f; fx_new(&f);
  set_v(&f, 0, 0xff00ff00ff00ff00, 0x0f0f0f0f0f0f0f0f); set_v(&f, 1, 0x1111111111111111, 0x3333333333333333); set_v(&f, 2, 0xf0f0f0f0f0f0f0f0, 0x00ff00ff00ff00ff);
  run1(&f, 0x6ea21c20);   // bit v0.16b, v1.16b, v2.16b
  CHECK_EQ(vlo(&f, 0), 0x1f101f101f101f10);
  CHECK_EQ(vhi(&f, 0), 0x0f330f330f330f33);
  set_v(&f, 0, 0xff00ff00ff00ff00, ~0ull);
  run1(&f, 0x2ea21c20);   // bit v0.8b, v1.8b, v2.8b: the upper half is cleared
  CHECK_EQ(vlo(&f, 0), 0x1f101f101f101f10);
  CHECK_EQ(vhi(&f, 0), 0);
  fx_free(&f);
}

// One "2" form: the word, the source, the upper half it must write, with the lower half of the destination kept and FPSR.QC raised by a lane that saturates.
struct Upper { uint32_t word; uint64_t lo, hi, want; };
static const Upper kUpper[] = {
  {0x4e214820, 0xff7fff800080007f, 0x80001234ffff0000, 0x807fff0080807f7f},   // sqxtn2 v0.16b, v1.8h: 127, 128, -128, -129, 0, -1, 0x1234, -32768
  {0x6ea14820, 0x0000000012345678, 0x0000000100000000, 0xffffffff12345678},   // uqxtn2 v0.4s, v1.2d: one that fits, 2^32
  {0x6e612820, 0x000100000000ffff, 0x00001234ffffffff, 0x12340000ffffffff},   // sqxtun2 v0.8h, v1.4s: 65535, 65536, -1, 0x1234
  {0x4f0c9420, 0xf7f0f800080007f0, 0x00000000fff00010, 0x0000ff0180807f7f},   // sqshrn2 v0.16b, v1.8h, #4: 127, 128, -128, -129, 1, -1, 0, 0
  {0x6f399c20, 0x0000000000000040, 0x0000008000000000, 0xffffffff00000001},   // uqrshrn2 v0.4s, v1.2d, #7: a half that rounds up to 1, 2^32
  {0x6f1d8420, 0x000800000007fff8, 0x00000010fffffff8, 0x00020000ffffffff},   // sqshrun2 v0.8h, v1.4s, #3: 65535, 65536, -1, 2
};

TEST_CASE("test_narrowing_forms_of_the_upper_half_keep_the_lower_half_and_saturate") {
  for (const Upper &u : kUpper) {
    Fx f; fx_new(&f);
    set_v(&f, 0, 0x0123456789abcdef, 0x5a5a5a5a5a5a5a5a); set_v(&f, 1, u.lo, u.hi);
    run1(&f, u.word);
    CHECK_EQ(vlo(&f, 0), 0x0123456789abcdef);
    CHECK_EQ(vhi(&f, 0), u.want);
    CHECK_EQ(f.st->fpsr, kQc);
    fx_free(&f);
  }
  // nothing saturates: QC stays clear
  Fx f; fx_new(&f);
  set_v(&f, 0, 7, ~0ull); set_v(&f, 1, 0x0001000200030004, 0xfffffffe007fff80);
  run1(&f, 0x4e214820);   // sqxtn2 v0.16b, v1.8h
  CHECK_EQ(vlo(&f, 0), 7);
  CHECK_EQ(vhi(&f, 0), 0xfffe7f8001020304);   // 4, 3, 2, 1, -128, 127, -2, -1
  CHECK_EQ(f.st->fpsr, 0);
  fx_free(&f);
}

// d = the destination before, a = the source, want = the destination after, qc = whether the lane saturates.
struct Acc { uint64_t d, a, want; bool qc; };
static const Acc kSuqadd[] = {   // the signed destination plus the unsigned source, saturated to the signed range
  {5, 7, 12, false},
  {0x7ffffffffffffffe, 1, 0x7fffffffffffffff, false},
  {0x7ffffffffffffffe, 2, 0x7fffffffffffffff, true},
  {0, 0xffffffffffffffff, 0x7fffffffffffffff, true},
  {0xfffffffffffffffb, 3, 0xfffffffffffffffe, false},                    // -5 + 3
  {0xfffffffffffffffb, 0xffffffffffffffff, 0x7fffffffffffffff, true},    // -5 + (2^64 - 1)
  {0x8000000000000000, 0x8000000000000000, 0, false},
  {0x8000000000000000, 0xffffffffffffffff, 0x7fffffffffffffff, false},   // -2^63 + (2^64 - 1) is the largest value, exactly
};
static const Acc kUsqadd[] = {   // the unsigned destination plus the signed source, saturated to the unsigned range
  {5, 7, 12, false},
  {0xfffffffffffffffe, 1, 0xffffffffffffffff, false},
  {0xfffffffffffffffe, 5, 0xffffffffffffffff, true},
  {5, 0xfffffffffffffff9, 0, true},                                      // 5 - 7
  {7, 0xfffffffffffffff9, 0, false},                                     // 7 - 7
  {0x8000000000000000, 0x8000000000000000, 0, false},                    // 2^63 - 2^63
  {0x7fffffffffffffff, 0x8000000000000000, 0, true},
  {0xffffffffffffffff, 0x8000000000000000, 0x7fffffffffffffff, false},
};

TEST_CASE("test_suqadd_and_usqadd_on_64_bit_lanes_saturate_at_the_ends_of_the_range") {
  for (int u = 0; u < 2; u++) {
    const Acc *rows = u ? kUsqadd : kSuqadd;
    for (int k = 0; k < 8; k++) {
      Fx f; fx_new(&f);
      set_v(&f, 0, rows[k].d, ~0ull); set_v(&f, 1, rows[k].a, ~0ull);
      run1(&f, u ? 0x7ee03820 : 0x5ee03820);   // usqadd d0, d1; suqadd d0, d1
      CHECK_EQ(vlo(&f, 0), rows[k].want);
      CHECK_EQ(vhi(&f, 0), 0);
      CHECK_EQ(f.st->fpsr, rows[k].qc ? kQc : 0);
      // the vector form, with the row in the high lane and the first row, which does not saturate, in the low one
      f.st->fpsr = 0;
      set_v(&f, 0, rows[0].d, rows[k].d); set_v(&f, 1, rows[0].a, rows[k].a);
      run1(&f, u ? 0x6ee03820 : 0x4ee03820);   // usqadd v0.2d, v1.2d; suqadd v0.2d, v1.2d
      CHECK_EQ(vlo(&f, 0), rows[0].want);
      CHECK_EQ(vhi(&f, 0), rows[k].want);
      CHECK_EQ(f.st->fpsr, rows[k].qc ? kQc : 0);
      fx_free(&f);
    }
  }
}

// A structure load or store of several registers is one access: a fault reports its first address and its whole size (cpu.h), wherever in it the failing byte lies.
TEST_CASE("test_a_structure_access_of_several_registers_that_faults_reports_its_first_address_and_whole_size") {
  static const struct { uint32_t word; uint64_t back; uint32_t code, size; } kRows[] = {
    {0x4c402000, 0x20, ARMU_FAULT_READ, 64},    // ld1 {v0.16b-v3.16b}, [x0]: the third register is the first one outside
    {0x4c40a000, 0x08, ARMU_FAULT_READ, 32},    // ld1 {v0.16b, v1.16b}, [x0]: the first register crosses the end
    {0x4c002000, 0x30, ARMU_FAULT_WRITE, 64},   // st1 {v0.16b-v3.16b}, [x0]
    {0x4c408000, 0x10, ARMU_FAULT_READ, 32},    // ld2 {v0.16b, v1.16b}, [x0]
    {0x4c000000, 0x28, ARMU_FAULT_WRITE, 64},   // st4 {v0.16b-v3.16b}, [x0]
    {0x4d60e000, 0x01, ARMU_FAULT_READ, 4},     // ld4r {v0.16b-v3.16b}, [x0]
    {0x0d20a400, 0x10, ARMU_FAULT_WRITE, 32},   // st4 {v0.d-v3.d}[0], [x0]
  };
  for (const auto &row : kRows) {
    Fx f; fx_new(&f);
    const uint64_t at = kBase + kSize - row.back;   // the mapping ends at kBase + kSize
    f.st->x[0] = at;
    put(&f, kBase, row.word);
    CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
    CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
    CHECK_EQ(f.ev.code, row.code);
    CHECK_EQ(f.ev.addr, at);
    CHECK_EQ(f.ev.size, row.size);
    CHECK_EQ(f.st->pc, kBase);
    fx_free(&f);
  }
}
