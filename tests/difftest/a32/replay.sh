#!/bin/sh
# Run from the repository root with the seven returned files in the recording directory.
set -eu
# The default groups failures by form. --diagnose also prints the first difference in each failing case.
compiled=false
legacy=false
required=
while [ "$#" -gt 0 ]; do
    case "$1" in
        --compiled) compiled=true ;;
        --diagnose) export ARMUSER_A32_DIAGNOSE=1 ;;
        --v11) required=v11 ;;
        --v16) required=v16 ;;
        --v15) required=v15 ;;
        --v14) required=v14 ;;
        --v13) required=v13 ;;
        --v12) required=v12 ;;
        --legacy) legacy=true ;;
        *) break ;;
    esac
    shift
done
if [ -n "$required" ]; then
    dir=${1:-build/a32-recording-$required}
elif "$legacy"; then
    dir=${1:-build/a32-recording}
elif [ -f build/a32-recording-v16/recording.sha256 ]; then
    dir=${1:-build/a32-recording-v16}
elif [ -f build/a32-recording-v15/recording.sha256 ]; then
    dir=${1:-build/a32-recording-v15}
elif [ -f build/a32-recording-v14/recording.sha256 ]; then
    dir=${1:-build/a32-recording-v14}
elif [ -f build/a32-recording-v13/recording.sha256 ]; then
    dir=${1:-build/a32-recording-v13}
elif [ -f build/a32-recording-v12/recording.sha256 ]; then
    dir=${1:-build/a32-recording-v12}
elif [ -f build/a32-recording-v11/recording.sha256 ]; then
    dir=${1:-build/a32-recording-v11}
elif [ -f build/a32-recording-v10/recording.sha256 ]; then
    dir=${1:-build/a32-recording-v10}
elif [ -f build/a32-recording-v9/recording.sha256 ]; then
    dir=${1:-build/a32-recording-v9}
elif [ -f build/a32-recording-v8/recording.sha256 ]; then
    dir=${1:-build/a32-recording-v8}
else
    dir=${1:-build/a32-recording-v7}
fi
for f in vectors.bin cpu.txt hello hello.stdout thumb-hello thumb-hello.stdout recording.sha256; do
    test -s "$dir/$f" || { echo "Missing A32 Pi recording: $dir/$f" >&2; exit 1; }
done
dir=$(cd "$dir" && pwd)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/a32-replay.XXXXXXXX")
trap 'rm -rf "$tmp"' EXIT
trap 'exit 1' INT HUP TERM
export ARMUSER_A32_RECORDING="$dir" ARMUSER_A32_CORPUS="$tmp"
version=
for candidate in v4 v5 v6 v7 v8 v9 v10 v11 v12 v13 v14 v15 v16; do
    if [ "$(head -n 1 "$dir/recording.sha256")" = "$(head -n 1 "tests/difftest/a32/inputs-$candidate.sha256")" ]; then version=$candidate; break; fi
done
if [ -n "$required" ] && [ "$version" != "$required" ]; then
    echo "Expected a $required recording" >&2
    exit 1
fi
case "$legacy/$version" in
    true/v4) set -- --v4 ;;
    false/v5) set -- --v5 ;;
    false/v6) set -- ;;
    false/v7) set -- --v7 ;;
    false/v16) set -- --v16 ;;
    false/v15) set -- --v15 ;;
    false/v14) set -- --v14 ;;
    false/v13) set -- --v13 ;;
    false/v12) set -- --v12 ;;
    false/v11) set -- --v11 ;;
    false/v10) set -- --v10 ;;
    false/v9) set -- --v9 ;;
    false/v8) set -- --v8 ;;
    false/v4) echo 'Scalar VFP requires a v5 or later recording' >&2; exit 1 ;;
    *) echo 'Unknown or incompatible A32 recording' >&2; exit 1 ;;
esac
echo "Replaying AArch32 $version recording"
export ARMUSER_A32_FORMAT="$version"
node tests/difftest/a32/gen.ts "$tmp" "$@"
(cd "$tmp" && shasum -a 256 corpus.bin forms.txt) > "$tmp/manifest"
cmp "tests/difftest/a32/inputs-$version.sha256" "$tmp/manifest" || { echo "A32 $version corpus or form index changed" >&2; exit 1; }
# A legacy run may have left regenerated inputs next to the seven returned files.
# Only the regenerated, pinned inputs participate in this comparison.
{
    (cd "$dir" && shasum -a 256 vectors.bin cpu.txt hello hello.stdout thumb-hello thumb-hello.stdout)
    if [ "$version" = v4 ] || [ "$version" = v5 ]; then
        cat "tests/difftest/a32/recorder-$version.sha256"
    elif [ "$version" = v8 ] || [ "$version" = v9 ] || [ "$version" = v10 ]; then
        cat tests/difftest/a32/recorder-v8-v10.sha256
    elif [ "$version" = v11 ] || [ "$version" = v12 ]; then
        cat tests/difftest/a32/recorder-v11-v12.sha256
    elif [ "$version" = v13 ]; then
        cat tests/difftest/a32/recorder-v13.sha256
    elif [ "$version" != v14 ] && [ "$version" != v15 ] && [ "$version" != v16 ]; then
        cat tests/difftest/a32/recorder-v6-v7.sha256
    else
        (cd tests/difftest/a32 && shasum -a 256 record.c record.sh stop-check.h)
    fi
    (cd tests/e2e/a32 && shasum -a 256 hello.S hello.ld thumb-hello.S)
} >> "$tmp/manifest"
cmp "$dir/recording.sha256" "$tmp/manifest" || { echo 'A32 recording provenance mismatch' >&2; exit 1; }

run_one() {
    capture=
    if [ -n "${ARMUSER_A32_DIAGNOSE:-}" ]; then capture=--nocapture; fi
    if ! cargo test --offline --locked -p "$1" --features aarch32 --test "$2" -- $capture --ignored --exact "$3" > "$tmp/log" 2>&1; then
        cat "$tmp/log" >&2
        exit 1
    fi
    cat "$tmp/log"
    grep -Fqx "test $3 ... ok" "$tmp/log" && grep -q '^test result: ok\. 1 passed; 0 failed;' "$tmp/log" ||
        { echo "A32 replay requires one passing $3 test" >&2; exit 1; }
}
if "$compiled"; then
    sh tests/difftest/a32/compiled.sh
    exit
fi
run_one armuser-core a32_replay pi_vectors
run_one armuser-elf a32_hello pi_hello
