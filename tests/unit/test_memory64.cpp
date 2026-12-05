// Tests that only a memory64 module can pass: guest memory whose host buffer lies above 4 GiB of the module's linear memory.
#include <stdlib.h>
#include <string.h>
#include "armuser/cpu.h"
#include "armuser/mem.h"
#define DOCTEST_CONFIG_IMPLEMENT
#include <doctest/doctest.h>
#include "run_tests.h"

static const uint64_t kGiB = 1ull << 30;
static const uint64_t kBase = 0x400000, kSize = 0x10000;

// A zeroed buffer of n bytes that begins above 4 GiB: the last bytes of a block of 4 GiB + n, whose first pages nobody touches. Free the block with free_above.
static void *block;
static uint8_t *buffer_above_4gib(size_t n) {
  block = aligned_alloc(4096, 4 * kGiB + n);
  REQUIRE(block != NULL);
  uint8_t *p = (uint8_t *) block + 4 * kGiB;
  memset(p, 0, n);
  return p;
}
static void free_above(void) { free(block); }

TEST_CASE("test_direct_region_above_4gib_runs_code_and_stores") {
  uint8_t *host = buffer_above_4gib(kSize);
  CHECK_EQ((uintptr_t) host >= 4 * kGiB, 1);
  armu_config cfg = ARMU_CONFIG_INIT;
  armu_engine *e;
  armu_cpu *c;
  REQUIRE_EQ(armu_engine_new(&cfg, &e), ARMU_OK);
  REQUIRE_EQ(armu_mem_map_direct(e, kBase, kSize, host, ARMU_PROT_R | ARMU_PROT_W | ARMU_PROT_X), ARMU_OK);
  REQUIRE_EQ(armu_cpu_new(e, &c), ARMU_OK);
  const uint32_t code[] = {0x91000c20 /* add x0, x1, #3 */, 0xf9000040 /* str x0, [x2] */, 0xf9400043 /* ldr x3, [x2] */, 0xd4002461 /* svc #0x123 */};
  REQUIRE_EQ(armu_mem_write(e, kBase, code, sizeof code), ARMU_OK);
  armu_cpu_state *st = armu_cpu_state_ptr(c);
  st->pc = kBase;
  st->x[1] = 10;
  st->x[2] = kBase + 0x1000;
  armu_event ev;
  CHECK_EQ(armu_cpu_run(c, 0, 0, &ev), ARMU_OK);
  CHECK_EQ(ev.kind, ARMU_EV_SYSCALL);
  CHECK_EQ(st->x[0], 13);
  CHECK_EQ(st->x[3], 13);
  uint64_t stored;
  memcpy(&stored, host + 0x1000, 8);
  CHECK_EQ(stored, 13);
  armu_cpu_free(c);
  armu_engine_free(e);
  free_above();
}

TEST_CASE("test_mapped_page_above_4gib_is_read_and_written_by_the_host") {
  uint8_t *host = buffer_above_4gib(4096);
  CHECK_EQ((uintptr_t) host >= 4 * kGiB, 1);
  armu_config cfg = ARMU_CONFIG_INIT;
  armu_engine *e;
  REQUIRE_EQ(armu_engine_new(&cfg, &e), ARMU_OK);
  REQUIRE_EQ(armu_mem_map(e, 0x10000000000ull, 4096, ARMU_PROT_R | ARMU_PROT_W, host), ARMU_OK);   // a guest address of 1 TiB: the guest space is larger than the host's
  const uint64_t value = 0x1122334455667788ull;
  REQUIRE_EQ(armu_mem_write(e, 0x10000000000ull + 8, &value, 8), ARMU_OK);
  uint64_t seen;
  memcpy(&seen, host + 8, 8);
  CHECK_EQ(seen, value);
  uint64_t back = 0;
  REQUIRE_EQ(armu_mem_read(e, 0x10000000000ull + 8, &back, 8), ARMU_OK);
  CHECK_EQ(back, value);
  armu_engine_free(e);
  free_above();
}

TEST_CASE("test_the_module_has_64_bit_pointers") { CHECK_EQ(sizeof(void *), 8); }

int main(int argc, char **argv) {
  doctest::Context context(argc, argv);
  return run_tests(context);
}
