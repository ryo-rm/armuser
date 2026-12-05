/* The library that ffi_lib.c depends on (the tests of packages/linux/test/ffi_*.test.ts): the guest's dynamic linker loads it for the other and runs its constructor. */
static int value;
__attribute__((constructor)) static void set(void) { value = 41; }
int dep_value(void) { return value; }
