// The fast paths of the single and double precision kernel (crates/core/src/fp.rs) against the kernel itself. A fast path is never taken under FPCR.AHP, which no single
// or double precision operation reads, so the same instruction with that bit set is computed by the general kernel: both runs must leave the same registers, the same
// NZCV and the same FPSR, for every operand, from every FPSR, and under the controls a fast path does run with (FZ, DN, FZ16), which change the result of an operand
// or a result outside its class only. The operands are the edges of the fast paths (results that round up into the next exponent,
// into infinity or into the smallest normal number, exact ties, exact against inexact results, alignments that fall off a word) and pseudo-random ones around them.
// The pinned rows are what an AArch64 CPU gives: they hold the kernel, and the rounding modes that must leave the fast path, together with FZ and DN, to the architecture.
// Operands are bit patterns: nothing here computes with a host float.
#include <inttypes.h>
#include <stdio.h>
#include "../core_fixture.h"

static const uint32_t kRP = 1u << 22, kRM = 2u << 22, kRZ = 3u << 22, kFZ = 1u << 24, kDN = 1u << 25, kAHP = 1u << 26, kFZ16 = 1u << 19;

// The forms, with v0 or x0 the destination, v1, v2 and v3 the sources (v0 the accumulator of FMLA) and x1 the integer source.
static const uint32_t FADD_D = 0x1e622820, FSUB_D = 0x1e623820, FMUL_D = 0x1e620820, FDIV_D = 0x1e621820, FADD_S = 0x1e222820, FSUB_S = 0x1e223820, FMUL_S = 0x1e220820,
  FDIV_S = 0x1e221820, FMADD_D = 0x1f420c20, FMSUB_D = 0x1f428c20, FNMADD_D = 0x1f620c20, FNMSUB_D = 0x1f628c20, FMADD_S = 0x1f020c20, FMSUB_S = 0x1f028c20,
  FNMADD_S = 0x1f220c20, FNMSUB_S = 0x1f228c20, FCMP_D = 0x1e622020, FCMPE_D = 0x1e622030, FCMP0_D = 0x1e602028, FCMP_S = 0x1e222020, FCMPE_S = 0x1e222030,
  FCMP0_S = 0x1e202028, FSQRT_D = 0x1e61c020, FSQRT_S = 0x1e21c020, FCVT_DS = 0x1e624020, FCVT_SD = 0x1e22c020, SCVTF_DX = 0x9e620020, UCVTF_DX = 0x9e630020,
  SCVTF_SX = 0x9e220020, UCVTF_SX = 0x9e230020, SCVTF_DW = 0x1e620020, UCVTF_DW = 0x1e630020, SCVTF_SW = 0x1e220020, UCVTF_SW = 0x1e230020, SCVTF_DX_1 = 0x9e42fc20,
  SCVTF_DX_32 = 0x9e428020, UCVTF_SX_64 = 0x9e030020, SCVTF_SW_7 = 0x1e02e420, FCVTZS_XD = 0x9e780020, FCVTZU_XD = 0x9e790020, FCVTZS_WD = 0x1e780020,
  FCVTZU_WD = 0x1e790020, FCVTZS_XS = 0x9e380020, FCVTZU_XS = 0x9e390020, FCVTZS_WS = 0x1e380020, FCVTZU_WS = 0x1e390020, FCVTNS_XD = 0x9e600020, FCVTAS_XD = 0x9e640020,
  FCVTPS_XD = 0x9e680020, FCVTMS_XD = 0x9e700020, FCVTNU_WS = 0x1e210020, FCVTAU_WD = 0x1e650020, FCVTZS_XD_32 = 0x9e588020, FCVTZU_WS_9 = 0x1e19dc20,
  FCVTZS_XS_64 = 0x9e180020, VFADD_D = 0x4e62d420, VFSUB_D = 0x4ee2d420, VFMUL_D = 0x6e62dc20, VFDIV_D = 0x6e62fc20, VFMLA_D = 0x4e62cc20, VFMLS_D = 0x4ee2cc20,
  VFADD_S = 0x4e22d420, VFSUB_S = 0x4ea2d420, VFMUL_S = 0x6e22dc20, VFDIV_S = 0x6e22fc20, VFMLA_S = 0x4e22cc20, FCVTN = 0x0e616820, FCVTL = 0x0e617820,
  FADDP_D = 0x6e62d420, FABD_D = 0x7ee2d420, FMULX_D = 0x5e62dc20;

// ---- the pinned rows ----

