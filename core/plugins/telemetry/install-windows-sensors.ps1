# Installs the sensor library the telemetry Windows probe reads temperatures from:
# LibreHardwareMonitorLib into C:\ProgramData\awm\lhm, plus the PawnIO driver it needs.
# Idempotent. Run elevated, e.g. from WSL:
#   powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$(wslpath -w install-windows-sensors.ps1)"
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$lhmVersion = 'v0.9.6'
$lhmSha256 = '086D9F1B5A99E643EDC2CFAAAC16051685B551E4C5AC0B32A57C58C0E529C001'
$pawnVersion = '2.2.0'
$pawnSha256 = '1F519A22E47187F70A1379A48CA604981C4FCF694F4E65B734AAA74A9FBA3032'
$dir = Join-Path $env:ProgramData 'awm\lhm'

function Fetch($url, $sha256) {
    $file = Join-Path $env:TEMP ([IO.Path]::GetFileName($url))
    Invoke-WebRequest -UseBasicParsing $url -OutFile $file
    if ((Get-FileHash $file -Algorithm SHA256).Hash -ne $sha256) { throw "checksum mismatch: $url" }
    $file
}

$pawn = Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\PawnIO' -ErrorAction SilentlyContinue
if (-not $pawn -or [version]$pawn.DisplayVersion -lt [version]$pawnVersion) {
    $setup = Fetch "https://github.com/namazso/PawnIO.Setup/releases/download/$pawnVersion/PawnIO_setup.exe" $pawnSha256
    $p = Start-Process $setup -ArgumentList '-install', '-silent' -Wait -PassThru
    Remove-Item $setup
    if ($p.ExitCode -ne 0) { throw "PawnIO setup exited $($p.ExitCode)" }
    "PawnIO $pawnVersion installed"
}

$stamp = Join-Path $dir 'VERSION'
if ((Get-Content $stamp -ErrorAction SilentlyContinue) -ne $lhmVersion) {
    $zip = Fetch "https://github.com/LibreHardwareMonitor/LibreHardwareMonitor/releases/download/$lhmVersion/LibreHardwareMonitor.zip" $lhmSha256
    if (Test-Path $dir) { Remove-Item $dir -Recurse -Force }
    Expand-Archive $zip $dir
    Remove-Item $zip
    Get-ChildItem $dir -Recurse | Unblock-File
    Set-Content $stamp $lhmVersion
    "LibreHardwareMonitor $lhmVersion installed in $dir"
}
