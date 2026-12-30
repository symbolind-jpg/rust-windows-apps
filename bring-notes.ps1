# Brings the notes from Sticky Notes into Sticky, and unsaved Notepad text into Documents\Notițe.
# Run it before remove-windows-apps.ps1. It deletes and changes nothing of what was there.
param(
    [string]$StickyNotes = "$env:LOCALAPPDATA\Packages\Microsoft.MicrosoftStickyNotes_8wekyb3d8bbwe\LocalState",
    [string]$Notepad = "$env:LOCALAPPDATA\Packages\Microsoft.WindowsNotepad_8wekyb3d8bbwe\LocalState\TabState",
    [string]$Into = "$env:APPDATA\Bilet\biletele.json",
    [string]$Texts = (Join-Path ([Environment]::GetFolderPath('MyDocuments')) ('Noti' + [char]0x21B + 'e'))
)
$ErrorActionPreference = 'Stop'
$utf8 = New-Object Text.UTF8Encoding $false

# Windows has its own SQLite, which is what Sticky Notes keeps its notes in.
Add-Type @'
using System; using System.Collections.Generic; using System.Runtime.InteropServices; using System.Text;
public static class NotesDb {
    const string L = "winsqlite3.dll"; const CallingConvention C = CallingConvention.StdCall;
    [DllImport(L, CallingConvention = C)] static extern int sqlite3_open_v2(byte[] file, out IntPtr db, int flags, IntPtr vfs);
    [DllImport(L, CallingConvention = C)] static extern int sqlite3_prepare_v2(IntPtr db, byte[] sql, int n, out IntPtr st, IntPtr tail);
    [DllImport(L, CallingConvention = C)] static extern int sqlite3_step(IntPtr st);
    [DllImport(L, CallingConvention = C)] static extern IntPtr sqlite3_column_text(IntPtr st, int i);
    [DllImport(L, CallingConvention = C)] static extern int sqlite3_column_bytes(IntPtr st, int i);
    [DllImport(L, CallingConvention = C)] static extern int sqlite3_finalize(IntPtr st);
    [DllImport(L, CallingConvention = C)] static extern int sqlite3_close(IntPtr db);
    static byte[] Z(string s) { return Encoding.UTF8.GetBytes(s + "\0"); }
    public static List<string[]> Read(string file, string sql, int columns) {
        var all = new List<string[]>(); IntPtr db, st;
        if (sqlite3_open_v2(Z(file), out db, 2, IntPtr.Zero) != 0) throw new Exception("could not open the notes");
        try {
            if (sqlite3_prepare_v2(db, Z(sql), -1, out st, IntPtr.Zero) != 0) throw new Exception("could not read the notes");
            int r;
            while ((r = sqlite3_step(st)) == 100) {
                var row = new string[columns];
                for (int i = 0; i < columns; i++) {
                    var p = sqlite3_column_text(st, i); var b = new byte[sqlite3_column_bytes(st, i)];
                    if (p != IntPtr.Zero) Marshal.Copy(p, b, 0, b.Length);
                    row[i] = Encoding.UTF8.GetString(b);
                }
                all.Add(row);
            }
            sqlite3_finalize(st);
            if (r != 101) throw new Exception("the notes stopped halfway");
        } finally { sqlite3_close(db); }
        return all;
    }
}
'@

