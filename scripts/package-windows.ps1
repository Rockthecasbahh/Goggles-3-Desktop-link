<#
.SYNOPSIS
    Build goggles-link.exe for Windows and assemble a self-contained distribution
    under dist\goggles-link-windows\ plus dist\GogglesLink-Setup.exe (if Inno Setup is installed).
#>
[CmdletBinding()]
param(
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$DepsCache = Join-Path $RepoRoot "target\win-deps"
$StageDir = Join-Path $RepoRoot "dist\goggles-link-windows"
$LibDir = Join-Path $StageDir "lib"
$DriversDir = Join-Path $StageDir "drivers"
$VddStage = Join-Path $DriversDir "vdd"

New-Item -ItemType Directory -Path $DepsCache -Force | Out-Null

if (-not $SkipBuild) {
    Write-Host "==> Building goggles-link (release)..." -ForegroundColor Cyan
    Push-Location $RepoRoot
    try {
        & cargo build --release
        if ($LASTEXITCODE -ne 0) { throw "cargo build --release failed" }
    } finally {
        Pop-Location
    }
}

$ExePath = Join-Path $RepoRoot "target\release\goggles-link.exe"
if (-not (Test-Path $ExePath)) {
    throw "Missing built binary: $ExePath"
}

Write-Host "==> Preparing staging directory: $StageDir" -ForegroundColor Cyan
$StagedExe = Join-Path $StageDir "goggles-link.exe"
Get-Process goggles-link -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $StagedExe } | Stop-Process -Force -ErrorAction SilentlyContinue
$StagedAdb = Join-Path $LibDir "adb.exe"
if (Test-Path $StagedAdb) {
    $prevEap = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    & $StagedAdb kill-server 2>&1 | Out-Null
    $ErrorActionPreference = $prevEap
    Get-Process adb -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $StagedAdb } | Stop-Process -Force -ErrorAction SilentlyContinue
}
if (Test-Path $StageDir) {
    Remove-Item -Path $StageDir -Recurse -Force
}
New-Item -ItemType Directory -Path $LibDir, $DriversDir, $VddStage -Force | Out-Null

Copy-Item -Path $ExePath -Destination (Join-Path $StageDir "goggles-link.exe") -Force
Copy-Item -Path (Join-Path $RepoRoot "LICENSE") -Destination $StageDir -Force
Copy-Item -Path (Join-Path $RepoRoot "NOTICE") -Destination $StageDir -Force
Copy-Item -Path (Join-Path $RepoRoot "README.md") -Destination $StageDir -Force

# ---------------------------------------------------------------------------
# 1. Stage standalone ffmpeg.exe
# ---------------------------------------------------------------------------
Write-Host "==> Staging ffmpeg.exe..." -ForegroundColor Cyan
$FfmpegCached = Join-Path $DepsCache "ffmpeg.exe"
if (-not (Test-Path $FfmpegCached)) {
    $cmd = Get-Command ffmpeg.exe -ErrorAction SilentlyContinue
    $resolvedFfmpeg = $null
    if ($cmd) {
        $item = Get-Item $cmd.Source
        if ($item.LinkType -and $item.Target) {
            $target = if ($item.Target -is [array]) { $item.Target[0] } else { $item.Target }
            if (Test-Path $target) { $resolvedFfmpeg = $target }
        } elseif ($item.Length -gt 1000000) {
            $resolvedFfmpeg = $item.FullName
        }
    }
    if (-not $resolvedFfmpeg) {
        $wingetFfmpeg = Get-ChildItem "$env:LOCALAPPDATA\Microsoft\WinGet\Packages" -Recurse -Filter "ffmpeg.exe" -ErrorAction SilentlyContinue |
            Where-Object { $_.Length -gt 1000000 } | Select-Object -First 1
        if ($wingetFfmpeg) { $resolvedFfmpeg = $wingetFfmpeg.FullName }
    }
    if ($resolvedFfmpeg) {
        Copy-Item -Path $resolvedFfmpeg -Destination $FfmpegCached -Force
    } else {
        Write-Host "    Downloading Gyan.FFmpeg essentials..."
        $ffZip = Join-Path $DepsCache "ffmpeg-essentials.zip"
        Invoke-WebRequest -Uri "https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip" -OutFile $ffZip -UseBasicParsing
        $ffExt = Join-Path $DepsCache "ffmpeg-ext"
        Expand-Archive -Path $ffZip -DestinationPath $ffExt -Force
        $ffBin = Get-ChildItem $ffExt -Recurse -Filter "ffmpeg.exe" | Select-Object -First 1
        if (-not $ffBin) { throw "ffmpeg.exe not found inside downloaded archive" }
        Copy-Item -Path $ffBin.FullName -Destination $FfmpegCached -Force
    }
}
Copy-Item -Path $FfmpegCached -Destination (Join-Path $LibDir "ffmpeg.exe") -Force

