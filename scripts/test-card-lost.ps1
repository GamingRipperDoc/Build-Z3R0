# Checks what happens after a lost graphics card, without a game or a card: scripts\card-lost.ps1's choices, and
# play-foxhound.ps1's restart with a small stand-in for victory.exe in a temporary copy of the tree. No box is
# shown. Prints each failed check and exits 1, or "ok".
#   .\scripts\test-card-lost.ps1
$ErrorActionPreference = 'Stop'
$failed = 0
function Check([string]$what, $got, $want) {
    if ("$got" -ne "$want") { $script:failed++; Write-Host "FAILED: $what`: got '$got', want '$want'" }
}
$root = Join-Path ([IO.Path]::GetTempPath()) "card-lost-test-$([guid]::NewGuid().ToString('n'))"
# The caller's own switches come back as they were.
$callers = @(Get-ChildItem Env:VICTORY_*, Env:STANDIN_*)
New-Item -ItemType Directory $root | Out-Null
. (Join-Path $PSScriptRoot 'card-lost.ps1')

# --- The choices ------------------------------------------------------------------------------------------------
$boxes = [Collections.Generic.List[string]]::new()
$answer = -1
$ask = { param($text, $buttons, $seconds) $boxes.Add("$buttons/$seconds"); $answer }
$t = 1790000000
function New-Case([string]$mode, [long[]]$earlier, [string]$earlierMode = $mode) {
    $dir = Join-Path $root ([guid]::NewGuid().ToString('n')); New-Item -ItemType Directory $dir | Out-Null
    $i = 0
    foreach ($ago in $earlier) { $i++; "at=$($t - $ago)`r`nmode=$earlierMode" | Set-Content (Join-Path $dir "card-lost-old-$i.txt") }
    $report = Join-Path $dir 'card-lost-now.txt'
    "Build`r`nat=$t`r`ncode=0x887A0006 text`r`nmode=$mode`r`nswitches=VICTORY_MENU_FRAMEGEN=2 VICTORY_THIN=1" | Set-Content $report
    $report
}
function Test-Choice([string]$what, [string]$report, [int]$say, [string]$want, [string]$box, [bool]$marker = $false) {
    $boxes.Clear(); $script:answer = $say
    Check "$what`: choice" (Resolve-CardLoss $report $ask) $want
    Check "$what`: box" ($boxes -join ',') $box
    Check "$what`: marker" (Test-Path (Join-Path (Split-Path $report) 'next-start-without-rt.txt')) $marker
}
Test-Choice 'first loss, no answer' (New-Case 'hw-rt' @()) -1 'restart' '1/30'
Test-Choice 'first loss, cancel' (New-Case 'hw-rt' @()) 2 'stop' '1/30'
Test-Choice 'second in the sitting, no answer' (New-Case 'hw-rt' 1000) -1 'restart' '3/60'
Test-Choice 'second in the sitting, yes' (New-Case 'hw-rt' 1000) 6 'restart-without-rt' '3/60'
Test-Choice 'second in the sitting, cancel' (New-Case 'game-rt' 1000) 2 'stop' '3/60'
Test-Choice 'second, another mode before' (New-Case 'hw-rt' 1000 'game-rt') -1 'restart' '1/30'
Test-Choice 'second, ray tracing off' (New-Case 'off' 1000) -1 'restart' '1/30'
Test-Choice 'yesterday' (New-Case 'hw-rt' 15000) -1 'restart' '1/30'
Test-Choice '300 s apart' (New-Case 'hw-rt' 300) -1 'restart' '3/60'
Test-Choice '299 s apart, yes' (New-Case 'hw-rt' 299) 6 'stop' '4/0' $true
Test-Choice '299 s apart, no' (New-Case 'hw-rt' 299) 7 'stop' '4/0'
Test-Choice 'twice quickly, ray tracing off' (New-Case 'off' 60) 1 'stop' '0/0'
$short = Join-Path $root 'card-lost-short.txt'; 'Build' | Set-Content $short
Check 'a report without a time' (Resolve-CardLoss $short $ask) 'stop'
Check 'frame generation read' (Read-CardReport (New-Case 'off' @())).framegen '2'

