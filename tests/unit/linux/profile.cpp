#include "armuser/profile.h"
#include "threads.h"

namespace {

struct Owned {
  armu_profile *p = nullptr;
  explicit Owned(size_t limit) { REQUIRE_EQ(armu_profile_new(limit, &p), ARMU_OK); }
  ~Owned() { armu_profile_free(p); }
};

std::string bytes_of(armu_profile *p) {
  std::string out;
  uint64_t size = 0;
  const auto collect = [](void *user, const void *bytes, size_t n) -> int32_t {
    static_cast<std::string *>(user)->append(static_cast<const char *>(bytes), n);
    return ARMU_OK;
  };
  REQUIRE_EQ(armu_profile_write(p, collect, &out, &size), ARMU_OK);
  CHECK_EQ(size, out.size());
  return out;
}

int32_t add(armu_profile *p, std::vector<uint64_t> chain, std::vector<int64_t> values, int64_t tid, const char *thread = nullptr,
            const char *key = nullptr, const char *label = nullptr) {
  armu_profile_sample s = {};
  s.chain = chain.data();
  s.frames = chain.size();
  s.values = values.data();
  s.value_count = values.size();
  s.tid = tid;
  s.thread = thread;
  s.key = key;
  s.label = label;
  return armu_profile_add(p, &s);
}

int32_t add_in(armu_profile *p, uint64_t space, std::vector<uint64_t> chain, int64_t value, const char *thread = nullptr) {
  armu_profile_sample s = {};
  s.chain = chain.data();
  s.frames = chain.size();
  s.values = &value;
  s.value_count = 1;
  s.tid = 1;
  s.thread = thread;
  s.space = space;
  return armu_profile_add(p, &s);
}

}

TEST_CASE("test_the_threads_of_a_run_take_their_turns_in_the_same_order_with_a_profile") {
  Guest c;
  build_turns(c);
  const std::vector<uint8_t> file = elf_of(c.code, kWords);
  for (uint32_t exact : {0u, 1u}) {
    CAPTURE(exact);
    std::string out[2];
    for (int profiled : {0, 1}) {
      Proc g;
      armu_linux_config cfg = config_for(&g.table);
      cfg.profile_period = profiled ? 10007 : 0;
      cfg.exact_budget = exact;
      REQUIRE_EQ(armu_linux_new(&cfg, &g.p), ARMU_OK);
      const char *argv[] = {"guest", nullptr};
      REQUIRE_EQ(armu_linux_exec(g.p, file.data(), file.size(), argv, argv + 1), ARMU_OK);
      g.run();
      REQUIRE_EQ(g.result, ARMU_LINUX_EXIT);
      if (profiled) {
        uint64_t size = 0, received = 0;
        const auto count = [](void *user, const void *, size_t n) -> int32_t {
          *static_cast<uint64_t *>(user) += n;
          return ARMU_OK;
        };
        REQUIRE_EQ(armu_linux_profile_write(g.p, count, &received, &size), ARMU_OK);
        CHECK_GT(size, 0u);
        CHECK_EQ(size, received);
        CHECK_EQ(armu_linux_profile_clear(g.p), ARMU_OK);
      }
      out[profiled] = g.host.out;
    }
    REQUIRE_EQ(out[0].size(), 3000u);
    CHECK_GT(std::count_if(out[0].begin() + 1, out[0].end(), [&](const char &x) { return x != (&x)[-1]; }), 3);
    CHECK_EQ(out[1], out[0]);
  }
}