struct Pin { uint32_t fpcr, word; uint64_t a, b, c, x, want, fpsr; };
static const Pin kPinned[] = {
  {0, FDIV_D, 0x3ff0000000000000, 0x4008000000000000, 0, 0, 0x3fd5555555555555, 0x10},   // 1 / 3
  {kRP, FDIV_D, 0x3ff0000000000000, 0x4008000000000000, 0, 0, 0x3fd5555555555556, 0x10},
  {kRM, FDIV_D, 0x3ff0000000000000, 0x4008000000000000, 0, 0, 0x3fd5555555555555, 0x10},
  {kRZ, FDIV_D, 0x3ff0000000000000, 0x4008000000000000, 0, 0, 0x3fd5555555555555, 0x10},
  {kFZ, FDIV_D, 0x3ff0000000000000, 0x4008000000000000, 0, 0, 0x3fd5555555555555, 0x10},
  {kDN, FDIV_D, 0x3ff0000000000000, 0x4008000000000000, 0, 0, 0x3fd5555555555555, 0x10},
  {0, FMUL_D, 0x3ff199999999999a, 0x3ff199999999999a, 0, 0, 0x3ff35c28f5c28f5d, 0x10},   // 1.1 * 1.1
  {kRP, FMUL_D, 0x3ff199999999999a, 0x3ff199999999999a, 0, 0, 0x3ff35c28f5c28f5e, 0x10},
  {kRM, FMUL_D, 0x3ff199999999999a, 0x3ff199999999999a, 0, 0, 0x3ff35c28f5c28f5d, 0x10},
  {kRZ, FMUL_D, 0x3ff199999999999a, 0x3ff199999999999a, 0, 0, 0x3ff35c28f5c28f5d, 0x10},
  {kFZ, FMUL_D, 0x3ff199999999999a, 0x3ff199999999999a, 0, 0, 0x3ff35c28f5c28f5d, 0x10},
  {kDN, FMUL_D, 0x3ff199999999999a, 0x3ff199999999999a, 0, 0, 0x3ff35c28f5c28f5d, 0x10},
  {0, FADD_D, 0x3ff0000000000000, 0x3ca0000000000001, 0, 0, 0x3ff0000000000001, 0x10},   // 1 + a little more than half its last place
  {kRP, FADD_D, 0x3ff0000000000000, 0x3ca0000000000001, 0, 0, 0x3ff0000000000001, 0x10},
  {kRM, FADD_D, 0x3ff0000000000000, 0x3ca0000000000001, 0, 0, 0x3ff0000000000000, 0x10},
  {kRZ, FADD_D, 0x3ff0000000000000, 0x3ca0000000000001, 0, 0, 0x3ff0000000000000, 0x10},
  {kFZ, FADD_D, 0x3ff0000000000000, 0x3ca0000000000001, 0, 0, 0x3ff0000000000001, 0x10},
  {kDN, FADD_D, 0x3ff0000000000000, 0x3ca0000000000001, 0, 0, 0x3ff0000000000001, 0x10},
  {0, FMADD_D, 0x3ff199999999999a, 0x3ff199999999999a, 0x3fd3333333333333, 0, 0x3ff828f5c28f5c2a, 0x10},   // 1.1 * 1.1 + 0.3
  {kRP, FMADD_D, 0x3ff199999999999a, 0x3ff199999999999a, 0x3fd3333333333333, 0, 0x3ff828f5c28f5c2a, 0x10},
  {kRM, FMADD_D, 0x3ff199999999999a, 0x3ff199999999999a, 0x3fd3333333333333, 0, 0x3ff828f5c28f5c29, 0x10},
  {kRZ, FMADD_D, 0x3ff199999999999a, 0x3ff199999999999a, 0x3fd3333333333333, 0, 0x3ff828f5c28f5c29, 0x10},
  {kFZ, FMADD_D, 0x3ff199999999999a, 0x3ff199999999999a, 0x3fd3333333333333, 0, 0x3ff828f5c28f5c2a, 0x10},
  {kDN, FMADD_D, 0x3ff199999999999a, 0x3ff199999999999a, 0x3fd3333333333333, 0, 0x3ff828f5c28f5c2a, 0x10},
  {0, FSQRT_D, 0x4000000000000000, 0, 0, 0, 0x3ff6a09e667f3bcd, 0x10},   // the root of 2
  {kRP, FSQRT_D, 0x4000000000000000, 0, 0, 0, 0x3ff6a09e667f3bcd, 0x10},
  {kRM, FSQRT_D, 0x4000000000000000, 0, 0, 0, 0x3ff6a09e667f3bcc, 0x10},
  {kRZ, FSQRT_D, 0x4000000000000000, 0, 0, 0, 0x3ff6a09e667f3bcc, 0x10},
  {kFZ, FSQRT_D, 0x4000000000000000, 0, 0, 0, 0x3ff6a09e667f3bcd, 0x10},
  {kDN, FSQRT_D, 0x4000000000000000, 0, 0, 0, 0x3ff6a09e667f3bcd, 0x10},
  {0, SCVTF_DX, 0, 0, 0, 0x20000000000001, 0x4340000000000000, 0x10},   // 2^53 + 1
  {kRP, SCVTF_DX, 0, 0, 0, 0x20000000000001, 0x4340000000000001, 0x10},
  {kRM, SCVTF_DX, 0, 0, 0, 0x20000000000001, 0x4340000000000000, 0x10},
  {kRZ, SCVTF_DX, 0, 0, 0, 0x20000000000001, 0x4340000000000000, 0x10},
  {kFZ, SCVTF_DX, 0, 0, 0, 0x20000000000001, 0x4340000000000000, 0x10},
  {kDN, SCVTF_DX, 0, 0, 0, 0x20000000000001, 0x4340000000000000, 0x10},
  {0, UCVTF_DX, 0, 0, 0, 0xffffffffffffffff, 0x43f0000000000000, 0x10},   // 2^64 - 1
  {kRP, UCVTF_DX, 0, 0, 0, 0xffffffffffffffff, 0x43f0000000000000, 0x10},
  {kRM, UCVTF_DX, 0, 0, 0, 0xffffffffffffffff, 0x43efffffffffffff, 0x10},
  {kRZ, UCVTF_DX, 0, 0, 0, 0xffffffffffffffff, 0x43efffffffffffff, 0x10},
  {kFZ, UCVTF_DX, 0, 0, 0, 0xffffffffffffffff, 0x43f0000000000000, 0x10},
  {kDN, UCVTF_DX, 0, 0, 0, 0xffffffffffffffff, 0x43f0000000000000, 0x10},
  {0, SCVTF_SX, 0, 0, 0, 0xfffffffffeffffff, 0xcb800000, 0x10},   // -(2^24 + 1)
  {kRP, SCVTF_SX, 0, 0, 0, 0xfffffffffeffffff, 0xcb800000, 0x10},
  {kRM, SCVTF_SX, 0, 0, 0, 0xfffffffffeffffff, 0xcb800001, 0x10},
  {kRZ, SCVTF_SX, 0, 0, 0, 0xfffffffffeffffff, 0xcb800000, 0x10},
  {kFZ, SCVTF_SX, 0, 0, 0, 0xfffffffffeffffff, 0xcb800000, 0x10},
  {kDN, SCVTF_SX, 0, 0, 0, 0xfffffffffeffffff, 0xcb800000, 0x10},
  {0, FCVT_DS, 0x3ff199999999999a, 0, 0, 0, 0x3f8ccccd, 0x10},   // 1.1 as a single
  {kRP, FCVT_DS, 0x3ff199999999999a, 0, 0, 0, 0x3f8ccccd, 0x10},
  {kRM, FCVT_DS, 0x3ff199999999999a, 0, 0, 0, 0x3f8ccccc, 0x10},
  {kRZ, FCVT_DS, 0x3ff199999999999a, 0, 0, 0, 0x3f8ccccc, 0x10},
  {kFZ, FCVT_DS, 0x3ff199999999999a, 0, 0, 0, 0x3f8ccccd, 0x10},
  {kDN, FCVT_DS, 0x3ff199999999999a, 0, 0, 0, 0x3f8ccccd, 0x10},
  {0, FDIV_S, 0x3f800000, 0x40400000, 0, 0, 0x3eaaaaab, 0x10},   // 1 / 3
  {kRP, FDIV_S, 0x3f800000, 0x40400000, 0, 0, 0x3eaaaaab, 0x10},
  {kRM, FDIV_S, 0x3f800000, 0x40400000, 0, 0, 0x3eaaaaaa, 0x10},
  {kRZ, FDIV_S, 0x3f800000, 0x40400000, 0, 0, 0x3eaaaaaa, 0x10},
  {kFZ, FDIV_S, 0x3f800000, 0x40400000, 0, 0, 0x3eaaaaab, 0x10},
  {kDN, FDIV_S, 0x3f800000, 0x40400000, 0, 0, 0x3eaaaaab, 0x10},
  {0, FMUL_S, 0x3f8ccccd, 0x3f8ccccd, 0, 0, 0x3f9ae148, 0x10},   // 1.1 * 1.1
  {kRP, FMUL_S, 0x3f8ccccd, 0x3f8ccccd, 0, 0, 0x3f9ae149, 0x10},
  {kRM, FMUL_S, 0x3f8ccccd, 0x3f8ccccd, 0, 0, 0x3f9ae148, 0x10},
  {kRZ, FMUL_S, 0x3f8ccccd, 0x3f8ccccd, 0, 0, 0x3f9ae148, 0x10},
  {kFZ, FMUL_S, 0x3f8ccccd, 0x3f8ccccd, 0, 0, 0x3f9ae148, 0x10},
  {kDN, FMUL_S, 0x3f8ccccd, 0x3f8ccccd, 0, 0, 0x3f9ae148, 0x10},
  {0, FMADD_S, 0x3f8ccccd, 0x3f8ccccd, 0x3e99999a, 0, 0x3fc147af, 0x10},   // 1.1 * 1.1 + 0.3
  {kRP, FMADD_S, 0x3f8ccccd, 0x3f8ccccd, 0x3e99999a, 0, 0x3fc147af, 0x10},
  {kRM, FMADD_S, 0x3f8ccccd, 0x3f8ccccd, 0x3e99999a, 0, 0x3fc147ae, 0x10},
  {kRZ, FMADD_S, 0x3f8ccccd, 0x3f8ccccd, 0x3e99999a, 0, 0x3fc147ae, 0x10},
  {kFZ, FMADD_S, 0x3f8ccccd, 0x3f8ccccd, 0x3e99999a, 0, 0x3fc147af, 0x10},
  {kDN, FMADD_S, 0x3f8ccccd, 0x3f8ccccd, 0x3e99999a, 0, 0x3fc147af, 0x10},
  {0, FSQRT_S, 0x40000000, 0, 0, 0, 0x3fb504f3, 0x10},   // the root of 2
  {kRP, FSQRT_S, 0x40000000, 0, 0, 0, 0x3fb504f4, 0x10},
  {kRM, FSQRT_S, 0x40000000, 0, 0, 0, 0x3fb504f3, 0x10},
  {kRZ, FSQRT_S, 0x40000000, 0, 0, 0, 0x3fb504f3, 0x10},
  {kFZ, FSQRT_S, 0x40000000, 0, 0, 0, 0x3fb504f3, 0x10},
  {kDN, FSQRT_S, 0x40000000, 0, 0, 0, 0x3fb504f3, 0x10},
  {0, FADD_D, 0x3fefffffffffffff, 0x3c90000000000000, 0, 0, 0x3ff0000000000000, 0x10},   // a tie that carries into the next exponent
  {0, FADD_D, 0x3ff0000000000000, 0x3ca0000000000000, 0, 0, 0x3ff0000000000000, 0x10},   // a tie that stays, on the even side
  {0, FADD_D, 0x3ff0000000000001, 0x3ca0000000000000, 0, 0, 0x3ff0000000000002, 0x10},   // a tie that goes up, to the even side
  {0, FADD_D, 0x7fefffffffffffff, 0x7c90000000000000, 0, 0, 0x7ff0000000000000, 0x14},   // a tie that carries into infinity
  {0, FADD_D, 0x7fefffffffffffff, 0x7c8fffffffffffff, 0, 0, 0x7fefffffffffffff, 0x10},   // just under that tie: the largest finite number
  {0, FADD_D, 0x10000000000000, 0x8010000000000001, 0, 0, 0x8000000000000001, 0},   // a difference that is a denormal
  {0, FADD_D, 0x20000000000000, 0x801fffffffffffff, 0, 0, 0x1, 0},   // a difference that is the smallest denormal
  {0, FADD_D, 0x20000000000001, 0x8010000000000001, 0, 0, 0x10000000000001, 0},   // a difference that is the smallest normal
  {0, FADD_D, 0x3ff0000000000000, 0xbff0000000000000, 0, 0, 0, 0},   // an exact zero
  {0, FADD_D, 0x4340000000000000, 0x3ff0000000000000, 0, 0, 0x4340000000000000, 0x10},   // 2^53 + 1: a tie 53 places down
  {0, FADD_D, 0x4340000000000001, 0x3ff0000000000000, 0, 0, 0x4340000000000002, 0x10},
  {0, FADD_D, 0x43f0000000000000, 0xbff0000000000000, 0, 0, 0x43f0000000000000, 0x10},   // 2^64 - 1: the small term falls off the word
  {0, FADD_D, 0x4400000000000000, 0xbff0000000000000, 0, 0, 0x4400000000000000, 0x10},   // 2^65 - 1
  {0, FMUL_D, 0x10000000000000, 0x3fefffffffffffff, 0, 0, 0x10000000000000, 0x18},   // just under the smallest normal: rounds up into it, tiny before the rounding
  {0, FMUL_D, 0x10000000000000, 0x3fe0000000000000, 0, 0, 0x8000000000000, 0},   // an exact denormal
  {0, FMUL_D, 0x1fffffffffffff, 0x3fe0000000000001, 0, 0, 0x10000000000000, 0x10},
  {0, FMUL_D, 0x7fefffffffffffff, 0x3ff0000000000001, 0, 0, 0x7ff0000000000000, 0x14},   // over the largest finite number
  {0, FMUL_D, 0x5fefffffffffffff, 0x5fefffffffffffff, 0, 0, 0x7feffffffffffffe, 0x10},   // the largest product that stays finite
  {0, FMUL_D, 0x5ff0000000000000, 0x5ff0000000000000, 0, 0, 0x7ff0000000000000, 0x14},   // 2^1024
  {0, FMUL_D, 0x3fffffffffffffff, 0x3fffffffffffffff, 0, 0, 0x400ffffffffffffe, 0x10},   // (2 - ulp)^2
  {0, FMUL_D, 0x3ff0000000000001, 0x3fefffffffffffff, 0, 0, 0x3ff0000000000000, 0x10},
  {0, FDIV_D, 0x10000000000000, 0x4000000000000000, 0, 0, 0x8000000000000, 0},   // an exact denormal quotient
  {0, FDIV_D, 0x10000000000000, 0x3ff0000000000001, 0, 0, 0xfffffffffffff, 0x18},   // a quotient just under the smallest normal
  {0, FDIV_D, 0x7fefffffffffffff, 0x3fefffffffffffff, 0, 0, 0x7ff0000000000000, 0x14},   // a quotient over the largest finite number
  {0, FDIV_D, 0x7fefffffffffffff, 0x3ff0000000000000, 0, 0, 0x7fefffffffffffff, 0},
  {0, FDIV_D, 0x3ff0000000000000, 0x3fefffffffffffff, 0, 0, 0x3ff0000000000001, 0x10},   // 1 / (1 - ulp)
  {0, FDIV_D, 0x3fefffffffffffff, 0x3ff0000000000001, 0, 0, 0x3feffffffffffffd, 0x10},
  {0, FDIV_D, 0x4022000000000000, 0x4008000000000000, 0, 0, 0x4008000000000000, 0},   // 9 / 3, exact
  {0, FMADD_D, 0x4008000000000000, 0x4014000000000000, 0x401c000000000000, 0, 0x4036000000000000, 0},   // 3 * 5 + 7, exact
  {0, FMADD_D, 0x3ff0000000000001, 0x3ff0000000000001, 0xbff0000000000002, 0, 0x3970000000000000, 0},   // (1 + ulp)^2 - (1 + 2 ulp): the low word of the product alone
  {0, FMADD_D, 0x3ff0000000000001, 0x3fefffffffffffff, 0xbff0000000000000, 0, 0x3c9ffffffffffffe, 0},
  {0, FMADD_D, 0x3ff0000000000000, 0x3ff0000000000000, 0xbff0000000000000, 0, 0, 0},   // an exact zero
  {0, FMADD_D, 0x7fefffffffffffff, 0x3ff0000000000000, 0x7c90000000000000, 0, 0x7ff0000000000000, 0x14},   // a tie that carries into infinity
  {0, FMADD_D, 0x5fefffffffffffff, 0x5ff0000000000001, 0xffefffffffffffff, 0, 0x7cafffffffffffff, 0},   // a product over the range that the addend brings back
  {0, FMADD_D, 0x10000000000000, 0x3fe0000000000000, 0x10000000000000, 0, 0x18000000000000, 0},   // a tiny product, a normal sum
  {0, FMADD_D, 0x3ff0000000000001, 0x3ff0000000000001, 0x10000000000000, 0, 0x3ff0000000000002, 0x10},   // an addend far below the product
  {0, FMADD_D, 0x3ff0000000000001, 0x3ff0000000000001, 0x4b00000000000000, 0, 0x4b00000000000000, 0x10},   // an addend far above the product
  {0, FMADD_D, 0x3ff0000000000000, 0x3ca0000000000000, 0x3ff0000000000000, 0, 0x3ff0000000000000, 0x10},   // a tie
  {0, FMADD_D, 0x3ff0000000000001, 0x3ca0000000000000, 0x3ff0000000000000, 0, 0x3ff0000000000001, 0x10},   // just over a tie, by the low word
  {0, FSQRT_D, 0x4010000000000000, 0, 0, 0, 0x4000000000000000, 0},   // the root of 4, exact
  {0, FSQRT_D, 0x10000000000000, 0, 0, 0, 0x2000000000000000, 0},
  {0, FSQRT_D, 0x7fefffffffffffff, 0, 0, 0, 0x5fefffffffffffff, 0x10},
  {0, FSQRT_D, 0x1, 0, 0, 0, 0x1e60000000000000, 0},
  {0, FCVT_DS, 0x47efffffffffffff, 0, 0, 0, 0x7f800000, 0x14},   // a double just under 2^128: rounds up, out of the singles
  {0, FCVT_DS, 0x47efffffe0000000, 0, 0, 0, 0x7f7fffff, 0},   // the largest single
  {0, FCVT_DS, 0x47effffff0000000, 0, 0, 0, 0x7f800000, 0x14},   // the tie above it
  {0, FCVT_DS, 0x380fffffffffffff, 0, 0, 0, 0x800000, 0x18},   // just under the smallest normal single
  {0, FCVT_DS, 0x3810000000000000, 0, 0, 0, 0x800000, 0},   // the smallest normal single
  {0, FCVT_DS, 0x3ff0000010000000, 0, 0, 0, 0x3f800000, 0x10},   // a tie, to even
  {0, FCVT_DS, 0x3ff0000030000000, 0, 0, 0, 0x3f800002, 0x10},   // a tie, up to even
  {0, FCVT_SD, 0x800000, 0, 0, 0, 0x3810000000000000, 0},
  {0, FCVT_SD, 0xff7fffff, 0, 0, 0, 0xc7efffffe0000000, 0},
  {0, FCVT_SD, 0x7fffff, 0, 0, 0, 0x380fffffc0000000, 0},   // a denormal single is a normal double
  {0, FADD_S, 0x3f7fffff, 0x33000000, 0, 0, 0x3f800000, 0x10},   // a tie that carries into the next exponent
  {0, FADD_S, 0x7f7fffff, 0x73000000, 0, 0, 0x7f800000, 0x14},   // a tie that carries into infinity
  {0, FADD_S, 0x5f800000, 0xbf800000, 0, 0, 0x5f800000, 0x10},   // 2^64 - 1: the small term falls off the word
  {0, FMUL_S, 0x800000, 0x3f7fffff, 0, 0, 0x800000, 0x18},   // just under the smallest normal
  {0, FMUL_S, 0x7f7fffff, 0x3f800001, 0, 0, 0x7f800000, 0x14},   // over the largest finite number
  {0, FDIV_S, 0x800000, 0x3f800001, 0, 0, 0x7fffff, 0x18},   // a quotient just under the smallest normal
  {0, FDIV_S, 0x7f7fffff, 0x3f7fffff, 0, 0, 0x7f800000, 0x14},   // a quotient over the largest finite number
  {0, FMADD_S, 0x3f800001, 0x3f800001, 0xbf800002, 0, 0x28800000, 0},   // (1 + ulp)^2 - (1 + 2 ulp)
  {0, FMADD_S, 0x7f7fffff, 0x3f800000, 0x73000000, 0, 0x7f800000, 0x14},   // a tie that carries into infinity
  {0, FMADD_S, 0x3f800001, 0x33000000, 0x3f800000, 0, 0x3f800000, 0x10},   // just over a tie
  {0, SCVTF_DX, 0, 0, 0, 0x7fffffffffffffff, 0x43e0000000000000, 0x10},   // 2^63 - 1 rounds up to 2^63
  {0, SCVTF_DX, 0, 0, 0, 0x8000000000000000, 0xc3e0000000000000, 0},
  {0, SCVTF_DX, 0, 0, 0, 0x20000000000003, 0x4340000000000002, 0x10},   // a tie, up to even
  {0, SCVTF_SX, 0, 0, 0, 0x7fffffffffffffff, 0x5f000000, 0x10},
  {0, FCVTZS_XD, 0x43dfffffffffffff, 0, 0, 0, 0x7ffffffffffffc00, 0},   // the largest double under 2^63
  {0, FCVTZS_XD, 0x43e0000000000000, 0, 0, 0, 0x7fffffffffffffff, 0x1},   // 2^63: saturates
  {0, FCVTZS_XD, 0xc3e0000000000000, 0, 0, 0, 0x8000000000000000, 0},   // -2^63: in range
  {0, FCVTZS_XD, 0xc3e0000000000001, 0, 0, 0, 0x8000000000000000, 0x1},
  {0, FCVTZS_XD, 0x3fefffffffffffff, 0, 0, 0, 0, 0x10},   // just under 1
  {0, FCVTZS_XD, 0x3bf0000000000000, 0, 0, 0, 0, 0x10},   // 2^-64
  {0, FCVTNS_XD, 0x3fe0000000000000, 0, 0, 0, 0, 0x10},   // 0.5: a tie, to 0
  {0, FCVTNS_XD, 0x3ff8000000000000, 0, 0, 0, 0x2, 0x10},   // 1.5: a tie, to 2
  {0, FCVTNS_XD, 0x43dfffffffffffff, 0, 0, 0, 0x7ffffffffffffc00, 0},
  {0, FCVTNS_XD, 0xbfe0000000000001, 0, 0, 0, 0xffffffffffffffff, 0x10},
  {0, FCVTZS_WS, 0x4effffff, 0, 0, 0, 0x7fffff80, 0},   // the largest single under 2^31
  {0, FCVTZS_WS, 0x4f000000, 0, 0, 0, 0x7fffffff, 0x1},   // 2^31: saturates
  {0, FCVTZS_WS, 0xcf000000, 0, 0, 0, 0x80000000, 0},   // -2^31: in range
};