# --- The switches of a start without ray tracing ----------------------------------------------------------------
function Format-Switches([hashtable]$s) { ($s.Keys | Sort-Object | ForEach-Object { "$_=$($s[$_])" }) -join ' ' }
$s = @{ VICTORY_BVH_BUILDER = '1'; VICTORY_DYNAMIC_WAIT = '1'; VICTORY_TEXTURE_ROOM_PERCENT = '86'; VICTORY_AMBIENT = '0.5'; VICTORY_MENU_RT = 'on' }
Set-NoRayTracing $s @{ VICTORY_DYNAMIC_WAIT = '1'; VICTORY_TEXTURE_ROOM_PERCENT = '75' }
Check 'RT profile off' (Format-Switches $s) 'VICTORY_AMBIENT=0.5 VICTORY_MENU_RT=off VICTORY_TEXTURE_ROOM_PERCENT=86'
$s = @{ VICTORY_HW_RT = '1'; VICTORY_DYNAMIC_WAIT = '1'; VICTORY_AMBIENT = '0'; VICTORY_AMBIENT_SPECULAR = '0' }
Set-NoRayTracing $s @{}
Check 'hardware RT off' (Format-Switches $s) 'VICTORY_AMBIENT=0.8 VICTORY_AMBIENT_SPECULAR=1 VICTORY_DYNAMIC_WAIT=1 VICTORY_MENU_RT=off'
$s = @{ VICTORY_FSR_FRAMEGEN = '1'; VICTORY_MENU_FRAMEGEN = '2' }
Set-LiveFrameGen $s '0'; Check 'FSR frame generation off, kept ready' "$($s.VICTORY_FSR_FRAMEGEN)$($s.VICTORY_MENU_FRAMEGEN)" '00'
$s = @{ VICTORY_FRAMEGEN = '1'; VICTORY_FRAMEGEN_X = '0'; VICTORY_MENU_FRAMEGEN = '0' }
Set-LiveFrameGen $s '3'; Check 'DLSS frame generation 3x' "$($s.VICTORY_FRAMEGEN_X)$($s.VICTORY_MENU_FRAMEGEN)" '33'
$s = @{ VICTORY_MENU_FRAMEGEN = '0' }
Set-LiveFrameGen $s '2'; Check 'frame generation never ready' $s.VICTORY_MENU_FRAMEGEN '0'

