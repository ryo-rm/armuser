/* A program that links the core with compiled code of an install tree (ARMUSER_JIT, or ARMUSER_AOT for the modes of installed code) into its own
   Emscripten module, with the JavaScript library of the tree (include/armuser/jit.h), and calls cpu.h, mem.h and jit.h itself. Its guest code is in
   one direct region at the address of its own memory.
   usage: consume_jit MODE, run by the integration test. MODE jit runs the scenario below on an interpreting engine and on a compiling one that records its
   pages (Module.armuserAotRecord); crowded is jit with a function table whose slots of compiled code the integration test filled with the program's own entries,
   which no page may overwrite; full is jit with one slot, where pages stay interpreted for want of a slot; again is jit (aot in a tree with the installer alone) after the steps of a restored instance,
   with no engine left: forget the range, refuse, take the library's range again (armu_jit_slots_again); norange expects armu_jit_enable and
   armu_aot_install to refuse an instance without slots (Module.armuserJitSlots 0) and then gives the range FIRST COUNT that the integration test reserved
   (armu_jit_slots) and runs as jit without recording, or as aot in a tree with the installer alone; words prints the guest words alone; aot runs
   it on an interpreting engine and on one that only installs the bundles of Module.armuserAot; pending is aot after armu_aot_entries read
   Module.armuserAotOther for the engine without installing it; tampered does the same with bundles whose recorded
   words are not the pages', and hollow with modules that carry the index of a bundle and no code; refuse expects armu_aot_entries to refuse
   Module.armuserAot. The compiled run must end every step in the interpreter's registers and memory. After the compiled run, a line "stats {...}"
   gives its counters (armu_jit_stats), which the integration test compares with those of @armuser/core for the same steps.
   The program has several thousand functions of its own whose addresses it takes, so that its function table is longer than 4096 entries before
   it starts, as that of a large program is; each mode checks that they all still answer as they did before. */
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include <emscripten.h>

#include <armuser/cpu.h>
#include <armuser/jit.h>
#include <armuser/mem.h>

/* The library defines the macros of jit.h for the program, through its CMake target or its pkg-config file: ARMU_HAS_AOT in both trees, ARMU_HAS_JIT
   only in one with the compiler. CONSUME_KIND_JIT is this project's, set when KIND is jit. */
#if !defined(ARMU_HAS_AOT)
#error "the install tree has no compiled code, or its CMake target or pkg-config file does not define ARMU_HAS_AOT"
#endif
#if defined(CONSUME_KIND_JIT) != defined(ARMU_HAS_JIT)
#error "ARMU_HAS_JIT does not say whether the install tree has the compiler"
#endif

