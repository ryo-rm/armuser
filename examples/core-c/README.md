# AArch64 from C

`call_function.c` calls guest code and handles a memory fault and a host call. `trace.c` traces basic blocks, and `load_so.c` calls functions in a guest shared library.
After [setting up the native toolchain](../../CONTRIBUTING.md#set-up-a-checkout), run these commands from the repository root. CTest builds the examples and compares their output with the adjacent `.expected` files.

```sh
mise exec -- cmake --preset native
mise exec -- ctest --preset native -R '^example_(call_function|trace|load_so)$' --no-tests=error
```