# --- The launcher's restart, with a stand-in for the program ----------------------------------------------------
# The stand-in is also called victory.exe, which other test tools take for a game: never beside one.
if (Get-Process victory -ErrorAction SilentlyContinue) {
    Remove-Item -LiteralPath $root -Recurse -Force -ErrorAction SilentlyContinue
    Write-Host "A game is running: the restart was not tested ($failed failed above)."; exit 95
}
$tree = Join-Path $root 'tree'
New-Item -ItemType Directory -Force (Join-Path $tree 'scripts'), (Join-Path $tree 'target\release') | Out-Null
Copy-Item (Join-Path $PSScriptRoot 'play-foxhound.ps1'), (Join-Path $PSScriptRoot 'card-lost.ps1') (Join-Path $tree 'scripts')
# The box, in the copy only: noted, and answered by STANDIN_ANSWER.
Add-Content (Join-Path $tree 'scripts\card-lost.ps1') 'function Show-CardLossBox($Text, $Buttons, $Seconds) { Add-Content $env:STANDIN_BOXES "$Buttons/$Seconds"; [int]$env:STANDIN_ANSWER }'
# Notes the switches it was started with; on its first start writes the report, and saves other choices the way
# the F1 menu would.
Add-Type -OutputType ConsoleApplication -OutputAssembly (Join-Path $tree 'target\release\victory.exe') -TypeDefinition @'
using System; using System.Collections; using System.Collections.Generic; using System.IO;
class StandIn {
    static int Main(string[] args) {
        string record = Environment.GetEnvironmentVariable("STANDIN_RECORD");
        bool warm = args.Length > 0 && args[0] == "warm";   // the warm-up before a start: noted apart, never lost
        if (warm) record += ".warm";
        bool first = !warm && !File.Exists(record);
        var all = new List<string>();
        foreach (DictionaryEntry e in Environment.GetEnvironmentVariables())
            if (((string)e.Key).StartsWith("VICTORY_")) all.Add(e.Key + "=" + e.Value);
        all.Sort();
        File.AppendAllText(record, "|" + string.Join("|", all.ToArray()) + "|\n");
        string report = Environment.GetEnvironmentVariable("VICTORY_CARD_REPORT");
        if (first && report != null) {
            long at = (long)(DateTime.UtcNow - new DateTime(1970, 1, 1)).TotalSeconds;
            File.WriteAllText(report, "at=" + at + "\r\ncode=0x887A0006 x\r\nmode=" + Environment.GetEnvironmentVariable("STANDIN_MODE") + "\r\n"
                + "switches=VICTORY_MENU_FRAMEGEN=" + Environment.GetEnvironmentVariable("STANDIN_FRAMEGEN") + "\r\n");
            File.AppendAllText(Environment.GetEnvironmentVariable("VICTORY_MENU_FILE"), "VICTORY_MENU_RT=off\r\nVICTORY_THIN=0\r\n");
            // Ends as the layer does on a lost card, or cleanly, as on a restart from the F1 menu.
            return Environment.GetEnvironmentVariable("STANDIN_CLEAN") == "1" ? 0 : unchecked((int)0x887A0005);
        }
        return 0;
    }
}
'@
$title = Join-Path $tree 'title.exe'; '' | Set-Content $title
# Empty stand-ins for AMD's files, so that the launcher makes frame generation ready.
$ffx = Join-Path $tree 'ffx'; New-Item -ItemType Directory $ffx | Out-Null
foreach ($f in 'loader', 'upscaler', 'framegeneration') { '' | Set-Content (Join-Path $ffx "amd_fidelityfx_${f}_dx12.dll") }
$keep = $env:LOCALAPPDATA
function Start-Tree([string]$name, [hashtable]$more, [string]$say = '-1', [long]$earlier = 0, [switch]$Marker, [switch]$Warm, [string]$saved = 'VICTORY_KEYS_FILE=keys.txt') {
    $env:LOCALAPPDATA = Join-Path $root "local-$name"   # logs and reports stay in the temporary folder
    $env:STANDIN_RECORD = Join-Path $root "$name.record"; $env:STANDIN_BOXES = Join-Path $root "$name.boxes"
    $env:STANDIN_ANSWER = $say; $env:STANDIN_MODE = 'game-rt'; $env:STANDIN_FRAMEGEN = '0'
    $env:VICTORY_FSR_DIR = $ffx
    $cards = Join-Path $env:LOCALAPPDATA 'victory\card-lost'
    if ($earlier -or $Marker) { New-Item -ItemType Directory -Force $cards | Out-Null }
    if ($earlier) { "at=$([DateTimeOffset]::UtcNow.ToUnixTimeSeconds() - $earlier)`r`nmode=game-rt" | Set-Content (Join-Path $cards 'card-lost-old.txt') }
    if ($Marker) { 'x' | Set-Content (Join-Path $cards 'next-start-without-rt.txt') }
    $saved | Set-Content (Join-Path $tree 'victory-settings.txt')
    & (Join-Path $tree 'scripts\play-foxhound.ps1') -Exe $title -Profile series-x-rt -Dlss off -Fsr quality -FrameGen -More $more -NoWarmup:(-not $Warm) *> $null
    @{ starts = @(Get-Content $env:STANDIN_RECORD); warms = @(Get-Content "$env:STANDIN_RECORD.warm" -ErrorAction SilentlyContinue); boxes = @(Get-Content $env:STANDIN_BOXES -ErrorAction SilentlyContinue) -join ','
       marker = Test-Path (Join-Path $cards 'next-start-without-rt.txt') }
}
try {
    $unattended = @{ VICTORY_KEYS = '1:Enter'; VICTORY_TEST_CARD_LOSS = '60'; VICTORY_FRAME_TIMES = 'f.csv' }
    $asked = $unattended.Clone(); $asked.VICTORY_CARD_RECOVERY = '1'

    $r = Start-Tree 'restart' $asked
    Check 'restart: starts' $r.starts.Count 2
    Check 'restart: box' $r.boxes '1/30'
    Check 'restart: first had the keys' ($r.starts[0] -match '\|VICTORY_KEYS=1:Enter\|' -and $r.starts[0] -match 'KEYS_FILE=keys' -and $r.starts[0] -match 'TEST_CARD_LOSS=60') $true
    Check 'restart: second has no keys and no test loss' ($r.starts[1] -match 'VICTORY_KEYS|TEST_CARD_LOSS') $false
    Check 'restart: same mode, the saved change not applied' ($r.starts[1] -match '\|VICTORY_BVH_BUILDER=1\|' -and $r.starts[1] -match '\|VICTORY_THIN=1\|' -and $r.starts[1] -match 'MENU_RT=on') $true
    Check 'restart: frame times kept apart' ($r.starts[1] -match 'VICTORY_FRAME_TIMES=f\.csv\.after-card-loss\.csv\|') $true
    Check 'restart: frame generation switched off while playing stays off, ready' ($r.starts[0] -match '\|VICTORY_FSR_FRAMEGEN=1\|' -and $r.starts[1] -match '\|VICTORY_FSR_FRAMEGEN=0\|' -and $r.starts[1] -match '\|VICTORY_MENU_FRAMEGEN=0\|') $true

    $own = $asked.Clone(); $own.VICTORY_DYNAMIC_WAIT = '1'
    $r = Start-Tree 'safer' $own '6' 1000
    Check 'safer: box' $r.boxes '3/60'
    Check 'safer: second without ray tracing' ($r.starts[1] -match 'BVH_BUILDER|TEXTURE_ROOM|WINDOWS_LATE') $false
    Check 'safer: a switch given by hand stays' ($r.starts[1] -match '\|VICTORY_DYNAMIC_WAIT=1\|') $true
    Check 'safer: menu says off' ($r.starts[1] -match '\|VICTORY_MENU_RT=off\|') $true

    $r = Start-Tree 'warm' $asked '6' 1000 -Warm
    Check 'warm-up: still recovered' $r.starts.Count 2
    Check 'warm-up: before each start' $r.warms.Count 2
    Check 'warm-up: no report asked for' (($r.warms -join '') -match 'CARD_REPORT') $false
    Check 'warm-up: the restart without ray tracing warms without it' ($r.warms[0] -match '\|VICTORY_BVH_BUILDER=1\|' -and $r.warms[1] -notmatch 'BVH_BUILDER') $true

    # F1 menu keys alone (no keys file saved) make a scripted run, and a restart drops them.
    $r = Start-Tree 'menu-keys' @{ VICTORY_MENU_KEYS = '5:f1' } -saved ''
    Check 'menu keys: no report asked for' ($r.starts[0] -match 'VICTORY_CARD_REPORT') $false
    $menu = $asked.Clone(); $menu.VICTORY_MENU_KEYS = '5:f1'
    $r = Start-Tree 'menu-keys-restart' $menu
    Check 'menu keys: restarted' $r.starts.Count 2
    Check 'menu keys: dropped on the restart' ($r.starts.Count -eq 2 -and $r.starts[0] -match '\|VICTORY_MENU_KEYS=5:f1\|' -and $r.starts[1] -notmatch 'MENU_KEYS') $true

    $r = Start-Tree 'quick' $asked '6' 60
    Check 'quick: starts' $r.starts.Count 1
    Check 'quick: box' $r.boxes '4/0'
    Check 'quick: choice kept for next time' $r.marker $true

    $r = Start-Tree 'next' @{ VICTORY_CARD_RECOVERY = '1' } -Marker
    Check 'next time: without ray tracing' ($r.starts[0] -match 'BVH_BUILDER') $false
    Check 'next time: choice used up' $r.marker $false

    Push-Location $root
    try { $rel = $asked.Clone(); $rel.VICTORY_CARD_DIR = 'rel-cards'; $r = Start-Tree 'relative' $rel } finally { Pop-Location }
    Check 'relative report folder: recovered' $r.starts.Count 2

    $r = Start-Tree 'empty' @{ VICTORY_KEYS = '' }
    Check 'empty key schedule: no report asked for' ($r.starts[0] -match 'VICTORY_CARD_REPORT') $false
    Check 'report name does not stay in the window' ([bool]$env:VICTORY_CARD_REPORT) $false

    $env:STANDIN_CLEAN = '1'
    $r = Start-Tree 'clean' $asked
    Check 'clean exit: no second start' $r.starts.Count 1
    Check 'clean exit: told, nothing asked' $r.boxes '0/30'
    Remove-Item Env:STANDIN_CLEAN

    $sound = $asked.Clone(); $sound.VICTORY_AUDIO_CAPTURE = 's.wav'; $sound.VICTORY_CARD_REPORT = 'given.txt'
    $r = Start-Tree 'sound' $sound
    Check 'restart: sound recording kept apart' ($r.starts[1] -match '\|VICTORY_AUDIO_CAPTURE=s\.wav\.after-card-loss\.wav\|') $true
    Check 'a report name given by hand is not used' ($r.starts[0] -match 'given\.txt') $false

    $r = Start-Tree 'unattended' $unattended
    Check 'unattended: starts' $r.starts.Count 1
    Check 'unattended: no report asked for' ($r.starts[0] -match 'VICTORY_CARD_REPORT') $false
} finally {
    $env:LOCALAPPDATA = $keep
    Get-ChildItem Env:VICTORY_*, Env:STANDIN_* | ForEach-Object { Remove-Item "Env:$($_.Name)" }
    foreach ($e in $callers) { Set-Item "Env:$($e.Name)" $e.Value }
    Remove-Item -LiteralPath $root -Recurse -Force -ErrorAction SilentlyContinue
}
if ($failed) { Write-Host "$failed failed"; exit 1 }
Write-Host 'ok'
