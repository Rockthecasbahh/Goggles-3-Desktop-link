# Best-effort driver cleanup on uninstall (runs elevated via Inno Setup).
$ErrorActionPreference = "Continue"
$driversDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$nefcon = Join-Path $driversDir "vdd\nefconw.exe"

if (Test-Path $nefcon) {
    & $nefcon --remove-device-node --hardware-id "Root\MttVDD" --class-guid "4D36E968-E325-11CE-BFC1-08002BE10318" 2>&1 | Out-Null
}
exit 0
