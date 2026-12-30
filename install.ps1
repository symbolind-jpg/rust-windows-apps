# Installs the programs and lets them answer in place of the ones in Windows.
# For the current user only, without administrator rights. To undo: uninstall.ps1
param([string]$From = "$PSScriptRoot\target\release-fast")
$ErrorActionPreference = 'Stop'
if (Test-Path "$PSScriptRoot\programs") { $From = "$PSScriptRoot\programs" }
$prog = "$env:LOCALAPPDATA\Programs"
$start = "$env:APPDATA\Microsoft\Windows\Start Menu\Programs"
$all = [ordered]@{
    setari = 'SetarileMele'; poze = 'PozeleMele'; notite = 'NotiteleMele'; filme = 'FilmeleMele'; pdfuri = 'PdfurileMele'; capturi = 'CapturileMele'
    ceas = 'CeasulMeu'; reportofon = 'Reportofon'; forja = 'Forja'; vizor = 'Vizor'; zile = 'Zile'; biletele = 'Bilet'; birou = 'Birou'
    arhive = 'Arhive'; documente = 'Documente'; fonturi = 'Fonturi'; copii = 'Copii'
}

# Romanian stays for those who had the programs before there was a choice; later it is in Settings.
$lang = 'HKCU:\Software\RustApps'
if ((Test-Path "$prog\SetarileMele\setari.exe") -and $null -eq (Get-ItemProperty $lang -ErrorAction SilentlyContinue).Limba) {
    New-Item $lang -Force | Out-Null; Set-ItemProperty $lang Limba 1 -Type DWord
}
$ro = (Get-ItemProperty $lang -ErrorAction SilentlyContinue).Limba -eq 1 -or ($null -eq (Get-ItemProperty $lang -ErrorAction SilentlyContinue).Limba -and ((Get-WinUserLanguageList).LanguageTag -match '^ro'))

# The keys watcher keeps its file in use while it runs.
Get-CimInstance Win32_Process -Filter "Name='capturi.exe'" | Where-Object { $_.CommandLine -like '*--paza*' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }
# So does the one that waits for a right click on the desktop.
if (Test-Path "$prog\Birou\birou.exe") { Start-Process "$prog\Birou\birou.exe" '--opreste' -Wait }
# And the one that makes the backups.
Get-CimInstance Win32_Process -Filter "Name='copii.exe'" | Where-Object { $_.CommandLine -like '*--paza*' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }
Start-Sleep -Milliseconds 500
foreach ($p in $all.Keys) {
    if (-not (Test-Path "$From\$p.exe")) { "$p : missing, skipped"; continue }
    $r = Start-Process "$From\$p.exe" '--instaleaza' -Wait -PassThru
    $to = "$prog\$($all[$p])\$p.exe"
    $same = (Test-Path $to) -and ((Get-FileHash $to).Hash -eq (Get-FileHash "$From\$p.exe").Hash)
    "$p : $(if ($r.ExitCode -eq 0 -and $same) { 'done' } else { 'FAILED' })"
}

# Our window for opening and saving files in other programs: only copied, it is turned on in Settings, under Look.
# Programs that are open may be using it, so the old files are set aside.
New-Item -ItemType Directory -Force "$prog\Alege" | Out-Null
Get-ChildItem "$prog\Alege\*.old" | Remove-Item -Force -ErrorAction SilentlyContinue
foreach ($f in 'alege.exe', 'fereastra.dll') {
    if (-not (Test-Path "$From\$f")) { "$f : missing, skipped"; continue }
    $to = "$prog\Alege\$f"
    if ((Test-Path $to) -and (Get-FileHash $to).Hash -eq (Get-FileHash "$From\$f").Hash) { "$f : done"; continue }
    if (Test-Path $to) { Move-Item $to "$to.$(Get-Random).old" }
    Copy-Item "$From\$f" $to; "$f : done"
}
$setari = "$prog\SetarileMele\setari.exe"; $capturi = "$prog\CapturileMele\capturi.exe"; $notite = "$prog\NotiteleMele\notite.exe"; $forja = "$prog\Forja\forja.exe"; $biletele = "$prog\Bilet\biletele.exe"

# PrtScn, Win+Shift+S: screenshot. Win+Shift+T: copy text. Win+Shift+R: film. Win+I: settings. Ctrl+Shift+Esc: what is running.
Set-ItemProperty 'HKCU:\Control Panel\Keyboard' PrintScreenKeyForSnippingEnabled 0 -Type DWord
# These start when you sign in, under the names seen in the list of startup apps.
$run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
Remove-ItemProperty $run CapturileMele, Bilet -ErrorAction SilentlyContinue
Set-ItemProperty $run Capture "`"$capturi`" --paza"
Start-Process $capturi '--paza'

# The sticky notes left on the screen come back when you sign in; with none, nothing stays open.
Set-ItemProperty $run Sticky "`"$biletele`" --pornire"

# The menu on the desktop.
Set-ItemProperty $run Desktop "`"$prog\Birou\birou.exe`" --paza"
Start-Process "$prog\Birou\birou.exe" '--paza'

# Backup watches the clock only for those who chose days in it.
if ((Get-ItemProperty $run -ErrorAction SilentlyContinue).Backup) { Start-Process "$prog\Copii\copii.exe" '--paza' }

# The calculator: in Start and on its key.
$l = (New-Object -ComObject WScript.Shell).CreateShortcut("$start\Calculator.lnk")
$l.TargetPath = $setari; $l.Arguments = '--calculator'; $l.Description = $(if ($ro) { 'Calculator' } else { 'Calculator, from our Settings' }); $l.Save()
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
    Set-Item "HKCU:\Software\Classes\$k" $(if ($ro) { "Deschide " + [char]0xEE + "n Terminal" } else { 'Open in Terminal' })
    Set-ItemProperty "HKCU:\Software\Classes\$k" Icon "$forja,0"
    Set-Item "HKCU:\Software\Classes\$k\command" "`"$forja`" `"%V`""
}
"In Start: Settings, Photos, Notes, Player, PDF, Capture, Clock, Recorder, Terminal, Camera, Calendar, Sticky, Desktop, Archive, Documents, Fonts, Backup"
