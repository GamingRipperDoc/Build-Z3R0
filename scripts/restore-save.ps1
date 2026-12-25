# Puts a backed-up save back. Nothing runs this on its own.
#
#   .\scripts\restore-save.ps1                     lists the automatic copies, changes nothing
#   .\scripts\restore-save.ps1 -From <name|path>   restores that copy, or a manual backup of the data folder
#
# The save there now is not deleted: it is moved to save-backups\...\before-restore-<time>.
param(
    [string]$From,
    [string]$DataDir = (Join-Path $env:LOCALAPPDATA 'victory\data'),
    # The title's folder (8 hex digits); needed only with more than one.
    [string]$Title
)
$ErrorActionPreference = 'Stop'
$roots = 'saves', 'storage'
$marker = 'victory-auto-backup'

function Assert-NoLink([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path)) { return }
    if ((Get-Item -LiteralPath $Path -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "$Path is a link: not restoring." }
}
function Assert-NoLinkInside([string]$Path) {
    Assert-NoLink $Path
    if (Test-Path -LiteralPath $Path -PathType Container) {
        foreach ($child in Get-ChildItem -LiteralPath $Path -Force) { Assert-NoLinkInside $child.FullName }
    }
}
function Test-Inside([string]$Path, [string]$Folder) {
    "$Path\".StartsWith("$Folder\", [StringComparison]::OrdinalIgnoreCase)
}

