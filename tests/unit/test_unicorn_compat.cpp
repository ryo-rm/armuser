// Tests of the Unicorn-compatible API (include/armuser/compat/unicorn.h) for what the upstream Unicorn tests do not reach. Guests are hand-assembled words.
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <initializer_list>
#include <string>
#include "armuser/compat/unicorn.h"
#define DOCTEST_CONFIG_IMPLEMENT
#include <doctest/doctest.h>

namespace {

const uint64_t CODE = 0x10000, DATA = 0x20000;
const uint32_t NOP = 0xd503201f, SVC = 0xd4000001, UDF = 0, BRK = 0xd4200000, LOOP = 0x14000000;
const uint32_t ADD_X0_X0_X1 = 0x8b010000, B_SKIP_ONE = 0x14000002;
const uint32_t LDR_X2_X3 = 0xf9400062, STR_X2_X3_8 = 0xf9000462;
const uint32_t MSR_TPIDR_EL0_X1 = 0xd51bd041, MRS_X2_TPIDR_EL0 = 0xd53bd042;
constexpr uint32_t mov(unsigned rd, unsigned imm16) { return 0xd2800000u | imm16 << 5 | rd; }

#define REQUIRE_UC(expr)                                                                                       \
  do {                                                                                                         \
    if ((expr) != UC_ERR_OK) { printf("SETUP FAILED %s:%d %s\n", __FILE__, __LINE__, #expr); abort(); }          \
  } while (0)

// An engine with the words at CODE (one executable page) and a zeroed read-write page at DATA; x3 = DATA.
struct Vm {
  uc_engine *uc = nullptr;
  uint64_t end = CODE;
  Vm(std::initializer_list<uint32_t> words) {
    REQUIRE_UC(uc_open(UC_ARCH_ARM64, UC_MODE_ARM, &uc));
    REQUIRE_UC(uc_mem_map(uc, CODE, 0x1000, UC_PROT_READ | UC_PROT_EXEC));
    REQUIRE_UC(uc_mem_map(uc, DATA, 0x1000, UC_PROT_READ | UC_PROT_WRITE));
    for (uint32_t w : words) {
      REQUIRE_UC(uc_mem_write(uc, end, &w, 4));
      end += 4;
    }
    set(UC_ARM64_REG_X3, DATA);
  }
  ~Vm() { uc_close(uc); }
  uint64_t get(int reg) {
    uint64_t v = 0;
    REQUIRE_UC(uc_reg_read(uc, reg, &v));
    return v;
  }
  void set(int reg, uint64_t v) { REQUIRE_UC(uc_reg_write(uc, reg, &v)); }
  uc_err run() { return uc_emu_start(uc, CODE, end, 0, 0); }
  uc_hook hook(int type, void *callback, void *user) {
    uc_hook h = 0;
    REQUIRE_UC(uc_hook_add(uc, &h, type, callback, user, 1, 0));
    return h;
  }
};
template <class F> void *fn(F *f) { return reinterpret_cast<void *>(f); }

// A trace of hook calls: a letter and the offset from CODE (or DATA) per call.
struct Trace {
  char text[256] = "";
  void add(char tag, uint64_t v) {
    size_t n = strlen(text);
    snprintf(text + n, sizeof(text) - n, "%c%" PRIx64 " ", tag, v);
  }
};
void trace_block(uc_engine *, uint64_t addr, uint32_t, void *user) { static_cast<Trace *>(user)->add('B', addr - CODE); }
void trace_code(uc_engine *, uint64_t addr, uint32_t, void *user) { static_cast<Trace *>(user)->add('C', addr - CODE); }
void trace_intr(uc_engine *, uint32_t intno, void *user) { static_cast<Trace *>(user)->add('I', intno); }

TEST_CASE("test_open_takes_only_little_endian_arm64") {
  uc_engine *uc = nullptr;
  CHECK_EQ(uc_open(UC_ARCH_ARM, UC_MODE_ARM, &uc), UC_ERR_ARCH);
  CHECK_EQ(uc_open(UC_ARCH_X86, UC_MODE_ARM, &uc), UC_ERR_ARCH);
  CHECK_EQ(uc_open(UC_ARCH_ARM64, UC_MODE_BIG_ENDIAN, &uc), UC_ERR_MODE);
  CHECK_EQ(uc_version(nullptr, nullptr), UC_MAKE_VERSION(UC_API_MAJOR, UC_API_MINOR) | UC_API_PATCH << 8 | UC_API_EXTRA);
  CHECK_EQ(uc_arch_supported(UC_ARCH_ARM64), 1);
  CHECK_EQ(uc_arch_supported(UC_ARCH_ARM), 0);
}

TEST_CASE("test_map_refuses_unaligned_and_overlapping_ranges_and_unmap_splits_a_region") {
  Vm vm({NOP});
  CHECK_EQ(uc_mem_map(vm.uc, 0x30800, 0x1000, UC_PROT_ALL), UC_ERR_ARG);
  CHECK_EQ(uc_mem_map(vm.uc, 0x30000, 0, UC_PROT_ALL), UC_ERR_ARG);
  CHECK_EQ(uc_mem_map(vm.uc, DATA, 0x2000, UC_PROT_ALL), UC_ERR_MAP);
  CHECK_EQ(uc_mem_map(vm.uc, 0x30000, 0x3000, UC_PROT_READ), UC_ERR_OK);
  CHECK_EQ(uc_mem_unmap(vm.uc, 0x31000, 0x1000), UC_ERR_OK);
  CHECK_EQ(uc_mem_unmap(vm.uc, 0x30000, 0x3000), UC_ERR_NOMEM);
  // Size 0 at an aligned address does nothing and succeeds, as in Unicorn; unaligned it is refused.
  CHECK_EQ(uc_mem_unmap(vm.uc, 0x31000, 0), UC_ERR_OK);
  CHECK_EQ(uc_mem_protect(vm.uc, 0x31000, 0, UC_PROT_ALL), UC_ERR_OK);
  CHECK_EQ(uc_mem_unmap(vm.uc, 0x31800, 0), UC_ERR_ARG);
  uc_mem_region *regions = nullptr;
  uint32_t count = 0;
  REQUIRE_UC(uc_mem_regions(vm.uc, &regions, &count));
  CHECK_EQ(count, 4);
  CHECK_EQ(regions[2].begin, 0x30000);
  CHECK_EQ(regions[2].end, 0x30fff);
  CHECK_EQ(regions[3].begin, 0x32000);
  CHECK_EQ(regions[3].perms, UC_PROT_READ);
  CHECK_EQ(uc_free(regions), UC_ERR_OK);
  uint8_t buf[8];
  CHECK_EQ(uc_mem_read(vm.uc, 0x30ffc, buf, 8), UC_ERR_READ_UNMAPPED);
  CHECK_EQ(uc_mem_write(vm.uc, 0x30ffc, buf, 4), UC_ERR_OK);
}

bool allow_write(uc_engine *uc, uc_mem_type type, uint64_t address, int, int64_t, void *user) {
  static_cast<Trace *>(user)->add(type == UC_MEM_WRITE_PROT ? 'P' : '?', address - DATA);
  return uc_mem_protect(uc, DATA, 0x1000, UC_PROT_READ | UC_PROT_WRITE) == UC_ERR_OK;
}

TEST_CASE("test_a_write_to_a_read_only_page_stops_at_the_instruction_until_a_hook_allows_it") {
  Vm vm({mov(2, 0x55), STR_X2_X3_8, NOP});
  REQUIRE_UC(uc_mem_protect(vm.uc, DATA, 0x1000, UC_PROT_READ));
  CHECK_EQ(vm.run(), UC_ERR_WRITE_PROT);
  CHECK_EQ(vm.get(UC_ARM64_REG_PC), CODE + 4);
  CHECK_EQ(uc_errno(vm.uc), UC_ERR_WRITE_PROT);
  Trace t;
  vm.hook(UC_HOOK_MEM_WRITE_PROT, fn(allow_write), &t);
  CHECK_EQ(vm.run(), UC_ERR_OK);
  CHECK_EQ(std::string(t.text), "P8 ");
  uint64_t stored = 0;
  REQUIRE_UC(uc_mem_read(vm.uc, DATA + 8, &stored, 8));
  CHECK_EQ(stored, 0x55);
}

bool map_the_page(uc_engine *uc, uc_mem_type, uint64_t address, int, int64_t, void *) {
  return uc_mem_map(uc, address & ~0xfffull, 0x1000, UC_PROT_READ) == UC_ERR_OK;
}
bool claim_without_mapping(uc_engine *, uc_mem_type, uint64_t, int, int64_t, void *) { return true; }

TEST_CASE("test_an_unmapped_read_continues_only_if_the_hook_mapped_the_address") {
  Vm vm({LDR_X2_X3, NOP});
  vm.set(UC_ARM64_REG_X3, 0x50008);
  vm.set(UC_ARM64_REG_X2, 9);
  uc_hook h = vm.hook(UC_HOOK_MEM_READ_UNMAPPED, fn(claim_without_mapping), nullptr);
  CHECK_EQ(vm.run(), UC_ERR_READ_UNMAPPED);
  CHECK_EQ(vm.get(UC_ARM64_REG_X2), 9);
  REQUIRE_UC(uc_hook_del(vm.uc, h));
  vm.hook(UC_HOOK_MEM_READ_UNMAPPED, fn(map_the_page), nullptr);
  CHECK_EQ(vm.run(), UC_ERR_OK);
  CHECK_EQ(vm.get(UC_ARM64_REG_X2), 0);
  CHECK_EQ(vm.get(UC_ARM64_REG_PC), vm.end);
}

TEST_CASE("test_registers_have_the_sizes_of_their_names") {
  Vm vm({NOP});
  vm.set(UC_ARM64_REG_X1, ~0ull);
  uint32_t w = 5;
  REQUIRE_UC(uc_reg_write(vm.uc, UC_ARM64_REG_W1, &w));
  CHECK_EQ(vm.get(UC_ARM64_REG_X1), 5);
  uint8_t q[16], ones[16];
  memset(ones, 0xff, 16);
  REQUIRE_UC(uc_reg_write(vm.uc, UC_ARM64_REG_Q7, ones));
  uint64_t d = 1;
  REQUIRE_UC(uc_reg_write(vm.uc, UC_ARM64_REG_D7, &d));
  REQUIRE_UC(uc_reg_read(vm.uc, UC_ARM64_REG_V7, q));
  CHECK_EQ(q[0], 1);
  CHECK_EQ(q[7], 0);
  CHECK_EQ(q[8], 0xff);
  uint64_t x = 0;
  size_t size = 4;
  CHECK_EQ(uc_reg_read2(vm.uc, UC_ARM64_REG_X1, &x, &size), UC_ERR_OVERFLOW);
  size = 16;
  CHECK_EQ(uc_reg_read2(vm.uc, UC_ARM64_REG_X1, &x, &size), UC_ERR_OK);
  CHECK_EQ(size, 8);
  CHECK_EQ(uc_reg_read(vm.uc, UC_ARM64_REG_TTBR0_EL1, &x), UC_ERR_ARG);
  uint32_t fpcr = 1 << 22 | 1 << 8;   // RMode, which the core implements, and a trap enable, which it does not
  CHECK_EQ(uc_reg_write(vm.uc, UC_ARM64_REG_FPCR, &fpcr), UC_ERR_OK);
  CHECK_EQ(uc_reg_read(vm.uc, UC_ARM64_REG_FPCR, &fpcr), UC_ERR_OK);
  CHECK_EQ(fpcr, 1 << 22);
  fpcr = 0;
  CHECK_EQ(uc_reg_write(vm.uc, UC_ARM64_REG_FPCR, &fpcr), UC_ERR_OK);
  vm.set(UC_ARM64_REG_XZR, 7);
  CHECK_EQ(vm.get(UC_ARM64_REG_XZR), 0);
  uint64_t a = 0, b = 0;
  int ids[2] = {UC_ARM64_REG_X1, UC_ARM64_REG_X3};
  void *vals[2] = {&a, &b};
  REQUIRE_UC(uc_reg_read_batch(vm.uc, ids, vals, 2));
  CHECK_EQ(a, 5);
  CHECK_EQ(b, DATA);
}

TEST_CASE("test_cp_reg_reaches_the_system_registers_of_the_core") {
  Vm vm({NOP});
  vm.set(UC_ARM64_REG_TPIDR_EL0, 0x1234);
  uc_arm64_cp_reg tpidr_el0 = {13, 0, 3, 3, 2, 0}, sctlr_el1 = {1, 0, 3, 0, 0, 0};
  CHECK_EQ(uc_reg_read(vm.uc, UC_ARM64_REG_CP_REG, &tpidr_el0), UC_ERR_OK);
  CHECK_EQ(tpidr_el0.val, 0x1234);
  tpidr_el0.val = 0x5678;
  CHECK_EQ(uc_reg_write(vm.uc, UC_ARM64_REG_CP_REG, &tpidr_el0), UC_ERR_OK);
  CHECK_EQ(vm.get(UC_ARM64_REG_TPIDR_EL0), 0x5678);
  CHECK_EQ(uc_reg_read(vm.uc, UC_ARM64_REG_CP_REG, &sctlr_el1), UC_ERR_OK);
  CHECK_EQ(sctlr_el1.val, 0x34D58800);
  CHECK_EQ(uc_reg_write(vm.uc, UC_ARM64_REG_CP_REG, &sctlr_el1), UC_ERR_ARG);
  uc_arm64_cp_reg ttbr0_el1 = {2, 0, 3, 0, 0, 0};
  CHECK_EQ(uc_reg_read(vm.uc, UC_ARM64_REG_CP_REG, &ttbr0_el1), UC_ERR_ARG);
}

TEST_CASE("test_a_context_restores_the_registers") {
  Vm vm({mov(0, 9), NOP});
  vm.set(UC_ARM64_REG_X0, 4);
  uc_context *ctx = nullptr;
  REQUIRE_UC(uc_context_alloc(vm.uc, &ctx));
  CHECK_EQ(vm.run(), UC_ERR_OK);
  CHECK_EQ(vm.get(UC_ARM64_REG_X0), 9);
  uint64_t saved = 0, patched = 6;
  REQUIRE_UC(uc_context_reg_read(ctx, UC_ARM64_REG_X0, &saved));
  CHECK_EQ(saved, 4);
  REQUIRE_UC(uc_context_reg_write(ctx, UC_ARM64_REG_X1, &patched));
  REQUIRE_UC(uc_context_restore(vm.uc, ctx));
  CHECK_EQ(vm.get(UC_ARM64_REG_X0), 4);
  CHECK_EQ(vm.get(UC_ARM64_REG_X1), 6);
  CHECK_EQ(uc_context_size(vm.uc), 1024);
  CHECK_EQ(uc_context_free(ctx), UC_ERR_OK);
}

// uc_context_save fills a buffer of the caller's, which need not be aligned, and uc_context_restore takes it back with the exclusive
// monitor cleared. The registers of such a buffer are read and written one at a time, with their sizes, and in batches.
TEST_CASE("test_a_context_in_a_buffer_of_the_caller_is_saved_restored_and_edited_in_batches") {
  Vm vm({mov(0, 9), mov(1, 8), NOP});
  vm.set(UC_ARM64_REG_X0, 4);
  vm.set(UC_ARM64_REG_X1, 5);
  alignas(8) uint8_t room[1024 + 1];
  uc_context *ctx = reinterpret_cast<uc_context *>(room + 1);   // off by one byte from any alignment
  CHECK_EQ(uc_context_save(vm.uc, nullptr), UC_ERR_ARG);
  REQUIRE_UC(uc_context_save(vm.uc, ctx));
  CHECK_EQ(vm.run(), UC_ERR_OK);
  CHECK_EQ(vm.get(UC_ARM64_REG_X0), 9);
  // one register with its size
  uint64_t x = 0;
  size_t size = 4;
  CHECK_EQ(uc_context_reg_read2(ctx, UC_ARM64_REG_X0, &x, &size), UC_ERR_OVERFLOW);
  size = 8;
  CHECK_EQ(uc_context_reg_read2(ctx, UC_ARM64_REG_X0, &x, &size), UC_ERR_OK);
  CHECK_EQ(x, 4);
  CHECK_EQ(uc_context_reg_read2(ctx, UC_ARM64_REG_X0, &x, nullptr), UC_ERR_ARG);
  x = 0x44;
  size = 8;
  CHECK_EQ(uc_context_reg_write2(ctx, UC_ARM64_REG_X0, &x, &size), UC_ERR_OK);
  size = 2;
  CHECK_EQ(uc_context_reg_write2(ctx, UC_ARM64_REG_X0, &x, &size), UC_ERR_OVERFLOW);
  CHECK_EQ(uc_context_reg_write2(ctx, UC_ARM64_REG_X0, &x, nullptr), UC_ERR_ARG);
  // batches, without sizes and with them
  uint64_t a = 0, b = 0, c = 0x55, d = 0x66;
  int ids[2] = {UC_ARM64_REG_X0, UC_ARM64_REG_X1};
  void *out[2] = {&a, &b};
  REQUIRE_UC(uc_context_reg_read_batch(ctx, ids, out, 2));
  CHECK_EQ(a, 0x44);
  CHECK_EQ(b, 5);
  void *in[2] = {&c, &d};
  REQUIRE_UC(uc_context_reg_write_batch(ctx, ids, in, 2));
  size_t sizes[2] = {8, 8};
  a = b = 0;
  REQUIRE_UC(uc_context_reg_read_batch2(ctx, ids, out, sizes, 2));
  CHECK_EQ(a, 0x55);
  CHECK_EQ(b, 0x66);
  CHECK_EQ(sizes[0], 8);
  sizes[1] = 4;
  CHECK_EQ(uc_context_reg_read_batch2(ctx, ids, out, sizes, 2), UC_ERR_OVERFLOW);   // the second register does not fit
  CHECK_EQ(uc_context_reg_read_batch2(ctx, ids, out, nullptr, 2), UC_ERR_ARG);
  c = 0x77; d = 0x88;
  const void *cin[2] = {&c, &d};
  sizes[0] = sizes[1] = 8;
  REQUIRE_UC(uc_context_reg_write_batch2(ctx, ids, cin, sizes, 2));
  CHECK_EQ(uc_context_reg_write_batch2(ctx, ids, cin, nullptr, 2), UC_ERR_ARG);
  CHECK_EQ(uc_context_reg_read_batch(ctx, ids, out, -1), UC_ERR_ARG);
  CHECK_EQ(uc_context_reg_read_batch(nullptr, ids, out, 2), UC_ERR_ARG);
  int bad[1] = {UC_ARM64_REG_CP_REG};
  CHECK_EQ(uc_context_reg_read_batch(ctx, bad, out, 1), UC_ERR_ARG);   // a context has no system registers beyond its own
  CHECK_EQ(uc_context_restore(vm.uc, nullptr), UC_ERR_ARG);
  REQUIRE_UC(uc_context_restore(vm.uc, ctx));
  CHECK_EQ(vm.get(UC_ARM64_REG_X0), 0x77);
  CHECK_EQ(vm.get(UC_ARM64_REG_X1), 0x88);
  CHECK_EQ(vm.get(UC_ARM64_REG_X3), DATA);
}

// The registers of the engine in batches and with sizes: what the single calls do, in the order of the list, up to the first that fails.
TEST_CASE("test_engine_registers_are_read_and_written_in_batches_and_with_sizes") {
  Vm vm({NOP});
  uint64_t a = 0x11, b = 0x22, x = 0, y = 0;
  int ids[2] = {UC_ARM64_REG_X1, UC_ARM64_REG_X2};
  void *in[2] = {&a, &b};
  REQUIRE_UC(uc_reg_write_batch(vm.uc, ids, in, 2));
  CHECK_EQ(vm.get(UC_ARM64_REG_X1), 0x11);
  CHECK_EQ(vm.get(UC_ARM64_REG_X2), 0x22);
  void *out[2] = {&x, &y};
  size_t sizes[2] = {8, 8};
  REQUIRE_UC(uc_reg_read_batch2(vm.uc, ids, out, sizes, 2));
  CHECK_EQ(x, 0x11);
  CHECK_EQ(y, 0x22);
  CHECK_EQ(uc_reg_read_batch2(vm.uc, ids, out, nullptr, 2), UC_ERR_ARG);
  a = 0x33; b = 0x44;
  const void *cin[2] = {&a, &b};
  sizes[0] = 8; sizes[1] = 4;
  CHECK_EQ(uc_reg_write_batch2(vm.uc, ids, cin, sizes, 2), UC_ERR_OVERFLOW);   // the first was written, the second is too small
  CHECK_EQ(vm.get(UC_ARM64_REG_X1), 0x33);
  CHECK_EQ(vm.get(UC_ARM64_REG_X2), 0x22);
  sizes[1] = 8;
  REQUIRE_UC(uc_reg_write_batch2(vm.uc, ids, cin, sizes, 2));
  CHECK_EQ(vm.get(UC_ARM64_REG_X2), 0x44);
  CHECK_EQ(uc_reg_write_batch2(vm.uc, ids, cin, nullptr, 2), UC_ERR_ARG);
  size_t size = 8;
  uint64_t v = 0x99;
  REQUIRE_UC(uc_reg_write2(vm.uc, UC_ARM64_REG_X5, &v, &size));
  CHECK_EQ(vm.get(UC_ARM64_REG_X5), 0x99);
  size = 4;
  CHECK_EQ(uc_reg_write2(vm.uc, UC_ARM64_REG_X5, &v, &size), UC_ERR_OVERFLOW);
  CHECK_EQ(uc_reg_write2(vm.uc, UC_ARM64_REG_X5, &v, nullptr), UC_ERR_ARG);
  CHECK_EQ(uc_reg_write_batch(vm.uc, ids, in, 0), UC_ERR_OK);
  CHECK_EQ(uc_reg_write_batch(vm.uc, nullptr, in, 2), UC_ERR_ARG);
}

// uc_mem_map_ptr maps memory of the caller: the guest's stores are in it, and the caller's bytes are what the guest loads.
TEST_CASE("test_memory_of_the_caller_is_what_the_guest_reads_and_writes") {
  Vm vm({LDR_X2_X3, STR_X2_X3_8});
  uint64_t *page = static_cast<uint64_t *>(aligned_alloc(4096, 4096));
  memset(page, 0, 4096);
  page[0] = 0x1234;
  const uint64_t at = 0x30000;
  CHECK_EQ(uc_mem_map_ptr(vm.uc, at, 4096, UC_PROT_READ | UC_PROT_WRITE, nullptr), UC_ERR_ARG);
  CHECK_EQ(uc_mem_map_ptr(vm.uc, at + 1, 4096, UC_PROT_READ | UC_PROT_WRITE, page), UC_ERR_ARG);
  CHECK_EQ(uc_mem_map_ptr(vm.uc, DATA, 4096, UC_PROT_READ | UC_PROT_WRITE, page), UC_ERR_MAP);   // over a region
  REQUIRE_UC(uc_mem_map_ptr(vm.uc, at, 4096, UC_PROT_READ | UC_PROT_WRITE, page));
  vm.set(UC_ARM64_REG_X3, at);
  CHECK_EQ(vm.run(), UC_ERR_OK);
  CHECK_EQ(vm.get(UC_ARM64_REG_X2), 0x1234);
  CHECK_EQ(page[1], 0x1234);
  uint64_t v = 0;
  REQUIRE_UC(uc_mem_read(vm.uc, at + 8, &v, 8));
  CHECK_EQ(v, 0x1234);
  REQUIRE_UC(uc_mem_unmap(vm.uc, at, 4096));
  free(page);
}

TEST_CASE("test_strerror_names_the_codes") {
  CHECK_EQ(std::string(uc_strerror(UC_ERR_OK)), "ok");
  CHECK_EQ(std::string(uc_strerror(UC_ERR_NOMEM)), "out of memory");
  CHECK_EQ(std::string(uc_strerror(UC_ERR_ARCH)), "architecture not supported");
  CHECK_EQ(std::string(uc_strerror(UC_ERR_HANDLE)), "invalid handle");
  CHECK_EQ(std::string(uc_strerror(UC_ERR_MODE)), "mode not supported");
  CHECK_EQ(std::string(uc_strerror(UC_ERR_VERSION)), "version not supported");
  CHECK_EQ(std::string(uc_strerror(UC_ERR_READ_UNMAPPED)), "read of unmapped memory");
  CHECK_EQ(std::string(uc_strerror(UC_ERR_WRITE_UNMAPPED)), "write to unmapped memory");
  CHECK_EQ(std::string(uc_strerror(UC_ERR_FETCH_UNMAPPED)), "fetch from unmapped memory");
  CHECK_EQ(std::string(uc_strerror(UC_ERR_HOOK)), "hook type not available");
  CHECK_EQ(std::string(uc_strerror(UC_ERR_INSN_INVALID)), "invalid instruction");
  CHECK_EQ(std::string(uc_strerror(UC_ERR_MAP)), "invalid memory mapping");
  CHECK_EQ(std::string(uc_strerror(UC_ERR_WRITE_PROT)), "write to write-protected memory");
  CHECK_EQ(std::string(uc_strerror(UC_ERR_READ_PROT)), "read of read-protected memory");
  CHECK_EQ(std::string(uc_strerror(UC_ERR_FETCH_PROT)), "fetch from non-executable memory");
  CHECK_EQ(std::string(uc_strerror(UC_ERR_ARG)), "invalid argument");
  CHECK_EQ(std::string(uc_strerror(UC_ERR_READ_UNALIGNED)), "unaligned read");
  CHECK_EQ(std::string(uc_strerror(UC_ERR_WRITE_UNALIGNED)), "unaligned write");
  CHECK_EQ(std::string(uc_strerror(UC_ERR_FETCH_UNALIGNED)), "unaligned fetch");
  CHECK_EQ(std::string(uc_strerror(UC_ERR_HOOK_EXIST)), "hook exists already");
  CHECK_EQ(std::string(uc_strerror(UC_ERR_RESOURCE)), "insufficient resource");
  CHECK_EQ(std::string(uc_strerror(UC_ERR_EXCEPTION)), "unhandled CPU exception");
  CHECK_EQ(std::string(uc_strerror(UC_ERR_OVERFLOW)), "buffer too small");
  CHECK_EQ(std::string(uc_strerror(static_cast<uc_err>(99))), "unknown error code");
}

// A load does not end a translation block, a branch does: blocks at 0 and at the branch target only.
TEST_CASE("test_block_hooks_see_translation_blocks_and_code_hooks_every_instruction") {
  Vm vm({mov(0, 1), LDR_X2_X3, mov(1, 2), B_SKIP_ONE, NOP, LDR_X2_X3, ADD_X0_X0_X1});
  Trace blocks;
  uc_hook h = vm.hook(UC_HOOK_BLOCK, fn(trace_block), &blocks);
  CHECK_EQ(vm.run(), UC_ERR_OK);
  CHECK_EQ(std::string(blocks.text), "B0 B14 ");
  CHECK_EQ(vm.get(UC_ARM64_REG_X0), 3);
  REQUIRE_UC(uc_hook_del(vm.uc, h));
  CHECK_EQ(uc_hook_del(vm.uc, h), UC_ERR_HANDLE);
  Trace both;
  vm.hook(UC_HOOK_BLOCK, fn(trace_block), &both);
  vm.hook(UC_HOOK_CODE, fn(trace_code), &both);
  CHECK_EQ(vm.run(), UC_ERR_OK);
  CHECK_EQ(std::string(both.text), "B0 C0 C4 C8 Cc B14 C14 C18 ");
  CHECK_EQ(std::string(blocks.text), "B0 B14 ");
}

void stop_at_the_second(uc_engine *uc, uint64_t addr, uint32_t, void *) {
  if (addr == CODE + 4) uc_emu_stop(uc);
}

TEST_CASE("test_a_count_and_a_stop_end_the_emulation_between_instructions") {
  Vm vm({mov(0, 1), mov(1, 2), mov(2, 3), NOP});
  Trace t;
  uc_hook h = vm.hook(UC_HOOK_CODE, fn(trace_code), &t);
  CHECK_EQ(uc_emu_start(vm.uc, CODE, vm.end, 0, 2), UC_ERR_OK);
  CHECK_EQ(std::string(t.text), "C0 C4 ");
  CHECK_EQ(vm.get(UC_ARM64_REG_PC), CODE + 8);
  CHECK_EQ(vm.get(UC_ARM64_REG_X2), 0);
  REQUIRE_UC(uc_hook_del(vm.uc, h));
  vm.set(UC_ARM64_REG_X1, 0);
  vm.hook(UC_HOOK_CODE, fn(stop_at_the_second), nullptr);
  CHECK_EQ(vm.run(), UC_ERR_OK);
  CHECK_EQ(vm.get(UC_ARM64_REG_PC), CODE + 4);
  CHECK_EQ(vm.get(UC_ARM64_REG_X1), 0);
  CHECK_EQ(uc_emu_stop(vm.uc), UC_ERR_OK);
}

TEST_CASE("test_exits_replace_the_until_address") {
  Vm vm({mov(0, 1), mov(1, 2), mov(2, 3), NOP});
  uint64_t exits[2] = {CODE + 8, CODE + 0x100}, read_back[2] = {0, 0};
  size_t count = 0;
  CHECK_EQ(uc_ctl_set_exits(vm.uc, exits, (size_t) 2), UC_ERR_ARG);
  CHECK_EQ(uc_ctl_exits_enable(vm.uc), UC_ERR_OK);
  CHECK_EQ(uc_ctl_set_exits(vm.uc, exits, (size_t) 2), UC_ERR_OK);
  CHECK_EQ(uc_ctl_get_exits_cnt(vm.uc, &count), UC_ERR_OK);
  CHECK_EQ(count, 2);
  CHECK_EQ(uc_ctl_get_exits(vm.uc, read_back, (size_t) 2), UC_ERR_OK);
  CHECK_EQ(read_back[0], CODE + 8);
  CHECK_EQ(uc_emu_start(vm.uc, CODE, CODE + 4, 0, 0), UC_ERR_OK);
  CHECK_EQ(vm.get(UC_ARM64_REG_PC), CODE + 8);
  CHECK_EQ(vm.get(UC_ARM64_REG_X2), 0);
}

TEST_CASE("test_uc_ctl_reports_the_engine_and_refuses_what_it_lacks") {
  Vm vm({NOP});
  int arch = 0, model = -1;
  uint32_t page = 0;
  CHECK_EQ(uc_ctl_get_arch(vm.uc, &arch), UC_ERR_OK);
  CHECK_EQ(arch, UC_ARCH_ARM64);
  CHECK_EQ(uc_ctl_get_page_size(vm.uc, &page), UC_ERR_OK);
  CHECK_EQ(page, 4096);
  CHECK_EQ(uc_ctl_set_page_size(vm.uc, 16384u), UC_ERR_ARG);
  CHECK_EQ(uc_ctl_set_cpu_model(vm.uc, UC_CPU_ARM64_A53), UC_ERR_OK);
  CHECK_EQ(uc_ctl_get_cpu_model(vm.uc, &model), UC_ERR_OK);
  CHECK_EQ(model, UC_CPU_ARM64_A53);
  CHECK_EQ(uc_ctl_set_cpu_model(vm.uc, UC_CPU_ARM64_ENDING), UC_ERR_ARG);
  CHECK_EQ(uc_ctl_tlb_mode(vm.uc, UC_TLB_VIRTUAL), UC_ERR_ARG);
  CHECK_EQ(uc_ctl_flush_tb(vm.uc), UC_ERR_OK);
  CHECK_EQ(uc_ctl(vm.uc, UC_CTL_READ(UC_CTL_TCG_BUFFER_SIZE, 1), &page), UC_ERR_ARG);
}

void step_over(uc_engine *uc, uint32_t intno, void *user) {
  static_cast<Trace *>(user)->add('I', intno);
  uint64_t pc = 0;
  uc_reg_read(uc, UC_ARM64_REG_PC, &pc);
  pc += 4;
  uc_reg_write(uc, UC_ARM64_REG_PC, &pc);
}
bool skip_invalid(uc_engine *uc, void *user) {
  step_over(uc, 0, user);
  return true;
}

TEST_CASE("test_interrupt_and_invalid_hooks_ignore_their_address_range") {
  // Unicorn applies begin and end to no hook of these two types.
  Vm svc({SVC, mov(1, 2)});
  Trace t;
  uc_hook h = 0;
  CHECK_EQ(uc_hook_add(svc.uc, &h, UC_HOOK_INTR, fn(trace_intr), &t, 0, 0), UC_ERR_OK);
  CHECK_EQ(svc.run(), UC_ERR_OK);
  CHECK_EQ(std::string(t.text), "I2 ");

  Vm udf({UDF, mov(1, 2)});
  Trace u;
  CHECK_EQ(uc_hook_add(udf.uc, &h, UC_HOOK_INSN_INVALID, fn(skip_invalid), &u, 0, 0), UC_ERR_OK);
  CHECK_EQ(udf.run(), UC_ERR_OK);
  CHECK_EQ(std::string(u.text), "I0 ");
}

TEST_CASE("test_svc_brk_and_unknown_instructions_reach_their_hooks_or_end_the_emulation") {
  Vm svc({mov(0, 1), SVC, mov(1, 2)});
  CHECK_EQ(svc.run(), UC_ERR_EXCEPTION);
  CHECK_EQ(svc.get(UC_ARM64_REG_PC), CODE + 8);
  Trace t;
  svc.hook(UC_HOOK_INTR, fn(trace_intr), &t);
  CHECK_EQ(svc.run(), UC_ERR_OK);
  CHECK_EQ(std::string(t.text), "I2 ");
  CHECK_EQ(svc.get(UC_ARM64_REG_X1), 2);

  Vm brk({BRK, mov(1, 2)});
  CHECK_EQ(brk.run(), UC_ERR_EXCEPTION);
  CHECK_EQ(brk.get(UC_ARM64_REG_PC), CODE);
  Trace b;
  brk.hook(UC_HOOK_INTR, fn(step_over), &b);
  CHECK_EQ(brk.run(), UC_ERR_OK);
  CHECK_EQ(std::string(b.text), "I7 ");

  Vm udf({mov(0, 1), UDF, mov(1, 2)});
  CHECK_EQ(udf.run(), UC_ERR_INSN_INVALID);
  CHECK_EQ(udf.get(UC_ARM64_REG_PC), CODE + 4);
  Trace u;
  udf.hook(UC_HOOK_INSN_INVALID, fn(skip_invalid), &u);
  CHECK_EQ(udf.run(), UC_ERR_OK);
  CHECK_EQ(std::string(u.text), "I0 ");
  CHECK_EQ(udf.get(UC_ARM64_REG_X1), 2);
}

// Records the access and what a register write returns inside a memory hook.
struct Access { uint64_t type, address, size, value, write_result, pc; };
void record_access(uc_engine *uc, uc_mem_type type, uint64_t address, int size, int64_t value, void *user) {
  Access *a = static_cast<Access *>(user) + (type == UC_MEM_WRITE ? 1 : 0);
  uint64_t zero = 0, pc = 0;
  uc_reg_read(uc, UC_ARM64_REG_PC, &pc);
  *a = {(uint64_t) type, address, (uint64_t) size, (uint64_t) value, (uint64_t) uc_reg_write(uc, UC_ARM64_REG_X0, &zero), pc};
}

TEST_CASE("test_memory_hooks_see_the_value_and_cannot_write_registers") {
  Vm vm({mov(0, 1), LDR_X2_X3, STR_X2_X3_8});
  uint64_t stored = 0x1122334455667788;
  REQUIRE_UC(uc_mem_write(vm.uc, DATA, &stored, 8));
  Access seen[2] = {};
  vm.hook(UC_HOOK_MEM_READ_AFTER | UC_HOOK_MEM_WRITE, fn(record_access), seen);
  CHECK_EQ(vm.run(), UC_ERR_OK);
  CHECK_EQ(seen[0].type, UC_MEM_READ_AFTER);
  CHECK_EQ(seen[0].address, DATA);
  CHECK_EQ(seen[0].size, 8);
  CHECK_EQ(seen[0].value, stored);
  CHECK_EQ(seen[0].pc, CODE + 4);
  CHECK_EQ(seen[0].write_result, UC_ERR_ARG);
  CHECK_EQ(seen[1].type, UC_MEM_WRITE);
  CHECK_EQ(seen[1].address, DATA + 8);
  CHECK_EQ(seen[1].value, stored);
  CHECK_EQ(vm.get(UC_ARM64_REG_X0), 1);
}

struct Sys { uc_arm64_cp_reg cp; uint64_t reg, calls, skip; };
uint32_t record_sys(uc_engine *, uc_arm64_reg reg, const uc_arm64_cp_reg *cp, void *user) {
  Sys *s = static_cast<Sys *>(user);
  s->cp = *cp;
  s->reg = reg;
  s->calls++;
  return (uint32_t) s->skip;
}

// One uc_hook_add installs one callback, so its types must share one callback type: a mask across two would call the function with the
// arguments of the other type.
TEST_CASE("test_one_hook_add_takes_only_types_that_share_a_callback_type") {
  Vm vm({NOP});
  Trace t;
  uc_hook h = 0;
  CHECK_EQ(uc_hook_add(vm.uc, &h, UC_HOOK_CODE | UC_HOOK_BLOCK, fn(trace_code), &t, 1, 0), UC_ERR_OK);
  CHECK_EQ(uc_hook_add(vm.uc, &h, UC_HOOK_MEM_READ | UC_HOOK_MEM_WRITE | UC_HOOK_MEM_READ_AFTER, fn(trace_code), &t, 1, 0), UC_ERR_OK);
  CHECK_EQ(uc_hook_add(vm.uc, &h, UC_HOOK_MEM_UNMAPPED | UC_HOOK_MEM_PROT, fn(trace_code), &t, 1, 0), UC_ERR_OK);
  CHECK_EQ(uc_hook_add(vm.uc, &h, UC_HOOK_CODE | UC_HOOK_INTR, fn(trace_code), &t, 1, 0), UC_ERR_HOOK);
  CHECK_EQ(uc_hook_add(vm.uc, &h, UC_HOOK_MEM_READ | UC_HOOK_MEM_READ_UNMAPPED, fn(trace_code), &t, 1, 0), UC_ERR_HOOK);
  CHECK_EQ(uc_hook_add(vm.uc, &h, UC_HOOK_INSN_INVALID | UC_HOOK_INTR, fn(trace_code), &t, 1, 0), UC_ERR_HOOK);
  CHECK_EQ(uc_hook_add(vm.uc, &h, UC_HOOK_INSN | UC_HOOK_CODE, fn(record_sys), &t, 1, 0, UC_ARM64_INS_MRS), UC_ERR_HOOK);
}

TEST_CASE("test_a_system_instruction_hook_sees_the_operands_and_chooses_to_skip") {
  Vm vm({mov(1, 7), MSR_TPIDR_EL0_X1, MRS_X2_TPIDR_EL0, ADD_X0_X0_X1});
  Sys msr = {}, mrs = {};
  mrs.skip = 1;
  Trace blocks;
  uc_hook h = 0;
  REQUIRE_UC(uc_hook_add(vm.uc, &h, UC_HOOK_INSN, fn(record_sys), &msr, 1, 0, UC_ARM64_INS_MSR));
  REQUIRE_UC(uc_hook_add(vm.uc, &h, UC_HOOK_INSN, fn(record_sys), &mrs, 1, 0, UC_ARM64_INS_MRS));
  CHECK_EQ(uc_hook_add(vm.uc, &h, UC_HOOK_INSN, fn(record_sys), &mrs, 1, 0, UC_ARM64_INS_ENDING), UC_ERR_HOOK);
  CHECK_EQ(uc_hook_add(vm.uc, &h, UC_HOOK_TLB_FILL, fn(record_sys), &mrs, 1, 0), UC_ERR_HOOK);
  vm.hook(UC_HOOK_BLOCK, fn(trace_block), &blocks);
  CHECK_EQ(vm.run(), UC_ERR_OK);
  CHECK_EQ(msr.calls, 1);
  CHECK_EQ(msr.cp.val, 7);
  CHECK_EQ(msr.cp.crn, 13);
  CHECK_EQ(msr.cp.op0, 3);
  CHECK_EQ(msr.cp.op1, 3);
  CHECK_EQ(msr.cp.op2, 2);
  CHECK_EQ(msr.reg, UC_ARM64_REG_X1);
  CHECK_EQ(vm.get(UC_ARM64_REG_TPIDR_EL0), 7);
  CHECK_EQ(mrs.calls, 1);
  CHECK_EQ(mrs.reg, UC_ARM64_REG_X2);
  CHECK_EQ(vm.get(UC_ARM64_REG_X2), 0);
  CHECK_EQ(vm.get(UC_ARM64_REG_X0), 7);
  // The msr ends a translation block; the skipped mrs does not.
  CHECK_EQ(std::string(blocks.text), "B0 B8 ");
}

TEST_CASE("test_a_timeout_ends_a_guest_that_does_not") {
  Vm vm({LOOP});
  size_t timed_out = 0;
  CHECK_EQ(uc_emu_start(vm.uc, CODE, vm.end, 2 * UC_MILISECOND_SCALE, 0), UC_ERR_OK);
  REQUIRE_UC(uc_query(vm.uc, UC_QUERY_TIMEOUT, &timed_out));
  CHECK_EQ(timed_out, 1);
  CHECK_EQ(vm.get(UC_ARM64_REG_PC), CODE);
}

// A count far beyond what the guest runs in the timeout: the timeout still ends the emulation.
TEST_CASE("test_a_timeout_ends_a_guest_that_does_not_also_with_a_count") {
  Vm vm({LOOP});
  size_t timed_out = 0;
  CHECK_EQ(uc_emu_start(vm.uc, CODE, vm.end, 2 * UC_MILISECOND_SCALE, 0x7fffffff), UC_ERR_OK);
  REQUIRE_UC(uc_query(vm.uc, UC_QUERY_TIMEOUT, &timed_out));
  CHECK_EQ(timed_out, 1);
}

void close_in_hook(uc_engine *uc, uint64_t, uint32_t, void *user) { *static_cast<uc_err *>(user) = uc_close(uc); }

TEST_CASE("test_a_hook_cannot_close_the_engine_that_runs_it") {
  Vm vm({NOP, NOP});
  uc_err closed = UC_ERR_OK;
  vm.hook(UC_HOOK_CODE, fn(close_in_hook), &closed);
  CHECK_EQ(vm.run(), UC_ERR_OK);
  CHECK_EQ(closed, UC_ERR_RESOURCE);
  CHECK_EQ(vm.get(UC_ARM64_REG_PC), CODE + 8);
}

uc_err cp_reg_read_in_hook = UC_ERR_OK;
void read_cp_reg_in_hook(uc_engine *uc, uc_mem_type, uint64_t, int, int64_t, void *) {
  uc_arm64_cp_reg sctlr_el1 = {1, 0, 3, 0, 0, 0};
  cp_reg_read_in_hook = uc_reg_read(uc, UC_ARM64_REG_CP_REG, &sctlr_el1);
}

TEST_CASE("test_cp_reg_cannot_be_read_in_a_memory_hook") {
  Vm vm({0xf9400060});  // ldr x0, [x3]
  vm.hook(UC_HOOK_MEM_READ, fn(read_cp_reg_in_hook), nullptr);
  CHECK_EQ(vm.run(), UC_ERR_OK);
  CHECK_EQ(cp_reg_read_in_hook, UC_ERR_ARG);
}

}  // namespace

int main(int argc, char **argv) {
  doctest::Context context(argc, argv);
  return context.run();
}
