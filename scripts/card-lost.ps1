# What happens after a start in which the graphics card was lost, or the layer failed in another way it cannot
# recover from (kind=failure in the report; both count alike below). play-foxhound.ps1 dot-sources this file; the
# layer writes the report (crates\victory-gpu\src\host\card_lost.rs). Here the player is told and may stop the
# restart, and after a second loss of one kind is offered a start without ray tracing. Nothing is switched
# without a Yes, and no key is ever pressed for the player. Test: scripts\test-card-lost.ps1.
# ASCII only: Windows PowerShell 5.1 reads a script without a byte-order mark as ANSI.

# A box: 1 OK, 2 Cancel (or closed), 6 Yes, 7 No, -1 nothing pressed in $Seconds (0: waits).
function Show-CardLossBox([string]$Text, [int]$Buttons, [int]$Seconds) {
    # 48: the warning sign; 262144: above other windows. 256 for the Yes/No kinds (3, 4): No is the default, so
    # an Enter meant for the game never switches anything.
    $no = if ($Buttons -ge 3) { 256 } else { 0 }
    (New-Object -ComObject WScript.Shell).Popup($Text, $Seconds, 'Build Z3R0', $Buttons + $no + 48 + 262144)
}

# A report's time, kind ('lost', also for a report from before kinds, or 'failure'), mode, code and
# frame-generation choice; nothing for a file without a time.
function Read-CardReport([string]$Path) {
    $r = @{ kind = 'lost' }
    foreach ($line in Get-Content -LiteralPath $Path -ErrorAction SilentlyContinue) {
        if ($line -match '^(at|kind|mode|code)=(\S*)') { $r[$Matches[1]] = $Matches[2] }
        if ($line -match '^switches=(.* )?VICTORY_MENU_FRAMEGEN=([0-6])(?!\S)') { $r.framegen = $Matches[2] }
    }
    if ($r.at -match '^\d+$') { $r.at = [long]$r.at; $r }
}

# What ended the game, in a sentence or two for the player ($Lost from Read-CardReport; none: a lost card).
function Format-LossCause($Lost) {
    $code = if ($Lost.code -match '^0x[0-9A-Fa-f]{8}$') { $Lost.code }
    if ($Lost.kind -ne 'failure') {
        return "The graphics card was lost, so the game had to close$(if ($code) { " (error $code)" })."
    }
    # E_OUTOFMEMORY, ERROR_NOT_ENOUGH_MEMORY, ERROR_COMMITMENT_LIMIT
    if ($code -in '0x8007000E', '0x80070008', '0x800705AF') {
        return "The game hit an error it cannot recover from, so it had to close: Windows had no more memory to give it (error $code). Closing other programs helps."
    }
    "The game hit an error it cannot recover from, so it had to close$(if ($code) { " (error $code)" })."
}

# After the loss $Report tells of: 'restart', 'restart-without-rt' or 'stop'.
function Resolve-CardLoss([string]$Report, [scriptblock]$Ask = ${function:Show-CardLossBox}) {
    $now = Read-CardReport $Report
    if (-not $now) { return 'stop' }
    $folder = Split-Path -Parent $Report
    $own = Split-Path -Leaf $Report
    $before = @(Get-ChildItem -LiteralPath $folder -Filter 'card-lost-*.txt' | Where-Object { $_.Name -ne $own } |
        ForEach-Object { Read-CardReport $_.FullName } | Where-Object { $_.at -le $now.at })
    # A second loss within 5 minutes: never another restart by itself.
    $quick = @($before | Where-Object { $now.at - $_.at -lt 300 }).Count -gt 0
    # shortcut: "one sitting" is the last 4 hours of reports.
    $again = $now.mode -ne 'off' -and
        @($before | Where-Object { $_.mode -eq $now.mode -and $now.at - $_.at -lt 14400 }).Count -gt 0
    $with = switch ($now.mode) { 'hw-rt' { 'hardware ray tracing' } 'game-rt' { "the game's own ray tracing" } default { 'ray tracing off' } }
    $head = "$(Format-LossCause $now)`nWhat the game had not saved is gone.`n`nA report is kept on this PC only:`n$Report`n`n"

    if ($quick) {
        if (-not $again) {
            $null = & $Ask ($head + 'This is the second time within a few minutes, so the game is not started again by itself. Start it yourself when you are ready.') 0 0
            return 'stop'
        }
        $text = $head + "This is the second time within a few minutes, so the game is not started again by itself.`n`n" +
            "It ran with $with. Start WITHOUT ray tracing next time (that once)?`n`nYes: without ray tracing.  No: as before."
        if ((& $Ask $text 4 0) -eq 6) {
            Set-Content -LiteralPath (Join-Path $folder 'next-start-without-rt.txt') -Value 'chosen after the game had to close'
        }
        return 'stop'
    }
    if ($again) {
        $text = $head + "This has now happened twice with $with. The game can start again WITHOUT ray tracing (this once).`n`n" +
            "Yes: start without it.  No: start as before.  Cancel: do not start.`n`nNo answer in 60 seconds: starts as before."
        switch (& $Ask $text 3 60) { 6 { return 'restart-without-rt' } 2 { return 'stop' } default { return 'restart' } }
    }
    $text = $head + "The game starts again in 30 seconds. Pick your save as usual.`n`nOK: start now.  Cancel: do not start."
    if ((& $Ask $text 1 30) -eq 2) { return 'stop' }
    'restart'
}

# Turns ray tracing off in a start's switches. $Owned: what the launcher's ray-tracing block set and nothing
# assigned afterwards; each goes only while it still has that value.
function Set-NoRayTracing([hashtable]$Settings, [hashtable]$Owned) {
    foreach ($k in 'VICTORY_HW_RT', 'VICTORY_BVH_BUILDER') { $Settings.Remove($k) }
    foreach ($k in $Owned.Keys) { if ($Settings[$k] -eq $Owned[$k]) { $Settings.Remove($k) } }
    $Settings.VICTORY_MENU_RT = 'off'
    # The light estimate a hardware ray tracing start turns off comes back as the launcher's own.
    if ($Settings.VICTORY_AMBIENT -eq '0') { $Settings.VICTORY_AMBIENT = '0.8' }
    if ($Settings.VICTORY_AMBIENT_SPECULAR -eq '0') { $Settings.VICTORY_AMBIENT_SPECULAR = '1' }
}

# The F1 menu changes frame generation in a running game (where it was made ready): the restart keeps it.
function Set-LiveFrameGen([hashtable]$Settings, [string]$Value) {
    if (-not $Value -or $Value -eq $Settings.VICTORY_MENU_FRAMEGEN) { return }
    if ($Settings.VICTORY_FRAMEGEN -eq '1') { $Settings.VICTORY_FRAMEGEN_X = $Value }
    elseif ($Settings.ContainsKey('VICTORY_FSR_FRAMEGEN')) { $Settings.VICTORY_FSR_FRAMEGEN = if ($Value -eq '0') { '0' } else { '1' } }
    else { return }
    $Settings.VICTORY_MENU_FRAMEGEN = $Value
}
