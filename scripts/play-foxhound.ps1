# Starts your own copy of the title on foxhound with the settings tested on an RTX 4070 SUPER (Series X profile,
# 2560x1440 output, DLSS Quality when NVIDIA Streamline is set up).
#
#   .\scripts\play-foxhound.ps1 -Exe 'D:\MyDump\game_scarlett_master.exe'
#   .\scripts\play-foxhound.ps1 -Exe ... -Dlss off            the title's own upscaling, no DLSS
#   .\scripts\play-foxhound.ps1 -Exe ... -Dlss balanced -FrameGen
#   .\scripts\play-foxhound.ps1 -Exe ... -Fsr quality         AMD FSR in place of DLSS (FSR 4 on a Radeon it supports)
#   .\scripts\play-foxhound.ps1 -Exe ... -Fsr quality -FrameGen   with AMD's frame generation (2 frames shown for 1)
#   .\scripts\play-foxhound.ps1 -Exe ... -SeriesS             Series S profile (1280x720 inside, faster, softer)
#   .\scripts\play-foxhound.ps1 -Exe ... -Build diag          diagnostics build (slower; captures, timelines)
#   .\scripts\play-foxhound.ps1 -Exe ... -RayTracing          the title's own ray tracing (slower outdoors; README)
#   .\scripts\play-foxhound.ps1 -Exe ... -Profile series-s-rt both in one word: series-x, series-s, series-x-rt,
#                                                             series-s-rt
#   .\scripts\play-foxhound.ps1 -Exe ... -More @{VICTORY_AMBIENT_SPECULAR='0'}   add or override switches
#   .\scripts\play-foxhound.ps1 -Exe ... -Precache            fill the shader caches now and do not start the game
#                                                             (give it the options you play with; README)
#   .\scripts\play-foxhound.ps1 -Exe ... -UnifiedMemory       the title's graphics heap read by the card in place
#
# In the game, F1 opens a settings menu (arrow keys pick and change, Enter does it). What it saves goes to
# victory-settings.txt in the repository's folder and is applied here at every start, over the options above;
# delete that file to go back to them.
#
# If the graphics card is lost while playing, or the layer fails in another way it cannot recover from (Windows
# out of memory, say), a report goes to %LOCALAPPDATA%\victory\card-lost, a box says so and the game is started
# again with the same switches (scripts\card-lost.ps1). Off with -More @{VICTORY_CARD_RECOVERY='0'}, and in runs
# with scripted keys unless it is '1'.
#
# Build first (README). Run from a normal window, not as administrator. Each run writes a log to
# %LOCALAPPDATA%\victory\logs. Every VICTORY_... switch is described in a comment where the code reads it.
param(
    [Parameter(Mandatory)][string]$Exe,
    [ValidateSet('diag', 'release')][string]$Build = 'release',
    [switch]$SeriesS,
    # The title's own ray tracing (its structure builder and ray programs) in place of the light estimate, with
    # the settings it was measured with on a Radeon RX 9070 XT (README of this repository).
    [switch]$RayTracing,
    # 1440: output and scene 2560x1440 (Series X, the image is patched); 1080to1440: scene 1920x1080 upscaled by
    # the title; 4k: the stock Series X output (3840x2160).
    [ValidateSet('1440', '1080to1440', '4k')][string]$Res = '1440',
    # DLSS Super Resolution in place of the title's upscaling; needs NVIDIA Streamline (README).
    [ValidateSet('off', 'dlaa', 'quality', 'balanced', 'performance')][string]$Dlss = 'quality',
    # Frame generation. With DLSS: DLSS Frame Generation (RTX 40 or later, hardware-accelerated GPU scheduling
    # on). With -Fsr: AMD's FSR frame generation (any card FSR runs on; always 2 frames shown for 1).
    [switch]$FrameGen,
    # Frames shown for each one rendered with -FrameGen: 2 to 6 (more than 2 needs an RTX 50; the layer asks the
    # driver how many this card does and gives no more).
    [ValidateRange(2, 6)][int]$FrameGenX = 2,
    # Frame generation is made ready at every start with Streamline, on or off, so that the F1 menu switches it
    # and changes its amount while playing. -NoFrameGenReady: only with -FrameGen, as before.
    [switch]$NoFrameGenReady,
    # Frames begin every 1/Fps s whatever the title asks (it asks 1/30). 1000, the default: no cap, a frame
    # begins as soon as the last is done. 30: the title's own rate.
    [ValidateRange(1, 1000)][int]$Fps = 1000,
    [hashtable]$More = @{},
    # The console the title is shown and its light, in one word (it stands for -SeriesS and -RayTracing, and
    # decides where it is given with them):
    #   series-x      Series X, light by estimate: what a start without options is
    #   series-s      Series S: 1280x720 inside, faster, softer
    #   series-x-rt   Series X with the title's own ray tracing: slower outdoors (README)
    #   series-s-rt   Series S with the title's own ray tracing
    # The F1 menu's CONSOLE and RAY TRACING lines change the same two while playing.
    [Alias('Profile')][ValidateSet('series-x', 'series-s', 'series-x-rt', 'series-s-rt')][string]$PlayProfile,
    # AMD FSR in place of the title's upscaling and of DLSS: FSR 4 on a Radeon it supports (RX 9000, 7000, 6000)
    # with a current driver, FSR 3.1 on other cards (the log names the one that runs). native: the scene at the
    # output's size, FSR as anti-aliasing; quality, balanced, performance: the scene smaller (2/3, 0.58, 1/2 of
    # the output a side) and upscaled. Needs AMD's files (Get-AMD-FSR.cmd in the repository's folder fetches them
    # once). Other than off, it stands in for -Dlss.
    [ValidateSet('off', 'native', 'quality', 'balanced', 'performance')][string]$Fsr = 'off',
    # The game is not started. Every shader in your copy is translated into the shader cache, and the pipelines
    # earlier runs wrote down are made, so that the driver's cache has them: what a run otherwise does while you
    # play, with stutter. The translations depend on the switches below and on the card, so give this the options
    # you play with. Once per change of the layer's shader translator (and, for the pipelines, of the driver).
    [switch]$Precache,
    # Without this, a start with shaders or pipelines missing from the caches makes them first, with their
    # progress (Esc skips).
    [switch]$NoWarmup,
    # The console's one memory, as far as a PC with a card of its own has it: the title's 32-bit graphics heap
    # (185 MB, where it keeps its constants) is not copied for the card but opened as the card's own memory, read
    # and written by the card where the title has it. On a Radeon RX 9070 XT: 32 ms a frame for 39 in the
    # opening's heavy stretch, and 62 to 70 for 71 to 74 with ray tracing (README). Off by default: upstream
    # found it slower on a 12 GB card, and it has run for minutes here, not for hours.
    [switch]$UnifiedMemory,
    # The mods to play with (README, "Mods"): names of folders in %LOCALAPPDATA%\victory\mods, 'one|two'. A file in one
    # stands in for the title's file of the same path; a later mod goes over an earlier one. Given empty: no mods,
    # whatever victory-settings.txt says.
    [string]$Mods
)
$repo = Split-Path $PSScriptRoot -Parent
# (Not while the installer changes this install or after a run cut short: VIctory-Launcher.cmd.)
if ([IO.File]::Exists((Join-Path $repo 'install-busy.txt'))) { throw 'An installer run is still going or did not finish. When none is open, run Install-BuildZ3R0.cmd again to repair this install.' }
# What the F1 menu saved: its own choices (VICTORY_MENU_...) stand in for this script's options, and its
# switches go over the settings below. An empty value unsets a switch.
$menuFile = Join-Path $repo 'victory-settings.txt'
$menu = [ordered]@{}
if (Test-Path -LiteralPath $menuFile) {
    # (UTF-8, as the menu writes it: Windows PowerShell would read it as ANSI.)
    foreach ($line in Get-Content -LiteralPath $menuFile -Encoding UTF8) {
        if ($line -match '^\s*(VICTORY_[A-Z0-9_]+)\s*=(.*)$') { $menu[$Matches[1]] = $Matches[2].Trim() }
    }
}
$fpsWanted = $Fps
if ($PlayProfile) { $SeriesS = $PlayProfile -like 'series-s*'; $RayTracing = $PlayProfile -like '*-rt' }
# The profile this start was asked for, before the menu's choices: a restart from the menu is given it again.
$asked = "$(if ($SeriesS) { 'series-s' } else { 'series-x' })$(if ($RayTracing) { '-rt' })"
if ($menu.Contains('VICTORY_MENU_CONSOLE')) { $SeriesS = $menu['VICTORY_MENU_CONSOLE'] -eq 'series-s' }
# The menu's RAY TRACING line; a file from before it had one holds the builder's switch itself.
if ($menu.Contains('VICTORY_MENU_RT')) { $RayTracing = $menu['VICTORY_MENU_RT'] -eq 'on' }
elseif ($menu.Contains('VICTORY_BVH_BUILDER')) { $RayTracing = $menu['VICTORY_BVH_BUILDER'] -eq '1' }
if ($menu['VICTORY_MENU_RES'] -in '1440', '1080to1440', '4k') { $Res = $menu['VICTORY_MENU_RES'] }
if ($menu['VICTORY_MENU_DLSS'] -in 'off', 'dlaa', 'quality', 'balanced', 'performance') { $Dlss = $menu['VICTORY_MENU_DLSS'] }
# (What this start was asked for, before the menu's choice: a restart from the menu is given it again.)
$fsrAsked = $Fsr
if ($menu['VICTORY_MENU_FSR'] -in 'off', 'native', 'quality', 'balanced', 'performance') { $Fsr = $menu['VICTORY_MENU_FSR'] }
$timesWanted = $FrameGenX
if ($menu.Contains('VICTORY_MENU_FRAMEGEN')) {
    # 0: off; 2 to 6: that many frames shown for each one rendered (1, from an older file: 2).
    $FrameGen = $menu['VICTORY_MENU_FRAMEGEN'] -match '^[1-6]$'
    if ($menu['VICTORY_MENU_FRAMEGEN'] -match '^[2-6]$') { $timesWanted = [int]$menu['VICTORY_MENU_FRAMEGEN'] }
}
if ($menu['VICTORY_MENU_FPS'] -match '^\d+$' -and [int]$menu['VICTORY_MENU_FPS'] -ge 1 -and [int]$menu['VICTORY_MENU_FPS'] -le 1000) { $fpsWanted = [int]$menu['VICTORY_MENU_FPS'] }
$settings = @{
    # Submission and copy machinery
    VICTORY_THIN = '1'; VICTORY_JOIN_PARTS = '8'; VICTORY_RELAY = '2'; VICTORY_RELAY_COPY = '1'; VICTORY_WIDE_BACK = '1'
    VICTORY_CARD_REHASH_RUNS = '1'; VICTORY_JOIN_COPIES = '1'; VICTORY_CARD_STEPS = '2'; VICTORY_CARD_AWAKE = '1'
    VICTORY_CARD_BUFFERS_MIN_KB = '64'; VICTORY_INDIRECT_WINDOW = '1'; VICTORY_INDIRECT_BATCH = '2'
    VICTORY_UPLOAD_AHEAD = '1'; VICTORY_SHOW_AFTER = '1'; VICTORY_MAP_THREADS = '1'
    # Shader writes into big write-combined copies stay on the card (-5 ms a frame)
    VICTORY_WC_NO_BACK = '1'; VICTORY_WC_NO_BACK_MIN_KB = '1024'
    # The title's page-mapping copies kept without Windows views (no cutscene freezes at scene cuts)
    VICTORY_SOFT_VIEWS = 'copies'
    # Textures: pool with no blocks made ahead, 16 ms a pass, no catch-up, levels not on demand (sharp)
    VICTORY_TEXTURE_POOL = '1'; VICTORY_RIPE_BLOCKS = '0'; VICTORY_TEXTURE_NO_WAIT = '1'; VICTORY_TEXTURE_CATCHUP = '0'
    VICTORY_TEXTURE_STAGE_MS = '16'; VICTORY_LEVELS_ON_DEMAND = '0'
    VICTORY_PRELUDE_UPLOADS = '1'; VICTORY_SHOW_NEW_LATER = '1'; VICTORY_POOL_SMALL = '0'; VICTORY_TABLED_REREAD = '1'
    VICTORY_QUEUE_HOST_TEXTURES = '0'
    # Descriptor heaps' records
    VICTORY_HEAP_SYNC_FIRST = '1'; VICTORY_SYNC_IN_PLACE = '1'; VICTORY_SPANS_QUICK = '1'; VICTORY_SYNC_FINE = '1'
    VICTORY_HEAP_SYNC_AT_SUBMIT = '1'
    # Light without the title's ray tracing: an estimate of indirect light and of reflections
    VICTORY_AMBIENT = '0.8'; VICTORY_AMBIENT_AIR = '1.5'; VICTORY_AMBIENT_SPECULAR = '1'
    # Pixel programs keep the console's early depth test
    VICTORY_EARLY_DEPTH = '1'
    # Left out: the decal heap's defragmentation (5.6 ms of GPU a frame) and the heat-haze pass (smeared blocks)
    VICTORY_LEAVE_OUT = '02384a60fda6f2d0,731a39171b568298'
    # Pipelines the title makes are written down, so `victory warm` can make them ahead
    VICTORY_PIPELINE_BOOK = '1'
    # Memory stack (skornuta): unused texture slots given back, old allocators taken anew, small buffers packed
    # (slot eviction off until measured here: it lets go at 85 % of the card's budget, this tree's own sweep keeps to about 95 %)
    VICTORY_SLOT_EVICT = '0'
    VICTORY_ALLOCATOR_TRIM = '1'
    VICTORY_BUDGET_PACK = '1'
}
if (-not $SeriesS) {
    if ($Res -eq '1440') { $settings.VICTORY_NATIVE_1440P = '1' }
    elseif ($Res -eq '1080to1440') { $settings.VICTORY_RENDER_1080P = '1' }
}
$beforeRt = $settings.Clone()
if ($RayTracing) {
    # The title's ray tracing, and what upstream's own launcher sets beside it: a draw that finds no free
    # descriptor slot waits without the submission lock, the water's own light runs, texture pieces go to the
    # first block that fits.
    $settings.VICTORY_BVH_BUILDER = '1'; $settings.VICTORY_DYNAMIC_WAIT = '1'; $settings.VICTORY_WATER_LIGHT = '1'
    $settings.VICTORY_POOL_FULLEST = '0'
    # Room on the card for the rays' memory: textures stop at three quarters of the card's budget, and windows of
    # title memory may take up to 2 GB of the rest. At the layer's own line the card went 300 MB over its budget
    # in the first outdoor scene; with these it stays under. The frame time there is not shown to gain: 45, 77,
    # 68 and 60 ms in four runs against 78 ms in one without (README).
    $settings.VICTORY_TEXTURE_ROOM_PERCENT = '75'; $settings.VICTORY_WINDOWS_LATE = '1'; $settings.VICTORY_CARD_WINDOWS_MB = '2048'
}
# What that block added, for a start without ray tracing after a lost card (scripts\card-lost.ps1).
$rtOwned = @{}
foreach ($k in $settings.Keys) { if (-not $beforeRt.ContainsKey($k)) { $rtOwned[$k] = $settings[$k] } }
if ($Fsr -ne 'off') {
    # AMD's files: where VICTORY_FSR_DIR says, else where Get-AMD-FSR.cmd puts them.
    $ffx = if ($env:VICTORY_FSR_DIR) { $env:VICTORY_FSR_DIR } else { Join-Path $repo 'amd-sdk\FidelityFX\signedbin' }
    if ((Test-Path -LiteralPath (Join-Path $ffx 'amd_fidelityfx_loader_dx12.dll')) -and (Test-Path -LiteralPath (Join-Path $ffx 'amd_fidelityfx_upscaler_dx12.dll'))) {
        $settings.VICTORY_FSR = '1'; $settings.VICTORY_FSR_MODE = $Fsr; $settings.VICTORY_FSR_DIR = $ffx
        # One upscaler at a time: FSR stands in for DLSS, and so for DLSS frame generation.
        $Dlss = 'off'
        # AMD's own frame generation with it (-FrameGen, or the F1 menu's FRAME GENERATION line): one generated
        # frame between every two rendered. It needs a third file of AMD's, which Get-AMD-FSR.cmd fetches too.
        if ($FrameGen) {
            if (Test-Path -LiteralPath (Join-Path $ffx 'amd_fidelityfx_framegeneration_dx12.dll')) { $settings.VICTORY_FSR_FRAMEGEN = '1' }
            else { Write-Host "No amd_fidelityfx_framegeneration_dx12.dll in ${ffx}: FSR without frame generation. Run Get-AMD-FSR.cmd again to fetch it." }
        }
    } else {
        # (With -Dlss, DLSS takes over, and brings its own frame generation; the next block says when it cannot.)
        Write-Host "No AMD FSR files in ${ffx}: running without FSR$(if ($Dlss -eq 'off') { ', with the title''s own upscaling and no frame generation' })."
        Write-Host "Get-AMD-FSR.cmd in the repository folder fetches them from AMD once (about 87 MB); VICTORY_FSR_DIR names another folder."
        $Fsr = 'off'
    }
}
if ($Dlss -ne 'off') {
    # NVIDIA's files: where VICTORY_STREAMLINE_DIR says, else where Get-NVIDIA-DLSS.cmd puts them.
    $sl = if ($env:VICTORY_STREAMLINE_DIR) { $env:VICTORY_STREAMLINE_DIR } else { Join-Path $repo 'nvidia-sdk\Streamline\bin\x64' }
    if (Test-Path -LiteralPath (Join-Path $sl 'sl.interposer.dll')) {
        $settings.VICTORY_DLSS = '1'; $settings.VICTORY_DLSS_MODE = $Dlss; $settings.VICTORY_STREAMLINE_DIR = $sl
        if ($FrameGen) { $settings.VICTORY_FRAMEGEN = '1'; $settings.VICTORY_FRAMEGEN_X = [string]$timesWanted }
        elseif (-not $NoFrameGenReady) { $settings.VICTORY_FRAMEGEN = '1'; $settings.VICTORY_FRAMEGEN_X = '0' }   # ready, off
        # Frame generation takes 1.5 to 2 GB of the card's memory, which the layer otherwise fills with textures up
        # to nine tenths of its budget (on a 12 GB card it then ran out: no generated frames). On from the start, it
        # is left a fifth of the budget; ready but off, a little less is held back.
        if ($settings.VICTORY_FRAMEGEN -eq '1') { $settings.VICTORY_TEXTURE_ROOM_PERCENT = if ($FrameGen) { '80' } else { '86' } }
    } else {
        Write-Host "No NVIDIA files in ${sl}: running without DLSS and frame generation. Get-NVIDIA-DLSS.cmd in the"
        Write-Host "repository folder fetches them from NVIDIA once (about 70 MB); VICTORY_STREAMLINE_DIR names another folder."
    }
}
if ($fpsWanted -gt 0) { $settings.VICTORY_FRAME_INTERVAL_US = [string][int][math]::Round(1000000 / $fpsWanted) }
if ($UnifiedMemory) { $settings.VICTORY_PORT_CONSTANTS = '1' }
foreach ($k in $menu.Keys) {
    if ($k -like 'VICTORY_MENU_*' -or $k -eq 'VICTORY_BVH_BUILDER') { continue }
    if ($menu[$k]) { $settings[$k] = $menu[$k] } else { $settings.Remove($k) }
}
# (By the folders that are there, so that a name is never a path; a linked folder is not one of them.)
$modNames = @($Mods -split '\|' | Where-Object { $_ })
if ($PSBoundParameters.ContainsKey('Mods')) {
    $modsDir = Join-Path $env:LOCALAPPDATA 'victory\mods'
    $there = @{}
    Get-ChildItem -LiteralPath $modsDir -Directory -ErrorAction SilentlyContinue | Where-Object { -not $_.LinkType } | ForEach-Object { $there[$_.Name] = $_.FullName }
    foreach ($m in $modNames) { if (-not $there[$m]) { Write-Host "The mod '$m' is not in ${modsDir} any more: started without it." } }
    $modDirs = @($modNames | Where-Object { $there[$_] } | ForEach-Object { $there[$_] })
    if ($modDirs.Count) { $settings.VICTORY_MODS = $modDirs -join '|' } else { $settings.Remove('VICTORY_MODS') }
}
foreach ($k in $More.Keys) { $settings[$k] = $More[$k] }
# (Assigned again by the menu or -More: no longer the ray-tracing block's.)
foreach ($k in @($menu.Keys) + @($More.Keys)) { $rtOwned.Remove($k) }
$console = if ($SeriesS) { 'series-s' } else { 'series-x' }
# For the menu: what it shows as the current choices, where it saves, and how it starts the game again
# (-More is not carried over a restart from the menu).
$settings.VICTORY_MENU_CONSOLE = $console
$rayTracingOn = $settings.VICTORY_BVH_BUILDER -eq '1'
$settings.VICTORY_MENU_RT = if ($rayTracingOn) { 'on' } else { 'off' }
$playing = "$console$(if ($rayTracingOn) { '-rt' })"
$settings.VICTORY_MENU_RES = $Res
$settings.VICTORY_MENU_DLSS = if ($settings.VICTORY_DLSS -eq '1') { $Dlss } else { 'off' }
$settings.VICTORY_MENU_FSR = if ($settings.VICTORY_FSR -eq '1') { $Fsr } else { 'off' }
$settings.VICTORY_MENU_FRAMEGEN = if ($settings.VICTORY_FRAMEGEN -eq '1') { [string]$settings.VICTORY_FRAMEGEN_X } elseif ($settings.VICTORY_FSR_FRAMEGEN -eq '1') { '2' } else { '0' }
$settings.VICTORY_MENU_FPS = [string]$fpsWanted
$settings.VICTORY_MENU_FILE = $menuFile
$settings.VICTORY_MENU_PLAY = $MyInvocation.MyCommand.Path
# (In full: the program, and a restart from the menu, run from other folders than this script was called from.)
if (-not (Test-Path -LiteralPath $Exe)) { Write-Host "No $Exe."; return }
$Exe = (Resolve-Path -LiteralPath $Exe).ProviderPath
# (A line PowerShell runs: it takes curly quotes for quotes too, and a mod's name comes from somebody else.)
function Protect-Text([string]$text) { [Management.Automation.Language.CodeGeneration]::EscapeSingleQuotedStringContent($text) }
$settings.VICTORY_MENU_ARGS = "-Exe '$(Protect-Text $Exe)' -Build $Build -Profile $asked$(if ($fsrAsked -ne 'off') { " -Fsr $fsrAsked" })$(if ($NoFrameGenReady) { ' -NoFrameGenReady' })$(if ($NoWarmup) { ' -NoWarmup' })$(if ($UnifiedMemory) { ' -UnifiedMemory' })$(if ($PSBoundParameters.ContainsKey('Mods')) { " -Mods '$(Protect-Text ($modNames -join '|'))'" })"

