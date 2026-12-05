#include "so.h"

/* Data relocations: a pointer into this object, a pointer to a symbol of another object, and a table of functions of both. */
int a_value = 7;
int *a_pointer = &a_value;
int *a_pointer_b = &b_value;
static int a_plus_one(int x) { return x + 1; }
int a_exported(int x) { return x + a_value; }
int (*a_table[4])(int) = { a_plus_one, b_twice, a_exported, 0 };
int a_call(int i, int x) { return a_table[i & 3](x); }

/* A weak symbol nobody defines is null. */
extern int a_missing(void) __attribute__((weak));
int a_has_missing(void) { return a_missing != 0; }

int a_calls_main(int x) { return main_add(x, b_value); }

/* Thread-local variables, one per access model a shared object can have: general dynamic for a variable of this object and for one of libb.so,
   local dynamic for a variable no other object sees, initial exec by request. .tbss, an alignment larger than a word, and an initial image that is
   itself relocated are here too. */
__thread int a_tls = 5;
static __thread int a_tls_static = 6;
__thread int a_tls_ie __attribute__((tls_model("initial-exec"))) = 8;
__thread int a_tls_bss;
__thread _Alignas(64) char a_tls_big[64] = "aligned";
__thread int *a_tls_ptr = &a_value;
int *a_tls_general(void) { return &a_tls; }
int *a_tls_general_b(void) { return &b_tls; }
int *a_tls_local(void) { return &a_tls_static; }
int *a_tls_initial(void) { return &a_tls_ie; }
int *a_tls_zero(void) { return &a_tls_bss; }
char *a_tls_aligned(void) { return a_tls_big; }
int **a_tls_pointer(void) { return &a_tls_ptr; }

/* Two initialisers, which run in the order of their entries in DT_INIT_ARRAY (the linker puts the lower priority number first). They read a
   thread-local variable, as the one of libb.so does. */
__attribute__((constructor(101))) static void a_init(void) { so_note(10 + (a_tls != 5)); }
__attribute__((constructor(102))) static void a_init_second(void) { so_note(12 + (a_tls != 5)); }
__attribute__((destructor)) static void a_fini(void) { so_note(19); }