/* The region: the loop at 0, the function it calls at 0x1000, its data at 0x8000. A page of the page map at FAR holds the function again. */
enum { REGION = 0x10000, CALLEE = 0x1000, PATCH = 0x40, DATA = 0x8000, DATA_BYTES = 512, INVALIDATIONS = 8 };
#define FAR 0x4000000000ull
static const uint32_t loop[] = {
  0xd2824680, /* _start: mov x0, #0x1234 */
  0xf2aacf00, /* movk x0, #0x5678, lsl #16 */
  0xd2800001, /* mov x1, #0 */
  0xd280fa02, /* mov x2, #2000 */
  0xd2800005, /* mov x5, #0 */
  0xca003400, /* 1: eor x0, x0, x0, lsl #13 */
  0xca401c00, /* eor x0, x0, x0, lsr #7 */
  0xca004400, /* eor x0, x0, x0, lsl #17 */
  0x92401424, /* and x4, x1, #63 */
  0xf8247a80, /* str x0, [x20, x4, lsl #3] */
  0xd63f02a0, /* blr x21 */
  0x8b0000a5, /* add x5, x5, x0 */
  0x91000421, /* add x1, x1, #1 */
  0xeb02003f, /* cmp x1, x2 */
  0x54fffee1, /* b.ne 1b */
  0xd4000001, /* svc #0 */
};
/* At PATCH: the guest stores w6 over the first word the function at x21, with the cache maintenance the architecture asks for, and runs _start. */
static const uint32_t patch[] = {
  0xb90002a6, /* str w6, [x21] */
  0xd50b7b35, /* dc cvau, x21 */
  0xd5033b9f, /* dsb ish */
  0xd50b7535, /* ic ivau, x21 */
  0xd5033b9f, /* dsb ish */
  0xd5033fdf, /* isb */
  0x17ffffea, /* b _start */
};
/* The program's own functions, own_1000 to own_5999, and the table of their addresses. */
#define OWN_KEY 2654435761u
#define OWN_1(n) static uint32_t own_##n(uint32_t x) { return x * OWN_KEY ^ n##u; }
#define OWN_10(p) OWN_1(p##0) OWN_1(p##1) OWN_1(p##2) OWN_1(p##3) OWN_1(p##4) OWN_1(p##5) OWN_1(p##6) OWN_1(p##7) OWN_1(p##8) OWN_1(p##9)
#define OWN_100(p) OWN_10(p##0) OWN_10(p##1) OWN_10(p##2) OWN_10(p##3) OWN_10(p##4) OWN_10(p##5) OWN_10(p##6) OWN_10(p##7) OWN_10(p##8) OWN_10(p##9)
#define OWN_1000(p) OWN_100(p##0) OWN_100(p##1) OWN_100(p##2) OWN_100(p##3) OWN_100(p##4) OWN_100(p##5) OWN_100(p##6) OWN_100(p##7) OWN_100(p##8) OWN_100(p##9)
OWN_1000(1) OWN_1000(2) OWN_1000(3) OWN_1000(4) OWN_1000(5)
#define REF_1(n) own_##n,
#define REF_10(p) REF_1(p##0) REF_1(p##1) REF_1(p##2) REF_1(p##3) REF_1(p##4) REF_1(p##5) REF_1(p##6) REF_1(p##7) REF_1(p##8) REF_1(p##9)
#define REF_100(p) REF_10(p##0) REF_10(p##1) REF_10(p##2) REF_10(p##3) REF_10(p##4) REF_10(p##5) REF_10(p##6) REF_10(p##7) REF_10(p##8) REF_10(p##9)
#define REF_1000(p) REF_100(p##0) REF_100(p##1) REF_100(p##2) REF_100(p##3) REF_100(p##4) REF_100(p##5) REF_100(p##6) REF_100(p##7) REF_100(p##8) REF_100(p##9)
static uint32_t (*volatile const own[])(uint32_t) = { REF_1000(1) REF_1000(2) REF_1000(3) REF_1000(4) REF_1000(5) };
enum { OWN = sizeof own / sizeof own[0] };

#define ADD_X0(imm) (0x91000000u | ((uint32_t)(imm) << 10)) /* add x0, x0, #imm */
#define RET 0xd65f03c0u

static void check(int32_t err, const char *what) {
  if (err != ARMU_OK) {
    printf("FAIL %s: %s\n", what, armu_strerror(err));
    exit(1);
  }
}

/* Every function of own answers as it was written, called through its address (the table entry): the highest index among them. */
static uintptr_t own_intact(void) {
  uintptr_t top = 0;
  for (uint32_t i = 0; i < OWN; i++) {
    if (own[i](i) != (i * OWN_KEY ^ (1000u + i))) {
      printf("FAIL the program's function %" PRIu32 " answers otherwise\n", i);
      exit(1);
    }
    if ((uintptr_t)own[i] > top) top = (uintptr_t)own[i];
  }
  return top;
}

typedef struct {
  armu_engine *e;
  armu_cpu *c;
  uint8_t *mem;
  uint64_t lo;
} world;

/* A value that points into the region, made independent of where the region is. */
static uint64_t rebase(const world *w, uint64_t v) { return v - w->lo < REGION ? (v - w->lo) | 0xa000000000000000ull : v; }

/* FNV-1a of the registers (addresses rebased) and of the data: what a step must leave the same compiled as interpreted. */
static uint64_t digest(const world *w) {
  const armu_cpu_state *s = armu_cpu_state_ptr(w->c);
  uint64_t h = 0xcbf29ce484222325ull;
  uint64_t regs[34];
  for (int i = 0; i < 31; i++) regs[i] = rebase(w, s->x[i]);
  regs[31] = rebase(w, s->sp);
  regs[32] = rebase(w, s->pc);
  regs[33] = s->pstate;
  const uint8_t *parts[2] = { (const uint8_t *)regs, w->mem + DATA };
  size_t sizes[2] = { sizeof regs, DATA_BYTES };
  for (int p = 0; p < 2; p++)
    for (size_t i = 0; i < sizes[p]; i++) h = (h ^ parts[p][i]) * 0x100000001b3ull;
  return h;
}

