// The integer Advanced SIMD operations, which the core computes on whole 64-bit words: every converted form, at every element size it allows and in both
// register widths, against a plain model that works one lane at a time in 128-bit integer arithmetic (the model is written from the instruction
// definitions, not from the identities of the implementation). The operands put the boundary values (0, 1, the maximum, the sign bit and its neighbours,
// the patterns that carry or borrow across a lane if a mask were wrong) in every lane position, with all lanes equal, with alternating lanes and with
// pseudo-random bits. v0 is the destination (it holds an old value), v1 and v2 the sources; the cumulative saturation flag FPSR.QC is compared too.
#include <stdio.h>
#include <vector>
#include "../core_fixture.h"

typedef unsigned __int128 u128;
typedef __int128 i128;

namespace {

struct Reg { uint8_t b[16]; };

const uint32_t kQcBit = 1u << 27;

uint64_t lane(const Reg &r, int k, int bits) { uint64_t v = 0; memcpy(&v, r.b + k * bits / 8, bits / 8); return v; }
void set_lane(Reg &r, int k, int bits, uint64_t v) { memcpy(r.b + k * bits / 8, &v, bits / 8); }
uint64_t mask(int bits) { return bits == 64 ? ~0ull : (1ull << bits) - 1; }
i128 sx(uint64_t v, int bits) { return (i128) (int64_t) (v << (64 - bits)) >> (64 - bits); }
// Wrap an integer to a lane of `bits` bits.
uint64_t wrap(i128 v, int bits) { return (uint64_t) v & mask(bits); }
// Clamp to the signed or unsigned range of `bits` bits, and note it in q.
uint64_t sat_s(i128 v, int bits, bool &q) {
  i128 hi = ((i128) 1 << (bits - 1)) - 1, lo = -hi - 1;
  if (v > hi) { q = true; return wrap(hi, bits); }
  if (v < lo) { q = true; return wrap(lo, bits); }
  return wrap(v, bits);
}
uint64_t sat_u(i128 v, int bits, bool &q) {
  i128 hi = ((i128) 1 << bits) - 1;
  if (v > hi) { q = true; return wrap(hi, bits); }
  if (v < 0) { q = true; return 0; }
  return wrap(v, bits);
}
uint64_t pmul(uint64_t a, uint64_t b, int bits) { uint64_t r = 0; for (int t = 0; t < bits; t++) if ((b >> t) & 1) r ^= a << t; return r & mask(bits); }

// Operand registers for lanes of `bits` bits.
std::vector<uint64_t> specials(int bits) {
  uint64_t m = mask(bits), top = 1ull << (bits - 1);
  std::vector<uint64_t> v = {0, 1, 2, 3, m, m - 1, m - 2, top - 1, top, top + 1, top - 2, 0x5555555555555555ull & m, 0xaaaaaaaaaaaaaaaaull & m, m >> 1 >> (bits / 4)};
  return v;
}
struct Pair { Reg a, b; };
std::vector<Pair> operand_pairs(int bits, uint64_t seed) {
  const int n = 128 / bits;
  std::vector<uint64_t> sp = specials(bits);
  const int L = (int) sp.size();
  std::vector<Reg> rot, eq, alt, rnd;
  for (int s = 0; s < L; s++) { Reg r; for (int k = 0; k < n; k++) set_lane(r, k, bits, sp[(k + s) % L]); rot.push_back(r); }
  for (int s = 0; s < L; s++) { Reg r; for (int k = 0; k < n; k++) set_lane(r, k, bits, sp[s]); eq.push_back(r); }
  for (int s = 0; s < L; s++) { Reg r; for (int k = 0; k < n; k++) set_lane(r, k, bits, sp[(s * 5 + 3 * (k & 1)) % L]); alt.push_back(r); }
  uint64_t x = seed | 1;
  auto next = [&]() { x ^= x << 13; x ^= x >> 7; x ^= x << 17; return x; };
  for (int s = 0; s < 40; s++) { Reg r; for (int k = 0; k < n; k++) set_lane(r, k, bits, (s & 1) ? sp[next() % L] : next() & mask(bits)); rnd.push_back(r); }
  std::vector<Reg> all;
  for (auto *g : {&rot, &eq, &alt, &rnd}) all.insert(all.end(), g->begin(), g->end());
  std::vector<Pair> out;
  // every boundary value of one operand in every lane position against every one of the other
  for (auto &a : rot) for (auto &b : eq) { out.push_back({a, b}); out.push_back({b, a}); }
  for (auto &a : rot) for (auto &b : rot) out.push_back({a, b});
  for (size_t i = 0; i < all.size(); i++) for (int j = 0; j < 12; j++) out.push_back({all[i], all[(i * 7 + 3 + j * 11) % all.size()]});
  for (size_t i = 0; i < all.size(); i++) out.push_back({all[i], all[i]});
  return out;
}

struct Run {
  Fx f;
  Run() { fx_new(&f); }
  ~Run() { fx_free(&f); }
  // The result of one instruction word, from the registers v0 = d, v1 = n, v2 = m.
  Reg exec(uint32_t word, const Reg &d, const Reg &n, const Reg &m, uint32_t *fpsr) {
    memcpy(f.st->v[0], d.b, 16); memcpy(f.st->v[1], n.b, 16); memcpy(f.st->v[2], m.b, 16);
    f.st->fpsr = 0;
    f.st->pc = kBase;
    put(&f, kBase, word);
    REQUIRE_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
    *fpsr = f.st->fpsr;
    Reg r; memcpy(r.b, f.st->v[0], 16);
    return r;
  }
};

// One instruction at one element size, both register widths: model(a, b, d, bits, q) gives lane k of the result from the sources and the old destination.
// `want` builds the whole expected register from the three input registers.
typedef Reg (*Model)(int, bool, const Reg &, const Reg &, const Reg &, bool &);

int g_mismatches;
void report(const char *what, uint32_t word, int bits, bool q128, const Reg &n, const Reg &m, const Reg &got, const Reg &want, uint32_t fpsr, bool wantq) {
  if (g_mismatches++ > 8) return;
  printf("MISMATCH %s word %08x bits %d %s fpsr %x want %x\n  n ", what, word, bits, q128 ? "128" : "64", fpsr, wantq ? kQcBit : 0);
  for (int k = 15; k >= 0; k--) printf("%02x", n.b[k]);
  printf("\n  m "); for (int k = 15; k >= 0; k--) printf("%02x", m.b[k]);
  printf("\n  got "); for (int k = 15; k >= 0; k--) printf("%02x", got.b[k]);
  printf("\n  want "); for (int k = 15; k >= 0; k--) printf("%02x", want.b[k]);
  printf("\n");
}

// Sweep one word over the operands of an element size. The old destination is the second operand register reversed lane by lane, so that it differs from both.
void sweep(Run &run, const char *what, uint32_t word, int bits, bool q128, Model model) {
  std::vector<Pair> ops = operand_pairs(bits, 0x9e3779b97f4a7c15ull ^ word);
  for (auto &p : ops) {
    Reg d; for (int k = 0; k < 16; k++) d.b[k] = (uint8_t) (p.b.b[15 - k] ^ 0x5a);
    bool q = false;
    Reg want = model(bits, q128, p.a, p.b, d, q);
    uint32_t fpsr;
    Reg got = run.exec(word, d, p.a, p.b, &fpsr);
    bool bad = memcmp(got.b, want.b, 16) != 0 || fpsr != (q ? kQcBit : 0);
    if (bad) report(what, word, bits, q128, p.a, p.b, got, want, fpsr, q);
  }
}

// ---- models

// A three-same operation on lane values: op is bits 15:11, u the U bit.
uint64_t same_lane(int op, bool u, int bits, uint64_t a, uint64_t b, uint64_t d, bool &q) {
  i128 ua = a, ub = b, sa = sx(a, bits), sb = sx(b, bits);
  i128 xa = u ? ua : sa, xb = u ? ub : sb;  // both operands as the instruction reads them
  switch (op) {
    case 0: return wrap((xa + xb) >> 1, bits);                        // SHADD UHADD
    case 1: return u ? sat_u(ua + ub, bits, q) : sat_s(sa + sb, bits, q);  // UQADD SQADD
    case 2: return wrap((xa + xb + 1) >> 1, bits);                    // SRHADD URHADD
    case 4: return wrap((xa - xb) >> 1, bits);                        // SHSUB UHSUB
    case 5: return u ? sat_u(ua - ub, bits, q) : sat_s(sa - sb, bits, q);  // UQSUB SQSUB
    case 6: return xa > xb ? mask(bits) : 0;                          // CMGT CMHI
    case 7: return xa >= xb ? mask(bits) : 0;                         // CMGE CMHS
    case 12: return wrap(xa > xb ? xa : xb, bits);                    // SMAX UMAX
    case 13: return wrap(xa < xb ? xa : xb, bits);                    // SMIN UMIN
    case 14: return wrap(xa > xb ? xa - xb : xb - xa, bits);          // SABD UABD
    case 15: return wrap((xa > xb ? xa - xb : xb - xa) + (i128) d, bits);  // SABA UABA
    case 16: return wrap(u ? ua - ub : ua + ub, bits);                // SUB ADD
    case 17: return u ? (a == b ? mask(bits) : 0) : ((a & b) != 0 ? mask(bits) : 0);  // CMEQ CMTST
    case 18: return wrap(u ? (i128) d - (i128) (u128) a * b : (i128) d + (i128) (u128) a * b, bits);  // MLS MLA
    case 19: return u ? pmul(a, b, bits) : wrap((i128) (u128) a * b, bits);  // PMUL MUL
  }
  return 0;
}
// A whole register: op in 0..19 except the pairwise ones.
Reg same_model(int op, bool u, int bits, bool q128, const Reg &n, const Reg &m, const Reg &d, bool &q) {
  Reg r; memset(r.b, 0, 16);
  for (int k = 0; k < (q128 ? 128 : 64) / bits; k++) set_lane(r, k, bits, same_lane(op, u, bits, lane(n, k, bits), lane(m, k, bits), lane(d, k, bits), q));
  return r;
}
// The pairwise operations on the concatenation Rn:Rm: pair k is elements 2k and 2k + 1.
Reg pair_model(int op, bool u, int bits, bool q128, const Reg &n, const Reg &m, bool &q) {
  Reg r; memset(r.b, 0, 16);
  int cnt = (q128 ? 128 : 64) / bits;
  for (int k = 0; k < cnt; k++) {
    int e = 2 * k;
    uint64_t x = e < cnt ? lane(n, e, bits) : lane(m, e - cnt, bits);
    uint64_t y = e + 1 < cnt ? lane(n, e + 1, bits) : lane(m, e + 1 - cnt, bits);
    int plain = op == 20 ? 12 : op == 21 ? 13 : 16;
    set_lane(r, k, bits, same_lane(plain, op == 23 ? false : u, bits, x, y, 0, q));
  }
  return r;
}

const int kSizes[] = {8, 16, 32, 64};
uint32_t same_word(int op, bool u, int esz, bool q128) { return 0x0e200400u | (q128 ? 1u << 30 : 0) | (u ? 1u << 29 : 0) | (uint32_t) esz << 22 | 2u << 16 | (uint32_t) op << 11 | 1u << 5; }

// A form of the three-same group over the sizes it allows (mask of esz bits).
template <int OP, bool U, int ESZ_MASK>
void same_form(const char *name) {
  Run run;
  for (int esz = 0; esz < 4; esz++) {
    if (!((ESZ_MASK >> esz) & 1)) continue;
    int bits = kSizes[esz];
    for (int q128 = 0; q128 < 2; q128++) {
      if (bits == 64 && !q128) continue;
      static thread_local int cur_op, cur_u;
      cur_op = OP; cur_u = U;
      sweep(run, name, same_word(OP, U, esz, q128), bits, q128, [](int b, bool qq, const Reg &n, const Reg &m, const Reg &d, bool &q) { return same_model(cur_op, cur_u, b, qq, n, m, d, q); });
    }
  }
}
template <int OP, bool U, int ESZ_MASK>
void pair_form(const char *name) {
  Run run;
  for (int esz = 0; esz < 4; esz++) {
    if (!((ESZ_MASK >> esz) & 1)) continue;
    int bits = kSizes[esz];
    for (int q128 = 0; q128 < 2; q128++) {
      if (bits == 64 && !q128) continue;
      static thread_local int cur_op, cur_u;
      cur_op = OP; cur_u = U;
      sweep(run, name, same_word(OP, U, esz, q128), bits, q128, [](int b, bool qq, const Reg &n, const Reg &m, const Reg &, bool &q) { return pair_model(cur_op, cur_u, b, qq, n, m, q); });
    }
  }
}

}  // namespace

