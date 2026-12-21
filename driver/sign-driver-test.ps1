#Requires -Version 5.1
<#
.SYNOPSIS
    Test-signs HyperDriveVmd.cat with a disposable self-signed certificate.

.DESCRIPTION
    FOR DISPOSABLE TEST VMs ONLY. Run from an elevated PowerShell inside a
    disposable Windows 11 test VM that already has test signing enabled
    (bcdedit /set testsigning on, Secure Boot off for the VM) and a catalog
    produced by driver\build-driver.ps1 or Inf2Cat.

    This script:
      1. creates a self-signed code-signing certificate in LocalMachine\My,
      2. exports its public certificate and trusts it in LocalMachine\Root and
         LocalMachine\TrustedPublisher (test VM only!),
      3. signs HyperDriveVmd.cat with signtool,
      4. verifies the catalog signature.

    It does NOT enable test signing or reboot. Never use the generated
    certificate or signed package outside the disposable test VM. Production
    drivers require Microsoft attestation/WHQL signing.

.PARAMETER CatPath
    Path to HyperDriveVmd.cat. Defaults to the newest
    artifacts\driver\*\*\HyperDriveVmd\HyperDriveVmd.cat in this repository.

.PARAMETER CertSubject
    Subject for the generated test certificate.

.PARAMETER ValidDays
    Certificate lifetime in days (1..30). Default: 14.
