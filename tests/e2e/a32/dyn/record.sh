#!/bin/sh
# Debian arm64 with AArch32 EL0 and 4 KiB pages. Install with armhf multiarch:
# gcc-arm-linux-gnueabihf g++-arm-linux-gnueabihf libc6-dev-armhf-cross
# libc6:armhf libstdc++6:armhf libgcc-s1:armhf binutils-arm-linux-gnueabihf
set -eu
cd "$(dirname "$0")"
export LC_ALL=C
test "$(uname -m)" = aarch64
test "$(getconf PAGESIZE)" = 4096
loader=/lib/ld-linux-armhf.so.3
libs=/lib/arm-linux-gnueabihf
test -x "$loader"
out=a32-dyn-recording
mkdir "$out"
mkdir "$out/lib"
cc=arm-linux-gnueabihf-gcc
cxx=arm-linux-gnueabihf-g++
flags="-O2 -fno-builtin -Wall -Wextra -Werror -march=armv7-a -mfpu=vfpv3-d16 -mfloat-abi=hard"
"$cc" $flags -fPIC -c objects.c -o "$out/objects.o"
for name in hello unwind math lookup auxv thread contention; do
    case "$name" in
        hello) set -- "$cc" -marm -fno-pie -no-pie hello.c ;;
        unwind) set -- "$cxx" -std=c++17 -mthumb -fPIE -pie unwind.cpp ;;
        math) set -- "$cc" -marm -fPIE -pie math.c -lm ;;
        thread|contention) set -- "$cc" -mthumb -fPIE -pie "$name.c" -pthread ;;
        *) set -- "$cc" -mthumb -fPIE -pie "$name.c" ;;
    esac
    "$@" $flags "$out/objects.o" -ldl -o "$out/$name"
    arm-linux-gnueabihf-readelf -l "$out/$name" | grep -F "Requesting program interpreter: $loader]"
done
rm "$out/objects.o"
cd "$out"
failed=0
for name in hello unwind math lookup auxv thread contention; do
    status=0
    env -i LC_ALL=C LD_LIBRARY_PATH="$libs" "./$name" >"$name.stdout" 2>"$name.objects" || status=$?
    echo "$status" >"$name.status"
    if test "$status" != 0; then
        echo "$name failed ($status)" >&2
        failed=1
        continue
    fi
    grep -Fx "$loader" "$name.objects"
    grep -Fx "$libs/libc.so.6" "$name.objects"
    while IFS= read -r path; do
        case "$path" in
            "$loader"|"$libs"/*) ;;
            *) echo "Unexpected object or diagnostic: $path" >&2; exit 1 ;;
        esac
        dest=lib/${path##*/}
        if test -f "$dest"; then cmp "$path" "$dest"; else cp -L "$path" "$dest"; fi
    done <"$name.objects"
done
test "$failed" = 0
grep -Fx "$libs/libm.so.6" lookup.objects
grep -Fx "$libs/libstdc++.so.6" unwind.objects
sha256sum hello unwind math lookup auxv thread contention ./*.stdout ./*.status ./*.objects lib/* >recording.sha256
sha256sum -c recording.sha256
