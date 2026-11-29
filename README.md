# Project VC

A build of the VIctory layer for one all-AMD PC on Windows 10. VIctory runs an
Xbox Series title on a Windows PC. This repository holds no game files, and
none of its results include game pictures or text.

It is a personal working copy, not a new project: almost all of the code is
other people's work (see [Credits](#credits)). What is ours is the choice of
changes that make it run on this PC, one fix, and the measurements below.

## The PC it is tested on

| Part | |
|---|---|
| Processor | AMD Ryzen 9 9900X (24 threads) |
| Graphics card | AMD Radeon RX 9070 XT, 16 GB |
| Memory | 32 GB |
| System | Windows 10 Pro 22H2 (build 19045) |

Nothing here has been tested on any other PC.

## What this tree is

[fxceless/victory-fork](https://github.com/fxceless/victory-fork) `main` at
commit `2f3f399`, plus four changes that were open pull requests there on
27 November 2026:

| Change | By | What it does |
|---|---|---|
| [#402](https://github.com/fxceless/victory-fork/pull/402) | domints | Windows 10 loads the D3D12 Agility SDK runtime, which gives it shader model 6.6 |
| [#317](https://github.com/fxceless/victory-fork/pull/317) | mynzjerko | A shader change that avoids a crash in AMD's shader compiler |
| [#1213](https://github.com/fxceless/victory-fork/pull/1213) | IxMxAMAR | A second shader change that avoids a crash in AMD's shader compiler |
| [#1216](https://github.com/fxceless/victory-fork/pull/1216) | GamingRipperDoc | A slot picked by index is read as a constant buffer only if it holds one |

\#402 and #1213 did not merge cleanly onto that commit. The merges here were
resolved by hand; any mistake in them is ours, not their authors'.

## How to run it

You need Windows 10 or 11 (x64), 32 GB of RAM, an SSD,
[Rust](https://rustup.rs) (the toolchain is pinned), the Visual Studio Build
Tools with "Desktop development with C++", and your own dump of the title's
Xbox Series build v1.0.2.1.

```powershell
git clone https://github.com/GamingRipperDoc/Project-VC
cd Project-VC
copy victory.example.toml victory.toml
cargo xtask agility
scripts\play-foxhound.ps1 -Exe '<your dump>\game_scarlett_master.exe' -Dlss off
```

- In `victory.toml`, set `game_dir` to your dump's folder, which must be
  outside this one.
- `cargo xtask agility` is needed once on Windows 10. It puts Microsoft's
  D3D12 Agility SDK runtime beside the program.
- `-Dlss off` is needed on an AMD card. The launcher's default is DLSS, which
  is NVIDIA's.
- The first start builds the layer, which takes a few minutes. The first run
  also fills the shader cache and stutters more than later runs.
- Our runs set `VICTORY_CACHE_DIR` to a folder outside the source tree; the
  layer refuses a cache folder inside it.
- Logs go to `%LOCALAPPDATA%\victory\logs`.

Other launcher options we have used: `-Res 1080to1440` (scene drawn at 1080p),
`-Build diag` (the diagnostics build, slower) and `-More @{NAME='value'}` to
add a switch. The launcher clears other `VICTORY_*` environment variables, so
extra switches have to go through `-More`.

### What does not apply on AMD

The code line this tree comes from was written and tuned on NVIDIA GeForce RTX
cards, and its documents say so often. On this PC:

- DLSS, DLSS frame generation and Reflex are not used. `Get-NVIDIA-DLSS.cmd`
  and `scripts\play-nvidia.ps1` are not needed.
- The frame rates in the upstream documents are from RTX cards and do not
  describe this PC. Ours are below.

That code is left in place so upstream updates can still be brought in.

## What we measured

All runs: the title's opening, 2560x1440 output, `-Dlss off`, ray tracing off,
about seven minutes each, on 27 November 2026. Frame times are the layer's own
count from its log.

| Run | Build | Median frame time | Process memory | What we saw |
|---|---|---|---|---|
| 1 | release, empty shader cache | 35 ms | 29.4 GB | No crash. Indoor scenes lit. One character drawn without face skin |
| 2 | release, filled cache | 35 ms | 28.4 GB | No crash. Face correct. One piece of clothing drawn as scrambled blocks for over a minute |
| 3 | diagnostics | 41 ms | not sampled | No crash. Clothing correct |
| 4 | diagnostics, scene at 1080p | 42 ms | 27.8 GB | No crash. Clothing correct |

35 ms a frame is about 28 frames a second. On the code line upstream used
until late November 2026, the same opening had a median near 127 ms on this
PC, about 8 frames a second. Most of that gain is upstream's move to the new
code line, not our work.

What these runs do not show:

- Nothing past seven minutes, and nothing beyond the opening.
- No run of this tree without #1216, so its effect on this code line is not
  measured.
- Four runs are too few to say how often the drawing faults appear.

### Open problems

- **Clothing and vehicle colours come out wrong in some runs.** Seen so far:
  a shirt drawn as a mosaic of scrambled blocks, a printed shirt without its
  print (once with solid purple sleeves), a white shirt drawn dark with
  black blotches, and a white boat drawn flat black for a whole run (2 of
  about 12 runs). The cause is not found. An earlier version of this text
  blamed the step the title uses to compose textures at run time; saving
  that step's results (`VICTORY_DUMP_BAKES=1`, diagnostics build) showed it
  draws tattoos onto skin, not clothing. Missed writes into buffer copies
  are not the cause either, as far as tested: with every refreshed range
  of up to 1 MiB compared with title memory and copied again when stale
  (`VICTORY_VERIFY_COPIES=1024`), one of eight runs on 28 November 2026
  still had a character's cap and top in the wrong colours. The wrong
  colours look like another valid colour variant, not like damaged data.
  A diagnostic (`VICTORY_LOOK_AUDIT=1`) shows the title rewriting textures
  in parts after the layer has uploaded them, and the layer's check for
  that reading too little of each texture to always notice. A wider check
  (`VICTORY_LOOK_SPREAD=1`, `VICTORY_LOOK_WHOLE=1`) closes that gap at no
  cost in frame time but does not fix the clothing: on 28 November 2026 two
  of four runs with it had a clothing fault against none of six without, too
  few runs to say it makes things worse. It is off by default.
- **Texture memory is over the layer's own limit.** In every run the card held
  about 12.3 GB against the layer's line of about 11.0 GB, also with the scene
  at 1080p. The log warns in every run that textures changed after their
  upload. Whether this is connected to the scrambled texture is not known.
- **Memory is tight on 32 GB.** The process holds 28 to 29 GB and free RAM
  falls below 2 GB.
- **Ray tracing does not survive the opening.** It is off unless
  `VICTORY_BVH_BUILDER=1` is set, and the launcher does not set it; indoor
  light then comes from the layer's ambient estimate. With it on
  (28 November 2026, diagnostics build, two runs) the picture looked right
  but neither run reached five minutes. One ended at about two minutes with
  a crash in the title's own code. The other ended at just under five
  minutes when the card was lost (`0x887A0005`), after frame times between
  40 ms and 4 s. The process asked for about 32 GB against about 26 GB
  without ray tracing, and free RAM fell under 0.5 GB. A browser was open
  on the PC in both runs and held several GB, so how much of this is ray
  tracing alone is not measured. Later the same day, with the browser
  closed and the three switches upstream's built-in launcher sets beside
  ray tracing (`VICTORY_DYNAMIC_WAIT=1`, `VICTORY_WATER_LIGHT=1`,
  `VICTORY_POOL_FULLEST=0`), the indoor scenes of the opening ran lit as
  they should be, at 30 to 34 frames a second on the release build; without
  ray tracing the faces there are nearly black. Every run still lost the
  card (`0x887A0006`), most at the cut to the first outdoor scene after
  about 190 to 205 seconds, on the Series S profile as well. One
  diagnostics run named a page fault on the card at an address no
  allocation of the layer's owns. With `VICTORY_POOL_FULLEST=0` the
  diagnostics build also reports textures placed in pieces of memory
  smaller than their first level; whether that is the fault is not known.

### Findings from the earlier code line

These were measured on upstream's code before its change of base (commit
`9a9091d` and before). They may not hold on the current tree.

- **AMD's driver charges card memory to the process a second time.** Memory
  for buffers, render targets and heaps on the card showed up again, one for
  one, as write-combined memory in the process: about 13 GB, of which about
  3.8 GB was in RAM.
- **Ray tracing ran out of memory.** With it on, the layer's copies of title
  memory grew from about 3 GB to 12 GB and the run ended with an
  out-of-memory error after about two minutes.
- **Smaller memory windows trade speed for memory.** Finer windows saved 1 to
  2 GB of process memory and cost 7 to 16 percent in frame time. We kept the
  speed.
- **Windows 10 needs #402 for the test suite too.** Without the Agility
  runtime, 34 of the shader tests that run on the card fail on this PC, on
  plain upstream as well.

## Credits

This repository is a copy of other people's work with a little on top. The
full history is kept.

- **[fxceless/victory-fork](https://github.com/fxceless/victory-fork)** by
  fxceless and its contributors: the tree this one is taken from.
- **[VIctory-NVIDIA](https://github.com/trustno1-coder/VIctory-NVIDIA)** by
  trustno1-coder and its contributors: the code line victory-fork has been
  based on since 27 November 2026.
- **[foxhound](https://github.com/readmet3xt-lab/foxhound)** by
  readmet3xt-lab: the base of VIctory-NVIDIA.
- **[VIctory](https://github.com/Marvisak/VIctory)** by Marvisak and its
  contributors: the original project, with the loader, the runtime services,
  the Direct3D 12 back end and the shader recompiler.
- **[ReVIctory](https://github.com/ReTerryDavis/ReVIctory)** by ReTerryDavis
  (zeex64): the fix for black beaches (its commit `f165475`), ported here
  by hand.
- **domints**, **mynzjerko** and **IxMxAMAR**: the three pull requests named
  above, which this build relies on.
- The other projects and people named in the upstream Credits, which are kept
  in [docs/README-victory-fork.md](docs/README-victory-fork.md).
- The measurements here and #1216 were made with
  [Claude Code](https://claude.com/claude-code).

## More to read

- [docs/README-victory-fork.md](docs/README-victory-fork.md): the upstream
  README, unchanged, with its full feature list and launcher options.
- [docs/architecture.md](docs/architecture.md): the parts of the layer.
- [docs/findings.md](docs/findings.md): upstream's measurements.
- [docs/asset-policy.md](docs/asset-policy.md): what may and may not be in
  this repository.

## Licence

GPL-3.0-or-later, as VIctory and the projects above. See [LICENSE](LICENSE);
the one file that is not covered is named in
[docs/asset-policy.md](docs/asset-policy.md).
