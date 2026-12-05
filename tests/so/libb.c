#include "so.h"

int so_log[64], so_log_n;
void so_note(int id) {
  if (so_log_n < 64) so_log[so_log_n++] = id;
}

int b_value = 42;
int b_twice(int x) { return 2 * x; }
__thread int b_tls = 9;
int *b_tls_address(void) { return &b_tls; }

/* The initialiser reads a thread-local variable: the compiler cannot run it at build time and fold its effect into the data, and the thread
   pointer and the initial image must be in place before it runs. */
__attribute__((constructor)) static void b_init(void) { so_note(20 + (b_tls != 9)); }
__attribute__((destructor)) static void b_fini(void) { so_note(29); }
