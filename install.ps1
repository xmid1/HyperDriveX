#Requires -Version 5.1
<#
.SYNOPSIS
    One-shot HyperDrive X installer for Windows.

.DESCRIPTION
    Run from an ELEVATED PowerShell at the repository root. Installs:
      1. the HyperDriveXService Windows service (auto-start, LocalSystem) and
         starts it,
      2. HyperDrive X Desktop (copied to the install directory + Start Menu
         shortcut, optionally a Public Desktop shortcut),
      3. optionally the HyperDriveVmd Storport virtual disk driver
         (-WithDriver) from artifacts\driver.

    Prerequisites:
      * Release binaries built: cargo build --release -p hyperdrive-service -p hyperdrive-desktop
      * For -WithDriver: the driver package built on a WDK-equipped machine and
        placed at artifacts\driver\Release\x64\HyperDriveVmd (or pass
        -DriverInfPath). Read driver\vm-test-plan.md first; the driver is not
        required for pairing, remote disk I/O, or the encrypted vault.

.EXAMPLE
    .\install.ps1
    Installs the service and desktop app (no kernel driver).

.EXAMPLE
    .\install.ps1 -WithDriver -DesktopShortcut
    Installs the service with the driver bridge enabled, the desktop app with a
    desktop shortcut, and the driver package from artifacts\driver.
