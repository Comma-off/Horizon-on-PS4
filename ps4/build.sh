#!/usr/bin/env bash
# Builds Horizon for the PS4: the C shim, the game (or the smoke test), then a fake-signed eboot.bin.
#
#   ps4/build.sh [--hello | --smoke] [--pkg]
#
#   --hello  build ps4/hello (a notification, to test packaging alone) instead of the game
#   --smoke  build ps4/smoke (toolchain test) instead of the game
#   --pkg    also make an installable .pkg (PkgTool.Core needs OpenSSL 1.1 in .ps4-sdk/openssl11/lib)
#
# JOBS (default 4) limits parallel compilers; PROFILE (default fast) picks the cargo profile.
# Output: .local/ps4-out/. The SDK and Rust toolchain are expected in .ps4-sdk/.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
K="$ROOT/.ps4-sdk"
B="$K/orbis-sdk-v1"
OUT="$ROOT/.local/ps4-out"
JOBS="${JOBS:-4}"
PROFILE="${PROFILE:-fast}"
APP=game
PKG=0
for arg in "$@"; do
  case "$arg" in
    --hello) APP=hello ;;
    --smoke) APP=smoke ;;
    --pkg) PKG=1 ;;
    *) echo "ps4/build.sh: unknown argument: $arg" >&2; exit 2 ;;
  esac
done
[ -f "$B/BUNDLE.txt" ] || { echo "ps4/build.sh: no PS4 SDK in $B" >&2; exit 1; }
mkdir -p "$OUT" "$K/lib"

# 1. The shim, with the SDK's own flags (orbis-compat's headers ahead of the SDK's).
for part in rust_orbis_shim horizon_rust_abi horizon_diag horizon_gpu_report horizon_gpu_edit horizon_screen horizon_heap horizon_links \
  horizon_malloc horizon_mremap horizon_threads; do
  clang --target=x86_64-pc-freebsd12-elf -O2 -Wall -fPIC -funwind-tables -march=btver2 \
    -D__PS4__ -DPS4 -D__ORBIS__ -D_BSD_SOURCE=1 -isysroot "$B/sdk" \
    -isystem "$B/orbis-compat/include" -isystem "$B/sdk/include" \
    -c "$ROOT/ps4/shim/$part.c" -o "$K/lib/$part.o"
done
rm -f "$K/lib/librust_orbis_shim.a.new"
ar rcsD "$K/lib/librust_orbis_shim.a.new" "$K/lib/rust_orbis_shim.o" \
  "$K/lib/horizon_rust_abi.o" "$K/lib/horizon_diag.o" "$K/lib/horizon_gpu_report.o" \
  "$K/lib/horizon_gpu_edit.o" "$K/lib/horizon_screen.o" "$K/lib/horizon_links.o" \
  "$K/lib/horizon_heap.o" "$K/lib/horizon_malloc.o" "$K/lib/horizon_mremap.o" "$K/lib/horizon_threads.o"
# Kept as it was when nothing changed, so `relink` below can go by its date.
if cmp -s "$K/lib/librust_orbis_shim.a.new" "$K/lib/librust_orbis_shim.a"; then
  rm "$K/lib/librust_orbis_shim.a.new"
else
  mv "$K/lib/librust_orbis_shim.a.new" "$K/lib/librust_orbis_shim.a"
fi

# The SDK's linker script, with the thread-local block a whole number of 32 bytes. create-fself
# marks it 32-byte aligned whatever the linker used, so the console would place it elsewhere than
# the code expects. orbis-ld.sh links with this copy.
sed -E -e 's/^(\t\.tls :) \{$/\1 ALIGN(0x20) {/' \
  -e 's/^(\t\t\*\(\.tbss \.tbss\.\*\);)$/\1\n\t\t. = ALIGN(0x20);/' \
  "$B/toolchain/orbis-tls.ld" > "$K/lib/horizon-tls.ld.new"
[ "$(grep -c 'ALIGN(0x20)' "$K/lib/horizon-tls.ld.new")" = 2 ] \
  || { echo "ps4/build.sh: could not align the linker script's .tls" >&2; exit 1; }
if cmp -s "$K/lib/horizon-tls.ld.new" "$K/lib/horizon-tls.ld"; then
  rm "$K/lib/horizon-tls.ld.new"
else
  mv "$K/lib/horizon-tls.ld.new" "$K/lib/horizon-tls.ld"
fi
# The SDK's platform library, with more room for the heap: 2.75 GiB rather than 1.5. The console
# gives a game 4.4 GiB of this memory. The graphics driver keeps 1 of them, and the heap takes 128 MiB
# at a time, as it needs it.
sed -E 's/^(constexpr uint32_t MaxCarves  = )12;$/\122;/' "$B/orbis-compat/src/orbis_mmap.cpp" \
  > "$K/lib/orbis_mmap.cpp"
