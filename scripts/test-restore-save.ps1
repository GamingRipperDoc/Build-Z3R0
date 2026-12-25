# Checks scripts\restore-save.ps1 on made-up saves in a new temporary folder: the real save is never touched (every
# restore is given -DataDir there). Prints ok or FAIL for each check and exits with the number that failed.
#   .\scripts\test-restore-save.ps1
param(
    [string]$Script = (Join-Path $PSScriptRoot 'restore-save.ps1'),
    # A folder that is not there yet, outside any checkout (a restore inside one is refused).
    [string]$Root = (Join-Path ([IO.Path]::GetTempPath()) "victory-restore-test-$([guid]::NewGuid().ToString('n'))")
)
$ErrorActionPreference = 'Stop'
if (Test-Path -LiteralPath $Root) { throw "$Root exists already" }
if (Get-Process victory -ErrorAction SilentlyContinue) { throw 'victory.exe is running: not testing.' }
New-Item -ItemType Directory $Root | Out-Null
$Root = (Get-Item -LiteralPath $Root).FullName   # (the temporary folder may be named in its short form)
$data = "$Root\data"; $set = "$Root\save-backups\data\0000ABCD"
$copy = "$set\auto-000001-20260101-120000"; $copy3 = "$set\auto-000003-20260101-120002"
$live = "$data\0000ABCD"; $lockPath = "$live\restore-save.lock"
function Put($path, $text) { New-Item -ItemType Directory -Force (Split-Path $path) | Out-Null; Set-Content -LiteralPath $path $text }
function Is($path, $text) { (Test-Path -LiteralPath $path) -and (Get-Content -LiteralPath $path) -eq $text }
$script:failed = 0
function Check($name, $ok) { if ($ok) { Write-Host "ok    $name" } else { $script:failed++; Write-Host "FAIL  $name" } }
# A title folder's saves and storage, as one string (relative paths and contents).
function State($folder) {
    @(foreach ($r in 'saves', 'storage') {
        Get-ChildItem -LiteralPath "$folder\$r" -Recurse -Force -ErrorAction SilentlyContinue |
            ForEach-Object { $_.FullName.Substring($folder.Length) + '=' + $(if ($_.PSIsContainer) { '<dir>' } else { Get-Content -LiteralPath $_.FullName -Raw }) }
    }) -join '|'
}
# Refused, for the expected reason, with the live save unchanged.
function Refuses($name, $pattern, [scriptblock]$run) {
    $before = State $live; $said = $null
    try { & $run | Out-Null } catch { $said = "$_" }
    Check "$name ($said)" ($said -like $pattern -and (State $live) -eq $before)
}

Put "$live\saves\s" 'new'; Put "$live\storage\t" 'new2'
Put "$copy\saves\s" 'old'; Put "$copy\storage\t" 'old2'; New-Item -ItemType File "$copy\victory-auto-backup" | Out-Null
Put "$copy3\saves\s" 'three'; Put "$copy3\storage\t" 'three2'; New-Item -ItemType File "$copy3\victory-auto-backup" | Out-Null

& $Script -DataDir $data
Check 'listing changes nothing' ((Is "$live\saves\s" 'new') -and (Is "$live\storage\t" 'new2'))

# the second installation fails: both originals come back
function Move-Item { param($LiteralPath, $Destination)
    if ($Destination -like '*\0000ABCD\storage' -and $LiteralPath -like '*.moving*') { throw 'injected' }
    Microsoft.PowerShell.Management\Move-Item -LiteralPath $LiteralPath -Destination $Destination }
Refuses 'failure at the second installation' '*injected*' { & $Script -DataDir $data -From auto-000001-20260101-120000 }
Remove-Item function:Move-Item
Check 'undone: a start is not refused' (-not (Get-ChildItem $live -Filter 'restore-*.moving'))
# the same, and its folder cannot be named back either: the save is as it was, and that is what is said
function Move-Item { param($LiteralPath, $Destination)
    if (($Destination -like '*\0000ABCD\storage' -and $LiteralPath -like '*.moving*') -or $Destination -like '*.partial') { throw 'injected' }
    Microsoft.PowerShell.Management\Move-Item -LiteralPath $LiteralPath -Destination $Destination }
$said = & { try { & $Script -DataDir $data -From auto-000001-20260101-120000 } catch { "$_" } } 6>&1 | Out-String
Remove-Item function:Move-Item
Check 'undone, its folder left: says what is so' ($said -like '*the save is as it was. Move *.moving away*' -and $said -notlike '*could not be fully undone*' -and (Is "$live\saves\s" 'new') -and (Is "$live\storage\t" 'new2'))
Get-ChildItem $live -Filter 'restore-*.moving' | Remove-Item -Recurse
# one that was cut off while it moved: the next restore makes the save whole, so a start may go on (save_backup.rs)
Put "$live\restore-20260101-000000-000.moving\storage\t" 'cut'

