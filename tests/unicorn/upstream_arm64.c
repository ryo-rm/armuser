/* Runs the upstream Unicorn arm64 unit tests (build/ext/unicorn-test_arm64.c, fetched by the fixture unicorn_fetched, never copied into the repository) against the
   compatible API. Each test of the upstream list runs in a child process, so that a crash is the failure of that test only. The program prints one line
   per test and fails if a test in scope fails, if a test named out of scope is not in the upstream list, or if the list is empty. */
#if !__has_include("unicorn-test_arm64.c")
#error "build/ext/unicorn-test_arm64.c is missing: the test fetch_unicorn-test_arm64.c downloads it"
#endif
#define main upstream_main
#include "unicorn-test_arm64.c"
#undef main
#include <sys/wait.h>
#include <unistd.h>

/* The one upstream test left out, as examples/unicorn-c/README.md says: test_arm64_mmu needs EL1 and translation tables. */
static const char *const out_of_scope[] = {"test_arm64_mmu"};
enum { N_OUT_OF_SCOPE = sizeof(out_of_scope) / sizeof(out_of_scope[0]) };

static int passes(char *self, const char *name) {
  fflush(NULL);
  pid_t pid = fork();
  if (pid < 0) return 0;
  if (pid == 0) {
    char no_exec[] = "--no-exec", no_summary[] = "--no-summary", *args[] = {self, no_exec, no_summary, (char *) name, NULL};
    int rc = upstream_main(4, args);
    fflush(NULL);
    _exit(rc);
  }
  int status = 0;
  return waitpid(pid, &status, 0) == pid && WIFEXITED(status) && WEXITSTATUS(status) == 0;
}

int main(int argc, char **argv) {
  (void) argc;
  int in_scope = 0, failed = 0, seen[N_OUT_OF_SCOPE] = {0}, unknown = 0;
  const char *result[256];
  int n = 0;
  for (const struct acutest_test_ *t = acutest_list_; t->func != NULL && n < 256; t++, n++) {
    int k = 0;
    while (k < N_OUT_OF_SCOPE && strcmp(out_of_scope[k], t->name) != 0) k++;
    int ok = passes(argv[0], t->name);
    if (k < N_OUT_OF_SCOPE) {
      seen[k] = 1;
      result[n] = ok ? "out of scope (passes)" : "out of scope";
    } else {
      in_scope++;
      failed += !ok;
      result[n] = ok ? "pass" : "FAIL";
    }
  }
  if (acutest_list_[n].func != NULL) {
    printf("the upstream list has more than 256 tests: raise the size of result\n");
    return 1;
  }
  printf("\nupstream test                                          result\n");
  for (int i = 0; i < n; i++) printf("%-54s %s\n", acutest_list_[i].name, result[i]);
  for (int k = 0; k < N_OUT_OF_SCOPE; k++) {
    if (!seen[k]) {
      printf("%-54s named out of scope but not in the upstream list\n", out_of_scope[k]);
      unknown++;
    }
  }
  printf("%d upstream tests, %d in scope, %d passed, %d failed\n", n, in_scope, in_scope - failed, failed);
  return (in_scope > 0 && failed == 0 && unknown == 0) ? 0 : 1;
}
