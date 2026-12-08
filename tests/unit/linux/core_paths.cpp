// The paths a core file names, on a host that serves any path as a real file system does (Fake::any_path): a path that is not normalized is refused
// or left unused by the layer itself, and never reaches the host; a link and the identity of a file are what such a host says of them. A host of the
// tests that knows only a few paths, or says less than a real one, would refuse first, and a test on it would pass without the check of the layer.
#include "core_cases.h"

using namespace core_start;

namespace {

// A path as the host contract has it (host.h, "Paths"): absolute, and no empty, "." or ".." component.
bool normalized(const std::string &p) {
  if (p == "/") return true;
  if (p.empty() || p[0] != '/') return false;
  size_t at = 1;
  while (at <= p.size()) {
    const size_t end = std::min(p.find('/', at), p.size());
    const std::string c = p.substr(at, end - at);
    if (c.empty() || c == "." || c == "..") return false;
    at = end + 1;
  }
  return true;
}

// The paths the host was asked about that are not normalized.
std::vector<std::string> unnormalized_asked(const Proc &g) {
  std::vector<std::string> out;
  for (const std::string &p : g.host.asked)
    if (!normalized(p)) out.push_back(p);
  return out;
}

// A run on a host that serves any path.
struct AnyRun : Run {
  AnyRun() { g.host.any_path = true; }
};

// Each a way to name /f, /d or /g that is not normalized.
std::vector<std::string> unnormalized(const std::string &p) {
  const std::string dir = p.substr(0, p.rfind('/')), name = p.substr(p.rfind('/') + 1);
  return {"/d/.." + p, dir + "/." + "/" + name, "/" + p, p + "/", p + "/.", name, "/d/../d/.." + p};
}

// The descriptor with the path of the nth record of files changed.
Bytes with_file_path(const Bytes &d, size_t nth, const std::string &path) {
  const Bytes p = payload_of(d, kTagFile, nth);
  const size_t len = core_reader::le(p, 76, 4);
  Bytes q(p.begin(), p.begin() + 88);
  q.insert(q.end(), path.begin(), path.end());
  q.insert(q.end(), p.begin() + 88 + len, p.end());
  put_le(q, 76, path.size(), 4);
  return with_record(d, kTagFile, nth, q);
}

// The core with the mapping of NT_FILE at mapped named path.
Bytes with_mapping_named(const Bytes &core, uint64_t mapped, const std::string &path) {
  return with_note_of(core, "CORE", kNtFile, [&](Bytes &b) {
    const uint64_t n = core_reader::le(b, 0, 8);
    std::vector<std::string> names;
    size_t at = 16 + 24 * n;
    for (uint64_t i = 0; i < n; i++) {
      const size_t end = std::find(b.begin() + at, b.end(), 0) - b.begin();
      names.emplace_back(b.begin() + at, b.begin() + end);
      at = end + 1;
    }
    for (uint64_t i = 0; i < n; i++)
      if (core_reader::le(b, 16 + 24 * i, 8) == mapped) names[i] = path;
    b.resize(16 + 24 * n);
    for (const std::string &name : names) { b.insert(b.end(), name.begin(), name.end()); b.push_back(0); }
  });
}

}  // namespace

// The sanity of the host: it serves a path that is not normalized as the file it names, so that only the layer can refuse it.
TEST_CASE("test_the_host_that_serves_any_path_serves_a_path_that_is_not_normalized") {
  AnyRun s;
  armu_host_stat st = {};
  CHECK_EQ(s.g.table.stat(&s.g.host, "/d/../f", 7, 0, &st), 0);
  CHECK_EQ(st.size, 8u);
  CHECK_EQ(s.g.host.asked, std::vector<std::string>{"/d/../f"});
}

// A file of the note ARMUSER named by a path that is not normalized: the start refuses it by its path, and does not ask the host about it.
TEST_CASE("test_a_file_of_the_note_named_by_a_path_that_is_not_normalized_is_refused_before_the_host_sees_it") {
  const Bytes core = rich_core();
  const Bytes d = note_desc(core, "ARMUSER", kArmuserType);
  const size_t host = (size_t) file_of_kind(d, 2);
  {
    AnyRun s;
    REQUIRE_MESSAGE(s.start(with_note(core, [&](Bytes &x) { x = with_file_path(x, host, "/f"); })) == ARMU_OK, s.message());
  }
  for (const std::string &path : unnormalized("/f")) {
    CAPTURE(path);
    AnyRun s;
    CHECK_EQ(s.start(with_note(core, [&](Bytes &x) { x = with_file_path(x, host, path); })), ARMU_ERR_FORMAT);
    CHECK_NE(s.message().find("not normalized"), std::string::npos);
    CHECK_EQ(unnormalized_asked(s.g), std::vector<std::string>{});
  }
}

// The working directory of the note named by a path that is not normalized: refused by its path, though chdir of it would reach /d.
TEST_CASE("test_a_working_directory_of_the_note_that_is_not_normalized_is_refused_before_the_host_sees_it") {
  const Bytes core = rich_core();
  for (const std::string &path : unnormalized("/d")) {
    CAPTURE(path);
    AnyRun s;
    CHECK_EQ(s.start(with_note(core, [&](Bytes &x) { x = with_record(x, kTagCwd, 0, Bytes(path.begin(), path.end())); })), ARMU_ERR_FORMAT);
    CHECK_NE(s.message().find("no normalized absolute path"), std::string::npos);
    CHECK_EQ(unnormalized_asked(s.g), std::vector<std::string>{});
  }
}

