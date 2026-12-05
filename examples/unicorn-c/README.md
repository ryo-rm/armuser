# Unicorn-compatible C API

`port.c` maps guest code, registers an instruction hook and runs the code with armuser's Unicorn-compatible library. It prints the instruction trace, final register value and an unmapped-memory error.
After [setting up the native toolchain](../../CONTRIBUTING.md#set-up-a-checkout), run these commands from the repository root.

```sh
mise exec -- cmake --preset native
mise exec -- ctest --preset native -R '^example_unicorn_port$' --no-tests=error
```
