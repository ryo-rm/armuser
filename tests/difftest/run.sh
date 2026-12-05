#!/bin/bash
# run.sh WORKDIR [seed [ONLY...]] : build, generate the corpus, run the gate (the host CPU as the oracle vs the armuser core) in shards (forms split round-robin), two processes at a time, record oracle vectors (12 per form,
# every NaN trial of the "nan" lines) in WORKDIR/g/vectors.bin (merge_vectors.ts), write WORKDIR/g/gate_forms.tsv + summary.txt. Foreground. Then: replay.sh WORKDIR/g/vectors.bin WORKDIR/replay.
# ONLY limits the run to the forms of some spec leaves, for work on one class of instructions: each selector is a feature (FEAT_LSE) or a regular expression for a whole
# leaf name or mnemonic of the Arm spec (ldadd.*, FRINT32X_S_floatdp1); gen.ts documents them. Such a run uses the same generator, runner and report, prints the status of
# every form, checks only its own forms against the baseline, starts from an empty WORKDIR/g each time, and builds into WORKDIR/cargo, so several may run at once:
#   tests/difftest/run.sh WORKDIR 1 FEAT_LSE
# Inputs: ARMUSER_LLVM_MC (environment, no default; unset or another binary is RED) = the llvm-mc of LLVM 24.0.0git (the version it prints), checked by its hash below. The
# corpus inputs (remill's AArch64 tests and two Android libraries) and the Arm instruction JSON are downloaded into build/ext and checked by hash with
# cmake/fetch.cmake, and unpacked into WORKDIR/inputs; ARMUSER_A64_SPEC replaces the JSON with a file of the same hash.
# The oracle is the CPU of the host: an AArch64 host under macOS or Linux (oracle_host.h; build.sh names any other host, which can only replay). A host that does
# not report a feature lists its forms as NOTCOMPARABLE with the feature's name; they are never GREEN, and a form GREEN in the baseline that is NOTCOMPARABLE is RED (that host needs its own baseline).
# Linux arm64 needs clang++, cargo with the toolchain of rust-toolchain.toml, node and perl; replay.sh also needs em++. The pinned llvm-mc is
# a macOS program, so a Linux host takes the corpus from a host that has it, in place of the three inputs: ARMUSER_CORPUS = the WORKDIR/g/corpus.tsv of a run of
# this script (or of gen.ts alone) with the same seed and selectors, which must be given again, and its corpus.inputs beside it (gen.ts writes the seed, the selectors and the
# sha256 of the corpus): a missing file, other seed or selectors, or a changed corpus is RED:
#   ARMUSER_CORPUS=corpus.tsv tests/difftest/run.sh WORKDIR 1 FEAT_LSE
# The corpus is a function of the inputs, the seed and the selectors, and the oracle vectors of one host replay on every other (replay.sh).
set -e -o pipefail
H=$(cd "$(dirname "$0")" && pwd); W=${1:?workdir}; SEED=${2:-1}; ONLY="${*:3}"; mkdir -p $W; W=$(cd $W && pwd)
if [ -n "${ARMUSER_CORPUS:-}" ]; then
  [ -f "$ARMUSER_CORPUS" ] || { echo "RED: ARMUSER_CORPUS=$ARMUSER_CORPUS does not exist"; exit 1; }
  CORPUS=$(cd "$(dirname "$ARMUSER_CORPUS")" && pwd)/$(basename "$ARMUSER_CORPUS")
  IN=$(dirname "$CORPUS")/corpus.inputs
  [ -f "$IN" ] || { echo "RED: $IN does not exist (gen.ts writes it beside corpus.tsv); the seed and selectors of the corpus are unknown"; exit 1; }
  field() { awk -F'\t' -v k="$1" '$1 == k { print $2 }' "$IN"; }
  WANTSEL=$(printf '%s' "$ONLY" | tr -s ' ,\t' ' ' | sed 's/^ //; s/ $//')
  [ "$(field seed)" = "$SEED" ] && [ "$(field selectors)" = "$WANTSEL" ] || { echo "RED: the corpus was made with seed '$(field seed)' and selectors '$(field selectors)', this run has seed '$SEED' and selectors '$WANTSEL'"; exit 1; }
  [ "$(field corpus_sha256)" = "$(cmake -E sha256sum "$CORPUS" | cut -d' ' -f1)" ] || { echo "RED: $CORPUS differs from the corpus recorded in $IN"; exit 1; }
  [ "$CORPUS" != "$W/g/corpus.tsv" ] || { echo "RED: ARMUSER_CORPUS is the corpus of this WORKDIR, which the run replaces"; exit 1; }
