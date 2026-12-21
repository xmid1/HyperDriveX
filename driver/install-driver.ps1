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
      4. ensures the root-enumerated ROOT\HYPERDRIVEVMD device node exists
         (SetupDiCreateDeviceInfo + DIF_REGISTERDEVICE, like devcon install),
         then binds the package with UpdateDriverForPlugAndPlayDevicesW,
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
# SetupDiCreateDeviceInfoW with DICD_GENERATE_ID takes a root-enumerated
# device ID without the ROOT\ prefix (HYPERDRIVEVMD), generating
# ROOT\HYPERDRIVEVMD\0000. Passing the class name (SCSIAdapter) instead
# generates a misnamed ROOT\SCSIAdapter instance.
$nativeSource = @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;

public static class HyperDriveDeviceApiV2 {
    private const uint DICD_GENERATE_ID = 0x00000001;
    private const uint DIF_REGISTERDEVICE = 0x00000019;
    private const uint SPDRP_HARDWAREID = 0x00000001;
    private const uint DIGCF_PRESENT = 0x00000002;
    private const uint DIGCF_ALLCLASSES = 0x00000004;
    private const int ERROR_INSUFFICIENT_BUFFER = 122;
    private static readonly IntPtr InvalidHandleValue = new IntPtr(-1);

    [StructLayout(LayoutKind.Sequential)]
    public struct SP_DEVINFO_DATA {
        public uint cbSize;
        public Guid ClassGuid;
        public uint DevInst;
        public IntPtr Reserved;
    }

    [DllImport("newdev.dll", CharSet = CharSet.Unicode, SetLastError = true, EntryPoint = "UpdateDriverForPlugAndPlayDevicesW")]
    [return: MarshalAs(UnmanagedType.Bool)]
    public static extern bool UpdateDriverForPlugAndPlayDevices(
        IntPtr hwndParent,
        string HardwareId,
        string FullInfPath,
        uint InstallFlags,
        [MarshalAs(UnmanagedType.Bool)] out bool bRebootRequired);

