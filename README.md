# Project VC

A build of the VIctory layer for one all-AMD PC on Windows 10. VIctory runs an
Xbox Series title on a Windows PC. This repository holds no game files, and
none of its results include game pictures or text.

It is a personal working copy, not a new project: almost all of the code is
other people's work (see [Credits](#credits)). What is ours is the choice of
changes that make it run on this PC, a few fixes, some diagnostic switches,
and the measurements below.

## Where it stands

On 28 and 29 November 2026, on the PC below, at 2560x1440 with the shader
cache filled:

| | Ray tracing off | Ray tracing on (`-RayTracing`) |
|---|---|---|
| Whole opening | about 30 frames a second; 32 to 33 with `-Fsr quality` | not measured as a whole |
| Indoor scene | about 40 frames a second; 44 to 47 with `-Fsr quality` | 28 to 35 frames a second |
| First outdoor scene | about 29 frames a second; 31 to 33 with `-Fsr quality` | 12 to 22 frames a second, different from run to run |
| Crashes and card losses | none in the opening | none in 14 of 14 runs since the fix of 28 November |
| Indoor light | an estimate; faces nearly black | as it should be |

The frame rates are medians. The indoor scene is seconds 80 to 170 of the
opening and the first outdoor scene seconds 205 to 330. The numbers without
ray tracing are from 29 November: one run without FSR and two with it.

