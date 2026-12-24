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
# It never touches a game it did not start (the user plays from this same tree): it refuses to start while any
# game runs (exit=95), ends and pictures only its own game (scripts\own-game.ps1), and if another game appears
# while it runs it ends its own at once (exit=94). It never builds: a missing build is refused (exit=93).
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
# An old record that can't be cleared would read as this run's: nothing is started, and the exit code says why.
Remove-Item -LiteralPath $done -Force -ErrorAction SilentlyContinue
if (Test-Path -LiteralPath $done) { Write-Host "could not clear the old record ${done}: nothing started"; exit 97 }
# Written whole beside it, then renamed into place: a record is there complete, or not at all. One that can't be put
# in place leaves no part copy behind and ends the run with exit code 97.
function Write-Done([string]$text) {
    Write-Host $text
    try { $text | Set-Content -LiteralPath "$done.tmp" -ErrorAction Stop; Move-Item -LiteralPath "$done.tmp" -Destination $done -Force -ErrorAction Stop }
    catch { Remove-Item -LiteralPath "$done.tmp" -Force -ErrorAction SilentlyContinue; Write-Host "no record written: $($_.Exception.Message)"; exit 97 }
}

# The checks below need it: a run that can't load it starts nothing.
$own = Join-Path $PSScriptRoot 'own-game.ps1'
try { . $own } catch { Write-Done "exit=97 seconds=0 (could not load $own`: $($_.Exception.Message))"; return }

