// The interpreter side of the difftest, shared by difftest.cpp and replay.cpp. It drives the core only through the public C API
// (include/armuser/); the decoder is called directly because the gate's REJECT status and the corpus filter are defined on it.
// Guest addresses are the oracle's (kScr, kJit in trial.h) so pc-relative forms and pointer values in registers match; the bytes behind them are
// one host buffer, the direct region [kScr, kJit + kJitSize) ("sandbox"), the same in native and wasm32 builds. The native gate (difftest.cpp) also runs the core
// on the oracle's own memory ("identity": guest address == host address, one direct region from an address the oracle's host chooses, oracle_host.h), so a trial in which the oracle CPU touched
// other memory of its process inside that region is compared like any other. Only trials that also match in the sandbox are recorded as vectors.
#pragma once
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <string>
#include "core/decode.h"
#include "armuser/cpu.h"
#include "armuser/mem.h"
#include "trial.h"

static const uint64_t kRegionSize = kJit + kJitSize - kScr;
static uint8_t *g_host;  // backing memory of the direct region, zeroed
static inline uint8_t *host_scr() { return g_host; }
static inline uint8_t *host_jit() { return g_host + (kJit - kScr); }
static bool host_alloc() { g_host = (uint8_t *) calloc(1, kRegionSize); return g_host != nullptr; }

struct Interp { armu_engine *e = nullptr; armu_cpu *c = nullptr; };

// A fresh engine per case: the decoded code of the previous case's stub is dropped with the old engine. id_lo = 0: the sandbox. Else the identity region
// [id_lo, kJit + kJitSize); its slot table is size / 4096 pointers.
static bool interp_open(Interp &I, uint64_t id_lo) {
  armu_config cfg = ARMU_CONFIG_INIT;
  const uint32_t rwx = ARMU_PROT_R | ARMU_PROT_W | ARMU_PROT_X;
  return armu_engine_new(&cfg, &I.e) == ARMU_OK && armu_cpu_new(I.e, &I.c) == ARMU_OK &&
         (id_lo ? armu_mem_map_direct(I.e, id_lo, kJit + kJitSize - id_lo, (void *) (uintptr_t) id_lo, rwx) : armu_mem_map_direct(I.e, kScr, kRegionSize, g_host, rwx)) == ARMU_OK;
}
static void interp_close(Interp &I) {
  if (I.c) armu_cpu_free(I.c);
  if (I.e) armu_engine_free(I.e);
  I = Interp{};
}

static inline armu_cpu_state *interp_state(Interp &I, const Ctx &in, uint64_t tpidr) {
  armu_cpu_state *st = armu_cpu_state_ptr(I.c);
  memset(st, 0, sizeof *st);
  memcpy(st->x, in.x, sizeof st->x);
  st->sp = in.sp;
  st->pstate = (uint32_t) in.nzcv;
  st->tpidr_el0 = tpidr;
  st->fpcr = in.fpcr; st->fpsr = in.fpsr;
  memcpy(st->v, in.v, sizeof st->v);
  armu_cpu_clear_exclusive(I.c);
  return st;
}

