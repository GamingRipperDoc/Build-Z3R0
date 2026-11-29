# Fetches the three AMD files FSR upscaling and FSR frame generation need (about 85 MB) from AMD's own GitHub into
# amd-sdk\FidelityFX\signedbin here (git-ignored), where scripts\play-foxhound.ps1 looks for them with -Fsr.
# They are AMD's, under AMD's licence (saved beside them: read it); this repository does not carry them, so
# each person gets them from AMD directly. Get-AMD-FSR.cmd in the repository's folder runs this.
# Nothing of AMD's is needed to build the layer: the files are loaded when the game runs.
param(
    # The FSR SDK release they are taken from (2.4.0: FSR upscaling 4.1.2, with FSR 3.1 and 2 for other cards).
    [string]$Tag = 'v2.4.0',
    # Another folder for them than amd-sdk here.
    [string]$To = ''
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'   # Invoke-WebRequest's progress bar makes it many times slower
[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
$sdk = if ($To) { $To } else { Join-Path (Resolve-Path (Join-Path $PSScriptRoot '..')).Path 'amd-sdk' }
$ffx = Join-Path $sdk 'FidelityFX'
$bin = Join-Path $ffx 'signedbin'
$base = "https://raw.githubusercontent.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/$Tag"
# What is loaded when the game runs: the loader the layer calls, and the upscaler and the frame generation
# it loads (the last only with frame generation asked for).
$dlls = 'amd_fidelityfx_loader_dx12.dll', 'amd_fidelityfx_upscaler_dx12.dll', 'amd_fidelityfx_framegeneration_dx12.dll'

# One file from a URL, with curl's progress line where Windows has curl (it has since Windows 10 1803).
function Get-File([string]$Url, [string]$To) {
    New-Item -ItemType Directory -Force (Split-Path $To) | Out-Null
    $part = "$To.part"
    if (Get-Command curl.exe -ErrorAction SilentlyContinue) {
        & curl.exe --location --fail --silent --show-error --progress-bar --output $part $Url
        if ($LASTEXITCODE -ne 0) { Remove-Item $part -ErrorAction SilentlyContinue; throw "could not get $Url" }
    } else {
        Invoke-WebRequest -Uri $Url -OutFile $part -UseBasicParsing -ErrorAction Stop
    }
    Move-Item -LiteralPath $part -Destination $To -Force
}

# Whether a file carries a valid signature of AMD's (the layer checks the signature again before it loads one).
function Test-SignedByAmd([string]$Path) {
    $signature = Get-AuthenticodeSignature -LiteralPath $Path
    $signature.Status -eq 'Valid' -and $signature.SignerCertificate.Subject -match 'Advanced Micro Devices'
}

Write-Host "AMD FSR SDK $Tag (FSR upscaling and frame generation), from github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK (about 85 MB):"
foreach ($dll in $dlls) {
    $to = Join-Path $bin $dll
    # (With -Tag given they are fetched again: the files there may be another release's.)
    if (-not $PSBoundParameters.ContainsKey('Tag') -and (Test-Path -LiteralPath $to) -and (Test-SignedByAmd $to)) { Write-Host "  ${dll}: there already"; continue }
    Get-File "$base/Kits/FidelityFX/signedbin/$dll" $to
    if (-not (Test-SignedByAmd $to)) {
        Remove-Item -LiteralPath $to -Force
        throw "$dll did not arrive with a valid signature of AMD's: removed again."
    }
    Write-Host ("  {0}  {1:N1} MB" -f $dll, ((Get-Item -LiteralPath $to).Length / 1MB))
}
$licence = Join-Path $ffx 'license.md'
try { Get-File "$base/docs/license.md" $licence; Write-Host "  licence: $licence (AMD's: read it)" }
catch { Write-Host "  The licence text did not arrive; it is at $base/docs/license.md" }
Write-Host ''
Write-Host 'Done. Start the game with -Fsr quality (scripts\play-foxhound.ps1) to use them; add -FrameGen for frame generation.'
