#!/bin/sh
set -eu
out=build/jit/neon
llvm=build/guests/llvm-bin
mkdir -p "$out/musl"
(cd "$out/musl" && tar xzf ../../../ext/alpine-musl-dev-1.2.6-r3.apk usr/include usr/lib/libc.a)
echo 'SECTIONS { .text 0x10000 : { *(.text.entry) *(.text*) } .rodata : { *(.rodata*) } }' > "$out/locks.ld"
for name in locks lse; do
  arch=armv8-a
  if [ "$name" = lse ]; then arch=armv8.1-a+lse; fi
  "$llvm/clang" --target=aarch64-linux-musl --sysroot="$out/musl" -march="$arch" -mno-outline-atomics -O2 -ffreestanding -c bench/jit/neon/locks.c -o "$out/$name.o"
  "$llvm/lld" -flavor gnu -T "$out/locks.ld" --gc-sections -e locks "$out/$name.o" "$out/musl/usr/lib/libc.a" -o "$out/$name.elf"
  "$llvm/llvm-objcopy" -O binary "$out/$name.elf" "$out/$name.bin"
  "$llvm/llvm-objdump" -d "$out/$name.elf" > "$out/$name.txt"
done