static void open_world(world *w, const char *how) {
  armu_config cfg = ARMU_CONFIG_INIT;
  check(armu_engine_new(&cfg, &w->e), "armu_engine_new");
  if (strcmp(how, "jit") == 0 || strcmp(how, "crowded") == 0 || strcmp(how, "full") == 0 || strcmp(how, "norange") == 0 || strcmp(how, "again") == 0) {
#if defined(ARMU_HAS_JIT)
    const armu_jit_config jc = { .size = sizeof(armu_jit_config), .threshold = 0 };
    check(armu_jit_enable(w->e, &jc), "armu_jit_enable");
    if (strcmp(how, "jit") == 0) check(armu_jit_record(w->e, 1), "armu_jit_record");
#else
    check(ARMU_ERR_UNIMPL, how);
#endif
  } else if (strcmp(how, "interp") != 0) {
    int32_t n = armu_aot_entries(w->e, NULL, 0);
    if (n <= 0) check(n < 0 ? n : ARMU_ERR_ARG, "armu_aot_entries: no entries");
    armu_aot_entry *entries = calloc((size_t)n, sizeof *entries);
    if (entries == NULL || armu_aot_entries(w->e, entries, (uint32_t)n) != n) check(ARMU_ERR_NOMEM, "armu_aot_entries");
    free(entries);
    check(armu_aot_install_modules(w->e), "armu_aot_install_modules");
    if (strcmp(how, "pending") == 0) {
      /* Other modules read for e and not installed: e goes on with the modules it installed. */
      EM_ASM({ Module['armuserAotSaved'] = Module['armuserAot']; Module['armuserAot'] = Module['armuserAotOther']; });
      int32_t other = armu_aot_entries(w->e, NULL, 0);
      EM_ASM({ Module['armuserAot'] = Module['armuserAotSaved']; });
      if (other <= 0) check(other < 0 ? other : ARMU_ERR_ARG, "armu_aot_entries: no entries of the other modules");
      /* Counting with no modules set is a read as well: the installed modules stay. */
      EM_ASM({ Module['armuserAotSaved'] = Module['armuserAot']; Module['armuserAot'] = []; });
      int32_t none = armu_aot_entries(w->e, NULL, 0);
      EM_ASM({ Module['armuserAot'] = Module['armuserAotSaved']; });
      if (none != 0) check(none < 0 ? none : ARMU_ERR_ARG, "armu_aot_entries: entries of no modules");
    }
  }
  check(armu_cpu_new(w->e, &w->c), "armu_cpu_new");
  w->mem = aligned_alloc(4096, REGION);
  if (w->mem == NULL) check(ARMU_ERR_NOMEM, "aligned_alloc");
  memset(w->mem, 0, REGION);
  memcpy(w->mem, loop, sizeof loop);
  memcpy(w->mem + PATCH, patch, sizeof patch);
  const uint32_t callee[] = { ADD_X0(3), RET };
  memcpy(w->mem + CALLEE, callee, sizeof callee);
  /* Identity: the guest address of the region is the address of its memory in the program. */
  w->lo = (uint64_t)(uintptr_t)w->mem;
  check(armu_mem_map_direct(w->e, w->lo, REGION, w->mem, ARMU_PROT_R | ARMU_PROT_W | ARMU_PROT_X), "armu_mem_map_direct");
}

static void close_world(world *w) {
  armu_cpu_free(w->c);
  /* The library keeps the modules of an address until it installs others for it: drop them before the address is reused. */
  EM_ASM({ Module['armuserAotSaved'] = Module['armuserAot']; Module['armuserAot'] = []; });
  if (armu_aot_install_modules(w->e) != ARMU_OK) check(ARMU_ERR_ARG, "armu_aot_install_modules: drop the modules");
  EM_ASM({ Module['armuserAot'] = Module['armuserAotSaved']; });
  armu_engine_free(w->e);
  free(w->mem);
}

