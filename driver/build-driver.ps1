#Requires -Version 5.1
<#
.SYNOPSIS
    Builds the HyperDriveVmd Storport virtual miniport and packages its INF.

.DESCRIPTION
    This script must run on a Windows host or disposable VM that has:
      * Visual Studio 2022 (or Build Tools) with the MSVC C++ toolchain
      * the Windows Driver Kit (WDK) with kernel-mode headers/libraries
        (storport.h, storport.lib) and the Visual Studio driver toolset
        "WindowsKernelModeDriver10.0"
      * the matching Windows SDK (Inf2Cat.exe)

    The current repository development host has MSVC and an SDK but no WDK,
    so this script is expected to stop early with a clear preflight error
    there. It never claims a successful build unless HyperDriveVmd.sys,
    HyperDriveVmd.inf and HyperDriveVmd.cat exist in the output directory.

    The produced driver package is UNSIGNED (SignMode=Off). Signing for a
    disposable test VM (test signing) or production (Microsoft attestation /
    WHQL) is described in vm-test-plan.md.

.PARAMETER Configuration
    Debug or Release. Default: Release.

.PARAMETER Platform
    x64 or ARM64. Default: x64.
#>
[CmdletBinding()]
param(
    [ValidateSet("Debug", "Release")]
    [string]$Configuration = "Release",

    [ValidateSet("x64", "ARM64")]
    [string]$Platform = "x64"
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

function Write-Step([string]$Message) {
    Write-Host ""
    Write-Host "==> $Message" -ForegroundColor Cyan
}

function Stop-Build([string]$Message) {
    Write-Host ""
    Write-Host "BUILD PRECONDITION FAILED:" -ForegroundColor Red
    Write-Host $Message -ForegroundColor Red
    exit 1
}

$driverDir = $PSScriptRoot
$repoRoot = Split-Path -Parent $driverDir
$projectPath = Join-Path $driverDir "HyperDriveVmd.vcxproj"
$infSource = Join-Path $driverDir "HyperDriveVmd.inf"
$archDir = "x64"
if ($Platform -eq "ARM64") {
    $archDir = "arm64"
}

Write-Step "Checking HyperDriveVmd build inputs"
foreach ($required in @("HyperDriveVmd.sln", "HyperDriveVmd.vcxproj", "HyperDriveVmd.Common.props", "HyperDriveVmd.inf",
        "virtual_disk\driver.c", "virtual_disk\scsi.c", "virtual_disk\service.c", "virtual_disk\hyperdrive_vmd.h",
        "interfaces\hyperdrive_ioctl.h")) {
    $path = Join-Path $driverDir $required
    if (-not (Test-Path -LiteralPath $path)) {
        Stop-Build "Required driver file is missing: $path"
    }
}

Write-Step "Locating Visual Studio and MSBuild"
$vswhere = Join-Path ${env:ProgramFiles(x86)} "Microsoft Visual Studio\Installer\vswhere.exe"
$msbuild = $null
$vsRoots = @()
if (Test-Path -LiteralPath $vswhere) {
    $found = @(& $vswhere -latest -products * -requires Microsoft.Component.MSBuild -find "MSBuild\**\Bin\MSBuild.exe" 2>$null)
    if ($found.Count -gt 0 -and $found[0]) {
        $msbuild = $found[0].Trim()
    }
    $vsRoots = @(& $vswhere -all -products * -property installationPath 2>$null | ForEach-Object { $_.Trim() } | Where-Object { $_ })
}
if (-not $msbuild) {
    $command = Get-Command msbuild.exe -ErrorAction SilentlyContinue
    if ($command) {
        $msbuild = $command.Source
    }
}
if (-not $msbuild -or -not (Test-Path -LiteralPath $msbuild)) {
    Stop-Build @"
MSBuild was not found.
Install Visual Studio 2022 (or Visual Studio Build Tools) with the
"Desktop development with C++" workload, then install the Windows Driver Kit.
"@
}
Write-Host "MSBuild: $msbuild"

Write-Step "Checking Windows Driver Kit (Storport kernel headers/libraries + Inf2Cat)"
$kitsRoot = Join-Path ${env:ProgramFiles(x86)} "Windows Kits\10"
$storportHeaders = @()
$storportLibs = @()
$inf2cat = $null
$includeDir = Join-Path $kitsRoot "Include"
$libDir = Join-Path $kitsRoot "Lib"
if (Test-Path -LiteralPath $includeDir) {
    $storportHeaders = @(Get-ChildItem -LiteralPath $includeDir -Recurse -Filter "storport.h" -ErrorAction SilentlyContinue |
        Where-Object { $_.FullName -match '\\km\\storport\.h$' })
}
if (Test-Path -LiteralPath $libDir) {
    $storportLibs = @(Get-ChildItem -LiteralPath $libDir -Recurse -Filter "storport.lib" -ErrorAction SilentlyContinue |
        Where-Object { $_.FullName -match ("\\km\\" + [regex]::Escape($archDir) + "\\storport\.lib$") })
}
$binDir = Join-Path $kitsRoot "bin"
if (Test-Path -LiteralPath $binDir) {
    $inf2catMatch = Get-ChildItem -LiteralPath $binDir -Recurse -Filter "Inf2Cat.exe" -ErrorAction SilentlyContinue |
        Sort-Object FullName -Descending | Select-Object -First 1
    if ($inf2catMatch) {
        $inf2cat = $inf2catMatch.FullName
    }
}
if ($storportHeaders.Count -eq 0 -or $storportLibs.Count -eq 0) {
    Stop-Build @"
The WDK kernel-mode Storport headers/libraries were not found under:
    $kitsRoot
Expected:
    Include\<version>\km\storport.h
    Lib\<version>\km\$archDir\storport.lib
Install the Windows Driver Kit matching the installed Windows SDK on a build
host or disposable Windows 11 VM, then rerun:
    driver\build-driver.ps1 -Configuration $Configuration -Platform $Platform
This host cannot compile or link HyperDriveVmd.sys without the WDK.
"@
}
Write-Host "kernel storport.h: $($storportHeaders[0].FullName) ($($storportHeaders.Count) version(s))"
Write-Host "kernel storport.lib: $($storportLibs[0])"

# The WDK Visual Studio toolset defaults WDKBuildFolder to "10.0", while a
# real WDK installs its MSBuild targets under build\<full version>, e.g.
# build\10.0.26100.0. Without the full folder the toolset silently skips all
# WDK imports and the compiler cannot find ntddk.h. Discover the folder that
# matches the installed Storport headers and pass both properties to MSBuild.
$wdkBuildRoot = Join-Path $kitsRoot "build"
$wdkBuildFolders = @()
if (Test-Path -LiteralPath $wdkBuildRoot) {
    $wdkBuildFolders = @(Get-ChildItem -LiteralPath $wdkBuildRoot -Directory -ErrorAction SilentlyContinue |
        Where-Object { Test-Path -LiteralPath (Join-Path $_.FullName "WindowsDriver.common.targets") } |
        Select-Object -ExpandProperty Name)
}
$headerVersions = @($storportHeaders | ForEach-Object {
    if ($_.FullName -match '\\Include\\([^\\]+)\\km\\storport\.h$') {
        $Matches[1]
    }
} | Sort-Object -Descending -Unique)
$wdkBuildFolder = $null
foreach ($version in $headerVersions) {
    if ($wdkBuildFolders -contains $version) {
        $wdkBuildFolder = $version
        break
    }
}
if (-not $wdkBuildFolder) {
    Stop-Build @"
The WDK MSBuild targets were not found for the installed Storport headers.
    Header version(s):  $($headerVersions -join ', ')
    Build folder(s):    $($wdkBuildFolders -join ', ')
Expected:
    $wdkBuildRoot\<version>\WindowsDriver.common.targets
Install a complete Windows Driver Kit (headers, libraries, and MSBuild
integration) matching the installed Windows SDK, then rerun:
    driver\build-driver.ps1 -Configuration $Configuration -Platform $Platform
"@
}
Write-Host "WDK build folder: $wdkBuildFolder"

if (-not $inf2cat) {
    Write-Warning "Inf2Cat.exe was not found under $binDir; the build may fail to produce HyperDriveVmd.cat."
}

Write-Step "Checking the Visual Studio 'WindowsKernelModeDriver10.0' build toolset"
$toolsetFound = $null
$searchRoots = @()
foreach ($root in $vsRoots) {
    $searchRoots += (Join-Path $root "MSBuild\Microsoft\VC")
}
$searchRoots += (Join-Path $kitsRoot "build")
foreach ($root in $searchRoots) {
    if (Test-Path -LiteralPath $root) {
        $toolset = Get-ChildItem -LiteralPath $root -Recurse -Directory -Filter "WindowsKernelModeDriver10.0" -ErrorAction SilentlyContinue |
            Select-Object -First 1
        if ($toolset) {
            $toolsetFound = $toolset.FullName
            break
        }
    }
}
if (-not $toolsetFound) {
    Stop-Build @"
The Visual Studio driver build toolset 'WindowsKernelModeDriver10.0' was not
found. Install the WDK Visual Studio integration (the WDK installer normally
adds it to Visual Studio 2022) and make sure the "Desktop development with C++"
workload is installed for the matching Visual Studio instance.
"@
}
Write-Host "Driver toolset: $toolsetFound"

Write-Step "Building HyperDriveVmd ($Configuration|$Platform)"
$msbuildArgs = @(
    $projectPath
    "/nologo"
    "/m"
    "/t:Rebuild"
    "/p:Configuration=$Configuration"
    "/p:Platform=$Platform"
    "/p:SignMode=Off"
    # Command-line properties are global and cannot be normalized by the WDK
    # Toolset.props (HasTrailingSlash). The doubled backslash survives
    # PowerShell 5.1 native-argument quoting as one trailing backslash;
    # without it Toolset.props builds a malformed path and skips
    # WindowsDriver.Default.props.
    "/p:WDKContentRoot=$kitsRoot\\"
    "/p:WDKBuildFolder=$wdkBuildFolder"
    "/v:minimal"
)
& $msbuild @msbuildArgs
if ($LASTEXITCODE -ne 0) {
    Stop-Build "MSBuild failed with exit code $LASTEXITCODE. Review the build output above."
}

Write-Step "Checking driver package artifacts"
$outDir = Join-Path $repoRoot "artifacts\driver\$Configuration\$Platform"
$sysPath = Join-Path $outDir "HyperDriveVmd.sys"
$infPath = Join-Path $outDir "HyperDriveVmd.inf"
$catPath = Join-Path $outDir "HyperDriveVmd.cat"

if (-not (Test-Path -LiteralPath $sysPath)) {
    Stop-Build "MSBuild succeeded but $sysPath is missing. Check OutDir/TargetName in HyperDriveVmd.vcxproj."
}
Copy-Item -LiteralPath $infSource -Destination $infPath -Force

$existingCat = @(Get-ChildItem -Path (Join-Path $repoRoot "artifacts\obj\driver\$Configuration\$Platform") -Recurse -Filter "HyperDriveVmd.cat" -ErrorAction SilentlyContinue |
    Sort-Object LastWriteTime -Descending | Select-Object -First 1)
if ($existingCat.Count -gt 0 -and -not (Test-Path -LiteralPath $catPath)) {
    Copy-Item -LiteralPath $existingCat[0].FullName -Destination $catPath -Force
}

if (-not (Test-Path -LiteralPath $catPath)) {
    if (-not $inf2cat) {
        Stop-Build @"
$sysPath and $infPath were built, but HyperDriveVmd.cat is missing and
Inf2Cat.exe is not available. Install the WDK or run Inf2Cat manually against
$outDir.
"@
    }
    Write-Host "Catalog not produced by MSBuild; running Inf2Cat directly..."
    & $inf2cat "/driver:$outDir" /os:10_X64,10_ARM64 /verbose
    if ($LASTEXITCODE -ne 0) {
        Stop-Build "Inf2Cat failed with exit code $LASTEXITCODE."
    }
}

foreach ($artifact in @($sysPath, $infPath, $catPath)) {
    if (-not (Test-Path -LiteralPath $artifact)) {
        Stop-Build "Expected driver package file is missing after build: $artifact"
    }
}

Write-Step "Build complete (UNSIGNED package)"
Get-ChildItem -LiteralPath $outDir | ForEach-Object {
    $hash = (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash
    Write-Host ("  {0,-22} {1,10} bytes  SHA256 {2}" -f $_.Name, $_.Length, $hash)
}
Write-Host ""
Write-Host "IMPORTANT: SignMode=Off was used, so HyperDriveVmd.sys/.cat are unsigned." -ForegroundColor Yellow
Write-Host "  * For a disposable Windows 11 test VM: sign the catalog with a test certificate"
Write-Host "    and enable test signing / disable Secure Boot (see driver\vm-test-plan.md)."
Write-Host "  * For real users: submit the package for Microsoft attestation/WHQL signing."
Write-Host "  * Install on the target VM with: driver\install-driver.ps1 -InfPath `"$infPath`""
exit 0