if (Test-Path "$StickyNotes\plum.sqlite") {
    $tmp = Join-Path $env:TEMP ([guid]::NewGuid())
    New-Item $tmp -ItemType Directory | Out-Null
    try {
        Copy-Item "$StickyNotes\plum.sqlite*" $tmp
        $rows = [NotesDb]::Read("$tmp\plum.sqlite", 'select Text, Theme, IsOpen from Note where DeletedAt is null order by CreatedAt', 3)
    } finally { Remove-Item $tmp -Recurse -Force }
    $notes = @()
    if (Test-Path $Into) { $notes = @(([IO.File]::ReadAllText($Into, $utf8) | ConvertFrom-Json).biletele) }
    $colour = @{ Yellow = 0; Green = 1; Blue = 2; Pink = 3; Purple = 4; White = 5; Charcoal = 5; Gray = 5 }
    $id = [int]($notes | Measure-Object id -Maximum).Maximum
    $brought = 0; $i = -1
    foreach ($r in $rows) {
        $i++
        $text = ($r[0] -replace '\\id=[0-9a-f-]{36} ?', '' -replace "`r`n?", "`n").Trim()
        if (-not $text -or @($notes | Where-Object { $_.text.Trim() -ceq $text }).Count) { continue }
        $id++; $brought++
        $notes += [pscustomobject]@{ id = $id; text = $text; culoare = [int]$colour[$r[1]]; deasupra = $false; strans = ($r[2] -ne '1'); loc = @((140 + 300 * ($i % 4)), (120 + 300 * [math]::Floor($i / 4)), 280, 280) }
    }
    if ($brought) {
        New-Item (Split-Path $Into) -ItemType Directory -Force | Out-Null
        [IO.File]::WriteAllText($Into, (ConvertTo-Json @{ biletele = @($notes) } -Depth 5), $utf8)
    }
    "Sticky notes brought: $brought of $($rows.Count)"
} else { 'Sticky notes: none' }

# Notepad keeps each tab in a file: a short header (with the path, for a tab opened from a file), the
# length, the text, a checksum. Brought here: tabs never saved, and tabs whose file is gone.
function Read-Shared([string]$path) {
    # Notepad may be open and still writing them.
    $f = New-Object IO.FileStream $path, 'Open', 'Read', 'ReadWrite, Delete'
    try { $m = New-Object IO.MemoryStream; $f.CopyTo($m); , $m.ToArray() } finally { $f.Dispose() }
}
function Read-Number([byte[]]$b, [int]$at) {
    $n = [long]0; $shift = 0
    while ($at -lt $b.Length -and $shift -lt 35) { $x = $b[$at]; $at++; $n = $n -bor ([long]($x -band 127) -shl $shift); $shift += 7; if ($x -lt 128) { return $n, $at } }
    return [long]-1, $at
}
$brought = 0; $there = 0; $unread = 0
if (Test-Path $Notepad) {
    foreach ($f in Get-ChildItem $Notepad -Filter *.bin | Where-Object { $_.Name -notmatch '\.[01]\.bin$' }) {
        try { $b = Read-Shared $f.FullName } catch { $unread++; continue }
        if ($b.Length -lt 12 -or $b[0] -ne 0x4E -or $b[1] -ne 0x50) { continue }
        $from = 4; $name = 'Text nesalvat din Notepad'
        if ($b[3] -eq 1) {
            $n, $from = Read-Number $b 4
            if ($n -le 0 -or $from + 2 * $n -gt $b.Length) { continue }
            $path = [Text.Encoding]::Unicode.GetString($b, $from, 2 * $n); $from += 2 * $n
            if (Test-Path -LiteralPath $path) { continue }
            $name = [IO.Path]::GetFileNameWithoutExtension($path) + ' (din Notepad)'
        } elseif ($b[3] -ne 0) { continue }
        $text = $null
        for ($at = $from; $at -lt [math]::Min($from + 90, $b.Length); $at++) {
            $n, $j = Read-Number $b $at
            if ($n -le 0 -or $b.Length - ($j + 2 * $n) -ne 5) { continue }
            # A header read as if it were text has characters nobody types.
            $try = [Text.Encoding]::Unicode.GetString($b, $j, 2 * $n)
            if ($try -notmatch '[\x00-\x08\x0B\x0C\x0E-\x1F]') { $text = $try -replace "`r`n?|`n", "`r`n"; break }
        }
        if (-not $text -and $b.Length - $from -gt 200) { $unread++ }
        if (-not $text -or -not $text.Trim()) { continue }
        New-Item $Texts -ItemType Directory -Force | Out-Null
        for ($k = 1; ; $k++) {
            $to = Join-Path $Texts "$name$(if ($k -gt 1) { " ($k)" }).txt"
            if (-not (Test-Path -LiteralPath $to)) { [IO.File]::WriteAllText($to, $text, $utf8); $brought++; break }
            if ([IO.File]::ReadAllText($to, $utf8) -ceq $text) { $there++; break }
        }
    }
}
"Notepad texts brought: $brought, already there: $there, could not be read: $unread"
