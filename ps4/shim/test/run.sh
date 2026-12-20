#!/usr/bin/env bash
# Tests the console's file layer and heap on this PC, in a scratch folder.
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
SCRATCH="$(mktemp -d)"
trap 'rm -rf "$SCRATCH"' EXIT
mkdir "$SCRATCH/files"
# The parts for sockets and the log aren't run, so what they need of the console may be missing.
clang -D_GNU_SOURCE -DHORIZON_ABI_HOST_TEST -I"$HERE" -g -Wall -Wno-unused-function \
  -fsanitize=address,undefined "$HERE/links.c" "$HERE/../horizon_links.c" \
  -Wl,--unresolved-symbols=ignore-all -o "$SCRATCH/links"
"$SCRATCH/links" "$SCRATCH/files"

clang -O2 -g -Wall -fno-builtin -mcmodel=large -fno-pie -no-pie "$HERE/malloc.c" \
  "$HERE/../horizon_malloc.c" "$HERE/../horizon_heap.c" "$HERE/../horizon_mremap.c" -lpthread \
  -o "$SCRATCH/malloc"
"$SCRATCH/malloc"
