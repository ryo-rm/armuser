// The decoder of the core for a C++ caller that judges it directly: the differential test's corpus filter and reject gate are defined on it.
// The product boundary is include/armuser/; nothing else may include this.
#pragma once
#include <stdint.h>

namespace armu {

// One decoded instruction, 32 bytes (crates/core/src/decode.rs, Insn). op is 0 when the word was rejected.
struct Insn {
  uint16_t op;
  uint8_t rd, rn, rm, ra, sf, a, b, c;
  int64_t imm, imm2;
};

extern "C" const char *armu_core_decode(Insn *out, uint32_t w, uint64_t pc);

// An instruction word that needs feature k of armu_feature_name (cpu.h) and that the decoder accepts, or 0 for a feature that no word needs: what a
// test of an engine without the feature runs.
extern "C" uint32_t armu_core_feature_word(uint32_t k);

// Decode one instruction word at pc. Returns nullptr on success, else the name of the unsupported form.
inline const char *decode(Insn *in, uint32_t w, uint64_t pc) { return armu_core_decode(in, w, pc); }

}  // namespace armu
