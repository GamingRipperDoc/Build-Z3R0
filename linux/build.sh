#!/bin/bash
# Builds victory.exe (x86_64-pc-windows-msvc) from the repository root with clang-cl, lld-link and the
# Windows SDK that `setup.sh sdk` fetched. Output goes to linux/local/target, never to the repository's target/.
set -euo pipefail
source "$(dirname "$(readlink -f "$0")")/env.sh"
sdk=$deps/msvc
if [ ! -d "$sdk/VC" ]; then echo "no sdk: run $root/setup.sh sdk (read what it says first)"; exit 1; fi
export CARGO_BUILD_TARGET=x86_64-pc-windows-msvc
# A target folder of its own, so that the D3D12 folder of a Windows build (`cargo xtask agility`) cannot be next to
# this build's exe: with it, build.rs exports the Agility SDK symbols and Wine's d3d12 (vkd3d-proton) is bypassed.
export CARGO_TARGET_DIR=$state/target
for profile in release diag; do
  agility=$CARGO_TARGET_DIR/$CARGO_BUILD_TARGET/$profile/D3D12
  if [ -d "$agility" ]; then
    echo "removing $agility (the Windows 10 Agility runtime; not wanted under Wine)"
    rm -r -- "$agility"
  fi
done
export CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER=lld-link
export CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUNNER="${WINE_BIN:-wine}"
export CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS="-C target-cpu=x86-64-v3 -Clink-arg=/winsysroot:$sdk"
export CC_x86_64_pc_windows_msvc=clang-cl CXX_x86_64_pc_windows_msvc=clang-cl AR_x86_64_pc_windows_msvc=llvm-lib
export CFLAGS_x86_64_pc_windows_msvc="--target=x86_64-pc-windows-msvc -Wno-unused-command-line-argument -fuse-ld=lld-link -winsysroot $sdk"
export CXXFLAGS_x86_64_pc_windows_msvc="$CFLAGS_x86_64_pc_windows_msvc"
ram=$(awk '/MemAvailable/{print int($2/1024)}' /proc/meminfo)
if [ "${PROFILE:-release}" = diag ]; then
  profile_args=(--profile diag --features diagnostics)
else
  profile_args=(--release)
fi
cd "$repo"
exec systemd-run --user --scope --collect -q -p "MemoryHigh=${MEM_HIGH:-$((ram*2/5))M}" -p "MemoryMax=${MEM_MAX:-$((ram*9/20))M}" -p MemorySwapMax=4G -- \
  nice -n 12 timeout -k 8s "${BUILD_TIMEOUT:-1800}s" cargo "${@:-build}" --locked "${profile_args[@]}" -j "${JOBS:-$(nproc)}" -p "${PKG:-victory}"
