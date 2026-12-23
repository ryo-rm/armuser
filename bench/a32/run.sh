#!/bin/sh
# From the checkout root with the guest LLVM bin directory in LLVM and
# rustup target add wasm32-wasip1. Output is median ns per instruction.
set -eu
: "${LLVM:?set LLVM to the guest toolchain bin directory}"
export CARGO_TARGET_DIR="$PWD/build/target"
mkdir -p build/loops
arm="$LLVM/clang"
if ! "$arm" --print-targets | grep -Eq ' arm +-'; then
  arm=clang
fi
"$arm" --target=arm-linux-gnueabi -march=armv7-a -c bench/a32/arm.S -o build/loops/arm.o
"$LLVM/clang" --target=aarch64-linux-gnu -c bench/a32/arm64.S -o build/loops/arm64.o
for n in arm arm64; do
 "$LLVM/lld" -flavor gnu -static --image-base=0x10000 --build-id=none -Ttext=0x10000 --oformat=binary -o build/loops/$n.bin build/loops/$n.o
done
for t in "$(rustc -vV | awk '/^host:/ {print $2}')" wasm32-wasip1; do
  echo "$t (ARM, A64, ratio)"
  cargo build --release --target "$t" -p armuser-core --features aarch32
  rustc --edition=2021 -Cpanic=abort -O -Clto --target "$t" --extern armuser_core="$CARGO_TARGET_DIR/$t/release/libarmuser_core.rlib" --out-dir build/loops bench/a32/run.rs
  if [ "$t" = wasm32-wasip1 ]; then node bench/a32/run.mjs; else build/loops/run; fi
done
