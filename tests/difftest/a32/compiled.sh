#!/bin/sh
set -eu
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/build/target}"
cat tests/difftest/a32/inline.txt > "$ARMUSER_A32_CORPUS/inline.txt"
case "$ARMUSER_A32_FORMAT" in
    v12) cat tests/difftest/a32/inline-v12.txt >> "$ARMUSER_A32_CORPUS/inline.txt" ;;
    v13) cat tests/difftest/a32/inline-v12.txt tests/difftest/a32/inline-v13.txt >> "$ARMUSER_A32_CORPUS/inline.txt" ;;
    v14) cat tests/difftest/a32/inline-v12.txt tests/difftest/a32/inline-v13.txt tests/difftest/a32/inline-v14.txt >> "$ARMUSER_A32_CORPUS/inline.txt" ;;
    v15 | v16) cat tests/difftest/a32/inline-v12.txt tests/difftest/a32/inline-v13.txt tests/difftest/a32/inline-v14.txt tests/difftest/a32/inline-v15.txt >> "$ARMUSER_A32_CORPUS/inline.txt" ;;
esac
t=wasm32-wasip1
cargo rustc --offline --locked --release --target "$t" -p armuser-core --features jit -- --cfg armuser_a32_replay
rustc --edition=2021 -Cpanic=abort -O --target "$t" --cfg armuser_a32_replay \
  -Clink-arg=--export-table -Clink-arg=--growable-table -Clink-arg=--export=armu_jit_step -Clink-arg=--export=armu_jit_slots \
  --extern armuser_core="$CARGO_TARGET_DIR/$t/release/libarmuser_core.rlib" -o "$CARGO_TARGET_DIR/replay.wasm" crates/core/tests/a32_replay.rs
exec node bench/a32/jit.mjs --replay