TEST_CASE("test_a_profile_reads_back_with_its_types_mappings_locations_values_and_labels") {
  Owned o(1 << 20);
  REQUIRE_EQ(armu_profile_sample_type(o.p, "instructions", "count"), ARMU_OK);
  REQUIRE_EQ(armu_profile_sample_type(o.p, "cpu", "nanoseconds"), ARMU_OK);
  REQUIRE_EQ(armu_profile_period(o.p, 0, 1000), ARMU_OK);
  const uint8_t id[4] = {0xde, 0xad, 0x01, 0x2f};
  REQUIRE_EQ(armu_profile_mapping(o.p, 0x400000, 0x410000, 0x1000, "/usr/bin/lua", id, sizeof id), ARMU_OK);
  REQUIRE_EQ(armu_profile_mapping(o.p, 0x400000, 0x410000, 0x1000, "/usr/bin/lua", id, sizeof id), ARMU_OK);
  REQUIRE_EQ(armu_profile_mapping(o.p, 0x7000000, 0x7001000, 0, NULL, NULL, 0), ARMU_OK);
  REQUIRE_EQ(add(o.p, {0x400100, 0x400204, 0x7000010}, {1000, 50}, 7, "main"), ARMU_OK);
  REQUIRE_EQ(add(o.p, {0x400100, 0x400204, 0x7000010}, {2000, 70}, 7, "main"), ARMU_OK);
  REQUIRE_EQ(add(o.p, {0x400100, 0x400204, 0x7000010}, {1000, 1}, 8), ARMU_OK);
  REQUIRE_EQ(add(o.p, {0x400300}, {0, 9}, 7, "main", "syscall", "read"), ARMU_OK);
  REQUIRE_EQ(add(o.p, {0x9000000}, {5, 0}, 7, "main"), ARMU_OK);
  constexpr char expected[] =
      "\x0a\x04\x08\x01\x10\x02\x0a\x04\x08\x03\x10\x04\x12\x16\x0a\x03\x01\x02\x03\x12\x03\xb8\x17\x78"
      "\x1a\x04\x08\x0a\x18\x07\x1a\x04\x08\x0b\x10\x07\x12\x10\x0a\x03\x01\x02\x03\x12\x03\xe8\x07\x01"
      "\x1a\x04\x08\x0a\x18\x08\x12\x19\x0a\x01\x04\x12\x02\x00\x09\x1a\x04\x08\x0a\x18\x07\x1a\x04\x08"
      "\x0b\x10\x07\x1a\x04\x08\x08\x10\x09\x12\x13\x0a\x01\x05\x12\x02\x05\x00\x1a\x04\x08\x0a\x18\x07"
      "\x1a\x04\x08\x0b\x10\x07\x1a\x13\x08\x01\x10\x80\x80\x80\x02\x18\x80\x80\x84\x02\x20\x80\x20\x28"
      "\x05\x30\x06\x1a\x0c\x08\x02\x10\x80\x80\x80\x38\x18\x80\xa0\x80\x38\x22\x09\x08\x01\x10\x01\x18"
      "\x80\x82\x80\x02\x22\x09\x08\x02\x10\x01\x18\x83\x84\x80\x02\x22\x09\x08\x03\x10\x02\x18\x8f\x80"
      "\x80\x38\x22\x09\x08\x04\x10\x01\x18\x80\x86\x80\x02\x22\x07\x08\x05\x18\x80\x80\x80\x48\x32\x00"
      "\x32\x0c\x69\x6e\x73\x74\x72\x75\x63\x74\x69\x6f\x6e\x73\x32\x05\x63\x6f\x75\x6e\x74\x32\x03\x63"
      "\x70\x75\x32\x0b\x6e\x61\x6e\x6f\x73\x65\x63\x6f\x6e\x64\x73\x32\x0c\x2f\x75\x73\x72\x2f\x62\x69"
      "\x6e\x2f\x6c\x75\x61\x32\x08\x64\x65\x61\x64\x30\x31\x32\x66\x32\x04\x6d\x61\x69\x6e\x32\x07\x73"
      "\x79\x73\x63\x61\x6c\x6c\x32\x04\x72\x65\x61\x64\x32\x03\x74\x69\x64\x32\x06\x74\x68\x72\x65\x61"
      "\x64\x5a\x04\x08\x01\x10\x02\x60\xe8\x07\x70\x01";
  CHECK_EQ(bytes_of(o.p), std::string(expected, sizeof expected - 1));
}

