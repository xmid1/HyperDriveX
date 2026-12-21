#Requires -Version 5.1
<#
.SYNOPSIS
    Installs and starts the HyperDriveXService Windows service.

.DESCRIPTION
    Run from an ELEVATED PowerShell. This script:
      1. copies hyperdrive-service.exe into the install directory,
      2. prepares the data directory ACL (SYSTEM/Administrators full control,
         local Users read/execute so the desktop can read control.token),
      3. optionally enables/disables the kernel driver bridge in config.json,
      4. creates or reconfigures the auto-start service HyperDriveXService,
      5. starts the service, verifies it is running and serving the local
         control token, then re-applies explicit ACLs to service-created
         secrets (Users read on control.token; SYSTEM/Administrators only on
         identity.dpapi and vault.key.dpapi).

    The service runs as LocalSystem. Its default data directory is
    %ProgramData%\HyperDriveX. It listens on loopback only (127.0.0.1:47610
    by default).

.PARAMETER ServiceExe
    Path to hyperdrive-service.exe. Defaults to
    <repo>\target\release\hyperdrive-service.exe.

.PARAMETER InstallDir
    Where to copy the service binary. Default: %ProgramFiles%\HyperDriveX.

.PARAMETER DataDir
    Service data directory. Default: %ProgramData%\HyperDriveX.

.PARAMETER DriverBridge
    Enable the optional kernel driver bridge (sets driver_bridge=true in
    config.json). Requires the HyperDriveVmd driver to be installed separately.

.PARAMETER DisableDriverBridge
    Disable the optional kernel driver bridge (sets driver_bridge=false).

.PARAMETER NoStart
    Install/configure the service but do not start it.

.PARAMETER StartTimeoutSeconds
    How long to wait for the service to report Running. Default: 20.
