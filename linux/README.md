# Linux (optional extra, NOT RUN BY US)

**We have not run any of this.** Our testing is Windows 10 and a Radeon card. These scripts were adapted by
reading another project's scripts and this repository's code; nobody here has run them on Linux, built anything
with them, or seen the title start under Wine with them. Expect to debug. Nothing else in the repository depends
on this folder, and deleting it changes nothing for Windows.

## What this is

An optional way to build and run the layer (`victory.exe`) on Linux under Wine with vkd3d-proton, instead of on
Windows. The scripts are adapted from the Linux scripts of
[lobomfz/VIctory-xmem](https://github.com/lobomfz/VIctory-xmem) ("VIctory on Linux with an AMD card"), which is
licensed GPL-3.0-or-later; credit for the approach, the scripts and the two patches below goes to lobomfz and
that project's contributors. This folder is a derivative of their scripts and is meant to be used under the same
licence terms (GPL-3.0-or-later for the adapted scripts and the two patches), whatever licence the rest of this
repository has.

## What it does not include

Their project's main speed-up on Linux is a patched Mesa (RADV) that maps the title's memory into the GPU,
together with Rust code in their tree that this repository does not have. None of that is here: no Mesa build, no
`mesa.patch`, no `vkd3d.dxil-spirv.patch`, no unified-memory, paging or BVH64 switches (this tree does not read
them). What you get is this repository's ordinary path: host copies of the title's memory with write watching,
through Wine's Direct3D 12 (vkd3d-proton) on your distribution's own Mesa. If you want the Linux speed, use
[lobomfz/VIctory-xmem](https://github.com/lobomfz/VIctory-xmem). Their FSR 4 step (it fetches a DLL from a
third-party site) is left out as well.

## Requirements

An x86-64 Linux with a Vulkan driver that vkd3d-proton can use (Mesa for an AMD card is what the source project
used), systemd (`systemd-run --user`), `unshare` with user namespaces enabled, and about 12 GiB of free RAM for
playing. `setup.sh` lists what is missing when it starts: git, curl, unzip, tar, python3, ninja, glslangValidator,
clang-cl, lld-link, llvm-lib, gcc, mingw-w64 (gcc, g++, strip), widl, cargo and rustup, make, flex, bison, and
wine (or a Proton, below). You also need your own copy of the title and its executable. This repository does not
contain, name or fetch it.

No script uses `sudo`.

## Steps

1. `bash linux/setup.sh tools` checks what you have.
2. Read Microsoft's licence terms for the Windows SDK and C runtime. If you accept them, run
   `ACCEPT_WINDOWS_SDK_LICENSE=1 bash linux/setup.sh sdk`. Without that variable the step prints what the licence
   is and stops without downloading anything.
3. `bash linux/setup.sh` does the rest in order: tools, sdk, dlls, vkd3d, wine, prefix, victory. Steps can be
   given by name, e.g. `bash linux/setup.sh vkd3d prefix`. (Run without the variable, the sdk step stops the whole
   run, so do step 2 first.)
4. Create `linux/run.conf` (see Settings), at least with the path to your executable.
5. `bash linux/run.sh shaders` translates the title's shaders into the shader cache (some minutes, every core).
6. `bash linux/run.sh play` starts the title. Afterwards `bash linux/run.sh warm` makes the pipelines the run
   wrote down.

`run.sh` takes `VAR=value` arguments after the mode, e.g. `bash linux/run.sh play CONSOLE=series-s`.

## Settings (`linux/run.conf`)

**`run.conf` is sourced as shell code by every script. Anything in it runs as you. Write only your own lines.**
It is git-ignored.

```sh
EXE=/path/to/your/executable      # required
CONSOLE=series-x                  # or series-s
# PROTON=/path/to/a/proton        # use this Proton's Wine (else one is searched for, else system wine)
# USE_SYSTEM_WINE=1               # ignore Proton
# KEEP_FREE=8192                  # MiB of RAM left for the system; the title is capped at what remains
# WANT_RAM=12288                  # below this much RAM available, play prints a warning
# MUTE=1                          # send the title's sound to a silent sink (needs pactl)
# LAYER_EXE=/path/to/victory.exe  # run another build than the one setup.sh made
# PROFILE=diag                    # build.sh: the diagnostics build instead of release
# VICTORY_LINUX_STATE=/path       # where title-derived data is kept (default: see "Where things are kept")
# VICTORY_...=...                 # any of this repository's own switches, written where the code reads them
```

`run.sh` clears every `VICTORY_*` variable from your shell, then sets only what is needed for this path and
re-applies `run.conf` and the `VAR=value` arguments over it:

| Set by `run.sh` | Why |
| --- | --- |
| `VICTORY_GAME_DIR` | the folder of your executable (what `shaders` is given) |
| `VICTORY_CACHE_DIR`, `VICTORY_DATA_DIR` | `cache/` and `data/` of the derived-data folder, outside the repository |
| `VICTORY_DXIL` | the `dxil.dll` that `setup.sh dlls` fetched (the translator's validator) |
| `VICTORY_PIPELINE_BOOK=1` | play writes down the pipelines it makes, so that `warm` can make them |

The Windows launcher sets many more switches (`scripts/play-foxhound.ps1`). None of them is set here, so a Linux
run uses the program's own defaults. Add the ones you want to `run.conf`. The F1 menu's file
(`victory-settings.txt`) is a Windows-launcher feature and is not used by these scripts.

The commands are the ones the PowerShell launcher uses: `victory shaders <folder of the executable>`,
`victory warm`, `victory run <executable> --console series-x|series-s --execute`, started from the repository
root (where `victory.toml` is read).

## Why there is no `D3D12` folder

On Windows 10 the layer loads Microsoft's Agility D3D12 runtime from a `D3D12` folder beside `victory.exe`
(`cargo xtask agility`; `apps/victory/build.rs` exports the two Agility symbols only when that folder holds
`D3D12Core.dll`). Under Wine, `d3d12` comes from vkd3d-proton instead, and the Agility redirect would bypass it.
So `build.sh` builds into its own `linux/local/target` (a Windows build's `D3D12` folder cannot be picked up),
deletes a `D3D12` folder if one is there, and `run.sh` refuses to start if one is beside the exe.

## What each script downloads, and from where

| Script | Fetches | From |
| --- | --- | --- |
| `setup.sh tools` | `meson` (pip, into `linux/local/deps/venv`) | PyPI |
| `setup.sh sdk` | xwin 0.10.0, then Microsoft's C runtime and Windows SDK through xwin | GitHub (Jake-Shadle/xwin); Microsoft's servers |
| `setup.sh dlls` | `dxil.dll` and `dxcompiler.dll` (DirectXShaderCompiler v1.9.2609) | GitHub (microsoft/DirectXShaderCompiler) |
| | `dxgi.dll` (DXVK 3.1.1) | GitHub (doitsujin/dxvk) |
| | `d3dcompiler_47.dll` (fxc2 commit 9aba9b1) | raw.githubusercontent.com (mozilla/fxc2) |
| `setup.sh vkd3d` | vkd3d-proton at one commit, with its submodules, then built | GitHub (HansKristian-Work/vkd3d-proton) |
| `setup.sh wine` | Wine's source for your Wine's version tag, only to build its `wineserver` | gitlab.winehq.org |
| `setup.sh victory`, `build.sh` | the Rust toolchain named in `rust-toolchain.toml`, and the crates in `Cargo.lock` | rustup, crates.io |

Downloads and builds land under `linux/local/` (see below). `run.sh` and the title run with the network cut off
(`unshare -rnm`), as in the source project.

## Where things are kept

Two places, because this repository's rule is that nothing derived from the title may be inside the repository,
and the layer enforces it (`ensure_outside_repo`: it refuses a cache or data folder below the source tree it was
built from, or below any folder holding `.victory-root`; it compares the resolved absolute path, which under Wine
is the `Z:\...` form of the Linux path, so a folder outside the repository passes and one inside does not).

- **`linux/local/`** (inside the repository, git-ignored; nothing from the title): downloads and builds
  (`deps/`), the Windows SDK, the build's `target/`, the Wine prefix.
- **The derived-data folder**, outside the repository: `${VICTORY_LINUX_STATE:-${XDG_DATA_HOME:-$HOME/.local/share}/victory-linux}`,
  with `cache/` (translated shaders, prepared images, pipeline book, crash dumps), `data/` (the title's saved data
  and temporary files, `crashes.log`), `run/` (run logs; `last.log` links to the newest), and the driver shader
  caches `vkd3d-cache/` and `mesa-cache/` (they hold the title's shaders). If this folder resolves to a path inside
  the repository, every script stops with a message.

The logs `setup.sh` writes are in `linux/local/deps/*.log`. If you turn on the optional dump switches the layer
has (for example `VICTORY_EMIT_DUMP`), point them outside the repository as well.

**Pinned:** xwin, DirectXShaderCompiler, DXVK and `d3dcompiler_47.dll` are checked against a SHA-256 in
`setup.sh` and refused if it differs; vkd3d-proton is fetched by full commit hash; crates by `Cargo.lock`
(`--locked`).

**Not pinned:** the `meson` pip package; the Wine tag (it follows the version of the Wine you have, and the build
is skipped with a note if the patch does not apply to it); the Rust toolchain's own download (a version, not a
hash, in `rust-toolchain.toml`); Microsoft's SDK contents (xwin fetches the current ones); your distribution's
packages, Proton, Wine and Mesa.

## The two patches

Both are copied byte for byte from lobomfz/VIctory-xmem (`patches/vkd3d.patch` and `patches/wine.patch`). **Only
the file names differ** (`.patch.txt` here): this repository's file-type policy (`docs/asset-policy.md`) allows no
`.patch` files. `.gitattributes` marks them `-text` so git never alters a byte, and `setup.sh` applies them under
these names with `git apply`.

- `patches/vkd3d.patch.txt` (vkd3d-proton, two independent hunks in `libs/vkd3d/device.c`, nothing to do with
  their unified-memory code):
  1. In the embedded-descriptor `CopyDescriptorsSimple`, the source address has the "cached" flag taken off only
     when it is set; a source in a shader-visible heap has none, and the stock code subtracted it regardless.
  2. `d3d12_device_get_max_descriptor_heap_size` no longer needs a GPU upload heap (ReBAR) to expose very large
     CBV/SRV/UAV heaps. **On a card without ReBAR, those very large heaps may therefore spill into system
     memory.**
- `patches/wine.patch.txt` (Wine's `wineserver`; speed only): looks up memory views in a red-black tree instead of
  a linear list (`find_mapped_view`, `find_mapped_addr`, the overlap check). It also adds an optional timing
  printout when `VICTORY_WINE_VIEW_PROFILE=1` is in the wineserver's environment. Only the wineserver is built
  and, in the title's own namespace, bind-mounted over the system one (`tools/play-wine.sh`; set
  `LINUX_WINE_VIEW_TREE=0` to skip). With Proton the system's wineserver is used instead.

## Other things that differ from the source scripts

No `sudo` (the GPU power-control and debugfs lines are gone); no Mesa build; no FSR 4 step; `setup.sh sdk` needs
`ACCEPT_WINDOWS_SDK_LICENSE=1`; paths are relative to this folder and the repository root; `EXE` is your
executable (the source's name for a layer binary override is `LAYER_EXE` here); `tools/patch.sh` (their patch
re-generator) is not included.

## Not verified

Whether `victory run` starts under Wine and vkd3d-proton, whether `warm` (which starts child processes) works
there, whether the stock Mesa and the two patches are enough, and every download and build step. If you try it,
the run logs are in the derived-data folder's `run/` and the setup logs in `linux/local/deps/*.log`.

## Removing everything

Two folders: delete `linux/local/` (downloads, builds, Wine prefix) and the derived-data folder (by default
`~/.local/share/victory-linux`: caches, saved data, run logs, driver shader caches), plus your `linux/run.conf`.
To remove the Linux path itself, delete the `linux/` folder (and the two `linux/` lines in `.gitattributes`).