/* One run from pc with x21 the function the loop calls and x6 the word PATCH stores, to the svc that ends it. */
static uint64_t run(world *w, uint64_t pc, uint64_t callee, uint32_t word) {
  armu_cpu_state *s = armu_cpu_state_ptr(w->c);
  s->pc = pc;
  s->x[20] = w->lo + DATA;
  s->x[21] = callee;
  s->x[6] = word;
  armu_event ev;
  check(armu_cpu_run(w->c, 0, 0, &ev), "armu_cpu_run");
  if (ev.kind != ARMU_EV_SYSCALL) {
    printf("FAIL event %" PRIu32 " at 0x%" PRIx64 "\n", ev.kind, rebase(w, s->pc));
    exit(1);
  }
  return digest(w);
}

#ifdef ARMU_HAS_JIT
/* A program supplying its own slots can compile its first page before main. */
static uint64_t constructor_pages;
__attribute__((constructor)) static void run_before_main(void) {
  if (!EM_ASM_INT({ return Module['armuserJitSlots'] === 0; })) return;
  uint32_t first = EM_ASM_INT({ return Number(wasmTable.grow(typeof wasmTable.length === 'bigint' ? 1n : 1)); });
  check(armu_jit_slots(first, 1), "constructor registration");
  world w;
  open_world(&w, "full");
  run(&w, w.lo, w.lo + CALLEE, 0);
  armu_jit_counters st = { .size = sizeof st };
  check(armu_jit_stats(w.e, &st), "constructor stats");
  constructor_pages = st.pages_compiled;
  close_world(&w);
  armu_jit_forget_slots();
}
#endif

static void put_far(world *w, uint32_t imm) {
  const uint32_t callee[] = { ADD_X0(imm), RET };
  check(armu_mem_map(w->e, FAR, 4096, ARMU_PROT_R | ARMU_PROT_X, NULL), "armu_mem_map");
  check(armu_mem_write(w->e, FAR, callee, sizeof callee), "armu_mem_write");
}

/* What the counters of an engine must say: compiled code ran and no page was refused, the first engine of jit released pages (installed modules keep
   their slots until armu_aot_clear or armu_engine_free), aot ran only installed code, and tampered, whose bundles have other recorded words than the
   pages, ran none of it (armu_aot_compare), nor did hollow, whose modules leave their slots empty (armu_jit_load refuses them); full had pages
   that found no free slot, and no other mode had. */
static void expect(const char *how, const armu_jit_counters *st, int first) {
  int tampered = strcmp(how, "tampered") == 0, hollow = strcmp(how, "hollow") == 0, crowded = strcmp(how, "crowded") == 0, full = strcmp(how, "full") == 0;
  if ((st->pages_refused != 0) != (hollow || crowded) || (!full && (st->insns == 0) != (tampered || hollow || crowded))) check(ARMU_ERR_STATE, "compiled code ran other than expected");
  if ((st->pages_no_slot != 0) != full) check(ARMU_ERR_STATE, "pages found no slot other than expected");
  if ((strcmp(how, "jit") == 0 || strcmp(how, "norange") == 0 || strcmp(how, "again") == 0 || full) && (st->pages_compiled == 0 || (first && st->pages_released == 0)))
    check(ARMU_ERR_STATE, "no page was compiled or released");
  if ((strcmp(how, "aot") == 0 || strcmp(how, "pending") == 0) && (st->pages_compiled != 0 || st->aot_matches == 0 || st->aot_loads == 0 || st->aot_mismatches != 0))
    check(ARMU_ERR_STATE, "the installed code did not run as recorded");
  if (tampered && (st->pages_compiled != 0 || st->aot_matches != 0 || st->aot_loads != 0 || st->aot_mismatches == 0))
    check(ARMU_ERR_STATE, "installed code ran for words other than those recorded");
  if (hollow && (st->pages_compiled != 0 || st->aot_matches == 0)) check(ARMU_ERR_STATE, "the hollow modules were not loaded");
}

