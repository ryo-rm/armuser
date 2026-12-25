# Working on armuser

armuser is an Arm user-mode emulator (AArch64 and AArch32) with C, Rust and JavaScript APIs.
Start with [checkout setup](CONTRIBUTING.md#set-up-a-checkout) and the
[platform prerequisites](CONTRIBUTING.md#build-requirements).

## Layout

- `crates/core` decodes and executes instructions. `crates/elf` loads ELF images.
  `crates/linux` implements the guest OS. `crates/wasm` exposes it to WebAssembly.
- `include/armuser/` holds the public C contracts. `tests/unit/` exercises the C API.
- `packages/{core,linux,node-api}/src/` holds the public JavaScript APIs.
  Use erasable TypeScript and explicit export signatures. The build writes `dist/`.
- JavaScript tests live beside their package or example in `test/`. Import packages by name.
  The wasm32 build supplies the WebAssembly modules and AArch64 guest binaries.

## Rules

- Keep every shipped build of the Rust crates free of third-party dependencies. The core has no crate dependencies.
  Loom and what it pulls in are test-only: `tests/loom` builds the core's sources and `crates/linux/src/board.rs` with it under `cfg(loom)`.
  ELF depends on core. Linux and Unicorn compatibility may use ELF and core independently.
- Validate guest-controlled values and return the specified errno or a named stop.
  Keep core `no_std` and panic-free. Confine its unsafe code to the modules `api`, `engine` (with `engine/`) and `vmem`.
  In ELF and Linux, keep unsafe code at the existing FFI and checked guest-memory boundaries.
- Compute floating-point results and flags with integer arithmetic, except under the feature `wasm-float`
  (`fp/float.rs`, `jit/fp.rs`). Compare each fast path with the integer kernels, as the `jit_*_float` tests do.
- Keep published names, signatures, values and layouts stable. Document C contracts on their
  declarations. Extend sized Linux configuration and host structs at the end, keeping new hooks optional.
- A new instruction class has decoder and execution code, a registration in `classes.rs` and
  tests in `tests/unit/classes/`. Preserve feature bits. Verify every form before reporting a feature.
- Put each syscall in its group's `CALLS` table. Record Linux expected output with
  `tests/e2e/linux/oracle.mjs`. Never edit the kernel's recorded output by hand.
- Use only MIT or BSD code in `crates/` and `include/`. Keep Arm ASL out. Pin tools and dependencies in their
  manifests and lockfiles. Pin other downloads by revision and SHA-256 in CMake.
- Write public prose and code comments in English. Keep local paths, session notes and
  plans out of the public tree. See the [contribution requirements](CONTRIBUTING.md#what-a-change-comes-with).

## Build and test

After setup, keep the repository's Node ahead of the SDK's Node on PATH.
Run each ordinary preset from the repository root. Keep WebAssembly builds serial.

```sh
cmake --preset native && cmake --build --preset native && ctest --preset native
emcmake cmake --preset wasm32 && cmake --build --preset wasm32 && ctest --preset wasm32
emcmake cmake --preset wasm64 && cmake --build --preset wasm64 && ctest --preset wasm64
cmake --preset wasi32 && cmake --build --preset wasi32 && ctest --preset wasi32
mise exec -- hk check --all
```

- For instruction changes, run `ctest --preset native -L difftest-smoke` on AArch64.
  For [full review](CONTRIBUTING.md#full-hardware-comparison) on macOS or Linux arm64, compare every form the host can run and check the printed count of forms not covered.
  Run `cmake --preset native -B build/hardware -DARMUSER_DIFFTEST_FULL=ON -DARMUSER_DIFFTEST_REQUIRE_ALL=OFF -DARMUSER_DIFFTEST_NATIVE_ONLY=ON && cmake --build build/hardware -j 2 && ctest --test-dir build/hardware -L difftest-full --no-tests=error -j 2 -V`.
- For ARM and Thumb, replay the Raspberry Pi 5 recordings with `tests/difftest/a32/replay.sh`, then with `--compiled`.
- For compiled code, configure a WebAssembly preset with `-DARMUSER_COMPILED_MODULES=ON` and run
  `ctest --preset wasm32 -L jit`, and the same on `wasm64`. On wasm32, `jit-trace` checks prefixes of twelve worker recordings against `CoreJit.tla`. `hk` lints the features `jit` and `wasm-relaxed-simd`.
- For core or `crates/linux/src/guest.rs` changes, run `proofs-core` and the Kani, Miri
  and decoder checks in [ci.yml](.github/workflows/ci.yml). For scheduler, host-call or
  notification changes, run `proofs-sched` and the notification Miri check. Update the
  corresponding TLA+ model in `proofs/` when a modeled operation changes. The `sched-trace` label runs the nine native worker recordings against that model.
- For changes to `crates/linux/src/shared.rs`, `shared_file.rs`, `guest/shared.rs` or the mappings of `mm.rs`, run `proofs-mm`
  (`proofs/mm/LinuxShare.tla` and `LinuxShareFile.tla`; the `mm-trace` label runs native recordings against them) and the `shared_pages` Miri check.
- Configure and build with `cmake --preset proofs && cmake --build --preset proofs`.
  Use `ctest --preset proofs -L proofs-core`, `-L proofs-mm` or `-L proofs-sched` for the selected family.
- Before release, run `ctest --preset proofs` and the full hardware gate with `ARMUSER_DIFFTEST_REQUIRE_ALL=ON` and both replays.
  Choose a host using the [feature list generated from the baseline](CONTRIBUTING.md#release-comparison).
  Run `cmake --preset native -DARMUSER_DIFFTEST_FULL=ON -DARMUSER_DIFFTEST_REQUIRE_ALL=ON -DARMUSER_DIFFTEST_NATIVE_ONLY=OFF && cmake --build --preset native && ctest --preset native -L "difftest-full|difftest-wasm" --no-tests=error -j 2 -V`.
  Align Cargo and npm versions, `include/armuser/version.h`, example ranges and lockfiles.
  Open a pull request from a `release/*` branch of this repository against `main`. Keep it up to date
  with `main` and wait for all of [CI](.github/workflows/ci.yml), including `rust-proofs` and `release gate`, to pass.
  Change the job and step list of `.github/release-ci.cjs` together with `ci.yml`.
  Squash merge and tag the resulting commit on `main` with an annotated tag. The [release workflow](.github/workflows/release.yml)
  requires the tagged tree to match the tested tree. Push CI on `main` can run alongside the release.
  GitHub must verify the tag signature for every release except `v1.0.0`, which may also use an unsigned tag.