# Your own save is never a test's: neither the save folder nor the cache folder may be it, hold it or lie inside it, as
# the file system finds them ('.\data', 'data\' and a junction to or into it count), nor hold a link (a junction inside
# could lead the title's writes there), and no switch may move them past -DataDir and -CacheDir. Any check that can't
# give a plain answer refuses.
$more = @{}
foreach ($kv in ($Switches -split ';')) { if ($kv -match '^\s*(VICTORY_[A-Z0-9_]+)\s*=(.*)$') { $more[$Matches[1]] = $Matches[2].Trim() } }
$ownSave = 'exit=96 seconds=0 (refused: the save or cache folder is, holds or lies in your own save, or holds a link; test runs use plain test folders)'
try { $dataPath = [IO.Path]::GetFullPath((Join-Path $state $DataDir)).TrimEnd('\') } catch { Write-Done $ownSave; return }
$cachePath = Join-Path $state $CacheDir
$refuse = try {
    (Test-UserSave $dataPath $state) -ne $false -or (Test-UserSave $cachePath $state) -ne $false -or
    [bool](Find-Link $dataPath) -or [bool](Find-Link $cachePath) -or @($more.Keys -match '^VICTORY_(DATA|CACHE)_DIR$').Count
} catch { $true }
if ($refuse) { Write-Done $ownSave; return }
# A preload too: never beside a game, never a build.
$busy = 'exit=95 seconds=0 (a game is running already)'
if (Get-Process victory -ErrorAction SilentlyContinue) { Write-Done $busy; return }
$built = Join-Path $repo "target\$Build\victory.exe"
if (-not (Test-Path -LiteralPath $built)) { Write-Done "exit=93 seconds=0 (build it first: $built is missing)"; return }

$j = Get-Content -LiteralPath (Join-Path $state 'launcher.json') -Raw | ConvertFrom-Json
$launcher = Get-Content -LiteralPath (Join-Path $repo 'scripts\launcher.ps1') -Raw
if ($launcher -notmatch "\`$exeName\s*=\s*'([^']+)'") { Write-Done 'exit=97 seconds=0 (no exe name in launcher.ps1)'; return }
$exe = Join-Path $j.gameDir $Matches[1]

$env:VICTORY_CACHE_DIR = $cachePath
$env:VICTORY_DATA_DIR = $dataPath
# Also handed on as switches: the launcher applies the F1 menu's saved choices over the environment, and switches last.
$more['VICTORY_CACHE_DIR'] = $env:VICTORY_CACHE_DIR
$more['VICTORY_DATA_DIR'] = $dataPath

$play = Join-Path $repo 'scripts\play-foxhound.ps1'
$sw = [Diagnostics.Stopwatch]::StartNew()

if ($Precache) {
    # shortcut: a game started during a preload is not given way to (the preload starts no title and ends nothing;
    # no batch uses it). Give it the run's watcher if a batch ever does.
    if (Get-Process victory -ErrorAction SilentlyContinue) { Write-Done $busy; return }
    & $play -Exe $exe -Build $Build -Profile $Profile -Res 1440 -Dlss off -Fps 1000 -More $more -Precache *>&1 |
        Out-File -FilePath (Join-Path $Out "$Name.log") -Encoding utf8
    Write-Done "exit=$LASTEXITCODE seconds=$([int]$sw.Elapsed.TotalSeconds)"
    return
}

# The title's first screen waits for a button: the layer's own scripted keys press it (they need no focus).
$more['VICTORY_KEYS'] = $Keys
try { $born = Get-OwnerBorn $PID } catch { Write-Done "exit=97 seconds=0 (no process identity: $($_.Exception.Message))"; return }
$foreign = Join-Path $Out "$Name.foreign"
$logPath = Join-Path $Out "$Name.logpath"
foreach ($f in $foreign, $logPath) {
    Remove-Item -LiteralPath $f -Force -ErrorAction SilentlyContinue
    if (Test-Path -LiteralPath $f) { Write-Done "exit=97 seconds=0 (could not clear $f)"; return }
}

# Beside the run, two jobs. The watcher ends this run's game after -Seconds, or at once when a game this run did
# not start shows up (the user may start playing: the test gives way and writes <Name>.foreign). It polls a cheap
# process list every 2 s and asks who owns what only when it must.
$watch = Start-Job -ArgumentList $own, $PID, $born, $Seconds, $foreign -ScriptBlock {
    param($own, $owner, $born, $seconds, $foreign)
    $mine = $null
    try {
        . $own
        # Every game, each with its start time read as it is listed: one that ends before the watch closes keeps it.
        function Get-Games {
            @(Get-Process victory -ErrorAction SilentlyContinue | ForEach-Object {
                Add-Member -InputObject $_ -NotePropertyName Began -NotePropertyValue $(try { $_.StartTime } catch { $null }) -Force -PassThru })
        }
        # Said once it can work: test-run.ps1 starts the title only after this.
        'ready'
        $t0 = Get-Date
        $other = $false
        while ($true) {
            $over = ((Get-Date) - $t0).TotalSeconds -ge $seconds
            $all = Get-Games
            $seen = @($all | Where-Object { -not $mine -or $_.Id -ne $mine.Id })
            if (-not $mine -and ($seen.Count -or $over -or $other)) {
                # A failed lookup decides nothing: tried again at the next poll.
                try { $mine = Get-OwnGame $owner $born | Select-Object -First 1; $looked = $true } catch { $looked = $false }
                # Only games still there count: one listed above that has gone since (maybe this run's own, ended
                # before the lookup could find it) proves nothing.
                if ($looked) { $seen = @($seen | Where-Object { (-not $mine -or $_.Id -ne $mine.Id) -and (Get-Process -Id $_.Id -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -eq 'victory' }) }) }
            } else { $looked = [bool]$mine }
            # Asked after the list above: if this run's game is still running now, every game in that list ran beside it.
            if ($mine -and $mine.HasExited) {
                # This run's game has ended (by itself, or here): the watch closes at that end. Another game counts
                # only if it began before it, whether listed above (it may have ended since, with ours) or running now
                # (a start time that can't be read counts); one begun after is the batch's to find before its next start.
                $end = $mine.ExitTime
                $before = @(@($all) + @(Get-Games) | Where-Object { $_.Id -ne $mine.Id -and (-not $_.Began -or $_.Began -lt $end) })
                if (-not $other -and $before.Count) {
                    'foreign'
                    try { "a game this run did not start: $(@($before.Id | Sort-Object -Unique) -join ',')" | Set-Content -LiteralPath $foreign -ErrorAction Stop } catch { }
                }
                'closed'
                break
            }
            if (-not $other -and $looked -and $seen.Count) {
                # Said first (the job's output, which test-run.ps1 reads), then this run's game ended, then the note: a
                # note that can't be written neither holds the game up nor hides that the test gave way.
                $other = $true
                'foreign'
                if ($mine) { $mine | Stop-Process -Force -ErrorAction SilentlyContinue }
                try { "a game this run did not start: $($seen.Id -join ',')" | Set-Content -LiteralPath $foreign -ErrorAction Stop } catch { }
            }
            # Ended at once, this run's game only, then the watch closes as above. (A WM_CLOSE from outside closes the
            # window and leaves the title running, sound and all: the layer ends the title only on the user's own
            # close, SC_CLOSE.) Not found yet: looked for again every poll, past -Seconds too, until test-run.ps1 ends
            # this job.
            if (($other -or $over) -and $mine) { $mine | Stop-Process -Force -ErrorAction SilentlyContinue; [void]$mine.WaitForExit(10000); continue }
            Start-Sleep -Seconds 2
        }
    } catch {
        'failed'
    } finally {
        # However the watch ends, this run's game does not outlive it.
        if ($mine -and -not $mine.HasExited) { $mine | Stop-Process -Force -ErrorAction SilentlyContinue }
    }
}

# The pictures, in their own job: a picture of a window that has stopped answering can wait a long time, and the
# watcher must not wait with it.
# (([bool]$FullShots) in brackets: bare, an argument list takes it as the text '[bool]...', always true.)
$side = Start-Job -ArgumentList $own, $PID, $born, $Shots, $Out, $Name, ([bool]$FullShots) -ScriptBlock {
    param($own, $owner, $born, $shots, $out, $name, $full)
    . $own
    Add-Type -AssemblyName System.Drawing
    Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class TestRunWindow {
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr hwnd, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr hwnd, out RECT r);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
}
'@
    function Get-WindowPid($hwnd) { $held = [uint32]0; [void][TestRunWindow]::GetWindowThreadProcessId($hwnd, [ref]$held); $held }
    $t0 = Get-Date
    $at = @($shots -split ',' | Where-Object { $_ -match '^\d+$' } | ForEach-Object { [int]$_ } | Sort-Object)
    foreach ($s in $at) {
        $wait = $s - ((Get-Date) - $t0).TotalSeconds
        if ($wait -gt 0) { Start-Sleep -Seconds ([int]$wait) }
        $p = try { Get-OwnGame $owner $born | Where-Object { $_.MainWindowHandle -ne 0 } | Select-Object -First 1 } catch { $null }
        if (-not $p) { continue }
        $hwnd = $p.MainWindowHandle
        $r = New-Object TestRunWindow+RECT
        if (-not [TestRunWindow]::GetClientRect($hwnd, [ref]$r)) { continue }
        $w = $r.Right - $r.Left; $h = $r.Bottom - $r.Top
        if ($w -le 0 -or $h -le 0) { continue }
        $bmp = New-Object Drawing.Bitmap $w, $h
        $g = [Drawing.Graphics]::FromImage($bmp)
        $dc = $g.GetHdc()
        # The window must be this run's game's right before the picture and still right after it, and the picture
        # must have been taken; else nothing is kept. (1: the client area only; 2: what the window draws itself,
        # also when it is covered.)
        $kept = (Get-WindowPid $hwnd) -eq $p.Id -and [TestRunWindow]::PrintWindow($hwnd, $dc, 3) -and (Get-WindowPid $hwnd) -eq $p.Id -and -not $p.HasExited
        $g.ReleaseHdc($dc); $g.Dispose()
        if ($kept) {
            # Half size: enough to see whether the picture is right (-FullShots: as drawn).
            $small = if ($full) { New-Object Drawing.Bitmap $bmp } else { New-Object Drawing.Bitmap $bmp, ([int]($w / 2)), ([int]($h / 2)) }
            $small.Save((Join-Path $out "$name-$s.png"), [Drawing.Imaging.ImageFormat]::Png)
            $small.Dispose()
        }
        $bmp.Dispose()
    }
}

