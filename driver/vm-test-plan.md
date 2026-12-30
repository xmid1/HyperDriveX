# HyperDriveVmd VM Test Plan

Status: **UNVERIFIED — NOT YET EXECUTED (initial status).**

Later-pass status (2026-12-21): on the disposable Azure-hosted Windows 11 VM,
a clean unsigned WDK build/package, test-only certificate signing, test-signed
install, and driver start succeeded (`ROOT\HYPERDRIVEVMD\0000`, `Status: OK`,
`Problem: CM_PROB_NONE`, `Started` under `oem12.inf`; `TEST_RESULTS.md`
sections 10.4-10.14). `installer\install-service.ps1 -DriverBridge` then
registered `HyperDriveXService` as LocalSystem auto-start, but the first
service start failed (`1066`/`1`, event `7024`) because the CLI parser rejected
the SCM-supplied service-name `argv[0]`; the parser fix is local and pending
VM re-verification (`TEST_RESULTS.md` section 10.15). The VM test matrix in
this plan (service bridge, SCSI/IOCTL, I/O, Driver Verifier,
uninstall/reinstall, etc.) has **not** been executed yet.

Next later-pass status (2026-12-21): after pulling `b9d8b84` and rebuilding on
the VM, `installer\install-service.ps1 -DriverBridge` started
`HyperDriveXService` as LocalSystem (`Running`/`Automatic`); `service.log`
records runtime init, control API `127.0.0.1:47610`, bridge loop start, and
`opened driver ROOT\HYPERDRIVEVMD (ABI v1, driver 0.3.0, max 256 blocks, 64 in
flight, capabilities 0xF)`. Steady-state `GET_PENDING_REQUEST`/
`QUERY_DEVICE_STATE` polling, control-API status/bridge counters,
restart/DPAPI persistence, `CONFIGURE_DEVICE`, SCSI/disk appearance,
I/O/flush/UNMAP, Driver Verifier, and uninstall/reinstall remain unexecuted
(`TEST_RESULTS.md` section 10.16; disposable-VM test-only signing).

Next later-pass status (2026-12-21): after correcting the nested control
request envelope, the VM control API `status` returned
`driver_bridge_active: true` (driver 0.3.0, ABI 1, max_inflight/queue_depth 64,
zero completed/failed/`last_error` at idle), and a service restart kept the
same DPAPI identity/fingerprint while reopening `ROOT\HYPERDRIVEVMD`; effective
ACLs were captured (`Users:(I)(RX)` on fresh `control.token`/`identity.dpapi`),
and after the installer's post-start ACL step was rerun, `icacls` confirmed
`control.token` = Administrators/SYSTEM `(F)` + Users `(R)` and
`identity.dpapi` = Administrators/SYSTEM `(F)` only, both without inherited
ACEs (`vault.key.dpapi` absent, branch unverified; `TEST_RESULTS.md` sections
10.17-10.18). Steady-state phone-driven `GET_PENDING_REQUEST`/
`QUERY_DEVICE_STATE` polling, `CONFIGURE_DEVICE`, SCSI/disk appearance,
I/O/flush/UNMAP, Driver Verifier, and uninstall/reinstall remain unexecuted.

Next later-pass status (2026-12-21, desktop renderer): launching the deployed
`glow` desktop app on the VM exited before showing a window with
`Error: OpenGL(PainterError("egui_glow requires opengl 2.0+. "))` because the
VM's `Microsoft Hyper-V Video`/`Microsoft Remote Display Adapter` expose only
OpenGL 1.1. Locally `windows/desktop` was switched to `eframe`'s `wgpu`
feature restricted to DirectX 12 (WARP fallback) on Windows and passes release
build/11 desktop + 367 workspace tests/local normal window launch smoke; VM
rebuild, redeploy (`installer\deploy-desktop.ps1`), and launch of the wgpu
build remain pending (`TEST_RESULTS.md` section 10.19), after which the phone
pairing/connect, driver-bridge polling, SCSI/I/O, Driver Verifier, and
uninstall/reinstall steps still await execution.

