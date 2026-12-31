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

- For a release that changes the 32-bit core or its compiler, the only local check is ARM and Thumb replay on both engines. Set `ARMUSER_A32_RECORDING` to the [recording directory](#recording-arm-and-thumb-instructions), configure with `cmake --preset native -DARMUSER_A32_REPLAY=ON -DARMUSER_A32_RECORDING="$ARMUSER_A32_RECORDING"` and run `ctest --preset native -L a32-replay --no-tests=error`. The replay option makes configuration fail without a recognized recording.
- The [hardware comparison](#full-hardware-comparison) runs instructions on an AArch64 CPU and the core and compares registers, flags and memory. The native preset includes the smoke tests on macOS arm64 and Linux arm64.
- Kernel: `tests/e2e/linux/` holds system-call programs whose output on the layer must equal the output recorded on a Linux kernel booted under qemu (`tests/e2e/linux/expected/`, recorded with `pnpm record:linux WORKDIR [PROGRAM...]` from the repository root). The ID registers a program can read are recorded the same way.
- The [third-party syscall suites](#third-party-syscall-suites) compare the Linux layer with a recorded kernel run of gVisor and the Linux Test Project.
- Real programs: the programs listed under "What is supported" in packages/linux/README.md check their own results.
- Compiled code: the tests of label `jit` run their guests interpreted, compiled and from installed bundles, and compare the results, the floating-point forms with an interpreter built with integer arithmetic only.
- Checks beyond the tests: TLA+ models of the core (the page map with the decoded pages, the lock of doubleword pairs and shared compiled code), of the scheduler's count of waiting turns, and of shared memory and the shared mappings of files, written from the code and kept in step with it by review, with prefixes of twelve wasm32 worker recordings checked against the compiled-code model, eleven native worker recordings checked against the scheduler model and nine native recordings against the models of shared memory; Kani harnesses for the guest-memory accessors, the page and frame bookkeeping, the floating-point fast paths, and, for a start from a core file, the walk of its notes, the reads of the note of armuser and the order of the memory runs its check accepts, each within a stated bound; the safe API of the core under Miri; and a test of all 2^32 instruction words through the decoder (`proofs/` with `ctest --preset proofs`, and the `rust-proofs` job of `.github/workflows/ci.yml`).

### Third-party syscall suites

After [checkout setup](#set-up-a-checkout), activate the Emscripten SDK and put the Node from mise first on `PATH`. Use an SDK whose clang supports AArch64, GNU Make and CMake 4 or later. Build the wasm32 command from the repository root, then work in the separate [suites project](tests/suites/).

```sh
emcmake cmake --preset wasm32
cmake --build --preset wasm32 --target armuser_package
cd tests/suites
cmake --preset suites
cmake --build --preset suites -j 4
ctest --preset suites -L '^ltp$' -j 4
ctest --preset suites -L '^gvisor$' -I 3,,8 -j 4
ctest --preset suites -R '^ltp:access01$' -V
```

The first run selects the Linux Test Project (LTP) syscall suite. The second selects shard 3 of 8 for gVisor. The last runs one case. Omit the filters for both suites, use `-N` to list names or add `--output-junit results.xml` to save results. CTest starts each case in a private copy of its guest file system. Use a volume that supports file clones for `build/suites` when possible.

Each suite's `kernel.txt` records the result of each case on the pinned Linux kernel. Tests with the `listing` label compare the recorded names with each gVisor program's enabled cases and the LTP syscall runtest file.

| Class | gVisor output and exit status | LTP output and exit status |
| --- | --- | --- |
| Kernel skip or fail | Disabled | Disabled, including partial skips |
| Kernel pass | Named OK without FAILED or SKIPPED, 0 | TPASS without TFAIL, TBROK, TWARN or TCONF, 0 |
| `absent/<stop>.txt` | Named unimplemented stop, 125 | Named unimplemented stop, 125 |
| `differs/<program>.txt` or `differs.txt` | Named FAILED, 1 or named SKIPPED, 0 | TFAIL, TBROK, TWARN or TCONF, 0–7 or 32–39 |
| `stops.txt` | Named RUN, listed `abort` (guest SIGABRT, 134) or `deadlock` (125), with the expected diagnostic | — |
| `unstable.txt` | Named OK, 0 or either differs pair | TPASS, 0 or any differs pair |
| Host-specific `differs-<host>.txt` or `absent/<host>/<stop>.txt` | Corresponding pair on that host, kernel pass elsewhere | Corresponding pair on that host, kernel pass elsewhere |

`FaultTest.InRange` exits in its signal handler. Its RUN line must be the last line before exit 0. The older LTP programs in `ltp/completion.txt` report success by exit 0 after their specific final TINFO line. The same checks apply when recording the kernel. For `ioctl02`, the guest provides a numbered pseudo-terminal when there is no virtual console.

gVisor verdicts must name the filtered case. LTP verdicts start with a source location or a test name and number. The LTP status combines the result bits 1, 2, 4 and 32. A partial skip can exit 0. A timeout, kill, cleanup failure or zero-test run fails the test. Ordinary verdicts reject armuser diagnostics.

An absent case must end with `armuser: unimplemented` and the listed stop name, optionally followed by detail, immediately before the exit marker. In the file name, replace spaces with hyphens and double literal hyphens. Use `ctest --preset suites --print-labels` to see the names.

When a feature lands, remove the cases it fixes from the list or delete the whole file if it fixes them all. Reconfigure and rerun the affected cases with `-R`. A listed case that starts passing fails its old expectation. If the next stop names another feature, move the case to that feature's file. Keep LTP lists to case names only.

After changing a suite pin, the kernel pin or the build recipe, re-record the affected suites on an AArch64 host with QEMU and HVF or KVM, plus bsdtar. From `tests/suites`, leave out either target for an unchanged suite.

```sh
cmake --preset suites -DBUILD_TESTING=OFF
cmake --build --preset suites --target record_gvisor record_ltp
cmake --preset suites -DBUILD_TESTING=ON
```

The first configure lets the recording targets build with an outdated record. Review the generated `kernel.txt` changes, update the lists and rerun the suites. Only the recorder writes kernel verdicts.

### Recording ARM and Thumb instructions

Regenerate the encoding tables from the pinned instruction data with `pnpm encodings:a32`. Generate the inputs with `pnpm corpus:a32 build/a32-inputs --v16`. In a fresh directory on the Pi, place `corpus.bin` and `forms.txt` from that directory, `inputs-v16.sha256` as `corpus.inputs`, and `record.c`, `record.sh` and `stop-check.h` from `tests/difftest/a32`. Add `hello.S`, `thumb-hello.S` and `hello.ld` from `tests/e2e/a32`. Run `sh record.sh` and keep the directory intact for replay.

### Recording ARM EABI guests

With compiled modules enabled, the wasm32 and wasm64 JIT tests also replay the static and dynamic recordings configured with `ARMUSER_A32_GUESTS` and `ARMUSER_A32_DYN_GUESTS`.

On a Debian arm64 Raspberry Pi 5, install the dependencies listed in each record script. Copy each of `tests/e2e/a32/dyn` and `tests/e2e/a32/syscalls` to a fresh directory and run `sh record.sh` there as an ordinary user.
For outside signals, copy the `outside-arm` and `outside-thumb` binaries from the `arm_linux_guests` target beside the syscall recorder and run `sh record.sh outside`. The sender uses sudo to create a PID namespace. Review the results, copy `a32-outside-recording/recording.sha256` to `tests/unit/linux/arm-eabi-outside.sha256` and set `ARMUSER_A32_OUTSIDE_GUESTS` to the recording directory.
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

Open the release pull request from a `release/*` branch of this repository against `main`. Keep it up to date with `main` so its head and the merge tested by [CI](.github/workflows/ci.yml) have the same tree. Wait for all jobs to pass. The last job, `release gate`, checks the jobs and steps against [release-ci.ts](.github/release-ci.ts). Change that list together with `ci.yml`.

CI runs the full push matrix, the complete `proofs` preset, the Rust proofs, syscall suites and the AArch64 hardware comparison. Four shards check the standalone TLC models. The debug assertions job runs the trace checks and their controls. A manual dispatch also runs the hardware comparison.

The AArch64 jobs enable `ARMUSER_DIFFTEST_FULL` and `ARMUSER_DIFFTEST_REQUIRE_ALL`. CTest generates one seed-1 corpus from the revision and SHA-256 pins in [CMake](tests/difftest/CMakeLists.txt) and [the instruction data](cmake/generated.cmake). Each of the 16 shards checks the corpus against its manifest before comparing disjoint sets of forms. The report requires the `host.tsv` files of all shards to be identical, checks every baseline GREEN form and replays the merged vectors on native and wasm32.

The optional features come from the baseline. The harness treats CLRBHB as a comparable hint and probes LOR, and on macOS XS, where no OS flag exists. On Linux it always reports XS absent because runners may differ in it, so the recorded trials cover the XS form.

```sh
awk -F '\t' '$1 == "GREEN" && $9 != "-" { print $9 }' tests/difftest/gate_baseline.tsv | tr ' ' '\n' | LC_ALL=C sort -u
```

### Coverage and recordings

The generator matches each word against the A64 encodings for the core's feature set in Arm's AARCHMRS JSON. It intersects fixed bits and conditions down the group tree, skips aliases and picks the matching cube with the most fixed bits, breaking ties by encoding name in ASCII order. It samples every in-scope leaf before applying the harness restrictions in `gen.ts`, including reserved harness registers, unsafe control flow and host-specific system state. The random sweep, library code, fixed examples and Remill test bodies add candidates. The C compiler assembles the bodies as AArch64 ELF. The generator emits scalar FMOV hexadecimal immediates as instruction words to preserve the Clang encodings across assemblers. Assembly failures stop generation and identify the body. The generation log lists forms unique to Remill. A baseline GREEN form missing from the corpus fails the gate even on a host without its feature.

Form names include variable fields for width and mode (`Q`, `size`, `sz`, `b5`, `sh`, `shift`, `option`, `S`, `hw`, `rot`, `cmode`, the highest set bit of `immh` and the lowest set bit of `imm5` for SIMD lane operands only), branch `cond`, control fields (`CRm`, `CRn`, `o0`, `op1`, `op2`) and register 31 in `Rn`, `Rd`, `Rt`, `Rs`, `Ra`, `Rm` or `Rt2` outside SIMD data processing. NaN and FPCR trials retain their suffixes. Multi-instruction tests retain their scenario names.

A host SIGILL must occur at the first instruction word the decoder refuses. The generator also samples 256 unallocated words from a reserved major opcode, checking that no encoding matches even with all features enabled. Both sides must refuse those words. The shard results count matching SIGILL trials separately. Other native faults provide no comparison. Nor does a trial of a cache maintenance instruction by address (`ic ivau`, `dc cvac`, `dc cvau`, `dc cvap`, `dc cvadp`, `dc civac`) on an address the host cannot read when the only difference is that the core faults and the host does not: CPUs differ there. In the build directory, see `tests/difftest/full/gate_forms.tsv` for the results and `fail*.txt` for mismatches.

The gate uses one baseline on every host. The harness writes a separate `host.tsv` with one host property and a 0 or 1 per line. When the host stores FPSR[31:28] (`FPSR_NZCV_WRITABLE=1`), the harness clears just those four oracle bits before comparison and recording. The core and both replays must still read zero there. A baseline GREEN form is uncovered only if every sample in `corpus.tsv` requires at least one feature marked 0. The coverage line counts each such form once and once per applicable absent feature. See `gate_uncovered.tsv` for the names. Strict coverage fails if any form lacks a hardware comparison.

For release CI, the printed live coverage gap and `gate_uncovered.tsv` must match [the recorded forms](tests/difftest/coverage/recorded.tsv) in count, name and absent feature. These are six DIT forms, two WFxT forms and one XS form. Any other NOTCOMPARABLE form fails the check, including a form outside the baseline. With `ARMUSER_DIFFTEST_RECORDED` enabled, CTest verifies the [SHA-256 pin](tests/difftest/recorded.cmake) before extraction. Native and wasm32 must each pass all 240 [recorded hardware trials](tests/difftest/coverage/recorded.tar.xz) per form.

To refresh these vectors on a macOS host with all the listed features, take the distinct words of each listed form from the full corpus in corpus order. Group forms by the number of distinct words (1, 4 or 12). For each group, run `armuser_difftest` with seed 1, 12 cases per form and 240 divided by the word count for both single trials and vectors per case. Merge the groups in that order with `merge_vectors.ts` and clear the unused thread pointer at bytes 32 through 39. Pack the result as `recorded.bin` in `recorded.tar.xz` and update the SHA-256 pin.

Missing results still fail. If even one sample can run, the form must remain GREEN. A failed trial or a NOTCOMPARABLE result cannot establish feature absence.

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
- Expected output in `tests/e2e/linux/expected/` that was written by hand. It is recorded from a Linux kernel with `pnpm record:linux WORKDIR [PROGRAM...]`, on an AArch64 host under hvf or KVM (the script says why).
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