TEST_CASE("test_a_location_takes_the_mapping_of_its_own_address_space_that_held_it_then") {
  Owned o(1 << 20);
  REQUIRE_EQ(armu_profile_sample_type(o.p, "instructions", "count"), ARMU_OK);
  REQUIRE_EQ(armu_profile_space_mapping(o.p, 7, 0x400000, 0x410000, 0, "/bin/sh", NULL, 0), ARMU_OK);
  REQUIRE_EQ(armu_profile_space_mapping(o.p, 9, 0x400000, 0x420000, 0, "/bin/app", NULL, 0), ARMU_OK);
  REQUIRE_EQ(armu_profile_mapping(o.p, 0x400000, 0x401000, 0, "/zero", NULL, 0), ARMU_OK);
  REQUIRE_EQ(add_in(o.p, 9, {0x400100, 0x400204}, 1), ARMU_OK);
  REQUIRE_EQ(add_in(o.p, 7, {0x400100, 0x400204}, 2), ARMU_OK);
  REQUIRE_EQ(add_in(o.p, 0, {0x400100}, 4), ARMU_OK);
  REQUIRE_EQ(add_in(o.p, 8, {0x400100}, 8), ARMU_OK);
  REQUIRE_EQ(add_in(o.p, 9, {0x430000}, 16), ARMU_OK);
  REQUIRE_EQ(armu_profile_space_mapping(o.p, 9, 0x380000, 0x500000, 0, "/old", NULL, 0), ARMU_OK);
  REQUIRE_EQ(add_in(o.p, 9, {0x400100}, 32), ARMU_OK);
  REQUIRE_EQ(armu_profile_space_mapping(o.p, 9, 0x400000, 0x401000, 0, "/inner", NULL, 0), ARMU_OK);
  REQUIRE_EQ(add_in(o.p, 9, {0x400100}, 64), ARMU_OK);
  REQUIRE_EQ(add_in(o.p, 9, {0x480000}, 128), ARMU_OK);
  REQUIRE_EQ(armu_profile_space_mapping(o.p, 11, 0x400000, 0x410000, 0, "/gone", NULL, 0), ARMU_OK);
  REQUIRE_EQ(armu_profile_space_mapping(o.p, 11, 0x400000, 0x410000, 0, "/new", NULL, 0), ARMU_OK);
  REQUIRE_EQ(add_in(o.p, 11, {0x400100}, 256), ARMU_OK);
  constexpr char expected[] =
      "\x0a\x04\x08\x01\x10\x02\x12\x0d\x0a\x02\x01\x02\x12\x01\x01\x1a\x04\x08\x0a\x18\x01\x12\x0d\x0a"
      "\x02\x03\x04\x12\x01\x02\x1a\x04\x08\x0a\x18\x01\x12\x0c\x0a\x01\x05\x12\x01\x04\x1a\x04\x08\x0a"
      "\x18\x01\x12\x0c\x0a\x01\x06\x12\x01\x08\x1a\x04\x08\x0a\x18\x01\x12\x0c\x0a\x01\x07\x12\x01\x10"
      "\x1a\x04\x08\x0a\x18\x01\x12\x0c\x0a\x01\x08\x12\x01\x20\x1a\x04\x08\x0a\x18\x01\x12\x0c\x0a\x01"
      "\x09\x12\x01\x40\x1a\x04\x08\x0a\x18\x01\x12\x0d\x0a\x01\x0a\x12\x02\x80\x01\x1a\x04\x08\x0a\x18"
      "\x01\x12\x0d\x0a\x01\x0b\x12\x02\x80\x02\x1a\x04\x08\x0a\x18\x01\x1a\x0e\x08\x01\x10\x80\x80\x80"
      "\x02\x18\x80\x80\x84\x02\x28\x03\x1a\x0e\x08\x02\x10\x80\x80\x80\x02\x18\x80\x80\x88\x02\x28\x04"
      "\x1a\x0e\x08\x03\x10\x80\x80\x80\x02\x18\x80\xa0\x80\x02\x28\x05\x1a\x0e\x08\x04\x10\x80\x80\xe0"
      "\x01\x18\x80\x80\xc0\x02\x28\x06\x1a\x0e\x08\x05\x10\x80\x80\x80\x02\x18\x80\xa0\x80\x02\x28\x07"
      "\x1a\x0e\x08\x06\x10\x80\x80\x80\x02\x18\x80\x80\x84\x02\x28\x08\x1a\x0e\x08\x07\x10\x80\x80\x80"
      "\x02\x18\x80\x80\x84\x02\x28\x09\x22\x09\x08\x01\x10\x02\x18\x80\x82\x80\x02\x22\x09\x08\x02\x10"
      "\x02\x18\x83\x84\x80\x02\x22\x09\x08\x03\x10\x01\x18\x80\x82\x80\x02\x22\x09\x08\x04\x10\x01\x18"
      "\x83\x84\x80\x02\x22\x09\x08\x05\x10\x03\x18\x80\x82\x80\x02\x22\x07\x08\x06\x18\x80\x82\x80\x02"
      "\x22\x07\x08\x07\x18\x80\x80\x8c\x02\x22\x09\x08\x08\x10\x04\x18\x80\x82\x80\x02\x22\x09\x08\x09"
      "\x10\x05\x18\x80\x82\x80\x02\x22\x07\x08\x0a\x18\x80\x80\xa0\x02\x22\x09\x08\x0b\x10\x07\x18\x80"
      "\x82\x80\x02\x32\x00\x32\x0c\x69\x6e\x73\x74\x72\x75\x63\x74\x69\x6f\x6e\x73\x32\x05\x63\x6f\x75"
      "\x6e\x74\x32\x07\x2f\x62\x69\x6e\x2f\x73\x68\x32\x08\x2f\x62\x69\x6e\x2f\x61\x70\x70\x32\x05\x2f"
      "\x7a\x65\x72\x6f\x32\x04\x2f\x6f\x6c\x64\x32\x06\x2f\x69\x6e\x6e\x65\x72\x32\x05\x2f\x67\x6f\x6e"
      "\x65\x32\x04\x2f\x6e\x65\x77\x32\x03\x74\x69\x64\x32\x06\x74\x68\x72\x65\x61\x64\x70\x01";
  CHECK_EQ(bytes_of(o.p), std::string(expected, sizeof expected - 1));
}

