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
    $existing = & pnputil.exe /enum-devices /class Display 2>&1 | Out-String
    if ($existing -notmatch "MTTVDD|Virtual Display Driver") {
        if (Test-Path $nefcon) {
            Push-Location $vddDir
            & $nefcon install $vddInf "Root\MttVDD" 2>&1 | Out-Null
            Pop-Location
            Start-Sleep -Seconds 3
        } else {
            & pnputil.exe /add-driver $vddInf /install 2>&1 | Out-Null
        }
    }

    # Disable the virtual display device immediately so no ghost monitor appears until Extend Mode is activated.
    $enumOut = & pnputil.exe /enum-devices /class Display 2>&1 | Out-String
    $lines = $enumOut -split "`r?`n"
    $curId = $null
    $curDesc = ""
    foreach ($ln in $lines) {
        $t = $ln.Trim()
        if ($t -eq "") {
            if ($curId -and ($curId -match "MTTVDD" -or $curDesc -match "Virtual Display Driver")) {
                & pnputil.exe /disable-device $curId 2>&1 | Out-Null
            }
            $curId = $null
            $curDesc = ""
            continue
        }
        if ($t -match "^Instance ID:\s*(.+)$") { $curId = $Matches[1].Trim() }
        if ($t -match "^Device Description:\s*(.+)$") { $curDesc = $Matches[1].Trim() }
    }
    if ($curId -and ($curId -match "MTTVDD" -or $curDesc -match "Virtual Display Driver")) {
        & pnputil.exe /disable-device $curId 2>&1 | Out-Null
    }
}
exit 0