TEST_CASE("test_fp_fast_pinned_results_of_hardware") {
  for (const Pin &p : kPinned) {
    Fx f; fx_new(&f);
    put(&f, kBase, p.word);
    memcpy(f.st->v[1], &p.a, 8); memcpy(f.st->v[2], &p.b, 8); memcpy(f.st->v[3], &p.c, 8);
    f.st->x[1] = p.x;
    f.st->fpcr = p.fpcr;
    run_words(&f, 1);
    CHECK_EQ(vlo(&f, 0) | f.st->x[0], p.want);   // the destination is v0 or x0, and the other one stays zero
    CHECK_EQ(f.st->fpsr, p.fpsr);
    fx_free(&f);
  }
}

// ---- fast path against kernel ----

// A cpu with a list of forms in its memory, one word each, so that a form runs without a new decode.
struct Rig { Fx f; int n; };
static void rig_new(Rig *r, const uint32_t *words, int n) {
  fx_new(&r->f);
  r->n = n;
  for (int k = 0; k < n; k++) put(&r->f, kBase + 4 * (uint64_t) k, words[k]);
}
struct In { uint64_t a[2], b[2], c[2], x; };
struct Out { uint64_t lo, hi, x, nzcv, fpsr; };
static Out rig_run(Rig *r, int k, uint32_t fpcr, uint32_t fpsr, const In &in) {
  armu_cpu_state *st = r->f.st;
  memcpy(st->v[1], in.a, 16); memcpy(st->v[2], in.b, 16); memcpy(st->v[3], in.c, 16); memcpy(st->v[0], in.c, 16);
  st->x[1] = in.x; st->x[0] = 0;
  st->fpcr = fpcr; st->fpsr = fpsr; st->pstate = 0;
  st->pc = kBase + 4 * (uint64_t) k;
  armu_cpu_run(r->f.c, 1, ARMU_RUN_EXACT, &r->f.ev);
  const Out o = {vlo(&r->f, 0), vhi(&r->f, 0), st->x[0], st->pstate, st->fpsr};
  return o;
}
static int g_shown;
// Form k on in, from the FPSR before, under the controls fpcr: as it is, then with AHP, which only the kernel runs with.
static void agree_under(Rig *r, int k, uint32_t fpcr, uint32_t before, const In &in) {
  const Out fast = rig_run(r, k, fpcr, before, in);
  const Out slow = rig_run(r, k, fpcr | kAHP, before, in);
  const int differ = fast.lo != slow.lo || fast.hi != slow.hi || fast.x != slow.x || fast.nzcv != slow.nzcv || fast.fpsr != slow.fpsr;
  if (differ && g_shown < 20) {
    g_shown++;
    printf("form %d fpcr %x a %016" PRIx64 " b %016" PRIx64 " c %016" PRIx64 " x %016" PRIx64 " fpsr %x: fast %016" PRIx64 " %016" PRIx64 " x %016" PRIx64 " nzcv %" PRIx64 " fpsr %" PRIx64
           ", kernel %016" PRIx64 " %016" PRIx64 " x %016" PRIx64 " nzcv %" PRIx64 " fpsr %" PRIx64 "\n",
           k, fpcr, in.a[0], in.b[0], in.c[0], in.x, before, fast.lo, fast.hi, fast.x, fast.nzcv, fast.fpsr, slow.lo, slow.hi, slow.x, slow.nzcv, slow.fpsr);
  }
  CHECK_EQ(differ, 0);
}
// Under no control, and under one of the controls that leave a fast path in place, in turn.
static void agree(Rig *r, int k, uint32_t before, const In &in) {
  static const uint32_t kKept[4] = {kFZ, kDN, kFZ16, kFZ | kDN | kFZ16};
  static uint32_t turn;
  agree_under(r, k, 0, before, in);
  agree_under(r, k, kKept[turn++ & 3], before, in);
}

