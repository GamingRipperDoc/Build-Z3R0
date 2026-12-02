#!/bin/bash
# Fetches and builds what the Linux path needs, all under linux/local/. See README.md.
# usage: setup.sh [tools|sdk|dlls|vkd3d|wine|prefix|victory]...   (no argument: all, in that order)
set -euo pipefail
source "$(dirname "$(readlink -f "$0")")/env.sh"
sys=$WINEPREFIX/drive_c/windows/system32

VKD3D=(https://github.com/HansKristian-Work/vkd3d-proton 71cae091b06571e51446cf2a937f0b04c237c04d)
WINE=(https://gitlab.winehq.org/wine/wine.git)
XWIN=(https://github.com/Jake-Shadle/xwin/releases/download/0.10.0/xwin-0.10.0-x86_64-unknown-linux-musl.tar.gz d870eb4b2f390878af6da1ccd3cf321d22fcb72720984853b4be732ae597fc88)
DXC=(https://github.com/microsoft/DirectXShaderCompiler/releases/download/v1.9.2609/dxc_2026_09_29.zip ad31b1fc8443175d204f77a611fdb3ef2ec42759bdc2f1167368de24a4a7e7f1)
DXVK=(https://github.com/doitsujin/dxvk/releases/download/v3.1.1/dxvk-3.1.1.tar.gz 40565b4a724aadc4433fa4e010b4b23916d9b1f1baeee64e17186db94f54e608)
D3DCOMPILER=(https://raw.githubusercontent.com/mozilla/fxc2/9aba9b11079303d5577e0e3eb455f4d00f3b5946/dll/d3dcompiler_47.dll 4432bbd1a390874f3f0a503d45cc48d346abc3a8c0213c289f4b615bf0ee84f3)

logged() {
  local log=$deps/$1.log
  shift
  if ! "$@" >>"$log" 2>&1; then
    tail -n 30 "$log"
    exit 1
  fi
}

# fetch URL SHA256 DEST: downloads only when DEST is missing or has another hash; refuses a file with another hash.
fetch() {
  local url=$1 sum=$2 to=$3
  if [ -f "$to" ] && echo "$sum  $to" | sha256sum -c --status; then return; fi
  mkdir -p "$(dirname "$to")"
  echo "fetching $(basename "$to")"
  curl -fL --retry 3 -sS -o "$to.part" "$url"
  if ! echo "$sum  $to.part" | sha256sum -c --status; then
    rm -f "$to.part"
    echo "$url is not the file expected"
    exit 1
  fi
  mv "$to.part" "$to"
}

step_tools() {
  local missing=() t
  for t in git curl unzip tar python3 ninja glslangValidator clang-cl lld-link llvm-lib gcc \
           x86_64-w64-mingw32-gcc x86_64-w64-mingw32-g++ x86_64-w64-mingw32-strip widl \
           cargo rustup make flex bison sha256sum systemd-run unshare; do
    command -v "$t" >/dev/null || missing+=("$t")
  done
  if [ -z "${PROTON_DIR:-}" ]; then
    command -v wine >/dev/null || missing+=(wine)
  fi
  if (( ${#missing[@]} )); then echo "install first: ${missing[*]}"; exit 1; fi
  if ! "$deps/venv/bin/meson" --version >/dev/null 2>&1; then
    python3 -m venv --clear "$deps/venv"
    "$deps/venv/bin/pip" install -q --disable-pip-version-check meson
  fi
}

step_sdk() {
  if [ -d "$deps/msvc/VC" ]; then return; fi
  if [ "${ACCEPT_WINDOWS_SDK_LICENSE:-0}" != 1 ]; then
    cat <<'TEXT'
The Windows build needs Microsoft's C runtime headers/libraries and the Windows SDK. This step downloads them
from Microsoft's servers with the xwin tool (pinned in this script), which only runs once told that Microsoft's
licence terms for them are accepted. They are Microsoft's software under Microsoft's terms, not this
repository's licence.

Read the terms first (xwin run by hand without --accept-license says where they are). If you accept them,
run this step again with your acceptance:

    ACCEPT_WINDOWS_SDK_LICENSE=1 bash linux/setup.sh sdk

Nothing was downloaded.
TEXT
    exit 1
  fi
  fetch "${XWIN[@]}" "$deps/xwin.tar.gz"
  tar -xzf "$deps/xwin.tar.gz" -C "$deps" --strip-components 1 --wildcards '*/xwin'
  echo "fetching the windows sdk (licence accepted by you with ACCEPT_WINDOWS_SDK_LICENSE=1)"
  "$deps/xwin" --accept-license --cache-dir "$deps/xwin-cache" splat --use-winsysroot-style --preserve-ms-arch-notation --output "$deps/msvc"
  rm -rf "$deps/xwin-cache" "$deps/xwin.tar.gz" "$deps/xwin"
}

step_dlls() {
  if [ ! -f "$deps/dxc/dxil.dll" ]; then
    fetch "${DXC[@]}" "$deps/dxc.zip"
    unzip -q -o -j "$deps/dxc.zip" 'bin?x64?dxcompiler.dll' 'bin?x64?dxil.dll' -d "$deps/dxc" 2>/dev/null || [ -f "$deps/dxc/dxil.dll" ]
    rm "$deps/dxc.zip"
  fi
  if [ ! -f "$deps/dxgi.dll" ]; then
    fetch "${DXVK[@]}" "$deps/dxvk.tar.gz"
    tar -xzf "$deps/dxvk.tar.gz" -C "$deps" --strip-components 2 --wildcards '*/x64/dxgi.dll'
    rm "$deps/dxvk.tar.gz"
  fi
  fetch "${D3DCOMPILER[@]}" "$deps/d3dcompiler_47.dll"
}

# vkd3d-proton at the pinned commit with patches/vkd3d.patch.txt applied.
step_vkd3d() {
  local url=${VKD3D[0]} ref=${VKD3D[1]} dir=$deps/vkd3d patch=$root/patches/vkd3d.patch.txt
  local stamp
  stamp="$ref $(sha256sum < "$patch")"
  if [ ! -d "$dir/.git" ]; then git init -q "$dir"; fi
  if git -C "$dir" remote get-url origin >/dev/null 2>&1; then
    git -C "$dir" remote set-url origin "$url"
  else
    git -C "$dir" remote add origin "$url"
  fi
  if [ "$(cat "$dir/.git/linux-stamp" 2>/dev/null)" != "$stamp" ]; then
    echo "fetching vkd3d-proton $ref"
    git -C "$dir" fetch -q --depth 1 origin "$ref"
    git -C "$dir" submodule -q foreach --recursive 'git reset -q --hard' || true
    git -C "$dir" reset -q --hard
    git -C "$dir" checkout -q --detach FETCH_HEAD
    git -C "$dir" submodule update -q --init --recursive --depth 1
    git -C "$dir" apply --index "$patch"
    echo "$stamp" > "$dir/.git/linux-stamp"
  fi
  local b=$dir/build
  if [ ! -f "$b/build.ninja" ]; then
    logged vkd3d meson setup "$b" "$dir" --cross-file "$dir/build-win64.txt" --buildtype release \
      -Denable_tests=false -Denable_extras=false
  fi
  echo "building vkd3d-proton"
  logged vkd3d meson compile -C "$b"
}

# Only the wineserver, of the system Wine's version, with patches/wine.patch.txt (views in an rb-tree: speed only).
step_wine() {
  if [ -n "${PROTON_DIR:-}" ]; then
    echo "using Proton (${PROTON_DIR}); skipping the patched wineserver build"
    return
  fi
  local ver dir=$deps/wine patch=$root/patches/wine.patch.txt b=$deps/wineserver
  ver=$("$WINE_BIN" --version)
  local ref="${ver%% *}"
  if [ ! -d "$dir/.git" ]; then
    git init -q "$dir"
    git -C "$dir" remote add origin "${WINE[0]}"
  fi
  local stamp
  stamp="$ref $(sha256sum < "$patch")"
  if [ "$(cat "$dir/.git/linux-stamp" 2>/dev/null)" != "$stamp" ]; then
    echo "fetching wine $ref"
    git -C "$dir" fetch -q --depth 1 origin "$ref" || { echo "note: could not fetch tag $ref; using the system wineserver"; return; }
    git -C "$dir" reset -q --hard
    git -C "$dir" checkout -q --detach FETCH_HEAD
    if ! git -C "$dir" apply --index "$patch" 2>/dev/null; then
      echo "note: patches/wine.patch.txt does not apply to $ref; using the system wineserver"
      git -C "$dir" reset -q --hard
      rm -rf "$b"
      return
    fi
    echo "$stamp" > "$dir/.git/linux-stamp"
  fi
  if [ "$(cat "$b/version" 2>/dev/null)" != "$ver" ]; then rm -rf "$b"; fi
  mkdir -p "$b"
  if [ ! -f "$b/Makefile" ]; then
    (cd "$b" && logged wineserver "$dir/configure" --enable-win64 --without-x --without-wayland --without-freetype --without-vulkan --disable-tests)
  fi
  echo "building wineserver"
  logged wineserver make -C "$b" -j"$(nproc)" server/wineserver
  echo "$ver" > "$b/version"
}

step_prefix() {
  if [ ! -f "$WINEPREFIX/system.reg" ]; then
    echo "creating the prefix (runtime: ${PROTON_DIR:-$WINE_BIN})"
    mkdir -p "$state"
    WINEDLLOVERRIDES='mscoree,mshtml=d;winemenubuilder.exe=d' WINESERVER="$WINESERVER_BIN" "$WINE_BIN" wineboot -u
    "$WINESERVER_BIN" -w
  fi
  mkdir -p "$sys"
  x86_64-w64-mingw32-strip -o "$sys/d3d12.dll" "$deps/vkd3d/build/libs/d3d12/d3d12.dll"
  x86_64-w64-mingw32-strip -o "$sys/d3d12core.dll" "$deps/vkd3d/build/libs/d3d12core/d3d12core.dll"
  install -m 644 "$deps/dxgi.dll" "$deps/d3dcompiler_47.dll" "$sys/"
}

step_victory() {
  echo "building victory"
  bash "$root/build.sh"
}

mkdir -p "$deps"
export PATH=$deps/venv/bin:$PATH
if (( $# == 0 )); then set -- tools sdk dlls vkd3d wine prefix victory; fi
for step in "$@"; do
  case "$step" in
    tools|sdk|dlls|vkd3d|wine|prefix|victory) ;;
    *) echo "usage: setup.sh [tools|sdk|dlls|vkd3d|wine|prefix|victory]..."; exit 1;;
  esac
done
# The tools check always runs first (it also makes the meson venv the other steps use).
step_tools
for step in "$@"; do
  if [ "$step" != tools ]; then "step_$step"; fi
done