#define SAME(NAME, OP, U, SIZES) TEST_CASE("test_" #NAME "_by_lane_model") { g_mismatches = 0; same_form<OP, U, SIZES>(#NAME); CHECK_EQ(g_mismatches, 0); }
#define PAIR(NAME, OP, U, SIZES) TEST_CASE("test_" #NAME "_by_lane_model") { g_mismatches = 0; pair_form<OP, U, SIZES>(#NAME); CHECK_EQ(g_mismatches, 0); }

SAME(shadd, 0, false, 7)
SAME(uhadd, 0, true, 7)
SAME(sqadd, 1, false, 15)
SAME(uqadd, 1, true, 15)
SAME(srhadd, 2, false, 7)
SAME(urhadd, 2, true, 7)
SAME(shsub, 4, false, 7)
SAME(uhsub, 4, true, 7)
SAME(sqsub, 5, false, 15)
SAME(uqsub, 5, true, 15)
SAME(cmgt, 6, false, 15)
SAME(cmhi, 6, true, 15)
SAME(cmge, 7, false, 15)
SAME(cmhs, 7, true, 15)
SAME(smax, 12, false, 7)
SAME(umax, 12, true, 7)
SAME(smin, 13, false, 7)
SAME(umin, 13, true, 7)
SAME(sabd, 14, false, 7)
SAME(uabd, 14, true, 7)
SAME(saba, 15, false, 7)
SAME(uaba, 15, true, 7)
SAME(add, 16, false, 15)
SAME(sub, 16, true, 15)
SAME(cmtst, 17, false, 15)
SAME(cmeq, 17, true, 15)
SAME(mla, 18, false, 7)
SAME(mls, 18, true, 7)
SAME(mul, 19, false, 7)
SAME(pmul, 19, true, 1)
PAIR(smaxp, 20, false, 7)
PAIR(umaxp, 20, true, 7)
PAIR(sminp, 21, false, 7)
PAIR(uminp, 21, true, 7)
PAIR(addp, 23, false, 15)

