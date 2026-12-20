#!/usr/bin/env bash
# PlayStation 4 (Orbis OS) linker wrapper for Cargo / rustc (`x86_64-orbis-freebsd`).
# Links Rust artifacts against orbis-sdk-v1 (OpenOrbis + orbis-compat + ps4-vkloader + Mesa RADV Vulkan).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
ROOT_DIR="$(cd "$SCRIPT_DIR/.." && pwd -P)"
BUNDLE="$ROOT_DIR/.ps4-sdk/orbis-sdk-v1"
SDK="$BUNDLE/sdk"
COMPAT="$BUNDLE/orbis-compat"
MESA_BUILD="$BUNDLE/mesa/build-orbis"
PS4_LIBDIR="$ROOT_DIR/.ps4-sdk/lib"

# Filter out host FreeBSD/Linux dynamic libraries & cc-driver flags that rustc injects
ARGS=()
SKIP_NEXT=0
for arg in "$@"; do
  if [ "$SKIP_NEXT" -eq 1 ]; then
    SKIP_NEXT=0
    continue
  fi
  case "$arg" in
    -m64|-pie|-shared|-nodefaultlibs|-nostartfiles|-nostdlib|-static-pie|-static|--gc-sections|-Wl,--gc-sections)
      continue
      ;;
    -Wl,--as-needed|-Wl,-Bdynamic|-Wl,-Bstatic|-Bdynamic|-Bstatic|--as-needed|--eh-frame-hdr)
      continue
      ;;
    -z)
      SKIP_NEXT=1
      continue
      ;;
    -Wl,-z,relro|-Wl,-z,now|-Wl,--eh-frame-hdr|-Wl,-z,norelro)
      continue
      ;;
    -Wl,*)
      # Unpack comma-separated -Wl,... options for ld.lld
      IFS=',' read -ra WL_PARTS <<< "${arg#-Wl,}"
      for part in "${WL_PARTS[@]}"; do
        case "$part" in
          --as-needed|-Bdynamic|-Bstatic|-z|relro|now|--eh-frame-hdr|-rpath*)
            continue
            ;;
          *)
            ARGS+=("$part")
            ;;
        esac
      done
      ;;
    -lutil|-lrt|-lexecinfo|-lpthread|-lgcc_s|-lc|-lm|-ldl|-lSystem|-lkvm|-lmemstat|-lprocstat|-ldevstat)
      continue
      ;;
    -L/usr/*|-L/lib*)
      continue
      ;;
    *)
      ARGS+=("$arg")
      ;;
  esac
done

# Rust's objects get their own version of some system functions: see shim/horizon_rust_abi.c.
RENAMED="$(mktemp -d)"
trap 'rm -rf "$RENAMED"' EXIT
for i in "${!ARGS[@]}"; do
  case "${ARGS[$i]}" in
    *.o|*.rlib)
      copy="$RENAMED/$i-$(basename "${ARGS[$i]}")"
      llvm-objcopy --redefine-syms="$SCRIPT_DIR/shim/rust_abi.syms" "${ARGS[$i]}" "$copy"
      ARGS[$i]="$copy"
      ;;
  esac
done

ZLIB_ARCHIVE="$(ls "$MESA_BUILD"/subprojects/zlib-*/libz.a | head -n 1)"

# wasmtime asks for these two libunwind functions weakly and registers frames one by one when
# they are null. The SDK's libunwind has neither, and create-fself refuses undefined symbols, weak
# or not: define them as null. (A do-nothing stub would make wasmtime skip its fallback.)
ld.lld \
  -m elf_x86_64 \
  --wrap=sceVideoOutOpen --wrap=exit --wrap=_write --wrap=_writev --wrap=mesa_log --wrap=ac_compute_late_alloc \
  --wrap=sceGnmSubmitCommandBuffers \
  --wrap=scePthreadCreate --wrap=pthread_join --wrap=pthread_detach \
  --defsym=__unw_add_dynamic_eh_frame_section=0 \
  --defsym=__unw_remove_dynamic_eh_frame_section=0 \
  -pie \
  -z relro \
  --script="$PS4_LIBDIR/horizon-tls.ld" \
  --eh-frame-hdr \
  --no-rosegment \
  --whole-archive "$PS4_LIBDIR/liborbis-compat.a" --no-whole-archive \
  "${ARGS[@]}" \
  --whole-archive "$PS4_LIBDIR/librust_orbis_shim.a" --no-whole-archive \
  "$PS4_LIBDIR/libps4-vkloader.a" \
  --whole-archive "$MESA_BUILD/src/amd/vulkan/libvulkan_radeon.a" --no-whole-archive \
  "$ZLIB_ARCHIVE" \
  -L"$SDK/lib" \
  -lSceVideoOut \
  -lSceGnmDriver \
  -lSceAudioOut \
  -lScePad \
  -lSceUserService \
  -lSceSystemService \
  -lSceSysmodule \
  -lSceImeDialog \
  -lSceCommonDialog \
  -lSceNet \
  -lSceNetCtl \
  -lSceHttp \
  -lSceSsl \
  -lc \
  -lkernel \
  -lc++ \
  -lc++abi \
  "$SDK/lib/libclang_rt.builtins-x86_64.a" \
  "$SDK/lib/crt1.o"