Put "$data\0000FFFF\saves\s" 'x'
Refuses 'copy of another title' '*is a copy of title*' { & $Script -DataDir $data -Title 0000FFFF -From $copy }
cmd /c mklink /J "$copy\saves\j" "$Root\data" | Out-Null
Refuses 'link inside the source' '*is a link*' { & $Script -DataDir $data -Title 0000ABCD -From auto-000001-20260101-120000 }
cmd /c rmdir "$copy\saves\j"
Rename-Item "$Root\save-backups\data" 'real'; cmd /c mklink /J "$Root\save-backups\data" "$Root\save-backups\real" | Out-Null
Refuses 'link above the set' '*is a link*' { & $Script -DataDir $data -Title 0000ABCD -From auto-000001-20260101-120000 }
Refuses 'link above the set: nothing is listed either' '*is a link*' { & $Script -DataDir $data }
cmd /c rmdir "$Root\save-backups\data"; Rename-Item "$Root\save-backups\real" 'data'

& $Script -DataDir $data -Title 0000ABCD -From auto-000001-20260101-120000
Check 'restored' ((Is "$live\saves\s" 'old') -and (Is "$live\storage\t" 'old2'))
Check 'nothing says that folders are being moved' (-not (Get-ChildItem $live -Filter 'restore-*.moving') -and (Is "$live\restore-20260101-000000-000.partial\storage\t" 'cut'))
$aside = Get-ChildItem $set -Filter 'before-restore-*' | Sort-Object Name | Select-Object -Last 1
Check 'old save kept' (Is "$($aside.FullName)\0000ABCD\saves\s" 'new')

# a manual backup (a copy of the data folder) without storage: the result has none either
Put "$Root\manual\0000ABCD\saves\s" 'manual'
& $Script -DataDir $data -Title 0000ABCD -From "$Root\manual"
Check 'manual backup restored, absent folder absent' ((Is "$live\saves\s" 'manual') -and -not (Test-Path "$live\storage"))

# undo, with the folder the script names; and a hidden file survives a restore
$aside = Get-ChildItem $set -Filter 'before-restore-*' | Sort-Object Name | Select-Object -Last 1
Put "$($aside.FullName)\0000ABCD\saves\h" 'hidden'; (Get-Item "$($aside.FullName)\0000ABCD\saves\h").Attributes = 'Hidden'
& $Script -DataDir $data -Title 0000ABCD -From $aside.FullName
Check 'undo' ((Is "$live\saves\s" 'old') -and (Is "$live\storage\t" 'old2'))
Check 'hidden file restored' (Test-Path -LiteralPath "$live\saves\h")
Put "$set\auto-000002-20260101-120001.partial\saves\s" 'half'; New-Item -ItemType File "$set\auto-000002-20260101-120001.partial\victory-auto-backup" | Out-Null
Refuses 'unfinished copy refused' '*is not a finished copy*' { & $Script -DataDir $data -Title 0000ABCD -From auto-000002-20260101-120001.partial }

# R2: a lock file is already there (another restore, or one cut off): listing works, a restore refuses, the file is untouched
Set-Content -LiteralPath $lockPath 'sentinel'
$listed = $null; try { & $Script -DataDir $data | Out-Null; $listed = $true } catch { $listed = "$_" }
Check "R2: listing with a lock file there ($listed)" ($listed -eq $true)
Refuses 'R2: restore with a lock file there' "*Another restore*$lockPath*" { & $Script -DataDir $data -Title 0000ABCD -From auto-000003-20260101-120002 }
Check 'R2: the lock file is untouched' (Is $lockPath 'sentinel')
Remove-Item -LiteralPath $lockPath

# A game started between the first look and the lock (a made-up answer to the second look): refused, and the lock let go
$looks = @{ N = 0 }
function Get-Process { $looks.N++; if ($looks.N -gt 1) { 'victory' } }
Refuses 'a game started before the lock was taken' '*The game was started*' { & $Script -DataDir $data -Title 0000ABCD -From auto-000003-20260101-120002 }
Remove-Item function:Get-Process
Check 'and no lock file is left' (-not (Test-Path -LiteralPath $lockPath))

