/* What the stand-in program (stand_in.c) is linked against: a shared object with the name of the guest's C library and the functions the program
   takes from it, each defined as nothing. Only the name and the symbols reach the program; this object is not loaded and not shipped. */
void *dlopen(const char *path, int flags) { (void) path; (void) flags; return 0; }
void *dlsym(void *handle, const char *name) { (void) handle; (void) name; return 0; }
int dlclose(void *handle) { (void) handle; return 0; }
char *dlerror(void) { return 0; }
void *malloc(unsigned long size) { (void) size; return 0; }
void free(void *p) { (void) p; }
int *__errno_location(void) { return 0; }
int __libc_start_main(int (*main)(int, char **, char **), int argc, char **argv, void (*init)(void), void (*fini)(void), void (*rtld_fini)(void)) {
  (void) main; (void) argc; (void) argv; (void) init; (void) fini; (void) rtld_fini;
  return 0;
}