// Runs the body [pc0, end) until the pc reaches end, one instruction per call. Returns false with *msg set on a fault, another event or the deadline.
static bool interp_run(Interp &I, uint64_t pc0, uint64_t end, std::string *msg, bool *timed_out) {
  armu_cpu_state *st = armu_cpu_state_ptr(I.c);
  st->pc = pc0;
  timespec t0; clock_gettime(CLOCK_MONOTONIC, &t0);
  char tmp[256];
  for (unsigned iter = 1;; iter++) {
    const uint64_t pc = st->pc;
    if (pc >= end) return true;   // a branch past the body counts as its end, as the oracle's ret did
    if (pc < pc0) { snprintf(tmp, sizeof tmp, " interp pc %llx below the body", (unsigned long long) pc); *msg += tmp; return false; }
    armu_event ev;
    const int32_t rc = armu_cpu_run(I.c, 1, ARMU_RUN_EXACT, &ev);   // one instruction: a taken branch must not leave room to run past the body
    if (rc != ARMU_OK) { snprintf(tmp, sizeof tmp, " interp armu_cpu_run rc=%d", rc); *msg += tmp; return false; }
    if (ev.kind != ARMU_EV_YIELD || ev.code != ARMU_YIELD_BUDGET) {
      char text[128]; armu_event_text(I.c, text, sizeof text);
      snprintf(tmp, sizeof tmp, " interp event kind=%u code=%#x addr=%llx pc=%llx (%s)", ev.kind, ev.code, (unsigned long long) ev.addr, (unsigned long long) st->pc, text);
      *msg += tmp; return false;
    }
    if (!(iter & 63)) {
      timespec t1; clock_gettime(CLOCK_MONOTONIC, &t1);
      if ((t1.tv_sec - t0.tv_sec) * 1000 + (t1.tv_nsec - t0.tv_nsec) / 1000000 >= 250) {
        *msg += " interp TIMEOUT (deadline: a body that never ends, e.g. a store-exclusive that never succeeds)"; *timed_out = true; return false;
      }
    }
  }
}

// The comparison of difftest.cpp and replay.cpp: x0-x30 (x26/x27 are the harness's and must keep their inputs), sp, NZCV, FPCR, FPSR (every bit), v0-v31 and the scratch memory.
// Returns true on a mismatch and appends its description to *diff.
static bool differs(const Ctx &in, const Ctx &res, const armu_cpu_state *st, const uint8_t *mem, const uint8_t *want, std::string *diff) {
  bool bad = false; char t[200];
  if (st->fpcr != res.fpcr) { bad = true; snprintf(t, sizeof t, " fpcr oracle=%08x interp=%08x", res.fpcr, st->fpcr); *diff += t; }
  if (st->fpsr != res.fpsr) { bad = true; snprintf(t, sizeof t, " fpsr oracle=%08x interp=%08x", res.fpsr, st->fpsr); *diff += t; }
  for (int i = 0; i < 31; i++) {
    if (i == 26 || i == 27) { if (st->x[i] != in.x[i]) { bad = true; snprintf(t, sizeof t, " x%d input=%016llx interp=%016llx (harness register must be unchanged)", i, (unsigned long long) in.x[i], (unsigned long long) st->x[i]); *diff += t; } continue; }
    if (st->x[i] != res.x[i]) { bad = true; snprintf(t, sizeof t, " x%d oracle=%016llx interp=%016llx", i, (unsigned long long) res.x[i], (unsigned long long) st->x[i]); *diff += t; }
  }
  if (st->sp != res.sp) { bad = true; snprintf(t, sizeof t, " sp oracle=%016llx interp=%016llx", (unsigned long long) res.sp, (unsigned long long) st->sp); *diff += t; }
  if ((st->pstate & 0xf1000000ULL) != (res.nzcv & 0xf1000000ULL)) { bad = true; snprintf(t, sizeof t, " nzcv:dit oracle=%llx interp=%llx", (unsigned long long) (res.nzcv >> 24), (unsigned long long) (st->pstate >> 24)); *diff += t; }
  for (int i = 0; i < 32; i++) if (memcmp(st->v[i], res.v[i], 16)) {
    bad = true; uint64_t a[2], b[2]; memcpy(a, res.v[i], 16); memcpy(b, st->v[i], 16);
    snprintf(t, sizeof t, " v%d oracle=%016llx_%016llx interp=%016llx_%016llx", i, (unsigned long long) a[1], (unsigned long long) a[0], (unsigned long long) b[1], (unsigned long long) b[0]); *diff += t;
  }
  if (memcmp(mem, want, kReg)) { bad = true; size_t o = 0; while (mem[o] == want[o]) o++; snprintf(t, sizeof t, " mem@%zd(core%+zd) oracle=%02x interp=%02x", o, (ssize_t) o - (ssize_t) kCoreLo, want[o], mem[o]); *diff += t; }
  return bad;
}
