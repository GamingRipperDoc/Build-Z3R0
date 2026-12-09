# The launcher window: VIctory-Launcher.cmd in the repository's folder opens it.
#
# It looks at the PC (Windows, processor, memory, graphics card), finds what a start needs (your copy of the
# title, the built program, Microsoft's Direct3D runtime on Windows 10, AMD's or NVIDIA's files, the shader
# cache) and has a button for each thing that is missing. PRELOAD SHADERS fills the shader caches without
# starting the game; PLAY starts it. Both run scripts\play-foxhound.ps1 in a window of their own, with the
# choices made here, so everything that script's comments say holds.
#
#   scripts\launcher.ps1                  the window
#   scripts\launcher.ps1 -Check           what it found, as text, and no window (for a bug report; no paths in it)
#   scripts\launcher.ps1 -Picture x.png   the window drawn into a picture and closed (a test aid); -Page settings
#                                         draws the Settings page, -Page notes the update's notes (with -Offer,
#                                         a line as Install-BuildZ3R0.cmd check prints it, standing in for the check)
#
# In an install made by Install-BuildZ3R0.cmd (README, "Install") nothing is built: it shows the version, and at
# each start it asks the installer, in the background, whether a newer one is out.
#
# What it remembers (the folder of your copy, the choices) is in %LOCALAPPDATA%\victory\launcher.json, outside
# the repository. ASCII only: Windows PowerShell 5.1 reads a script without a byte-order mark as ANSI.
param(
    [switch]$Check,
    [string]$Picture,
    [ValidateSet('main', 'settings', 'notes')][string]$Page = 'main',
    [string]$Offer,
    # Used by the window itself: the work one of its buttons starts, in a console window of its own.
    [string]$Job
)
$repo = Split-Path $PSScriptRoot -Parent
$exeName = 'game_scarlett_master.exe'
$stateDir = Join-Path $env:LOCALAPPDATA 'victory'
$stateFile = Join-Path $stateDir 'launcher.json'
# Written by a preload that ran to its end: when, and for which choices.
$preloadFile = Join-Path $stateDir 'launcher-preloaded.json'
$program = Join-Path $repo 'target\release\victory.exe'
$runtime = Join-Path $repo 'target\release\D3D12\D3D12Core.dll'
# An install made by Install-BuildZ3R0.cmd (a git checkout has neither file): it holds no sources to build.
$isInstall = [IO.File]::Exists((Join-Path $repo 'release-files.txt'))
$installVersion = $null
# (The installer writes version.txt last: an install without a version that reads is not whole.)
if ($isInstall) { try { $installVersion = [version]([IO.File]::ReadAllText((Join-Path $repo 'version.txt')).Trim() -replace '^v', '') } catch { } }
$installer = Join-Path $repo 'Install-BuildZ3R0.cmd'
. (Join-Path $PSScriptRoot 'settings-file.ps1')

# cargo, also where a Rust installed a minute ago has put it (this window's PATH is from before).
function Find-Cargo {
    $c = Get-Command cargo.exe -ErrorAction SilentlyContinue
    if ($c) { return $c.Source }
    $own = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe'
    if (Test-Path -LiteralPath $own) { return $own }
    $null
}

function Test-Windows11 { [Environment]::OSVersion.Version.Build -ge 22000 }

# --- The work of a button, in its own console window -----------------------------------------------------------
if ($Job) {
    try {
        $j = Get-Content -LiteralPath $Job -Raw | ConvertFrom-Json
        Remove-Item -LiteralPath $Job -Force -ErrorAction SilentlyContinue
        $Host.UI.RawUI.WindowTitle = "Build Z3R0: $($j.title)"
        $cargo = Find-Cargo
        if ($cargo) { $env:PATH = (Split-Path $cargo) + ';' + $env:PATH }
        switch ($j.kind) {
            'play' {
                $options = @{}
                foreach ($p in $j.options.PSObject.Properties) { $options[$p.Name] = $p.Value }
                # The title's folder goes by the environment, so no victory.toml is needed for it.
                $env:VICTORY_GAME_DIR = $j.gameDir
                # (The play script ends without a word to its caller when the program or the title is not there:
                # a preload is noted as done only when both steps ran and said so.)
                $global:LASTEXITCODE = 1
                if (-not (Test-Path -LiteralPath $program)) { throw "No ${program}: build it first." }
                if (-not [IO.File]::Exists("$($options.Exe)")) { throw 'Your copy of the title is not where it was.' }
                & (Join-Path $PSScriptRoot 'play-foxhound.ps1') @options
                if ($options.Precache -and $LASTEXITCODE -eq 0) {
                    New-Item -ItemType Directory -Force $stateDir | Out-Null
                    @{ when = (Get-Date).ToString('yyyy-MM-dd HH:mm'); choices = $j.choices } | ConvertTo-Json | Set-Content -LiteralPath $preloadFile -Encoding UTF8
                    Write-Host ''
                    Write-Host 'The shader caches are filled for these choices.'
                }
            }
            'build' {
                if (-not $cargo) { throw 'cargo was not found: install Rust (https://rustup.rs), then press the button again.' }
                Push-Location $repo
                try {
                    # Windows 10's own Direct3D stops below what the title's shaders need; Microsoft's newer
                    # runtime goes beside the program first, because the build looks whether it is there.
                    if (-not (Test-Windows11) -and -not (Test-Path -LiteralPath $runtime)) {
                        Write-Host "Fetching Microsoft's Direct3D runtime (cargo xtask agility) ..."
                        & $cargo xtask agility
                        if ($LASTEXITCODE -ne 0) { throw 'cargo xtask agility did not finish.' }
                    }
                    Write-Host 'Building the program (some minutes the first time) ...'
                    & $cargo build --release --locked -p victory
                    if ($LASTEXITCODE -ne 0) { throw 'The build did not finish; what went wrong is above.' }
                    Write-Host 'Built.'
                } finally { Pop-Location }
            }
            'auto' {
                # Writes the F1 menu's quality presets and its reasons; the choices of this window stay as they are.
                & $program optimize --apply --file (Join-Path $repo 'victory-settings.txt')
                if ($LASTEXITCODE -ne 0) { throw 'victory optimize did not finish; what went wrong is above.' }
            }
            'fsr' { & (Join-Path $PSScriptRoot 'get-amd-fsr.ps1') }
            'dlss' { & (Join-Path $PSScriptRoot 'get-nvidia-sdks.ps1') }
            default { throw "Unknown work: $($j.kind)" }
        }
    } catch {
        Write-Host ''
        Write-Host "Stopped: $_" -ForegroundColor Red
    }
    Write-Host ''
    Read-Host 'Press Enter to close this window' | Out-Null
    return
}

$ErrorActionPreference = 'Stop'
# The window's console is hidden, so whatever stops the script before the window is up is said in a box.
trap {
    $said = "The launcher stopped: $_ (scripts\launcher.ps1, line $($_.InvocationInfo.ScriptLineNumber))"
    if ($Check -or $Picture) { Write-Host $said }
    else { try { Add-Type -AssemblyName System.Windows.Forms; [void][Windows.Forms.MessageBox]::Show($said, 'Build Z3R0 launcher') } catch { } }
    exit 1
}