AMD FSR 4 can take the title's upscaling (`-Fsr quality`). Without ray tracing
it made the same scenes 2 to 4 ms a frame faster; see [AMD FSR](#amd-fsr).

Not solved: the slow outdoor scene with ray tracing, wrong clothing and
vehicle colours in some runs, and memory that is tight on 32 GB. The details
are under [What we measured](#what-we-measured).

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

On top of that are our own changes:

| Change | What it does |
|---|---|
| Ray-tracing fix (`5af636f`) | Turns off one upstream shortcut in the ray programs, which lost the card on this Radeon in every run, and adds its switch to the shader cache key. See [Open problems](#open-problems) |
| Black beaches (`a973ff0`) | A fix from ReVIctory, ported by hand |
| `-RayTracing` launcher option (`8c5fa89`) | Starts the title's own ray tracing with the settings measured below |
| `-Profile` launcher option and the F1 menu's RAY TRACING line | Switch between Series X and Series S, each with or without ray tracing, at the start or while playing. See [Profiles](#profiles) |
| AMD FSR (`-Fsr`, the F1 menu's AMD FSR line, `Get-AMD-FSR.cmd`) | AMD's own FSR library for Windows takes the title's upscaling, as DLSS does on NVIDIA cards: FSR 4.1.2 on this card. With `-FrameGen`, AMD's frame generation too (FSR 3.1.6 on Windows 10). See [AMD FSR](#amd-fsr) |
| Diagnostic switches | `VICTORY_LOOK_AUDIT`, `VICTORY_LOOK_SPREAD`, `VICTORY_LOOK_WHOLE`, `VICTORY_DUMP_BAKES` and `VICTORY_VERIFY_COPIES`: test aids for the wrong colours, all off by default |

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
  is NVIDIA's. `-Fsr quality` in its place runs AMD's FSR instead; see
  [AMD FSR](#amd-fsr).
- The first start builds the layer, which takes a few minutes. The first run
  also fills the shader cache and stutters more than later runs.
- Our runs set `VICTORY_CACHE_DIR` to a folder outside the source tree; the
  layer refuses a cache folder inside it.
- Logs go to `%LOCALAPPDATA%\victory\logs`.

With ray tracing on:

```powershell
scripts\play-foxhound.ps1 -Exe '<your dump>\game_scarlett_master.exe' -Dlss off -RayTracing
```

Other launcher options we have used: `-Res 1080to1440` (scene drawn at 1080p),
`-Build diag` (the diagnostics build, slower), `-RayTracing` (the title's own
ray tracing with the settings measured below; slower outdoors) and
`-More @{NAME='value'}` to add a switch. The launcher clears other
`VICTORY_*` environment variables, so extra switches have to go through
`-More`.

### Profiles

A profile is one word for two choices: which console the title is shown, and
whether its own ray tracing runs.

| `-Profile` | Console | Light | Notes |
|---|---|---|---|
| `series-x` | Series X, 2560x1440 | an estimate | What the launcher starts without options |
| `series-s` | Series S, 1280x720 inside | an estimate | Faster, softer picture |
| `series-x-rt` | Series X, 2560x1440 | the title's ray tracing | The same as `-RayTracing`; slower outdoors |
| `series-s-rt` | Series S, 1280x720 inside | the title's ray tracing | Frame rate not measured here |

```powershell
scripts\play-foxhound.ps1 -Exe '<your dump>\game_scarlett_master.exe' -Dlss off -Profile series-s-rt
```

To change the profile while playing, press F1, set the CONSOLE and RAY TRACING
lines, and pick SAVE AND RESTART NOW. The menu saves the choice to
`victory-settings.txt` in the repository's folder, and from then on it goes over
`-Profile` at every start. RESET ALL TO PLAY DEFAULTS in the menu, or
deleting that file, gives the launcher's options back.

The launcher prints the profile it starts with and writes it into the first
line of the log (`profile=series-x-rt`). The built-in `victory play` takes
`--profile` with the same names; without it, it starts with ray tracing on,
as upstream's does.

### AMD FSR

`-Fsr quality` hands the title's upscaling to AMD's own FSR library for
Windows. The scene is then drawn at 1706x960 and upscaled to 2560x1440. On
this card the library runs FSR 4.1.2; it also offers FSR 3.1.6 and 2.3.4,
which is what cards without FSR 4 would get (not tested here).

```powershell
.\Get-AMD-FSR.cmd
scripts\play-foxhound.ps1 -Exe '<your dump>\game_scarlett_master.exe' -Fsr quality
```

- `Get-AMD-FSR.cmd` is needed once. It downloads AMD's three files (85 MB,
  FSR SDK v2.4.0; the third is for frame generation) from AMD's GitHub into `amd-sdk\`, with AMD's licence beside
  them. They are AMD's and are not part of this repository. The layer loads
  them only if they carry AMD's signature.
- The modes are `native` (no upscaling, FSR as anti-aliasing), `quality`,
  `balanced` and `performance`. Only `quality` has been run here.
- `-Fsr` takes the place of `-Dlss`, so `-Dlss off` is not needed with it. One
  upscaler runs at a time, and DLSS frame generation is off with FSR; AMD's
  own is `-FrameGen` (below).
- It works with `-RayTracing` and `-Profile`.
- In the game, the F1 menu's AMD FSR line changes the mode; pick SAVE AND
  RESTART NOW.
- `-More @{VICTORY_FSR_VERSION='3.1'}` asks for another of the versions
  offered, for a comparison. `-More @{VICTORY_FSR_DEBUG='1'}` makes the
  library check what it is given and writes its messages to the log.
- The log names the version that runs ("FSR: the upscaler is made ...
  version=4.1.2") and counts the upscalings each second.

Measured on 29 November 2026 on runs of the opening with the shader cache
filled: one run for each row, two with `-Fsr quality`. "Indoors" is seconds 80 to 170 of the run, "outdoors" the boat
scene at seconds 205 to 330; the numbers are the median frame time.

| | Indoors | Outdoors | Card busy |
|---|---|---|---|
| FSR off | 24.8 ms (40.4 fps) | 34.3 ms (29.2 fps) | 77 % |
| `-Fsr quality` | 22.8 and 21.4 ms (44.0 and 46.7 fps) | 31.9 and 30.6 ms (31.4 and 32.7 fps) | 63 % |
| `-RayTracing -Fsr quality` | 29.0 ms (34.5 fps) | 54.4 ms (18.4 fps) | 78 % |

- FSR recorded one upscaling a frame in every run, with none failed, and the
  pictures looked right.
- Without ray tracing the gain is 2 to 4 ms a frame. These scenes wait on
  the processor more than on the card, so drawing fewer pixels helps little.
- With the library checking what it is given (`VICTORY_FSR_DEBUG`), it
  reported nothing in a whole run.
- With ray tracing the outdoor scene stayed inside the 45 to 83 ms range
  measured without FSR (see [What we measured](#what-we-measured)), so this
  one run shows no gain there. A ray-tracing run without FSR on the same day
  did not get past the title's first screen and gave no numbers.

#### AMD FSR frame generation

`-Fsr quality -FrameGen` adds AMD's frame generation: the library shows one
generated frame between every two the title renders.

```powershell
scripts\play-foxhound.ps1 -Exe '<your dump>\game_scarlett_master.exe' -Fsr quality -FrameGen
```

- It needs FSR upscaling on (`-Fsr`) and AMD's third file,
  `amd_fidelityfx_framegeneration_dx12.dll`. If you fetched AMD's files
  before 29 November 2026, run `Get-AMD-FSR.cmd` once more.
- On this PC (Windows 10) the library runs FSR 3.1.6 frame generation, the
  only version it offers here. AMD's FSR 4 frame generation needs Windows 11
  and a Radeon RX 9000; the log names the version ("FSR frame generation: its
  context is made version=...").
- Always two frames shown for one rendered; there is no 3X or 4X.
- In the game, the F1 menu's FRAME GENERATION line switches it. Started with
  it on, the switch takes effect at once; started without, it restarts the
  game.
- The frame-rate line shows both rates ("FPS: 23.3 FG: 46.6"). The second is
  the rendered rate times two, not a count of frames on the screen.
- Checked on 29 November 2026 in three runs of the opening (3 to 4 minutes
  each, ray tracing off): one generated frame for every frame presented,
  no upscaling failed, no error. Not measured: what it costs in rendered
  frames a second. Not tried: with ray tracing, a change of window size, the
  menu's switch while playing.
- The game's text and markers, and the layer's own frame-rate line, are
  drawn into the same picture as the scene. Given only that picture, AMD's
  library moved them with the scene: the frame-rate line and flat 2D
  pictures jittered at scene changes. It is now also given the picture from
  just before the game draws its interface, so that it can leave what lies
  on top where it is. The log's line counts the presents that got one
  ("given the picture without the interface": every one in the last run).
  Whether the jitter is gone has to be judged by eye and has not been yet.
  `-More @{VICTORY_FRAMEGEN_HUDLESS='0'}` turns this off for a comparison.
- Generated frames make motion look smoother. They do not make the game
  respond faster: at 20 rendered frames a second it still reacts like 20.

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
  On 28 November 2026 Windows gave the title a budget of 13.1 to 13.6 GB of
  the card's 16 GB while other programs held about 2 GB of it. A lower
  texture line (`VICTORY_TEXTURE_ROOM_PERCENT=85`) kept the card 1 GB under
  that budget and did not change the frame time with ray tracing off
  (33.7 ms in the first outdoor scene, as before).
- **Memory is tight on 32 GB.** The process holds 28 to 29 GB and free RAM
  falls below 2 GB.
- **Ray tracing runs the opening now, and is slow outdoors.** It is off
  unless the launcher is started with `-RayTracing`; indoor light then comes
  from the layer's ambient estimate, and faces indoors are nearly black.
  Until 28 November 2026 every run with it lost the card (`0x887A0006`, the
  display driver's timeout) 13 to 35 seconds after the title's ray-tracing
  programs started or at the first outdoor scene: 15 of 15 runs. The cause
  is one of upstream's changes to how the ray programs read title memory
  (commit `f299fba`, switch `VICTORY_MEMORY_NEAR`). It was found by
  comparing trees: upstream's newer `main` (`368967f`), which went back to
  the tree before its ray-tracing branch, ran the opening with ray tracing
  on this PC; of the commits between that tree and ours, the tree at
  `3e573d2` ran it, and the same tree with only that change's shader code
  lost the card. The change is off by default here
  (`VICTORY_MEMORY_NEAR=1` turns it on; upstream ran it on a GeForce RTX
  4070 without a loss). With it off, 13 of 13 runs went through the opening
  into the first playable scene with no loss and no crash, and the picture
  was as it should be once the shader cache was filled. The reference tree
  ended one of its two runs with a crash in the title's own code after 3.5
  minutes; ours has not.

  Why the Radeon stops with that change is not proven. The change reads the
  same memory, but through one view handle used in many blocks of the
  shader. A test mode that makes the handle again in each block that uses
  it (`VICTORY_MEMORY_NEAR=2`) ran 3 of 3 times without a loss.

  Frame rate with ray tracing, 2560x1440, release build, shader cache
  filled: 28 to 35 frames a second indoors. The first outdoor scene is
  where it is slow, and the same settings give very different runs. Median
  frame time there, one line a run:

  | Settings | Median frame time outdoors |
  |---|---|
  | Launcher's ordinary memory settings | 78.0 ms |
  | `-RayTracing` (textures to 75 % of the card's budget, windows of title memory up to 2 GB on the card) | 45.0, 76.5, 67.7 and 60.0 ms |
  | The same with `VICTORY_MEMORY_NEAR=2` | 82.7 and 46.4 ms (52.6 ms with the cache not yet filled) |
  | The same with all ray memory in the PC's memory (`VICTORY_MEMORY_CARD_MB=0`) | 58.2 ms |
  | Textures to 70 % and windows up to 4 GB on the card | 56.6 ms |
  | All ray memory forced onto the card (a test build, with two sets of the other memory settings) | 130 and 95 ms, the card over its budget |

  `-RayTracing` uses the settings of the fastest run (45.0 ms). They are
  not shown to be faster than the ordinary ones: runs with the same
  settings differ by more than the settings do.

  So outdoors it runs at 12 to 22 frames a second. The card is the limit
  there: within one run it goes back and forth every few seconds between
  nearly no wait and 45 to 75 ms of wait a frame, and which of the two a
  run mostly shows is not explained. It does not follow how much of the
  ray memory lies on the card, the texture line, or how much the title's
  structure builder does. Forcing all ray memory onto the card put the
  card 600 MB over its budget and was the slowest. A diagnostics run with
  the layer's card timing (`VICTORY_GPU_TIMING=1`) gave times by
  submission only, not by pass, so what the card's time goes to is not
  measured yet.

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
- The measurements here, #1216 and the ray-tracing fix were made with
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
