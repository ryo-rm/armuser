#!/bin/sh
# drop_builtin_mem.sh LLVM_BIN ARCHIVE... : removes the weak memcpy, memmove, memset, memcmp and bcmp of compiler_builtins from wasm static libraries.
# Left in, they win over the C library in the embedder's link and are slower than its versions. The references stay and the embedder's libc answers them.
# It stops with an error if a member holding one of them defines anything else, because deleting that member would then remove more than intended.
set -eu
BIN=${1:?llvm bin directory}; shift
# A missing tool would read as an archive with no such member, and the check below would pass: stop instead.
for T in llvm-nm llvm-ar; do [ -x "$BIN/$T" ] || { echo "drop_builtin_mem.sh: no $BIN/$T" >&2; exit 1; }; done
for AR in "$@"; do
  [ -f "$AR" ] || { echo "drop_builtin_mem.sh: no archive $AR" >&2; exit 1; }
  # Into a file, not a pipe: the status of llvm-nm must stop the script (sh has no pipefail).
  "$BIN/llvm-nm" -A --defined-only "$AR" > "$AR.nm" || { rm -f "$AR.nm"; echo "drop_builtin_mem.sh: llvm-nm failed on $AR" >&2; exit 1; }
  awk '
    NF == 4 && $3 !~ /^[dD]$/ {
      m = $1; sub(/^[^:]*:/, "", m); sub(/:$/, "", m); sym[m] = sym[m] " " $4
      if ($4 ~ /^(memcpy|memmove|memset|memcmp|bcmp)$/) mem[m] = 1
    }
    END { for (m in mem) { n = split(sym[m], s, " "); if (n != 1) { print "ERR " m; exit 0 } print m } }' "$AR.nm" > "$AR.members"
  rm -f "$AR.nm"
  if grep -q '^ERR' "$AR.members"; then echo "drop_builtin_mem.sh: a member of $AR holds more than one symbol ($(grep '^ERR' "$AR.members"))" >&2; rm -f "$AR.members"; exit 1; fi
  while read -r M; do "$BIN/llvm-ar" d "$AR" "$M"; done < "$AR.members"
  rm -f "$AR.members"
  "$BIN/llvm-nm" --defined-only "$AR" > "$AR.nm" || { rm -f "$AR.nm"; echo "drop_builtin_mem.sh: llvm-nm failed on $AR" >&2; exit 1; }
  if grep -Eq ' [A-Za-z] (memcpy|memmove|memset|memcmp|bcmp)$' "$AR.nm"; then
    rm -f "$AR.nm"; echo "drop_builtin_mem.sh: $AR still defines a mem function" >&2; exit 1
  fi
  rm -f "$AR.nm"
done