else
  : "${ARMUSER_LLVM_MC:?RED: ARMUSER_LLVM_MC is not set}"
  # llvm-mc of LLVM 24.0.0git: the toolchain of the build does not ship llvm-mc, so the binary is named by its hash.
  [ "$(cmake -E sha256sum "$ARMUSER_LLVM_MC" | cut -d' ' -f1)" = eeb06ea227701369719279bb5767cd331a36030dccd53b524cf5302b257f60c7 ] || { echo "RED: ARMUSER_LLVM_MC is not the expected llvm-mc (LLVM 24.0.0git)"; exit 1; }
  EXT=$H/../../build/ext
  fetch() { cmake -DFILE="$EXT/$1" -DURL="$2" -DSHA256="$3" -P "$H/../../cmake/fetch.cmake" || { echo "RED: $1 could not be fetched"; exit 1; }; }
  # remill's tests of the AArch64 instructions (Apache-2.0), in the source archive of elfconv at one commit.
  fetch remill-elfconv-8bfe808.tar.gz https://codeload.github.com/yomaytk/elfconv/tar.gz/8bfe808601181678ab3ec7b17d52646e2d47fe02 5d22362743291c2ddcac198abb9cd9edcbc06593f7267b3f7087419cc2396e0f
  # Two AArch64 libraries of compiled code (Apache-2.0), in the Android archives that ship them.
  fetch secp256k1-kmp-jni-android-0.19.0.aar https://repo1.maven.org/maven2/fr/acinq/secp256k1/secp256k1-kmp-jni-android/0.19.0/secp256k1-kmp-jni-android-0.19.0.aar e0a74de1cb8966a934623aac7fb52194039ef2e82774f252e363ea2594c281cd
  fetch sqlite-bundled-android-2.7.0.aar https://dl.google.com/android/maven2/androidx/sqlite/sqlite-bundled-android/2.7.0/sqlite-bundled-android-2.7.0.aar 764f9fda6607e5568a2181294370a3a859a3c95b7a70961d411ef9cee5a611a2
  # Arm's machine-readable instruction description (AARCHMRS, BSD-3-Clause), as cmake/generated.cmake names it.
  A64_SHA256=ef75f3ec02df1b9b9c0612f4ea259d6710ac3de686b097d8f9c83d1d97aa800a
  if [ -z "${ARMUSER_A64_SPEC:-}" ]; then
    fetch aarchmrs-Instructions.json "https://kernel.googlesource.com/pub/scm/linux/kernel/git/maz/AARCHMRS/+/1346b16d47619400448f3cb6d4f22d62d3b76848/Instructions.json?format=TEXT" $A64_SHA256
    export ARMUSER_A64_SPEC=$EXT/aarchmrs-Instructions.json
  fi
  [ "$(cmake -E sha256sum "$ARMUSER_A64_SPEC" | cut -d' ' -f1)" = $A64_SHA256 ] || { echo "RED: ARMUSER_A64_SPEC is not the pinned Instructions.json"; exit 1; }
  rm -rf $W/inputs; mkdir -p $W/inputs/elf
  (cd $W/inputs && cmake -E tar xf $EXT/remill-elfconv-8bfe808.tar.gz elfconv-8bfe808601181678ab3ec7b17d52646e2d47fe02/backend/remill/tests/AArch64)
  (cd $W/inputs/elf && cmake -E tar xf $EXT/secp256k1-kmp-jni-android-0.19.0.aar jni/arm64-v8a/libsecp256k1-jni.so && cmake -E tar xf $EXT/sqlite-bundled-android-2.7.0.aar jni/arm64-v8a/libsqliteJni.so)
  export ARMUSER_REMILL_TESTS=$W/inputs/elfconv-8bfe808601181678ab3ec7b17d52646e2d47fe02/backend/remill/tests/AArch64 ARMUSER_ELF_CORPUS=$W/inputs/elf/jni/arm64-v8a
