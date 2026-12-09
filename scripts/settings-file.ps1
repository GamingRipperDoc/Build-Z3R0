# The F1 menu's settings file (victory-settings.txt), as the launcher's Settings page reads and writes it: with the
# menu's own rules (crates/victory-gpu/src/host/menu.rs, write_settings). Every VICTORY_ line is kept; a changed key
# goes to the end with its new value, `KEY=` for an empty value (unset); CRLF; and the new text takes the file's
# place whole. A file that is there but is not UTF-8, or cannot be read, is never written.
# Dot-sourced by scripts\launcher.ps1 and scripts\test-installer.ps1. ASCII only.

# The file's VICTORY_ lines in order, as objects with Key and Value; none when there is no file. Throws when the
# file is there but cannot be read or is not UTF-8 (a byte-order mark is allowed).
function Read-SettingsFile([string]$path) {
    $pairs = New-Object Collections.Generic.List[object]
    if (-not [IO.File]::Exists($path)) { return ,$pairs }
    $text = (New-Object Text.UTF8Encoding($false, $true)).GetString([IO.File]::ReadAllBytes($path))
    foreach ($line in $text.TrimStart([char]0xFEFF) -split "`n") {
        $at = $line.IndexOf('=')
        if ($at -lt 0) { continue }
        $key = $line.Substring(0, $at).Trim()
        if ($key.StartsWith('VICTORY_')) { $pairs.Add([pscustomobject]@{ Key = $key; Value = $line.Substring($at + 1).Trim() }) }
    }
    ,$pairs
}

# Writes $changed (key -> value; $null takes the key's line out) over what the file holds now.
function Write-SettingsFile([string]$path, [Collections.IDictionary]$changed) {
    $pairs = Read-SettingsFile $path
    foreach ($key in @($changed.Keys)) {
        [void]$pairs.RemoveAll([Predicate[object]] { param($p) $p.Key -ceq $key })
        if ($null -ne $changed[$key]) { $pairs.Add([pscustomobject]@{ Key = $key; Value = [string]$changed[$key] }) }
    }
    $text = New-Object Text.StringBuilder
    [void]$text.Append("# Saved by the F1 menu; applied over the play settings at every start (an empty value: unset).`r`n")
    foreach ($p in $pairs) { [void]$text.Append("$($p.Key)=$($p.Value)`r`n") }
    # (A temporary file of this call's own, made new: nothing already there is written over or through.)
    $partial = "$path.$([guid]::NewGuid().ToString('n')).partial"
    $s = New-Object IO.FileStream($partial, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
    try {
        try { $b = (New-Object Text.UTF8Encoding($false)).GetBytes($text.ToString()); $s.Write($b, 0, $b.Length) } finally { $s.Dispose() }
        if ([IO.File]::Exists($path)) { [IO.File]::Replace($partial, $path, [NullString]::Value) } else { [IO.File]::Move($partial, $path) }
    } catch {
        [IO.File]::Delete($partial)
        throw
    }
}