namespace {

// ---- scalar forms of the three-same group: lane 0 of the sources, the rest of the destination cleared

void scalar_same(int op, bool u, int esz, const char *name) {
  Run run;
  int bits = kSizes[esz];
  uint32_t word = 0x5e200400u | (u ? 1u << 29 : 0) | (uint32_t) esz << 22 | 2u << 16 | (uint32_t) op << 11 | 1u << 5;
  static thread_local int cur_op, cur_u;
  cur_op = op; cur_u = u;
  sweep(run, name, word, bits, false, [](int b, bool, const Reg &n, const Reg &m, const Reg &d, bool &q) {
    Reg r; memset(r.b, 0, 16);
    set_lane(r, 0, b, same_lane(cur_op, cur_u, b, lane(n, 0, b), lane(m, 0, b), lane(d, 0, b), q));
    return r;
  });
}

}  // namespace

TEST_CASE("test_scalar_three_same_forms_by_lane_model") {
  g_mismatches = 0;
  for (int esz = 0; esz < 4; esz++) {
    scalar_same(1, false, esz, "sqadd scalar"); scalar_same(1, true, esz, "uqadd scalar");
    scalar_same(5, false, esz, "sqsub scalar"); scalar_same(5, true, esz, "uqsub scalar");
  }
  scalar_same(16, false, 3, "add d"); scalar_same(16, true, 3, "sub d");
  scalar_same(17, true, 3, "cmeq d"); scalar_same(17, false, 3, "cmtst d");
  scalar_same(6, false, 3, "cmgt d"); scalar_same(6, true, 3, "cmhi d");
  scalar_same(7, false, 3, "cmge d"); scalar_same(7, true, 3, "cmhs d");
  CHECK_EQ(g_mismatches, 0);
}