// proto3 strings are UTF-8: the bytes of a guest's thread name or path that are not are written as U+FFFD, and the rest as they are.
TEST_CASE("test_a_profile_writes_strings_that_are_not_utf8_as_replacement_characters") {
  Owned o(1 << 20);
  REQUIRE_EQ(armu_profile_sample_type(o.p, "instructions", "count"), ARMU_OK);
  REQUIRE_EQ(armu_profile_mapping(o.p, 0x400000, 0x410000, 0, "/bin/\xc3(x\xe2\x82", NULL, 0), ARMU_OK);
  REQUIRE_EQ(add_in(o.p, 0, {0x400100}, 1, "\xff" "ab\xc3\xa9"), ARMU_OK);
  constexpr char expected[] =
      "\x0a\x04\x08\x01\x10\x02\x12\x12\x0a\x01\x01\x12\x01\x01\x1a\x04\x08\x05\x18\x01\x1a\x04\x08\x06"
      "\x10\x04\x1a\x0e\x08\x01\x10\x80\x80\x80\x02\x18\x80\x80\x84\x02\x28\x03\x22\x09\x08\x01\x10\x01"
      "\x18\x80\x82\x80\x02\x32\x00\x32\x0c\x69\x6e\x73\x74\x72\x75\x63\x74\x69\x6f\x6e\x73\x32\x05\x63"
      "\x6f\x75\x6e\x74\x32\x0d\x2f\x62\x69\x6e\x2f\xef\xbf\xbd\x28\x78\xef\xbf\xbd\x32\x07\xef\xbf\xbd"
      "\x61\x62\xc3\xa9\x32\x03\x74\x69\x64\x32\x06\x74\x68\x72\x65\x61\x64\x70\x01";
  CHECK_EQ(bytes_of(o.p), std::string(expected, sizeof expected - 1));
}

TEST_CASE("test_a_return_address_of_zero_is_a_location_at_zero") {
  Owned o(1 << 20);
  REQUIRE_EQ(armu_profile_sample_type(o.p, "instructions", "count"), ARMU_OK);
  REQUIRE_EQ(add_in(o.p, 0, {0x10, 0}, 1), ARMU_OK);
  constexpr char expected[] =
      "\x0a\x04\x08\x01\x10\x02\x12\x0d\x0a\x02\x01\x02\x12\x01\x01\x1a\x04\x08\x03\x18\x01\x22\x04\x08"
      "\x01\x18\x10\x22\x02\x08\x02\x32\x00\x32\x0c\x69\x6e\x73\x74\x72\x75\x63\x74\x69\x6f\x6e\x73\x32"
      "\x05\x63\x6f\x75\x6e\x74\x32\x03\x74\x69\x64\x32\x06\x74\x68\x72\x65\x61\x64\x70\x01";
  CHECK_EQ(bytes_of(o.p), std::string(expected, sizeof expected - 1));
}

