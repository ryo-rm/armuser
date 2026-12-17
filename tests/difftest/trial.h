// Trial state generator shared by difftest.cpp (native oracle, records vectors) and replay.cpp (native and wasm32 replay of those vectors).
// A trial is a pure function of (seed, x0-x2 inputs, t): both sides regenerate the same registers and scratch memory, so a vector only stores the oracle's result.
// Use the gap above the usual macOS arm64 stack and below the shared cache at 6 GiB.
// Higher ranges can be reserved even when anonymous. Both windows clear PAGEZERO and
// fit below Linux's 39-bit PIE placement. ADRP can cross a 4 GiB boundary either way.
// The 64 MiB spacing preserves branch reach and the size of wasm32's backing buffer.
#pragma once
#include <cstdint>
#include <cstddef>
#include <cstring>

static const uint64_t kScr = 0x174000000ULL, kJit = kScr + (64ULL << 20);
// 2.5 MiB region (core 256 KiB in the middle). Pointers point into the window in the core; the region around it is mapped and compared too, so index registers up to 1 MiB stay inside.
static const size_t kReg = 2560 * 1024, kCoreLo = 1024 * 1024, kCore = 256 * 1024, kWinLo = kCoreLo + 96 * 1024, kWinSz = 48 * 1024;
static const size_t kJitSize = 65536;

struct Ctx {
  uint64_t x[31];   // 0
  uint64_t sp;      // 248
  uint64_t nzcv;    // 256
  uint32_t fpcr;    // 264, FPCR: set to the trial's value (0, or one of kFpcr in an FPCR trial) before the trial, read after it
  uint32_t fpsr;    // 268, FPSR: set to the trial's value (0 or some sticky bits already set) before the trial, read after it
  uint8_t v[32][16];  // 272
};
static_assert(offsetof(Ctx, sp) == 248 && offsetof(Ctx, v) == 272 && sizeof(Ctx) == 784, "ctx layout");

// A word the trial generator must treat specially, so that the trial stays inside what the core implements and the oracle can run:
//  - ldxp, ldaxp, stxp, stlxp get a base register aligned to the whole pair (8 or 16 bytes), for the same reason. cas and casp share the test: they get the same alignment.
//  - the atomic memory operations (ldadd and the like, swp) and ldapr get a base register aligned to their size, for the same reason.
//  - ldxr, ldaxr, stxr, stlxr, ldar, stlr (any size) get an aligned base register. ARMv8.0 faults on an unaligned address for all of them; the oracle implements FEAT_LSE2
//    (ARMv8.4), which allows any address inside a 16-byte granule, so an unaligned trial would compare two architectures. Rationale and source: gen.ts (EXCLUDED).
//  - ldapur, ldapurs and stlur get a base register that makes base + offset aligned to their size, for the same reason.
//  - msr FPCR, Xt writes only the bits the core implements (kFpcrBits: RMode, FZ, DN, AHP, FZ16; include/armuser/cpu.h). The other bits are RES0 in the core. The
//    oracle keeps more of them (an Apple M4 keeps 0x07ff9f07 of a write of all ones: the trap enables IOE to IDE, the AArch32 Len and Stride fields and the FIZ,
//    AH and NEP bits of FEAT_AFP), and with a trap enable set it would take the exception, so a trial that wrote them would compare two implementation choices.
//    The stub restores the FPCR of the process after every trial.
//  - a word whose floating-point operands are half precision (half_operands) gets half-precision edge operands and NaN patterns (half_overlay): the edges of
//    gen_trial are singles and doubles, whose 16-bit pieces are seldom a half near a flag boundary.
static const uint32_t kFpcrBits = 0x07c80000u;
// A flag in the recorded trial number: FPCR.FZ16 is reserved on a host without half-precision arithmetic.
static const int kNoFz16 = 1 << 30;
// FPCR trials (t >= kFpcrT, corpus line kind "fpcr", gen.ts): trial k runs with FPCR = kFpcr[k % kFpcrN]: each rounding mode, FZ, DN, AHP, FZ16 and some combinations.
// Three trials in four take their operands from the edge lists, where the denormals, the ties and the overflow thresholds are.
static const int kFpcrT = 2000000, kFpcrN = 14;
static const uint32_t kFpcr[kFpcrN] = {
  1u << 22, 2u << 22, 3u << 22,                      // toward plus infinity, toward minus infinity, toward zero
  1u << 24, 1u << 25, 1u << 26, 1u << 19,            // FZ, DN, AHP, FZ16
  1u << 24 | 3u << 22, 1u << 24 | 1u << 25,          // FZ toward zero, FZ and DN (the two bits a "fast" mode sets)
  1u << 25 | 1u << 22, 1u << 19 | 2u << 22,          // DN toward plus infinity, FZ16 toward minus infinity
  1u << 26 | 1u << 25 | 3u << 22, 1u << 24 | 1u << 19 | 2u << 22,   // AHP with DN toward zero, FZ and FZ16 toward minus infinity
  kFpcrBits};                                        // everything
