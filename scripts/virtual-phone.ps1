<#
.SYNOPSIS
Runs the test-only HyperDrive X virtual phone backed by a local data directory.

.DESCRIPTION
Builds and runs `hyperdrive-virtual-phone` from this repository. By default the
tool starts the local web/service control API pairing flow (auto-pair and
connect) when a readable `control.token` is available; otherwise it prints a
one-time `HDX1:...` pairing offer (also saved in pairing_offer.txt) for manual
pairing in the desktop app under "Pair & Connect".

TEST ONLY: the virtual phone stores its device identity and volume key as plain
files in the data directory. They are not protected by Android Keystore or
Windows DPAPI and do not replace real-phone/APK verification.

.EXAMPLE
.\scripts\virtual-phone.ps1

.EXAMPLE
.\scripts\virtual-phone.ps1 -ServiceDataDir .\dev-data\service --verify-io -RunSeconds 15

.EXAMPLE
.\scripts\virtual-phone.ps1 -ManualPair -AdvertiseHost 100.64.1.20 -VerifyIo
#>
[CmdletBinding()]
param(
    [string]$DataDir = $(if ($env:LOCALAPPDATA) { Join-Path $env:LOCALAPPDATA 'HyperDriveX-VirtualPhone' } else { Join-Path ([System.IO.Path]::GetTempPath()) 'HyperDriveX-VirtualPhone' }),
    [string]$BindAddr,
    [Nullable[int]]$Port,
    [string]$AdvertiseHost,
    [Nullable[long]]$CapacityMiB,
    [Nullable[long]]$JournalBytes,
    [Nullable[long]]$CheckpointBytes,
    [switch]$Plaintext,
    [switch]$ReadOnly,
    [switch]$NoTrim,
    [string]$DeviceName,
    [string]$PairName,
    [string]$ControlAddr,
    [string]$ServiceDataDir,
    [string]$ControlTokenFile,
    [Nullable[long]]$AutoPairWaitSecs,
    [switch]$VerifyIo,
    [switch]$ManualPair,
    [Nullable[long]]$RunSeconds
)

$ErrorActionPreference = 'Stop'

$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$repoRoot = Split-Path -Parent $scriptDir

function Resolve-FullPath {
    param([Parameter(Mandatory = $true)][string]$PathValue)
    return $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($PathValue)
}

$cargoCommand = Get-Command cargo -ErrorAction SilentlyContinue
if ($null -ne $cargoCommand) {
    $cargoPath = $cargoCommand.Source
} else {
    $cargoCandidate = Join-Path $HOME '.cargo\bin\cargo.exe'
    if (Test-Path -LiteralPath $cargoCandidate) {
        $cargoPath = $cargoCandidate
    } else {
        [Console]::Error.WriteLine('error: cargo was not found in PATH or in ~/.cargo/bin. Install the Rust stable toolchain first.')
        exit 1
    }
}

$cargoArgs = @('run', '--release', '-p', 'hyperdrive-virtual-phone', '--')
$cargoArgs += @('--data-dir', (Resolve-FullPath $DataDir))

if ($PSBoundParameters.ContainsKey('BindAddr')) {
    $cargoArgs += @('--bind-addr', $BindAddr)
}
if ($PSBoundParameters.ContainsKey('Port')) {
    $cargoArgs += @('--port', [string]$Port)
}
if ($PSBoundParameters.ContainsKey('AdvertiseHost')) {
    $cargoArgs += @('--advertise-host', $AdvertiseHost)
}
if ($PSBoundParameters.ContainsKey('CapacityMiB')) {
    $cargoArgs += @('--capacity-mib', [string]$CapacityMiB)
}
if ($PSBoundParameters.ContainsKey('JournalBytes')) {
    $cargoArgs += @('--journal-bytes', [string]$JournalBytes)
}
if ($PSBoundParameters.ContainsKey('CheckpointBytes')) {
    $cargoArgs += @('--checkpoint-bytes', [string]$CheckpointBytes)
}
if ($Plaintext) {
    $cargoArgs += '--plaintext'
}
if ($ReadOnly) {
    $cargoArgs += '--read-only'
}
if ($NoTrim) {
    $cargoArgs += '--no-trim'
}
if ($PSBoundParameters.ContainsKey('DeviceName')) {
    $cargoArgs += @('--device-name', $DeviceName)
}
if ($PSBoundParameters.ContainsKey('PairName')) {
    $cargoArgs += @('--pair-name', $PairName)
}
if ($PSBoundParameters.ContainsKey('ControlAddr')) {
    $cargoArgs += @('--control-addr', $ControlAddr)
}
if ($PSBoundParameters.ContainsKey('ServiceDataDir')) {
    $cargoArgs += @('--service-data-dir', (Resolve-FullPath $ServiceDataDir))
}
if ($PSBoundParameters.ContainsKey('ControlTokenFile')) {
    $cargoArgs += @('--control-token-file', (Resolve-FullPath $ControlTokenFile))
}
if ($PSBoundParameters.ContainsKey('AutoPairWaitSecs')) {
    $cargoArgs += @('--auto-pair-wait-secs', [string]$AutoPairWaitSecs)
}
if ($VerifyIo) {
    $cargoArgs += '--verify-io'
}
if ($ManualPair) {
    $cargoArgs += '--no-auto-pair'
}
if ($PSBoundParameters.ContainsKey('RunSeconds')) {
    $cargoArgs += @('--run-seconds', [string]$RunSeconds)
}

$exitCode = 0
try {
    Push-Location -LiteralPath $repoRoot
    & $cargoPath @cargoArgs
    $exitCode = $LASTEXITCODE
} finally {
    Pop-Location
}
exit $exitCode
