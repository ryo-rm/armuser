#!/bin/sh
set -eu
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/build/target}"
t=wasm32-wasip1
export RUSTFLAGS="-Clink-arg=--export-table -Clink-arg=--growable-table -Clink-arg=--export=armu_jit_step -Clink-arg=--export=armu_jit_slots -Clink-arg=--export=armu_aot_header -Clink-arg=--export=calloc -Clink-arg=--export=free"
build() {
    messages=$(cargo test --offline --locked --release --target "$t" -p "$1" --features "$2" --lib --no-run --message-format json-render-diagnostics) || return $?
    printf '%s\n' "$messages" | sed -n 's/.*"executable":"\([^"]*\)".*/\1/p'
}
producer=$(build armuser-core jit)
consumer=$(build armuser-core aot)
linux=$(build armuser-linux jit)
test -f "$producer" && test -f "$consumer" && test -f "$linux"
cp "$producer" "$CARGO_TARGET_DIR/producer.wasm"
cp "$consumer" "$CARGO_TARGET_DIR/consumer.wasm"
cp "$linux" "$CARGO_TARGET_DIR/linux.wasm"