/* The steps, the same in the integration test: the digest of each into out, the number of steps returned. */
static int scenario(world *w, const char *how, uint64_t *out) {
  int k = 0;
  out[k++] = run(w, w->lo, w->lo + CALLEE, 0);
  /* The guest rewrites its function, with ic ivau. */
  out[k++] = run(w, w->lo + PATCH, w->lo + CALLEE, ADD_X0(5));
  /* The program rewrites it through its own pointer, without the guest's maintenance, and drops the decoded code of the word. */
  const uint32_t seven = ADD_X0(7);
  memcpy(w->mem + CALLEE, &seven, 4);
  check(armu_code_invalidate(w->e, w->lo + CALLEE, 4), "armu_code_invalidate");
  out[k++] = run(w, w->lo, w->lo + CALLEE, 0);
  /* The function on a page of the page map, which is unmapped and mapped again with other words: its code goes and comes back. */
  put_far(w, 9);
  out[k++] = run(w, w->lo, FAR, 0);
  check(armu_mem_unmap(w->e, FAR, 4096), "armu_mem_unmap");
  put_far(w, 11);
  out[k++] = run(w, w->lo, FAR, 0);
  check(armu_mem_unmap(w->e, FAR, 4096), "armu_mem_unmap");
  /* The decoded code of the whole region dropped again and again: the slots go and are named again. */
  for (int i = 0; i < INVALIDATIONS; i++) {
    check(armu_code_invalidate(w->e, w->lo, REGION), "armu_code_invalidate");
    out[k++] = run(w, w->lo, w->lo + CALLEE, 0);
  }
  /* A new engine after the first is freed, whose code takes the slots the first released. */
  if (how != NULL) {
    armu_jit_counters st = { .size = sizeof st };
    check(armu_jit_stats(w->e, &st), "armu_jit_stats");
    printf("stats {\"pagesCompiled\":%" PRIu64 ",\"pagesRefused\":%" PRIu64 ",\"pagesOverBudget\":%" PRIu64 ",\"pagesReleased\":%" PRIu64
           ",\"livePages\":%" PRIu64 ",\"codeBytes\":%" PRIu64 ",\"entries\":%" PRIu64 ",\"insns\":%" PRIu64 ",\"links\":%" PRIu64 ",\"misses\":%" PRIu64
           ",\"aotLookups\":%" PRIu64 ",\"aotMatches\":%" PRIu64 ",\"aotLoads\":%" PRIu64 ",\"aotMismatches\":%" PRIu64 ",\"pagesNoSlot\":%" PRIu64 "}\n",
           st.pages_compiled, st.pages_refused, st.pages_over_budget, st.pages_released, st.live_pages, st.code_bytes, st.entries, st.insns, st.links,
           st.misses, st.aot_lookups, st.aot_matches, st.aot_loads, st.aot_mismatches, st.pages_no_slot);
    expect(how, &st, 1);
  }
  close_world(w);
  open_world(w, how == NULL ? "interp" : how);
  out[k++] = run(w, w->lo, w->lo + CALLEE, 0);
  if (how != NULL) {
    armu_jit_counters st = { .size = sizeof st };
    check(armu_jit_stats(w->e, &st), "armu_jit_stats");
    expect(how, &st, 0);
  }
  close_world(w);
  return k;
}

/* The words at the start of the region, loop and patch in a row, for the integration test. */
static void print_words(void) {
  printf("guest");
  for (size_t i = 0; i < sizeof loop / 4; i++) printf(" %08" PRIx32, loop[i]);
  for (size_t i = 0; i < sizeof patch / 4; i++) printf(" %08" PRIx32, patch[i]);
  printf("\n");
}

/* norange: without a range, the engine compiles and installs nothing; then the range the integration test reserved, which the instance takes once. */
static void give_range(const char *first, const char *count) {
  armu_engine *e;
  armu_config cfg = ARMU_CONFIG_INIT;
  check(armu_engine_new(&cfg, &e), "armu_engine_new");
  armu_aot_entry entry = { 0 };
  if (armu_aot_install(e, &entry, 1) != ARMU_ERR_STATE) check(ARMU_ERR_ARG, "installed code without a range of slots");
#if defined(ARMU_HAS_JIT)
  armu_jit_config jc = ARMU_JIT_CONFIG_INIT;
  if (armu_jit_enable(e, &jc) != ARMU_ERR_STATE) check(ARMU_ERR_ARG, "compiled code without a range of slots");
#endif
  armu_engine_free(e);
  uint32_t f = (uint32_t)strtoul(first, NULL, 10), n = (uint32_t)strtoul(count, NULL, 10);
  check(armu_jit_slots(f, n), "armu_jit_slots");
  if (armu_jit_slots(f, n) != ARMU_ERR_BUSY) check(ARMU_ERR_ARG, "a second armu_jit_slots");
}