// A mapping of NT_FILE named by a path that is not normalized: the start does not take its pages from the host, and does not ask the host about it.
// The page the program touches then has no file to come from, and the run stops.
TEST_CASE("test_a_foreign_core_mapping_a_path_that_is_not_normalized_takes_no_page_from_the_host") {
  uint64_t mapped = 0;
  const Bytes core = foreign_core_of_two_pages(&mapped);
  const auto named = [&](const std::string &path) { return with_mapping_named(core, mapped, path); };
  {
    AnyRun s;
    REQUIRE_MESSAGE(s.start(named("/g")) == ARMU_OK, s.message());
    resume(s.g);
    s.g.run();
    CHECK_EQ(s.g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(s.g.status, 'g');
  }
  for (const std::string &path : unnormalized("/g")) {
    CAPTURE(path);
    AnyRun s;
    REQUIRE_MESSAGE(s.start(named(path)) == ARMU_OK, s.message());
    CHECK_EQ(unnormalized_asked(s.g), std::vector<std::string>{});
    resume(s.g);
    s.g.run();
    CHECK_NE(s.g.status, 'g');
    CHECK_EQ(unnormalized_asked(s.g), std::vector<std::string>{});
  }
}

// A file of the note named by a link, on a host whose open follows it: the file is the target, unless the open does not follow links, which the
// link then refuses.
TEST_CASE("test_a_file_of_the_note_named_by_a_link_is_its_target_unless_its_open_does_not_follow_it") {
  const Bytes core = rich_core();
  const Bytes d = note_desc(core, "ARMUSER", kArmuserType);
  const size_t host = (size_t) file_of_kind(d, 2);
  const auto at_link = [&](uint32_t hflags) {
    return with_note(core, [&](Bytes &x) {
      x = with_file_path(x, host, "/l");
      Bytes p = payload_of(x, kTagFile, host);
      put_le(p, 8, hflags, 4);
      x = with_record(x, kTagFile, host, p);
    });
  };
  {
    AnyRun s;
    s.g.host.add("/l", false, "/f");
    s.g.host.files["/l"].link = true;
    CHECK_MESSAGE(s.start(at_link(0)) == ARMU_OK, s.message());
  }
  AnyRun s;
  s.g.host.add("/l", false, "/f");
  s.g.host.files["/l"].link = true;
  CHECK_EQ(s.start(at_link(ARMU_HOST_O_NOFOLLOW)), ARMU_ERR_FORMAT);
  CHECK_NE(s.message().find("does not reach"), std::string::npos);
}

// A mapping of NT_FILE whose path is no regular file: a directory gives the left-out pages no file, and the run reads them as zeros; a path that
// stat finds a regular file and whose open reaches another kind of file (the host of these tests opens a link itself) gives pages the run cannot
// read, and the run stops when it touches them.
TEST_CASE("test_a_foreign_core_mapping_no_regular_file_takes_no_page_from_it") {
  uint64_t mapped = 0;
  const Bytes core = foreign_core_of_two_pages(&mapped);
  {
    Run s;
    REQUIRE_MESSAGE(s.start(with_mapping_named(core, mapped, "/d")) == ARMU_OK, s.message());
    resume(s.g);
    s.g.run();
    CHECK_EQ(s.g.result, ARMU_LINUX_EXIT);
    CHECK_EQ(s.g.status, 0);
  }
  Run s;
  s.g.host.add("/l", false, "/g");
  s.g.host.files["/l"].link = true;
  REQUIRE_MESSAGE(s.start(with_mapping_named(core, mapped, "/l")) == ARMU_OK, s.message());
  resume(s.g);
  s.g.run();
  CHECK_EQ(s.g.result, ARMU_LINUX_STOP);
  CHECK_EQ(s.g.out.reason, (uint32_t) ARMU_STOP_HOST);
}

// A file of the note the host does not open at the start, on a host whose stat reports identities: the start takes no identity from stat, which
// host.h does not ask of a host, so the file has none until an open proves it. The core of the started run says so.
TEST_CASE("test_a_file_of_the_note_the_host_does_not_open_has_no_identity_whatever_stat_reports") {
  const Bytes core = rich_core();
  AnyRun s;
  s.g.host.broken_open = "/f";
  s.g.host.broken_error = -ARMU_ERRNO_EIO;
  armu_host_stat st = {};
  REQUIRE_EQ(s.g.table.stat(&s.g.host, "/f", 2, 0, &st), 0);
  REQUIRE_NE(st.file_identity, 0u);
  { const int32_t r = s.start(core); REQUIRE_MESSAGE(r == ARMU_OK, s.message()); }
  const Bytes d = note_desc(core_of(s.g), "ARMUSER", kArmuserType);
  const Bytes f = payload_of(d, kTagFile, (size_t) file_of_kind(d, 2));
  REQUIRE_EQ(std::string(f.begin() + 88, f.begin() + 88 + core_reader::le(f, 76, 4)), "/f");
  CHECK_EQ(core_reader::le(f, 32, 8), 0u);
}