static uint64_t g_seed;
static uint64_t rnd() { g_seed ^= g_seed << 13; g_seed ^= g_seed >> 7; g_seed ^= g_seed << 17; return g_seed; }
// The FPSR an operation starts from: none of the cumulative bits, every one, or some.
static uint32_t some_fpsr() { static const uint32_t k[4] = {0, 0x0800009f, 0x10, 0x01}; return k[rnd() & 3]; }

// A number of a format from its fields.
static uint64_t dbl(uint64_t sign, uint64_t exp, uint64_t frac) { return sign << 63 | exp << 52 | frac; }
static uint64_t sgl(uint64_t sign, uint64_t exp, uint64_t frac) { return sign << 31 | exp << 23 | frac; }

// The exponent fields at the edges: zero and denormal, the smallest normals, the largest, infinity and NaN, and around the bias the distances at which an alignment
// reaches the last place (the fraction bits), the end of the word (63, 64) and beyond, and the sums and differences that land on the smallest and the largest exponent.
static const uint64_t kExpD[] = {0, 1, 2, 3, 53, 54, 55, 958, 959, 969, 970, 971, 972, 1021, 1022, 1023, 1024, 1025, 1075, 1076, 1077, 1086, 1087, 2043, 2044, 2045, 2046, 2047};
static const uint64_t kExpS[] = {0, 1, 2, 3, 24, 25, 26, 62, 63, 64, 101, 102, 103, 104, 125, 126, 127, 128, 129, 150, 151, 152, 190, 191, 192, 251, 252, 253, 254, 255};
// The fractions: the ends, the halves (ties), one off them, alternating bits, a short one.
static const uint64_t kFracD[] = {0, 1, 2, 3, 0xfffffffffffff, 0xffffffffffffe, 0x8000000000000, 0x8000000000001, 0x7ffffffffffff, 0x5555555555555, 0xaaaaaaaaaaaaa, 0x4000000000000};
static const uint64_t kFracS[] = {0, 1, 2, 3, 0x7fffff, 0x7ffffe, 0x400000, 0x400001, 0x3fffff, 0x555555, 0x2aaaaa, 0x200000};
template <int N> static int count(const uint64_t (&)[N]) { return N; }

