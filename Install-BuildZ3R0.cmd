@echo off
rem Build Z3R0 installer: double-click it. It fetches the newest release of Build Z3R0 from GitHub and installs it
rem in %LOCALAPPDATA%\Programs\Build Z3R0, with a Start menu and a desktop shortcut to the launcher and an entry in
rem Apps and features. Nothing has to be installed first: Windows' own PowerShell does the work. README, "Install".
rem   Install-BuildZ3R0.cmd                     install the newest release (or put an install right again)
rem   Install-BuildZ3R0.cmd -Zip FILE           install from a zip made by scripts\make-release.ps1
rem   Install-BuildZ3R0.cmd -Dir FOLDER         install somewhere else (an empty folder)
rem   Install-BuildZ3R0.cmd update              update an install to the newest release (the launcher does this)
rem   Install-BuildZ3R0.cmd uninstall           remove it (Apps and features does this); asks about your settings
rem   Install-BuildZ3R0.cmd check               the newest release as one line of JSON (for the launcher)
rem Other options: -StartMenu FOLDER and -Desktop FOLDER (where the shortcuts go), -UninstallKey KEY (tests),
rem -Yes (no questions), -RemoveSettings (with uninstall), -Launch (start the launcher after it).
rem The PowerShell part below the marker line is written to a temporary file and run with -ExecutionPolicy Bypass,
rem which holds for that one run: the policy itself is never changed. ASCII only.
setlocal
set "BZ3R0_SELF=%~f0"
set "BZ3R0_CWD=%CD%"
cd /d "%TEMP%"
rem cmd's RANDOM starts from the clock, so runs started in the same second draw the same names: the copy is made only under
rem a name no file has yet (exit code 2 when one has), and a taken name draws the next one, 20 times at most. A RANDOM
rem set in the environment would hide cmd's own, so it goes; "-run-" is a name no earlier installer drew.
set "RANDOM="
set "BZ3R0_TRY=0"
:bz3r0_name
set /a BZ3R0_TRY+=1
set "BZ3R0_PS=%TEMP%\Install-BuildZ3R0-run-%RANDOM%%RANDOM%.ps1"
powershell -NoProfile -ExecutionPolicy Bypass -Command "$t = [IO.File]::ReadAllText($env:BZ3R0_SELF); $i = $t.IndexOf('#' + '#BZ3R0-POWERSHELL'); if ($i -lt 0) { exit 1 }; try { $f = [IO.File]::Open($env:BZ3R0_PS, 'CreateNew', 'Write') } catch { $e = $_.Exception; while ($e.InnerException) { $e = $e.InnerException }; if ($e.HResult -eq -2147024816) { exit 2 }; exit 1 }; try { $b = [Text.Encoding]::ASCII.GetBytes($t.Substring($i)); $f.Write($b, 0, $b.Length) } finally { $f.Dispose() }"
rem Only 2 draws again and only 0 runs the copy; anything else (1, 9009 with no PowerShell, below 0) stops here.
if errorlevel 2 if not errorlevel 3 if %BZ3R0_TRY% lss 20 goto bz3r0_name
if not errorlevel 1 if errorlevel 0 goto bz3r0_run
echo The installer could not prepare itself in the TEMP folder.
pause
exit /b 1
:bz3r0_run
rem (One line: cmd reads a line whole before it runs it, so an update or an uninstall may replace or delete this file.
rem "(goto)" ends the batch without reading this file again, which an uninstall has deleted, and keeps PowerShell's
rem exit code; "exit /b" alone says "The batch file cannot be found" then, and ends with 1.)
powershell -NoProfile -ExecutionPolicy Bypass -File "%BZ3R0_PS%" %* & (goto) 2>nul & exit /b
##BZ3R0-POWERSHELL: the installer's work (Install-BuildZ3R0.cmd above writes this part to a temporary file and runs it).
param(
    [ValidateSet('install', 'update', 'uninstall', 'check')][string]$Mode = 'install',
    [string]$Zip,
    [string]$Dir,
    [string]$StartMenu,
    [string]$Desktop,
    [string]$UninstallKey,
    [switch]$Yes,
    [switch]$RemoveSettings,
    [switch]$Launch
)
# (This run has read the temporary copy.)
Remove-Item -LiteralPath $PSCommandPath -Force -ErrorAction SilentlyContinue
$ErrorActionPreference = 'Stop'
# Windows PowerShell's progress bar slows a download many times over.
$ProgressPreference = 'SilentlyContinue'
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
$repoName = 'GamingRipperDoc/Build-Z3R0'
$caller = if ($env:BZ3R0_CWD) { $env:BZ3R0_CWD } else { [IO.Path]::GetTempPath() }
$here = if ($env:BZ3R0_SELF) { [IO.Path]::GetDirectoryName($env:BZ3R0_SELF) } else { $null }
# The player's own files: never in a release, never written by the installer, removed only when asked.
$kept = 'victory-settings.txt', 'victory-presets.txt', 'victory-auto.txt', 'victory-auto.lock', 'victory.toml'
# Where an install put its shortcuts and its Apps and features entry (lines key=... and shortcut=...).
$places = 'install-places.txt'
# There while an install is being changed and after a run that was cut short: the launcher and the start scripts look for
# it and start nothing, and the next run repairs the install, the same version too.
$busyFile = 'install-busy.txt'
$busyText = "The installer is changing this folder, or a run of it did not finish: run Install-BuildZ3R0.cmd again.`r`n"
# Every launcher open from the install keeps this open, shared; a run that changes the install has it alone.
$lockFile = 'launcher.lock'
# Fetched into an install by Get-AMD-FSR.cmd and Get-NVIDIA-DLSS.cmd: parts of the program, removed with it.
$fetched = 'amd-sdk', 'nvidia-sdk'
$stateDir = Join-Path $env:LOCALAPPDATA 'victory'
$defaultKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\BuildZ3R0'
$keyValues = 'DisplayName', 'URLInfoAbout', 'DisplayVersion', 'InstallLocation', 'UninstallString', 'NoModify', 'NoRepair', 'EstimatedSize'
# What the launcher and a start need: a release without one of them is refused before anything changes.
$required = '.victory-root', 'version.txt', 'release-files.txt', 'Install-BuildZ3R0.cmd', 'VIctory-Launcher.cmd',
    'scripts\launcher.ps1', 'scripts\settings-file.ps1', 'scripts\play-foxhound.ps1', 'scripts\card-lost.ps1',
    'scripts\get-amd-fsr.ps1', 'scripts\get-nvidia-sdks.ps1', 'target\release\victory.exe', 'target\release\D3D12\D3D12Core.dll',
    'target\release\D3D12\d3d12SDKLayers.dll'

