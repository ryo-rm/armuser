/* Load a shared object that has no C library under it, and be its C library.

   The object (load_so_guest.c, built for AArch64 Linux as libguest.so) imports malloc, free, memcpy, strlen, puts and two functions of its own
   platform. No guest operating system runs: the loader of include/armuser/so.h puts the object into guest memory and binds each import to an
   address inside the host-call region of the engine, one per function. A call of such an address ends the run with ARMU_EV_HOSTCALL; the host reads
   the arguments from the registers the AAPCS64 gives them (x0 to x7), does the work in C, writes the result to x0 and runs again.

   Usage: load_so libguest.so */
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "armuser/cpu.h"
#include "armuser/mem.h"
#include "armuser/so.h"

/* The guest address space. The object goes where the loader proposes inside [LOAD, LOAD_END). The host-call region holds the imports the host
   supplies, 4 bytes apart, and after them the range where the loader gives every import nobody supplies an address of its own. */
enum { PAGE = 4096, LOAD = 0x10000000, LOAD_END = 0x20000000, STACK = 0x60000000, STACK_SIZE = 0x10000, HEAP = 0x61000000, HEAP_SIZE = 0x10000,
       TLS = 0x62000000, STUB = 0x63000000, HOST = 0x70000000, UNRESOLVED = 0x70001000, UNRESOLVED_SIZE = 0x1000, EXIT_PC = 0x7fff0000 };

static armu_engine *engine;
static armu_cpu *cpu;
static armu_so_set *so;
static uint64_t heap_used, heap_blocks;

static void check(int32_t err, const char *what) {
  if (err != ARMU_OK) { fprintf(stderr, "%s: %s %s\n", what, armu_strerror(err), so ? armu_so_message(so) : ""); exit(1); }
}

static int call(uint64_t function, uint64_t x0, uint64_t x1, uint64_t *result);

/* The host functions. Each gets the argument registers and returns x0. Pointers are guest addresses: the host reaches the bytes with armu_mem_read
   and armu_mem_write. */
static size_t guest_string(uint64_t address, char *buf, size_t n) {
  size_t i = 0;
  while (i + 1 < n && armu_mem_read(engine, address + i, buf + i, 1) == ARMU_OK && buf[i] != 0) i++;
  buf[i] = 0;
  return i;
}
static uint64_t host_malloc(const uint64_t *x) {   /* a heap that only grows and counts its blocks is enough here */
  const uint64_t address = HEAP + heap_used;
  heap_used += (x[0] + 15) & ~15ull;
  heap_blocks++;
  return heap_used <= HEAP_SIZE ? address : 0;
}
static uint64_t host_free(const uint64_t *x) {
  heap_blocks -= x[0] != 0;
  return 0;
}
static uint64_t host_memcpy(const uint64_t *x) {
  char buf[256];
  for (uint64_t done = 0; done < x[2];) {
    const size_t n = x[2] - done < sizeof buf ? (size_t) (x[2] - done) : sizeof buf;
    check(armu_mem_read(engine, x[1] + done, buf, n), "memcpy: read");
    check(armu_mem_write(engine, x[0] + done, buf, n), "memcpy: write");
    done += n;
  }
  return x[0];
}
static uint64_t host_strlen(const uint64_t *x) {
  char buf[256];
  return guest_string(x[0], buf, sizeof buf);
}
static uint64_t host_puts(const uint64_t *x) {
  char buf[256];
  guest_string(x[0], buf, sizeof buf);
  printf("  the guest says: %s\n", buf);
  return 0;
}
/* each(values, n, visit, user) calls the guest function visit(value, user) for every value: a guest callback from inside a host function. The
   host function runs the same cpu again for the callback. That is a nested loop of the host, not reentrancy of the core: call() saves the
   registers of the interrupted guest code and restores them when the callback has returned. */
static uint64_t host_each(const uint64_t *x) {
  const uint64_t values = x[0], n = x[1], visit = x[2], user = x[3];   /* copied: the callback overwrites the registers */
  for (uint64_t i = 0; i < n; i++) {
    int32_t value;
    uint64_t ignored;
    check(armu_mem_read(engine, values + 4 * i, &value, 4), "each: read");
    call(visit, (uint64_t) (int64_t) value, user, &ignored);
  }
  return 0;
}

