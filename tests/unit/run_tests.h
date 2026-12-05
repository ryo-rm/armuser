// What the main of every unit test program returns: doctest's result, and a failure when the run ran no test case or checked no assertion.
// doctest passes such a run, and CTest runs each test case as an entry of its own (--test-case=NAME) from a list it reads before it rebuilds
// the programs: an entry of a test case that was renamed or removed would pass without running anything. Include it in one file of a program,
// the one that defines DOCTEST_CONFIG_IMPLEMENT.
#pragma once
#include <stdio.h>
#include <doctest/doctest.h>

namespace run_tests_detail {

inline bool g_ended;
inline doctest::TestRunStats g_stats;

// A listener: doctest calls it besides the reporter the command line chose.
struct Counts : doctest::IReporter {
  explicit Counts(const doctest::ContextOptions &) {}
  void report_query(const doctest::QueryData &) override {}
  void test_run_start() override {}
  void test_run_end(const doctest::TestRunStats &stats) override {
    g_ended = true;
    g_stats = stats;
  }
  void test_case_start(const doctest::TestCaseData &) override {}
  void test_case_reenter(const doctest::TestCaseData &) override {}
  void test_case_end(const doctest::CurrentTestCaseStats &) override {}
  void test_case_exception(const doctest::TestCaseException &) override {}
  void subcase_start(const doctest::SubcaseSignature &) override {}
  void subcase_end() override {}
  void log_assert(const doctest::AssertData &) override {}
  void log_message(const doctest::MessageData &) override {}
  void test_case_skipped(const doctest::TestCaseData &) override {}
};

}  // namespace run_tests_detail

REGISTER_LISTENER("counts", 1, run_tests_detail::Counts);

inline int run_tests(doctest::Context &context) {
  const int result = context.run();
  // A query (--list-test-cases, which the discovery of the CTest entries runs, --help, --count) or --no-run runs no test case by design.
  if (result != 0 || context.shouldExit() || !run_tests_detail::g_ended) return result;
  if (run_tests_detail::g_stats.numTestCasesPassingFilters == 0) {
    fprintf(stderr, "no test case matches the filters\n");
    return 1;
  }
  if (run_tests_detail::g_stats.numAsserts == 0) {
    fprintf(stderr, "the test cases that ran checked no assertion\n");
    return 1;
  }
  return result;
}