fi
SHARDS=4; SUBSET=
if [ -n "$ONLY" ]; then SHARDS=2; SUBSET=subset; export ARMUSER_CARGO_DIR=${ARMUSER_CARGO_DIR:-$W/cargo}; rm -rf $W/g; fi
if [ -n "${CORPUS:-}" ]; then mkdir -p $W/g; cmp -s "$CORPUS" $W/g/corpus.tsv || { rm -rf $W/g; mkdir -p $W/g; cp "$CORPUS" $W/g/corpus.tsv; cp "$IN" $W/g/corpus.inputs; }; fi
# resumable: a step whose output exists is skipped (a run killed by a foreground timeout is continued by running it again with the same WORKDIR)
$H/build.sh difftest native $W/difftest
[ -f $W/g/corpus.tsv ] || node $H/gen.ts $W/g $W/difftest 8000000 $SEED "$ONLY"
# the k-th form met in the corpus goes to part k mod SHARDS, with all its lines
[ -f $W/g/corpus$((SHARDS - 1)).tsv ] || awk -F'\t' -v d=$W/g -v n=$SHARDS 'BEGIN { for (i = 0; i < n; i++) printf "" > (d "/corpus" i ".tsv") }
  !($2 in part) { part[$2] = forms++ % n } { print > (d "/corpus" part[$2] ".tsv") }' $W/g/corpus.tsv
# A part that dies has no results, and the run has no verdict but RED: it names the part and the signal or status that ended it, after the other part of the
# wave has ended (no process outlives the script). results$i.tsv exists only for a part that ended well, so the same command runs the dead part again.
command rm -f $W/g/summary.txt   # a verdict of an earlier run must not survive a run that ends without one
for wave in $(seq 0 2 $((SHARDS - 1))); do
  P=; BAD=
  for i in $wave $((wave + 1)); do
    [ -f $W/g/results$i.tsv ] && continue
    (cd $W/g && ../difftest corpus$i.tsv results$i.part fail$i.txt 20 200 $SEED vectors$i.bin 12 && mv results$i.part results$i.tsv) & P="$P $i:$!"
  done
  for ip in $P; do
    rc=0; wait ${ip#*:} || rc=$?
    [ $rc = 0 ] || BAD="$BAD, part ${ip%:*} of $SHARDS (corpus${ip%:*}.tsv) $(if [ $rc -gt 128 ]; then echo "was killed by signal $((rc - 128)) (SIG$(kill -l $((rc - 128))))"; else echo "ended with status $rc"; fi)"
  done
  [ -z "$BAD" ] || { echo "GATE RED: ${BAD#, }" | tee $W/g/summary.txt; exit 1; }
done
head -1 $W/g/results0.tsv > $W/g/results.tsv; for i in $(seq 0 $((SHARDS - 1))); do tail -n +2 $W/g/results$i.tsv >> $W/g/results.tsv; cat $W/g/fail$i.txt; done > $W/g/fail.txt
node $H/merge_vectors.ts $W/g/vectors.bin $(for i in $(seq 0 $((SHARDS - 1))); do echo $W/g/vectors$i.bin; done) || { echo "GATE RED: merge_vectors.ts ended with status $?" | tee $W/g/summary.txt; exit 1; }
node $H/report.ts $W/g/results.tsv $W/g/gate $H/gate_baseline.tsv $SUBSET | tee $W/g/summary.txt   # exit status = report.ts's (pipefail): non-zero on any RED, NODATA or baseline regression
