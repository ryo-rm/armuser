// The fixture of the core unit tests: an engine with a direct region and a hostcall region, and one cpu at the start of the direct region.
// Shared by test_core.cpp and the tests of the instruction classes (tests/unit/classes/), which are linked into the same program.
#pragma once
#include <stdlib.h>
#include <string.h>
#include "armuser/cpu.h"
#include "armuser/mem.h"
#include <doctest/doctest.h>

#if defined(__EMSCRIPTEN__) && !defined(__EMSCRIPTEN_PTHREADS__)
inline constexpr bool kNoHostThreads = true;
#else
inline constexpr bool kNoHostThreads = false;
#endif

static const uint64_t kBase = 0x400000;      // direct region [kBase, kBase + kSize)
static const uint64_t kSize = 0x10000;
static const uint64_t kHost = 0x500000;      // hostcall region (HOSTCALL), outside the direct region
static const uint64_t kHostSize = 0x1000;

struct Fx {
  armu_engine *e;
  armu_cpu *c;
  armu_cpu_state *st;
  void *mem;
  armu_event ev;
};

// armu_config.code_chunk_insns of every engine the tests make: the program runs all of them once for each form of decoded pages (test_core.cpp, main).
inline uint32_t g_code_chunk = 0;
// The words of a chunk of those engines: 1024 when the pages are whole.
inline uint32_t chunk_words(void) { return g_code_chunk != 0 ? g_code_chunk : 1024; }

// A feature set of this library as one 64-bit word: the sets are armu_feature_words() words long and this library has one, so the tests combine them with the operators of
// the integers. The functions of cpu.h take the words; these four read the one word they need.
inline uint64_t fset_default(void) { uint64_t w = 0; REQUIRE_EQ(armu_features_default(&w, 1), ARMU_OK); return w; }
inline uint64_t fset_base(void) { uint64_t w = 0; REQUIRE_EQ(armu_features_base(&w, 1), ARMU_OK); return w; }
inline uint64_t fset_mask(uint32_t k) { uint64_t w = 0; REQUIRE_EQ(armu_feature_mask(k, &w, 1), ARMU_OK); return w; }
inline uint64_t fset_requires(uint32_t k) { uint64_t w = 0; REQUIRE_EQ(armu_feature_requires(k, &w, 1), ARMU_OK); return w; }
inline uint64_t fset_engine(const armu_engine *e) { uint64_t w = 0; REQUIRE_EQ(armu_engine_features(e, &w, 1), ARMU_OK); return w; }

// features: armu_config.features as one word (0 = every feature the core reports).
inline void fx_new_with(Fx *f, uint64_t features) {
  armu_config cfg = ARMU_CONFIG_INIT;
  cfg.code_chunk_insns = g_code_chunk;
  if (features != 0) {
    cfg.features = &features;
    cfg.feature_words = 1;
  }
  REQUIRE_EQ(armu_engine_new(&cfg, &f->e), ARMU_OK);
  f->mem = aligned_alloc(4096, 2 * kSize);  // twice the mapped size: the grow test maps the second half later
  memset(f->mem, 0, 2 * kSize);
  REQUIRE_EQ(armu_mem_map_direct(f->e, kBase, kSize, f->mem, ARMU_PROT_R | ARMU_PROT_W | ARMU_PROT_X), ARMU_OK);
  REQUIRE_EQ(armu_engine_set_hostcall_region(f->e, kHost, kHostSize), ARMU_OK);
  REQUIRE_EQ(armu_cpu_new(f->e, &f->c), ARMU_OK);
  f->st = armu_cpu_state_ptr(f->c);
  f->st->pc = kBase;
}

inline void fx_new(Fx *f) { fx_new_with(f, 0); }

inline void fx_free(Fx *f) {
  armu_cpu_free(f->c);
  armu_engine_free(f->e);
  free(f->mem);
}

inline void put(Fx *f, uint64_t addr, uint32_t word) { REQUIRE_EQ(armu_mem_write(f->e, addr, &word, 4), ARMU_OK); }

// Run n instructions, one word each.
inline void run_words(Fx *f, int n) { CHECK_EQ(armu_cpu_run(f->c, (uint64_t) n, ARMU_RUN_EXACT, &f->ev), ARMU_OK); CHECK_EQ(f->ev.kind, ARMU_EV_YIELD); }
inline void put64(Fx *f, uint64_t addr, uint64_t v) { REQUIRE_EQ(armu_mem_write(f->e, addr, &v, 8), ARMU_OK); }
inline uint64_t mem64(Fx *f, uint64_t addr) { uint64_t v = 0; REQUIRE_EQ(armu_mem_read(f->e, addr, &v, 8), ARMU_OK); return v; }
// The low and the high doubleword of a vector register.
inline uint64_t vlo(Fx *f, int r) { uint64_t v; memcpy(&v, f->st->v[r], 8); return v; }
inline uint64_t vhi(Fx *f, int r) { uint64_t v; memcpy(&v, f->st->v[r] + 8, 8); return v; }
