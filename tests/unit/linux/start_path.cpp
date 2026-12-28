// Tests of how a run starts: the working directory and the supplementary groups of armu_linux_config, and armu_linux_exec_path (include/armuser/linux.h).
#include "../linux_fixture.h"
#include "dynamic.h"

namespace {

constexpr uint64_t kOut = kBuf, kList = kBuf + 0x200;

// Writes its working directory and its groups to standard output.
Guest where() {
  Guest c;
  c.sys(NR_getcwd, {kOut, 64}, 19).sys(NR_getgroups, {8, kList}, 20).sys(NR_exit_group, {0});
  return c;
}

// A run of this host with a configuration that edit changes.
struct Configured {
  Proc g;
  explicit Configured(const std::function<void(armu_linux_config &)> &edit, int32_t want = ARMU_OK) {
    armu_linux_config cfg = config_for(&g.table);
    edit(cfg);
    CHECK_EQ(armu_linux_new(&cfg, &g.p), want);
  }
  int32_t exec(const char *path, std::initializer_list<const char *> args = {"guest"}) {
    std::vector<const char *> argv(args);
    argv.push_back(nullptr);
    const char *envp[] = {nullptr};
    return armu_linux_exec_path(g.p, path, argv.data(), envp);
  }
  std::string message() const { return armu_linux_message(g.p); }
};

void add_dir(Proc &g, const std::string &path) { g.host.add(path, true, ""); }

TEST_CASE("test_a_run_starts_in_the_working_directory_and_the_groups_of_its_configuration") {
  const uint32_t groups[] = {44, 7, 44};
  Configured s([&](armu_linux_config &c) { c.cwd = "/w"; c.groups = groups; c.groups_len = 3; });
  add_dir(s.g, "/w");
  add_program(s.g, "/bin/where", elf_of(where().code));
  REQUIRE_MESSAGE(s.exec("/bin/where") == ARMU_OK, s.message());
  s.g.run();
  REQUIRE_EQ(s.g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(s.g.x(19), 3);
  CHECK_EQ(s.g.get32(kOut) & 0xffffff, 0x00772fu);   // "/w"
  REQUIRE_EQ(s.g.x(20), 3);
  CHECK_EQ(s.g.get32(kList), 7u);
  CHECK_EQ(s.g.get32(kList + 4), 44u);
  CHECK_EQ(s.g.get32(kList + 8), 44u);
}

TEST_CASE("test_a_configuration_with_a_relative_directory_or_without_its_groups_is_refused") {
  Configured([](armu_linux_config &c) { c.cwd = "w"; }, ARMU_ERR_ARG);
  Configured([](armu_linux_config &c) { c.groups_len = 1; }, ARMU_ERR_ARG);
  const uint32_t one = 1;
  Configured([&](armu_linux_config &c) { c.groups = &one; c.groups_len = 65537; }, ARMU_ERR_ARG);
  const uint32_t none[] = {7, UINT32_MAX};
  Configured([&](armu_linux_config &c) { c.groups = none; c.groups_len = 2; }, ARMU_ERR_ARG);
  Configured([](armu_linux_config &c) { c.reserved3 = 1; }, ARMU_ERR_ARG);
}

TEST_CASE("test_a_start_in_a_directory_that_cannot_be_used_is_refused_by_its_name") {
  Configured s([](armu_linux_config &c) { c.cwd = "/gone"; });
  add_program(s.g, "/bin/where", elf_of(where().code));
  CHECK_EQ(s.exec("/bin/where"), ARMU_ERR_HOST);
  CHECK_EQ(s.message(), "the working directory /gone cannot be used: errno 2");
}

TEST_CASE("test_a_script_named_by_path_runs_its_interpreter") {
  Configured s([](armu_linux_config &c) { c.cwd = "/w"; });
  add_dir(s.g, "/w");
  add_program(s.g, "/bin/tracer", elf_of(tracer().code));
  s.g.host.add("/w/script", false, "#!/bin/tracer\n");
  s.g.host.files["/w/script"].exec = true;
  REQUIRE_MESSAGE(s.exec("script") == ARMU_OK, s.message());
  s.g.run();
  REQUIRE_EQ(s.g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(s.g.host.out, "/b");   // argv[0] is the interpreter the line names
}

TEST_CASE("test_a_path_that_cannot_be_run_is_refused_by_its_name") {
  Configured s([](armu_linux_config &) {});
  CHECK_EQ(s.exec("/bin/none"), ARMU_ERR_HOST);
  CHECK_EQ(s.message(), "/bin/none cannot be run: errno 2");
  s.g.host.add("/bin/data", false, "#!/bin/none\n");
  CHECK_EQ(s.exec("/bin/data"), ARMU_ERR_HOST);
  CHECK_EQ(s.message(), "/bin/data cannot be run: errno 13");
  s.g.host.files["/bin/data"].exec = true;
  CHECK_EQ(s.exec("/bin/data"), ARMU_ERR_HOST);
  CHECK_EQ(s.message(), "/bin/none cannot be run: errno 2");
  s.g.host.files["/bin/data"].data = "text\n";
  CHECK_EQ(s.exec("/bin/data"), ARMU_ERR_FORMAT);
  CHECK_EQ(armu_linux_exec_path(s.g.p, nullptr, nullptr, nullptr), ARMU_ERR_ARG);
}

TEST_CASE("test_a_start_by_path_asks_for_contents_that_are_not_at_hand_and_goes_on_once_they_are") {
  Configured s([](armu_linux_config &) {});
  add_program(s.g, "/bin/where", elf_of(where().code));
  s.g.host.late.insert("/bin/where");
  REQUIRE_EQ(s.exec("/bin/where"), ARMU_LINUX_FETCH);
  size_t total = 0;
  armu_fetch_request want = {};
  REQUIRE_EQ(armu_linux_fetch_requests(s.g.p, 0, &want, 1, &total), ARMU_OK);
  CHECK_EQ(total, 1u);
  CHECK_EQ(want.kind, (uint32_t) ARMU_FETCH_FILE);
  s.g.host.late.clear();
  REQUIRE_MESSAGE(s.exec("/bin/where") == ARMU_OK, s.message());
  s.g.run();
  CHECK_EQ(s.g.result, ARMU_LINUX_EXIT);
}

}  // namespace
