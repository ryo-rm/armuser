// Tests of the loader of shared objects (include/armuser/so.h) on the libraries of tests/so, which tests/e2e/linux/CMakeLists.txt builds: what the loader
// links runs on the core, a damaged file fails by name, and the loader agrees with the dynamic linker of a C library that links the same files inside the Linux layer.
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <algorithm>
#include <functional>
#include <iterator>
#include <map>
#include <set>
#include <string>
#include <tuple>
#include <utility>
#include <vector>
#include "armuser/mem.h"
#include "armuser/so.h"
#include "linux/process.h"
#define DOCTEST_CONFIG_IMPLEMENT
#include <doctest/doctest.h>

namespace {

using Bytes = std::vector<uint8_t>;
std::string g_dir;

Bytes file(const std::string &name) {
  const std::string path = g_dir + "/" + name;
  FILE *f = fopen(path.c_str(), "rb");
  if (!f) { printf("SETUP FAILED cannot read %s\n", path.c_str()); abort(); }
  fseek(f, 0, SEEK_END);
  Bytes b((size_t) ftell(f));
  rewind(f);
  if (fread(b.data(), 1, b.size(), f) != b.size()) { printf("SETUP FAILED cannot read %s\n", path.c_str()); abort(); }
  fclose(f);
  return b;
}

// The address space of a test: objects in [kLoadLo, kLoadHi), a stack, one thread-local block, the descriptor resolver, and the host-call region,
// whose first half holds the functions the test supplies and whose second half is the unresolved range.
constexpr uint64_t kPage = 4096, kLoadLo = 0x10000000, kLoadHi = 0x30000000, kStack = 0x60000000, kStackSize = 0x40000, kTls = 0x61000000, kStub = 0x62000000;
constexpr uint64_t kHost = 0x70000000, kUnresolved = 0x70100000, kUnresolvedSize = 0x100000, kExit = 0x7fff0000;
constexpr uint64_t kTls2 = kTls + 0x10000;   // the block of a second thread
constexpr uint32_t kRwx = ARMU_PROT_R | ARMU_PROT_W | ARMU_PROT_X;

// The thread-local members of the configuration.
struct Room { uint64_t reserved = 0, block = 0, align = 0; uint32_t size = sizeof(armu_so_config); };

struct Machine {
  armu_engine *e = nullptr;
  armu_cpu *cpu = nullptr;
  armu_so_set *so = nullptr;
  using Function = std::function<uint64_t(Machine &, const uint64_t *x)>;
  std::map<std::string, Function> host;   // the functions the embedder supplies, by name
  std::map<std::string, uint64_t> data;   // the objects it supplies: guest addresses of memory it mapped
  std::map<std::pair<uint32_t, std::string>, uint64_t> bindings;
  std::vector<std::string> imports;       // the names the resolver was asked for and took: the i-th has the address kHost + 4 * i
  std::string stopped;                    // the unresolved symbol a call reached
  uint64_t tls_size = 0;

  explicit Machine(uint64_t unresolved_size = kUnresolvedSize, uint32_t max_objects = 0, uint64_t tlsdesc = kStub, Room room = {}) {
    armu_config cfg = ARMU_CONFIG_INIT;
    REQUIRE_EQ(armu_engine_new(&cfg, &e), ARMU_OK);
    REQUIRE_EQ(armu_cpu_new(e, &cpu), ARMU_OK);
    REQUIRE_EQ(armu_mem_map(e, kStack, kStackSize, ARMU_PROT_R | ARMU_PROT_W, nullptr), ARMU_OK);
    REQUIRE_EQ(armu_mem_map(e, kStub, kPage, ARMU_PROT_R | ARMU_PROT_X, nullptr), ARMU_OK);
    REQUIRE_EQ(armu_so_tlsdesc_stub(e, kStub), ARMU_OK);
    REQUIRE_EQ(armu_engine_set_hostcall_region(e, kHost, kUnresolved + kUnresolvedSize - kHost), ARMU_OK);
    const uint64_t breakpoints[] = {kExit};
    REQUIRE_EQ(armu_engine_set_breakpoints(e, breakpoints, 1), ARMU_OK);
    armu_cpu_state_ptr(cpu)->sp = kStack + kStackSize;
    armu_so_config so_cfg = ARMU_SO_CONFIG_INIT;
    so_cfg.max_objects = max_objects;
    so_cfg.resolve = resolve;
    so_cfg.user = this;
    so_cfg.unresolved_lo = kUnresolved;
    so_cfg.unresolved_size = unresolved_size;
    so_cfg.tlsdesc = tlsdesc;
    so_cfg.tls_reserved = room.reserved;
    so_cfg.tls_block = room.block;
    so_cfg.tls_block_align = room.align;
    so_cfg.size = room.size;
    REQUIRE_EQ(armu_so_new(&so_cfg, &so), ARMU_OK);
  }
  ~Machine() {
    armu_so_free(so);
    armu_cpu_free(cpu);
    armu_engine_free(e);
  }
  Machine(const Machine &) = delete;

  static int32_t resolve(void *user, uint32_t referrer, const char *name, uint32_t, uint64_t *addr) {
    Machine &m = *(Machine *) user;
    auto binding = m.bindings.find({referrer, name});
    if (binding != m.bindings.end()) { *addr = binding->second; return 1; }
    if (m.data.count(name)) { *addr = m.data[name]; return 1; }
    if (!m.host.count(name)) return 0;
    auto it = std::find(m.imports.begin(), m.imports.end(), name);
    if (it == m.imports.end()) it = m.imports.insert(m.imports.end(), name);
    *addr = kHost + 4 * (uint64_t) (it - m.imports.begin());
    return 1;
  }

  // Place an object where the loader proposes, map the range and load it. Returns the result of armu_so_add.
  int32_t try_add(const Bytes &b, const char *name, uint32_t *object = nullptr, uint32_t scope = ARMU_SO_GLOBAL) {
    uint64_t size = 0, align = 0, addr = 0;
    const int32_t measured = armu_so_measure(so, b.data(), b.size(), &size, &align);
    if (measured != ARMU_OK) return measured;
    REQUIRE_EQ(armu_so_propose(so, size, align, kLoadLo, kLoadHi, &addr), ARMU_OK);
    REQUIRE_EQ(armu_mem_map(e, addr, size, kRwx, nullptr), ARMU_OK);
    return armu_so_add_scope(so, e, b.data(), b.size(), name, addr, scope, object);
  }
  uint32_t add(const std::string &name, uint32_t scope = ARMU_SO_GLOBAL) {
    uint32_t object = ~0u;
    const int32_t r = try_add(file(name), name.c_str(), &object, scope);
    if (r != ARMU_OK) { printf("SETUP FAILED armu_so_add %s: %s\n", name.c_str(), armu_so_message(so)); abort(); }
    return object;
  }
  // Add the objects that the objects of the set need and the set lacks, object after object: the order of the gABI. rename maps a needed name to a
  // file, or to "" for an object the embedder does not load.
  void add_needed(const std::map<std::string, std::string> &rename = {}) {
    for (uint32_t o = 0; o < armu_so_count(so); o++) {
      for (uint32_t i = 0; const char *name = armu_so_needed(so, o, i); i++) {
        if (armu_so_find(so, name, nullptr) == ARMU_OK) continue;
        const auto it = rename.find(name);
        if (it != rename.end() && it->second.empty()) continue;   // the embedder declines this one: it supplies its symbols itself
        uint32_t object;
        const int32_t r = try_add(file(it == rename.end() ? name : it->second), name, &object);
        if (r != ARMU_OK) { printf("SETUP FAILED armu_so_add %s: %s\n", name, armu_so_message(so)); abort(); }
      }
    }
  }

  uint64_t word(uint64_t addr) {
    uint64_t v = 0;
    REQUIRE_EQ(armu_mem_read(e, addr, &v, 8), ARMU_OK);
    return v;
  }
  uint32_t word32(uint64_t addr) {
    uint32_t v = 0;
    REQUIRE_EQ(armu_mem_read(e, addr, &v, 4), ARMU_OK);
    return v;
  }
  std::string text(uint64_t addr) {
    std::string s;
    for (char c; armu_mem_read(e, addr + s.size(), &c, 1) == ARMU_OK && c;) s += c;
    return s;
  }
  uint64_t sym(const char *name) {
    armu_so_symbol s = {};
    if (armu_so_sym(so, ARMU_SO_ANY, name, &s) != ARMU_OK) { printf("SETUP FAILED no symbol %s\n", name); abort(); }
    return s.addr;
  }

  uint64_t sym_of(uint32_t object, const char *name) {
    armu_so_symbol s = {};
    if (armu_so_sym(so, object, name, &s) != ARMU_OK) { printf("SETUP FAILED no symbol %s\n", name); abort(); }
    return s.addr;
  }
  uint64_t call_of(uint32_t object, const char *name) { return call(sym_of(object, name)); }

  // Call a guest function and return x0. A host function may call again: the registers of the outer call are saved and restored around the inner one,
  // which runs on the same stack below it.
  uint64_t call(uint64_t fn, std::initializer_list<uint64_t> args = {}) {
    armu_cpu_state *st = armu_cpu_state_ptr(cpu);
    const armu_cpu_state saved = *st;
    st->pc = fn;
    st->x[30] = kExit;
    st->sp &= ~15ull;
    size_t i = 0;
    for (uint64_t a : args) st->x[i++] = a;
    uint64_t result = ~0ull;
    for (;;) {
      armu_event ev;
      REQUIRE_EQ(armu_cpu_run(cpu, 0, 0, &ev), ARMU_OK);
      if (ev.kind == ARMU_EV_BREAKPOINT) { result = st->x[0]; break; }
      if (ev.kind == ARMU_EV_HOSTCALL && ev.addr < kUnresolved && (ev.addr - kHost) / 4 < imports.size()) {
        st->x[0] = host.at(imports[(ev.addr - kHost) / 4])(*this, st->x);
        continue;
      }
      const char *name = nullptr;
      // A call of an unresolved function stops by its name, and so does a read or a write of an unresolved object.
      if ((ev.kind == ARMU_EV_HOSTCALL || ev.kind == ARMU_EV_FAULT) && (name = armu_so_unresolved(so, ev.addr)) != nullptr) stopped = name;
      else stopped = "event " + std::to_string(ev.kind) + " code " + std::to_string(ev.code) + " at " + where(st->pc) + ", address " + where(ev.addr);
      break;
    }
    *st = saved;
    return result;
  }
  uint64_t call(const char *name, std::initializer_list<uint64_t> args = {}) { return call(sym(name), args); }

  void relocate() {
    if (armu_so_relocate(so, e) != ARMU_OK) { printf("SETUP FAILED armu_so_relocate: %s\n", armu_so_message(so)); abort(); }
  }
  // One guest thread: its block, filled, and the thread pointer.
  void thread() {
    uint64_t align = 0;
    REQUIRE_EQ(armu_so_tls_layout(so, &tls_size, &align), ARMU_OK);
    REQUIRE_EQ(armu_mem_map(e, kTls, (tls_size + kPage - 1) & ~(kPage - 1), ARMU_PROT_R | ARMU_PROT_W, nullptr), ARMU_OK);
    REQUIRE_EQ(armu_so_tls_init(so, e, kTls), ARMU_OK);
    armu_cpu_state_ptr(cpu)->tpidr_el0 = kTls;
  }
  // The block of one more guest thread in a set with tls_block: a page holding a pattern, then filled by the loader.
  void block(uint64_t at) {
    const Bytes pattern(kPage, 0xa5);
    REQUIRE_EQ(armu_mem_map(e, at, kPage, ARMU_PROT_R | ARMU_PROT_W, nullptr), ARMU_OK);
    REQUIRE_EQ(armu_mem_write(e, at, pattern.data(), pattern.size()), ARMU_OK);
    REQUIRE_EQ(armu_so_tls_init(so, e, at), ARMU_OK);
  }
  armu_so_info info(uint32_t object) {
    armu_so_info i = {};
    REQUIRE_EQ(armu_so_object(so, object, &i), ARMU_OK);
    return i;
  }
  std::vector<uint64_t> inits() {
    size_t n = 0;
    REQUIRE_EQ(armu_so_init_list(so, e, nullptr, 0, &n), ARMU_OK);
    std::vector<uint64_t> list(n);
    REQUIRE_EQ(armu_so_init_list(so, e, list.data(), list.size(), &n), ARMU_OK);
    return list;
  }
  std::vector<uint64_t> finis(uint32_t object = ARMU_SO_ANY) {
    size_t n = 0;
    REQUIRE_EQ(armu_so_fini_list(so, e, object, nullptr, 0, &n), ARMU_OK);
    std::vector<uint64_t> list(n);
    REQUIRE_EQ(armu_so_fini_list(so, e, object, list.data(), list.size(), &n), ARMU_OK);
    return list;
  }
  // The numbers the initialisers and finalisers of the test libraries noted (tests/so/so.h).
  std::vector<int> log(uint32_t object = ARMU_SO_ANY) {
    std::vector<int> ids;
    const uint64_t n = word32(sym_of(object, "so_log_n"));
    for (uint64_t i = 0; i < n && i < 64; i++) ids.push_back((int) word32(sym_of(object, "so_log") + 4 * i));
    return ids;
  }
  // The index of the object each address of a list is in.
  std::vector<uint32_t> owners(const std::vector<uint64_t> &list) {
    std::vector<uint32_t> objects;
    for (uint64_t addr : list) {
      armu_so_symbol s = {};
      REQUIRE_EQ(armu_so_addr(so, addr, &s, nullptr), ARMU_OK);
      objects.push_back(s.object);
    }
    return objects;
  }
  // The object a guest address is in, as "name+offset", or the number itself.
  std::string where(uint64_t addr) {
    armu_so_symbol s = {};
    if (armu_so_addr(so, addr, &s, nullptr) != ARMU_OK) return std::to_string(addr);
    armu_so_info info;
    REQUIRE_EQ(armu_so_object(so, s.object, &info), ARMU_OK);
    return std::string(armu_so_name(so, s.object)) + "+" + std::to_string(addr - info.bias);
  }
};

// What the tests read of an ELF file on their own, so that the loader is not checked against itself.
struct Elf {
  const Bytes &b;
  struct Ph { uint32_t type; uint64_t off, vaddr, filesz, memsz; };
  struct Rel { uint64_t offset; uint32_t type; size_t at; };   // at: the file offset of the entry, 0 for a packed one
  std::vector<Ph> ph;
  std::map<uint64_t, uint64_t> dyn;
  size_t phoff = 0, dynamic = 0, dynamic_size = 0;