static const struct { const char *name; uint64_t (*function)(const uint64_t *x); } imports[] = {
  { "malloc", host_malloc }, { "free", host_free }, { "memcpy", host_memcpy }, { "strlen", host_strlen }, { "puts", host_puts }, { "each", host_each },
};
enum { IMPORTS = sizeof imports / sizeof imports[0] };

/* The loader asks for every symbol the object does not define. The answer is a guest address: here HOST + 4 * i for the i-th host function. */
static int32_t resolve(void *user, uint32_t referrer, const char *name, uint32_t info, uint64_t *address) {
  (void) user;
  (void) referrer;
  (void) info;
  for (size_t i = 0; i < IMPORTS; i++) {
    if (strcmp(name, imports[i].name) == 0) {
      printf("  import %s: host function %zu\n", name, i);
      *address = HOST + 4 * i;
      return 1;
    }
  }
  printf("  import %s: nobody supplies it\n", name);
  return 0;
}

/* Call a guest function with two arguments and run until it returns to EXIT_PC, which is a breakpoint of the engine. Host calls are served on
   the way. Returns 1 with the function's x0, or 0 if the guest called an import that nobody supplies. */
static int call(uint64_t function, uint64_t x0, uint64_t x1, uint64_t *result) {
  armu_cpu_state *st = armu_cpu_state_ptr(cpu);
  const armu_cpu_state saved = *st;   /* all 1024 bytes: what the interrupted guest code had in its registers */
  int returned = 0;
  st->pc = function;
  st->x[0] = x0;
  st->x[1] = x1;
  st->x[30] = EXIT_PC;
  st->sp &= ~15ull;                   /* a nested call continues on the stack of the interrupted code */
  for (;;) {
    armu_event ev;
    check(armu_cpu_run(cpu, 0, 0, &ev), "armu_cpu_run");
    if (ev.kind == ARMU_EV_BREAKPOINT) {
      *result = st->x[0];
      returned = 1;
      break;
    }
    if (ev.kind == ARMU_EV_HOSTCALL && ev.addr < HOST + 4 * IMPORTS) {
      /* The core has already set pc to the return address (x30): writing x0 and running again returns into the guest. */
      st->x[0] = imports[(ev.addr - HOST) / 4].function(st->x);
      continue;
    }
    const char *name = ev.kind == ARMU_EV_HOSTCALL ? armu_so_unresolved(so, ev.addr) : NULL;
    if (name != NULL) {
      printf("  stopped: the guest called %s, which nobody supplies\n", name);
      break;
    }
    fprintf(stderr, "unexpected event %u, code %u, at pc 0x%" PRIx64 "\n", ev.kind, ev.code, st->pc);
    exit(1);
  }
  *st = saved;
  return returned;
}

static uint64_t symbol(const char *name) {
  armu_so_symbol s;
  check(armu_so_sym(so, ARMU_SO_ANY, name, &s), name);
  return s.addr;
}