TEST_CASE("test_a_cleared_profile_keeps_its_types_and_period_only") {
  Owned o(64 << 10);
  REQUIRE_EQ(armu_profile_sample_type(o.p, "instructions", "count"), ARMU_OK);
  REQUIRE_EQ(armu_profile_sample_type(o.p, "cpu", "nanoseconds"), ARMU_OK);
  REQUIRE_EQ(armu_profile_period(o.p, 1, 77), ARMU_OK);
  const auto empty_size = bytes_of(o.p).size();
  REQUIRE_EQ(armu_profile_mapping(o.p, 0x400000, 0x410000, 0, "/a", NULL, 0), ARMU_OK);
  for (uint64_t i = 0; i < 20000; i++) add(o.p, {0x1000 + 4 * i}, {1, 1}, 1);
  REQUIRE_GT(armu_profile_dropped(o.p), 0u);
  REQUIRE_EQ(armu_profile_clear(o.p), ARMU_OK);
  CHECK_EQ(armu_profile_clear(NULL), ARMU_ERR_ARG);
  CHECK_EQ(armu_profile_dropped(o.p), 0u);
  CHECK_EQ(bytes_of(o.p).size(), empty_size);
  REQUIRE_EQ(add(o.p, {0x400010}, {5, 6}, 3), ARMU_OK);
  CHECK_GT(bytes_of(o.p).size(), empty_size);
}

TEST_CASE("test_a_profile_refuses_what_it_cannot_hold_by_name") {
  Owned o(1 << 20);
  CHECK_EQ(add(o.p, {1}, {}, 1), ARMU_ERR_ARG);
  CHECK_EQ(armu_profile_sample_type(o.p, "", "count"), ARMU_ERR_ARG);
  CHECK_EQ(armu_profile_sample_type(o.p, "x", NULL), ARMU_ERR_ARG);
  CHECK_EQ(armu_profile_sample_type(NULL, "x", "y"), ARMU_ERR_ARG);
  REQUIRE_EQ(armu_profile_sample_type(o.p, "samples", "count"), ARMU_OK);
  CHECK_EQ(armu_profile_period(o.p, 1, 10), ARMU_ERR_ARG);
  CHECK_EQ(armu_profile_period(o.p, 0, -1), ARMU_ERR_ARG);
  CHECK_EQ(add(o.p, {1}, {1, 2}, 1), ARMU_ERR_ARG);
  CHECK_EQ(add(o.p, {1}, {1}, 1, nullptr, "", ""), ARMU_ERR_ARG);
  CHECK_EQ(add(o.p, {1}, {1}, 1, nullptr, "key", nullptr), ARMU_ERR_ARG);
  CHECK_EQ(add(o.p, {1}, {1}, 1, nullptr, nullptr, "text"), ARMU_ERR_ARG);
  CHECK_EQ(add(o.p, std::vector<uint64_t>(1025, 4), {1}, 1), ARMU_ERR_ARG);
  armu_profile_sample s = {};
  int64_t one = 1;
  s.values = &one;
  s.value_count = 1;
  s.reserved[0] = 1;
  CHECK_EQ(armu_profile_add(o.p, &s), ARMU_ERR_ARG);
  s.reserved[0] = 0;
  CHECK_EQ(armu_profile_add(o.p, &s), ARMU_OK);
  CHECK_EQ(armu_profile_sample_type(o.p, "late", "count"), ARMU_ERR_STATE);
  CHECK_EQ(armu_profile_mapping(o.p, 10, 10, 0, "x", NULL, 0), ARMU_ERR_ARG);
  CHECK_EQ(armu_profile_mapping(o.p, 0, 10, 0, "x", NULL, 1), ARMU_ERR_ARG);
  const std::string long_name(4097, 'a');
  CHECK_EQ(armu_profile_mapping(o.p, 0, 10, 0, long_name.c_str(), NULL, 0), ARMU_ERR_ARG);
  CHECK_EQ(armu_profile_write(o.p, NULL, NULL, NULL), ARMU_ERR_ARG);
  CHECK_EQ(armu_profile_write(o.p, [](void *, const void *, size_t) -> int32_t { return -5; }, NULL, NULL), -5);
  CHECK_EQ(armu_profile_dropped(NULL), 0u);
}