#>
[CmdletBinding()]
param(
    [string]$InstallDir = (Join-Path $env:ProgramFiles "HyperDriveX"),

    [string]$DataDir = (Join-Path $env:ProgramData "HyperDriveX"),

    [string]$ServiceExe = "",

    [string]$DesktopExe = "",

    [switch]$SkipDesktop,

    [switch]$WithDriver,

    [string]$DriverInfPath = "",

    [switch]$DriverBridge,

    [switch]$DisableDriverBridge,

    [switch]$SkipStart,

    [switch]$DesktopShortcut
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

function Write-Step([string]$Message) {
    Write-Host ""
    Write-Host "==> $Message" -ForegroundColor Cyan
}

function Stop-Setup([string]$Message) {
    Write-Host ""
    Write-Host "INSTALL FAILED:" -ForegroundColor Red
    Write-Host $Message -ForegroundColor Red
    exit 1
}

function Test-IsAdministrator {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = New-Object Security.Principal.WindowsPrincipal($identity)
    return $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

if (-not (Test-IsAdministrator)) {
    Stop-Setup "Run this script from an elevated PowerShell (Run as Administrator)."
}
if ($DriverBridge -and $DisableDriverBridge) {
    Stop-Setup "Specify at most one of -DriverBridge and -DisableDriverBridge."
}

$repoRoot = $PSScriptRoot
$installerDir = Join-Path $repoRoot "installer"
$driverDir = Join-Path $repoRoot "driver"
$psExe = Join-Path $env:SystemRoot "System32\WindowsPowerShell\v1.0\powershell.exe"
if (-not (Test-Path -LiteralPath $psExe)) {
    $psExe = "powershell.exe"
}

function Invoke-StepScript([string]$ScriptPath, [string[]]$Arguments) {
    if (-not (Test-Path -LiteralPath $ScriptPath)) {
        Stop-Setup "Required installer script is missing: $ScriptPath"
    }
    $allArgs = @("-NoProfile", "-ExecutionPolicy", "Bypass", "-File", $ScriptPath) + $Arguments
    & $psExe @allArgs
    if ($LASTEXITCODE -ne 0) {
        Stop-Setup "Step failed with exit code $LASTEXITCODE : $ScriptPath"
    }
}

Write-Step "Checking release binaries"
if (-not $ServiceExe) {
    $ServiceExe = Join-Path $repoRoot "target\release\hyperdrive-service.exe"
}
if (-not (Test-Path -LiteralPath $ServiceExe)) {
    Stop-Setup @"
hyperdrive-service.exe was not found at:
    $ServiceExe
Build the release binaries first from the repository root:
    cargo build --release -p hyperdrive-service -p hyperdrive-desktop
"@
}
if (-not $SkipDesktop) {
    if (-not $DesktopExe) {
        $DesktopExe = Join-Path $repoRoot "target\release\hyperdrive-desktop.exe"
    }
    if (-not (Test-Path -LiteralPath $DesktopExe)) {
        Stop-Setup @"
hyperdrive-desktop.exe was not found at:
    $DesktopExe
Build the release binaries first from the repository root:
    cargo build --release -p hyperdrive-service -p hyperdrive-desktop
or pass -SkipDesktop to install only the service.
"@
    }
}

$enableBridge = $DriverBridge.IsPresent -or $WithDriver.IsPresent
$serviceArgs = @{
    InstallDir = $InstallDir
    DataDir = $DataDir
    ServiceExe = $ServiceExe
}
if ($enableBridge -and -not $DisableDriverBridge.IsPresent) {
    $serviceArgs["DriverBridge"] = $true
} elseif ($DisableDriverBridge.IsPresent) {
    $serviceArgs["DisableDriverBridge"] = $true
}
if ($SkipStart) {
    $serviceArgs["NoStart"] = $true
}

Write-Step "Installing HyperDriveXService"
$svcArgList = @()
foreach ($key in @("InstallDir", "DataDir", "ServiceExe")) {
    $svcArgList += "-$key"
    $svcArgList += [string]$serviceArgs[$key]
}
if ($serviceArgs.ContainsKey("DriverBridge")) {
    $svcArgList += "-DriverBridge"
}
if ($serviceArgs.ContainsKey("DisableDriverBridge")) {
    $svcArgList += "-DisableDriverBridge"
}
if ($SkipStart) {
    $svcArgList += "-NoStart"
}
Invoke-StepScript (Join-Path $installerDir "install-service.ps1") $svcArgList

if (-not $SkipDesktop) {
    Write-Step "Deploying HyperDrive Desktop"
    $desktopArgs = @("-InstallDir", $InstallDir, "-DesktopExe", $DesktopExe)
    if ($DesktopShortcut) {
        $desktopArgs += "-DesktopShortcut"
    }
    Invoke-StepScript (Join-Path $installerDir "deploy-desktop.ps1") $desktopArgs
}

if ($WithDriver) {
    Write-Step "Installing HyperDriveVmd virtual disk driver"
    $driverArgs = @()
    if ($DriverInfPath) {
        $driverArgs += @("-InfPath", $DriverInfPath)
    } else {
        $candidates = @(Get-ChildItem -Path (Join-Path $repoRoot "artifacts\driver") -Recurse -Filter "HyperDriveVmd.inf" -File -ErrorAction SilentlyContinue |
            Where-Object {
                $candidateDir = Split-Path -Parent $_.FullName
                (Test-Path -LiteralPath (Join-Path $candidateDir "HyperDriveVmd.sys")) -and
                (Test-Path -LiteralPath (Join-Path $candidateDir "HyperDriveVmd.cat"))
            } |
            Sort-Object LastWriteTime -Descending)
        if ($candidates.Count -gt 0) {
            $driverArgs += @("-InfPath", $candidates[0].FullName)
        }
    }
    Invoke-StepScript (Join-Path $driverDir "install-driver.ps1") $driverArgs
}

Write-Host ""
Write-Host "HyperDrive X installation finished." -ForegroundColor Green
Write-Host "  Service : HyperDriveXService (installed at $InstallDir\hyperdrive-service.exe)"
Write-Host "  Data    : $DataDir"
if (-not $SkipDesktop) {
    Write-Host "  Desktop : $InstallDir\hyperdrive-desktop.exe"
}
if ($WithDriver) {
    Write-Host "  Driver  : HyperDriveVmd driver package processed (verify in Device Manager / Get-PnpDevice)"
} else {
    Write-Host "  Driver  : not installed (optional; use -WithDriver after building the driver package)"
}
Write-Host ""
Write-Host "Launch HyperDrive X from the Start Menu, pair with HyperDrive Mobile,"
Write-Host "then connect to expose the virtual disk (if the driver and bridge are enabled)."
exit 0