Next later-pass status (2026-12-21, phone pairing failure and routing fix): the
operator reported VM desktop pairing failing with `Pair failed: pairing error:
pairing exchange: transport I/O error: peer closed connection without sending
TLS close_notify: ... (pairing_failed)`. Android had routed already-pinned
client certificates straight to HDP even when a pairing offer was active, so a
previously paired Windows identity's `HDXP` request was rejected as a bad
`HDPX` frame and the socket closed without a response. The transport now
inspects and replays the first four decrypted bytes while an offer is active
(`HDXP` to pairing, other prefixes to HDP); local `cargo test --workspace`
passes **375 tests** (`android/transport` 15: 3 unit + 12 loopback), no release
or Android APK rebuild was done here. The phone APK/native library must be
rebuilt/reinstalled from this commit; if `Paired computers` is `0`, the routing
branch was not involved and phone host stop/cancel/app kill/network loss must
be checked from phone state and `service.log` (`TEST_RESULTS.md` section 10.20).
For retry/diagnostics record the phone's `Paired computers (N)` count, exact
`Advertised phone address` (type a Tailscale `100.x.y.z` manually) and
`Listening on port`, `Test-NetConnection <phone-ip> -Port <port>` from the VM,
`Get-Content C:\ProgramData\HyperDriveX\service.log -Tail 30`, and
`Get-Content C:\ProgramData\HyperDriveX\paired_servers.json`. Pairing/connect,
then `CONFIGURE_DEVICE`, SCSI/disk appearance/I/O/flush/UNMAP, Driver Verifier,
and uninstall/reinstall remain pending.

Later-pass status (2026-12-30, disposable VM, test-signed only): using the
test-only file-backed `hyperdrive-virtual-phone` simulator backend, the real
`HyperDriveVmd` path was exercised end-to-end enough to close part of the
matrix below. `HyperDriveVmd` 0.3.0 initially failed TRIM with `StorageWMI
43022`; commit `10749dd` added SCSI VPD page `0xB2` and `READ CAPACITY(16)`
LBPME/LBPRZ and bumped to **0.3.1**. The 0.3.1 package built cleanly with WDK
`10.0.26100.0`, was test-signed with disposable certificate
`76DF2EA267FA305341397C93C45F47F2EB91272D` (not production), and after a
`pnputil` timeout (`481`) plus clean reboot loaded via `oem14.inf` as
`ROOT\HYPERDRIVEVMD\0000` (`Status=OK`, `ProblemCode=0`; old `oem12.inf`
remains staged). Observed matrix results are noted inline: **T2 observed PASS**
(GPT, NTFS `E:`, clean `chkdsk /scan`; MBR not tested), **T3 observed PASS**
for the files hashed (4 MiB post-trim write/flush/read and 16 x 4 MiB
concurrent copy; not an exhaustive unaligned/random loop), **T4 flush PASS**
but the hard power-cut and unflushed-repeat parts remain **pending** (only a
clean reboot was tested), **T5 PASS** (`ReTrim` 100%, 8 allocations trimmed,
backend `allocated` fell `17968 -> 9777` blocks after reconnect), and **T12
partial** (16-file `robocopy /MT:8` hashes matched, but bridge counters after
stress, queue saturation, in-flight observation, cancel/abort, and reset under
load were not captured). **Still pending:** T1/T11 install-uninstall-reinstall
cleanup, T6 invalid/out-of-range requests, T7 mid-I/O disconnect/timeout, T8
reset/abort/service-stop under load, T9 suspend/resume/surprise removal, T10
Driver Verifier, full T12 saturation/cancel checks, hard power cut, production
signing/HLK, real phone/Keystore, and benchmarks. The test-signed driver and
simulator custody are disposable-VM/test-only evidence
(`TEST_RESULTS.md` sections 10.26-10.27).

The Storport virtual miniport source, INF, build project, and install/uninstall
scripts exist in this repository, but the package has **not** been compiled
against real WDK headers, linked with `storport.lib`, cataloged by Inf2Cat,
signed, installed, or exercised on a Windows VM. The development host that
produced the source has MSVC but no WDK, no `WindowsKernelModeDriver10.0`
toolset, no administrator rights, and no disposable VM. The driver `.c` files
were only checked with `cl /c /W4 /WX` against hand-written local stub headers
outside the repository plus a 327-check host-side state-machine harness linked
against stub Storport primitives; that is a syntax/logic check, not a build or
a VM test.

Do not report the driver as working until every section below has been run on a
disposable Windows 11 VM and the evidence has been recorded in
`docs/TEST_RESULTS.md`.

## 1. Safety rules

- Use a **disposable Windows 11 x64 VM** with snapshots, not a primary machine.
  Take a clean snapshot before enabling test signing or installing the driver.
