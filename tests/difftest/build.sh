#!/bin/bash
# build.sh PROG TARGET OUT [WORKSPACE] : PROG = difftest (native only, and only on an AArch64 host under macOS or Linux: its CPU is the oracle) or replay (any host); TARGET = native (clang++) or wasm (em++, OUT = .js, run with node; EM_CACHE must be set by the caller outside the repo).
# The core is the Rust static library, built here by cargo (two jobs) into ARMUSER_CARGO_DIR (default: build/cargo-difftest) and linked with the harness; it is built with the test entries (cfg armuser_test_entries: the decoder and feature-word symbols the harness calls).
# WORKSPACE is a copy of the repository root (default: this repository); a copy builds with an ARMUSER_CARGO_DIR of its own.
set -e
H=$(cd "$(dirname "$0")" && pwd); ROOT=$(cd "$H/../.." && pwd)
PROG=${1:?difftest|replay}; TARGET=${2:?native|wasm}; OUT=${3:?out}; WS=${4:-$ROOT}
case "$PROG:$TARGET" in
  difftest:native|replay:native|replay:wasm) ;;
  *) echo "usage: $0 difftest|replay native|wasm OUT [WORKSPACE]  (difftest is native only)" >&2; exit 2 ;;
esac
# The oracle is the CPU that runs difftest. Any other host has no oracle, and says which program it can run instead.
if [ "$PROG" = difftest ]; then
  case "$(uname -sm)" in
    "Darwin arm64"|"Linux aarch64") ;;
    *) echo "RED: the difftest oracle is the host CPU: it needs an AArch64 host under macOS or Linux, got $(uname -sm). This host replays recorded vectors only: tests/difftest/replay.sh VECTORS WORKDIR" >&2; exit 1 ;;
  esac
fi
# armuser/version.h is written by the build: configure one first.
BUILD_INCLUDE=${ARMUSER_BUILD_DIR:-$ROOT/build/native}/include
[ -f "$BUILD_INCLUDE/armuser/version.h" ] || { echo "build.sh: no armuser/version.h in $BUILD_INCLUDE: configure a build first (cmake --preset native)" >&2; exit 1; }
FLAGS="-std=c++20 -O3 -pthread -fno-strict-aliasing -Wall -Wextra -I $WS/include -I $BUILD_INCLUDE -I $ROOT/tests/include -I $H"
DIR=${ARMUSER_CARGO_DIR:-$ROOT/build/cargo-difftest}
CARGO="cargo rustc --release -j 2 -p armuser-core --crate-type staticlib"
if [ "$TARGET" = wasm ]; then
  # -pthread gives the link a shared memory, which takes only objects built with atomics.
  (cd "$WS" && RUSTFLAGS="-Ctarget-feature=+atomics,+bulk-memory" $CARGO --target wasm32-unknown-emscripten --target-dir "$DIR/shared" -- --cfg=armuser_freestanding --cfg=armuser_test_entries)
  LIB=$DIR/shared/wasm32-unknown-emscripten/release/libarmuser_core.a
  # The library's own weak mem functions would win over the C library of the link.
  "$ROOT/tools/drop_builtin_mem.sh" "$(em-config LLVM_ROOT)" "$LIB"
else
  (cd "$WS" && $CARGO --target-dir "$DIR" -- --cfg=armuser_freestanding --cfg=armuser_test_entries)
  LIB=$DIR/release/libarmuser_core.a
fi
[ -f "$LIB" ] || { echo "build.sh: cargo did not write $LIB" >&2; exit 1; }
case "$PROG:$TARGET" in
  difftest:native) clang++ $FLAGS $H/difftest.cpp $LIB -o "$OUT" ;;
  replay:native)   clang++ $FLAGS $H/replay.cpp $LIB -o "$OUT" ;;
  replay:wasm)     export EMCC_CORES=2
                   em++ $FLAGS $H/replay.cpp $LIB -o "$OUT" \
                     -sINITIAL_MEMORY=384MB -sSTACK_SIZE=1MB -sENVIRONMENT=node -sNODERAWFS=1 -sEXIT_RUNTIME=1 -sALLOW_MEMORY_GROWTH=0 ;;
esac