namespace {

// ---- two-register miscellaneous

enum { kRev, kAddlp, kCnt, kNot, kRbit, kSqabs, kCmp0, kAbsNeg, kXtn, kShll };

uint64_t bit_reverse8(uint64_t v) { uint64_t r = 0; for (int t = 0; t < 8; t++) r |= ((v >> t) & 1) << (7 - t); return r; }

struct Two { int kind, op; bool u; int esz; bool q128; bool scalar; };
Two g_two;

Reg two_model(int, bool q128, const Reg &s, const Reg &, const Reg &d, bool &q) {
  const Two &t = g_two;
  const int bits = kSizes[t.esz];  // the element size field; the sweep may use lanes twice as wide for the sources of a narrowing form
  Reg r; memset(r.b, 0, 16);
  int cnt = (q128 ? 128 : 64) / bits;
  switch (t.kind) {
    case kRev: {
      int cbits = t.op == 1 ? 16 : t.u ? 32 : 64, per = cbits / bits;
      for (int k = 0; k < cnt; k++) set_lane(r, k, bits, lane(s, (k / per) * per + (per - 1 - k % per), bits));
      break;
    }
    case kAddlp:  // op 2 SADDLP UADDLP, op 6 SADALP UADALP
      for (int k = 0; k < cnt / 2; k++) {
        i128 a = t.u ? (i128) lane(s, 2 * k, bits) : sx(lane(s, 2 * k, bits), bits), b = t.u ? (i128) lane(s, 2 * k + 1, bits) : sx(lane(s, 2 * k + 1, bits), bits);
        set_lane(r, k, 2 * bits, wrap(a + b + (t.op == 6 ? (i128) lane(d, k, 2 * bits) : 0), 2 * bits));
      }
      break;
    case kCnt: for (int k = 0; k < cnt; k++) set_lane(r, k, 8, __builtin_popcountll(lane(s, k, 8))); break;
    case kNot: for (int k = 0; k < cnt; k++) set_lane(r, k, 8, ~lane(s, k, 8) & 0xff); break;
    case kRbit: for (int k = 0; k < cnt; k++) set_lane(r, k, 8, bit_reverse8(lane(s, k, 8))); break;
    case kSqabs:  // op 7: SQABS (U = 0), SQNEG (U = 1)
      for (int k = 0; k < (t.scalar ? 1 : cnt); k++) {
        i128 v = sx(lane(s, k, bits), bits);
        set_lane(r, k, bits, sat_s(t.u ? -v : (v < 0 ? -v : v), bits, q));
      }
      break;
    case kCmp0:  // op 8 CMGT (U = 0) CMGE (U = 1), op 9 CMEQ CMLE, op 10 CMLT
      for (int k = 0; k < (t.scalar ? 1 : cnt); k++) {
        i128 v = sx(lane(s, k, bits), bits);
        bool res = t.op == 8 ? (t.u ? v >= 0 : v > 0) : t.op == 9 ? (t.u ? v <= 0 : v == 0) : v < 0;
        set_lane(r, k, bits, res ? mask(bits) : 0);
      }
      break;
    case kAbsNeg:  // op 11: ABS (U = 0), NEG (U = 1)
      for (int k = 0; k < (t.scalar ? 1 : cnt); k++) {
        i128 v = sx(lane(s, k, bits), bits);
        set_lane(r, k, bits, wrap(t.u ? -v : (v < 0 ? -v : v), bits));
      }
      break;
    case kXtn:  // bits is the result lane; the source lanes are twice as wide. XTN2 keeps the lower half of d
      for (int k = 0; k < 64 / bits; k++) set_lane(r, (q128 ? 64 / bits : 0) + k, bits, lane(s, k, 2 * bits) & mask(bits));
      if (q128) memcpy(r.b, d.b, 8);
      break;
    case kShll:  // the lanes of the lower (or upper) half, widened and shifted left by their width
      for (int k = 0; k < 64 / bits; k++) set_lane(r, k, 2 * bits, lane(s, (q128 ? 64 / bits : 0) + k, bits) << bits);
      break;
  }
  return r;
}

void two_form(int kind, int op, bool u, int esz_mask, const char *name, bool scalar = false) {
  Run run;
  for (int esz = 0; esz < 4; esz++) {
    if (!((esz_mask >> esz) & 1)) continue;
    int bits = kSizes[esz];
    for (int q128 = 0; q128 < 2; q128++) {
      if (scalar && q128) continue;
      if (bits == 64 && !q128 && !scalar) continue;
      g_two = {kind, op, u, esz, (bool) q128, scalar};
      uint32_t word = (scalar ? 0x5e200800u : 0x0e200800u) | (q128 ? 1u << 30 : 0) | (u ? 1u << 29 : 0) | (uint32_t) esz << 22 | (uint32_t) op << 12 | 1u << 5;
      // the width of the sweep operands: the source lane
      int sweep_bits = kind == kXtn ? 2 * bits : bits;
      if (kind == kRbit) word |= 1u << 22;  // RBIT is NOT with size = 01
      if (sweep_bits > 64) continue;
      sweep(run, name, word, sweep_bits, q128, two_model);
    }
  }
}

}  // namespace

#define TWO(NAME, KIND, OP, U, SIZES) TEST_CASE("test_" #NAME "_by_lane_model") { g_mismatches = 0; two_form(KIND, OP, U, SIZES, #NAME); CHECK_EQ(g_mismatches, 0); }
TWO(rev64, kRev, 0, false, 7)
TWO(rev32, kRev, 0, true, 3)
TWO(rev16, kRev, 1, false, 1)
TWO(saddlp, kAddlp, 2, false, 7)
TWO(uaddlp, kAddlp, 2, true, 7)
TWO(sadalp, kAddlp, 6, false, 7)
TWO(uadalp, kAddlp, 6, true, 7)
TWO(cnt, kCnt, 5, false, 1)
TWO(sqabs, kSqabs, 7, false, 15)
TWO(sqneg, kSqabs, 7, true, 15)
TWO(cmgt_zero, kCmp0, 8, false, 15)
TWO(cmge_zero, kCmp0, 8, true, 15)
TWO(cmeq_zero, kCmp0, 9, false, 15)
TWO(cmle_zero, kCmp0, 9, true, 15)
TWO(cmlt_zero, kCmp0, 10, false, 15)
TWO(abs, kAbsNeg, 11, false, 15)
TWO(neg, kAbsNeg, 11, true, 15)
TWO(xtn, kXtn, 18, false, 7)
TWO(shll, kShll, 19, true, 7)
TEST_CASE("test_not_by_lane_model") { g_mismatches = 0; two_form(kNot, 5, true, 1, "not"); CHECK_EQ(g_mismatches, 0); }
TEST_CASE("test_rbit_by_lane_model") { g_mismatches = 0; two_form(kRbit, 5, true, 1, "rbit"); CHECK_EQ(g_mismatches, 0); }
TEST_CASE("test_scalar_two_register_forms_by_lane_model") {
  g_mismatches = 0;
  two_form(kSqabs, 7, false, 15, "sqabs scalar", true); two_form(kSqabs, 7, true, 15, "sqneg scalar", true);
  two_form(kCmp0, 8, false, 8, "cmgt 0 d", true); two_form(kCmp0, 9, false, 8, "cmeq 0 d", true); two_form(kCmp0, 10, false, 8, "cmlt 0 d", true);
  two_form(kAbsNeg, 11, false, 8, "abs d", true); two_form(kAbsNeg, 11, true, 8, "neg d", true);
  CHECK_EQ(g_mismatches, 0);
}

