/* Run under the Linux layer with the C library's own dynamic linker: prints where that linker put each object, the offsets of the thread-local
   variables from the thread pointer, the order the initialisers ran in and some symbol addresses, then waits on standard input so that the test can
   read the relocated memory. */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <link.h>
#include <stdint.h>
#include <stdio.h>
#include <unistd.h>
#include "so.h"

int main_add(int x, int y) { return x + y; }
__thread int main_tls = 3;

static int object(struct dl_phdr_info *info, size_t size, void *user) {
  (void) size;
  (void) user;
  printf("base %s %lx\n", info->dlpi_name, (unsigned long) info->dlpi_addr);
  return 0;
}

static void tls(const char *name, void *address) {
  printf("tls %s %ld\n", name, (long) ((uintptr_t) address - (uintptr_t) __builtin_thread_pointer()));
}

static void symbol(const char *name) { printf("sym %s %lx\n", name, (unsigned long) (uintptr_t) dlsym(RTLD_DEFAULT, name)); }

int main(void) {
  dl_iterate_phdr(object, 0);
  tls("main_tls", &main_tls);
  tls("a_tls", a_tls_general());
  tls("b_tls", a_tls_general_b());
  tls("b_tls", b_tls_address());
  tls("a_tls_static", a_tls_local());
  tls("a_tls_ie", a_tls_initial());
  tls("a_tls_bss", a_tls_zero());
  tls("a_tls_big", a_tls_aligned());
  tls("a_tls_ptr", a_tls_pointer());
  static const char *const names[] = { "a_value", "a_table", "a_call", "b_value", "b_twice", "so_note", "cx_catch", "cx_throw", "main_add", "_ZTI3Err", "a_missing" };
  for (unsigned i = 0; i < sizeof names / sizeof names[0]; i++) symbol(names[i]);
  printf("call %d %d %d %d %d\n", a_call(0, 1), a_call(1, 5), a_call(2, 1), a_has_missing(), a_calls_main(1));
  printf("catch %d\n", cx_catch(41));
  printf("log");
  for (int i = 0; i < so_log_n; i++) printf(" %d", so_log[i]);
  printf("\nready\n");
  fflush(stdout);
  char c;
  return (int) read(0, &c, 1);
}
