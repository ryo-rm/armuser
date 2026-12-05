/* What the test libraries of this directory share. liba.so needs libb.so, libcxa.so needs libcxb.so and libb.so, and the program main links all four.
   Every initialiser and finaliser calls so_note with a number of its own, so that the order they ran in can be read from so_log. */
#ifndef ARMUSER_TESTS_SO_H
#define ARMUSER_TESTS_SO_H
#ifdef __cplusplus
extern "C" {
#endif

/* libb.so */
extern int so_log[64], so_log_n;
void so_note(int id);
extern int b_value;
int b_twice(int x);
extern __thread int b_tls;
int *b_tls_address(void);

/* liba.so */
extern int a_value;
extern int *a_pointer, *a_pointer_b;
extern int (*a_table[4])(int);
int a_call(int i, int x);
int a_has_missing(void);
int a_calls_main(int x);
int *a_tls_general(void), *a_tls_general_b(void), *a_tls_local(void), *a_tls_initial(void), *a_tls_zero(void), **a_tls_pointer(void);
char *a_tls_aligned(void);

/* libcxa.so and libcxb.so */
int cx_catch(int x);
void cx_throw(int x);

/* The program supplies this one: a library imports a function that only the first object of the set defines. */
int main_add(int x, int y);

#ifdef __cplusplus
}
#endif
#endif
