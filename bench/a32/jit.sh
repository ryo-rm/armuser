#!/bin/sh
# Run bench/a32/run.sh first to assemble the two loop binaries.
set -eu
export CARGO_TARGET_DIR="$PWD/build/target"
t=wasm32-wasip1
cargo build --release --target "$t" -p armuser-core --features jit
rustc --edition=2021 -Cpanic=abort -O -Clto --target "$t" --cfg compiled \
  -Clink-arg=--export-table -Clink-arg=--growable-table -Clink-arg=--export=armu_jit_step -Clink-arg=--export=armu_jit_slots \
  --extern armuser_core="$CARGO_TARGET_DIR/$t/release/libarmuser_core.rlib" -o build/loops/jit.wasm bench/a32/run.rs
echo 'Wall ns/instruction'
node bench/a32/jit.mjs
echo 'Thread CPU ns/instruction'
node bench/a32/jit.mjs --cpu
