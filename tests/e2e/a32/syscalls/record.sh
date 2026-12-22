#!/bin/sh
# Debian arm64 with AArch32 EL0, 4 KiB pages, POSIX message queues and SysV IPC.
# Install gcc-arm-linux-gnueabihf and binutils-arm-linux-gnueabihf.
set -eu
cd "$(dirname "$0")"
export LC_ALL=C
test "$(uname -m)" = aarch64
test "$(getconf PAGESIZE)" = 4096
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
ulimit -c 0
for name in $names; do
    status=0
    timeout 30 "./$name" >"$name.stdout" 2>"$name.stderr" || status=$?
    echo "$status" >"$name.status"
    echo "$name $status"
    cat "$name.stdout"
done
sha256sum $names ./*.stdout ./*.stderr ./*.status platform.txt >recording.sha256
sha256sum -c recording.sha256
