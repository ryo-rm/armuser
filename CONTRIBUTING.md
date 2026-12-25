# Contributing to armuser

Read the [README](README.md) for what armuser runs and the [repository guide](AGENTS.md) for the layout and coding conventions.

## Set up a checkout

Run these commands from the root of your checkout with rustup and the mise version used by [CI](.github/actions/toolchain/action.yml).

```sh
mise install
rustup toolchain install --profile minimal
mise exec -- pnpm install --frozen-lockfile
mise exec -- hk install --mise
```

Check the [build requirements](#build-requirements) for your platform. The native tests use Emscripten to build AArch64 guest programs. Install and activate the SDK at the revision in the [CI toolchain setup](.github/actions/toolchain/action.yml), then source `emsdk_env.sh` from that installation. From the repository root, run the native preset with the tools and Node version from mise.

```sh
mise exec -- cmake --preset native
mise exec -- cmake --build --preset native
mise exec -- ctest --preset native --no-tests=error
```

The [build and proof commands](AGENTS.md#build-and-test) cover the WebAssembly presets and the checks for each kind of change. The `wasi32` preset runs the standalone interpreter tests with Wasmtime by default. Set `-DCMAKE_CROSSCOMPILING_EMULATOR="path/to/runner;arg"` at configure time to select another WASI runner.

For a scheduler or compiled-code trace failure, the CI artifact contains the case's recording (`SchedulerLog.tla` or `JitLog.tla`), its configuration and CTest's `LastTest.log`.
The largest `next event` in an exhausted TLC search identifies the first unmatched action. The number after `raw` indexes `Order` in the recording, starting at one.
To replay the capture, copy the model and its three trace modules from `proofs/sched/` or `proofs/core/` beside the recording and configuration. Set `TLA2TOOLS` to the pinned jar and run the corresponding command there.

```sh
java -Xmx4g -Xss4m -cp "$TLA2TOOLS" tlc2.TLC -workers 1 -difftrace -config ArmuserSchedTrace.cfg ArmuserSchedTrace.tla
java -Xmx8g -Xss4m -cp "$TLA2TOOLS" tlc2.TLC -workers 1 -difftrace -config CoreJitTrace.cfg CoreJitTrace.tla
```

TLC evaluates lookahead inside the balanced fold. At the recorder limits, the two searches together take at most 38 nested calls for compiled code and 42 for the scheduler. Each call uses multiple Java frames, so the replay commands reserve a 4 MiB thread stack.

## Build requirements

The Debian example tests require bsdtar (libarchive-tools on Ubuntu). For the browser tests, run `pnpm exec playwright install --with-deps chromium firefox webkit` after installing the workspace packages. After configuring each WebAssembly preset, `ctest --preset wasm32 -L browser -V` and `ctest --preset wasm64 -L browser -V` build the inputs and print the per-engine results.

[AGENTS.md](AGENTS.md#build-and-test) has the presets and commands: `native`, `wasm32`, `wasm64`, `wasi32` and `proofs`; `-DARMUSER_COMPILED_MODULES=ON` on `wasm32` or `wasm64` adds the modules with compiled code and their tests. The toolchain is pinned in `rust-toolchain.toml`. Except for the [native-only hardware comparison](#full-hardware-comparison), every preset needs CMake 3.25 or later, a C++20 compiler, `base64` (for the Arm files, which their repository serves encoded), Node and pnpm (the versions of `mise.toml`, which `mise install` installs); `native` also pkg-config (the consume tests) and Emscripten 7.0.3 on the PATH (its LLVM tools build the guest libraries of the shared-object tests and the `load_so` example); the `wasm` presets need Emscripten 7.0.3 and Node, and pkg-config with `-DARMUSER_COMPILED_MODULES=ON`; both also the nightly toolchain that `ARMU_NIGHTLY` of the `emscripten` preset in `CMakePresets.json` names, with `rust-src` (`wasm64` builds every module with it, `wasm32` the plain module over a shared memory); `wasi32` runs the single-threaded interpreter tests under Wasmtime with the stable Rust toolchain and the activated Emscripten SDK; `proofs` also Java. On x86-64 Linux the SDK's clang lacks the AArch64 target. With mise 2026.12.3 as in CI, trust the guest compiler configuration with `mise trust cmake/guest-clang/mise.toml` and install it with `mise -C cmake/guest-clang install --locked conda:clang-23`. The npm inputs are locked in `pnpm-lock.yaml` (`pnpm install --frozen-lockfile`); every other external input is named by URL and SHA-256 in CMake where it is used and downloaded into `build/ext/` by the test that needs it. The inputs of the hardware test are described under [How correctness is established](#how-correctness-is-established).

Set `-DARMUSER_WASMTIME=/path/to/wasmtime` to use a local executable for the standalone module compilation check or the default WASI test runner. On hosts without a pinned Wasmtime archive, Emscripten builds still configure and the standalone check reports the missing executable when run.

## How correctness is established

- For 32-bit Arm, `tests/difftest/a32/replay.sh` compares ARM and Thumb results with Raspberry Pi 5 recordings. Pass `--compiled` to check compiled code.
- The [hardware comparison](#full-hardware-comparison) runs instructions on an AArch64 CPU and the core and compares registers, flags and memory. The native preset includes the smoke tests on macOS arm64 and Linux arm64.
- Kernel: `tests/e2e/linux/` holds system-call programs whose output on the layer must equal the output recorded on a Linux kernel booted under qemu (`tests/e2e/linux/expected/`, recorded again by `oracle.mjs`). The ID registers a program can read are recorded the same way.
- System calls of gVisor, on request: `emcmake cmake --preset wasm32 -DARMUSER_GVISOR_SYSCALLS=ON`, then `ctest --preset wasm32 -L gvisor-syscalls -j 8`. The cases of `tests/e2e/gvisor/passing.txt` and of `passing-linux.txt` or `passing-darwin.txt`, by the host, pass and no other one does, but for those of `unstable.txt`; what passed in a run is in `build/wasm32/gvisor/passed/`.
- Real programs: the programs listed under "What is supported" in packages/linux/README.md check their own results.
- Compiled code: the tests of label `jit` run their guests interpreted, compiled and from installed bundles, and compare the results, the floating-point forms with an interpreter built with integer arithmetic only.
- Checks beyond the tests: TLA+ models of the core (the page map with the decoded pages, the lock of doubleword pairs and shared compiled code), of the scheduler's count of waiting turns, and of shared memory and the shared mappings of files, written from the code and kept in step with it by review, with prefixes of twelve wasm32 worker recordings checked against the compiled-code model, nine native worker recordings checked against the scheduler model and nine native recordings against the models of shared memory; Kani harnesses for the guest-memory accessors, the page and frame bookkeeping, the floating-point fast paths, and, for a start from a core file, the walk of its notes, the reads of the note of armuser and the order of the memory runs its check accepts, each within a stated bound; the safe API of the core under Miri; and a test of all 2^32 instruction words through the decoder (`proofs/` with `ctest --preset proofs`, and the `rust-proofs` job of `.github/workflows/ci.yml`).

### Recording ARM EABI guests

On a Debian arm64 Raspberry Pi 5, install the dependencies listed in each record script. Copy each of `tests/e2e/a32/dyn` and `tests/e2e/a32/syscalls` to a fresh directory and run `sh record.sh` there as an ordinary user.
Keep each output directory intact, including `recording.sha256`. Review all outputs and exit statuses before copying the syscall manifest to `tests/unit/linux/arm-eabi-syscalls.sha256` or writing the SHA-256 digest of the dynamic manifest to `tests/unit/linux/arm-eabi-dynamic.sha256`.
When configuring the native preset, pass `-DARMUSER_A32_DYN_GUESTS=/absolute/path/to/a32-dyn-recording` and `-DARMUSER_A32_SYSCALL_GUESTS=/absolute/path/to/a32-syscall-recording`. Then run `ctest --preset native -R 'arm_eabi_(dynamic|syscall)'`.

## Full hardware comparison

### Instruction review on Linux arm64 or macOS arm64

Use native GCC or Clang with C++20, a clang with the ARM target and lld (the SDK's or on PATH; configuring stops with a named error without them), Make, CMake 3.25 or later, the Node version pinned in [mise.toml](mise.toml) and the Rust toolchain from [checkout setup](#set-up-a-checkout). The fixtures use sh, awk, base64 and HTTPS access to the pinned inputs. Native-only review skips workspace packages and Wasm32 replay, so it needs neither pnpm nor the Emscripten SDK.

```sh
cmake --preset native -B build/hardware -DARMUSER_DIFFTEST_FULL=ON -DARMUSER_DIFFTEST_REQUIRE_ALL=OFF -DARMUSER_DIFFTEST_NATIVE_ONLY=ON && cmake --build build/hardware -j 2 && ctest --test-dir build/hardware -L difftest-full --no-tests=error -j 2 -V
```

This compares every form the host can run and replays the recorded vectors through the native core. The report prints the number of baseline forms not covered because the host lacks features. CTest fetches the inputs, generates seed 1 and runs the shards two at a time. The report and recordings are under `tests/difftest/full/` in the build directory.

### Release comparison

A release requires every baseline GREEN form and both replays. List the optional features directly from the baseline before choosing a host. The harness treats CLRBHB as a comparable hint and probes LOR and XS where no OS flag exists.

```sh
awk -F '\t' '$1 == "GREEN" && $9 != "-" { print $9 }' tests/difftest/gate_baseline.tsv | tr ' ' '\n' | LC_ALL=C sort -u
```

After [checkout setup](#set-up-a-checkout) with the SDK active, run the following on macOS arm64 or Linux arm64. The release comparison including generation and both replays took about 22 minutes on an Apple M4 Pro.

```sh
cmake --preset native -DARMUSER_DIFFTEST_FULL=ON -DARMUSER_DIFFTEST_REQUIRE_ALL=ON -DARMUSER_DIFFTEST_NATIVE_ONLY=OFF && cmake --build --preset native && ctest --preset native -L "difftest-full|difftest-wasm" --no-tests=error -j 2 -V
```

Configure again with `-DARMUSER_DIFFTEST_FULL=OFF -DARMUSER_DIFFTEST_REQUIRE_ALL=OFF` to return to smoke only.

The generator matches each word against the A64 encodings for the core's feature set in Arm's AARCHMRS JSON. It intersects fixed bits and conditions down the group tree, skips aliases and picks the matching cube with the most fixed bits, breaking ties by encoding name in ASCII order. It samples every in-scope leaf before applying the harness restrictions in `gen.ts`, including reserved harness registers, unsafe control flow and host-specific system state. The random sweep, library code, fixed examples and Remill test bodies add candidates. The C compiler assembles the bodies as AArch64 ELF. The generator emits scalar FMOV hexadecimal immediates as instruction words to preserve the Clang encodings across assemblers. Assembly failures stop generation and identify the body. The generation log lists forms unique to Remill. A baseline GREEN form missing from the corpus fails the gate even on a host without its feature.

Form names include variable fields for width and mode (`Q`, `size`, `sz`, `b5`, `sh`, `shift`, `option`, `S`, `hw`, `rot`, `cmode`, the highest set bit of `immh` and the lowest set bit of `imm5` for SIMD lane operands only), branch `cond`, control fields (`CRm`, `CRn`, `o0`, `op1`, `op2`) and register 31 in `Rn`, `Rd`, `Rt`, `Rs`, `Ra`, `Rm` or `Rt2` outside SIMD data processing. NaN and FPCR trials retain their suffixes. Multi-instruction tests retain their scenario names.

A host SIGILL must occur at the first instruction word the decoder refuses. The generator also samples 256 unallocated words from a reserved major opcode, checking that no encoding matches even with all features enabled. Both sides must refuse those words. The shard results count matching SIGILL trials separately. Other native faults provide no comparison. In the build directory, see `tests/difftest/full/gate_forms.tsv` for the results and `fail*.txt` for mismatches.

The gate uses one baseline on every host. The harness writes a separate `host.tsv` with one host property and a 0 or 1 per line. When the host stores FPSR[31:28] (`FPSR_NZCV_WRITABLE=1`), the harness clears just those four oracle bits before comparison and recording. The core and both replays must still read zero there. A baseline GREEN form is uncovered only if every sample in `corpus.tsv` requires at least one feature marked 0. The coverage line counts each such form once and once per applicable absent feature. See `gate_uncovered.tsv` for the names. A green run with uncovered forms does not certify a release. `ARMUSER_DIFFTEST_REQUIRE_ALL` makes any uncovered form fail.

Missing results still fail. If even one sample can run, the form must remain GREEN. A failed trial or a NOTCOMPARABLE result cannot establish feature absence.

Open the release pull request from a `release/*` branch of this repository against `main`. [CI](.github/workflows/ci.yml) runs the full push matrix and the Rust proofs on that pull request. Keep the branch up to date with `main` so its head and the merge tested by CI have the same tree. The last job, `release gate`, compares the jobs and steps of the run with the list in [release-ci.cjs](.github/release-ci.cjs); change that list together with `ci.yml`.

Once all checks pass, squash merge and put an annotated version tag on the resulting commit on `main`. GitHub must verify its signature except for `v1.0.0`, which may also be unsigned. The [release workflow](.github/workflows/release.yml) checks the tagged tree against the successful pull request run before building and before publishing. Push CI on `main` runs independently.

## Language

The title of an issue or a pull request is in English. Its body is in the natural language you write best; a maintainer may ask for a translation of a part that matters. Code, comments, commit messages and documentation are in English.

## What a change comes with

- A test that fails without the change. C API tests live in `tests/unit/`, end-to-end guest tests in `tests/e2e/`, and JavaScript API and example tests in the corresponding package or example's `test/` directory.
- The checks for the change listed in the [repository rules](AGENTS.md#rules) and [build instructions](AGENTS.md#build-and-test).
- A clean `mise exec -- hk check --all` for rustfmt, oxlint, actionlint, clippy (also on the core with the compiled-code features) and fallow.
- A hardware comparison (`tests/difftest/`) when the change alters the result of an instruction.

## Rejected outright

- A breach of the [repository rules](AGENTS.md#rules) on licences, pinning external inputs or dependencies between crates. Specifications, ABI documents and the behaviour of a real kernel or CPU are the sources.
- A change that removes, renames or alters something published: a name, a value, a signature or a layout of the headers of `include/armuser/`, a key of an exports map or a declaration of a package. From 1.0.0 on the interface only grows, and the headers and the `.d.ts` say how.
  The Rust feature `aarch32` is on by default in core, ELF and Linux. The same `jit` and `aot` features serve both architectures. AArch32 preserves the published C layouts, including `armu_cpu_state` and `armu_event`. The size of the opaque engine implementation can vary by build. Its A32 constructors and register access live under `armuser_core::__private`. The A64 feature query returns an empty set for an internal A32 handle. Linux HWCAP uses the separate A32 catalogue. On a fault, the bytes committed by a partial VSTn store follow Cortex-A76 behaviour.
- Unimplemented behaviour that returns a guess. It stops by name, or returns the errno a kernel returns.
- Expected output in `tests/e2e/linux/expected/` that was written by hand. It is recorded from a Linux kernel with `tests/e2e/linux/oracle.mjs`, on an AArch64 host under hvf or KVM (the script says why).
- An instruction change that fails the [full hardware comparison](#full-hardware-comparison) on a form the host can run. Review permits uncovered forms due to absent host features. A [release](#release-comparison) requires every baseline form and both replays.

## Reporting a wrong result

For an incorrect instruction or system-call result, or an unexpected guest stop, open an issue using the **Wrong result** form. Include the smallest input you can reproduce, what armuser returned, and where the expected result came from. If a guest escapes its sandbox or crashes the module itself, follow the [private reporting instructions](#reporting-a-containment-bug).

## Reporting a containment bug

If a guest escapes its sandbox (for example, by reading a file outside its configured root) or crashes the emulator itself, [open a private vulnerability report](https://github.com/ryo-rm/armuser/security/advisories/new). Include the armuser version and the behaviour you observed, then select **Submit report**. Only share the reproducer in private.

If the private form is unavailable, go to **Issues → New issue → Blank issue** and ask only how to contact the maintainers privately.

## Commits and pull requests

- Commit messages are `type: description` in lower case, with the type one of `feat`, `fix`, `refactor`, `docs`, `test`, `chore`, `perf`, `ci`.
- Create a branch in your fork and open a pull request against `main`.
- One pull request is one change that can be verified on its own.
- Say in the description what you ran.

By contributing you agree that your work is licensed under the MIT licence of this repository (`LICENSE`).