// Edge number k of a format, k below the count: every exponent with every fraction and both signs.
static int edges(bool d) { return 2 * (d ? count(kExpD) * count(kFracD) : count(kExpS) * count(kFracS)); }
static uint64_t edge(bool d, int k) {
  const int nf = d ? count(kFracD) : count(kFracS);
  const uint64_t s = (uint64_t) k & 1, e = (uint64_t) (k >> 1) / (uint64_t) nf, fr = (uint64_t) (k >> 1) % (uint64_t) nf;
  return d ? dbl(s, kExpD[e], kFracD[fr]) : sgl(s, kExpS[e], kFracS[fr]);
}
// A pseudo-random number of a format: any exponent near near (an exponent field), a fraction that is random, short, or all ones but its last places.
static uint64_t near_exp(bool d, uint64_t near, uint64_t spread) {
  const uint64_t top = d ? 2047 : 255, k = rnd();
  uint64_t e = (near + top + 1 + (k >> 8) % (2 * spread + 1) - spread) % (top + 1);
  uint64_t fr = rnd() & (d ? 0xfffffffffffffull : 0x7fffffull);
  if ((k & 3) == 0) fr &= ~((d ? 0xfffffffull : 0xfffull) << ((k >> 40) % 20));   // a run of zeros: exact results and ties
  if ((k & 12) == 0) fr |= (d ? 0xfffffffffff00ull : 0x7fff00ull);                 // a run of ones: carries
  return d ? dbl(k >> 63, e, fr) : sgl(k >> 63, e, fr);
}
// Lane 0 holds the operand; the other lanes hold another number, for the vector forms.
static void set(bool d, uint64_t dst[2], uint64_t v, uint64_t other) {
  dst[0] = d ? v : v | other << 32;
  dst[1] = d ? other : (other ^ 0x00012345) | v << 32;
}

static const uint32_t kBinary[2][11] = {{FADD_S, FSUB_S, FMUL_S, FDIV_S, FCMP_S, FCMPE_S, VFADD_S, VFSUB_S, VFMUL_S, VFDIV_S, FADD_S},
                                         {FADD_D, FSUB_D, FMUL_D, FDIV_D, FCMP_D, FCMPE_D, VFADD_D, VFSUB_D, VFMUL_D, VFDIV_D, FADDP_D}};

TEST_CASE("test_fp_fast_binary_forms_agree_with_the_kernel_on_every_pair_of_edges") {
  for (int d = 0; d < 2; d++) {
    Rig r; rig_new(&r, kBinary[d], 6);
    const int n = edges(d);
    for (int i = 0; i < n; i++) {
      for (int j = 0; j < n; j++) {
        In in = {};
        set(d, in.a, edge(d, i), edge(d, j));
        set(d, in.b, edge(d, j), edge(d, i));
        for (int k = 0; k < 6; k++) agree(&r, k, 0, in);
      }
    }
    fx_free(&r.f);
  }
}

TEST_CASE("test_fp_fast_binary_forms_agree_with_the_kernel_on_random_pairs") {
  g_seed = 0x9e3779b97f4a7c15ull;
  for (int d = 0; d < 2; d++) {
    Rig r; rig_new(&r, kBinary[d], 11);
    const uint64_t top = d ? 2047 : 255, bias = d ? 1023 : 127, fb = d ? 52 : 23;
    for (int i = 0; i < 120000; i++) {
      // the first operand anywhere, at an end of the range one time in four; the second within reach of it, or where the product or the quotient ends at an end
      const uint64_t k = rnd();
      const uint64_t ea = (k & 3) == 0 ? ((k >> 2 & 1) ? top - 1 - (k >> 8) % 4 : 1 + (k >> 8) % 4) : (k >> 8) % (top + 1);
      const uint64_t x = near_exp(d, ea, 2);
      const uint64_t eb = (k >> 4 & 3) == 0 ? ea : (k >> 4 & 3) == 1 ? 2 * bias - ea : (k >> 4 & 3) == 2 ? bias : top + bias - ea;
      const uint64_t y = near_exp(d, eb, (k >> 6 & 1) ? fb + 14 : 3);
      In in = {};
      set(d, in.a, x, near_exp(d, bias, 70));
      set(d, in.b, y, near_exp(d, bias, 70));
      const uint32_t before = some_fpsr();
      for (int f = 0; f < 11; f++) agree(&r, f, before, in);
    }
    fx_free(&r.f);
  }
}