# ---------------------------------------------------------------------------
# 2. Stage Android platform-tools (adb.exe + AdbWinApi.dll + AdbWinUsbApi.dll)
# ---------------------------------------------------------------------------
Write-Host "==> Staging adb.exe (Android platform-tools)..." -ForegroundColor Cyan
$PtCache = Join-Path $DepsCache "platform-tools"
$AdbFiles = @("adb.exe", "AdbWinApi.dll", "AdbWinUsbApi.dll")
$MissingAdb = $AdbFiles | Where-Object { -not (Test-Path (Join-Path $PtCache $_)) }
if ($MissingAdb) {
    $localPt = @(
        "$env:LOCALAPPDATA\Android\Sdk\platform-tools",
        "C:\Android\platform-tools"
    )
    $cmdAdb = Get-Command adb.exe -ErrorAction SilentlyContinue
    if ($cmdAdb) { $localPt += (Split-Path -Parent $cmdAdb.Source) }
    $foundPt = $localPt | Where-Object {
        $dir = $_
        $dir -and ($AdbFiles | ForEach-Object { Test-Path (Join-Path $dir $_) }) -notcontains $false
    } | Select-Object -First 1

    if ($foundPt) {
        New-Item -ItemType Directory -Path $PtCache -Force | Out-Null
        foreach ($f in ($AdbFiles + @("libwinpthread-1.dll"))) {
            $src = Join-Path $foundPt $f
            if (Test-Path $src) { Copy-Item -Path $src -Destination (Join-Path $PtCache $f) -Force }
        }
    } else {
        $ptZip = Join-Path $DepsCache "platform-tools-latest-windows.zip"
        if (-not (Test-Path $ptZip)) {
            Write-Host "    Downloading Google Android platform-tools..."
            Invoke-WebRequest -Uri "https://dl.google.com/android/repository/platform-tools-latest-windows.zip" -OutFile $ptZip -UseBasicParsing
        }
        Expand-Archive -Path $ptZip -DestinationPath $DepsCache -Force
    }
}
foreach ($f in ($AdbFiles + @("libwinpthread-1.dll"))) {
    $src = Join-Path $PtCache $f
    if (Test-Path $src) {
        Copy-Item -Path $src -Destination (Join-Path $LibDir $f) -Force
    } elseif ($f -ne "libwinpthread-1.dll") {
        throw "Missing $src"
    }
}

# ---------------------------------------------------------------------------
# 3. Stage WinUSB INF + signed Virtual Display Driver (MttVDD 25.7.23) + NefCon
# ---------------------------------------------------------------------------
Write-Host "==> Staging drivers (WinUSB + Virtual Display Driver)..." -ForegroundColor Cyan
Copy-Item -Path (Join-Path $RepoRoot "drivers\dji-goggles3-winusb.inf") -Destination $DriversDir -Force
Copy-Item -Path (Join-Path $RepoRoot "drivers\install-drivers.ps1") -Destination $DriversDir -Force
Copy-Item -Path (Join-Path $RepoRoot "drivers\uninstall-drivers.ps1") -Destination $DriversDir -Force
Copy-Item -Path (Join-Path $RepoRoot "drivers\vdd_settings.xml") -Destination (Join-Path $VddStage "vdd_settings.xml") -Force

$VddCache = Join-Path $DepsCache "vdd-25.7.23"
if (-not (Test-Path (Join-Path $VddCache "VirtualDisplayDriver\MttVDD.inf"))) {
    $vddZip = Join-Path $DepsCache "VirtualDisplayDriver-x86.Driver.Only.zip"
    if (-not (Test-Path $vddZip)) {
        Write-Host "    Downloading signed Virtual Display Driver (25.7.23)..."
        Invoke-WebRequest -Uri "https://github.com/VirtualDrivers/Virtual-Display-Driver/releases/download/25.7.23/VirtualDisplayDriver-x86.Driver.Only.zip" -OutFile $vddZip -UseBasicParsing
    }
    Expand-Archive -Path $vddZip -DestinationPath $VddCache -Force
}
foreach ($f in @("MttVDD.inf", "MttVDD.dll", "mttvdd.cat")) {
    $src = Join-Path $VddCache "VirtualDisplayDriver\$f"
    if (-not (Test-Path $src)) { throw "Missing VDD file: $src" }
    Copy-Item -Path $src -Destination (Join-Path $VddStage $f) -Force
}

$NefConCache = Join-Path $DepsCache "nefcon-1.14.0"
if (-not (Test-Path (Join-Path $NefConCache "x64\nefconw.exe"))) {
    $nefZip = Join-Path $DepsCache "nefcon_v1.14.0.zip"
    if (-not (Test-Path $nefZip)) {
        Write-Host "    Downloading NefCon v1.14.0..."
        Invoke-WebRequest -Uri "https://github.com/nefarius/nefcon/releases/download/v1.14.0/nefcon_v1.14.0.zip" -OutFile $nefZip -UseBasicParsing
    }
    Expand-Archive -Path $nefZip -DestinationPath $NefConCache -Force
}
Copy-Item -Path (Join-Path $NefConCache "x64\nefconw.exe") -Destination (Join-Path $VddStage "nefconw.exe") -Force

Write-Host "==> Staged standalone folder: $StageDir" -ForegroundColor Green

# ---------------------------------------------------------------------------
# 4. Build single-file installer if Inno Setup (ISCC.exe) is installed
# ---------------------------------------------------------------------------
$Iscc = Get-Command iscc.exe -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Source -ErrorAction SilentlyContinue
if (-not $Iscc) {
    $candidates = @(
        "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
        "$env:ProgramFiles\Inno Setup 6\ISCC.exe",
        "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe"
    )
    $Iscc = $candidates | Where-Object { Test-Path $_ } | Select-Object -First 1
}

if ($Iscc) {
    Write-Host "==> Building Windows installer with Inno Setup..." -ForegroundColor Cyan
    $IssPath = Join-Path $RepoRoot "packaging\windows\goggles-link.iss"
    & $Iscc $IssPath
    if ($LASTEXITCODE -ne 0) { throw "ISCC.exe failed with exit code $LASTEXITCODE" }
    Write-Host "==> Installer created: $(Join-Path $RepoRoot 'dist\GogglesLink-Setup.exe')" -ForegroundColor Green
} else {
    Write-Host "INFO: Inno Setup 6 (ISCC.exe) not found; skipping installer build." -ForegroundColor Yellow
}
