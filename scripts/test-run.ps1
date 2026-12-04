# One unattended test run (or one preload) of this tree's build, for measuring: the title is started
# through play-foxhound.ps1, its first screen is passed with the layer's own scripted keys, pictures
# of the game window are taken at the seconds asked for, and the title is ended after -Seconds.
#
#   .\scripts\test-run.ps1 -Name rt-off-1
#   .\scripts\test-run.ps1 -Name hwrt-1 -Switches 'VICTORY_HW_RT=1;VICTORY_AMBIENT=0' -Shots '150,200'
#   .\scripts\test-run.ps1 -Name warm -Precache          (fill the shader and pipeline caches only)
#
# What it writes goes to -Out (target\test-runs, which git ignores): <Name>.done ("exit=... seconds=...
# log=<the run's log>"), <Name>.log for a preload, and <Name>-<s>.png pictures. The pictures show the
# title: keep them on this PC, never commit or post them.
#
# Things learnt the hard way (README, "Test runs that repeat"):
# - It plays a test save (-DataDir, default data-test), never your own (data). The title saves on its
#   own about 330 s in: a longer run moves the test save on, and the next start shows another scene.
#   Keep a copy of the test save beside it and copy it back after such a run.
# - The first start on a new save folder or a new cache folder sits about 50 s before the first screen,
#   so the scripted keys miss it: make one throwaway run first.
# - The F1 menu's saved choices (victory-settings.txt in the tree) apply over every start, this one
#   included: set that file aside while measuring.
# - Use a cache folder of this tree's own (-CacheDir): a build with another shader translator must not
#   share one.
param(
    [Parameter(Mandatory)][string]$Name,
    [ValidateSet('series-x', 'series-x-rt', 'series-s', 'series-s-rt')][string]$Profile = 'series-x',
    # Extra switches, 'A=1;B=0' (passed on through play-foxhound.ps1's -More).
    [string]$Switches = '',
    # Seconds from the start until the title is ended.
    [int]$Seconds = 325,
    # Pictures of the game window (and nothing else) at these seconds after the start: '150,200'.
    [string]$Shots = '',
    # The pictures at full size (else half size): for small faults such as single bright specks.
    [switch]$FullShots,
    # The scripted key presses that pass the title's first screen (seconds after input starts).
    [string]$Keys = '10:Enter,15:Enter,20:Enter',
    # release, or diag: the diagnostics build (slower; it names what it copies, and with
    # VICTORY_D3D12_DRED=faults a lost card's report names the allocation it faulted in).
    [ValidateSet('release', 'diag')][string]$Build = 'release',
    # The cache folder, under %LOCALAPPDATA%\victory.
    [string]$CacheDir = 'cache-test',
    # The save folder, under %LOCALAPPDATA%\victory.
    [string]$DataDir = 'data-test',
    [string]$Out = '',
    # A preload instead of a run: the title is not started.
    [switch]$Precache
)
$ErrorActionPreference = 'Continue'
$repo = Split-Path $PSScriptRoot -Parent
if (-not $Out) { $Out = Join-Path $repo 'target\test-runs' }
New-Item -ItemType Directory -Force -Path $Out | Out-Null
$state = Join-Path $env:LOCALAPPDATA 'victory'
$done = Join-Path $Out "$Name.done"
Remove-Item -LiteralPath $done -Force -ErrorAction SilentlyContinue
function Write-Done([string]$text) { $text | Set-Content -LiteralPath $done; Write-Host $text }