# R1: restore B starts while restore A is between moving the save aside and installing its copy
$before = State $live
$T = @{ Script = $Script; Data = $data; Out = "$Root\b-out.txt"; Err = "$Root\b-err.txt"; Done = $false; Code = $null }
function Move-Item { param($LiteralPath, $Destination)
    if (-not $T.Done -and $Destination -like '*\0000ABCD\saves' -and $LiteralPath -like '*.moving*') {
        $T.Done = $true
        $argList = "-NoProfile -ExecutionPolicy Bypass -File `"$($T.Script)`" -DataDir `"$($T.Data)`" -Title 0000ABCD -From auto-000003-20260101-120002"
        $p = Start-Process powershell -ArgumentList $argList -NoNewWindow -PassThru -RedirectStandardOutput $T.Out -RedirectStandardError $T.Err
        $null = $p.Handle  # (keeps ExitCode readable)
        if ($p.WaitForExit(60000)) { $T.Code = $p.ExitCode } else { $p.Kill(); $T.Code = 'timeout' }
    }
    Microsoft.PowerShell.Management\Move-Item -LiteralPath $LiteralPath -Destination $Destination }
$a = $null; try { & $Script -DataDir $data -Title 0000ABCD -From auto-000001-20260101-120000 | Out-Null; $a = 'finished' } catch { $a = "$_" }
Remove-Item function:Move-Item
$out = (Get-Content -LiteralPath $T.Out, $T.Err -Raw -ErrorAction SilentlyContinue) -join ' '
$said = (($out -split "`n" | Where-Object { $_ -match '\S' } | Select-Object -First 2) -join ' / ').Trim()
Check "R1: the second restore ran ($($T.Done))" $T.Done
Check "R1: the second restore refused, naming the lock (exit $($T.Code): $said)" ($T.Code -ne 0 -and $T.Code -ne 'timeout' -and $out -like '*Another restore*' -and ($out -replace '\s').Contains($lockPath -replace '\s'))   # (a window's width breaks the lines)
Check "R1: the first restore finished ($a)" ($a -eq 'finished')
Check 'R1: live is exactly the first copy' ((State $live) -eq (State $copy))
Check 'R1: no saves\saves' (-not (Test-Path -LiteralPath "$live\saves\saves"))
$aside = Get-ChildItem $set -Filter 'before-restore-*' | Sort-Object Name | Select-Object -Last 1
Check 'R1: the save before it is kept' ((State "$($aside.FullName)\0000ABCD") -eq $before)
Check 'R1: no lock file left' (-not (Test-Path -LiteralPath $lockPath))

# R3: one rule for a finished copy: no link, lowercase auto-, ASCII digits, a plain empty marker
cmd /c mklink /J "$set\auto-000005-20260101-120004" "$copy" | Out-Null
$upper = "$set\AUTO-000006-20260101-120005"
Put "$upper\saves\s" 'upper'; Put "$upper\storage\t" 'upper2'; New-Item -ItemType File "$upper\victory-auto-backup" | Out-Null
$linked = "$set\auto-000007-20260101-120006"
Put "$linked\saves\s" 'linked'; Set-Content -LiteralPath "$Root\empty-marker" -Value $null -NoNewline
cmd /c "mklink `"$linked\victory-auto-backup`" `"$Root\empty-marker`" >nul 2>nul"
$fileLink = $LASTEXITCODE -eq 0
$listing = & $Script -DataDir $data 6>&1 | Out-String
Check 'R3: a junction named like a copy is not listed' ($listing -notlike '*000005-20260101-120004*')
Check 'R3: an AUTO- copy is not listed' ($listing -notlike '*000006-20260101-120005*')
Check 'R3: a copy is still listed' ($listing -like '*auto-000003-20260101-120002*')
Refuses 'R3: an AUTO- copy is refused' '*is not a finished copy*' { & $Script -DataDir $data -Title 0000ABCD -From AUTO-000006-20260101-120005 }
Refuses 'R3: an AUTO- copy asked for as auto- is refused' '*is not a finished copy*' { & $Script -DataDir $data -Title 0000ABCD -From auto-000006-20260101-120005 }
Refuses 'R3: a junction named like a copy is refused' '*is a link*' { & $Script -DataDir $data -Title 0000ABCD -From auto-000005-20260101-120004 }
if ($fileLink) {
    Check 'R3: a copy with a linked marker is not listed' ($listing -notlike '*000007-20260101-120006*')
    Refuses 'R3: a copy with a linked marker is refused' '*is not a finished copy*' { & $Script -DataDir $data -Title 0000ABCD -From auto-000007-20260101-120006 }
} else { Write-Host 'not covered: a linked marker (mklink of a file needs elevation here)' }

