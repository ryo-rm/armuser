#!/bin/bash
# replay.sh VECTORS WORKDIR : replay the recorded oracle vectors natively and as wasm32 under node (same core source); both must be GREEN. EM_CACHE is created inside WORKDIR. Foreground, parallelism 2 at most.
set -e
H=$(cd "$(dirname "$0")" && pwd); V=${1:?vectors.bin}; W=${2:?workdir}; mkdir -p $W; W=$(cd $W && pwd); V=$(cd "$(dirname "$V")" && pwd)/$(basename "$V")
export EM_CACHE=$W/emcache EMCC_CORES=2
$H/build.sh replay native $W/replay_native
$H/build.sh replay wasm $W/replay_wasm.cjs
set -o pipefail   # exit status = the replays' (non-zero on any mismatch); deadline.sh: a replay that never ends is RED
$H/deadline.sh ${REPLAY_DEADLINE:-1800} $W/replay_native $V $W/forms_native.tsv | tee $W/native.out
$H/deadline.sh ${REPLAY_DEADLINE:-1800} node $W/replay_wasm.cjs $V $W/forms_wasm.tsv | tee $W/wasm.out
echo "REPLAY GREEN"
