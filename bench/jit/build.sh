#!/bin/sh
# Build the guests with the clang and lld of the guest toolchain (build/guests/llvm-bin) into build/jit: flat binaries linked at 0x10000.
# Usage: bench/jit/build.sh [extra clang flags, e.g. -DN=1000]
set -eu
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
llvm=$root/build/guests/llvm-bin
out=$root/build/jit
mkdir -p "$out"
for n in a_int b_mem c_fib d_floor; do
  "$llvm/clang" --target=aarch64-linux-gnu -O1 -ffreestanding -fno-stack-protector -fno-pic -Wall -Wextra -Werror "$@" -c "$here/$n.c" -o "$out/$n.o"
  "$llvm/lld" -flavor gnu -static --build-id=none --image-base=0x10000 -Ttext=0x10000 -e _start --oformat=binary -o "$out/$n.bin" "$out/$n.o"
done
ls -l "$out"/*.bin