# The watcher must be working before the title starts: without it nothing would end this run's game (up to 60 s).
$ready = $false
for ($i = 0; $i -lt 600 -and -not $ready -and $watch -and $watch.State -in 'NotStarted', 'Running'; $i++) {
    $ready = @(Receive-Job $watch -Keep -ErrorAction SilentlyContinue) -contains 'ready'
    if (-not $ready) { Start-Sleep -Milliseconds 100 }
}
# Checked again right before the start (the jobs took a moment to begin).
$gone = if (-not $ready) { 'exit=97 seconds=0 (the watcher did not start: nothing started)' } elseif (Get-Process victory -ErrorAction SilentlyContinue) { $busy }
if ($gone) {
    Stop-Job $watch, $side -ErrorAction SilentlyContinue; Remove-Job $watch, $side -Force -ErrorAction SilentlyContinue
    Write-Done $gone; return
}
# The run's own log: play-foxhound.ps1 prints "Log: <path>" before it starts the title (kept for the batch's
# watchdog in <Name>.logpath). (No mods but those in -Switches: not one saved in victory-settings.txt.)
$log = ''
& $play -Exe $exe -Build $Build -Profile $Profile -Res 1440 -Dlss off -Fps 1000 -More $more -Mods '' -NoWarmup *>&1 | ForEach-Object {
    if (-not $log -and "$_" -match '^Log: (.+)$') { $log = $Matches[1].Trim(); $log | Set-Content -LiteralPath $logPath }
}
$code = $LASTEXITCODE
# The run's length, taken now: the waits below are not part of it.
$secs = [int]$sw.Elapsed.TotalSeconds
$ended = Get-Date
# This run's game has ended here (the start above waits for it). The watcher closes its watch within a poll of that
# end and says whether another game began before it.
Wait-Job $watch -Timeout 5 | Out-Null
# Read before the stop below: a watcher that ended without saying 'closed' or 'failed' was ended from outside (its
# process killed: the job then shows Failed), and nothing watched this run from then on.
# shortcut: such a run is neither ended at -Seconds nor gives way, only recorded exit=97 when its game ends; the batch
# ends its game well past -Seconds. Give the watcher a guard of its own if runs are ever left unattended without one.
$jobWas = $watch.State
Stop-Job $watch, $side -ErrorAction SilentlyContinue
$said = @(Receive-Job $watch -ErrorAction SilentlyContinue)
$unwatched = $jobWas -notin 'NotStarted', 'Running' -and $said -notcontains 'closed' -and $said -notcontains 'failed'
# Gave way: the watcher said so (its output or its note). A watcher that never closed its watch never found this run's
# game: then a game begun before the start above returned counts too.
$gaveWay = (Test-Path -LiteralPath $foreign -PathType Leaf) -or ($said -contains 'foreign') -or
    (($said -notcontains 'closed') -and [bool](Get-Process victory -ErrorAction SilentlyContinue | Where-Object { try { $_.StartTime -le $ended } catch { $true } }))
Remove-Job $watch, $side -Force -ErrorAction SilentlyContinue
if ($said -contains 'failed') {
    # The watcher broke during the run (and ended this run's game as it went): not a measurement.
    Write-Done "exit=97 seconds=$secs (the watcher failed during the run: this run's game was ended) log=$log"
} elseif ($unwatched) {
    Write-Done "exit=97 seconds=$secs (the watcher was ended from outside during the run: not watched from then on) log=$log"
} elseif ($gaveWay) {
    Write-Done "exit=94 seconds=$secs (a game this run did not start was running: this run was ended) log=$log"
} else {
    Write-Done "exit=$code seconds=$secs log=$log"
}