static inline bool fpcr_trial(int t) { return t >= kFpcrT; }
static inline bool half_operands(uint32_t w);
static void half_overlay(Ctx *ctx);
static inline void trial_fixup(Ctx *ctx, uint32_t w, uint32_t fpcr_bits) {
  const unsigned rt = w & 31, rn = (w >> 5) & 31;
  if ((w & 0x3f200000) == 0x08000000 && rn != 31) ctx->x[rn] &= ~(uint64_t) ((1u << (w >> 30)) - 1);   // load/store exclusive and ordered (single register): the size is bits 31:30
  if ((w & 0x3f200000) == 0x08200000 && rn != 31) ctx->x[rn] &= (w & 0x40000000) ? ~(uint64_t) 15 : ~(uint64_t) 7;   // ldxp, ldaxp, stxp, stlxp, casp: a pair is aligned to its whole size (bit 30: 64-bit registers); cas: at least to its size
  if ((w & 0x3f200c00) == 0x38200000 && rn != 31) ctx->x[rn] &= ~(uint64_t) ((1u << (w >> 30)) - 1);                 // atomic memory operations: the size is bits 31:30
  if ((w & 0x3f200c00) == 0x19000000) {                                                       // ldapur, ldapurs, stlur: base + offset aligned to the size (bits 31:30), as above
    const uint64_t off = (uint64_t) ((int64_t) ((w >> 12) & 0x1ff) << 55 >> 55);
    uint64_t *base = rn == 31 ? &ctx->sp : &ctx->x[rn];
    *base = ((*base + off) & ~(uint64_t) ((1u << (w >> 30)) - 1)) - off;
  }
  if ((w & 0xffffffe0) == 0xd51b4400 && rt != 31) ctx->x[rt] &= fpcr_bits;                               // msr FPCR
  if (half_operands(w)) half_overlay(ctx);
}

static uint64_t trng = 1;
static inline uint64_t trnd() { trng ^= trng << 13; trng ^= trng >> 7; trng ^= trng << 17; return trng; }

