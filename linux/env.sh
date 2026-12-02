# Shared settings for the scripts in this folder. Sourced, never run.
# linux/run.conf (yours, git-ignored) is sourced here AS SHELL: only put lines you trust in it.
root=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
repo=$(dirname "$root")
state=$root/local
deps=$state/deps
if [ -f "$root/run.conf" ]; then
  # shellcheck disable=SC1091
  source "$root/run.conf"
fi
# Everything derived from the title (the layer's caches and saved data, run logs, and the driver shader caches,
# which hold the title's shaders) lives OUTSIDE the repository: the layer refuses to write it inside
# (ensure_outside_repo). Downloads, builds and the Wine prefix stay under linux/local/.
derived=${VICTORY_LINUX_STATE:-${XDG_DATA_HOME:-${HOME:?HOME is not set}/.local/share}/victory-linux}
derived=$(realpath -m -- "$derived")
repo_real=$(realpath -m -- "$repo")
inside=0
case "$derived/" in "$repo_real"/*) inside=1;; esac
probe=$derived
while [ "$probe" != / ]; do
  if [ -e "$probe/.victory-root" ]; then inside=1; fi
  probe=$(dirname "$probe")
done
if [ "$inside" = 1 ]; then
  echo "$derived is inside a VIctory source tree ($repo_real): the layer refuses to keep title-derived data there."
  echo "Set VICTORY_LINUX_STATE=/some/folder/outside/the/repository in $root/run.conf."
  exit 1
fi
export WINEPREFIX=$state/prefix
export WINEDEBUG=${WINEDEBUG:--all}
export WINEFSYNC=${WINEFSYNC:-1}
export GLIBC_TUNABLES=${GLIBC_TUNABLES:-glibc.pthread.rseq=0}
export VKD3D_SHADER_CACHE_PATH=$derived/vkd3d-cache
export MESA_SHADER_CACHE_DIR=$derived/mesa-cache

# Proton is used when found (or when PROTON=/path/to/proton is set in run.conf), unless USE_SYSTEM_WINE=1.
PROTON_DIR=""
if [ -n "${PROTON:-}" ]; then
  if [ ! -x "$PROTON/files/bin/wine" ]; then echo "no proton at $PROTON"; exit 1; fi
  PROTON_DIR="$PROTON"
  if [ "${USE_SYSTEM_WINE:-0}" = 1 ]; then export WINEPREFIX=$state/prefix-proton; fi
elif [ "${USE_SYSTEM_WINE:-0}" != 1 ]; then
  for cand in \
    /usr/share/steam/compatibilitytools.d/proton-cachyos-slr \
    "$HOME/.local/share/Steam/compatibilitytools.d"/GE-Proton* \
    "$HOME/.local/share/Steam/steamapps/common/Proton - Experimental" \
    "$HOME/.local/share/Steam/steamapps/common"/Proton*; do
    if [ -x "$cand/files/bin/wine" ]; then
      PROTON_DIR="$cand"
      break
    fi
  done
fi

if [ -n "$PROTON_DIR" ]; then
  export PROTON_DIR
  export WINE_BIN="$PROTON_DIR/files/bin/wine"
  export WINESERVER_BIN="${PATCHED_WINESERVER:-$PROTON_DIR/files/bin/wineserver}"
  WINE_LIB_DIR="$PROTON_DIR/files/lib/x86_64-linux-gnu"
  if [ -d "$WINE_LIB_DIR" ]; then
    export LD_LIBRARY_PATH="$WINE_LIB_DIR${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
  fi
else
  WINE_BIN="$(command -v wine 2>/dev/null || echo wine)"
  WINESERVER_BIN="${PATCHED_WINESERVER:-$(command -v wineserver 2>/dev/null || echo wineserver)}"
  export WINE_BIN WINESERVER_BIN
fi

# A Linux path as Wine's Z: drive sees it.
win() { printf 'Z:%s' "${1//\//\\}"; }
