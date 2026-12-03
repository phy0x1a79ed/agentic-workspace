# Copy the extension where Chrome loads it unpacked, and add the switch that hides Chrome's
# debugging bar to every launch path this user can write (DECISIONS.md debug-bar). Idempotent.
param([Parameter(Mandatory)][string]$Source)
$ErrorActionPreference = 'Continue'
$flag = '--silent-debugger-extension-api'

$dest = Join-Path $env:LOCALAPPDATA 'awm\chrome-extension'
New-Item -ItemType Directory -Force -Path $dest | Out-Null
Copy-Item -Path (Join-Path $Source '*') -Destination $dest -Recurse -Force
"browser-desktop: extension folder $dest"

$shell = New-Object -ComObject WScript.Shell
$links = @(
    (Join-Path $env:APPDATA 'Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar\Google Chrome.lnk'),
    (Join-Path ([Environment]::GetFolderPath('Desktop')) 'Google Chrome.lnk'),
    (Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\Google Chrome.lnk')
)
foreach ($path in $links) {
    if (-not (Test-Path $path)) { continue }
    $lnk = $shell.CreateShortcut($path)
    if ($lnk.TargetPath -notlike '*chrome.exe') { continue }
    if ($lnk.Arguments -notlike "*$flag*") {
        $lnk.Arguments = ("$flag " + $lnk.Arguments).Trim()
        $lnk.Save()
        "browser-desktop: added the switch to $path"
    }
}

foreach ($class in 'ChromeHTML', 'ChromePDF') {
    $machine = "HKLM:\SOFTWARE\Classes\$class\shell\open\command"
    if (-not (Test-Path $machine)) { continue }
    $command = (Get-ItemProperty -Path $machine).'(default)'
    if (-not $command -or $command -like "*$flag*") { continue }
    $ours = $command -replace '^("[^"]*chrome\.exe")', "`$1 $flag"
    $user = "HKCU:\Software\Classes\$class\shell\open\command"
    if ((Test-Path $user) -and (Get-ItemProperty -Path $user).'(default)' -eq $ours) { continue }
    New-Item -Force -Path $user | Out-Null
    Set-ItemProperty -Path $user -Name '(default)' -Value $ours
    "browser-desktop: $class opens links with the switch"
}

$browser = Get-CimInstance Win32_Process -Filter "Name='chrome.exe'" | Where-Object { $_.CommandLine -notmatch '--type=' } | Select-Object -First 1
if (-not $browser) { "browser-desktop: Chrome is not running" }
elseif ($browser.CommandLine -like "*$flag*") { "browser-desktop: the running Chrome hides the debugging bar" }
else { "browser-desktop: the running Chrome started without the switch, so it shows the debugging bar until its next start" }