- Do not disable Secure Boot or driver signature enforcement on a production
  Windows installation. Test signing is only acceptable inside the disposable
  VM.
- Never point raw block tests at a physical disk. Every destructive command
  below must first confirm the target is the `HyperDriveVmd` virtual disk
  (`ROOT\HYPERDRIVEVMD`, INQUIRY vendor `HyperDrv`, product `X Virtual Disk`).
- The virtual disk is backed by a disposable test store on a test Android
  device/emulator or a second disposable test system. Do not use data you care
  about.
- Treat pairing offers (`HDX1:...`), `control.token`, DPAPI blobs, and vault
  passwords as secrets. Do not paste them into bug reports or logs.
- The driver package produced by `driver\build-driver.ps1` is **unsigned**
  (`SignMode=Off`). Unsigned or test-signed binaries must never be distributed.

## 2. Lab topology

| Component | Requirement |
| --- | --- |
| HyperDrive VM | Windows 11 x64 (22H2 or later), 2+ vCPU, 4 GiB RAM, snapshot, network access to the Android endpoint |
| Build tools in VM | Visual Studio 2022 (or Build Tools) with **Desktop development with C++**, Windows 11 SDK, matched WDK with the `WindowsKernelModeDriver10.0` driver toolset (`storport.h`, `storport.lib`, `Inf2Cat.exe`) |
| Signing tools | `signtool.exe` from the Windows SDK, administrator PowerShell, test signing enabled (`bcdedit /set testsigning on`) with Secure Boot off for the VM |
| Storage server | Test Android phone/emulator running the HyperDrive Mobile debug APK, or a second disposable system reachable over the controlled network. Pairing must succeed before a disk appears. |
| Host↔phone link | Controlled Wi-Fi/Ethernet, or `adb forward tcp:<port> tcp:<port>` from the VM/Windows machine to the test device; use the endpoint shown in the pairing offer |
| Optional second VM | Linux or Windows test machine to hold the service/desktop while the driver VM stays clean; not required if all components run in one disposable VM |

Notes:

- The Android app has only been built as a debug APK and has not been run on a
  real device or emulator in this repository's recorded test environment. If
  pairing against the Android app fails, that is an Android runtime defect to
  investigate first; the driver cannot be validated without a working configured
  connection.
- The service also supports `--console --data-dir <DIR> --bind-addr
  127.0.0.1:0 --driver-bridge` for local diagnostics. Use a non-default data
  directory while experimenting in the VM so `%ProgramData%\HyperDriveX` remains
  clean for installer tests.

## 3. Build and package (inside the WDK-equipped VM)

```powershell
cd C:\HyperDriveX
driver\build-driver.ps1 -Configuration Release -Platform x64
```

Expected package under `artifacts\driver\Release\x64\HyperDriveVmd\` (the WDK
`PackageDir`; the linker also writes
`artifacts\driver\Release\x64\HyperDriveVmd.sys`):

- `HyperDriveVmd.sys` (staged package copy)
- `HyperDriveVmd.inf` (stamped INF)
- `HyperDriveVmd.cat` (produced by Inf2Cat; `build-driver.ps1` verifies all three)

The script prefers Visual Studio's amd64 `MSBuild.exe` so the WDK
`PackageVerifier` task loads `x64\InfVerif.dll` (recent WDKs do not ship the
32-bit INF verifier DLL). It stops early with a clear message if MSBuild, the
WDK kernel Storport headers/libraries, or the driver toolset is missing. A
non-zero exit, an INF verification exception, or any missing artifact is a
build failure.

Optional import-table sanity check (must not reference NDIS, WDF, WinSock, or
TLS libraries; expected imports are Storport/ntoskrnl/HAL-style kernel
routines):

```powershell
dumpbin /imports artifacts\driver\Release\x64\HyperDriveVmd\HyperDriveVmd.sys
```

Record: compiler/WDK versions, full build output, SHA-256 of each artifact.

## 4. Test signing (disposable VM only)

Enable test signing and reboot:

```powershell
bcdedit /set testsigning on
bcdedit /enum "{current}"
Restart-Computer
```

After reboot, confirm the desktop shows the Test Mode watermark. Sign the
catalog with a disposable test certificate (run from an elevated PowerShell;
`sign-driver-test.ps1` automates the steps below and prints reminders):

```powershell
driver\sign-driver-test.ps1 -CatPath artifacts\driver\Release\x64\HyperDriveVmd\HyperDriveVmd.cat
```

Manual equivalent:

```powershell
$cert = New-SelfSignedCertificate -Type CodeSigningCert `
    -Subject "CN=HyperDrive X Test Driver (DISPOSABLE VM)" `
    -CertStoreLocation Cert:\LocalMachine\My `
    -KeyExportPolicy Exportable -KeyLength 2048 -HashAlgorithm SHA256 `
    -NotAfter (Get-Date).AddDays(14)