static const uint32_t kFused[2][6] = {{FMADD_S, FMSUB_S, FNMADD_S, FNMSUB_S, VFMLA_S, VFMLA_S}, {FMADD_D, FMSUB_D, FNMADD_D, FNMSUB_D, VFMLA_D, VFMLS_D}};

TEST_CASE("test_fp_fast_fused_forms_agree_with_the_kernel") {
  g_seed = 0x2545f4914f6cdd1dull;
  for (int d = 0; d < 2; d++) {
    Rig r; rig_new(&r, kFused[d], 6);
    const uint64_t top = d ? 2047 : 255, bias = d ? 1023 : 127, fb = d ? 52 : 23;
    // some of the edges: the steps share no factor with the count of the edges, so every exponent meets every other
    const int n = edges(d);
    for (int i = 0; i < n; i += 5) {
      for (int j = 1; j < n; j += 7) {
        for (int l = 2; l < n; l += 11) {
          In in = {};
          set(d, in.a, edge(d, i), edge(d, l));
          set(d, in.b, edge(d, j), edge(d, i));
          set(d, in.c, edge(d, l), edge(d, j));
          agree(&r, (i + j + l) % 6, 0, in);
        }
      }
    }
    for (int i = 0; i < 400000; i++) {
      // the product anywhere; the addend at a distance from it that runs from past the low end of the product to past the top of the addend
      const uint64_t k = rnd();
      const uint64_t en = (k & 3) == 0 ? 1 + (k >> 8) % 3 : (k & 3) == 1 ? top - 1 - (k >> 8) % 3 : (k >> 8) % (top + 1);
      const uint64_t em = (k >> 2 & 3) == 0 ? (k >> 20) % (top + 1) : (k >> 2 & 1) ? bias + top + 1 - en : 2 * bias - en;
      const uint64_t x = near_exp(d, en, 1), y = near_exp(d, em % (top + 1), 2);
      const uint64_t ep = (x >> fb & top) + (y >> fb & top) + top + 1 - bias;
      const uint64_t z = near_exp(d, ep % (top + 1), (k >> 4 & 3) == 0 ? 3 : (k >> 4 & 3) == 1 ? fb + 4 : 2 * fb + 80);
      In in = {};
      set(d, in.a, x, near_exp(d, bias, 30));
      set(d, in.b, y, near_exp(d, bias, 30));
      set(d, in.c, z, near_exp(d, bias, 30));
      const uint32_t before = some_fpsr();
      agree(&r, (int) (k >> 60) % 4, before, in);
      agree(&r, 4 + (int) (k >> 59 & 1), before, in);
    }
    // a product that cancels against the addend to its last places: n * m - round(n * m)
    for (int i = 0; i < 100000; i++) {
      const uint64_t x = near_exp(d, bias, 20), y = near_exp(d, bias, 20);
      In in = {};
      set(d, in.a, x, x);
      set(d, in.b, y, y);
      const Out p = rig_run(&r, 0, 0, 0, in);   // n * m + 0, rounded
      const uint64_t prod = (d ? p.lo : p.lo & 0xffffffff) + (rnd() % 5) - 2;
      set(d, in.c, prod, prod);
      agree(&r, 1, 0, in);    // n * m - c is c - n * m negated
      agree(&r, 3, 0, in);
      agree(&r, 5, 0, in);
    }
    fx_free(&r.f);
  }
}

// The vector forms whose single lanes are computed together (fp.rs, the lanes of a vector form), with v0 = v0 +- v1 * v2 or v0 = v1 * v2: the handler leaves the
// instruction to the kernel as soon as one lane is outside the class of the fast paths, so the lanes hold operands of different classes. The forms on doubles, which
// have no such handler, run the same operands.
static const uint32_t kLanes[] = {0x4f821020, 0x4fa21020, 0x4f821820, 0x4fa21820,   // fmla v0.4s, v1.4s, v2.s[0..3]
                                  0x4f825020, 0x4fa25820,                           // fmls v0.4s, v1.4s, v2.s[0], v2.s[3]
                                  0x0fa21020, 0x0f825820,                           // fmla v0.2s, v1.2s, v2.s[1]; fmls v0.2s, v1.2s, v2.s[2]
                                  0x4e22cc20, 0x4ea2cc20, 0x0e22cc20, 0x0ea2cc20,   // fmla, fmls v0.4s, v1.4s, v2.4s; fmla, fmls v0.2s, v1.2s, v2.2s
                                  0x4f829020, 0x4fa29020, 0x4f829820, 0x4fa29820,   // fmul v0.4s, v1.4s, v2.s[0..3]
                                  0x0f829820,                                       // fmul v0.2s, v1.2s, v2.s[2]
                                  0x4fc21020, 0x4fc25820, 0x4e62cc20, 0x4ee2cc20,   // fmla v0.2d, v1.2d, v2.d[0]; fmls v0.2d, v1.2d, v2.d[1]; fmla, fmls v0.2d, v1.2d, v2.2d
                                  0x4fc29020, 0x4fc29820};                          // fmul v0.2d, v1.2d, v2.d[0], v2.d[1]
static const int kLanesS = 17, kLanesN = 23;

TEST_CASE("test_fp_fast_vector_forms_computed_by_lanes_agree_with_the_kernel") {
  g_seed = 0x6c62272e07bb0142ull;
  Rig r; rig_new(&r, kLanes, kLanesN);
  for (int d = 0; d < 2; d++) {
    const int from = d ? kLanesS : 0, forms = d ? kLanesN - kLanesS : kLanesS;
    const uint64_t top = d ? 2047 : 255, bias = d ? 1023 : 127, fb = d ? 52 : 23;
    const int n = edges(d);
    for (int i = 0; i < n; i += 5) {
      for (int j = 1; j < n; j += 7) {
        for (int l = 2; l < n; l += 11) {
          In in = {};
          set(d, in.a, edge(d, i), edge(d, l));
          set(d, in.b, edge(d, j), edge(d, i));
          set(d, in.c, edge(d, l), edge(d, j));
          agree(&r, from + (i + j + l) % forms, 0, in);
        }
      }
    }
    for (int i = 0; i < 400000; i++) {
      // as for the fused forms above: the product anywhere, the addend from past the low end of the product to past its own top
      const uint64_t k = rnd();
      const uint64_t en = (k & 3) == 0 ? 1 + (k >> 8) % 3 : (k & 3) == 1 ? top - 1 - (k >> 8) % 3 : (k >> 8) % (top + 1);
      const uint64_t em = (k >> 2 & 3) == 0 ? (k >> 20) % (top + 1) : (k >> 2 & 1) ? bias + top + 1 - en : 2 * bias - en;
      const uint64_t x = near_exp(d, en, 1), y = near_exp(d, em % (top + 1), 2);
      const uint64_t ep = (x >> fb & top) + (y >> fb & top) + top + 1 - bias;
      const uint64_t z = near_exp(d, ep % (top + 1), (k >> 4 & 3) == 0 ? 3 : (k >> 4 & 3) == 1 ? fb + 4 : 2 * fb + 80);
      In in = {};
      // one time in four every lane is a normal number near 1, so that the whole instruction stays with the lanes
      const uint64_t spread = (k >> 6 & 3) == 0 ? 30 : top;
      set(d, in.a, x, near_exp(d, bias, spread));
      set(d, in.b, y, near_exp(d, bias, 30));
      set(d, in.c, z, near_exp(d, bias, spread));
      const uint32_t before = some_fpsr();
      agree(&r, from + (int) (k >> 58) % forms, before, in);
    }
    // every lane in the class: numbers near 1, products at the ends of a binade, sums that cancel to their last places, ties
    for (int i = 0; i < 300000; i++) {
      In in = {};
      const uint64_t x = near_exp(d, bias, 12), y = near_exp(d, bias, 12);
      set(d, in.a, x, near_exp(d, bias, 12));
      set(d, in.b, y, y);
      const Out p = rig_run(&r, from, 0, 0, in);   // v0 = 0 + v1 * v2[0], rounded
      const uint64_t prod = ((d ? p.lo : p.lo & 0xffffffff) + (rnd() % 5) - 2) ^ ((rnd() & 1) << (d ? 63 : 31));
      set(d, in.c, (rnd() & 3) ? prod : near_exp(d, bias, 30), near_exp(d, bias, 12));
      const uint32_t before = some_fpsr();
      for (int f = 0; f < forms; f++) agree(&r, from + f, before, in);
    }
  }
  fx_free(&r.f);
}

