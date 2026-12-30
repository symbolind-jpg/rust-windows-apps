# Installs the programs and lets them answer in place of the ones in Windows.
# For the current user only, without administrator rights. To undo: uninstall.ps1
param([string]$From = "$PSScriptRoot\target\release-fast")
$ErrorActionPreference = 'Stop'
if (Test-Path "$PSScriptRoot\programs") { $From = "$PSScriptRoot\programs" }
$prog = "$env:LOCALAPPDATA\Programs"
$start = "$env:APPDATA\Microsoft\Windows\Start Menu\Programs"
$all = [ordered]@{
    setari = 'SetarileMele'; poze = 'PozeleMele'; notite = 'NotiteleMele'; filme = 'FilmeleMele'; pdfuri = 'PdfurileMele'; capturi = 'CapturileMele'
    ceas = 'CeasulMeu'; reportofon = 'Reportofon'; forja = 'Forja'; vizor = 'Vizor'; zile = 'Zile'; biletele = 'Bilet'
}

# The keys watcher keeps its file in use while it runs.
Get-CimInstance Win32_Process -Filter "Name='capturi.exe'" | Where-Object { $_.CommandLine -like '*--paza*' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }
Start-Sleep -Milliseconds 500
foreach ($p in $all.Keys) {
    if (-not (Test-Path "$From\$p.exe")) { "$p : missing, skipped"; continue }
    $r = Start-Process "$From\$p.exe" '--instaleaza' -Wait -PassThru
    $to = "$prog\$($all[$p])\$p.exe"
    $same = (Test-Path $to) -and ((Get-FileHash $to).Hash -eq (Get-FileHash "$From\$p.exe").Hash)
    "$p : $(if ($r.ExitCode -eq 0 -and $same) { 'done' } else { 'FAILED' })"
}
$setari = "$prog\SetarileMele\setari.exe"; $capturi = "$prog\CapturileMele\capturi.exe"; $notite = "$prog\NotiteleMele\notite.exe"; $forja = "$prog\Forja\forja.exe"; $biletele = "$prog\Bilet\biletele.exe"

# PrtScn, Win+Shift+S: screenshot. Win+Shift+T: copy text. Win+Shift+R: film. Win+I: settings. Ctrl+Shift+Esc: what is running.
Set-ItemProperty 'HKCU:\Control Panel\Keyboard' PrintScreenKeyForSnippingEnabled 0 -Type DWord
Set-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' CapturileMele "`"$capturi`" --paza"
Start-Process $capturi '--paza'

# The sticky notes left on the screen come back when you sign in; with none, nothing stays open.
Set-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' Bilet "`"$biletele`" --pornire"

# The calculator: in Start and on its key.
$l = (New-Object -ComObject WScript.Shell).CreateShortcut("$start\Calculator.lnk")
$l.TargetPath = $setari; $l.Arguments = '--calculator'; $l.Description = 'Calculatorul din setari'; $l.Save()
$k = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\AppKey\18'
New-Item $k -Force | Out-Null; Set-ItemProperty $k ShellExecute "$start\Calculator.lnk"

# The old names, typed in the Run box or asked for by other programs.
foreach ($x in @(@('notepad.exe', $notite), @('mspaint.exe', $capturi), @('taskmgr.exe', $setari))) {
    $k = "HKCU:\Software\Microsoft\Windows\CurrentVersion\App Paths\$($x[0])"
    New-Item $k -Force | Out-Null; Set-Item $k $x[1]
}

# Right click on a folder: our terminal.
foreach ($k in 'Directory\shell\Forja', 'Directory\Background\shell\Forja') {
    New-Item "HKCU:\Software\Classes\$k\command" -Force | Out-Null
    Set-Item "HKCU:\Software\Classes\$k" ("Deschide " + [char]0xEE + "n Terminal")
    Set-ItemProperty "HKCU:\Software\Classes\$k" Icon "$forja,0"
    Set-Item "HKCU:\Software\Classes\$k\command" "`"$forja`" `"%V`""
}
"In Start: Settings, Photos, Notes, Player, PDF, Capture, Clock, Recorder, Terminal, Camera, Calendar, Sticky"