# --- What PC this is --------------------------------------------------------------------------------------------
# (Each question to Windows on its own: one that fails, as on a PC whose WMI is broken, leaves its line empty.)
function Get-System {
    $k = $null; $cpu = $null; $installed = 0
    try { $k = Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion' } catch { }
    $v = [Environment]::OSVersion.Version
    $name = if ($v.Major -lt 10) { 'Windows older than 10' } elseif ($v.Build -ge 22000) { 'Windows 11' } else { 'Windows 10' }
    try { $cpu = Get-CimInstance Win32_Processor | Select-Object -First 1 } catch { }
    # (What is installed; Windows' own total is a little under it.)
    try { $installed = (Get-CimInstance Win32_PhysicalMemory | Measure-Object Capacity -Sum).Sum } catch { }
    if (-not $installed) { try { $installed = (Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory } catch { } }
    [pscustomobject]@{
        Windows = $name
        Supported = $v.Major -ge 10 -and [Environment]::Is64BitOperatingSystem
        Detail = (@($k.EditionID, $k.DisplayVersion, "build $($v.Build)") | Where-Object { $_ }) -join ' '
        Processor = if ($cpu) { "$($cpu.Name)".Trim() } else { 'not known' }
        Threads = [Environment]::ProcessorCount
        MemoryGB = [int][math]::Round([double]$installed / 1GB)
        Admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
    }
}

# The graphics cards, the one with the most memory of its own first. Windows' own list stops at 4 GB, so the
# size comes from the driver's registry key where it is there.
function Get-Cards {
    $sizes = @{}
    $class = 'HKLM:\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}'
    foreach ($key in @(Get-ChildItem -LiteralPath $class -ErrorAction SilentlyContinue)) {
        if ($key.PSChildName -notmatch '^\d{4}$') { continue }
        $p = Get-ItemProperty -LiteralPath $key.PSPath -ErrorAction SilentlyContinue
        if (-not $p -or -not $p.DriverDesc) { continue }
        $raw = $p.'HardwareInformation.qwMemorySize'
        if ($null -eq $raw) { $raw = $p.'HardwareInformation.MemorySize' }
        $bytes = 0L
        try {
            if ($raw -is [byte[]]) {
                if ($raw.Length -ge 8) { $bytes = [long][BitConverter]::ToUInt64($raw, 0) } elseif ($raw.Length -ge 4) { $bytes = [long][BitConverter]::ToUInt32($raw, 0) }
            } elseif ($raw -is [int]) { $bytes = if ($raw -lt 0) { [long]$raw + 4GB } else { [long]$raw } }   # a 32-bit value from 2 GB up reads as negative
            elseif ($null -ne $raw) { $bytes = [long]$raw }
        } catch { $bytes = 0L }
        $named = "$($p.DriverDesc)"
        if (-not $sizes.ContainsKey($named) -or $sizes[$named] -lt $bytes) { $sizes[$named] = $bytes }
    }
    $makers = @{ '1002' = 'AMD'; '10DE' = 'NVIDIA'; '8086' = 'Intel'; '1414' = 'Microsoft' }
    $listed = @()
    try { $listed = @(Get-CimInstance Win32_VideoController) } catch { }
    $cards = foreach ($c in $listed) {
        $id = if ("$($c.PNPDeviceID)" -match 'VEN_([0-9A-Fa-f]{4})') { $Matches[1].ToUpper() } else { '' }
        $bytes = 0L
        if ($sizes.ContainsKey("$($c.Name)") -and $sizes["$($c.Name)"] -gt 0) { $bytes = $sizes["$($c.Name)"] } else { try { $bytes = [long]$c.AdapterRAM } catch { } }
        [pscustomobject]@{
            Name = "$($c.Name)".Trim()
            Maker = if ($makers.ContainsKey($id)) { $makers[$id] } else { 'other' }
            MemoryGB = if ($bytes -ge 2GB) { [math]::Round($bytes / 1GB) } else { [math]::Round($bytes / 1GB, 1) }
            Driver = "$($c.DriverVersion)"
        }
    }
    @($cards | Where-Object { $_.Maker -ne 'Microsoft' } | Sort-Object MemoryGB -Descending)
}

# --- Where things are -------------------------------------------------------------------------------------------
# A path of victory.toml's [paths] ('...' as written, or "..." with doubled backslashes).
function Get-TomlPath([string]$name) {
    $file = Join-Path $repo 'victory.toml'
    if (-not (Test-Path -LiteralPath $file)) { return $null }
    foreach ($line in Get-Content -LiteralPath $file) {
        if ($line -match "^\s*$name\s*=\s*'([^']*)'") { return $Matches[1] }
        if ($line -match "^\s*$name\s*=\s*""([^""]*)""") { return $Matches[1].Replace('\\', '\') }
    }
    $null
}

function Test-GameDir([string]$dir) {
    if (-not $dir) { return $false }
    # ([IO.Path]::Combine and [IO.File]::Exists, here and below: Join-Path and Test-Path stop at a path on a
    # disk that is not there, which a folder remembered from last time can be.)
    try { [IO.File]::Exists([IO.Path]::Combine($dir, $exeName)) } catch { $false }
}

# Whether a folder is the repository's or under it (the layer refuses the title's files and caches there).
function Test-InRepo([string]$dir) {
    try {
        $a = [IO.Path]::GetFullPath($dir).TrimEnd('\') + '\'
        $b = [IO.Path]::GetFullPath($repo).TrimEnd('\') + '\'
        $a.StartsWith($b, [StringComparison]::OrdinalIgnoreCase)
    } catch { $false }
}

# The title's folder without searching the disks: what was used last, what the environment or victory.toml
# names, then the folders beside the repository and one level under those.
function Find-GameNear([string]$last) {
    $tries = @($last, $env:VICTORY_GAME_DIR, (Get-TomlPath 'game_dir'))
    $beside = Split-Path $repo -Parent
    if ($beside) {
        try {
            foreach ($d in [IO.Directory]::GetDirectories($beside)) {
                $tries += $d
                try { $tries += [IO.Directory]::GetDirectories($d) } catch { }
            }
        } catch { }
    }
    foreach ($t in $tries) { if ((Test-GameDir $t) -and -not (Test-InRepo $t)) { return $t } }
    $null
}

# The title's folder by looking through every fixed disk, four folders deep, for at most half a minute.
function Find-GameOnDisks {
    $skip = 'Windows', 'Program Files', 'Program Files (x86)', 'ProgramData', '$Recycle.Bin', 'System Volume Information', 'Recovery', 'PerfLogs', 'AppData', 'node_modules', '.git', 'target'
    $watch = [Diagnostics.Stopwatch]::StartNew()
    $queue = New-Object 'System.Collections.Generic.Queue[object]'
    foreach ($drive in [IO.DriveInfo]::GetDrives()) {
        if ($drive.DriveType -eq 'Fixed' -and $drive.IsReady) { $queue.Enqueue(@($drive.RootDirectory.FullName, 0)) }
    }
    $seen = 0
    while ($queue.Count -gt 0 -and $watch.Elapsed.TotalSeconds -lt 30) {
        $dir, $depth = $queue.Dequeue()
        if ((++$seen % 200) -eq 0) { [Windows.Forms.Application]::DoEvents() }
        if ([IO.File]::Exists([IO.Path]::Combine($dir, $exeName)) -and -not (Test-InRepo $dir)) { return $dir }
        if ($depth -ge 4) { continue }
        try {
            foreach ($d in [IO.Directory]::GetDirectories($dir)) {
                if ($skip -notcontains (Split-Path $d -Leaf)) { $queue.Enqueue(@($d, ($depth + 1))) }
            }
        } catch { }
    }
    $null
}

function Get-CacheDir {
    if ($env:VICTORY_CACHE_DIR) { return $env:VICTORY_CACHE_DIR }
    $t = Get-TomlPath 'cache_dir'
    if ($t) { return $t }
    Join-Path $env:LOCALAPPDATA 'victory\cache'
}

# (Asked once while it says yes: the window looks at everything again at every change of a choice.)
$buildTools = $false
function Test-BuildTools {
    if ($script:buildTools) { return $true }
    $where = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
    if (-not (Test-Path -LiteralPath $where)) { return $false }
    try { $script:buildTools = [bool](& $where -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -latest -property installationPath 2>$null) } catch { }
    $script:buildTools
}

function Get-FsrDir { if ($env:VICTORY_FSR_DIR) { $env:VICTORY_FSR_DIR } else { Join-Path $repo 'amd-sdk\FidelityFX\signedbin' } }
function Get-DlssDir { if ($env:VICTORY_STREAMLINE_DIR) { $env:VICTORY_STREAMLINE_DIR } else { Join-Path $repo 'nvidia-sdk\Streamline\bin\x64' } }

# Everything a start needs, as it is now: each entry has a state ('ok', 'missing', 'optional'), a line of text
# and, where a button can do something about it, the button's label and its work (or the page it opens).
function Get-Needs([string]$gameDir, $system, $card) {
    $needs = [ordered]@{}

    $needs.game = if (Test-GameDir $gameDir) {
        if (Test-InRepo $gameDir) { @{ state = 'missing'; text = 'It is inside this folder: keep your copy outside it.' } }
        else { @{ state = 'ok'; text = $gameDir } }
    } else { @{ state = 'missing'; text = "Not found: pick the folder that holds $exeName." } }

    $cargo = [bool](Find-Cargo)
    $repair = 'Missing from the install: run Install-BuildZ3R0.cmd again to repair it.'
    if ($isInstall) {
        $needs.program = if ($installVersion -and (Test-Path -LiteralPath $program)) { @{ state = 'ok'; text = "Installed: version $installVersion." } } else { @{ state = 'missing'; text = $repair } }
    } elseif (Test-Path -LiteralPath $program) {
        $needs.program = @{ state = 'ok'; text = ('Built on {0:yyyy-MM-dd HH:mm}.' -f (Get-Item -LiteralPath $program).LastWriteTime) }
        if ($cargo) { $needs.program.button = 'Build again'; $needs.program.work = 'build' }
    } elseif (-not $cargo) {
        $needs.program = @{ state = 'missing'; text = 'Not built, and Rust is not installed. Install it, then come back.'; button = 'Get Rust'; link = 'https://rustup.rs' }
    } elseif (-not (Test-BuildTools)) {
        $needs.program = @{ state = 'missing'; text = 'Not built. Needs the Visual Studio Build Tools with "Desktop development with C++".'; button = 'Get tools'; link = 'https://visualstudio.microsoft.com/visual-cpp-build-tools/' }
    } else {
        $needs.program = @{ state = 'missing'; text = 'Not built yet. Building takes some minutes.'; button = 'Build'; work = 'build' }
    }

    $needs.runtime = if (Test-Path -LiteralPath $runtime) { @{ state = 'ok'; text = "Microsoft's runtime is beside the program." } }
    # (The installed program is built to load it, on Windows 11 too.)
    elseif ($isInstall) { @{ state = 'missing'; text = $repair } }
    elseif ($system.Windows -eq 'Windows 11') { @{ state = 'ok'; text = 'Not needed on Windows 11.' } }
    elseif ($cargo) { @{ state = 'missing'; text = "Windows 10 needs Microsoft's newer runtime. Fetches it and builds again."; button = 'Get it'; work = 'build' } }
    else { @{ state = 'missing'; text = "Windows 10 needs Microsoft's newer runtime; fetching it needs Rust."; button = 'Get Rust'; link = 'https://rustup.rs' } }

    $fsr = Get-FsrDir
    $fsrThere = [IO.File]::Exists([IO.Path]::Combine($fsr, 'amd_fidelityfx_loader_dx12.dll')) -and [IO.File]::Exists([IO.Path]::Combine($fsr, 'amd_fidelityfx_upscaler_dx12.dll'))
    $fsrGen = [IO.File]::Exists([IO.Path]::Combine($fsr, 'amd_fidelityfx_framegeneration_dx12.dll'))
    $needs.fsr = if ($fsrThere -and $fsrGen) { @{ state = 'ok'; text = 'Found: FSR upscaling and frame generation.' } }
    elseif ($fsrThere) { @{ state = 'optional'; text = 'Found without the frame generation file.'; button = 'Download'; work = 'fsr' } }
    else { @{ state = 'optional'; text = "Not there. Optional: about 85 MB from AMD's GitHub."; button = 'Download'; work = 'fsr' } }
    $needs.fsr.there = $fsrThere

    $dlssThere = [IO.File]::Exists([IO.Path]::Combine((Get-DlssDir), 'sl.interposer.dll'))
    $needs.dlss = if ($dlssThere) { @{ state = 'ok'; text = 'Found: DLSS and frame generation.' } }
    elseif ($card -and $card.Maker -eq 'NVIDIA') { @{ state = 'optional'; text = "Not there. Optional: about 70 MB from NVIDIA's GitHub."; button = 'Download'; work = 'dlss' } }
    else { @{ state = 'optional'; text = 'Not there. Only for NVIDIA cards.' } }
    $needs.dlss.there = $dlssThere

    $cache = Get-CacheDir
    $shaders = [IO.Path]::Combine($cache, 'shaders')
    $some = $false
    try { $some = [IO.Directory]::Exists($shaders) -and [bool]([IO.Directory]::EnumerateFileSystemEntries($shaders) | Select-Object -First 1) } catch { }
    $book = [IO.File]::Exists([IO.Path]::Combine($cache, 'pipelines\known-pipelines.bin'))
    $done = $null
    if (Test-Path -LiteralPath $preloadFile) { try { $done = Get-Content -LiteralPath $preloadFile -Raw | ConvertFrom-Json } catch { } }
    $needs.cache = if ($done -and $some) { @{ state = 'ok'; text = "Preloaded on $($done.when)."; choices = "$($done.choices)" } }
    elseif ($some) { @{ state = 'todo'; text = 'Partly filled by playing. PRELOAD SHADERS fills the rest.' } }
    else { @{ state = 'todo'; text = 'Empty: the first start will stutter. PRELOAD SHADERS fills it.' } }
    $needs.cache.book = $book
    $needs
}

# What to tell the person about this PC, most important first.
function Get-Advice($system, $card) {
    $lines = @()
    if (-not $system.Supported) { $lines += 'This needs 64-bit Windows 10 or 11.' }
    if ($system.Admin) { $lines += 'This window runs as administrator. Start it normally: the driver keeps its shader cache elsewhere otherwise.' }
    if (-not $card) { $lines += 'No graphics card with a driver was found.' }
    if ($system.MemoryGB -lt 30) { $lines += "$($system.MemoryGB) GB of memory: the README asks for 32 GB, and the game may run out with less." }
    $tested = $card -and $card.Name -match 'RX 9070 XT' -and $system.Windows -eq 'Windows 10'
    if (-not $tested) { $lines += 'Tested on one PC only (Radeon RX 9070 XT, Windows 10). Yours is another: please report how it goes.' }
    $lines
}

# The choices as one word, to tell whether the caches were preloaded for them.
# (What a choice does not change is left out of it: the picture size on Series S, frame generation without an
# upscaler that makes it. An install's version is in it: another release asks for a preload again.)
function Get-ChoiceWord($c) {
    $size = if ($c.console -eq 'series-x') { $c.res } else { '-' }
    $frames = if ($c.upscaling -eq 'own') { 0 } else { [int]$c.frameGen }
    "$($c.console)|rt=$([bool]$c.rayTracing)|$size|$($c.upscaling)|fg=$frames|um=$([bool]$c.unifiedMemory)$(if ($isInstall) { "|v=$installVersion" })"
}

# The options of scripts\play-foxhound.ps1 for the choices.
function Get-PlayOptions($c, [string]$gameDir, [bool]$precache) {
    $o = [ordered]@{
        Exe = [IO.Path]::Combine($gameDir, $exeName)
        PlayProfile = "$($c.console)$(if ($c.rayTracing) { '-rt' })"
        Res = $c.res
        Dlss = 'off'
        Fsr = 'off'
        Fps = [int]$c.fps
    }
    if ($c.upscaling -match '^fsr-(.+)$') { $o.Fsr = $Matches[1] }
    elseif ($c.upscaling -match '^dlss-(.+)$') { $o.Dlss = $Matches[1] }
    # Frames shown for each one drawn: 0 is off. AMD's makes 2; more than 2 is DLSS on an RTX 50.
    if ([int]$c.frameGen -ge 2 -and $c.upscaling -ne 'own') { $o.FrameGen = $true; $o.FrameGenX = [int]$c.frameGen }
    if ($c.unifiedMemory) { $o.UnifiedMemory = $true }
    if ($precache) { $o.Precache = $true }
    $o
}

# The in-game F1 menu saves what was changed there to victory-settings.txt, and scripts\play-foxhound.ps1 puts
# that over its options at every start. So that this window and the menu show the same thing: the window
# opens with the menu's choices, and before a start the lines for what the window chooses itself are taken
# out of the file (the window's choices go as options). The menu's other switches stay in the file.
$menuFile = Join-Path $repo 'victory-settings.txt'
$menuOurs = 'VICTORY_MENU_CONSOLE', 'VICTORY_MENU_RT', 'VICTORY_MENU_RES', 'VICTORY_MENU_DLSS', 'VICTORY_MENU_FSR', 'VICTORY_MENU_FRAMEGEN', 'VICTORY_MENU_FPS', 'VICTORY_BVH_BUILDER', 'VICTORY_PORT_CONSTANTS'

# Every switch the file holds, by name.
function Get-MenuSaved {
    $saved = [ordered]@{}
    if (Test-Path -LiteralPath $menuFile) {
        foreach ($l in Get-Content -LiteralPath $menuFile -Encoding UTF8) { if ($l -match '^\s*(VICTORY_[A-Z0-9_]+)\s*=(.*)$') { $saved[$Matches[1]] = $Matches[2].Trim() } }
    }
    $saved
}

# The choices with the menu's over them, as scripts\play-foxhound.ps1 reads the file (or with the lines of $m:
# what the Settings page saved).
function Add-MenuChoices($c, $m) {
    if ($null -eq $m) { $m = Get-MenuSaved }
    if ($m['VICTORY_MENU_CONSOLE'] -in 'series-x', 'series-s') { $c.console = $m['VICTORY_MENU_CONSOLE'] }
    if ($m.Contains('VICTORY_MENU_RT')) { $c.rayTracing = $m['VICTORY_MENU_RT'] -eq 'on' }
    elseif ($m.Contains('VICTORY_BVH_BUILDER')) { $c.rayTracing = $m['VICTORY_BVH_BUILDER'] -eq '1' }
    if ($m['VICTORY_MENU_RES'] -in '1440', '1080to1440', '4k') { $c.res = $m['VICTORY_MENU_RES'] }
    $dlss = if ($c.upscaling -match '^dlss-(.+)$') { $Matches[1] } else { 'off' }
    $fsr = if ($c.upscaling -match '^fsr-(.+)$') { $Matches[1] } else { 'off' }
    if ($m['VICTORY_MENU_DLSS'] -in 'off', 'dlaa', 'quality', 'balanced', 'performance') { $dlss = $m['VICTORY_MENU_DLSS'] }
    if ($m['VICTORY_MENU_FSR'] -in 'off', 'native', 'quality', 'balanced', 'performance') { $fsr = $m['VICTORY_MENU_FSR'] }
    $c.upscaling = if ($fsr -ne 'off') { "fsr-$fsr" } elseif ($dlss -ne 'off') { "dlss-$dlss" } else { 'own' }
    if ($m['VICTORY_MENU_FRAMEGEN'] -match '^[0-6]$') { $c.frameGen = [math]::Max(0, [int]$m['VICTORY_MENU_FRAMEGEN']); if ($c.frameGen -eq 1) { $c.frameGen = 2 } }
    if ($m['VICTORY_MENU_FPS'] -match '^\d{1,4}$' -and [int]$m['VICTORY_MENU_FPS'] -ge 1 -and [int]$m['VICTORY_MENU_FPS'] -le 1000) { $c.fps = [int]$m['VICTORY_MENU_FPS'] }
    # (Not a line of the menu's; a file written by hand can hold the switch, and it would go over the tick.)
    if ($m.Contains('VICTORY_PORT_CONSTANTS')) { $c.unifiedMemory = $m['VICTORY_PORT_CONSTANTS'] -eq '1' }
}

# Before a start: the file without the lines for what this window chooses (the file goes when nothing else is in it).
function Clear-MenuChoices {
    if (-not (Test-Path -LiteralPath $menuFile)) { return }
    # (The menu writes UTF-8; Windows PowerShell would read it as ANSI, and write a value outside ASCII back wrong.)
    $lines = @(Get-Content -LiteralPath $menuFile -Encoding UTF8)
    $kept = @($lines | Where-Object { -not ($_ -match '^\s*(VICTORY_[A-Z0-9_]+)\s*=' -and $menuOurs -contains $Matches[1]) })
    if ($kept.Count -eq $lines.Count) { return }
    if (@($kept | Where-Object { $_ -match '^\s*VICTORY_' }).Count) { [IO.File]::WriteAllLines($menuFile, [string[]]$kept, (New-Object Text.UTF8Encoding($false))) }
    else { Remove-Item -LiteralPath $menuFile -Force }
}

$system = Get-System
$cards = @(Get-Cards)
$card = if ($cards.Count) { $cards[0] } else { $null }

# What was chosen last; without it, what suits the card.
$state = $null
if (Test-Path -LiteralPath $stateFile) { try { $state = Get-Content -LiteralPath $stateFile -Raw | ConvertFrom-Json } catch { } }
$choice = @{
    console = 'series-x'; rayTracing = $false; res = '1440'; fps = 1000; frameGen = 0; unifiedMemory = $false
    upscaling = if ($card -and $card.Maker -eq 'NVIDIA') { 'dlss-quality' } elseif ($card -and $card.Maker -eq 'AMD') { 'fsr-quality' } else { 'own' }
}
$gameDir = $null
if ($state) {
    foreach ($k in @($choice.Keys)) { if ($null -ne $state.$k) { $choice[$k] = $state.$k } }
    $gameDir = "$($state.gameDir)"
}
$gameDir = Find-GameNear $gameDir
$needs = Get-Needs $gameDir $system $card
# An upscaler whose files are not there is not the first choice.
if (-not $state) {
    if ($choice.upscaling -like 'fsr-*' -and -not $needs.fsr.there) { $choice.upscaling = 'own' }
    if ($choice.upscaling -like 'dlss-*' -and -not $needs.dlss.there) { $choice.upscaling = 'own' }
}
$choice.frameGen = if ($choice.frameGen -is [bool]) { if ($choice.frameGen) { 2 } else { 0 } } else { [int]$choice.frameGen }
Add-MenuChoices $choice

if ($Check) {
    "Install        : $(if ($installVersion) { "version $installVersion" } elseif ($isInstall) { 'not whole (no version.txt that reads)' } else { 'none (a git checkout)' })"
    "Windows        : $($system.Windows) $($system.Detail)"
    "Processor      : $($system.Processor) ($($system.Threads) threads)"
    "Memory         : $($system.MemoryGB) GB"
    foreach ($c in $cards) { "Graphics card  : $($c.Name), $($c.MemoryGB) GB, $($c.Maker), driver $($c.Driver)" }
    if (-not $cards.Count) { 'Graphics card  : none found' }
    "Your copy      : $(if ($needs.game.state -eq 'ok') { 'found' } else { 'not found' })"
    "Program        : $($needs.program.state): $($needs.program.text)"
    "Direct3D       : $($needs.runtime.state): $($needs.runtime.text)"
    "AMD FSR files  : $($needs.fsr.state): $($needs.fsr.text)"
    "NVIDIA files   : $($needs.dlss.state): $($needs.dlss.text)"
    "Shader cache   : $($needs.cache.state): $($needs.cache.text) Pipeline list: $(if ($needs.cache.book) { 'there' } else { 'none yet' })."
    "Choices        : $(Get-ChoiceWord $choice), frame rate $($choice.fps)"
    $saved = Get-MenuSaved
    # (Names only: a switch's value can be a path.)
    "F1 menu saved  : $(if ($saved.Count) { @($saved.Keys) -join ', ' } else { 'nothing' })"
    foreach ($a in @(Get-Advice $system $card)) { "Note           : $a" }
    return
}

# --- The window -------------------------------------------------------------------------------------------------
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type -Namespace VictoryLauncher -Name Dpi -MemberDefinition '[DllImport("user32.dll")] public static extern bool SetProcessDPIAware();'
[void][VictoryLauncher.Dpi]::SetProcessDPIAware()
[Windows.Forms.Application]::EnableVisualStyles()

$caption = 'Build Z3R0 launcher'
$font = New-Object Drawing.Font('Segoe UI', 9)
$bold = New-Object Drawing.Font('Segoe UI', 9, [Drawing.FontStyle]::Bold)
$green = [Drawing.Color]::FromArgb(0, 120, 40)
$red = [Drawing.Color]::FromArgb(190, 30, 30)
$amber = [Drawing.Color]::FromArgb(150, 95, 0)
$grey = [Drawing.Color]::FromArgb(95, 95, 95)

$form = New-Object Windows.Forms.Form
$form.Text = if ($isInstall) { "$caption $installVersion" } else { $caption }
$form.Font = $font
$form.AutoScaleDimensions = New-Object Drawing.SizeF(96, 96)
$form.AutoScaleMode = 'Dpi'
$form.ClientSize = New-Object Drawing.Size(800, 716)
$form.FormBorderStyle = 'FixedSingle'
$form.MaximizeBox = $false
$form.StartPosition = 'CenterScreen'
$tips = New-Object Windows.Forms.ToolTip
$tips.AutoPopDelay = 20000

function Add-Label($parent, [string]$text, [int]$x, [int]$y, [int]$w, [int]$h = 20) {
    $l = New-Object Windows.Forms.Label
    $l.Text = $text; $l.Location = New-Object Drawing.Point($x, $y); $l.Size = New-Object Drawing.Size($w, $h)
    $l.AutoEllipsis = $true
    $parent.Controls.Add($l); $l
}
function Add-Button($parent, [string]$text, [int]$x, [int]$y, [int]$w, [int]$h = 24) {
    $b = New-Object Windows.Forms.Button
    $b.Text = $text; $b.Location = New-Object Drawing.Point($x, $y); $b.Size = New-Object Drawing.Size($w, $h)
    $parent.Controls.Add($b); $b
}
function Add-Group([string]$text, [int]$y, [int]$h) {
    $g = New-Object Windows.Forms.GroupBox
    $g.Text = $text; $g.Location = New-Object Drawing.Point(12, $y); $g.Size = New-Object Drawing.Size(776, $h)
    $form.Controls.Add($g); $g
}
# A drop-down whose entries are (word, text) pairs; .Tag holds the words in order.
function Add-Choice($parent, [int]$x, [int]$y, [int]$w, [object[]]$pairs, [string]$picked) {
    $c = New-Object Windows.Forms.ComboBox
    $c.DropDownStyle = 'DropDownList'; $c.Location = New-Object Drawing.Point($x, $y); $c.Size = New-Object Drawing.Size($w, 24)
    $words = @()
    foreach ($p in $pairs) { $words += $p[0]; [void]$c.Items.Add($p[1]) }
    $c.Tag = $words
    $at = [Array]::IndexOf($words, $picked)
    $c.SelectedIndex = if ($at -ge 0) { $at } else { 0 }
    $parent.Controls.Add($c); $c
}
function Get-Picked($combo) { $combo.Tag[$combo.SelectedIndex] }
function Add-Tick($parent, [string]$text, [int]$x, [int]$y, [int]$w, [bool]$on) {
    $t = New-Object Windows.Forms.CheckBox
    $t.Text = $text; $t.Location = New-Object Drawing.Point($x, $y); $t.Size = New-Object Drawing.Size($w, 22); $t.Checked = $on
    $parent.Controls.Add($t); $t
}

$head = Add-Label $form 'Build Z3R0' 14 10 400 30
$head.Font = New-Object Drawing.Font('Segoe UI', 15, [Drawing.FontStyle]::Bold)
$sub = Add-Label $form 'Runs your own copy of the title. This holds no game files.' 16 40 600
$sub.ForeColor = $grey
# A newer release (an install only, top right): what the update check found.
$update = New-Object Windows.Forms.LinkLabel
$update.Location = New-Object Drawing.Point(488, 14); $update.Size = New-Object Drawing.Size(300, 20)
$update.TextAlign = 'MiddleRight'; $update.Visible = $false
$form.Controls.Add($update)
$checkNote = Add-Label $form '' 488 14 300
$checkNote.TextAlign = 'MiddleRight'; $checkNote.ForeColor = $grey; $checkNote.Visible = $false

# This PC (as tall as its notes need; what is under it follows, by $top)
$pc = Add-Group 'This PC' 66 150
$rows = @(
    @('Windows', "$($system.Windows) $($system.Detail)"),
    @('Processor', "$($system.Processor) ($($system.Threads) threads)"),
    @('Memory', "$($system.MemoryGB) GB"),
    @('Graphics card', $(if ($card) { "$($card.Name), $($card.MemoryGB) GB (driver $($card.Driver))" } else { 'none found' }))
)
$y = 22
foreach ($r in $rows) {
    $n = Add-Label $pc $r[0] 12 $y 120; $n.ForeColor = $grey
    [void](Add-Label $pc $r[1] 136 $y 628)
    $y += 20
}
$advice = @(Get-Advice $system $card)
$note = Add-Label $pc ($advice -join "`r`n") 12 ($y + 4) 752 (18 * $advice.Count)
$note.ForeColor = $amber
$note.AutoEllipsis = $false
if ($advice.Count) { $tips.SetToolTip($note, ($advice -join "`r`n")); $y += 4 + 18 * $advice.Count }
$pc.Height = $y + 10
$top = $pc.Bottom + 8

# What a start needs
$box = Add-Group 'What a start needs' $top 190
$top = $box.Bottom + 8
$names = [ordered]@{
    game = 'Your copy of the title'; program = 'The program'; runtime = 'Direct3D runtime'
    fsr = 'AMD FSR files'; dlss = 'NVIDIA DLSS files'; cache = 'Shader cache'
}
$line = @{}
$y = 24
foreach ($k in $names.Keys) {
    $mark = Add-Label $box '' 12 ($y + 3) 62; $mark.Font = $bold
    [void](Add-Label $box $names[$k] 76 ($y + 3) 150)
    $wide = if ($k -eq 'game') { 340 } else { 440 }
    $text = Add-Label $box '' 230 ($y + 3) $wide
    $button = Add-Button $box '' 676 $y 88
    $button.Visible = $false
    $line[$k] = @{ mark = $mark; text = $text; button = $button }
    $y += 26
}
$browse = Add-Button $box 'Browse...' 580 24 88
$line.game.button.Text = 'Search'
$line.game.button.Visible = $true
$tips.SetToolTip($browse, "Pick the folder that holds $exeName.")
$tips.SetToolTip($line.game.button, 'Looks through your disks for it (up to half a minute).')

# How to play
$how = Add-Group 'How to play' $top 158
$top = $how.Bottom + 14
[void](Add-Label $how 'Console' 12 29 90)
$console = Add-Choice $how 106 25 250 @(@('series-x', 'Series X (sharper)'), @('series-s', 'Series S (faster, softer)')) $choice.console
[void](Add-Label $how 'Picture size' 392 29 90)
$res = Add-Choice $how 486 25 276 @(@('1440', '2560x1440'), @('1080to1440', '1920x1080 scene, shown at 1440'), @('4k', '3840x2160')) $choice.res
[void](Add-Label $how 'Upscaling' 12 61 90)
$upPairs = @(, @('own', "The title's own"))
foreach ($m in 'native', 'quality', 'balanced', 'performance') { $upPairs += , @("fsr-$m", "AMD FSR: $m") }
foreach ($m in 'dlaa', 'quality', 'balanced', 'performance') { $upPairs += , @("dlss-$m", "NVIDIA DLSS: $m") }
$up = Add-Choice $how 106 57 250 $upPairs $choice.upscaling
[void](Add-Label $how 'Frame generation' 392 61 110)
$frameGen = Add-Choice $how 506 57 256 @(@('0', 'Off'), @('2', 'On: 2 frames shown for 1'), @('3', '3 for 1 (DLSS, RTX 50)'), @('4', '4 for 1 (DLSS, RTX 50)'), @('5', '5 for 1 (DLSS, RTX 50)'), @('6', '6 for 1 (DLSS, RTX 50)')) "$($choice.frameGen)"
[void](Add-Label $how 'Frame rate' 12 93 90)
$fpsPairs = @(@('1000', 'No limit'), @('30', '30 (the title''s own)'), @('60', '60'), @('120', '120'))
if ("$($choice.fps)" -notin '1000', '30', '60', '120') { $fpsPairs += , @("$($choice.fps)", "$($choice.fps)") }
$fps = Add-Choice $how 106 89 250 $fpsPairs "$($choice.fps)"
$rayTracing = Add-Tick $how 'Ray tracing (slower outdoors)' 392 90 200 ([bool]$choice.rayTracing)
$unified = Add-Tick $how 'Unified memory (new)' 600 90 164 ([bool]$choice.unifiedMemory)
$menuNote = Add-Label $how '' 12 126 656
$menuNote.ForeColor = $grey
$forget = Add-Button $how 'Forget them' 676 122 88
$tips.SetToolTip($console, 'Which console the title is shown. Series X draws 2560x1440; Series S draws 1280x720 inside and is faster.')
$tips.SetToolTip($res, 'Series X only.')
$tips.SetToolTip($up, "AMD FSR runs on any card (FSR 4 on a Radeon RX 9000, 7000 or 6000) and needs AMD's files.`r`nNVIDIA DLSS needs an RTX card and NVIDIA's files.")
$tips.SetToolTip($frameGen, "Shows generated frames between the drawn ones. Needs AMD FSR or NVIDIA DLSS as the upscaling.`r`nAMD's shows 2 for 1 whatever is picked; more than 2 is DLSS on an RTX 50.")
$tips.SetToolTip($rayTracing, "The title's own ray tracing: light indoors as it should be, much slower outdoors (README).")
$tips.SetToolTip($unified, "The title's graphics heap is read by the card in place, not copied.`r`nFaster on the PC this was tested on (32 ms a frame for 39); tested for minutes, not hours.")
$tips.SetToolTip($forget, 'Deletes victory-settings.txt, where the F1 menu saved them.')

$preload = Add-Button $form 'PRELOAD SHADERS' 12 $top 250 52
$play = Add-Button $form 'PLAY' 274 $top 250 52
$preload.Font = New-Object Drawing.Font('Segoe UI', 11, [Drawing.FontStyle]::Bold)
$play.Font = $preload.Font
$logs = Add-Button $form 'Logs' 596 $top 92 24
$help = Add-Button $form 'Help' 696 $top 92 24
$again = Add-Button $form 'Look again' 596 ($top + 28) 92 24
$settingsButton = Add-Button $form 'Settings' 696 ($top + 28) 92 24
$status = Add-Label $form '' 14 ($top + 62) 772 52
$status.AutoEllipsis = $false
$form.ClientSize = New-Object Drawing.Size(800, ($top + 122))
# On a screen it does not fit (a small laptop, a large text size), it is as tall as the screen and scrolls.
$form.Add_Load({
    $area = [Windows.Forms.Screen]::FromControl($form).WorkingArea
    if ($form.Height -gt $area.Height -or $form.Width -gt $area.Width) {
        $form.AutoScroll = $true
        $form.Size = New-Object Drawing.Size([math]::Min($form.Width + [Windows.Forms.SystemInformation]::VerticalScrollBarWidth, $area.Width), [math]::Min($form.Height, $area.Height))
        $form.Location = New-Object Drawing.Point(($area.Left + [math]::Max(0, [int](($area.Width - $form.Width) / 2))), $area.Top)
    }
})
$tips.SetToolTip($preload, "Translates every shader of your copy and makes the pipelines earlier sessions wrote down,`r`nso that the game does not do it while you play. The game is not started.")
$tips.SetToolTip($logs, 'Opens the folder with the log of every start.')
$tips.SetToolTip($help, 'Opens the README on GitHub.')
$tips.SetToolTip($again, 'Checks the files again.')
$tips.SetToolTip($settingsButton, "The in-game F1 menu's settings, and Auto settings (the program has to be there).")

$work = $null       # the console window of the button pressed last, while it runs
$workName = ''

function Get-Choices {
    @{
        console = Get-Picked $console; res = Get-Picked $res; upscaling = Get-Picked $up; fps = [int](Get-Picked $fps)
        frameGen = [int](Get-Picked $frameGen); rayTracing = $rayTracing.Checked; unifiedMemory = $unified.Checked
    }
}

function Set-Picked($combo, [string]$word) {
    $at = [Array]::IndexOf($combo.Tag, $word)
    if ($at -lt 0) { $combo.Tag = @($combo.Tag) + $word; [void]$combo.Items.Add($word); $at = $combo.Items.Count - 1 }
    $combo.SelectedIndex = $at
}
# What the F1 menu saved since the window opened (a game was played from it) is what the window shows from
# then on: otherwise the next start would go with the window's older choices and take the menu's away.
# (With a map, only its lines: the rows the Settings page saved.)
function Read-Menu($map) {
    $c = Get-Choices
    Add-MenuChoices $c $map
    Set-Picked $console $c.console; Set-Picked $res $c.res; Set-Picked $up $c.upscaling
    Set-Picked $fps "$($c.fps)"; Set-Picked $frameGen "$([int]$c.frameGen)"
    $rayTracing.Checked = [bool]$c.rayTracing; $unified.Checked = [bool]$c.unifiedMemory
}

function Save-State {
    try {
        New-Item -ItemType Directory -Force $stateDir | Out-Null
        $s = Get-Choices
        $s.gameDir = "$script:gameDir"
        $s | ConvertTo-Json | Set-Content -LiteralPath $stateFile -Encoding UTF8
    } catch { }
}

# Every line of the window from what is there now.
function Update-Window {
    $script:needs = Get-Needs $script:gameDir $system $card
    $busy = $null -ne $script:work
    foreach ($k in $names.Keys) {
        $n = $script:needs[$k]; $l = $line[$k]
        $l.mark.Text = switch ($n.state) { 'ok' { 'OK' } 'missing' { 'MISSING' } 'todo' { 'NOT YET' } default { 'optional' } }
        $l.mark.ForeColor = switch ($n.state) { 'ok' { $green } 'missing' { $red } 'todo' { $amber } default { $grey } }
        $l.text.Text = $n.text
        $tips.SetToolTip($l.text, $n.text)
        if ($k -ne 'game') {
            $l.button.Visible = [bool]$n.button
            if ($n.button) { $l.button.Text = $n.button }
        }
        $l.button.Enabled = -not $busy
    }
    $browse.Enabled = -not $busy
    $c = Get-Choices
    $res.Enabled = $c.console -eq 'series-x'
    $frameGen.Enabled = $c.upscaling -ne 'own'
    # The menu's switches this window has no control for stay in its file and are named here.
    $saved = Get-MenuSaved
    $others = @($saved.Keys | Where-Object { $menuOurs -notcontains $_ } | ForEach-Object { "$($_ -replace '^VICTORY_', '')=$($saved[$_])" })
    $menuNote.Text = if ($others.Count) { "Also saved by the in-game F1 menu: $($others -join ', ')" } else { 'The in-game F1 menu (F1 while playing) changes these too; this window opens with what it saved.' }
    $tips.SetToolTip($menuNote, $menuNote.Text)
    $forget.Visible = [bool]$others.Count

    # What stands in the way of a start, and what to say at the bottom.
    $built = $script:needs.program.state -eq 'ok'
    $ready =$script:needs.game.state -eq 'ok' -and $built -and $script:needs.runtime.state -eq 'ok'
    $preload.Enabled = $ready -and -not $busy
    $play.Enabled = $ready -and -not $busy
    $settingsButton.Enabled = $built -and -not $busy
    $say = @()
    if ($busy) { $say += "$($script:workName): running in its own window. This window waits for it." }
    elseif ($script:needs.game.state -ne 'ok') { $say += 'First: show where your copy of the title is (Browse or Search).' }
    elseif ($isInstall -and -not ($built -and $script:needs.runtime.state -eq 'ok')) { $say += 'The install is not whole: run Install-BuildZ3R0.cmd again to repair it (your settings stay).' }
    elseif (-not $built) { $say += "Next: the program has to be built ($($script:needs.program.button))." }
    elseif ($script:needs.runtime.state -ne 'ok') { $say += "Next: Microsoft's Direct3D runtime ($($script:needs.runtime.button))." }
    else {
        if ($c.upscaling -like 'fsr-*' -and -not $script:needs.fsr.there) { $say += "AMD's files are not there: the game will start with the title's own upscaling. Download them above." }
        if ($c.upscaling -like 'dlss-*' -and -not $script:needs.dlss.there) { $say += "NVIDIA's files are not there: the game will start with the title's own upscaling." }
        if ($c.upscaling -like 'dlss-*' -and $card -and $card.Maker -ne 'NVIDIA') { $say += 'DLSS needs an NVIDIA RTX card.' }
        $word = Get-ChoiceWord $c
        if ($script:needs.cache.state -ne 'ok') { $say += 'Ready. Preload the shaders first for a start without the worst stutter (some minutes).' }
        elseif ($script:needs.cache.choices -ne $word) { $say += 'Ready. The caches were preloaded for other choices: preload again for these.' }
        elseif (-not $script:needs.cache.book) { $say += 'Ready. After your first session, preload once more: the pipelines a session writes down are made then.' }
        else { $say += 'Ready.' }
    }
    $status.Text = $say -join "`r`n"
}

function Start-Work([string]$kind, [string]$title, $options) {
    Save-State
    if ($kind -eq 'play') { try { Clear-MenuChoices } catch { } }
    $file = Join-Path ([IO.Path]::GetTempPath()) ('victory-launcher-{0}.json' -f [guid]::NewGuid().ToString('N'))
    @{ kind = $kind; title = $title; options = $options; gameDir = "$script:gameDir"; choices = (Get-ChoiceWord (Get-Choices)) } |
        ConvertTo-Json -Depth 4 | Set-Content -LiteralPath $file -Encoding UTF8
    $arguments = '-NoProfile -ExecutionPolicy Bypass -File "{0}" -Job "{1}"' -f $PSCommandPath, $file
    try {
        $script:work = Start-Process -FilePath 'powershell.exe' -ArgumentList $arguments -PassThru
        $script:workName = $title
        # (Auto settings saves no choice of the F1 menu's: reading the file again would undo one made here.)
        $script:keepChoices = $kind -eq 'auto'
    } catch {
        [void][Windows.Forms.MessageBox]::Show("Could not start it: $_", $caption)
    }
    Update-Window
}

# A window drawn into a picture and closed (-Picture).
function Save-Picture($f, [string]$path) {
    $f.StartPosition = 'Manual'
    $f.Location = New-Object Drawing.Point(-5000, -5000)
    $f.ShowInTaskbar = $false
    $f.Show(); $f.Refresh()
    $image = New-Object Drawing.Bitmap($f.Width, $f.Height)
    $f.DrawToBitmap($image, (New-Object Drawing.Rectangle(0, 0, $f.Width, $f.Height)))
    $image.Save($path, [Drawing.Imaging.ImageFormat]::Png)
    $image.Dispose(); $f.Close()
}

# --- The Settings page ------------------------------------------------------------------------------------------
# The F1 menu's own settings, as the program lists them (victory menu-items), and Auto settings. The rows this
# window owns open with its choices; the others with the file's value, or (play default) when the file has no
# line for them. Save writes the rows changed on the page to victory-settings.txt as the F1 menu saves them (an
# owned row too, so that start-up and Look again show it) and puts the owned ones on this window's controls.
# The rows a quality preset fills: the F1 menu's PRESET_KEYS (a test in menu.rs holds this line equal to it).
$presetKeys = 'VICTORY_MENU_CONSOLE', 'VICTORY_MENU_RT', 'VICTORY_MENU_RES', 'VICTORY_MENU_S_RES', 'VICTORY_MENU_FSR', 'VICTORY_MENU_DLSS'
$presetNames = 'quality', 'balanced', 'performance'
$playDefault = '(play default)'
$settingsPage = $null   # the open page: its window, its rows (variable -> drop-down) and their values when it opened

function Get-MenuItems {
    $lines = @(& $program menu-items)
    if ($LASTEXITCODE -ne 0 -or -not $lines.Count) { throw 'the program did not list them (victory menu-items).' }
    foreach ($l in $lines) {
        $f = "$l".Split("`t")
        if ($f.Count -lt 4 -or $f.Count % 2) { continue }
        $pairs = @()
        for ($i = 2; $i -lt $f.Count; $i += 2) { $pairs += , @($f[$i], $f[$i + 1]) }
        [pscustomobject]@{ Var = $f[0]; Label = $f[1]; Pairs = $pairs }
    }
}

# victory-presets.txt (Auto settings writes it) read as the F1 menu reads it: lines <preset>.<variable>=<value>
# for its six rows and values they list (anything else is left out), and suggested=<preset>.
function Read-Presets($items) {
    $out = @{ sets = [ordered]@{}; suggested = '' }
    $file = Join-Path $repo 'victory-presets.txt'
    if (-not [IO.File]::Exists($file)) { return $out }
    foreach ($l in [IO.File]::ReadAllLines($file)) {
        $at = $l.IndexOf('=')
        if ($at -lt 0) { continue }
        $key = $l.Substring(0, $at).Trim(); $value = $l.Substring($at + 1).Trim()
        if ($key -ceq 'suggested') { if ($presetNames -ccontains $value) { $out.suggested = $value }; continue }
        $dot = $key.IndexOf('.')
        if ($dot -lt 0) { continue }
        $preset = $key.Substring(0, $dot); $var = $key.Substring($dot + 1)
        $item = @($items | Where-Object { $_.Var -ceq $var })[0]
        if ($presetNames -cnotcontains $preset -or $presetKeys -cnotcontains $var -or -not $item -or -not @($item.Pairs | Where-Object { $_[0] -ceq $value }).Count) { continue }
        if (-not $out.sets.Contains($preset)) { $out.sets[$preset] = [ordered]@{} }
        $out.sets[$preset][$var] = $value
    }
    $out
}

# A change on the page: a preset fills its rows; DLSS and FSR exclude each other (after a preset FSR wins, as at
# start-up); the Series X picture is for Series X.
function Update-Page($changed) {
    $p = $script:settingsPage
    if ($p.quiet) { return }
    $p.quiet = $true
    try {
        $rows = $p.rows
        $var = if ($changed) { $changed.Name } else { '' }
        if ($var -eq 'VICTORY_MENU_PRESET' -and (Get-Picked $changed)) {
            foreach ($e in $p.presets.sets[(Get-Picked $changed)].GetEnumerator()) { if ($rows.Contains($e.Key)) { Set-Picked $rows[$e.Key] $e.Value } }
            if ($rows.Contains('VICTORY_MENU_FSR') -and $rows.Contains('VICTORY_MENU_DLSS') -and (Get-Picked $rows['VICTORY_MENU_FSR']) -ne 'off') { Set-Picked $rows['VICTORY_MENU_DLSS'] 'off' }
        } elseif ($var -in 'VICTORY_MENU_DLSS', 'VICTORY_MENU_FSR' -and (Get-Picked $changed) -ne 'off') {
            $other = if ($var -eq 'VICTORY_MENU_DLSS') { 'VICTORY_MENU_FSR' } else { 'VICTORY_MENU_DLSS' }
            if ($rows.Contains($other)) { Set-Picked $rows[$other] 'off' }
        }
        if ($rows.Contains('VICTORY_MENU_RES') -and $rows.Contains('VICTORY_MENU_CONSOLE')) { $rows['VICTORY_MENU_RES'].Enabled = (Get-Picked $rows['VICTORY_MENU_CONSOLE']) -ne 'series-s' }
    } finally { $p.quiet = $false }
}

# Writes the rows changed since the page opened (true), or says why the file was not written (false).
function Save-Page {
    $p = $script:settingsPage
    $changed = [ordered]@{}
    foreach ($var in @($p.rows.Keys)) {
        if ($var -eq 'VICTORY_MENU_PRESET') { continue }   # (the menu never saves it either)
        $now = Get-Picked $p.rows[$var]
        if ($now -cne $p.start[$var]) { $changed[$var] = if ($now -eq $playDefault) { $null } else { $now } }
    }
    # The upscalers are saved as a pair: the file may still hold the other one, and FSR goes over DLSS at a start.
    $pair = 'VICTORY_MENU_DLSS', 'VICTORY_MENU_FSR'
    if (@($pair | Where-Object { $changed.Contains($_) }).Count) {
        foreach ($k in $pair) { if ($p.rows.Contains($k) -and -not $changed.Contains($k)) { $changed[$k] = Get-Picked $p.rows[$k] } }
    }
    if (-not $changed.Count) { return $true }
    try { Write-SettingsFile $menuFile $changed }
    catch { [void][Windows.Forms.MessageBox]::Show("The settings were not saved: $($_.Exception.Message)", $caption); return $false }
    $mine = [ordered]@{}
    foreach ($k in $changed.Keys) { if ($p.owned.ContainsKey($k)) { $mine[$k] = $changed[$k] } }
    if ($mine.Count) { Read-Menu $mine }
    Update-Window
    $true
}

function Show-Settings([string]$picture) {
    try { $items = @(Get-MenuItems); $saved = Read-SettingsFile $menuFile }
    catch {
        if ($picture) { throw }
        [void][Windows.Forms.MessageBox]::Show("The Settings page could not open: $($_.Exception.Message)", $caption)
        return
    }
    $fileValue = @{}
    foreach ($s in $saved) { $fileValue[$s.Key] = $s.Value }
    $c = Get-Choices
    $owned = @{
        VICTORY_MENU_CONSOLE = $c.console; VICTORY_MENU_RES = $c.res
        VICTORY_MENU_RT = $(if ($c.rayTracing) { 'on' } else { 'off' })
        VICTORY_MENU_DLSS = $(if ($c.upscaling -match '^dlss-(.+)$') { $Matches[1] } else { 'off' })
        VICTORY_MENU_FSR = $(if ($c.upscaling -match '^fsr-(.+)$') { $Matches[1] } else { 'off' })
        VICTORY_MENU_FRAMEGEN = "$([int]$c.frameGen)"; VICTORY_MENU_FPS = "$($c.fps)"
        VICTORY_PORT_CONSTANTS = $(if ($c.unifiedMemory) { '1' } else { '' })
    }
    $presets = Read-Presets $items
    $f = New-Object Windows.Forms.Form
    $f.Text = "$caption`: settings"
    $f.Font = $font
    $f.AutoScaleDimensions = New-Object Drawing.SizeF(96, 96)
    $f.AutoScaleMode = 'Dpi'
    $f.FormBorderStyle = 'FixedDialog'
    $f.MaximizeBox = $false; $f.MinimizeBox = $false; $f.ShowInTaskbar = $false
    $f.StartPosition = 'CenterParent'
    $panel = New-Object Windows.Forms.Panel
    $panel.AutoScroll = $true
    $f.Controls.Add($panel)
    $script:settingsPage = @{ form = $f; rows = [ordered]@{}; start = @{}; owned = $owned; presets = $presets; quiet = $true }
    $intro = Add-Label $panel "What the in-game F1 menu sets, saved to victory-settings.txt and used at every start. $playDefault`: the start's own value." 12 8 580 34
    $intro.AutoEllipsis = $false
    $y = 46
    foreach ($it in $items) {
        $pairs = @($it.Pairs)
        if ($it.Var -eq 'VICTORY_MENU_PRESET') {
            # Only the presets the file has, the suggested one marked; not saved itself (it fills its rows).
            if (-not $presets.sets.Count) { continue }
            $pairs = @($pairs | Where-Object { -not $_[0] -or $presets.sets.Contains($_[0]) } | ForEach-Object { , @($_[0], $(if ($_[0] -and $_[0] -eq $presets.suggested) { "$($_[1]) (SUGGESTED FOR THIS PC)" } else { $_[1] })) })
            $word = ''
        } elseif ($owned.ContainsKey($it.Var)) {
            $word = $owned[$it.Var]
        } else {
            $pairs = @(, @($playDefault, $playDefault)) + $pairs
            $word = if ($fileValue.ContainsKey($it.Var)) { $fileValue[$it.Var] } else { $playDefault }
        }
        $label = Add-Label $panel $it.Label 12 ($y + 4) 268
        $combo = Add-Choice $panel 286 $y 300 $pairs $word
        $combo.Name = $it.Var
        Set-Picked $combo $word   # (a value the list does not have is shown as itself, as the menu does)
        if ($it.Var -eq 'VICTORY_MENU_S_RES') {
            $combo.Enabled = $false
            $tips.SetToolTip($label, "The launcher's start does not read it: on Series S the DLSS row sets the picture size.")
        }
        $combo.Add_SelectedIndexChanged({ Update-Page $this })
        $script:settingsPage.rows[$it.Var] = $combo
        $script:settingsPage.start[$it.Var] = Get-Picked $combo
        $y += 30
    }
    $script:settingsPage.quiet = $false
    Update-Page $null
    $high = [math]::Min($y + 8, 560)
    $panel.Location = New-Object Drawing.Point(0, 0)
    $panel.Size = New-Object Drawing.Size(620, $high)
    $f.ClientSize = New-Object Drawing.Size(620, ($high + 52))
    $autoButton = Add-Button $f 'Auto settings' 12 ($high + 12) 120 28
    $save = Add-Button $f 'Save' 412 ($high + 12) 92 28
    $cancel = Add-Button $f 'Cancel' 512 ($high + 12) 92 28
    $cancel.DialogResult = 'Cancel'
    $f.CancelButton = $cancel
    $tips.SetToolTip($autoButton, "Picks the F1 menu's quality presets for this PC (victory optimize) and saves them;`r`nthe changes made here are saved first.")
    $save.Add_Click({ if (Save-Page) { $script:settingsPage.form.Close() } })
    $autoButton.Add_Click({ if (Save-Page) { $script:settingsPage.form.Tag = 'auto'; $script:settingsPage.form.Close() } })
    if ($picture) { Save-Picture $f $picture; $script:settingsPage = $null; return }
    [void]$f.ShowDialog($form)
    $go = $f.Tag -eq 'auto'
    $f.Dispose()
    $script:settingsPage = $null
    if ($go) { Start-Work 'auto' 'Auto settings' $null }
}

# --- Updates (an install only) -----------------------------------------------------------------------------------
# At start the installer is asked, in the background, for the newest release (Install-BuildZ3R0.cmd check: one
# line of JSON); the window never waits for it, and stops listening after a minute.
$newer = $null      # the newer release found: version, tag, notes
$checking = $null   # the check while it runs: its output, read as it comes, and when to give up
function Start-UpdateCheck {
    if (-not $installVersion -or -not [IO.File]::Exists($installer)) { return }
    try {
        $psi = New-Object Diagnostics.ProcessStartInfo
        $psi.FileName = Join-Path ([Environment]::GetFolderPath('System')) 'cmd.exe'
        $psi.Arguments = '/c ""{0}" check"' -f $installer
        $psi.UseShellExecute = $false
        $psi.CreateNoWindow = $true
        $psi.RedirectStandardOutput = $true
        $psi.RedirectStandardInput = $true
        $p = [Diagnostics.Process]::Start($psi)
        $p.StandardInput.Close()   # (it asks nothing; nothing could wait for an answer)
        $script:checking = @{ output = $p.StandardOutput.ReadToEndAsync(); until = [DateTime]::Now.AddSeconds(60) }
    } catch { Show-Offer ([pscustomobject]@{ error = "$_" }) }
}

# What the check answered: a newer version gets the link at the top, a failure a grey line (its reason as tip).
function Show-Offer($a) {
    if ($a -and $a.version) {
        try { $there = [version]("$($a.version)" -replace '^v', ''); $here = $installVersion } catch { return }
        if ($there -gt $here) { $script:newer = $a; $update.Text = "Version $($a.version) is out"; $update.Visible = $true }
        return
    }
    if ($a -and $a.none) { return }
    $checkNote.Text = 'Could not look for updates.'
    $tips.SetToolTip($checkNote, $(if ($a -and $a.error) { "$($a.error)" } else { 'No answer.' }))
    $checkNote.Visible = $true
}

function Show-Notes([string]$picture) {
    $a = $script:newer
    if (-not $a) { throw 'No newer release to show (-Offer).' }
    $d = New-Object Windows.Forms.Form
    $d.Text = "$caption`: version $($a.version)"
    $d.Font = $font
    $d.AutoScaleDimensions = New-Object Drawing.SizeF(96, 96)
    $d.AutoScaleMode = 'Dpi'
    $d.FormBorderStyle = 'FixedDialog'
    $d.MaximizeBox = $false; $d.MinimizeBox = $false; $d.ShowInTaskbar = $false
    $d.StartPosition = 'CenterParent'
    $d.ClientSize = New-Object Drawing.Size(560, 366)
    $say = "Build Z3R0 $($a.version) is out; this is $installVersion. The update keeps your settings, saves and shader caches; this window closes and opens again when it is done."
    if ($script:work) { $say += " First let $($script:workName) end." }
    $l = Add-Label $d $say 12 12 536 40
    $l.AutoEllipsis = $false
    $t = New-Object Windows.Forms.TextBox
    $t.Multiline = $true; $t.ReadOnly = $true; $t.ScrollBars = 'Vertical'
    $t.Location = New-Object Drawing.Point(12, 58); $t.Size = New-Object Drawing.Size(536, 252)
    $t.Text = if ("$($a.notes)".Trim()) { "$($a.notes)" -replace "`r?`n", "`r`n" } else { '(This release has no notes.)' }
    $d.Controls.Add($t)
    $now = Add-Button $d 'Update now' 352 322 96 30
    $not = Add-Button $d 'Not now' 456 322 92 30
    $now.DialogResult = 'Yes'; $not.DialogResult = 'No'
    $d.CancelButton = $not
    $d.ActiveControl = $not   # (not the notes, which would open all selected)
    $now.Enabled = $null -eq $script:work
    if ($picture) { Save-Picture $d $picture; return }
    $answer = $d.ShowDialog($form)
    $d.Dispose()
    if ($answer -ne 'Yes') { return }
    # The installer waits for this window to close (it writes launcher.json as it does), then starts it again.
    Start-Process -FilePath (Join-Path ([Environment]::GetFolderPath('System')) 'cmd.exe') -ArgumentList ('/c ""{0}" update -Launch"' -f $installer) -WorkingDirectory $repo
    $form.Close()
}

$browse.Add_Click({
    $d = New-Object Windows.Forms.FolderBrowserDialog
    $d.Description = "The folder of your own copy of the title (it holds $exeName)."
    $d.ShowNewFolderButton = $false
    if ($script:gameDir) { $d.SelectedPath = $script:gameDir }
    if ($d.ShowDialog($form) -ne 'OK') { return }
    if (-not (Test-GameDir $d.SelectedPath)) { [void][Windows.Forms.MessageBox]::Show("There is no $exeName in that folder.", $caption); return }
    if (Test-InRepo $d.SelectedPath) { [void][Windows.Forms.MessageBox]::Show('That folder is inside this one. Keep your copy outside the launcher''s folder.', $caption); return }
    $script:gameDir = $d.SelectedPath
    Save-State; Update-Window
})
$line.game.button.Add_Click({
    # (The window answers Windows while it looks, and takes no clicks.)
    $form.UseWaitCursor = $true
    $status.Text = 'Looking through your disks ...'; $form.Refresh()
    $form.Enabled = $false
    $found = $null
    try { $found = Find-GameOnDisks } finally { $form.Enabled = $true; $form.UseWaitCursor = $false }
    if ($found) { $script:gameDir = $found; Save-State }
    Update-Window
    if (-not $found) { [void][Windows.Forms.MessageBox]::Show("No $exeName was found four folders deep on your disks. Use Browse to show where it is.", $caption) }
})
foreach ($k in 'program', 'runtime', 'fsr', 'dlss') {
    $line[$k].button.Tag = $k
    $line[$k].button.Add_Click({
        $n = $script:needs[$this.Tag]
        if ($n.link) { Start-Process $n.link; return }
        $titles = @{ build = 'Building the program'; fsr = "Downloading AMD's files"; dlss = "Downloading NVIDIA's files" }
        if ($n.work) { Start-Work $n.work $titles[$n.work] $null }
    })
}
$preload.Add_Click({ Start-Work 'play' 'Preloading shaders' (Get-PlayOptions (Get-Choices) $script:gameDir $true) })
$play.Add_Click({ Start-Work 'play' 'The game' (Get-PlayOptions (Get-Choices) $script:gameDir $false) })
$logs.Add_Click({
    $dir = Join-Path $stateDir 'logs'
    New-Item -ItemType Directory -Force $dir | Out-Null
    Start-Process explorer.exe -ArgumentList ('"{0}"' -f $dir)
})
$help.Add_Click({ Start-Process 'https://github.com/GamingRipperDoc/Build-Z3R0#readme' })
$again.Add_Click({ Read-Menu; Update-Window })
$settingsButton.Add_Click({ Show-Settings })
$update.Add_LinkClicked({ Show-Notes })
$forget.Add_Click({
    $file = Join-Path $repo 'victory-settings.txt'
    $ask = [Windows.Forms.MessageBox]::Show('Delete everything the in-game F1 menu saved (victory-settings.txt)?', $caption, 'YesNo')
    if ($ask -eq 'Yes') { Remove-Item -LiteralPath $menuFile -Force -ErrorAction SilentlyContinue; Update-Window }
})
foreach ($c in $console, $res, $up, $fps, $frameGen) { $c.Add_SelectedIndexChanged({ Update-Window }) }
foreach ($t in $rayTracing, $unified) { $t.Add_CheckedChanged({ Update-Window }) }

# The button's window is watched; when it closes, everything is looked at again.
$timer = New-Object Windows.Forms.Timer
$timer.Interval = 1000
$timer.Add_Tick({
    if ($script:work -and $script:work.HasExited) {
        $script:work = $null
        if (-not $script:keepChoices) { Read-Menu }
        Update-Window
    }
    if ($script:checking) {
        $answer = $null
        if ($script:checking.output.IsCompleted) {
            try { $answer = @("$($script:checking.output.Result)" -split "`r?`n" | Where-Object { $_.StartsWith('{') })[-1] | ConvertFrom-Json } catch { }
        } elseif ([DateTime]::Now -lt $script:checking.until) { return }
        else { $answer = [pscustomobject]@{ error = 'No answer in a minute.' } }
        $script:checking = $null
        Show-Offer $answer
    }
})
$timer.Start()
$form.Add_FormClosing({ Save-State })

Update-Window
if ($Picture) {
    if ($Offer) { Show-Offer ($Offer | ConvertFrom-Json) }
    switch ($Page) {
        'settings' { Show-Settings $Picture }
        'notes' { Show-Notes $Picture }
        default { Save-Picture $form $Picture }
    }
    $timer.Stop()
    return
}
Start-UpdateCheck
try { [void]$form.ShowDialog() }
catch { [void][Windows.Forms.MessageBox]::Show("The launcher stopped: $_", $caption) }
finally { $timer.Stop() }