# A folder's own place, with every link on the way to it followed (someone may have moved %LOCALAPPDATA%\victory to
# another drive and left a link).
function Resolve-Links([string]$Path) {
    for ($n = 0; $n -lt 16; $n++) {
        $at = $null
        for ($up = $Path; $up; $up = Split-Path $up -Parent) {
            $item = Get-Item -LiteralPath $up -Force -ErrorAction SilentlyContinue
            if ($item -and ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) { $at = $up; $to = "$(@($item.Target)[0])" }
        }
        if (-not $at) { return $Path }
        # (A symbolic link may name its place from the folder it is in; a drive mounted in a folder names a volume.)
        if ($to -and $to -notmatch '^(\\|[A-Za-z]:|Volume\{)') { $to = [IO.Path]::GetFullPath((Join-Path (Split-Path $at -Parent) $to)) }
        if ($to -notmatch '^([A-Za-z]:\\|\\\\)') { throw "$at is a link that does not say where it leads: give the save's own folder with -DataDir." }
        $Path = $to.TrimEnd('\') + $Path.Substring($at.Length)
    }
    throw "Too many links on the way to $Path."
}

$DataDir = [IO.Path]::GetFullPath($DataDir).TrimEnd('\')
$asGiven = Join-Path (Split-Path $DataDir -Parent) 'save-backups'
# (Only above the data folder, as the backups lie beside it. From here on no link is followed.)
$place = Join-Path (Resolve-Links (Split-Path $DataDir -Parent)) (Split-Path $DataDir -Leaf)
if ($place -ne $DataDir) { Write-Host "$DataDir is reached through a link; the folder itself is $place"; $DataDir = $place }
$backups = Join-Path (Split-Path $DataDir -Parent) 'save-backups'
$sets = Join-Path $backups (Split-Path $DataDir -Leaf)
function Get-Titles([string]$Folder) {
    @(Get-ChildItem -LiteralPath $Folder -Directory -Force -ErrorAction SilentlyContinue | Where-Object { $_.Name -match '^[0-9A-Fa-f]{8}$' })
}
# A finished automatic copy, by the same rule as save_backup.rs: our name as it is stored (not as it
# was typed: the drive ignores case), a folder that is no link, and our marker, an empty file that is
# no link.
function Test-Copy([string]$Path) {
    $link = [IO.FileAttributes]::ReparsePoint
    # (Listed in full: a listing stopped early keeps the folder open.)
    $dir = @(Get-ChildItem -LiteralPath (Split-Path $Path -Parent) -Filter (Split-Path $Path -Leaf) -Force -ErrorAction SilentlyContinue)[0]
    $file = Get-Item -LiteralPath (Join-Path $Path $marker) -Force -ErrorAction SilentlyContinue
    [bool]($dir -and $dir.PSIsContainer -and -not ($dir.Attributes -band $link) -and $dir.Name -cmatch '^auto-[0-9]{6,12}-[0-9]{8}-[0-9]{6}$' -and
        $file -and -not $file.PSIsContainer -and -not ($file.Attributes -band $link) -and $file.Length -eq 0)
}
if ($Title -and $Title -notmatch '^[0-9A-Fa-f]{8}$') { throw "-Title is 8 hex digits, not '$Title'." }

if (-not $From) {
    # (A restore refuses copies behind a link, so none are offered.)
    foreach ($f in $backups, $sets) { Assert-NoLink $f }
    $found = 0
    $titles = if ($Title) { @($Title) } else { @(Get-Titles $sets | ForEach-Object Name) }
    foreach ($t in $titles) {
        Assert-NoLink (Join-Path $sets $t)
        $copies = @(Get-ChildItem -LiteralPath (Join-Path $sets $t) -Directory -Force -ErrorAction SilentlyContinue | Where-Object { Test-Copy $_.FullName } | Sort-Object Name)
        if ($copies.Count -eq 0) { continue }
        $found += $copies.Count
        Write-Host "Copies in $(Join-Path $sets $t) (oldest first; times are UTC):"
        $copies | ForEach-Object { Write-Host "  $($_.Name)" }
    }
    if ($found) { Write-Host 'Restore one with: .\scripts\restore-save.ps1 -From <name>' } else { Write-Host "No automatic copies in $sets." }
    return
}

if (-not $Title) {
    $titles = Get-Titles $sets
    if ($titles.Count -eq 0) { $titles = Get-Titles $DataDir }
    if ($titles.Count -ne 1) { throw "Name the title with -Title (found $($titles.Count))." }
    $Title = $titles[0].Name
}
$set = Join-Path $sets $Title
$live = Join-Path $DataDir $Title

if (Get-Process victory* -ErrorAction SilentlyContinue) { throw 'The game is running: close it first.' }
$source = if ([IO.Path]::IsPathRooted($From)) { $From } else { Join-Path $set $From }
$source = [IO.Path]::GetFullPath($source).TrimEnd('\')
# A copy named by its full path, as the start's log names it: in its real folder, as the rest.
if (Test-Inside $source $asGiven) { $source = $backups + $source.Substring($asGiven.Length) }
if (-not (Test-Path -LiteralPath $source -PathType Container)) { throw "No folder $source." }
Assert-NoLink $source
if ((Split-Path $source -Leaf) -like 'auto-*') {
    if (-not (Test-Copy $source)) { throw "$source is not a finished copy." }
    Assert-NoLink (Split-Path $source -Parent)
    $of = Split-Path (Split-Path $source -Parent) -Leaf
    if ($of -ne $Title) { throw "$source is a copy of title $of, not of $Title." }
} else {
    # A manual backup is a copy of the data folder: <title>\saves and <title>\storage.
    $source = Join-Path $source $Title
    if (-not (Test-Path -LiteralPath $source -PathType Container)) { throw "No folder $source in that backup." }
    Assert-NoLink $source
}
$have = @($roots | Where-Object { Test-Path -LiteralPath (Join-Path $source $_) })
if ($have.Count -eq 0) { throw "$source has neither saves nor storage." }
foreach ($r in $have) {
    if (-not (Test-Path -LiteralPath (Join-Path $source $r) -PathType Container)) { throw "$(Join-Path $source $r) is not a folder." }
}
if ((Test-Path -LiteralPath $DataDir) -and ((Get-Item -LiteralPath $DataDir -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
    throw "$DataDir is a link: give the folder it leads to with -DataDir, and the copy's full path with -From."
}
if ((Test-Inside $source $live) -or (Test-Inside $live $source)) { throw 'The backup and the save overlap.' }
# Neither the save nor where it is moved to may be reached through a link or lie in a checkout.
foreach ($end in $live, $set, $source) {
    for ($up = $end; $up; $up = Split-Path $up -Parent) {
        Assert-NoLink $up
        if (Test-Path -LiteralPath (Join-Path $up '.victory-root')) { throw "$end is inside the repository." }
    }
}
# One restore of a save at a time: a lock file that only this restore made, held until it ends and
# removed by Windows when it is let go (also when this process dies). One already there is not touched.
New-Item -ItemType Directory -Force -Path $live | Out-Null
$lockPath = Join-Path $live 'restore-save.lock'
try {
    $lock = [IO.FileStream]::new($lockPath, [IO.FileMode]::CreateNew, [IO.FileAccess]::ReadWrite, [IO.FileShare]::None, 1, [IO.FileOptions]::DeleteOnClose)
} catch {
    $e = $_.Exception.GetBaseException()
    # By its own code (sharing violation, file exists, already exists): the other restore may let go
    # of its lock before a look at the path. The look is for any other code only.
    $there = ($e.HResult -band 0xFFFF) -in 32, 80, 183
    if (-not $there) { try { $there = Test-Path -LiteralPath $lockPath } catch { $there = $false } }
    if ($there) { throw "Another restore of this save may be running, or one was cut off: $lockPath is there. If no restore is running, check what that file is before you move or delete it." }
    throw "Could not create the restore lock ${lockPath}: $($e.Message)"
}
try {
    # (Again, now that a game started from here on sees the lock and does not go on.)
    if (Get-Process victory* -ErrorAction SilentlyContinue) { throw 'The game was started: close it first.' }
    if (Test-Inside $set $live) { throw "$set is inside the save's folder." }
    foreach ($r in $roots) { Assert-NoLinkInside (Join-Path $source $r); Assert-NoLinkInside (Join-Path $live $r) }

    # Copied in full first; the live folders are only renamed once that has worked.
    $stamp = Get-Date -Format 'yyyyMMdd-HHmmss-fff'
    $staging = Join-Path $live "restore-$stamp.partial"
    $aside = Join-Path $set "before-restore-$stamp\$Title"
    New-Item -ItemType Directory -Path $staging | Out-Null
    foreach ($r in $have) { Copy-Item -LiteralPath (Join-Path $source $r) -Destination (Join-Path $staging $r) -Recurse -Force }
    # (Neither may be there already.)
    New-Item -ItemType Directory -Path (Split-Path $aside -Parent) | Out-Null
    New-Item -ItemType Directory -Path $aside | Out-Null
    # Move-Item would put a folder inside one that is already there.
    function Move-Folder([string]$Source, [string]$To) {
        if (Test-Path -LiteralPath $To) { throw "$To is already there." }
        Move-Item -LiteralPath $Source -Destination $To
    }
    # From here on the save may be in pieces. The folder's name says so to a start of the game (save_backup.rs), also
    # when this restore is cut off.
    $moving = [IO.Path]::ChangeExtension($staging, 'moving')
    Move-Folder $staging $moving
    $moved = @(); $installed = @()
    try {
        # (Both, also one the copy lacks, so that the result is exactly what was copied.)
        foreach ($r in $roots) {
            if (Test-Path -LiteralPath (Join-Path $live $r)) {
                Move-Folder (Join-Path $live $r) (Join-Path $aside $r)
                $moved += $r
            }
        }
        foreach ($r in $have) {
            Move-Folder (Join-Path $moving $r) (Join-Path $live $r)
            $installed += $r
        }
    } catch {
        $why = $_
        # Each step on its own: one that fails must not keep the others from being undone.
        $left = @()
        foreach ($r in $installed) { try { Move-Folder (Join-Path $live $r) (Join-Path $moving $r) } catch { $left += "$r : $_" } }
        foreach ($r in $moved) { try { Move-Folder (Join-Path $aside $r) (Join-Path $live $r) } catch { $left += "$r : $_" } }
        if ($left) { Write-Host "Restore failed and could not be fully undone. Your save is in $aside"; $left | ForEach-Object { Write-Host "  $_" }; throw $why }
        try { Move-Folder $moving $staging; Write-Host "Restore failed; the save is as it was. (The copy made for it is in $staging.)" }
        catch { Write-Host "Restore failed; the save is as it was. Move $moving away before you start the game: $_" }
        throw $why
    }
    Write-Host "Restored $($have -join ' and ') from $source"
    # The save is whole: neither this folder, empty now, nor those of restores that were cut off before may say otherwise.
    try {
        Remove-Item -LiteralPath $moving -ErrorAction Stop
        Get-ChildItem -LiteralPath $live -Directory -Force -Filter 'restore-*.moving' | Rename-Item -NewName { [IO.Path]::ChangeExtension($_.Name, 'partial') } -ErrorAction Stop
    } catch { Write-Host "If the game does not start, move the restore-*.moving folders in $live away: $_" }
    if (-not $moved) { Write-Host 'There was no save before it.'; return }
    Write-Host "The save that was there is in $aside"
    Write-Host "To undo: .\scripts\restore-save.ps1 -DataDir `"$DataDir`" -Title $Title -From `"$(Split-Path $aside -Parent)`""
} finally { $lock.Dispose() }