$victory = Join-Path $repo "target\$Build\victory.exe"
if (-not (Test-Path -LiteralPath $victory)) {
    # Not built yet: built here, once.
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) { Write-Host "No $victory, and no cargo to build it with: install Rust (README), then start this again."; return }
    Write-Host 'Building the layer (a few minutes the first time) ...'
    Push-Location -LiteralPath $repo
    try {
        if ($Build -eq 'diag') { cargo build --locked --profile diag -p victory --features diagnostics }
        else { cargo build --release --locked -p victory }
    } finally { Pop-Location }
    if (-not (Test-Path -LiteralPath $victory)) { Write-Host "The build did not make $victory."; return }
}
# Switches left over in this window are cleared; path settings stay (victory.toml gives them otherwise).
$paths = 'VICTORY_CONFIG', 'VICTORY_GAME_DIR', 'VICTORY_CACHE_DIR', 'VICTORY_DATA_DIR', 'VICTORY_STREAMLINE_DIR', 'VICTORY_FSR_DIR', 'VICTORY_SAVE_BACKUPS'
function Set-Switches {
    Get-ChildItem Env:VICTORY_* -ErrorAction SilentlyContinue | Where-Object { $_.Name -notin $paths } | ForEach-Object { Remove-Item "Env:$($_.Name)" }
    foreach ($k in $settings.Keys) { Set-Item "Env:$k" $settings[$k] }
}
# The card-loss report's name is this script's alone to give, to a title run only.
$settings.Remove('VICTORY_CARD_REPORT')
Set-Switches

