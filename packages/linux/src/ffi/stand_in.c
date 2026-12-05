/* The stand-in program of @armuser/linux/ffi: the AArch64 Linux program that runs in the guest so that its C library can load shared libraries for an
   embedder (src/ffi.ts). It hands over the functions of the C library that the embedder needs and then waits in a host call, on the thread that the
   embedder runs the functions of the libraries on: everything else (the dependencies of a library, its thread-local storage, its constructors, its
   indirect functions) is the business of the guest's own dynamic linker, reached through dlopen.

   It includes no header and links no object of a C library, so that the binary is a product of this file and the compiler alone and the package can
   ship it: the declarations below are those of POSIX, and the link is against libc_stub.c, which only names the library that has them. The entry
   is written here for the same reason. A C library for another dynamic linker (glibc) needs the same program linked for it. */
extern void *dlopen(const char *path, int flags);
extern void *dlsym(void *handle, const char *name);
extern int dlclose(void *handle);
extern char *dlerror(void);
extern void *malloc(unsigned long size);
extern void free(void *p);
extern int *__errno_location(void);
extern int __libc_start_main(int (*main)(int, char **, char **), int argc, char **argv, void (*init)(void), void (*fini)(void), void (*rtld_fini)(void));

/* The first address of the hostcall region of the run (ARMU_LINUX_HOSTCALL_REGION_LO, linux.h): a call of it ends the step of the embedder, which
   reads the table at x0 and from then on starts functions on this thread. The call returns only if the embedder lets the program end, with the
   status it wrote. */
#define ARMU_FFI_PARK ((long (*)(const void *const *table)) 0x800000000000ul)

static int serve(int argc, char **argv, char **envp) {
  (void) argc; (void) argv; (void) envp;
  /* The order is the one src/ffi.ts reads. The last entry is the address of errno of this thread, which is where a call leaves it. */
  const void *const table[7] = { (const void *) dlopen, (const void *) dlsym, (const void *) dlclose, (const void *) dlerror, (const void *) malloc, (const void *) free, __errno_location() };
  return (int) ARMU_FFI_PARK(table);
}

/* sp is as the kernel left it for the dynamic linker: argc, then argv. x0 is the function the dynamic linker wants called at exit, where it has one. */
void armu_ffi_start(long *sp, void (*rtld_fini)(void)) {
  __libc_start_main(serve, (int) sp[0], (char **) (sp + 1), 0, 0, rtld_fini);
}
__asm__(".text\n.globl _start\n.type _start,%function\n_start:\n  mov x29, #0\n  mov x30, #0\n  mov x1, x0\n  mov x0, sp\n  b armu_ffi_start\n");
