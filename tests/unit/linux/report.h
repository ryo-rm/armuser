// What the tests of linux/report.cpp define and the tests of other groups use.
#pragma once
#include "../linux_fixture.h"

struct Map {
  armu_memory_mapping m;
  std::string name;
};
// Every mapping of process `process`, with its name.
inline std::vector<Map> mappings_of(armu_linux *p, size_t process) {
  size_t total = 0;
  REQUIRE_EQ(armu_linux_memory_mappings(p, process, 0, nullptr, 0, &total), ARMU_OK);
  std::vector<armu_memory_mapping> raw(total);
  REQUIRE_EQ(armu_linux_memory_mappings(p, process, 0, raw.data(), raw.size(), &total), ARMU_OK);
  std::vector<Map> out;
  for (const armu_memory_mapping &m : raw) {
    std::string name(m.name_bytes, '\0');
    size_t n = 0;
    REQUIRE_EQ(armu_linux_memory_mapping_name(p, process, m.start, name.data(), name.size(), &n), ARMU_OK);
    REQUIRE_EQ(n, (size_t) m.name_bytes);
    out.push_back({m, name});
  }
  return out;
}
// The mapping that starts at `start`, or a mapping of nothing at address 0.
inline Map at(const std::vector<Map> &all, uint64_t start) {
  for (const Map &m : all)
    if (m.m.start == start) return m;
  return Map{};
}