Export-Certificate -Cert $cert -FilePath C:\hdx-test\HyperDriveXTestRoot.cer
certutil -addstore -f Root C:\hdx-test\HyperDriveXTestRoot.cer
certutil -addstore -f TrustedPublisher C:\hdx-test\HyperDriveXTestRoot.cer
signtool sign /v /sm /s My /fd SHA256 /sha1 $cert.Thumbprint artifacts\driver\Release\x64\HyperDriveVmd\HyperDriveVmd.cat
signtool verify /pa /v artifacts\driver\Release\x64\HyperDriveVmd\HyperDriveVmd.cat
```

Never reuse this test certificate outside the disposable VM. Production
distribution requires Microsoft attestation/WHQL signing through the Hardware
Dev Center; that path is not covered here.

## 5. Install, configure, and first appearance

1. Install the driver package from an elevated PowerShell:

   ```powershell
   driver\install-driver.ps1 -InfPath artifacts\driver\Release\x64\HyperDriveVmd\HyperDriveVmd.inf
   ```

   Expected: `pnputil /add-driver ... /install` stages the package. If no
   existing device matches `ROOT\HYPERDRIVEVMD`, `UpdateDriverForPlugAndPlayDevicesW`
   returns `0xE000020B` (`ERROR_NO_SUCH_DEVINST`) and the script creates the
   root-enumerated device node with root device ID `HYPERDRIVEVMD` (generating
   `ROOT\HYPERDRIVEVMD\0000`) via `SetupDiCreateDeviceInfo` +
   `DIF_REGISTERDEVICE`, then retries binding. Any existing node whose hardware
   ID matches `ROOT\HYPERDRIVEVMD` but whose instance ID is outside
   `ROOT\HYPERDRIVEVMD\*` is removed first. On success, `Get-PnpDevice` reports
   `Status = OK` for `ROOT\HYPERDRIVEVMD\0000`. The inline C# helper is
   versioned (`HyperDriveDeviceApiV2`) so pulling an updated installer works
   even in a PowerShell session that cached an older helper type.

   VM evidence (2026-12-21): after pulling `3cbff38`, the installer removed
   misnamed `ROOT\SCSIADAPTER\0000`, created `ROOT\HYPERDRIVEVMD\0000`, bound
   the test-signed package, and verification reported `status=OK
   class=SCSIAdapter name=HyperDrive X Virtual Disk Adapter` (`Get-PnpDevice`
   `Status: OK`, `Problem: CM_PROB_NONE`; `pnputil` `Status: Started`,
   `Driver Name: oem12.inf`; `TEST_RESULTS.md` section 10.14).

2. Install and start the service (from an elevated PowerShell):

   ```powershell
   installer\install-service.ps1 -DriverBridge
   ```

   `-DriverBridge` adds `--driver-bridge` to the service command line so the
   service starts the kernel bridge loop. If the desktop binary was built,
   `installer\deploy-desktop.ps1` copies it and creates a Start Menu shortcut.

   VM status (2026-12-21): the first elevated run registered
   `HyperDriveXService` as LocalSystem auto-start, but `Start-Service` failed
   (`1066`/`1`, event `7024`) before runtime init because the CLI parser
   rejected the SCM-supplied service-name `argv[0]`. The parser fix is local
   pending VM re-verification; see `TEST_RESULTS.md` section 10.15.

   VM status (2026-12-21 later pass): after pulling `b9d8b84` and rebuilding,
   the same command succeeded end-to-end on the VM: `HyperDriveXService` is
   `Running`/`Automatic` as LocalSystem and the installer printed
   `HyperDriveXService is running.` (`TEST_RESULTS.md` section 10.16).

   Desktop renderer note (2026-12-21): the deployed `glow` desktop app exited
   on the VM with `egui_glow requires opengl 2.0+.` (RDP/Hyper-V adapters
   expose OpenGL 1.1); rebuild/redeploy the `wgpu`/DirectX 12 build (`cargo
   build --release -p hyperdrive-desktop`, then elevated
   `installer\deploy-desktop.ps1`) and confirm it opens before driving the UI
   (`TEST_RESULTS.md` section 10.19).

3. Verify the driver was opened by the service. In
   `%ProgramData%\HyperDriveX\service.log` expect:

   ```text
   driver bridge loop starting
   opened driver ROOT\HYPERDRIVEVMD (ABI v1, driver 0.3.0, max 256 blocks, 64 in flight, capabilities 0xF)
   ```

   Later-pass 2026-12-30: with 0.3.1 the log shows `driver 0.3.1` and then the
   test-only simulator auto-pair/connect plus `configured driver: 2621440
   blocks, read_only=false`; disk `2` appeared as a 10 GiB GPT/NTFS volume on a
   clean reboot (`TEST_RESULTS.md` sections 10.26-10.27).

   VM status (2026-12-21 later pass): `service.log` confirms both lines on the
   disposable VM (`TEST_RESULTS.md` section 10.16). Next later-pass status
   (2026-12-21): control-API `status` returned `driver_bridge_active: true`
   with driver 0.3.0/ABI 1/limits 64 and no `last_error`; after restarting
   `HyperDriveXService`, the DPAPI identity/fingerprint were unchanged and the
   bridge reopened the driver, with `service-error.log` absent
   (`TEST_RESULTS.md` section 10.17). Later-pass status (2026-12-21): after
   rerunning the installer's post-start ACL step, `icacls` confirmed
   `control.token` = Administrators/SYSTEM `(F)` + Users `(R)` and
   `identity.dpapi` = Administrators/SYSTEM `(F)` only, both without inherited
   ACEs (`vault.key.dpapi` absent; section 10.18). Later-pass status
   (2026-12-30): the steady-state bridge loop, `CONFIGURE_DEVICE`, SCSI disk
   appearance, GPT/NTFS mount, I/O/flush, and UNMAP/TRIM were captured with
   0.3.1 against the test-only simulator, including `Optimize-Volume -ReTrim`
   and post-trim I/O (`TEST_RESULTS.md` sections 10.26-10.27); hard power-cut,
   disconnect/cancel/saturation, and Driver Verifier remain pending.

   Before a phone is connected/configured, `GET_PENDING_REQUEST` is idle and no
   disk capacity is exposed. `TEST UNIT READY` fails with NOT READY / no medium
   until the first `CONFIGURE_DEVICE` succeeds.

4. Pair and connect from `hyperdrive-desktop` (Pair & Connect tab) or the
   control API. After a successful connect, the service configures the driver
   via `CONFIGURE_DEVICE` and logs:

   ```text
   configured driver: <capacity_blocks> blocks, read_only=<false|true>
   ```

   `CONFIGURE_DEVICE` issues `StorPortNotification(BusChangeDetected, ...)`, so
   the port driver re-reads INQUIRY, READ CAPACITY(10/16), and MODE SENSE.

5. Confirm the disk appears:

   ```powershell
   Get-PnpDevice | Where-Object InstanceId -like 'ROOT\HYPERDRIVEVMD*' | Format-List *
   Get-Disk | Format-List Number,FriendlyName,SerialNumber,Size,LogicalSectorSize,PartitionStyle,OperationalStatus,BusType
   ```

   Expected: one new disk, logical sector size 4096, capacity equal to the
   configured block count × 4096, serial returned by VPD page 0x80 (the
   configured serial, default `HDX-VMD-00000001`), status Online/Healthy.
   Record whether Windows labels the bus type Virtual/unknown; do not assume.

## 6. Functional test matrix

Capture `service.log`, `Get-Disk | fl *`, `Get-PnpDevice`, Event Viewer System
events, and command output for every test. Mark a test PASS only when every
pass condition below holds.

### T1 — Install / uninstall / reinstall

- Install as in section 5.
- Run `driver\uninstall-driver.ps1` (elevated).
- **Pass:** device instance is gone (`Get-PnpDevice` returns none), no
  `oemNN.inf`/published `HyperDriveVmd.inf` package remains in
  `pnputil /enum-drivers`, no BSOD, and a second install/reinstall succeeds.

### T2 — Partition, format, mount

```powershell
$disk = Get-Disk | Where-Object FriendlyName -like '*HyperDrive*'
$disk | Format-List *
Initialize-Disk -Number $disk.Number -PartitionStyle GPT
New-Partition -DiskNumber $disk.Number -UseMaximumSize -AssignDriveLetter |
    Format-Volume -FileSystem NTFS -NewFileSystemLabel "HDX Test" -Confirm:$false
