// DUP (general) and INS (element) ignore encoding bits that the specification leaves free: the index bits of imm5 above its lowest set bit, and the low bits of
// imm4 below the element size. A word with those bits set gives the result of the word with them clear (measured on hardware for every value, so the core must too).
#include "../core_fixture.h"

// v10 after the word, with v10 and v21 holding distinct bytes and x2 a distinct doubleword.
static void v10_after(Fx *f, uint32_t word, uint8_t out[16]) {
  put(f, kBase, word);
  for (int i = 0; i < 16; i++) { f->st->v[10][i] = (uint8_t) (0x10 + i); f->st->v[21][i] = (uint8_t) (0xa0 + 3 * i); }
  f->st->x[2] = 0x8877665544332211;
  f->st->pc = kBase;
  run_words(f, 1);
  memcpy(out, f->st->v[10], 16);
}

TEST_CASE("test_dup_general_ignores_the_index_bits_above_the_lowest_set_bit_of_imm5") {
  Fx f; fx_new(&f);
  for (uint32_t q = 0; q < 2; q++)
    for (uint32_t imm5 = 1; imm5 < 32; imm5++) {
      const uint32_t low = imm5 & -imm5;
      if (low > 8 || (low == 8 && !q)) continue;  // reserved sizes
      uint8_t got[16], want[16];
      v10_after(&f, 0x0e000c4a | q << 30 | imm5 << 16, got);   // dup v10.<T>, w2 / x2
      v10_after(&f, 0x0e000c4a | q << 30 | low << 16, want);
      CHECK_EQ(memcmp(got, want, 16), 0);
    }
  fx_free(&f);
}

TEST_CASE("test_dup_general_still_broadcasts_the_register") {
  Fx f; fx_new(&f);
  uint8_t out[16];
  v10_after(&f, 0x4e030c4a, out);  // dup v10.16b, w2 with an index bit set in imm5
  for (int i = 0; i < 16; i++) CHECK_EQ(out[i], 0x11);
  fx_free(&f);
}

TEST_CASE("test_ins_element_ignores_the_low_bits_of_imm4_below_the_element_size") {
  Fx f; fx_new(&f);
  for (uint32_t imm5 = 1; imm5 < 32; imm5++) {
    const uint32_t esz = (uint32_t) __builtin_ctz(imm5);
    if (esz > 3) continue;
    for (uint32_t imm4 = 0; imm4 < 16; imm4++) {
      uint8_t got[16], want[16];
      v10_after(&f, 0x6e0004aa | imm5 << 16 | imm4 << 11 | 20 << 5, got);                              // mov v10.<T>[i], v21.<T>[j]
      v10_after(&f, 0x6e0004aa | imm5 << 16 | (imm4 & ~((1u << esz) - 1)) << 11 | 20 << 5, want);
      CHECK_EQ(memcmp(got, want, 16), 0);
    }
  }
  fx_free(&f);
}

TEST_CASE("test_ins_element_copies_the_lane_of_the_index") {
  Fx f; fx_new(&f);
  uint8_t out[16];
  v10_after(&f, 0x6e0a2eaa, out);  // mov v10.h[2], v21.h[2], with imm4 bit 0 set
  for (int i = 0; i < 16; i++) CHECK_EQ(out[i], (uint8_t) (i == 4 ? 0xa0 + 3 * 4 : i == 5 ? 0xa0 + 3 * 5 : 0x10 + i));
  fx_free(&f);
}
