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

Check the [build requirements](README.md#build-and-test) for your platform. The native tests use Emscripten to build AArch64 guest programs. Install and activate the SDK at the revision in the [CI toolchain setup](.github/actions/toolchain/action.yml), then source `emsdk_env.sh` from that installation. From the repository root, run the native preset with the tools and Node version from mise.

```sh
mise exec -- cmake --preset native
mise exec -- cmake --build --preset native
mise exec -- ctest --preset native --no-tests=error
```

The [build and proof commands](AGENTS.md#build-and-test) cover the WebAssembly presets and the checks for each kind of change.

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
- Unimplemented behaviour that returns a guess. It stops by name, or returns the errno a kernel returns.
- Expected output in `tests/e2e/linux/expected/` that was written by hand. It is recorded from a Linux kernel with `tests/e2e/linux/oracle.mjs`, on an AArch64 host under hvf or KVM (the script says why).
- A feature in the feature list (`crates/core/src/features.rs`) whose instruction forms were not all compared with hardware. The native preset runs the smoke tests on AArch64. For full review, `tests/difftest/run.sh` compares the hardware results with `tests/difftest/gate_baseline.tsv`. Give `tools/coverage.ts` the same run's `g/gate_forms.tsv` and `g/corpus.tsv` with `--forms` and `--corpus`. The full comparison requires a supported AArch64 host and either the pinned assembler or a matching corpus with its `corpus.inputs` manifest. Ask a reviewer to run the [full hardware comparison](tests/difftest/run.sh) if you lack those inputs.

## Reporting a wrong result

For an incorrect instruction or system-call result, or an unexpected guest stop, open an issue using the **Wrong result** form. Include the smallest input you can reproduce, what armuser returned, and where the expected result came from. If a guest escapes its sandbox or crashes the module itself, follow the [private reporting instructions](README.md#reporting-a-containment-bug).

## Commits and pull requests

- Commit messages are `type: description` in lower case, with the type one of `feat`, `fix`, `refactor`, `docs`, `test`, `chore`, `perf`, `ci`.
- Create a branch in your fork and open a pull request against `main`.
- One pull request is one change that can be verified on its own.
- Say in the description what you ran.

By contributing you agree that your work is licensed under the MIT licence of this repository (`LICENSE`).
