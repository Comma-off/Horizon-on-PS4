#!/usr/bin/env bash
# The C compiler for crates that build C for the PS4 (cc-rs: mimalloc, ring, wasmtime).
# Without it they use the host's compiler and glibc headers: the result links, or nearly,
# but has Linux's struct layouts and system calls.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
B="$ROOT/.ps4-sdk/orbis-sdk-v1"
ARGS=()
SKIP=0
for arg in "$@"; do
  if [ "$SKIP" = 1 ]; then SKIP=0; continue; fi
  case "$arg" in
    --target=*) ;;             # cc-rs doesn't know this target's name
    -target|--target) SKIP=1 ;;
    *) ARGS+=("$arg") ;;
  esac
done
exec clang --target=x86_64-pc-freebsd12-elf "${ARGS[@]}" -fPIC -funwind-tables -march=btver2 \
  -D__PS4__ -DPS4 -D__ORBIS__ -D_BSD_SOURCE=1 -isysroot "$B/sdk" \
  -isystem "$B/orbis-compat/include" -isystem "$B/sdk/include" \
  -include "$ROOT/ps4/shim/orbis_cc_extra.h"
