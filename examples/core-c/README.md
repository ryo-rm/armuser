# AArch64 from C

`call_function.c` calls guest code and handles a memory fault and a host call. `trace.c` traces basic blocks, and `load_so.c` calls functions in a guest shared library.
After [setting up the native toolchain](../../CONTRIBUTING.md#set-up-a-checkout), run these commands from the repository root. CTest builds the examples and compares their output with the adjacent `.expected` files.

```sh
mise exec -- cmake --preset native
mise exec -- ctest --preset native -R '^example_(call_function|trace|load_so)$' --no-tests=error
```

## The core as a library

`include/armuser/cpu.h` and `mem.h`, in `libarmuser_core.a`: map memory, write code, set registers and run until an event (a system call, a host call, a fault, a breakpoint, the end of a budget). The core has no loader, no system call and no clock. Start from `examples/core-c/call_function.c`; after `cmake --install build/native --prefix DIR`, with `DIR/lib/pkgconfig` in `PKG_CONFIG_PATH`, it builds with:

```sh
cc examples/core-c/call_function.c $(pkg-config --cflags --libs armuser-core)
```

Emscripten. The `wasm32` and `wasm64` presets build the same libraries, and `ctest --preset wasm32 -L examples` links and runs the C examples on them. `cmake --install` of such a build gives the same tree, which a project under Emscripten's toolchain names in `CMAKE_FIND_ROOT_PATH`; the `wasm64` preset compiles with `-sMEMORY64=1` in its C flags, and so does a project that links its libraries.

Shared memory under Emscripten. For a program compiled and linked with `-pthread`, configure with `-DARMUSER_SHARED_MEMORY=ON` (off by default), or set `ARMUSER_SHARED_MEMORY` to `ON` before `add_subdirectory` or `FetchContent_MakeAvailable`. On wasm32 and wasm64 this builds the static libraries and their Rust standard library with atomics and bulk memory and enables Linux workers. Install the nightly named by the `emscripten` preset in `CMakePresets.json` with `rust-src`.

For a shared core without pthreads, also set `ARMUSER_WASM_WORKERS=ON` and compile and link with `-sWASM_WORKERS` in place of `-pthread`. The core asks `armu_jit_worker` for a number on each run eligible for compiled code. Set `ARMUSER_JIT_WORKERS` before adding the subproject to choose how many workers get compiled code (1 to 64, default 8).

With `ARMUSER_CODE_ALLOCATOR=ON`, the program defines `armu_code_calloc` and `armu_code_free` for decoded code as described in [mem.h](../../include/armuser/mem.h).

With any of these three options enabled, the libraries use the environment's `CARGO_ENCODED_RUSTFLAGS` or `RUSTFLAGS` at configure time plus the options' flags, and Cargo ignores `rustflags` in its configuration files.

With `ARMUSER_JIT=ON`, `ARMUSER_WASM_RELAXED_SIMD=ON` enables the core's `wasm-float` feature and lets compiled code fuse single-precision FMADD, FMSUB, FNMADD, FNMSUB, FMLA and FMLS after a runtime check. The engine must support relaxed SIMD.

Compiled code under Emscripten. Configured with `-DARMUSER_JIT=ON` (the compiler to WebAssembly) or `-DARMUSER_AOT=ON` (only code compiled ahead of time), and `-DBUILD_TESTING=OFF`, the same libraries hold the functions of `include/armuser/jit.h` and define for the programs that link them, through their CMake targets and the `Cflags` of their pkg-config files, the macros that say so, for a program that chooses at compile time: `ARMU_HAS_JIT` and `ARMU_HAS_AOT` (with `ARMUSER_AOT`, `ARMU_HAS_AOT` alone). `jit.h` declares the functions whatever the library holds, so a program that links `libarmuser_core.a` without CMake or pkg-config defines nothing, and a call to a function its library lacks fails to link with that function's name. The install tree has the component `jit` or `aot` and the JavaScript library `lib/armuser_jit.js` (`armuser_JS_LIBRARY` of the CMake package, `pkg-config --variable=jslibrary armuser-core`), which defines the host functions of `jit.h` over the program's memory and function table. Link this JavaScript library with the core archive from the same release. The program lets its table grow and the library reserves the slots of compiled code at the end of the table before `main` (`Module.armuserJitSlots` entries, 16384 by default), past the program's own entries and before any it adds later (`addFunction`); the [C consumer](../../tests/consume_jit/main.c) and its [core integration test](../../packages/core/test/integration/consume_jit.test.ts) exercise this on wasm32 and wasm64:

```cmake
target_link_options(app PRIVATE "SHELL:--js-library ${armuser_JS_LIBRARY}" -sALLOW_TABLE_GROWTH)
```


From JavaScript, `@armuser/core` runs the same core over `armuser_core.wasm`; its README has the code.

The loaders and the Linux layer from C. `include/armuser/so.h` loads a shared object with no guest C library, its imports served by host functions (`examples/core-c/load_so.c`); `linux.h` with `host.h` runs a static Linux program with a host table written in C (`examples/linux-c/run_static.c`). `ctest --preset native -L examples` runs every example against its `.expected` output.

Use matching headers and libraries for the shared object loader. Add `uint32_t referrer` between `user` and `name` in a four-argument resolver and recompile. This index identifies the object making the reference. If `armu_so_relocate` fails on an undefined symbol, call `armu_so_message_symbol` for its name and the object index.

## As a dependency

`cmake --install build/native --prefix DIR` puts the headers and the static libraries in `DIR`. Link one library: `libarmuser_core.a` for the core alone (`cpu.h`, `mem.h`), `libarmuser_elf.a` for the core with the loaders and the profile writer (`elf.h`, `so.h`, `profile.h`), `libarmuser_linux.a` for the Linux layer, which holds both (`linux.h`, `host.h`, `paging.h`, `diagnostics.h`), or `libarmuser_unicorn_compat.a` for the Unicorn-compatible API.

A CMake project gets the targets `armuser::core`, `armuser::elf`, `armuser::linux` and `armuser::unicorn_compat` (link one; each holds the layers below it). `find_package(armuser 2.0 CONFIG)` takes any 2.x. See "Versions" in `cpu.h` and `compat/unicorn.h` for the compatibility rules. `tests/consume/` is a project that takes the libraries each of these ways:

- Installed: `find_package(armuser 2.0 CONFIG REQUIRED COMPONENTS core)` (the components are the four library names) with `DIR` in `CMAKE_PREFIX_PATH`, or with Emscripten's toolchain in `CMAKE_FIND_ROOT_PATH`; or `pkg-config --cflags --libs armuser-core` (also `armuser-elf`, `armuser-linux`, `armuser-unicorn-compat`) with `DIR/lib/pkgconfig` in `PKG_CONFIG_PATH`.
- From source: use `FetchContent_Declare` and `FetchContent_MakeAvailable` for this repository, or `add_subdirectory` for a checkout or submodule. Only the libraries are built: the tests and the proofs are never built, and the install rules only with `ARMUSER_INSTALL` (on by default only when this is the top-level project). cargo builds in `CARGO_TARGET_DIR` of the environment if it is set. cargo and the pinned toolchain must be installed.
- Prebuilt, no Rust: each release has `armuser-VERSION-x86_64-unknown-linux-gnu.tar.gz` and `armuser-VERSION-aarch64-unknown-linux-gnu.tar.gz` (`cmake --build build/native --target package` makes the one of your host). `FetchContent_Declare(armuser URL ... URL_HASH SHA256=...)` and `FetchContent_MakeAvailable(armuser)`, then `find_package(armuser 2.0 CONFIG REQUIRED PATHS ${armuser_SOURCE_DIR} NO_DEFAULT_PATH)`.