TEST_CASE("test_a_profile_at_its_limit_drops_samples_and_says_so") {
  Owned o(64 << 10);
  REQUIRE_EQ(armu_profile_sample_type(o.p, "samples", "count"), ARMU_OK);
  uint64_t dropped = 0;
  for (uint64_t i = 0; i < 20000; i++) dropped += add(o.p, {0x1000 + 4 * i, 0x9000}, {1}, 1) == ARMU_ERR_NOMEM;
  CHECK_GT(dropped, 0u);
  CHECK_LT(dropped, 20000u);
  CHECK_EQ(armu_profile_dropped(o.p), dropped);
  CHECK_EQ(add(o.p, {0x1000, 0x9000}, {1}, 1), ARMU_OK);
  CHECK_GT(bytes_of(o.p).size(), 0u);
  CHECK_EQ(armu_profile_dropped(o.p), dropped);
  uint64_t more = 0;
  for (uint64_t i = 0; i < 1000; i++) more += add(o.p, {0x7777000 + 4 * i, 0x9000}, {1}, 1) == ARMU_ERR_NOMEM;
  REQUIRE_GT(more, 0u);
  CHECK_EQ(armu_profile_dropped(o.p), dropped + more);
}

TEST_CASE("test_a_run_without_a_profile_period_has_no_profile") {
  Proc g;
  Guest c;
  c.finish();
  g.start(c);
  g.run();
  const auto discard = [](void *, const void *, size_t) -> int32_t { return ARMU_OK; };
  CHECK_EQ(armu_linux_profile_write(g.p, discard, NULL, NULL), ARMU_ERR_STATE);
  CHECK_EQ(armu_linux_profile_write(g.p, NULL, NULL, NULL), ARMU_ERR_ARG);
  CHECK_EQ(armu_linux_profile_write(NULL, discard, NULL, NULL), ARMU_ERR_ARG);
}

TEST_CASE("test_linux_new_checks_the_profile_period_and_profile_limit") {
  Fake host;
  armu_host table = kTable;
  table.user = &host;
  armu_linux_config cfg = config_for(&table);
  cfg.profile_period = (uint64_t) INT64_MAX + 1;
  armu_linux *p = nullptr;
  CHECK_EQ(armu_linux_new(&cfg, &p), ARMU_ERR_ARG);
  cfg.profile_period = 1;
  cfg.profile_limit = 64;
  CHECK_EQ(armu_linux_new(&cfg, &p), ARMU_ERR_ARG);
  cfg.profile_limit = 863;
  CHECK_EQ(armu_linux_new(&cfg, &p), ARMU_ERR_ARG);
#if SIZE_MAX < UINT64_MAX
  cfg.profile_limit = (uint64_t) SIZE_MAX + 1;
  CHECK_EQ(armu_linux_new(&cfg, &p), ARMU_ERR_ARG);
#endif
  cfg.profile_limit = 864;
  REQUIRE_EQ(armu_linux_new(&cfg, &p), ARMU_OK);
  armu_linux_free(p);
}

TEST_CASE("test_linux_profile_sink_finds_the_run_busy") {
  Proc g;
  armu_linux_config cfg = config_for(&g.table);
  cfg.profile_period = 1;
  REQUIRE_EQ(armu_linux_new(&cfg, &g.p), ARMU_OK);
  const auto sink = [](void *user, const void *, size_t) -> int32_t {
    auto *p = static_cast<armu_linux *>(user);
    armu_linux_outcome outcome = {};
    CHECK_EQ(armu_linux_profile_clear(p), ARMU_ERR_BUSY);
    CHECK_EQ(armu_linux_profile_write(p, [](void *, const void *, size_t) -> int32_t { return 0; }, nullptr, nullptr), ARMU_ERR_BUSY);
    CHECK_EQ(armu_linux_step(p, 1, &outcome), ARMU_ERR_BUSY);
    return -5;
  };
  CHECK_EQ(armu_linux_profile_write(g.p, sink, g.p, nullptr), -5);
  CHECK_EQ(armu_linux_profile_clear(g.p), ARMU_OK);
}