function Say([string]$text) { if ($Mode -ne 'check') { Write-Host $text } }

# A path as the person gave it, from the folder they started the installer in.
function Get-Full([string]$p) { [IO.Path]::GetFullPath([IO.Path]::Combine($caller, $p)) }

function Join-Lines([string[]]$lines) { (@($lines) -join "`r`n") + "`r`n" }

# One spelling of a folder: every 8.3 alias written out, and every junction or link replaced by where it leads, for
# the parts that exist (a folder not made yet gets its parent's). Locks, the running check and the places use it.
$physical = @{}
function Get-Physical([string]$p) {
    $full = [IO.Path]::GetFullPath($p).TrimEnd('\')
    if ($physical.ContainsKey($full)) { return $physical[$full] }
    $root = [IO.Path]::GetPathRoot($full)
    $at = $root
    foreach ($part in $full.Substring($root.Length).Split([char]'\', [StringSplitOptions]::RemoveEmptyEntries)) {
        $next = [IO.Path]::Combine($at, $part)
        if ([IO.Directory]::Exists($at)) {
            $found = @([IO.Directory]::GetFileSystemEntries($at, $part))
            if ($found.Count -eq 1) { $next = $found[0] }
        }
        $item = Get-Item -LiteralPath $next -Force -ErrorAction SilentlyContinue
        if ($item -and ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -and @($item.Target).Count) {
            $next = Get-Physical ([IO.Path]::Combine($at, "$(@($item.Target)[0])"))
        }
        $at = $next
    }
    $physical[$full] = $at.TrimEnd('\')
    $physical[$full]
}

function Get-Version([string]$text) {
    $t = "$text".Trim() -replace '^v', ''
    $v = $null
    if ($t -notmatch '^\d+(\.\d+){1,3}$' -or -not [version]::TryParse($t, [ref]$v)) { throw "'$t' is not a version." }
    $v
}

# Whether a path of a release's list may be written: plain names only (no 8.3 alias, no name Windows reads as
# another, nothing leading out), and none of the player's or the installer's own files.
function Test-ReleasePath([string]$rel) {
    if ($rel -ceq '.victory-root') { return $true }
    foreach ($part in $rel.Split([char]'\')) {
        if ($part -cnotmatch '^[A-Za-z0-9][A-Za-z0-9._-]*$' -or $part.EndsWith('.') -or $part -match '^(CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9])(\..*)?$') { return $false }
    }
    # (Their names are reserved whole: no release file goes under one either.)
    $first = $rel.Split([char]'\')[0]
    $first -notin $kept -and $first -notin $places, $busyFile, $lockFile -and $first -notin $fetched
}

# A list of release paths as a whole: each allowed, none twice (case ignored), none the folder of another.
function Test-List([string[]]$list, [string]$what) {
    $seen = @{}
    foreach ($rel in $list) {
        if (-not (Test-ReleasePath $rel)) { throw "$what names a path the installer does not write: $rel" }
        if ($seen.ContainsKey($rel)) { throw "$what names $rel twice." }
        $seen[$rel] = $true
    }
    foreach ($rel in $list) {
        $up = [IO.Path]::GetDirectoryName($rel)
        while ($up) {
            if ($seen.ContainsKey($up)) { throw "$what names $up both as a file and as a folder." }
            $up = [IO.Path]::GetDirectoryName($up)
        }
    }
}

function Read-Entry($entry) {
    $r = New-Object IO.StreamReader($entry.Open())
    try { $r.ReadToEnd() } finally { $r.Dispose() }
}

# A release zip, checked: a whole Build Z3R0 release whose release-files.txt lists exactly its files.
function Read-Zip([string]$path) {
    $z = [IO.Compression.ZipFile]::OpenRead($path)
    try {
        $entries = @{}
        foreach ($e in $z.Entries) {
            if (-not $e.Name) { continue }   # a folder
            $rel = $e.FullName.Replace('/', '\')
            if ($entries.ContainsKey($rel)) { throw "The zip holds $rel twice." }
            $entries[$rel] = $e
        }
        Test-List @($entries.Keys) 'The zip'
        foreach ($need in $required) { if (-not $entries.ContainsKey($need)) { throw "This zip is not a whole Build Z3R0 release: it has no $need." } }
        $list = @((Read-Entry $entries['release-files.txt']) -split "`r?`n" | Where-Object { $_ })
        Test-List $list 'Its release-files.txt'
        if ((@($list | Sort-Object) -join '|') -ne (@($entries.Keys | Sort-Object) -join '|')) { throw 'Its release-files.txt does not list exactly the files in it.' }
        [pscustomobject]@{ Version = Get-Version (Read-Entry $entries['version.txt']); Files = $list }
    } finally { $z.Dispose() }
}

# What the install's own list names (checked as a release's is); none when it has none.
function Get-InstalledList {
    $f = Join-Path $Dir 'release-files.txt'
    if (-not [IO.File]::Exists($f)) { return }
    $list = @([IO.File]::ReadAllLines($f) | Where-Object { $_ })
    Test-List $list 'The installed release-files.txt'
    # (Some other folder's file of that name: none of its files are this installer's to touch.)
    $missing = @($required | Where-Object { $list -notcontains $_ })
    if ($missing.Count) { throw "$f does not list a Build Z3R0 release (no $($missing[0])): nothing was changed." }
    $list
}

# Where a listed path is in the install; refused if it leads out of it or through a junction or link inside it.
function Get-Inside([string]$rel) {
    $full = [IO.Path]::GetFullPath([IO.Path]::Combine($Dir, $rel))
    if (-not $full.StartsWith("$Dir\", [StringComparison]::OrdinalIgnoreCase)) { throw "$rel leads out of $Dir." }
    $p = $full
    while ($p.Length -gt $Dir.Length) {
        $i = Get-Item -LiteralPath $p -Force -ErrorAction SilentlyContinue
        if ($i -and ($i.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw "$rel goes through a link or junction in ${Dir}: the installer does not follow it." }
        $p = [IO.Path]::GetDirectoryName($p)
    }
    $full
}

# Deletes a listed file and the folders it leaves empty.
function Remove-Listed([string]$rel) {
    $full = Get-Inside $rel
    if ([IO.File]::Exists($full)) { [IO.File]::SetAttributes($full, 'Normal'); [IO.File]::Delete($full) }
    $up = [IO.Path]::GetDirectoryName($full)
    while ($up.Length -gt $Dir.Length -and [IO.Directory]::Exists($up) -and -not @([IO.Directory]::GetFileSystemEntries($up)).Count) {
        [IO.Directory]::Delete($up)
        $up = [IO.Path]::GetDirectoryName($up)
    }
}

# A small file written whole: a temporary file of this run's own (made new, so nothing there is written over or
# through), then put in its place.
function Write-Atomic([string]$path, [string]$text) {
    $tmp = "$path.$([guid]::NewGuid().ToString('n')).new"
    $s = New-Object IO.FileStream($tmp, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
    try {
        try { $b = (New-Object Text.UTF8Encoding($false)).GetBytes($text); $s.Write($b, 0, $b.Length) } finally { $s.Dispose() }
        if ([IO.File]::Exists($path)) { [IO.File]::Replace($tmp, $path, [NullString]::Value) } else { [IO.File]::Move($tmp, $path) }
    } catch {
        [IO.File]::Delete($tmp)
        throw
    }
}

# What runs from the install: its programs (the game, a preload) and its launcher windows, which are Windows'
# PowerShell running scripts\launcher.ps1 (and which write the launcher's state when they close).
function Get-Running {
    foreach ($p in Get-CimInstance Win32_Process) {
        $path = "$($p.ExecutablePath)"
        $what = $p.Name
        if ($p.Name -eq 'powershell.exe' -and "$($p.CommandLine)" -match '-File\s+"?([^"]*?\\scripts\\launcher\.ps1)') { $path = $Matches[1]; $what = 'the launcher' }
        if (-not $path -or $p.ProcessId -eq $PID) { continue }
        try { $path = [IO.Path]::Combine((Get-Physical ([IO.Path]::GetDirectoryName($path))), [IO.Path]::GetFileName($path)) } catch { continue }
        if ($path.StartsWith("$Dir\", [StringComparison]::OrdinalIgnoreCase)) { "$what ($($p.ProcessId))" }
    }
    # (Also a launcher started in another way than its .cmd, by the file it keeps open.)
    $f = Get-Inside $lockFile
    if ([IO.File]::Exists($f)) { try { [IO.File]::Open($f, 'Open', 'ReadWrite', 'None').Dispose() } catch { if (Test-InUse $_) { "a launcher ($lockFile)" } } }
}

# Whether an error is Windows saying that another program has the file open.
function Test-InUse($err) {
    $e = $err.Exception
    while ($e.InnerException) { $e = $e.InnerException }
    $e.HResult -eq -2147024864
}

# The install for this run alone, until the stream is closed (which deletes the file): no launcher starts meanwhile.
function Lock-Launchers {
    try { New-Object IO.FileStream((Get-Inside $lockFile), [IO.FileMode]::OpenOrCreate, [IO.FileAccess]::ReadWrite, [IO.FileShare]::None, 8, [IO.FileOptions]::DeleteOnClose) }
    catch { if (Test-InUse $_) { throw 'A launcher was opened just now: close it, then run this again.' }; throw }
}

# Waits a little for them to close (the launcher closes itself when it starts an update), then refuses.
function Wait-NotRunning {
    $until = [DateTime]::Now.AddSeconds(15)
    $told = $false
    while (($running = @(Get-Running)).Count) {
        if ([DateTime]::Now -gt $until) { throw "Build Z3R0 is open from $Dir ($($running -join ', ')): close it, then run this again." }
        if (-not $told) { Say "Waiting for $($running -join ', ') to close ..."; $told = $true }
        Start-Sleep -Milliseconds 500
    }
}

# A mutex the installer's runs share, waited for at most $ms; nothing when another run keeps it.
function Get-Mutex([string]$name, [int]$ms) {
    $m = New-Object Threading.Mutex($false, "Local\BuildZ3R0-$name")
    $got = $false
    try { $got = $m.WaitOne($ms) }
    catch { if ($_.Exception -is [Threading.AbandonedMutexException] -or $_.Exception.InnerException -is [Threading.AbandonedMutexException]) { $got = $true } else { throw } }
    if ($got) { $m } else { $m.Dispose() }
}

# One run at a time on a folder, whatever spelling of it each was given.
function Lock-Folder {
    $hash = [Security.Cryptography.SHA1]::Create().ComputeHash([Text.Encoding]::UTF8.GetBytes($Dir.ToLowerInvariant()))
    $m = Get-Mutex (-join ($hash | ForEach-Object { $_.ToString('x2') })) 0
    if (-not $m) { throw "Another run of the installer is working on $Dir." }
    $m
}

# One run at a time at the shortcuts and the entry, which installs in different folders share.
function Use-Places([scriptblock]$do) {
    $m = Get-Mutex 'places' 0
    if (-not $m) { Say 'Waiting for another run of the installer (shortcuts and entry) ...'; $m = Get-Mutex 'places' 60000 }
    if (-not $m) { throw 'Another run of the installer keeps the shortcuts and the entry: run this again when it has finished.' }
    try { & $do } finally { $m.ReleaseMutex(); $m.Dispose() }
}

# --- The release on GitHub ----------------------------------------------------------------------------------------
# A program's output, the program killed after $seconds.
function Invoke-Child([string]$exe, [string[]]$arguments, [int]$seconds) {
    $psi = New-Object Diagnostics.ProcessStartInfo
    $psi.FileName = $exe
    $psi.Arguments = ($arguments | ForEach-Object { if ($_ -match '[\s"]') { '"' + ($_ -replace '"', '\"') + '"' } else { $_ } }) -join ' '
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.CreateNoWindow = $true
    $psi.EnvironmentVariables['GH_PROMPT_DISABLED'] = '1'
    $p = [Diagnostics.Process]::Start($psi)
    $out = $p.StandardOutput.ReadToEndAsync()
    $err = $p.StandardError.ReadToEndAsync()
    if (-not $p.WaitForExit($seconds * 1000)) {
        try { $p.Kill() } catch { }
        return [pscustomobject]@{ Code = -1; Out = ''; Err = "no answer in $seconds s" }
    }
    [pscustomobject]@{ Code = $p.ExitCode; Out = $out.Result; Err = $err.Result }
}

function Get-Status($err) { try { [int]$err.Exception.Response.StatusCode } catch { 0 } }

# The release's zip (the version is the one in its name, which make-release.ps1 gives it); none without one.
function Select-Release($release, [string]$source) {
    $asset = @($release.assets | Where-Object { "$($_.name)" -match '^Build-Z3R0-(\d+(\.\d+){1,3})\.zip$' }) | Select-Object -First 1
    if (-not $asset) { return }
    [void]("$($asset.name)" -match '^Build-Z3R0-(.+)\.zip$')
    [pscustomobject]@{ Version = Get-Version $Matches[1]; Tag = "$($release.tag_name)"; Notes = "$($release.body)"; Asset = "$($asset.name)"; Url = $asset.browser_download_url; Source = $source }
}

# The newest release; nothing when there is none yet; or it throws, saying what to do.
function Get-Latest {
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    $headers = @{ 'User-Agent' = 'Build-Z3R0-installer'; Accept = 'application/vnd.github+json' }
    $api = "https://api.github.com/repos/$repoName"
    $status = 0
    try { return Select-Release (Invoke-RestMethod -Uri "$api/releases/latest" -Headers $headers -TimeoutSec 15 -UseBasicParsing) 'api' }
    catch { $status = Get-Status $_ }
    if ($status -eq 404) {
        # (Also what a public repository without a release answers: the repository itself tells them apart.)
        try { [void](Invoke-RestMethod -Uri $api -Headers $headers -TimeoutSec 15 -UseBasicParsing); return }
        catch { $status = Get-Status $_ }
    }
    # Private, or GitHub not reached: GitHub's own command-line tool, when it is installed and signed in.
    $gh = Get-Command gh.exe -ErrorAction SilentlyContinue
    if ($gh -and (Invoke-Child $gh.Source @('auth', 'status') 30).Code -eq 0) {
        $r = Invoke-Child $gh.Source @('release', 'view', '--repo', $repoName, '--json', 'tagName,body,assets') 30
        if ($r.Code -eq 0) {
            $j = $r.Out | ConvertFrom-Json
            return Select-Release ([pscustomobject]@{ tag_name = $j.tagName; body = $j.body; assets = @($j.assets) }) 'gh'
        }
        if ("$($r.Err)" -match 'release not found') { return }
        throw "The GitHub CLI could not read the release: $("$($r.Err)".Trim())"
    }
    $get = 'or download the zip from the release page and run: Install-BuildZ3R0.cmd -Zip <the zip>'
    if ($status -eq 404) { throw "The repository $repoName is private: its release can be read only when signed in. Install the GitHub CLI and sign in (gh auth login), $get" }
    throw "GitHub was not reached ($(if ($status) { "HTTP $status" } else { 'no answer' })). Try again later, $get"
}

function Save-Release($release, [string]$folder) {
    $file = Join-Path $folder $release.Asset
    if ($release.Source -eq 'api') {
        Invoke-WebRequest -Uri $release.Url -OutFile $file -UseBasicParsing -Headers @{ 'User-Agent' = 'Build-Z3R0-installer' }
    } else {
        $r = Invoke-Child (Get-Command gh.exe).Source @('release', 'download', $release.Tag, '--repo', $repoName, '--pattern', $release.Asset, '--dir', $folder) 1800
        if ($r.Code -ne 0) { throw "The GitHub CLI could not download it: $("$($r.Err)".Trim())" }
    }
    $file
}

# --- Shortcuts and the Apps and features entry --------------------------------------------------------------------
function Read-Places {
    $r = [pscustomobject]@{ Key = $null; Shortcuts = @() }
    $f = Join-Path $Dir $places
    if ([IO.File]::Exists($f)) {
        foreach ($l in [IO.File]::ReadAllLines($f)) {
            if ($l -match '^key=(.+)$') { $r.Key = $Matches[1] } elseif ($l -match '^shortcut=(.+\.lnk)$') { $r.Shortcuts += $Matches[1] }
        }
    }
    if (-not $r.Key) { $r.Key = if ($UninstallKey) { $UninstallKey } else { $defaultKey } }
    if ($r.Key -notmatch '^HKCU:(\\[A-Za-z0-9]([A-Za-z0-9 ._-]*[A-Za-z0-9_-])?)+$') { throw "$($r.Key) is not a key the installer writes its entry to (install-places.txt or -UninstallKey names it)." }
    if (-not $r.Shortcuts.Count) {
        $menu = if ($StartMenu) { Get-Full $StartMenu } else { [Environment]::GetFolderPath('Programs') }
        $desk = if ($Desktop) { Get-Full $Desktop } else { [Environment]::GetFolderPath('Desktop') }
        $r.Shortcuts = @((Join-Path $menu 'Build Z3R0.lnk'), (Join-Path $desk 'Build Z3R0.lnk'))
    }
    $r
}

# Whose a key is: 'none' (not there), 'empty', 'ours' or 'other'. Ours has this repository's address, or, from a run cut
# short before it wrote that, no value but the installer's; the name alone could be another program's. (Should the
# repository get another address, installs from before have this one: both are ours then.)
function Get-KeyOwner([string]$path) {
    $k = Get-Item -LiteralPath $path -ErrorAction SilentlyContinue
    if (-not $k) { return 'none' }
    if ($k.SubKeyCount) { return 'other' }
    if (-not $k.ValueCount) { return 'empty' }
    $url = $k.GetValue('URLInfoAbout')
    $known = if ($null -eq $url) { -not @($k.GetValueNames() | Where-Object { $_ -notin $keyValues }).Count } else { "$url" -ceq "https://github.com/$repoName" }
    if ($known -and "$($k.GetValue('DisplayName'))" -ceq 'Build Z3R0') { 'ours' } else { 'other' }
}

function Get-Target([string]$link) { "$((New-Object -ComObject WScript.Shell).CreateShortcut($link).TargetPath)" }

# Throws when a place holds something that is not Build Z3R0's to write over (another install's it may: Set-Places).
function Test-Places($p, [bool]$links) {
    if ((Get-KeyOwner $p.Key) -eq 'other') { throw "$($p.Key) holds another program's entry (install-places.txt or -UninstallKey names it)." }
    if (-not $links) { return }
    foreach ($l in $p.Shortcuts) {
        if ([IO.File]::Exists($l) -and (Get-Target $l) -notmatch '\\VIctory-Launcher\.cmd$') { throw "$l is a shortcut to something else: move it away, then run this again." }
    }
}

function Set-Places([version]$version, [bool]$links) {
    $p = Read-Places
    Test-Places $p $links
    # (First: a run cut short after this leaves nothing outside $Dir that the next one, or an uninstall, does not find.)
    Write-Atomic (Join-Path $Dir $places) (Join-Lines (@("key=$($p.Key)") + @($p.Shortcuts | ForEach-Object { "shortcut=$_" })))
    if ($links) {
        foreach ($l in $p.Shortcuts) {
            New-Item -ItemType Directory -Force ([IO.Path]::GetDirectoryName($l)) | Out-Null
            $s = (New-Object -ComObject WScript.Shell).CreateShortcut($l)
            $s.TargetPath = Join-Path $Dir 'VIctory-Launcher.cmd'
            $s.WorkingDirectory = $Dir
            $s.WindowStyle = 7   # minimized: the .cmd only starts the launcher's window
            $s.Description = 'Build Z3R0 launcher'
            $s.Save()
        }
    }
    # shortcut: one registered install per user: an install elsewhere takes the key (and the shortcuts' names) over,
    # and an update leaves a key another install took over as it is.
    $owner = if (Test-Path -LiteralPath $p.Key) { "$((Get-ItemProperty -LiteralPath $p.Key).InstallLocation)".TrimEnd('\') } else { '' }
    if (-not $links -and $owner -and $owner -ne $Dir) { return }
    # (Made when it is not there. New-Item -Force would empty one that is.)
    [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey($p.Key.Substring(6)).Dispose()
    $cmd = Join-Path ([Environment]::GetFolderPath('System')) 'cmd.exe'
    $size = [int]((Get-ChildItem -LiteralPath $Dir -Recurse -File -Force | Measure-Object Length -Sum).Sum / 1KB)
    $text = [ordered]@{
        DisplayName = 'Build Z3R0'; URLInfoAbout = "https://github.com/$repoName"   # (first: Get-KeyOwner)
        DisplayVersion = "$version"; InstallLocation = $Dir; UninstallString = "`"$cmd`" /c `"`"$Dir\Install-BuildZ3R0.cmd`" uninstall`""
    }
    foreach ($k in $text.Keys) { New-ItemProperty -Path $p.Key -Name $k -Value $text[$k] -PropertyType String -Force | Out-Null }
    foreach ($k in 'NoModify', 'NoRepair') { New-ItemProperty -Path $p.Key -Name $k -Value 1 -PropertyType DWord -Force | Out-Null }
    New-ItemProperty -Path $p.Key -Name EstimatedSize -Value $size -PropertyType DWord -Force | Out-Null
}

# --- Install, update, uninstall -----------------------------------------------------------------------------------
function Install-Files($new, [string[]]$oldList, [string]$zipFile, [string]$work) {
    # The list written first names both releases' files, so it has to be a list the installer accepts (a run cut short
    # reads it): a release that turns one's file into the other's folder is refused.
    $union = @(@($oldList) + @($new.Files) | Sort-Object -Unique)
    try { Test-List $union 'The installed release and this one together' }
    catch { throw "$($_.Exception.Message) Nothing was changed: uninstall, then install this release." }
    # Every destination is checked before anything changes: the installer writes over no file it does not own.
    $owned = @{}; foreach ($f in $oldList) { $owned[$f] = $true }
    $newSet = @{}; foreach ($f in $new.Files) { $newSet[$f] = $true }
    foreach ($f in $oldList) { [void](Get-Inside $f) }
    foreach ($f in $new.Files) {
        $full = Get-Inside $f
        if ([IO.Directory]::Exists($full)) { throw "$full is a folder where the release has a file: move it away, then run this again." }
        if ([IO.File]::Exists($full) -and -not $owned.ContainsKey($f)) { throw "$full is not the installer's: move it away, then run this again." }
        $up = [IO.Path]::GetDirectoryName($f)
        while ($up) {
            if ([IO.File]::Exists((Join-Path $Dir $up))) { throw "$Dir\$up is a file where the release needs a folder: move it away, then run this again." }
            $up = [IO.Path]::GetDirectoryName($up)
        }
    }
    $stage = Join-Path $work 'files'
    $z = [IO.Compression.ZipFile]::OpenRead($zipFile)
    try {
        foreach ($e in $z.Entries) {
            if (-not $e.Name) { continue }
            if (-not $newSet.ContainsKey($e.FullName.Replace('/', '\'))) { throw "The zip changed while the installer was working: nothing was changed." }
            $to = Join-Path $stage $e.FullName.Replace('/', '\')
            New-Item -ItemType Directory -Force ([IO.Path]::GetDirectoryName($to)) | Out-Null
            [IO.Compression.ZipFileExtensions]::ExtractToFile($e, $to, $true)
        }
    } finally { $z.Dispose() }
    # Again, right before the first change: a launcher may have been opened during the download, the question or the
    # unpacking.
    Wait-NotRunning
    New-Item -ItemType Directory -Force $Dir | Out-Null
    $alone = Lock-Launchers
    try {
        # From here the list names every file this run may write, so a run cut short is finished by the next one.
        Write-Atomic (Join-Path $Dir 'release-files.txt') (Join-Lines $union)
        [IO.File]::WriteAllText((Get-Inside $busyFile), $busyText)
        foreach ($f in $oldList) { if (-not $newSet.ContainsKey($f)) { Remove-Listed $f } }
        # (First the file a player opens after a run cut short: it is the one that says so.)
        $first = 'VIctory-Launcher.cmd'
        foreach ($f in @($first) + @($new.Files -ne $first)) {
            if ($f -in 'version.txt', 'release-files.txt') { continue }
            $to = Get-Inside $f
            New-Item -ItemType Directory -Force ([IO.Path]::GetDirectoryName($to)) | Out-Null
            Copy-Item -LiteralPath (Join-Path $stage $f) -Destination $to -Force
        }
        Use-Places { Set-Places $new.Version ($Mode -eq 'install') }
        Write-Atomic (Join-Path $Dir 'release-files.txt') (Join-Lines $new.Files)
        Write-Atomic (Join-Path $Dir 'version.txt') ([IO.File]::ReadAllText((Join-Path $stage 'version.txt')))
        # The last step: until it is gone, an update starts again.
        [IO.File]::Delete((Get-Inside $busyFile))
    } finally { $alone.Dispose() }
}

function Install-Release {
    if ($Dir.Contains('%')) { throw "$Dir holds a %, which Windows would read as a variable in the uninstall command: pick another folder." }
    $lock = Lock-Folder
    try {
        $installed = [IO.File]::Exists((Join-Path $Dir 'release-files.txt'))
        if ($Mode -eq 'update' -and -not ($installed -and [IO.File]::Exists((Join-Path $Dir 'version.txt')))) {
            throw "There is no install in $Dir to update: run Install-BuildZ3R0.cmd without 'update' to install."
        }
        $busy = [IO.File]::Exists((Get-Inside $busyFile))
        Wait-NotRunning
        $old = $null
        if ($installed) {
            try { $old = Get-Version ([IO.File]::ReadAllText((Join-Path $Dir 'version.txt'))) } catch { if ($Mode -eq 'update') { throw } }
        } elseif ([IO.Directory]::Exists($Dir)) {
            # A first install goes into an empty folder, or one that holds only the player's own files (what an
            # uninstall that kept the settings leaves), or the first list of a run cut short before it had its name.
            $other = @(Get-ChildItem -LiteralPath $Dir -Force | Where-Object { $_.PSIsContainer -or ($_.Attributes -band [IO.FileAttributes]::ReparsePoint) -or ($kept -notcontains $_.Name -and $_.Name -notmatch '^release-files\.txt\.[0-9a-f]{32}\.new$') })
            if ($other.Count) { throw "$Dir holds files that are not an install ($($other[0].Name) and others): pick an empty folder (-Dir) or empty it." }
        }
        $oldList = @(Get-InstalledList)
        try { Use-Places { Test-Places (Read-Places) ($Mode -eq 'install') } } catch { throw "$($_.Exception.Message) Nothing was changed." }
        $release = $null
        if ($Zip) {
            $zipFile = Get-Full $Zip
            $new = Read-Zip $zipFile
            $want = $new.Version
        } else {
            Say 'Looking for the newest release on GitHub ...'
            $release = Get-Latest
            if (-not $release) { throw 'There is no release to install yet.' }
            $want = $release.Version
        }
        if ($Mode -eq 'update' -and $old) {
            if ($want -eq $old -and -not $busy) { Say "Build Z3R0 $old is installed: it is up to date."; $script:done = $true; return }
            if ($want -lt $old) { throw "The release found ($want) is older than the one installed ($old): nothing was changed." }
        }
        if (-not $Yes -and $Mode -eq 'install') {
            $q = if ($old) { "Put Build Z3R0 $want in $Dir in place of $old" } else { "Install Build Z3R0 $want into $Dir" }
            if ((Read-Host "$q? [Y/n]") -match '^\s*(n|no)\s*$') { Say 'Nothing was changed.'; return }
        }
        $work = Join-Path ([IO.Path]::GetTempPath()) "BuildZ3R0-$([guid]::NewGuid().ToString('n'))"
        New-Item -ItemType Directory $work | Out-Null
        try {
            if ($release) {
                Say "Downloading Build Z3R0 $want ..."
                $zipFile = Save-Release $release $work
                $new = Read-Zip $zipFile
                if ($new.Version -ne $want) { throw "The download is named $want but holds $($new.Version): nothing was changed." }
            } else {
                # Checked again and unpacked from a copy of this run's own: the zip given cannot change in between.
                $copy = Join-Path $work 'release.zip'
                [IO.File]::Copy($zipFile, $copy)
                $zipFile = $copy
                $new = Read-Zip $zipFile
                if ($new.Version -ne $want) { throw "The zip changed while the installer was working: nothing was changed." }
            }
            Say "Installing Build Z3R0 $($new.Version) into $Dir ..."
            Install-Files $new $oldList $zipFile $work
        } finally { Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue }
        Say "Build Z3R0 $($new.Version) is installed in $Dir."
        $script:done = $true
    } finally { $lock.ReleaseMutex(); $lock.Dispose() }
}

function Uninstall-Release {
    if (-not [IO.File]::Exists((Join-Path $Dir 'release-files.txt'))) { throw "There is no install in $Dir." }
    $lock = Lock-Folder
    $alone = $null
    try {
        # (Also the launcher: a window left open would write its state again when it closes.)
        Wait-NotRunning
        $list = @(Get-InstalledList)
        foreach ($f in $list) { [void](Get-Inside $f) }
        if (-not $Yes -and (Read-Host "Remove Build Z3R0 from ${Dir}? Your saves, shader caches and logs stay. [y/N]") -notmatch '^\s*(y|yes)\s*$') {
            Say 'Nothing was removed.'
            return
        }
        $settings = [bool]$RemoveSettings
        if (-not $Yes -and -not $settings) {
            $settings = (Read-Host 'Remove your settings too (what the F1 menu and the launcher saved)? [y/N]') -match '^\s*(y|yes)\s*$'
        }
        $p = Read-Places
        Wait-NotRunning   # (again, after the questions)
        $alone = Lock-Launchers
        [IO.File]::WriteAllText((Get-Inside $busyFile), $busyText)
        # The program and the settings asked for first. The shortcuts, the entry, this installer and its list go only
        # once they are gone, so a run stopped by a file in use can be run again (from Apps and features too). As long
        # as a shortcut is there, so is the file it opens, which says that a run did not finish.
        $last = 'VIctory-Launcher.cmd', 'Install-BuildZ3R0.cmd', 'release-files.txt'
        foreach ($f in $list) { if ($last -notcontains $f) { Remove-Listed $f } }
        foreach ($d in $fetched) {
            $full = Join-Path $Dir $d
            $i = Get-Item -LiteralPath $full -Force -ErrorAction SilentlyContinue
            if (-not $i) { continue }
            # (A junction or link: only it goes, not what it leads to.)
            if ($i.Attributes -band [IO.FileAttributes]::ReparsePoint) { [IO.Directory]::Delete($full) } else { [IO.Directory]::Delete($full, $true) }
        }
        if ($settings) {
            foreach ($n in $kept) { $f = Join-Path $Dir $n; if ([IO.File]::Exists($f)) { [IO.File]::Delete($f) } }
            foreach ($n in 'launcher.json', 'launcher-preloaded.json') { $f = Join-Path $stateDir $n; if ([IO.File]::Exists($f)) { [IO.File]::Delete($f) } }
        }
        Use-Places {
            foreach ($l in $p.Shortcuts) { if ([IO.File]::Exists($l) -and (Get-Target $l) -eq "$Dir\VIctory-Launcher.cmd") { [IO.File]::Delete($l) } }
            # (Its folder is not written yet when a run was cut short there. DeleteSubKey takes no key with keys under it.)
            if ((Get-KeyOwner $p.Key) -eq 'ours' -and "$((Get-ItemProperty -LiteralPath $p.Key).InstallLocation)".TrimEnd('\') -in '', $Dir) {
                [Microsoft.Win32.Registry]::CurrentUser.DeleteSubKey($p.Key.Substring(6))
            }
        }
        Remove-Listed 'VIctory-Launcher.cmd'
        # (With the temporary files a run cut short left: Write-Atomic's names, which no one else's file has.)
        $gone = @($places, $busyFile) + @(Get-ChildItem -LiteralPath $Dir -File -Force | Where-Object { $_.Name -match '^(version\.txt|release-files\.txt|install-places\.txt)\.[0-9a-f]{32}\.new$' } | ForEach-Object Name)
        foreach ($n in $gone) { $f = Join-Path $Dir $n; if ([IO.File]::Exists($f)) { [IO.File]::Delete($f) } }
        # Last: until now a run again knows what to remove.
        Remove-Listed 'Install-BuildZ3R0.cmd'
        Remove-Listed 'release-files.txt'
        $alone.Dispose()
        $left = @(Get-ChildItem -LiteralPath $Dir -Force -ErrorAction SilentlyContinue | ForEach-Object Name)
        if ($left.Count) { Say "Build Z3R0 is removed. Left in ${Dir}: $($left -join ', ')." }
        else { [IO.Directory]::Delete($Dir); Say 'Build Z3R0 is removed.' }
        $script:done = $true
    } finally { if ($alone) { $alone.Dispose() }; $lock.ReleaseMutex(); $lock.Dispose() }
}

# --- What was asked -----------------------------------------------------------------------------------------------
if ($Mode -eq 'check') {
    # One line of JSON on stdout whatever happens, and never a question: the launcher reads it.
    $answer = $null
    try {
        if ($Zip) {
            $z = Read-Zip (Get-Full $Zip)
            $answer = [ordered]@{ version = "$($z.Version)"; tag = "v$($z.Version)"; notes = '' }
        } else {
            $r = Get-Latest
            $answer = if ($r) { [ordered]@{ version = "$($r.Version)"; tag = $r.Tag; notes = $r.Notes } } else { [ordered]@{ none = 'no release yet' } }
        }
    } catch { $answer = [ordered]@{ error = $_.Exception.Message } }
    [regex]::Replace(($answer | ConvertTo-Json -Compress), '[^\x00-\x7e]', { param($m) '\u{0:x4}' -f [int][char]$m.Value })
    exit 0
}
$done = $false
$failed = $false
try {
    $Dir = Get-Physical $(if ($Dir) { Get-Full $Dir } elseif ($here -and [IO.File]::Exists((Join-Path $here 'release-files.txt'))) { $here } else { Join-Path $env:LOCALAPPDATA 'Programs\Build Z3R0' })
    if ($Mode -eq 'uninstall') { Uninstall-Release } else { Install-Release }
} catch {
    $failed = $true
    Write-Host ''
    Write-Host "Stopped: $($_.Exception.Message)" -ForegroundColor Red
    if ($Mode -ne 'uninstall') { Write-Host 'If it stopped while copying, running the installer again finishes the job.' }
}
$started = $false
if ($done -and $Mode -ne 'uninstall') {
    $go = [bool]$Launch
    if (-not $go -and -not $Yes -and $Mode -eq 'install') { $go = (Read-Host 'Start the launcher now? [Y/n]') -notmatch '^\s*(n|no)\s*$' }
    if ($go) { Start-Process -FilePath (Join-Path $Dir 'VIctory-Launcher.cmd') -WorkingDirectory $Dir -WindowStyle Minimized; $started = $true }
}
if (-not $Yes -and -not $started) { Read-Host 'Press Enter to close this window' | Out-Null }
if ($failed) { exit 1 }
