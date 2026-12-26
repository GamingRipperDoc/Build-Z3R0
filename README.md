# Build Z3R0

Build Z3R0 runs an Xbox Series title on a Windows PC, set up and tuned for one
all-AMD PC on Windows 10. This repository holds no game files, and none of its
results include game pictures or text.

It began as a personal working copy and is not a new project: almost all of
the code is other people's work, under the GPL-3.0 (see [Credits](#credits)). What is ours is
the choice of changes that make it run on this PC, a few fixes, AMD FSR, some
diagnostic switches, and the measurements below.

The first release is
[2026.12.9](https://github.com/GamingRipperDoc/Build-Z3R0/releases/tag/v2026.12.9)
(9 December 2026); newer ones are on the
[releases page](https://github.com/GamingRipperDoc/Build-Z3R0/releases). Download
`Install-BuildZ3R0.cmd` from the newest and double-click it. See
[Install](#install).

This page describes `main`, which is ahead of that release. Not in the release
yet: [mods](#mods), the launcher's note when little memory is free, shaders
translated in less than half the time, less memory kept for nothing and less
work per draw ([Memory](#memory-what-takes-it-and-what-was-cut)), safer save
copies, and more than sixty fixes. To have them now, [build it](#how-to-run-it) from the source.

Forks, tests on other PCs and pull requests are welcome: see
[Contributing](#contributing) for the rules and for where help is wanted
most.

## Where it stands

On 28 and 29 November 2026, on the PC below, at 2560x1440 with the shader
cache filled:

| | Ray tracing off | Ray tracing on (`-RayTracing`) |
|---|---|---|
| Whole opening | about 30 frames a second; 32 to 33 with `-Fsr quality` | not measured as a whole |
| Indoor scene | about 40 frames a second; 44 to 47 with `-Fsr quality` | 28 to 35 frames a second |
| First outdoor scene | about 29 frames a second; 31 to 33 with `-Fsr quality` | 12 to 22 frames a second, different from run to run |
| Crashes and card losses | none in the opening | none in 14 of 14 runs since the fix of 28 November |
| A long session | not measured | 68 minutes into free play without a crash; from about 20 frames a second down to under 10 as memory filled |
| Indoor light | an estimate; faces nearly black | as it should be |

The frame rates are medians. The indoor scene is seconds 80 to 170 of the
opening and the first outdoor scene seconds 205 to 330. The numbers without
ray tracing are from 29 November: one run without FSR and two with it. Those
two scenes belong to a save that has since moved on; the later ray-tracing
runs use another start, described under
[Ray tracing: a long session and what it costs](#ray-tracing-a-long-session-and-what-it-costs).

AMD FSR 4 can take the title's upscaling (`-Fsr quality`), and AMD's frame
generation can run with it (`-FrameGen`). Without ray tracing FSR made the
same scenes 2 to 4 ms a frame faster; see [AMD FSR](#amd-fsr).

Settings can be changed in the game with F1; see [The F1 menu](#the-f1-menu).

Not solved: ray tracing outdoors (12 to 13 frames a second in the heaviest
stretch measured, against 27 without it), long sessions that slow down as
memory fills, wrong clothing and vehicle colours in some runs, memory
that is tight on 32 GB, and the experimental hardware ray tracing losing the
card in about one run in five. The details are under
[What we measured](#what-we-measured), and
[Where help is wanted](#where-help-is-wanted) lists them for contributors.

## The PC it is tested on

| Part | |
|---|---|
| Processor | AMD Ryzen 9 9900X (24 threads) |
| Graphics card | AMD Radeon RX 9070 XT, 16 GB |
| Memory | 32 GB |
| System | Windows 10 Pro 22H2 (build 19045) |

Nothing here has been tested on any other PC.

## What is ours

The tree this build is taken from, and the pull requests it includes, are
listed under [Credits](#credits). On top of them are our own changes:

| Change | What it does |
|---|---|
| Ray-tracing fix (`5af636f`) | Turns off one upstream shortcut in the ray programs, which lost the card on this Radeon in every run, and adds its switch to the shader cache key. See [Open problems](#open-problems) |
| Black beaches (`a973ff0`) | A fix from another project, ported by hand (see [Credits](#credits)) |
| `-RayTracing` launcher option (`8c5fa89`) | Starts the title's own ray tracing with the settings measured below |
| `-Profile` launcher option and the F1 menu's RAY TRACING line | Switch between Series X and Series S, each with or without ray tracing, at the start or while playing. See [Profiles](#profiles) |
| AMD FSR (`-Fsr`, the F1 menu's AMD FSR line, `Get-AMD-FSR.cmd`) | AMD's own FSR library for Windows takes the title's upscaling, as DLSS does on NVIDIA cards: FSR 4.1.2 on this card. With `-FrameGen`, AMD's frame generation too (FSR 3.1.6 on Windows 10). See [AMD FSR](#amd-fsr) |
| Launcher window (`VIctory-Launcher.cmd`) | Looks at the PC and at what a start needs, with buttons to build, to fetch AMD's or NVIDIA's files, to preload the shaders and to play. See [The launcher window](#the-launcher-window) |
| Diagnostic switches | `VICTORY_LOOK_AUDIT`, `VICTORY_LOOK_SPREAD`, `VICTORY_LOOK_WHOLE`, `VICTORY_DUMP_BAKES` and `VICTORY_VERIFY_COPIES`: test aids for the wrong colours, all off by default |
| Compact FPS counter (`3934cd3`) | One small box in the upper left corner, on by default: frame rate, frame times, lows, pipelines, card and memory. F3 hides and shows it; `VICTORY_PANEL=0` or the F1 menu's FPS COUNTER line turns it off |
| Sound in phone calls and on the police radio (`bea6d4c`) | The audio DSP's mono convolutions are computed, after upstream `eca45ac` and `9b712a6`; before, every DSP output was silent. `VICTORY_DSP_CONVOLVE=0` gives the old behaviour |
| Binocular colours (`c877e9f`) | A pipeline that declares other render-target formats than the ones bound is drawn with a variant made for the bound formats, as D3D12 needs them equal. Likely the death screen's colours too. `VICTORY_TARGET_VARIANTS=0` gives the old behaviour |
| Slow pipeline waits in the log (`23db14e`) | A log line for every pipeline wait of 50 ms or more, and a snapshot of the early pipeline list at the start. Measurement only |
| Texture blocks that hold little (`54d14ef`, `6c8555f`, `1d1b2d3`) | Such blocks get Windows' lowest residency priority, and with hardware ray tracing their textures are moved into fuller blocks so they empty and go back to the card (0.2 to 0.5 GB). See [Frame times and the 1% and 0.1% lows](#frame-times-and-the-1-and-01-lows) |
| Shaders prepared before the game starts | A start that is missing 100 or more of the pipelines you have drawn with makes them first, with progress; Esc skips. See [Filling the shader caches before you play](#filling-the-shader-caches-before-you-play) |
| Display modes and more live lines in the F1 menu | Window, borderless or exclusive full screen, VSync, the frame rate cap and mouse capture change while you play; Alt+Enter switches between window and borderless. See [The F1 menu](#the-f1-menu) |
| Save copied before each start | The newest 5 copies are kept, and the newest of each of the last 5 different saves; `scripts\restore-save.ps1` puts one back. Two games cannot run on one save. See [Your save](#your-save) |
| Mods | Folders of files that stand in for the title's own; your copy stays as it is. See [Mods](#mods) |
| Shaders translated faster, and leaner | All 19,166 shaders known here take 326 s of processor time instead of 737, and what the Radeon's driver makes of 300 of them is 4 % fewer instructions. See [Memory](#memory-what-takes-it-and-what-was-cut) for the other half of that work |
| Recovery after a lost graphics card or a layer failure | A short report, and the game starts again; after a second loss with ray tracing, a start without it is offered. See [When the graphics card is lost or the layer fails](#when-the-graphics-card-is-lost-or-the-layer-fails) |
| Textures on a full card (`VICTORY_HOLES_WHEN_FULL`) | While the card has no room for new textures, a texture a shader picks by index waited for room and drew black, or kept showing another texture (walls and signs in wrong colours), with free room inside the texture blocks already made. Now such a texture may take a free piece of an existing block (never a new block; 64 MiB kept free). On by default; `VICTORY_HOLES_WHEN_FULL=0` turns that placement off. Built, measured on a capped card (`VICTORY_VRAM_BUDGET_MB=11500`, hardware ray tracing): black or wrong-colour walls in both runs without it, none in four runs with it. Performance not cleared: at the normal budget no loss was found, but the lows, frames of 50 ms or more and memory were not shown to be the same. Six older faults it can now reach more often while the card is full stay open: a texture in an XOR layout is never uploaded; a list's upload is matched by texture and level, not by copy; a failed movie-plane upload is not asked again on the same list; a texture the host writes, placed at the same address at the same moment, can lose its copy back; a slot the title writes again between an upload and its showing can show the newer texture before that one's own upload (a frame or two of old texels); a copy list of the uploads ahead that fails is taken as run (seen in none of 766 logs) |
| Auto settings (`victory optimize`, the **Auto settings** button on the launcher's Settings page) | Looks at the PC, names the few settings there is a reason for, and writes quality presets for the F1 menu. Runs only when asked. See [docs/optimize.md](docs/optimize.md) |

## How to run it

You need Windows 10 or 11 (x64), 32 GB of RAM, an SSD and your own dump of the
title's Xbox Series build v1.0.2.1. [The installer](#install) brings a built
program and the launcher. Building it from the source also needs
[Rust](https://rustup.rs) (the toolchain is pinned) and the Visual Studio Build
Tools with "Desktop development with C++".

From the source, the short way is [the launcher window](#the-launcher-window): get the
repository, double-click `VIctory-Launcher.cmd`, and press its buttons from
top to bottom. By hand it is:

```powershell
git clone https://github.com/GamingRipperDoc/Build-Z3R0
cd Build-Z3R0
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
  also fills the shader cache and stutters more than later runs, unless you
  fill it first: see
  [Filling the shader caches before you play](#filling-the-shader-caches-before-you-play).
- Our runs set `VICTORY_CACHE_DIR` to a folder outside the source tree; the
  layer refuses a cache folder inside it.
- Logs go to `%LOCALAPPDATA%\victory\logs`.
- Under Linux there is [linux/](linux/README.md): scripts adapted from
  [lobomfz/VIctory-xmem](https://github.com/lobomfz/VIctory-xmem) that
  build this tree and run it under Wine. We have not run them; everything
  on this page was measured under Windows.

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

### Install

`Install-BuildZ3R0.cmd` installs a built Build Z3R0: no Rust and no git. Take
it from the newest release on the
[releases page](https://github.com/GamingRipperDoc/Build-Z3R0/releases) and
double-click it.

- **Where it goes.** It downloads the newest release's zip from GitHub and
  installs it in `%LOCALAPPDATA%\Programs\Build Z3R0`, without administrator
  rights. `-Dir <folder>` installs into another, empty folder.
- **What it adds.** A **Build Z3R0** shortcut to the launcher in the Start menu
  and on the desktop, and an entry in Apps & features.
- **What it holds.** The program with Microsoft's Direct3D runtime, the
  launcher, the scripts and the docs. There are no game files, and no files of
  AMD's or NVIDIA's: the launcher's **Download** buttons fetch those into the
  install. Your copy of the title stays outside the install's folder.
- **Updates.** At each start the launcher asks GitHub in the background whether
  a newer release is out; it never waits for the answer. When one is out, the
  top right of the window says so. Clicking it shows the release notes and
  **Update now**, which closes the launcher, updates and opens it again.
  An update keeps your settings, `launcher.json`, your saves and the shader
  caches. `Install-BuildZ3R0.cmd update` does the same from a console. If an
  installer run is cut short, the launcher and the start scripts start nothing
  until you have run `Install-BuildZ3R0.cmd` again, which repairs the install.
- **Uninstall** from Apps & features. It removes the program, its shortcuts
  and the entry, and asks whether to remove your settings too. Your saves,
  shader caches and logs stay.
- **When GitHub does not answer the installer**, it asks through the
  [GitHub CLI](https://cli.github.com) if that is installed and signed in.
  Otherwise, download the zip from the release page and run
  `Install-BuildZ3R0.cmd -Zip <the zip>`. It needs no account, and never asks
  for a token or keeps one.
- **Windows may warn** that the file comes from the internet (SmartScreen:
  **More info**, then **Run anyway**). It is a text file: Notepad shows what it
  does.
- **It uses the Windows PowerShell that comes with Windows.** It runs with
  `-ExecutionPolicy Bypass` for that run only and never changes the policy.
- **Making a release.** `scripts\make-release.ps1 -Version <x.y.z>` builds the
  zip and checks that nothing of the PC's user, and not the path of the folder
  it was built in, is in it. It publishes nothing: the zip and
  `Install-BuildZ3R0.cmd` are attached by hand to a release tagged `v<x.y.z>`.
  Versions are dates: 2026.12.9 is the release of 9 December 2026.

### The launcher window

Double-click `VIctory-Launcher.cmd` in the repository's folder. A window
opens that looks at your PC, finds what a start needs, and has a button for
each thing that is missing. The bottom line says whether you can play, or what
comes first; the button to press next is the one in colour. **What a start
needs** and **This PC** show:

| Line | What it shows | Its button |
|---|---|---|
| This PC | Windows, processor, memory (and how much of it is free now) and graphics card, with a note when something does not fit (under 32 GB, started as administrator, a PC other than the one tested) | none |
| Your copy of the title | The folder, found by itself beside the repository, from `victory.toml` or from last time | **Browse** picks the folder; **Search** looks through your disks, four folders deep |
| The program | Whether it is built, and when; in an install, its version | **Build**; without Rust or the C++ build tools, the button opens the page to get them; none in an install |
| Direct3D runtime | Whether Microsoft's runtime is beside the program (Windows 10 needs it; an install always has it) | **Get it** fetches it and builds again; none in an install, where a missing file means running the installer again |
| AMD FSR files, NVIDIA DLSS files | Whether they are there | **Download** fetches them from AMD or NVIDIA, as `Get-AMD-FSR.cmd` and `Get-NVIDIA-DLSS.cmd` do |
| Shader cache | Empty, partly filled by playing, or preloaded and when | **PRELOAD SHADERS**, at the bottom |

**How to play** holds the choices: what it looks like (console, picture size,
ray tracing), how smoothly it runs (upscaling, frame generation, frame
rate, unified memory) and which [mods](#mods) are on. At the bottom are two
large buttons:

- **PRELOAD SHADERS** fills the shader caches for the choices made, without
  starting the game. It is `-Precache`, described in the next section.
- **PLAY** starts the game with them.

Beside them the window says what to know before a start. It never keeps you
from playing:

- **Little memory free** (under 13 GB): the game may freeze while it loads or
  shut itself down. The window names the open programs that take the most, for
  you to close; it closes nothing. A start with 4 GB free failed that way here
  and one with 13.7 GB free worked; nothing between was tried.
- **AMD's or NVIDIA's files missing** for the upscaling you picked: the game
  then uses its own upscaling, without frame generation. The frame generation
  line says so too, and your choice comes back when the files are there.

**Settings**, at the top, opens the Settings page: the F1 menu's own
settings, as the program lists them (display mode, VSync, frame rate cap, mouse
capture, ray tracing, quality preset and the rest), grouped by what they
decide and saved to `victory-settings.txt` as the menu saves them.

- The lines the window also has (console, picture, upscaling, frame
  generation, frame rate, unified memory) open with the window's choices, and
  **Save** changes those too.
- The others open with what the file holds, or `(play default)` when it holds
  nothing for them; picking `(play default)` takes the line out.
- DLSS and FSR exclude each other, as in the window. The Series S picture line
  is shown but cannot be changed: the launcher's start does not read it (on
  Series S the DLSS line sets the picture size).
- **Auto settings** on the page saves its changes, then runs
  `victory optimize --apply` on the menu's file: it looks at the PC, prints the
  settings there is a reason for and why, and writes quality presets that the
  QUALITY PRESET line offers, on the page and in the F1 menu. It changes none
  of the window's choices; [docs/optimize.md](docs/optimize.md) says what it
  picks and how to take it back.
- **Cancel** saves nothing.

What to know about it:

- **Each button works in a console window of its own**, where you see what
  it does and what went wrong. The launcher waits until you close it.
- **It starts `scripts\play-foxhound.ps1`** with the choices as options, so
  everything this README says about that script holds.
- **The window and the F1 menu show the same choices.** The window opens
  with what the menu saved. Before a start it takes the lines for its own
  choices out of `victory-settings.txt`; the menu's other switches stay.
- **It remembers** your folder and choices in
  `%LOCALAPPDATA%\victory\launcher.json`, outside the repository.
- **`VIctory-Launcher.cmd check`** prints what it found as text, without any
  path, to paste into a bug report.
- **It installs nothing.** It is a script for the Windows PowerShell that
  comes with Windows 10 and 11. Building from the source still needs Rust and
  the C++ build tools; [the installer](#install) brings a built program
  instead. In an install, the window's title shows the version, there is
  nothing to build, and a newer release shows at the top right.
- **Tested on the PC above only.** What it does on an NVIDIA or Intel card,
  on a laptop with two cards and on Windows 11 is written from
  documentation and has not been run there.

### Mods

A mod is a folder of files that stand in for the title's own files while you
play. Your copy is never changed: when the title opens a file, the layer looks
in the mods that are on first and hands over theirs if they have it.

1. In the launcher, press **Choose...** beside **Mods**, then **Open the
   folder** (`%LOCALAPPDATA%\victory\mods`).
2. Put each mod there in a folder of its own, laid out like the title's folder:
   `mods\Brighter signs\data\signs.bin` stands in for `data\signs.bin` of
   your copy.
3. Press **Look again**, tick the mod and press **Save**. Take the tick away and
   the next start is without it.

What to know about them:

- **Whole files only.** The title keeps most of its data in a few large archives
  and texture packs. A mod replaces such a file as a whole, in the title's own
  format. A file the title cannot read stops it at the start or when it needs
  it, so when a start fails with a mod on, take its tick away first.
- **Files the title looks for and does not have** can be added too. A title that
  lists a folder sees its own files alone.
- **No code.** The title's program and its DLLs always come from your copy.
- **Two mods with the same file:** the one later in the list (by name) is used,
  and the page says so. It also says when your copy has none of a mod's files,
  which is what a folder too many looks like.
- **A line about the mod** goes in a file `about.txt` in its folder; the page
  shows the first line. Links to other folders or files are left out.
- **Preloading** does not see shaders a mod brings; those are translated while
  you play.
- **From a command line:** `scripts\play-foxhound.ps1 -Mods 'one|two'` takes the
  folders' names, and `victory play --set "VICTORY_MODS=C:\path\one|C:\path\two"`
  full paths. There the last one goes over the others, and a restart from the F1
  menu is without them (`--set` is for one start). The log has a line
  `mod folder=... files=...` for each.

### Filling the shader caches before you play

A start with 100 or more of the pipelines you have drawn with missing from the
caches (after an update of the translator or the driver, or a change of the ray
tracing mode) makes them before the game starts, with progress; Esc skips. A
first start translates the title's shaders instead. `-NoWarmup`
(`--no-warmup` for `victory play`) leaves it out. `-Precache` below does all of
it.

A first start is slow and stutters because two caches are empty: the layer's
translations of the title's shaders, and the driver's compiled pipelines.
`-Precache` fills both and does not start the game:

```powershell
scripts\play-foxhound.ps1 -Exe '<your dump>\game_scarlett_master.exe' -Dlss off -Precache
```

- **Give it the options you play with** (`-Profile`, `-Fsr`, `-More`). The
  translations depend on some of the launcher's switches and on the card,
  and a run only uses those that were made with the same ones.
- **First it translates every shader in your copy.** On the PC above that
  was 25,782 shaders in about 2 minutes, on every core; 203 do not translate
  and are not used. The run after it took 3,954 shaders from the cache and
  translated none.
- **Then it makes the pipelines that earlier runs wrote down**, so that the
  driver's own cache has them: 88,841 in about 5 minutes here. On a new
  install that list is empty and this part does nothing. Run `-Precache`
  again after your first session.
- **Some pipelines crash the driver's compiler** (85 here). Each is made in
  a process of its own, so a crash costs that one pipeline; its name goes
  to `warm-bad.txt` in the cache folder and it is not tried again.
- **It can be stopped** with Ctrl+C and goes on from there the next time.
- **When to do it again:** after pulling a change under
  `crates/victory-shader` (the translations start over), and after a driver
  update (the driver's cache starts over).
- **The caches stay on your PC.** They hold the title's own code in another
  form: do not post or share them.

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

### The F1 menu

Press F1 while the game window is in front. A box of settings opens in the
middle of the picture, and the game goes on behind it.

| Key | What it does |
|---|---|
| F1 | Opens and closes the menu |
| Up, Down | Move to another line |
| Left, Right | Change the value of the line (Enter also steps to the next value) |
| Enter | On one of the last four lines: does what the line says. On DISPLAY MODE: switches to the mode shown |
| Esc | Closes the menu (and switches to the DISPLAY MODE shown) |
| F3 | Shows and hides the stats panel, with the menu open or closed |
| Alt+Enter | Switches between window and borderless full screen, with the menu open or closed |

While the menu is open the title gets no keyboard input, so the arrow keys
move nothing in the game. A controller still reaches the game.

Each line ends with a mark that says when a change shows:

- `LIVE` applies as you change it: FRAME RATE CAP, FPS COUNTER, VSYNC, MOUSE
  CAPTURE, and FRAME GENERATION when the game was started with frame
  generation ready. DISPLAY MODE applies on Enter or when the menu closes.
- `RST` applies at the next start; most lines are read once when the game
  starts.
- `FIXED`, on FRAME RATE CAP: `VICTORY_FRAME_INTERVAL_MS` is set and wins.
  `N/A`: VSYNC while frame generation shows frames of its own, or MOUSE
  CAPTURE without a title window.
- A `*` after the mark: changed but not saved. Every change is saved at once,
  so a `*` means the settings file could not be written (the menu says so).

The last four lines of the menu:

| Line | What Enter does |
|---|---|
| SAVE AND RESTART NOW | Saves the changes, ends the game at once and starts the launcher again with them. Anything the title has not saved itself is lost |
| SAVE FOR NEXT START | Saves the changes; they apply the next time you start the launcher |
| RESET ALL TO PLAY DEFAULTS | Deletes the saved settings; the launcher's own options apply again at the next start |
| CLOSE | Closes the menu |

What the menu saves goes to `victory-settings.txt` in the repository's folder
(git ignores it). The launcher applies that file at every start, over its own
options: once the menu has saved RAY TRACING ON, `-Profile series-x` on the
command line no longer turns it off. Delete the file, or pick RESET ALL TO
PLAY DEFAULTS, to get the command line's options back. `victory play` keeps
its own file, `%LOCALAPPDATA%\victory\victory-settings.txt`, and applies it the
same way. Started any other way, the menu saves there too (or in the folder
`VICTORY_HOME` names).

The lines that matter most on an AMD card:

| Line | Values | Notes |
|---|---|---|
| AMD FSR (IN PLACE OF DLSS) | OFF, QUALITY, BALANCED, PERFORMANCE, NATIVE | Needs `Get-AMD-FSR.cmd` once; see [AMD FSR](#amd-fsr) |
| FRAME GENERATION | OFF, 2X to 6X | With AMD FSR every value from 2X up gives 2X; the higher ones are DLSS's |
| FRAME RATE CAP | NONE, 120, 60, 30 | Live |
| FPS COUNTER (F3) | ON, OFF | Frame rate, frame times, lows, pipelines, card and memory in a small box in the upper left corner; F3 hides and shows it for the run, this setting is what each start does. Live |
| DISPLAY MODE | WINDOWED, BORDERLESS FULL, EXCLUSIVE FULL | Live. Exclusive full screen gives the screen back when you switch away and takes it again when you return. It is refused with frame generation, which needs its own swap chain: the menu then says so and stays borderless |
| VSYNC | OFF, ON | Live; off while frame generation is on |
| MOUSE CAPTURE | OFF, ON | Live |
| QUALITY PRESET | QUALITY, BALANCED, PERFORMANCE | Shown only after **Auto settings** (or `victory optimize --apply`) wrote presets. Picking one sets the CONSOLE, RAY TRACING, picture, FSR and DLSS lines as if changed by hand; they apply at the next start. The presets are guesses |
| CONSOLE | SERIES X, SERIES S (FASTER) | With RAY TRACING, the [profile](#profiles) |
| RAY TRACING | OFF (LIGHT ESTIMATE), ON (SLOWER OUTDOORS) | |
| SERIES X PICTURE | 2560X1440, 1080P TO 1440P, 3840X2160 | |

The DLSS and DLSS MODEL lines are for NVIDIA cards. The lines further down,
from LIGHT ESTIMATE to CONSTANTS HEAP IN PLACE, are the layer's own switches;
the first value of each is what the launcher starts with. Leave them alone
unless you are testing something. The menu shows 20 lines at a time and
scrolls as you move.

### Your save

Before each start the save is copied: the `saves` and `storage` folders of
the title's data folder (about 1 MB here), not its crash dumps. The copies go
to `%LOCALAPPDATA%\victory\save-backups\data\<title>\auto-<number>-<time>`,
with the time in UTC. A start with a save that has not changed makes no new
copy. The newest 5 are kept, and the newest copy of each of the last 5
different saves, so that a save gone bad can't push the good one out by
being started again and again. `VICTORY_SAVE_BACKUPS=<number>` keeps more;
`0` turns it off. Copies you made yourself are never touched.

To put one back, close the game and run, in the repository's folder:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\restore-save.ps1
```

That lists the copies and changes nothing. Add `-From <name from the list>`
to restore one. The save that was there is moved aside, not deleted, and the
script prints how to undo the restore. The copies are on the same drive as the
save, so they do not help if that drive fails.

A start is refused, and says why, while the game already runs with that save
(each would write over the other's progress) and after a restore that was cut
off before the copy was in its place.

### When the graphics card is lost or the layer fails

If the graphics card is lost during play (Windows' "device removed"), the game
writes a short report and closes; the launcher then tells you and starts the
game again in 30 seconds, unless you press Cancel. Pick your save as usual:
what the title had not saved is gone. Another failure the layer cannot recover
from, such as Windows having no more memory to give the game, is handled the
same way, and the box says what happened.

- A second loss within 5 minutes is not followed by a restart.
- A second loss with the same ray tracing (the title's own or hardware) within
  a few hours offers a start without ray tracing, that once. Nothing is
  switched without a Yes.
- Card losses and other failures count together for both.
- The reports stay on this PC, in `%LOCALAPPDATA%\victory\card-lost`. They
  hold the error, the time, the ray-tracing mode, the switches by name (values
  only for plain ones), the PC's and the card's memory use, and the layer's
  own words for a failure and its last steps, with addresses and hashes
  masked; no game data and no folders.
- It is the launcher's (`scripts\play-foxhound.ps1`), not `victory play`'s.
  `-More @{VICTORY_CARD_RECOVERY='0'}` turns it off; test runs with scripted
  keys leave it out unless it is `'1'`.

### AMD FSR

`-Fsr quality` hands the title's upscaling to AMD's own FSR library for
Windows. The scene is then drawn at 1706x960 and upscaled to 2560x1440. On
this card the library runs FSR 4.1.2; it also offers FSR 3.1.6 and 2.3.4,
which is what cards without FSR 4 would get (not tested here).

```powershell
.\Get-AMD-FSR.cmd
scripts\play-foxhound.ps1 -Exe '<your dump>\game_scarlett_master.exe' -Fsr quality
```

- `Get-AMD-FSR.cmd` is needed once. It downloads AMD's three files (87 MB,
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

### Frame times and the 1% and 0.1% lows

Measured on 3 December 2026, release build, 2560x1440, ray tracing off unless
said, runs of 450 seconds from a test save, every frame's time written down
(`VICTORY_FRAME_TIMES`). "1% low" is the frame rate at the slowest 1% of
frames, "0.1% low" at the slowest 0.1%.

| Stretch | Mean | 1% low | 0.1% low | Longest frame |
|---|---|---|---|---|
| The opening (20-300 s) | 36-41 fps | 14-15 fps | 7-9 fps | 2.1-2.5 s (loading) |
| Past the scene change (300 s on) | 24-27 fps | 6-9 fps | 3-4 fps | 0.3-1.4 s |

What was tried, three runs each way:

- **The frame-rate cap at 30** (the F1 menu's FRAME RATE CAP) cost the
  opening a quarter of its frame rate (27 fps) with no better lows, and only
  trimmed the longest frames past the scene change. Not a fix.
- **Residency priorities** (texture blocks that hold little at Windows'
  lowest; `VICTORY_RESIDENCY_PRIORITY=0` turns them off), with hardware ray
  tracing on: past the scene change 19.3-19.6 fps against 14.3-14.5, frames
  of 100 ms or more 155-166 against 262-264, the longest about 1 s against
  1.6-4.7 s; the opening the same. Two complete runs each way. On by default.
- **Moving textures out of nearly empty blocks** (texture blocks go back to
  the card only when empty; `VICTORY_RELOCATE`), with hardware ray tracing
  on: past the scene change the card used 14.0-14.3 GB against 14.5, 0.2-0.5
  GB less, 4-6 fewer blocks, 2-8 blocks given back a run against none; frame
  rate and lows the same; no black or stale textures in pictures of the
  window. Three runs each way. On by default with hardware ray tracing, off
  without it (not measured there); `VICTORY_RELOCATE=1` or `=0` sets it
  either way. Details: `docs/texture-relocation-plan.md`.
- **Where the slowest frames go:** preparing submissions on the CPU, 45-77 ms
  of a 110-250 ms frame, of which copying title memory up to the card 100-160
  MB at a time; the card's own wait 5-12 ms. Of the copies, most was the
  refresh threads waiting for the guards' lock. Guarding on one thread ahead
  of them (`VICTORY_GUARD_AHEAD=1`) cut that waiting to a tenth, and the
  frames were no faster, the longest a little longer: off by default. What
  else those frames spend their time on is not known yet; it lies outside
  the copies.

### Ray tracing: a long session and what it costs

Measured on 29 November 2026, release build, 2560x1440, shader cache filled.

**A 68-minute session with `-RayTracing`** went from the opening into free
play with no crash and no card loss. It got slower as it went: about 20
frames a second at first, about 11 later, 2 to 8 at the end. The process's
memory grew from 31.4 to 48.5 GB on this 32 GB PC, so late in the session
Windows was paging. One drawing fault was seen: bright green rectangles on a
vehicle's cab at night.

**The comparison runs** start from a profile without progress, which plays
the title's first opening. They use two stretches of it: a heavy outdoor one
(about 3,300 draws a frame, 62 to 172 seconds after the scene starts) and a
light one (about 1,650 draws, 182 to 252 seconds after). "Card busy" is the
frame time less the time the card had nothing of ours queued.

Heavy stretch, median frame time, one run a line unless it says otherwise:

| Settings | Frame time | Frames a second | Card busy a frame |
|---|---|---|---|
| Series X, ray tracing off | 37.6 ms | 26.6 | 30.7 ms |
| Series X, `-RayTracing` (3 runs) | 78.5 to 83.8 ms | 11.9 to 12.7 | 62 to 73 ms |
| The same with `-Fsr performance` | 64.5 ms | 15.5 | 52.5 ms |
| Series S, ray tracing on (`-Profile series-s-rt`; a compile ran beside it) | 53.2 ms | 18.8 | 40.4 ms |
| `-RayTracing`, water light off (`VICTORY_WATER_LIGHT=0`) | 73.1 ms | 13.7 | 60.4 ms |
| `-RayTracing`, probe rays off (`VICTORY_ACTIVATE_RAYS=0`; picture not judged) | 64.7 ms | 15.5 | 53.5 ms |
| `-RayTracing`, textures to 60 % of the card's budget | 85.1 ms | 11.8 | 70.8 ms |
| `-RayTracing`, room left on the card for most of the ray memory (1.9 of 2.7 GB on the card) | 81.3 ms | 12.3 | 68.2 ms |

In the light stretch the frame took 25.7 ms (38.9 frames a second) without
ray tracing and 31 to 37 ms with it.

What the numbers say:

- **The card is the limit with ray tracing.** It adds 32 to 42 ms of card
  time a frame on Series X. Drawing fewer pixels takes off only part of it.
- **Probe rays are 10 to 15 ms of that**, the water's light a few at most.
  About 23 ms a frame is shared by the structure builder, the tree walks in
  the ray programs and hit shading, and is not split yet.
- **Card memory is not the cause.** Freeing it, or moving the ray memory
  onto the card, did not cut the card's time.
- **Waits of the submitting thread are not the cause either.** A test change
  that took away up to four in ten of its round trips to the card left the
  frame time about where it was (72.9 to 75.3 ms in 3 runs, inside what
  runs differ by). It is not in this tree.
- Once, with the texture line at 60 % and the windows of title memory raised
  to 6 GB on the card, the card was lost after 60 seconds (`0x887A0020`).
  The texture line alone ran clean.

What `-RayTracing` turns on, for anyone who wants to look into the cost:

| Part | Work a frame | Where |
|---|---|---|
| The title's structure builder (`VICTORY_BVH_BUILDER=1`) | 227 to 242 build dispatches (182 on Series S) | `crates/victory-gpu/src/pipeline.rs` |
| Tree walks in the ray programs | 36 to 38 dispatches; each node read is a look-up in a 16 MB directory, done in the shader | `crates/victory-shader/src/emit/lower.rs`, `intersect.rs` |
| Hit shading and probe rays | about 650 more dispatches, about 600 pipelines of their own, 13,500 more descriptor slots | `crates/victory-gpu/src/pipeline/make.rs` |
| The water's tiled light (`VICTORY_WATER_LIGHT=1`) | a few ms at most | `crates/victory-gpu/src/pipeline/make.rs` |

**Why neither the processor nor the card looks busy.** A frame is one chain
of steps that wait on each other. The layer's one submitting thread prepares
the frame for 35 to 45 ms and then waits 20 to 35 ms for the card, whenever
the next piece reads memory the card is still writing. The card in turn
stands idle 6 to 13 ms behind it. Over the long session the process used 36
to 40 % of the 24 threads and no thread reached 100 %.

**Where the memory goes.** Of about 31 GB at the start of a ray-tracing run:
12 to 14 GB is card memory that AMD's driver charges to the process a second
time (about 2 GB of it in RAM; this is inferred, not proven), about 10 GB is
PC memory lent to the card, about 5 GB the title's own heaps, 1.5 GB the ray
structures and 1.5 GB the layer's own. Over the session the memory lent to
the card grew from 9.9 to 15.1 GB, which is Windows' ceiling for it on this
PC, and pushed the memory the process keeps in RAM from 19.8 down to 8.9 GB.
The ray structures reach the layer's cap of 3 GB after about 32 minutes.
About 8 GB of the growth is not accounted for.

**Texture loading falls behind with ray tracing on.** In a five-minute run
at a later place in the game the layer uploaded 2.0 GB of textures and about
9,000 stayed waiting to the end; without ray tracing 7.8 GB came in and
about 2,500 were left.

### Brought over from the NVIDIA trees: built, not measured yet

On 30 November 2026 the work of
[Leslie-d-a/VIctory-NVIDIA-HWRT](https://github.com/Leslie-d-a/VIctory-NVIDIA-HWRT)
and of the tree under it,
[trustno1-coder/VIctory-NVIDIA](https://github.com/trustno1-coder/VIctory-NVIDIA),
was ported onto this one. [PROVENANCE.md](PROVENANCE.md) says whose work
each piece is. Those trees were measured on GeForce cards under Windows 11.
**Here everything below compiles and passes the lints; only hardware ray
tracing has been measured on the Radeon so far** (below the table), so the
other numbers are not ours.

| What | How it is switched | State here |
|---|---|---|
| Hardware ray tracing: the title's ray-traced light through DXR 1.1 in place of its own loops over its structures | `VICTORY_HW_RT=1`, with `VICTORY_AMBIENT=0` | Off. Needs DXR 1.1, which the RX 9070 XT has; asked for on a card without it, it changes nothing and says so once |
| Long sessions: command allocators and spare buffers trimmed, list budgets packed, list preludes pooled, a cap on view entries nobody releases | `VICTORY_ALLOCATOR_TRIM`, `VICTORY_BUDGET_PACK` (the launcher sets these to 1), `VICTORY_PRELUDE_POOL`, `VICTORY_OWNERLESS_VIEWS` | On |
| Texture copies let go under video-memory pressure | `VICTORY_SLOT_EVICT=1` | Off here: it lets go at 85 % of the card's budget, and this tree's own sweep keeps to about 95 %, so the two have to be measured together first |
| Compute and mesh programs: every access to their shared memory bounds-checked, its first set-up always on thread 0 | `VICTORY_LDS_BOUNDS`, `VICTORY_LDS_FIRST_INIT` (`=0` turns each off) | On. These change translated shaders |
| Ray tracing with the title's builder: its low memory reserved at the start | `VICTORY_LOW_EARLY_MB` | On with the builder |
| Processor time of a frame: descriptor slots without a lock where nothing changes and taken 256 at a time for a command list's tables, pooled scratch buffers, retired resources in batches, write faults that ask about one page | `VICTORY_UAV_POOL`, `VICTORY_READBACK_POOL`, `VICTORY_RETIRE_BATCH`, `VICTORY_PAGE_ASK` (`=0` turns each off) | On |
| The next submission prepared while the last is sent | `VICTORY_SUBMIT_SPLIT=1`, `VICTORY_OFF_LINE=1` | Off |
| Guarded textures hashed every n-th frame | `VICTORY_TEXTURE_HASH_EVERY` (8; that tree's launcher sets 64) | 8 as before |
| Threads on the processor die the title does not use (Ryzen 9 with two dies) | `VICTORY_OTHER_LLC=1`, `VICTORY_THIN_THREADS=6` | Off |
| A build with Microsoft's mimalloc | `cargo build --release -p victory --features mimalloc` | Off |

- **The shader translator is still this tree's.** That fork carries another
  line of the translator, which lacks the fixes the Radeon driver needs.
  Only its lifting of the title's ray-tracing loops was taken, on top of
  ours and behind `VICTORY_HW_RT`.
- **Shaders have to be preloaded again** after this change: the cache's key
  follows the translator's source.
- **Not taken:** that fork's loader hooks (they hold bytes of the title's
  executable), its lowering for cards with 32-lane waves (a Radeon has 64),
  its NaN guard and its early depth test for every program.

#### Hardware ray tracing on the Radeon: first measurements

On 2 December 2026 hardware ray tracing was run on the RX 9070 XT for the
first time: six unattended runs of the opening at 1440p, without an
upscaler or frame generation, with `VICTORY_HW_RT=1`, `VICTORY_AMBIENT=0`
and `VICTORY_AMBIENT_SPECULAR=0` on the Series X profile (the title's own
builder off).

| | Heavy outdoor stretch | Light stretch |
|---|---|---|
| Hardware ray tracing, six runs | 40.1 to 42.3 ms a frame (average 40.9, 24 frames a second) | 25.8 to 27.8 ms (five runs) |
| The title's own ray tracing, three runs | 64.0 to 71.2 ms (average 68.7, 15 frames a second) | 29.4 to 30.0 ms |
| No ray tracing | about 38 ms | 26 to 27 ms |

- **It traces on the card.** The log shows the title's structures built
  there throughout a run (about 30,000 top-level builds and 100,000 refits
  in five minutes) and about 900,000 lookups that found theirs against 209
  that did not, all at the start.
- **All 64 of the title's ray-tracing programs in our cache translate and
  lift** (one did not; the fix is in `Lower::mask_number`), and with the
  switch on every cached shader that holds a program translates.
- **One run of the six lost the card** (`0x887A0006`, the card stopped
  answering). That run got further than the others: in its last 20 seconds
  it bound 54 pipelines for the first time (3 and 5 in the two runs beside
  it), which reads as the next scene coming in. Within one second the
  ray-tracing builder then reported 56 pieces of geometry it could not
  decode, the card's memory stood at 13,988 of 14,046 MB, and three seconds
  later the card was gone. The five other runs ended before that point and
  show none of those messages.
- **Past the opening it does not hold up on this card.** Two runs of 450
  seconds went on into the next scene and kept the card, but the frame rate
  fell from about 35 frames a second to between 5 and 15 and stayed there
  (21 to 25 at the same place without ray tracing). The builder's counters
  say why: in half a minute its structures on the card grow from about
  300 MB to about 3,000 MB, with 1,300 MB more to update them, and it
  builds more than 20,000 of them in two minutes while it lets others go
  and builds them again. The card holds 12.5 to 14 GB before that moment
  and 15.3 to 16.1 GB after, against a budget of about 14 GB.
  `VICTORY_TEXTURE_ROOM_PERCENT=75` did not change it.
- **The card losses were the builder freeing structures still in use.** A
  diagnostics run's report put the card's fault inside a freed ray-tracing
  structure: a structure let go (unused for a while, outgrown, or with the
  title's memory) was freed while a scene structure built before it could
  still point at it. 4 of 7 runs that got that far lost the card. Now each
  scene structure holds what its last build could point at until its next
  build reaches the card (`tlas_named` in `hwrt.rs`), and the structures may
  take `VICTORY_HW_RT_BUDGET_MB` (768 by default, `0` for no limit) before
  those unused longest are let go early. **Three runs of 450 seconds since:
  no card lost.** The structures stay at 750 to 1,000 MB where they reached
  3,000. In two of the three the frame rate came back to 21 to 32 frames a
  second after the scene change (about what it is there without ray
  tracing); in one it stayed at 6 to 15, with the card's memory still 0.5 to
  1.3 GB over its budget. **So the switch stays off** until the rest of the
  card's memory is held to a line as well, and until it has run longer than
  seven and a half minutes.
- **25 December 2026: a scene of nothing but missing meshes.** A mesh that
  was let go of and is not built again yet was left out of the scene. In a
  test here the card stopped responding when a ray was traced through a
  scene whose only mesh was missing, and the title builds many scenes of one
  mesh. A missing mesh now gets a tiny stand-in, and the same scene is traced
  without trouble. Whether this is behind the two sessions that ended with
  the card not responding (6 and 7 December) is not known.
- **3 December 2026: the card is still lost now and then.** Of 22 runs
  with hardware ray tracing that reached the world, 4 lost the card, at 212
  to 416 seconds, once still in the opening. It is not the card's memory:
  shrinking the structures' budget by what the card was over (down to 192
  MB) changed nothing (1 loss in 4 runs with it, none in 4 without) and was
  taken out again, and moving textures (above) does not change it either.
  The one report caught (diagnostics build, `VICTORY_D3D12_DRED=light`) puts
  the fault in freed memory while the card was building a batch of
  structures; which build of the batch is not known yet. Four runs with the
  full report (`VICTORY_D3D12_DRED=1`) kept the card.
- **Not compared yet:** the picture against the title's own ray tracing
  frame for frame (the pictures we took of the same scene look alike in
  light and exposure, but are of different shots), and the hitches.

### Brought over from victory-memory-stack and VIctory-xmem: built, not measured yet

On 1 December 2026 two more repositories were gone through for what applies
to a Radeon under Windows:
[skornuta/victory-memory-stack](https://github.com/skornuta/victory-memory-stack),
a series of patches that cut memory (measured on an RTX 5080), and
[lobomfz/VIctory-xmem](https://github.com/lobomfz/VIctory-xmem), the tree
for Linux with an AMD card. [PROVENANCE.md](PROVENANCE.md) says whose work
each piece is. **Everything below compiles and passes the lints and the
unit tests; none of it has been run with the title yet.**

| What | How it is switched | State here |
|---|---|---|
| Hang watch: when the title begins no frame for so many seconds, every thread's stack goes to the log, and once more at twice that. A thread that is just loading a library can no longer hang the report, and itself with it | `VICTORY_HANG_WATCH_S=<seconds>` | Off |
| Shaders note which textures of the view heap they read, so that slot eviction can also let go of textures no shader has read for a minute | `VICTORY_BINDLESS_FEEDBACK=1`, with `VICTORY_SLOT_EVICT=1` | Off. With it on, shaders are translated differently and kept in a cache of their own, and pipelines in a library file of their own, so both are made again |
| Texture pool: a piece takes the tightest free range that fits, and pieces still resting are not counted as room | `VICTORY_POOL_LOWEST_FIT=1` and `VICTORY_TEXTURE_ROOM_RESTING=1` give the way before | On |
| Pipelines: a frame number older than the last one seen no longer gives the wait for a pipeline its whole budget back | | On |
| Preload: only pipelines the compiler crashed or hung on are left out for good, not every one a worker failed at (a full disk did that) | | On |
| Loader: relocation targets past the image are skipped, not wrapped around | | On |
| BC7 textures: their dictionary read 32 indices an entry | `VICTORY_BC7_DICTIONARY=1` (`0`: as that tree read it before) | Off: read as this tree always has. The three readings differ, and it takes real textures to tell which is right |
| `cargo xtask switches`: the switches the documents name that no source reads | | A report. The names it gives were looked at on 2026-12-22: switches the scripts read, switches the documents say are not in this repository, and test data |
| A way to build and run under Linux | [linux/](linux/README.md) | Not run by us |

- **Most of the memory-stack series was here already.** Its slot eviction,
  allocator and scratch trims and budget packing came with the NVIDIA
  trees' work above, and this tree has a prelude pool of its own.
- **Not taken from it: detiling textures on the card.** There it freed 9 to
  12 GB of staging memory. This tree pools its staging buffers and lets
  idle ones go; in the last diagnostics run its sweep released a few MB at
  a time, so that memory is not there to win. Also not taken: its memory
  log and its compare in pieces, which build on code this tree does not
  have.
- **VIctory-xmem's unified memory cannot come to Windows.** Its patched
  RADV maps the title's memory into the card's address space, so nothing
  is copied. That is done in the Linux driver, and AMD's Windows driver
  has no such door. What this tree can do of it is under "Unified memory"
  below. The [linux/](linux/README.md) folder here does not have that
  path either: it runs this tree's ordinary one under Wine, and points to
  that repository for the fast one.

### Brought over from two more projects: built, not measured in play yet

On 7 December 2026 three pieces of two more projects (named in
[Credits](#credits)) were re-made here by reading them; neither shares history
with this tree. [PROVENANCE.md](PROVENANCE.md) gives their commits. Two are left:
one buffer for all format copies took the place of the third. **They
compile and pass the lints and their unit tests; none has been measured with
the title yet.**

| What | How it is switched | State here |
|---|---|---|
| A 32-bit wait of the card compares its value under the title's mask | `VICTORY_WAIT_MASK=1` | Off |
| The title's ray-tracing structure memory watched through detours of two of its functions, which stay callable. Only recorded, nothing changed | `VICTORY_HW_RT_TITLE_MEMORY=observe` | Off. The detour table holds a hash of the bytes it displaces, never the bytes |

### Memory: what takes it, and what was cut

From the logs of earlier sessions on the PC above and small tests of the
card's driver, 25 December 2026. **The changes below are tested, but no
session in the game has measured them yet.**

In the world without ray tracing (4 December) the process held 29.2 GB, the
card 12.6 GB of the 13.0 GB Windows gives it, and 2.3 GB of the PC's memory
was free:

- **12.6 GB of the 29 are the card's.** This driver counts every byte on the
  card against the process as well. Only using less of the card's memory
  lowers it: textures and what the title draws into are 7.0 GB of it, buffers
  2.9 GB.
- **4.9 GB are copies** of title memory that the card reads (7.4 GB with the
  title's ray tracing). See
  [Unified memory](#unified-memory-what-a-pc-can-do-of-it).
- **The title's own memory** is most of the rest. About 0.5 GB is not
  accounted for. Of the 1 to 1.5 GB of the card's nobody could name at the
  title's menu, some 0.8 GB should be the driver's rounding of small buffers
  (below): that is what the 4,096 made ahead cost in a test of their own.

What was kept or made for nothing, and is not any more ("before" is from logs
of sessions; "now" is checked in tests on the RX 9070 XT, and not yet measured in the
title):

| What | Before | Now |
|---|---|---|
| Command lists | Each one ever opened keeps 1 MB. Some 650 were open and idle, because a list the title had sent got a new one at once | A title list has one only while it is recorded |
| Spare buffers while memory is short, which on 32 GB is the whole time in a world | All thrown away once a second, and some 75 made again for the next frame (70 take 27 ms in a test here). 100 to 190 read-back buffers and up to 109 upload buffers made and freed a second, 0.4 ms each | Kept while they are used; what nobody asked for in ten seconds goes, eight at a time |
| Memory for what goes up to the card | Up to 768 MB kept from the busiest moment on, in blocks of 8 MB or more | Goes by the same rule, in blocks from 1 MB |
| Staging blocks for textures | 320 to 512 MB of empty ones kept beside some 60 MB in use | Eight at most stay, as before, and all but one go when nobody asked for them in ten seconds (the last one too while Windows is nearly out of memory to give) |
| Copies of title memory made for a read across a 4 MB line | A second copy of both sides, 250 to 500 MB in a world | A draw's vertices, indices and arguments take only what lies around the line (256 KB to 2 MB on each side; what reaches further takes both sides whole), as long as the two sides have no whole copy. `VICTORY_WINDOW_LINES=0` gives the old behaviour |
| Small buffers on the card | The RX 9070 XT's driver takes 256 KB for each, on the card and of the PC's memory, however small it is. The 4,096 of 64 KB made ahead took 1 GB of both | Those of up to 192 KB lie in shared pieces of 256 KB: the 4,096 take 256 MB, and are made in a quarter of the time (0.4 s for 1.7). `VICTORY_SMALL_HEAPS=0` gives the old behaviour |
| Copies between two formats of one texture | A buffer for each of 59 textures, 220 MB | One buffer for all, as large as the largest: 14 MB for a picture of 2560×1440 |
| Shaders | The 19,000 the title gives at its start (189 MB) and the 4,000 to 5,000 a session translates (137 MB, 268 MB with the title's ray tracing) stayed in memory to the end | What nobody used for 30 seconds goes, once it was read back from disk whole (the title's own from the file `VICTORY_PIPELINE_BOOK=1` keeps, which the launcher sets); a pipeline that needs it reads it again (0.01 ms each here). `VICTORY_SHADERS_IN_MEMORY=1` keeps them |
| The kinds of views of the title's memory | Every thread kept a table of its own: 32 MB each with the title's ray tracing, and 14 MB more on some | One table for all threads |
| Notes on what each of the two million places for textures and buffers shows | 40 bytes for each, 78 MB in all, most of it in use from the start | 24 bytes for each, 47 MB in all, and places nobody uses take none of the PC's memory. Looking through all of them takes 7 to 10 ms where it took about 20 |

Less work per draw: finding a draw's textures took three locks that all eight
threads recording the game's lists share. Each thread now remembers the
textures it found last. In a test of the locks alone, with eight threads, that
is about 40 ns a texture where it was 1.2 microseconds.

A pipeline is cheap: 54 KB on the card. Compiling a thousand of them leaves
650 to 750 MB in the driver until the game ends, so a start with the
[caches filled](#filling-the-shader-caches-before-you-play) also takes less
memory.

If memory runs short: close browsers and other programs with windows (they
held up to 2.3 GB of the card here), and let Windows manage the page file on a
drive with room.

**Shaders do not go through HLSL or SPIR-V,** and would not gain by it.
Direct3D 12 takes DXIL, which the translator writes itself. HLSL has to be
compiled into DXIL first: one more step, and less say in what comes out.
SPIR-V is Vulkan's: Direct3D 12 does not take it. Microsoft's optimizer, run over the translated shaders, changed
nothing in what the Radeon's driver makes of them.

### Unified memory: what a PC can do of it

On the console the processor and the graphics chip share one memory: the
title writes its buffers and the chip reads the same bytes. On a PC with a
card of its own the layer keeps copies of that memory for the card and keeps
them in step. Measured on 29 November 2026 on the PC above (Windows 10
22H2), with upstream's own probe (`VICTORY_INPLACE_PROBE=2`) and test runs
of the opening:

- **The card can read and write title memory where it is.** The probe opens
  a part of the title's memory as a Direct3D heap
  (`OpenExistingHeapFromAddress1`) and the Radeon reads it, sees what the
  processor writes afterwards with no call in between, and writes it back.
  Reading 64 MB that way took 1.4 ms, against 1.3 ms out of one of today's
  copies.
- **Memory on the card that the processor writes directly** (Direct3D's
  GPU upload heaps) needs Windows 11, by Microsoft's documentation. Not
  tried here.
- **Textures cannot be shared.** The console stores them in a layout PC
  cards do not read, so each is rewritten into a texture of the card's.
- **Most of the rest cannot be opened as it is.** At 150 seconds the layer
  held 3.4 GB of title memory in 4 MB windows for the card. 380 MB of that
  lies in memory that can be opened. Most of the rest is the title's page
  pool, which it maps one 64 KiB page at a time (118,308 views), in a
  section made in a way Direct3D refuses.

What the three existing switches did, in runs of about five and a half
minutes on a profile without progress, frame times in ms (medians):

| Run | Heavy stretch | Light stretch |
|---|---|---|
| Ray tracing off | 38.9, 38.8 | 26.9, 27.3 |
| Ray tracing off, `-UnifiedMemory` | 32.1, 32.0 | 24.3, 24.1 |
| Ray tracing off, `VICTORY_INPLACE=1` | 37.9 | 27.7 |
| Ray tracing off, `VICTORY_INPLACE=2` | 38.2 | 25.2 |
| Ray tracing on | 74.1, 70.8 | 33.5, 38.9 |
| Ray tracing on, `-UnifiedMemory` | 69.8, 62.0, and earlier 58.2, 60.9 | 29.0, 28.6, and earlier 31.8, 28.7 |

- **`-UnifiedMemory`** (`VICTORY_PORT_CONSTANTS=1`) opens the title's 32-bit
  graphics heap, 185 MB where it keeps its constants, as the card's own
  memory: no copy, nothing sent up or fetched back. It is the one that
  gains: about 7 ms a frame in the heavy stretch without ray tracing, the
  same in both runs. With ray tracing the runs differ more from each other
  than that, and all four with it were faster than both without. No card
  was lost in six runs, and the pictures looked right where we looked.
  The two earlier ray-tracing runs were made while the cache's list of slow
  pipelines was too long (see Open problems).
- **`VICTORY_INPLACE=1` and `2`** put about 380 MB of windows in place and
  changed neither frame time nor memory by more than runs differ. Level 2
  placed no title buffer: with the launcher's settings each has a copy on
  the card already.
- **None of them saves memory.** The process held about 30 GB in all of
  these runs.
- **It is off by default.** Upstream found the same switch slower on a
  12 GB card, and here it has run for minutes at a time, not for a long
  session.

#### The title's own allocations: write-watched now, not measured yet

A status report from another branch of this code, made on an NVIDIA card
with 12 GB, is kept in
[docs/unified-memory-status-2026-11-29.md](docs/unified-memory-status-2026-11-29.md),
with a note on top of what applies here. It names one buffer of 21 MB that
went up to the card and came back whole every frame because its memory was
not write-watched. A diagnostics run on this PC on 28 November 2026 showed
the same buffer: copied whole twice a frame (42 MB, 2.0 to 3.0 ms of the
processor), 21.05 MB sent up and 21.04 MB fetched back. That was nearly
half of what all host copies sent over the bus in a frame (44.4 MB) and two
thirds of what they fetched (30.8 MB). The next largest, 10.9 MB up, was the
graphics heap that `-UnifiedMemory` puts in place.

The layer learns what the title wrote from Windows' write watching, and a
block of the ordinary heap has none. So a block of 1 MiB or more that the
title takes from `XMemAllocDefault` is now a reservation of its own with
write watching (`VICTORY_WATCH_XMEM_ALLOC`, on by default;
`-More @{ VICTORY_WATCH_XMEM_ALLOC = '0' }` turns it off). A refresh then
takes the pages the title wrote, as it does for the rest of the title's
memory.

- **Not measured yet.** It compiles and passes the lints; no run of the
  title has been made with it, and its two unit tests have not been run. On
  its own PC the other branch saw 0 MB of that buffer go up afterwards and
  3 to 3.7 ms a frame less on the submitting thread.
- **A run's log says whether it took.** `XMemAllocDefault: blocks from
  1024 KiB are reservations of their own` counts the blocks made this way.
  That the 21 MB buffer is one of them is concluded from its address, not
  seen yet.
- **Not taken over from that report:** keeping the buffer on the card alone
  (`VICTORY_CARD_OWNED` there, about 10 % on that PC). It rests on the title
  never reading the buffer back, which would have to be shown here first,
  and the code for it is not in this repository.

#### The page pool in place: built, and not a gain yet

`VICTORY_PORT_POOL=1` (through `-More`, off by default) goes after the rest:
the windows of title memory that lie in the title's page pool. Where a
request for such memory lies in pages that follow one another in the pool's
section, the layer opens exactly those pages as a heap, through its own view
of the whole section, and places a buffer over them; no copy is made. When
the title shows other pages at that address the window is let go, and the
descriptor slots that were made on it are made again before the next draw
reads them.

What the runs showed (ray tracing off, the same opening):

| Run | Heavy stretch | Light stretch | Process memory |
|---|---|---|---|
| Without it, same build | 36.7 ms | 27.1 ms | 30.1 GB |
| `VICTORY_PORT_POOL=1` | 44.3 ms | 29.1 ms | 29.7 GB |
| `VICTORY_WINDOW_KB=1024` (the copies on a finer grid) | 36.7 ms | 23.5 ms | 30.7 GB |

- **It runs, and it costs.** One full run without a fault: 6,115 windows
  were placed and 21,578 slots made again. It was 7 ms a frame slower in
  the heavy stretch and saved no memory that the samples show.
- **Why it does not gain.** Of 2,422 windows that descriptor views asked
  for first, 1,650 lay in one run of the section and 772 did not. One
  request that cannot be placed gives its whole 4 MB cell a copy, and every
  later request in that cell then takes the copy, so that a shader's writes
  through it are not missed. As the scene loads, most cells get one: 291
  windows were in place at the end.
- **What there is to gain is smaller than the counts suggest.** The windows
  alive at 150 seconds held 3.3 GB. The 10 GB in the log's window line is
  every window made since the start.
- **Two faults on the way, both fixed.** A slot was taken for one on a
  window let go because its buffer had the address of one (addresses are
  given out again): 300 million slots were made again and the run stood
  still. And heaps opened 32 MB at a time put 7.5 GB of the pool into the
  memory shared with the card for 311 MB of windows; that reached Windows'
  ceiling of 15.1 GB and the card was lost.
- **What is left by design.** A list recorded before the title shows other
  pages somewhere and sent after it reads the old pages. With copies it
  would read the new ones.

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
- **A long list of slow pipelines loses the card when ray tracing starts.**
  The layer keeps the pipelines that took over a second to make in
  `slow-pipelines.txt` in the cache folder, and makes those ahead on a
  quarter of its workers only. The pipeline warm-up used to add its own
  times to that list, taken among 16 processes at idle priority: one
  warm-up took it from about 200 keys to 1,239. With that list the
  ray-traced opening lost the card at its start in 3 runs of 4
  (`0x887A0020`, an internal driver error, about a second after a burst of
  compute pipelines was loaded). Without the list, with it ignored
  (`VICTORY_PIPELINE_SLOW=0`) or on a new cache folder, 0 of 8; two runs with the list and
  `-UnifiedMemory` also went through. The warm-up
  no longer writes to the list. Why a long list ends that way is not known,
  and runs without ray tracing were not affected (6 of 6). If it happens to
  you, rename that file.
- **Memory is tight on 32 GB.** The process holds 28 to 29 GB and free RAM
  falls below 2 GB. With ray tracing it starts at about 31 GB and keeps
  growing; see
  [Ray tracing: a long session and what it costs](#ray-tracing-a-long-session-and-what-it-costs).
  What takes it, and what was cut since those runs, is under
  [Memory](#memory-what-takes-it-and-what-was-cut).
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

## Contributing

Pull requests and issues are welcome. This is one person's build, tested on
one PC, so every result from another PC is new.

The rules:

- **Nothing from the game, anywhere.** No game files, screenshots, video,
  sound, game text or names of game files in commits, pull requests, issues
  or comments; see [docs/asset-policy.md](docs/asset-policy.md). Describe a
  drawing fault in words. Numbers from the layer's log are fine; take the
  game's file names out of any log lines you quote.
- **Say what you ran.** The processor, card, memory, Windows version and
  driver version; the launcher line; how many runs. With ray tracing the
  same settings differ a lot from run to run, so give three runs or more.
- **A new switch is off by default** unless you measured that it helps; say
  what you measured.
- **Changes reach `main` through pull requests.** A pull request needs one
  approval and a passing check run, and `main` is never force-pushed or
  deleted. This is a rule, not a lock.
- **Check before you send.** Every pull request is built and tested
  automatically; the first one from a new contributor starts once the owner
  allows it. Run the same checks yourself first:

  ```powershell
  cargo clippy --workspace --all-targets --locked -- -D warnings
  cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
  cargo test --workspace --locked
  ```

  The automatic run has no graphics card, and on a PC that has one some
  tests run on the card. Two hardware ray tracing tests also need DXC's
  `dxcompiler.dll` on the path (the Vulkan SDK has one) and pass without
  running when it is missing, as on GitHub's runners. The asset-policy test
  in `xtask` fails while files it does not allow lie in your checkout,
  untracked ones too.

- The licence is GPL-3.0-or-later, and your changes come under it.

### Where help is wanted

- **Ray tracing outdoors.** 12 to 13 frames a second in the heavy stretch,
  and the card's time is the limit. About 23 ms a frame of it is not split
  between the structure builder, the tree walks and hit shading; the
  diagnostics build's card timing (`VICTORY_GPU_TIMING=1`) gives times by
  submission only.
- **The one submitting thread.** It prepares each frame for 35 to 45 ms by
  itself (`Host::submit` in `crates/victory-gpu/src/host.rs`, the planning
  in `crates/victory-gpu/src/host/card_steps.rs`).
- **Memory over a long session.** The memory lent to the card grows to
  Windows' ceiling and the ray structures to the layer's cap
  (`crates/victory-gpu/src/memory.rs`); about 8 GB of the growth is not
  accounted for.
- **Texture loading with ray tracing on** falls far behind.
- **The title's page pool in place.** `VICTORY_PORT_POOL=1` works and is
  slower than the copies it replaces
  (`crates/victory-gpu/src/port.rs`, `shadow.rs` `loose`, and
  `descriptor/host.rs` `pool_gone`). What it needs next: a copy that covers
  only the request that could not be placed, not its whole 4 MB cell, so
  that the windows beside it stay in place; and fewer windows made and let
  go (6,115 in five minutes). See
  [Unified memory](#unified-memory-what-a-pc-can-do-of-it).
- **`-UnifiedMemory` over a long session**, and on other cards.
- **Wrong clothing and vehicle colours** in some runs; cause not found.
- **AMD frame generation.** Whether the jitter of the frame-rate line and of
  flat 2D pictures is gone has to be judged by eye. What it costs in
  rendered frames is not measured, and it has not been tried with ray
  tracing.
- **Other PCs.** Other Radeon cards, Windows 11 (where AMD's library offers
  FSR 4 frame generation), cards with less than 16 GB, PCs with more or
  less than 32 GB.

All of these are described under [What we measured](#what-we-measured).

### Test runs that repeat

`scripts\test-run.ps1` does one such run unattended, with the points below
taken care of where a script can: a test save and a cache folder of its
own, the first screen passed by the scripted keys, pictures of the game
window at the seconds asked for, the title ended after 325 seconds (before
its first save of its own), and a line saying how it ended and where its
log is. `-Precache` fills the caches instead. Its pictures go to
`target\test-runs`, which git ignores: they show the title, so keep them on
your PC.

- **Keep tests away from your own save.** The title's save decides which
  scene a start shows, and a test run moves it. Set `VICTORY_DATA_DIR` to a
  folder of its own before you start the launcher; it passes that on. A
  brand-new folder plays about three minutes of first-start material before
  the opening.
- **The title's first screen waits for a button.** For a run nobody sits at,
  `-More @{VICTORY_KEYS='10:Enter,15:Enter,20:Enter'}` presses it: each entry
  is `<seconds after the start>:<key>` (held 0.2 seconds), or
  `<from>-<to>:<key>` to hold a key. Enter stands in for the pad's A button.
  It works without the game window in front.
- **The menu's saved settings go over the launcher's options.** Move
  `victory-settings.txt` out of the way for a comparison, and put it back
  afterwards.
- **The shader cache.** Any edit under `crates/victory-shader/src` empties
  it, so the next run is slow and draws faults of its own: run the launcher
  with `-Precache` first, or do one warm-up run. A switch read by the shader translator only takes effect if its
  name is in the key list in `crates/victory-gpu/src/shader_cache.rs`.
- **Check the draws a frame** in the log's frame-rate line before you
  compare two runs: if they differ much, the runs did not show the same
  scene.
- **For lows, not means,** set `VICTORY_FRAME_TIMES=<file>`: every frame
  goes into that file as one line, its time and what it went on (preparing
  submissions, copies of title memory, waiting for the card, copying back,
  and the copies' refreshes split further). A frame of 100 ms or more is also
  told in the log. The log's own lines are means over a second or more and
  hide the hitches.
- **A freshly put-back test save needs a settling run** of about 100 seconds
  first: a run started straight on it may never leave the first screen.

## Credits

Build Z3R0 is a modified version of other people's work, distributed under
the GNU General Public License, version 3 or later (see [Licence](#licence)).
GamingRipperDoc has modified it since 27 November 2026. Each change and its
date are in the git history, which is kept in full. The repository was named
Project VC until 7 December 2026.

The tree it is taken from is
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

The projects and people whose work it is:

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
  (zeex64): the fix for black beaches (its commit `f165475`), ported here by
  hand, and the release of idle format-copy buffers (its commit `a64e958`),
  ported too until one buffer for all of them took its place.
- **[larp](https://github.com/larpcity/larp)** by larpcity (was
  gamingwithhomie/larp): the masked 32-bit card waits (`VICTORY_WAIT_MASK`)
  and the detours of the title's ray-tracing structure memory
  (`VICTORY_HW_RT_TITLE_MEMORY`), re-made here by reading them.
- **[VIctory-NVIDIA-HWRT](https://github.com/Leslie-d-a/VIctory-NVIDIA-HWRT)**
  by Leslie-d-a, with dakisback2's ray-query lifting: hardware ray tracing
  and the frame-time work ported on 30 November 2026.
- **[victory-memory-stack](https://github.com/skornuta/victory-memory-stack)**
  by skornuta: the hang watch and the texture-use feedback, and, by way of
  VIctory-NVIDIA, the slot eviction and the trims.
- **[VIctory-xmem](https://github.com/lobomfz/VIctory-xmem)** by lobomfz and
  its contributors, coil111, TreXito, k-qno1 and psy among them: five fixes
  and the Linux scripts in [linux/](linux/README.md).
- [PROVENANCE.md](PROVENANCE.md) lists every ported piece with whose it is.
- **domints**, **mynzjerko** and **IxMxAMAR**: the three pull requests in the
  table above, which this build relies on.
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