#>
[CmdletBinding()]
param(
    [string]$ServiceExe = "",

    [string]$InstallDir = (Join-Path $env:ProgramFiles "HyperDriveX"),

    [string]$DataDir = (Join-Path $env:ProgramData "HyperDriveX"),

    [switch]$DriverBridge,

    [switch]$DisableDriverBridge,

    [switch]$NoStart,

    [ValidateRange(5, 120)]
    [int]$StartTimeoutSeconds = 20
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$ServiceName = "HyperDriveXService"
$DisplayName = "HyperDrive X Service"

function Write-Step([string]$Message) {
    Write-Host ""
    Write-Host "==> $Message" -ForegroundColor Cyan
}

function Stop-Install([string]$Message) {
    Write-Host ""
    Write-Host "SERVICE INSTALL FAILED:" -ForegroundColor Red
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
if ($DriverBridge -and $DisableDriverBridge) {
    Stop-Install "Specify at most one of -DriverBridge and -DisableDriverBridge."
}

$installerDir = $PSScriptRoot
$repoRoot = Split-Path -Parent $installerDir
$defaultDataDir = Join-Path $env:ProgramData "HyperDriveX"

Write-Step "Locating hyperdrive-service.exe"
if (-not $ServiceExe) {
    $ServiceExe = Join-Path $repoRoot "target\release\hyperdrive-service.exe"
}
if (-not (Test-Path -LiteralPath $ServiceExe)) {
    Stop-Install @"
hyperdrive-service.exe was not found at:
    $ServiceExe
Build the release binaries first from the repository root:
    cargo build --release -p hyperdrive-service -p hyperdrive-desktop
or pass -ServiceExe <path\to\hyperdrive-service.exe>.
"@
}
$sourceExe = (Resolve-Path -LiteralPath $ServiceExe).Path
$versionOutput = & $sourceExe --version 2>&1
if ($LASTEXITCODE -ne 0 -or -not (($versionOutput | Out-String) -match 'hyperdrive-service')) {
    Stop-Install "The file at $sourceExe did not identify itself as hyperdrive-service (--version output: $versionOutput)."
}
Write-Host "Service binary: $sourceExe ($($versionOutput -join ' '))"

Write-Step "Preparing install and data directories"
New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null
New-Item -ItemType Directory -Path $DataDir -Force | Out-Null
$InstallDir = (Resolve-Path -LiteralPath $InstallDir).Path
$DataDir = (Resolve-Path -LiteralPath $DataDir).Path

Write-Step "Restricting data directory ACL"
& icacls.exe $DataDir /inheritance:r /grant:r "*S-1-5-18:(OI)(CI)F" "*S-1-5-32-544:(OI)(CI)F" "*S-1-5-32-545:(OI)(CI)RX" /Q | Out-Host
if ($LASTEXITCODE -ne 0) {
    Stop-Install "icacls failed to set the data directory ACL on $DataDir (exit code $LASTEXITCODE)."
}
$configPath = Join-Path $DataDir "config.json"
if (Test-Path -LiteralPath $configPath) {
    & icacls.exe $configPath /grant "*S-1-5-32-545:RX" /Q | Out-Null
}
$tokenPath = Join-Path $DataDir "control.token"
if (Test-Path -LiteralPath $tokenPath) {
    & icacls.exe $tokenPath /grant "*S-1-5-32-545:R" /Q | Out-Null
}

Write-Step "Configuring driver bridge setting"
if ($DriverBridge -or $DisableDriverBridge) {
    $desiredBridge = -not $DisableDriverBridge.IsPresent
    if (Test-Path -LiteralPath $configPath) {
        try {
            $config = Get-Content -LiteralPath $configPath -Raw | ConvertFrom-Json
        } catch {
            Stop-Install "Existing $configPath is not valid JSON: $($_.Exception.Message)"
        }
        if ($null -eq $config) {
            $config = [pscustomobject]@{}
        }
    } else {
        $computerName = $env:COMPUTERNAME
        if (-not $computerName -or $computerName.Length -gt 64) {
            $computerName = "Windows PC"
        }
        $config = [pscustomobject]@{
            bind_addr = "127.0.0.1:47610"
            vault_name = "HyperDrive Vault"
            client_device_name = $computerName
            client_name = "HyperDrive Desktop"
            driver_bridge = $false
        }
    }
    $config | Add-Member -NotePropertyName "driver_bridge" -NotePropertyValue ([bool]$desiredBridge) -Force
    $json = $config | ConvertTo-Json -Depth 6
    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($configPath, $json + "`r`n", $utf8NoBom)
    Write-Host "driver_bridge = $desiredBridge in $configPath"
} else {
    Write-Host "No driver bridge switch given; existing config.json (if any) is left unchanged."
}

Write-Step "Stopping any existing $ServiceName service"
$existing = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
if ($existing) {
    if ($existing.Status -ne "Stopped") {
        Write-Host "Stopping running $ServiceName..."
        Stop-Service -Name $ServiceName -Force -ErrorAction SilentlyContinue
        $deadline = (Get-Date).AddSeconds(20)
        do {
            Start-Sleep -Milliseconds 300
            $existing = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
        } while ($existing -and $existing.Status -ne "Stopped" -and (Get-Date) -lt $deadline)
        if ($existing -and $existing.Status -ne "Stopped") {
            Stop-Install "Service $ServiceName did not stop within 20 seconds. Stop it manually (sc.exe stop $ServiceName) and re-run."
        }
    }
}

Write-Step "Copying service binary"
$targetExe = Join-Path $InstallDir "hyperdrive-service.exe"
if ([StringComparer]::OrdinalIgnoreCase.Equals($sourceExe, $targetExe)) {
    Write-Host "Source and destination are the same file; skipping copy."
} else {
    Copy-Item -LiteralPath $sourceExe -Destination $targetExe -Force
}
$hash = (Get-FileHash -LiteralPath $targetExe -Algorithm SHA256).Hash
Write-Host "Installed: $targetExe"
Write-Host "SHA256:    $hash"

Write-Step "Registering $ServiceName"
$binPath = '"' + $targetExe + '"'
$fullDataDir = [System.IO.Path]::GetFullPath($DataDir).TrimEnd('\')
$fullDefaultDataDir = [System.IO.Path]::GetFullPath($defaultDataDir).TrimEnd('\')
if (-not [StringComparer]::OrdinalIgnoreCase.Equals($fullDataDir, $fullDefaultDataDir)) {
    $binPath += ' --data-dir "' + $DataDir + '"'
}
Write-Host "binPath: $binPath"

$service = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
if (-not $service) {
    & sc.exe create $ServiceName binPath= $binPath start= auto DisplayName= $DisplayName | Out-Host
    if ($LASTEXITCODE -ne 0) {
        Stop-Install "sc.exe create $ServiceName failed with exit code $LASTEXITCODE."
    }
} else {
    & sc.exe config $ServiceName binPath= $binPath start= auto DisplayName= $DisplayName | Out-Host
    if ($LASTEXITCODE -ne 0) {
        Stop-Install "sc.exe config $ServiceName failed with exit code $LASTEXITCODE."
    }
}
& sc.exe description $ServiceName "HyperDrive X storage host: paired TLS/HDP transport, encrypted vault, loopback control API, optional virtual disk bridge." | Out-Null
& sc.exe failure $ServiceName reset= 86400 actions= restart/5000/restart/10000/restart/30000 | Out-Null
$failureExit = $LASTEXITCODE
if ($failureExit -ne 0) {
    Write-Warning "sc.exe failure returned $failureExit; automatic restart-on-failure was not configured."
}

if ($NoStart) {
    Write-Host ""
    Write-Host "Service installed but not started (-NoStart)." -ForegroundColor Yellow
    Write-Host "Start it with: Start-Service $ServiceName"
    exit 0
}

Write-Step "Starting $ServiceName"
try {
    Start-Service -Name $ServiceName -ErrorAction Stop
} catch {
    $logPath = Join-Path $DataDir "service.log"
    $errorLogPath = Join-Path $DataDir "service-error.log"
    Write-Host "Start-Service failed: $($_.Exception.Message)" -ForegroundColor Red
    if (Test-Path -LiteralPath $logPath) {
        Write-Host "Last service.log lines:" -ForegroundColor Yellow
        Get-Content -LiteralPath $logPath -Tail 15 | ForEach-Object { Write-Host "  $_" }
    }
    if (Test-Path -LiteralPath $errorLogPath) {
        Write-Host "Last service-error.log lines:" -ForegroundColor Yellow
        Get-Content -LiteralPath $errorLogPath -Tail 15 | ForEach-Object { Write-Host "  $_" }
    }
    Stop-Install @"
The service could not be started.
Check the Application event log, $logPath, and $errorLogPath.
A common cause is a control port conflict (change bind_addr in $configPath)
or an invalid config.json.
"@
}

$deadline = (Get-Date).AddSeconds($StartTimeoutSeconds)
$running = $false
do {
    Start-Sleep -Milliseconds 300
    $svc = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
    if ($svc -and $svc.Status -eq "Running") {
        $running = $true
        break
    }
} while ((Get-Date) -lt $deadline)

if (-not $running) {
    $logPath = Join-Path $DataDir "service.log"
    $errorLogPath = Join-Path $DataDir "service-error.log"
    Write-Host "Last service.log lines:" -ForegroundColor Yellow
    if (Test-Path -LiteralPath $logPath) {
        Get-Content -LiteralPath $logPath -Tail 15 | ForEach-Object { Write-Host "  $_" }
    }
    if (Test-Path -LiteralPath $errorLogPath) {
        Write-Host "Last service-error.log lines:" -ForegroundColor Yellow
        Get-Content -LiteralPath $errorLogPath -Tail 15 | ForEach-Object { Write-Host "  $_" }
    }
    Stop-Install "Service $ServiceName did not reach Running within $StartTimeoutSeconds seconds."
}

$tokenDeadline = (Get-Date).AddSeconds($StartTimeoutSeconds)
while (-not (Test-Path -LiteralPath $tokenPath) -and (Get-Date) -lt $tokenDeadline) {
    Start-Sleep -Milliseconds 200
}
if (-not (Test-Path -LiteralPath $tokenPath)) {
    Stop-Install "Service is running but $tokenPath was not created within $StartTimeoutSeconds seconds."
}

Write-Step "Restricting service-created secret file ACLs"
$identityPath = Join-Path $DataDir "identity.dpapi"
$vaultKeyPath = Join-Path $DataDir "vault\vault.key.dpapi"
& icacls.exe $tokenPath /inheritance:r /grant:r "*S-1-5-18:F" "*S-1-5-32-544:F" "*S-1-5-32-545:R" /Q | Out-Host
if ($LASTEXITCODE -ne 0) {
    Stop-Install "icacls failed to set the control token ACL on $tokenPath (exit code $LASTEXITCODE)."
}
if (Test-Path -LiteralPath $identityPath) {
    & icacls.exe $identityPath /inheritance:r /grant:r "*S-1-5-18:F" "*S-1-5-32-544:F" /Q | Out-Host
    if ($LASTEXITCODE -ne 0) {
        Stop-Install "icacls failed to set the identity ACL on $identityPath (exit code $LASTEXITCODE)."
    }
}
if (Test-Path -LiteralPath $vaultKeyPath) {
    & icacls.exe $vaultKeyPath /inheritance:r /grant:r "*S-1-5-18:F" "*S-1-5-32-544:F" /Q | Out-Host
    if ($LASTEXITCODE -ne 0) {
        Stop-Install "icacls failed to set the vault-key ACL on $vaultKeyPath (exit code $LASTEXITCODE)."
    }
}

$logPath = Join-Path $DataDir "service.log"
Write-Host ""
Write-Host "HyperDriveXService is running." -ForegroundColor Green
Write-Host "  Install dir : $InstallDir"
Write-Host "  Data dir    : $DataDir"
Write-Host "  Config      : $configPath"
Write-Host "  Token file  : $tokenPath"
Write-Host "  Log file    : $logPath"
if (Test-Path -LiteralPath $logPath) {
    Write-Host "  Recent log:"
    Get-Content -LiteralPath $logPath -Tail 5 | ForEach-Object { Write-Host "    $_" }
}
Write-Host ""
Write-Host "Next steps:"
Write-Host "  * Run installer\deploy-desktop.ps1 to copy the desktop app and create a Start Menu shortcut."
Write-Host "  * Pair and connect from HyperDrive Desktop (token path defaults to $tokenPath)."
if (-not $DriverBridge -and -not $DisableDriverBridge) {
    Write-Host "  * For the virtual disk, install the driver (driver\install-driver.ps1) and enable the bridge with -DriverBridge."
}
exit 0