static const uint32_t kUnary[] = {FSQRT_D, FCVT_DS, FCVTZS_XD, FCVTZU_XD, FCVTZS_WD, FCVTZU_WD, FCVTNS_XD, FCVTAS_XD, FCVTPS_XD, FCVTMS_XD, FCVTAU_WD, FCVTZS_XD_32, FCMP0_D, FCVTN,
                                  FSQRT_S, FCVT_SD, FCVTZS_XS, FCVTZU_XS, FCVTZS_WS, FCVTZU_WS, FCVTNU_WS, FCVTZU_WS_9, FCVTZS_XS_64, FCMP0_S, FCVTL};
static const int kUnaryD = 14, kUnaryN = 25;

TEST_CASE("test_fp_fast_unary_forms_and_conversions_agree_with_the_kernel") {
  g_seed = 0xd1b54a32d192ed03ull;
  Rig r; rig_new(&r, kUnary, kUnaryN);
  for (int d = 0; d < 2; d++) {
    const int from = d ? 0 : kUnaryD, to = d ? kUnaryD : kUnaryN;
    // every exponent, with every fraction of the list and both signs
    const uint64_t top = d ? 2047 : 255;
    const int nf = d ? count(kFracD) : count(kFracS);
    for (uint64_t e = 0; e <= top; e++) {
      for (int fr = 0; fr < nf; fr++) {
        for (uint64_t s = 0; s < 2; s++) {
          const uint64_t v = d ? dbl(s, e, kFracD[fr]) : sgl(s, e, kFracS[fr]);
          In in = {};
          set(d, in.a, v, v ^ 1);
          for (int k = from; k < to; k++) agree(&r, k, 0, in);
        }
      }
    }
    for (int i = 0; i < 150000; i++) {
      // around the exponents where a conversion changes: 1, the ends of the integers of 32 and 64 bits, and the ends of the singles
      static const uint64_t kNear[2][8] = {{127, 127 + 31, 127 + 63, 127 - 9, 127 + 22, 1, 254, 127 - 64}, {1023, 1023 + 31, 1023 + 63, 1023 - 32, 1023 - 126, 1023 + 127, 1023 - 149, 1023 + 52}};
      const uint64_t v = near_exp(d, kNear[d][rnd() & 7], 3);
      In in = {};
      set(d, in.a, v, near_exp(d, kNear[d][rnd() & 7], 3));
      const uint32_t before = some_fpsr();
      for (int k = from; k < to; k++) agree(&r, k, before, in);
    }
  }
  fx_free(&r.f);
}

static const uint32_t kFromInt[] = {SCVTF_DX, UCVTF_DX, SCVTF_SX, UCVTF_SX, SCVTF_DW, UCVTF_DW, SCVTF_SW, UCVTF_SW, SCVTF_DX_1, SCVTF_DX_32, UCVTF_SX_64, SCVTF_SW_7};

TEST_CASE("test_fp_fast_integer_to_float_agrees_with_the_kernel") {
  g_seed = 0x853c49e6748fea9bull;
  Rig r; rig_new(&r, kFromInt, 12);
  // a run of ones of every length at every place, its neighbours and their negations: every rounding position with a tie, just under and just over
  for (int len = 1; len <= 64; len++) {
    for (int at = 0; at + len <= 64; at++) {
      const uint64_t run = (len == 64 ? ~0ull : (1ull << len) - 1) << at;
      const uint64_t xs[6] = {run, run + 1, run - 1, run | 1, 0 - run, ~run};
      for (uint64_t x : xs) {
        In in = {};
        in.x = x;
        for (int k = 0; k < 12; k++) agree(&r, k, 0, in);
      }
    }
  }
  for (int i = 0; i < 200000; i++) {
    In in = {};
    in.x = rnd() >> (rnd() & 63);
    in.x = (rnd() & 1) ? in.x : 0 - in.x;
    const uint32_t before = some_fpsr();
    for (int k = 0; k < 12; k++) agree(&r, k, before, in);
  }
  fx_free(&r.f);
}

static const uint32_t kOther[] = {FABD_D, FMULX_D};

// The forms that reach the kernels of the scalar forms by another way.
TEST_CASE("test_fp_fast_other_forms_agree_with_the_kernel_on_edges") {
  Rig r; rig_new(&r, kOther, 2);
  const int n = edges(1);
  for (int i = 0; i < n; i += 3) {
    for (int j = 0; j < n; j += 5) {
      In in = {};
      set(1, in.a, edge(1, i), 0);
      set(1, in.b, edge(1, j), 0);
      agree(&r, 0, 0, in);
      agree(&r, 1, 0, in);
    }
  }
  fx_free(&r.f);
}

// ---- the vector forms on single lanes against the kernel, at length ----
//
// The forms whose single lanes are computed together (fp.rs, the lanes of a vector form) on every triple of a list of boundary values, the fused forms, and
// every pair, the products; then on ARMU_FLOAT_TUPLES random operand tuples per form, each lane counting one, from a fixed seed. unit_wasm_float
// (cmake/tests.cmake) builds this file into a second program on a core built with the feature wasm-float, where those lanes compute with WebAssembly's
// floating-point instructions (crates/core/src/fp/float.rs), and runs every triple and 10^7 tuples; the ordinary program runs a fifth of the triples and fewer
// tuples against the integer lanes.
#ifndef ARMU_FLOAT_TUPLES
#define ARMU_FLOAT_TUPLES 100000
#endif
static const int kTripleStep = ARMU_FLOAT_TUPLES >= 10000000 ? 1 : 5;

// The magnitudes of the list, each with both signs: zero, denormal numbers, the smallest and the largest normal numbers and their neighbours, infinity and NaNs;
// 1 and its neighbours, half the last place of 1 and just above and below it (ties of a sum with 1), 1 + 2^-12 (its square is a tie), powers of two where an
// alignment reaches the last place or the end of a word, and the squares that end at the underflow (2^-64, 2^-63) and the overflow (2^64) of the format.
static const uint64_t kBoundS[] = {0, 1, 0x7fffff, 0x400000, 0x800000, 0x800001, 0xffffff, 0x1000000, 0x1f800000, 0x1fffffff, 0x20000000, 0x20000001,
                                   0x32ffffff, 0x33000000, 0x33000001, 0x33800000, 0x34000000, 0x3f000000, 0x3f7fffff, 0x3f800000, 0x3f800001, 0x3f800800,
                                   0x3f800801, 0x3fb504f3, 0x3fc00000, 0x3fffffff, 0x40000000, 0x40400000, 0x4b800000, 0x4b800001, 0x4c000000, 0x5f000000,
                                   0x5f7fffff, 0x5f800000, 0x7f000000, 0x7f7ffffe, 0x7f7fffff, 0x7f800000, 0x7fc00000, 0x7f800001};
