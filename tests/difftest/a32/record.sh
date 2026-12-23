#!/bin/sh
# Run from the directory containing the corpus, its manifest and recorder and ELF sources.
set -eu
test "$(getconf PAGESIZE)" = 4096
sha256sum -c corpus.inputs
arm-linux-gnueabihf-gcc -static -marm -march=armv8-a -mfpu=vfpv3-d16 -O2 -Wall -Wextra -Werror record.c -o record
arm-linux-gnueabihf-gcc -static -marm -march=armv8-a -mfpu=vfpv3-d16 -nostdlib -no-pie \
    -Wl,--build-id=none,-T,hello.ld hello.S -o hello
./hello > hello.stdout
printf 'Hello from A32!\n' | cmp - hello.stdout
arm-linux-gnueabihf-gcc -static -mthumb -march=armv8-a -mfpu=vfpv3-d16 -nostdlib -no-pie \
    -Wl,--build-id=none,-T,hello.ld thumb-hello.S -o thumb-hello
./thumb-hello > thumb-hello.stdout
printf 'Hello from Thumb!\n' | cmp - thumb-hello.stdout
./record < corpus.bin > vectors.tmp
count=$(wc -l < forms.txt)
test "$count" -gt 0
test "$(wc -c < corpus.bin)" -eq "$((count * $(./record --size)))"
# Count the rows emitted by each input directly from the little-endian selector and sequence length.
steps=$(./record --count < corpus.bin)
test "$(wc -c < vectors.tmp)" -eq "$((steps * 600))"
mv vectors.tmp vectors.bin
{
    uname -srm
    tr -d '\000' < /proc/device-tree/model
    echo
    lscpu
    arm-linux-gnueabihf-gcc --version
    sha256sum record
} > cpu.txt
sha256sum corpus.bin forms.txt vectors.bin cpu.txt hello hello.stdout thumb-hello thumb-hello.stdout record.c record.sh stop-check.h hello.S hello.ld thumb-hello.S > recording.sha256
