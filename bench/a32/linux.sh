#!/bin/sh
set -eu
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/build/target}"
LLVM=${LLVM:-$(dirname "$(command -v emcc)")/../bin}
guest=${1:-}
if [ "$guest" = --kernels ]; then
  mkdir -p build/loops
  for k in 1 2 3 4; do
    clang --target=aarch64-linux-gnu -O2 -ffreestanding -fno-pic -fomit-frame-pointer -fno-stack-protector \
      -fno-vectorize -fno-slp-vectorize -DK="$k" -c bench/a32/kern.c -o build/loops/k"$k".o
    "$LLVM/lld" -flavor gnu -static --build-id=none -o build/loops/k"$k" build/loops/k"$k".o
    for mode in interpreter compiled; do
      node bench/a32/kernels.mjs "${2:-build/wasm32/jit/armuser_linux_jit_float.wasm}" "$k" "$mode"
    done
  done
  exit 0
fi
t=wasm32-wasip1
cargo build --release --target "$t" -p armuser-core -p armuser-linux --features jit
dir="$CARGO_TARGET_DIR/$t/release"
mkdir -p build/loops
arm="$LLVM/clang"
if ! "$arm" --print-targets | grep -Eq ' arm +-'; then
  arm=clang
fi
if [ -n "$guest" ]; then
  "$arm" --target=arm-linux-gnueabi -march=armv7-a -c bench/a32/accumulate.S -o build/loops/accumulate.o
  "$arm" --target=arm-linux-gnueabi -march=armv7-a -mthumb -O2 -ffreestanding -fomit-frame-pointer -c bench/a32/histogram.c -o build/loops/histogram.o
  for name in accumulate histogram; do
    "$LLVM/lld" -flavor gnu -static --build-id=none -T tests/e2e/a32/hello.ld -o build/loops/"$name" build/loops/"$name".o
  done
else
  for test in SIGNAL KUSER RELOCATE EXCLUSIVE; do
    "$arm" --target=arm-linux-gnueabi -march=armv7-a -D"$test" -c bench/a32/linux.S -o build/loops/"$test".o
    "$LLVM/lld" -flavor gnu -static --build-id=none -T tests/e2e/a32/hello.ld -o build/loops/"$test" build/loops/"$test".o
  done
fi
set --
for dep in "$dir/build/armuser-core/"*/out "$dir/build/armuser-elf/"*/out; do
  set -- "$@" -L "$dep"
done
rustc --edition=2021 -Cpanic=abort -O --target "$t" \
  -Clink-arg=--export-table -Clink-arg=--growable-table -Clink-arg=--export=armu_jit_step -Clink-arg=--export=armu_jit_slots \
  "$@" \
  --extern armuser_core="$dir/libarmuser_core.rlib" --extern armuser_linux="$dir/libarmuser_linux.rlib" -o build/loops/linux.wasm bench/a32/linux.rs
if [ -n "$guest" ]; then
  python3 bench/a32/workloads.py "$guest"
else
  node bench/a32/jit.mjs --cpu --linux
fi