# R5 (own fixture): the lock cannot be created for another reason (no right to create files in the live folder)
$d5 = "$Root\r5\data"; $l5 = "$d5\0000ABCD"; $c5 = "$Root\r5\save-backups\data\0000ABCD\auto-000001-20260101-120000"
Put "$l5\saves\s" 'live5'; Put "$c5\saves\s" 'copy5'; New-Item -ItemType File "$c5\victory-auto-backup" | Out-Null
$acl = Get-Acl -LiteralPath $l5; $b5 = State $l5
$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
icacls "$l5" /deny "*${sid}:(WD)" | Out-Null
$said = $null
try { try { & $Script -DataDir $d5 -Title 0000ABCD -From auto-000001-20260101-120000 | Out-Null } catch { $said = "$_" } }
finally { Set-Acl -LiteralPath $l5 -AclObject $acl }
Check "R5: a lock that cannot be created ($said)" ($said -like '*Could not create the restore lock*' -and $said -notlike '*Another restore*' -and (State $l5) -eq $b5 -and -not (Get-ChildItem -LiteralPath $l5 -Filter 'restore-*.partial' -Force))

# R6: the folder that holds data and save-backups moved elsewhere, with a link left in its place: followed, and said
Put "$Root\r6\real\data\0000ABCD\saves\s" 'live6'; $c6 = "$Root\r6\real\save-backups\data\0000ABCD\auto-000001-20260101-120000"
Put "$c6\saves\s" 'copy6'; New-Item -ItemType File "$c6\victory-auto-backup" | Out-Null
cmd /c mklink /J "$Root\r6\link" "$Root\r6\real" | Out-Null
cmd /c mklink /J "$Root\r6\again" "$Root\r6\link" | Out-Null
$said = try { & $Script -DataDir "$Root\r6\again\data" -From auto-000001-20260101-120000 6>&1 | Out-String } catch { "$_" }
Check 'R6: restored through a link above the data folder' ((Is "$Root\r6\real\data\0000ABCD\saves\s" 'copy6') -and $said -like '*reached through a link*')
Check 'R6: the save before it is kept' (@(Get-ChildItem "$Root\r6\real\save-backups\data\0000ABCD\before-restore-*\0000ABCD\saves\s" | Where-Object { Is $_.FullName 'live6' }).Count -eq 1)
# (The command a start prints: every path through the link.)
Put "$Root\r6\real\data\0000ABCD\saves\s" 'live6b'
$said = try { & $Script -DataDir "$Root\r6\again\data" -Title 0000ABCD -From "$Root\r6\again\save-backups\data\0000ABCD\auto-000001-20260101-120000" 6>&1 | Out-String } catch { "$_" }
Check 'R6: restored with the full paths a start prints' (Is "$Root\r6\real\data\0000ABCD\saves\s" 'copy6')
# (A symbolic link that names its place from its own folder: needs developer mode or elevation to make.)
cmd /c "mklink /D `"$Root\r6\near`" real >nul 2>nul"
if ($LASTEXITCODE -eq 0) {
    $said = try { & $Script -DataDir "$Root\r6\near\data" 6>&1 | Out-String } catch { "$_" }
    Check 'R6: listed through a relative symbolic link' ($said -like '*auto-000001-20260101-120000*'); cmd /c rmdir "$Root\r6\near"
} else { Write-Host 'not covered: a relative symbolic link (it needs elevation here)' }
# (The data folder itself a link: a restore moves folders beside it, which may be another drive. Refused.)
cmd /c mklink /J "$Root\r6\real\data2" "$Root\r6\real\data" | Out-Null
$said = try { & $Script -DataDir "$Root\r6\real\data2" -Title 0000ABCD -From $c6 6>&1 | Out-String } catch { "$_" }
Check "R6: a data folder that is itself a link is refused ($said)" ($said -like '*data2 is a link: give the folder it leads to*' -and (Is "$Root\r6\real\data\0000ABCD\saves\s" 'copy6'))
foreach ($l in "$Root\r6\real\data2", "$Root\r6\again", "$Root\r6\link") { cmd /c rmdir "$l" }

# R4: hidden entries are listed (last: the extra title changes the -Title default)
$beef = "$Root\save-backups\data\0000BEEF"; $hid = "$beef\auto-000001-20260101-120000"
Put "$hid\saves\s" 'hid'; New-Item -ItemType File "$hid\victory-auto-backup" | Out-Null
foreach ($h in $hid, $beef) { $i = Get-Item -LiteralPath $h -Force; $i.Attributes = $i.Attributes -bor [IO.FileAttributes]::Hidden }
$listing = (& $Script -DataDir $data 6>&1 | Out-String) -replace "`r?`n", ' '
Check 'R4: a hidden copy in a hidden title folder is listed' ($listing -like '*0000BEEF*auto-000001-20260101-120000*')

# (The links first, so that nothing is removed through them.)
Get-ChildItem -LiteralPath $Root -Recurse -Force -Directory | Where-Object { $_.Attributes -band [IO.FileAttributes]::ReparsePoint } | ForEach-Object { [IO.Directory]::Delete($_.FullName) }
Remove-Item -LiteralPath $Root -Recurse -Force
Write-Host "$script:failed failed"
exit $script:failed
