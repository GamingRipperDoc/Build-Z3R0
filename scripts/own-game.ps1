# Which victory.exe a test run started, so a test ends, pictures and waits on its own game only, never the user's
# (they play from the same tree); and whether a folder is the user's own save (Test-UserSave). Dot-sourced by
# test-run.ps1, its jobs, and the batch scripts beside it.
#
# The owner is the PowerShell process that runs play-foxhound.ps1, which starts victory.exe as its child. It is
# known by its process ID and when it was made (Win32_Process CreationDate), since an ID alone can be reused once
# its process ends.

# The owner's CreationDate, read while it is alive. Throws if it can't be read.
function Get-OwnerBorn([int]$owner) {
    (Get-CimInstance Win32_Process -Filter "ProcessId=$owner" -ErrorAction Stop).CreationDate
}

# The owner's victory.exe, as Process objects that keep a handle (so their ID can't be reused, and Stop-Process
# ends that very process). None if the owner has ended. Throws if a query fails, so "the lookup failed" is not
# taken for "none".
function Get-OwnGame([int]$owner, [datetime]$born) {
    $o = Get-CimInstance Win32_Process -Filter "ProcessId=$owner" -ErrorAction Stop
    if (-not $o -or $o.CreationDate -ne $born) { return }
    foreach ($c in @(Get-CimInstance Win32_Process -Filter "Name='victory.exe' AND ParentProcessId=$owner" -ErrorAction Stop)) {
        if ($c.CreationDate -lt $born) { continue }
        $p = Get-Process -Id $c.ProcessId -ErrorAction SilentlyContinue
        if (-not $p) { continue }
        # Kept first, then checked: the handle held, this ID is this process until it is let go.
        try { $null = $p.Handle } catch { continue }
        $now = Get-CimInstance Win32_Process -Filter "ProcessId=$($p.Id)" -ErrorAction Stop
        if ($now -and $p.ProcessName -eq 'victory' -and $now.ParentProcessId -eq $owner -and $now.CreationDate -eq $c.CreationDate) { $p }
    }
}

# The folder checks' C# part, built on first use so the jobs that load this file don't pay for it.
function Use-PathCheck {
    if (-not ('VictoryPathCheck' -as [type])) {
        Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using Microsoft.Win32.SafeHandles;
public static class VictoryPathCheck {
    // The first reparse point (junction, symbolic link) inside a folder, none of them followed; null if there is none
    // or the folder does not exist. Throws if a folder in it can't be read.
    public static string FirstLink(string root) {
        if (!Directory.Exists(root)) return null;
        Queue<DirectoryInfo> todo = new Queue<DirectoryInfo>();
        todo.Enqueue(new DirectoryInfo(root));
        while (todo.Count > 0) {
            foreach (FileSystemInfo e in todo.Dequeue().EnumerateFileSystemInfos()) {
                if ((e.Attributes & FileAttributes.ReparsePoint) != 0) return e.FullName;
                if ((e.Attributes & FileAttributes.Directory) != 0) todo.Enqueue((DirectoryInfo)e);
            }
        }
        return null;
    }
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern SafeFileHandle CreateFileW(string name, uint access, uint share, IntPtr security, uint disposition, uint flags, IntPtr template);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern uint GetFinalPathNameByHandleW(SafeFileHandle file, StringBuilder path, uint size, uint flags);
    // Null if the path does not exist; opened with no access and all sharing (OPEN_EXISTING, backup semantics for folders).
    public static string Of(string path) {
        using (SafeFileHandle h = CreateFileW(path, 0, 7, IntPtr.Zero, 3, 0x02000000, IntPtr.Zero)) {
            if (h.IsInvalid) {
                int e = Marshal.GetLastWin32Error();
                if (e == 2 || e == 3) return null;
                throw new Win32Exception(e);
            }
            StringBuilder s = new StringBuilder(32768);
            uint n = GetFinalPathNameByHandleW(h, s, (uint)s.Capacity, 0);
            if (n == 0 || n >= s.Capacity) throw new Win32Exception(Marshal.GetLastWin32Error());
            return s.ToString();
        }
    }
}
'@
    }
}

# A folder as the file system finds it, every link and junction followed (\\?\C:\...). The parts that don't exist yet
# are kept as written after the deepest part that does. Throws when a part that exists can't be resolved.
function Get-FinalPath([string]$path) {
    Use-PathCheck
    $at = [IO.Path]::GetFullPath($path)
    if ($at.Length -gt 3) { $at = $at.TrimEnd('\') }
    $rest = ''
    while ($at) {
        $real = [VictoryPathCheck]::Of($at)
        if ($real) { return $real.TrimEnd('\') + $rest }
        $rest = '\' + [IO.Path]::GetFileName($at) + $rest
        $at = [IO.Path]::GetDirectoryName($at)
    }
    throw "no part of $path exists"
}

# True when a folder is, holds or lies inside the user's own save (<state>\data), as the file system finds both (a
# junction to it counts, and so does one into it); true too when that can't be told.
function Test-UserSave([string]$path, [string]$state) {
    try { $p = Get-FinalPath $path; $save = Get-FinalPath (Join-Path $state 'data') } catch { return $true }
    $p -eq $save -or $p.StartsWith("$save\", 'OrdinalIgnoreCase') -or $save.StartsWith("$p\", 'OrdinalIgnoreCase')
}

# The first link (junction, symbolic link) inside a test's folder, none followed: one there could lead the title's
# writes into the user's save, so a test's folders hold none (the folder itself may be a junction to a folder of its
# own). Nothing if there is none or the folder doesn't exist yet; throws if a folder in it can't be read.
function Find-Link([string]$root) {
    Use-PathCheck
    [VictoryPathCheck]::FirstLink($root)
}
