#include <dlfcn.h>
#include <stdio.h>

int main(void) {
    void *handle = dlopen("libm.so.6", RTLD_NOW | RTLD_LOCAL);
    if (!handle) return 1;
    double (*fn)(double) = (double (*)(double))dlsym(handle, "sqrt");
    if (!fn) return 2;
    printf("sqrt(49)=%.1f\n", fn(49));
    // Keep the handle for the link-map recording.
    return 0;
}
