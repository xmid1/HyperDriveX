#Requires -Version 5.1
<#
.SYNOPSIS
    Stops and removes the HyperDriveXService Windows service.

.DESCRIPTION
    Run from an ELEVATED PowerShell. Removes the service registration and the
    installed hyperdrive-service.exe / hyperdrive-desktop.exe binaries and
    Start Menu/Desktop shortcuts. Service data under
    %ProgramData%\HyperDriveX (DPAPI identity, paired servers, encrypted vault,
    control token, logs) is KEPT unless -PurgeData is passed.

    The HyperDriveVmd kernel driver is not touched. Use
    driver\uninstall-driver.ps1 separately.

.PARAMETER PurgeData
    Also delete the service data directory. This irreversibly removes the
    encrypted vault and all paired-server records.

.PARAMETER InstallDir
    Install directory used by install-service.ps1.

.PARAMETER DataDir
    Data directory used by install-service.ps1 (only used with -PurgeData).
#>
[CmdletBinding()]
param(
    [switch]$PurgeData,

    [string]$InstallDir = (Join-Path $env:ProgramFiles "HyperDriveX"),

    [string]$DataDir = (Join-Path $env:ProgramData "HyperDriveX")
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$ServiceName = "HyperDriveXService"

function Write-Step([string]$Message) {
    Write-Host ""
    Write-Host "==> $Message" -ForegroundColor Cyan
}

function Stop-Uninstall([string]$Message) {
    Write-Host ""
    Write-Host "SERVICE UNINSTALL FAILED:" -ForegroundColor Red
    Write-Host $Message -ForegroundColor Red
    exit 1
}

function Test-IsAdministrator {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = New-Object Security.Principal.WindowsPrincipal($identity)
    return $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

if (-not (Test-IsAdministrator)) {
    Stop-Uninstall "Run this script from an elevated PowerShell (Run as Administrator)."
}

Write-Step "Stopping and deleting $ServiceName"
$service = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
if (-not $service) {
    $query = & sc.exe query $ServiceName 2>&1 | Out-String
    if ($LASTEXITCODE -eq 1060) {
        Write-Host "Service $ServiceName is not installed."
    } else {
        Write-Host "Service $ServiceName was not found via Get-Service; checking sc.exe delete."
        & sc.exe delete $ServiceName | Out-Host
    }
} else {
    if ($service.Status -ne "Stopped") {
        Write-Host "Stopping $ServiceName..."
        Stop-Service -Name $ServiceName -Force -ErrorAction SilentlyContinue
        $deadline = (Get-Date).AddSeconds(20)
        do {
            Start-Sleep -Milliseconds 300
            $service = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
        } while ($service -and $service.Status -ne "Stopped" -and (Get-Date) -lt $deadline)
        if ($service -and $service.Status -ne "Stopped") {
            Stop-Uninstall "Service $ServiceName did not stop within 20 seconds. Stop it manually and re-run."
        }
    }
    & sc.exe delete $ServiceName | Out-Host
    if ($LASTEXITCODE -ne 0) {
        Stop-Uninstall "sc.exe delete $ServiceName failed with exit code $LASTEXITCODE. Close services.msc / Event Viewer and retry."
    }
    Start-Sleep -Milliseconds 500
    if (Get-Service -Name $ServiceName -ErrorAction SilentlyContinue) {
        Start-Sleep -Seconds 1
    }
    if (Get-Service -Name $ServiceName -ErrorAction SilentlyContinue) {
        Stop-Uninstall "Service $ServiceName still exists after sc.exe delete. Reboot and re-run."
    }
}

Write-Step "Removing installed binaries and shortcuts"
foreach ($name in @("hyperdrive-service.exe", "hyperdrive-desktop.exe")) {
    $file = Join-Path $InstallDir $name
    if (Test-Path -LiteralPath $file) {
        Remove-Item -LiteralPath $file -Force
        Write-Host "  Removed $file"
    }
}
$shortcutPaths = @(
    (Join-Path $env:ProgramData "Microsoft\Windows\Start Menu\Programs\HyperDrive X.lnk"),
    (Join-Path $env:PUBLIC "Desktop\HyperDrive X.lnk")
)
foreach ($shortcut in $shortcutPaths) {
    if (Test-Path -LiteralPath $shortcut) {
        Remove-Item -LiteralPath $shortcut -Force
        Write-Host "  Removed $shortcut"
    }
}
if (Test-Path -LiteralPath $InstallDir) {
    $remaining = @(Get-ChildItem -LiteralPath $InstallDir -Force)
    if ($remaining.Count -eq 0) {
        Remove-Item -LiteralPath $InstallDir -Force
        Write-Host "  Removed empty directory $InstallDir"
    } else {
        Write-Host "  Leaving $InstallDir in place because it contains other files."
    }
}

if ($PurgeData) {
    Write-Step "Purging service data directory"
    if (Test-Path -LiteralPath $DataDir) {
        Remove-Item -LiteralPath $DataDir -Recurse -Force
        Write-Host "  Removed $DataDir"
    } else {
        Write-Host "  $DataDir does not exist."
    }
} else {
    Write-Host ""
    Write-Host "Service data kept at: $DataDir" -ForegroundColor Yellow
    Write-Host "Pass -PurgeData to delete the encrypted vault, identity, and paired-server records."
}

Write-Host ""
Write-Host "HyperDriveXService removal finished." -ForegroundColor Green
Write-Host "The HyperDriveVmd driver was not modified; run driver\uninstall-driver.ps1 to remove it."
exit 0