if ($Precache) {
    $folder = Split-Path -Parent $Exe
    Write-Host "Profile: $playing"
    Push-Location -LiteralPath $repo   # victory.toml is read from here
    try {
        Write-Host "Translating every shader under $folder into the shader cache (some minutes, every core) ..."
        & $victory shaders $folder
        $translated = $LASTEXITCODE
        Write-Host ''
        Write-Host 'Making the pipelines earlier runs wrote down (none before your first run). It may take long; it can be'
        Write-Host 'stopped with Ctrl+C and goes on from there the next time ...'
        & $victory warm
        # (For the launcher window, which notes a preload as done: the first step's failure is not hidden by
        # the second's success.)
        if ($translated -ne 0) { $global:LASTEXITCODE = $translated }
    } finally { Pop-Location }
    return
}

$logs = Join-Path $env:LOCALAPPDATA 'victory\logs'; New-Item -ItemType Directory -Force $logs | Out-Null
# A lost graphics card, or another failure the layer cannot recover from, is recovered (scripts\card-lost.ps1),
# except in unattended runs.
. (Join-Path $PSScriptRoot 'card-lost.ps1')
$cardDir = if ($settings.VICTORY_CARD_DIR) { $settings.VICTORY_CARD_DIR } else { Join-Path $env:LOCALAPPDATA 'victory\card-lost' }
# (An empty key schedule is still a scripted run.)
$recovery = $settings.VICTORY_CARD_RECOVERY -ne '0' -and
    ($settings.VICTORY_CARD_RECOVERY -eq '1' -or -not ($settings.ContainsKey('VICTORY_KEYS') -or $settings.ContainsKey('VICTORY_KEYS_FILE') -or $settings.ContainsKey('VICTORY_MENU_KEYS')))
