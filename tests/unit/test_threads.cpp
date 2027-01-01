// Several cpus of one engine on several host threads at once, on the interpreter: under Emscripten each thread is a worker of a shared memory,
// and the core is the one built with atomics (cmake/tests.cmake). The guests are hand-assembled, the words in hex with the assembly in a comment.
// Each test runs with 2, 4 and 8 cpus. Where its threads outnumber the cores (cores()), a test checks nothing that depends on their running at
// once, and the test of the page map runs with 2 alone. The code is in the direct region, the data the tests are about in the page map.
#define DOCTEST_CONFIG_IMPLEMENT
#include <stdlib.h>
#include <string.h>
#include <algorithm>
#include <atomic>
#include <condition_variable>
#include <functional>
#include <mutex>
#include <string>
#include <thread>
#include "thread_wait.h"
#include <utility>
#include <vector>
#include "core_fixture.h"
#include "event_ran.h"
#ifdef __EMSCRIPTEN__
#include <emscripten.h>
#endif
#ifdef ARMU_HAS_JIT
#include <pthread.h>
#include "armuser/jit.h"
#endif

namespace {

const uint64_t kP = 4096;
const uint64_t kPm = 0x1000000;          // the page map: page j at kPm + j * kP
const uint64_t kFlag = kBase + 0xf000;   // a word of the direct region that the host sets and the guests read with ldar
const uint32_t kSvc0 = 0xd4000001;
const int kCpus[] = {2, 4, 8};

#ifdef __EMSCRIPTEN__
// A pointer is a BigInt in JavaScript on memory64, a Number otherwise.
EM_JS(int, env_js, (const char *name, char *out, int cap), {
  const v = process.env[UTF8ToString(Number(name))] ?? "";
  stringToUTF8(v, Number(out), cap);
  return lengthBytesUTF8(v);
});

// A variable of the environment of the node process, or "".
std::string env(const char *name) {
  char v[4096];
  return env_js(name, v, sizeof v) < (int) sizeof v ? v : "";
}
#else
// A variable of the environment, or "".
std::string env(const char *name) {
  const char *v = getenv(name);
  return v ? v : "";
}
#endif

// The cores the threads of a test share: ARMUSER_THREADS_CORES, to try a smaller machine on a larger one, else the host's count (0 when unknown).
// Spinning threads that outnumber them wait for threads the host has descheduled.
int cores() {
  const std::string v = env("ARMUSER_THREADS_CORES");
  return v.empty() ? (int) std::thread::hardware_concurrency() : atoi(v.c_str());
}

#ifdef ARMU_HAS_JIT
const armu_jit_config kCompileAtFirstEntry = {sizeof(armu_jit_config), 0, 0};
const uint32_t kWorkers = ARMU_TEST_JIT_WORKERS;   // the workers that get compiled code: ARMUSER_JIT_WORKERS of the build (jit.h, Workers)
// Whether each of n threads that run cpus at once gets compiled code: each takes a number, which the test's first engine gave back (engine_new).
bool all_numbered(int n) { return n <= (int) kWorkers; }
#endif
// The engines the tests made and have not freed.
int g_engines = 0;

// One engine: the direct region of core_fixture.h (code, flags) and pages of the page map that each test maps.
struct Bed {
  armu_engine *e = nullptr;
  void *mem = nullptr;
  std::vector<armu_cpu *> cpus;