namespace {

// ---- across lanes

struct Across { int op; bool u; };
Across g_across;

Reg across_model(int bits, bool q128, const Reg &s, const Reg &, const Reg &, bool &) {
  Reg r; memset(r.b, 0, 16);
  int cnt = (q128 ? 128 : 64) / bits;
  i128 acc = 0, best = 0;
  for (int k = 0; k < cnt; k++) {
    i128 v = g_across.u ? (i128) lane(s, k, bits) : sx(lane(s, k, bits), bits);
    acc += v;
    best = k == 0 ? v : g_across.op == 10 ? (v > best ? v : best) : (v < best ? v : best);
  }
  if (g_across.op == 3) set_lane(r, 0, 2 * bits, wrap(acc, 2 * bits));
  else if (g_across.op == 27) set_lane(r, 0, bits, wrap(acc, bits));
  else set_lane(r, 0, bits, wrap(best, bits));
  return r;
}

void across_form(int op, bool u, int esz_mask, const char *name) {
  Run run;
  for (int esz = 0; esz < 3; esz++) {
    if (!((esz_mask >> esz) & 1)) continue;
    for (int q128 = 0; q128 < 2; q128++) {
      if (esz == 2 && !q128) continue;  // 2S is reserved
      g_across = {op, u};
      uint32_t word = 0x0e300800u | (q128 ? 1u << 30 : 0) | (u ? 1u << 29 : 0) | (uint32_t) esz << 22 | (uint32_t) op << 12 | 1u << 5;
      sweep(run, name, word, kSizes[esz], q128, across_model);
    }
  }
}

}  // namespace

#define ACROSS(NAME, OP, U, SIZES) TEST_CASE("test_" #NAME "_by_lane_model") { g_mismatches = 0; across_form(OP, U, SIZES, #NAME); CHECK_EQ(g_mismatches, 0); }
ACROSS(addv, 27, false, 7)
ACROSS(saddlv, 3, false, 7)
ACROSS(uaddlv, 3, true, 7)
ACROSS(smaxv, 10, false, 7)
ACROSS(umaxv, 10, true, 7)
ACROSS(sminv, 26, false, 7)
ACROSS(uminv, 26, true, 7)

namespace {

// ---- shifts by an immediate

struct Shift { int opcode; bool u; int esz; int sh; bool q128; };
Shift g_shift;

Reg shift_model(int, bool q128, const Reg &s, const Reg &, const Reg &d, bool &) {
  const Shift &t = g_shift;
  const int bits = kSizes[t.esz];
  Reg r; memset(r.b, 0, 16);
  int cnt = (q128 ? 128 : 64) / bits;
  int sh = t.sh;
  switch (t.opcode) {
    case 0x00: case 0x02: case 0x04: case 0x06:  // SSHR USHR, SSRA USRA, SRSHR URSHR, SRSRA URSRA
      for (int k = 0; k < cnt; k++) {
        i128 v = t.u ? (i128) lane(s, k, bits) : sx(lane(s, k, bits), bits);
        i128 x = v >> sh;
        if (t.opcode & 4) x = (v + ((i128) 1 << (sh - 1))) >> sh;
        if (t.opcode & 2) x += (i128) lane(d, k, bits);
        set_lane(r, k, bits, wrap(x, bits));
      }
      break;
    case 0x08:  // SRI
      for (int k = 0; k < cnt; k++) {
        uint64_t keep = sh == bits ? mask(bits) : (~(mask(bits) >> sh)) & mask(bits);
        set_lane(r, k, bits, (lane(d, k, bits) & keep) | (sh == bits ? 0 : lane(s, k, bits) >> sh));
      }
      break;
    case 0x0a:  // SHL (U = 0), SLI (U = 1)
      for (int k = 0; k < cnt; k++) {
        uint64_t v = (lane(s, k, bits) << sh) & mask(bits);
        uint64_t ins = (mask(bits) << sh) & mask(bits);
        set_lane(r, k, bits, t.u ? ((lane(d, k, bits) & ~ins) | v) : v);
      }
      break;
    case 0x10: case 0x11:  // SHRN, RSHRN: bits is the result lane
      for (int k = 0; k < 64 / bits; k++) {
        i128 v = lane(s, k, 2 * bits);
        i128 x = t.opcode == 0x11 ? (v + ((i128) 1 << (sh - 1))) >> sh : v >> sh;
        set_lane(r, (q128 ? 64 / bits : 0) + k, bits, wrap(x, bits));
      }
      if (q128) memcpy(r.b, d.b, 8);
      break;
    case 0x14:  // SSHLL USHLL
      for (int k = 0; k < 64 / bits; k++) {
        i128 v = t.u ? (i128) lane(s, (q128 ? 64 / bits : 0) + k, bits) : sx(lane(s, (q128 ? 64 / bits : 0) + k, bits), bits);
        set_lane(r, k, 2 * bits, wrap(v << sh, 2 * bits));
      }
      break;
  }
  return r;
}

// opcode: bits 15:11 of the shift-by-immediate encoding; the amount is the encoding's (right: 1..bits, left: 0..bits - 1)
void shift_form(int opcode, bool u, const char *name, bool scalar = false) {
  Run run;
  const bool right = opcode != 0x0a && opcode != 0x14;
  const bool narrow = opcode == 0x10 || opcode == 0x11;
  for (int esz = 0; esz < 4; esz++) {
    if ((narrow || opcode == 0x14) && esz == 3) continue;
    if (scalar && esz != 3) continue;
    int bits = kSizes[esz];
    for (int q128 = 0; q128 < 2; q128++) {
      if (scalar && q128) continue;
      if (bits == 64 && !q128 && !scalar) continue;
      for (int pick = 0; pick < 4; pick++) {
        int sh = right ? (pick == 0 ? 1 : pick == 1 ? bits : pick == 2 ? bits / 2 : bits - 1) : (pick == 0 ? 0 : pick == 1 ? bits - 1 : pick == 2 ? 1 : bits / 2);
        if (opcode == 0x14 && sh == 0 && pick != 0) continue;
        g_shift = {opcode, u, esz, sh, (bool) q128};
        int immhb = right ? 2 * bits - sh : bits + sh;
        uint32_t word = (scalar ? 0x5f000400u : 0x0f000400u) | (q128 ? 1u << 30 : 0) | (u ? 1u << 29 : 0) | (uint32_t) immhb << 16 | (uint32_t) opcode << 11 | 1u << 5;
        // SSHLL reads lanes of `bits` and the shifts that narrow read lanes of twice that; the sweep operand width is the source lane
        int sweep_bits = narrow ? 2 * bits : bits;
        sweep(run, name, word, sweep_bits, q128, shift_model);
      }
    }
  }
}

}  // namespace