  template <class T> T get(size_t at) const {
    T v = 0;
    if (at + sizeof v <= b.size()) memcpy(&v, b.data() + at, sizeof v);
    return v;
  }
  explicit Elf(const Bytes &bytes) : b(bytes) {
    phoff = get<uint64_t>(32);
    for (size_t i = 0; i < get<uint16_t>(56); i++) {
      const size_t at = phoff + 56 * i;
      ph.push_back({get<uint32_t>(at), get<uint64_t>(at + 8), get<uint64_t>(at + 16), get<uint64_t>(at + 32), get<uint64_t>(at + 40)});
      if (ph.back().type == 2) { dynamic = ph.back().off; dynamic_size = ph.back().filesz; }
    }
    for (size_t at = dynamic; at + 16 <= dynamic + dynamic_size && get<uint64_t>(at) != 0; at += 16) dyn[get<uint64_t>(at)] = get<uint64_t>(at + 8);
  }
  size_t offset(uint64_t vaddr) const {
    for (const Ph &p : ph)
      if (p.type == 1 && vaddr >= p.vaddr && vaddr < p.vaddr + p.filesz) return (size_t) (p.off + vaddr - p.vaddr);
    return 0;
  }
  uint64_t tag(uint64_t t) const { const auto it = dyn.find(t); return it == dyn.end() ? 0 : it->second; }
  // Every word a relocation of DT_RELA, DT_JMPREL or DT_RELR changes.
  std::vector<Rel> relocations() const {
    std::vector<Rel> r;
    for (const auto &[table, size] : {std::pair{7, 8}, std::pair{23, 2}}) {
      const size_t at = offset(tag(table));
      for (size_t i = 0; at && i + 24 <= tag(size); i += 24) r.push_back({get<uint64_t>(at + i), get<uint32_t>(at + i + 8), at + i});
    }
    uint64_t next = 0;
    const size_t at = offset(tag(36));
    for (size_t i = 0; at && i + 8 <= tag(35); i += 8) {
      const uint64_t entry = get<uint64_t>(at + i);
      if (!(entry & 1)) { r.push_back({entry, 1027, 0}); next = entry + 8; continue; }
      for (unsigned bit = 1; bit < 64; bit++)
        if (entry >> bit & 1) r.push_back({next + 8 * (bit - 1), 1027, 0});
      next += 8 * 63;
    }
    return r;
  }
};

std::string join(const std::vector<int> &v) {
  std::string s;
  for (int x : v) s += (s.empty() ? "" : " ") + std::to_string(x);
  return s;
}

// liba.so and libb.so with the embedder's main_add, linked and run: data relocations, a table of functions of both objects, a weak symbol nobody
// defines, every thread-local access model, the initialisers and finalisers in order. The same holds for the file with Android's packed relocations.
void two_libraries_link_and_run(const Bytes &liba) {
  Machine m;
  m.host["main_add"] = [](Machine &, const uint64_t *x) { return x[0] + x[1]; };
  uint32_t a = ~0u;
  REQUIRE_EQ(m.try_add(liba, "liba.so", &a), ARMU_OK);
  m.add_needed();
  CHECK_EQ(armu_so_count(m.so), 2);
  uint32_t b = ~0u;
  CHECK_EQ(armu_so_find(m.so, "libb.so", &b), ARMU_OK);
  m.relocate();
  CHECK_EQ(armu_so_ifunc_count(m.so), 0);
  m.thread();

  armu_so_info ia, ib;
  REQUIRE_EQ(armu_so_object(m.so, a, &ia), ARMU_OK);
  REQUIRE_EQ(armu_so_object(m.so, b, &ib), ARMU_OK);
  CHECK_EQ(m.word(m.sym("a_pointer")), m.sym("a_value"));
  CHECK_EQ(m.word(m.sym("a_pointer_b")), m.sym("b_value"));
  CHECK_EQ(m.where(m.word(m.sym("a_table"))).substr(0, 4), "liba");      // a function no other object sees
  CHECK_EQ(m.word(m.sym("a_table") + 8), m.sym("b_twice"));
  CHECK_EQ(m.word(m.sym("a_table") + 16), m.sym("a_exported"));
  CHECK_EQ(m.word(m.sym("a_table") + 24), 0);

  // The initialisers: libb.so first, since liba.so needs it. Each saw its thread-local variable hold its initial value (else it notes one more).
  const std::vector<uint64_t> inits = m.inits();
  CHECK_EQ(inits.size(), 3);
  for (uint64_t f : inits) m.call(f);
  CHECK_EQ(join(m.log()), "20 10 12");
  CHECK_EQ(m.inits().size(), 0);   // listed once

  CHECK_EQ(m.call("a_call", {0, 1}), 2);
  CHECK_EQ(m.call("a_call", {1, 5}), 10);
  CHECK_EQ(m.call("a_call", {2, 1}), 8);
  CHECK_EQ(m.call("a_has_missing"), 0);
  CHECK_EQ(m.call("a_calls_main", {1}), 43);
  CHECK_EQ(std::string(m.stopped.c_str()), "");

  // Thread-local variables: each accessor returns thread pointer + the object's offset + the symbol's value, and the block holds the initial image.
  armu_so_symbol s;
  REQUIRE_EQ(armu_so_sym(m.so, ARMU_SO_ANY, "a_tls", &s), ARMU_OK);
  CHECK_EQ(s.type, 6);
  CHECK_EQ(m.call("a_tls_general"), kTls + s.addr);
  CHECK_EQ(m.word32(kTls + s.addr), 5);
  REQUIRE_EQ(armu_so_sym(m.so, ARMU_SO_ANY, "b_tls", &s), ARMU_OK);
  CHECK_EQ(s.object, b);
  CHECK_EQ(m.call("a_tls_general_b"), kTls + s.addr);
  CHECK_EQ(m.call("b_tls_address"), kTls + s.addr);
  CHECK_EQ(m.word32(kTls + s.addr), 9);
  REQUIRE_EQ(armu_so_sym(m.so, ARMU_SO_ANY, "a_tls_ie", &s), ARMU_OK);
  CHECK_EQ(m.call("a_tls_initial"), kTls + s.addr);
  CHECK_EQ(m.word32(kTls + s.addr), 8);
  REQUIRE_EQ(armu_so_sym(m.so, ARMU_SO_ANY, "a_tls_bss", &s), ARMU_OK);
  CHECK_EQ(m.call("a_tls_zero"), kTls + s.addr);
  CHECK_EQ(m.word32(kTls + s.addr), 0);
  REQUIRE_EQ(armu_so_sym(m.so, ARMU_SO_ANY, "a_tls_big", &s), ARMU_OK);
  CHECK_EQ(m.call("a_tls_aligned"), kTls + s.addr);
  CHECK_EQ((kTls + s.addr) % 64, 0);
  CHECK_EQ(m.text(kTls + s.addr), "aligned");
  REQUIRE_EQ(armu_so_sym(m.so, ARMU_SO_ANY, "a_tls_ptr", &s), ARMU_OK);
  CHECK_EQ(m.call("a_tls_pointer"), kTls + s.addr);
  CHECK_EQ(m.word(kTls + s.addr), m.sym("a_value"));        // the image was copied after its relocation
  const uint64_t local = m.call("a_tls_local") - kTls;      // a variable without a dynamic symbol: inside the block of liba.so
  CHECK_EQ(local >= ia.tls_offset && local + 4 <= ia.tls_offset + ia.tls_size, 1);
  CHECK_EQ(m.word32(kTls + local), 6);
  // The layout: the control block, then the blocks in the order added, each congruent to its segment's address modulo its alignment.
  CHECK_EQ(ia.tls_module, 1);
  CHECK_EQ(ib.tls_module, 2);
  CHECK_EQ(ia.tls_offset, 64);
  CHECK_EQ(ib.tls_offset >= ia.tls_offset + ia.tls_size, 1);
  CHECK_EQ(m.tls_size, ib.tls_offset + ib.tls_size);

  // The finalisers: the opposite order.
  for (uint64_t f : m.finis()) m.call(f);
  CHECK_EQ(join(m.log()), "20 10 12 19 29");
  CHECK_EQ(m.finis(b).size(), 1);
  CHECK_EQ(std::string(m.stopped.c_str()), "");
}
TEST_CASE("test_two_libraries_link_against_each_other_and_the_embedder_and_run") { two_libraries_link_and_run(file("liba.so")); }
TEST_CASE("test_androids_packed_relocations_link_the_same") { two_libraries_link_and_run(file("liba-android.so")); }

// No linker for AArch64 writes relocation tables without addends (DT_REL), which the ABI allows: liba.so is rewritten to have them. Each entry
// loses its addend to the word it relocates (the second word, for a thread-local descriptor), and the dynamic section names the tables anew.
Bytes without_addends(const Bytes &with) {
  const Elf elf(with);
  Bytes b = with;
  const auto put = [&](size_t at, uint64_t v) { memcpy(b.data() + at, &v, 8); };
  std::map<uint64_t, uint64_t> sizes;   // the tag of each table's size, and the size of the rewritten table
  for (const auto &[table, size] : {std::pair{7, 8}, std::pair{23, 2}}) {
    const size_t at = elf.offset(elf.tag(table)), n = elf.tag(size) / 24;
    for (size_t i = 0; i < n; i++) {
      const uint64_t offset = elf.get<uint64_t>(at + 24 * i), info = elf.get<uint64_t>(at + 24 * i + 8), addend = elf.get<uint64_t>(at + 24 * i + 16);
      const size_t word = elf.offset(offset) + ((uint32_t) info == 1031 ? 8 : 0);
      if (elf.offset(offset) == 0) { printf("SETUP FAILED a relocated word that the file does not hold\n"); abort(); }
      put(at + 16 * i, offset);       // the shorter entries never overtake the ones still to be read
      put(at + 16 * i + 8, info);
      // A PLT slot has no addend: a linker leaves the lazy-binding target (the address of PLT0) in the word, and the loader must ignore it.
      put(word, (uint32_t) info == 1026 ? 0x4000 : addend);
    }
    sizes[size] = 16 * n;
  }
  for (size_t at = elf.dynamic; elf.get<uint64_t>(at) != 0; at += 16) {
    const uint64_t tag = elf.get<uint64_t>(at);
    if (tag == 7) put(at, 17);                        // DT_RELA -> DT_REL
    if (tag == 8) { put(at, 18); put(at + 8, sizes[8]); }   // DT_RELASZ -> DT_RELSZ
    if (tag == 9) { put(at, 19); put(at + 8, 16); }   // DT_RELAENT -> DT_RELENT
    if (tag == 2) put(at + 8, sizes[2]);              // DT_PLTRELSZ
    if (tag == 20) put(at + 8, 17);                   // DT_PLTREL = DT_REL
  }
  return b;
}
TEST_CASE("test_relocation_tables_without_addends_link_the_same") { two_libraries_link_and_run(without_addends(file("liba.so"))); }

TEST_CASE("test_a_declined_symbol_gets_an_address_that_names_it") {
  Machine m;
  m.add("liba.so");
  m.add("libb.so");   // main_add is the embedder's, and this embedder supplies nothing
  m.relocate();
  uint32_t referrer;
  const char *symbol;
  CHECK_EQ(armu_so_message_symbol(m.so, &referrer, &symbol), ARMU_SO_NONE);
  m.thread();
  // A call of a declined function enters the unresolved range, and the address gives the name back.
  CHECK_EQ(m.call("a_calls_main", {1}), ~0ull);
  CHECK_EQ(std::string(m.stopped.c_str()), "main_add");
  CHECK_EQ(std::string(armu_so_unresolved(m.so, kUnresolved + 3)), "main_add");
  CHECK_EQ(armu_so_unresolved(m.so, kUnresolved + 4), nullptr);
  CHECK_EQ(armu_so_unresolved(m.so, kUnresolved - 4), nullptr);
  // A weak symbol nobody defines is null, not an address of the range.
  CHECK_EQ(m.call("a_has_missing"), 0);

  // A pointer to a declined symbol holds its address: the personality routine libcxa.so names in its data, with every other import of the object
  // (a name is listed once, however many relocations use it).
  Machine cx;
  const uint32_t object = cx.add("libcxa.so");
  cx.relocate();
  std::map<std::string, uint64_t> declined;
  for (uint64_t at = kUnresolved; const char *name = armu_so_unresolved(cx.so, at); at += 4) declined[name] = at;
  CHECK_EQ(declined.count("cx_throw") + declined.count("so_note") + declined.count("__cxa_begin_catch"), 3);
  const Bytes bytes = file("libcxa.so");
  armu_so_info info;
  REQUIRE_EQ(armu_so_object(cx.so, object, &info), ARMU_OK);
  size_t pointers = 0;
  for (const Elf::Rel &r : Elf(bytes).relocations())
    if (r.type == 257 && cx.word(info.bias + r.offset) == declined["__gxx_personality_v0"]) pointers++;
  CHECK_EQ(pointers, 1);
}

// libcxa.so alone, as the linker writes it by default and with Android's packed tables and tags: its one initialiser is a relative relocation
// (packed in DT_RELR either way) and lies in the object, and a call through its procedure linkage table reaches the import by name.
TEST_CASE("test_packed_relative_relocations_under_both_tags") {
  for (const char *name : {"libcxa.so", "libcxa-android.so"}) {
    Machine m;
    m.add(name);
    m.relocate();
    const std::vector<uint64_t> inits = m.inits();
    CHECK_EQ(inits.size(), 1);
    CHECK_EQ(m.where(inits.empty() ? 0 : inits[0]).substr(0, 6), "libcxa");
    CHECK_EQ(m.call("cx_catch", {1}), ~0ull);
    CHECK_EQ(std::string(m.stopped.c_str()), "cx_throw");
  }
}

TEST_CASE("test_a_configuration_is_read_by_its_size") {
  armu_so_set *so = nullptr;
  armu_so_config cfg = ARMU_SO_CONFIG_INIT;
  CHECK_EQ(cfg.size, sizeof cfg);
  CHECK_EQ(armu_so_new(&cfg, &so), ARMU_OK);
  armu_so_free(so);
  // A size that does not hold the size field.
  so = reinterpret_cast<armu_so_set *>(&cfg);   // a failure must write *out, not leave it
  for (uint32_t size : {0u, 3u}) {
    cfg.size = size;
    CHECK_EQ(armu_so_new(&cfg, &so), ARMU_ERR_SIZE);
    CHECK_EQ(so, nullptr);
  }
  // A caller built against an older header passes the size of its structure, and what it lacks is zero: here nothing after max_objects.
  cfg = ARMU_SO_CONFIG_INIT;
  cfg.size = offsetof(armu_so_config, resolve);
  cfg.unresolved_lo = 2;   // beyond the size the caller gave: not read (2 is not a multiple of 4)
  CHECK_EQ(armu_so_new(&cfg, &so), ARMU_OK);
  armu_so_free(so);
  // A size that ends inside a member is not the size of any header: it would read half a function pointer.
  cfg = ARMU_SO_CONFIG_INIT;
  cfg.resolve = Machine::resolve;
  for (size_t size : {offsetof(armu_so_config, resolve) + 2, offsetof(armu_so_config, user) - 1, offsetof(armu_so_config, max_objects) + 1, size_t{5}}) {
    cfg.size = static_cast<uint32_t>(size);
    so = reinterpret_cast<armu_so_set *>(&cfg);   // a failure must write *out, not leave it
    CHECK_EQ(armu_so_new(&cfg, &so), ARMU_ERR_SIZE);
    CHECK_EQ(so, nullptr);
  }
  // A size at the end of each member is one.
  for (size_t size : {offsetof(armu_so_config, max_objects), offsetof(armu_so_config, user), offsetof(armu_so_config, unresolved_size), offsetof(armu_so_config, tlsdesc),
      offsetof(armu_so_config, tls_reserved),
      offsetof(armu_so_config, tls_block), offsetof(armu_so_config, tls_block_align)}) {
    cfg.size = static_cast<uint32_t>(size);
    CHECK_EQ(armu_so_new(&cfg, &so), ARMU_OK);
    armu_so_free(so);
  }
  // A caller built against a later header: a tail of zeros is its defaults, anything else is a member this library does not know.
  struct Later { armu_so_config c; uint64_t member; } later = {ARMU_SO_CONFIG_INIT, 0};
  later.c.size = sizeof later;
  CHECK_EQ(armu_so_new(&later.c, &so), ARMU_OK);
  armu_so_free(so);
  later.member = 1;
  so = reinterpret_cast<armu_so_set *>(&cfg);   // a failure must write *out, not leave it
  CHECK_EQ(armu_so_new(&later.c, &so), ARMU_ERR_SIZE);
  CHECK_EQ(so, nullptr);
  // A size above 65536 is no size of any header, whatever follows it.
  alignas(8) static uint8_t wide[65540];
  const uint32_t over = 65540;
  memcpy(wide, &over, sizeof over);
  so = reinterpret_cast<armu_so_set *>(&cfg);
  CHECK_EQ(armu_so_new(reinterpret_cast<const armu_so_config *>(wide), &so), ARMU_ERR_SIZE);
  CHECK_EQ(so, nullptr);
  so = reinterpret_cast<armu_so_set *>(&cfg);
  CHECK_EQ(armu_so_new(nullptr, &so), ARMU_ERR_ARG);
  CHECK_EQ(so, nullptr);
  // An argument that is wrong is still an argument.
  cfg = ARMU_SO_CONFIG_INIT;
  cfg.unresolved_lo = 2;
  CHECK_EQ(armu_so_new(&cfg, &so), ARMU_ERR_ARG);
}

TEST_CASE("test_the_first_thread_local_block_starts_above_the_bytes_reserved_for_the_platform") {
  Machine m(kUnresolvedSize, 0, kStub, {64});
  const uint32_t b = m.add("libb.so");
  armu_so_info info;
  REQUIRE_EQ(armu_so_object(m.so, b, &info), ARMU_OK);
  CHECK_EQ(info.tls_offset, 64);
  uint64_t size = 0, align = 0;
  REQUIRE_EQ(armu_so_tls_layout(m.so, &size, &align), ARMU_OK);
  CHECK_EQ(size, 64 + info.tls_size);
  CHECK_EQ(align, 16);
  // Below the control block of the ABI, or beyond what a block is for.
  armu_so_set *so = nullptr;
  armu_so_config cfg = ARMU_SO_CONFIG_INIT;
  for (uint64_t reserved : {uint64_t{1}, uint64_t{15}, uint64_t{65537}, ~uint64_t{0}}) {
    cfg.tls_reserved = reserved;
    CHECK_EQ(armu_so_new(&cfg, &so), ARMU_ERR_ARG);
    CHECK_EQ(so, nullptr);
  }
  for (uint64_t reserved : {uint64_t{16}, uint64_t{65536}}) {
    cfg.tls_reserved = reserved;
    CHECK_EQ(armu_so_new(&cfg, &so), ARMU_OK);
    armu_so_free(so);
  }
  // A caller whose structure ends at tlsdesc: the member is not read.
  cfg.tls_reserved = 8;
  cfg.size = offsetof(armu_so_config, tls_reserved);
  CHECK_EQ(armu_so_new(&cfg, &so), ARMU_OK);
  armu_so_free(so);
}

// A platform that reserves 64 bytes and gives every thread a block of one page.
const Room kLate = {64, 4096, 64};

// The call an embedder makes before it gives the first thread its block: with tls_block it closes nothing.
void sizes_the_blocks(Machine &m) {
  uint64_t size = 0, align = 0;
  REQUIRE_EQ(armu_so_tls_layout(m.so, &size, &align), ARMU_OK);
  CHECK_EQ(size, 4096);
  CHECK_EQ(align, 64);
}

// libb.so alone, two threads with their blocks, each with words of the platform's and a value of its own in b_tls; then liba.so.
uint32_t add_liba_under_two_threads(Machine &m, const Bytes &liba) {
  m.host["main_add"] = [](Machine &, const uint64_t *x) { return x[0] + x[1]; };
  m.add("libb.so");
  m.relocate();
  armu_so_symbol s = {};
  REQUIRE_EQ(armu_so_sym(m.so, ARMU_SO_ANY, "b_tls", &s), ARMU_OK);
  sizes_the_blocks(m);
  const Bytes words(64, 0x55);
  const uint32_t own = 1000;
  for (uint64_t block : {kTls, kTls2}) {
    m.block(block);
    REQUIRE_EQ(armu_mem_write(m.e, block, words.data(), words.size()), ARMU_OK);
    REQUIRE_EQ(armu_mem_write(m.e, block + s.addr, &own, sizeof own), ARMU_OK);
  }
  uint32_t a = ~0u;
  REQUIRE_EQ(m.try_add(liba, "liba.so", &a), ARMU_OK);
  m.relocate();
  for (uint64_t block : {kTls, kTls2}) REQUIRE_EQ(armu_so_tls_init_object(m.so, m.e, a, block + m.info(a).tls_offset), ARMU_OK);
  return a;
}

// Every accessor of liba.so with the thread pointer at block: the variable is inside the block and holds its initial value, and what the block
// held before liba.so was added is as it was.
void sees_initial_values(Machine &m, uint32_t a, uint64_t block) {
  armu_cpu_state_ptr(m.cpu)->tpidr_el0 = block;
  const auto inside = [&](const char *accessor) {
    const uint64_t at = m.call(accessor);
    CHECK_GE(at, block + 64);
    CHECK_LT(at, block + 4096);
    return at;
  };
  CHECK_EQ(m.word32(inside("a_tls_general")), 5);
  CHECK_EQ(m.word32(inside("a_tls_initial")), 8);
  CHECK_EQ(m.word32(inside("a_tls_zero")), 0);
  CHECK_EQ(m.word32(inside("a_tls_local")), 6);
  const uint64_t big = inside("a_tls_aligned");
  CHECK_EQ(big % 64, 0);
  CHECK_EQ(m.text(big), "aligned");
  CHECK_EQ(m.word(big + 56), 0);
  CHECK_EQ(m.word(inside("a_tls_pointer")), m.sym("a_value"));
  CHECK_EQ(m.call("a_tls_general_b"), m.call("b_tls_address"));
  CHECK_EQ(m.word32(inside("b_tls_address")), 1000);
  CHECK_EQ(m.word(block), 0x5555555555555555);
  CHECK_EQ(m.word(block + 56), 0x5555555555555555);
  CHECK_EQ(m.word(block + 4088), 0xa5a5a5a5a5a5a5a5);
  CHECK_GE(m.info(a).tls_offset, 64);
  CHECK_EQ(std::string(m.stopped.c_str()), "");
}

TEST_CASE("test_a_library_with_thread_local_storage_is_added_while_threads_run") {
  Machine m(kUnresolvedSize, 0, kStub, kLate);
  const uint32_t a = add_liba_under_two_threads(m, file("liba.so"));
  sees_initial_values(m, a, kTls);
  sees_initial_values(m, a, kTls2);
  // The layout is what every thread got, before and after.
  uint64_t size = 0, align = 0;
  REQUIRE_EQ(armu_so_tls_layout(m.so, &size, &align), ARMU_OK);
  CHECK_EQ(size, 4096);
  CHECK_EQ(align, 64);
  // A thread made after the load gets the variables from armu_so_tls_init.
  m.block(kTls + 0x20000);
  armu_cpu_state_ptr(m.cpu)->tpidr_el0 = kTls + 0x20000;
  CHECK_EQ(m.word32(m.call("a_tls_general")), 5);
  CHECK_EQ(m.word32(m.call("b_tls_address")), 9);
}

// Two threads of one engine. The first is inside a guest function that has the embedder load liba.so: the embedder adds it, fills its block in both
// threads and runs its initialisers. Each thread then has variables of its own, and the second reads the initial values after the first wrote its.
TEST_CASE("test_a_library_loaded_from_a_guest_call_has_its_variables_in_every_thread") {
  Machine m(kUnresolvedSize, 0, kStub, kLate);
  const Bytes liba = file("liba.so");
  m.host["main_add"] = [](Machine &, const uint64_t *x) { return x[0] + x[1]; };
  uint32_t a = ~0u;
  m.host["so_host_load"] = [&](Machine &m, const uint64_t *) {
    REQUIRE_EQ(m.try_add(liba, "liba.so", &a), ARMU_OK);
    m.relocate();
    for (uint64_t block : {kTls, kTls2}) REQUIRE_EQ(armu_so_tls_init_object(m.so, m.e, a, block + m.info(a).tls_offset), ARMU_OK);
    for (uint64_t f : m.inits()) m.call(f);
    return uint64_t{100};
  };
  m.add("libb.so");
  m.add("libload.so");
  m.relocate();
  armu_cpu *first = m.cpu, *second = nullptr;
  REQUIRE_EQ(armu_cpu_new(m.e, &second), ARMU_OK);
  armu_cpu_state_ptr(second)->sp = kStack + kStackSize;
  armu_cpu_state_ptr(second)->tpidr_el0 = kTls2;
  sizes_the_blocks(m);
  m.block(kTls);
  m.block(kTls2);
  armu_cpu_state_ptr(first)->tpidr_el0 = kTls;
  for (uint64_t f : m.inits()) m.call(f);
  CHECK_EQ(m.call("load_then_add", {1}), 101);
  CHECK_EQ(join(m.log()), "20 10 12");

  const char *const accessors[] = {"a_tls_general", "a_tls_initial", "a_tls_zero", "a_tls_local"};
  const uint32_t initial[] = {5, 8, 0, 6};
  for (size_t i = 0; i < std::size(accessors); i++) {
    const uint64_t at = m.call(accessors[i]);
    CHECK_EQ(m.word32(at), initial[i]);
    const uint32_t written = 70;
    REQUIRE_EQ(armu_mem_write(m.e, at, &written, sizeof written), ARMU_OK);
  }
  m.cpu = second;
  for (size_t i = 0; i < std::size(accessors); i++) CHECK_EQ(m.word32(m.call(accessors[i])), initial[i]);
  CHECK_EQ(m.text(m.call("a_tls_aligned")), "aligned");
  CHECK_EQ(m.word(m.call("a_tls_pointer")), m.sym("a_value"));
  CHECK_EQ(std::string(m.stopped.c_str()), "");
  m.cpu = first;
  armu_cpu_free(second);
}

// The module number and the offset in the block of a library added late, made as in the test of the two relocations above.
TEST_CASE("test_a_module_number_and_an_offset_of_a_library_added_while_threads_run") {
  Bytes a = file("liba.so");
  const Elf elf(a);
  uint64_t at = 0, got = 0;
  for (const Elf::Rel &r : elf.relocations())
    if (r.type == 1030) { at = r.at; got = r.offset; }
  CHECK_EQ(at != 0, 1);
  const uint32_t module = 1028, offset = 1029;
  memcpy(a.data() + at + 8, &module, 4);
  Machine by_module(kUnresolvedSize, 0, kStub, kLate);
  const uint32_t first = add_liba_under_two_threads(by_module, a);
  CHECK_EQ(by_module.word(by_module.info(first).bias + got), 2);
  memcpy(a.data() + at + 8, &offset, 4);
  Machine by_offset(kUnresolvedSize, 0, kStub, kLate);
  const uint32_t second = add_liba_under_two_threads(by_offset, a);
  const armu_so_info info = by_offset.info(second);
  const uint64_t within = by_offset.word(info.bias + got);
  CHECK_LT(within, info.tls_size);
  CHECK_EQ(by_offset.word32(kTls + info.tls_offset + within), 8);
  CHECK_EQ(by_offset.word32(kTls2 + info.tls_offset + within), 8);
}

TEST_CASE("test_a_library_whose_thread_local_storage_does_not_fit_the_block_is_refused_by_name") {
  const Bytes a = file("liba.so"), b = file("libb.so");
  Machine probe(kUnresolvedSize, 0, kStub, kLate);
  probe.add("libb.so");
  const armu_so_info info = probe.info(probe.add("liba.so"));
  const uint64_t end = info.tls_offset + info.tls_size;
  Machine exact(kUnresolvedSize, 0, kStub, {64, end, 64});
  exact.add("libb.so");
  CHECK_EQ(exact.try_add(a, "liba.so"), ARMU_OK);

  Machine m(kUnresolvedSize, 0, kStub, {64, end - 1, 64});
  m.add("libb.so");
  CHECK_EQ(m.try_add(a, "liba.so"), ARMU_ERR_STATE);
  CHECK_EQ(std::string(armu_so_message(m.so)), "the object's PT_TLS segment does not fit the thread-local block (armu_so_config.tls_block)");
  // Nothing of the set changed: the next object gets the module number and the offset the refused one would have had.
  CHECK_EQ(armu_so_count(m.so), 1);
  CHECK_EQ(armu_so_find(m.so, "liba.so", nullptr), ARMU_SO_NONE);
  uint32_t again = ~0u;
  REQUIRE_EQ(m.try_add(b, "again", &again), ARMU_OK);
  CHECK_EQ(m.info(again).tls_module, 2);
  CHECK_EQ(m.info(again).tls_offset, 68);

  // liba.so asks for 64 bytes of alignment; a block of the default 16 cannot give it.
  for (uint64_t align : {uint64_t{0}, uint64_t{32}}) {
    Machine low(kUnresolvedSize, 0, kStub, {64, 4096, align});
    low.add("libb.so");
    CHECK_EQ(low.try_add(a, "liba.so"), ARMU_ERR_STATE);
    CHECK_EQ(std::string(armu_so_message(low.so)),
             "the alignment of the object's PT_TLS segment is above that of the thread-local block (armu_so_config.tls_block_align)");
    CHECK_EQ(armu_so_count(low.so), 1);
  }
}

TEST_CASE("test_the_room_of_a_removed_library_is_used_again_and_its_module_number_is_not") {
  const Bytes a = file("liba.so");
  Machine probe(kUnresolvedSize, 0, kStub, kLate);
  const armu_so_info info = probe.info(probe.add("liba.so"));
  Machine m(kUnresolvedSize, 0, kStub, {64, info.tls_offset + info.tls_size, 64});
  const uint32_t first = m.add("liba.so");
  uint64_t lo = 0, hi = 0;
  REQUIRE_EQ(armu_so_remove(m.so, first, &lo, &hi), ARMU_OK);
  REQUIRE_EQ(armu_mem_unmap(m.e, lo, hi - lo), ARMU_OK);
  uint32_t again = ~0u;
  REQUIRE_EQ(m.try_add(a, "liba.so", &again), ARMU_OK);
  CHECK_EQ(m.info(again).tls_offset, info.tls_offset);
  CHECK_EQ(m.info(again).tls_module, 2);
}

// libb.so with a PT_TLS segment of memsz bytes whose image is the word initial, at alignment align if one is given.
Bytes libb_with_tls(uint64_t memsz, uint32_t initial = 9, uint64_t align = 0) {
  Bytes b = file("libb.so");
  const Elf elf(b);
  for (size_t i = 0; i < elf.ph.size(); i++) {
    if (elf.ph[i].type != 7) continue;
    memcpy(b.data() + elf.phoff + 56 * i + 40, &memsz, sizeof memsz);
    if (align) memcpy(b.data() + elf.phoff + 56 * i + 48, &align, sizeof align);
    memcpy(b.data() + elf.ph[i].off, &initial, sizeof initial);
  }
  return b;
}

uint32_t load(Machine &m, const Bytes &b, const char *name) {
  uint32_t object = ~0u;
  REQUIRE_EQ(m.try_add(b, name, &object), ARMU_OK);
  m.relocate();
  return object;
}

void unload(Machine &m, uint32_t object) {
  uint64_t lo = 0, hi = 0;
  REQUIRE_EQ(armu_so_remove(m.so, object, &lo, &hi), ARMU_OK);
  REQUIRE_EQ(armu_mem_unmap(m.e, lo, hi - lo), ARMU_OK);
}

TEST_CASE("test_a_library_with_thread_local_storage_is_added_and_removed_any_number_of_times") {
  const Bytes b = libb_with_tls(12);
  Machine m(kUnresolvedSize, 0, kStub, {64, 4096, 0});
  for (int cycle = 1; cycle <= 1000; cycle++) {
    CAPTURE(cycle);
    const uint32_t object = load(m, b, "libb.so");
    CHECK_EQ(m.info(object).tls_offset, 64);
    unload(m, object);
  }
}

TEST_CASE("test_threads_read_the_initial_values_of_a_library_in_the_room_of_a_removed_one") {
  Machine m(kUnresolvedSize, 0, kStub, kLate);
  const uint32_t first = load(m, libb_with_tls(200), "first");
  m.block(kTls);
  const Bytes written(200, 0x5a);
  REQUIRE_EQ(armu_mem_write(m.e, kTls + 64, written.data(), written.size()), ARMU_OK);
  unload(m, first);
  const uint32_t second = load(m, libb_with_tls(12, 31), "second");
  CHECK_EQ(m.info(second).tls_offset, 64);
  // The thread that ran before the object was added, and one made after.
  REQUIRE_EQ(armu_so_tls_init_object(m.so, m.e, second, kTls + 64), ARMU_OK);
  m.block(kTls2);
  for (uint64_t block : {kTls, kTls2}) {
    CHECK_EQ(m.word32(block + 64), 31);
    CHECK_EQ(m.word32(block + 68), 0);
    CHECK_EQ(m.word32(block + 72), 0);
  }
  CHECK_EQ(m.word32(kTls + 76), 0x5a5a5a5a);
  // armu_so_tls_init writes up to the end of the highest block of the objects in the set, and no further.
  CHECK_EQ(m.word32(kTls2 + 76), 0xa5a5a5a5);
  unload(m, second);
  m.block(kTls + 0x20000);
  CHECK_EQ(m.word(kTls + 0x20000 + 56), 0);
  CHECK_EQ(m.word32(kTls + 0x20000 + 64), 0xa5a5a5a5);
}

TEST_CASE("test_a_thread_local_block_gets_the_lowest_room_that_removed_libraries_left") {
  Machine m(kUnresolvedSize, 0, kStub, kLate);
  const auto offset = [&](uint32_t object) { return m.info(object).tls_offset; };
  const uint32_t a = load(m, libb_with_tls(100), "a"), b = load(m, libb_with_tls(100), "b"), c = load(m, libb_with_tls(100), "c");
  CHECK_EQ(offset(a), 64);
  CHECK_EQ(offset(b), 164);
  CHECK_EQ(offset(c), 264);
  unload(m, b);
  const uint32_t d = load(m, libb_with_tls(40), "d");
  CHECK_EQ(offset(d), 164);
  const uint32_t e = load(m, libb_with_tls(80), "e");
  CHECK_EQ(offset(e), 364);   // the 60 bytes below c are too few
  // p_vaddr of the segment is 4 above a multiple of 16, and so is its block.
  const uint32_t f = load(m, libb_with_tls(8, 9, 16), "f");
  CHECK_EQ(offset(f), 212);
  // The rooms of a, d and f and what was between and above them are one.
  for (uint32_t object : {a, d, f}) unload(m, object);
  const uint32_t g = load(m, libb_with_tls(200, 31), "g");
  CHECK_EQ(offset(g), 64);
  m.block(kTls);
  CHECK_EQ(m.word32(kTls + 64), 31);
  CHECK_EQ(m.word32(kTls + 264), 9);

  // A refused object leaves the set as it was: the next one gets the module number and the offset the refused one would have had.
  CHECK_EQ(m.try_add(libb_with_tls(4096 - 444 + 1), "h"), ARMU_ERR_STATE);
  CHECK_EQ(std::string(armu_so_message(m.so)), "the object's PT_TLS segment does not fit the thread-local block (armu_so_config.tls_block)");
  CHECK_EQ(armu_so_find(m.so, "h", nullptr), ARMU_SO_NONE);
  const uint32_t i = load(m, libb_with_tls(4096 - 444), "i");
  CHECK_EQ(offset(i), 444);
  CHECK_EQ(m.info(i).tls_module, 8);
}

// An object takes the first free slot of the set, so the order of the slots is not that of the offsets.
TEST_CASE("test_a_thread_local_block_is_apart_from_those_of_objects_in_any_slots") {
  Machine m(kUnresolvedSize, 0, kStub, kLate);
  const uint32_t a = load(m, libb_with_tls(100), "a"), b = load(m, libb_with_tls(100), "b");
  unload(m, a);
  const uint32_t c = load(m, libb_with_tls(200), "c");   // does not fit below b, and takes the slot of a
  CHECK_EQ(c, a);
  CHECK_EQ(m.info(b).tls_offset, 164);
  CHECK_EQ(m.info(c).tls_offset, 264);
  CHECK_EQ(m.info(load(m, libb_with_tls(150), "d")).tls_offset, 464);
}

// p_align of libb.so's PT_TLS raised to 16, which its p_vaddr is 4 above a multiple of: a block is where that remainder is, not at a multiple of 16.
TEST_CASE("test_the_block_of_a_segment_at_no_multiple_of_its_alignment_is_congruent_to_it") {
  Bytes b = file("libb.so");
  const Elf elf(b);
  for (size_t i = 0; i < elf.ph.size(); i++) {
    const uint64_t align = 16;
    if (elf.ph[i].type == 7) memcpy(b.data() + elf.phoff + 56 * i + 48, &align, sizeof align);
  }
  Machine m(kUnresolvedSize, 0, kStub, kLate);
  uint32_t object = ~0u;
  REQUIRE_EQ(m.try_add(b, "libb.so", &object), ARMU_OK);
  m.relocate();
  CHECK_EQ(m.info(object).tls_offset, 68);
  m.block(kTls);
  CHECK_EQ(armu_so_tls_init_object(m.so, m.e, object, kTls + 68), ARMU_OK);
  CHECK_EQ(m.word32(kTls + 68), 9);
  CHECK_EQ(armu_so_tls_init_object(m.so, m.e, object, kTls + 64), ARMU_ERR_ARG);
}

TEST_CASE("test_the_block_of_one_object_is_filled_or_refused_by_name") {
  Machine m(kUnresolvedSize, 0, kStub, kLate);
  const uint32_t b = m.add("libb.so"), without = m.add("libifunc.so");
  m.relocate();
  REQUIRE_EQ(armu_mem_map(m.e, kTls, kPage, ARMU_PROT_R | ARMU_PROT_W, nullptr), ARMU_OK);
  CHECK_EQ(armu_so_tls_init_object(m.so, m.e, b, kTls + 128), ARMU_OK);   // any address with the alignment of the segment
  CHECK_EQ(m.word32(kTls + 128), 9);
  CHECK_EQ(armu_so_tls_init_object(m.so, m.e, without, kTls), ARMU_SO_NONE);
  CHECK_EQ(armu_so_tls_init_object(m.so, m.e, 99, kTls), ARMU_ERR_ARG);
  CHECK_EQ(std::string(armu_so_message(m.so)), "no such object");
  for (uint64_t at : {kTls + 2, ~uint64_t{0} - 3}) {
    CHECK_EQ(armu_so_tls_init_object(m.so, m.e, b, at), ARMU_ERR_ARG);
    CHECK_EQ(std::string(armu_so_message(m.so)), "the address of the object's thread-local block is not congruent to p_vaddr or wraps the address space");
  }
  CHECK_EQ(armu_so_tls_init_object(m.so, m.e, b, kTls + kPage), ARMU_ERR_UNMAPPED);
  CHECK_EQ(std::string(armu_so_message(m.so)), "the thread-local block or an initial image is outside mapped guest memory");
  CHECK_EQ(armu_so_tls_init_object(nullptr, m.e, b, kTls), ARMU_ERR_ARG);
  CHECK_EQ(armu_so_tls_init_object(m.so, nullptr, b, kTls), ARMU_ERR_ARG);
}

TEST_CASE("test_the_size_and_alignment_of_the_thread_local_block_are_checked") {
  armu_so_set *so = nullptr;
  const auto with = [&](uint64_t reserved, uint64_t block, uint64_t align) {
    armu_so_config cfg = ARMU_SO_CONFIG_INIT;
    cfg.tls_reserved = reserved;
    cfg.tls_block = block;
    cfg.tls_block_align = align;
    const int32_t r = armu_so_new(&cfg, &so);
    armu_so_free(so);
    return r;
  };
  CHECK_EQ(with(0, 16, 0), ARMU_OK);
  CHECK_EQ(with(64, 64, 16), ARMU_OK);
  CHECK_EQ(with(0, 4096, 65536), ARMU_OK);
  CHECK_EQ(with(0, 0, 48), ARMU_OK);   // not read without a block
  CHECK_EQ(with(0, 15, 0), ARMU_ERR_ARG);
  CHECK_EQ(with(64, 63, 0), ARMU_ERR_ARG);
  for (uint64_t align : {uint64_t{8}, uint64_t{48}, uint64_t{131072}}) CHECK_EQ(with(0, 4096, align), ARMU_ERR_ARG);
}

// A caller whose structure ends at tlsdesc: the layout closes, and the control block is the ABI's.
TEST_CASE("test_a_configuration_without_the_thread_local_members_closes_the_layout") {
  Machine m(kUnresolvedSize, 0, kStub, {64, 4096, 64, offsetof(armu_so_config, tls_reserved)});
  const uint32_t b = m.add("libb.so");
  CHECK_EQ(m.info(b).tls_offset, 16);
  uint64_t size = 0, align = 0;
  REQUIRE_EQ(armu_so_tls_layout(m.so, &size, &align), ARMU_OK);
  CHECK_EQ(size, 20);
  CHECK_EQ(m.try_add(file("liba.so"), "liba.so"), ARMU_ERR_STATE);
  CHECK_EQ(std::string(armu_so_message(m.so)), "the object has a PT_TLS segment and the thread-local layout is closed (armu_so_tls_layout)");
}

TEST_CASE("test_without_an_unresolved_range_a_declined_symbol_fails_by_name") {
  uint32_t referrer = ARMU_SO_ANY;
  const char *name = nullptr;
  Machine with_b(0);
  with_b.add("libb.so");
  const uint32_t a = with_b.add("liba.so");
  CHECK_EQ(armu_so_relocate(with_b.so, with_b.e), ARMU_ERR_ARG);
  CHECK_EQ(std::string(armu_so_message(with_b.so)), "liba.so: undefined symbol: main_add");
  REQUIRE_EQ(armu_so_message_symbol(with_b.so, &referrer, &name), ARMU_OK);
  CHECK_EQ(referrer, a);
  CHECK_EQ(std::string(name), "main_add");
  // A thread-local variable has no address the embedder could give: without the object that defines it the relocation fails, range or not.
  Machine m;
  const uint32_t alone = m.add("liba.so");
  CHECK_EQ(armu_so_relocate(m.so, m.e), ARMU_ERR_ARG);
  REQUIRE_EQ(armu_so_message_symbol(m.so, &referrer, &name), ARMU_OK);
  CHECK_EQ(referrer, alone);
  CHECK_EQ(std::string(name), "b_tls");
  CHECK_EQ(std::string(armu_so_message(m.so)), "liba.so: a thread-local relocation names an undefined symbol: b_tls");
  // The object is half-linked: the set refuses to go on until it is removed.
  CHECK_EQ(armu_so_relocate(m.so, m.e), ARMU_ERR_STATE);
  CHECK_EQ(armu_so_message_symbol(m.so, &referrer, &name), ARMU_SO_NONE);
  CHECK_EQ(std::string(armu_so_message(m.so)), "an object of the set failed to relocate: remove it");
  uint64_t lo = 0, hi = 0;
  REQUIRE_EQ(armu_so_remove(m.so, 0, &lo, &hi), ARMU_OK);
  CHECK_EQ(lo, kLoadLo);
  CHECK_EQ(armu_so_relocate(m.so, m.e), ARMU_OK);
  CHECK_EQ(armu_so_message_symbol(m.so, &referrer, &name), ARMU_SO_NONE);
}

TEST_CASE("test_the_first_undefined_symbol_is_available_even_when_the_message_is_cut_short") {
  for (uint64_t room : {0, 4}) {
    Machine m(room);
    uint32_t object, referrer = ARMU_SO_ANY;
    const char *name = nullptr;
    REQUIRE_EQ(m.try_add(file("libuse.so"), std::string(255, 'x').c_str(), &object), ARMU_OK);
    REQUIRE_EQ(armu_so_relocate(m.so, m.e), ARMU_ERR_ARG);
    REQUIRE_EQ(armu_so_message_symbol(m.so, &referrer, &name), ARMU_OK);
    CHECK_EQ(referrer, object);
    CHECK_EQ(std::string(name), room == 0 ? "dup_value" : "dup_get");
    REQUIRE_EQ(armu_so_remove(m.so, object, nullptr, nullptr), ARMU_OK);
    m.add("libb.so");
    CHECK_EQ(armu_so_message_symbol(m.so, &referrer, &name), ARMU_SO_NONE);
    REQUIRE_EQ(armu_so_relocate(m.so, m.e), ARMU_OK);
    CHECK_EQ(armu_so_message_symbol(m.so, &referrer, &name), ARMU_SO_NONE);
  }
}

TEST_CASE("test_an_indirect_function_is_resolved_by_the_embedder_before_it_is_called") {
  for (uint64_t choice = 0; choice < 2; choice++) {
    Machine m;
    m.add("libifunc.so");
    m.relocate();
    // Three words wait for a resolver: the pointer to pick, the slot its calls go through, and the slot of the hidden function.
    const size_t n = armu_so_ifunc_count(m.so);
    CHECK_EQ(n, 3);
    for (size_t i = 0; i < n; i++) {
      uint64_t resolver = 0;
      REQUIRE_EQ(armu_so_ifunc(m.so, i, &resolver), ARMU_OK);
      REQUIRE_EQ(armu_so_ifunc_apply(m.so, m.e, i, m.call(resolver, {choice})), ARMU_OK);
    }
    CHECK_EQ(m.call("pick_call", {1}), choice ? 1001 : 2);
    CHECK_EQ(m.call(m.word(m.sym("pick_pointer")), {1}), choice ? 1001 : 2);
    CHECK_EQ(m.call("quiet_call", {1}), choice ? 2001 : 3);
    CHECK_EQ(m.call(m.word(m.sym("quiet_pointer")), {1}), choice ? 2001 : 3);
    CHECK_EQ(std::string(m.stopped.c_str()), "");
    // dlsym of an indirect function gives its resolver, and says so.
    armu_so_symbol s;
    REQUIRE_EQ(armu_so_sym(m.so, ARMU_SO_ANY, "pick", &s), ARMU_OK);
    CHECK_EQ(s.type, 10);
    // The entries applied are dropped by the next relocation.
    REQUIRE_EQ(armu_so_relocate(m.so, m.e), ARMU_OK);
    CHECK_EQ(armu_so_ifunc_count(m.so), 0);
  }
}

TEST_CASE("test_the_queries_an_embedder_answers_the_guest_with") {
  Machine m;
  const uint32_t a = m.add("liba.so"), b = m.add("libb.so");
  m.relocate();
  CHECK_EQ(std::string(armu_so_needed(m.so, a, 0)), "libb.so");
  CHECK_EQ(armu_so_needed(m.so, a, 1), nullptr);
  CHECK_EQ(armu_so_needed(m.so, 99, 0), nullptr);
  CHECK_EQ(std::string(armu_so_soname(m.so, b)), "libb.so");
  CHECK_EQ(armu_so_soname(m.so, 99), nullptr);
  CHECK_EQ(std::string(armu_so_name(m.so, a)), "liba.so");
  CHECK_EQ(armu_so_name(m.so, 99), nullptr);
  const char *name = nullptr;
  CHECK_EQ(armu_so_find(m.so, "libz.so", nullptr), ARMU_SO_NONE);

  // dlsym, in the set and in one object, and dladdr back.
  armu_so_symbol s, t;
  CHECK_EQ(armu_so_sym(m.so, ARMU_SO_ANY, "b_twice", &s), ARMU_OK);
  CHECK_EQ(s.object, b);
  CHECK_EQ(s.type, 2);
  CHECK_EQ(armu_so_sym(m.so, a, "b_twice", &t), ARMU_SO_NONE);
  CHECK_EQ(armu_so_sym(m.so, ARMU_SO_ANY, "a_missing", &t), ARMU_SO_NONE);
  CHECK_EQ(armu_so_addr(m.so, s.addr + 4, &t, &name), ARMU_OK);
  CHECK_EQ(std::string(name), "b_twice");
  CHECK_EQ(t.addr, s.addr);
  CHECK_EQ(t.object, b);
  CHECK_EQ(armu_so_addr(m.so, kStack, &t, &name), ARMU_SO_NONE);
  armu_so_info info;
  REQUIRE_EQ(armu_so_object(m.so, b, &info), ARMU_OK);
  CHECK_EQ(armu_so_addr(m.so, info.hi - 1, &t, &name), ARMU_OK);   // inside the object, past every symbol
  CHECK_EQ(std::string(name), "");

  // dl_iterate_phdr: the program headers are in guest memory at phdr and equal the entries the loader gives; .eh_frame_hdr is where PT_GNU_EH_FRAME says.
  CHECK_EQ(info.bias, info.lo);
  CHECK_LE(1, info.phnum);
  uint32_t eh = 0;
  for (uint32_t i = 0; i < info.phnum; i++) {
    uint8_t ph[56], guest[56];
    REQUIRE_EQ(armu_so_phdr(m.so, b, i, ph), ARMU_OK);
    REQUIRE_EQ(armu_mem_read(m.e, info.phdr + 56 * i, guest, 56), ARMU_OK);
    CHECK_EQ(memcmp(ph, guest, 56), 0);
    uint32_t type;
    uint64_t vaddr;
    memcpy(&type, ph, 4);
    memcpy(&vaddr, ph + 16, 8);
    if (type == 0x6474e550) { eh++; CHECK_EQ(info.eh_frame_hdr, info.bias + vaddr); }
  }
  CHECK_EQ(eh, 1);
  CHECK_EQ(m.word32(info.eh_frame_hdr) & 0xff, 1);   // the version byte of .eh_frame_hdr
  uint8_t beyond[56];
  CHECK_EQ(armu_so_phdr(m.so, b, info.phnum, beyond), ARMU_ERR_ARG);
  CHECK_EQ(m.word(info.dynamic), 14);                // the first tag of libb.so's dynamic section: DT_SONAME

  // Unload: the range to invalidate and unmap comes back, the index is free, and the next object may take the place.
  uint64_t lo = 0, hi = 0, addr = 0;
  REQUIRE_EQ(armu_so_remove(m.so, b, &lo, &hi), ARMU_OK);
  CHECK_EQ(lo, info.lo);
  CHECK_EQ(hi, info.hi);
  CHECK_EQ(armu_so_remove(m.so, b, &lo, &hi), ARMU_ERR_ARG);
  CHECK_EQ(std::string(armu_so_message(m.so)), "no such object");
  CHECK_EQ(armu_so_sym(m.so, ARMU_SO_ANY, "b_twice", &s), ARMU_SO_NONE);
  REQUIRE_EQ(armu_so_propose(m.so, hi - lo, 65536, kLoadLo, kLoadHi, &addr), ARMU_OK);
  CHECK_EQ(addr, lo);
  CHECK_EQ(armu_so_propose(m.so, hi - lo, 65536, lo, lo + 4096, &addr), ARMU_SO_NONE);
}

TEST_CASE("test_lookup_follows_the_order_the_objects_were_added_after_a_removal_reuses_an_index") {
  // Three copies of one library define the same names. Removing the first frees index 0, which the third takes: it is still the youngest.
  Machine m;
  const Bytes b = file("libb.so");
  uint32_t first = ~0u, second = ~0u, third = ~0u;
  REQUIRE_EQ(m.try_add(b, "b1", &first), ARMU_OK);
  REQUIRE_EQ(m.try_add(b, "b2", &second), ARMU_OK);
  uint64_t lo, hi;
  REQUIRE_EQ(armu_so_remove(m.so, first, &lo, &hi), ARMU_OK);
  REQUIRE_EQ(m.try_add(b, "b3", &third), ARMU_OK);
  CHECK_EQ(third, first);
  armu_so_symbol s;
  REQUIRE_EQ(armu_so_sym(m.so, ARMU_SO_ANY, "b_twice", &s), ARMU_OK);
  CHECK_EQ(s.object, second);
}

TEST_CASE("test_libraries_of_two_scopes_each_bind_to_their_own_definitions") {
  Machine m;
  const uint32_t one = m.add("libdup1.so", 1), two = m.add("libdup2.so", 2);
  m.relocate();
  CHECK_EQ(m.call_of(one, "dup_call"), 1);
  CHECK_EQ(m.call_of(two, "dup_call"), 2);
  CHECK_EQ(m.word(m.sym_of(one, "dup_pointer")), m.sym_of(one, "dup_value"));
  CHECK_EQ(m.word(m.sym_of(two, "dup_pointer")), m.sym_of(two, "dup_value"));

  Machine global;
  const uint32_t first = global.add("libdup1.so"), second = global.add("libdup2.so");
  global.relocate();
  CHECK_EQ(global.call_of(first, "dup_call"), 1);
  CHECK_EQ(global.call_of(second, "dup_call"), 1);
  CHECK_EQ(global.word(global.sym_of(second, "dup_pointer")), global.sym_of(first, "dup_value"));
}

TEST_CASE("test_a_global_definition_is_seen_from_every_scope_and_before_a_scope_s_own") {
  Machine m;
  const uint32_t added_first = m.add("libdup2.so", 2);
  const uint32_t global = m.add("libdup1.so");
  const uint32_t one = m.add("libuse.so", 1), two = m.add("libuse.so", 2);
  m.relocate();
  CHECK_EQ(m.call_of(added_first, "dup_call"), 1);
  CHECK_EQ(m.call_of(one, "use_get"), 1);
  CHECK_EQ(m.call_of(two, "use_get"), 1);
  CHECK_EQ(m.word(m.sym_of(one, "use_pointer")), m.sym_of(global, "dup_value"));
  CHECK_EQ(m.call_of(one, "use_has_weak"), 1);
}

TEST_CASE("test_the_definitions_of_a_scope_are_not_seen_from_another_scope_or_the_global_one") {
  Machine m;
  m.add("libdup1.so", 1);
  const uint32_t same = m.add("libuse.so", 1), other = m.add("libuse.so", 2), global = m.add("libuse.so");
  m.relocate();
  CHECK_EQ(m.call_of(same, "use_get"), 1);
  CHECK_EQ(m.call_of(same, "use_has_weak"), 1);
  for (uint32_t object : {other, global}) {
    CHECK_EQ(m.call_of(object, "use_get"), ~0ull);
    CHECK_EQ(std::string(m.stopped.c_str()), "dup_get");
    CHECK_EQ(std::string(armu_so_unresolved(m.so, m.word(m.sym_of(object, "use_pointer")))), "dup_value");
    CHECK_EQ(m.call_of(object, "use_has_weak"), 0);
  }
}

// A linker asked for DT_SYMBOLIC or a protected symbol binds the references itself and leaves the loader nothing to look up, so libdup2.so gets the
// mark after it is linked: DF_SYMBOLIC among its DT_FLAGS, or STV_PROTECTED on dup_value.
Bytes marked_symbolic(Bytes b) {
  const Elf elf(b);
  size_t at = elf.dynamic;
  while (elf.get<uint64_t>(at) != 30 && elf.get<uint64_t>(at) != 0) at += 16;
  if (elf.get<uint64_t>(at) != 30) { printf("SETUP FAILED no DT_FLAGS\n"); abort(); }
  b[at + 8] |= 2;
  return b;
}
Bytes marked_protected(Bytes b, const std::string &name) {
  const Elf elf(b);
  const size_t symbols = elf.offset(elf.tag(6)), strings = elf.offset(elf.tag(5));
  size_t at = symbols + 24;
  while (at + 24 <= b.size() && name != (const char *) b.data() + strings + elf.get<uint32_t>(at)) at += 24;
  if (at + 24 > b.size()) { printf("SETUP FAILED no symbol %s\n", name.c_str()); abort(); }
  b[at + 5] = 3;
  return b;
}

TEST_CASE("test_an_object_linked_with_dt_symbolic_binds_to_itself_before_the_global_scope") {
  Machine m;
  m.add("libdup1.so");
  uint32_t symbolic = ~0u;
  REQUIRE_EQ(m.try_add(marked_symbolic(file("libdup2.so")), "symbolic", &symbolic, 1), ARMU_OK);
  m.relocate();
  CHECK_EQ(m.call_of(symbolic, "dup_call"), 2);
  CHECK_EQ(m.word(m.sym_of(symbolic, "dup_pointer")), m.sym_of(symbolic, "dup_value"));
}

TEST_CASE("test_a_protected_symbol_is_its_object_s_own_in_a_scope") {
  Machine m;
  const uint32_t global = m.add("libdup1.so");
  uint32_t object = ~0u;
  REQUIRE_EQ(m.try_add(marked_protected(file("libdup2.so"), "dup_value"), "protected", &object, 1), ARMU_OK);
  m.relocate();
  CHECK_EQ(m.word(m.sym_of(object, "dup_pointer")), m.sym_of(object, "dup_value"));
  CHECK_EQ(m.call_of(object, "dup_call"), 1);   // dup_get is not protected: the global one, which reads its own value
  CHECK_EQ(m.call(m.sym_of(object, "dup_get")), 2);
  CHECK_EQ(m.call_of(global, "dup_call"), 1);
}

TEST_CASE("test_dlsym_of_every_object_searches_the_global_scope_only") {
  Machine m;
  const uint32_t scoped = m.add("libdup2.so", 1);
  armu_so_symbol s;
  CHECK_EQ(armu_so_sym(m.so, ARMU_SO_ANY, "dup_value", &s), ARMU_SO_NONE);
  REQUIRE_EQ(armu_so_sym(m.so, scoped, "dup_value", &s), ARMU_OK);
  CHECK_EQ(s.object, scoped);
  const uint32_t global = m.add("libdup1.so");
  REQUIRE_EQ(armu_so_sym(m.so, ARMU_SO_ANY, "dup_value", &s), ARMU_OK);
  CHECK_EQ(s.object, global);
}

struct Pair { uint32_t a, b; };
Pair add_pair(Machine &m, uint32_t scope) {
  const uint32_t a = m.add("liba.so", scope);
  return {a, m.add("libb.so", scope)};
}
void supply_main_add(Machine &m) { m.host["main_add"] = [](Machine &, const uint64_t *x) { return x[0] + x[1]; }; }

TEST_CASE("test_the_resolver_can_bind_the_same_import_by_referring_object") {
  Machine m(0);
  const uint32_t b = m.add("libb.so");
  const uint32_t one = m.add("liba.so", 17), two = m.add("liba.so", 17);
  m.bindings[{one, "main_add"}] = m.sym_of(b, "b_twice");
  m.bindings[{two, "main_add"}] = m.sym_of(two, "a_exported");
  REQUIRE_EQ(armu_so_relocate(m.so, m.e), ARMU_OK);
  CHECK_EQ(m.call(m.sym_of(one, "a_calls_main"), {5}), 10);
  CHECK_EQ(m.call(m.sym_of(two, "a_calls_main"), {5}), 12);
}

TEST_CASE("test_thread_local_variables_of_one_name_in_two_scopes_are_apart") {
  Machine m;
  supply_main_add(m);
  const Pair one = add_pair(m, 1), two = add_pair(m, 2);
  m.relocate();
  m.thread();
  for (const Pair &p : {one, two}) {
    CHECK_EQ(m.call_of(p.a, "a_tls_general_b"), m.call_of(p.b, "b_tls_address"));
    CHECK_EQ(m.call_of(p.b, "b_tls_address"), kTls + m.sym_of(p.b, "b_tls"));
    CHECK_EQ(m.call_of(p.a, "a_tls_general"), kTls + m.sym_of(p.a, "a_tls"));
    CHECK_EQ(m.word32(m.call_of(p.b, "b_tls_address")), 9);
    CHECK_EQ(m.word32(m.call_of(p.a, "a_tls_general")), 5);
  }
  CHECK_NE(m.call_of(one.b, "b_tls_address"), m.call_of(two.b, "b_tls_address"));
  CHECK_EQ(std::string(m.stopped.c_str()), "");
}

TEST_CASE("test_a_scope_with_thread_local_storage_is_added_while_threads_run") {
  Machine m(kUnresolvedSize, 0, kStub, kLate);
  supply_main_add(m);
  const Pair one = add_pair(m, 1);
  m.relocate();
  m.block(kTls);
  armu_cpu_state_ptr(m.cpu)->tpidr_el0 = kTls;
  const Pair two = add_pair(m, 2);
  m.relocate();
  for (uint32_t object : {two.a, two.b}) REQUIRE_EQ(armu_so_tls_init_object(m.so, m.e, object, kTls + m.info(object).tls_offset), ARMU_OK);
  CHECK_EQ(m.call_of(two.a, "a_tls_general_b"), kTls + m.sym_of(two.b, "b_tls"));
  CHECK_EQ(m.word32(m.call_of(two.a, "a_tls_general_b")), 9);
  CHECK_EQ(m.call_of(one.a, "a_tls_general_b"), kTls + m.sym_of(one.b, "b_tls"));
  CHECK_EQ(std::string(m.stopped.c_str()), "");
}

TEST_CASE("test_each_scope_initialises_its_own_dependency_first") {
  Machine m;
  supply_main_add(m);
  const Pair one = add_pair(m, 1), two = add_pair(m, 2);
  m.relocate();
  m.thread();
  for (uint64_t f : m.inits()) m.call(f);
  CHECK_EQ(join(m.log(one.b)), "20 10 12");
  CHECK_EQ(join(m.log(two.b)), "20 10 12");
  for (uint64_t f : m.finis()) m.call(f);
  CHECK_EQ(join(m.log(one.b)), "20 10 12 19 29");
  CHECK_EQ(join(m.log(two.b)), "20 10 12 19 29");
}

TEST_CASE("test_finalisers_reverse_the_initialisers_after_a_global_object_takes_a_dependency_s_name") {
  Machine m;
  supply_main_add(m);
  const Pair one = add_pair(m, 1);
  m.relocate();
  const std::vector<uint64_t> inits = m.inits();
  m.add("libb.so");
  m.relocate();
  m.thread();
  for (uint64_t f : inits) m.call(f);
  CHECK_EQ(join(m.log(one.b)), "20 10 12");
  for (uint64_t f : m.finis()) m.call(f);
  CHECK_EQ(join(m.log(one.b)), "20 10 12 19 29");
}

TEST_CASE("test_a_needed_name_is_the_first_added_object_of_it_whatever_its_index") {
  Machine m;
  const uint32_t gone = m.add("libdup1.so"), first = m.add("libb.so"), a = m.add("liba.so");
  REQUIRE_EQ(armu_so_remove(m.so, gone, nullptr, nullptr), ARMU_OK);
  const uint32_t second = m.add("libb.so");
  CHECK_EQ(second, gone);
  m.relocate();
  CHECK_EQ(m.owners(m.inits()), std::vector<uint32_t>{first, a, a, second});
}

TEST_CASE("test_removing_one_scope_leaves_another_as_it_was") {
  Machine m;
  supply_main_add(m);
  const Pair one = add_pair(m, 1), two = add_pair(m, 2);
  m.relocate();
  m.thread();
  for (uint32_t object : {one.a, one.b}) REQUIRE_EQ(armu_so_remove(m.so, object, nullptr, nullptr), ARMU_OK);
  CHECK_EQ(m.call_of(two.a, "a_calls_main"), 42);
  CHECK_EQ(m.call_of(two.a, "a_tls_general_b"), kTls + m.sym_of(two.b, "b_tls"));
  armu_so_symbol s;
  CHECK_EQ(armu_so_sym(m.so, ARMU_SO_ANY, "b_twice", &s), ARMU_SO_NONE);
  const uint32_t next = m.add("libdup2.so", 1);
  m.relocate();
  CHECK_EQ(m.call_of(next, "dup_call"), 2);
  CHECK_EQ(std::string(m.stopped.c_str()), "");
}

TEST_CASE("test_an_indirect_function_of_each_scope_is_resolved_by_its_own_resolver") {
  Machine m;
  const Bytes b = file("libifunc.so");
  uint32_t one = ~0u, two = ~0u;
  REQUIRE_EQ(m.try_add(b, "one", &one, 1), ARMU_OK);
  REQUIRE_EQ(m.try_add(b, "two", &two, 2), ARMU_OK);
  m.relocate();
  REQUIRE_EQ(armu_so_ifunc_count(m.so), 6);
  const uint32_t owner[] = {one, one, one, two, two, two};
  const uint64_t choice[] = {0, 0, 0, 1, 1, 1};
  for (size_t i = 0; i < 6; i++) {
    uint64_t resolver = 0;
    REQUIRE_EQ(armu_so_ifunc(m.so, i, &resolver), ARMU_OK);
    CHECK_EQ(m.owners({resolver}), std::vector<uint32_t>{owner[i]});
    REQUIRE_EQ(armu_so_ifunc_apply(m.so, m.e, i, m.call(resolver, {choice[i]})), ARMU_OK);
  }
  CHECK_EQ(m.call(m.word(m.sym_of(one, "pick_pointer")), {1}), 2);
  CHECK_EQ(m.call(m.word(m.sym_of(one, "quiet_pointer")), {1}), 3);
  CHECK_EQ(m.call(m.word(m.sym_of(two, "pick_pointer")), {1}), 1001);
  CHECK_EQ(m.call(m.word(m.sym_of(two, "quiet_pointer")), {1}), 2001);
  CHECK_EQ(std::string(m.stopped.c_str()), "");
}

TEST_CASE("test_a_dependency_of_two_scopes_is_one_object_that_each_sees") {
  Machine m;
  const uint32_t carrier = m.add("libstatic.so", 1), beside = m.add("libuser.so", 1);
  const uint32_t apart = m.add("libuser.so", 2), runtime = m.add("librt.so", 2);
  REQUIRE_EQ(armu_so_scope_see(m.so, 1, runtime), ARMU_OK);
  m.relocate();
  CHECK_EQ(m.call_of(carrier, "user_which"), 1);
  CHECK_EQ(m.call_of(apart, "user_which"), 2);
  CHECK_EQ(m.call_of(carrier, "user_state"), m.call_of(carrier, "rt_state"));
  CHECK_EQ(m.call_of(apart, "user_state"), m.call_of(runtime, "rt_state"));
  CHECK_EQ(m.call_of(beside, "user_which"), 1);
  CHECK_EQ(m.call_of(beside, "user_shared_state"), m.call_of(runtime, "rt_state"));
  CHECK_EQ(m.call_of(apart, "user_shared_state"), m.call_of(runtime, "rt_state"));
  CHECK_EQ(m.call_of(carrier, "user_shared_state"), m.call_of(runtime, "rt_state"));
}

TEST_CASE("test_a_seen_object_is_searched_after_the_objects_the_scope_searched_before_it") {
  Machine m;
  const uint32_t shared = m.add("libdup2.so", 9);
  const uint32_t later = m.add("libuse.so", 1);
  REQUIRE_EQ(armu_so_scope_see(m.so, 1, shared), ARMU_OK);
  m.add("libdup1.so", 1);
  m.add("libdup1.so", 3);
  const uint32_t earlier = m.add("libuse.so", 3);
  REQUIRE_EQ(armu_so_scope_see(m.so, 3, shared), ARMU_OK);
  m.relocate();
  CHECK_EQ(m.call_of(later, "use_get"), 2);
  CHECK_EQ(m.call_of(earlier, "use_get"), 1);
}

TEST_CASE("test_a_refused_armu_so_scope_see_names_its_reason") {
  Machine m;
  const uint32_t global = m.add("libdup1.so"), own = m.add("libuse.so", 1), other = m.add("libdup2.so", 2);
  REQUIRE_EQ(armu_so_scope_see(m.so, 1, other), ARMU_OK);
  const char *searched = "the scope already searches the object";
  const std::tuple<uint32_t, uint32_t, const char *> refused[] = {
      {ARMU_SO_GLOBAL, other, "the global scope sees only its own objects"},
      {1, global, searched},
      {1, own, searched},
      {1, other, searched},
      {2, other, searched},
      {3, other, "the scope holds no object"},
      {1, 3, "no such object"},
      {1, ARMU_SO_ANY, "no such object"}};
  for (const auto &[scope, object, reason] : refused) {
    CAPTURE(scope);
    CAPTURE(object);
    CHECK_EQ(armu_so_scope_see(m.so, scope, object), ARMU_ERR_ARG);
    CHECK_EQ(std::string(armu_so_message(m.so)), reason);
  }
  CHECK_EQ(armu_so_scope_see(nullptr, 1, other), ARMU_ERR_ARG);
}

TEST_CASE("test_a_removed_object_leaves_every_list_and_its_index_is_not_seen") {
  Machine m;
  const uint32_t shared = m.add("libdup1.so", 9), before = m.add("libuse.so", 1);
  REQUIRE_EQ(armu_so_scope_see(m.so, 1, shared), ARMU_OK);
  m.relocate();
  REQUIRE_EQ(armu_so_remove(m.so, shared, nullptr, nullptr), ARMU_OK);
  CHECK_EQ(m.call_of(before, "use_get"), 1);
  const uint32_t next = m.add("libdup2.so", 9), after = m.add("libuse.so", 1);
  REQUIRE_EQ(next, shared);
  m.relocate();
  CHECK_EQ(m.call_of(after, "use_get"), ~0ull);
  CHECK_EQ(std::string(m.stopped.c_str()), "dup_get");
  CHECK_EQ(armu_so_scope_see(m.so, 1, next), ARMU_OK);
}

TEST_CASE("test_a_scope_still_sees_a_dependency_after_the_root_that_loaded_it_is_removed") {
  Machine m(kUnresolvedSize, 0, kStub, kLate);
  const Pair one = add_pair(m, 1);
  const uint32_t before = m.add("liba.so", 2);
  REQUIRE_EQ(armu_so_scope_see(m.so, 2, one.b), ARMU_OK);
  m.relocate();
  const uint64_t twice = m.sym_of(one.b, "b_twice");
  REQUIRE_EQ(m.word(m.sym_of(before, "a_table") + 8), twice);
  REQUIRE_EQ(armu_so_remove(m.so, one.a, nullptr, nullptr), ARMU_OK);
  REQUIRE_EQ(m.add("libdup1.so", 3), one.a);
  const uint32_t after = m.add("liba.so", 2), probe = m.add("libuse.so", 2);
  m.relocate();
  CHECK_EQ(m.sym_of(one.b, "b_twice"), twice);
  CHECK_EQ(m.word(m.sym_of(before, "a_table") + 8), twice);
  CHECK_EQ(m.call(m.sym_of(before, "a_call"), {1, 5}), 10);
  CHECK_EQ(m.word(m.sym_of(after, "a_table") + 8), twice);
  m.call(m.sym_of(one.b, "so_note"), {17});
  CHECK_EQ(m.log(one.b), std::vector<int>{17});
  CHECK_EQ(m.call_of(probe, "use_has_weak"), 0);
}

TEST_CASE("test_a_scope_keeps_what_it_sees_until_its_last_object_is_removed") {
  Machine m;
  const uint32_t shared = m.add("libdup1.so", 9), first = m.add("libuse.so", 1), second = m.add("libuse.so", 1);
  const uint32_t other = m.add("libuse.so", 2);
  REQUIRE_EQ(armu_so_scope_see(m.so, 1, shared), ARMU_OK);
  REQUIRE_EQ(armu_so_scope_see(m.so, 2, shared), ARMU_OK);
  REQUIRE_EQ(armu_so_remove(m.so, first, nullptr, nullptr), ARMU_OK);
  const uint32_t third = m.add("libuse.so", 1);
  m.relocate();
  CHECK_EQ(m.call_of(third, "use_get"), 1);
  for (uint32_t object : {second, third}) REQUIRE_EQ(armu_so_remove(m.so, object, nullptr, nullptr), ARMU_OK);
  const uint32_t anew = m.add("libuse.so", 1);
  m.relocate();
  CHECK_EQ(m.call_of(other, "use_get"), 1);
  CHECK_EQ(m.call_of(anew, "use_get"), ~0ull);
  CHECK_EQ(std::string(m.stopped.c_str()), "dup_get");
  CHECK_EQ(armu_so_scope_see(m.so, 1, shared), ARMU_OK);
}

TEST_CASE("test_a_seen_dependency_is_initialised_before_the_object_that_needs_it") {
  Machine m;
  supply_main_add(m);
  const uint32_t a = m.add("liba.so", 1), b = m.add("libb.so", 2);
  REQUIRE_EQ(armu_so_scope_see(m.so, 1, b), ARMU_OK);
  m.relocate();
  CHECK_EQ(m.owners(m.inits()), std::vector<uint32_t>{b, a, a});
}

TEST_CASE("test_an_initialised_dependency_that_a_scope_sees_is_not_initialised_again") {
  Machine m(kUnresolvedSize, 0, kStub, kLate);
  supply_main_add(m);
  const uint32_t b = m.add("libb.so", 2);
  m.relocate();
  m.block(kTls);
  armu_cpu_state_ptr(m.cpu)->tpidr_el0 = kTls;
  for (uint64_t f : m.inits()) m.call(f);
  const uint32_t a = m.add("liba.so", 1);
  REQUIRE_EQ(armu_so_scope_see(m.so, 1, b), ARMU_OK);
  m.relocate();
  REQUIRE_EQ(armu_so_tls_init_object(m.so, m.e, a, kTls + m.info(a).tls_offset), ARMU_OK);
  const std::vector<uint64_t> inits = m.inits();
  CHECK_EQ(m.owners(inits), std::vector<uint32_t>{a, a});
  for (uint64_t f : inits) m.call(f);
  for (uint64_t f : m.finis()) m.call(f);
  CHECK_EQ(join(m.log(b)), "20 10 12 19 29");
  CHECK_EQ(std::string(m.stopped.c_str()), "");
}

TEST_CASE("test_a_failed_query_names_its_reason") {
  Machine m;
  const uint32_t b = m.add("libb.so");
  armu_so_info info;
  armu_so_symbol s;
  uint8_t header[64];
  uint64_t addr;
  CHECK_EQ(armu_so_object(m.so, 99, &info), ARMU_ERR_ARG);
  CHECK_EQ(std::string(armu_so_message(m.so)), "no such object");
  CHECK_EQ(armu_so_phdr(m.so, b, 9999, header), ARMU_ERR_ARG);
  CHECK_EQ(std::string(armu_so_message(m.so)), "no such program header");
  CHECK_EQ(armu_so_sym(m.so, 99, "b_twice", &s), ARMU_ERR_ARG);
  CHECK_EQ(std::string(armu_so_message(m.so)), "no such object");
  CHECK_EQ(armu_so_propose(m.so, 0, 4096, kLoadLo, kLoadHi, &addr), ARMU_ERR_ARG);
  CHECK_EQ(std::string(armu_so_message(m.so)), "the size is 0 or the alignment is not a power of two");
}

TEST_CASE("test_what_the_loader_refuses_by_name") {
  // An object over another, and an address that is not aligned.
  Machine m;
  const Bytes a = file("liba.so"), b = file("libb.so");
  uint64_t size, align;
  REQUIRE_EQ(armu_so_measure(m.so, b.data(), b.size(), &size, &align), ARMU_OK);
  CHECK_EQ(align, 65536);
  REQUIRE_EQ(armu_mem_map(m.e, kLoadLo, 2 * size, kRwx, nullptr), ARMU_OK);
  CHECK_EQ(armu_so_add(m.so, m.e, b.data(), b.size(), "b", kLoadLo + 4096, nullptr), ARMU_ERR_ARG);
  CHECK_EQ(std::string(armu_so_message(m.so)), "the address is not a multiple of the object's alignment");
  REQUIRE_EQ(armu_so_add(m.so, m.e, b.data(), b.size(), "b", kLoadLo, nullptr), ARMU_OK);
  CHECK_EQ(armu_so_add(m.so, m.e, b.data(), b.size(), "b", kLoadLo, nullptr), ARMU_ERR_ARG);
  CHECK_EQ(std::string(armu_so_message(m.so)), "the range overlaps an object of the set");
  // Memory that is not mapped.
  CHECK_EQ(armu_so_add(m.so, m.e, b.data(), b.size(), "b", kLoadHi, nullptr), ARMU_ERR_UNMAPPED);
  CHECK_EQ(std::string(armu_so_message(m.so)), "the object is outside mapped guest memory");
  // A thread-local segment after the layout was given out.
  REQUIRE_EQ(armu_so_tls_layout(m.so, &size, &align), ARMU_OK);
  CHECK_EQ(m.try_add(a, "a"), ARMU_ERR_STATE);
  CHECK_EQ(std::string(armu_so_message(m.so)), "the object has a PT_TLS segment and the thread-local layout is closed (armu_so_tls_layout)");
  CHECK_EQ(m.try_add(file("libifunc.so"), "ifunc"), ARMU_OK);   // one without is still welcome
  // A full set.
  Machine one(kUnresolvedSize, 1);
  CHECK_EQ(one.try_add(b, "b"), ARMU_OK);
  CHECK_EQ(one.try_add(a, "a"), ARMU_ERR_ARG);
  CHECK_EQ(std::string(armu_so_message(one.so)), "the set is full (armu_so_config.max_objects)");
  // Thread-local descriptors without a resolver for them.
  Machine none(kUnresolvedSize, 0, 0);
  CHECK_EQ(none.try_add(b, "b"), ARMU_OK);
  CHECK_EQ(armu_so_relocate(none.so, none.e), ARMU_ERR_ARG);
  CHECK_EQ(std::string(armu_so_message(none.so)), "the object has TLS descriptors and the set has no resolver for them (armu_so_config.tlsdesc)");
  // Not a shared object.
  Bytes exec = b;
  exec[16] = 2;
  CHECK_EQ(m.try_add(exec, "exec"), ARMU_ERR_FORMAT);
  CHECK_EQ(std::string(armu_so_message(m.so)), "not a shared object: the ELF type is not ET_DYN");
  // A file that is not an ELF file at all, and one cut inside its program headers.
  CHECK_EQ(m.try_add(Bytes(10, 0), "empty"), ARMU_ERR_FORMAT);
  CHECK_EQ(m.try_add(Bytes(b.begin(), b.begin() + 100), "cut"), ARMU_ERR_FORMAT);
}

TEST_CASE("test_a_module_number_and_an_offset_for_code_that_calls_tls_get_addr") {
  // No compiler here emits the general-dynamic model without descriptors, so the two relocations it uses are made from the initial-exec one of
  // liba.so: its type becomes R_AARCH64_TLS_DTPMOD64 and then R_AARCH64_TLS_DTPREL64.
  Bytes a = file("liba.so");
  const Elf elf(a);
  uint64_t at = 0, got = 0;
  for (const Elf::Rel &r : elf.relocations())
    if (r.type == 1030) { at = r.at; got = r.offset; }
  CHECK_EQ(at != 0, 1);
  for (uint32_t type : {1028u, 1029u}) {
    Machine m;
    memcpy(a.data() + at + 8, &type, 4);
    m.add("libb.so");
    uint32_t object;
    REQUIRE_EQ(m.try_add(a, "liba.so", &object), ARMU_OK);
    m.relocate();
    armu_so_info info;
    REQUIRE_EQ(armu_so_object(m.so, object, &info), ARMU_OK);
    armu_so_symbol s;
    REQUIRE_EQ(armu_so_sym(m.so, ARMU_SO_ANY, "a_tls_ie", &s), ARMU_OK);
    CHECK_EQ(info.tls_module, 2);
    CHECK_EQ(m.word(info.bias + got), type == 1028 ? 2 : s.addr - info.tls_offset);
  }
}

// A C++ exception thrown in libcxb.so and caught in libcxa.so, with the pinned libstdc++ and libgcc_s loaded beside them and no C library: the
// functions of the C library that the throw reaches are host functions, and every other import of the two runtime libraries stays unresolved and
// is never called. The unwinder asks for the objects through dl_iterate_phdr, which the host answers from the loader's queries by calling the
// unwinder's callback as guest code, once per object: it finds the frames of each object through the PT_GNU_EH_FRAME header.
TEST_CASE("test_a_cxx_exception_crosses_two_libraries_with_the_host_as_the_c_library") {
  constexpr uint64_t kHeap = 0x64000000, kHeapSize = 0x100000;
  Machine m;
  REQUIRE_EQ(armu_mem_map(m.e, kHeap, kHeapSize, ARMU_PROT_R | ARMU_PROT_W, nullptr), ARMU_OK);
  static uint64_t used, iterations;
  used = iterations = 0;
  const auto allocate = [](uint64_t n) { const uint64_t at = kHeap + used; used += (n + 15) & ~15ull; return at; };
  m.host["malloc"] = [&](Machine &, const uint64_t *x) { return allocate(x[0]); };
  m.host["free"] = [](Machine &, const uint64_t *) { return 0; };
  m.host["memset"] = [](Machine &m, const uint64_t *x) {
    const Bytes fill(x[2], (uint8_t) x[1]);
    REQUIRE_EQ(armu_mem_write(m.e, x[0], fill.data(), fill.size()), ARMU_OK);
    return x[0];
  };
  m.host["memcpy"] = [](Machine &m, const uint64_t *x) {
    Bytes copy(x[2]);
    REQUIRE_EQ(armu_mem_read(m.e, x[1], copy.data(), copy.size()), ARMU_OK);
    REQUIRE_EQ(armu_mem_write(m.e, x[0], copy.data(), copy.size()), ARMU_OK);
    return x[0];
  };
  m.host["strlen"] = [](Machine &m, const uint64_t *x) { return (uint64_t) m.text(x[0]).size(); };
  // pthread_once(control, routine): one thread, so the control word only says whether the routine ran.
  m.host["pthread_once"] = [](Machine &m, const uint64_t *x) {
    const uint64_t control = x[0], routine = x[1];
    if (m.word32(control) == 0) {
      const uint32_t done = 1;
      REQUIRE_EQ(armu_mem_write(m.e, control, &done, 4), ARMU_OK);
      m.call(routine);
    }
    return uint64_t{0};
  };
  // dl_iterate_phdr(callback, data): a struct dl_phdr_info per object, in guest memory, and a call of the guest's callback with it.
  m.host["dl_iterate_phdr"] = [&](Machine &m, const uint64_t *x) {
    const uint64_t callback = x[0], data = x[1], record = allocate(80);
    iterations++;
    for (uint32_t o = 0; o < armu_so_count(m.so); o++) {
      armu_so_info info;
      if (armu_so_object(m.so, o, &info) != ARMU_OK) continue;
      // dlpi_addr, dlpi_name, dlpi_phdr, dlpi_phnum, dlpi_adds, dlpi_subs, dlpi_tls_modid, dlpi_tls_data; the name is the empty string after them.
      const uint64_t fields[9] = {info.bias, record + 64, info.phdr, info.phnum, 1, 0, info.tls_module, info.tls_module ? kTls + info.tls_offset : 0, 0};
      REQUIRE_EQ(armu_mem_write(m.e, record, fields, sizeof fields), ARMU_OK);
      const uint64_t stop = m.call(callback, {record, 64, data});
      if (stop) return stop;
    }
    return uint64_t{0};
  };
  // An imported object is guest memory of the host's: the word the stack protector of the runtime libraries compares against.
  m.data["__stack_chk_guard"] = allocate(8);
  m.add("libcxa.so");
  m.add_needed({{"libc.musl-aarch64.so.1", ""}});
  m.relocate();
  m.thread();
  // The initialisers of the three test objects; the ones of the runtime libraries set up what a throw does not use (streams, locales).
  for (uint64_t f : m.inits())
    if (m.where(f).compare(0, 6, "libstd") != 0 && m.where(f).compare(0, 6, "libgcc") != 0) m.call(f);
  CHECK_EQ(join(m.log()), "20 40 30");
  static std::set<std::string> called;
  called.clear();
  for (auto &[name, function] : m.host) function = [name = name, inner = function](Machine &m, const uint64_t *x) { called.insert(name); return inner(m, x); };
  CHECK_EQ(m.call("cx_catch", {41}), 42);
  CHECK_EQ(std::string(m.stopped.c_str()), "");
  CHECK_LE(1, iterations);
  // What a throw and a catch took from the C library.
  std::string names;
  for (const std::string &name : called) names += (names.empty() ? "" : " ") + name;
  CHECK_EQ(names, "dl_iterate_phdr free malloc memcpy memset pthread_once strlen");
}

// A range of host memory around an object, filled with a pattern: what the loader writes outside the object shows.
struct Canary {
  static constexpr uint64_t kMargin = 16384, kAt = kLoadLo, kOther = kLoadLo + 0x1000000;
  uint64_t size;
  Bytes host;
  Canary(Machine &m, uint64_t object_size) : size(object_size), host(object_size + 2 * kMargin) {
    REQUIRE_EQ(armu_mem_map(m.e, kAt - kMargin, host.size(), kRwx, host.data()), ARMU_OK);
    REQUIRE_EQ(armu_mem_map(m.e, kTls, 65536, ARMU_PROT_R | ARMU_PROT_W, nullptr), ARMU_OK);
    REQUIRE_EQ(armu_mem_map(m.e, kOther, 0x40000, kRwx, nullptr), ARMU_OK);
  }
  void fill() { memset(host.data(), 0xa5, host.size()); }
  // Whether everything outside the first `occupied` bytes of the object's place still holds the pattern.
  bool intact(uint64_t occupied) const {
    const auto all = [](const uint8_t *p, size_t n) { return std::all_of(p, p + n, [](uint8_t c) { return c == 0xa5; }); };
    const size_t from = (size_t) std::min<uint64_t>(kMargin + occupied, host.size());
    return all(host.data(), kMargin) && all(host.data() + from, host.size() - from);
  }
};

// Load, link and question a file that may be damaged, in a set that holds libb.so (which liba.so needs for a thread-local variable). Every call ends
// in a result or in an error with a message, and nothing is written outside the range the loader says the file occupies; a file it does not
// measure occupies nothing. Returns whether the file was linked.
bool survives(Machine &m, Canary &canary, const Bytes &b) {
  static const Bytes libb = file("libb.so");
  canary.fill();
  armu_so_config cfg = ARMU_SO_CONFIG_INIT;
  cfg.unresolved_lo = kUnresolved;
  cfg.unresolved_size = kUnresolvedSize;
  cfg.tlsdesc = kStub;
  armu_so_set *so;
  REQUIRE_EQ(armu_so_new(&cfg, &so), ARMU_OK);
  REQUIRE_EQ(armu_so_add(so, m.e, libb.data(), libb.size(), "libb.so", Canary::kOther, nullptr), ARMU_OK);
  uint64_t size = 0, align = 0, occupied = 0;
  uint32_t object = 0;
  bool named = true, linked = false;
  const auto ok = [&](int32_t r) {
    if (r != ARMU_OK && armu_so_message(so)[0] == 0) named = false;
    return r == ARMU_OK;
  };
  // A damaged header may claim a larger range than the memory around the object: the loader then meets unmapped memory, which is an error as well.
  if (ok(armu_so_measure(so, b.data(), b.size(), &occupied, &align)) && ok(armu_so_add(so, m.e, b.data(), b.size(), "damaged", Canary::kAt, &object))) {
    linked = ok(armu_so_relocate(so, m.e));
    uint64_t list[64];
    size_t n = 0;
    const char *name = nullptr;
    armu_so_symbol s;
    armu_so_info info;
    ok(armu_so_tls_layout(so, &size, &align));
    ok(armu_so_tls_init(so, m.e, kTls));
    ok(armu_so_init_list(so, m.e, list, 64, &n));
    ok(armu_so_fini_list(so, m.e, ARMU_SO_ANY, list, 64, &n));
    for (size_t i = 0; i < armu_so_ifunc_count(so) && i < 64; i++) ok(armu_so_ifunc(so, i, list)) && ok(armu_so_ifunc_apply(so, m.e, i, 0));
    for (uint32_t i = 0; i < 64 && armu_so_needed(so, object, i); i++) {}
    armu_so_soname(so, object);
    for (const char *symbol : {"a_value", "a_table", "b_twice", "so_note", "cx_catch", "pick", "missing"}) armu_so_sym(so, ARMU_SO_ANY, symbol, &s);
    for (uint64_t at = Canary::kAt; at < Canary::kAt + canary.size; at += 0x1234) armu_so_addr(so, at, &s, &name);
    for (uint64_t k = 0; k < 64; k++) armu_so_unresolved(so, kUnresolved + 4 * k);
    if (armu_so_object(so, object, &info) == ARMU_OK)
      for (uint32_t i = 0; i < info.phnum && i < 64; i++) armu_so_phdr(so, object, i, list);
  }
  armu_so_free(so);
  INFO("a damaged file of ", b.size(), " bytes");
  CHECK_MESSAGE(named, "an error without a message");
  CHECK_MESSAGE(canary.intact(occupied), "the loader wrote outside the object");
  return linked;
}

const char *const kSwept[] = {"liba.so", "libb.so", "libcxa.so", "libcxb.so", "libifunc.so", "liba-android.so", "libcxa-android.so"};

TEST_CASE("test_every_truncation_of_a_library_is_loaded_or_refused_by_name") {
  for (const char *name : kSwept) {
    Machine m;
    const Bytes whole = file(name);
    uint64_t size, align;
    REQUIRE_EQ(armu_so_measure(m.so, whole.data(), whole.size(), &size, &align), ARMU_OK);
    Canary canary(m, size);
    size_t linked = 0;
    for (size_t n = 0; n <= whole.size(); n++) linked += survives(m, canary, Bytes(whole.begin(), whole.begin() + n));
    CHECK_LE(1, linked);                   // the whole file links, and so does one that lost only what is not loaded
    CHECK_LE(linked + 500, whole.size());  // a file cut in its tables does not
  }
}

TEST_CASE("test_a_library_with_one_damaged_field_is_loaded_or_refused_by_name") {
  size_t fields = 0, linked = 0;
  for (const char *name : kSwept) {
    Machine m;
    const Bytes whole = file(name);
    const Elf elf(whole);
    uint64_t size, align;
    REQUIRE_EQ(armu_so_measure(m.so, whole.data(), whole.size(), &size, &align), ARMU_OK);
    Canary canary(m, size);
    // The fields: file offset and width. Program headers, the dynamic section, then the tables the dynamic section names: symbols, both hash
    // tables, version indexes, and the relocation tables in each encoding.
    std::vector<std::pair<size_t, size_t>> at;
    const auto words = [&](size_t from, size_t bytes, size_t width) {
      for (size_t i = 0; from && i + width <= bytes && from + i + width <= whole.size(); i += width) at.push_back({from + i, width});
    };
    words(elf.phoff, 56 * elf.ph.size(), 8);
    words(elf.dynamic, elf.dynamic_size, 8);
    const size_t symbols = elf.tag(4) ? elf.get<uint32_t>(elf.offset(elf.tag(4)) + 4) : 16;
    for (size_t i = 0; i < symbols; i++) {
      const size_t sym = elf.offset(elf.tag(6)) + 24 * i;
      for (const auto &[field, width] : {std::pair{0, 4}, std::pair{4, 1}, std::pair{5, 1}, std::pair{6, 2}, std::pair{8, 8}, std::pair{16, 8}}) at.push_back({sym + field, width});
    }
    if (elf.tag(4)) words(elf.offset(elf.tag(4)), 8 + 4 * (elf.get<uint32_t>(elf.offset(elf.tag(4))) + symbols), 4);
    words(elf.offset(elf.tag(0x6ffffef5)), 16 + 8 * 4 + 4 * 2 * symbols, 4);   // the header, and the filter, buckets and chains that follow as far as they go
    words(elf.offset(elf.tag(0x6ffffff0)), 2 * symbols, 2);
    words(elf.offset(elf.tag(7)), elf.tag(8), 8);
    words(elf.offset(elf.tag(23)), elf.tag(2), 8);
    words(elf.offset(elf.tag(36)), elf.tag(35), 8);
    words(elf.offset(elf.tag(0x60000011)), elf.tag(0x60000012), 1);
    for (const auto &[offset, width] : at) {
      uint64_t old = 0;
      memcpy(&old, whole.data() + offset, width);
      // Nothing, everything, a neighbour, the next page, the largest positive number and a huge one.
      for (uint64_t value : {uint64_t{0}, ~uint64_t{0}, old ^ 1, old + 0x1000, ~uint64_t{0} >> 1, old | uint64_t{1} << (8 * width - 1), old + 8, old - 8}) {
        if (width < 8) value &= (uint64_t{1} << 8 * width) - 1;
        if (value == old) continue;
        Bytes damaged = whole;
        memcpy(damaged.data() + offset, &value, width);
        linked += survives(m, canary, damaged);
        fields++;
      }
    }
  }
  CHECK_LE(2000, fields);
  CHECK_LE(100, linked);            // damage the loader cannot see still links
  CHECK_LE(linked, fields - 100);   // and damage it can see does not
}

// The files the dynamic linker of the C library opens, in memory, and what the program wrote.
struct Files {
  std::map<std::string, Bytes> files;
  struct Open { const Bytes *data; size_t pos; };
  std::map<int32_t, Open> open;
  int32_t next = 3;
  std::string out, err;
};
Files &fs(void *u) { return *(Files *) u; }
void describe(const Bytes &b, armu_host_stat *s) {
  *s = {};
  s->ino = (uint64_t) (uintptr_t) &b;
  s->size = b.size();
  s->mode = 0100755;
  s->nlink = 1;
}

const armu_host kFiles = {
  sizeof(armu_host), 0,
  nullptr,
  [](void *u, int32_t fd, void *buf, size_t n) -> int32_t {
    if (fd < 3) return -ARMU_ERRNO_EAGAIN;   // standard input has nothing yet: the program waits there
    Files::Open &o = fs(u).open.at(fd);
    const size_t k = o.pos < o.data->size() ? std::min(n, o.data->size() - o.pos) : 0;
    memcpy(buf, o.data->data() + o.pos, k);
    o.pos += k;
    return (int32_t) k;
  },
  [](void *u, int32_t fd, const void *buf, size_t n) -> int32_t {
    (fd == 1 ? fs(u).out : fs(u).err).append((const char *) buf, n);
    return (int32_t) n;
  },
  [](void *u, int32_t fd, int64_t offset, int32_t whence) -> int64_t {
    Files::Open &o = fs(u).open.at(fd);
    const int64_t from = whence == ARMU_HOST_SEEK_CUR ? (int64_t) o.pos : whence == ARMU_HOST_SEEK_END ? (int64_t) o.data->size() : 0;
    o.pos = (size_t) (from + offset);
    return from + offset;
  },
  [](void *u, int32_t fd) -> int32_t { fs(u).open.erase(fd); return 0; },
  [](void *u, const char *path, size_t len, uint32_t, uint32_t) -> int32_t {
    const auto it = fs(u).files.find(std::string(path, len));
    if (it == fs(u).files.end()) return -ARMU_ERRNO_ENOENT;
    fs(u).open[fs(u).next] = {&it->second, 0};
    return fs(u).next++;
  },
  [](void *u, const char *path, size_t len, uint32_t, armu_host_stat *out) -> int32_t {
    const auto it = fs(u).files.find(std::string(path, len));
    if (it == fs(u).files.end()) return -ARMU_ERRNO_ENOENT;
    describe(it->second, out);
    return 0;
  },
  [](void *u, int32_t fd, armu_host_stat *out) -> int32_t {
    if (fd < 3) { *out = {}; out->mode = 010600; return 0; }
    describe(*fs(u).open.at(fd).data, out);
    return 0;
  },
  [](void *, int32_t, void *, size_t) -> int32_t { return -ARMU_ERRNO_ENOSYS; },
  [](void *, int32_t) -> int64_t { return 1000000000; },
  [](void *, void *buf, size_t n) -> int32_t { memset(buf, 7, n); return 0; },
  [](void *, const char *, size_t, uint32_t) -> int32_t { return -ARMU_ERRNO_ENOSYS; },
  [](void *, const char *, size_t, uint32_t) -> int32_t { return -ARMU_ERRNO_ENOSYS; },
  [](void *, const char *, size_t, const char *, size_t) -> int32_t { return -ARMU_ERRNO_ENOSYS; },
  [](void *, const char *, size_t, uint32_t, int64_t, int64_t) -> int32_t { return -ARMU_ERRNO_ENOSYS; },
  [](void *, const char *, size_t, void *, size_t) -> int32_t { return -ARMU_ERRNO_EINVAL; },
  [](void *, int64_t) -> int32_t { return 0; },
  [](void *, const char *, size_t, uint32_t, uint32_t) -> int32_t { return -ARMU_ERRNO_ENOSYS; },
  [](void *, int32_t, uint32_t) -> int32_t { return -ARMU_ERRNO_ENOSYS; },
  [](void *, const char *, size_t, uint32_t, uint32_t, uint32_t) -> int32_t { return -ARMU_ERRNO_ENOSYS; },
  [](void *, int32_t, uint32_t, uint32_t) -> int32_t { return -ARMU_ERRNO_ENOSYS; },
  [](void *, const char *, size_t, const char *, size_t) -> int32_t { return -ARMU_ERRNO_ENOSYS; },
  [](void *, const char *, size_t, const char *, size_t) -> int32_t { return -ARMU_ERRNO_ENOSYS; },
  [](void *, int32_t, int64_t) -> int32_t { return -ARMU_ERRNO_ENOSYS; },
  [](void *, const char *, size_t, armu_host_statfs *) -> int32_t { return -ARMU_ERRNO_ENOSYS; },
  [](void *, int32_t, uint32_t events) -> int32_t { return (int32_t) (events & ARMU_HOST_POLL_OUT); },
  nullptr, nullptr, nullptr,   // no streams
  nullptr, nullptr, nullptr,   // no datagrams
  nullptr, nullptr,            // no devices of the host
  nullptr, nullptr, nullptr, nullptr,
};

// The names the program's objects go by, in the order both linkers load them: the program, then what it needs, object after object.
const std::pair<const char *, const char *> kSet[] = {{"main", "main"}, {"liba.so", "liba.so"}, {"libb.so", "libb.so"}, {"libcxa.so", "libcxa.so"}, {"libcxb.so", "libcxb.so"},
  {"libstdc++.so.6", "libstdc++.so.6"}, {"libgcc_s.so.1", "libgcc_s.so.1"}, {"libc.musl-aarch64.so.1", "libc.so"}};

// The same eight files linked twice: by the dynamic linker of the pinned musl, which runs as guest code in the Linux layer, and by the loader.
// The two are compared on what both decide: every relocated word (as object and offset, since the two place the objects elsewhere), the addresses
// of symbols, the offsets of the thread-local variables, and the order of the initialisers.
TEST_CASE("test_the_loader_agrees_with_the_dynamic_linker_of_a_c_library") {
  // 1. The C library's linker. The program prints what it sees and then waits on standard input, so the run stops with everything linked.
  Files files;
  for (const auto &[name, path] : kSet) files.files[std::string(strncmp(name, "libc.", 5) == 0 ? "/lib/" : "/usr/lib/") + name] = file(path);
  files.files["/lib/ld-musl-aarch64.so.1"] = file("libc.so");
  armu_host host = kFiles;
  host.user = &files;
  armu_linux_config cfg = ARMU_LINUX_CONFIG_INIT;
  cfg.host = &host;
  armu_linux *run;
  REQUIRE_EQ(armu_linux_new(&cfg, &run), ARMU_OK);
  const Bytes program = file("main");
  const char *const argv[] = {"main", nullptr}, *const envp[] = {"LD_LIBRARY_PATH=/usr/lib", nullptr};
  REQUIRE_EQ(armu_linux_exec(run, program.data(), program.size(), argv, envp), ARMU_OK);
  armu_linux_outcome outcome = {};
  REQUIRE_EQ(armu_linux_step(run, 0, &outcome), ARMU_OK);
  const int32_t result = (int32_t) outcome.kind;
  if (result != ARMU_LINUX_WAIT) printf("the run ended with %d: %s\n%s%s", result, armu_linux_message(run), files.out.c_str(), files.err.c_str());
  CHECK_EQ(result, ARMU_LINUX_WAIT);
  // What it printed, by the first word of each line.
  std::map<std::string, std::vector<std::string>> printed;
  for (size_t at = 0, end; (end = files.out.find('\n', at)) != std::string::npos; at = end + 1) {
    const std::string line = files.out.substr(at, end - at);
    printed[line.substr(0, line.find(' '))].push_back(line.find(' ') == std::string::npos ? "" : line.substr(line.find(' ') + 1));
  }
  CHECK_EQ(printed["ready"].size(), 1);
  CHECK_EQ(std::string(printed["call"].empty() ? "" : printed["call"][0].c_str()), "2 10 8 0 43");
  CHECK_EQ(std::string(printed["catch"].empty() ? "" : printed["catch"][0].c_str()), "42");
  // Where it put each object: "base NAME ADDRESS". A library goes by the path it was found at, and the C library by the path of the interpreter, which it is.
  const auto ends_with = [](const std::string &s, const std::string &end) { return s.size() >= end.size() && s.compare(s.size() - end.size(), end.size(), end) == 0; };
  std::vector<uint64_t> theirs(std::size(kSet), 0);
  for (const std::string &line : printed["base"]) {
    const std::string name = line.substr(0, line.rfind(' '));
    for (size_t i = 0; i < std::size(kSet); i++)
      if (ends_with(name, i == std::size(kSet) - 1 ? "ld-musl-aarch64.so.1" : kSet[i].first)) theirs[i] = strtoull(line.substr(line.rfind(' ') + 1).c_str(), nullptr, 16);
  }

  // 2. The loader, on the same files in the same order, found by the names each object needs.
  Machine m;
  m.add("main");
  m.add_needed({{"libc.musl-aarch64.so.1", "libc.so"}});
  CHECK_EQ(armu_so_count(m.so), std::size(kSet));
  m.relocate();
  CHECK_EQ(armu_so_ifunc_count(m.so), 0);
  CHECK_EQ(m.imports.size(), 0);
  m.thread();
  std::vector<armu_so_info> ours(std::size(kSet));
  std::vector<Bytes> bytes;
  for (uint32_t i = 0; i < std::size(kSet); i++) {
    CHECK_EQ(std::string(armu_so_name(m.so, i)), kSet[i].first);
    REQUIRE_EQ(armu_so_object(m.so, i, &ours[i]), ARMU_OK);
    CHECK_EQ(theirs[i] != 0, 1);
    bytes.push_back(file(kSet[i].second));
  }
  // An address as the object it is in and the offset there, or itself when it is in none: the form both linkers must agree on.
  const auto place = [&](uint64_t addr, bool mine) -> std::pair<int, uint64_t> {
    for (size_t i = 0; i < std::size(kSet); i++) {
      const uint64_t base = mine ? ours[i].bias : theirs[i];
      if (addr >= base && addr - base < ours[i].hi - ours[i].lo) return {(int) i, addr - base};
    }
    return {-1, addr};
  };
  const auto their_word = [&](uint64_t addr) {
    uint64_t v = 0;
    REQUIRE_EQ(armu_mem_read(run->eng, addr, &v, 8), ARMU_OK);
    return v;
  };

  // 3. Every relocated word of every object.
  // One object has run by then on the C library's side and not on the loader's: the C library itself, whose code replaces pointers in its own data
  // as it starts (measured here: a word of the stdout stream, which changes at the first write, and one beside _dl_debug_addr, the linker's own
  // record). Such a word still points into the C library on both sides; a handful is allowed, and counted.
  size_t words = 0, differ = 0, descriptors = 0, offsets = 0, rewritten = 0;
  const int libc = (int) std::size(kSet) - 1;
  for (size_t i = 0; i < std::size(kSet); i++) {
    const Elf elf(bytes[i]);
    for (const Elf::Rel &r : elf.relocations()) {
      uint64_t at = r.offset;
      bool same;
      if (r.type == 1031) {
        // A descriptor: the first word is each linker's own resolver, the C library's inside the C library and the loader's where the embedder
        // put it; the second is the offset from the thread pointer.
        same = place(their_word(theirs[i] + at), false).first == libc && m.word(ours[i].bias + at) == kStub;
        at += 8;
        descriptors++;
      } else {
        same = true;
      }
      offsets += r.type == 1030;
      const uint64_t a = their_word(theirs[i] + at), b = m.word(ours[i].bias + at);
      // An offset from the thread pointer is a number both must compute alike; any other word is an address or a constant.
      same = same && (r.type == 1030 || r.type == 1031 ? a == b : place(a, false) == place(b, true));
      words++;
      if (!same && (int) i == libc && r.type == 1027 && place(a, false).first == libc && place(b, true).first == libc) {
        rewritten++;
        continue;
      }
      if (!same && differ++ < 10) printf("  %s+0x%" PRIx64 " type %u: the C library has 0x%" PRIx64 ", the loader 0x%" PRIx64 "\n", kSet[i].first, r.offset, r.type, a, b);
    }
  }
  printf("  %zu relocated words compared, %zu descriptors, %zu thread-pointer offsets, %zu words the C library rewrote in itself\n", words, descriptors, offsets, rewritten);
  CHECK_EQ(differ, 0);
  CHECK_LE(rewritten, 4);
  CHECK_LE(6000, words);
  CHECK_LE(5, descriptors);
  CHECK_LE(1, offsets);

  // 4. The addresses of symbols: "sym NAME ADDRESS" is what dlsym gave the program.
  CHECK_LE(10, printed["sym"].size());
  for (const std::string &line : printed["sym"]) {
    const std::string name = line.substr(0, line.find(' '));
    const uint64_t their_address = strtoull(line.substr(line.find(' ') + 1).c_str(), nullptr, 16);
    armu_so_symbol s = {};
    const int32_t found = armu_so_sym(m.so, ARMU_SO_ANY, name.c_str(), &s);
    CHECK_EQ(found, their_address ? (int32_t) ARMU_OK : (int32_t) ARMU_SO_NONE);
    if (place(their_address, false) != place(s.addr, true)) printf("  symbol %s differs\n", name.c_str());
    CHECK_EQ(place(their_address, false) == place(s.addr, true), 1);
  }

  // 5. The thread-local variables: "tls NAME OFFSET" is the address the program got from the accessor of each access model, less its thread
  // pointer. The loader's side runs the same accessors on the core, with the block the loader filled.
  const std::pair<const char *, const char *> accessors[] = {{"a_tls", "a_tls_general"}, {"b_tls", "a_tls_general_b"}, {"b_tls", "b_tls_address"},
    {"a_tls_static", "a_tls_local"}, {"a_tls_ie", "a_tls_initial"}, {"a_tls_bss", "a_tls_zero"}, {"a_tls_big", "a_tls_aligned"}, {"a_tls_ptr", "a_tls_pointer"}};
  const std::vector<std::string> &tls = printed["tls"];
  CHECK_EQ(tls.size(), std::size(accessors) + 1);
  const auto offset_of = [](const std::string &line) { return strtoull(line.substr(line.find(' ') + 1).c_str(), nullptr, 10); };
  // The first line is the program's own variable, which it reaches with the local-exec model: an offset the static linker computed, with no
  // relocation left. It holds only if the first block is where the ABI says, right after the control block at the alignment of the segment.
  CHECK_EQ(ours[0].tls_offset, 16);
  CHECK_EQ(tls.empty() ? 0 : offset_of(tls[0]), ours[0].tls_offset);
  for (size_t k = 0; k < std::size(accessors) && k + 1 < tls.size(); k++) {
    CHECK_EQ(tls[k + 1].substr(0, tls[k + 1].find(' ')), accessors[k].first);
    CHECK_EQ(m.call(accessors[k].second) - kTls, offset_of(tls[k + 1]));
  }
  CHECK_EQ(std::string(m.stopped.c_str()), "");

  // 6. The order of the initialisers: "log" is what the program read from so_log after its linker ran them. The loader lists the functions of all
  // eight objects; the ones of the five test objects run here, in the order listed (the others need a kernel under them).
  size_t ran = 0;
  for (uint64_t f : m.inits())
    if (place(f, true).first <= 4) { m.call(f); ran++; }
  CHECK_LE(5, ran);
  CHECK_EQ(join(m.log()), printed["log"].empty() ? "" : printed["log"][0].c_str());
  CHECK_EQ(std::string(m.stopped.c_str()), "");
  armu_linux_free(run);
}

}  // namespace

// usage: armuser_so_unit [DOCTEST OPTIONS] DIRECTORY, the directory of the libraries that tests/e2e/linux/CMakeLists.txt built.
int main(int argc, char **argv) {
  doctest::Context context(argc, argv);
  if (argc > 1 && argv[argc - 1][0] != '-') g_dir = argv[argc - 1];
  return context.run();
}
