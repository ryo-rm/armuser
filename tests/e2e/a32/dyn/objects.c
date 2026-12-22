#define _GNU_SOURCE
#include <link.h>
#include <stdio.h>
#include <string.h>

// Record the link map on stderr while any dlopen handle is still live.
static int object(struct dl_phdr_info *info, size_t size, void *unused) {
    (void)size;
    (void)unused;
    const char *name = info->dlpi_name;
    if (*name && strcmp(name, "linux-vdso.so.1") && strcmp(name, "linux-gate.so.1"))
        fprintf(stderr, "%s\n", name);
    return 0;
}

__attribute__((destructor)) static void objects(void) {
    dl_iterate_phdr(object, NULL);
}