#define SHIFT(NAME, OPCODE, U) TEST_CASE("test_" #NAME "_by_lane_model") { g_mismatches = 0; shift_form(OPCODE, U, #NAME); CHECK_EQ(g_mismatches, 0); }
SHIFT(sshr, 0x00, false)
SHIFT(ushr, 0x00, true)
SHIFT(ssra, 0x02, false)
SHIFT(usra, 0x02, true)
SHIFT(srshr, 0x04, false)
SHIFT(urshr, 0x04, true)
SHIFT(srsra, 0x06, false)
SHIFT(ursra, 0x06, true)
SHIFT(sri, 0x08, true)
SHIFT(shl, 0x0a, false)
SHIFT(sli, 0x0a, true)
SHIFT(shrn, 0x10, false)
SHIFT(rshrn, 0x11, false)
SHIFT(sshll, 0x14, false)
SHIFT(ushll, 0x14, true)
TEST_CASE("test_scalar_shifts_of_doublewords_by_lane_model") {
  g_mismatches = 0;
  shift_form(0x00, false, "sshr d", true); shift_form(0x00, true, "ushr d", true);
  shift_form(0x04, false, "srshr d", true); shift_form(0x06, true, "ursra d", true);
  shift_form(0x0a, false, "shl d", true); shift_form(0x0a, true, "sli d", true); shift_form(0x08, true, "sri d", true);
  CHECK_EQ(g_mismatches, 0);
}

namespace {

// ---- three different: the long, wide and narrowing forms

struct Diff { int op; bool u; int esz; };
Diff g_diff;

Reg diff_model(int, bool q128, const Reg &n, const Reg &m, const Reg &d, bool &) {
  const Diff &t = g_diff;
  const int bits = kSizes[t.esz];
  Reg r; memset(r.b, 0, 16);
  int cnt = 64 / bits;
  int off = q128 ? cnt : 0;
  auto ext = [&](uint64_t v) -> i128 { return t.u ? (i128) v : sx(v, bits); };
  if (t.op == 4 || t.op == 6) {
    // ADDHN SUBHN, RADDHN RSUBHN: bits is the narrow lane, the sources are wide
    for (int k = 0; k < cnt; k++) {
      i128 a = lane(n, k, 2 * bits), b = lane(m, k, 2 * bits);
      i128 x = t.op == 4 ? a + b : a - b;
      if (t.u) x += (i128) 1 << (bits - 1);
      set_lane(r, off + k, bits, wrap(x >> bits, bits));
    }
    if (q128) memcpy(r.b, d.b, 8);
    return r;
  }
  if (t.op == 14) {
    for (int k = 0; k < cnt; k++) set_lane(r, k, 2 * bits, pmul(lane(n, off + k, bits), lane(m, off + k, bits), 2 * bits));
    return r;
  }
  for (int k = 0; k < cnt; k++) {
    i128 a = (t.op == 1 || t.op == 3) ? (t.u ? (i128) lane(n, k, 2 * bits) : sx(lane(n, k, 2 * bits), 2 * bits)) : ext(lane(n, off + k, bits));
    i128 b = ext(lane(m, off + k, bits));
    i128 acc = lane(d, k, 2 * bits), x = 0;
    switch (t.op) {
      case 0: case 1: x = a + b; break;
      case 2: case 3: x = a - b; break;
      case 5: x = (a > b ? a - b : b - a) + acc; break;
      case 7: x = a > b ? a - b : b - a; break;
      case 8: x = acc + a * b; break;
      case 10: x = acc - a * b; break;
      case 12: x = a * b; break;
    }
    set_lane(r, k, 2 * bits, wrap(x, 2 * bits));
  }
  return r;
}

void diff_form(int op, bool u, const char *name) {
  Run run;
  const int sizes = op == 14 ? 1 : 7;
  for (int esz = 0; esz < 3; esz++) {
    if (!((sizes >> esz) & 1)) continue;
    int bits = kSizes[esz];
    for (int q128 = 0; q128 < 2; q128++) {
      g_diff = {op, u, esz};
      uint32_t word = 0x0e200000u | (q128 ? 1u << 30 : 0) | (u ? 1u << 29 : 0) | (uint32_t) esz << 22 | 2u << 16 | (uint32_t) op << 12 | 1u << 5;
      // the narrowing forms read wide lanes and the long forms narrow ones; the wide forms read both, so they run at both widths
      const bool wide = op == 4 || op == 6 || op == 1 || op == 3;
      if (!wide || op == 1 || op == 3) sweep(run, name, word, bits, q128, diff_model);
      if (wide) sweep(run, name, word, 2 * bits, q128, diff_model);
    }
  }
}

}  // namespace

