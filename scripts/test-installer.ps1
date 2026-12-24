# Checks Install-BuildZ3R0.cmd and scripts\make-release.ps1 without a download, a game or the real install: zips
# made by make-release.ps1 from a small stand-in for victory.exe and stand-in runtime files are installed, updated and
# uninstalled in a temporary folder, the shortcuts in temporary folders, the Apps and features entry under a test key
# of HKCU:\Software, LOCALAPPDATA pointed into the temporary folder for every program started. Also
# scripts\settings-file.ps1, the launcher's start-up over a saved row (an installed launcher.ps1 -Check), and what it
# says before a start (AMD's files missing, little memory free). Its one
# use of the network: a bare `check`, which reads GitHub's answer (or says there was none). Takes some minutes (two
# cases wait the installer's 15 s for a program to close). Prints each failed check and exits 1, or "ok".
#   .\scripts\test-installer.ps1
$ErrorActionPreference = 'Stop'
$failed = 0
function Check([string]$what, $got, $want) {
    if ("$got" -ne "$want") { $script:failed++; Write-Host "FAILED: $what`: got '$got', want '$want'" }
}
$repo = Split-Path $PSScriptRoot -Parent
$installerCmd = Join-Path $repo 'Install-BuildZ3R0.cmd'
$cmdExe = Join-Path ([Environment]::GetFolderPath('System')) 'cmd.exe'
$psExe = Join-Path ([Environment]::GetFolderPath('System')) 'WindowsPowerShell\v1.0\powershell.exe'
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
Add-Type -Namespace InstallerTest -Name Paths -MemberDefinition @'
[DllImport("kernel32.dll", CharSet = CharSet.Unicode)] public static extern uint GetLongPathName(string path, System.Text.StringBuilder into, uint size);
[DllImport("kernel32.dll", CharSet = CharSet.Unicode)] public static extern uint GetShortPathName(string path, System.Text.StringBuilder into, uint size);
'@
function Get-LongPath([string]$p) { $b = New-Object Text.StringBuilder 1024; [void][InstallerTest.Paths]::GetLongPathName($p, $b, 1024); "$b" }
function Get-ShortPath([string]$p) { $b = New-Object Text.StringBuilder 1024; [void][InstallerTest.Paths]::GetShortPathName($p, $b, 1024); "$b" }
function Get-Mark([string]$p) { if ([IO.File]::Exists($p)) { (Get-FileHash -LiteralPath $p).Hash } else { 'none' } }
function Get-Bytes([string]$text) { [Text.Encoding]::ASCII.GetBytes($text) }

$guid = [guid]::NewGuid().ToString('n')
$root = Join-Path ([IO.Path]::GetTempPath()) "installer-test-$guid"
New-Item -ItemType Directory $root | Out-Null
# (The installer writes a folder's long spelling.)
$root = Get-LongPath $root
$local = Join-Path $root 'local'
$menuDir = Join-Path $root 'start-menu'
$deskDir = Join-Path $root 'desktop'
$testKey = "HKCU:\Software\BuildZ3R0-test-$guid"
$key = "$testKey\Uninstall"
# What must not change: the real Apps and features entry and the real launcher state.
$realKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\BuildZ3R0'
$realState = Join-Path $env:LOCALAPPDATA 'victory\launcher.json'
$realBefore = "$(Test-Path -LiteralPath $realKey) $(Get-Mark $realState)"
$started = New-Object Collections.Generic.List[object]
$held = $null
$junction = $null
$shell = New-Object -ComObject WScript.Shell

