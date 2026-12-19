#Requires -Version 5.1
<#
.SYNOPSIS
    Removes the HyperDriveVmd root-enumerated adapter and its driver package.

.DESCRIPTION
    Run from an ELEVATED PowerShell. Idempotent: reports and exits 0 when no
    HyperDriveVmd device or staged package exists. Only removes devices whose
    instance ID starts with ROOT\HYPERDRIVEVMD and driver packages whose
    original INF name is HyperDriveVmd.inf. It does not stop or remove the
    HyperDriveX Windows service or its data directory; use
    installer\uninstall-service.ps1 for that.
#>
[CmdletBinding()]
param()

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

function Write-Step([string]$Message) {
    Write-Host ""
    Write-Host "==> $Message" -ForegroundColor Cyan
}

function Test-IsAdministrator {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = New-Object Security.Principal.WindowsPrincipal($identity)
    return $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

if (-not (Test-IsAdministrator)) {
    Write-Host "ERROR: Run this script from an elevated PowerShell (Run as Administrator)." -ForegroundColor Red
    exit 1
}

Write-Step "Removing ROOT\HYPERDRIVEVMD device instance(s)"
$devices = @()
try {
    $devices = @(Get-PnpDevice -ErrorAction Stop | Where-Object { $_.InstanceId -like "ROOT\HYPERDRIVEVMD\*" })
} catch {
    foreach ($entity in @(Get-CimInstance Win32_PnPEntity | Where-Object { $_.PNPDeviceID -like "ROOT\HYPERDRIVEVMD\*" })) {
        $devices += [pscustomobject]@{ InstanceId = $entity.PNPDeviceID }
    }
}

if ($devices.Count -eq 0) {
    Write-Host "No ROOT\HYPERDRIVEVMD device instance found."
} else {
    foreach ($device in $devices) {
        $instanceId = $device.InstanceId
        Write-Host "  Removing $instanceId"
        & pnputil.exe /remove-device $instanceId
        if ($LASTEXITCODE -ne 0) {
            Write-Warning "pnputil /remove-device returned $LASTEXITCODE for $instanceId; trying Remove-PnpDevice."
            try {
                Remove-PnpDevice -InstanceId $instanceId -Confirm:$false -ErrorAction Stop
            } catch {
                Write-Warning "Remove-PnpDevice failed for ${instanceId}: $($_.Exception.Message)"
            }
        }
    }
}

Write-Step "Removing HyperDriveVmd driver package(s) from the driver store"
$publishedNames = @()
$enumOutput = ""
try {
    $enumOutput = (& pnputil.exe /enum-drivers 2>$null | Out-String)
} catch {
    Write-Warning "pnputil /enum-drivers failed: $($_.Exception.Message)"
}
if ($enumOutput) {
    foreach ($block in ($enumOutput -split "(`r?`n){2,}")) {
        if ($block -match 'HyperDriveVmd\.inf' -and $block -match '(oem\d+\.inf)') {
            $publishedNames += $Matches[1]
        }
    }
}
# Also consult Win32_PnPSignedDriver in case pnputil output is localized/unusual.
foreach ($signed in @(Get-CimInstance Win32_PnPSignedDriver -ErrorAction SilentlyContinue |
        Where-Object { $_.DeviceID -like "ROOT\HYPERDRIVEVMD\*" -or $_.InfName -eq "HyperDriveVmd.inf" })) {
    if ($signed.InfName -and $signed.InfName -match '^oem\d+\.inf$') {
        $publishedNames += $signed.InfName
    }
}
$publishedNames = @($publishedNames | Sort-Object -Unique)

if ($publishedNames.Count -eq 0) {
    Write-Host "No staged HyperDriveVmd.inf driver package found in the driver store."
} else {
    foreach ($published in $publishedNames) {
        Write-Host "  Deleting $published"
        & pnputil.exe /delete-driver $published /uninstall /force
        if ($LASTEXITCODE -ne 0) {
            Write-Warning "pnputil /delete-driver $published returned $LASTEXITCODE. It may be in use or already removed; reboot and retry if needed."
        }
    }
}

Write-Host ""
Write-Host "HyperDriveVmd driver removal finished." -ForegroundColor Green
Write-Host "A reboot is recommended before reinstalling a different driver build."
Write-Host "The HyperDriveX service and %ProgramData%\HyperDriveX were not modified."
exit 0
