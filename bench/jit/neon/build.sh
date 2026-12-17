#!/bin/sh
set -eu
llvm=build/guests/llvm-bin
dir=bench/jit/neon
out=build/jit/neon
mkdir -p "$out"
guest() {
  name=$1
  shift
  "$llvm/clang" --target=aarch64-none-elf -c "$@" -o "$out/$name.o"
  "$llvm/llvm-objcopy" -O binary --only-section=.text "$out/$name.o" "$out/$name.bin"
  "$llvm/llvm-objdump" -d "$out/$name.o" >"$out/$name.txt"
}
guest engine "$dir/engine.S"
guest extra -march=armv8.2-a+fp16 "$dir/extra.S"
guest math "$dir/math.S"
guest clear -DCLEAR_FPSR "$dir/math.S"
guest rotate -O3 -ffast-math -fno-unroll-loops "$dir/rotate.c"
guest tile "$dir/tile.S"