grep -q 'MaxCarves  = 22;' "$K/lib/orbis_mmap.cpp" \
  || { echo "ps4/build.sh: could not raise the heap's limit" >&2; exit 1; }
clang++ --target=x86_64-pc-freebsd12-elf -isysroot "$B/sdk" -D__PS4__ -DPS4 -D__ORBIS__ \
  -D_BSD_SOURCE=1 -funwind-tables -isystem "$B/sdk/include/c++/v1" \
  -isystem "$B/orbis-compat/include" -isystem "$B/sdk/include" -include orbis_prefix.h \
  -std=c++17 -fPIC -O2 -Wall -c "$K/lib/orbis_mmap.cpp" -o "$K/lib/orbis_mmap.o"
cp "$B/orbis-compat/build/liborbis-compat.a" "$K/lib/liborbis-compat.a.new"
llvm-ar rD "$K/lib/liborbis-compat.a.new" "$K/lib/orbis_mmap.o"
if cmp -s "$K/lib/liborbis-compat.a.new" "$K/lib/liborbis-compat.a"; then
  rm "$K/lib/liborbis-compat.a.new"
else
  mv "$K/lib/liborbis-compat.a.new" "$K/lib/liborbis-compat.a"
fi
# Cargo doesn't know the linker's own inputs: `relink ELF SOURCE` makes it link ELF again when one
# of them is newer.
relink() {
  local input
  for input in "$K/lib/horizon-tls.ld" "$K/lib/librust_orbis_shim.a" "$K/lib/liborbis-compat.a" \
    "$ROOT/ps4/orbis-ld.sh" "$ROOT/ps4/shim/rust_abi.syms"; do
    if [ "$input" -nt "$1" ]; then touch "$2"; return; fi
  done
}

# 2. Rust. An empty RUSTFLAGS replaces .cargo/config.toml's desktop flags.
export RUSTUP_HOME="$K/rustup" CARGO_HOME="$K/cargo" PATH="$K/cargo/bin:$PATH" RUSTFLAGS=""
export CARGO_TARGET_X86_64_ORBIS_FREEBSD_LINKER="$ROOT/ps4/orbis-ld.sh"
export CC_x86_64_orbis_freebsd="$ROOT/ps4/orbis-cc.sh"
COMMON=(-j "$JOBS" -Z build-std=std,panic_abort -Z json-target-spec
  --target "$ROOT/ps4/x86_64-orbis-freebsd.json")
ATTRIBUTE=0
if [ "$APP" = hello ]; then
  NAME=horizon-ps4-hello TITLE_ID=HRZN26302 TITLE="Horizon hello"
  ELF="$OUT/$NAME.elf"
  clang --target=x86_64-pc-freebsd12-elf -O2 -Wall -fPIC -funwind-tables -isysroot "$B/sdk" \
    -isystem "$B/sdk/include" -c "$ROOT/ps4/hello/hello.c" -o "$OUT/$NAME.o"
  ld.lld -m elf_x86_64 -pie --script "$B/sdk/link.x" --eh-frame-hdr --no-rosegment \
    -L"$B/sdk/lib" "$OUT/$NAME.o" -lc -lkernel "$B/sdk/lib/crt1.o" -o "$ELF"
elif [ "$APP" = smoke ]; then
  NAME=horizon-ps4-smoke TITLE_ID=HRZN26301 TITLE="Horizon smoke test"
  ELF="$ROOT/.local/ps4-smoke-target/x86_64-orbis-freebsd/release/$NAME"
  relink "$ELF" "$ROOT/ps4/smoke/src/main.rs"
  cargo build "${COMMON[@]}" --release --manifest-path "$ROOT/ps4/smoke/Cargo.toml" \
    --target-dir "$ROOT/.local/ps4-smoke-target"
else
  NAME=horizon-client TITLE_ID=HRZN26300 TITLE="Horizon"
  # PS4 Pro support: without it a Pro runs the game at the base PS4's speed. And the console's own
  # confirm button in the system's dialogs: without it Cross cancels its keyboard.
  ATTRIBUTE=$((0x800000 | 0x20))
  cd "$ROOT"
  ELF="$ROOT/.local/ps4-target/x86_64-orbis-freebsd/$PROFILE/horizon-ps4-app"
  relink "$ELF" crates/horizon-ps4-app/src/main.rs
  cargo build "${COMMON[@]}" --profile "$PROFILE" -p horizon-ps4-app --bin horizon-ps4-app \
    --features console \
    --target-dir "$ROOT/.local/ps4-target"
fi

# 3. ELF -> Orbis ELF -> fake-signed eboot.bin. create-fself reads OO_PS4_TOOLCHAIN.
export OO_PS4_TOOLCHAIN="$B/sdk"
"$B/sdk/bin/linux/create-fself" -in="$ELF" -out="$OUT/$NAME.oelf" \
  -eboot="$OUT/$NAME-eboot.bin" --paid 0x3800000000000011