static uint64_t gen_special() {
  static const uint64_t sp[] = {0, 1, 2, 3, 7, 8, 31, 32, 63, 64, 0xff, 0x100, 0xffff, 0x10000, 0x7fffffff, 0x80000000ULL, 0xffffffffULL,
                                0x100000000ULL, 0x7fffffffffffffffULL, 0x8000000000000000ULL, ~0ULL, ~0ULL - 1, 0x00ff00ff00ff00ffULL, 0x123456789abcdef0ULL};
  return sp[trnd() % (sizeof sp / sizeof *sp)];
}
static uint64_t gen_gpr() {
  uint64_t r = trnd() % 20;
  if (r < 8) { uint64_t a = kScr + kWinLo + trnd() % kWinSz; return (trnd() & 3) ? (a & ~15ULL) : a; }  // pointer into the window
  if (r < 11) { int64_t s = (int64_t) (trnd() % 128) - 32; return (uint64_t) s; }                      // small
  if (r < 15) return gen_special();
  return trnd();
}
static void gen_vreg(uint8_t *d) {
  static const double dv[] = {0.0, -0.0, 1.0, -1.0, 1.5, -2.5, 0.5, 1e300, -1e300, 1e-310, 4503599627370496.0, 9.3e18, 1.8e19, -9.3e18,
                              2147483647.5, -2147483648.5, 4294967295.9, 3.0e9, 0.1, 100.0, 2147483648.0, 4294967296.0, 9223372036854775808.0, 18446744073709551616.0, -0.5, 1.0 / 0.0, -1.0 / 0.0, 0.0 / 0.0, 123456.789};
  static const float fv[] = {0.0f, -0.0f, 1.0f, -1.0f, 1.5f, -2.5f, 1e30f, 1e-40f, 3.4e38f, 2147483648.0f, 0.1f, 1.0f / 0.0f, 0.0f / 0.0f, 2.0f, 3.0f, -3.5f};
  uint64_t r = trnd();
  switch (r % 6) {
    case 0: { double a = dv[(r >> 8) % (sizeof dv / sizeof *dv)], b = dv[(r >> 20) % (sizeof dv / sizeof *dv)]; memcpy(d, &a, 8); memcpy(d + 8, &b, 8); break; }
    case 1: { float a[4]; for (int i = 0; i < 4; i++) a[i] = fv[trnd() % (sizeof fv / sizeof *fv)]; memcpy(d, a, 16); break; }
    case 2: { uint64_t a = gen_special(), b = gen_special(); memcpy(d, &a, 8); memcpy(d + 8, &b, 8); break; }
    case 3: { uint8_t b = (uint8_t) trnd(); memset(d, b, 16); if (trnd() & 1) d[trnd() & 15] ^= (uint8_t) trnd(); break; }
    default: { uint64_t a = trnd(), b = trnd(); memcpy(d, &a, 8); memcpy(d + 8, &b, 8); break; }
  }
}
// Operands at the boundaries of the FPSR flags. Three trials in eight replace every vector register: by doubles, by singles, or by integer lanes of one size.
// The floating-point numbers are (1 + f) * 2^e whose fractions come from a short list (few bits, so that products, quotients and roots are often exact; all ones; one unit
// above 1) or are random, and whose exponents come from one list for the whole trial. The lists are chosen so that sums, differences and doubles of two exponents land on the
// overflow threshold, on the smallest normal number and on the smallest subnormal, in the format itself and in the conversions (double to single, to 32 and 64-bit integers).
// Zeros, infinities, quiet and signaling NaNs and squares of integers are mixed in. The integer lanes hold the ends of the signed and unsigned ranges and their neighbours, so
// that saturating instructions reach QC from both sides (the most negative number times itself is the only product that saturates SQDMULH).
static const int kEdgeLists = 9, kEdgeLen = 6;
static const int16_t kEdgeExpD[kEdgeLists][kEdgeLen] = {
  {-511, -512, -510, -513, -511, -512}, {511, 512, 513, 510, 511, 512}, {-511, 511, -512, 512, -510, 510}, {1023, 970, 969, 1022, 971, 1023}, {-1022, -1023, -1074, -1021, -1073, -1022},
  {0, 1, -1, -52, -53, 52}, {-126, -127, -149, -150, 127, 128}, {31, 32, 63, 64, 30, 62}, {-511, -512, -1022, -1023, -1021, -1074}};
static const int16_t kEdgeExpF[kEdgeLists][kEdgeLen] = {
  {-63, -64, -62, -65, -63, -64}, {63, 64, 65, 62, 63, 64}, {-63, 63, -64, 64, -62, 62}, {127, 103, 102, 126, 104, 127}, {-126, -127, -149, -125, -148, -126},
  {0, 1, -1, -23, -24, 23}, {31, 32, 63, 64, 30, 62}, {-12, -11, 12, 11, 0, 1}, {-63, -64, -126, -127, -125, -149}};