static uint64_t bound(int k) { return kBoundS[k >> 1] | (uint64_t) (k & 1) << 31; }

// A form, its lanes, and what its operands are: a fused form takes x, y and the addend z (v1, v2, and v3 and v0), a product x and y. By element, the element is
// lane 0 of v2.
enum FloatKind { kFma, kProduct };
struct FloatForm { uint32_t word; int lanes; FloatKind kind; bool element; };
static const FloatForm kFloatForms[] = {
  {0x4e22cc20, 4, kFma, false}, {0x4ea2cc20, 4, kFma, false}, {0x0e22cc20, 2, kFma, false}, {0x0ea2cc20, 2, kFma, false},   // fmla, fmls v0.4s, v0.2s by vector
  {0x4f821020, 4, kFma, true}, {0x4f825020, 4, kFma, true}, {0x0f821020, 2, kFma, true}, {0x0f825020, 2, kFma, true},   // fmla, fmls v0.4s, v0.2s, v2.s[0]
  {0x4f829020, 4, kProduct, true}, {0x0f829020, 2, kProduct, true},                                                     // fmul v0.4s, v0.2s, v2.s[0]
  {0x6e22dc20, 4, kProduct, false}, {0x2e22dc20, 2, kProduct, false}};                                                  // fmul v0.4s, v0.2s by vector
static const int kFloatFormsN = sizeof kFloatForms / sizeof kFloatForms[0];

// Lane k of the operands of a form: x, y, z.
static void put_lane(In *in, int k, const uint64_t t[3]) {
  const int sh = 32 * (k & 1);
  in->a[k >> 1] |= t[0] << sh;
  in->b[k >> 1] |= t[1] << sh;
  in->c[k >> 1] |= t[2] << sh;
}
// Lanes other than 0: numbers near 1, which keep the instruction with the fast path when lane 0 is in its class.
static void quiet_lanes(In *in, int lanes, const uint64_t t[3], bool element) {
  for (int k = 1; k < lanes; k++) {
    const uint64_t o[3] = {sgl(0, 127, (uint64_t) k), element ? t[1] : sgl(0, 126, (uint64_t) k << 4), sgl(1, 128, (uint64_t) k << 8)};
    put_lane(in, k, o);
  }
}

TEST_CASE("test_fp_fast_lanes_of_singles_agree_with_the_kernel_on_the_boundary_values") {
  static const uint32_t kKeptOrNone[5] = {0, kFZ, kDN, kFZ16, kFZ | kDN | kFZ16};
  uint32_t words[kFloatFormsN];
  for (int f = 0; f < kFloatFormsN; f++) words[f] = kFloatForms[f].word;
  Rig r; rig_new(&r, words, kFloatFormsN);
  const int n = 2 * count(kBoundS);
  for (int f = 0; f < kFloatFormsN; f++) {
    const FloatForm &form = kFloatForms[f];
    // the fused forms on triples (in the ordinary program those whose sum of indices the step divides), the products on pairs
    const int nz = form.kind == kFma ? n : 1, step = form.kind == kFma ? kTripleStep : 1;
    for (int i = 0; i < n; i++) {
      for (int j = 0; j < n; j++) {
        for (int l = (i + j) % step; l < nz; l += step) {
          const uint64_t t[3] = {bound(i), bound(j), bound(l)};
          In in = {};
          put_lane(&in, 0, t);
          quiet_lanes(&in, form.lanes, t, form.element);
          agree_under(&r, f, kKeptOrNone[(i + j + l) % 5], 0, in);
        }
      }
    }
  }
  fx_free(&r.f);
}

// x * y to its first 24 bits, for normal x and y: a number within a last place of the product, so that an addend near its negation cancels down to the last places.
static uint64_t product_near(uint64_t x, uint64_t y) {
  uint64_t p = ((x & 0x7fffff) | 0x800000) * ((y & 0x7fffff) | 0x800000);
  int64_t e = (int64_t) (x >> 23 & 255) + (int64_t) (y >> 23 & 255) - 127;
  if (p >> 47) { p >>= 24; e++; } else { p >>= 23; }
  return e < 1 || e > 254 ? sgl(0, 127, p & 0x7fffff) : sgl((x ^ y) >> 31 & 1, (uint64_t) e, p & 0x7fffff);
}
// A random tuple x, y, z (y kept when given, the element of a by-element form) of a kind, 0 to 7: numbers near 1 (0); any bits (1); an addend that cancels the
// product to its last places, the product at the underflow or the overflow (2) or anywhere (3, 4); an addend at a distance from the product that runs from past
// its low end to past the addend's own top (5 to 7). An instruction takes one kind for all its lanes, so that most leave every lane in the class of the fast path.
static void float_tuple(uint64_t t[3], uint64_t mode, bool keep_y) {
  const uint64_t k = rnd();
  if (mode == 0) {
    t[0] = near_exp(false, 127, 12); t[2] = near_exp(false, 127, 12);
    if (!keep_y) t[1] = near_exp(false, 127, 12);
    return;
  }
  if (mode == 1) {
    t[0] = rnd() & 0xffffffff; t[2] = rnd() & 0xffffffff;
    if (!keep_y) t[1] = rnd() & 0xffffffff;
    return;
  }
  if (!keep_y) t[1] = near_exp(false, 127 + (k >> 8) % 41 - 20, 2);
  const uint64_t ey = t[1] >> 23 & 255;
  // the exponent field of the product: at an end of the range, or anywhere
  const uint64_t ep = mode == 2 ? ((k & 1) ? 253 + (k >> 16) % 3 : (k >> 16) % 3) : (k >> 16) % 256;
  t[0] = near_exp(false, (ep + 127 + 256 - ey) % 256, 1);
  if (mode <= 4) {
    t[2] = ((product_near(t[0], t[1]) ^ ((k >> 4 & 7) ? 1ull << 31 : 0)) + (k >> 24) % 5 - 2) & 0xffffffff;
    return;
  }
  t[2] = near_exp(false, ep, (k >> 4 & 3) == 0 ? 3 : (k >> 4 & 3) == 1 ? 27 : 60);
}

TEST_CASE("test_fp_fast_lanes_of_singles_agree_with_the_kernel_on_random_tuples") {
  static const uint32_t kKeptOrNone[8] = {0, 0, 0, 0, kFZ, kDN, kFZ16, kFZ | kDN | kFZ16};
  uint32_t words[kFloatFormsN];
  for (int f = 0; f < kFloatFormsN; f++) words[f] = kFloatForms[f].word;
  Rig r; rig_new(&r, words, kFloatFormsN);
  for (int f = 0; f < kFloatFormsN; f++) {
    const FloatForm &form = kFloatForms[f];
    g_seed = 0x243f6a8885a308d3ull + (uint64_t) f;
    for (long done = 0; done < ARMU_FLOAT_TUPLES; done += form.lanes) {
      In in = {};
      uint64_t t[3];
      const uint64_t mode = rnd() & 7;
      for (int k = 0; k < form.lanes; k++) {
        float_tuple(t, mode, form.element && k > 0);
        put_lane(&in, k, t);
      }
      agree_under(&r, f, kKeptOrNone[rnd() & 7], some_fpsr(), in);
    }
  }
  fx_free(&r.f);
}