    [DllImport("setupapi.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool SetupDiGetINFClassW(
        string InfName,
        out Guid ClassGuid,
        StringBuilder ClassName,
        uint ClassNameSize,
        out uint RequiredSize);

    [DllImport("setupapi.dll", SetLastError = true)]
    private static extern IntPtr SetupDiGetClassDevsW(
        IntPtr ClassGuid,
        IntPtr Enumerator,
        IntPtr hwndParent,
        uint Flags);

    [DllImport("setupapi.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool SetupDiEnumDeviceInfo(
        IntPtr DeviceInfoSet,
        uint MemberIndex,
        ref SP_DEVINFO_DATA DeviceInfoData);

    [DllImport("setupapi.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool SetupDiGetDeviceRegistryPropertyW(
        IntPtr DeviceInfoSet,
        ref SP_DEVINFO_DATA DeviceInfoData,
        uint Property,
        out uint PropertyRegDataType,
        byte[] PropertyBuffer,
        uint PropertyBufferSize,
        out uint RequiredSize);

    [DllImport("setupapi.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool SetupDiGetDeviceInstanceIdW(
        IntPtr DeviceInfoSet,
        ref SP_DEVINFO_DATA DeviceInfoData,
        StringBuilder DeviceInstanceId,
        uint DeviceInstanceIdSize,
        out uint RequiredSize);

    [DllImport("setupapi.dll", SetLastError = true)]
    private static extern IntPtr SetupDiCreateDeviceInfoList(
        ref Guid ClassGuid,
        IntPtr hwndParent);

    [DllImport("setupapi.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool SetupDiCreateDeviceInfoW(
        IntPtr DeviceInfoSet,
        string DeviceName,
        ref Guid ClassGuid,
        string DeviceDescription,
        IntPtr hwndParent,
        uint CreationFlags,
        ref SP_DEVINFO_DATA DeviceInfoData);

    [DllImport("setupapi.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool SetupDiSetDeviceRegistryPropertyW(
        IntPtr DeviceInfoSet,
        ref SP_DEVINFO_DATA DeviceInfoData,
        uint Property,
        byte[] PropertyBuffer,
        uint PropertyBufferSize);

    [DllImport("setupapi.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool SetupDiCallClassInstaller(
        uint InstallFunction,
        IntPtr DeviceInfoSet,
        ref SP_DEVINFO_DATA DeviceInfoData);

    [DllImport("setupapi.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool SetupDiDestroyDeviceInfoList(IntPtr DeviceInfoSet);

    private static bool HasHardwareId(IntPtr devInfoSet, ref SP_DEVINFO_DATA devInfoData, string hardwareId) {
        byte[] buffer = new byte[2048];
        while (true) {
            uint dataType;
            uint requiredSize;
            bool ok = SetupDiGetDeviceRegistryPropertyW(
                devInfoSet,
                ref devInfoData,
                SPDRP_HARDWAREID,
                out dataType,
                buffer,
                (uint)buffer.Length,
                out requiredSize);
            if (!ok) {
                int error = Marshal.GetLastWin32Error();
                if (error == ERROR_INSUFFICIENT_BUFFER && requiredSize > (uint)buffer.Length && requiredSize <= 65536) {
                    buffer = new byte[requiredSize];
                    continue;
                }
                return false;
            }
            int count = (int)Math.Min((uint)buffer.Length, requiredSize);
            string text = Encoding.Unicode.GetString(buffer, 0, count);
            string[] entries = text.Split(new char[] { '\0' }, StringSplitOptions.RemoveEmptyEntries);
            for (int i = 0; i < entries.Length; i++) {
                if (string.Equals(entries[i], hardwareId, StringComparison.OrdinalIgnoreCase)) {
                    return true;
                }
            }
            return false;
        }
    }

    public static string[] FindPresentInstancesByHardwareId(string hardwareId) {
        List<string> instances = new List<string>();
        IntPtr devInfoSet = SetupDiGetClassDevsW(
            IntPtr.Zero,
            IntPtr.Zero,
            IntPtr.Zero,
            DIGCF_PRESENT | DIGCF_ALLCLASSES);
        if (devInfoSet == InvalidHandleValue) {
            return instances.ToArray();
        }
        try {
            for (uint index = 0; ; index++) {
                SP_DEVINFO_DATA devInfoData = new SP_DEVINFO_DATA();
                devInfoData.cbSize = (uint)Marshal.SizeOf(typeof(SP_DEVINFO_DATA));
                if (!SetupDiEnumDeviceInfo(devInfoSet, index, ref devInfoData)) {
                    break;
                }
                if (!HasHardwareId(devInfoSet, ref devInfoData, hardwareId)) {
                    continue;
                }
                StringBuilder instanceId = new StringBuilder(1024);
                uint requiredSize;
                if (SetupDiGetDeviceInstanceIdW(devInfoSet, ref devInfoData, instanceId, (uint)instanceId.Capacity, out requiredSize)) {
                    instances.Add(instanceId.ToString());
                }
            }
        } finally {
            SetupDiDestroyDeviceInfoList(devInfoSet);
        }
        return instances.ToArray();
    }

    public static bool CreateRootEnumeratedDevice(string infPath, string hardwareId, out int errorCode) {
        errorCode = 0;
        Guid classGuid;
        StringBuilder className = new StringBuilder(256);
        uint requiredSize;
        if (!SetupDiGetINFClassW(infPath, out classGuid, className, (uint)className.Capacity, out requiredSize)) {
            errorCode = Marshal.GetLastWin32Error();
            return false;
        }
        string rootDeviceId = hardwareId;
        const string rootPrefix = "ROOT\\";
        if (rootDeviceId.StartsWith(rootPrefix, StringComparison.OrdinalIgnoreCase)) {
            rootDeviceId = rootDeviceId.Substring(rootPrefix.Length);
        }
        if (rootDeviceId.Length == 0) {
            errorCode = 87;  // ERROR_INVALID_PARAMETER
            return false;
        }
        IntPtr devInfoSet = SetupDiCreateDeviceInfoList(ref classGuid, IntPtr.Zero);
        if (devInfoSet == InvalidHandleValue) {
            errorCode = Marshal.GetLastWin32Error();
            return false;
        }
        try {
            SP_DEVINFO_DATA devInfoData = new SP_DEVINFO_DATA();
            devInfoData.cbSize = (uint)Marshal.SizeOf(typeof(SP_DEVINFO_DATA));
            if (!SetupDiCreateDeviceInfoW(devInfoSet, rootDeviceId, ref classGuid, null, IntPtr.Zero, DICD_GENERATE_ID, ref devInfoData)) {
                errorCode = Marshal.GetLastWin32Error();
                return false;
            }
            byte[] hwidBuffer = Encoding.Unicode.GetBytes(hardwareId + "\0\0");
            if (!SetupDiSetDeviceRegistryPropertyW(devInfoSet, ref devInfoData, SPDRP_HARDWAREID, hwidBuffer, (uint)hwidBuffer.Length)) {
                errorCode = Marshal.GetLastWin32Error();
                return false;
            }
            if (!SetupDiCallClassInstaller(DIF_REGISTERDEVICE, devInfoSet, ref devInfoData)) {
                errorCode = Marshal.GetLastWin32Error();
                return false;
            }
            return true;
        } finally {
            SetupDiDestroyDeviceInfoList(devInfoSet);
        }
    }
}
'@
if (-not ("HyperDriveDeviceApiV2" -as [type])) {
    Add-Type -TypeDefinition $nativeSource -Language CSharp
}

function Format-ErrorCode([int]$Code) {
    return ('0x{0:X8}' -f ([uint32]([int64]$Code -band 0xFFFFFFFFL)))
}

function Invoke-DriverBinding {
    $reboot = $false
    $ok = [HyperDriveDeviceApiV2]::UpdateDriverForPlugAndPlayDevices(
        [IntPtr]::Zero,
        $hardwareId,
        $resolvedInf,
        [uint32]$installFlags,
        [ref]$reboot)
    $code = 0
    if (-not $ok) {
        $code = [Runtime.InteropServices.Marshal]::GetLastWin32Error()
    }
    return [pscustomobject]@{
        Ok            = $ok
        ErrorCode     = $code
        RebootRequired = $reboot
    }
}

$installFlags = 0x00000001 -bor 0x00000004  # INSTALLFLAG_FORCE | INSTALLFLAG_NONINTERACTIVE
$errorNoSuchDevInst = [int]-536870389  # 0xE000020B = ERROR_NO_SUCH_DEVINST

$existingInstances = @([HyperDriveDeviceApiV2]::FindPresentInstancesByHardwareId($hardwareId))
$misnamedInstances = @($existingInstances | Where-Object { $_ -notlike "$hardwareId\*" })
foreach ($instanceId in $misnamedInstances) {
    Write-Host "Removing mis-enumerated device node $instanceId (hardware ID $hardwareId, expected instance ID under $hardwareId\)."
    & pnputil.exe /remove-device $instanceId /force
    if ($LASTEXITCODE -ne 0) {
        Write-Warning "pnputil /remove-device returned $LASTEXITCODE for $instanceId; trying Remove-PnpDevice."
        try {
            Remove-PnpDevice -InstanceId $instanceId -Confirm:$false -ErrorAction Stop
        } catch {
            Stop-Install "Could not remove mis-enumerated device node ${instanceId}: $($_.Exception.Message)"
        }
    }
}
if ($misnamedInstances.Count -gt 0) {
    Start-Sleep -Seconds 1
}

$binding = Invoke-DriverBinding
if (-not $binding.Ok -and $binding.ErrorCode -eq $errorNoSuchDevInst) {
    Write-Host "No existing device matches $hardwareId (0xE000020B); creating a root-enumerated device node."
    $createError = 0
    $created = [HyperDriveDeviceApiV2]::CreateRootEnumeratedDevice($resolvedInf, $hardwareId, [ref]$createError)
    if (-not $created) {
        $createHex = Format-ErrorCode $createError
        Stop-Install @"
Could not create a root-enumerated device node for $hardwareId.
SetupAPI error ${createError} (${createHex}).
Review C:\Windows\INF\setupapi.dev.log and driver\vm-test-plan.md.
"@
    }
    Write-Host "Root-enumerated device node created; binding the driver package."
    $binding = Invoke-DriverBinding
}
if (-not $binding.Ok) {
    $code = $binding.ErrorCode
    $hexCode = Format-ErrorCode $code
    $message = $code
    if ($code -eq $errorNoSuchDevInst) {
        $message = "ERROR_NO_SUCH_DEVINST: no device matches hardware ID $hardwareId (0xE000020B)."
    } else {
        try {
            $message = (New-Object ComponentModel.Win32Exception($code)).Message
        } catch {
        }
    }
    Stop-Install @"
UpdateDriverForPlugAndPlayDevicesW failed for $hardwareId.
Error ${code} (${hexCode}): $message
Common causes:
  * the catalog/sys is unsigned or test-signed while test signing is off,
  * the test certificate is not in Trusted Root / Trusted Publishers,
  * Secure Boot is blocking test-signed drivers (disable it on the test VM).
Review C:\Windows\INF\setupapi.dev.log and driver\vm-test-plan.md.
"@
}
if ($binding.RebootRequired) {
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
