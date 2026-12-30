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

# Notepad keeps each unsaved tab in a file: a short header, the length, the text, a checksum.
$found = 0
if (Test-Path $Notepad) {
    foreach ($f in Get-ChildItem $Notepad -Filter *.bin | Where-Object { $_.Name -notmatch '\.[01]\.bin$' }) {
        $b = [IO.File]::ReadAllBytes($f.FullName)
        if ($b.Length -lt 12 -or $b[0] -ne 0x4E -or $b[1] -ne 0x50 -or $b[3] -ne 0) { continue }
        for ($at = 4; $at -lt [math]::Min(40, $b.Length); $at++) {
            $n = [long]0; $shift = 0; $j = $at
            while ($j -lt $b.Length -and $shift -lt 35) { $x = $b[$j]; $j++; $n = $n -bor ([long]($x -band 127) -shl $shift); $shift += 7; if ($x -lt 128) { break } }
            if ($n -gt 0 -and $b.Length - ($j + 2 * $n) -eq 5) {
                $found++
                New-Item $Texts -ItemType Directory -Force | Out-Null
                $to = Join-Path $Texts "Text nesalvat din Notepad$(if ($found -gt 1) { " ($found)" }).txt"
                if (-not (Test-Path $to)) { [IO.File]::WriteAllText($to, ([Text.Encoding]::Unicode.GetString($b, $j, 2 * $n) -replace "`r`n?|`n", "`r`n"), $utf8) }
                break
            }
        }
    }
}
"Unsaved Notepad texts brought: $found"