static uint64_t gen_fp_edge(bool dbl, int list) {
  static const uint64_t frD[] = {0, 0, 1, 1ULL << 51, 1ULL << 50, 1ULL << 49, (1ULL << 52) - 1, 1ULL << 29, 1ULL << 28, 1ULL << 26, 1ULL << 25, ((1ULL << 24) - 1) << 28};
  static const uint32_t frF[] = {0, 0, 1, 1u << 22, 1u << 21, 1u << 20, (1u << 23) - 1, 1u << 12, 1u << 11, 3u << 21};
  const uint64_t r = trnd();
  const unsigned fb = dbl ? 52 : 23, bias = dbl ? 1023 : 127, kind = r & 31;
  const uint64_t sign = ((r >> 5) & 3) ? 0 : 1ULL << (dbl ? 63 : 31), emax = dbl ? 0x7ffULL : 0xffULL, fmask = (1ULL << fb) - 1;
  if (kind == 0) return sign;                                                // zero
  if (kind == 1) return sign | emax << fb;                                   // infinity
  if (kind == 2) return sign | emax << fb | 1ULL << (fb - 1) | ((r >> 8) & 0xfff);   // quiet NaN
  if (kind == 3) return sign | emax << fb | (((r >> 8) & 0xfff) + 1);        // signaling NaN
  if (kind == 4) {                                                           // the square of an integer, times a power of 4: its root is exact
    const uint64_t k = ((r >> 8) % (dbl ? 1ULL << 26 : 1ULL << 12)) + 1;
    if (dbl) { double d = (double) (k * k); uint64_t u; memcpy(&u, &d, 8); return u + ((uint64_t) ((r >> 40) & 15) << 53); }
    float f = (float) (k * k); uint32_t u; memcpy(&u, &f, 4); return u + ((uint32_t) ((r >> 40) & 15) << 24);
  }
  const uint64_t f = (kind & 3) == 3 ? trnd() & fmask : dbl ? frD[(r >> 8) % (sizeof frD / sizeof *frD)] : frF[(r >> 8) % (sizeof frF / sizeof *frF)];
  const int e = (dbl ? kEdgeExpD : kEdgeExpF)[list][(r >> 16) % kEdgeLen], emin = 1 - (int) bias;
  if (e >= emin) return sign | (uint64_t) (e + (int) bias) << fb | f;
  return sign | ((1ULL << fb | f) >> (emin - e));                            // subnormal: the low bits of the fraction fall off
}
static void gen_fp_edge_regs(Ctx *ctx, bool dbl) {
  const int list = (int) (trnd() % kEdgeLists);
  for (int i = 0; i < 32; i++) {
    if (dbl) for (int l = 0; l < 2; l++) { const uint64_t u = gen_fp_edge(true, list); memcpy(ctx->v[i] + 8 * l, &u, 8); }
    else for (int l = 0; l < 4; l++) { const uint32_t u = (uint32_t) gen_fp_edge(false, list); memcpy(ctx->v[i] + 4 * l, &u, 4); }
  }
}
static void gen_int_edge_regs(Ctx *ctx) {
  const unsigned eb = 1u << (trnd() & 3), bits = 8 * eb;   // bytes per lane
  const uint64_t ones = bits == 64 ? ~0ULL : (1ULL << bits) - 1, min = 1ULL << (bits - 1);
  for (int i = 0; i < 32; i++)
    for (unsigned l = 0; l < 16 / eb; l++) {
      const uint64_t r = trnd();
      const uint64_t pick[8] = {min, min, min - 1, ones, 1, min + 1, min >> 1, (r >> 8) & ones};
      uint64_t v = pick[r & 7];
      if (!((r >> 3) & 15)) v = (r >> 8) % (bits + 2);   // a shift amount around the lane size
      memcpy(ctx->v[i] + l * eb, &v, eb);
    }
}
// the part of the scratch region outside the core: a fixed pattern for the whole run (a function of nothing but this constant)
static void fill_outer(uint8_t *snap) {
  trng = 0x6f75746572736e70ULL;
  for (size_t i = 0; i < kReg; i += 8) { uint64_t v = trnd(); memcpy(snap + i, &v, 8); }
}
// Fixed NaN trials (t >= kNanT): v1, v2, v3 (operand registers n, m, a of the corpus line kind "nan", gen.ts) get every combination of the patterns below, in float lanes (k even)
// or double lanes (k odd). Combination k >> 1: operand r takes pattern (k >> 1) / kNanN^r % kNanN. Lane l of a vector register takes pattern + l. A pure function of k.
static const int kNanT = 1000000, kNanN = 10;
static const uint32_t kNanF[kNanN] = {0x7fc00000u, 0xffc01234u, 0x7f800001u, 0xffbfffffu, 0x3fc00000u, 0x00000000u, 0x7f800000u, 0xff800000u, 0x7fa5a5a5u, 0xbf800000u};
static const uint64_t kNanD[kNanN] = {0x7ff8000000000000ULL, 0xfff8000000001234ULL, 0x7ff0000000000001ULL, 0xfff7ffffffffffffULL, 0x3ff8000000000000ULL, 0ULL, 0x7ff0000000000000ULL, 0xfff0000000000000ULL, 0x7ff4a5a5a5a5a5a5ULL, 0xbff0000000000000ULL};
static inline int nan_count(int arity) { int n = 2; for (int i = 0; i < arity; i++) n *= kNanN; return n; }
static void nan_overlay(Ctx *ctx, int k) {
  int c = k >> 1;
  for (int r = 1; r <= 3; r++, c /= kNanN) {
    const int idx = c % kNanN;
    if (k & 1) for (int l = 0; l < 2; l++) memcpy(ctx->v[r] + 8 * l, &kNanD[(idx + l) % kNanN], 8);
    else for (int l = 0; l < 4; l++) memcpy(ctx->v[r] + 4 * l, &kNanF[(idx + l) % kNanN], 4);
  }
}
// Half precision. A word reads half-precision floating-point operands when it is: a scalar instruction of type 11 (arithmetic, compares, conversions from a half; the
// conversions from an integer are included and lose nothing); an AdvSIMD instruction of the half-precision three-same and two-register groups, a pairwise or
// across-lanes reduction of halves, a fixed-point conversion with 16-bit lanes, or FMLA, FMLS, FMUL, FMULX by a half element; FMLAL and FMLSL (FEAT_FHM), whose
// operands are halves; FCMLA and FCADD with half lanes; FCVTL from halves.
static inline bool half_operands(uint32_t w) {
  if ((w & 0x5e000000) == 0x1e000000) return ((w >> 22) & 3) == 3;
  if ((w & 0x80000000) || ((w & 0x10000000) && !(w & 0x40000000))) return false;   // not AdvSIMD: bit 28 is the scalar form, which has bit 30 set
  const unsigned size = (w >> 22) & 3, u = (w >> 29) & 1, scalar = (w >> 28) & 1;
  if ((w & 0x8f60c400) == 0x0e400400) return true;                                  // three registers of the same type, half
  if ((w & 0x8f7e0c00) == 0x0e780800) return true;                                  // two-register miscellaneous, half
  if ((w & 0x8f7e0c00) == 0x0e300800 && !u) { const unsigned op = (w >> 12) & 31; return op == 0x0c || op == 0x0d || op == 0x0f; }   // FMAXNMV/FMAXV and the scalar pairwise FMAXNMP, FADDP, FMAXP (bit 23: the minimum)
  if ((w & 0x8f800400) == 0x0f000400) { const unsigned immh = (w >> 19) & 15, op = (w >> 11) & 31; return (immh >> 1) == 1 && (op == 0x1c || op == 0x1f); }   // SCVTF, UCVTF, FCVTZS, FCVTZU with fraction bits, 16-bit lanes
  if ((w & 0x8f000400) == 0x0f000000) {                                             // by element
    const unsigned op = (w >> 12) & 15;
    if (size == 0) return op == 1 || op == 5 || op == 9;                            // FMLA, FMLS, FMUL, FMULX
    if (size == 2 && !scalar) return u ? (op == 8 || op == 12) : (op == 0 || op == 4);   // FMLAL, FMLSL and their second halves
    if (size == 1 && !scalar && u) return (op & 9) == 1;                            // FCMLA
    return false;
  }
  if (scalar) return false;
  if ((w & 0xbffffc00) == 0x0e217800) return true;                                  // FCVTL, FCVTL2 from halves
  if ((w & 0xbf60fc00) == 0x0e20ec00 || (w & 0xbf60fc00) == 0x2e20cc00) return true;   // FMLAL, FMLSL and their second halves
  if (size == 1 && ((w & 0xbf20e400) == 0x2e00c400 || (w & 0xbf20ec00) == 0x2e00e400)) return true;   // FCMLA, FCADD
  return false;
}
// One half at the boundaries of the flags, in the manner of gen_fp_edge: (1 + f) * 2^e with f from a short list (few bits, all ones, one unit above 1) or random, and e from
// one list for the whole trial, chosen so that sums, products, quotients and fused sums land on the overflow threshold (2^16), on the smallest normal number (2^-14), on the
// smallest subnormal (2^-24) and on the rounding boundaries of the conversions to an integer. Zeros, infinities, quiet and signalling NaNs with payloads, the largest and the
// smallest normal number, the largest and the smallest subnormal, squares, and the halves of odd integers (ties of the conversions and of FRINT) are mixed in.
static const int kEdgeListsH = 8;
static const int8_t kEdgeExpH[kEdgeListsH][kEdgeLen] = {
  {7, 8, 9, 6, 7, 8}, {-7, -8, -6, -9, -7, -8}, {-12, -13, -11, -14, -12, -10}, {15, 5, 4, 14, 3, 15}, {-14, -15, -24, -13, -23, -14},
  {0, 1, -1, -10, -11, 10}, {15, 14, 9, 10, 0, -1}, {-7, 8, -15, 15, -24, 0}};