  Bed() = default;
  Bed(const Bed &) = delete;
  Bed &operator=(const Bed &) = delete;
  void reset() {
    for (armu_cpu *c : cpus) if (c) armu_cpu_free(c);
    cpus.clear();
    if (e) {
      armu_engine_free(e);
      --g_engines;
      e = nullptr;
    }
    free(mem);
    mem = nullptr;
  }
  ~Bed() { reset(); }
};

armu_engine *engine_new() {
#ifdef ARMU_HAS_JIT
  // A worker keeps its number while the process lives, and the pool of workers is larger than kWorkers: with no engine left, the numbers the
  // workers of earlier tests took go back (armu_jit_slots_again), and the threads of this test take them.
  if (g_engines == 0) REQUIRE_EQ(armu_jit_slots_again(), ARMU_OK);
#endif
  armu_config cfg = ARMU_CONFIG_INIT;
  cfg.code_chunk_insns = g_code_chunk;
  armu_engine *e = nullptr;
  REQUIRE_EQ(armu_engine_new(&cfg, &e), ARMU_OK);
  ++g_engines;
  return e;
}

// The bed around the engine e.
void bed_on(Bed *b, armu_engine *e, int ncpu, bool compile = true) {
  b->e = e;
  b->mem = aligned_alloc(4096, kSize);
  REQUIRE(b->mem != nullptr);
  memset(b->mem, 0, kSize);
  REQUIRE_EQ(armu_mem_map_direct(b->e, kBase, kSize, b->mem, ARMU_PROT_R | ARMU_PROT_W | ARMU_PROT_X), ARMU_OK);
  b->cpus.assign(ncpu, nullptr);
  for (armu_cpu *&c : b->cpus) REQUIRE_EQ(armu_cpu_new(b->e, &c), ARMU_OK);
#ifdef ARMU_HAS_JIT
  // Built with compiled code (cmake/compiled_modules.cmake): every page at its first entry, on each worker into its own table.
  if (compile) REQUIRE_EQ(armu_jit_enable(b->e, &kCompileAtFirstEntry), ARMU_OK);
#else
  (void) compile;
#endif
}

void bed_new(Bed *b, int ncpu, bool compile = true) { bed_on(b, engine_new(), ncpu, compile); }

void put_words(Bed *b, uint64_t at, const uint32_t *w, size_t n) { REQUIRE_EQ(armu_mem_write(b->e, at, w, 4 * n), ARMU_OK); }
uint64_t read64(Bed *b, uint64_t at) { uint64_t v = 0; REQUIRE_EQ(armu_mem_read(b->e, at, &v, 8), ARMU_OK); return v; }
void write64_zero(Bed *b, uint64_t at) { const uint64_t z = 0; REQUIRE_EQ(armu_mem_write(b->e, at, &z, 8), ARMU_OK); }
std::atomic<uint64_t> *host_word(Bed *b, uint64_t at) { return (std::atomic<uint64_t> *) ((char *) b->mem + (at - kBase)); }

// A cpu that starts at pc with the given registers.
armu_cpu_state *start_at(armu_cpu *c, uint64_t pc) {
  armu_cpu_state *st = armu_cpu_state_ptr(c);
  memset(st, 0, sizeof *st);
  st->pc = pc;
  armu_cpu_clear_exclusive(c);
  return st;
}

struct Gate {
  std::mutex mutex;
  std::condition_variable open;
  std::atomic<int> sequence{0};
  int left;
  explicit Gate(int n) : left(n) {}
  void pass() {
    std::unique_lock lock(mutex);
    if (--left == 0) open.notify_all();
    else open.wait(lock, [&] { return left == 0; });
  }
};

// What one thread's run returned and when it ran.
struct Run {
  int32_t rc = -1;
  armu_event ev{};
  int from = 0, to = 0;
};

void run_cpu(armu_cpu *c, Gate *g, Run *r) {
  g->pass();
  r->from = ++g->sequence;
  r->rc = armu_cpu_run(c, 0, 0, &r->ev);
  r->to = ++g->sequence;
}

// The runs overlapped in time: every one began before any ended.
bool overlapped(const std::vector<Run> &runs) {
  int last_from = runs[0].from, first_to = runs[0].to;
  for (const Run &r : runs) {
    if (r.from > last_from) last_from = r.from;
    if (r.to < first_to) first_to = r.to;
  }
  return last_from < first_to;
}

#ifdef ARMU_HAS_JIT
armu_jit_counters jit_counters(Bed *b) {
  armu_jit_counters c{};
  c.size = sizeof c;
  REQUIRE_EQ(armu_jit_stats(b->e, &c), ARMU_OK);
  return c;
}
#endif

#ifdef ARMU_HAS_JIT
EM_JS(void, count_steps_js, (), {
  const saved = wasmExports;
  globalThis.armuSavedExports = saved;
  globalThis.armuSteps = 0;
  wasmExports = { ...saved, 'armu_jit_step': (...args) => {
    ++globalThis.armuSteps;
    return saved['armu_jit_step'](...args);
  } };
});
EM_JS(uint32_t, finish_steps_js, (), {
  wasmExports = globalThis.armuSavedExports;
  delete globalThis.armuSavedExports;
  return globalThis.armuSteps;
});
#endif

TEST_CASE("test_acquire_release_publishes_each_payload") {
  const uint32_t writer[] = {
    0xc8dffc04, 0xb5ffffe4,   // wait: ldar x4, [x0]; cbnz x4, wait
    0xf9000023, 0xc89ffc03,   // str x3, [x1]; stlr x3, [x0]
    0xf1000463, 0x54ffff61, kSvc0,   // subs x3, x3, #1; b.ne wait; svc #0
  };
  const uint32_t reader[] = {
    0xc8dffc04, 0xb4ffffe4,   // wait: ldar x4, [x0]; cbz x4, wait
    0xf9400025, 0xca0300a5, 0xaa0500c6,   // ldr x5, [x1]; eor x5, x5, x3; orr x6, x6, x5
    0xc89ffc1f, 0xf1000463, 0x54ffff21, kSvc0,   // stlr xzr, [x0]; subs x3, x3, #1; b.ne wait; svc #0
  };
  Bed b; bed_new(&b, 2);
  put_words(&b, kBase, writer, 7);
  put_words(&b, kBase + kP, reader, 9);
  Gate gate(2);
  Run runs[2];
  std::thread threads[2];
  uint32_t steps[2]{};
  for (int i = 0; i < 2; ++i) {
    armu_cpu_state *st = start_at(b.cpus[i], kBase + i * kP);
    st->x[0] = kFlag; st->x[1] = kFlag + 128; st->x[3] = 10000;
    threads[i] = std::thread([&, i]() {
#ifdef ARMU_HAS_JIT
      count_steps_js();
#endif
      run_cpu(b.cpus[i], &gate, &runs[i]);
#ifdef ARMU_HAS_JIT
      steps[i] = finish_steps_js();
#endif
    });
  }
  for (auto &t : threads) t.join();
  for (const Run &r : runs) {
    CHECK_EQ(r.rc, ARMU_OK);
    CHECK_EQ(r.ev.kind, ARMU_EV_SYSCALL);
  }
  CHECK_EQ(steps[0] + steps[1], 0);
  CHECK_EQ(armu_cpu_state_ptr(b.cpus[1])->x[6], 0);
#ifdef ARMU_HAS_JIT
  CHECK_GT(jit_counters(&b).insns, 0);
#endif
}

// ---- (a) one counter, incremented by every cpu ----

const uint32_t kLdadd[] = {
  0xf8210002,   // ldadd x1, x2, [x0]
  0xf10004a5,   // subs x5, x5, #1
  0x54ffffc1,   // b.ne the ldadd
  kSvc0,
};
const uint32_t kExclusive[] = {
  0xc85f7c02,   // ldxr x2, [x0]
  0x91000442,   // add x2, x2, #1
  0xc8037c02,   // stxr w3, x2, [x0]
  0x35ffffa3,   // cbnz w3, the ldxr
  0xf10004a5,   // subs x5, x5, #1
  0x54ffff61,   // b.ne the ldxr
  kSvc0,
};

// n cpus each add 1 to the word at counter iters times, by the guest at code; the word ends as the sum. *overlap tells whether the runs overlapped
// in time; one run may be late on a loaded host, so the callers ask it of several runs, and the lost updates of the plain guest below show it.
uint64_t count_together(Bed *b, int n, uint64_t code, uint64_t counter, uint64_t iters, bool *overlap) {
  Gate gate(n);
  std::vector<Run> runs(n);
  std::vector<std::thread> threads;
  for (int i = 0; i < n; i++) {
    armu_cpu_state *st = start_at(b->cpus[i], code);
    st->x[0] = counter; st->x[1] = 1; st->x[5] = iters;
    threads.emplace_back(run_cpu, b->cpus[i], &gate, &runs[i]);
  }
  for (std::thread &t : threads) t.join();
  for (const Run &r : runs) {
    CHECK_EQ(r.rc, ARMU_OK);
    CHECK_EQ(r.ev.kind, ARMU_EV_SYSCALL);
  }
  *overlap = overlapped(runs);
  return read64(b, counter);
}

TEST_CASE("test_cpus_on_threads_count_exactly_with_lse_and_exclusive_loops") {
  const uint64_t iters = 200000;   // each run long enough that the runs overlap
  for (int n : kCpus) {
    CAPTURE(n);
    Bed b; bed_new(&b, n);
    put_words(&b, kBase, kLdadd, 4);
    put_words(&b, kBase + 0x100, kExclusive, 7);
    REQUIRE_EQ(armu_mem_map(b.e, kPm, kP, ARMU_PROT_R | ARMU_PROT_W, NULL), ARMU_OK);
    // A counter in the page map, and one in the direct region. A busy host may run the threads one after another: the four runs again, up to
    // five times, until one of them had its cpus running at the same time.
    int overlaps = 0;
    for (int attempt = 0; attempt < 5 && overlaps == 0; attempt++) {
      for (uint64_t counter : {kPm + 64, kBase + 0x8000}) {
        CAPTURE(counter);
        bool ov = false;
        write64_zero(&b, counter);
        CHECK_EQ(count_together(&b, n, kBase, counter, iters, &ov), n * iters);
        overlaps += ov;
        CHECK_EQ(count_together(&b, n, kBase + 0x100, counter, iters, &ov), 2 * n * iters);
        overlaps += ov;
      }
    }
    if (n <= cores()) CHECK_GT(overlaps, 0);
    else skipped_for_cores = true;
  }
}

// The same loop with a plain load and store in place of the atomic add: cpus that run at the same time lose updates. Cpus that took turns, switching
// only at check points, would lose none; so one lost update in a few attempts shows that the cpus ran together.
const uint32_t kPlain[] = {
  0xf9400002,   // ldr x2, [x0]
  0x8b010042,   // add x2, x2, x1
  0xf9000002,   // str x2, [x0]
  0xf10004a5,   // subs x5, x5, #1
  0x54ffff81,   // b.ne the ldr
  kSvc0,
};

TEST_CASE("test_cpus_on_threads_lose_updates_of_a_plain_load_and_store") {
  const uint64_t iters = 200000;
  for (int n : kCpus) {
    CAPTURE(n);
    Bed b; bed_new(&b, n);
    put_words(&b, kBase, kPlain, 6);
    int lost = 0;
    for (int attempt = 0; attempt < 20 && lost == 0; attempt++) {
      bool ov = false;
      write64_zero(&b, kBase + 0x8000);
      lost += count_together(&b, n, kBase, kBase + 0x8000, iters, &ov) < n * iters;
    }
    CHECK_GT(lost, 0);
  }
}

// Every exclusive and atomic form, at every size, on one word that n cpus change at once: a store-exclusive, a compare and swap and a
// read-modify-write are each one host atomic operation, so no update is lost. The loops are of the doubleword forms; kForms puts the words of
// the other sizes and variants in place. Each guest runs x5 iterations and ends with svc. The plain exclusive loop is kExclusive above.
const uint32_t kOrderedExclusiveLoop[] = {
  0xc85ffc02,   // ldaxr x2, [x0]
  0x91000442,   // add x2, x2, #1
  0xc803fc02,   // stlxr w3, x2, [x0]
  0x35ffffa3,   // cbnz w3, the ldaxr
  0xf10004a5,   // subs x5, x5, #1
  0x54ffff61,   // b.ne the ldaxr
  kSvc0,
};
// A wrong guess fails the CAS and returns the value to try again with; after a success the guess is the old value, so the next CAS fails once.
const uint32_t kCasLoop[] = {
  0x91000443,   // add x3, x2, #1
  0xaa0203e4,   // mov x4, x2
  0xc8e4fc03,   // casal x4, x3, [x0]
  0xeb02009f,   // cmp x4, x2
  0xaa0403e2,   // mov x2, x4
  0x54ffff61,   // b.ne the add
  0xf10004a5,   // subs x5, x5, #1
  0x54ffff21,   // b.ne the add
  kSvc0,
};
// x1 combined into the word, x1 += x6 each iteration; kForms puts the other operations in place of ldaddal.
const uint32_t kRmwLoop[] = {
  0xf8e10002,   // ldaddal x1, x2, [x0]
  0x8b060021,   // add x1, x1, x6
  0xf10004a5,   // subs x5, x5, #1
  0x54ffffa1,   // b.ne the ldaddal
  kSvc0,
};
// A lock at x6 around a plain increment of the doubleword at x0: taken with swpa (x1 = 1), freed with stlr.
const uint32_t kSwpLock[] = {
  0xf8a180c3,   // swpa x1, x3, [x6]
  0xb5ffffe3,   // cbnz x3, the swpa
  0xf9400002,   // ldr x2, [x0]
  0x91000442,   // add x2, x2, #1
  0xf9000002,   // str x2, [x0]
  0xc89ffcdf,   // stlr xzr, [x6]
  0xf10004a5,   // subs x5, x5, #1
  0x54ffff21,   // b.ne the swpa
  kSvc0,
};
// The same lock taken with ldseta and freed with stclrl.
const uint32_t kSetLock[] = {
  0xf8a130c3,   // ldseta x1, x3, [x6]
  0xb5ffffe3,   // cbnz x3, the ldseta
  0xf9400002,   // ldr x2, [x0]
  0x91000442,   // add x2, x2, #1
  0xf9000002,   // str x2, [x0]
  0xf86110df,   // stclrl x1, [x6]
  0xf10004a5,   // subs x5, x5, #1
  0x54ffff21,   // b.ne the ldseta
  kSvc0,
};
// Both halves of the pair at x0 incremented together; kForms puts the word and the acquire/release variants in place.
const uint32_t kPairLoop[] = {
  0xc87f0c02,   // ldxp x2, x3, [x0]
  0x91000442,   // add x2, x2, #1
  0x91000463,   // add x3, x3, #1
  0xc8240c02,   // stxp w4, x2, x3, [x0]
  0x35ffff84,   // cbnz w4, the ldxp
  0xf10004a5,   // subs x5, x5, #1
  0x54ffff41,   // b.ne the ldxp
  kSvc0,
};
const uint32_t kCaspLoop[] = {
  0x91000446,   // add x6, x2, #1
  0x91000467,   // add x7, x3, #1
  0xaa0203e8,   // mov x8, x2
  0xaa0303e9,   // mov x9, x3
  0x4862fc06,   // caspal x2, x3, x6, x7, [x0]
  0xeb08005f,   // cmp x2, x8
  0xfa490060,   // ccmp x3, x9, #0, eq
  0x54ffff21,   // b.ne the first add
  0xf10004a5,   // subs x5, x5, #1
  0x54fffee1,   // b.ne the first add
  kSvc0,
};

// One guest of the table below: a loop above with the words at some indexes replaced, the size of its access, how to start and check it, and the
// two words at the target it ends with on 2, 4 and 8 cpus (kCpus) from the start run_form gives it.
struct Form {
  const char *name;
  const uint32_t *loop;
  std::vector<std::pair<size_t, uint32_t>> words;   // the index of a word of loop and the word in its place
  int log2;            // of the access of one register: 0 byte to 3 doubleword
  enum { kCount, kPair, kLock, kRmw } kind;
  // kRmw: cpu i of n starts with x1 = x1 << (i % 8) when bit, else x1 + i * step, and x6 = n * grow, which x1 grows by; the target starts as
  // init, in its 1 << log2 bytes. Add counts; max and min climb and fall through the range of the size, from different starts; eor flips a bit
  // of the cpu's own once per iteration; set sets it, and clear clears it in a word of all ones.
  struct { uint64_t x1, step, grow; bool bit; uint64_t init; } rmw;
  uint64_t end[3] = {};    // the word at the target
  uint64_t high[3] = {};   // the word after it
};

const Form kForms[] = {
  {"ldxr/stxr b", kExclusive, {{0, 0x085f7c02}, {2, 0x08037c02}}, 0, Form::kCount, {}, {0x40, 0x80, 0x0}},   // ldxrb w2, [x0]; stxrb w3, w2, [x0]
  {"ldaxr/stlxr b", kOrderedExclusiveLoop, {{0, 0x085ffc02}, {2, 0x0803fc02}}, 0, Form::kCount, {}, {0x40, 0x80, 0x0}},   // ldaxrb w2, [x0]; stlxrb w3, w2, [x0]
  {"casal b", kCasLoop, {{2, 0x08e4fc03}}, 0, Form::kCount, {}, {0x40, 0x80, 0x0}},   // casalb w4, w3, [x0]
  {"swpa lock b", kSwpLock, {{0, 0x38a180c3}, {5, 0x089ffcdf}}, 0, Form::kLock, {}, {0x2710, 0x4e20, 0x9c40}},   // swpab w1, w3, [x6]; stlrb wzr, [x6]
  {"ldseta lock b", kSetLock, {{0, 0x38a130c3}, {5, 0x386110df}}, 0, Form::kLock, {}, {0x2710, 0x4e20, 0x9c40}},   // ldsetab w1, w3, [x6]; stclrlb w1, [x6]
  {"ldaddal b", kRmwLoop, {{0, 0x38e10002}}, 0, Form::kRmw, {1, 0, 0, false, 0}, {0x40, 0x80, 0x0}},   // ldaddalb w1, w2, [x0]
  {"ldclral b", kRmwLoop, {{0, 0x38e11002}}, 0, Form::kRmw, {1, 0, 0, true, ~0ull}, {0xfc, 0xf0, 0x0}},   // ldclralb w1, w2, [x0]
  {"ldeoral b", kRmwLoop, {{0, 0x38e12002}}, 0, Form::kRmw, {1, 0, 0, true, 0}, {0x0, 0x0, 0x0}},   // ldeoralb w1, w2, [x0]
  {"ldsetal b", kRmwLoop, {{0, 0x38e13002}}, 0, Form::kRmw, {1, 0, 0, true, 0}, {0x3, 0xf, 0xff}},   // ldsetalb w1, w2, [x0]
  {"ldsmaxal b", kRmwLoop, {{0, 0x38e14002}}, 0, Form::kRmw, {0, 1, 1, false, 0}, {0x7f, 0x7f, 0x7f}},   // ldsmaxalb w1, w2, [x0]
  {"ldsminal b", kRmwLoop, {{0, 0x38e15002}}, 0, Form::kRmw, {0, ~0ull, ~0ull, false, 0}, {0x80, 0x80, 0x80}},   // ldsminalb w1, w2, [x0]
  {"ldumaxal b", kRmwLoop, {{0, 0x38e16002}}, 0, Form::kRmw, {0, 1, 1, false, 0}, {0xff, 0xff, 0xff}},   // ldumaxalb w1, w2, [x0]
  {"lduminal b", kRmwLoop, {{0, 0x38e17002}}, 0, Form::kRmw, {0, ~0ull, ~0ull, false, ~0ull}, {0x0, 0x0, 0x0}},   // lduminalb w1, w2, [x0]
  {"ldxr/stxr h", kExclusive, {{0, 0x485f7c02}, {2, 0x48037c02}}, 1, Form::kCount, {}, {0x9c40, 0x3880, 0x7100}},   // ldxrh w2, [x0]; stxrh w3, w2, [x0]
  {"ldaxr/stlxr h", kOrderedExclusiveLoop, {{0, 0x485ffc02}, {2, 0x4803fc02}}, 1, Form::kCount, {}, {0x9c40, 0x3880, 0x7100}},   // ldaxrh w2, [x0]; stlxrh w3, w2, [x0]
  {"casal h", kCasLoop, {{2, 0x48e4fc03}}, 1, Form::kCount, {}, {0x9c40, 0x3880, 0x7100}},   // casalh w4, w3, [x0]
  {"swpa lock h", kSwpLock, {{0, 0x78a180c3}, {5, 0x489ffcdf}}, 1, Form::kLock, {}, {0x2710, 0x4e20, 0x9c40}},   // swpah w1, w3, [x6]; stlrh wzr, [x6]
  {"ldseta lock h", kSetLock, {{0, 0x78a130c3}, {5, 0x786110df}}, 1, Form::kLock, {}, {0x2710, 0x4e20, 0x9c40}},   // ldsetah w1, w3, [x6]; stclrlh w1, [x6]
  {"ldaddal h", kRmwLoop, {{0, 0x78e10002}}, 1, Form::kRmw, {1, 0, 0, false, 0}, {0x9c40, 0x3880, 0x7100}},   // ldaddalh w1, w2, [x0]
  {"ldclral h", kRmwLoop, {{0, 0x78e11002}}, 1, Form::kRmw, {1, 0, 0, true, ~0ull}, {0xfffc, 0xfff0, 0xff00}},   // ldclralh w1, w2, [x0]
  {"ldeoral h", kRmwLoop, {{0, 0x78e12002}}, 1, Form::kRmw, {1, 0, 0, true, 0}, {0x0, 0x0, 0x0}},   // ldeoralh w1, w2, [x0]
  {"ldsetal h", kRmwLoop, {{0, 0x78e13002}}, 1, Form::kRmw, {1, 0, 0, true, 0}, {0x3, 0xf, 0xff}},   // ldsetalh w1, w2, [x0]
  {"ldsmaxal h", kRmwLoop, {{0, 0x78e14002}}, 1, Form::kRmw, {0, 1, 1, false, 0}, {0x7fff, 0x7fff, 0x7fff}},   // ldsmaxalh w1, w2, [x0]
  {"ldsminal h", kRmwLoop, {{0, 0x78e15002}}, 1, Form::kRmw, {0, ~0ull, ~0ull, false, 0}, {0x8000, 0x8000, 0x8000}},   // ldsminalh w1, w2, [x0]
  {"ldumaxal h", kRmwLoop, {{0, 0x78e16002}}, 1, Form::kRmw, {0, 1, 1, false, 0}, {0x9c3f, 0xffff, 0xffff}},   // ldumaxalh w1, w2, [x0]
  {"lduminal h", kRmwLoop, {{0, 0x78e17002}}, 1, Form::kRmw, {0, ~0ull, ~0ull, false, ~0ull}, {0x0, 0x0, 0x0}},   // lduminalh w1, w2, [x0]
  {"ldxr/stxr w", kExclusive, {{0, 0x885f7c02}, {2, 0x88037c02}}, 2, Form::kCount, {}, {0x9c40, 0x13880, 0x27100}},   // ldxr w2, [x0]; stxr w3, w2, [x0]
  {"ldaxr/stlxr w", kOrderedExclusiveLoop, {{0, 0x885ffc02}, {2, 0x8803fc02}}, 2, Form::kCount, {}, {0x9c40, 0x13880, 0x27100}},   // ldaxr w2, [x0]; stlxr w3, w2, [x0]
  {"casal w", kCasLoop, {{2, 0x88e4fc03}}, 2, Form::kCount, {}, {0x9c40, 0x13880, 0x27100}},   // casal w4, w3, [x0]
  {"swpa lock w", kSwpLock, {{0, 0xb8a180c3}, {5, 0x889ffcdf}}, 2, Form::kLock, {}, {0x2710, 0x4e20, 0x9c40}},   // swpa w1, w3, [x6]; stlr wzr, [x6]
  {"ldseta lock w", kSetLock, {{0, 0xb8a130c3}, {5, 0xb86110df}}, 2, Form::kLock, {}, {0x2710, 0x4e20, 0x9c40}},   // ldseta w1, w3, [x6]; stclrl w1, [x6]
  {"ldaddal w", kRmwLoop, {{0, 0xb8e10002}}, 2, Form::kRmw, {1, 0, 0, false, 0}, {0x9c40, 0x13880, 0x27100}},   // ldaddal w1, w2, [x0]
  {"ldclral w", kRmwLoop, {{0, 0xb8e11002}}, 2, Form::kRmw, {1, 0, 0, true, ~0ull}, {0xfffffffc, 0xfffffff0, 0xffffff00}},   // ldclral w1, w2, [x0]
  {"ldeoral w", kRmwLoop, {{0, 0xb8e12002}}, 2, Form::kRmw, {1, 0, 0, true, 0}, {0x0, 0x0, 0x0}},   // ldeoral w1, w2, [x0]
  {"ldsetal w", kRmwLoop, {{0, 0xb8e13002}}, 2, Form::kRmw, {1, 0, 0, true, 0}, {0x3, 0xf, 0xff}},   // ldsetal w1, w2, [x0]
  {"ldsmaxal w", kRmwLoop, {{0, 0xb8e14002}}, 2, Form::kRmw, {0, 1, 1, false, 0}, {0x9c3f, 0x1387f, 0x270ff}},   // ldsmaxal w1, w2, [x0]
  {"ldsminal w", kRmwLoop, {{0, 0xb8e15002}}, 2, Form::kRmw, {0, ~0ull, ~0ull, false, 0}, {0xffff63c1, 0xfffec781, 0xfffd8f01}},   // ldsminal w1, w2, [x0]
  {"ldumaxal w", kRmwLoop, {{0, 0xb8e16002}}, 2, Form::kRmw, {0, 1, 1, false, 0}, {0x9c3f, 0x1387f, 0x270ff}},   // ldumaxal w1, w2, [x0]
  {"lduminal w", kRmwLoop, {{0, 0xb8e17002}}, 2, Form::kRmw, {0, ~0ull, ~0ull, false, ~0ull}, {0x0, 0x0, 0x0}},   // lduminal w1, w2, [x0]
  {"ldxr/stxr x", kExclusive, {}, 3, Form::kCount, {}, {0x9c40, 0x13880, 0x27100}},
  {"ldaxr/stlxr x", kOrderedExclusiveLoop, {}, 3, Form::kCount, {}, {0x9c40, 0x13880, 0x27100}},
  {"casal x", kCasLoop, {}, 3, Form::kCount, {}, {0x9c40, 0x13880, 0x27100}},
  {"swpa lock x", kSwpLock, {}, 3, Form::kLock, {}, {0x2710, 0x4e20, 0x9c40}},
  {"ldseta lock x", kSetLock, {}, 3, Form::kLock, {}, {0x2710, 0x4e20, 0x9c40}},
  {"ldaddal x", kRmwLoop, {}, 3, Form::kRmw, {1, 0, 0, false, 0}, {0x9c40, 0x13880, 0x27100}},
  {"ldclral x", kRmwLoop, {{0, 0xf8e11002}}, 3, Form::kRmw, {1, 0, 0, true, ~0ull}, {0xfffffffffffffffc, 0xfffffffffffffff0, 0xffffffffffffff00}},   // ldclral x1, x2, [x0]
  {"ldeoral x", kRmwLoop, {{0, 0xf8e12002}}, 3, Form::kRmw, {1, 0, 0, true, 0}, {0x0, 0x0, 0x0}},   // ldeoral x1, x2, [x0]
  {"ldsetal x", kRmwLoop, {{0, 0xf8e13002}}, 3, Form::kRmw, {1, 0, 0, true, 0}, {0x3, 0xf, 0xff}},   // ldsetal x1, x2, [x0]
  {"ldsmaxal x", kRmwLoop, {{0, 0xf8e14002}}, 3, Form::kRmw, {0, 1, 1, false, 0}, {0x9c3f, 0x1387f, 0x270ff}},   // ldsmaxal x1, x2, [x0]
  {"ldsminal x", kRmwLoop, {{0, 0xf8e15002}}, 3, Form::kRmw, {0, ~0ull, ~0ull, false, 0}, {0xffffffffffff63c1, 0xfffffffffffec781, 0xfffffffffffd8f01}},   // ldsminal x1, x2, [x0]
  {"ldumaxal x", kRmwLoop, {{0, 0xf8e16002}}, 3, Form::kRmw, {0, 1, 1, false, 0}, {0x9c3f, 0x1387f, 0x270ff}},   // ldumaxal x1, x2, [x0]
  {"lduminal x", kRmwLoop, {{0, 0xf8e17002}}, 3, Form::kRmw, {0, ~0ull, ~0ull, false, ~0ull}, {0x0, 0x0, 0x0}},   // lduminal x1, x2, [x0]
  {"ldxp/stxp w", kPairLoop, {{0, 0x887f0c02}, {1, 0x11000442}, {2, 0x11000463}, {3, 0x88240c02}}, 2, Form::kPair, {}, {0x00009c4000009c40, 0x0001388000013880, 0x0002710000027100}},   // ldxp w2, w3, [x0]; add w2, w2, #0x1; add w3, w3, #0x1; stxp w4, w2, w3, [x0]
  {"ldxp/stxp x", kPairLoop, {}, 3, Form::kPair, {}, {0x9c40, 0x13880, 0x27100}, {0x9c40, 0x13880, 0x27100}},
  {"ldaxp/stlxp x", kPairLoop, {{0, 0xc87f8c02}, {3, 0xc8248c02}}, 3, Form::kPair, {}, {0x9c40, 0x13880, 0x27100}, {0x9c40, 0x13880, 0x27100}},   // ldaxp x2, x3, [x0]; stlxp w4, x2, x3, [x0]
  {"caspal x", kCaspLoop, {}, 3, Form::kPair, {}, {0x9c40, 0x13880, 0x27100}, {0x9c40, 0x13880, 0x27100}},
  {"caspal w", kCaspLoop, {{4, 0x0862fc06}}, 2, Form::kPair, {}, {0x00009c4000009c40, 0x0001388000013880, 0x0002710000027100}},   // caspal w2, w3, w6, w7, [x0]
};

// The words of the guest of f: its loop up to the svc, with f's words in place.
std::vector<uint32_t> words_of(const Form &f) {
  size_t n = 0;
  while (f.loop[n] != kSvc0) n++;
  std::vector<uint32_t> w(f.loop, f.loop + n + 1);
  for (const auto &[k, word] : f.words) w[k] = word;
  return w;
}

// Runs the form f, whose words are at code, on n cpus at once over the operands at at (16 bytes, then a lock word at at + 64), iters
// iterations each, and checks the bytes around the target and, when n is kCpus[col] (col >= 0), the two words at the target. Returns whether the
// runs overlapped in time.
bool run_form(Bed *b, const Form &f, uint64_t code, int n, int col, uint64_t at, uint64_t iters) {
  const uint64_t guard = 0xa5a5a5a5a5a5a5a5ull;
  const uint64_t init = f.kind == Form::kRmw ? f.rmw.init : 0;
  for (uint64_t k : {at - 8, at + 16, at + 24}) REQUIRE_EQ(armu_mem_write(b->e, k, &guard, 8), ARMU_OK);
  const uint64_t zero[2] = {0, 0};
  REQUIRE_EQ(armu_mem_write(b->e, at, zero, 16), ARMU_OK);
  REQUIRE_EQ(armu_mem_write(b->e, at, &init, 1u << f.log2), ARMU_OK);
  REQUIRE_EQ(armu_mem_write(b->e, at + 64, zero, 8), ARMU_OK);
  Gate gate(n);
  std::vector<Run> runs(n);
  std::vector<std::thread> threads;
  for (int i = 0; i < n; i++) {
    armu_cpu_state *st = start_at(b->cpus[i], code);
    st->x[0] = at; st->x[1] = 1; st->x[5] = iters;
    if (f.kind == Form::kLock) st->x[6] = at + 64;
    if (f.kind == Form::kRmw) {
      st->x[1] = f.rmw.bit ? f.rmw.x1 << (i % 8) : f.rmw.x1 + (uint64_t) i * f.rmw.step;
      st->x[6] = (uint64_t) n * f.rmw.grow;
    }
    threads.emplace_back(run_cpu, b->cpus[i], &gate, &runs[i]);
  }
  for (std::thread &t : threads) t.join();
  for (const Run &r : runs) {
    CHECK_EQ(r.rc, ARMU_OK);
    CHECK_EQ(r.ev.kind, ARMU_EV_SYSCALL);
  }
  if (col >= 0) {
    CHECK_EQ(read64(b, at), f.end[col]);
    CHECK_EQ(read64(b, at + 8), f.high[col]);
  }
  if (f.kind == Form::kLock) CHECK_EQ(read64(b, at + 64), 0);
  for (uint64_t g : {at - 8, at + 16, at + 24}) CHECK_EQ(read64(b, g), guard);
  return overlapped(runs);
}

// Runs every form on n cpus at both targets, checking the words at the target when n is kCpus[col] (col >= 0), and whether the runs overlapped.
void run_forms(int n, int col) {
  std::vector<std::vector<uint32_t>> all;
  for (const Form &f : kForms) all.push_back(words_of(f));
  CAPTURE(n);
  Bed b; bed_new(&b, n);
  REQUIRE_EQ(armu_mem_map(b.e, kPm, kP, ARMU_PROT_R | ARMU_PROT_W, NULL), ARMU_OK);
  for (size_t j = 0; j < all.size(); j++) put_words(&b, kBase + 0x100 * j, all[j].data(), all[j].size());
  int overlaps = 0;
  for (size_t j = 0; j < all.size(); j++) {
    const Form &f = kForms[j];
    CAPTURE(f.name);
    // The locks spin, and a cpu that holds one may be descheduled: fewer iterations for them.
    const uint64_t iters = f.kind == Form::kLock ? 5000 : 20000;
    for (uint64_t at : {kPm + 64, kBase + 0x8000}) {
      CAPTURE(at);
      overlaps += run_form(&b, f, kBase + 0x100 * j, n, col, at, iters);
    }
  }
  if (n <= cores()) CHECK_GT(overlaps, 0);
  else skipped_for_cores = true;
}

TEST_CASE("test_cpus_on_threads_lose_no_update_of_any_exclusive_or_atomic_form_at_any_size") {
  for (int col = 0; col < 3; col++) run_forms(kCpus[col], col);
}

// ARMUSER_THREADS_CPUS, where it is set, runs the forms on that many cpus too, to run more cpus than cores. The words they end with are written
// down only for kCpus, so at that count the test checks the bytes around the target and that every run ends at its svc, not the target.
TEST_CASE("test_cpus_on_threads_at_the_count_of_ARMUSER_THREADS_CPUS_end_every_form_and_keep_the_bytes_around_its_target" *
          doctest::skip(env("ARMUSER_THREADS_CPUS").empty())) {
  run_forms(atoi(env("ARMUSER_THREADS_CPUS").c_str()), -1);
}

// ---- (b) the page map changes while cpus run on other pages of it ----

// Each runner has pages 4 i and 4 i + 2 of its own; the mapper maps, protects and unmaps pages 4 i + 1 and 4 i + 3 between them. Two probes
// run on pages of their own that the mapper unmaps and makes read-only.
const uint32_t kRunner[] = {
  0xf9400002,   // ldr x2, [x0]
  0x91000442,   // add x2, x2, #1
  0xf9000002,   // str x2, [x0]
  0xf94000c3,   // ldr x3, [x6]
  0x91000463,   // add x3, x3, #1
  0xf90000c3,   // str x3, [x6]
  0x91000529,   // add x9, x9, #1
  0xc8dffce4,   // ldar x4, [x7]
  0xb4ffff04,   // cbz x4, the first ldr
  kSvc0,
};
const uint32_t kProbeRead[] = {
  0xf9400002,   // ldr x2, [x0]
  0xc8dffce4,   // ldar x4, [x7]
  0xb4ffffc4,   // cbz x4, the ldr
  kSvc0,
};
const uint32_t kProbeWrite[] = {
  0xf9000002,   // str x2, [x0]
  0xc8dffce4,   // ldar x4, [x7]
  0xb4ffffc4,   // cbz x4, the str
  kSvc0,
};
const int kProbePage = 4 * 8;   // above the pages of 8 runners


uint64_t page(int j) { return kPm + (uint64_t) j * kP; }

struct Churn {
  int bad = 0;
  std::vector<std::atomic<uint64_t> *> counters;
  std::vector<uint64_t> half, last;
};

// Once every runner counts, rounds times: map the pages between the runners' pages, make them read-only, writable again, and unmap them;
// halfway, take the probes' pages. Then the flag ends the runs, once every runner has been seen to count on after the half.
void churn(Bed *b, int runners, int rounds, Gate *g, Churn *c) {
  int *bad = &c->bad;
  const uint32_t rw = ARMU_PROT_R | ARMU_PROT_W;
  g->pass();
  // A thread that passed the gate may start its run late on a busy host: the changes are to meet cpus that run.
  for (int i = 0; i < runners; i++) {
    wait_while([&] { return c->counters[i]->load() == 0; });
  }
  for (int k = 0; k < rounds; k++) {
    for (int i = 0; i < runners; i++) {
      for (int j : {4 * i + 1, 4 * i + 3}) {
        *bad += armu_mem_map(b->e, page(j), kP, rw, NULL) != ARMU_OK;
        *bad += armu_mem_protect(b->e, page(j), kP, ARMU_PROT_R) != ARMU_OK;
        *bad += armu_mem_protect(b->e, page(j), kP, rw) != ARMU_OK;
      }
    }
    for (int i = 0; i < runners; i++) {
      for (int j : {4 * i + 1, 4 * i + 3}) { *bad += armu_mem_unmap(b->e, page(j), kP) != ARMU_OK; }
    }
    if (k == rounds / 2) {
      for (int i = 0; i < runners; i++) c->half[i] = c->counters[i]->load();
      *bad += armu_mem_unmap(b->e, page(kProbePage), kP) != ARMU_OK;
      *bad += armu_mem_protect(b->e, page(kProbePage + 2), kP, ARMU_PROT_R) != ARMU_OK;
    }
  }
  for (int i = 0; i < runners; i++) {
    wait_while([&] { return (c->last[i] = c->counters[i]->load()) <= c->half[i]; });
  }
  host_word(b, kFlag)->store(1);
}

TEST_CASE("test_cpus_on_threads_run_on_while_the_page_map_changes_beside_them") {
  const uint32_t rw = ARMU_PROT_R | ARMU_PROT_W;
  const int ncores = cores();
  for (int n : kCpus) {
    CAPTURE(n);
    if (n + 3 > ncores && n != kCpus[0]) {
      skipped_for_cores = true;
      continue;
    }
    Bed b; bed_new(&b, n + 2);
    put_words(&b, kBase, kRunner, 10);
    put_words(&b, kBase + 0x100, kProbeRead, 4);
    put_words(&b, kBase + 0x200, kProbeWrite, 4);
    std::vector<Run> runs(n + 2);
    std::vector<std::thread> threads;
    Gate gate(n + 3);
    for (int i = 0; i < n; i++) {
      // Separate calls: each page is a range of its own, between pages the mapper changes.
      REQUIRE_EQ(armu_mem_map(b.e, page(4 * i), kP, rw, NULL), ARMU_OK);
      REQUIRE_EQ(armu_mem_map(b.e, page(4 * i + 2), kP, rw, NULL), ARMU_OK);
      armu_cpu_state *st = start_at(b.cpus[i], kBase);
      st->x[0] = page(4 * i); st->x[6] = page(4 * i + 2) + 8; st->x[7] = kFlag;
    }
    REQUIRE_EQ(armu_mem_map(b.e, page(kProbePage), kP, rw, NULL), ARMU_OK);
    REQUIRE_EQ(armu_mem_map(b.e, page(kProbePage + 2), kP, rw, NULL), ARMU_OK);
    armu_cpu_state *rd = start_at(b.cpus[n], kBase + 0x100);
    rd->x[0] = page(kProbePage) + 16; rd->x[7] = kFlag;
    armu_cpu_state *wr = start_at(b.cpus[n + 1], kBase + 0x200);
    wr->x[0] = page(kProbePage + 2) + 24; wr->x[7] = kFlag;
    host_word(&b, kFlag)->store(0);
    for (int i = 0; i < n + 2; i++) threads.emplace_back(run_cpu, b.cpus[i], &gate, &runs[i]);
    Churn ch;
    ch.half.assign(n, 0);
    ch.last.assign(n, 0);
    for (int i = 0; i < n; i++) {
      void *p = nullptr;
      REQUIRE_EQ(armu_mem_host_ptr(b.e, page(4 * i), kP, &p), ARMU_OK);
      ch.counters.push_back((std::atomic<uint64_t> *) p);
    }
    churn(&b, n, 200, &gate, &ch);
    for (std::thread &t : threads) t.join();
    CHECK_EQ(ch.bad, 0);
    for (int i = 0; i < n; i++) {   // no fault where none is due, and every iteration made both stores
      CAPTURE(i);
      CHECK_EQ(runs[i].rc, ARMU_OK);
      CHECK_EQ(runs[i].ev.kind, ARMU_EV_SYSCALL);
      const uint64_t iters = armu_cpu_state_ptr(b.cpus[i])->x[9];
      CHECK_GT(iters, 0);
      CHECK_GT(ch.half[i], 0);              // the runner counted by the half of the churn
      CHECK_GT(ch.last[i], ch.half[i]);     // and went on counting after it, before the flag
      CHECK_EQ(read64(&b, page(4 * i)), iters);
      CHECK_EQ(read64(&b, page(4 * i + 2) + 8), iters);
    }
    CHECK_EQ(runs[n].ev.kind, ARMU_EV_FAULT);   // the unmapped page
    CHECK_EQ(runs[n].ev.code, ARMU_FAULT_READ);
    CHECK_EQ(runs[n].ev.addr, page(kProbePage) + 16);
    CHECK_EQ(runs[n + 1].ev.kind, ARMU_EV_FAULT);   // the page made read-only
    CHECK_EQ(runs[n + 1].ev.code, ARMU_FAULT_WRITE | ARMU_FAULT_PROT);
    CHECK_EQ(runs[n + 1].ev.addr, page(kProbePage + 2) + 24);
  }
}

TEST_CASE("test_repeated_mapped_access_faults_at_the_same_instruction_after_unmap_or_protect") {
  Bed b;
  bed_new(&b, 1);
  const uint32_t program[] = {0x14000001, 0xf9400001, 0xf9000041, kSvc0};  // b next; ldr x1, [x0]; str x1, [x2]; svc #0
  put_words(&b, kBase, program, 4);
  REQUIRE_EQ(armu_mem_map(b.e, kPm, 2 * kP, ARMU_PROT_R | ARMU_PROT_W, nullptr), ARMU_OK);
  auto run = [&] {
    armu_cpu_state *st = start_at(b.cpus[0], kBase);
    st->x[0] = kPm;
    st->x[2] = kPm + kP;
    armu_event ev{};
    REQUIRE_EQ(armu_cpu_run(b.cpus[0], 0, 0, &ev), ARMU_OK);
    return ev;
  };
  REQUIRE_EQ(run().kind, ARMU_EV_SYSCALL);
  int result = ARMU_OK;
  std::thread([&] { result = armu_mem_protect(b.e, kPm + kP, kP, ARMU_PROT_R); }).join();
  REQUIRE_EQ(result, ARMU_OK);
  const auto store = run();
  REQUIRE_EQ(store.kind, ARMU_EV_FAULT);
  CHECK_EQ(store.code, ARMU_FAULT_WRITE | ARMU_FAULT_PROT);
  CHECK_EQ(store.addr, kPm + kP);
  CHECK_EQ(store.ran, 2);
  std::thread([&] { result = armu_mem_unmap(b.e, kPm, kP); }).join();
  REQUIRE_EQ(result, ARMU_OK);
  const auto load = run();
  REQUIRE_EQ(load.kind, ARMU_EV_FAULT);
  CHECK_EQ(load.code, ARMU_FAULT_READ);
  CHECK_EQ(load.addr, kPm);
  CHECK_EQ(load.ran, 1);
}

// ---- (c) one cpu stores over an instruction that the others execute in a loop ----

// The readers' loop, in a page of the page map. Its first word is replaced by kNew. An iteration counts the instruction it executed (x1 old,
// x2 new) and itself (x9). Once the flag, which the writer sets after its store, is seen, x10 keeps the old count of that moment (x11 says it has,
// as x10 may be 0) and the loop runs 999 more iterations, each after a taken branch: a check point.
const uint32_t kReader[] = {
  0x91000421,   // add x1, x1, #1          (the word the writer replaces)
  0xc89ffd01,
  0x91000529,   // add x9, x9, #1
  0xc8dffcc4,   // ldar x4, [x6]
  0xb4ffff84,
  0xb500006b,   // cbnz x11, the add of x7
  0xaa0103ea,   // mov x10, x1
  0xd280002b,   // mov x11, #1
  0x910004e7,   // add x7, x7, #1
  0xf10fa0ff,   // cmp x7, #1000
  0x54fffec1,
  kSvc0,
};
const uint32_t kNew = 0x91000442;   // add x2, x2, #1
const uint32_t kWriter[] = {
  0xb9000001,   // str w1, [x0]
  0xc89ffc62,   // stlr x2, [x3]
  kSvc0,
};
const int kCodePage = 40;

void store_over_running_code(bool grouped) {
  for (int n : kCpus) {
    if (grouped && n != 2) continue;
    CAPTURE(n);
    Bed b; bed_new(&b, n);
    const uint64_t code = page(kCodePage);
    REQUIRE_EQ(armu_mem_map(b.e, code, kP, ARMU_PROT_R | ARMU_PROT_W | ARMU_PROT_X, NULL), ARMU_OK);
    put_words(&b, kBase, kWriter, 3);
    uint64_t entry = code;
    uint64_t old_runs = 0;
#ifdef ARMU_HAS_JIT
    if (grouped) {
      const armu_jit_group_config cfg = {{sizeof(armu_jit_group_config), 0, 0}, ARMU_JIT_GROUP_PAGES};
      REQUIRE_EQ(armu_jit_enable(b.e, &cfg.base), ARMU_OK);
      entry = code - kP;
      REQUIRE_EQ(armu_mem_map(b.e, entry, kP, ARMU_PROT_R | ARMU_PROT_W | ARMU_PROT_X, NULL), ARMU_OK);
      const uint32_t branch = 0x14000400;  // b .+4096
      put_words(&b, entry, &branch, 1);
    }
    const int rounds = 100;   // the readers' page compiled again on every worker in every round, and freed in the next
#else
    const int rounds = 20;
#endif
    for (int round = 0; round < rounds; round++) {
      CAPTURE(round);
#ifdef ARMU_JIT_TRACE
      if (grouped && round == 2) {
        REQUIRE_EQ(armu_jit_after_restore(b.e), ARMU_OK);
        REQUIRE_EQ(armu_jit_slots_again(), ARMU_OK);
      }
#endif
      put_words(&b, code, kReader, 12);
      host_word(&b, kFlag)->store(0);
      Gate gate(n);
      std::vector<Run> runs(n);
      std::vector<std::thread> threads;
      for (int i = 1; i < n; i++) {
        armu_cpu_state *st = start_at(b.cpus[i], entry);
        st->x[6] = kFlag;
        st->x[8] = kFlag + 8 * i;
        host_word(&b, st->x[8])->store(0);
        threads.emplace_back(run_cpu, b.cpus[i], &gate, &runs[i]);
      }
      armu_cpu_state *w = start_at(b.cpus[0], kBase);
      w->x[0] = code; w->x[1] = kNew; w->x[2] = 1; w->x[3] = kFlag;
      gate.pass();
      for (int i = 1; i < n; i++) wait_while([&] { return host_word(&b, kFlag + 8 * i)->load() == 0; });
      runs[0].rc = armu_cpu_run(b.cpus[0], 0, 0, &runs[0].ev);
      for (std::thread &t : threads) t.join();
      CHECK_EQ(runs[0].rc, ARMU_OK);
      CHECK_EQ(runs[0].ev.kind, ARMU_EV_SYSCALL);
      for (int i = 1; i < n; i++) {
        CAPTURE(i);
        const armu_cpu_state *st = armu_cpu_state_ptr(b.cpus[i]);
        CHECK_EQ(runs[i].rc, ARMU_OK);
        CHECK_EQ(runs[i].ev.kind, ARMU_EV_SYSCALL);
        CHECK_EQ(st->x[1] + st->x[2], st->x[9]);   // each iteration executed the old or the new instruction, nothing else
        CHECK_EQ(st->x[11], 1);                    // the flag was seen
        CHECK_EQ(st->x[1], st->x[10]);             // and no old one after a check point that followed the flag
        CHECK_GE(st->x[2], 999);
        old_runs += st->x[1];
      }
    }
    CHECK_GT(old_runs, 0);   // the readers ran the old instruction before the store, so the change happened under them
#ifdef ARMU_HAS_JIT
    const armu_jit_counters c = jit_counters(&b);
    if (all_numbered(n)) CHECK_GE(c.pages_compiled, (uint64_t) rounds * (n - 1));   // the readers ran compiled code of their own in every round
    // Every slot a page that went held was empty again when it was taken next. A reader that compiles its page while the store retires it finds
    // the page gone, which is no refusal (jit/container.rs, compile_page).
    CHECK_EQ(c.pages_refused, 0);
    CHECK_EQ(c.pages_no_slot, 0);
#endif
  }
}

TEST_CASE("test_a_guest_store_over_an_instruction_reaches_the_cpus_that_execute_it_at_their_next_check_point") {
  store_over_running_code(false);
}

#ifdef ARMU_HAS_JIT
TEST_CASE("test_a_guest_store_retires_a_group_member_on_a_running_worker") {
  store_over_running_code(true);
}
#endif

// ---- (c') another thread unmaps the page the cpus execute ----

// The cpus' loop, in a page of the page map: each counts into its own word.
const uint32_t kCount[] = {
  0x91000421,   // add x1, x1, #1
  0xf9000001,   // str x1, [x0]
  0x17fffffe,   // b the add
};
const int kLoopPage = 44;
const int kTallyPage = 52;

TEST_CASE("test_no_cpu_executes_a_page_after_the_unmap_of_it_returns") {
  for (int n : kCpus) {
    CAPTURE(n);
    Bed b; bed_new(&b, n);
    const uint64_t code = page(kLoopPage), tally = page(kTallyPage);
    REQUIRE_EQ(armu_mem_map(b.e, tally, kP, ARMU_PROT_R | ARMU_PROT_W, NULL), ARMU_OK);
    void *counts = nullptr;
    REQUIRE_EQ(armu_mem_host_ptr(b.e, tally, kP, &counts), ARMU_OK);
    for (int round = 0; round < 30; round++) {
      CAPTURE(round);
      REQUIRE_EQ(armu_mem_map(b.e, code, kP, ARMU_PROT_R | ARMU_PROT_W | ARMU_PROT_X, NULL), ARMU_OK);
      put_words(&b, code, kCount, 3);
      memset(counts, 0, 8 * n);
      Gate gate(n + 1);
      std::vector<Run> runs(n);
      std::vector<std::thread> threads;
      for (int i = 0; i < n; i++) {
        armu_cpu_state *st = start_at(b.cpus[i], code);
        st->x[0] = tally + 8 * i;
        threads.emplace_back(run_cpu, b.cpus[i], &gate, &runs[i]);
      }
      gate.pass();
      for (int i = 0; i < n; i++) {   // every cpu runs the loop
        wait_while([&] { return __atomic_load_n((uint64_t *) counts + i, __ATOMIC_RELAXED) < 1000; });
      }
      REQUIRE_EQ(armu_mem_unmap(b.e, code, kP), ARMU_OK);
      std::vector<uint64_t> at_unmap(n);
      for (int i = 0; i < n; i++) at_unmap[i] = __atomic_load_n((uint64_t *) counts + i, __ATOMIC_RELAXED);
      for (std::thread &t : threads) t.join();
      for (int i = 0; i < n; i++) {
        CAPTURE(i);
        CHECK_EQ(runs[i].rc, ARMU_OK);
        CHECK_EQ(runs[i].ev.kind, ARMU_EV_FAULT);
        CHECK_EQ(runs[i].ev.code & ARMU_FAULT_KIND_MASK, ARMU_FAULT_FETCH);
        CHECK_EQ(__atomic_load_n((uint64_t *) counts + i, __ATOMIC_RELAXED), at_unmap[i]);   // no store of the loop after the unmap returned
      }
    }
#ifdef ARMU_HAS_JIT
    const armu_jit_counters c = jit_counters(&b);
    if (all_numbered(n)) CHECK_GE(c.pages_compiled, (uint64_t) 30 * n);   // every cpu ran the loop compiled, in every round
    CHECK_EQ(c.pages_refused, 0);
#endif
  }
}

// ---- (d) a stop request from another thread ----

// Half the cpus run a loop of three instructions; the others a straight line of two pages, whose only check points are the page crossing and
// the branch back. Each stores its count to a word of its own, by which the requester sees that it runs.
const uint32_t kTight[] = {
  0x91000421,   // add x1, x1, #1
  0xf9000001,   // str x1, [x0]
  0x17fffffe,   // b the add
};
const uint64_t kLine = kBase + 0x2000;
const int kLineWords = 2048;
const int kCountPage = 48;

void put_line(Bed *b) {
  std::vector<uint32_t> w(kLineWords + 1, 0x91000421);   // add x1, x1, #1
  w[kLineWords - 1] = 0xf9000001;                         // str x1, [x0]
  w[kLineWords] = 0x14000000 | ((uint32_t) -kLineWords & 0x3ffffff);   // b kLine
  put_words(b, kLine, w.data(), w.size());
}

void run_until_stopped(armu_cpu *c, Gate *g, Run *r, Progress *done) {
  g->pass();
  r->rc = armu_cpu_run(c, 0, 0, &r->ev);
  done->set(1);
}

TEST_CASE("test_a_stop_request_from_another_thread_ends_the_run_of_that_cpu_alone") {
  for (int n : kCpus) {
    CAPTURE(n);
    Bed b; bed_new(&b, n);
    put_words(&b, kBase, kTight, 3);
    put_line(&b);
    REQUIRE_EQ(armu_mem_map(b.e, page(kCountPage), kP, ARMU_PROT_R | ARMU_PROT_W, NULL), ARMU_OK);
    void *counts = nullptr;
    REQUIRE_EQ(armu_mem_host_ptr(b.e, page(kCountPage), kP, &counts), ARMU_OK);
    std::vector<Run> runs(n);
    std::vector<Progress> done(n);
    std::vector<std::thread> threads;
    Gate gate(n + 1);
    for (int i = 0; i < n; i++) {
      armu_cpu_state *st = start_at(b.cpus[i], i % 2 == 0 ? kBase : kLine);
      st->x[0] = page(kCountPage) + 8 * i;
      threads.emplace_back(run_until_stopped, b.cpus[i], &gate, &runs[i], &done[i]);
    }
    gate.pass();
    for (int i = 0; i < n; i++) {   // every cpu runs
      wait_while([&] { return __atomic_load_n((uint64_t *) counts + i, __ATOMIC_RELAXED) == 0; });
    }
    int early = 0;
    for (int i = 0; i < n; i++) {
      CAPTURE(i);
      std::vector<uint64_t> before(n);
      for (int j = i + 1; j < n; j++) before[j] = __atomic_load_n((uint64_t *) counts + j, __ATOMIC_RELAXED);
      armu_cpu_request_stop(b.cpus[i]);
      done[i].wait(1);
      for (int j = i + 1; j < n; j++) {
        wait_while([&] { return !done[j].load() && __atomic_load_n((uint64_t *) counts + j, __ATOMIC_RELAXED) <= before[j]; });
        early += done[j].load();
      }
    }
    for (std::thread &t : threads) t.join();
    CHECK_EQ(early, 0);
    for (const Run &r : runs) {
      CHECK_EQ(r.rc, ARMU_OK);
      CHECK_EQ(r.ev.kind, ARMU_EV_YIELD);
      CHECK_EQ(r.ev.code, ARMU_YIELD_STOP_REQUEST);
    }
  }
}

// armu_event.ran of each kind of event, on a thread of its own: with compiled code in the build that has it, and on the interpreter.
TEST_CASE("test_ran_of_each_event_is_the_same_on_compiled_code_and_on_the_interpreter") {
  for (bool compile : {true, false}) {
    CAPTURE(compile);
    Bed b; bed_new(&b, 1, compile);
    std::thread([&] { check_ran_of_each_event(b.e, b.cpus[0]); }).join();
#ifdef ARMU_HAS_JIT
    if (compile) CHECK_GT(jit_counters(&b).insns, 0);
#endif
  }
}

#ifdef ARMU_HAS_JIT
// ---- (e) compiled code on several workers at once ----

// A xorshift of x1, iters times, summed into x2.
const uint32_t kXorshift[] = {
  0xca013421,   // eor x1, x1, x1, lsl #13
  0xca411c21,   // eor x1, x1, x1, lsr #7
  0xca014421,   // eor x1, x1, x1, lsl #17
  0x8b010042,   // add x2, x2, x1
  0xf10004a5,   // subs x5, x5, #1
  0x54ffff61,   // b.ne the first eor
  kSvc0,
};

void xorshift(uint64_t iters, uint64_t *x, uint64_t *sum) {
  for (uint64_t k = 0; k < iters; k++) {
    *x ^= *x << 13;
    *x ^= *x >> 7;
    *x ^= *x << 17;
    *sum += *x;
  }
}

TEST_CASE("test_cpus_on_workers_run_compiled_code_of_their_own_with_the_results_of_the_interpreter") {
  const uint64_t iters = 300000;
  for (int n : {2, 8}) {
    CAPTURE(n);
    Bed b; bed_new(&b, n);
    put_words(&b, kBase, kXorshift, 7);
    Gate gate(n), finished(n);
    std::vector<Run> runs(n);
    std::vector<std::thread> threads;
    for (int i = 0; i < n; i++) {
      armu_cpu_state *st = start_at(b.cpus[i], kBase);
      st->x[1] = 0x9e3779b97f4a7c15ull * (i + 1); st->x[5] = iters;
      threads.emplace_back([&, i] {
        run_cpu(b.cpus[i], &gate, &runs[i]);
        finished.pass();   // Keep each worker's number until every cpu has run.
      });
    }
    for (std::thread &t : threads) t.join();
    for (int i = 0; i < n; i++) {
      CAPTURE(i);
      uint64_t x = 0x9e3779b97f4a7c15ull * (i + 1), sum = 0;
      xorshift(iters, &x, &sum);
      const armu_cpu_state *st = armu_cpu_state_ptr(b.cpus[i]);
      CHECK_EQ(runs[i].rc, ARMU_OK);
      CHECK_EQ(runs[i].ev.kind, ARMU_EV_SYSCALL);
      CHECK_EQ(st->x[1], x);
      CHECK_EQ(st->x[2], sum);
    }
    const armu_jit_counters c = jit_counters(&b);
    // Each worker with a number compiled the page into its own table, and ran every instruction of the loop compiled; each worker's count
    // reached the engine's.
    const uint64_t numbered = std::min<uint64_t>(n, kWorkers);
    CHECK_GE(c.pages_compiled, numbered);
    CHECK_EQ(c.pages_refused, 0);
    CHECK_EQ(c.insns, 6 * iters * numbered);
  }
}

// ---- (f) code compiled ahead of time, installed in every worker ----

struct Release {
  armu_engine *engine;
  uint32_t slot, count;
  bool operator==(const Release &) const = default;
};
struct ReleaseLog {
  std::vector<Release> entries;
  static inline thread_local ReleaseLog *active = nullptr;
  ReleaseLog *previous = active;
  ReleaseLog() { active = this; }
  ~ReleaseLog() { active = previous; }
};
extern "C" EMSCRIPTEN_KEEPALIVE void armu_test_observe_release(armu_engine *e, uint32_t slot, uint32_t count) {
  if (ReleaseLog::active) ReleaseLog::active->entries.push_back({e, slot, count});
}

EM_JS(uint32_t, library_first_js, (), { return armuJitRange.first; });

// Each page an engine of this worker records, as a JSON line appended to the file to.
EM_JS(void, record_to_js, (const char *to), {
  const fs = require('fs'), file = UTF8ToString(Number(to)), hex = (b) => Buffer.from(b).toString('hex');
  const header = (h) => Object.fromEntries(Object.entries(h).map(([k, v]) => [k, typeof v === 'bigint' ? String(v) : v]));
  Module['armuserAotRecord'] = (p) => fs.appendFileSync(file, JSON.stringify({ key: p.key, base: String(p.base), code: hex(p.code), words: hex(p.words),
    header: header(p.header) }) + String.fromCharCode(10));
});
// Module.armuserAot of this worker: the bundle in the file, compiled here once.
EM_JS(void, bundle_js, (const char *file), {
  const name = UTF8ToString(Number(file)), compiled = (globalThis.armuBundles ??= new Map());
  if (!compiled.has(name)) compiled.set(name, new WebAssembly.Module(require('fs').readFileSync(name)));
  Module['armuserAot'] = [compiled.get(name)];
});

// The xorshift loop, after which the cpu waits until the word at x7 is not 0: the program of the bundles, whose first worker runs until the host
// lets it end. A cpu with x7 at its first word ends at once.
const uint32_t kXorshiftWait[] = {
  0xca013421,   // eor x1, x1, x1, lsl #13
  0xca411c21,   // eor x1, x1, x1, lsr #7
  0xca014421,   // eor x1, x1, x1, lsl #17
  0x8b010042,   // add x2, x2, x1
  0xf10004a5,   // subs x5, x5, #1
  0x54ffff61,   // b.ne the first eor
  0xc8dffce6,   // ldar x6, [x7]
  0xb4ffffe6,   // cbz x6, the ldar
  kSvc0,
};

// The cpu c at the start of the bundles' program, from x1 for iters rounds, waiting at its end for the word at wait.
void start_wait(armu_cpu *c, uint64_t x1, uint64_t iters, uint64_t wait) {
  armu_cpu_state *st = start_at(c, kBase);
  st->x[1] = x1; st->x[5] = iters; st->x[7] = wait;
}

// Whether the run of a cpu that started from x1 for iters rounds ended at its svc with the results of the C loop.
bool xorshift_ended(armu_cpu *c, const Run &r, uint64_t x1, uint64_t iters) {
  uint64_t x = x1, sum = 0;
  xorshift(iters, &x, &sum);
  const armu_cpu_state *st = armu_cpu_state_ptr(c);
  return r.rc == ARMU_OK && r.ev.kind == ARMU_EV_SYSCALL && st->x[1] == x && st->x[2] == sum;
}

// The bundles' program on the calling thread, from x1 = 1, for iters rounds: whether it ended with the results of the C loop.
bool bundle_runs(armu_cpu *c, uint64_t iters) {
  start_wait(c, 1, iters, kBase);
  Run r;
  r.rc = armu_cpu_run(c, 0, 0, &r.ev);
  return xorshift_ended(c, r, 1, iters);
}

// With ARMUSER_THREADS_RECORD: the pages of the bundles' program that a cpu compiles, one JSON line each in that file, for
// the threads bundle fixture.
TEST_CASE("test_record_the_pages_of_the_xorshift_loop" * doctest::skip(env("ARMUSER_THREADS_RECORD").empty())) {
  record_to_js(env("ARMUSER_THREADS_RECORD").c_str());
  Bed b; bed_new(&b, 1);
  REQUIRE_EQ(armu_jit_record(b.e, 1), ARMU_OK);
  put_words(&b, kBase, kXorshiftWait, 9);
  CHECK(bundle_runs(b.cpus[0], 1000));
  put_words(&b, kBase + kP, &kSvc0, 1);
  start_at(b.cpus[0], kBase + kP);
  armu_event ev{};
  REQUIRE_EQ(armu_cpu_run(b.cpus[0], 0, 0, &ev), ARMU_OK);
  REQUIRE_EQ(jit_counters(&b).pages_compiled, 2);
  REQUIRE_EQ(armu_jit_enable(b.e, &kCompileAtFirstEntry), ARMU_OK);
  start_wait(b.cpus[0], 1, 1, kBase);
  armu_cpu_state_ptr(b.cpus[0])->pc += 4;
  REQUIRE_EQ(armu_cpu_run(b.cpus[0], 0, 0, &ev), ARMU_OK);
  REQUIRE_EQ(ev.kind, ARMU_EV_SYSCALL);
}

// Module.armuserAot of the calling worker: the bundle in the file, compiled here; then armu_aot_install_modules.
int32_t install_bundle(armu_engine *e, const std::string &file) {
  bundle_js(file.c_str());
  return armu_aot_install_modules(e);
}

TEST_CASE("test_reinstall_with_the_same_index_replaces_the_loaded_dispatcher" * doctest::skip(env("ARMUSER_THREADS_BUNDLES").empty())) {
  const std::string dir = env("ARMUSER_THREADS_BUNDLES");
  Bed b; bed_new(&b, 1, false);
  put_words(&b, kBase, kXorshiftWait, 9);
  REQUIRE_EQ(install_bundle(b.e, dir + "/shared.wasm"), ARMU_OK);
  REQUIRE(bundle_runs(b.cpus[0], 1));
  const auto enter_word_one = [&] {
    start_wait(b.cpus[0], 1, 1, kBase);
    armu_cpu_state_ptr(b.cpus[0])->pc += 4;
    armu_event ev{};
    REQUIRE_EQ(armu_cpu_run(b.cpus[0], 0, 0, &ev), ARMU_OK);
    REQUIRE_EQ(ev.kind, ARMU_EV_SYSCALL);
  };
  enter_word_one();
  REQUIRE_EQ(jit_counters(&b).misses, 1);
  REQUIRE_EQ(jit_counters(&b).aot_loads, 1);
  REQUIRE_EQ(install_bundle(b.e, dir + "/replacement.wasm"), ARMU_OK);
  enter_word_one();
  CHECK_EQ(jit_counters(&b).misses, 1);
  CHECK_EQ(jit_counters(&b).aot_loads, 2);
}

// With ARMUSER_THREADS_BUNDLES (below): a worker that ran a cpu of the engine before it installed the bundle runs the bundle's code after it
// installs it, as one that installed first does, and its first run counted no page whose words differ.
TEST_CASE("test_a_worker_that_ran_before_it_installed_runs_the_bundle_after" * doctest::skip(env("ARMUSER_THREADS_BUNDLES").empty())) {
  const std::string shared = env("ARMUSER_THREADS_BUNDLES") + "/shared.wasm";
#ifdef ARMU_JIT_TRACE
  const uint64_t iters = 10000;
#else
  const uint64_t iters = 100000;
#endif
  Bed b; bed_new(&b, 2, false);
  put_words(&b, kBase, kXorshiftWait, 9);
  REQUIRE_EQ(install_bundle(b.e, shared), ARMU_OK);
  CHECK(bundle_runs(b.cpus[0], iters));
  REQUIRE_GE(jit_counters(&b).aot_loads, 1);
  bool before_ok = false, after_ok = false;
  int32_t installed = -1;
  armu_jit_counters before{}, after{};
  before.size = after.size = sizeof before;
  std::thread([&] {
    before_ok = bundle_runs(b.cpus[1], iters);   // interpreted: the modules are not this worker's yet
    armu_jit_stats(b.e, &before);
    installed = install_bundle(b.e, shared);
    after_ok = bundle_runs(b.cpus[1], iters);
    armu_jit_stats(b.e, &after);
  }).join();
  CHECK(before_ok);
  CHECK_EQ(installed, ARMU_OK);
  CHECK(after_ok);
  CHECK_EQ(after.aot_mismatches, 0);
  CHECK_GE(after.aot_loads, 2);   // the worker made its own instance of the bundle
  CHECK_GE(after.insns - before.insns, 6 * iters * 9 / 10);   // compiled
}

// The first worker installs and runs, and waits at the end of its program until the host lets it end; each other installs once the first runs
// from the bundle, while it runs, and then runs too. The threads end together, so that each is a worker of its own.
void install_and_run(armu_cpu *c, armu_engine *e, const std::string *file, bool first, Run *r, int32_t *installed, Progress *ran, Gate *end) {
  *installed = install_bundle(e, *file);
  r->rc = armu_cpu_run(c, 0, 0, &r->ev);
  if (!first) ran->advance();
  end->pass();
}

// With ARMUSER_THREADS_BUNDLES, the directory where the threads bundle fixture put shared.wasm, packed from the pages of this build, and plain.wasm,
// from those of a core without shared memory.
TEST_CASE("test_workers_run_a_bundle_each_installs_and_refuse_one_of_a_core_without_shared_memory" * doctest::skip(env("ARMUSER_THREADS_BUNDLES").empty())) {
  const std::string dir = env("ARMUSER_THREADS_BUNDLES");
  const uint64_t iters = 100000;
  for (int n : {2, 8}) {
    CAPTURE(n);
    Bed b; bed_new(&b, n, false);
    put_words(&b, kBase, kXorshiftWait, 9);
    write64_zero(&b, kFlag);
    const std::string shared = dir + "/shared.wasm";
    std::vector<Run> runs(n);
    std::vector<int32_t> installed(n, -1);
    std::vector<std::thread> threads;
    Progress ran;
    Gate end(n);
    for (int i = 0; i < n; i++) {
      start_wait(b.cpus[i], 0x9e3779b97f4a7c15ull * (i + 1), iters, i == 0 ? kFlag : kBase);
      threads.emplace_back(install_and_run, b.cpus[i], b.e, &shared, i == 0, &runs[i], &installed[i], &ran, &end);
      if (i == 0) {
        armu_jit_counters k{};
        k.size = sizeof k;
        wait_while([&] { return armu_jit_stats(b.e, &k) == ARMU_OK && k.aot_loads == 0; });
      }
    }
    ran.wait(n - 1);
    host_word(&b, kFlag)->store(1);   // the others installed and ran while the first ran: it may end
    for (std::thread &t : threads) t.join();
    for (int i = 0; i < n; i++) {
      CAPTURE(i);
      CHECK_EQ(installed[i], ARMU_OK);
      CHECK(xorshift_ended(b.cpus[i], runs[i], 0x9e3779b97f4a7c15ull * (i + 1), iters));
    }
    const armu_jit_counters c = jit_counters(&b);
    const uint64_t numbered = std::min<uint64_t>(n, kWorkers);   // the others run the interpreter
    CHECK_EQ(c.pages_compiled, 0);
    CHECK_GE(c.aot_loads, numbered);     // each worker with a number made its own instance of the bundle
    CHECK_GE(c.aot_matches, numbered);
    CHECK_EQ(c.pages_refused, 0);
    CHECK_GE(c.insns, 6 * iters * numbered);
    std::thread([&] { CHECK_EQ(install_bundle(b.e, dir + "/plain.wasm"), ARMU_ERR_FORMAT); }).join();
  }
}

extern "C" uint64_t armu_test_aot_layout(uint32_t workers);
// Module.armuserAot of this worker: the bundle in the file with the layout from in its header (the section armuser.aot) made to, compiled here.
EM_JS(void, bundle_with_layout_js, (const char *file, uint32_t from_lo, uint32_t from_hi, uint32_t to_lo, uint32_t to_hi), {
  const b = new Uint8Array(require('fs').readFileSync(UTF8ToString(Number(file))));
  const from = new Uint8Array(new Uint32Array([from_lo, from_hi]).buffer), to = new Uint8Array(new Uint32Array([to_lo, to_hi]).buffer);
  const at = [];
  for (let i = 0; i + 8 <= b.length; i++) if (from.every((x, k) => b[i + k] === x)) at.push(i);
  if (at.length !== 1) throw new Error(`the layout is ${at.length} times in the bundle, not once`);
  b.set(to, at[0]);
  Module['armuserAot'] = [new WebAssembly.Module(b)];
});

// With ARMUSER_THREADS_BUNDLES: the layout of the header holds ARMUSER_JIT_WORKERS, so that the bundle of this build, as a build with one worker
// more or fewer would have made it, is refused.
TEST_CASE("test_a_bundle_of_a_build_with_another_limit_of_workers_is_refused" * doctest::skip(env("ARMUSER_THREADS_BUNDLES").empty())) {
  const std::string shared = env("ARMUSER_THREADS_BUNDLES") + "/shared.wasm";
  Bed b; bed_new(&b, 1, false);
  armu_aot_build h{};
  REQUIRE_EQ(armu_aot_header(b.e, &h), ARMU_OK);
  REQUIRE_EQ(h.layout, armu_test_aot_layout(kWorkers));
  for (uint32_t other : {kWorkers - 1, kWorkers + 1}) {
    CAPTURE(other);
    const uint64_t to = armu_test_aot_layout(other);
    bundle_with_layout_js(shared.c_str(), (uint32_t) h.layout, (uint32_t) (h.layout >> 32), (uint32_t) to, (uint32_t) (to >> 32));
    CHECK_EQ(armu_aot_install_modules(b.e), ARMU_ERR_FORMAT);
  }
  CHECK_EQ(install_bundle(b.e, shared), ARMU_OK);
}

// Module.armuserAot of the calling worker empty: armu_aot_install_modules clears the engine there.
EM_JS(void, no_bundle_js, (), { Module['armuserAot'] = []; });

// Frees the engine and makes a new one at its address (crates/core/src/api.rs), which no allocator could be relied on to give.
extern "C" int armu_test_engine_renew(armu_engine *e);

// With ARMUSER_THREADS_BUNDLES: a worker installs the bundle for an engine, which the main thread clears and frees; a new engine at the same
// address, with the bundle installed by the main thread alone, runs interpreted in that worker until the worker installs it for the new engine.
TEST_CASE("test_a_worker_runs_no_module_it_installed_for_a_freed_engine_at_the_same_address" * doctest::skip(env("ARMUSER_THREADS_BUNDLES").empty())) {
  const std::string shared = env("ARMUSER_THREADS_BUNDLES") + "/shared.wasm";
  const uint64_t iters = 10000;
  const uint32_t first = library_first_js();
  Bed old, drain; bed_new(&old, 2, false); bed_new(&drain, 1);
  put_words(&drain, kBase, kXorshiftWait, 9);
  put_words(&old, kBase, kXorshiftWait, 9);
  REQUIRE_EQ(install_bundle(old.e, shared), ARMU_OK);
  Progress step;
  Bed b{};
  bool old_ok = false, stale_ok = false, after_ok = false;
  int32_t installed = -1;
  armu_jit_counters stale{}, after{};
  stale.size = after.size = sizeof stale;
  // One thread throughout, so that both engines meet the same worker.
  std::thread worker([&] {
    old_ok = install_bundle(old.e, shared) == ARMU_OK && bundle_runs(old.cpus[1], iters);
    step.set(1);
    step.wait(2);
    {
      ReleaseLog log;
      CHECK(bundle_runs(drain.cpus[0], iters));
      const std::vector<Release> expected = {{drain.e, first, 1}, {drain.e, first + 1, 1}};
      CHECK(std::is_permutation(log.entries.begin(), log.entries.end(), expected.begin(), expected.end()));
    }
    stale_ok = bundle_runs(b.cpus[1], iters);   // the new engine's modules are not this worker's yet
    armu_jit_stats(b.e, &stale);
    installed = install_bundle(b.e, shared);
    after_ok = bundle_runs(b.cpus[1], iters);
    armu_jit_stats(b.e, &after);
  });
  step.wait(1);
  CHECK(old_ok);
  CHECK_GE(jit_counters(&old).aot_loads, 1);
  no_bundle_js();
  REQUIRE_EQ(armu_aot_install_modules(old.e), ARMU_OK);
  const uint64_t old_serial = armu_jit_engine_serial(old.e);
  for (armu_cpu *c : old.cpus) armu_cpu_free(c);
  old.cpus.clear();
  REQUIRE_EQ(armu_test_engine_renew(old.e), ARMU_OK);
  REQUIRE_NE(armu_jit_engine_serial(old.e), old_serial);
  bed_on(&b, std::exchange(old.e, nullptr), 2, false);
  put_words(&b, kBase, kXorshiftWait, 9);
  REQUIRE_EQ(install_bundle(b.e, shared), ARMU_OK);
  step.set(2);
  worker.join();
  CHECK(stale_ok);
  CHECK_EQ(stale.aot_loads, 0);
  CHECK_EQ(stale.aot_mismatches, 0);
  CHECK_EQ(stale.insns, 0);
  CHECK_EQ(installed, ARMU_OK);
  CHECK(after_ok);
  drain.reset();
  CHECK_EQ(after.aot_loads, 1);
  CHECK_GE(after.insns, 6 * iters * 9 / 10);   // compiled
}

// ---- (g) compiled code on workers across a restore ----

extern "C" void armu_test_jit_take_numbers(uint32_t n);

// Adds 1 to x2, x5 times: a loop at kBase + kP, entered at its first word as the xorshift loop is at kBase.
const uint32_t kCountUp[] = {
  0x91000442,   // add x2, x2, #1
  0xf10004a5,   // subs x5, x5, #1
  0x54ffffc1,   // b.ne the add
  kSvc0,
};

// The xorshift loop at kBase from x1 = 1, iters times, on the calling thread: whether it ended at its svc with the results of the C loop.
bool xorshift_runs(armu_cpu *c, uint64_t iters) {
  armu_cpu_state *st = start_at(c, kBase);
  st->x[1] = 1; st->x[5] = iters;
  Run r;
  r.rc = armu_cpu_run(c, 0, 0, &r.ev);
  return xorshift_ended(c, r, 1, iters);
}

// The loop of kCountUp on the calling thread, iters times: whether it ended at its svc with x2 = iters.
bool count_runs(armu_cpu *c, uint64_t iters) {
  armu_cpu_state *st = start_at(c, kBase + kP);
  st->x[5] = iters;
  armu_event ev{};
  return armu_cpu_run(c, 0, 0, &ev) == ARMU_OK && ev.kind == ARMU_EV_SYSCALL && st->x[2] == iters;
}

EM_JS(void, loader_fault, (int kind), {
  if (!kind) {
    globalThis.undoFault();
    delete globalThis.undoFault;
    return;
  }
  const obj = kind === 7 ? Atomics : kind === 6 ? Uint8Array.prototype : kind >= 4 ? wasmTable : WebAssembly;
  const key = ["", "", "Module", "Instance", "set", "grow", "slice", "store"][kind];
  const orig = obj[key];
  globalThis.undoFault = () => { obj[key] = orig; };
  obj[key] = function(...args) {
    if (kind === 7 && (!(args[0] instanceof Uint32Array) || args[0].length !== 2 || args[1] !== 1)) return orig.apply(this, args);
    if (kind === 6) wasmMemory.grow(typeof wasmTable.length === "bigint" ? 4294967296n : 65536);
    if (kind === 4) orig.apply(this, args);
    throw new RangeError("injected loader failure");
  };
});

TEST_CASE("test_loader_faults" * doctest::skip()) {
  static_assert(offsetof(armu_jit_counters, worker_refusals) == 128);
  static_assert(offsetof(armu_jit_counters, load_failures) == 136);
  static_assert(offsetof(armu_jit_counters, last_failure) == 144);
  static_assert(offsetof(armu_jit_counters, failure_serial) == 152);
  static_assert(offsetof(armu_jit_counters, worker_key_failures) == 176);
  for (int kind : {5, 7, 2, 3, 4, 6}) {
    CAPTURE(kind);
    Bed b; bed_new(&b, 1);
    put_words(&b, kBase, kXorshift, 7);
    put_words(&b, kBase + kP, kCountUp, 4);
    bool ok = false;
    armu_jit_counters failed{};
    failed.size = sizeof failed;
    std::thread([&] {
      loader_fault(kind);
      ok = xorshift_runs(b.cpus[0], 100) && xorshift_runs(b.cpus[0], 100);
      loader_fault(0);
      ok = ok && armu_jit_stats(b.e, &failed) == ARMU_OK && count_runs(b.cpus[0], 100);
    }).join();
    CHECK(ok);
    CHECK_EQ(failed.load_failures, 1);
    CHECK_EQ(failed.last_failure, kind);
    CHECK_GT(failed.failure_serial, 0);
    CHECK_EQ(failed.worker_key_failures, 0);
    CHECK_EQ(failed.insns, 0);
    CHECK_EQ(failed.code_bytes, 0);
    CHECK_EQ(jit_counters(&b).live_pages, 1);
    CHECK_EQ(armu_jit_disable(b.e), ARMU_OK);
    CHECK_EQ(jit_counters(&b).code_bytes, 0);
  }
}

TEST_CASE("test_sweep_resets_another_workers_load_backoff") {
  Bed b; bed_new(&b, 1);
  put_words(&b, kBase, kXorshift, 7);
  put_words(&b, kBase + kP, kCountUp, 4);
  Gate failed(2), swept(2);
  bool ok = false;
  std::thread worker([&] {
    loader_fault(2);
    ok = xorshift_runs(b.cpus[0], 10) && count_runs(b.cpus[0], 10);
    loader_fault(0);
    failed.pass();
    swept.pass();
    ok = ok && count_runs(b.cpus[0], 10);
  });
  failed.pass();
  CHECK_EQ(jit_counters(&b).load_failures, 2);
  CHECK_EQ(armu_jit_enable(b.e, &kCompileAtFirstEntry), ARMU_OK);
  swept.pass();
  worker.join();
  CHECK(ok);
  CHECK_EQ(jit_counters(&b).live_pages, 1);
}

TEST_CASE("test_eight_workers_fill_the_compiled_byte_limit" * doctest::skip(kWorkers < 8)) {
  constexpr int n = 8;
  uint64_t bytes;
  {
    Bed b; bed_new(&b, 1);
    put_words(&b, kBase + kP, kCountUp, 4);
    REQUIRE(count_runs(b.cpus[0], 10));
    bytes = jit_counters(&b).code_bytes;
    REQUIRE_GT(bytes, 0);
  }
  Bed b; bed_new(&b, n, false);
  for (int i = 0; i < 16; i++) put_words(&b, kBase + i * kP, kCountUp, 4);
  armu_jit_config cfg = kCompileAtFirstEntry;
  cfg.max_code_bytes = bytes * 96;
  for (int round = 0; round < 8; round++) {
    REQUIRE_EQ(armu_jit_enable(b.e, &cfg), ARMU_OK);
    Gate gate(n);
    std::vector<std::thread> threads;
    std::atomic<int> bad{0};
    for (int i = 0; i < n; i++) threads.emplace_back([&, i] {
      gate.pass();
      for (int j = 0; j < 64; j++) {
        auto *st = start_at(b.cpus[i], kBase + (j % 16) * kP);
        st->x[5] = 100;
        armu_event ev{};
        if (armu_cpu_run(b.cpus[i], 0, 0, &ev) != ARMU_OK || ev.kind != ARMU_EV_SYSCALL || st->x[2] != 100) bad++;
      }
    });
    for (auto &t : threads) t.join();
    const auto stats = jit_counters(&b);
    CHECK_EQ(bad.load(), 0);
    CHECK_EQ(stats.load_failures, 0);
    CHECK_GT(stats.pages_over_budget, 0);
    CHECK_LE(stats.code_bytes, cfg.max_code_bytes);
    CHECK_GT(stats.code_bytes + bytes * 2, cfg.max_code_bytes);
    REQUIRE_EQ(armu_jit_disable(b.e), ARMU_OK);
    CHECK_EQ(jit_counters(&b).code_bytes, 0);
    REQUIRE_EQ(armu_jit_slots_again(), ARMU_OK);
  }
}

// What a program does once it has written a snapshot of its memory back, here its own memory as it is: the engine forgets its compiled code,
// and the instance its range, which it takes from the library again.
void restore(Bed *b) {
  REQUIRE_EQ(armu_jit_after_restore(b->e), ARMU_OK);
  REQUIRE_EQ(armu_jit_slots_again(), ARMU_OK);
}

TEST_CASE("test_repeated_compiled_hostcalls_observe_changes_between_runs") {
  Bed b; bed_new(&b, 1);
  const uint32_t words[] = {0xf9400040, 0xd61f0020};  // ldr x0, [x2]; br x1
  put_words(&b, kBase, words, 2);
  REQUIRE_EQ(armu_engine_set_hostcall_region(b.e, kHost, kHostSize), ARMU_OK);
  REQUIRE_EQ(armu_mem_map(b.e, kPm, kP, ARMU_PROT_R | ARMU_PROT_W, nullptr), ARMU_OK);
  const uint64_t value = 42;
  REQUIRE_EQ(armu_mem_write(b.e, kPm, &value, sizeof value), ARMU_OK);
  armu_cpu *c = b.cpus[0];
  auto *st = start_at(c, kBase);
  st->x[1] = kHost;
  st->x[2] = kPm;
  st->x[30] = kBase;
  const auto run = [&](uint64_t budget, uint32_t flags, uint32_t kind, uint32_t code, uint64_t ran, uint64_t pc) {
    armu_event ev, expected{};
    memset(&ev, 0xff, sizeof ev);
    REQUIRE_EQ(armu_cpu_run(c, budget, flags, &ev), ARMU_OK);
    expected.kind = kind;
    expected.code = code;
    expected.addr = kind == ARMU_EV_HOSTCALL ? st->x[1] : 0;
    expected.ran = ran;
    CHECK_EQ(memcmp(&ev, &expected, sizeof ev), 0);
    CHECK_EQ(st->pc, pc);
  };
  run(0, 0, ARMU_EV_HOSTCALL, 0, 2, kBase);
  st->x[1] += 4;
  run(0, 0, ARMU_EV_HOSTCALL, 0, 2, kBase);
  CHECK_EQ(jit_counters(&b).insns, 4);
  armu_cpu_request_stop(c);
  run(0, 0, ARMU_EV_YIELD, ARMU_YIELD_STOP_REQUEST, 0, kBase);
  run(2, 0, ARMU_EV_YIELD, ARMU_YIELD_BUDGET, 2, kHost + 4);
  run(0, 0, ARMU_EV_HOSTCALL, 0, 0, kBase);
  run(1, ARMU_RUN_EXACT, ARMU_EV_YIELD, ARMU_YIELD_BUDGET, 1, kBase + 4);
  run(0, 0, ARMU_EV_HOSTCALL, 0, 1, kBase);

  int reads = 0;
  auto hook = [](void *p, armu_cpu *cpu, uint32_t kind, uint64_t addr, uint32_t, uint64_t) {
    if (kind == ARMU_MEM_HOOK_READ && addr == kPm && armu_cpu_state_ptr(cpu)->pc == kBase) ++*static_cast<int *>(p);
  };
  REQUIRE_EQ(armu_mem_set_hook(b.e, hook, &reads), ARMU_OK);
  run(0, ARMU_RUN_MEM_HOOK, ARMU_EV_HOSTCALL, 0, 2, kBase);
  CHECK_EQ(st->x[0], value);
  const uint32_t add = 0x91000400;  // add x0, x0, #1
  put_words(&b, kBase, &add, 1);
  run(0, 0, ARMU_EV_HOSTCALL, 0, 2, kBase);
  CHECK_EQ(st->x[0], value + 1);
  restore(&b);
  run(0, 0, ARMU_EV_HOSTCALL, 0, 2, kBase);
  CHECK_EQ(st->x[0], value + 2);
  CHECK_EQ(reads, 1);
}

// Each test below holds in a process of its own as well (cmake/compiled_modules.cmake), where its workers ask for a number for the first time.

// The main thread compiles the xorshift loop into its table before the restore; after it, a thread compiles the counting loop, which the main
// thread then runs. Two workers with one number would share the slot the page holds, and the main thread would enter the xorshift loop's code.
TEST_CASE("test_restore_no_two_workers_share_a_number_after_it") {
  const uint64_t iters = 1000;
  Bed b; bed_new(&b, 2);
  put_words(&b, kBase, kXorshift, 7);
  put_words(&b, kBase + kP, kCountUp, 4);
  CHECK(xorshift_runs(b.cpus[0], iters));
  restore(&b);
  bool counted = false;
  std::thread([&] { counted = count_runs(b.cpus[1], iters); }).join();
  CHECK(counted);
  CHECK(count_runs(b.cpus[0], iters));
}

// All numbers but one are taken: a worker takes the last and runs compiled code, and another, while the first lives, runs the interpreter alone,
// with the results of the C loop.
TEST_CASE("test_a_worker_past_the_limit_runs_the_interpreter_alone") {
  const uint64_t iters = 1000;
  Bed b; bed_new(&b, 2);
  put_words(&b, kBase, kXorshift, 7);
  armu_test_jit_take_numbers(kWorkers - 1);
  Progress step;
  bool last = false;
  uint64_t last_compiled = 0;
  std::thread numbered([&] {
    const uint64_t from = jit_counters(&b).insns;
    last = xorshift_runs(b.cpus[0], iters);
    last_compiled = jit_counters(&b).insns - from;
    step.set(1);
    step.wait(2);
  });
  step.wait(1);
  const armu_jit_counters from = jit_counters(&b);
  bool past = false;
  std::thread([&] { past = xorshift_runs(b.cpus[1], iters); }).join();
  const armu_jit_counters to = jit_counters(&b);
  step.set(2);
  numbered.join();
  CHECK(last);
  CHECK_EQ(last_compiled, 6 * iters);   // compiled
  CHECK(past);
  CHECK_EQ(to.insns - from.insns, 0);   // interpreted
  CHECK_EQ(to.pages_compiled - from.pages_compiled, 0);
}

// With ARMUSER_THREADS_BUNDLES, in a build with more than 32 workers: the main thread, numbered 0 (engine_new gave every number back), runs the
// bundles' program from the bundle, and a thread numbered 32 then runs it from the bundle too. Each worker has a bit of its own for the first time
// it looks a page up among the installed modules (crates/core/src/jit/mod.rs, look); were 32 to share 0's, the thread would run interpreted.
TEST_CASE("test_a_worker_numbered_32_looks_a_page_up_for_itself" * doctest::skip(env("ARMUSER_THREADS_BUNDLES").empty() || kWorkers <= 32)) {
  const std::string shared = env("ARMUSER_THREADS_BUNDLES") + "/shared.wasm";
  const uint64_t iters = 100000;
  Bed b; bed_new(&b, 2, false);
  put_words(&b, kBase, kXorshiftWait, 9);
  REQUIRE_EQ(install_bundle(b.e, shared), ARMU_OK);
  CHECK(bundle_runs(b.cpus[0], iters));
  armu_test_jit_take_numbers(31);
  bool ok = false;
  int32_t installed = -1;
  armu_jit_counters before{}, after{};
  before.size = after.size = sizeof before;
  std::thread([&] {
    installed = install_bundle(b.e, shared);
    armu_jit_stats(b.e, &before);
    ok = bundle_runs(b.cpus[1], iters);
    armu_jit_stats(b.e, &after);
  }).join();
  CHECK_EQ(installed, ARMU_OK);
  CHECK(ok);
  CHECK_GE(after.insns - before.insns, 6 * iters * 9 / 10);   // compiled
}

// Whether the JavaScript worker of the calling thread, which outlives its pthreads, ran the loop interpreted in a round of the test below.
EM_JS(int, ran_interpreted_js, (), { return globalThis.armuRanInterpreted ? 1 : 0; });
EM_JS(void, set_ran_interpreted_js, (int v), { globalThis.armuRanInterpreted = v !== 0; });

// PTHREAD_POOL_SIZE of the program (cmake/compiled_modules.cmake): the threads of a round, all alive at once, run on every worker of the pool.
const int kPool = 12;

// Numbers free while the test below runs, fewer than kPool at any limit: the others are taken first.
const uint32_t kFree = std::min<uint32_t>(kWorkers, kPool - 4);

// Rounds of kPool threads, more than kFree, each alive until all of its round ran the xorshift loop on a cpu of each of two engines, one run
// at a time, and then giving its number back (armu_jit_worker_end) before it ends. In every round the first kFree to run get compiled code and
// the others run the interpreter alone, all with the results of the C loop. The threads on the workers that ran interpreted in the round before
// run first: a number kept by a worker that ended would leave them none. Each engine keeps its decoded pages across the rounds, so a worker that
// takes a number another gave back would call the old worker's slots if a page still named them.
TEST_CASE("test_workers_that_end_give_their_numbers_to_the_workers_after_them") {
  const uint64_t iters = 1000;
  Bed one, two;
  bed_new(&one, kPool);
  bed_new(&two, kPool);
  for (Bed *b : {&one, &two}) put_words(b, kBase, kXorshift, 7);
  armu_test_jit_take_numbers(kWorkers - kFree);
  for (int round = 0; round < 3; round++) {
    CAPTURE(round);
    // New cpus, whose first run enters compiled code at its first instruction (a later one starts at the page its last run ended in).
    for (Bed *b : {&one, &two}) {
      for (armu_cpu *&c : b->cpus) {
        armu_cpu_free(c);
        c = nullptr;
        REQUIRE_EQ(armu_cpu_new(b->e, &c), ARMU_OK);
      }
    }
    std::mutex mutex;
    std::condition_variable changed;
    int alive = 0, early_left = 0, order = 0;
    Gate finished(kPool);
    std::vector<int> rank(kPool, -1);
    std::vector<uint64_t> compiled(2 * kPool, 0);
    std::vector<char> ok(2 * kPool, 0);
    std::vector<std::thread> threads;
    for (int i = 0; i < kPool; i++) {
      threads.emplace_back([&, i] {
        const bool first = ran_interpreted_js();
        std::unique_lock lock(mutex);
        if (first) ++early_left;
        if (++alive == kPool) changed.notify_all();
        changed.wait(lock, [&] { return alive == kPool && (first || early_left == 0); });
        rank[i] = order++;
        Bed *beds[] = {&one, &two};
        for (int k = 0; k < 2; k++) {
          const uint64_t from = jit_counters(beds[k]).insns;
          ok[2 * i + k] = xorshift_runs(beds[k]->cpus[i], iters);
          compiled[2 * i + k] = jit_counters(beds[k]).insns - from;
        }
        set_ran_interpreted_js(compiled[2 * i] == 0);
        if (first && --early_left == 0) changed.notify_all();
        lock.unlock();
        finished.pass();
        armu_jit_worker_end();
      });
    }
    for (std::thread &t : threads) t.join();
    for (int i = 0; i < kPool; i++) {
      CAPTURE(i);
      CAPTURE(rank[i]);
      const uint64_t want = rank[i] < (int) kFree ? 6 * iters : 0;
      for (int k = 0; k < 2; k++) {
        CHECK(ok[2 * i + k]);
        CHECK_EQ(compiled[2 * i + k], want);
      }
    }
  }
}

// The token the calling worker claims its numbers with (crates/core/armuser_jit.js, armu_jit_worker), lo odd, in place of a random one; and the
// random ones again.
EM_JS(void, set_token_js, (uint32_t lo, uint32_t hi), {
  globalThis.armuCrypto ??= Object.getOwnPropertyDescriptor(globalThis, 'crypto');
  Object.defineProperty(globalThis, 'crypto', { value: { getRandomValues: (a) => { a[0] = lo; a[1] = hi; return a; } }, configurable: true, writable: true });
});
EM_JS(void, random_tokens_js, (), { Object.defineProperty(globalThis, 'crypto', globalThis.armuCrypto); });

// A token is two words: a worker of the restored instance claims the number a worker had before the restore with a token whose first word is that
// worker's too. The worker from before must still find that its number went, or it would run the code of its old table for a page of the other's
// slot: here the xorshift loop's, compiled into the first slot before the restore, for the counting loop, compiled into the first slot after it.
TEST_CASE("test_restore_a_token_that_shares_a_word_is_not_the_workers") {
  const uint64_t iters = 1000;
  Bed b; bed_new(&b, 1);
  put_words(&b, kBase, kXorshift, 7);
  put_words(&b, kBase + kP, kCountUp, 4);
  restore(&b);
  Progress step;
  bool first = false, later = false;
  std::thread before([&] {
    set_token_js(0x12345679, 1);
    first = xorshift_runs(b.cpus[0], iters);
    random_tokens_js();
    step.set(1);
    step.wait(2);
    later = count_runs(b.cpus[0], iters);
  });
  step.wait(1);
  restore(&b);
  bool counted = false;
  std::thread([&] {
    set_token_js(0x12345679, 2);
    counted = count_runs(b.cpus[0], iters);
    random_tokens_js();
  }).join();
  step.set(2);
  before.join();
  CHECK(first);
  CHECK(counted);
  CHECK(later);
}

// The memory of the writer holds the numbers its workers took, every one: the restored instance numbers its workers again.
TEST_CASE("test_restore_numbers_the_workers_again") {
  const uint64_t iters = 1000;
  Bed b; bed_new(&b, 1);
  put_words(&b, kBase, kXorshift, 7);
  armu_test_jit_take_numbers(kWorkers);
  restore(&b);
  bool ok = false;
  std::thread([&] { ok = xorshift_runs(b.cpus[0], iters); }).join();
  CHECK(ok);
  CHECK_EQ(jit_counters(&b).insns, 6 * iters);   // compiled
}

TEST_CASE("test_workers_batch_dispatch_misses_independently" * doctest::skip(kWorkers < 2)) {
  Bed b; bed_new(&b, 2);
  const uint32_t words[] = {kSvc0, kSvc0, kSvc0};
  put_words(&b, kBase, words, 3);
  const auto enter = [&](int cpu, unsigned word) {
    start_at(b.cpus[cpu], kBase + 4 * word);
    armu_event ev{};
    return armu_cpu_run(b.cpus[cpu], 0, 0, &ev) == ARMU_OK && ev.kind == ARMU_EV_SYSCALL;
  };
  REQUIRE(enter(0, 0));
  Gate ready(2), missed(2), checked(2);
  bool ok = true;
  std::thread worker([&] {
    ok = enter(1, 0);
    ready.pass();
    missed.pass();
    ok = enter(1, 2) && ok;
    checked.pass();
    armu_jit_worker_end();
  });
  ready.pass();
  for (int i = 0; i < 255; i++) CHECK(enter(0, 1));
  missed.pass();
  checked.pass();
  worker.join();
  CHECK(ok);
  CHECK_EQ(jit_counters(&b).pages_compiled, 2);
  CHECK(enter(0, 1));
  CHECK_EQ(jit_counters(&b).pages_compiled, 3);
}

TEST_CASE("test_group_omits_unreached_page_prefixes") {
  Bed b; bed_new(&b, 1, false);
  const armu_jit_group_config cfg = {{sizeof(cfg), 0, 0}, ARMU_JIT_GROUP_PAGES};
  REQUIRE_EQ(armu_jit_enable(b.e, &cfg.base), ARMU_OK);
  uint32_t words[kP / 4];
  for (auto &word : words) word = 0xf9400020;  // ldr x0, [x1]
  for (int i : {1, 0}) {
    const auto base = kBase + i * kP;
    words[kP / 4 - 1] = i == 0 ? 0x14000400 : 0xd4200000; // branch to the other last word, then brk
    put_words(&b, base, words, kP / 4);
    start_at(b.cpus[0], base + kP - 4);
    armu_event ev{};
    REQUIRE_EQ(armu_cpu_run(b.cpus[0], 0, 0, &ev), ARMU_OK);
    REQUIRE_EQ(ev.code, ARMU_FAULT_BRK);
    REQUIRE_EQ(ev.addr, kBase + 2 * kP - 4);
  }
  const auto counts = jit_counters(&b);
  CHECK_EQ(counts.pages_compiled, 3);
  CHECK_EQ(counts.links, 1);
  CHECK_EQ(counts.misses, 0);
  CHECK_LT(counts.code_bytes, 4096);
}

TEST_CASE("test_grouped_slots_retire_on_each_worker") {
  Bed b; bed_new(&b, 2, false);
  const armu_jit_group_config cfg = {{sizeof(armu_jit_group_config), 0, 0}, ARMU_JIT_GROUP_PAGES};
  REQUIRE_EQ(armu_jit_enable(b.e, &cfg.base), ARMU_OK);
  const uint32_t program[] = {0xd2800020, 0xd4000001};  // mov x0, #1; svc #0
  put_words(&b, kBase, program, 2);
  put_words(&b, kBase + kP, program, 2);
  const auto run = [&](int cpu, uint64_t pc, uint64_t result) {
    armu_cpu_state *st = start_at(b.cpus[cpu], pc);
    armu_event ev{};
    return armu_cpu_run(b.cpus[cpu], 0, 0, &ev) == ARMU_OK && ev.kind == ARMU_EV_SYSCALL && st->x[0] == result;
  };
  REQUIRE(run(0, kBase, 1));
  REQUIRE(run(0, kBase + kP, 1));
  const auto bytes = jit_counters(&b).code_bytes;
  Gate warm(2), written(2);
  bool worker_ok = false;
  std::thread worker([&] {
    worker_ok = run(1, kBase, 1) && run(1, kBase + kP, 1);
    warm.pass();
    written.pass();
    worker_ok = run(1, kBase, 1) && run(1, kBase + kP, 2) && worker_ok;
    armu_jit_worker_end();
  });
  warm.pass();
  armu_jit_counters warm_stats{}, written_stats{};
  warm_stats.size = written_stats.size = sizeof warm_stats;
  const auto warm_rc = armu_jit_stats(b.e, &warm_stats);
  const uint32_t mov = 0xd2800040;  // mov x0, #2
  const auto write_rc = armu_mem_write(b.e, kBase + kP, &mov, sizeof mov);
  const auto written_rc = armu_jit_stats(b.e, &written_stats);
  written.pass();
  worker.join();
  REQUIRE_EQ(write_rc, ARMU_OK);
  REQUIRE_EQ(warm_rc, ARMU_OK);
  REQUIRE_EQ(written_rc, ARMU_OK);
  const unsigned numbered = all_numbered(2) ? 2 : 1;
  CHECK_EQ(warm_stats.live_pages, 2 * numbered);
  CHECK_EQ(warm_stats.pages_compiled, 3 * numbered);
  CHECK_EQ(written_stats.live_pages, numbered);
  CHECK_EQ(written_stats.code_bytes, numbered * bytes);
  CHECK(worker_ok);
  CHECK(run(0, kBase + kP, 2));
  CHECK_EQ(jit_counters(&b).live_pages, 2);
  restore(&b);
  CHECK_EQ(jit_counters(&b).code_bytes, 0);
}

thread_local const std::function<void()> *install_hook;
extern "C" EMSCRIPTEN_KEEPALIVE void armu_test_during_load() { (*install_hook)(); }
EM_JS(void, watch_install_js, (), {
  const set = wasmTable.set;
  wasmTable.set = (k, f) => {
    set.call(wasmTable, k, f);
    if (!f) return;
    wasmTable.set = set;
    globalThis.armuGroupEntry = { k, f };
    _armu_test_during_load();
  };
});
EM_JS(uint32_t, group_slot_js, (), { return Number(globalThis.armuGroupEntry.k); });
EM_JS(int, pending_entry_js, (), {
  const entry = globalThis.armuGroupEntry;
  return entry && wasmTable.get(entry.k) === entry.f ? 1 : 0;
});
EM_JS(int, reused_entry_js, (), {
  const entry = globalThis.armuGroupEntry;
  delete globalThis.armuGroupEntry;
  return entry && wasmTable.get(entry.k) && wasmTable.get(entry.k) !== entry.f ? 1 : 0;
});

EM_JS(int, check_loader_js, (uint8_t *scratch), {
  const { checkJitLoader } = require('./jit_loader.mts');
  const Instance = WebAssembly.Instance;
  try {
    if (typeof armuJitWorker.at !== typeof wasmTable.length) return 0;
    // A funcref table accepts the Wasm export but rejects a JavaScript forwarding function.
    let step;
    WebAssembly.Instance = new Proxy(Instance, {
      construct(target, args) {
        if (args[1]?.env) step = args[1].env.step;
        return Reflect.construct(target, args);
      }
    });
    checkJitLoader({ armu_jit_load: _armu_jit_load, armu_jit_release: _armu_jit_release },
      wasmTable, armuJitWorker.first, armuJitWorker.count, wasmMemory, scratch);
    new WebAssembly.Table({ element: 'anyfunc', initial: 1 }).set(0, step);
    return 1;
  } catch (error) {
    console.error(error);
    return 0;
  } finally {
    WebAssembly.Instance = Instance;
  }
});
TEST_CASE("test_worker_loader_count_range_and_exports") {
  Bed b; bed_new(&b, 1);
  armu_jit_forget_slots();
  REQUIRE_EQ(armu_jit_slots(library_first_js() + 1, 65), ARMU_OK);
  put_words(&b, kBase, kXorshift, 7);
  REQUIRE(xorshift_runs(b.cpus[0], 1));
  REQUIRE_EQ(armu_jit_disable(b.e), ARMU_OK);
  uint8_t scratch[512];
  CHECK(check_loader_js(scratch));
}

TEST_CASE("test_loader_cannot_queue_behind_its_own_mapper") {
  Bed b; bed_new(&b, 1);
  put_words(&b, kBase, &kSvc0, 1);
  REQUIRE_EQ(armu_mem_map(b.e, kPm, kP, ARMU_PROT_R, nullptr), ARMU_OK);
  std::thread mapper;
  int32_t result = -1;
  std::atomic<bool> done{false};
  const std::function<void()> hook = [&] {
    mapper = std::thread([&] {
      result = armu_mem_unmap(b.e, kPm, kP);
      done.store(true);
    });
    uint32_t word;
    int32_t rc;
    wait_while([&] { return (rc = armu_mem_read(b.e, kPm, &word, sizeof word)) == ARMU_OK && !done.load(); });
    CHECK_EQ(rc, ARMU_ERR_UNMAPPED);
    CHECK_FALSE(done.load());
    void *frames[] = {b.mem};
    CHECK_EQ(armu_engine_set_hostcall_region(b.e, kPm, kP), ARMU_ERR_BUSY);
    CHECK_EQ(armu_engine_set_breakpoints(b.e, &kPm, 1), ARMU_ERR_BUSY);
    CHECK_EQ(armu_mem_map_direct(b.e, kBase, kSize, b.mem, ARMU_PROT_R | ARMU_PROT_W | ARMU_PROT_X), ARMU_ERR_BUSY);
    CHECK_EQ(armu_mem_map_frames(b.e, kPm, kP, frames, ARMU_PROT_R), ARMU_ERR_BUSY);
    CHECK_EQ(armu_mem_map(b.e, kPm, kP, ARMU_PROT_R, nullptr), ARMU_ERR_BUSY);
  };
  start_at(b.cpus[0], kBase);
  armu_event ev{};
  install_hook = &hook;
  watch_install_js();
  const int32_t rc = armu_cpu_run(b.cpus[0], 0, 0, &ev);
  install_hook = nullptr;
  REQUIRE(mapper.joinable());
  mapper.join();
  CHECK_EQ(result, ARMU_OK);
  CHECK_EQ(rc, ARMU_OK);
  CHECK_EQ(ev.kind, ARMU_EV_SYSCALL);
  uint32_t word;
  CHECK_EQ(armu_mem_read(b.e, kPm, &word, sizeof word), ARMU_ERR_UNMAPPED);
  CHECK_EQ(armu_mem_map(b.e, kPm, kP, ARMU_PROT_R, nullptr), ARMU_OK);
  CHECK_EQ(armu_jit_disable(b.e), ARMU_OK);
  CHECK_FALSE(reused_entry_js());
}

TEST_CASE("test_nested_ungrouped_load_on_a_shared_worker") {
  Bed b; bed_new(&b, 2);
  put_words(&b, kBase, &kSvc0, 1);
  const auto run = [&](int i) {
    start_at(b.cpus[i], kBase);
    armu_event ev{};
    CHECK_EQ(armu_cpu_run(b.cpus[i], 0, 0, &ev), ARMU_OK);
    CHECK_EQ(ev.kind, ARMU_EV_SYSCALL);
  };
  bool nested = false;
  const std::function<void()> hook = [&] { nested = true; run(1); };
  install_hook = &hook;
  watch_install_js();
  run(0);
  install_hook = nullptr;
  CHECK(nested);
  CHECK_EQ(jit_counters(&b).pages_compiled, 1);
  CHECK_EQ(armu_jit_disable(b.e), ARMU_OK);
  CHECK_EQ(jit_counters(&b).code_bytes, 0);
  CHECK_FALSE(reused_entry_js());
}

TEST_CASE("test_overlapping_group_loads_unmap_and_drain_in_another_engine" * doctest::skip(kWorkers < 2)) {
  Bed a, b; bed_new(&a, 2, false); bed_new(&b, 2);
  armu_jit_forget_slots();
  REQUIRE_EQ(armu_jit_slots(library_first_js(), 6), ARMU_OK);
  const uint32_t back = 0x17fffc00;  // b to the first page
  REQUIRE_EQ(armu_mem_map(a.e, kPm, 2 * kP, 7, nullptr), ARMU_OK);
  put_words(&a, kPm, &kSvc0, 1);
  put_words(&a, kPm + kP, &back, 1);
  for (int i = 0; i < 6; ++i) put_words(&b, kBase + i * kP, &kSvc0, 1);
  const auto run = [](armu_cpu *cpu, uint64_t pc) {
    start_at(cpu, pc);
    armu_event ev{};
    CHECK_EQ(armu_cpu_run(cpu, 0, 0, &ev), ARMU_OK);
    return ev;
  };

  armu_jit_group_config cfg = {{sizeof(cfg), 0, 0}, ARMU_JIT_GROUP_PAGES};
  REQUIRE_EQ(armu_jit_enable(a.e, &cfg.base), ARMU_OK);
  REQUIRE_EQ(run(a.cpus[0], kPm).kind, ARMU_EV_SYSCALL);
  const auto single = jit_counters(&a).code_bytes;
  const uint32_t first = library_first_js();
  uint64_t group;
  {
    ReleaseLog log;
    REQUIRE_EQ(run(a.cpus[0], kPm + kP).kind, ARMU_EV_SYSCALL);
    group = jit_counters(&a).code_bytes;
    CHECK_EQ(jit_counters(&a).pages_compiled, 3);
    const std::vector<Release> single_release = {{a.e, first, 1}};
    CHECK(log.entries == single_release);
    log.entries.clear();
    put_words(&a, kPm, &kSvc0, 1);
    const std::vector<Release> member_release = {{a.e, first + 2, 1}};
    CHECK(log.entries == member_release);
    log.entries.clear();
    armu_jit_worker_end();
    const std::vector<Release> last_release = {{a.e, first + 1, 1}};
    CHECK(log.entries == last_release);
  }
  cfg.base.max_code_bytes = 2 * group + single;
  REQUIRE_EQ(armu_jit_enable(a.e, &cfg.base), ARMU_OK);
  Gate warm(2), idle(3);
  Progress arrived[2], resume, turn(-1);
  std::vector<std::thread> workers;
  for (int i = 0; i < 2; ++i) workers.emplace_back([&, i] {
    CHECK_EQ(run(a.cpus[i], kPm).kind, ARMU_EV_SYSCALL);
    warm.pass();
    const std::function<void()> hook = [&] {
      arrived[i].set(1);
      resume.wait(1);
    };
    install_hook = &hook;
    watch_install_js();
    const auto ev = run(a.cpus[i], kPm + kP);
    install_hook = nullptr;
    arrived[i].set(2);
    CHECK_EQ(ev.kind, ARMU_EV_FAULT);
    CHECK_EQ(ev.code, ARMU_FAULT_FETCH);
    CHECK_EQ(ev.addr, kPm);
    idle.pass();
    turn.wait(i);
    CHECK(pending_entry_js());
    const uint32_t group_slot = group_slot_js();
    {
      ReleaseLog log;
      for (int j = 0; j < 6; ++j) CHECK_EQ(run(b.cpus[i], kBase + j * kP).kind, ARMU_EV_SYSCALL);
      CHECK(std::count(log.entries.begin(), log.entries.end(), Release{b.e, group_slot, 1}) == 1);
      for (const auto &r : log.entries) {
        CHECK_EQ(r.engine, b.e);
        CHECK_EQ(r.count, 1);
        CHECK((r.slot == group_slot || r.slot == group_slot + 1));
      }
    }
    CHECK(reused_entry_js());
    CHECK_EQ(jit_counters(&b).live_pages, 6);
    CHECK_EQ(jit_counters(&a).code_bytes, 0);
    armu_jit_worker_end();
    CHECK_EQ(jit_counters(&b).code_bytes, 0);
    turn.set(i + 1);
  });
  for (auto &arrival : arrived) arrival.wait(1);
  CHECK_EQ(jit_counters(&a).code_bytes, cfg.base.max_code_bytes + single);
  std::thread unmapper([&] { CHECK_EQ(armu_mem_unmap(a.e, kPm, kP), ARMU_OK); });
  uint32_t word;
  wait_while([&] { return armu_mem_read(a.e, kPm, &word, sizeof word) == ARMU_OK; });
  resume.set(1);
  idle.pass();
  unmapper.join();
  CHECK_EQ(jit_counters(&a).pages_compiled, 9);
  CHECK_EQ(jit_counters(&a).live_pages, 2);
  CHECK_EQ(jit_counters(&a).code_bytes, 2 * group);
  CHECK_EQ(armu_jit_disable(a.e), ARMU_OK);
  CHECK_EQ(jit_counters(&a).code_bytes, 0);
  turn.set(0);
  for (auto &worker : workers) worker.join();
  CHECK_EQ(jit_counters(&b).pages_compiled, 12);
  b.reset(); a.reset();
  REQUIRE_EQ(armu_jit_slots_again(), ARMU_OK);
}

// A thread that frees compiled code (armu_jit_disable) and runs no cpu takes no number: with one number left, a worker that runs a cpu next has it.
TEST_CASE("test_restore_a_thread_that_only_frees_compiled_code_takes_no_number") {
  const uint64_t iters = 1000;
  Bed b; bed_new(&b, 1);
  put_words(&b, kBase, kXorshift, 7);
  restore(&b);
  CHECK(xorshift_runs(b.cpus[0], iters));   // the main thread's number, and a page of its compiled code
  armu_test_jit_take_numbers(kWorkers - 2);
  Progress step;
  std::thread control([&] {
    CHECK_EQ(armu_jit_disable(b.e), ARMU_OK);
    CHECK_EQ(armu_jit_enable(b.e, &kCompileAtFirstEntry), ARMU_OK);
    step.set(1);
    step.wait(2);
  });
  step.wait(1);
  const uint64_t from = jit_counters(&b).insns;
  bool ok = false;
  std::thread([&] { ok = xorshift_runs(b.cpus[0], iters); }).join();
  step.set(2);
  control.join();
  CHECK(ok);
  CHECK_EQ(jit_counters(&b).insns - from, 6 * iters);   // compiled
}

// With a range of one slot: a worker compiles the xorshift loop into it and then idles; the main thread frees the code (armu_jit_disable), and the
// slot serves its next page although the idle worker has not emptied it in its table yet.
TEST_CASE("test_restore_a_slot_freed_for_an_idle_worker_serves_the_others") {
  const uint64_t iters = 1000;
  Bed b; bed_new(&b, 1);
  put_words(&b, kBase, kXorshift, 7);
  REQUIRE_EQ(armu_jit_after_restore(b.e), ARMU_OK);
  armu_jit_forget_slots();
  REQUIRE_EQ(armu_jit_slots(library_first_js(), 1), ARMU_OK);
  bool ok = false;
  std::thread([&] { ok = xorshift_runs(b.cpus[0], iters); }).join();
  CHECK(ok);
  REQUIRE_EQ(armu_jit_disable(b.e), ARMU_OK);
  REQUIRE_EQ(armu_jit_enable(b.e, &kCompileAtFirstEntry), ARMU_OK);
  const armu_jit_counters from = jit_counters(&b);
  CHECK(xorshift_runs(b.cpus[0], iters));
  const armu_jit_counters to = jit_counters(&b);
  CHECK_EQ(to.pages_no_slot - from.pages_no_slot, 0);
  CHECK_EQ(to.insns - from.insns, 6 * iters);   // compiled
  b.reset();
  armu_jit_forget_slots();
  REQUIRE_EQ(armu_jit_slots_again(), ARMU_OK);
}

// ---- (h) the engine forgets its compiled code while a cpu starts and ends short runs on another thread ----

extern "C" void armu_test_jit_pause(uint32_t spins);

// One thread runs the xorshift loop on one cpu in short runs while another calls flip, which forgets the engine's compiled code, until each
// succeeded rounds times. A run that starts while flip forgets is refused (ARMU_ERR_BUSY), as flip is while the cpu runs; every other run ends
// with the results of the C loop. flip waits after it found the cpu not running, and each entry into compiled code after it read the page's
// slot, where a run that started meanwhile once met the forgetting and called a slot that was emptied.
void runs_beside(Bed *b, int rounds, const std::function<int32_t()> &flip) {
  const uint64_t iters = 50;
  put_words(b, kBase, kXorshift, 7);
  armu_test_jit_pause(2000);
  std::atomic<int> ran{0};
  std::atomic<bool> done{false};
  int refused = 0, wrong = 0, flipped = 0;
  std::thread runner([&] {
    while (!done.load()) {
      armu_cpu_state *st = start_at(b->cpus[0], kBase);
      st->x[1] = 1; st->x[5] = iters;
      armu_event ev{};
      const int32_t rc = armu_cpu_run(b->cpus[0], 0, 0, &ev);
      uint64_t x = 1, sum = 0;
      xorshift(iters, &x, &sum);
      if (rc == ARMU_ERR_BUSY) refused++;
      else if (rc == ARMU_OK && ev.kind == ARMU_EV_SYSCALL && st->x[1] == x && st->x[2] == sum) ran.fetch_add(1);
      else wrong++;
    }
  });
  while (ran.load() < rounds || flipped < rounds) flipped += flip() == ARMU_OK;
  done.store(true);
  runner.join();
  armu_test_jit_pause(0);
  MESSAGE("runs ", ran.load(), ", refused ", refused, ", flips ", flipped, ", compiled ", jit_counters(b).pages_compiled);
  CHECK_EQ(wrong, 0);
  CHECK_GE(ran.load(), rounds);
  CHECK_GE(flipped, rounds);
  CHECK_EQ(jit_counters(b).pages_refused, 0);
}

TEST_CASE("test_a_run_that_starts_while_the_engine_forgets_its_compiled_code_is_refused_or_runs_right") {
  Bed b; bed_new(&b, 1);
  bool on = true;
  runs_beside(&b, 2000, [&] {
    const int32_t rc = on ? armu_jit_disable(b.e) : armu_jit_enable(b.e, &kCompileAtFirstEntry);
    if (rc == ARMU_OK) on = !on;
    return rc;
  });
}

// With ARMUSER_THREADS_BUNDLES: as the test before, with flip installing the bundle and clearing it, which forget the compiled code as well.
TEST_CASE("test_a_run_that_starts_while_a_bundle_is_installed_or_cleared_is_refused_or_runs_right" * doctest::skip(env("ARMUSER_THREADS_BUNDLES").empty())) {
  const std::string shared = env("ARMUSER_THREADS_BUNDLES") + "/shared.wasm";
  Bed b; bed_new(&b, 1);
  bool installed = false;
  runs_beside(&b, 1000, [&] {
    const int32_t rc = installed ? armu_aot_clear(b.e) : install_bundle(b.e, shared);
    if (rc == ARMU_OK) installed = !installed;
    return rc;
  });
}

// ---- (i) the calls that hold one cpu, beside a call that forgets compiled code ----

const uint32_t kExclusivePair[] = {
  0xc85f7c02,   // ldxr x2, [x0]
  0xc8037c02,   // stxr w3, x2, [x0]
  kSvc0,
};

// A run of c from pc with the budget and flags, started again while a call that forgets compiled code holds the cpu (ARMU_ERR_BUSY, counted in
// *busy); the kind of its event, or 0 when it failed.
uint32_t run_held(armu_cpu *c, uint64_t pc, uint64_t budget, uint32_t flags, int *busy) {
  armu_event ev{};
  int32_t rc;
  while (true) {
    armu_cpu_state_ptr(c)->pc = pc;
    rc = armu_cpu_run(c, budget, flags, &ev);
    if (rc != ARMU_ERR_BUSY) break;
    ++*busy;
  }
  return rc == ARMU_OK ? ev.kind : 0;
}

// The guest loads exclusive in a run of one instruction, and the host clears the monitor before the next run, which stores exclusive, while
// another thread forgets the engine's compiled code again and again: the store fails every time, and the system register reads, though the cpu
// may be held for the forgetting when the calls come, as it is when some runs start, which are refused. The forgetting waits after it found the cpu not running, so that it holds the cpu often
// then.
TEST_CASE("test_a_clear_of_the_monitor_while_the_engine_forgets_its_compiled_code_is_not_lost") {
  const int rounds = 2000;
  const uint32_t tpidr = (0xd53bd040 >> 5) & 0xffff;   // mrs x0, tpidr_el0
  Bed b; bed_new(&b, 1);
  put_words(&b, kBase, kExclusivePair, 3);
  armu_cpu *c = b.cpus[0];
  armu_cpu_state *st = start_at(c, kBase);
  st->x[0] = kBase + 0xe000;
  // Without the clear the store succeeds.
  int busy = 0;
  REQUIRE_EQ(run_held(c, kBase, 1, ARMU_RUN_EXACT, &busy), ARMU_EV_YIELD);
  st->x[3] = 7;
  REQUIRE_EQ(run_held(c, kBase + 4, 0, 0, &busy), ARMU_EV_SYSCALL);
  REQUIRE_EQ(st->x[3], 0);
  armu_test_jit_pause(2000);
  std::atomic<bool> done{false};
  std::atomic<int> flipped{0};
  std::thread forget([&] {
    bool on = true;
    while (!done.load()) {
      const int32_t rc = on ? armu_jit_disable(b.e) : armu_jit_enable(b.e, &kCompileAtFirstEntry);
      if (rc == ARMU_OK) { on = !on; flipped++; }
    }
  });
  int stored = 0, unread = 0, failed = 0;
  // Past rounds while the forgetting has not run or not held the cpu at the start of a run: a busy host may start its thread late.
  const auto more = [&](int i) { return i < rounds || flipped.load() == 0 || busy == 0; };
  for (int i = 0; more(i) && failed == 0; i++) {
    failed += run_held(c, kBase, 1, ARMU_RUN_EXACT, &busy) != ARMU_EV_YIELD;
    armu_cpu_clear_exclusive(c);
    uint64_t v = 0;
    unread += armu_sysreg_read(c, tpidr, &v) != ARMU_OK;
    st->x[3] = 7;
    failed += run_held(c, kBase + 4, 0, 0, &busy) != ARMU_EV_SYSCALL;
    stored += st->x[3] != 1;
  }
  done.store(true);
  forget.join();
  armu_test_jit_pause(0);
  MESSAGE("forgot ", flipped.load(), " times; runs refused ", busy, "; stored ", stored, ", unread ", unread);
  CHECK_EQ(failed, 0);
  CHECK_EQ(stored, 0);
  CHECK_EQ(unread, 0);
  CHECK_GE(flipped.load(), 1);
  CHECK_GE(busy, 1);
}

// ---- (j) max_code_bytes with workers that compile at once ----

// Two workers compile a page each at once, with room under max_code_bytes for either page but not both: one page gets its code, the other is
// refused, and code_bytes stays within the limit. A page waits between its test against the limit and its load (armu_test_jit_pause), so that
// the other's test falls in between.
TEST_CASE("test_pages_that_two_workers_compile_at_once_stay_within_max_code_bytes") {
  const uint64_t iters = 1000;
  uint64_t xorshift_bytes = 0, count_bytes = 0;
  {
    Bed b; bed_new(&b, 1);
    put_words(&b, kBase, kXorshift, 7);
    put_words(&b, kBase + kP, kCountUp, 4);
    REQUIRE(xorshift_runs(b.cpus[0], iters));
    xorshift_bytes = jit_counters(&b).code_bytes;
    REQUIRE(count_runs(b.cpus[0], iters));
    count_bytes = jit_counters(&b).code_bytes - xorshift_bytes;
  }
  REQUIRE_GT(xorshift_bytes, 0);
  REQUIRE_GT(count_bytes, 0);
  Bed b; bed_new(&b, 2, false);
  put_words(&b, kBase, kXorshift, 7);
  put_words(&b, kBase + kP, kCountUp, 4);
  armu_jit_config jc = kCompileAtFirstEntry;
  jc.max_code_bytes = xorshift_bytes + count_bytes - 1;
  REQUIRE_EQ(armu_jit_enable(b.e, &jc), ARMU_OK);
  armu_test_jit_pause(20000000);
  Gate gate(2);
  bool xorshift_ok = false, count_ok = false;
  std::thread one([&] { gate.pass(); xorshift_ok = xorshift_runs(b.cpus[0], iters); });
  std::thread two([&] { gate.pass(); count_ok = count_runs(b.cpus[1], iters); });
  one.join();
  two.join();
  armu_test_jit_pause(0);
  const armu_jit_counters c = jit_counters(&b);
  CHECK(xorshift_ok);
  CHECK(count_ok);
  CHECK_LE(c.code_bytes, jc.max_code_bytes);
  CHECK_EQ(c.live_pages, 1);
  CHECK_GE(c.pages_over_budget, 1);
}

// ---- (k) the threshold counts the entries of one cpu ----

// Two cpus on one worker enter two pages three times each at threshold 3 and they stay interpreted; the fourth entries of one compile them.
// The first page branches to the second, which stops at a brk: a run from the first enters each once.
TEST_CASE("test_a_page_is_compiled_after_threshold_entries_of_one_cpu") {
  Bed b; bed_new(&b, 2, false);
  const uint32_t b_next = 0x14000400, brk = 0xd4200000;   // b .+4096; brk #0
  put_words(&b, kBase, &b_next, 1);
  put_words(&b, kBase + kP, &brk, 1);
  armu_jit_config jc = ARMU_JIT_CONFIG_INIT;
  jc.threshold = 3;
  REQUIRE_EQ(armu_jit_enable(b.e, &jc), ARMU_OK);
  const auto enter = [](armu_cpu *c) {
    start_at(c, kBase);
    armu_event ev;
    REQUIRE_EQ(armu_cpu_run(c, 0, 0, &ev), ARMU_OK);
    CHECK_EQ(ev.kind, ARMU_EV_FAULT);
    CHECK_EQ(armu_cpu_state_ptr(c)->pc, kBase + kP);
  };
  for (int i = 0; i < 3; i++) {
    enter(b.cpus[0]);
    enter(b.cpus[1]);
  }
  CHECK_EQ(jit_counters(&b).pages_compiled, 0);
  enter(b.cpus[1]);
  CHECK_EQ(jit_counters(&b).pages_compiled, 2);
}

// Each of 33 pages is a brk. At threshold 2 the third entry compiles each of them, the last after 32 compiled pages too.
TEST_CASE("test_a_page_needs_the_threshold_after_32_compiled_pages_with_shared_memory") {
  Bed b; bed_new(&b, 1, false);
  const uint32_t brk = 0xd4200000;   // brk #0
  REQUIRE_EQ(armu_mem_map(b.e, kPm, 33 * kP, ARMU_PROT_R | ARMU_PROT_W | ARMU_PROT_X, NULL), ARMU_OK);
  for (int i = 0; i < 33; i++) put_words(&b, kPm + i * kP, &brk, 1);
  armu_jit_config jc = ARMU_JIT_CONFIG_INIT;
  jc.threshold = 2;
  REQUIRE_EQ(armu_jit_enable(b.e, &jc), ARMU_OK);
  const auto enter = [&](int page, int times) {
    for (int i = 0; i < times; i++) {
      start_at(b.cpus[0], kPm + page * kP);
      armu_event ev;
      REQUIRE_EQ(armu_cpu_run(b.cpus[0], 0, 0, &ev), ARMU_OK);
      CHECK_EQ(ev.kind, ARMU_EV_FAULT);
    }
  };
  for (int page = 0; page < 32; page++) enter(page, 3);
  CHECK_EQ(jit_counters(&b).pages_compiled, 32);
  enter(32, 2);
  CHECK_EQ(jit_counters(&b).pages_compiled, 32);
  enter(32, 1);
  CHECK_EQ(jit_counters(&b).pages_compiled, 33);
}

TEST_CASE("test_dispatch_misses_do_not_warm_another_workers_page") {
  Bed b; bed_new(&b, 3, false);
  const uint32_t first[] = {0xd503201f, 0x140003ff}, brk = 0xd4200000, third = 0x17fff801;   // nop; b .+4092 | brk #0 | b .-8188
  put_words(&b, kBase, first, 2);
  put_words(&b, kBase + kP, &brk, 1);
  put_words(&b, kBase + 2 * kP, &third, 1);
  armu_jit_config jc = ARMU_JIT_CONFIG_INIT;
  jc.threshold = 3;
  REQUIRE_EQ(armu_jit_enable(b.e, &jc), ARMU_OK);
  const auto enter = [](armu_cpu *c, uint64_t pc) {
    start_at(c, pc);
    armu_event ev;
    REQUIRE_EQ(armu_cpu_run(c, 0, 0, &ev), ARMU_OK);
    CHECK_EQ(ev.kind, ARMU_EV_FAULT);
    CHECK_EQ(armu_cpu_state_ptr(c)->pc, kBase + kP);
  };
  for (int i = 0; i < 4; i++) enter(b.cpus[0], kBase);
  CHECK_EQ(jit_counters(&b).pages_compiled, 2);
  std::thread([&] { enter(b.cpus[1], kBase); }).join();
  CHECK_EQ(jit_counters(&b).pages_compiled, 2);
  for (int i = 0; i < 3; i++) enter(b.cpus[0], kBase + 2 * kP);
  CHECK_EQ(jit_counters(&b).misses, 3);
  CHECK_EQ(jit_counters(&b).pages_compiled, 2);
  std::thread([&] {
    for (int i = 0; i < 3; i++) enter(b.cpus[2], kBase);
    CHECK_EQ(jit_counters(&b).pages_compiled, 2);
    enter(b.cpus[2], kBase);
  }).join();
  CHECK_EQ(jit_counters(&b).pages_compiled, 4);
}


EM_JS(void, count_asks_js, (), {
  globalThis.armuMine = armuJitWorker;
  globalThis.armuAsks = armuJitWorker === null ? 4294967295 : 0;
  if (armuJitWorker !== null) armuJitWorker = new Proxy(armuJitWorker, { get(t, k) { if (k === 'at') globalThis.armuAsks++; return t[k]; } });
});
EM_JS(uint32_t, asks_js, (), {
  armuJitWorker = globalThis.armuMine;
  return globalThis.armuAsks;
});

TEST_CASE("test_a_worker_with_a_number_runs_compiled_code_without_asking_the_host_again") {
  const uint64_t iters = 1000;
  const int runs = 20;
  Bed b; bed_new(&b, 1);
  put_words(&b, kBase, kXorshift, 7);
  bool first = false, later = true;
  uint64_t compiled = 0;
  uint32_t asks = 1;
  std::thread([&] {
    first = xorshift_runs(b.cpus[0], iters);
    count_asks_js();
    const uint64_t from = jit_counters(&b).insns;
    for (int i = 0; i < runs; i++) later = xorshift_runs(b.cpus[0], iters) && later;
    compiled = jit_counters(&b).insns - from;
    asks = asks_js();
  }).join();
  CHECK(first);
  CHECK(later);
  CHECK_GE(compiled, runs * 6 * (iters - 1));
  CHECK_EQ(asks, 0);
}

TEST_CASE("test_a_cpu_that_moves_between_two_workers_runs_the_code_of_each") {
  const uint64_t iters = 1000;
  const int rounds = 6;
  Bed b; bed_new(&b, 1);
  put_words(&b, kBase, kXorshift, 7);
  Progress turn;
  bool ok[rounds] = {};
  uint64_t compiled[rounds] = {};
  Gate finished(2);
  const auto worker = [&](int me) {
    for (int r = me; r < rounds; r += 2) {
      turn.wait(r);
      armu_jit_counters before{}, after{};
      before.size = after.size = sizeof before;
      const auto before_rc = armu_jit_stats(b.e, &before);
      const bool ran = xorshift_runs(b.cpus[0], iters);
      const auto after_rc = armu_jit_stats(b.e, &after);
      ok[r] = ran && before_rc == ARMU_OK && after_rc == ARMU_OK;
      compiled[r] = after.insns - before.insns;
      turn.set(r + 1);
    }
    finished.pass();
  };
  std::thread one(worker, 0), two(worker, 1);
  one.join();
  two.join();
  for (int r = 0; r < rounds; r++) {
    CHECK(ok[r]);
    if (all_numbered(2) || r % 2 == 0) CHECK_GE(compiled[r], 6 * (iters - 1));
    else CHECK_EQ(compiled[r], 0);
  }
  CHECK_EQ(jit_counters(&b).pages_compiled, all_numbered(2) ? 2 : 1);
}


TEST_CASE("test_a_run_that_resumes_in_its_page_enters_compiled_code_at_its_start") {
  const int adds = 200;
  const int runs = 50;
  std::vector<uint32_t> code;
  code.push_back(kSvc0);                                  // svc #0
  for (int i = 0; i < adds; i++) code.push_back(0x8b010042);   // add x2, x2, x1
  code.push_back(0x14000000u | ((uint32_t) -(adds + 1) & 0x3ffffff));   // b the svc
  Bed b; bed_new(&b, 1);
  put_words(&b, kBase, code.data(), code.size());
  bool ok = true;
  uint64_t ran = 0, compiled = 0;
  std::thread([&] {
    armu_cpu_state *st = start_at(b.cpus[0], kBase + 4);
    st->x[1] = 1;
    armu_event ev{};
    ok = armu_cpu_run(b.cpus[0], 0, 0, &ev) == ARMU_OK && ev.kind == ARMU_EV_SYSCALL;
    const uint64_t from = jit_counters(&b).insns;
    for (int r = 0; r < runs; r++) {
      ok = armu_cpu_run(b.cpus[0], 0, 0, &ev) == ARMU_OK && ev.kind == ARMU_EV_SYSCALL && st->pc == kBase + 4 && ok;
      ran += ev.ran;
    }
    compiled = jit_counters(&b).insns - from;
    ok = ok && st->x[2] == (uint64_t) adds * (runs + 1);
  }).join();
  CHECK(ok);
  CHECK_EQ(ran, (uint64_t) runs * (adds + 2));
  CHECK_GE(compiled * 100, ran * 99);
  CHECK_LE(compiled, ran);
}

extern "C" uint32_t armu_test_jit_asks(void);

TEST_CASE("test_worker_cache_recovers_from_key_exhaustion" * doctest::skip()) {
  Bed b; bed_new(&b, 1);
  put_words(&b, kBase, kXorshift, 7);
  armu_test_jit_take_numbers(kWorkers);
  CHECK_EQ(jit_counters(&b).worker_key_failures, 0);
  std::vector<pthread_key_t> keys;
  pthread_key_t key;
  while (pthread_key_create(&key, nullptr) == 0) keys.push_back(key);
  REQUIRE_GE(keys.size(), 3u);
  for (int i = 0; i < 2; i++) {
    REQUIRE_EQ(pthread_key_delete(keys.back()), 0);
    keys.pop_back();
  }
  const bool ran = xorshift_runs(b.cpus[0], 100);
  const auto held_before = keys.size();
  for (int i = 0; i < 2 && pthread_key_create(&key, nullptr) == 0; i++) keys.push_back(key);
  for (auto held : keys) REQUIRE_EQ(pthread_key_delete(held), 0);
  CHECK(ran);
  CHECK_EQ(keys.size() - held_before, 2u);
  CHECK_EQ(jit_counters(&b).worker_key_failures, 1);
  bool cached = false;
  for (int i = 0; i < 128 && !cached; i++) {
    const auto asks = armu_test_jit_asks();
    REQUIRE(xorshift_runs(b.cpus[0], 100));
    cached = armu_test_jit_asks() == asks;
  }
  CHECK(cached);
  CHECK_EQ(jit_counters(&b).worker_key_failures, 1);
}

TEST_CASE("test_a_worker_refused_a_number_runs_interpreted_without_asking_the_host_again") {
  const uint64_t iters = 1000;
  const int runs = 20;
  Bed b; bed_new(&b, 1);
  put_words(&b, kBase, kXorshift, 7);
  armu_test_jit_take_numbers(kWorkers);
  const armu_jit_counters from = jit_counters(&b);
  bool first = false, later = true;
  uint32_t asks_first = 0, asks_later = 1;
  std::thread([&] {
    const uint32_t a = armu_test_jit_asks();
    first = xorshift_runs(b.cpus[0], iters);
    const uint32_t c = armu_test_jit_asks();
    for (int i = 0; i < runs; i++) later = xorshift_runs(b.cpus[0], iters) && later;
    asks_first = c - a;
    asks_later = armu_test_jit_asks() - c;
  }).join();
  const armu_jit_counters to = jit_counters(&b);
  CHECK(first);
  CHECK(later);
  CHECK_EQ(asks_first, 1);
  CHECK_EQ(asks_later, 0);
  CHECK_EQ(to.insns - from.insns, 0);
  CHECK_EQ(to.worker_refusals - from.worker_refusals, 1);
}

TEST_CASE("test_a_worker_refused_a_number_takes_the_one_another_gives_back") {
  const uint64_t iters = 1000;
  Bed b; bed_new(&b, 2);
  put_words(&b, kBase, kXorshift, 7);
  armu_test_jit_take_numbers(kWorkers - 1);
  const armu_jit_counters from = jit_counters(&b);
  Progress step;
  bool numbered_ok = false, refused_ok = false, after_ok = false;
  uint64_t refused_compiled = 1, after_compiled = 0;
  std::thread numbered([&] {
    numbered_ok = xorshift_runs(b.cpus[0], iters);
    step.set(1);
    step.wait(2);
    armu_jit_worker_end();
    step.set(3);
  });
  std::thread waiting([&] {
    step.wait(1);
    uint64_t at = jit_counters(&b).insns;
    refused_ok = xorshift_runs(b.cpus[1], iters);
    refused_compiled = jit_counters(&b).insns - at;
    step.set(2);
    step.wait(3);
    at = jit_counters(&b).insns;
    after_ok = xorshift_runs(b.cpus[1], iters);
    after_compiled = jit_counters(&b).insns - at;
  });
  numbered.join();
  waiting.join();
  CHECK(numbered_ok);
  CHECK(refused_ok);
  CHECK_EQ(refused_compiled, 0);
  CHECK(after_ok);
  CHECK_GE(after_compiled, 6 * (iters - 1));
  CHECK_EQ(jit_counters(&b).worker_refusals - from.worker_refusals, 1);
}
#endif

#ifdef ARMU_JIT_TRACE
extern "C" const uint32_t *armu_test_jit_trace(uint32_t *out);
EM_JS(void, trace_to_js, (const char *to, const uint32_t *p, uint32_t n, uint32_t dropped), {
  const at = Number(p) >>> 2;
  const raw = HEAPU32.subarray(at, at + 8 * n);
  // Intern equal observations to keep the TLA+ syntax tree small. Order retains
  // every event, including duplicates. TLC represents integers as signed words.
  const records = new Map();
  const order = [];
  const word = x => (x >>> 0) === 2147483648 ? '(-2147483647-1)' : String(x | 0);
  for (let i = 0; i < raw.length; i += 8) {
    const words = Array.from(raw.subarray(i, i + 8), word).join(',');
    if (!records.has(words)) records.set(words, records.size + 1);
    order.push(records.get(words));
  }
  const rows = Array.from(records.keys(), words => '<<' + words + '>>');
  const fs = require('fs'), dir = process.env.ARMUSER_THREADS_BUNDLES;
  const pages = dir ? JSON.parse(fs.readFileSync(require('path').join(dir, 'bundle-pages.json'), 'utf8')) : [];
  fs.writeFileSync(UTF8ToString(to), '---- MODULE JitLog ----\nEXTENDS Integers\nDropped == ' + dropped +
    '\nBundleGuestPages == <<' + pages.map(word).join(',') + '>>' +
    '\nRecords == <<\n' + rows.join(',\n') + '\n>>\nOrder == <<' + order.join(',') + '>>\n====\n');
});
void write_trace() {
  const std::string to = env("ARMUSER_JIT_TRACE");
  if (to.empty()) return;
  uint32_t got[2] = {0, 0};
  const uint32_t *p = armu_test_jit_trace(got);
  trace_to_js(to.c_str(), p, got[0], got[1]);
}
#endif

}  // namespace

#ifdef ARMU_JIT_TRACE
// The thread of an event of the trace: a number of the JavaScript worker, which it takes from the counter at next the first time.
EM_JS(uint32_t, armu_test_trace_thread, (const uint32_t *next), {
  if (globalThis.armuTraceThread === undefined) globalThis.armuTraceThread = Atomics.add(HEAPU32, Number(next) >>> 2, 1);
  return globalThis.armuTraceThread;
});
#endif

int main(int argc, char **argv) {
  doctest::Context context(argc, argv);
  if (argc > 1 && argv[argc - 1][0] != '-') g_code_chunk = (uint32_t) strtoul(argv[argc - 1], NULL, 10);
  const int r = context.run();
#ifdef ARMU_JIT_TRACE
  write_trace();
#endif
  return thread_test_result(r);
}