#>
[CmdletBinding()]
param(
    [string]$CatPath = "",

    [string]$CertSubject = "CN=HyperDrive X Test Driver (DISPOSABLE VM)",

    [ValidateRange(1, 30)]
    [int]$ValidDays = 14
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

function Write-Step([string]$Message) {
    Write-Host ""
    Write-Host "==> $Message" -ForegroundColor Cyan
}

function Stop-Sign([string]$Message) {
    Write-Host ""
    Write-Host "TEST SIGNING FAILED:" -ForegroundColor Red
    Write-Host $Message -ForegroundColor Red
    exit 1
}

function Test-IsAdministrator {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = New-Object Security.Principal.WindowsPrincipal($identity)
    return $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

if (-not (Test-IsAdministrator)) {
    Stop-Sign "Run this script from an elevated PowerShell inside a disposable test VM."
}

$driverDir = $PSScriptRoot
$repoRoot = Split-Path -Parent $driverDir

Write-Step "Locating HyperDriveVmd.cat"
if (-not $CatPath) {
    $candidates = @(Get-ChildItem -Path (Join-Path $repoRoot "artifacts\driver") -Recurse -Filter "HyperDriveVmd.cat" -File -ErrorAction SilentlyContinue |
        Where-Object {
            $candidateDir = Split-Path -Parent $_.FullName
            (Test-Path -LiteralPath (Join-Path $candidateDir "HyperDriveVmd.sys")) -and
            (Test-Path -LiteralPath (Join-Path $candidateDir "HyperDriveVmd.inf"))
        } |
        Sort-Object LastWriteTime -Descending)
    if ($candidates.Count -gt 0) {
        $CatPath = $candidates[0].FullName
    }
}
if (-not $CatPath -or -not (Test-Path -LiteralPath $CatPath)) {
    Stop-Sign @"
HyperDriveVmd.cat was not found.
Build the driver package on a WDK-equipped machine first:
    driver\build-driver.ps1 -Configuration Release -Platform x64
and pass the catalog path explicitly with -CatPath.
"@
}
$resolvedCat = (Resolve-Path -LiteralPath $CatPath).Path
Write-Host "CAT: $resolvedCat"

Write-Step "Locating signtool.exe"
$signtool = $null
$kitsBin = Join-Path ${env:ProgramFiles(x86)} "Windows Kits\10\bin"
if (Test-Path -LiteralPath $kitsBin) {
    $found = @(Get-ChildItem -LiteralPath $kitsBin -Recurse -Filter "signtool.exe" -ErrorAction SilentlyContinue |
        Where-Object { $_.FullName -match '\\x64\\signtool\.exe$' } |
        Sort-Object FullName -Descending)
    if ($found.Count -gt 0) {
        $signtool = $found[0].FullName
    }
}
if (-not $signtool) {
    $command = Get-Command signtool.exe -ErrorAction SilentlyContinue
    if ($command) {
        $signtool = $command.Source
    }
}
if (-not $signtool) {
    Stop-Sign "signtool.exe was not found. Install the Windows SDK Signing Tools for Desktop Apps."
}
Write-Host "signtool: $signtool"

Write-Step "Checking test-signing state (informational)"
try {
    $bcd = (& bcdedit.exe /enum "{current}" 2>$null | Out-String)
    if ($bcd -match 'testsigning\s+Yes') {
        Write-Host "Test signing is enabled (disposable VM only)."
    } else {
        Write-Warning "Test signing does not appear to be enabled. Run 'bcdedit /set testsigning on' in this disposable VM, reboot, and re-run if the driver fails to load (Code 52)."
    }
} catch {
    Write-Warning "Could not query bcdedit: $($_.Exception.Message)"
}

Write-Step "Creating disposable test code-signing certificate"
$cert = New-SelfSignedCertificate `
    -Type CodeSigningCert `
    -Subject $CertSubject `
    -CertStoreLocation "Cert:\LocalMachine\My" `
    -KeyExportPolicy Exportable `
    -KeyLength 2048 `
    -HashAlgorithm SHA256 `
    -NotAfter (Get-Date).AddDays($ValidDays)
Write-Host "Thumbprint: $($cert.Thumbprint)"

Write-Step "Trusting the test certificate (this VM only)"
$cerDir = Join-Path $env:ProgramData "HyperDriveX-test-signing"
New-Item -ItemType Directory -Path $cerDir -Force | Out-Null
$cerPath = Join-Path $cerDir "HyperDriveXTestRoot.cer"
Export-Certificate -Cert $cert -FilePath $cerPath -Force | Out-Null
foreach ($store in @("Root", "TrustedPublisher")) {
    $certutilOutput = & certutil.exe -addstore -f $store $cerPath 2>&1
    if ($LASTEXITCODE -ne 0) {
        Stop-Sign "certutil could not add the test certificate to the machine $store store (exit code $LASTEXITCODE). Run this script elevated in a disposable VM whose administrators can write LocalMachine\$store.`n$($certutilOutput -join "`n")"
    }
    if (-not (Test-Path -LiteralPath "Cert:\LocalMachine\$store\$($cert.Thumbprint)")) {
        Stop-Sign "The test certificate is missing from Cert:\LocalMachine\$store after import."
    }
}
Write-Host "Public certificate: $cerPath"

Write-Step "Signing HyperDriveVmd.cat"
& $signtool sign /v /sm /s My /fd SHA256 /sha1 $cert.Thumbprint $resolvedCat
if ($LASTEXITCODE -ne 0) {
    Stop-Sign "signtool sign failed with exit code $LASTEXITCODE."
}

Write-Step "Verifying catalog signature"
& $signtool verify /pa /v $resolvedCat
$verifyExit = $LASTEXITCODE
if ($verifyExit -ne 0) {
    Stop-Sign "signtool verify failed with exit code $verifyExit. Do not install this catalog."
}
Write-Host "Catalog signature verified." -ForegroundColor Green

Write-Host ""
Write-Host "Next steps (DISPOSABLE TEST VM ONLY):" -ForegroundColor Yellow
Write-Host '  1. Confirm test signing is on:  bcdedit /enum "{current}"' -ForegroundColor Yellow
Write-Host "  2. Install the driver package:  driver\install-driver.ps1 -InfPath C:\path\HyperDriveVmd.inf" -ForegroundColor Yellow
Write-Host "  3. Remove the test certificate and reset the VM snapshot when finished." -ForegroundColor Yellow
exit 0