static uint16_t gen_half_edge(int list) {
  static const uint16_t fr[] = {0, 0, 1, 1u << 9, 1u << 8, 3u << 8, (1u << 10) - 1, 1u << 5, 1u << 4, (1u << 10) - 2};
  static const uint16_t fixed[] = {0x7bff, 0x0400, 0x03ff, 0x0001, 0x3c00, 0x3c01, 0x3bff, 0x0002, 0x0401, 0x7800};
  const uint64_t r = trnd();
  const unsigned kind = r & 31;
  const uint16_t sign = ((r >> 5) & 3) ? 0 : 0x8000;
  if (kind == 0) return sign;                                                // zero
  if (kind == 1) return sign | 0x7c00;                                       // infinity
  if (kind == 2) return sign | 0x7e00 | ((r >> 8) & 0x1ff);                  // quiet NaN
  if (kind == 3) return sign | 0x7c00 | (((r >> 8) % 0x1ff) + 1);            // signalling NaN
  if (kind == 4) {                                                           // the square of an integer, times a power of 4: its root is exact
    const unsigned k = (unsigned) ((r >> 8) % 45) + 1, q = k * k;
    int e = 0; while ((q >> e) > 1) e++;
    const int scale = 2 * ((int) ((r >> 40) % 12) - 9);                      // 2^-18 to 2^4
    const int ex = e + scale;
    if (ex < -14) return (uint16_t) (ex >= -24 ? (q << 10 >> e) >> (-14 - ex) : 1);
    return (uint16_t) ((ex + 15) << 10 | ((q << 10 >> e) & 0x3ff));
  }
  if (kind == 5 || kind == 6) return sign | fixed[(r >> 8) % (sizeof fixed / sizeof *fixed)];
  if (kind == 7) {                                                           // k + 1/2 for a small integer k
    const unsigned k2 = 2 * (unsigned) ((r >> 8) % 512) + 1;                 // the odd integer 2k + 1, below 2^10
    int e = 0; while ((k2 >> e) > 1) e++;
    return sign | (uint16_t) ((e + 14) << 10 | ((k2 << 10 >> e) & 0x3ff));
  }
  const uint16_t f = (kind & 3) == 3 ? (uint16_t) (trnd() & 0x3ff) : fr[(r >> 8) % (sizeof fr / sizeof *fr)];
  const int e = kEdgeExpH[list][(r >> 16) % kEdgeLen];
  if (e >= -14) return sign | (uint16_t) ((e + 15) << 10) | f;
  return sign | (uint16_t) ((0x400u | f) >> (-14 - e));                      // subnormal: the low bits of the fraction fall off
}
static const uint16_t kNanH[kNanN] = {0x7e00, 0xfe12, 0x7c01, 0xfdff, 0x3e00, 0x0000, 0x7c00, 0xfc00, 0x7d5a, 0xbc00};
// The trial number of the last gen_trial: half_overlay runs after it and needs to know a NaN trial.
static int g_trial_t;
// A NaN trial: the NaN combination of nan_overlay in half lanes (both parities of k give the same halves). Else three trials in eight replace every vector register by
// half edges. Drawn after everything gen_trial draws, so the rest of the trial is that of a single or double form.
static void half_overlay(Ctx *ctx) {
  if (g_trial_t >= kNanT) {
    int c = (g_trial_t - kNanT) >> 1;
    for (int r = 1; r <= 3; r++, c /= kNanN)
      for (int l = 0; l < 8; l++) memcpy(ctx->v[r] + 2 * l, &kNanH[(c % kNanN + l) % kNanN], 2);
    return;
  }
  const uint64_t r = trnd();
  if ((r & 7) >= (fpcr_trial(g_trial_t) ? 6 : 3)) return;
  const int list = (int) ((r >> 8) % kEdgeListsH);
  for (int i = 0; i < 32; i++)
    for (int l = 0; l < 8; l++) { const uint16_t u = gen_half_edge(list); memcpy(ctx->v[i] + 2 * l, &u, 2); }
}
// registers, flags, vector registers into *ctx; the core of snap (kReg bytes, outer part already filled) for this trial
static void gen_trial(Ctx *ctx, uint8_t *snap, uint64_t seed, const uint64_t *inputs, size_t nin, int t, uint32_t single_word) {
  const uint32_t fpcr_bits = (t & kNoFz16) ? (kFpcrBits & ~(1u << 19)) : kFpcrBits;
  t &= ~kNoFz16;
  trng = seed ? seed : 1;
  g_trial_t = t;
  for (int i = 0; i < 8; i++) trnd();
  memset(ctx, 0, sizeof *ctx);
  for (int i = 0; i < 31; i++) ctx->x[i] = gen_gpr();
  if (nin) { size_t k = ((size_t) t * 3) % nin; for (int j = 0; j < 3; j++) ctx->x[j] = inputs[(k + j) % nin]; }
  ctx->x[18] = 0;
  ctx->sp = (kScr + kWinLo + (trnd() % kWinSz)) & ~15ULL;
  ctx->nzcv = (trnd() & 0xf) << 28;
  for (int i = 0; i < 32; i++) gen_vreg(ctx->v[i]);
  for (size_t i = 0; i < kCore; i += 8) { uint64_t r = trnd(); memcpy(snap + kCoreLo + i, &r, 8); }
  if (trnd() & 1) for (size_t i = 0; i < kCore; i += 16) if (trnd() & 1) memset(snap + kCoreLo + i, (int) trnd(), 16);
  // drawn last, so that the registers and the memory above do not depend on them
  const uint64_t fp = trnd();
  if (fpcr_trial(t)) {
    if ((fp & 7) < 6) gen_fp_edge_regs(ctx, fp & 1);
    ctx->fpcr = kFpcr[(t - kFpcrT) % kFpcrN] & fpcr_bits;
  } else {
    if ((fp & 7) < 2) gen_fp_edge_regs(ctx, fp & 1);
    if ((fp & 7) == 2) gen_int_edge_regs(ctx);
  }
  if (fp & 8) ctx->fpsr = (uint32_t) (fp >> 8) & 0x0800009f;   // half of the trials start with some of the sticky bits set (QC, IDC, IXC, UFC, OFC, DZC, IOC), the others from 0
  if (t >= kNanT && !fpcr_trial(t)) nan_overlay(ctx, t - kNanT);
  if (!nin && !(t & 1) && (single_word & 0x3b200c00) == 0x38200800) {
    const unsigned rn = (single_word >> 5) & 31, rm = (single_word >> 16) & 31;
    if (rn != 31) ctx->x[rn] = ctx->sp;
    if (rm != 31) ctx->x[rm] = (t & 2) ? 8 : -8;
  }
  if (single_word) trial_fixup(ctx, single_word, fpcr_bits);
}
