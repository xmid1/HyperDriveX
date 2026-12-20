#Requires -Version 5.1
<#
.SYNOPSIS
    Installs the HyperDriveVmd root-enumerated Storport virtual disk adapter.

.DESCRIPTION
    Run from an ELEVATED PowerShell on a DISPOSABLE Windows 11 test VM (or a
    machine where the package is properly signed). This script:
      1. validates the package folder (HyperDriveVmd.inf/.sys/.cat),
      2. warns when test signing is not enabled,
      3. stages the package with pnputil,
      4. creates/binds the ROOT\HYPERDRIVEVMD device with
         UpdateDriverForPlugAndPlayDevicesW (same mechanism as devcon install),
      5. verifies the PnP device status.

    The unsigned artifacts produced by build-driver.ps1 cannot load on a normal
    Windows machine. See driver\vm-test-plan.md for test-signing and signed
    build instructions.

.PARAMETER InfPath
    Path to the built HyperDriveVmd.inf (next to HyperDriveVmd.sys/.cat).
    Defaults to the newest complete package (HyperDriveVmd.inf with sibling
    .sys/.cat) under artifacts\driver\*\*\HyperDriveVmd\.
#>
[CmdletBinding()]
param(
    [string]$InfPath = ""
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

function Write-Step([string]$Message) {
    Write-Host ""
    Write-Host "==> $Message" -ForegroundColor Cyan
}

function Stop-Install([string]$Message) {
    Write-Host ""
    Write-Host "DRIVER INSTALL FAILED:" -ForegroundColor Red
    Write-Host $Message -ForegroundColor Red
    exit 1
}

function Test-IsAdministrator {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = New-Object Security.Principal.WindowsPrincipal($identity)
    return $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

if (-not (Test-IsAdministrator)) {
    Stop-Install "Run this script from an elevated PowerShell (Run as Administrator)."
}

$driverDir = $PSScriptRoot
$repoRoot = Split-Path -Parent $driverDir
$hardwareId = "ROOT\HYPERDRIVEVMD"

Write-Step "Locating the driver package"
if (-not $InfPath) {
    $candidates = @(Get-ChildItem -Path (Join-Path $repoRoot "artifacts\driver") -Recurse -Filter "HyperDriveVmd.inf" -File -ErrorAction SilentlyContinue |
        Where-Object {
            $candidateDir = Split-Path -Parent $_.FullName
            (Test-Path -LiteralPath (Join-Path $candidateDir "HyperDriveVmd.sys")) -and
            (Test-Path -LiteralPath (Join-Path $candidateDir "HyperDriveVmd.cat"))
        } |
        Sort-Object LastWriteTime -Descending)
    if ($candidates.Count -gt 0) {
        $InfPath = $candidates[0].FullName
    } else {
        $fallback = Join-Path $driverDir "HyperDriveVmd.inf"
        if (Test-Path -LiteralPath $fallback) {
            $InfPath = $fallback
        }
    }
}
if (-not $InfPath -or -not (Test-Path -LiteralPath $InfPath)) {
    Stop-Install @"
HyperDriveVmd.inf was not found.
Build the driver on a WDK-equipped host first:
    driver\build-driver.ps1 -Configuration Release -Platform x64
then copy the whole artifacts\driver\Release\x64\HyperDriveVmd package folder
to this machine and pass:
    -InfPath <path\to\HyperDriveVmd.inf>
"@
}
$resolvedInf = (Resolve-Path -LiteralPath $InfPath).Path
$infDir = Split-Path -Parent $resolvedInf
$sysPath = Join-Path $infDir "HyperDriveVmd.sys"
$catPath = Join-Path $infDir "HyperDriveVmd.cat"
foreach ($required in @($sysPath, $catPath)) {
    if (-not (Test-Path -LiteralPath $required)) {
        Stop-Install "Package file is missing next to $resolvedInf : $required. Build the package with driver\build-driver.ps1 first."
    }
}
Write-Host "INF: $resolvedInf"
Write-Host "SYS: $sysPath"
Write-Host "CAT: $catPath"

Write-Step "Checking test-signing state (informational)"
$testSigningOn = $false
try {
    $bcd = (& bcdedit.exe /enum "{current}" 2>$null | Out-String)
    if ($bcd -match 'testsigning\s+Yes') {
        $testSigningOn = $true
    }
} catch {
    Write-Warning "Could not query bcdedit for test-signing state: $($_.Exception.Message)"
}
if (-not $testSigningOn) {
    Write-Warning @"
Test signing does not appear to be enabled. An unsigned or test-signed package
will fail to install/load (Code 52 / pnputil signature error) unless the
catalog is trusted or Microsoft-signed. Use only a disposable VM with test
signing enabled and Secure Boot disabled, or a properly attested package.
See driver\vm-test-plan.md.
"@
} else {
    Write-Host "Test signing is enabled (disposable test VM only)."
}

Write-Step "Staging driver package with pnputil"
& pnputil.exe /add-driver $resolvedInf /install
$stageExit = $LASTEXITCODE
if ($stageExit -ne 0) {
    Write-Warning "pnputil /add-driver returned exit code $stageExit. If this is a signature error, sign the catalog / enable test signing first."
}

Write-Step "Creating/binding the root-enumerated adapter ($hardwareId)"
$nativeSource = @'
using System;
using System.Runtime.InteropServices;

public static class HyperDriveNative {
    [DllImport("newdev.dll", CharSet = CharSet.Unicode, SetLastError = true, EntryPoint = "UpdateDriverForPlugAndPlayDevicesW")]
    [return: MarshalAs(UnmanagedType.Bool)]
    public static extern bool UpdateDriverForPlugAndPlayDevices(
        IntPtr hwndParent,
        string HardwareId,
        string FullInfPath,
        uint InstallFlags,
        [MarshalAs(UnmanagedType.Bool)] out bool bRebootRequired);
}
'@
if (-not ("HyperDriveNative" -as [type])) {
    Add-Type -TypeDefinition $nativeSource -Language CSharp
}
$installFlags = 0x00000001 -bor 0x00000004  # INSTALLFLAG_FORCE | INSTALLFLAG_NONINTERACTIVE
$rebootRequired = $false
$ok = [HyperDriveNative]::UpdateDriverForPlugAndPlayDevices(
    [IntPtr]::Zero,
    $hardwareId,
    $resolvedInf,
    [uint32]$installFlags,
    [ref]$rebootRequired)
if (-not $ok) {
    $code = [Runtime.InteropServices.Marshal]::GetLastWin32Error()
    $message = $code
    try {
        $message = (New-Object ComponentModel.Win32Exception($code)).Message
    } catch {
    }
    Stop-Install @"
UpdateDriverForPlugAndPlayDevicesW failed for $hardwareId.
Win32 error ${code}: $message
Common causes:
  * the catalog/sys is unsigned or test-signed while test signing is off,
  * the test certificate is not in Trusted Root / Trusted Publishers,
  * Secure Boot is blocking test-signed drivers (disable it on the test VM).
Review C:\Windows\INF\setupapi.dev.log and driver\vm-test-plan.md.
"@
}
if ($rebootRequired) {
    Write-Warning "Windows reported that a reboot is required to finish the driver installation."
}

Write-Step "Verifying the PnP device"
$devices = @()
Start-Sleep -Seconds 2
try {
    $devices = @(Get-PnpDevice -ErrorAction Stop | Where-Object { $_.InstanceId -like "ROOT\HYPERDRIVEVMD\*" })
} catch {
    foreach ($entity in @(Get-CimInstance Win32_PnPEntity | Where-Object { $_.PNPDeviceID -like "ROOT\HYPERDRIVEVMD\*" })) {
        $devices += [pscustomobject]@{
            InstanceId   = $entity.PNPDeviceID
            FriendlyName = $entity.Name
            Class        = $entity.PNPClass
            Status       = $entity.Status
        }
    }
}
if ($devices.Count -eq 0) {
    Stop-Install @"
The install call returned success but no ROOT\HYPERDRIVEVMD device is present.
Check C:\Windows\INF\setupapi.dev.log, then reboot and re-run this script.
"@
}
$allHealthy = $true
foreach ($device in $devices) {
    Write-Host ("  {0}  status={1}  class={2}  name={3}" -f $device.InstanceId, $device.Status, $device.Class, $device.FriendlyName)
    if ($device.Status -ne "OK") {
        $allHealthy = $false
    }
}
if (-not $allHealthy) {
    Write-Warning @"
At least one HyperDriveVmd device is not in status OK. Open Device Manager or
run: pnputil /enum-devices /class SCSIAdapter
Check the problem code (52 = signature, 43 = driver reported failure) and the
System event log / setupapi.dev.log.
"@
}

Write-Host ""
if ($allHealthy) {
    Write-Host "HyperDriveVmd adapter installed and started." -ForegroundColor Green
} else {
    Write-Host "HyperDriveVmd device exists but is not healthy. See warnings above." -ForegroundColor Yellow
}
Write-Host "Next steps:"
Write-Host "  1. Install/start the HyperDriveX Windows service (installer\install-service.ps1)."
Write-Host "  2. Pair the Android phone from the desktop app or service; the bridge configures the virtual disk."
Write-Host "  3. Check the service log in %ProgramData%\HyperDriveX\logs for 'opened driver ROOT\HYPERDRIVEVMD'."
exit 0
