# Makes the release zip of Build Z3R0 on this PC: what Install-BuildZ3R0.cmd installs. It publishes nothing.
#
#   scripts\make-release.ps1 -Version 2026.12.9     release build, then <target>\zip\Build-Z3R0-2026.12.9.zip
#   scripts\make-release.ps1 -Version 1.0.0 -Program x.exe -Runtime dir -Out dir -AllowDirty
#                                                   the given program and runtime, no build (a trial; the installer
#                                                   test does this with stand-ins)
#
# The zip is laid out as the repository runs: target\release\victory.exe and its D3D12\ folder (Microsoft's Agility
# runtime: the two files `cargo xtask agility` installs, both required, nothing else from that folder), the tracked
# root .cmd files, README.md, LICENSE, PROVENANCE.md, victory.example.toml, .victory-root, every tracked file under
# scripts\ and docs\, version.txt and release-files.txt (every file in the zip). Text files come from git ls-files,
# so nothing untracked gets in: no settings, victory.toml, AMD's or NVIDIA's files, logs or anything of the game.
# Before zipping, every file is searched for this PC's user profile path (and its 8.3 form), the profile folder's
# name, git's user.email and this tree's own path (the build leaves it out of the program), in ASCII, UTF-8 and
# UTF-16; a hit stops it, naming the file and not the value.
# ASCII only: Windows PowerShell 5.1 reads a script without a byte-order mark as ANSI.
param(
    [Parameter(Mandatory)][string]$Version,
    [string]$Out,
    [string]$Program,
    [string]$Runtime,
    [switch]$AllowDirty
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
$v = $null
if ($Version -notmatch '^\d+(\.\d+){1,3}$' -or -not [version]::TryParse($Version, [ref]$v)) { throw "-Version ${Version}: give one like 2026.12.9." }
# (Whole, from the folder this was started in: the build below runs in the repository's folder.)
$target = if ($env:CARGO_TARGET_DIR) { [IO.Path]::GetFullPath([IO.Path]::Combine((Get-Location).ProviderPath, $env:CARGO_TARGET_DIR)) } else { Join-Path $repo 'target' }
$Out = if ($Out) { [IO.Path]::GetFullPath([IO.Path]::Combine((Get-Location).ProviderPath, $Out)) } else { Join-Path $target 'zip' }
$dirty = @(git -C $repo status --porcelain --untracked-files=no)
if ($LASTEXITCODE -ne 0) { throw "git status did not run in $repo." }
if (-not $AllowDirty -and $dirty.Count) { throw 'Tracked files have changes not committed: commit them first (-AllowDirty makes a trial zip anyway).' }
if (-not $Runtime) { $Runtime = Join-Path $target 'release\D3D12' }
$agility = 'D3D12Core.dll', 'd3d12SDKLayers.dll'
foreach ($n in $agility) { if (-not [IO.File]::Exists((Join-Path $Runtime $n))) { throw "No $n in ${Runtime}: run cargo xtask agility first (it fetches Microsoft's runtime)." } }

if (-not $Program) {
    # Its own target folder: the flags below would otherwise rebuild the usual release build each time.
    $built = Join-Path $target 'zip-build'
    $d3d = Join-Path $built 'release\D3D12'
    New-Item -ItemType Directory -Force $d3d | Out-Null
    # (Before the build: apps/victory/build.rs exports the Agility symbols only when the runtime is beside the program.)
    foreach ($n in $agility) { Copy-Item -LiteralPath (Join-Path $Runtime $n) -Destination $d3d -Force }
    # No path under this PC's user profile in the program (the dependencies' sources are there), and only the PDB's
    # name. (Encoded flags: the profile path can hold spaces.)
    $saved = $env:CARGO_ENCODED_RUSTFLAGS
    $env:CARGO_ENCODED_RUSTFLAGS = "--remap-path-prefix=$env:USERPROFILE=~" + [char]0x1f + '-Clink-arg=/PDBALTPATH:%_PDB%'
    # Nor this tree's folder: crates/victory-core/src/policy.rs leaves it out of a build with this set.
    $env:VICTORY_NO_SOURCE_ROOT = '1'
    # (In this tree, whichever folder this was started from.)
    Push-Location -LiteralPath $repo
    try { cargo build --release --locked -p victory --target-dir $built }
    finally { Pop-Location; $env:CARGO_ENCODED_RUSTFLAGS = $saved; Remove-Item Env:VICTORY_NO_SOURCE_ROOT -ErrorAction SilentlyContinue }
    if ($LASTEXITCODE -ne 0) { throw 'The build did not finish; what went wrong is above.' }
    $Program = Join-Path $built 'release\victory.exe'
}

# (A folder of this run's own: nothing already in -Out is removed.)
$stage = Join-Path $Out ".stage-$([guid]::NewGuid().ToString('n'))"
New-Item -ItemType Directory -Force $stage | Out-Null
$stage = (Get-Item -LiteralPath $stage).FullName
$roots = 'README.md', 'LICENSE', 'PROVENANCE.md', 'victory.example.toml', '.victory-root'
$all = @(git -C $repo -c core.quotepath=off ls-files)
if ($LASTEXITCODE -ne 0) { throw "git ls-files did not run in $repo." }
$tracked = $all | Where-Object { $_ -match '^[^/]+\.cmd$' -or $roots -ccontains $_ -or $_ -like 'scripts/*' -or $_ -like 'docs/*' }
foreach ($f in $tracked) {
    $to = Join-Path $stage $f
    New-Item -ItemType Directory -Force (Split-Path $to) | Out-Null
    Copy-Item -LiteralPath (Join-Path $repo $f) -Destination $to
}
$bin = Join-Path $stage 'target\release'
New-Item -ItemType Directory -Force (Join-Path $bin 'D3D12') | Out-Null
Copy-Item -LiteralPath $Program -Destination (Join-Path $bin 'victory.exe')
foreach ($n in $agility) { Copy-Item -LiteralPath (Join-Path $Runtime $n) -Destination (Join-Path $bin 'D3D12') }
[IO.File]::WriteAllText((Join-Path $stage 'version.txt'), "$Version`r`n", [Text.Encoding]::ASCII)
$files = @(@(Get-ChildItem -LiteralPath $stage -Recurse -File -Force | ForEach-Object { $_.FullName.Substring($stage.Length + 1) }) + 'release-files.txt' | Sort-Object -Unique)
[IO.File]::WriteAllText((Join-Path $stage 'release-files.txt'), (($files -join "`r`n") + "`r`n"), [Text.Encoding]::ASCII)

# Nothing of this PC's user: each value as given, upper- and lower-cased, in UTF-8 and UTF-16, looked for in the
# files' bytes read one character a byte (so an ASCII case-insensitive search finds every form). (Not made unique:
# PowerShell compares strings by culture, which skips the NULs of UTF-16, and would drop those forms.)
# This tree's folder too: what the build was told to leave out.
$needles = @($repo, ($repo -replace '\\', '/'))
if ($env:USERPROFILE) {
    $needles += $env:USERPROFILE, ($env:USERPROFILE -replace '\\', '/'), (Split-Path $env:USERPROFILE -Leaf)
    try { $short = (New-Object -ComObject Scripting.FileSystemObject).GetFolder($env:USERPROFILE).ShortPath; $needles += $short, ($short -replace '\\', '/') } catch { }
}
try { $needles += "$(git -C $repo config user.email)".Trim() } catch { }
$latin = [Text.Encoding]::GetEncoding(28591)
# (Not under 3 characters: a name of 1 or 2 matches ordinary bytes of any program; the whole paths are still looked for.)
$forms = @(foreach ($n in @($needles | Where-Object { $_.Length -ge 3 })) {
    foreach ($s in $n, $n.ToUpperInvariant(), $n.ToLowerInvariant()) {
        foreach ($e in [Text.Encoding]::UTF8, [Text.Encoding]::Unicode) { $latin.GetString($e.GetBytes($s)) }
    }
})
$hits = @(foreach ($f in $files) {
    $text = $latin.GetString([IO.File]::ReadAllBytes((Join-Path $stage $f)))
    if (@($forms | Where-Object { $text.IndexOf($_, [StringComparison]::OrdinalIgnoreCase) -ge 0 }).Count) { $f }
})
if ($hits.Count) { throw "Something of this PC's user or this tree's folder (profile path, its name, e-mail, the repository's path) is in: $($hits -join ', '). Nothing was zipped; $stage is left to look at." }

Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
$zip = Join-Path $Out "Build-Z3R0-$Version.zip"
# (Made under a name of its own, and put in place whole.)
$partial = "$zip.$([guid]::NewGuid().ToString('n')).partial"
try {
    $archive = [IO.Compression.ZipFile]::Open($partial, [IO.Compression.ZipArchiveMode]::Create)
    try {
        foreach ($f in $files) {
            [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, (Join-Path $stage $f), ($f -replace '\\', '/'), [IO.Compression.CompressionLevel]::Optimal)
        }
    } finally { $archive.Dispose() }
    if ([IO.File]::Exists($zip)) { [IO.File]::Delete($zip) }
    [IO.File]::Move($partial, $zip)
} catch {
    [IO.File]::Delete($partial)
    throw
}
Remove-Item -LiteralPath $stage -Recurse -Force
Write-Host ('Made {0} ({1:N1} MB, {2} files).' -f $zip, ((Get-Item -LiteralPath $zip).Length / 1MB), $files.Count)
Write-Host 'To publish it (by hand; this script publishes nothing): a release of GamingRipperDoc/Build-Z3R0 tagged'
Write-Host "v$Version, with this zip and Install-BuildZ3R0.cmd attached."