# What the console's loader insists on, and the thread-local layout above.
readelf -lW "$OUT/$NAME.oelf" | while read -r type _ vaddr _ _ memsz _; do
  case "$type" in
    LOAD) step=0x4000 size=0 ;;
    TLS) step=0x20 size=$memsz ;;
    *) continue ;;
  esac
  (( vaddr % step == 0 && size % step == 0 )) \
    || { echo "ps4/build.sh: misaligned $type segment at $vaddr" >&2; exit 1; }
  # Every thread gets a copy, out of a small pool: at 73 KiB the console ran some 18 threads.
  (( size <= 0x6000 )) \
    || { echo "ps4/build.sh: $((size)) bytes of thread-local variables; box the big ones" >&2
         exit 1; }
done
echo "eboot: $OUT/$NAME-eboot.bin"

# 4. Optional package.
if [ "$PKG" = 1 ]; then
  # Without this the SDK's script would fetch the library itself, over plain HTTP and unchecked.
  export PS4_PKGTOOL_OPENSSL_LIB="${PS4_PKGTOOL_OPENSSL_LIB:-$K/openssl11/lib}"
  [ -e "$PS4_PKGTOOL_OPENSSL_LIB/libssl.so.1.1" ] || {
    echo "ps4/build.sh: no libssl.so.1.1 in $PS4_PKGTOOL_OPENSSL_LIB (see README.md)" >&2; exit 1; }
  # The SDK's script always writes ATTRIBUTE 0: patched in a copy, so the SDK stays as downloaded.
  sed -E "s/^(sfo_set ATTRIBUTE +Integer 4 +)0$/\1$ATTRIBUTE/" \
    "$B/orbis-compat/scripts/ps4/make-pkg.sh" > "$OUT/make-pkg.sh"
  grep -qE "^sfo_set ATTRIBUTE +Integer 4 +$ATTRIBUTE\$" "$OUT/make-pkg.sh" \
    || { echo "ps4/build.sh: could not set the package's attributes" >&2; exit 1; }
  # OpenOrbis's stub modules. The console calls a package without them corrupted, and the SDK's
  # script leaves them out without a word.
  EXTRAS=()
  for module in sce_module/libc.prx sce_module/libSceFios2.prx sce_sys/about/right.sprx; do
    [ -f "$K/modules/$module" ] \
      || { echo "ps4/build.sh: no $K/modules/$module (see README.md)" >&2; exit 1; }
    EXTRAS+=(--extra "$K/modules/$module:$module")
  done
  # The tables a first start combines with the player's own download (docs/prepare-without-java.md).
  FACTS="$ROOT/.local/horizon-facts-26.3.zip"
  if [ "$APP" = game ]; then
    if [ -f "$FACTS" ]; then
      EXTRAS+=(--extra "$FACTS:assets/horizon-facts-26.3.zip")
    else
      echo "ps4/build.sh: no $FACTS: this package can't install the game files" >&2
    fi
    # The standard library that mods made of code share, beside the program, where the game looks.
    if [ -f "$K/modules/horizon-wasm-std.wasm" ]; then
      EXTRAS+=(--extra "$K/modules/horizon-wasm-std.wasm:horizon-wasm-std.wasm")
    else
      echo "ps4/build.sh: no $K/modules/horizon-wasm-std.wasm: this package can't run code mods" >&2
    fi
  fi
  [ "$APP" = hello ] || EXTRAS+=(--extra "$ROOT/ps4/sce_sys/pic1.png:sce_sys/pic1.png")
  bash "$OUT/make-pkg.sh" --eboot "$OUT/$NAME-eboot.bin" --out-dir "$OUT" \
    --title-id "$TITLE_ID" --title "$TITLE" --icon "$ROOT/ps4/sce_sys/icon0.png" --sdk "$B/sdk" \
    "${EXTRAS[@]}"
  # pic0.png is the same picture as pic1.png. With both, PkgTool.Core sizes the game's chunk hash
  # table wrongly and aborts ("Playgo Chunk hash file was not allocated enough space").
  PKG_FILE="$(readlink -f "$OUT/$TITLE_ID.pkg")"
  export LD_LIBRARY_PATH="$PS4_PKGTOOL_OPENSSL_LIB" DOTNET_SYSTEM_GLOBALIZATION_INVARIANT=1
  REPORT="$("$B/sdk/bin/linux/PkgTool.Core" pkg_validate "$PKG_FILE")"
  OK_LINES="$(grep -c '^\[OK\]' <<< "$REPORT" || true)"
  if [ "$OK_LINES" = 0 ] || grep '^\[' <<< "$REPORT" | grep -v '^\[OK\]' >&2; then
    echo "ps4/build.sh: $PKG_FILE failed validation" >&2; exit 1
  fi
  echo "validated: $OK_LINES checks passed"
fi
