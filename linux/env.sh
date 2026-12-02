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
export WINEPREFIX=$state/prefix
export WINEDEBUG=${WINEDEBUG:--all}
export WINEFSYNC=${WINEFSYNC:-1}
export GLIBC_TUNABLES=${GLIBC_TUNABLES:-glibc.pthread.rseq=0}
export VKD3D_SHADER_CACHE_PATH=$state/vkd3d-cache
export MESA_SHADER_CACHE_DIR=$state/mesa-cache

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
