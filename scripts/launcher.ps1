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
#                                         draws the Settings page, -Page mods the Mods page, -Page notes the
#                                         update's notes (with -Offer, a line as Install-BuildZ3R0.cmd check prints
#                                         it, standing in for the check)
#
# In an install made by Install-BuildZ3R0.cmd (README, "Install") nothing is built: it shows the version, and at
# each start it asks the installer, in the background, whether a newer one is out.
#
# What it remembers (the folder of your copy, the choices) is in %LOCALAPPDATA%\victory\launcher.json, outside
# the repository. ASCII only: Windows PowerShell 5.1 reads a script without a byte-order mark as ANSI.
param(
    [switch]$Check,
    [string]$Picture,
    [ValidateSet('main', 'settings', 'mods', 'notes')][string]$Page = 'main',
    [string]$Offer,
    # Used by the window itself: the work one of its buttons starts, in a console window of its own.
    [string]$Job
)
# (This try goes to the last line, which closes launcher.lock however the script ends, also in a PowerShell that stays
# open. The lines in it are not indented for it.)
$launcherLock = $null
try {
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
# Nothing starts while the installer changes the install, nor after a run of it cut short (install-busy.txt; it needs no
# other script to say so). A launcher keeps launcher.lock open, shared with other launchers, and the installer to itself.
if ($isInstall) {
    $busy = Join-Path $repo 'install-busy.txt'
    if ($Check -and -not $Job) {
        if ([IO.File]::Exists($busy)) {
            'Install        : not whole (an installer run is still going or did not finish)'
            'Program        : missing'
            return
        }
    } else {
        $refusal = $null
        try { $launcherLock = [IO.File]::Open((Join-Path $repo 'launcher.lock'), 'OpenOrCreate', 'Read', 'ReadWrite') }
        catch {
            $e = $_.Exception
            while ($e.InnerException) { $e = $e.InnerException }
            # shortcut: only a sharing violation is the installer; after any other error (a folder the player may not
            # write) the launcher opens without the lock.
            if ($e.HResult -eq -2147024864) { $refusal = 'The installer is changing this install right now: open the launcher again when it has finished.' }
        }
        if (-not $refusal -and [IO.File]::Exists($busy)) { $refusal = 'An installer run is still going or did not finish. When none is open, run Install-BuildZ3R0.cmd again to repair this install.' }
        if ($refusal) {
            if ($Job -or $Picture) { Write-Host $refusal }
            else { Add-Type -AssemblyName System.Windows.Forms; [void][Windows.Forms.MessageBox]::Show($refusal, 'Build Z3R0 launcher') }
            exit 1
        }
    }
}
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
                Push-Location -LiteralPath $repo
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
    elseif ($fsrThere) { @{ state = 'optional'; text = 'Found without the frame generation file.' } }
    else { @{ state = 'optional'; text = "Not there. About 87 MB from AMD's GitHub." } }
    # (Download fetches into this folder's own place, which a switch that names another leaves unread.)
    if ($needs.fsr.state -ne 'ok') {
        if ($env:VICTORY_FSR_DIR) { $needs.fsr.text = 'Not all in the folder VICTORY_FSR_DIR names.' } else { $needs.fsr.button = 'Download'; $needs.fsr.work = 'fsr' }
    }
    $needs.fsr.there = $fsrThere; $needs.fsr.frames = $fsrGen

    # (A start looks for the interposer alone. scripts\get-nvidia-sdks.ps1 fetches the files one by one: a download that
    # stopped leaves some of them.)
    $dlss = Get-DlssDir
    $lacks = @('sl.interposer', 'sl.common', 'sl.dlss', 'sl.dlss_g', 'sl.reflex', 'sl.pcl', 'nvngx_dlss', 'nvngx_dlssg' | Where-Object { -not [IO.File]::Exists([IO.Path]::Combine($dlss, "$_.dll")) })
    $dlssThere = $lacks -notcontains 'sl.interposer'
    $needs.dlss = if (-not $lacks) { @{ state = 'ok'; text = 'Found: DLSS and frame generation.' } }
    elseif (-not $card -or $card.Maker -ne 'NVIDIA') { @{ state = 'optional'; text = 'Not there. Only for NVIDIA cards.' } }
    elseif ($env:VICTORY_STREAMLINE_DIR) { @{ state = 'optional'; text = 'Not all in the folder VICTORY_STREAMLINE_DIR names.' } }
    else { @{ state = 'optional'; text = $(if ($lacks.Count -lt 8) { 'Some of the files are missing.' } else { "Not there. About 70 MB from NVIDIA's GitHub." }); button = 'Download'; work = 'dlss' } }
    $needs.dlss.there = $dlssThere; $needs.dlss.whole = -not $lacks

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

# Bytes in GB, rounded down to a tenth: what is just under Get-MemoryNote's line stays under it.
function Get-Tenths([double]$bytes) { [math]::Floor($bytes / 1GB * 10) / 10 }

# The memory programs can still take, in GB; $null when Windows does not say.
function Get-FreeMemory {
    try { Add-Type -AssemblyName Microsoft.VisualBasic; Get-Tenths (New-Object Microsoft.VisualBasic.Devices.ComputerInfo).AvailablePhysicalMemory } catch { $null }
}

# The names of the (at most three) programs with a window that take the most private memory, all their processes
# together; under 300 MB closing one would not help.
function Get-BigPrograms {
    $big = @(Get-Process | Where-Object { $_.Id -ne $PID -and $_.ProcessName -ne 'explorer' } | Group-Object ProcessName |
        ForEach-Object { [pscustomobject]@{ Name = $_.Name; Bytes = ($_.Group | Measure-Object PrivateMemorySize64 -Sum).Sum; All = $_.Group } } |
        Where-Object { $_.Bytes -ge 300MB } | Sort-Object Bytes -Descending)
    $big | Where-Object { @($_.All | Where-Object { $_.MainWindowHandle -ne [IntPtr]::Zero }).Count } | Select-Object -First 3 | ForEach-Object { $_.Name }
}

# What to say when memory is short ($free GB there, $big the names to close); nothing when it is not.
function Get-MemoryNote($free, [string[]]$big) {
    # Two starts are known (2026-12-22): with 4 GB free the game froze for 30 s while loading and shut itself down,
    # with 13.7 GB free it worked. Nothing between was tried, so the line is just under the one that worked.
    if ($null -eq $free -or $free -ge 13) { return }
    "Only $free GB of memory is free: the game may freeze while loading or shut itself down. " +
        "Close programs you do not need first$(if ($big) { "; the biggest now: $($big -join ', ')" })."
}

# What scripts\play-foxhound.ps1 will make of the upscaling and the frame generation picked: `off`, why there will be
# no generated frames ('' when there can be); `say`, what the person should know before a start; `fetch`, whose
# files ('fsr', 'dlss') would change that.
function Get-Effect($c, $needs, $card) {
    if ($c.upscaling -eq 'own') { return @{ off = 'Off: needs FSR or DLSS'; say = ''; fetch = '' } }
    $wanted = [int]$c.frameGen -ge 2
    $kind = $c.upscaling -replace '-.*$'
    $maker = if ($kind -eq 'fsr') { 'AMD' } else { 'NVIDIA' }
    $without = "the game will use its own upscaling$(if ($wanted) { ', and frame generation will be off' })."
    if ($kind -eq 'dlss' -and $card -and $card.Maker -ne 'NVIDIA') { return @{ off = 'Off: needs an RTX card'; say = "DLSS needs an NVIDIA RTX card: $without"; fetch = '' } }
    $named = if ($kind -eq 'fsr') { 'VICTORY_FSR_DIR' } else { 'VICTORY_STREAMLINE_DIR' }
    $how = if ($needs[$kind].button) { ' Download gets what is missing.' } elseif (Test-Path "env:$named") { " $named names the folder they are looked for in." }
    if (-not $needs[$kind].there) { return @{ off = "Off: $maker's files are missing"; say = "$maker's files are missing: $without$how"; fetch = $kind } }
    if ($kind -eq 'dlss' -and -not $needs.dlss.whole) { return @{ off = ''; say = "Some of NVIDIA's files are missing: DLSS or its frame generation may not run.$how"; fetch = 'dlss' } }
    if ($kind -eq 'fsr' -and -not $needs.fsr.frames) {
        return @{ off = "Off: AMD's file is missing"; say = $(if ($wanted) { "AMD's frame generation file is missing: FSR will run without frame generation.$how" }); fetch = $(if ($wanted) { 'fsr' }) }
    }
    @{ off = ''; say = $(if ($kind -eq 'fsr' -and [int]$c.frameGen -gt 2) { "AMD's frame generation shows 2 frames for 1, not $($c.frameGen)." }); fetch = '' }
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
    # (Also when none is on: a line for mods in victory-settings.txt then takes no effect.)
    $o.Mods = @($c.mods) -join '|'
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

# When the menu's file was last written (0: there is none).
function Get-MenuTime { if ([IO.File]::Exists($menuFile)) { [IO.File]::GetLastWriteTimeUtc($menuFile).Ticks } else { 0 } }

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

# The mods there are: the folders in %LOCALAPPDATA%\victory\mods, by name (README, "Mods"). A linked folder is not
# one, as for scripts\play-foxhound.ps1.
$modsDir = Join-Path $stateDir 'mods'
function Get-Mods { @(Get-ChildItem -LiteralPath $modsDir -Directory -ErrorAction SilentlyContinue | Where-Object { -not $_.LinkType } | Sort-Object Name) }

$system = Get-System
$cards = @(Get-Cards)
$card = if ($cards.Count) { $cards[0] } else { $null }

# What was chosen last; without it, what suits the card.
$state = $null
if (Test-Path -LiteralPath $stateFile) { try { $state = Get-Content -LiteralPath $stateFile -Raw | ConvertFrom-Json } catch { } }
$choice = @{
    console = 'series-x'; rayTracing = $false; res = '1440'; fps = 1000; frameGen = 0; unifiedMemory = $false; mods = @()
    upscaling = if ($card -and $card.Maker -eq 'NVIDIA') { 'dlss-quality' } elseif ($card -and $card.Maker -eq 'AMD') { 'fsr-quality' } else { 'own' }
}
$gameDir = $null
if ($state) {
    foreach ($k in @($choice.Keys)) { if ($null -ne $state.$k) { $choice[$k] = $state.$k } }
    $gameDir = "$($state.gameDir)"
}
$lastDir = $gameDir   # (kept when it is not there now: its disk may be back next time)
$gameDir = Find-GameNear $lastDir
$needs = Get-Needs $gameDir $system $card
# An upscaler whose files are not there is not the first choice.
if (-not $state) {
    if ($choice.upscaling -like 'fsr-*' -and -not $needs.fsr.there) { $choice.upscaling = 'own' }
    if ($choice.upscaling -like 'dlss-*' -and -not $needs.dlss.there) { $choice.upscaling = 'own' }
}
$choice.frameGen = if ($choice.frameGen -is [bool]) { if ($choice.frameGen) { 2 } else { 0 } } else { [int]$choice.frameGen }
$menuRead = Get-MenuTime
Add-MenuChoices $choice
$modsOn = @($choice.mods | ForEach-Object { "$_" })   # (names; one whose folder is gone is kept, and left out of a start)

if ($Check) {
    $free = Get-FreeMemory
    "Install        : $(if ($installVersion) { "version $installVersion" } elseif ($isInstall) { 'not whole (no version.txt that reads)' } else { 'none (a git checkout)' })"
    "Windows        : $($system.Windows) $($system.Detail)"
    "Processor      : $($system.Processor) ($($system.Threads) threads)"
    "Memory         : $($system.MemoryGB) GB$(if ($null -ne $free) { ", $free GB free now" })"
    foreach ($c in $cards) { "Graphics card  : $($c.Name), $($c.MemoryGB) GB, $($c.Maker), driver $($c.Driver)" }
    if (-not $cards.Count) { 'Graphics card  : none found' }
    "Your copy      : $(if ($needs.game.state -eq 'ok') { 'found' } else { 'not found' })"
    "Program        : $($needs.program.state): $($needs.program.text)"
    "Direct3D       : $($needs.runtime.state): $($needs.runtime.text)"
    "AMD FSR files  : $($needs.fsr.state): $($needs.fsr.text)"
    "NVIDIA files   : $($needs.dlss.state): $($needs.dlss.text)"
    "Shader cache   : $($needs.cache.state): $($needs.cache.text) Pipeline list: $(if ($needs.cache.book) { 'there' } else { 'none yet' })."
    "Choices        : $(Get-ChoiceWord $choice), frame rate $($choice.fps)"
    $mods = @(Get-Mods)
    "Mods           : $(@($mods | Where-Object { $modsOn -contains $_.Name }).Count) on, $($mods.Count) there"
    $saved = Get-MenuSaved
    # (Names only: a switch's value can be a path.)
    "F1 menu saved  : $(if ($saved.Count) { @($saved.Keys) -join ', ' } else { 'nothing' })"
    # (Without the names of the programs that take the memory.)
    foreach ($a in @(Get-Advice $system $card) + (Get-MemoryNote $free) + (Get-Effect $choice $needs $card).say) { if ($a) { "Note           : $a" } }
    return
}

# --- The window -------------------------------------------------------------------------------------------------
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
# The window's own buttons, drop-downs and ticks: the ones Windows draws stay light on a dark window, and grey out
# in a colour no program can set. They are the usual controls with another OnPaint, so the keyboard and screen
# readers find what they know. (C# 5: what Windows PowerShell compiles.)
Add-Type -ReferencedAssemblies System.Windows.Forms, System.Drawing -TypeDefinition @'
using System; using System.Drawing; using System.Drawing.Drawing2D; using System.Runtime.InteropServices; using System.Windows.Forms;
namespace VictoryLauncher {
    public static class Look {
        [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
        [DllImport("user32.dll")] static extern IntPtr SendMessage(IntPtr window, int message, IntPtr w, IntPtr l);
        [DllImport("dwmapi.dll")] static extern int DwmSetWindowAttribute(IntPtr window, int what, ref int value, int size);
        [DllImport("uxtheme.dll", CharSet = CharSet.Unicode)] static extern int SetWindowTheme(IntPtr window, string app, string ids);
        public static Color Card, Field, Over, Line, Text, Off, Accent, AccentOver, OnAccent;
        public static float Scale = 1;
        public static bool Dark = true;
        // A dark title bar and dark scroll bars where this Windows has them (10 since 1809); nothing elsewhere.
        public static void DarkBar(Form f) {
            f.HandleCreated += delegate { int on = 1; if (Dark && DwmSetWindowAttribute(f.Handle, 20, ref on, 4) != 0) DwmSetWindowAttribute(f.Handle, 19, ref on, 4); };
        }
        public static void DarkScroll(Control c) { c.HandleCreated += delegate { if (Dark) SetWindowTheme(c.Handle, "DarkMode_Explorer", null); }; }
        public static void Pass(Control c, ref Message m) { if (c.Parent != null) SendMessage(c.Parent.Handle, m.Msg, m.WParam, m.LParam); }
        public static void Box(Graphics g, Rectangle r, Color fill, Color line, float width) {
            float half = width / 2, d = 8 * Scale;
            RectangleF b = new RectangleF(r.X + half, r.Y + half, r.Width - width, r.Height - width);
            g.SmoothingMode = SmoothingMode.AntiAlias;
            using (GraphicsPath p = new GraphicsPath()) using (Brush f = new SolidBrush(fill)) using (Pen l = new Pen(line, width)) {
                p.AddArc(b.X, b.Y, d, d, 180, 90); p.AddArc(b.Right - d, b.Y, d, d, 270, 90);
                p.AddArc(b.Right - d, b.Bottom - d, d, d, 0, 90); p.AddArc(b.X, b.Bottom - d, d, d, 90, 90); p.CloseFigure();
                g.FillPath(f, p); g.DrawPath(l, p);
            }
        }
        // The edge of a control: bright and twice as wide on the one the keyboard is on.
        public static void Frame(Graphics g, Control c, Rectangle r, Color fill, Color line) {
            g.Clear(c.Parent == null ? Card : c.Parent.BackColor);
            Box(g, r, fill, c.Focused ? Text : line, (c.Focused ? 2 : 1) * Scale);
        }
        public static void Strokes(Graphics g, Color ink, float width, params PointF[] points) {
            g.SmoothingMode = SmoothingMode.AntiAlias;
            using (Pen p = new Pen(ink, width)) { p.StartCap = LineCap.Round; p.EndCap = LineCap.Round; p.LineJoin = LineJoin.Round; g.DrawLines(p, points); }
        }
    }
    public class DarkButton : Button {
        const ControlStyles Own = ControlStyles.UserPaint | ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer | ControlStyles.ResizeRedraw;
        bool over, main;
        public DarkButton() { SetStyle(Own, true); }
        // The one button to press next.
        public bool Main { get { return main; } set { if (main != value) { main = value; Invalidate(); } } }
        protected override void OnMouseEnter(EventArgs e) { over = true; base.OnMouseEnter(e); Invalidate(); }
        protected override void OnMouseLeave(EventArgs e) { over = false; base.OnMouseLeave(e); Invalidate(); }
        protected override void OnPaint(PaintEventArgs e) {
            bool on = Enabled && main;
            Color fill = !Enabled ? Look.Card : on ? (over ? Look.AccentOver : Look.Accent) : over ? Look.Over : Look.Field;
            Look.Frame(e.Graphics, this, ClientRectangle, fill, on ? fill : Look.Line);
            TextRenderer.DrawText(e.Graphics, Text, Font, ClientRectangle, !Enabled ? Look.Off : on ? Look.OnAccent : Look.Text,
                TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter | TextFormatFlags.SingleLine | TextFormatFlags.NoPrefix);
        }
    }
    public class DarkTick : CheckBox {
        public DarkTick() { SetStyle(ControlStyles.UserPaint | ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer | ControlStyles.ResizeRedraw, true); }
        protected override void OnPaint(PaintEventArgs e) {
            float s = Look.Scale; int side = (int)Math.Round(18 * s), top = (Height - side) / 2;
            Look.Frame(e.Graphics, this, new Rectangle(0, top, side, side), Checked ? Look.Accent : Look.Field, Checked ? Look.Accent : Look.Line);
            if (Checked) Look.Strokes(e.Graphics, Look.OnAccent, 2 * s, new PointF(4.5f * s, top + 9 * s), new PointF(8 * s, top + 12.5f * s), new PointF(13.5f * s, top + 5.5f * s));
            int left = side + (int)Math.Round(8 * s);
            TextRenderer.DrawText(e.Graphics, Text, Font, new Rectangle(left, 0, Width - left, Height), Enabled ? Look.Text : Look.Off,
                TextFormatFlags.VerticalCenter | TextFormatFlags.SingleLine | TextFormatFlags.NoPrefix | TextFormatFlags.EndEllipsis | TextFormatFlags.NoPadding);
        }
    }
    public class DarkCombo : ComboBox {
        bool over;
        public DarkCombo() {
            SetStyle(ControlStyles.UserPaint | ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer | ControlStyles.ResizeRedraw, true);
            DropDownStyle = ComboBoxStyle.DropDownList; DrawMode = DrawMode.OwnerDrawFixed; MaxDropDownItems = 12;
        }
        const TextFormatFlags Line = TextFormatFlags.VerticalCenter | TextFormatFlags.SingleLine | TextFormatFlags.NoPrefix | TextFormatFlags.EndEllipsis;
        protected override void OnMouseEnter(EventArgs e) { over = true; base.OnMouseEnter(e); Invalidate(); }
        protected override void OnMouseLeave(EventArgs e) { over = false; base.OnMouseLeave(e); Invalidate(); }
        protected override void OnGotFocus(EventArgs e) { base.OnGotFocus(e); Invalidate(); }
        protected override void OnLostFocus(EventArgs e) { base.OnLostFocus(e); Invalidate(); }
        protected override void OnSelectedIndexChanged(EventArgs e) { base.OnSelectedIndexChanged(e); Invalidate(); }
        // The wheel scrolls the page; it changes the choice only while the list is open.
        protected override void WndProc(ref Message m) { if (m.Msg == 0x20A && !DroppedDown) Look.Pass(this, ref m); else base.WndProc(ref m); }
        protected override void OnPaint(PaintEventArgs e) {
            float s = Look.Scale; Color ink = Enabled ? Look.Text : Look.Off;
            Look.Frame(e.Graphics, this, ClientRectangle, !Enabled ? Look.Card : over ? Look.Over : Look.Field, Look.Line);
            int arrow = (int)Math.Round(26 * s), pad = (int)Math.Round(6 * s);
            if (SelectedIndex >= 0) TextRenderer.DrawText(e.Graphics, GetItemText(SelectedItem), Font, new Rectangle(pad, 0, Width - pad - arrow, Height), ink, Line);
            float x = Width - 15 * s, y = Height / 2f - 2 * s;
            Look.Strokes(e.Graphics, ink, 1.6f * s, new PointF(x - 4 * s, y), new PointF(x, y + 4 * s), new PointF(x + 4 * s, y));
        }
        protected override void OnDrawItem(DrawItemEventArgs e) {
            if (e.Index < 0) return;
            bool at = (e.State & DrawItemState.Selected) != 0;
            using (Brush b = new SolidBrush(at ? Look.Accent : Look.Field)) e.Graphics.FillRectangle(b, e.Bounds);
            Rectangle r = e.Bounds; r.Offset((int)Math.Round(4 * Look.Scale), 0);
            TextRenderer.DrawText(e.Graphics, GetItemText(Items[e.Index]), Font, r, at ? Look.OnAccent : Look.Text, Line);
        }
    }
    // A folder: what does not fit is left out of its middle, so that its end shows.
    public class PathLabel : Label {
        public bool IsPath;
        protected override void OnPaint(PaintEventArgs e) {
            if (!IsPath) { base.OnPaint(e); return; }
            TextRenderer.DrawText(e.Graphics, Text, Font, ClientRectangle, ForeColor, TextFormatFlags.PathEllipsis | TextFormatFlags.EndEllipsis | TextFormatFlags.NoPrefix);
        }
    }
    // The round mark before a line: a tick, an exclamation mark or a dash, so that it does not take the colour to tell.
    public class Mark : Control {
        string kind = "";
        public Mark() { SetStyle(ControlStyles.UserPaint | ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer | ControlStyles.ResizeRedraw, true); TabStop = false; }
        public string Kind { get { return kind; } set { if (kind != value) { kind = value; Invalidate(); } } }
        protected override void OnPaint(PaintEventArgs e) {
            float w = Math.Min(Width, Height) - 1; Graphics g = e.Graphics;
            g.Clear(Parent.BackColor); g.SmoothingMode = SmoothingMode.AntiAlias;
            if (kind == "off") { using (Pen p = new Pen(ForeColor, w / 12)) g.DrawEllipse(p, w / 12, w / 12, w * 5 / 6, w * 5 / 6); }
            else using (Brush b = new SolidBrush(ForeColor)) g.FillEllipse(b, 0, 0, w, w);
            if (kind == "ok") Look.Strokes(g, Parent.BackColor, w / 8, new PointF(w * .28f, w * .52f), new PointF(w * .44f, w * .68f), new PointF(w * .73f, w * .34f));
            else if (kind == "off") Look.Strokes(g, ForeColor, w / 10, new PointF(w * .33f, w * .5f), new PointF(w * .67f, w * .5f));
            else { Look.Strokes(g, Parent.BackColor, w / 8, new PointF(w * .5f, w * .25f), new PointF(w * .5f, w * .54f)); Look.Strokes(g, Parent.BackColor, w / 8, new PointF(w * .5f, w * .74f), new PointF(w * .5f, w * .75f)); }
        }
    }
}
'@
[void][VictoryLauncher.Look]::SetProcessDPIAware()
[Windows.Forms.Application]::EnableVisualStyles()
try { [Windows.Forms.Application]::SetCompatibleTextRenderingDefault($false) } catch { }   # (too late when a window was made before)

# Every place and size below is in pixels of a 100 % screen; Set-At and New-Font put them on this one.
$scale = & { $g = [Drawing.Graphics]::FromHwnd([IntPtr]::Zero); try { $g.DpiX / 96 } finally { $g.Dispose() } }
function S([double]$n) { [int][math]::Round($n * $scale) }
function Set-At($control, [double]$x, [double]$y, [double]$w, [double]$h) { $control.SetBounds((S $x), (S $y), (S $w), (S $h)) }
function New-Font([double]$size, [string]$style = 'Regular') { New-Object Drawing.Font('Segoe UI', [single]($size * $scale), [Drawing.FontStyle]$style, [Drawing.GraphicsUnit]::Pixel) }

$caption = 'Build Z3R0 launcher'
$font = New-Font 13
$small = New-Font 12
$bold = New-Font 13 'Bold'
$titleFont = New-Font 15 'Bold'
$look = [VictoryLauncher.Look]
$look::Scale = $scale
if ([Windows.Forms.SystemInformation]::HighContrast) {
    # The person's own colours, all of them.
    $c = [Drawing.SystemColors]
    $look::Dark = $false
    $back = $c::Window; $look::Card = $c::Window; $look::Field = $c::Window; $look::Over = $c::Window; $look::Line = $c::WindowText
    $look::Text = $c::WindowText; $look::Off = $c::GrayText; $look::Accent = $c::Highlight; $look::AccentOver = $c::Highlight; $look::OnAccent = $c::HighlightText
    $quiet = $green = $red = $amber = $c::WindowText
} else {
    # Text on a card has 4.5:1 or more, greyed text too.
    $rgb = { param([int]$n) [Drawing.Color]::FromArgb(255, $n -shr 16, ($n -shr 8) -band 255, $n -band 255) }
    $back = & $rgb 0x14171C; $look::Card = & $rgb 0x1E222A; $look::Field = & $rgb 0x2A303A; $look::Over = & $rgb 0x353D4A; $look::Line = & $rgb 0x69758A
    $look::Text = & $rgb 0xECEFF4; $look::Off = & $rgb 0x939CAA; $look::Accent = & $rgb 0x6CB2F7; $look::AccentOver = & $rgb 0x92C7FA; $look::OnAccent = & $rgb 0x0B1420
    $quiet = & $rgb 0xA9B2C0; $green = & $rgb 0x74D195; $red = & $rgb 0xFF8A80; $amber = & $rgb 0xF4BE5E
}
$ink = $look::Text

# The part of the screen a window can have: of the screen the window is on, or will open on (the pointer's).
function Get-Area { if ($form.Visible) { [Windows.Forms.Screen]::FromControl($form).WorkingArea } else { [Windows.Forms.Screen]::FromPoint([Windows.Forms.Cursor]::Position).WorkingArea } }
function New-Window([string]$title) {
    $f = New-Object Windows.Forms.Form
    $f.Text = $title; $f.Font = $font; $f.BackColor = $back; $f.ForeColor = $ink
    $f.AutoScaleMode = 'None'   # (Set-At scales)
    $look::DarkBar($f)
    $f
}
function New-Dialog([string]$title) {
    $f = New-Window $title
    $f.FormBorderStyle = 'FixedDialog'
    $f.MaximizeBox = $false; $f.MinimizeBox = $false; $f.ShowInTaskbar = $false
    $f.StartPosition = 'CenterParent'
    $f
}
function Add-Panel($parent, $colour) {
    $p = New-Object Windows.Forms.Panel
    $p.BackColor = $colour
    $parent.Controls.Add($p); $p
}
function Add-Label($parent, [string]$text, $face = $font, $colour = $ink) {
    $l = New-Object VictoryLauncher.PathLabel
    $l.UseMnemonic = $false   # (a & in a folder's name is a &)
    $l.Text = $text; $l.Font = $face; $l.ForeColor = $colour
    $parent.Controls.Add($l); $l
}
function Add-Button($parent, [string]$text, [string]$spoken) {
    $b = New-Object VictoryLauncher.DarkButton
    $b.Text = $text; $b.AccessibleName = if ($spoken) { $spoken } else { $text }
    $parent.Controls.Add($b); $b
}
# A drop-down whose entries are (word, text) pairs; .Tag holds the words in order.
function Add-Choice($parent, [string]$spoken, [object[]]$pairs, [string]$picked) {
    $c = New-Object VictoryLauncher.DarkCombo
    $c.ItemHeight = (S 28) - 6   # (Windows adds the 6; the height follows from it)
    $c.BackColor = $look::Field; $c.AccessibleName = $spoken
    $words = @()
    foreach ($p in $pairs) { $words += $p[0]; [void]$c.Items.Add($p[1]) }
    $c.Tag = $words
    $at = [Array]::IndexOf($words, $picked)
    $c.SelectedIndex = if ($at -ge 0) { $at } else { 0 }
    $parent.Controls.Add($c); $c
}
# (Visible reads as false until the window shows, so what was asked is kept in Tag for Set-Cards.)
function Show-If($control, [bool]$on) { $control.Visible = $on; $control.Tag = $on }
function Get-Picked($combo) { $combo.Tag[$combo.SelectedIndex] }
function Add-Tick($parent, [string]$text, [bool]$on) {
    $t = New-Object VictoryLauncher.DarkTick
    $t.Text = $text; $t.Checked = $on
    $t.UseMnemonic = $false; $t.AccessibleName = $text   # (a mod called map&HUD: no shortcut, and read out whole)
    $parent.Controls.Add($t); $t
}
# How high a label is when its text has $w to wrap in, and how wide it is on one line.
function Get-High($label, [double]$w) { if ($label.Text) { [math]::Ceiling($label.GetPreferredSize((New-Object Drawing.Size((S $w), 0))).Height / $scale) } else { 0 } }
function Get-Wide($label) { [math]::Ceiling($label.GetPreferredSize([Drawing.Size]::Empty).Width / $scale) }

$form = New-Window $(if ($isInstall) { "$caption $installVersion" } else { $caption })
$form.MaximizeBox = $false
$form.StartPosition = 'CenterScreen'
$tips = New-Object Windows.Forms.ToolTip
$tips.AutoPopDelay = 20000

# Three parts: the name and the small buttons on top, the cards, which scroll when there is no room for them, and
# at the bottom, always in sight, what stands in the way and the two large buttons.
$body = Add-Panel $form $back
$body.AutoScroll = $true
$look::DarkScroll($body)
$foot = Add-Panel $form $look::Card
$head = Add-Panel $form $back
$body.TabIndex = 0; $foot.TabIndex = 1; $head.TabIndex = 2
$sheet = Add-Panel $body $back   # (what the cards are on: it moves as the body scrolls)

$name = Add-Label $head 'Build Z3R0' (New-Font 22 'Bold')
$sub = Add-Label $head 'Runs your own copy of the title. This holds no game files.' $small $quiet
$settingsButton = Add-Button $head 'Settings'
$again = Add-Button $head 'Look again'
$logs = Add-Button $head 'Logs'
$help = Add-Button $head 'Help'
# A newer release (an install only, under those): what the update check found.
$update = New-Object Windows.Forms.LinkLabel
$update.TextAlign = 'MiddleRight'; $update.Visible = $false
$update.LinkColor = $look::Accent; $update.ActiveLinkColor = $look::AccentOver
$head.Controls.Add($update)
$checkNote = Add-Label $head '' $small $quiet
$checkNote.TextAlign = 'MiddleRight'; $checkNote.Visible = $false

# What a start needs
$needsCard = Add-Panel $sheet $look::Card
$needsTitle = Add-Label $needsCard 'What a start needs' $titleFont
$names = [ordered]@{
    game = 'Your copy of the title'; program = 'The program'; runtime = 'Direct3D runtime'
    fsr = 'AMD FSR files'; dlss = 'NVIDIA DLSS files'; cache = 'Shader cache'
}
$line = @{}
foreach ($k in $names.Keys) {
    $mark = New-Object VictoryLauncher.Mark
    $needsCard.Controls.Add($mark)
    $line[$k] = @{ mark = $mark; name = (Add-Label $needsCard $names[$k] $bold); word = (Add-Label $needsCard '' $small); text = (Add-Label $needsCard '' $small $quiet) }
    if ($k -eq 'game') { $browse = Add-Button $needsCard 'Browse...' 'Browse for your copy of the title' }
    $line[$k].button = Add-Button $needsCard ''
    Show-If $line[$k].button ($k -eq 'game')
}
$line.game.text.IsPath = $true
$line.game.button.Text = 'Search'
$line.game.button.AccessibleName = 'Search the disks for your copy of the title'
$tips.SetToolTip($browse, "Pick the folder that holds $exeName.")
$tips.SetToolTip($line.game.button, 'Looks through your disks for it (up to half a minute).')

# How to play, by what the player decides
$howCard = Add-Panel $sheet $look::Card
$howTitle = Add-Label $howCard 'How to play' $titleFont
$looksPart = Add-Label $howCard 'What it looks like' $small $quiet
$consoleLabel = Add-Label $howCard 'Console'
$console = Add-Choice $howCard 'Console' @(@('series-x', 'Series X (sharper)'), @('series-s', 'Series S (faster, softer)')) $choice.console
$resLabel = Add-Label $howCard 'Picture size'
$res = Add-Choice $howCard 'Picture size' @(@('1440', '2560x1440'), @('1080to1440', '1920x1080 scene, shown at 1440'), @('4k', '3840x2160')) $choice.res
$rayTracing = Add-Tick $howCard 'Ray tracing (slower outdoors)' ([bool]$choice.rayTracing)
$speedPart = Add-Label $howCard 'How smoothly it runs' $small $quiet
$upLabel = Add-Label $howCard 'Upscaling'
$upPairs = @(, @('own', "The title's own"))
foreach ($m in 'native', 'quality', 'balanced', 'performance') { $upPairs += , @("fsr-$m", "AMD FSR: $m") }
foreach ($m in 'dlaa', 'quality', 'balanced', 'performance') { $upPairs += , @("dlss-$m", "NVIDIA DLSS: $m") }
$up = Add-Choice $howCard 'Upscaling' $upPairs $choice.upscaling
$frameGenLabel = Add-Label $howCard 'Frame generation'
$frameGen = Add-Choice $howCard 'Frame generation' @(@('0', 'Off'), @('2', 'On: 2 frames shown for 1'), @('3', '3 for 1 (DLSS, RTX 50)'), @('4', '4 for 1 (DLSS, RTX 50)'), @('5', '5 for 1 (DLSS, RTX 50)'), @('6', '6 for 1 (DLSS, RTX 50)')) "$($choice.frameGen)"
$fpsLabel = Add-Label $howCard 'Frame rate'
$fpsPairs = @(@('1000', 'No limit'), @('30', '30 (the title''s own)'), @('60', '60'), @('120', '120'))
if ("$($choice.fps)" -notin '1000', '30', '60', '120') { $fpsPairs += , @("$($choice.fps)", "$($choice.fps)") }
$fps = Add-Choice $howCard 'Frame rate' $fpsPairs "$($choice.fps)"
$unified = Add-Tick $howCard 'Unified memory (new)' ([bool]$choice.unifiedMemory)
$modsLabel = Add-Label $howCard 'Mods'
$modsText = Add-Label $howCard ''
$modsText.AutoEllipsis = $true
$modsButton = Add-Button $howCard 'Choose...' 'Choose mods'
# (In the place of a drop-down that decides nothing now: what will happen, and why. The choice in it is kept.)
$resOff = Add-Label $howCard 'Only for Series X' $font $quiet
$frameGenOff = Add-Label $howCard '' $font $quiet
$menuNote = Add-Label $howCard '' $small $quiet
$forget = Add-Button $howCard 'Forget them' 'Forget what the F1 menu saved'
$tips.SetToolTip($console, 'Which console the title is shown. Series X draws 2560x1440; Series S draws 1280x720 inside and is faster.')
$tips.SetToolTip($res, 'Series X only.')
$tips.SetToolTip($up, "AMD FSR runs on any card (FSR 4 on a Radeon RX 9000, 7000 or 6000) and needs AMD's files.`r`nNVIDIA DLSS needs an RTX card and NVIDIA's files.")
$tips.SetToolTip($frameGen, "Shows generated frames between the drawn ones. Needs AMD FSR or NVIDIA DLSS as the upscaling.`r`nAMD's shows 2 for 1 whatever is picked; more than 2 is DLSS on an RTX 50.")
$tips.SetToolTip($rayTracing, "The title's own ray tracing: light indoors as it should be, much slower outdoors (README).")
$tips.SetToolTip($unified, "The title's graphics heap is read by the card in place, not copied.`r`nFaster on the PC this was tested on (32 ms a frame for 39); tested for minutes, not hours.")
$tips.SetToolTip($modsButton, 'Mods stand in for files of your copy while you play; your copy is not changed.')
$tips.SetToolTip($forget, 'Deletes victory-settings.txt, where the F1 menu saved them.')

# This PC
$pcCard = Add-Panel $sheet $look::Card
$pcTitle = Add-Label $pcCard 'This PC' $titleFont
$pcRows = foreach ($r in @(
    @('Windows', "$($system.Windows) $($system.Detail)"),
    @('Processor', "$($system.Processor) ($($system.Threads) threads)"),
    @('Memory', "$($system.MemoryGB) GB"),
    @('Graphics card', $(if ($card) { "$($card.Name), $($card.MemoryGB) GB (driver $($card.Driver))" } else { 'none found' }))
)) { , @((Add-Label $pcCard $r[0] $small $quiet), (Add-Label $pcCard $r[1] $small)) }
foreach ($r in $pcRows) { $r[1].AutoEllipsis = $true }
$memory = $pcRows[2][1]
$advice = Add-Label $pcCard (@(Get-Advice $system $card) -join "`r`n") $small $amber

# The bottom
$statusMark = New-Object VictoryLauncher.Mark
$foot.Controls.Add($statusMark)
$status = Add-Label $foot '' $titleFont
$details = Add-Label $foot '' $small
$preload = Add-Button $foot 'PRELOAD SHADERS'
$play = Add-Button $foot 'PLAY'
$preload.Font = $bold
$play.Font = $titleFont
$tips.SetToolTip($preload, "Translates every shader of your copy and makes the pipelines earlier sessions wrote down,`r`nso that the game does not do it while you play. The game is not started.")
$tips.SetToolTip($logs, 'Opens the folder with the log of every start.')
$tips.SetToolTip($help, 'Opens the README on GitHub.')
$tips.SetToolTip($again, 'Checks the files again.')
$tips.SetToolTip($settingsButton, "The in-game F1 menu's settings, and Auto settings (the program has to be there).")

# The three cards, $w wide in all; says how high they came out.
function Set-Cards([double]$w) {
    $wide = $w -ge 880   # two columns
    $right = if ($wide) { 370 } else { $w - 40 }
    $left = if ($wide) { $w - 56 - $right } else { $w - 40 }

    Set-At $needsTitle 16 12 ($left - 32) 22
    $y = 44
    foreach ($k in $names.Keys) {
        $l = $line[$k]
        $room = $left - 60 - $(if ($k -eq 'game') { 200 } elseif ($l.button.Tag) { 104 } else { 0 })
        Set-At $l.mark 16 ($y + 1) 18 18
        $n = Get-Wide $l.name
        Set-At $l.name 44 $y $n 19
        Set-At $l.word (44 + $n + 4) ($y + 1) 90 17
        $h = if ($l.text.IsPath) { 17 } else { Get-High $l.text $room }
        Set-At $l.text 44 ($y + 19) $room $h
        Set-At $l.button ($left - 104) ($y + 3) 88 28
        if ($k -eq 'game') { Set-At $browse ($left - 200) ($y + 3) 88 28 }
        $y += 19 + $h + 11
    }
    $needsHigh = $y + 5
    Set-At $needsCard 20 0 $left $needsHigh

    $field = $right - 156
    Set-At $howTitle 16 12 ($right - 32) 22
    $y = 42
    Set-At $looksPart 16 $y ($right - 32) 17; $y += 22
    foreach ($r in @($consoleLabel, $console, $null), @($resLabel, $res, $resOff)) { Set-Row $r $y $field; $y += 34 }
    Set-At $rayTracing 140 $y $field 24; $y += 34
    Set-At $speedPart 16 $y ($right - 32) 17; $y += 22
    foreach ($r in @($upLabel, $up, $null), @($frameGenLabel, $frameGen, $frameGenOff), @($fpsLabel, $fps, $null)) { Set-Row $r $y $field; $y += 34 }
    Set-At $unified 140 $y $field 24; $y += 34
    Set-At $modsLabel 16 ($y + 5) 122 19
    Set-At $modsText 140 ($y + 5) ($field - 96) 19
    Set-At $modsButton ($right - 104) $y 88 28; $y += 38
    $room = $right - 32 - $(if ($forget.Tag) { 104 } else { 0 })
    $h = [math]::Min((Get-High $menuNote $room), 50)
    Set-At $menuNote 16 $y $room $h
    Set-At $forget ($right - 104) $y 88 28
    $howHigh = $y + [math]::Max($h, $(if ($forget.Tag) { 28 } else { 0 })) + 14

    Set-At $pcTitle 16 12 ($left - 32) 22
    $y = 40
    foreach ($r in $pcRows) { Set-At $r[0] 16 $y 100 18; Set-At $r[1] 120 $y ($left - 136) 18; $y += 20 }
    $h = Get-High $advice ($left - 32)
    Set-At $advice 16 ($y + 4) ($left - 32) $h
    if ($h) { $y += $h + 4 }
    $pcHigh = $y + 12

    if ($wide) {
        Set-At $howCard (36 + $left) 0 $right ([math]::Max($howHigh, $needsHigh + 16 + $pcHigh))
        Set-At $pcCard 20 ($needsHigh + 16) $left ([math]::Max($pcHigh, $howHigh - $needsHigh - 16))
        $high = [math]::Max($howHigh, $needsHigh + 16 + $pcHigh)
    } else {
        Set-At $howCard 20 ($needsHigh + 16) $right $howHigh
        Set-At $pcCard 20 ($needsHigh + $howHigh + 32) $left $pcHigh
        $high = $needsHigh + $howHigh + $pcHigh + 32
    }
    $sheet.Size = New-Object Drawing.Size((S $w), (S ($high + 16)))   # (its place is the scroll bar's)
    $high + 16
}
# A line of the choices: its name, its drop-down and what stands there when that decides nothing.
function Set-Row($row, [double]$y, [double]$field) {
    Set-At $row[0] 16 ($y + 5) 122 19
    Set-At $row[1] 140 $y $field 28
    if ($row[2]) { Set-At $row[2] 140 ($y + 5) $field 19 }
}
# The bottom, $w wide: the buttons beside the text, or under it in a narrow window. Says how high.
function Set-Foot([double]$w) {
    $wide = $w -ge 760
    $room = $w - 70 - $(if ($wide) { 368 } else { 0 })
    Set-At $statusMark 20 16 22 22
    Set-At $status 50 16 $room 22
    $h = Get-High $details $room
    Set-At $details 50 40 $room $h
    $high = if ($wide) { [math]::Max(80, 40 + $h + 14) } else { 40 + $h + 12 + 48 + 16 }
    $y = if ($wide) { ($high - 48) / 2 } else { $high - 64 }
    Set-At $play ($w - 190) $y 170 48
    Set-At $preload ($w - 372) $y 170 48
    $high
}
# Lays the window out, first made high enough for everything unless its size was changed by hand; never higher
# than the screen (the cards scroll then), and never lower than it was, so that a note that goes does not move it.
function Set-Size {
    $need = (S (Set-Layout)) + $edge
    if ($form.Size -ne $script:fit -or $need -le $form.Height) { return }
    $area = Get-Area
    $form.Height = [math]::Min($need, $area.Height)
    if ($form.Visible -and $form.Bottom -gt $area.Bottom) { $form.Top = [math]::Max($area.Top, $area.Bottom - $form.Height) }
    $script:fit = $form.Size
    [void](Set-Layout)
}
# Puts everything where it goes in the window as it is now; says how high the window would have to be for all of it.
function Set-Layout {
    $w = $form.ClientSize.Width / $scale; $h = $form.ClientSize.Height / $scale
    foreach ($p in $form, $sheet, $needsCard, $howCard, $pcCard, $head, $foot) { $p.SuspendLayout() }
    Set-At $head 0 0 $w 72
    Set-At $name 18 8 180 32
    Set-At $sub 20 42 350 18
    $x = $w - 20
    foreach ($b in $help, $logs, $again, $settingsButton) { $x -= 84; Set-At $b $x 12 84 28; $x -= 8 }
    Set-At $update ($w - 220) 44 200 20
    Set-At $checkNote ($w - 220) 44 200 20
    $f = Set-Foot $w
    Set-At $foot 0 ($h - $f) $w $f
    $room = [math]::Max(0, $h - 72 - $f)
    Set-At $body 0 72 $w $room
    $cards = Set-Cards $w
    if ($cards -gt $room) { [void](Set-Cards ($w - [math]::Ceiling([Windows.Forms.SystemInformation]::VerticalScrollBarWidth / $scale))) }
    foreach ($p in $foot, $head, $pcCard, $howCard, $needsCard, $sheet, $form) { $p.ResumeLayout() }
    72 + $cards + $f
}

$work = $null       # the console window of the button pressed last, while it runs
$workName = ''

function Get-Choices {
    @{
        console = Get-Picked $console; res = Get-Picked $res; upscaling = Get-Picked $up; fps = [int](Get-Picked $fps)
        frameGen = [int](Get-Picked $frameGen); rayTracing = $rayTracing.Checked; unifiedMemory = $unified.Checked
        mods = @($script:modsOn)
    }
}

function Set-Picked($combo, [string]$word) {
    $at = [Array]::IndexOf($combo.Tag, $word)
    if ($at -lt 0) { $combo.Tag = @($combo.Tag) + $word; [void]$combo.Items.Add($word); $at = $combo.Items.Count - 1 }
    $combo.SelectedIndex = $at
}
# What the F1 menu saved since the window opened (a game was played from it) is what the window shows from
# then on: otherwise the next start would go with the window's older choices and take the menu's away.
# (With a map, only its lines: the rows the Settings page saved. Without one, only a file written since it was last
# read: an older one would undo what was picked here since.)
function Read-Menu($map) {
    $time = Get-MenuTime
    if (-not $map -and $time -eq $script:menuRead) { return }
    $script:menuRead = $time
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
        $s.gameDir = if ($script:gameDir) { "$script:gameDir" } else { "$lastDir" }
        $s | ConvertTo-Json | Set-Content -LiteralPath $stateFile -Encoding UTF8
    } catch { }
}

# The free memory, and the programs that take the most of it when it is short.
function Read-Memory {
    $script:free = Get-FreeMemory
    $script:memoryNote = Get-MemoryNote $script:free
    if ($script:memoryNote) { $script:memoryNote = Get-MemoryNote $script:free @(Get-BigPrograms) }
    $memory.Text = "$($system.MemoryGB) GB$(if ($null -ne $script:free) { ", $($script:free) GB free now" })"
    $memory.ForeColor = if ($script:memoryNote) { $amber } else { $ink }
}

# Every line of the window from what is there now.
function Update-Window {
    $script:needs = Get-Needs $script:gameDir $system $card
    $busy = $null -ne $script:work
    $c = Get-Choices
    $effect = Get-Effect $c $script:needs $card
    foreach ($k in $names.Keys) {
        $n = $script:needs[$k]; $l = $line[$k]
        # (Files the upscaling picked cannot do without are not optional.)
        $state = if ($effect.fetch -eq $k) { 'todo' } else { $n.state }
        $l.mark.Kind = switch ($state) { 'ok' { 'ok' } 'optional' { 'off' } default { 'warn' } }
        $l.word.Text = switch ($state) { 'ok' { 'Ready' } 'optional' { 'Optional' } 'todo' { if ($k -eq 'cache') { 'Not yet' } else { 'Missing' } } default { 'Missing' } }
        $l.mark.ForeColor = $l.word.ForeColor = switch ($state) { 'ok' { $green } 'missing' { $red } 'todo' { $amber } default { $quiet } }
        $l.text.Text = $n.text
        $l.name.AccessibleName = "$($names[$k]): $($l.word.Text). $($n.text)"
        $tips.SetToolTip($l.text, $n.text)
        if ($k -ne 'game') {
            Show-If $l.button ([bool]$n.button)
            if ($n.button) { $l.button.Text = $n.button; $l.button.AccessibleName = "$($n.button): $($names[$k])" }
        }
        $l.button.Enabled = -not $busy
    }
    $line.game.text.IsPath = [bool]$script:gameDir
    $browse.Enabled = -not $busy
    $res.Visible = $c.console -eq 'series-x'; $resOff.Visible = $c.console -ne 'series-x'
    $frameGen.Visible = -not $effect.off; $frameGenOff.Visible = [bool]$effect.off
    $frameGenOff.Text = $effect.off
    $mods = @(Get-Mods); $on = @($mods | Where-Object { $script:modsOn -contains $_.Name } | ForEach-Object { $_.Name })
    $modsText.Text = if ($on.Count -gt 1) { "$($on.Count) on" } elseif ($on.Count) { $on[0] } elseif ($mods.Count) { "None on ($($mods.Count) there)" } else { 'None' }
    $modsText.ForeColor = if ($on.Count) { $ink } else { $quiet }
    $tips.SetToolTip($modsText, $(if ($on.Count) { $on -join "`r`n" } else { $modsText.Text }))
    $modsButton.Enabled = -not $busy
    # The menu's switches this window has no control for stay in its file and are named here.
    $saved = Get-MenuSaved
    # (Mods set there by hand stay there too, for a start without this window: -Mods goes over them.)
    $others = @($saved.Keys | Where-Object { $menuOurs -notcontains $_ -and $_ -ne 'VICTORY_MODS' } | ForEach-Object { "$($_ -replace '^VICTORY_', '')=$($saved[$_])" })
    $menuNote.Text = if ($others.Count) { "Also saved by the in-game F1 menu: $($others -join ', ')" } else { 'The in-game F1 menu (F1 while playing) changes these too; this window opens with what it saved.' }
    $tips.SetToolTip($menuNote, $menuNote.Text)
    Show-If $forget ([bool]$others.Count)

    $ready = $script:needs.game.state -eq 'ok' -and $script:needs.program.state -eq 'ok' -and $script:needs.runtime.state -eq 'ok'
    $preload.Enabled = $ready -and -not $busy
    $play.Enabled = $ready -and -not $busy
    $settingsButton.Enabled = $script:needs.program.state -eq 'ok' -and -not $busy
    # The one button in colour: PLAY, or what has to be done before it can be pressed.
    $next = if ($ready) { $play } elseif ($script:needs.game.state -ne 'ok') { $browse } elseif ($script:needs.program.state -ne 'ok') { $line.program.button } else { $line.runtime.button }
    foreach ($b in $play, $browse, $line.program.button, $line.runtime.button) { $b.Main = $b -eq $next }
    Show-Status
}

# The bottom line: what stands in the way of a start, or what to know before one.
function Show-Status {
    $n = $script:needs
    $say = @(); $kind = 'warn'; $colour = $red
    $title = 'Not ready yet'
    if ($script:work) {
        $kind = 'off'; $colour = $quiet; $title = "$($script:workName): running in its own window"
        $say += 'This window waits until that one is closed.'
    }
    elseif ($n.game.state -ne 'ok') { $say += 'First, show where your copy of the title is: Browse, or Search to look for it.' }
    elseif ($isInstall -and -not ($n.program.state -eq 'ok' -and $n.runtime.state -eq 'ok')) { $say += 'The install is not whole: run Install-BuildZ3R0.cmd again to repair it (your settings stay).' }
    elseif ($n.program.state -ne 'ok') { $say += "Next, the program has to be built: $($n.program.button)." }
    elseif ($n.runtime.state -ne 'ok') { $say += "Next, Microsoft's Direct3D runtime: $($n.runtime.button)." }
    else {
        $c = Get-Choices
        $say = @($script:memoryNote, (Get-Effect $c $n $card).say | Where-Object { $_ })
        if ($say.Count) { $colour = $amber; $title = 'Ready, but read this first' } else { $kind = 'ok'; $colour = $green; $title = 'Ready to play' }
        if ($n.cache.state -ne 'ok') { $say += 'Preload the shaders first for a start without the worst stutter (some minutes).' }
        elseif ($n.cache.choices -ne (Get-ChoiceWord $c)) { $say += 'The shaders were preloaded for other choices: preload again for these.' }
        elseif (-not $n.cache.book) { $say += 'After your first session, preload once more: the pipelines a session writes down are made then.' }
        else { $say += 'The shaders are preloaded for these choices.' }
    }
    $statusMark.Kind = $kind; $statusMark.ForeColor = $status.ForeColor = $colour
    $status.Text = $title
    $details.Text = $say -join "`r`n"
    Set-Size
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
    try { Write-SettingsFile $menuFile $changed; $script:menuRead = Get-MenuTime }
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
    $f = New-Dialog "$caption`: settings"
    $panel = Add-Panel $f $back
    $panel.AutoScroll = $true
    $look::DarkScroll($panel)
    $script:settingsPage = @{ form = $f; rows = [ordered]@{}; start = @{}; owned = $owned; presets = $presets; quiet = $true }
    $intro = Add-Label $panel "What the in-game F1 menu sets, under the menu's own names, saved to victory-settings.txt and used at every start. $playDefault`: the start's own value." $small $quiet
    Set-At $intro 20 14 580 (Get-High $intro 580)
    $y = 56
    # The menu's lines by what they decide; one this list does not know goes with the last.
    $parts = [ordered]@{
        'Console and picture' = 'VICTORY_MENU_PRESET', 'VICTORY_MENU_CONSOLE', 'VICTORY_MENU_RT', 'VICTORY_MENU_RES', 'VICTORY_MENU_S_RES'
        'Upscaling and frame rate' = 'VICTORY_MENU_FSR', 'VICTORY_MENU_DLSS', 'VICTORY_DLSS_PRESET', 'VICTORY_MENU_FRAMEGEN', 'VICTORY_MENU_FPS'
        'Window and controls' = 'VICTORY_FULLSCREEN', 'VICTORY_VSYNC', 'VICTORY_PANEL', 'VICTORY_MOUSE_CAPTURE', 'VICTORY_IME_ENGLISH'
    }
    $known = @($parts.Values | ForEach-Object { $_ })
    $parts['For testing (leave these alone otherwise)'] = @($items | Where-Object { $known -cnotcontains $_.Var } | ForEach-Object { $_.Var })
    $inOrder = foreach ($part in $parts.Keys) { foreach ($var in $parts[$part]) { $items | Where-Object { $_.Var -ceq $var } | Select-Object *, @{ n = 'Part'; e = { $part } } } }
    $under = ''
    foreach ($it in $inOrder) {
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
        if ($it.Part -ne $under) {
            $under = $it.Part
            Set-At (Add-Label $panel $under $titleFont) 20 ($y + 4) 580 22
            $y += 34
        }
        $label = Add-Label $panel $it.Label
        Set-At $label 20 ($y + 5) 268 19
        $combo = Add-Choice $panel $it.Label $pairs $word
        Set-At $combo 292 $y 308 28
        $combo.Name = $it.Var
        Set-Picked $combo $word   # (a value the list does not have is shown as itself, as the menu does)
        if ($it.Var -eq 'VICTORY_MENU_S_RES') {
            $combo.Enabled = $false
            $tips.SetToolTip($label, "The launcher's start does not read it: on Series S the DLSS row sets the picture size.")
        }
        $combo.Add_SelectedIndexChanged({ Update-Page $this })
        $script:settingsPage.rows[$it.Var] = $combo
        $script:settingsPage.start[$it.Var] = Get-Picked $combo
        $y += 34
    }
    $script:settingsPage.quiet = $false
    Update-Page $null
    # (Not higher than the screen: Save is under the rows.)
    $high = [math]::Min($y + 8, [math]::Min(600, [math]::Floor((Get-Area).Height / $scale) - 110))
    Set-At $panel 0 0 640 $high
    $bottom = Add-Panel $f $look::Card
    Set-At $bottom 0 $high 640 60
    $f.ClientSize = $bottom.Size + (New-Object Drawing.Size(0, $bottom.Top))
    $autoButton = Add-Button $bottom 'Auto settings'
    $save = Add-Button $bottom 'Save'
    $cancel = Add-Button $bottom 'Cancel'
    Set-At $autoButton 20 14 130 32; Set-At $save 416 14 98 32; Set-At $cancel 522 14 98 32
    $save.Main = $true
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

# --- The Mods page ----------------------------------------------------------------------------------------------
# A tick for each mod folder. The mods that are on go to the start in the order of their names, and the last one that
# has a file is the one whose file the title gets.
$modsPage = $null   # the open page: its list, what it says without mods, and its rows

# What a mod holds, looked at as the program does (crates\victory-hle\src\modules\files.rs): all its files by their
# path in it, but for links and its about.txt; that one's first line; how many of the files your copy has too.
function Read-Mod($dir) {
    # (A set: in a hashtable a file called Count or Keys would hide those.)
    $m = @{ name = $dir.Name; files = New-Object Collections.Generic.HashSet[string] ([StringComparer]::OrdinalIgnoreCase); size = 0; about = ''; known = 0 }
    $todo = New-Object Collections.Stack
    $todo.Push($dir.FullName)
    while ($todo.Count) {
        foreach ($i in Get-ChildItem -LiteralPath $todo.Pop() -Force -ErrorAction SilentlyContinue) {
            # (LinkType opens the file: asked only where there can be a link.)
            if (($i.Attributes -band [IO.FileAttributes]::ReparsePoint) -and $i.LinkType -in 'Junction', 'SymbolicLink') { continue }
            if ($i.PSIsContainer) { $todo.Push($i.FullName); continue }
            $path = $i.FullName.Substring($dir.FullName.Length + 1)
            if ($path -eq 'about.txt') {
                try {
                    $r = New-Object IO.StreamReader $i.FullName
                    try { $b = New-Object char[] 200; $n = $r.ReadBlock($b, 0, 200) } finally { $r.Dispose() }
                    $m.about = ((New-Object string $b, 0, $n) -split '[\r\n]')[0].Trim()
                } catch { }
                continue
            }
            [void]$m.files.Add($path); $m.size += $i.Length
            if ($script:gameDir -and [IO.File]::Exists([IO.Path]::Combine($script:gameDir, $path))) { $m.known++ }
        }
    }
    $m
}
function Format-Size([double]$n) { if ($n -ge 1GB) { '{0:n1} GB' -f ($n / 1GB) } elseif ($n -ge 1MB) { '{0:n1} MB' -f ($n / 1MB) } else { '{0:n0} KB' -f [math]::Ceiling($n / 1KB) } }

# The rows, from the folders there are now; $on: the names ticked. Says how high they came out.
function Read-ModsPage($on) {
    $p = $script:modsPage
    foreach ($c in @($p.panel.Controls)) { if ($c -ne $p.empty) { $p.panel.Controls.Remove($c); $c.Dispose() } }
    $p.rows = @(foreach ($d in Get-Mods) {
        $m = Read-Mod $d
        $m.tick = Add-Tick $p.panel $m.name ($on -contains $m.name)
        $n = $m.files.Count
        $holds = if ($n) { "$n $(if ($n -eq 1) { 'file' } else { 'files' }), $(Format-Size $m.size)" } else { 'No files' }
        $m.say = Add-Label $p.panel "$holds$(if ($m.about) { " - $($m.about)" })" $small $quiet
        $m.note = Add-Label $p.panel '' $small $amber
        $m.tick.Add_CheckedChanged({ [void](Set-ModsPage) })
        $m
    })
    Show-If $p.empty (-not $p.rows.Count)
    Set-ModsPage
}

# Whose file the title gets, for every file of the mods that are on: the last one's.
function Get-Winners([object[]]$on) {
    $last = @{}
    foreach ($m in $on) { foreach ($f in $m.files) { $last[$f] = $m.name } }
    $last
}

# What to know about each mod with the ticks as they are, and every row in its place.
function Set-ModsPage {
    $p = $script:modsPage
    $on = @($p.rows | Where-Object { $_.tick.Checked })
    $last = Get-Winners $on
    $p.panel.SuspendLayout()
    $at = $p.panel.AutoScrollPosition.Y / $scale   # (places count from what is in sight)
    $y = 4
    foreach ($m in $p.rows) {
        $say = @()
        if ($m.files.Count -and $script:gameDir -and -not $m.known) { $say += "Your copy has none of its files. A mod's folder is laid out like the title's own." }
        if ($m.tick.Checked) {
            $lost = @{}
            foreach ($f in $m.files) { if ($last[$f] -ne $m.name) { $lost[$last[$f]]++ } }
            foreach ($o in $on | Where-Object { $lost[$_.name] }) {
                $n = $lost[$o.name]
                $say += "$n of its files $(if ($n -eq 1) { 'is' } else { 'are' }) also in $($o.name), which comes later: the title gets that one's."
            }
        }
        $m.note.Text = $say -join "`r`n"
        $m.tick.AccessibleDescription = "$($m.say.Text) $($m.note.Text)".Trim()
        Set-At $m.tick 20 ($at + $y) 580 24
        $h = Get-High $m.say 552
        Set-At $m.say 46 ($at + $y + 24) 552 $h
        $y += 24 + $h
        $h = Get-High $m.note 552
        Set-At $m.note 46 ($at + $y + 2) 552 $h
        $y += $h + 14
    }
    $p.panel.ResumeLayout()
    $y
}

function Show-Mods([string]$picture) {
    $f = New-Dialog "$caption`: mods"
    $top = Add-Panel $f $back
    $panel = Add-Panel $f $back
    $panel.AutoScroll = $true
    $look::DarkScroll($panel)
    $intro = Add-Label $top "A mod is a folder of files that stand in for the title's own while you play. Your copy is not changed, and without the tick everything is as before. Mods are other people's files: take them from people you trust." $small $quiet
    $introHigh = Get-High $intro 600
    Set-At $intro 20 14 600 $introHigh
    $empty = Add-Label $panel "There are no mods yet.`r`n`r`n1.  Press Open the folder.`r`n2.  Put the mod's folder in it (if it is a zip, unpack it first).`r`n3.  Press Look again."
    Set-At $empty 20 8 580 (Get-High $empty 580)
    $script:modsPage = @{ panel = $panel; empty = $empty; rows = @() }
    $listHigh = Read-ModsPage $script:modsOn
    # (As high as the mods there are now, within the screen; Look again does not change it.)
    $topHigh = 14 + $introHigh + 10
    $high = [math]::Min([math]::Max($listHigh, 190), [math]::Min(420, [math]::Floor((Get-Area).Height / $scale) - 110 - $topHigh))
    Set-At $top 0 0 640 $topHigh
    Set-At $panel 0 $topHigh 640 $high
    $bottom = Add-Panel $f $look::Card
    Set-At $bottom 0 ($topHigh + $high) 640 60
    $f.ClientSize = $bottom.Size + (New-Object Drawing.Size(0, $bottom.Top))
    $folder = Add-Button $bottom 'Open the folder' 'Open the folder of the mods'
    $lookAgain = Add-Button $bottom 'Look again'
    $save = Add-Button $bottom 'Save'
    $cancel = Add-Button $bottom 'Cancel'
    Set-At $folder 20 14 130 32; Set-At $lookAgain 158 14 98 32; Set-At $save 416 14 98 32; Set-At $cancel 522 14 98 32
    $save.Main = $true
    $save.DialogResult = 'OK'; $cancel.DialogResult = 'Cancel'
    $f.CancelButton = $cancel
    $folder.Add_Click({
        try { New-Item -ItemType Directory -Force $modsDir | Out-Null; Start-Process explorer.exe -ArgumentList ('"{0}"' -f $modsDir) }
        catch { [void][Windows.Forms.MessageBox]::Show("The folder could not be opened: $($_.Exception.Message)", $caption) }
    })
    $lookAgain.Add_Click({ [void](Read-ModsPage @($script:modsPage.rows | Where-Object { $_.tick.Checked } | ForEach-Object { $_.name })) })
    if ($picture) { Save-Picture $f $picture; $script:modsPage = $null; return }
    if ($f.ShowDialog($form) -eq 'OK') {
        $script:modsOn = @($script:modsPage.rows | Where-Object { $_.tick.Checked } | ForEach-Object { $_.name })
        Save-State
    }
    $f.Dispose()
    $script:modsPage = $null
    Update-Window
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
    $d = New-Dialog "$caption`: version $($a.version)"
    $d.ClientSize = New-Object Drawing.Size((S 580), (S 380))
    $say = "Build Z3R0 $($a.version) is out; this is $installVersion. The update keeps your settings, saves and shader caches; this window closes and opens again when it is done."
    if ($script:work) { $say += " First let $($script:workName) end." }
    Set-At (Add-Label $d $say) 20 14 540 56
    $t = New-Object Windows.Forms.TextBox
    $t.Multiline = $true; $t.ReadOnly = $true; $t.ScrollBars = 'Vertical'; $t.BorderStyle = 'FixedSingle'
    $t.BackColor = $look::Card; $t.ForeColor = $ink; $t.AccessibleName = 'Release notes'
    $look::DarkScroll($t)
    $t.Text = if ("$($a.notes)".Trim()) { "$($a.notes)" -replace "`r?`n", "`r`n" } else { '(This release has no notes.)' }
    $d.Controls.Add($t)
    Set-At $t 20 78 540 236
    $now = Add-Button $d 'Update now'
    $not = Add-Button $d 'Not now'
    Set-At $now 342 332 110 32; Set-At $not 460 332 100 32
    $now.Main = $true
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
    $status.Text = 'Looking through your disks ...'; $details.Text = 'Half a minute at most.'; $form.Refresh()
    $form.Enabled = $false
    $found = $null
    try { $found = Find-GameOnDisks } finally { $form.Enabled = $true; $form.UseWaitCursor = $false }
    if ($found) { $script:gameDir = $found; Save-State }
    Update-Window
    if (-not $found) { [void][Windows.Forms.MessageBox]::Show("No $exeName was found four folders deep on your disks. Use Browse to show where it is.", $caption) }
})
foreach ($k in 'program', 'runtime', 'fsr', 'dlss') {
    $line[$k].button.Name = $k
    $line[$k].button.Add_Click({
        $n = $script:needs[$this.Name]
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
$again.Add_Click({
    if (-not $script:gameDir) { $script:gameDir = Find-GameNear $lastDir }
    Read-Memory; Read-Menu; Update-Window
})
$settingsButton.Add_Click({ Show-Settings })
$modsButton.Add_Click({ Show-Mods })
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
        Read-Memory; Update-Window
    }
    # The free memory, every five seconds; not beside a game or a build, nor for a window nobody sees.
    if (-not $script:work -and (++$script:ticks % 5) -eq 0 -and $form.WindowState -ne 'Minimized') {
        $before = $script:memoryNote
        Read-Memory
        if ($script:memoryNote -ne $before) { Show-Status }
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
$ticks = 0
$form.Add_FormClosing({ if (-not $Picture) { Save-State } })

$area = Get-Area
$form.MinimumSize = New-Object Drawing.Size([math]::Min((S 620), $area.Width), [math]::Min((S 420), $area.Height))
$form.Size = New-Object Drawing.Size([math]::Min((S 936), $area.Width), $form.MinimumSize.Height)
$edge = $form.Height - $form.ClientSize.Height
$fit = $form.Size   # (as it was made last: Set-Size)
Read-Memory
Update-Window   # (makes it as high as it has to be)
$form.Add_Resize({ if ($form.WindowState -ne 'Minimized') { [void](Set-Layout) } })
$form.ActiveControl = @($play, $browse, $line.program.button, $line.runtime.button | Where-Object { $_.Main })[0]
if ($Picture) {
    if ($Offer) { Show-Offer ($Offer | ConvertFrom-Json) }
    switch ($Page) {
        'settings' { Show-Settings $Picture }
        'mods' { Show-Mods $Picture }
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
} finally { if ($launcherLock) { $launcherLock.Dispose() } }
