#include <emscripten/emscripten.h>
#include <emscripten/wasm_worker.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "armuser/cpu.h"
#include "armuser/jit.h"
#include "armuser/mem.h"

#define BASE 0x400000u
#define SIZE 0x10000u
#define WORKERS 2
#define RUNS 20
#define ITERS 1000

static const uint32_t kXorshift[] = {
  0xca013421,   // eor x1, x1, x1, lsl #13
  0xca411c21,   // eor x1, x1, x1, lsr #7
  0xca014421,   // eor x1, x1, x1, lsl #17
  0x8b010042,   // add x2, x2, x1
  0xf10004a5,   // subs x5, x5, #1
  0x54ffff61,   // b.ne the first eor
  0xd4000001,   // svc #0
};

static armu_engine *g_engine;
static armu_cpu *g_cpus[WORKERS];
static _Atomic int g_finished_runs;
static _Atomic int g_done;
static _Atomic int g_failed;

static uint64_t c_xorshift(void) {
  uint64_t x = 1, sum = 0;
  for (int k = 0; k < ITERS; k++) {
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    sum += x;
  }
  return sum;
}

static void run_cpu(int k) {
  const uint64_t want = c_xorshift();
  for (int r = 0; r < RUNS; r++) {
    armu_cpu_state *st = armu_cpu_state_ptr(g_cpus[k]);
    memset(st, 0, sizeof *st);
    st->pc = BASE;
    st->x[1] = 1;
    st->x[5] = ITERS;
    armu_event ev;
    if (armu_cpu_run(g_cpus[k], 0, 0, &ev) != ARMU_OK || ev.kind != ARMU_EV_SYSCALL || st->x[2] != want) {
      fprintf(stderr, "worker %d, run %d: kind %u, x2 %llx, want %llx\n", k, r, ev.kind, (unsigned long long) st->x[2], (unsigned long long) want);
      atomic_fetch_add(&g_failed, 1);
    }
  }
  atomic_fetch_add(&g_finished_runs, 1);
  emscripten_atomic_notify(&g_finished_runs, WORKERS);
  while (atomic_load(&g_finished_runs) == 1) emscripten_atomic_wait_u32(&g_finished_runs, 1, -1);
  armu_jit_worker_end();
  atomic_fetch_add(&g_done, 1);
}

int main(void) {
  armu_config cfg = ARMU_CONFIG_INIT;
  void *mem = aligned_alloc(4096, SIZE);
  memset(mem, 0, SIZE);
  if (armu_engine_new(&cfg, &g_engine) != ARMU_OK || armu_mem_map_direct(g_engine, BASE, SIZE, mem, ARMU_PROT_R | ARMU_PROT_W | ARMU_PROT_X) != ARMU_OK ||
      armu_mem_write(g_engine, BASE, kXorshift, sizeof kXorshift) != ARMU_OK) {
    fprintf(stderr, "no engine\n");
    return 1;
  }
  const armu_jit_config jc = { .size = sizeof(armu_jit_config), .threshold = 0 };
  if (armu_jit_enable(g_engine, &jc) != ARMU_OK) {
    fprintf(stderr, "armu_jit_enable refused\n");
    return 1;
  }
  for (int k = 0; k < WORKERS; k++) {
    if (armu_cpu_new(g_engine, &g_cpus[k]) != ARMU_OK) return 1;
    emscripten_wasm_worker_t w = emscripten_malloc_wasm_worker(65536);
    if (w == 0) return 1;
    emscripten_wasm_worker_post_function_vi(w, run_cpu, k);
  }
  // The main thread of node may wait.
  for (int seen = 0; (seen = atomic_load(&g_done)) < WORKERS;) emscripten_atomic_wait_u32((void *) &g_done, (uint32_t) seen, 10e6);
  armu_jit_counters c = {.size = sizeof c};
  if (armu_jit_stats(g_engine, &c) != ARMU_OK) return 1;
  const unsigned numbered = ARMU_TEST_JIT_WORKERS < WORKERS ? ARMU_TEST_JIT_WORKERS : WORKERS;
  const uint64_t compiled_at_least = (uint64_t) numbered * (RUNS - 1) * 6 * (ITERS - 1);
  printf("failed runs %d, insns %llu, entries %llu, pages compiled %llu\n", atomic_load(&g_failed), (unsigned long long) c.insns,
         (unsigned long long) c.entries, (unsigned long long) c.pages_compiled);
  emscripten_terminate_all_wasm_workers();
  return atomic_load(&g_failed) == 0 && c.insns >= compiled_at_least && c.pages_compiled == numbered && (c.worker_refusals != 0) == (numbered < WORKERS) ? 0 : 1;
}
