# Uninstalls the Windows apps that now have a replacement. Each can be put back, free, from the Microsoft Store.
# What was saved in them is first copied to Documents\From the Windows apps.
param([string[]]$Keep = @())
$to = Join-Path ([Environment]::GetFolderPath('MyDocuments')) 'From the Windows apps'
$names = 'Microsoft.Windows.Photos', 'Microsoft.WindowsAlarms', 'Microsoft.WindowsSoundRecorder', 'Microsoft.WindowsCamera', 'Microsoft.MicrosoftStickyNotes', 'Microsoft.Paint', 'Microsoft.WindowsNotepad', 'Microsoft.WindowsCalculator', 'Microsoft.ZuneMusic', 'Microsoft.ScreenSketch'
foreach ($n in $names | Where-Object { $_ -notin $Keep }) {
    $p = Get-AppxPackage $n
    if (-not $p) { "$n : not installed"; continue }
    $old = "$env:LOCALAPPDATA\Packages\$($p.PackageFamilyName)\LocalState"
    if (Get-ChildItem $old -Recurse -File -ErrorAction SilentlyContinue | Select-Object -First 1) {
        New-Item "$to\$n" -ItemType Directory -Force | Out-Null
        robocopy $old "$to\$n" /E /XJ /R:1 /W:1 /NFL /NDL /NJH /NJS | Out-Null
        if ($LASTEXITCODE -ge 8) { "$n : could not copy what was in it, so it stays (close it and run this again)"; continue }
    }
    try { $p | Remove-AppxPackage -ErrorAction Stop; "$n : removed" } catch { "$n : Windows refused ($($_.Exception.Message.Split([char]10)[0]))" }
}
