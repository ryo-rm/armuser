#!/bin/sh
# Run from the directory containing the corpus, recorder and ELF sources.
set -eu
test "$(getconf PAGESIZE)" = 4096
arm-linux-gnueabihf-gcc -static -marm -march=armv8-a -mfpu=vfpv3-d16 -O2 -Wall -Wextra -Werror record.c -o record
arm-linux-gnueabihf-gcc -static -marm -march=armv8-a -mfpu=vfpv3-d16 -nostdlib -no-pie \
    -Wl,--build-id=none,-T,hello.ld hello.S -o hello
./hello > hello.stdout
arm-linux-gnueabihf-gcc -static -mthumb -march=armv8-a -mfpu=vfpv3-d16 -nostdlib -no-pie \
    -Wl,--build-id=none,-T,hello.ld thumb-hello.S -o thumb-hello
./thumb-hello > thumb-hello.stdout
./record < corpus.bin > vectors.tmp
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
