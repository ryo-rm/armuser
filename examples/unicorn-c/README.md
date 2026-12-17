# Unicorn-compatible C API

`port.c` maps guest code, registers an instruction hook and runs the code with armuser's Unicorn-compatible library. It prints the instruction trace, final register value and an unmapped-memory error.
After [setting up the native toolchain](../../CONTRIBUTING.md#set-up-a-checkout), run these commands from the repository root.

```sh
mise exec -- cmake --preset native
mise exec -- ctest --preset native -R '^example_unicorn_port$' --no-tests=error
```

The Unicorn-compatible C API (`include/armuser/compat/unicorn.h`, `libarmuser_unicorn_compat.a`, target `armuser::unicorn_compat`) is built on the core API. Unicorn's own arm64 unit tests run against it, all but `test_arm64_mmu` (EL1 and translation tables); `port.c` is a port.