if ($DataDir -eq 'data') { Write-Done 'exit=96 seconds=0 (refused: data is your own save; test runs use a test save)'; return }
$mine = { Get-Process victory -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$repo*" } }
if (-not $Precache -and (& $mine)) { Write-Done 'exit=95 seconds=0 (this tree''s build is running already)'; return }

$j = Get-Content -LiteralPath (Join-Path $state 'launcher.json') -Raw | ConvertFrom-Json
$launcher = Get-Content -LiteralPath (Join-Path $repo 'scripts\launcher.ps1') -Raw
if ($launcher -notmatch "\`$exeName\s*=\s*'([^']+)'") { Write-Done 'exit=97 seconds=0 (no exe name in launcher.ps1)'; return }
$exe = Join-Path $j.gameDir $Matches[1]

$env:VICTORY_CACHE_DIR = Join-Path $state $CacheDir
$env:VICTORY_DATA_DIR = Join-Path $state $DataDir

$more = @{}
foreach ($kv in ($Switches -split ';')) { if ($kv -match '^\s*(VICTORY_[A-Z0-9_]+)\s*=(.*)$') { $more[$Matches[1]] = $Matches[2].Trim() } }
$play = Join-Path $repo 'scripts\play-foxhound.ps1'
$sw = [Diagnostics.Stopwatch]::StartNew()

if ($Precache) {
    & $play -Exe $exe -Build $Build -Profile $Profile -Res 1440 -Dlss off -Fps 1000 -More $more -Precache *>&1 |
        Out-File -FilePath (Join-Path $Out "$Name.log") -Encoding utf8
    Write-Done "exit=$LASTEXITCODE seconds=$([int]$sw.Elapsed.TotalSeconds)"
    return
}

# The title's first screen waits for a button: the layer's own scripted keys press it (they need no focus).
$more['VICTORY_KEYS'] = $Keys
$logs = Join-Path $state 'logs'
$began = Get-Date

# Beside the run: pictures of the game window at the seconds asked for, then the title ended.
$side = Start-Job -ArgumentList $repo, $Seconds, $Shots, $Out, $Name, [bool]$FullShots -ScriptBlock {
    param($repo, $seconds, $shots, $out, $name, $full)
    Add-Type -AssemblyName System.Drawing
    Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class TestRunWindow {
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr hwnd, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr hwnd, out RECT r);
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
}
'@
    function Get-Title { Get-Process victory -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$repo*" } }
    $t0 = Get-Date
    $at = @($shots -split ',' | Where-Object { $_ -match '^\d+$' } | ForEach-Object { [int]$_ } | Sort-Object)
    foreach ($s in $at) {
        $wait = $s - ((Get-Date) - $t0).TotalSeconds
        if ($wait -gt 0) { Start-Sleep -Seconds ([int]$wait) }
        $p = Get-Title | Where-Object { $_.MainWindowHandle -ne 0 } | Select-Object -First 1
        if (-not $p) { continue }
        $r = New-Object TestRunWindow+RECT
        [void][TestRunWindow]::GetClientRect($p.MainWindowHandle, [ref]$r)
        $w = $r.Right - $r.Left; $h = $r.Bottom - $r.Top
        if ($w -le 0 -or $h -le 0) { continue }
        $bmp = New-Object Drawing.Bitmap $w, $h
        $g = [Drawing.Graphics]::FromImage($bmp)
        $dc = $g.GetHdc()
        # 1: the client area only; 2: what the window draws itself, also when it is covered.
        [void][TestRunWindow]::PrintWindow($p.MainWindowHandle, $dc, 3)
        $g.ReleaseHdc($dc); $g.Dispose()
        # Half size: enough to see whether the picture is right (-FullShots: as drawn).
        $small = if ($full) { New-Object Drawing.Bitmap $bmp } else { New-Object Drawing.Bitmap $bmp, ([int]($w / 2)), ([int]($h / 2)) }
        $small.Save((Join-Path $out "$name-$s.png"), [Drawing.Imaging.ImageFormat]::Png)
        $small.Dispose(); $bmp.Dispose()
    }
    $wait = $seconds - ((Get-Date) - $t0).TotalSeconds
    if ($wait -gt 0) { Start-Sleep -Seconds ([int]$wait) }
    # Ended at once. (A WM_CLOSE from outside closes the window and leaves the title running, sound and
    # all: the layer ends the title only on the user's own close, SC_CLOSE.)
    Get-Title | Stop-Process -Force -ErrorAction SilentlyContinue
}

& $play -Exe $exe -Build $Build -Profile $Profile -Res 1440 -Dlss off -Fps 1000 -More $more *>&1 | Out-Null
$code = $LASTEXITCODE
Stop-Job $side -ErrorAction SilentlyContinue; Remove-Job $side -Force -ErrorAction SilentlyContinue
$log = Get-ChildItem -LiteralPath $logs -Filter 'foxhound-*.log' | Where-Object { $_.LastWriteTime -ge $began } |
    Sort-Object LastWriteTime -Descending | Select-Object -First 1
Write-Done "exit=$code seconds=$([int]$sw.Elapsed.TotalSeconds) log=$($log.FullName)"
