#!/bin/sh
# Records what outside.c prints on a Linux arm64 kernel with AArch32 execution and 4 KiB pages. Run it in a fresh directory that holds record.sh and the two
# programs outside-arm and outside-thumb, which the arm_linux_guests target builds, as a user that may run sudo without a password: the sender unshares its
# pid namespace, which takes CAP_SYS_ADMIN. Then
#   tar -czf a32-outside-recording.tar.gz a32-outside-recording
# Review the output, then copy a32-outside-recording/recording.sha256 to tests/unit/linux/arm-eabi-outside.sha256 and configure with
# -DARMUSER_A32_OUTSIDE_GUESTS=/absolute/path/to/a32-outside-recording.
set -eu
cd "$(dirname "$0")"
export LC_ALL=C
test "$(uname -m)" = aarch64
test "$(getconf PAGESIZE)" = 4096
out=a32-outside-recording
mkdir "$out"
cp outside-arm outside-thumb "$out"
cd "$out"
chmod +x outside-arm outside-thumb
uname -srm >platform.txt
ulimit -c 0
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
sha256sum outside-arm outside-thumb ./*.stdout ./*.stderr ./*.status platform.txt >recording.sha256
sha256sum -c recording.sha256