if ($recovery) {
    # (In full: the program runs from the repository's folder, not from where this script was called.)
    try { $cardDir = (New-Item -ItemType Directory -Force $cardDir -ErrorAction Stop).FullName }
    catch { Write-Host "No ${cardDir}, so a lost graphics card will not be recovered: $($_.Exception.Message)"; $recovery = $false }
}
# Once, and again after a lost card: with the same switches, not read anew, so a restart is in the mode that was
# playing, whatever the F1 menu has saved for later.
while ($true) {
    if ($recovery) {
        # A start without ray tracing, chosen after a lost card: used once, by whoever takes the file.
        # shortcut: used up by a start that then fails, too.
        $noRt = Join-Path $cardDir 'next-start-without-rt.txt'
        if (Test-Path -LiteralPath $noRt) {
            try {
                Remove-Item -LiteralPath $noRt -ErrorAction Stop
                Set-NoRayTracing $settings $rtOwned
                Write-Host 'Ray tracing is off for this start, as you chose after the game had to close. Your settings are unchanged.'
            } catch { Write-Host "Could not take ${noRt}: starting with your settings." }
        }
    }
    if (-not $NoWarmup) {
        # With the switches this start plays with (a restart's too), and no report asked for: it is not the game.
        $settings.Remove('VICTORY_CARD_REPORT'); Set-Switches
        $folder = Split-Path -Parent $Exe
        Push-Location -LiteralPath $repo   # victory.toml is read from here
        # (Not through the log's pipe: the progress line rewrites itself and Esc is read from this window.)
        try { & $victory warm --before-play --game $folder } finally { Pop-Location }
    }
    $log = Join-Path $logs ('foxhound-{0:yyyyMMdd-HHmmss}.log' -f (Get-Date))
    $writer = [IO.StreamWriter]::new($log, $false, [Text.UTF8Encoding]::new($false)); $writer.AutoFlush = $true
    $report = $null
    if ($recovery) {
        $report = Join-Path $cardDir ('card-lost-{0:yyyyMMdd-HHmmss-fff}-{1}.txt' -f (Get-Date), $PID)
        $settings.VICTORY_CARD_REPORT = $report
        $playing = "$console$(if ($settings.VICTORY_BVH_BUILDER -eq '1') { '-rt' })"
        Set-Switches
    }
    $writer.WriteLine("# console=$console build=$Build profile=$playing switches: " +(($settings.GetEnumerator() | Sort-Object Name | ForEach-Object { "$($_.Name)=$($_.Value)" }) -join ' '))
    Write-Host "Profile: $playing"
    Write-Host "Log: $log"
    Push-Location -LiteralPath $repo   # victory.toml is read from here
    try { & $victory run $Exe --console $console --execute 2>&1 | ForEach-Object { $line = "$_"; $writer.WriteLine($line); $line } }
    finally { Pop-Location; $writer.Dispose(); Remove-Item Env:VICTORY_CARD_REPORT -ErrorAction SilentlyContinue }

    if (-not ($report -and (Test-Path -LiteralPath $report))) { break }
    $lost = Read-CardReport $report
    Write-Host "$(Format-LossCause $lost) Report: $report"
    # A clean exit is the player's own (the window closed, or a restart from the F1 menu, which has started the game
    # already): told, but nothing to start.
    if ($LASTEXITCODE -eq 0) {
        $null = Show-CardLossBox ("$(Format-LossCause $lost)`nIt happened while the game was closing, so it is not started again by itself.`n`n" +
            "A report is kept on this PC only:`n$report") 0 30
        break
    }
    $choice = Resolve-CardLoss $report
    if ($choice -eq 'stop') { break }
    if ($choice -eq 'restart-without-rt') { Set-NoRayTracing $settings $rtOwned }
    Set-LiveFrameGen $settings $lost.framegen
    # The player picks their save: no scripted keys. And no second test loss or failure.
    foreach ($k in 'VICTORY_KEYS', 'VICTORY_KEYS_FILE', 'VICTORY_MENU_KEYS', 'VICTORY_TEST_CARD_LOSS', 'VICTORY_TEST_HOST_FAILURE') { $settings.Remove($k) }
    # The lost run's frame times and sound recording are not written over.
    if ($settings.VICTORY_FRAME_TIMES) { $settings.VICTORY_FRAME_TIMES += '.after-card-loss.csv' }
    if ($settings.VICTORY_AUDIO_CAPTURE) { $settings.VICTORY_AUDIO_CAPTURE += '.after-card-loss.wav' }
    Set-Switches
    Start-Sleep -Seconds 3
}