/* again: what a program does with a restored instance, whose memory holds the range of the writer: the core forgets the range with no engine to ask,
   refuses to install until it has one, and takes the range the library reserved (armu_jit_slots_again), once. */
static void restore_again(void) {
  armu_jit_forget_slots();
  armu_engine *e;
  armu_config cfg = ARMU_CONFIG_INIT;
  check(armu_engine_new(&cfg, &e), "armu_engine_new");
  armu_aot_entry entry = { 0 };
  if (armu_aot_install(e, &entry, 1) != ARMU_ERR_STATE) check(ARMU_ERR_ARG, "installed code with the range forgotten");
  armu_engine_free(e);
  check(armu_jit_slots_again(), "armu_jit_slots_again");
  if (armu_jit_slots(1, 1) != ARMU_ERR_BUSY) check(ARMU_ERR_ARG, "a second range");
}

int main(int argc, char **argv) {
  const char *mode = argc >= 2 ? argv[1] : "";
#ifdef ARMU_HAS_JIT
  if (strcmp(mode, "norange") == 0 && constructor_pages != 1) {
    printf("FAIL constructor compiled %" PRIu64 " pages with one slot\n", constructor_pages);
    return 1;
  }
#endif
  uintptr_t top = own_intact();
  if (top < 4096) {
    printf("FAIL the program's functions end at the table index %" PRIuPTR ", below 4096\n", top);
    return 1;
  }
  if (strcmp(mode, "refuse") == 0) {
    world w;
    armu_config cfg = ARMU_CONFIG_INIT;
    check(armu_engine_new(&cfg, &w.e), "armu_engine_new");
    int32_t n = armu_aot_entries(w.e, NULL, 0);
    armu_engine_free(w.e);
    printf("%s refused: %s\n", n == ARMU_ERR_FORMAT ? "ok" : "FAIL", armu_strerror(n));
    return n == ARMU_ERR_FORMAT ? 0 : 1;
  }
  if (strcmp(mode, "words") == 0) {
    print_words();
    printf("ok words\n");
    return 0;
  }
  if (strcmp(mode, "again") == 0) {
    restore_again();
#if !defined(ARMU_HAS_JIT)
    mode = "aot";
#endif
  } else if (strcmp(mode, "norange") == 0 && argc == 4) {
    if (armu_jit_slots_again() != ARMU_ERR_STATE) check(ARMU_ERR_ARG, "armu_jit_slots_again without a range of the library");
    give_range(argv[2], argv[3]);
#if !defined(ARMU_HAS_JIT)
    mode = "aot";
#endif
  } else if (argc != 2 || (strcmp(mode, "jit") != 0 && strcmp(mode, "aot") != 0 && strcmp(mode, "pending") != 0 && strcmp(mode, "tampered") != 0 && strcmp(mode, "hollow") != 0 &&
                         strcmp(mode, "crowded") != 0 && strcmp(mode, "full") != 0)) {
    printf("FAIL usage: consume_jit jit|aot|pending|tampered|hollow|crowded|full|refuse|words|again|norange FIRST COUNT\n");
    return 1;
  }
  enum { STEPS = 6 + INVALIDATIONS };
  uint64_t interp[STEPS], compiled[STEPS];
  world w;
  open_world(&w, "interp");
  int n = scenario(&w, NULL, interp);
  open_world(&w, mode);
  scenario(&w, mode, compiled);
  for (int i = 0; i < n; i++) {
    if (interp[i] != compiled[i]) {
      printf("FAIL step %d: the %s run differs from the interpreter\n", i, mode);
      return 1;
    }
  }
  if (own_intact() != top) check(ARMU_ERR_STATE, "the program's functions moved");
  printf("own %d functions up to the table index %" PRIuPTR "\n", (int)OWN, top);
  print_words();
  printf("ok %s: %d steps equal\n", mode, n);
  return 0;
}