int main(int argc, char **argv) {
  if (argc != 2) { fprintf(stderr, "usage: %s libguest.so\n", argv[0]); return 2; }
  FILE *f = fopen(argv[1], "rb");
  if (!f) { perror(argv[1]); return 1; }
  static unsigned char file[1 << 20];
  const size_t n = fread(file, 1, sizeof file, f);
  fclose(f);

  armu_config cfg = ARMU_CONFIG_INIT;
  check(armu_engine_new(&cfg, &engine), "armu_engine_new");
  check(armu_cpu_new(engine, &cpu), "armu_cpu_new");
  check(armu_mem_map(engine, STACK, STACK_SIZE, ARMU_PROT_R | ARMU_PROT_W, NULL), "map the stack");
  check(armu_mem_map(engine, HEAP, HEAP_SIZE, ARMU_PROT_R | ARMU_PROT_W, NULL), "map the heap");
  check(armu_mem_map(engine, STUB, PAGE, ARMU_PROT_R | ARMU_PROT_X, NULL), "map the descriptor resolver");
  check(armu_so_tlsdesc_stub(engine, STUB), "armu_so_tlsdesc_stub");
  check(armu_engine_set_hostcall_region(engine, HOST, UNRESOLVED + UNRESOLVED_SIZE - HOST), "hostcall region");
  check(armu_engine_set_breakpoints(engine, (uint64_t[]){ EXIT_PC }, 1), "breakpoints");
  armu_cpu_state_ptr(cpu)->sp = STACK + STACK_SIZE;

  /* 1. Load. The loader says how much memory the object needs and proposes an address; mapping it is the host's. */
  armu_so_config so_cfg = ARMU_SO_CONFIG_INIT;
  so_cfg.resolve = resolve;
  so_cfg.unresolved_lo = UNRESOLVED;
  so_cfg.unresolved_size = UNRESOLVED_SIZE;
  so_cfg.tlsdesc = STUB;
  uint64_t size, align, address;
  check(armu_so_new(&so_cfg, &so), "armu_so_new");
  check(armu_so_measure(so, file, n, &size, &align), "armu_so_measure");
  check(armu_so_propose(so, size, align, LOAD, LOAD_END, &address), "armu_so_propose");
  check(armu_mem_map(engine, address, size, ARMU_PROT_R | ARMU_PROT_W | ARMU_PROT_X, NULL), "map the object");
  check(armu_so_add(so, engine, file, n, "libguest.so", address, NULL), "armu_so_add");
  printf("libguest.so: 0x%" PRIx64 " bytes at 0x%" PRIx64 "\n", size, address);

  /* 2. Link. Every import goes through resolve above. */
  check(armu_so_relocate(so, engine), "armu_so_relocate");

  /* 3. One thread: its thread-local block, filled by the loader, and the thread pointer. */
  check(armu_so_tls_layout(so, &size, &align), "armu_so_tls_layout");
  check(armu_mem_map(engine, TLS, PAGE, ARMU_PROT_R | ARMU_PROT_W, NULL), "map the thread-local block");
  check(armu_so_tls_init(so, engine, TLS), "armu_so_tls_init");
  armu_cpu_state_ptr(cpu)->tpidr_el0 = TLS;

  /* 4. The initialisers, in the order the loader gives. */
  uint64_t functions[8], result;
  size_t count;
  check(armu_so_init_list(so, engine, functions, 8, &count), "armu_so_init_list");
  printf("initialisers: %zu\n", count);
  for (size_t i = 0; i < count && i < 8; i++) call(functions[i], 0, 0, &result);

  /* 5. Call an exported function. Its argument is a string the host puts into guest memory; its result is a string the guest allocated
     with the host's malloc. */
  const char name[] = "host";
  const uint64_t argument = HEAP + HEAP_SIZE - 16;
  char text[64];
  check(armu_mem_write(engine, argument, name, sizeof name), "write the argument");
  printf("greet(\"%s\")\n", name);
  call(symbol("greet"), argument, 0, &result);
  guest_string(result, text, sizeof text);
  printf("  returned \"%s\", blocks on the host's heap: %" PRIu64 "\n", text, heap_blocks);
  call(symbol("release"), result, 0, &result);
  printf("release: blocks on the host's heap: %" PRIu64 "\n", heap_blocks);

  /* 6. A guest callback inside a host function: sum calls the host's each, which calls the guest's add for every value. */
  const int32_t values[] = { 1, 2, 3, 4 };
  check(armu_mem_write(engine, argument - 16, values, sizeof values), "write the values");
  printf("sum({1, 2, 3, 4})\n");
  call(symbol("sum"), argument - 16, 4, &result);
  printf("  returned %" PRIu64 ": 10 and the 2 calls its thread-local counter has seen\n", result);

  /* 7. An import nobody supplies. The object still loads; the call stops, and the address it stopped at names the function. */
  printf("launch(3)\n");
  if (call(symbol("launch"), 3, 0, &result)) printf("  returned %" PRIu64 "\n", result);

  armu_so_free(so);
  armu_cpu_free(cpu);
  armu_engine_free(engine);
  return 0;
}