Get-Volume | Where-Object FileSystemLabel -eq "HDX Test"
```

- **Pass:** `Initialize-Disk`, partition creation, and NTFS format complete
  without SCSI errors; volume mounts with a drive letter; `chkdsk /scan` on the
  drive reports no errors; repeat with MBR if time permits.
- Also verify `Get-Partition`/Disk Management show one 4 KiB-sector fixed disk.
- **Observed 2026-12-30 (disposable VM, test-signed `HyperDriveVmd` 0.3.1,
  test-only simulator): observed PASS for GPT.** Disk `2` (`HDX-a248446ec0a5`,
  10 GiB) had an MSR partition and NTFS `E:` (`HDXTest`); `chkdsk E: /scan`
  reported no problems (`256` file records, `11` data files, `0` bad sectors,
  `43.93 ms`) and `fsutil dirty query E:` returned `NOT Dirty`
  (`TEST_RESULTS.md` sections 10.26-10.27). MBR was not tested.

### T3 — Basic I/O integrity

```powershell
$drive = (Get-Volume | Where-Object FileSystemLabel -eq "HDX Test").DriveLetter
# Create, copy, and hash files spanning multiple 4 KiB blocks and > 1 MiB (queue depth 64, 256-block max per request)
$src = "$env:TEMP\hdx-src.bin"; $dst = "${drive}:\hdx-dst.bin"
[IO.File]::WriteAllBytes($src, (1..262144 | ForEach-Object { [byte]($_ % 251) }))
Copy-Item $src $dst
(Get-FileHash $src -Algorithm SHA256).Hash -eq (Get-FileHash $dst -Algorithm SHA256).Hash
```

Also exercise random 4 KiB-aligned and unaligned writes/reads (e.g. a loop of
`fsutil file createnew`/PowerShell `FileStream` writes at random offsets, and
copying a directory tree) and record file hashes before/after a service restart.

- **Pass:** hashes match; no I/O errors; no unexpected `driver ... failed`
  messages in `service.log`; writes are acknowledged only after the
  corresponding HDP write completes.
- **Observed 2026-12-30 (disposable VM, 0.3.1, test-only simulator): observed
  PASS for the hashed files exercised.** An existing 8 MiB `E:\hdx-test.bin`
  retained SHA-256 `9E67CA...68C9E62` across the clean reboot/driver
  replacement, a post-trim 4 MiB random write/flush/read matched SHA-256
  `3779D0...5744E5E`, and 16 concurrent 4 MiB files matched all hashes after
  `robocopy /MT:8` (`TEST_RESULTS.md` sections 10.26-10.27). Not an exhaustive
  unaligned/random-offset loop and not a benchmark.

### T4 — Flush and durability

- Write and hash a file, then run `Write-VolumeCache -DriveLetter $drive`
  (sends SYNCHRONIZE CACHE(10) → driver queues `HDX_OP_FLUSH` → service sends
  HDP FLUSH and completes the SRB only after the committed sequence returns).
- **Pass (flush):** `Write-VolumeCache` succeeds, and `service.log`/phone
  counters show the flush committed.
- **Observed 2026-12-30 (flush):** `Write-VolumeCache -DriveLetter E` succeeded
  (`ms=1211`), and the post-trim write/flush/read hash matched with bridge
  `failed_requests=0` (`TEST_RESULTS.md` section 10.27). **Hard power-cut and
  repeat-without-flush tests remain pending**; only a clean reboot was tested.
- **Power-cut test (disposable VM snapshot):** after a successful flush,
  hard-power-off the VM (not a clean shutdown), restart, reconnect the phone
  from the desktop app, mount the volume, and verify the previously written
  file hash is intact and `chkdsk /scan` is clean.
- **Repeat without flush:** write a file, wait for copy completion, then
  hard-power-off. Record whether the file survived. This documents the
  backend/acknowledgement behaviour; do not treat unflushed data as guaranteed.
- **Known design note to verify:** `SRB_FUNCTION_FLUSH`/`SRB_FUNCTION_SHUTDOWN`
  complete immediately in `HdxHwStartIo` without queuing a backend flush;
  volume-level `SYNCHRONIZE CACHE` is the flushed path. Verify clean shutdown
  still persists all data that Windows considered flushed.

### T5 — UNMAP / TRIM

```powershell
Optimize-Volume -DriveLetter $drive -ReTrim -Verbose
```

- **Pass:** command succeeds; HDP `UNMAP` is delivered via the driver's queued
  `HDX_OP_UNMAP`; allocated blocks reported by the service/phone decrease while
  unrelated files retain matching hashes; no corruption.
- If Windows does not issue UNMAP for the volume, record that observation; do
  not claim TRIM coverage.
- **Observed 2026-12-30 (disposable VM, 0.3.1, test-only simulator): PASS.**
  With 0.3.0, `Optimize-Volume -ReTrim` failed (`StorageWMI 43022`) because VPD
  page `0xB2` / LBPME+LBPRZ were missing; `10749dd` added them in 0.3.1. On
  0.3.1, ReTrim completed 100% (`Backed allocations = 10`, `Allocations
  trimmed = 8`, `Total space trimmed = 7.96 GB`), bridge completed requests
  rose `89 -> 1190` with `failed_requests=0`, the existing file hash was
  unchanged, and after simulator restart/reconnect backend `allocated` fell
  `17968 -> 9777` blocks with `trim_allowed=true`
  (`TEST_RESULTS.md` section 10.27). Scope: test-signing disposable VM and
  test-only simulator only.

### T6 — Out-of-range and invalid requests

- Read/write beyond the end of the disk through a raw handle on the
  `HyperDriveVmd` disk only: use `fsutil`/PowerShell `FileStream` against
  `\\.\PhysicalDrive<N>` where `<N>` is confirmed via `Get-Disk` to be the
  HyperDrive disk.
- **Pass:** Windows returns an I/O error (driver maps `HDX_STATUS_OUT_OF_RANGE`
  to CHECK CONDITION / ILLEGAL REQUEST / ASC 0x21), the system remains stable,
  and adjacent data is unchanged.

### T7 — Disconnect / timeout behaviour

- With the volume mounted, disable the phone's transport (stop the Android
  service, block the port, or turn off Wi-Fi on the phone) while issuing I/O
  (e.g. `Get-Content`/`Copy-Item` in a loop).
- **Pass:** pending I/O completes with an error within a bounded time
  (HDP timeout → SCSI ABORTED COMMAND / timeout; disconnected → NOT READY / no
  medium), no BSOD, no permanently hung process, `service.log` records the
  mapped failure. On reconnect, verify whether I/O resumes or the volume needs
  re-mounting; record the observed NTFS behaviour.
- While disconnected, confirm the desktop still shows the last bridge state and
  the service remains responsive on the control API.

### T8 — Reset, abort, service stop, and restart

- Start a large write while the phone is paused/unreachable so a request stays
  pending, then:
  - stop the HyperDriveX service (`Stop-Service HyperDriveXService`), and start
    it again;
  - disable/re-enable the adapter (`Disable-PnpDevice -InstanceId
    'ROOT\HYPERDRIVEVMD\0000' -Confirm:$false`, then `Enable-PnpDevice ...`);
  - run `pnputil /restart-device "ROOT\HYPERDRIVEVMD\0000"` (if supported in
    the VM).
- **Pass:** the pending SRB is completed once (aborted / bus reset / no device),
  the service logs reopening the driver, no double completion, no BSOD, no
  verifier violation; after reconnect the disk works again.

### T9 — Suspend/resume and surprise removal

- Put the VM to sleep (S3 if available) and resume; optionally pause the VM.
- Remove the device while idle (`pnputil /remove-device ROOT\HYPERDRIVEVMD\0000`)
  and reinstall.
- **Pass:** no BSOD or stale request; adapter/driver reinitializes cleanly after
  reinstall; service either reopens the device or keeps logging "unavailable"
  until the device returns.

### T10 — Driver Verifier

Enable standard + low-resource simulation before the functional tests:

```powershell
verifier /standard /driver HyperDriveVmd.sys
# For low-resource simulation, choose "Create custom settings" in verifier.exe
# and enable at least random failures / low resources for HyperDriveVmd.sys,
# or manage via the Driver Verifier GUI; reboot when prompted.
```

Run T2–T9 with Verifier active. Afterwards:

```powershell
verifier /querysettings
verifier /reset
```

- **Pass:** no bugcheck, no `Driver Verifier` event-log entries, no leaks or
  pool corruption. Record `verifier /query` output before resetting.

### T11 — Packaging / uninstall cleanup

- `installer\uninstall-service.ps1` stops and deletes `HyperDriveXService` and
  optionally removes ProgramData with `-PurgeData`.
- `driver\uninstall-driver.ps1` removes the device and staged package.
- **Pass:** no leftover `HyperDriveXService` service, no `ROOT\HYPERDRIVEVMD`
  device, no `HyperDriveVmd.inf` package in the driver store. Reinstall from a
  clean snapshot succeeds.

### T12 — Multi-queue concurrency and saturation (driver 0.3.1)

- Confirm `GET_VERSION` reports driver 0.3.1, `max_inflight = 64`, and
  `capabilities = 0xF` (`MULTI_QUEUE` set); `QUERY_DEVICE_STATE` reports
  `queue_depth = 64` and `in_flight` tracking non-zero values under load
  (e.g. expose through service diagnostics/logging while a large copy runs).
- Drive sustained parallel I/O (e.g. `robocopy /MT:16` plus a background
  `Copy-Item` loop, or a small signed test that issues overlapped reads/writes
  to `\\.\PhysicalDrive<N>` of the HyperDrive disk) while watching Windows
  Task Manager disk queue length for the virtual disk and `service.log`.
- **Pass:** more than one request is observed in flight; data hashes are intact
  for every concurrent stream; no `SRB_STATUS_BUSY` storms (queue depth 64
  should absorb normal Windows concurrency; isolated BUSY with retry is
  acceptable if logged and Windows retries successfully); no hangs, double
  completions, or bugchecks.
- **Cancel/abort under load:** cancel a large copy mid-flight, and separately
  perform `Disable-PnpDevice`/`pnputil /restart-device` while I/O is in flight.
  **Pass:** every pending SRB completes exactly once (aborted / bus reset),
  stale completions from the service are acknowledged without touching the
  disk, the queue drains (`in_flight` returns to 0), and I/O works after
  re-enable.
- **Observed 2026-12-30: PARTIAL.** Driver 0.3.1 reported `max_inflight = 64`
  and capabilities `0xF`; a 16-file `robocopy /MT:8` copy (16 x 4 MiB) matched
  all SHA-256 hashes, and the volume/disk remained `Healthy`/`Online`
  (`TEST_RESULTS.md` section 10.27). Bridge counters after the stress run were
  not captured, peak `in_flight`/queue saturation and `BUSY` storms were not
  measured, and cancel/abort/reset under load were not executed. T12 remains
  open until those are captured.

## 7. Evidence to record

Add a dated section to `docs/TEST_RESULTS.md` with:

- VM build, WDK/SDK/VS versions, `dumpbin /imports` summary.
- Build log tail and SHA-256 of `.sys`, `.inf`, `.cat`.
- `pnputil /enum-drivers` before/after install/uninstall.
- `Get-PnpDevice`, `Get-Disk | fl *` output before/after configure.
- `service.log` excerpts showing `opened driver ROOT\HYPERDRIVEVMD`,
  `configured driver`, any `driver completion failed`/`request fetch failed`
  warnings, and reconnect behaviour.
- File hashes for T3/T4, volume/TRIM observations for T5, error outputs for
  T6/T7, Verifier settings and event-log results for T10.
- Explicit PASS/FAIL/observed-behaviour per test, including anything that had to
  be skipped.

## 8. Exit criteria

The driver may move from **UNVERIFIED** to **TESTED (test-signed VM)** only
when T1–T12 pass on the disposable VM (or deviations are explicitly documented).
Production distribution additionally requires Microsoft-signed package
submission (attestation or HLK/WHQL) and broader Windows build coverage; none of
that has been attempted here.

Later-pass status (2026-12-30): T2, T3 (files exercised), T4 flush, and T5 have
passing disposable-VM evidence and T12 is partial, all with test-signed 0.3.1
and the test-only simulator backend (`TEST_RESULTS.md` sections 10.26-10.27).
T1, T6-T11, the hard-power-cut/unflushed parts of T4, and the remainder of T12
(saturation, in-flight observation, cancel/abort/reset under load) are still
pending, so the full exit criterion is **not yet met** and production
signing/attestation/HLK has not been attempted.
