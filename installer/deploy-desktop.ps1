#Requires -Version 5.1
<#
.SYNOPSIS
    Copies HyperDrive Desktop into the install directory and creates shortcuts.

.DESCRIPTION
    Run from an ELEVATED PowerShell after (or before) install-service.ps1.
    Copies target\release\hyperdrive-desktop.exe to
    %ProgramFiles%\HyperDriveX\hyperdrive-desktop.exe and creates a Start Menu
    shortcut for all users. The desktop app talks to the service over the
    loopback control API and reads the control token from
    %ProgramData%\HyperDriveX\control.token (both path and address can be
    overridden in the app).

    This script does not build the binary. Build first with:
        cargo build --release -p hyperdrive-desktop

.PARAMETER DesktopExe
    Path to hyperdrive-desktop.exe. Defaults to
    <repo>\target\release\hyperdrive-desktop.exe.

.PARAMETER InstallDir
    Destination directory. Default: %ProgramFiles%\HyperDriveX.

.PARAMETER DesktopShortcut
    Also create a shortcut on the Public Desktop.

.PARAMETER NoShortcut
    Copy the binary without creating any shortcuts.
#>
[CmdletBinding()]
param(
    [string]$DesktopExe = "",

    [string]$InstallDir = (Join-Path $env:ProgramFiles "HyperDriveX"),

    [switch]$DesktopShortcut,

    [switch]$NoShortcut
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

function Write-Step([string]$Message) {
    Write-Host ""
    Write-Host "==> $Message" -ForegroundColor Cyan
}

function Stop-Deploy([string]$Message) {
    Write-Host ""
    Write-Host "DESKTOP DEPLOY FAILED:" -ForegroundColor Red
    Write-Host $Message -ForegroundColor Red
    exit 1
}

function Test-IsAdministrator {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = New-Object Security.Principal.WindowsPrincipal($identity)
    return $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

if (-not (Test-IsAdministrator)) {
    Stop-Deploy "Run this script from an elevated PowerShell (Run as Administrator)."
}

$installerDir = $PSScriptRoot
$repoRoot = Split-Path -Parent $installerDir

Write-Step "Locating hyperdrive-desktop.exe"
if (-not $DesktopExe) {
    $DesktopExe = Join-Path $repoRoot "target\release\hyperdrive-desktop.exe"
}
if (-not (Test-Path -LiteralPath $DesktopExe)) {
    Stop-Deploy @"
hyperdrive-desktop.exe was not found at:
    $DesktopExe
Build the release binaries first from the repository root:
    cargo build --release -p hyperdrive-service -p hyperdrive-desktop
or pass -DesktopExe <path\to\hyperdrive-desktop.exe>.
"@
}
$sourceExe = (Resolve-Path -LiteralPath $DesktopExe).Path

Write-Step "Copying desktop application"
New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null
$InstallDir = (Resolve-Path -LiteralPath $InstallDir).Path
$targetExe = Join-Path $InstallDir "hyperdrive-desktop.exe"
if (-not [StringComparer]::OrdinalIgnoreCase.Equals($sourceExe, $targetExe)) {
    Copy-Item -LiteralPath $sourceExe -Destination $targetExe -Force
} else {
    Write-Host "Source and destination are the same file; skipping copy."
}
$hash = (Get-FileHash -LiteralPath $targetExe -Algorithm SHA256).Hash
Write-Host "Installed: $targetExe"
Write-Host "SHA256:    $hash"

if (-not $NoShortcut) {
    Write-Step "Creating shortcuts"
    $shell = New-Object -ComObject WScript.Shell
    $shortcuts = @()
    $startMenuDir = Join-Path $env:ProgramData "Microsoft\Windows\Start Menu\Programs"
    New-Item -ItemType Directory -Path $startMenuDir -Force | Out-Null
    $shortcuts += (Join-Path $startMenuDir "HyperDrive X.lnk")
    if ($DesktopShortcut) {
        $publicDesktop = Join-Path $env:PUBLIC "Desktop"
        if (Test-Path -LiteralPath $publicDesktop) {
            $shortcuts += (Join-Path $publicDesktop "HyperDrive X.lnk")
        } else {
            Write-Warning "Public Desktop folder not found at $publicDesktop; skipping desktop shortcut."
        }
    }
    foreach ($shortcutPath in $shortcuts) {
        $shortcut = $shell.CreateShortcut($shortcutPath)
        $shortcut.TargetPath = $targetExe
        $shortcut.WorkingDirectory = $InstallDir
        $shortcut.Description = "HyperDrive X desktop control application"
        $shortcut.IconLocation = "$targetExe,0"
        $shortcut.Save()
        Write-Host "  Created $shortcutPath"
    }
}

Write-Host ""
Write-Host "HyperDrive Desktop deployed." -ForegroundColor Green
Write-Host "Make sure HyperDriveXService is running and paired before using the desktop app."
exit 0
