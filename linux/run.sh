#!/bin/bash
# usage: run.sh shaders|warm|play [VAR=value...]
#   shaders  translate every shader found in the folder of your executable into the shader cache
#   warm     make the pipelines earlier runs wrote down (needs at least one earlier play run)
#   play     start the title (victory run <exe> --console ... --execute)
# Your executable is EXE=/path/to/your/executable in linux/run.conf. See README.md.
set -euo pipefail
source "$(dirname "$(readlink -f "$0")")/env.sh"
mode=${1:-}
if (( $# )); then shift; fi
case "$mode" in
  shaders|warm|play) ;;
  *) echo "usage: run.sh shaders|warm|play [VAR=value...]"; exit 1;;
esac
if [ -z "${EXE:-}" ] || [ ! -f "$EXE" ]; then
  echo "no executable: write EXE=/path/to/your/executable in $root/run.conf"
  exit 1
fi
console=${CONSOLE:-series-x}
case "$console" in
  series-x|series-s) ;;
  *) echo "CONSOLE must be series-x or series-s"; exit 1;;
esac
# LAYER_EXE overrides which victory.exe is run (the one setup.sh built is the default).
target=$state/target/x86_64-pc-windows-msvc
if [ -n "${LAYER_EXE:-}" ]; then
  exe=$LAYER_EXE
elif [ -f "$target/release/victory.exe" ]; then
  exe=$target/release/victory.exe
else
  exe=$target/diag/victory.exe
fi
if [ ! -f "$exe" ] || [ ! -f "$WINEPREFIX/system.reg" ]; then echo "not built yet: run $root/setup.sh"; exit 1; fi
# The Windows 10 Agility runtime must not sit beside this exe: it would bypass vkd3d-proton (README).
if [ -d "$(dirname "$exe")/D3D12" ]; then
  echo "$(dirname "$exe")/D3D12 exists: delete it (the Agility runtime is for Windows 10, not Wine)"
  exit 1
fi
for k in $(env | grep -o '^VICTORY_[A-Z0-9_]*' || true); do unset "$k"; done
mkdir -p "$derived/cache" "$derived/data" "$derived/run" "$derived/mesa-cache" "$derived/vkd3d-cache"
export WINEDLLOVERRIDES='mmdevapi=b;d3d12,d3d12core,dxgi=n;d3dcompiler_47=n,b;winemenubuilder.exe=d'
game_dir=$(dirname "$(readlink -f "$EXE")")
export VICTORY_GAME_DIR=$(win "$game_dir") VICTORY_CACHE_DIR=$(win "$derived/cache") VICTORY_DATA_DIR=$(win "$derived/data")
export VICTORY_DXIL=$(win "$deps/dxc/dxil.dll")
# Writes down the pipelines a run makes, for `warm`.
export VICTORY_PIPELINE_BOOK=1
if [ "${MUTE:-0}" = 1 ]; then source "$root/tools/mute.sh"; mute; fi
# Re-apply run.conf (so VICTORY_* settings written there stick), then VAR=value arguments on top.
if [ -f "$root/run.conf" ]; then
  set -a
  source "$root/run.conf"
  set +a
fi
for kv in "$@"; do
  case "$kv" in *=*) export "$kv";; esac
done
avail=$(awk '/MemAvailable/{print int($2/1024)}' /proc/meminfo)
cap=$((avail-${KEEP_FREE:-8192}))
if (( cap < 2048 )); then
  if [ "$mode" != play ]; then echo "not enough free memory: $avail MiB available"; exit 1; fi
  cap=2048
fi
if [ ! -f /proc/self/fd/1 ]; then
  log=$derived/run/$mode-$(date +%Y%m%d-%H%M%S).log
  ln -sfn "$log" "$derived/run/last.log"
  exec > >(tee "$log") 2>&1
fi
echo "Runtime: ${PROTON_DIR:-$WINE_BIN} | Binary: $exe"
if [ "$mode" = play ] && (( cap < ${WANT_RAM:-12288} )); then
  echo "warning: the title may use up to $cap MiB of RAM ($avail MiB available, ${KEEP_FREE:-8192} kept free)."
  echo "         Below ${WANT_RAM:-12288} MiB expect swapping and stutter. Close what holds memory (largest now below),"
  echo "         or set KEEP_FREE lower in run.conf."
  ps -eo rss=,comm= --sort=-rss | head -5 | awk '{printf "         %6d MiB  %s\n", $1/1024, $2}'
fi
# victory.toml, if you have one, is read from the repository root.
cd "$repo"
case "$mode" in
  shaders) args=(shaders "$(win "$game_dir")");;
  warm) args=(warm);;
  play) args=(run "$(win "$EXE")" --console "$console" --execute);;
esac
exec systemd-run --user --scope --collect -q --unit "linux-$mode-$$" -p "MemoryMax=${cap}M" -p MemorySwapMax=2G -- \
  unshare -rnm --propagation private bash "$root/tools/play-wine.sh" "$exe" "${args[@]}"
