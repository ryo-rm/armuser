// What the tests of linux/dynamic.cpp define and the tests of other groups use.
#pragma once
#include "../linux_fixture.h"

constexpr uint64_t kProtRead = 1, kMapPrivate = 2, kMapAnonymous = 0x20;
// An ET_DYN file with one PT_LOAD segment that holds the whole file at address 0, aligned to 64 KiB, and a PT_INTERP header when interp is given.
// The code follows the headers; its offset is the entry point.
inline std::vector<uint8_t> dyn_elf(const std::vector<uint32_t> &code, const char *interp, uint64_t *entry = nullptr) {
  const size_t headers = 64 + 56 * (interp ? 2 : 1), text = interp ? strlen(interp) + 1 : 0;
  const size_t code_at = headers + ((text + 7) & ~(size_t) 7), size = code_at + code.size() * 4;
  std::vector<uint8_t> f(size);
  const auto put = [&](size_t at, uint64_t v, size_t n) { memcpy(f.data() + at, &v, n); };
  memcpy(f.data(), "\x7f" "ELF\2\1\1", 7);
  put(16, 3, 2); put(18, 183, 2); put(20, 1, 4);   // ET_DYN, EM_AARCH64, EV_CURRENT
  put(24, code_at, 8); put(32, 64, 8);             // e_entry, e_phoff
  put(52, 64, 2); put(54, 56, 2); put(56, interp ? 2 : 1, 2);
  put(64, 1, 4); put(68, 5, 4);                    // PT_LOAD, PF_R | PF_X
  put(96, size, 8); put(104, size, 8); put(112, 0x10000, 8);
  if (interp) {
    put(120, 3, 4); put(124, 4, 4);                // PT_INTERP, PF_R
    put(128, headers, 8); put(136, headers, 8); put(144, headers, 8);
    put(152, text, 8); put(160, text, 8); put(168, 1, 8);
    memcpy(f.data() + headers, interp, text);
  }
  memcpy(f.data() + code_at, code.data(), code.size() * 4);
  if (entry) *entry = code_at;
  return f;
}
inline std::string as_text(const std::vector<uint8_t> &v) { return std::string(v.begin(), v.end()); }
inline void add_program(Proc &g, const std::string &path, const std::vector<uint8_t> &file) {
  g.host.add(path, false, as_text(file));
  g.host.files[path].exec = true;
}
// An interpreter that writes the first two bytes of argv[0], so that a run shows it started there.
inline Guest tracer() {
  Guest c;
  c.raw({0xd2800020u, 0xf94007e1u, 0xd2800042u}).sys(NR_write, {}, 21).finish();   // mov x0, #1; ldr x1, [sp, #16]; mov x2, #2
  return c;
}
