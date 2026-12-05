// The bitmask immediate of AND, ORR and EOR (immediate), every encoding of the 13-bit field N:immr:imms, in the 64-bit and the 32-bit form.
// The reference builds the pattern one bit at a time: the element is esize bits wide, with a run of (imms + 1) ones rotated right by immr, repeated.
#include "../core_fixture.h"

// The mask of a field, or false for a reserved encoding.
static bool ref_mask(uint32_t n, uint32_t immr, uint32_t imms, int bits, uint64_t *mask) {
  const uint32_t v = n << 6 | (~imms & 63);
  uint32_t len = 0;
  for (uint32_t i = 0; i < 7; i++) if (v >> i & 1) len = i;
  if (v == 0 || len == 0) return false;
  const uint32_t esize = 1u << len, run = (imms & (esize - 1)) + 1, rot = immr & (esize - 1);
  if (run == esize || (bits == 32 && n)) return false;
  uint64_t m = 0;
  for (int j = 0; j < bits; j++) {
    const uint32_t i = (uint32_t) j % esize;  // the position in the element; the element has bit i set when i + rot, taken modulo esize, is inside the run
    if ((i + rot) % esize < run) m |= 1ULL << j;
  }
  *mask = m;
  return true;
}

// Runs "op x0, x1, #imm" (or the w form) on x1 = in; returns false when the instruction is undefined.
static bool run_imm(Fx *f, uint32_t base, uint32_t field, uint64_t in, uint64_t *out) {
  put(f, kBase, base | field << 10);
  f->st->pc = kBase;
  f->st->x[0] = 0x5555555555555555;
  f->st->x[1] = in;
  CHECK_EQ(armu_cpu_run(f->c, 1, ARMU_RUN_EXACT, &f->ev), ARMU_OK);
  if (f->ev.kind == ARMU_EV_FAULT) return false;
  CHECK_EQ(f->ev.kind, ARMU_EV_YIELD);
  *out = f->st->x[0];
  return true;
}

// field = N << 12 | immr << 6 | imms, as it sits in bits 22:10.
static void sweep(uint32_t base, int bits, uint64_t in, uint64_t (*apply)(uint64_t, uint64_t)) {
  Fx f;
  for (uint32_t field = 0; field < 8192; field++) {
    if (field % 256 == 0) {  // a new engine often: each distinct word adds a block to the code cache, and the WebAssembly heap is small
      if (field) fx_free(&f);
      fx_new(&f);
    }
    const uint32_t n = field >> 12, immr = field >> 6 & 63, imms = field & 63;
    uint64_t want = 0, got = 0;
    const bool valid = ref_mask(n, immr, imms, bits, &want);
    const bool ran = run_imm(&f, base, field, in, &got);
    CHECK_EQ(ran, valid);
    if (valid) CHECK_EQ(got, apply(in, want) & (bits == 32 ? 0xffffffffu : ~0ULL));
  }
  fx_free(&f);
}

static uint64_t op_and(uint64_t a, uint64_t m) { return a & m; }
static uint64_t op_orr(uint64_t a, uint64_t m) { return a | m; }
static uint64_t op_eor(uint64_t a, uint64_t m) { return a ^ m; }

TEST_CASE("test_and_immediate_64_bit_expands_every_field") { sweep(0x92000020, 64, 0xffffffffffffffffULL, op_and); }
TEST_CASE("test_orr_immediate_64_bit_expands_every_field") { sweep(0xb2000020, 64, 0x0123456789abcdefULL, op_orr); }
TEST_CASE("test_eor_immediate_64_bit_expands_every_field") { sweep(0xd2000020, 64, 0xfedcba9876543210ULL, op_eor); }
TEST_CASE("test_and_immediate_32_bit_expands_every_field") { sweep(0x12000020, 32, 0xffffffffULL, op_and); }
TEST_CASE("test_orr_immediate_32_bit_expands_every_field") { sweep(0x32000020, 32, 0x89abcdefULL, op_orr); }