# A program's exit code and output; LOCALAPPDATA is the temporary one, and nothing is typed to it.
function Invoke-Program([string]$exe, [string]$arguments, [string]$cwd = $root, [hashtable]$vars = @{}) {
    $s = Start-Program $exe $arguments $cwd $vars
    $s.P.StandardInput.Close()
    Wait-Program $s
}
# The same, started with its input left open: what it is asked is answered later, as a person would.
function Start-Program([string]$exe, [string]$arguments, [string]$cwd = $root, [hashtable]$vars = @{}) {
    $psi = New-Object Diagnostics.ProcessStartInfo
    $psi.FileName = $exe; $psi.Arguments = $arguments; $psi.WorkingDirectory = $cwd
    $psi.UseShellExecute = $false; $psi.CreateNoWindow = $true
    $psi.RedirectStandardOutput = $true; $psi.RedirectStandardError = $true; $psi.RedirectStandardInput = $true
    $psi.EnvironmentVariables['LOCALAPPDATA'] = $local
    foreach ($k in $vars.Keys) { $psi.EnvironmentVariables[$k] = $vars[$k] }
    $p = [Diagnostics.Process]::Start($psi)
    [pscustomobject]@{ P = $p; Out = $p.StandardOutput.ReadToEndAsync(); Err = $p.StandardError.ReadToEndAsync() }
}
function Wait-Program($s) {
    $p = $s.P
    if (-not $p.WaitForExit(300000)) { try { $p.Kill() } catch { }; return [pscustomobject]@{ Code = 'timeout'; Out = ''; All = '' } }
    $p.WaitForExit()
    [pscustomobject]@{ Code = $p.ExitCode; Out = $s.Out.Result; All = $s.Out.Result + $s.Err.Result }
}
function Format-Argument([string]$s) { if (-not $s -or $s -match '[\s%]') { "`"$s`"" } else { $s } }
# Install-BuildZ3R0.cmd (this one, or an install's) as cmd.exe runs it: never with the real shortcuts or entry.
function Invoke-Installer([string[]]$arguments, [string]$cmd = $installerCmd, [string]$cwd = $root, [string[]]$places = @('-StartMenu', $menuDir, '-Desktop', $deskDir, '-UninstallKey', $key)) {
    $all = @($arguments) + '-Yes' + $places
    Invoke-Program $cmdExe ('/c ""{0}" {1}"' -f $cmd, (($all | ForEach-Object { Format-Argument $_ }) -join ' ')) $cwd
}
# The same with its output in a file, which is read while it runs. Wait-Said waits until it has said something ($pattern)
# so many times: whether it has before it ended, or in a minute.
function Start-Said([string]$line, [string]$cwd = $root) {
    $file = Join-Path $root "said-$([guid]::NewGuid().ToString('n')).txt"
    Start-Program $cmdExe ('/c "{0} > "{1}" 2>&1"' -f $line, $file) $cwd | Add-Member File $file -PassThru
}
function Start-Installer([string[]]$arguments, [string]$cmd = $installerCmd) {
    $all = @($arguments) + '-Yes', '-StartMenu', $menuDir, '-Desktop', $deskDir, '-UninstallKey', $key
    Start-Said ('"{0}" {1}' -f $cmd, (($all | ForEach-Object { Format-Argument $_ }) -join ' '))
}
function Read-Said($s) {
    if (-not [IO.File]::Exists($s.File)) { return '' }
    $r = New-Object IO.StreamReader([IO.File]::Open($s.File, 'Open', 'Read', 'ReadWrite'))
    try { $r.ReadToEnd() } finally { $r.Dispose() }
}
function Wait-Said($s, [string]$pattern, [int]$times = 1) {
    $until = [DateTime]::Now.AddSeconds(60)
    while ($true) {
        $ended = $s.P.HasExited
        if ([regex]::Matches((Read-Said $s), $pattern).Count -ge $times) { return $true }
        if ($ended -or [DateTime]::Now -gt $until) { return $false }
        Start-Sleep -Milliseconds 100
    }
}
function Stop-Started { foreach ($p in $started) { try { $p.Kill(); [void]$p.WaitForExit(10000) } catch { } }; $started.Clear() }
# Every file and folder under one, with the files' hashes: to tell that nothing changed.
function Get-Snapshot([string]$dir) {
    if (-not (Test-Path -LiteralPath $dir)) { return 'none' }
    (@(Get-ChildItem -LiteralPath $dir -Recurse -Force | Sort-Object FullName | ForEach-Object {
        if ($_.PSIsContainer) { "$($_.FullName)\" } else { "$($_.FullName)=$((Get-FileHash -LiteralPath $_.FullName).Hash)" }
    }) -join '|')
}

try {
    # --- The stand-ins -----------------------------------------------------------------------------------------
    # victory.exe: lists one menu row, or sleeps. (Compiled by Windows PowerShell, whatever runs this.)
    $standIn = Join-Path $root 'standin\victory.exe'
    New-Item -ItemType Directory (Split-Path $standIn) | Out-Null
    $source = Join-Path $root 'standin.cs'
    [IO.File]::WriteAllText($source, @'
using System; using System.Threading;
class StandIn {
    static int Main(string[] args) {
        if (args.Length > 0 && args[0] == "menu-items") { Console.Write("VICTORY_VSYNC\tVSYNC\t\tOFF\t1\tON\n"); return 0; }
        if (args.Length > 1 && args[0] == "sleep") Thread.Sleep(int.Parse(args[1]) * 1000);
        return 0;
    }
}
'@)
    $compile = Join-Path $root 'compile.ps1'
    [IO.File]::WriteAllText($compile, 'param($to, $from) Add-Type -OutputType ConsoleApplication -OutputAssembly $to -TypeDefinition ([IO.File]::ReadAllText($from))')
    $r = Invoke-Program $psExe ('-NoProfile -ExecutionPolicy Bypass -File "{0}" "{1}" "{2}"' -f $compile, $standIn, $source)
    if (-not [IO.File]::Exists($standIn)) { throw "The stand-in was not compiled: $($r.All)" }
    # The runtime folder: the two files a release takes, and one it must leave.
    $runtimeDir = Join-Path $root 'runtime'
    New-Item -ItemType Directory $runtimeDir | Out-Null
    foreach ($n in 'D3D12Core.dll', 'd3d12SDKLayers.dll', 'extra.dll') { [IO.File]::WriteAllText((Join-Path $runtimeDir $n), "stand-in $n") }
    function Invoke-MakeRelease([string]$version, [string]$program, [string]$out, [hashtable]$vars = @{}) {
        Invoke-Program $psExe ('-NoProfile -ExecutionPolicy Bypass -File "{0}" -Version {1} -Program "{2}" -Runtime "{3}" -Out "{4}" -AllowDirty' -f (Join-Path $PSScriptRoot 'make-release.ps1'), $version, $program, $runtimeDir, $out) $repo $vars
    }

    # --- make-release.ps1 --------------------------------------------------------------------------------------
    $zips = Join-Path $root 'zips'
    # (A folder of the person's in -Out, named as the release: it stays.)
    New-Item -ItemType Directory "$zips\Build-Z3R0-1.0.0" | Out-Null
    [IO.File]::WriteAllText("$zips\Build-Z3R0-1.0.0\mine.txt", 'mine')
    $r = Invoke-MakeRelease '1.0.0' $standIn $zips
    Check "make-release: the person's folder in -Out, and no staging folder left" "$(Test-Path "$zips\Build-Z3R0-1.0.0\mine.txt") $(@(Get-ChildItem -LiteralPath $zips -Force -Filter '.stage-*').Count)" 'True 0'
    Check 'make-release: exit code' $r.Code "0$(if ($r.Code -ne 0) { " $($r.All)" })"
    $zipA = Join-Path $zips 'Build-Z3R0-1.0.0.zip'
    $z = [IO.Compression.ZipFile]::OpenRead($zipA)
    try { $names = @($z.Entries | ForEach-Object FullName) } finally { $z.Dispose() }
    $roots = 'README.md', 'LICENSE', 'PROVENANCE.md', 'victory.example.toml', '.victory-root'
    $want = @(@(git -C $repo -c core.quotepath=off ls-files) | Where-Object { $_ -match '^[^/]+\.cmd$' -or $roots -ccontains $_ -or $_ -like 'scripts/*' -or $_ -like 'docs/*' }) +
        'target/release/victory.exe', 'target/release/D3D12/D3D12Core.dll', 'target/release/D3D12/d3d12SDKLayers.dll', 'version.txt', 'release-files.txt'
    Check 'make-release: the entries' (@($names | Sort-Object) -join '|') (@($want | Sort-Object) -join '|')
    Check 'make-release: no settings, fetched files, other runtime file or \' @($names | Where-Object { $_ -match '^(victory-(settings|presets|auto)\.|victory\.toml$|amd-sdk/|nvidia-sdk/)|extra\.dll|\\' }).Count 0
    $leaky = Join-Path $root 'leaky.exe'
    [IO.File]::WriteAllBytes($leaky, [byte[]](@([IO.File]::ReadAllBytes($standIn)) + @([Text.Encoding]::Unicode.GetBytes("at $env:USERPROFILE\x"))))
    $r = Invoke-MakeRelease '1.0.1' $leaky (Join-Path $root 'zips-leak')
    Check "make-release: the profile's path refused" "$($r.Code -ne 0) $($r.All -match 'victory\.exe') $(Test-Path (Join-Path $root 'zips-leak\Build-Z3R0-1.0.1.zip'))" 'True True False'
    $profile2 = Join-Path $root ('Jos' + [char]0xE9)
    [IO.File]::WriteAllBytes($leaky, [byte[]](@([IO.File]::ReadAllBytes($standIn)) + @([Text.Encoding]::UTF8.GetBytes("at $profile2\x"))))
    $r = Invoke-MakeRelease '1.0.2' $leaky (Join-Path $root 'zips-leak2') @{ USERPROFILE = $profile2 }
    Check "make-release: a profile's non-ASCII path in UTF-8 refused" "$($r.Code -ne 0) $(Test-Path (Join-Path $root 'zips-leak2\Build-Z3R0-1.0.2.zip'))" 'True False'
    [IO.File]::WriteAllBytes($leaky, [byte[]](@([IO.File]::ReadAllBytes($standIn)) + @([Text.Encoding]::ASCII.GetBytes("at $repo\crates\victory-core"))))
    $r = Invoke-MakeRelease '1.0.3' $leaky (Join-Path $root 'zips-leak3')
    Check "make-release: the tree's own path refused" "$($r.Code -ne 0) $(Test-Path (Join-Path $root 'zips-leak3\Build-Z3R0-1.0.3.zip'))" 'True False'
    # Started from another folder: the tree it belongs to is still the one packed.
    $r = Invoke-Program $psExe ('-NoProfile -ExecutionPolicy Bypass -File "{0}" -Version 1.0.4 -Program "{1}" -Runtime "{2}" -Out zips-elsewhere -AllowDirty' -f (Join-Path $PSScriptRoot 'make-release.ps1'), $standIn, $runtimeDir) $root
    $z = $null; $n = 0
    if (Test-Path "$root\zips-elsewhere\Build-Z3R0-1.0.4.zip") { $z = [IO.Compression.ZipFile]::OpenRead("$root\zips-elsewhere\Build-Z3R0-1.0.4.zip"); try { $n = $z.Entries.Count } finally { $z.Dispose() } }
    Check 'make-release from another folder' "$($r.Code) $n" "0 $($names.Count)"

    # --- Releases made from it -----------------------------------------------------------------------------------
    $base = [ordered]@{}
    $z = [IO.Compression.ZipFile]::OpenRead($zipA)
    try {
        foreach ($e in $z.Entries) { $m = New-Object IO.MemoryStream; $s = $e.Open(); $s.CopyTo($m); $s.Dispose(); $base[$e.FullName.Replace('/', '\')] = $m.ToArray() }
    } finally { $z.Dispose() }
    # The 1.0.0 release with another version, files added (name -> text) and left out; its list names its files,
    # or is $list; $twice is in it twice.
    function New-Release([string]$name, [string]$version, [hashtable]$add = @{}, [string[]]$drop = @(), [string[]]$list, [string]$twice) {
        $e = [ordered]@{}
        foreach ($k in $base.Keys) { if ($drop -notcontains $k) { $e[$k] = $base[$k] } }
        $e['version.txt'] = Get-Bytes "$version`r`n"
        foreach ($k in $add.Keys) { $e[$k] = Get-Bytes $add[$k] }
        if (-not $list) { $list = @(@($e.Keys | Where-Object { $_ -ne 'release-files.txt' }) + 'release-files.txt' | Sort-Object) }
        $e['release-files.txt'] = Get-Bytes (($list -join "`r`n") + "`r`n")
        $path = Join-Path $zips "$name.zip"
        $zip = [IO.Compression.ZipFile]::Open($path, 'Create')
        try {
            foreach ($k in @($e.Keys) + @($twice | Where-Object { $_ })) {
                $s = $zip.CreateEntry($k.Replace('\', '/')).Open(); $s.Write($e[$k], 0, $e[$k].Length); $s.Dispose()
            }
        } finally { $zip.Dispose() }
        $path
    }
    $listOf = { param($names) @(@($names | Where-Object { $_ -ne 'release-files.txt' }) + 'release-files.txt' | Sort-Object) }

    # --- Refused before anything changes -------------------------------------------------------------------------
    $refused = Join-Path $root 'refused'
    New-Item -ItemType Directory $refused | Out-Null
    $outside = Join-Path $refused 'outside.txt'   # what ..\outside.txt names from a folder in $refused
    [IO.File]::WriteAllText($outside, 'sentinel')
    $cases = [ordered]@{
        'a list naming ..\outside.txt' = New-Release 'r-outside' '1.0.0' @{ '..\outside.txt' = 'x' }
        'a list that differs from the entries' = New-Release 'r-list' '1.0.0' -list (& $listOf @($base.Keys | Where-Object { $_ -ne 'LICENSE' }))
        'no Install-BuildZ3R0.cmd' = New-Release 'r-cmd' '1.0.0' -drop 'Install-BuildZ3R0.cmd'
        'no D3D12Core.dll' = New-Release 'r-d3d' '1.0.0' -drop 'target\release\D3D12\D3D12Core.dll'
        'no d3d12SDKLayers.dll' = New-Release 'r-layers' '1.0.0' -drop 'target\release\D3D12\d3d12SDKLayers.dll'
        'no scripts\settings-file.ps1' = New-Release 'r-settings' '1.0.0' -drop 'scripts\settings-file.ps1'
        'no .victory-root' = New-Release 'r-root' '1.0.0' -drop '.victory-root'
        'a version.txt that does not parse' = New-Release 'r-version' 'one'
        'an entry CON.txt' = New-Release 'r-con' '1.0.0' @{ 'docs\CON.txt' = 'x' }
        'an entry with ~' = New-Release 'r-tilde' '1.0.0' @{ 'scripts\LAUNCH~1.PS1' = 'x' }
        'an entry twice' = New-Release 'r-twice' '1.0.0' -twice 'LICENSE'
        'an entry under install-places.txt' = New-Release 'r-places' '1.0.0' @{ 'install-places.txt\x' = 'x' }
        'an entry install-busy.txt' = New-Release 'r-busy' '1.0.0' @{ 'install-busy.txt' = 'x' }
        'an entry under launcher.lock' = New-Release 'r-lock' '1.0.0' @{ 'launcher.lock\x' = 'x' }
        'an entry under victory.toml' = New-Release 'r-toml' '1.0.0' @{ 'victory.toml\x' = 'x' }
    }
    foreach ($what in $cases.Keys) {
        $dir = Join-Path $refused ([guid]::NewGuid().ToString('n'))
        $r = Invoke-Installer @('-Zip', $cases[$what], '-Dir', $dir)
        Check "refused, $what" "$($r.Code -ne 0) $(Test-Path -LiteralPath $dir)" 'True False'
    }
    # A place that holds another program's: a key with another name, one with this name and its own uninstall command, a
    # shortcut. And a key's path that leads elsewhere.
    foreach ($v in @('Other', 'DisplayName', 'Other app'), @('Same', 'DisplayName', 'Build Z3R0'), @('Same', 'UninstallString', 'other.exe')) {
        if (-not (Test-Path "$testKey\$($v[0])")) { New-Item "$testKey\$($v[0])" -Force | Out-Null }
        New-ItemProperty "$testKey\$($v[0])" -Name $v[1] -Value $v[2] | Out-Null
    }
    New-Item -ItemType Directory "$root\menu-other" | Out-Null
    $s = $shell.CreateShortcut("$root\menu-other\Build Z3R0.lnk"); $s.TargetPath = "$env:windir\notepad.exe"; $s.Save()
    $theirs = { "$(@(foreach ($k in Get-Item "$testKey\Other", "$testKey\Same") { $k.GetValueNames() | Sort-Object | ForEach-Object { "$_=$($k.GetValue($_))" } }) -join '|') $(Get-Mark "$root\menu-other\Build Z3R0.lnk")" }
    $before = & $theirs
    foreach ($c in @("another program's key", 'menu5', 'Other'), @("another program's key of this name", 'menu5', 'Same'), @('a key with ..', 'menu5', 'up\..\Escaped'), @("another program's shortcut", 'menu-other', 'Links')) {
        $dir = Join-Path $refused ([guid]::NewGuid().ToString('n'))
        $r = Invoke-Installer @('-Zip', $zipA, '-Dir', $dir) -places @('-StartMenu', "$root\$($c[1])", '-Desktop', "$root\desk5", '-UninstallKey', "$testKey\$($c[2])")
        Check "refused, $($c[0])" "$($r.Code -ne 0) $($r.All -match 'Nothing was changed') $(Test-Path -LiteralPath $dir) $((& $theirs) -ceq $before) $(Test-Path "$testKey\Escaped")" 'True True False True False'
    }
    # Some other folder's release-files.txt: not an install, nothing in it removed.
    $dir = Join-Path $refused 'not-ours'
    New-Item -ItemType Directory $dir | Out-Null
    [IO.File]::WriteAllText("$dir\release-files.txt", "README.md`r`n")
    [IO.File]::WriteAllText("$dir\README.md", 'theirs')
    $r = Invoke-Installer @('uninstall', '-Dir', $dir)
    Check "uninstall refused in a folder with another release-files.txt" "$($r.Code -ne 0) $(Test-Path "$dir\README.md") $(Test-Path "$dir\release-files.txt")" 'True True True'
    # (An alias of a player's file: victory.toml. is victory.toml to Windows.)
    $dir = Join-Path $refused 'kept'
    New-Item -ItemType Directory $dir | Out-Null
    [IO.File]::WriteAllText((Join-Path $dir 'victory.toml'), "# the player's`r`n")
    $before = Get-Snapshot $dir
    $r = Invoke-Installer @('-Zip', (New-Release 'r-alias' '1.0.0' @{ 'victory.toml.' = 'x' }), '-Dir', $dir)
    Check 'refused, an entry victory.toml.' "$($r.Code -ne 0) $((Get-Snapshot $dir) -eq $before)" 'True True'
    $dir = Join-Path $refused 'full'
    New-Item -ItemType Directory (Join-Path $dir 'amd-sdk') | Out-Null
    [IO.File]::WriteAllText((Join-Path $dir 'amd-sdk\x'), 'x'); [IO.File]::WriteAllText((Join-Path $dir 'README.md'), 'mine')
    $before = Get-Snapshot $dir
    $r = Invoke-Installer @('-Zip', $zipA, '-Dir', $dir)
    Check 'refused, a first install into a folder with files' "$($r.Code -ne 0) $((Get-Snapshot $dir) -eq $before)" 'True True'
    $dir = Join-Path $refused 'per%cent'
    $r = Invoke-Installer @('-Zip', $zipA, '-Dir', $dir)
    Check 'refused, a folder with a %' "$($r.Code -ne 0) $(Test-Path -LiteralPath $dir)" 'True False'
    $r = Invoke-Installer @('update', '-Zip', $zipA, '-Dir', (Join-Path $refused 'none'))
    Check 'refused, an update with no install' ($r.Code -ne 0) $true
    # Runs started in the same second draw the same temporary names (%RANDOM% starts from the clock): each still runs.
    $runs = foreach ($n in 1..8) {
        $all = @('update', '-Zip', $zipA, '-Dir', (Join-Path $refused "none$n"), '-Yes', '-StartMenu', $menuDir, '-Desktop', $deskDir, '-UninstallKey', $key)
        $s = Start-Program $cmdExe ('/c ""{0}" {1}"' -f $installerCmd, (($all | ForEach-Object { Format-Argument $_ }) -join ' '))
        $s.P.StandardInput.Close(); $s
    }
    $got = @($runs | ForEach-Object { $w = Wait-Program $_; "$($w.Code)$(if ($w.All -notmatch 'There is no install') { " $($w.All)" })" }) -join ','
    Check 'eight runs started at once each refuse on their own' $got '1,1,1,1,1,1,1,1'
    Check 'refused: the file outside' ([IO.File]::ReadAllText($outside)) 'sentinel'

    # --- One install: install, update, refusals, a run cut short, uninstall ------------------------------------
    $inst = Join-Path $root 'inst'
    $v100 = New-Release 'v100' '1.0.0' @{ 'docs\only-in-1.0.txt' = 'old' }
    $v110 = New-Release 'v110' '1.1.0' @{ 'docs\turn' = 'a file' }
    $v120 = New-Release 'v120' '1.2.0' @{ 'docs\new-in-1.2.txt' = 'new'; 'VIctory-Launcher.cmd' = [Text.Encoding]::ASCII.GetString($base['VIctory-Launcher.cmd']) + "rem 1.2.0`r`n" }
    $menuLink = Join-Path $menuDir 'Build Z3R0.lnk'
    $deskLink = Join-Path $deskDir 'Build Z3R0.lnk'
    $r = Invoke-Installer @('-Zip', $v100, '-Dir', $inst)
    Check 'install 1.0.0: exit code' $r.Code "0$(if ($r.Code -ne 0) { " $($r.All)" })"
    Check 'install 1.0.0: version.txt' ([IO.File]::ReadAllText("$inst\version.txt").Trim()) '1.0.0'
    Check 'install 1.0.0: every listed file there' @([IO.File]::ReadAllLines("$inst\release-files.txt") | Where-Object { $_ -and -not [IO.File]::Exists((Join-Path $inst $_)) }).Count 0
    foreach ($l in $menuLink, $deskLink) {
        $s = $shell.CreateShortcut($l)
        Check "install 1.0.0: shortcut in $(Split-Path (Split-Path $l) -Leaf)" "$([IO.File]::Exists($l)) $($s.TargetPath)|$($s.WorkingDirectory)" "True $inst\VIctory-Launcher.cmd|$inst"
    }
    $k = Get-ItemProperty -LiteralPath $key
    Check 'install 1.0.0: entry' "$($k.DisplayName)|$($k.DisplayVersion)|$($k.InstallLocation)" "Build Z3R0|1.0.0|$inst"
    Check 'install 1.0.0: uninstall command' $k.UninstallString "`"$cmdExe`" /c `"`"$inst\Install-BuildZ3R0.cmd`" uninstall`""

    # What the player has, which no update touches.
    $player = 'victory-settings.txt', 'victory-presets.txt', 'victory-auto.txt', 'victory.toml'
    foreach ($n in $player) { [IO.File]::WriteAllText((Join-Path $inst $n), "# the player's $n`r`n") }
    New-Item -ItemType Directory "$inst\amd-sdk", "$local\victory\cache\shaders" -Force | Out-Null
    [IO.File]::WriteAllText("$inst\amd-sdk\x.dll", 'fetched')
    [IO.File]::WriteAllText("$local\victory\launcher.json", '{"console":"series-s","fps":120,"mods":["one"]}')
    [void](New-Item -ItemType Directory -Force "$local\victory\mods\one", "$local\victory\mods\two"); [IO.File]::WriteAllText("$local\victory\mods\one\x.bin", 'x')
    [IO.File]::WriteAllText("$local\victory\cache\shaders\x", 'cache')
    function Get-PlayerMarks { (@($player | ForEach-Object { Join-Path $inst $_ }) + "$inst\amd-sdk\x.dll", "$local\victory\launcher.json", "$local\victory\cache\shaders\x" | ForEach-Object { Get-Mark $_ }) -join ',' }
    $marks = Get-PlayerMarks

    # (A file of the player's at the name the installer once used for its temporary file: left as it is.)
    [IO.File]::WriteAllText("$inst\version.txt.new", 'the player''s')
    $r = Invoke-Installer @('update', '-Zip', $v110, '-Dir', $inst)
    Check 'update to 1.1.0: exit code' $r.Code "0$(if ($r.Code -ne 0) { " $($r.All)" })"
    Check "update to 1.1.0: the player's version.txt.new" ([IO.File]::ReadAllText("$inst\version.txt.new")) "the player's"
    Remove-Item -LiteralPath "$inst\version.txt.new"
    Check 'update to 1.1.0: version.txt and entry' "$([IO.File]::ReadAllText("$inst\version.txt").Trim()) $((Get-ItemProperty -LiteralPath $key).DisplayVersion)" '1.1.0 1.1.0'
    Check 'update to 1.1.0: the file only 1.0.0 had' (Test-Path "$inst\docs\only-in-1.0.txt") $false
    Check "update to 1.1.0: the player's files" (Get-PlayerMarks) $marks

    $before = Get-Snapshot $inst
    $r = Invoke-Installer @('update', '-Zip', $v110, '-Dir', $inst)
    Check 'the same release again' "$($r.Code) $($r.All -match 'up to date') $((Get-Snapshot $inst) -eq $before)" '0 True True'

    function Test-Refused([string]$what, [string[]]$arguments, [string]$says) {
        $before = Get-Snapshot $inst
        $version = "$((Get-ItemProperty -LiteralPath $key).DisplayVersion)"
        $r = Invoke-Installer $arguments
        Check "$what`: refused" "$($r.Code -ne 0) $($r.All -match $says)" 'True True'
        Check "$what`: nothing changed" "$((Get-Snapshot $inst) -eq $before) $((Get-ItemProperty -LiteralPath $key).DisplayVersion)" "True $version"
    }
    Test-Refused 'an older release' @('update', '-Zip', $v100, '-Dir', $inst) 'older'
    Test-Refused 'a file of the installed release turned into a folder' @('update', '-Zip', (New-Release 'v130-turn' '1.3.0' @{ 'docs\turn\y.md' = 'a folder now' }), '-Dir', $inst) 'both as a file and as a folder'
    Test-Refused 'a release without scripts\card-lost.ps1' @('update', '-Zip', (New-Release 'v130-nocard' '1.3.0' -drop 'scripts\card-lost.ps1'), '-Dir', $inst) 'card-lost'
    $listFile = "$inst\release-files.txt"
    $list = [IO.File]::ReadAllBytes($listFile)
    [IO.File]::AppendAllText($listFile, "..\outside.txt`r`n")
    [IO.File]::WriteAllText("$root\outside.txt", 'sentinel')
    Test-Refused 'an installed list naming ..\outside.txt' @('update', '-Zip', $v120, '-Dir', $inst) 'outside'
    Check 'an installed list naming ..\outside.txt: the file outside' ([IO.File]::ReadAllText("$root\outside.txt")) 'sentinel'
    [IO.File]::WriteAllBytes($listFile, $list)
    [IO.File]::WriteAllText("$inst\docs\new-in-1.2.txt", 'mine')
    Test-Refused 'a new file the player has' @('update', '-Zip', $v120, '-Dir', $inst) "not the installer's"
    Remove-Item -LiteralPath "$inst\docs\new-in-1.2.txt"
    New-Item -ItemType Directory "$inst\docs\new-in-1.2.txt" | Out-Null
    Test-Refused 'a new file where the player has a folder' @('update', '-Zip', $v120, '-Dir', $inst) 'is a folder'
    Remove-Item -LiteralPath "$inst\docs\new-in-1.2.txt"
    $started.Add((Start-Process -FilePath "$inst\target\release\victory.exe" -ArgumentList 'sleep', '120' -WindowStyle Hidden -PassThru))
    Test-Refused 'with the program running from the install' @('update', '-Zip', $v120, '-Dir', $inst) 'close it'
    Stop-Started

    # One run at a time on a folder, whichever spelling: the lock held here, the folder given otherwise.
    $hash = [Security.Cryptography.SHA1]::Create().ComputeHash([Text.Encoding]::UTF8.GetBytes($inst.ToLowerInvariant()))
    $held = New-Object Threading.Mutex($true, ('Local\BuildZ3R0-' + (-join ($hash | ForEach-Object { $_.ToString('x2') }))))
    $short = Get-ShortPath $inst
    if ($short -and $short -ne $inst) {
        $r = Invoke-Installer @('update', '-Zip', $v120, '-Dir', $short)
        Check 'the lock held, the 8.3 spelling' "$($r.Code -ne 0) $($r.All -match 'Another run')" 'True True'
    } else { Write-Host 'note: this volume has no 8.3 names: the 8.3 spelling is not checked' }
    $junction = Join-Path $root 'junction'
    [void](& $cmdExe /c mklink /J "$junction" "$root")
    $r = Invoke-Installer @('update', '-Zip', $v120, '-Dir', (Join-Path $junction 'inst'))
    Check 'the lock held, through a junction' "$($r.Code -ne 0) $($r.All -match 'Another run')" 'True True'
    $held.ReleaseMutex(); $held.Dispose(); $held = $null
    [void](& $cmdExe /c rmdir "$junction"); $junction = $null

    # A run cut short (a file it must write over is held open), then run again.
    $oldList = @([IO.File]::ReadAllLines($listFile) | Where-Object { $_ })
    $z = [IO.Compression.ZipFile]::OpenRead($v120)
    try { $newList = @($z.Entries | ForEach-Object { $_.FullName.Replace('/', '\') }) } finally { $z.Dispose() }
    $open = [IO.File]::Open("$inst\README.md", 'Open', 'Read', 'None')
    try { $r = Invoke-Installer @('update', '-Zip', $v120, '-Dir', $inst) } finally { $open.Dispose() }
    Check 'cut short: exit code' ($r.Code -ne 0) $true
    Check 'cut short: version.txt' ([IO.File]::ReadAllText("$inst\version.txt").Trim()) '1.1.0'
    Check 'cut short: the list names both releases' (@([IO.File]::ReadAllLines($listFile) | Where-Object { $_ }) -join '|') (@(@($oldList) + @($newList) | Sort-Object -Unique) -join '|')
    # Nothing starts from it and each start says why, also with the script it leads to moved away. (The title named here is
    # not there, and PLAY_FRAMEGEN.cmd is given no mode: nothing could start one without the marker either.)
    Check "cut short: the marker, and 1.2.0's VIctory-Launcher.cmd" "$(Test-Path "$inst\install-busy.txt") $([IO.File]::ReadAllText("$inst\VIctory-Launcher.cmd").Contains('rem 1.2.0'))" 'True True'
    $marked = 'Aninstallerrunisstillgoingordidnotfinish\.Whennoneisopen,runInstall-BuildZ3R0\.cmdagaintorepairthisinstall\.'
    $job = Join-Path $root 'job.json'
    [IO.File]::WriteAllText($job, '{"title":"test","kind":"none"}')
    $psLine = '-NoProfile -ExecutionPolicy Bypass -File "' + $inst + '\scripts\{0}" {1}'
    $starts = @(
        @{ What = 'launcher.ps1 -Job'; Exe = $psExe; Line = $psLine -f 'launcher.ps1', "-Job `"$job`""; Code = 1 }
        @{ What = 'launcher.ps1 -Picture'; Exe = $psExe; Line = $psLine -f 'launcher.ps1', "-Picture `"$root\cut.png`""; Code = 1 }
        @{ What = 'play-foxhound.ps1'; Exe = $psExe; Line = $psLine -f 'play-foxhound.ps1', "-Exe `"$root\none\x.exe`""; Code = 1 }
        @{ What = 'play.ps1'; Exe = $psExe; Line = $psLine -f 'play.ps1', "-Build release -Exe `"$root\none\x.exe`""; Code = 1 }
        @{ What = 'play-framegen.ps1'; Exe = $psExe; Line = $psLine -f 'play-framegen.ps1', "-GameDir `"$root\none`""; Code = 1 }
        @{ What = 'Play-VIctory.cmd'; Exe = $cmdExe; Line = "/c `"`"$inst\Play-VIctory.cmd`"`""; Code = 2 }
        @{ What = 'VIctory-Launcher.cmd check'; Exe = $cmdExe; Line = "/c `"`"$inst\VIctory-Launcher.cmd`" check`""; Code = 1; Away = 'launcher.ps1' }
        @{ What = 'PLAY_FRAMEGEN.cmd'; Exe = $cmdExe; Line = "/c `"`"$inst\PLAY_FRAMEGEN.cmd`"`""; Code = 1; Away = 'play-framegen.ps1' }
    )
    foreach ($s in $starts) {
        if ($s.Away) { Move-Item -LiteralPath "$inst\scripts\$($s.Away)" "$root\away.ps1" }
        try { $r = Invoke-Program $s.Exe $s.Line $inst @{ VICTORY_GAME_DIR = "$root\none" } } finally { if ($s.Away) { Move-Item -LiteralPath "$root\away.ps1" "$inst\scripts\$($s.Away)" } }
        # (Compared without spaces: PowerShell breaks an error's lines at the console's width.)
        Check "cut short: $($s.What)" "$($r.Code) $(($r.All -replace '\s') -match $marked) $($r.All -match 'Not found|Choose')" "$($s.Code) True False"
    }
    Check 'cut short: the job file, and no picture' "$(Test-Path $job) $(Test-Path "$root\cut.png")" 'True False'
    Move-Item -LiteralPath "$inst\scripts\settings-file.ps1" "$root\away.ps1"
    try { $r = Invoke-Program $psExe ($psLine -f 'launcher.ps1', '-Check') $inst } finally { Move-Item -LiteralPath "$root\away.ps1" "$inst\scripts\settings-file.ps1" }
    Check 'cut short: launcher.ps1 -Check' "$($r.Code) $($r.All.Trim() -replace '\s+', ' ')" '0 Install : not whole (an installer run is still going or did not finish) Program : missing'
    $r = Invoke-Installer @('update', '-Zip', $v120, '-Dir', $inst)
    Check 'run again after it: the marker' (Test-Path "$inst\install-busy.txt") $false
    Check 'run again after it' "$($r.Code) $([IO.File]::ReadAllText("$inst\version.txt").Trim()) $(Test-Path "$inst\docs\new-in-1.2.txt") $(Test-Path "$inst\docs\turn")" '0 1.2.0 True False'
    Check "run again after it: the player's files" (Get-PlayerMarks) $marks
    # Cut short after version.txt was written: the same version is installed again.
    [IO.File]::WriteAllText("$inst\install-busy.txt", 'x')
    $r = Invoke-Installer @('update', '-Zip', $v120, '-Dir', $inst)
    Check 'the same release again, with the marker' "$($r.Code) $($r.All -match 'up to date') $(Test-Path "$inst\install-busy.txt")" '0 False False'

    # A launcher that no command line shows: a script calls it, with a job of no kind, which waits for Enter, and goes on
    # after it. An update waits for the launcher, not for the script.
    [IO.File]::WriteAllText($job, '{"title":"test","kind":"none"}')
    [IO.File]::WriteAllText("$root\host.ps1", "& '$inst\scripts\launcher.ps1' -Job '$job'`r`nStart-Sleep 120")
    $caller = Start-Program $psExe ('-NoProfile -ExecutionPolicy Bypass -File "{0}"' -f "$root\host.ps1")
    $started.Add($caller.P)
    $until = [DateTime]::Now.AddSeconds(60)
    while ((Test-Path $job) -and [DateTime]::Now -lt $until) { Start-Sleep -Milliseconds 100 }
    $s = Start-Installer @('update', '-Zip', $v120, '-Dir', $inst)
    $waited = Wait-Said $s 'Waiting for a launcher \(launcher\.lock\) to close'
    $caller.P.StandardInput.WriteLine('')
    $r = Wait-Program $s
    Check 'an update with a launcher called by a script' "$waited $($r.Code) $((Read-Said $s) -match 'up to date') $($caller.P.HasExited)" 'True 0 True False'
    Stop-Started

    # The launcher's start-up over a row the Settings page saved (as Save writes it).
    . (Join-Path $PSScriptRoot 'settings-file.ps1')
    Write-SettingsFile "$inst\victory-settings.txt" ([ordered]@{ VICTORY_MENU_FPS = '60'; VICTORY_MENU_FSR = 'quality'; VICTORY_MENU_FRAMEGEN = '2' })
    $r = Invoke-Program $psExe ('-NoProfile -ExecutionPolicy Bypass -File "{0}" -Check' -f "$inst\scripts\launcher.ps1") $inst
    Check 'the launcher after a saved row' "$($r.Out -match 'Choices\s+: series-s\|.*\|v=1\.2\.0, frame rate 60') $($r.Out -match 'Install\s+: version 1\.2\.0')" 'True True'
    Check 'the launcher with a mod on' ($r.Out -match 'Mods\s+: 1 on, 2 there') $true
    Check "the launcher with AMD's files missing" ($r.Out -match "Note\s+: AMD's files are missing: .* own upscaling, and frame generation will be off\.") $true
    # An install whose version.txt is not there (a first install cut short): not whole, nothing to start.
    Move-Item -LiteralPath "$inst\version.txt" "$root\version.txt.away"
    $r = Invoke-Program $psExe ('-NoProfile -ExecutionPolicy Bypass -File "{0}" -Check' -f "$inst\scripts\launcher.ps1") $inst
    Move-Item -LiteralPath "$root\version.txt.away" "$inst\version.txt"
    Check 'the launcher without version.txt' "$($r.Out -match 'Install\s+: not whole') $($r.Out -match 'Program\s+: missing')" 'True True'
    # The installed launcher's window, its Settings page and the release notes, drawn into pictures (as a start
    # builds them; -Check stops before).
    $stateBefore = Get-Mark "$local\victory\launcher.json"
    foreach ($page in 'main', 'settings', 'mods', 'notes') {
        $png = Join-Path $root "$page.png"
        $r = Invoke-Program $psExe ('-NoProfile -ExecutionPolicy Bypass -File "{0}" -Picture "{1}" -Page {2} -Offer "{{\"version\":\"9.9.9\",\"notes\":\"x\"}}"' -f "$inst\scripts\launcher.ps1", $png, $page) $inst
        Check "the launcher: a picture of $page" "$($r.Code) $([IO.File]::Exists($png))" "0 True$(if ($r.Code -ne 0) { " $($r.All)" })"
    }
    Check 'the launcher: a picture saves no choices' (Get-Mark "$local\victory\launcher.json") $stateBefore

    # A launcher window open (a Windows PowerShell running the install's launcher.ps1): no uninstall.
    $started.Add((Start-Process -FilePath $psExe -ArgumentList '-NoProfile', '-Command', ('Start-Sleep 120 # -File "{0}\scripts\launcher.ps1"' -f $inst) -WindowStyle Hidden -PassThru))
    Start-Sleep -Seconds 2
    $before = Get-Snapshot $inst
    $r = Invoke-Installer @('uninstall', '-Dir', $inst)
    Check 'uninstall with a launcher open' "$($r.Code -ne 0) $($r.All -match 'the launcher') $((Get-Snapshot $inst) -eq $before)" 'True True True'
    Stop-Started

    # A launcher opened after the first check, while the installer waits at its question: the check made again right
    # before the first change stops it. A stand-in runs before the installer starts, so its first check sees it and
    # says "Waiting for"; it is closed 6 s after the run takes the folder's lock, that check passes, and 6 s later a new
    # one starts and the question is answered. Only the check made again can say "Waiting for" a second time (the
    # question itself prints nothing when the input is redirected). shortcut: timed, so a slow PC can make it fail
    # (one "Waiting for"), never pass without that check.
    $lockName = 'Local\BuildZ3R0-' + (-join ([Security.Cryptography.SHA1]::Create().ComputeHash([Text.Encoding]::UTF8.GetBytes($inst.ToLowerInvariant())) | ForEach-Object { $_.ToString('x2') }))
    $standIn = { $p = Start-Process -FilePath $psExe -ArgumentList '-NoProfile', '-Command', ('Start-Sleep 120 # -File "{0}\scripts\launcher.ps1"' -f $inst) -WindowStyle Hidden -PassThru; $started.Add($p); $p.Id }
    # The shortcuts' files and the uninstall entry's values with their kinds, compared with case (-ceq).
    $places = {
        $k = Get-Item -LiteralPath $key -ErrorAction SilentlyContinue
        $values = if ($k) { @($k.GetValueNames() | Sort-Object | ForEach-Object { "$_=$($k.GetValueKind($_)):$($k.GetValue($_))" }) -join '|' } else { 'none' }
        "$(Get-Snapshot $menuDir)|$(Get-Snapshot $deskDir)|$values"
    }
    $asked = @(
        @{ What = 'install over it (unpacked, then checked again)'; Arguments = @('-Zip', $v100, '-Dir', $inst); Answers = @('y') }
        @{ What = 'uninstall'; Arguments = @('uninstall', '-Dir', $inst); Answers = @('y', 'n') }
    )
    foreach ($a in $asked) {
        $before = Get-Snapshot $inst; $placesBefore = & $places
        $all = @($a.Arguments) + @('-StartMenu', $menuDir, '-Desktop', $deskDir, '-UninstallKey', $key)
        $firstId = & $standIn
        $s = Start-Program $cmdExe ('/c ""{0}" {1}"' -f $installerCmd, (($all | ForEach-Object { Format-Argument $_ }) -join ' '))
        $m = $null; $until = [DateTime]::Now.AddSeconds(60)
        while (-not [Threading.Mutex]::TryOpenExisting($lockName, [ref]$m) -and -not $s.P.HasExited -and [DateTime]::Now -lt $until) { Start-Sleep -Milliseconds 100 }
        if ($m) { $m.Dispose() }
        Start-Sleep -Seconds 6
        Stop-Started
        Start-Sleep -Seconds 6
        $secondId = & $standIn
        foreach ($answer in $a.Answers) { $s.P.StandardInput.WriteLine($answer) }
        $s.P.StandardInput.Close()
        $r = Wait-Program $s
        Stop-Started
        # The first check waited for the first stand-in, then the check made again for the second, which it refused.
        $waits = "$($r.All -match "Waiting for the launcher \($firstId\) to close[\s\S]*Waiting for the launcher \($secondId\) to close") $($r.All -match "\(the launcher \($secondId\)\): close it")"
        Check "$($a.What) with a launcher opened at its question" "$waits $($r.Code -ne 0) $((Get-Snapshot $inst) -ceq $before) $((& $places) -ceq $placesBefore)" "True True True True True$(if ($waits -ne 'True True') { " $($r.All)" })"
    }

    # Uninstall by the install's own copy (as Apps and features does), keeping the settings.
    $marks = (@($player | ForEach-Object { Get-Mark (Join-Path $inst $_) }) -join ',')
    $r = Invoke-Installer @('uninstall') "$inst\Install-BuildZ3R0.cmd"
    Check 'uninstall: exit code' $r.Code "0$(if ($r.Code -ne 0) { " $($r.All)" })"
    Check 'uninstall: no batch error' ($r.All -match 'cannot be found|cannot find the batch') $false
    Check 'uninstall: what is left' (@(Get-ChildItem -LiteralPath $inst -Force | ForEach-Object Name | Sort-Object) -join ',') (@($player | Sort-Object) -join ',')
    Check "uninstall: the player's files" (@($player | ForEach-Object { Get-Mark (Join-Path $inst $_) }) -join ',') $marks
    Check 'uninstall: shortcuts and entry' "$(Test-Path $menuLink) $(Test-Path $deskLink) $(Test-Path -LiteralPath $key)" 'False False False'
    Check 'uninstall: launcher state and cache' "$(Test-Path "$local\victory\launcher.json") $(Test-Path "$local\victory\cache\shaders\x")" 'True True'
    # The same install and uninstall, held at the shortcuts and the entry by this script (as another run would). Every step
    # waits for what the installer says, so it is known where it is: at the check before the changes; at the running check
    # after it, which a launcher opened here holds up; and at the shortcuts, its files copied.
    $another = 'Waiting for another run of the installer'
    $held = New-Object Threading.Mutex($true, 'Local\BuildZ3R0-places')
    $s = Start-Installer @('-Zip', $v120, '-Dir', $inst)
    $steps = @(Wait-Said $s $another)
    $open = $null; try { $open = [IO.File]::Open("$inst\launcher.lock", 'OpenOrCreate', 'Read', 'ReadWrite') } catch { $steps += 'launcher.lock taken' }
    $held.ReleaseMutex()
    $steps += Wait-Said $s 'Waiting for a launcher \(launcher\.lock\) to close'
    [void]$held.WaitOne(60000)
    if ($open) { $open.Dispose() }
    $steps += Wait-Said $s $another 2
    Check 'an install held at the shortcuts: it waited' "$steps" "True True True$(if ("$steps" -ne 'True True True') { " $(Read-Said $s)" })"
    Check 'an install held at the shortcuts: none made' "$(Test-Path $menuLink) $(Test-Path $deskLink) $(Test-Path -LiteralPath $key)" 'False False False'
    [IO.File]::WriteAllText($job, '{"title":"test","kind":"none"}')
    $r = Invoke-Program $psExe ($psLine -f 'launcher.ps1', "-Job `"$job`"") $inst
    Check 'an install held at the shortcuts: a launcher' "$($r.Code) $($r.All -match 'The installer is changing this install right now') $(Test-Path $job)" '1 True True'
    $held.ReleaseMutex()
    $r = Wait-Program $s
    Check 'an install held at the shortcuts: freed' "$(Test-Path $menuLink) $(Test-Path $deskLink) $(Test-Path -LiteralPath $key) $(@(Get-ChildItem -LiteralPath $inst -Force | Where-Object { $_.Name -in 'install-busy.txt', 'launcher.lock' }).Count)" 'True True True 0'
    Check 'install again over the kept files' "$($r.Code) $((@($player | ForEach-Object { Get-Mark (Join-Path $inst $_) }) -join ',') -eq $marks)" '0 True'
    [void]$held.WaitOne(60000)
    $s = Start-Installer @('uninstall', '-RemoveSettings') "$inst\Install-BuildZ3R0.cmd"
    Check 'an uninstall held at the shortcuts' "$(Wait-Said $s $another) $(Test-Path $menuLink) $(Test-Path $deskLink) $(Test-Path -LiteralPath $key)" 'True True True True'
    $held.ReleaseMutex(); $held.Dispose(); $held = $null
    $r = Wait-Program $s
    Check 'an uninstall held at the shortcuts: freed' "$(Test-Path $menuLink) $(Test-Path $deskLink) $(Test-Path -LiteralPath $key)" 'False False False'
    Check 'uninstall with the settings' "$($r.Code) $(Test-Path $inst) $(Test-Path "$local\victory\launcher.json") $(Test-Path "$local\victory\cache\shaders\x")" '0 False False True'

    # --- Other places, relative paths, check -------------------------------------------------------------------
    $inst2 = Join-Path $root 'inst2'; $menu2 = Join-Path $root 'menu2'; $desk2 = Join-Path $root 'desk2'; $key2 = "$testKey\Uninstall2"
    $elsewhere = Join-Path $root 'elsewhere'
    New-Item -ItemType Directory $elsewhere | Out-Null
    $r = Invoke-Installer @('-Zip', $zipA, '-Dir', $inst2) -places @('-StartMenu', $menu2, '-Desktop', $desk2, '-UninstallKey', $key2)
    Check 'install with its own places' "$($r.Code) $(Test-Path "$menu2\Build Z3R0.lnk") $(Test-Path "$desk2\Build Z3R0.lnk") $(Test-Path -LiteralPath $key2)" '0 True True True'
    $s = $shell.CreateShortcut("$elsewhere\Build Z3R0.lnk"); $s.TargetPath = "$inst2\VIctory-Launcher.cmd"; $s.Save()
    # An uninstall stopped by a file in use keeps what runs it again: the entry, the shortcuts, the installer, the list.
    $open = [IO.File]::Open("$inst2\README.md", 'Open', 'Read', 'None')
    try { $r = Invoke-Installer @('uninstall', '-Dir', $inst2) -places @('-StartMenu', $menu2, '-Desktop', $desk2, '-UninstallKey', $key2) } finally { $open.Dispose() }
    Check 'uninstall stopped by a file in use' "$($r.Code -ne 0) $(Test-Path -LiteralPath $key2) $(Test-Path "$menu2\Build Z3R0.lnk") $(Test-Path "$desk2\Build Z3R0.lnk") $(Test-Path "$inst2\Install-BuildZ3R0.cmd") $(Test-Path "$inst2\release-files.txt")" 'True True True True True True'
    # The same with a settings file in use, the settings asked to go: the program goes, the rest stays.
    [IO.File]::WriteAllText("$inst2\victory-settings.txt", "VICTORY_MENU_FPS=60`r`n")
    $open = [IO.File]::Open("$inst2\victory-settings.txt", 'Open', 'Read', 'None')
    try { $r = Invoke-Installer @('uninstall', '-RemoveSettings', '-Dir', $inst2) -places @('-StartMenu', $menu2, '-Desktop', $desk2, '-UninstallKey', $key2) } finally { $open.Dispose() }
    Check 'uninstall stopped by a settings file in use' "$($r.Code -ne 0) $(Test-Path "$inst2\README.md") $(Test-Path -LiteralPath $key2) $(Test-Path "$menu2\Build Z3R0.lnk") $(Test-Path "$desk2\Build Z3R0.lnk") $(Test-Path "$inst2\Install-BuildZ3R0.cmd") $(Test-Path "$inst2\release-files.txt")" 'True False True True True True True'
    $r = Invoke-Program $cmdExe "/c `"`"$inst2\VIctory-Launcher.cmd`" check`""
    Check 'uninstall stopped: the marker, and what the launcher says' "$(Test-Path "$inst2\install-busy.txt") $(($r.All -replace '\s') -match $marked)" 'True True'
    # The registered command itself, from another folder, told to ask nothing (and finishing that uninstall).
    $u = "$((Get-ItemProperty -LiteralPath $key2).UninstallString)"
    $at = $u.IndexOf('" ')
    $r = Invoke-Program $u.Substring(1, $at - 1) ($u.Substring($at + 2).TrimEnd('"') + ' -Yes -RemoveSettings"') $elsewhere
    Check 'the registered uninstall' "$($r.Code) $(Test-Path $inst2) $(Test-Path "$menu2\Build Z3R0.lnk") $(Test-Path "$desk2\Build Z3R0.lnk") $(Test-Path -LiteralPath $key2) $(Test-Path "$elsewhere\Build Z3R0.lnk")" '0 False False False False True'
    Check 'the registered uninstall: no batch error' ($r.All -match 'cannot be found|cannot find the batch') $false

    # Two installs with the same places: the second takes the entry and the shortcuts over, an update of the first
    # leaves them to it, and uninstalling the first leaves them too.
    $instA = Join-Path $root 'inst (a) & co'; $instB = Join-Path $root 'inst-b'
    $menuAB = Join-Path $root 'menu-ab'; $deskAB = Join-Path $root 'desk-ab'; $keyAB = "$testKey\UninstallAB"
    $placesAB = @('-StartMenu', $menuAB, '-Desktop', $deskAB, '-UninstallKey', $keyAB)
    $codes = @(
        (Invoke-Installer @('-Zip', $zipA, '-Dir', $instA) -places $placesAB).Code
        (Invoke-Installer @('-Zip', $zipA, '-Dir', $instB) -places $placesAB).Code
        (Invoke-Installer @('update', '-Zip', $v110, '-Dir', $instA) -places $placesAB).Code
    ) -join ','
    $k = Get-ItemProperty -LiteralPath $keyAB
    Check 'an update of the first of two installs' "$codes $($k.InstallLocation)|$($k.DisplayVersion) $($shell.CreateShortcut("$menuAB\Build Z3R0.lnk").TargetPath) $([IO.File]::ReadAllText("$instA\version.txt").Trim())" "0,0,0 $instB|1.0.0 $instB\VIctory-Launcher.cmd 1.1.0"
    # The first is uninstalled with three notices of a run cut short left open: from a shortcut (a window that shows for a
    # moment; the folder's name is one cmd has to be given in quotes), and from the install's own folder. None may keep
    # the folder. (Without the two scripts nothing else opens.)
    Remove-Item -LiteralPath "$instA\scripts\launcher.ps1", "$instA\scripts\play-framegen.ps1"
    [IO.File]::WriteAllText("$instA\install-busy.txt", 'x')
    $s = $shell.CreateShortcut("$root\notice.lnk"); $s.TargetPath = "$instA\VIctory-Launcher.cmd"; $s.WorkingDirectory = $instA; $s.WindowStyle = 7; $s.Save()
    Start-Process "$root\notice.lnk"
    $open = foreach ($line in "`"$instA\PLAY_FRAMEGEN.cmd`"", "`"$instA\VIctory-Launcher.cmd`" check") {
        $s = Start-Said $line $instA; $started.Add($s.P)
        Wait-Said $s 'repair this install\.\s+\S'   # (at its "Press any key")
    }
    $until = [DateTime]::Now.AddSeconds(30)
    do {
        $window = @(Get-CimInstance Win32_Process -Filter "Name='cmd.exe'" | Where-Object { "$($_.CommandLine)".Contains("@`"$instA\VIctory-Launcher.cmd`" check") })
        Start-Sleep -Milliseconds 200
    } while (-not $window.Count -and [DateTime]::Now -lt $until)
    foreach ($w in $window) { $started.Add((Get-Process -Id $w.ProcessId)) }
    Remove-Item -LiteralPath "$instA\install-busy.txt"
    $r = Invoke-Installer @('uninstall', '-Dir', $instA) -places $placesAB
    Check 'uninstalling with three notices open' "$open $($window.Count) $(@($started | Where-Object { $_.HasExited }).Count)" 'True True 1 0'
    Stop-Started
    Check 'uninstalling the first of two installs' "$($r.Code) $(Test-Path $instA) $(Test-Path -LiteralPath $keyAB) $(Test-Path "$menuAB\Build Z3R0.lnk") $(Test-Path "$deskAB\Build Z3R0.lnk")" '0 False True True True'
    # (An empty key is not known to be the installer's: it stays.)
    Remove-ItemProperty -Path $keyAB -Name *
    $r = Invoke-Installer @('uninstall', '-Dir', $instB) -places $placesAB
    Check 'uninstalling the second, its key emptied' "$($r.Code) $(Test-Path $instB) $(Test-Path -LiteralPath $keyAB) $(Test-Path "$menuAB\Build Z3R0.lnk") $(Test-Path "$deskAB\Build Z3R0.lnk")" '0 False True False False'

    # A first install cut short twice: before its list had its name (and with only a name in the key), then at the second
    # shortcut (a file is where its folder goes). The next run, told other places, finishes in the first ones.
    $inst3 = "$root\inst3"; $menu3 = Join-Path $root 'menu3'; $desk3 = Join-Path $root 'desk3'; $key3 = "$testKey\Uninstall3"
    New-Item -ItemType Directory $inst3 | Out-Null
    [IO.File]::WriteAllText("$inst3\release-files.txt.$('0123456789abcdef' * 2).new", 'x')
    New-Item $key3 -Force | Out-Null; New-ItemProperty $key3 -Name DisplayName -Value 'Build Z3R0' | Out-Null
    [IO.File]::WriteAllText($desk3, 'a file')
    $r = Invoke-Installer @('-Zip', $zipA, '-Dir', $inst3) -places @('-StartMenu', $menu3, '-Desktop', $desk3, '-UninstallKey', $key3)
    $named = if (Test-Path "$inst3\install-places.txt") { [IO.File]::ReadAllLines("$inst3\install-places.txt") -join '|' }
    Check 'a first install cut short at the second shortcut' "$($r.Code -ne 0) $(Test-Path "$menu3\Build Z3R0.lnk") $named" "True True key=$key3|shortcut=$menu3\Build Z3R0.lnk|shortcut=$desk3\Build Z3R0.lnk"
    Remove-Item -LiteralPath $desk3
    $r = Invoke-Installer @('-Zip', 'Build-Z3R0-1.0.0.zip', '-Dir', '..\inst3') -cwd $zips
    Check 'relative -Zip and -Dir' "$($r.Code) $(if (Test-Path "$root\inst3\version.txt") { [IO.File]::ReadAllText("$root\inst3\version.txt").Trim() })" '0 1.0.0'
    $k = Get-ItemProperty -LiteralPath $key3
    Check 'relative: in the places of the run cut short' "$(Test-Path "$menu3\Build Z3R0.lnk") $(Test-Path "$desk3\Build Z3R0.lnk") $($k.InstallLocation)|$($k.DisplayVersion)|$($k.EstimatedSize -gt 0) $(Test-Path $menuLink) $(Test-Path -LiteralPath $key)" "True True $inst3|1.0.0|True False False"
    # Its places now name what is not its own: the key of another program of that name, a shortcut to one of its files.
    Set-ItemProperty -LiteralPath $key3 -Name URLInfoAbout -Value 'https://example.com'
    $s = $shell.CreateShortcut("$root\readme.lnk"); $s.TargetPath = "$inst3\README.md"; $s.Save()
    if (Test-Path "$inst3\install-places.txt") { [IO.File]::AppendAllText("$inst3\install-places.txt", "shortcut=$root\readme.lnk`r`n") }
    $r = Invoke-Installer @('uninstall', '-Dir', "$root\inst3")
    Check 'relative: uninstalled' "$($r.Code) $(Test-Path "$root\inst3")" '0 False'
    Check "relative: uninstalled, only its own places" "$(Test-Path "$menu3\Build Z3R0.lnk") $(Test-Path "$desk3\Build Z3R0.lnk") $(Test-Path "$root\readme.lnk") $((Get-ItemProperty -LiteralPath $key3 -ErrorAction SilentlyContinue).InstallLocation)" "False False True $inst3"

    $r = Invoke-Installer @('check', '-Zip', $zipA)
    $lines = @($r.Out -split "`r?`n" | Where-Object { $_ })
    Check 'check -Zip' "$($r.Code) $($lines.Count) $(($lines[0] | ConvertFrom-Json).version)" '0 1 1.0.0'
    $watch = [Diagnostics.Stopwatch]::StartNew()
    $r = Invoke-Installer @('check')
    $lines = @($r.Out -split "`r?`n" | Where-Object { $_ })
    $a = $null; try { $a = $lines[0] | ConvertFrom-Json } catch { }
    Check 'check: one line of JSON' "$($r.Code) $($lines.Count) $([bool]($a -and ($a.version -or $a.none -or $a.error)))" '0 1 True'
    Check 'check: no wait' ($watch.Elapsed.TotalSeconds -lt 150) $true

    # --- scripts\settings-file.ps1 -----------------------------------------------------------------------------
    $sf = Join-Path $root 'settings'
    New-Item -ItemType Directory $sf | Out-Null
    $f = Join-Path $sf 'not-utf8.txt'
    [IO.File]::WriteAllBytes($f, [byte[]](@(Get-Bytes 'VICTORY_A=') + 0xFF + 13 + 10))
    $before = Get-Mark $f
    $threw = $false; try { [void](Read-SettingsFile $f) } catch { $threw = $true }
    Check 'settings file: not UTF-8, not read' $threw $true
    $threw = $false; try { Write-SettingsFile $f @{ VICTORY_B = '1' } } catch { $threw = $true }
    Check 'settings file: not UTF-8, not written' "$threw $((Get-Mark $f) -eq $before)" 'True True'
    $f = Join-Path $sf 'bom.txt'
    [IO.File]::WriteAllBytes($f, [byte[]](@(0xEF, 0xBB, 0xBF) + @(Get-Bytes "VICTORY_A=1`r`nVICTORY_B=2`r`n# a note`r`nOTHER=3`r`n")))
    Check 'settings file: a byte-order mark' (@((Read-SettingsFile $f) | ForEach-Object { "$($_.Key)=$($_.Value)" }) -join ',') 'VICTORY_A=1,VICTORY_B=2'
    Write-SettingsFile $f ([ordered]@{ VICTORY_A = $null; VICTORY_C = ''; VICTORY_D = 'x' })
    Check 'settings file: written' ([IO.File]::ReadAllText($f)) "# Saved by the F1 menu; applied over the play settings at every start (an empty value: unset).`r`nVICTORY_B=2`r`nVICTORY_C=`r`nVICTORY_D=x`r`n"
    Check 'settings file: no partial file left' @(Get-ChildItem -LiteralPath $sf -Filter '*.partial').Count 0

    # --- What the launcher says before a start -------------------------------------------------------------------
    # (Its functions alone, taken out of the script: nothing of this PC is looked at.)
    $ast = [Management.Automation.Language.Parser]::ParseFile((Join-Path $PSScriptRoot 'launcher.ps1'), [ref]$null, [ref]$null)
    foreach ($f in $ast.FindAll({ $args[0] -is [Management.Automation.Language.FunctionDefinitionAst] -and $args[0].Name -in 'Get-Effect', 'Get-MemoryNote', 'Get-Tenths' }, $false)) { . ([scriptblock]::Create($f.Extent.Text)) }
    function Get-Said([string]$upscaling, [int]$frames, [bool]$fsr, [bool]$fsrFrames, [bool]$dlss, [string]$maker, [bool]$dlssWhole = $dlss) {
        $e = Get-Effect @{ upscaling = $upscaling; frameGen = $frames } @{ fsr = @{ there = $fsr; frames = $fsrFrames; button = 'Download' }; dlss = @{ there = $dlss; whole = $dlssWhole; button = 'Download' } } ([pscustomobject]@{ Maker = $maker })
        "$($e.off)|$("$($e.say)" -match 'own upscaling')|$("$($e.say)" -match 'frame generation will be off|without frame generation')|$($e.fetch)"
    }
    Check 'FSR and frames, all there' (Get-Said 'fsr-quality' 2 $true $true $false 'AMD') '|False|False|'
    Check "FSR and frames, AMD's files missing" (Get-Said 'fsr-quality' 2 $false $false $false 'AMD') "Off: AMD's files are missing|True|True|fsr"
    Check "FSR alone, AMD's files missing" (Get-Said 'fsr-quality' 0 $false $false $false 'AMD') "Off: AMD's files are missing|True|False|fsr"
    Check 'FSR and frames, the third file missing' (Get-Said 'fsr-quality' 2 $true $false $false 'AMD') "Off: AMD's file is missing|False|True|fsr"
    Check "DLSS and frames, NVIDIA's files missing" (Get-Said 'dlss-quality' 2 $true $true $false 'NVIDIA') "Off: NVIDIA's files are missing|True|True|dlss"
    Check "DLSS and frames, some of NVIDIA's files missing" (Get-Said 'dlss-quality' 2 $true $true $true 'NVIDIA' $false) '|False|False|dlss'
    Check 'DLSS on another card' (Get-Said 'dlss-quality' 2 $true $true $true 'AMD') 'Off: needs an RTX card|True|True|'
    Check "the title's own upscaling" (Get-Said 'own' 2 $true $true $true 'AMD') 'Off: needs FSR or DLSS|False|False|'
    # Mods: what a folder holds, and the choice as the start script gets it, also when it is none.
    & {
    foreach ($f in $ast.FindAll({ $args[0] -is [Management.Automation.Language.FunctionDefinitionAst] -and $args[0].Name -in 'Get-Mods', 'Read-Mod', 'Get-Winners', 'Get-PlayOptions' }, $false)) { . ([scriptblock]::Create($f.Extent.Text)) }
    $modsDir = "$root\mods"; $gameDir = "$root\mods-copy"; $exeName = 'x.exe'
    foreach ($p in 'mods\one\Data\a.bin', 'mods\one\b.bin', 'mods\one\Count', 'mods\two\about.txt', 'mods-copy\data\A.bin', 'mods-away\c.bin') {
        [void](New-Item -ItemType Directory -Force (Split-Path "$root\$p")); [IO.File]::WriteAllText("$root\$p", 'abc')
    }
    [IO.File]::WriteAllText("$modsDir\one\about.txt", "By nobody`r`nmore")
    foreach ($l in 'linked', 'one\linked') { [void](New-Item -ItemType Junction -Path "$modsDir\$l" -Target "$root\mods-away") }
    try {
        Check 'mods: those there' (@(Get-Mods | ForEach-Object { $_.Name }) -join ',') 'one,two'
        $script:gameDir = $gameDir
        $m = Read-Mod (Get-Item -LiteralPath "$modsDir\one")
        Check 'mods: what one holds' "$(@($m.files | Sort-Object) -join ',') $($m.size) $($m.known) $($m.about)" 'b.bin,Count,Data\a.bin 9 1 By nobody'
        Check 'mods: about.txt alone is no file' (Read-Mod (Get-Item -LiteralPath "$modsDir\two")).files.Count 0
        $three = foreach ($t in @('A', 'x,y,z'), @('B', 'X,y'), @('C', 'y')) { [pscustomobject]@{ name = $t[0]; files = $t[1] -split ',' } }
        $w = Get-Winners $three
        Check 'mods: whose file the title gets' "$($w.x) $($w.y) $($w.z) $((Get-Winners @()).Count)" 'B C A 0'
    } finally { foreach ($l in 'linked', 'one\linked') { [IO.Directory]::Delete("$modsDir\$l") } }   # (the links alone)
    foreach ($on in @(@('one', 'two'), 'one|two'), @(@('one'), 'one'), @(@(), '')) {
        $o = Get-PlayOptions @{ console = 'series-x'; upscaling = 'own'; fps = 60; mods = @($on[0]) } $gameDir $false
        Check "mods: $(@($on[0]).Count) for the start script" "$($o.Contains('Mods')) $($o.Mods)" "True $($on[1])"
    }
    }
    # What is found on disk: a download that stopped, and a switch that names another folder.
    & {
    foreach ($f in $ast.FindAll({ $args[0] -is [Management.Automation.Language.FunctionDefinitionAst] -and $args[0].Name -in 'Get-Needs', 'Get-FsrDir', 'Get-DlssDir' }, $false)) { . ([scriptblock]::Create($f.Extent.Text)) }
    function Test-GameDir { $false }; function Find-Cargo { 'cargo' }; function Test-BuildTools { $true }; function Get-CacheDir { "$root\no-cache" }
    $repo = "$root\sdk-home"; $program = "$repo\victory.exe"; $runtime = "$repo\D3D12Core.dll"; $preloadFile = "$repo\preload.json"; $isInstall = $false
    $rtx = [pscustomobject]@{ Maker = 'NVIDIA' }; $on10 = [pscustomobject]@{ Windows = 'Windows 10' }
    function Add-Files([string]$dir, [string[]]$names) { [void](New-Item -ItemType Directory -Force $dir); foreach ($n in $names) { [IO.File]::WriteAllText("$dir\$n.dll", 'x') } }
    function Get-Found { $n = Get-Needs '' $on10 $rtx; "$($n.dlss.state) $($n.dlss.there) $($n.dlss.whole) $($n.dlss.work)|$($n.fsr.state) $($n.fsr.there) $($n.fsr.work)" }
    # What a start with DLSS picked says to do about files that are not there.
    function Get-How($card) { ((Get-Effect @{ upscaling = 'dlss-quality'; frameGen = 0 } (Get-Needs '' $on10 $card) $card).say -split '\. ?', 2)[1] }
    $sdkVars = $env:VICTORY_FSR_DIR, $env:VICTORY_STREAMLINE_DIR
    try {
        $env:VICTORY_FSR_DIR = $env:VICTORY_STREAMLINE_DIR = $null
        Add-Files "$repo\nvidia-sdk\Streamline\bin\x64" 'sl.interposer'
        Check 'an NVIDIA download that stopped after its first file' (Get-Found) 'optional True False dlss|optional False fsr'
        Check 'what to do about it' (Get-How $rtx) 'Download gets what is missing.'
        Check 'and that it may not work' (Get-Effect @{ upscaling = 'dlss-quality'; frameGen = 2 } (Get-Needs '' $on10 $rtx) $rtx).say "Some of NVIDIA's files are missing: DLSS or its frame generation may not run. Download gets what is missing."
        Add-Files "$repo\nvidia-sdk\Streamline\bin\x64" 'sl.common', 'sl.dlss', 'sl.dlss_g', 'nvngx_dlss', 'sl.reflex', 'sl.pcl'
        Check 'an NVIDIA download without its last file' (Get-Found) 'optional True False dlss|optional False fsr'
        Check 'no card found and no folder named: neither is said' (Get-How $null) ''
        Add-Files "$repo\nvidia-sdk\Streamline\bin\x64" 'nvngx_dlssg'
        Check 'an NVIDIA download that is whole' (Get-Found) 'ok True True |optional False fsr'
        $env:VICTORY_FSR_DIR = $env:VICTORY_STREAMLINE_DIR = "$root\sdk-elsewhere"
        Check 'folders of their own with nothing in them: Download would not fill them' (Get-Found) 'optional False False |optional False '
        Check 'which switch names them' (Get-How $rtx) 'VICTORY_STREAMLINE_DIR names the folder they are looked for in.'
    } finally { $env:VICTORY_FSR_DIR, $env:VICTORY_STREAMLINE_DIR = $sdkVars }
    }
    Check 'memory: just under the line is not rounded over it' "$((Get-MemoryNote (Get-Tenths 12.98GB)) -match 'Only 12\.9 GB')|$(Get-MemoryNote (Get-Tenths 13GB))" 'True|'
    Check 'memory: the start that failed, the one that worked, not known' "$((Get-MemoryNote 4 @('one', 'two')) -match 'Only 4 GB .*: one, two\.$')|$(Get-MemoryNote 13.7 @('one'))|$(Get-MemoryNote $null)" 'True||'

    Check 'the real entry and launcher state untouched' "$(Test-Path -LiteralPath $realKey) $(Get-Mark $realState)" $realBefore
} finally {
    Stop-Started
    if ($held) { try { $held.ReleaseMutex() } catch { }; $held.Dispose() }
    if ($junction -and (Test-Path -LiteralPath $junction)) { [void](& $cmdExe /c rmdir "$junction") }
    Remove-Item -LiteralPath $testKey -Recurse -Force -ErrorAction SilentlyContinue
    # (Never with a junction left in it: deleting would go through it.)
    if ($junction -and (Test-Path -LiteralPath $junction)) { Write-Host "Left $root (a junction is in it)." }
    else { Remove-Item -LiteralPath $root -Recurse -Force -ErrorAction SilentlyContinue }
}
if ($failed) { Write-Host "$failed check(s) failed."; exit 1 }
'ok'