#define DIFF(NAME, OP, U) TEST_CASE("test_" #NAME "_by_lane_model") { g_mismatches = 0; diff_form(OP, U, #NAME); CHECK_EQ(g_mismatches, 0); }
DIFF(saddl, 0, false)
DIFF(uaddl, 0, true)
DIFF(saddw, 1, false)
DIFF(uaddw, 1, true)
DIFF(ssubl, 2, false)
DIFF(usubl, 2, true)
DIFF(ssubw, 3, false)
DIFF(usubw, 3, true)
DIFF(addhn, 4, false)
DIFF(raddhn, 4, true)
DIFF(sabal, 5, false)
DIFF(uabal, 5, true)
DIFF(subhn, 6, false)
DIFF(rsubhn, 6, true)
DIFF(sabdl, 7, false)
DIFF(uabdl, 7, true)
DIFF(smlal, 8, false)
DIFF(umlal, 8, true)
DIFF(smlsl, 10, false)
DIFF(umlsl, 10, true)
DIFF(smull, 12, false)
DIFF(umull, 12, true)
DIFF(pmull_bytes, 14, false)

namespace {

// ---- permutes, EXT and DUP

struct Perm { int op; };
Perm g_perm;

Reg perm_model(int bits, bool q128, const Reg &n, const Reg &m, const Reg &, bool &) {
  Reg r; memset(r.b, 0, 16);
  int cnt = (q128 ? 128 : 64) / bits, half = cnt / 2;
  int part = g_perm.op >> 2, kind = g_perm.op & 3;
  for (int k = 0; k < cnt; k++) {
    uint64_t v;
    if (kind == 1) v = k < half ? lane(n, 2 * k + part, bits) : lane(m, 2 * (k - half) + part, bits);      // UZP
    else if (kind == 2) v = (k & 1) ? lane(m, (k & ~1) + part, bits) : lane(n, (k & ~1) + part, bits);    // TRN
    else v = (k & 1) ? lane(m, k / 2 + part * half, bits) : lane(n, k / 2 + part * half, bits);          // ZIP
    set_lane(r, k, bits, v);
  }
  return r;
}

}  // namespace

TEST_CASE("test_unzip_transpose_and_zip_by_lane_model") {
  g_mismatches = 0;
  Run run;
  for (int op : {1, 2, 3, 5, 6, 7}) {
    for (int esz = 0; esz < 4; esz++) {
      for (int q128 = 0; q128 < 2; q128++) {
        if (esz == 3 && !q128) continue;
        g_perm = {op};
        uint32_t word = 0x0e000800u | (q128 ? 1u << 30 : 0) | (uint32_t) esz << 22 | 2u << 16 | (uint32_t) op << 12 | 1u << 5;
        sweep(run, "permute", word, kSizes[esz], q128, perm_model);
      }
    }
  }
  CHECK_EQ(g_mismatches, 0);
}

namespace {
int g_ext_imm;
Reg ext_model(int, bool q128, const Reg &n, const Reg &m, const Reg &, bool &) {
  Reg r; memset(r.b, 0, 16);
  uint8_t cat[32];
  int nb = q128 ? 16 : 8;
  memcpy(cat, n.b, nb); memcpy(cat + nb, m.b, nb);
  memcpy(r.b, cat + g_ext_imm, nb);
  return r;
}
}  // namespace

TEST_CASE("test_ext_takes_the_bytes_from_the_concatenation") {
  g_mismatches = 0;
  Run run;
  for (int q128 = 0; q128 < 2; q128++) {
    for (int imm = 0; imm < (q128 ? 16 : 8); imm++) {
      g_ext_imm = imm;
      uint32_t word = 0x2e000000u | (q128 ? 1u << 30 : 0) | 2u << 16 | (uint32_t) imm << 11 | 1u << 5;
      sweep(run, "ext", word, 8, q128, ext_model);
    }
  }
  CHECK_EQ(g_mismatches, 0);
}

TEST_CASE("test_dup_of_an_element_and_of_a_general_register_fills_every_lane") {
  Run run;
  uint64_t x1 = 0x8070605040302010ull;
  run.f.st->x[1] = x1;
  int bad = 0;
  for (int esz = 0; esz < 4; esz++) {
    int bits = kSizes[esz];
    for (int q128 = 0; q128 < 2; q128++) {
      if (esz == 3 && !q128) continue;
      Reg d, n, m; memset(d.b, 0x77, 16);
      for (int k = 0; k < 16; k++) n.b[k] = (uint8_t) (k * 29 + 3);
      memset(m.b, 0, 16);
      uint32_t fpsr;
      // DUP Vd.T, Wn or Xn
      Reg got = run.exec(0x0e000c00u | (q128 ? 1u << 30 : 0) | (uint32_t) (1 << esz) << 16 | 1u << 5, d, n, m, &fpsr);
      for (int k = 0; k < 128 / bits; k++) bad += (k < (q128 ? 128 : 64) / bits ? lane(got, k, bits) != (x1 & mask(bits)) : lane(got, k, bits) != 0);
      // DUP Vd.T, Vn.T[index], every index
      for (int idx = 0; idx < 128 / bits; idx++) {
        Reg g2 = run.exec(0x0e000400u | (q128 ? 1u << 30 : 0) | (uint32_t) ((1 << esz) | (idx << (esz + 1))) << 16 | 1u << 5, d, n, m, &fpsr);
        for (int k = 0; k < 128 / bits; k++) bad += (k < (q128 ? 128 : 64) / bits ? lane(g2, k, bits) != lane(n, idx, bits) : lane(g2, k, bits) != 0);
      }
    }
  }
  CHECK_EQ(bad, 0);
}

