# Takes out everything install.ps1 put in. Your notes, pictures and other files stay.
$prog = "$env:LOCALAPPDATA\Programs"; $start = "$env:APPDATA\Microsoft\Windows\Start Menu\Programs"
Get-CimInstance Win32_Process -Filter "Name='capturi.exe'" | Where-Object { $_.CommandLine -like '*--paza*' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }
if (Test-Path "$prog\Birou\birou.exe") { Start-Process "$prog\Birou\birou.exe" '--opreste' -Wait; Start-Sleep -Milliseconds 500 }
Get-CimInstance Win32_Process -Filter "Name='copii.exe'" | Where-Object { $_.CommandLine -like '*--paza*' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }
# The window for files first: programs must find the one in Windows again.
foreach ($c in '{DC1C5A9C-E88A-4DDE-A5A1-60F82A20AEF7}', '{C0B4E2F3-BA21-4773-8DBA-335EC946EB8B}') { Remove-Item "HKCU:\Software\Classes\CLSID\$c" -Recurse -ErrorAction SilentlyContinue }
Remove-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' Capture, Sticky, Desktop, Backup, CapturileMele, Bilet -ErrorAction SilentlyContinue
Set-ItemProperty 'HKCU:\Control Panel\Keyboard' PrintScreenKeyForSnippingEnabled 1 -Type DWord
foreach ($k in 'Software\Microsoft\Windows\CurrentVersion\Explorer\AppKey\18', 'Software\Microsoft\Windows\CurrentVersion\App Paths\notepad.exe', 'Software\Microsoft\Windows\CurrentVersion\App Paths\mspaint.exe', 'Software\Microsoft\Windows\CurrentVersion\App Paths\taskmgr.exe', 'Software\Classes\Directory\shell\Forja', 'Software\Classes\Directory\Background\shell\Forja') {
    Remove-Item "HKCU:\$k" -Recurse -ErrorAction SilentlyContinue
}
Remove-Item "$start\Calculator.lnk" -ErrorAction SilentlyContinue
foreach ($x in 'SetarileMele\setari', 'PozeleMele\poze', 'NotiteleMele\notite', 'FilmeleMele\filme', 'PdfurileMele\pdfuri', 'CapturileMele\capturi', 'CeasulMeu\ceas', 'Reportofon\reportofon', 'Forja\forja', 'Vizor\vizor', 'Zile\zile', 'Bilet\biletele', 'Birou\birou', 'Arhive\arhive', 'Documente\documente', 'Fonturi\fonturi', 'Copii\copii') {
    if (Test-Path "$prog\$x.exe") { Start-Process "$prog\$x.exe" '--dezinstaleaza' -Wait; "$x : removed (you can delete its folder)" }
}
