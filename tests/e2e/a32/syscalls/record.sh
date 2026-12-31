#!/bin/sh
# Debian arm64 with AArch32 EL0, 4 KiB pages, POSIX message queues and SysV IPC.
# Install gcc-arm-linux-gnueabihf and binutils-arm-linux-gnueabihf.
set -eu
cd "$(dirname "$0")"
export LC_ALL=C
test "$(uname -m)" = aarch64
test "$(getconf PAGESIZE)" = 4096
ulimit -c 0
if [ "${1:-}" = outside ]; then
    out=a32-outside-recording
    mkdir "$out"
    cp outside-arm outside-thumb "$out"
    cd "$out"
    chmod +x outside-arm outside-thumb
    uname -srm >platform.txt
    for state in arm thumb; do
        for mode in table info plain restart bare tkill term; do
            status=0
            sudo timeout 60 "./outside-$state" sender "$mode" >"$state-$mode.stdout" 2>"$state-$mode.stderr" || status=$?
            echo "$status" >"$state-$mode.status"
            echo "$state $mode $status"
        done
        status=0
        timeout 60 "./outside-$state" masks >"$state-masks.stdout" 2>"$state-masks.stderr" || status=$?
        echo "$status" >"$state-masks.status"
        echo "$state masks $status"
    done
    names="outside-arm outside-thumb"
else
    out=a32-syscall-recording
    mkdir "$out"
    cc=arm-linux-gnueabihf-gcc
    names="files time signals polling sockets process ipc"
    for name in $names; do
        "$cc" -O2 -fno-builtin -ffreestanding -fomit-frame-pointer -Wall -Wextra -Werror \
            -march=armv7-a -mfpu=vfpv3-d16 -mfloat-abi=hard -marm -fno-pie -no-pie \
            -fno-stack-protector -nostdlib -static -Wl,-e,_start "$name.c" -lgcc -o "$out/$name"
    done
    cd "$out"
    uname -srmo >platform.txt
    "$cc" --version >>platform.txt
    for name in $names; do
        status=0
        timeout 30 "./$name" >"$name.stdout" 2>"$name.stderr" || status=$?
        echo "$status" >"$name.status"
        echo "$name $status"
        cat "$name.stdout"
    done
fi
sha256sum $names ./*.stdout ./*.stderr ./*.status platform.txt >recording.sha256
sha256sum -c recording.sha256
