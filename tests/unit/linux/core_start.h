// Helpers of the tests that start runs from hostile core files (core_hostile.cpp): a file in memory read through armu_elf_core_file_fn, a second
// run started from a core, and edits of the notes of a core.
#pragma once
#include "../linux_fixture.h"
#include "../core_reader.h"
#include "page_source.h"
#include <chrono>
#include <functional>

namespace core_start {

using Bytes = std::vector<uint8_t>;

// A file in memory: counts the calls, notes a call for bytes outside the file, and fails every call from the call fail_at on (counted from 1) with fail.
struct Blob {
  Bytes bytes;
  uint64_t calls = 0, outside = 0, fail_at = 0;
  int32_t fail = ARMU_ERR_HOST;
  std::function<void()> on_read;   // called in each read, before it answers
  static int32_t read(void *user, uint64_t offset, void *dst, size_t n) {
    Blob &b = *(Blob *) user;
    b.calls++;
    if (b.on_read) b.on_read();
    if (b.fail_at != 0 && b.calls >= b.fail_at) return b.fail;
    if (offset > b.bytes.size() || n > b.bytes.size() - offset) {
      b.outside++;
      return ARMU_ERR_ARG;
    }
    memcpy(dst, b.bytes.data() + offset, n);
    return ARMU_OK;
  }
};

inline void put_le(Bytes &b, uint64_t at, uint64_t v, unsigned n) {
  for (unsigned i = 0; i < n; i++) b[at + i] = (uint8_t) (v >> (8 * i));
}

inline Bytes core_of(Proc &g) {
  core_reader::File f;
  REQUIRE_EQ(armu_linux_core_write(g.p, 100, core_reader::File::sink, &f, nullptr), ARMU_OK);
  return f.bytes;
}

// A second run on a host of its own, started from a core.
struct Started {
  Proc g;
  Blob file;
  armu_linux_config cfg = config_for(&g.table);
  // size: the size of the file the call is told, core.size() when 0.
  int32_t start(const Bytes &core, uint64_t size = 0) {
    file.bytes = core;
    cfg.host = &g.table;
    REQUIRE_EQ(armu_linux_new(&cfg, &g.p), ARMU_OK);
    return armu_linux_exec_core(g.p, size != 0 ? size : core.size(), Blob::read, &file);
  }
  std::string message() const { return armu_linux_message(g.p); }
};

// The bounds of a run started from a hostile core: it ends, waits or stops within kSteps steps of kBudget instructions and kSeconds of wall time.
constexpr int kSteps = 64;
constexpr uint64_t kBudget = 1u << 20;
constexpr double kSeconds = 10;
// Steps the run within the bounds: true when it ended (exit, signal or stop) or waits, with nothing left to run.
inline bool ends_within_bounds(Proc &g) {
  const auto t0 = std::chrono::steady_clock::now();
  for (int i = 0; i < kSteps; i++) {
    g.step(kBudget);
    if (g.result != ARMU_LINUX_YIELD) return std::chrono::duration<double>(std::chrono::steady_clock::now() - t0).count() < kSeconds;
  }
  return false;
}

// The records of a descriptor of the note ARMUSER, after the header whose size its first word gives: where each begins, its payload and length.
struct Rec {
  size_t at, payload, len;
  uint32_t tag;
};
inline std::vector<Rec> records_of(const Bytes &d) {
  std::vector<Rec> v;
  size_t at = (size_t) core_reader::le(d, 0, 4);
  while (at + 8 <= d.size()) {
    const size_t len = (size_t) core_reader::le(d, at + 4, 4);
    v.push_back({at, at + 8, len, (uint32_t) core_reader::le(d, at, 4)});
    at = (at + 8 + len + 7) & ~(size_t) 7;
  }
  return v;
}
inline Bytes pairs_of(std::initializer_list<std::pair<uint64_t, uint64_t>> l) {
  Bytes b(16 * l.size());
  size_t i = 0;
  for (const auto &p : l) { put_le(b, 16 * i, p.first, 8); put_le(b, 16 * i + 8, p.second, 8); i++; }
  return b;
}
// The record of the nth record of a tag, or nullptr.
inline const Rec *record(const std::vector<Rec> &rs, uint32_t tag, size_t nth) {
  size_t seen = 0;
  for (const Rec &r : rs)
    if (r.tag == tag && seen++ == nth) return &r;
  return nullptr;
}
inline Bytes payload_of(const Bytes &d, uint32_t tag, size_t nth = 0) {
  const std::vector<Rec> rs = records_of(d);
  const Rec *r = record(rs, tag, nth);
  REQUIRE_MESSAGE(r != nullptr, "no record of tag ", tag);
  return Bytes(d.begin() + r->payload, d.begin() + r->payload + r->len);
}
// The descriptor with the nth record of a tag replaced by one of another tag and payload.
inline Bytes with_record_as(const Bytes &d, uint32_t tag, size_t nth, uint32_t new_tag, const Bytes &payload) {
  const std::vector<Rec> rs = records_of(d);
  const Rec *r = record(rs, tag, nth);
  REQUIRE_MESSAGE(r != nullptr, "no record of tag ", tag);
  Bytes rec(8, 0);
  put_le(rec, 0, new_tag, 4);
  put_le(rec, 4, payload.size(), 4);
  rec.insert(rec.end(), payload.begin(), payload.end());
  while (rec.size() % 8) rec.push_back(0);
  Bytes out(d.begin(), d.begin() + r->at);
  out.insert(out.end(), rec.begin(), rec.end());
  out.insert(out.end(), d.begin() + std::min(d.size(), (r->payload + r->len + 7) & ~(size_t) 7), d.end());
  return out;
}
inline Bytes with_record(const Bytes &d, uint32_t tag, size_t nth, const Bytes &payload) { return with_record_as(d, tag, nth, tag, payload); }
inline Bytes with_appended(const Bytes &d, uint32_t tag, const Bytes &payload) {
  Bytes out = d;
  while (out.size() % 8) out.push_back(0);
  Bytes rec(8, 0);
  put_le(rec, 0, tag, 4);
  put_le(rec, 4, payload.size(), 4);
  rec.insert(rec.end(), payload.begin(), payload.end());
  while (rec.size() % 8) rec.push_back(0);
  out.insert(out.end(), rec.begin(), rec.end());
  return out;
}

// The notes of a core, each as its name, type and descriptor.
struct Note {
  std::string name;
  uint32_t type;
  Bytes desc;
};
inline std::vector<Note> notes_of(const Bytes &core) {
  const core_reader::Core parsed(core);
  REQUIRE(parsed.ok);
  std::vector<Note> v;
  for (const core_reader::Note &n : parsed.notes) v.push_back({n.name, n.type, n.desc});
  return v;
}
// The core with its notes replaced by notes: they go to the end of the file, and the first program header (PT_NOTE) names them.
inline Bytes with_notes(const Bytes &core, const std::vector<Note> &notes) {
  const core_reader::Core parsed(core);
  REQUIRE(parsed.ok);
  REQUIRE_EQ(parsed.segments[0].type, 4u);
  Bytes blob;
  const auto word = [&](uint32_t v) { for (int i = 0; i < 4; i++) blob.push_back((uint8_t) (v >> (8 * i))); };
  const auto pad4 = [&] { while (blob.size() % 4) blob.push_back(0); };
  for (const Note &n : notes) {
    word((uint32_t) n.name.size() + 1);
    word((uint32_t) n.desc.size());
    word(n.type);
    blob.insert(blob.end(), n.name.begin(), n.name.end());
    blob.push_back(0);
    pad4();
    blob.insert(blob.end(), n.desc.begin(), n.desc.end());
    pad4();
  }
  Bytes out = core;
  const uint64_t at = out.size(), phoff = core_reader::le(core, 32, 8);
  out.insert(out.end(), blob.begin(), blob.end());
  put_le(out, phoff + 8, at, 8);
  put_le(out, phoff + 32, blob.size(), 8);
  put_le(out, phoff + 40, blob.size(), 8);
  return out;
}
// The core with the descriptor of its first note of a name and type changed by edit.
inline Bytes with_note_of(const Bytes &core, const char *name, uint32_t type, const std::function<void(Bytes &)> &edit) {
  std::vector<Note> notes = notes_of(core);
  for (Note &n : notes)
    if (n.name == name && n.type == type) {
      edit(n.desc);
      return with_notes(core, notes);
    }
  FAIL("no such note: ", name, " ", type);
  return core;
}
constexpr uint32_t kArmuserType = 0x41524d55;
inline Bytes with_note(const Bytes &core, const std::function<void(Bytes &)> &edit) { return with_note_of(core, "ARMUSER", kArmuserType, edit); }
inline Bytes note_desc(const Bytes &core, const char *name, uint32_t type) {
  for (const Note &n : notes_of(core))
    if (n.name == name && n.type == type) return n.desc;
  FAIL("no such note: ", name, " ", type);
  return {};
}
// A core of another kernel: the note ARMUSER renamed, so that the start reads the standard notes alone.
inline Bytes foreign(const Bytes &core) {
  std::vector<Note> notes = notes_of(core);
  for (Note &n : notes)
    if (n.name == "ARMUSER") n.name = "XRMUSER";
  return with_notes(core, notes);
}
inline Bytes without_notes(const Bytes &core, const char *name, uint32_t type) {
  std::vector<Note> notes = notes_of(core), kept;
  for (Note &n : notes)
    if (!(n.name == name && n.type == type)) kept.push_back(n);
  REQUIRE_LT(kept.size(), notes.size());
  return with_notes(core, kept);
}

// The tags of the records of the note ARMUSER (crates/linux/src/core_note.rs).
constexpr uint32_t kTagThread = 1, kTagSigactions = 2, kTagSiginfo = 3, kTagCwd = 4, kTagMaps = 5, kTagVm = 6, kTagRanges = 7, kTagTaken = 8, kTagLazy = 9,
                   kTagLent = 10, kTagFile = 11, kTagFd = 12, kTagSched = 13, kTagClock = 14;
constexpr uint32_t kNtPrstatus = 1, kNtFpregset = 2, kNtPrpsinfo = 3, kNtAuxv = 6, kNtFile = 0x46494c45, kNtArmTls = 0x401;

}  // namespace core_start
