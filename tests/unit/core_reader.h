// A reader of ELF core files for the tests of the writer (include/armuser/elf.h, "Core files"), written from elf(5) and core(5) and sharing no code
// with it: the sink that collects a file as the writer hands it out, and the parse of the headers, the notes and the memory of the segments.
#pragma once
#include <stdint.h>
#include <string.h>
#include <string>
#include <vector>
#include "armuser/elf.h"

namespace core_reader {

// The file as a sink receives it: pieces at increasing offsets, zeros between them, and an empty piece at the end that gives the size.
struct File {
  std::vector<uint8_t> bytes;
  uint64_t end = 0;       // where the last piece ended
  bool ended = false;     // the empty piece came
  bool in_order = true;   // every piece began at or after the end of the one before, and none came after the end
  uint64_t pieces = 0, zero_pieces = 0;   // zero_pieces: pages of zeros the sink got, which should have been holes
  int32_t fail_at = -1;   // the piece at which the sink fails with ARMU_ERR_HOST, or -1

  static int32_t sink(void *user, uint64_t offset, const void *data, size_t n) {
    File &f = *(File *) user;
    if (f.fail_at >= 0 && f.pieces == (uint64_t) f.fail_at) return ARMU_ERR_HOST;
    f.pieces++;
    if (offset < f.end || f.ended) f.in_order = false;
    if (n == 0) {
      f.ended = true;
      f.bytes.resize(offset);
      return ARMU_OK;
    }
    const uint8_t *b = (const uint8_t *) data;
    bool zeros = true;
    for (size_t i = 0; i < n; i++) zeros = zeros && b[i] == 0;
    f.zero_pieces += zeros && n == 4096;   // a page; a note of zeros is no hole
    if (f.bytes.size() < offset + n) f.bytes.resize(offset + n);
    memcpy(f.bytes.data() + offset, data, n);
    f.end = offset + n;
    return ARMU_OK;
  }
};

struct Note {
  std::string name;
  uint32_t type;
  std::vector<uint8_t> desc;
};
struct Segment {
  uint32_t type, flags;
  uint64_t offset, vaddr, filesz, memsz;
};

inline uint64_t le(const std::vector<uint8_t> &b, uint64_t at, unsigned n) {
  uint64_t v = 0;
  for (unsigned i = 0; i < n && at + i < b.size(); i++) v |= (uint64_t) b[at + i] << (8 * i);
  return v;
}

// The parse of a file. ok is false when anything does not fit the format, and why says what.
struct Core {
  bool ok = false;
  std::string why;
  uint16_t type = 0, machine = 0;
  uint64_t phnum = 0;
  std::vector<Segment> segments;
  std::vector<Note> notes;
  const std::vector<uint8_t> *file = nullptr;

  explicit Core(const std::vector<uint8_t> &b) : file(&b) {
    if (b.size() < 64 || memcmp(b.data(), "\x7f" "ELF\x02\x01\x01", 7) != 0) { why = "not a 64-bit little-endian ELF file"; return; }
    type = (uint16_t) le(b, 16, 2);
    machine = (uint16_t) le(b, 18, 2);
    const uint64_t phoff = le(b, 32, 8), shoff = le(b, 40, 8);
    if (le(b, 54, 2) != 56) { why = "e_phentsize"; return; }
    phnum = le(b, 56, 2);
    if (phnum == 0xffff) {   // PN_XNUM: the number is sh_info of section header 0
      if (le(b, 58, 2) != 64 || shoff + 64 > b.size()) { why = "PN_XNUM without section header 0"; return; }
      phnum = le(b, shoff + 44, 4);
    }
    if (phoff + phnum * 56 > b.size()) { why = "program headers past the end"; return; }
    for (uint64_t i = 0; i < phnum; i++) {
      const uint64_t at = phoff + 56 * i;
      segments.push_back({(uint32_t) le(b, at, 4), (uint32_t) le(b, at + 4, 4), le(b, at + 8, 8), le(b, at + 16, 8), le(b, at + 32, 8), le(b, at + 40, 8)});
      const Segment &s = segments.back();
      if (s.offset + s.filesz > b.size() || (s.type == 1 && s.filesz > s.memsz)) { why = "a segment past the end of the file"; return; }
    }
    for (const Segment &s : segments) {
      if (s.type != 4) continue;
      for (uint64_t at = s.offset; at < s.offset + s.filesz;) {
        const uint64_t namesz = le(b, at, 4), descsz = le(b, at + 4, 4);
        const uint64_t name_at = at + 12, desc_at = name_at + ((namesz + 3) & ~3ull), next = desc_at + ((descsz + 3) & ~3ull);
        if (next > s.offset + s.filesz || namesz == 0 || b[name_at + namesz - 1] != 0) { why = "a note past its segment"; return; }
        notes.push_back({std::string((const char *) b.data() + name_at, namesz - 1), (uint32_t) le(b, at + 8, 4),
                         std::vector<uint8_t>(b.begin() + desc_at, b.begin() + desc_at + descsz)});
        at = next;
      }
    }
    ok = true;
  }
  // The PT_LOAD segment that holds addr, or nullptr.
  const Segment *load_at(uint64_t addr) const {
    for (const Segment &s : segments)
      if (s.type == 1 && addr >= s.vaddr && addr - s.vaddr < s.memsz) return &s;
    return nullptr;
  }
  // The n bytes at addr as the file has them: false when a byte lies in no segment or past the contents of its segment.
  bool read(uint64_t addr, void *out, size_t n) const {
    for (size_t i = 0; i < n; i++) {
      const Segment *s = load_at(addr + i);
      if (!s || addr + i - s->vaddr >= s->filesz) return false;
      ((uint8_t *) out)[i] = (*file)[s->offset + (addr + i - s->vaddr)];
    }
    return true;
  }
  // The notes of a type, in file order.
  std::vector<const Note *> of(uint32_t t) const {
    std::vector<const Note *> v;
    for (const Note &n : notes)
      if (n.type == t) v.push_back(&n);
    return v;
  }
};

enum : uint32_t { NT_PRSTATUS = 1, NT_FPREGSET = 2, NT_PRPSINFO = 3, NT_AUXV = 6, NT_ARM_TLS = 0x401, NT_SIGINFO = 0x53494749, NT_FILE = 0x46494c45 };
// struct elf_prstatus of arm64: pr_pid at 32, pr_reg (x0 to x30, sp, pc, pstate) at 112.
inline uint64_t prstatus_reg(const Note &n, unsigned i) { return le(n.desc, 112 + 8 * i, 8); }
inline int32_t prstatus_pid(const Note &n) { return (int32_t) le(n.desc, 32, 4); }

}  // namespace core_reader
