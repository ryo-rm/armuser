# armuser

armuser is an MIT-licensed AArch64 user-mode emulator to embed: a CPU core with a C API, and an optional Linux user-mode layer that runs unmodified arm64 Linux programs, their files, time and randomness coming from a host object you write or take from this repository. It is written in Rust and built as WebAssembly (32- and 64-bit memory) and as native libraries.

- A small implementation: no third-party crate, no npm dependency outside armuser, and a module that imports only the host table, its page source and the place it writes pages to, with no JavaScript glue.
- [Small memory](#small-memory): a guest restored from a snapshot gets a page when it first touches it, and can run under a resident limit.
- [The instruction core alone](#the-core-alone): `libarmuser_core.a`, `@armuser/core` and a Unicorn-compatible C API, without the Linux layer.

## Where it runs

| Artifact | Where the tests run it |
|---|---|
| `armuser_linux.wasm`, 32-bit memory, in [@armuser/linux](https://www.npmjs.com/package/@armuser/linux) | Node 24.19 and 26; workerd, the runtime of Cloudflare Workers |
| `armuser_core.wasm`, in [@armuser/core](https://www.npmjs.com/package/@armuser/core) | Node 24.19 and 26 |
| arm64 Linux Node add-ons loaded with [@armuser/node-api](https://www.npmjs.com/package/@armuser/node-api) | Node 24.19 and 26; workerd |
| the 64-bit module, the static libraries for Emscripten and the native static libraries | built from source; tested on Linux x86_64 and aarch64 |

No test runs a module in a browser, and no test deploys to Cloudflare. The module in the packages interprets the instructions.

## Run a program

Run an arm64 Linux program, static or dynamically linked (its libraries are files of `DIR`), with the Node host of `@armuser/linux` (installed, the command is `armuser`):

	npx @armuser/linux --root DIR ./program args...

`./program` is a file of this machine; for a dynamically linked one, `DIR` holds its dynamic linker and libraries, such as an unpacked arm64 root file system of a distribution. `DIR` is the directory the guest sees as `/`; `--help` lists the options, and `--module FILE` (or the environment variable `ARMUSER_MODULE`) runs another build of the module. The guest has 64 MiB and an empty environment unless the command says otherwise: `--memory SIZE` (a whole number of MiB from 1 MiB to 1 TiB, in bytes or with K, M or G), `--env NAME=VALUE` (repeatable) and `--argv0 NAME` (overrides the host program path passed as the guest’s `argv[0]`).

The exit status is the guest's, and 128 plus the signal for a guest that a signal killed (a fault the guest does not handle is the kill by its signal: 139 for a null dereference). Any other stop (something not implemented, a failure of the host), a usage error and a root that is not there print the reason and exit with 125; a program that cannot be run exits with 126, and one that is not there with 127.

The same from code, after `npm install @armuser/linux`:

	import fs from 'node:fs';
	import { run } from '@armuser/linux';
	import { moduleOptions, nodeHost } from '@armuser/linux/host-node';
	const host = nodeHost({ root: 'DIR' });
	const r = await run({ ...moduleOptions(), elf: fs.readFileSync('program'), argv: ['program'], host });
	host.dispose();   // closes what a run ended by a host failure left open, which would keep the process alive
	// r is { kind: 'exit', code }, { kind: 'signal', signal, ... } or { kind: 'stop', reason, message, ... }

The declarations of `@armuser/linux` (`armuser.d.ts`) document `start`, `step` and `drive` for a run in steps, snapshots, host calls (a guest that calls the embedder and is called by it) and the host interface. `@armuser/linux/host-memory` is a second host: files in memory and virtual time, with no Node API.

## Small memory

Lazy restore: a compact snapshot (`session.compactSnapshot()` of a run started with `compactReserveBytes`) keeps the state of the layer apart from the guest pages, and `restore` begins with that kept memory alone. Demand paging: a page comes from the page source when the guest first touches it. In a worker the pages are fetched in parts (`readSnapshotParts` of `@armuser/linux/snapshot`), and `writeSnapshotParts` stores first the parts that one request touched first.

Resident limit (`residentLimitBytes` of `restore`, `session.setResidentLimit`): at the end of a step, pages that still equal the snapshot are evicted, and they come back when touched; no access fails or waits because of the limit. Pages the guest wrote stay resident unless swap is given, so without swap the resident bytes can stay above the limit. With `swapOut`, the layer can also evict pages the guest wrote by saving them to the store. Resident bytes can still exceed the limit after a step if a swap write fails or the step has to keep pages while it waits for a fetch.

| Program | Guest memory held at most, at start | WebAssembly memory at start | Stored snapshot | WebAssembly memory at restore | Pages the first request brings in | WebAssembly memory at the end | Under a resident limit |
|---|---|---|---|---|---|---|---|
| busybox 1.37.0 (static), `nc` server, 16 MiB guest memory, in workerd, 2 requests | 4 MiB | 35 MiB | 2 MiB | 3 MiB | 100 | 9 MiB | none |
| Ruby 3.4.13 `TCPServer` server, 256 MiB guest memory, on Node, 51 requests | 24 MiB | 283 MiB | 15 MiB | 6 MiB | 400 | 16 MiB | limit 3 MiB, no swap: at most 6 MiB resident, 15 MiB at the end |

Each size and count is an upper bound that `examples/worker-server/test/memory.test.ts` and `examples/node-program/test/ruby_network.test.ts` assert on the 32-bit module, with the memory host and a page of 4 KiB; the WebAssembly memory is that of the module, without the JavaScript heap of the runtime. "At start" is the run from its start until every thread waits, where the snapshot is taken, on Node for both rows, with a reserve of 16 MiB for the kept state; the busybox guest is restored inside workerd from parts of 64 KiB.

This reduces what is brought into the instance, not what the program needs. WebAssembly memory grows and never shrinks, so the pages a program keeps in use, its working set, must fit in the memory the runtime gives an isolate. A program that keeps hundreds of MiB in use does not fit, however it is restored.

To see it for your program: `armuser --memory-report` prints the mappings of every process in the layout of `/proc/PID/smaps`, `armuser --first-touch FILE` writes the pages each call chain touched first as folded stacks, and from code `session.memoryReport()` and `session.firstTouch()` give the same, which `@armuser/linux/diagnostics` turns into text, and `session.pageSourceTotals()` counts what the page source brought in and evicted. To measure the table again, run `pnpm --filter armuser-worker-server exec vitest run test/memory.test.ts` and read the line that begins with `measured:`.

To debug a crash, `armuser --core FILE` writes an ELF core file when a signal that dumps core kills the program, and `session.writeCore(pid, sink)` writes one between two steps. `lldb program -c FILE` opens it with the registers, the memory and a backtrace. From C, `armu_linux_core_write` (`diagnostics.h`) writes the core of a process, and `armu_elf_core_write` (`elf.h`) that of an engine without the Linux layer.

## Workers

Two projects to copy for Cloudflare Workers, each a `src/index.ts` that states its limits at its top:

- `examples/worker-server/` boots the HTTP server of an arm64 Linux root until it waits for a connection, stores a compact snapshot of it in the assets, and passes each request to a guest restored from it once per isolate; what the server drew at start-up (keys, seeds) is the same in every isolate.
- `examples/worker-command/` runs one command of a root for each request in a fresh guest, the body as its standard input and its standard output as the response.

Copy either directory, and in the copy:

	npm install
	npm run assets -- ROOT
	npm run snapshot -- PORT PROGRAM [ARGS...]     # worker-server only
	npm run dev
	npm run deploy

The tests run `scripts/assets.mjs`, `scripts/snapshot.mjs` and each `src/index.ts` in workerd; nothing runs `npm run dev` or `npm run deploy`.

## Libraries and add-ons of the guest

`@armuser/linux/ffi` (`ffi.d.ts`) calls the functions of an arm64 Linux shared library from JavaScript: the guest's own dynamic linker loads the library in a root with musl, through the stand-in program the package ships (`@armuser/linux/armuser_ffi_musl.elf`).

`@armuser/node-api` loads a Node add-on built for arm64 Linux with musl and gives its exports object, the Node-API functions answered by JavaScript through the library it ships (`@armuser/node-api/libnode_api.so`). Which add-ons of Node's own tests pass, and why the others fail, is the table of `packages/node-api/test/node_tests.test.ts`.

## The core alone

C. `include/armuser/cpu.h` and `mem.h`, in `libarmuser_core.a`: map memory, write code, set registers and run until an event (a system call, a host call, a fault, a breakpoint, the end of a budget). The core has no loader, no system call and no clock. Start from `examples/core-c/call_function.c`; after `cmake --install build/native --prefix DIR`, with `DIR/lib/pkgconfig` in `PKG_CONFIG_PATH`, it builds with:

	cc examples/core-c/call_function.c $(pkg-config --cflags --libs armuser-core)

Emscripten. The `wasm32` and `wasm64` presets build the same libraries, and `ctest --preset wasm32 -L examples` links and runs the C examples on them. `cmake --install` of such a build gives the same tree, which a project under Emscripten's toolchain names in `CMAKE_FIND_ROOT_PATH`; the `wasm64` preset compiles with `-sMEMORY64=1` in its C flags, and so does a project that links its libraries.

JavaScript. `@armuser/core` runs the same core over `armuser_core.wasm`; its README has the code.

Unicorn. The Unicorn-compatible C API (`include/armuser/compat/unicorn.h`, `libarmuser_unicorn_compat.a`, target `armuser::unicorn_compat`) is built on the core API. Unicorn's own arm64 unit tests run against it, all but `test_arm64_mmu` (EL1 and translation tables); `examples/unicorn-c/port.c` is a port.

Rust. The crates `armuser-core`, `armuser-elf` and `armuser-linux` are not on crates.io: depend on the git tag of a release (`armuser-core = { git = "https://github.com/ryo-rm/armuser", tag = "vX.Y.Z" }`); `examples/core-rust/` is the safe API in use. A program that depends on `armuser-elf` or `armuser-linux` sets `overflow-checks = true` in `[profile.release.package.armuser-elf]` and `[profile.release.package.armuser-linux]`: Cargo ignores a dependency's profile, and without it guest-controlled arithmetic wraps instead of stopping.

The loaders and the Linux layer from C. `include/armuser/so.h` loads a shared object with no guest C library, its imports served by host functions (`examples/core-c/load_so.c`); `linux.h` with `host.h` runs a static Linux program with a host table written in C (`examples/linux-c/run_static.c`). `ctest --preset native -L examples` runs every example against its `.expected` output.

## As a dependency

`cmake --install build/native --prefix DIR` puts the headers and the static libraries in `DIR`. Link one library: `libarmuser_core.a` for the core alone (`cpu.h`, `mem.h`), `libarmuser_elf.a` for the core with the loaders (`elf.h`, `so.h`), `libarmuser_linux.a` for the Linux layer, which holds both (`linux.h`, `host.h`, `paging.h`, `diagnostics.h`), or `libarmuser_unicorn_compat.a` for the Unicorn-compatible API.

A CMake project gets the targets `armuser::core`, `armuser::elf`, `armuser::linux` and `armuser::unicorn_compat` (link one; each holds the layers below it). From 1.0.0 on, a release of the same major version may add to `cpu.h`, `mem.h`, `elf.h`, `so.h`, `linux.h`, `host.h`, `paging.h` and `diagnostics.h` but removes or changes nothing (`cpu.h`, "Versions"; `compat/unicorn.h` follows its own "Versions" paragraph), so `find_package(armuser 1.0 CONFIG)` takes any 1.x. `tests/consume/` is a project that takes the libraries each of these ways:

- Installed: `find_package(armuser 1.0 CONFIG REQUIRED COMPONENTS core)` (the components are the four library names) with `DIR` in `CMAKE_PREFIX_PATH`, or with Emscripten's toolchain in `CMAKE_FIND_ROOT_PATH`; or `pkg-config --cflags --libs armuser-core` (also `armuser-elf`, `armuser-linux`, `armuser-unicorn-compat`) with `DIR/lib/pkgconfig` in `PKG_CONFIG_PATH`.
- From source: use `FetchContent_Declare` and `FetchContent_MakeAvailable` for this repository, or `add_subdirectory` for a checkout or submodule. Only the libraries are built: the tests and the proofs are never built, and the install rules only with `ARMUSER_INSTALL` (on by default only when this is the top-level project). cargo builds in `CARGO_TARGET_DIR` of the environment if it is set. cargo and the pinned toolchain must be installed.
- Prebuilt, no Rust: each release has `armuser-VERSION-x86_64-unknown-linux-gnu.tar.gz` and `armuser-VERSION-aarch64-unknown-linux-gnu.tar.gz` (`cmake --build build/native --target package` makes the one of your host). `FetchContent_Declare(armuser URL ... URL_HASH SHA256=...)` and `FetchContent_MakeAvailable(armuser)`, then `find_package(armuser 1.0 CONFIG REQUIRED PATHS ${armuser_SOURCE_DIR} NO_DEFAULT_PATH)`.

## Limits

- No kernel: the Linux layer implements what is internal to guest processes (memory, threads, signals, descriptors, system calls) and reaches the outside only through the host table in `include/armuser/host.h`. No devices beyond what a host serves.
- `/proc` and `/sys` hold only the few files about the process and the processor that the layer answers itself (`crates/linux/src/procfs.rs`); every other path goes to the host.
- Network: loopback sockets between the processes of one run; TCP connections and datagrams to addresses outside it that the host carries for the guest (none unless the embedder lists them; a guest resolves names through the name server of its `/etc/resolv.conf` this way); the connect of a guest to a local socket path that the host answers (`ARMU_HOST_STREAM_UNIX`; none unless the embedder serves it); and the connections the embedder makes to a server of the guest (`armu_linux_conn_open`, `Session.connect`).
- No EL1, EL2 or EL3 (no translation tables), and no PAC, BTI, SVE, SME or MTE.
- A system call the layer does not implement stops the run and names itself, except the few it answers with ENOSYS as a kernel does; none is answered with a guess.

## What is supported

- Instructions: ARMv8.0-A with AdvSIMD, and the features listed in `crates/core/src/features.rs`. A feature appears in the ID registers and the hwcaps only when every instruction form of it is implemented and was compared with hardware (CI runs a smoke corpus only; the full hardware gate is run by hand before a release); other instructions stop by name. `grep -h 'pub const REPORTS' crates/core/src/classes/*.rs` lists the features reported. After `cmake --preset proofs && ctest --test-dir build/proofs -R '^fetch_aarchmrs' --no-tests=error` (it downloads the two Arm files into `build/ext/`), `node tools/coverage.ts build/ext/aarchmrs-Instructions.json build/ext/aarchmrs-Features.json --src .` prints how much of the Arm instruction data the decoder accepts and, given `--forms` and `--corpus` from a `tests/difftest/run.sh` run, how much of it was compared with hardware.
- System calls: `cargo run -q -p armuser-linux --example syscalls` prints, for every AArch64 Linux system call, whether the layer answers it, routes it to the host, or stops at it, and ends with the count.
- Programs that run in the tests (`examples/node-program/test/`, and `tests/e2e/linux/cxx.cpp`): static busybox; dynamically linked busybox, xz and a C++ program with exceptions on musl; coreutils, grep, sed, gawk, dash, xz, tar and gzip on glibc; Lua, Perl, Python, Ruby, PHP, Node, SQLite and git. All are packages pinned by URL and SHA-256 (`cmake/tests.cmake`, `tests/e2e/inputs.cmake`); processes, threads, signals, `dlopen` and TLS are among what they exercise.

## How correctness is established

- Hardware: `tests/difftest/` runs every instruction form it can generate on the CPU of an AArch64 host (macOS or Linux) and on the core and compares registers and flags. Making a new corpus needs the `llvm-mc` named by its hash in `tests/difftest/run.sh` (a macOS build that is not downloadable); any AArch64 host replays a corpus it is given (`ARMUSER_CORPUS`, see `tests/difftest/run.sh`). `tests/difftest/gate_baseline.tsv` holds the result of each form.
- Kernel: `tests/e2e/linux/` holds system-call programs whose output on the layer must equal the output recorded on a Linux kernel booted under qemu (`tests/e2e/linux/expected/`, recorded again by `oracle.mjs`). The ID registers a program can read are recorded the same way.
- Real programs: the programs above check their own results.
- Checks beyond the tests: TLA+ models of two concurrent algorithms of the core (the page map with the decoded pages, and the lock of doubleword pairs) and of the scheduler's count of waiting turns, written from the code and kept in step with it by review, with no mechanical link to the code; Kani harnesses for the guest-memory accessors, the page and frame bookkeeping and the floating-point fast paths; the safe API of the core under Miri; and a test of all 2^32 instruction words through the decoder (`proofs/` with `ctest --preset proofs`, and the `rust-proofs` job of `.github/workflows/ci.yml`).

## Build and test

`AGENTS.md` has the presets and commands: `native`, `wasm32`, `wasm64` and `proofs`. The toolchain is pinned in `rust-toolchain.toml`. Every preset needs CMake 3.25 or later, a C++20 compiler, `base64` (for the Arm files, which their repository serves encoded), Node and pnpm (the versions of `mise.toml`, which `mise install` installs); `native` also pkg-config (the consume tests) and Emscripten 7.0.3 on the PATH (its LLVM tools build the guest libraries of the shared-object tests and the `load_so` example); the `wasm` presets need Emscripten 7.0.3 and Node; `wasm64` also the nightly toolchain that `ARMU_NIGHTLY` of the `wasm64` preset in `CMakePresets.json` names, with `rust-src`; `proofs` also Java. On x86-64 Linux the SDK's clang lacks the AArch64 target. With mise 2026.12.3 as in CI, trust the guest compiler configuration with `mise trust cmake/guest-clang/mise.toml` and install it with `mise -C cmake/guest-clang install --locked conda:clang-23`. The npm inputs are locked in `pnpm-lock.yaml` (`pnpm install --frozen-lockfile`); every other external input is named by URL and SHA-256 in CMake where it is used and downloaded into `build/ext/` by the test that needs it. The inputs of the hardware test are described at the top of `tests/difftest/run.sh`.

## Reporting a containment bug

If a guest escapes its sandbox (for example, by reading a file outside its configured root) or crashes the emulator itself, [open a private vulnerability report](https://github.com/ryo-rm/armuser/security/advisories/new). Include the armuser version and the behaviour you observed, then select **Submit report**. Only share the reproducer in private.

If the private form is unavailable, go to **Issues → New issue → Blank issue** and ask only how to contact the maintainers privately.

For an incorrect instruction result or an unexpected guest signal, use the public [Wrong result form](https://github.com/ryo-rm/armuser/issues/new?template=wrong-result.yml).

## Contributing

`CONTRIBUTING.md` has the rules for issues and pull requests.

## Licence and notices

Armuser is licensed under the MIT licence. [LICENSE](LICENSE) lists the third-party notices for the encoding table, Rust runtime libraries, Emscripten runtime and Node-API headers. The emulator source contains no Arm ASL. The Node add-on package also ships Alpine’s musl dynamic linker, which includes GCC runtime code with separate licences and linking exceptions. See the [Node-API package notices](packages/node-api/README.md#licence). Whoever redistributes a static library or a wasm module must ship `LICENSE` (or its third-party section) with it, in the documentation or other materials that accompany the binary.

Arm and AArch64 are trademarks of Arm Limited, Linux is a trademark of Linus Torvalds, and Unicorn names the Unicorn Engine project; armuser is not affiliated with or endorsed by them.
