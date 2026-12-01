# Silent post-install driver setup for Goggles Link (runs elevated via Inno Setup).
$ErrorActionPreference = "Continue"
$driversDir = Split-Path -Parent $MyInvocation.MyCommand.Path

# 1. Register DJI Goggles 3 WinUSB INF (best-effort; succeeds if policy allows or cert trusted).
$winusbInf = Join-Path $driversDir "dji-goggles3-winusb.inf"
if (Test-Path $winusbInf) {
    & pnputil.exe /add-driver $winusbInf /install 2>&1 | Out-Null
}

# 2. Configure and install the signed Virtual Display Driver (MttVDD) for 100 Hz Extend Mode.
$vddDir = Join-Path $driversDir "vdd"
$vddInf = Join-Path $vddDir "MttVDD.inf"
$vddCat = Join-Path $vddDir "mttvdd.cat"
$nefcon = Join-Path $vddDir "nefconw.exe"
$xmlSrc = Join-Path $vddDir "vdd_settings.xml"

if (Test-Path $vddInf) {
    # Ensure MttVDD reads our 1920x1080 @ 100 Hz configuration from C:\VirtualDisplayDriver
    $cfgDir = "C:\VirtualDisplayDriver"
    New-Item -ItemType Directory -Path $cfgDir -Force | Out-Null
    if (Test-Path $xmlSrc) {
        Copy-Item -Path $xmlSrc -Destination (Join-Path $cfgDir "vdd_settings.xml") -Force
    }

    # Trust the embedded SignPath certificate from mttvdd.cat so installation is completely silent.
    if (Test-Path $vddCat) {
        try {
            $catBytes = [System.IO.File]::ReadAllBytes($vddCat)
            $certs = New-Object System.Security.Cryptography.X509Certificates.X509Certificate2Collection
            $certs.Import($catBytes)
            $tmpCertDir = Join-Path $env:TEMP "goggles-link-vdd-certs"
            New-Item -ItemType Directory -Path $tmpCertDir -Force | Out-Null
            foreach ($cert in $certs) {
                $cerPath = Join-Path $tmpCertDir "$($cert.Thumbprint).cer"
                [System.IO.File]::WriteAllBytes($cerPath, $cert.Export([System.Security.Cryptography.X509Certificates.X509ContentType]::Cert))
                Import-Certificate -FilePath $cerPath -CertStoreLocation "Cert:\LocalMachine\TrustedPublisher" | Out-Null
            }
            Remove-Item -Path $tmpCertDir -Recurse -Force -ErrorAction SilentlyContinue
        } catch {
            # Continue even if cert is already present
        }
    }

    # Check if Root\MttVDD is already installed; if not, create + install via nefconw.exe
    $vddDevs = Get-PnpDevice -Class Display -ErrorAction SilentlyContinue | Where-Object {
        $_.InstanceId -match "MTTVDD" -or ($_.FriendlyName -match "Virtual Display Driver" -and $_.FriendlyName -notmatch "SudoMaker")
    }
    if (-not $vddDevs) {
        if (Test-Path $nefcon) {
            Push-Location $vddDir
            & $nefcon install $vddInf "Root\MttVDD" 2>&1 | Out-Null
            Pop-Location
            Start-Sleep -Seconds 3
        } else {
            & pnputil.exe /add-driver $vddInf /install 2>&1 | Out-Null
        }
        $vddDevs = Get-PnpDevice -Class Display -ErrorAction SilentlyContinue | Where-Object {
            $_.InstanceId -match "MTTVDD" -or ($_.FriendlyName -match "Virtual Display Driver" -and $_.FriendlyName -notmatch "SudoMaker")
        }
    }

    # Keep the Virtual Display Driver permanently enabled in Device Manager so runtime
    # Extend Screen toggles attach/detach the virtual monitor via CCD with zero UAC prompts.
    foreach ($dev in $vddDevs) {
        if ($dev.Problem -eq "CM_PROB_DISABLED" -or $dev.Status -ne "OK") {
            Enable-PnpDevice -InstanceId $dev.InstanceId -Confirm:$false -ErrorAction SilentlyContinue | Out-Null
        }
    }
    $appExe = Join-Path (Split-Path -Parent $driversDir) "goggles-link.exe"
    if (Test-Path $appExe) {
        & $appExe --enable-vdd 2>&1 | Out-Null
        & $appExe --bind-connected-usb 2>&1 | Out-Null
    }
}
exit 0