TEST_CASE("test_and_bic_orr_orn_eor_of_registers_in_both_widths") {
  Run run;
  Reg d, n, m;
  for (int k = 0; k < 16; k++) { d.b[k] = 0xa5; n.b[k] = (uint8_t) (k * 37 + 11); m.b[k] = (uint8_t) (k * 73 + 200); }
  uint32_t fpsr;
  int bad = 0;
  const uint32_t words[] = {0x0e201c00, 0x0e601c00, 0x0ea01c00, 0x0ee01c00, 0x2e201c00};  // and, bic, orr, orn, eor
  for (int q128 = 0; q128 < 2; q128++) {
    for (int w = 0; w < 5; w++) {
      Reg got = run.exec(words[w] | (q128 ? 1u << 30 : 0) | 2u << 16 | 1u << 5, d, n, m, &fpsr);
      for (int k = 0; k < 16; k++) {
        uint8_t x = n.b[k], y = m.b[k];
        uint8_t want = w == 0 ? x & y : w == 1 ? x & ~y : w == 2 ? x | y : w == 3 ? x | (uint8_t) ~y : x ^ y;
        bad += got.b[k] != (k < (q128 ? 16 : 8) ? want : 0);
      }
    }
  }
  CHECK_EQ(bad, 0);
}

// ---- by element: the second operand is one lane of Rm in every lane

namespace {
int g_elem_index;
Reg mul_element_model(int bits, bool q128, const Reg &n, const Reg &m, const Reg &, bool &) {
  Reg r; memset(r.b, 0, 16);
  for (int k = 0; k < (q128 ? 128 : 64) / bits; k++) set_lane(r, k, bits, wrap((i128) lane(n, k, bits) * lane(m, g_elem_index, bits), bits));
  return r;
}
}  // namespace

TEST_CASE("test_mul_by_element_repeats_the_chosen_lane") {
  g_mismatches = 0;
  Run run;
  for (int q128 = 0; q128 < 2; q128++) {
    // MUL Vd.4S, Vn.4S, Vm.S[2] (H = 1, L = 0) and MUL Vd.8H, Vn.8H, Vm.H[6] (H = 1, L = 1, M = 0), Rm = v2
    g_elem_index = 2;
    sweep(run, "mul s by element", 0x0f008000u | (q128 ? 1u << 30 : 0) | 2u << 22 | 2u << 16 | 1u << 11 | 1u << 5, 32, q128, mul_element_model);
    g_elem_index = 6;
    sweep(run, "mul h by element", 0x0f008000u | (q128 ? 1u << 30 : 0) | 1u << 22 | 1u << 21 | 2u << 16 | 1u << 11 | 1u << 5, 16, q128, mul_element_model);
  }
  CHECK_EQ(g_mismatches, 0);
}

// ---- PMULL of doublewords: the 128-bit carry-less product

TEST_CASE("test_pmull_of_doublewords_by_carry_less_product") {
  Run run;
  uint64_t x = 0x1234567887654321ull;
  auto next = [&]() { x ^= x << 13; x ^= x >> 7; x ^= x << 17; return x; };
  int bad = 0;
  uint32_t fpsr;
  for (int t = 0; t < 400; t++) {
    uint64_t a = t < 8 ? (t & 1 ? ~0ull : 1ull << (t * 9)) : next(), b = t < 8 ? (t & 2 ? ~0ull : 0x8000000000000001ull) : next();
    if (t % 5 == 0) a |= 1ull << 63;
    if (t % 7 == 0) b = ~0ull;
    Reg n, m, d; memset(d.b, 0, 16);
    memcpy(n.b, &a, 8); memcpy(n.b + 8, &b, 8); memcpy(m.b, &b, 8); memcpy(m.b + 8, &a, 8);
    for (int hi = 0; hi < 2; hi++) {
      Reg got = run.exec(0x0ee0e000u | (hi ? 1u << 30 : 0) | 2u << 16 | 1u << 5, d, n, m, &fpsr);
      uint64_t p = hi ? b : a, q = hi ? a : b;
      u128 want = 0;
      for (int k = 0; k < 64; k++) if ((q >> k) & 1) want ^= (u128) p << k;
      uint64_t w[2] = {(uint64_t) want, (uint64_t) (want >> 64)};
      bad += memcmp(got.b, w, 16) != 0;
    }
  }
  CHECK_EQ(bad, 0);
}

// ---- ld1 and st1 of whole registers

TEST_CASE("test_ld1_and_st1_of_one_to_four_registers_move_the_bytes_in_order") {
  Fx f; fx_new(&f);
  const uint64_t src = kBase + 0x2000, dst = kBase + 0x3000;
  int bad = 0;
  for (int q128 = 0; q128 < 2; q128++) {
    for (int nregs = 1; nregs <= 4; nregs++) {
      const uint32_t opcode = nregs == 1 ? 7 : nregs == 2 ? 10 : nregs == 3 ? 6 : 2;
      const int bytes = nregs * (q128 ? 16 : 8);
      uint8_t pat[64], back[80];
      for (int k = 0; k < 64; k++) pat[k] = (uint8_t) (k * 31 + 7 + nregs);
      REQUIRE_EQ(armu_mem_write(f.e, src, pat, 64), ARMU_OK);
      memset(back, 0xee, 80);
      REQUIRE_EQ(armu_mem_write(f.e, dst, back, 80), ARMU_OK);
      for (int r = 0; r < 4; r++) memset(f.st->v[r], 0xcc, 16);
      f.st->x[1] = src;
      put(&f, kBase, 0x0c400000u | (q128 ? 1u << 30 : 0) | opcode << 12 | 1u << 5);  // ld1 {v0..}, [x1]
      f.st->pc = kBase;
      REQUIRE_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
      for (int r = 0; r < nregs; r++) {
        const int per = q128 ? 16 : 8;
        bad += memcmp(f.st->v[r], pat + r * per, per) != 0;
        for (int k = per; k < 16; k++) bad += f.st->v[r][k] != 0;
      }
      f.st->x[1] = dst;
      put(&f, kBase, 0x0c000000u | (q128 ? 1u << 30 : 0) | opcode << 12 | 1u << 5);  // st1 {v0..}, [x1]
      f.st->pc = kBase;
      REQUIRE_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
      REQUIRE_EQ(armu_mem_read(f.e, dst, back, 80), ARMU_OK);
      for (int k = 0; k < 80; k++) bad += back[k] != (k < bytes ? pat[k] : 0xee);
    }
  }
  CHECK_EQ(bad, 0);
  fx_free(&f);
}
