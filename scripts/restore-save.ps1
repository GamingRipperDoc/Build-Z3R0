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

$DataDir = [IO.Path]::GetFullPath($DataDir).TrimEnd('\')
$backups = Join-Path (Split-Path $DataDir -Parent) 'save-backups'
$sets = Join-Path $backups (Split-Path $DataDir -Leaf)
if (-not $Title) {
    $titles = @(Get-ChildItem -LiteralPath $sets -Directory -ErrorAction SilentlyContinue | Where-Object { $_.Name -match '^[0-9A-Fa-f]{8}$' })
    if ($titles.Count -eq 0) { $titles = @(Get-ChildItem -LiteralPath $DataDir -Directory | Where-Object { $_.Name -match '^[0-9A-Fa-f]{8}$' }) }
    if ($titles.Count -ne 1) { throw "Name the title with -Title (found $($titles.Count))." }
    $Title = $titles[0].Name
}
if ($Title -notmatch '^[0-9A-Fa-f]{8}$') { throw "-Title is 8 hex digits, not '$Title'." }
$set = Join-Path $sets $Title
$live = Join-Path $DataDir $Title

if (-not $From) {
    $copies = @(Get-ChildItem -LiteralPath $set -Directory -ErrorAction SilentlyContinue |
        Where-Object { $_.Name -match '^auto-\d+-\d{8}-\d{6}$' -and (Test-Path -LiteralPath (Join-Path $_.FullName $marker)) } | Sort-Object Name)
    if ($copies.Count -eq 0) { Write-Host "No automatic copies in $set."; return }
    Write-Host "Copies in $set (oldest first; times are UTC):"
    $copies | ForEach-Object { Write-Host "  $($_.Name)" }
    Write-Host 'Restore one with: .\scripts\restore-save.ps1 -From <name>'
    return
}

if (Get-Process victory -ErrorAction SilentlyContinue) { throw 'The game is running: close it first.' }
$source = if ([IO.Path]::IsPathRooted($From)) { $From } else { Join-Path $set $From }
$source = [IO.Path]::GetFullPath($source).TrimEnd('\')
if (-not (Test-Path -LiteralPath $source -PathType Container)) { throw "No folder $source." }
Assert-NoLink $source
if (Test-Path -LiteralPath (Join-Path $source $marker)) {
    $of = Split-Path (Split-Path $source -Parent) -Leaf
    if ($of -ne $Title) { throw "$source is a copy of title $of, not of $Title." }
} else {
    # A manual backup is a copy of the data folder: <title>\saves and <title>\storage.
    $source = Join-Path $source $Title
    if (-not (Test-Path -LiteralPath $source)) { throw "No $source in that backup." }
}
$have = @($roots | Where-Object { Test-Path -LiteralPath (Join-Path $source $_) })
if ($have.Count -eq 0) { throw "$source has neither saves nor storage." }
if ((Test-Inside $source $live) -or (Test-Inside $live $source)) { throw 'The backup and the save overlap.' }
foreach ($folder in $backups, $sets, $set, $live) { Assert-NoLink $folder }
foreach ($r in $roots) { Assert-NoLinkInside (Join-Path $source $r); Assert-NoLinkInside (Join-Path $live $r) }
for ($up = $set; $up; $up = Split-Path $up -Parent) {
    if (Test-Path -LiteralPath (Join-Path $up '.victory-root')) { throw "$set is inside the repository." }
}
if (Test-Inside $set $live) { throw "$set is inside the save's folder." }

# Copied in full first; the live folders are only renamed once that has worked.
$stamp = Get-Date -Format 'yyyyMMdd-HHmmss-fff'
$staging = Join-Path $live "restore-$stamp.partial"
$aside = Join-Path $set "before-restore-$stamp\$Title"
New-Item -ItemType Directory -Path $staging | Out-Null
foreach ($r in $have) { Copy-Item -LiteralPath (Join-Path $source $r) -Destination (Join-Path $staging $r) -Recurse }
New-Item -ItemType Directory -Path $aside | Out-Null
$moved = @(); $installed = @()
try {
    # (Both, also one the copy lacks, so that the result is exactly what was copied.)
    foreach ($r in $roots) {
        if (Test-Path -LiteralPath (Join-Path $live $r)) {
            Move-Item -LiteralPath (Join-Path $live $r) -Destination (Join-Path $aside $r)
            $moved += $r
        }
    }
    foreach ($r in $have) {
        Move-Item -LiteralPath (Join-Path $staging $r) -Destination (Join-Path $live $r)
        $installed += $r
    }
} catch {
    foreach ($r in $installed) { Move-Item -LiteralPath (Join-Path $live $r) -Destination (Join-Path $staging $r) }
    foreach ($r in $moved) { Move-Item -LiteralPath (Join-Path $aside $r) -Destination (Join-Path $live $r) }
    Write-Host "Restore failed; the save is as it was. (The copy made for it is in $staging.)"
    throw
}
Remove-Item -LiteralPath $staging
Write-Host "Restored $($have -join ' and ') from $source"
Write-Host "The save that was there is in $aside"
