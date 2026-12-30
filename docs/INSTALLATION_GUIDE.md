# HyperDrive X — Installation and Build Guide

Status (2026-12-20): the Rust workspace, `hyperdrive-service.exe`, and
`hyperdrive-desktop.exe` build and pass tests/smoke checks on this Windows host.
Windows installers and the `HyperDriveVmd` Storport driver package exist as
scripts/source but have **not been executed end-to-end** (no admin rights, no
WDK kernel headers, no disposable Windows 11 VM here). The driver is unverified
and must only be installed in a disposable test VM. Android APK builds were done
earlier on Linux; the user reports building the latest APK in GitHub Codespaces
and running it on a phone (raw build log not supplied here) and the build is not
reproduced on this host. An optional **loopback iSCSI target** lets the service
export the paired phone's disk to Windows' in-box iSCSI Initiator without
installing a kernel driver, test-signing, or changing Secure Boot. Locally it
is tested only against in-house loopback initiators. In a user-reported field
run on 2026-12-19 (console-mode service, ADB forwarding to `127.0.0.1:41443`),
`service.log` + diagnostics showed the real Windows initiator logging in/out
(one active 1 GiB session, 41,326 SCSI commands, reads/writes/2 flushes, zero
protocol errors) and the user reports Disk Management/GPT/NTFS plus installing
and launching Counter-Strike 1.6 from the disk. Raw Disk Management/NTFS
output, TRIM (`unmaps=0`), reconnect, read-only, SCM install, Wi-Fi/tethering,
and benchmarks remain unverified (see [ISCSI_TARGET.md](ISCSI_TARGET.md)).

Later-pass note (2026-12-21): on the disposable Azure-hosted Windows 11 test
VM with test signing enabled and Secure Boot disabled, the WDK driver build,
test-only catalog signing, and test-signed install succeeded: the driver is
installed and started as `ROOT\HYPERDRIVEVMD\0000` (`Status: OK`,
`Problem: CM_PROB_NONE`; `pnputil` `Status: Started`, `Driver Name: oem12.inf`).
This remains test-only, non-production signing; SCM `HyperDriveXService`
installation, driver-bridge/SCSI runtime, Driver Verifier, uninstall/reinstall,
Android build/device tests, and benchmarks remain unverified
(`TEST_RESULTS.md` section 10.14).

Second later-pass note (2026-12-21): `installer\install-service.ps1
-DriverBridge` ran elevated on the same VM, configured `config.json`/ACL, and
registered `HyperDriveXService` as LocalSystem auto-start, but the first
`Start-Service` failed (1066/1, event 7024) before runtime init because the CLI
parser rejected the SCM-supplied service-name `argv[0]`. The parser fix and
new `service-error.log`/Event Log diagnostics are recorded in `TEST_RESULTS.md`
section 10.15 and await VM re-verification.

Third later-pass note (2026-12-21): after pulling `b9d8b84` and rebuilding on
the disposable VM, `installer\install-service.ps1 -DriverBridge` succeeded
end-to-end: `HyperDriveXService` is `Running`/`Automatic` as LocalSystem, and
`service.log` records runtime init, a new DPAPI identity, control API
`127.0.0.1:47610`, `driver bridge loop starting`, and `opened driver
ROOT\HYPERDRIVEVMD` (ABI v1, driver 0.3.0, max 256 blocks, 64 in flight,
capabilities `0xF`; `TEST_RESULTS.md` section 10.16). This is still
disposable-VM test-only driver signing; control-API status/bridge counters,
restart/DPAPI persistence, SCSI/disk I/O, Driver Verifier, and uninstall/
reinstall remain unverified.

Fourth later-pass note (2026-12-21): using the nested request envelope
`{"id":1,"command":{"command":"status"}}`, the VM control API returned the
LocalSystem identity `9cbdca2a93a71cafa011079dd88db167` (fingerprint
`6ebf82bb...`), `driver_bridge_active: true`, driver 0.3.0, ABI 1,
max_inflight/queue_depth 64, and no `last_error`; after
`Restart-Service HyperDriveXService` the identity/fingerprint stayed unchanged,
no new DPAPI identity line was logged, and the bridge reopened
`ROOT\HYPERDRIVEVMD` (`TEST_RESULTS.md` section 10.17). Effective ACLs showed
`control.token` and `identity.dpapi` inherited `Users:(I)(RX)` on first start;
`install-service.ps1` now re-applies explicit post-start ACLs (Users `R` on
token; SYSTEM/Administrators only on identity/vault key). Fifth later-pass note
(2026-12-21): after rerunning the installer on the VM, `HyperDriveXService`
stayed `Running`/`Automatic` and `icacls` confirmed `control.token` =
Administrators/SYSTEM `(F)` + Users `(R)` and `identity.dpapi` =
Administrators/SYSTEM `(F)` only, both without inherited ACEs
(`vault.key.dpapi` absent, branch unverified; `TEST_RESULTS.md` section 10.18).
Steady-state driver polling with a phone, `CONFIGURE_DEVICE`, SCSI/disk
appearance/I/O/flush/UNMAP, Driver Verifier, and uninstall/reinstall remain
unverified.

Sixth later-pass note (2026-12-21): on the disposable VM the deployed `glow`
desktop app exited before opening a window with `Error:
OpenGL(PainterError("egui_glow requires opengl 2.0+. "))` because the
Hyper-V/RDP display adapters expose only OpenGL 1.1. Locally the desktop crate
was switched to `eframe`'s `wgpu` feature restricted to DirectX 12 (WARP
fallback) on Windows; the local release build (14,295,552 bytes, SHA-256
`B48EB22B9B5670CA0EB7F582D22039045126301C6FBC0A8E8798BE228E4E9721`) passes
fmt/clippy/11 desktop + 367 workspace tests and a local normal window
launch/close smoke. Rebuilding/redeploying/launching the wgpu build on the VM,
then phone pairing/`CONFIGURE_DEVICE`, SCSI/I/O/flush/UNMAP, Driver Verifier,
and uninstall/reinstall remain pending (`TEST_RESULTS.md` section 10.19).

Seventh later-pass note (2026-12-21): the operator reported VM phone pairing
failing with `Pair failed: pairing error: pairing exchange: transport I/O
error: peer closed connection without sending TLS close_notify: ...
(pairing_failed)`. Android routed already-pinned client certificates straight
to an HDP session even while a pairing offer was active, so a previously paired
Windows identity's `HDXP` pairing request was rejected as a bad `HDPX` frame
and the socket closed without a response. The transport now inspects and
replays the first four decrypted bytes while an offer is active (`HDXP` to
pairing, other prefixes to HDP); local workspace tests are **375 passed**
(`android/transport` 15: unit 3 + loopback 12). The phone APK/native library
must be rebuilt and reinstalled with this fix (not built on this host). For
retries/diagnostics from the phone and VM, see `TEST_RESULTS.md` section 10.20:
record the phone's `Paired computers (N)` count, exact `Advertised phone
address` / `Listening on port`, `Test-NetConnection <phone-ip> -Port <port>`
from the VM, `Get-Content C:\ProgramData\HyperDriveX\service.log -Tail 30`, and
`Get-Content C:\ProgramData\HyperDriveX\paired_servers.json`. A Tailscale
`100.x.y.z` address must be typed manually in `Advertised phone address`. If
the desktop still claims the phone while offering a new code, use the desktop
`Paired phones` row actions (`Connect` or `Forget phone`) or the phone's
`Forget paired computers...` -> `Forget all` before trying a fresh code. VM
pairing/connect/`CONFIGURE_DEVICE`/SCSI evidence remains pending.

Eighth later-pass note (2026-12-22): added a **test-only** host-side virtual
phone simulator (`tools/virtual-phone`, `hyperdrive-virtual-phone`) plus
`scripts/virtual-phone.ps1` for local pairing/connect/remote-I/O tests without
an Android phone or emulator. It reuses the real Android transport/server/
storage crates over a persistent data directory and supports same-machine
control-API auto-pair (`--service-data-dir`/`--control-token-file`) or manual
`HDX1:` pairing via the desktop `Pair & Connect` page (`-ManualPair`, with
`-AdvertiseHost` for a reachable address), plus `--verify-io` (FUA write,
flush, readback, UNMAP) and `-RunSeconds`/stdin stop. Local fmt/clippy/workspace
tests pass (**383 passed**; 8 simulator tests) and local loopback release
smokes verified auto-pair/connect, verification, restart persistence, and the
wrapper's relative-path/manual/exit-code handling
(`TEST_RESULTS.md` section 10.21). The simulator's `identity.bundle` and
`volume.key` are plain files, not Android Keystore/DPAPI custody, so it is for
disposable local tests only and does not replace real-phone/APK/Keystore
verification. VM pairing/connect/`CONFIGURE_DEVICE`/SCSI evidence, Driver
Verifier, real Android device/Keystore tests, benchmarks, and production
signing remain pending.

Ninth later-pass note (2026-12-22): on the disposable Windows 11 test VM,
`HyperDriveXService` was already `Running`/`Automatic` and listening on
`127.0.0.1:47610` (PID `3412`). `.\scripts\virtual-phone.ps1 -VerifyIo
-RunSeconds 15` built the test-only simulator release binary and auto-paired/
connected to the installed service (`ACTIVE`, session `4077812123131524211`,
remote disk `2621440` blocks of `4096` bytes, max request `256`, read-write +
TRIM), saving the service's paired-client fingerprint `6ebf82bb...`; FUA
write + flush + readback at LBA `2621439` and UNMAP-to-zero readback passed
(`TEST_RESULTS.md` section 10.22). This is same-VM loopback control-API/
simulator evidence only, not desktop-UI/cross-machine pairing, a real
phone/APK/Keystore, or driver-bridge/SCSI/disk/NTFS/I/O/Driver Verifier
evidence; the installed service binary was not confirmed rebuilt from
`82caf31` in this run, and the remaining pending items stay pending.

Tenth later-pass note (2026-12-30, disposable Windows 11 VM only): using the
**test-only** `hyperdrive-virtual-phone` simulator as the phone backend (plain
files for identity/volume key, not Android Keystore/APK), the real installed
`HyperDriveVmd` path was exercised end-to-end. `HyperDriveVmd` 0.3.0 failed
real TRIM with `StorageWMI 43022`; commit `10749dd` added SCSI VPD page `0xB2`
and `READ CAPACITY(16)` LBPME/LBPRZ and bumped the driver/ABI/INF to **0.3.1**.
Targeted local tests after the fix passed (`cargo test -p
hyperdrive-windows-abi --offline` 8/8; `cargo test -p hyperdrive-service
--test runtime --offline` 12/12; last full workspace run **415 passed**). The
WDK `10.0.26100.0` Release|x64 build was clean; the package was **test-signed
only** (disposable certificate thumbprint
`76DF2EA267FA305341397C93C45F47F2EB91272D`, not production signing).
`pnputil /add-driver /install` timed out (`481`); after a clean reboot PnP
loaded driver `0.3.1.0` as `ROOT\HYPERDRIVEVMD\0000` via `oem14.inf`
(`Status=OK`, `ProblemCode=0`; old `oem12.inf` remains staged). The LocalSystem
service opened driver 0.3.1, configured 2,621,440 blocks read-write, and served
a 10 GiB GPT disk (`HDX-a248446ec0a5`) with NTFS `E:` (`HDXTest`); an existing
8 MiB file hash survived the clean reboot/driver replacement.
`Optimize-Volume -ReTrim` completed 100% (`Allocations trimmed = 8`, `Total
space trimmed = 7.96 GB`), bridge requests completed with `failed_requests=0`,
and backend allocation fell `17968 -> 9777` blocks after simulator restart/
reconnect (`trim_allowed=true`). Post-trim 4 MiB write/flush/read matched its
SHA-256, `chkdsk E: /scan` was clean, and a 16-file `robocopy /MT:8` copy
matched all hashes (`TEST_RESULTS.md` sections 10.26-10.27; those operation
timings are not benchmarks). On the same VM, the server-built desktop (eight
sections, 30 desktop tests; service SHA-256 `7DF4E10D...FBE09`, desktop
`FD8AEE47...EE8F9C`) showed the LocalSystem service's positive ETW FPS
monitor path (`RUNNING`, `msedge.exe 32.17 FPS`, `dwm.exe 26.45 FPS`), with
positive presents for four processes, `malformed=0`, clean stop/no leaked
session, no auto-start after service restart, and Start/Stop/tab-leave
reaching `running=False`/`etw=ABSENT` (`TEST_RESULTS.md` section 10.25). Still
unverified/pending: full `install.ps1` elevated end-to-end, uninstall/
reinstall cleanup (old `oem12.inf` remains), Driver Verifier, hard power-cut
durability (clean reboot only), mid-I/O disconnect/cancel/saturation, real
phone/APK/Keystore/JNI, production signing/attestation/HLK, broader Windows
builds, real Microsoft iSCSI Initiator raw evidence/benchmarks, any storage/
transport benchmark, GitHub-hosted CI runs, real-game FPS/CPU/memory
measurements, and independent security review.

Date: 2026-12-20

## 1. What exists

```text
windows/iscsi/                in-house loopback iSCSI target crate (hyperdrive-iscsi)
windows/service/              HyperDriveXService runtime + hyperdrive-service.exe
windows/desktop/              HyperDrive Desktop egui app + hyperdrive-desktop.exe
driver/                       HyperDriveVmd Storport miniport source, INF, WDK project, scripts, VM plan
installer/                    install/uninstall scripts + quarantine of a foreign script
install.ps1                   elevated one-shot Windows installer (service + desktop + optional driver)
install.sh                    safe POSIX developer helper (fmt/clippy/test/build only)
protocol/hdp/                 Rust HDP crate, session engines, vectors, fuzz crate
android/                      storage engine (v1/v2), server host, TLS transport, JNI, Compose app
shared/                       secure-transport, hdp-io, control-api, windows-abi
windows/                      translator, connection, transport, bridge, cache, encryption, dpapi, iscsi, service, desktop
tools/virtual-phone/          test-only file-backed virtual phone simulator (hyperdrive-virtual-phone)
scripts/virtual-phone.ps1     wrapper that builds/runs the test-only virtual phone
docs/                         architecture, protocol, format, security, status, tests, audit, iSCSI
```

Prerequisites:

- **Windows build (verified here):** Rust stable (tested with 1.97.1) with the
  MSVC toolchain; PowerShell 5.1 for scripts. No admin rights are needed to
  build/test/smoke the service and desktop app.
- **Windows service/driver install:** elevated PowerShell on Windows 10/11.
- **Driver build:** disposable Windows 11 x64 VM with VS 2022 "Desktop
  development with C++", matching Windows SDK + WDK (kernel-mode headers,
  `storport.lib`, Inf2Cat), and test-signing enabled for the VM only.
- **Android build (not verified here):** Java 17+, Android SDK platform 36 /
  NDK 27.2.12479018, `cargo-ndk`, Rust Android targets (details in
  `android/README.md`); the checked-in Gradle wrapper downloads Gradle 9.8.2.
  Standalone `protocol/jvm-conformance` passed locally with OpenJDK 17.0.19 via
  the wrapper (28 vectors); this host has no Android SDK/NDK or Android app
  Gradle build. A CI workflow (`.github/workflows/ci.yml`, added 2026-12-20)
  defines the JVM/Android jobs but has not run on GitHub-hosted runners yet.

## 2. Build and test on Windows (verified on this host)

From the repository root in PowerShell:

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --workspace --release
```

Expected as of 2026-12-20: 367 tests pass, 0 failures; release binaries at
`target\release\hyperdrive-service.exe` and
`target\release\hyperdrive-desktop.exe`. See `TEST_RESULTS.md` for the full
breakdown and evidence. Later-pass 2026-12-30: the last full
`cargo test --workspace` run was **415 passed, 0 failed, 0 ignored** (desktop
30); after the 0.3.1 VPD/version change, targeted tests passed
(`cargo test -p hyperdrive-windows-abi --offline` 8/8;
`cargo test -p hyperdrive-service --test runtime --offline` 12/12) and the
full workspace suite was not rerun after that change.

Run the service without installing it (foreground, throwaway data directory):

```powershell
$dir = Join-Path $env:TEMP ("hdx-dev-" + [guid]::NewGuid().ToString("N").Substring(0,8))
.\target\release\hyperdrive-service.exe --console --data-dir $dir --bind-addr 127.0.0.1:47610
```

Type `stop` + Enter or press Ctrl+C to exit. Optional kernel bridge loop (logs
an error and retries when `HyperDriveVmd` is not installed):

```powershell
.\target\release\hyperdrive-service.exe --console --data-dir $dir --driver-bridge
```

Optional loopback iSCSI target for this run (in-memory override, not written to
`config.json`; `127.0.0.1:0` picks an ephemeral port):

```powershell
.\target\release\hyperdrive-service.exe --console --data-dir $dir --iscsi --iscsi-bind 127.0.0.1:0
```

Launch the desktop app (it connects to `127.0.0.1:47610` using the token in the
data directory):

```powershell
.\target\release\hyperdrive-desktop.exe
```

Note (2026-12-21): the desktop app now uses `eframe`'s `wgpu` renderer with
the Windows backend restricted to DirectX 12 (WARP fallback), replacing `glow`
after the RDP/Hyper-V VM's OpenGL 1.1 adapters failed `egui_glow`'s OpenGL
2.0+ requirement. If you have an older `glow` binary, rebuild with
`cargo build --release -p hyperdrive-desktop` and run
`installer\deploy-desktop.ps1` elevated.

Service CLI flags: `--console`, `--data-dir <PATH>`, `--bind-addr <ADDR>`
(loopback only), `--driver-bridge`, `--iscsi`, `--iscsi-bind <ADDR>` (loopback
only; for this run only), `--run-seconds <N>`, `--version`, `--help`.
Environment override: `HYPERDRIVEX_DATA_DIR`.

Data directory (default `%ProgramData%\HyperDriveX`):

```text
config.json           bind_addr, vault_name, client_device_name, client_name, driver_bridge, gaming_mode,
                      iscsi_enabled, iscsi_bind_addr, iscsi_target_name, iscsi_read_only
identity.dpapi        service identity, current-user DPAPI-protected
control.token         64 hex characters for the loopback control API
paired_servers.json   paired phone records
vault\vault.hdx       format-v2 encrypted local vault
vault\vault.meta.json vault metadata (name, key mode, geometry)
vault\vault.key.dpapi DPAPI-wrapped vault key (only for DPAPI-mode vaults)
service.log           local log
service-error.log     service startup/runtime failure diagnostics (when created)
```

The control API is newline-delimited JSON over loopback TCP after a bearer-token
handshake (`control.token`); each request is `{"id":<n>,"command":{...}}` with
the internally tagged command nested inside (for example
`{"id":1,"command":{"command":"status"}}`). Commands cover
ping/status/logs, pairing, remote disk I/O, vault management, `set_gaming_mode`,
and `set_iscsi`. The desktop app (eight sections: Dashboard, Pair & Connect,
Remote Disk, Encrypted Vault, Phone Resources, Game Optimizer, **iSCSI
Target**, and Logs; originally seven before Phone Resources and Game Optimizer
were added on 2026-12-30) is the intended client.
The server itself rejects non-loopback bind addresses before binding, caps
concurrent connections/threads (default 16; saturated clients receive a busy
`AuthResponse` and close), and rate-limits invalid tokens per peer/global
(defaults 5 per peer and 32 global per 60 s, 64 tracked peers); valid tokens are
always accepted and no per-user authorization exists yet.
`StatusReport.iscsi` carries the iSCSI target state, listen address, metrics,
and last error. The iSCSI config fields default to `iscsi_enabled=false`,
`iscsi_bind_addr="127.0.0.1:3260"`,
`iscsi_target_name="iqn.2026-01.local.hyperdrive:disk0"`, and
`iscsi_read_only=false`; older `config.json` files without them load unchanged.

### 2.1 Test-only virtual phone simulator (local development/tests only)

To test pairing/connection/remote I/O without an Android phone, start the
service and run the host-side simulator in another PowerShell. It stores a real
journaled v1/v2 block store, TLS identity, volume key, paired-client
fingerprints, and active pairing offer as files in its data directory (default
`%LOCALAPPDATA%\HyperDriveX-VirtualPhone`). **Those identity/key files are plain
files, not Android Keystore or Windows DPAPI protected; use disposable test
directories only and never put real data there.**

Same-machine auto-pair through the loopback control API (requires a readable
`control.token` in `-ServiceDataDir` or `-ControlTokenFile`):

```powershell
$dir = Join-Path $env:TEMP ("hdx-dev-" + [guid]::NewGuid().ToString("N").Substring(0,8))
.\target\release\hyperdrive-service.exe --console --data-dir $dir --bind-addr 127.0.0.1:47610
# In a second PowerShell:
.\scripts\virtual-phone.ps1 -ServiceDataDir $dir -ControlAddr 127.0.0.1:47610 -VerifyIo -RunSeconds 15
```

If the installed `HyperDriveXService` is already running on `127.0.0.1:47610`,
do not start a second service on that port: use the running service (its
`control.token` is in `%ProgramData%\HyperDriveX`) or start a console service on
another free control port with a fresh data directory and matching
`-ControlAddr`.

Manual/cross-machine pairing (for example from the desktop app on the
disposable test VM to a simulator on another host): pass `-ManualPair` and an
address reachable by the desktop, paste the printed `HDX1:...` code into the
desktop app's `Pair & Connect` -> `Pair a phone` -> `Pair phone`, then click
`Connect`. The code is one-time and refreshes automatically before expiry; the
active code is also saved in `pairing_offer.txt`.

```powershell
.\scripts\virtual-phone.ps1 -ManualPair -AdvertiseHost 100.64.1.20 -VerifyIo
```

`-VerifyIo` (CLI `--verify-io`) writes a deterministic pattern to the last LBA
with FUA, flushes, reads it back, UNMAPs it, and checks the readback is zero; it
requires read-write policy with TRIM enabled (rejects `-ReadOnly`/`-NoTrim` with
exit 2). Type `stop`/`quit`/`exit` on stdin or use `-RunSeconds` to stop. Other
wrapper flags mirror `hyperdrive-virtual-phone.exe --help` (`-CapacityMiB`,
`-JournalBytes`, `-CheckpointBytes`, `-Plaintext`, `-ReadOnly`, `-NoTrim`,
`-DeviceName`, `-PairName`, `-BindAddr`, `-Port`, `-ControlTokenFile`,
`-AutoPairWaitSecs`). Local loopback smoke evidence is in `TEST_RESULTS.md`
section 10.21, and same-VM auto-pair/connect plus `--verify-io` against the
installed service is in section 10.22; neither replaces real-phone/APK/Keystore
or driver/SCSI testing.

## 3. Windows installation (elevated; child scripts run on the disposable VM; full `install.ps1` unverified end-to-end)

Build the release binaries first. Then from an **elevated** PowerShell in the
repository root:

```powershell
.\install.ps1                      # service + desktop (no kernel driver)
.\install.ps1 -SkipDesktop         # service only
.\install.ps1 -DesktopShortcut     # also create a Public Desktop shortcut
.\install.ps1 -WithDriver          # also process the driver INF and enable driver bridge
```

`install.ps1` parameters: `-InstallDir` (default `%ProgramFiles%\HyperDriveX`),
`-DataDir` (default `%ProgramData%\HyperDriveX`), `-ServiceExe`, `-DesktopExe`,
`-SkipDesktop`, `-WithDriver`, `-DriverInfPath`, `-DriverBridge`,
`-DisableDriverBridge`, `-SkipStart`, `-DesktopShortcut`.

What `install.ps1` does (each step is a child script run with `powershell.exe
-File` and checked for exit code):

1. **`installer\install-service.ps1`** — validates `hyperdrive-service.exe
   --version`, copies it to `<InstallDir>\hyperdrive-service.exe`, prepares the
   data directory and ACLs (`icacls /inheritance:r`, SYSTEM/Administrators full
   control, local `Users` read/execute on the directory; `config.json` RX and
   `control.token` R for `Users` so the desktop app can connect; after the
   service starts, explicit ACLs are re-applied to service-created
   `control.token` (`Users:R`), `identity.dpapi`, and `vault.key.dpapi`
   (`SYSTEM`/`Administrators` full control only)), optionally
   sets `driver_bridge` in `config.json` (`-DriverBridge` /
   `-DisableDriverBridge`), creates/reconfigures the auto-start service
   `HyperDriveXService` as LocalSystem with `binPath = "\"<exe>\""[ --data-dir
   "<DataDir>"]` (no bridge flag in binPath), configures failure actions
   `restart/5000/restart/10000/restart/30000` with reset `86400`, starts the
   service, and checks that it is running and serving `control.token`.
   Binding is loopback-only (`127.0.0.1:47610` by default).
2. **`installer\deploy-desktop.ps1`** (unless `-SkipDesktop`) — copies
   `hyperdrive-desktop.exe` to `<InstallDir>` and creates a Public Start Menu
   shortcut `HyperDrive X.lnk` (plus a Public Desktop shortcut with
   `-DesktopShortcut`; `-NoShortcut` skips shortcuts).
3. **`driver\install-driver.ps1`** (only with `-WithDriver`) — uses the newest
   complete package (`HyperDriveVmd.inf` with sibling `.sys` and `.cat` under
   `artifacts\driver\*\*\HyperDriveVmd\`) unless `-DriverInfPath` is given.
   See section 4: a WDK-built, signed (test-signed in a disposable VM)
   package must exist first. `-WithDriver` also enables the service driver
   bridge unless `-DisableDriverBridge` is passed.

Notes and cautions:

- The data directory ACL makes `control.token` readable by any local user so the
  desktop app can connect. That is convenient for a single-user machine but
  means any local user can command the service; see `SECURITY_MODEL.md` and
  `KNOWN_LIMITATIONS.md`.
- The scripts were only syntax-checked and non-admin guard-checked on this host.
  (2026-12-21 later pass: `driver\install-driver.ps1` ran elevated on the
  disposable VM and installed the test-signed driver;
  `installer\install-service.ps1 -DriverBridge` registered
  `HyperDriveXService` as LocalSystem, but first start failed on the SCM
  `argv[0]` parser bug fixed locally and pending VM re-verification. Full
  `install.ps1` elevated end-to-end is still unverified; `TEST_RESULTS.md`
  sections 10.14-10.15.) Later-pass update (2026-12-21): after `b9d8b84`,
  `installer\install-service.ps1 -DriverBridge` started
  `HyperDriveXService` as LocalSystem on the VM (`Running`/`Automatic`) and
  `service.log` shows the bridge opening `ROOT\HYPERDRIVEVMD`/`GET_VERSION`
  (`TEST_RESULTS.md` section 10.16). Full `install.ps1`, control-API status,
  restart/DPAPI persistence, SCSI/I/O, Driver Verifier, and uninstall/reinstall
  remain unverified. Fourth later-pass update (2026-12-21): control-API
  `status` succeeded through the nested envelope and a service restart kept the
  same LocalSystem DPAPI identity/fingerprint while reopening the driver
  (`TEST_RESULTS.md` section 10.17). Observed ACLs showed fresh `control.token`
  and `identity.dpapi` inherited `Users:(I)(RX)`; `install-service.ps1` now
  re-applies explicit post-start ACLs, which a VM rerun verified:
  `control.token` = Administrators/SYSTEM `(F)` + Users `(R)` and
  `identity.dpapi` = Administrators/SYSTEM `(F)` only, both without inherited
  ACEs (`vault.key.dpapi` absent, branch unverified; section 10.18). Steady-state
  phone-driven SCSI/I/O, Driver Verifier, full `install.ps1`, and
  uninstall/reinstall remain unverified. Later-pass update (2026-12-21): the
  deployed `glow` desktop app failed to open on the VM
  (`egui_glow requires opengl 2.0+.`, RDP/Hyper-V adapters expose OpenGL 1.1);
  the local `wgpu`/DirectX 12 fix passes build/tests/window smoke, and VM
  redeploy/launch is pending (`TEST_RESULTS.md` section 10.19).
- 2026-12-30 later pass (disposable VM): the server-built `wgpu` desktop
  launched on the VM and displayed live ETW FPS readings with verified
  Start/Stop/tab-leave cleanup (`TEST_RESULTS.md` section 10.25); `install.ps1`
  itself was still not run end-to-end. The test-signed driver 0.3.1 package
  built cleanly with WDK `10.0.26100.0`; `pnputil /add-driver /install` timed
  out (`481`), and after a clean reboot PnP loaded 0.3.1.0 as
  `ROOT\HYPERDRIVEVMD\0000` via `oem14.inf` (`Status=OK`, `ProblemCode=0`; old
  `oem12.inf` remains staged), then served a real GPT/NTFS disk with working
  TRIM/UNMAP and post-trim I/O against the test-only simulator
  (`TEST_RESULTS.md` sections 10.26-10.27). Full `install.ps1`,
  uninstall/reinstall cleanup, Driver Verifier, hard power-cut, production
  signing/HLK, and broader Windows builds remain unverified.
- Uninstall the service and desktop:

  ```powershell
  .\installer\uninstall-service.ps1            # adds -PurgeData to remove the data directory
  .\driver\uninstall-driver.ps1                # elevated; removes device + staged package
  ```

### 3.1 Attaching the phone disk via iSCSI (elevated Windows; user-reported working, not reproduced here)

This path uses Windows' built-in iSCSI Initiator and needs **no kernel driver,
no test-signing, and no Secure Boot change**. Locally it is verified only
against in-house loopback initiators. In the user-reported field run on
2026-12-19 (console-mode service, ADB forwarding to `127.0.0.1:41443`, 1 GiB
store), the supplied `service.log` + diagnostics show the target listening on
`127.0.0.1:3260`, the real Windows initiator logging in/out (`logins=3`,
`logouts=2`, one active session), 41,326 SCSI commands, reads/writes/2 flushes,
and zero protocol errors; the user reports Disk Management/GPT/NTFS and running
Counter-Strike 1.6 from the disk. Raw Disk Management/NTFS output,
TRIM (`unmaps=0`), reconnect, read-only export, SCM installation, and any
benchmark remain unverified. The steps below are the intended flow from
`ISCSI_TARGET.md` §6.

Prerequisites: `HyperDriveXService` is running (for example
`Start-Service HyperDriveXService` in an elevated PowerShell, or a console
`hyperdrive-service.exe` run), a paired phone is connected with session state
`ACTIVE`, and the iSCSI target is enabled (desktop **iSCSI Target -> Turn
iSCSI target on**, or `ControlCommand::SetIscsi { enabled: true }`; default
listener `127.0.0.1:3260`, default target
`iqn.2026-01.local.hyperdrive:disk0`). Then in an **elevated Command Prompt**:

```bat
iscsicli QAddTargetPortal 127.0.0.1 3260
iscsicli QAddTarget iqn.2026-01.local.hyperdrive:disk0
iscsicli QLoginTarget iqn.2026-01.local.hyperdrive:disk0
```

Open Disk Management (`diskmgmt.msc`), locate the new disk (vendor `HYPERDRV`,
product `X Mobile Disk`), bring it **Online**, initialize it as **GPT** (this
destroys any previous partition table in the exported phone image), create an
**NTFS** volume, and assign a drive letter. Detach with:

```bat
iscsicli SessionList
iscsicli LogoutTarget <SessionId>
```

(Log out **before** turning the target off or disconnecting the phone.)
Troubleshooting, security, and limitations are in `ISCSI_TARGET.md`: the target
is loopback-only, has **no CHAP authentication** (any local process can reach
it while enabled), offers no persistent reservations/MPIO/iSER/iSCSI boot, and
has no performance numbers. `--iscsi`/`--iscsi-bind` are per-run overrides only
and do not persist `iscsi_enabled`.

Field-run notes (2026-12-19): the two `control authentication rejected` log
warnings were control-API token rejections before the desktop connected, not
iSCSI logins (`rejected_logins=0`, `protocol_errors=0`). `allocated_blocks=0`
in diagnostics is a connect-time bootstrap snapshot, not live allocation.
Counter-Strike 1.6's reported "106+ FPS" is anecdotal game-runtime evidence,
not a storage benchmark.

## 4. Driver (`HyperDriveVmd`) — disposable VM only

**Never install an unsigned/test-signed kernel driver on a primary machine and
never disable Secure Boot or driver signature enforcement on one.** Follow the
full safety and test matrix in `driver/vm-test-plan.md`. Summary for a
disposable Windows 11 x64 VM with snapshots, VS 2022 C++ workload, matching
Windows SDK + WDK, and WDK Visual Studio extension:

```powershell
# In the elevated VM (test VM only), if test signing is not already enabled:
bcdedit /set testsigning on
shutdown /r /t 0

# After reboot, elevated PowerShell in the repo root:
.\driver\build-driver.ps1             # MSBuild + Inf2Cat -> artifacts\driver\Release\x64\HyperDriveVmd
.\driver\sign-driver-test.ps1         # creates test cert in LocalMachine store, signs .cat, verifies /pa /v
.\driver\install-driver.ps1           # pnputil /add-driver /install + create ROOT\HYPERDRIVEVMD node + UpdateDriverForPlugAndPlayDevicesW
```

`build-driver.ps1` takes `-Configuration` (default `Release`) and `-Platform`
(default `x64`); it prefers Visual Studio's amd64 `MSBuild.exe` and verifies
`HyperDriveVmd.sys`, `HyperDriveVmd.inf` and `HyperDriveVmd.cat` in the WDK
package folder `artifacts\driver\<Configuration>\<Platform>\HyperDriveVmd\`. `sign-driver-test.ps1` creates a `CN=HyperDrive X Test Driver
(DISPOSABLE VM)` code-signing cert in `Cert:\LocalMachine\My`, trusts it in
LocalMachine Root + TrustedPublisher, exports the public cert to
`%ProgramData%\HyperDriveX-test-signing\HyperDriveXTestRoot.cer`, signs the
catalog with the newest SDK x64 `signtool.exe`, and verifies with `/pa /v`. It
does not enable test signing or reboot. `install-driver.ps1` accepts
`-InfPath`; it stages the package with `pnputil` and calls
`UpdateDriverForPlugAndPlayDevicesW` after creating the root-enumerated
`ROOT\HYPERDRIVEVMD` devnode with `SetupDiCreateDeviceInfo` +
`DIF_REGISTERDEVICE` when no matching device exists (the 2026-12-21 VM attempt
staged `oem12.inf` but failed with `0xE000020B` because the old script did not
create the node; the next rerun then used class name `SCSIAdapter` as the root
device ID instead of `HYPERDRIVEVMD`, leaving no `ROOT\HYPERDRIVEVMD\0000`
instance; the script now derives `HYPERDRIVEVMD` and cleans up misnamed
instances; a following rerun confirmed the misnamed `ROOT\SCSIADAPTER\0000`
node was `Started` under `oem12.inf` but failed on a stale in-session helper
type, now renamed `HyperDriveDeviceApiV2`; the following rerun removed the
misnamed node, created `ROOT\HYPERDRIVEVMD\0000`, and reported `Status = OK`
/ `Started` with `oem12.inf`, `TEST_RESULTS.md` section 10.14).
`uninstall-driver.ps1` removes
devices (`pnputil /remove-device`, fallback `Remove-PnpDevice`) and the staged
driver package.

Production distribution requires a Microsoft-signed package (attestation or
HLK); none exists. On 2026-12-20 a disposable Windows 11 VM completed a clean
unsigned WDK build/package pass (Release|x64): `HyperDriveVmd.sys` (22528
bytes), stamped `HyperDriveVmd.inf` (2413 bytes), and Inf2Cat-generated
`HyperDriveVmd.cat` (1322 bytes) under
`artifacts\driver\Release\x64\HyperDriveVmd\`; exact hashes are in
`docs/TEST_RESULTS.md` section 10.4. At that build pass the package had not
been signed, installed, or run, and its import table was still to be
captured. A later inspection pass on the same unchanged artifacts (after
pulling `a815276`, no rebuild) recorded `dumpbin` headers/imports and
`Get-AuthenticodeSignature` results in `docs/TEST_RESULTS.md` section 10.5:
x64 native image, imports only from `storport.sys` and `ntoskrnl.exe`, and
`Status: NotSigned` for both `.sys` and `.cat`. At that point signing,
installation, and runtime testing were pending. On 2026-12-21, in the
disposable Azure-hosted Windows 11 test VM with Secure Boot disabled and test
signing enabled, `sign-driver-test.ps1` test-signed the catalog with a
disposable self-signed certificate (thumbprint
`6757CFE95F9512E6A6348F3A19DA8F1EEC489F78`) and `signtool verify /pa /v`
succeeded (`docs/TEST_RESULTS.md` sections 10.9 and 10.10). This is test-only
signing, not Microsoft production signing; at that point installation, Driver
Verifier, and runtime testing remained pending. While the
driver is absent, the
service's driver bridge logs the missing device and retries; pairing, remote
disk I/O, and the encrypted vault work without the driver (the 2026-12-19
field-run log + diagnostics, not reproduced here, show pairing and an active
HDP session over ADB forwarding plus the iSCSI target serving real Windows
Initiator SCSI I/O; raw Disk Management/NTFS output, TRIM, reconnect,
Wi-Fi/tethering, SCM install, and performance remain unverified).

Later-pass 2026-12-30 (disposable VM, test-signed only, test-only simulator
backend): `HyperDriveVmd` 0.3.0 failed real TRIM (`StorageWMI 43022`); commit
`10749dd` added SCSI VPD page `0xB2` and `READ CAPACITY(16)` LBPME/LBPRZ and
bumped the driver/ABI/INF to **0.3.1**. The WDK `10.0.26100.0` Release|x64
build was clean, and the package was test-signed with disposable certificate
`76DF2EA267FA305341397C93C45F47F2EB91272D` (not production signing). Hashes:
`HyperDriveVmd.sys` 23,040 bytes /
`1F514178B39D5AFFCC9A3A81D213780C7434B238DF221AAFDCE1E2B945853E51`; INF
`562D060ECBA1B7E86A0B4AC654108365DB49FDF9186D7EDD42C6192253BDD506`;
catalog `A184931FFE86153F699A5D1BC1F0917F88909BFA08027BC5C481ECEF9E70FE6A`.
`pnputil /add-driver /install` timed out (`481`); after a **clean reboot** PnP
loaded driver `0.3.1.0` as `ROOT\HYPERDRIVEVMD\0000` via `oem14.inf`
(`Status=OK`, `ProblemCode=0`; old `oem12.inf` remains staged). The LocalSystem
service opened driver 0.3.1, configured 2,621,440 blocks read-write, and served
a 10 GiB GPT disk (`HDX-a248446ec0a5`) with NTFS `E:` (`HDXTest`); an existing
8 MiB `E:\hdx-test.bin` (`SHA-256
9E67CA0155F6D57B215659455368F607ED17CD0A19A45A34168787A4768C9E62`) survived the
clean reboot/driver replacement. `Optimize-Volume -ReTrim` completed 100%
(`Allocations trimmed = 8`, `Total space trimmed = 7.96 GB`), bridge counters
rose `89 -> 1190` with `failed_requests=0`, and backend allocation fell `17968
-> 9777` blocks after simulator restart/reconnect (`trim_allowed=true`).
Post-trim 4 MiB write/flush/read matched SHA-256
`3779D0F32E0D14BC7BA9776F6B1FA9FDAA911267C14BEECAD8C5C3D725744E5E`;
`chkdsk E: /scan` was clean and a 16-file `robocopy /MT:8` copy matched all
hashes (`docs/TEST_RESULTS.md` sections 10.26-10.27). Remaining limits:
test-only file-backed simulator (plain-file custody, not real phone/APK/
Keystore), clean reboot not hard power cut, no throughput benchmark, Driver
Verifier, mid-I/O disconnect/cancel/saturation, uninstall/reinstall cleanup
(old `oem12.inf` remains), production signing/attestation/HLK, and broader
Windows builds remain unverified.

## 5. Android build notes (not verified on this host)

On Linux/macOS with Android SDK/NDK and `cargo-ndk`:

```bash
cd android
./build-native.sh
./gradlew --no-daemon testDebugUnitTest assembleDebug
```

This was done earlier in a Linux environment (debug APK with three ABIs, 7
JUnit tests, 34 JNI symbols matched at that time; see `AUDIT_AND_ROADMAP.md`)
and the user reports building the latest APK in GitHub Codespaces and running
it on a physical phone in the 2026-12-19 field run (no raw Gradle log supplied
here). The build is not reproduced on this host; Android format-v2 JNI wiring
(`nativeOpenServerEncrypted` plus status getters, 38 exports total) and the
app's Keystore-wrapped volume-key flow for new stores are source-audited only
and not compiled here; legacy plaintext-v1 stores still open unencrypted with
no automatic migration, anchors/rekey remain unwired, and no release
build/signing exists. `android/README.md` and `docs/ANDROID_STORAGE.md` describe
the app.

## 6. Scripts

- `scripts/check-env.sh` — environment summary.
- `scripts/test.sh` — POSIX helper for `cargo fmt --check`, `clippy`, `cargo
  test --workspace`, golden-vector drift check, and optionally the Kotlin/JVM
  conformance and Android build when toolchains are present.
- `scripts/gen-vectors.sh` — regenerate HDP golden vectors (only for intentional
  protocol changes).
- `scripts/fuzz.sh` — short fuzz smoke runs (requires nightly + `cargo-fuzz`).
- `scripts/virtual-phone.ps1` — **test-only** wrapper that builds and runs
  `hyperdrive-virtual-phone` with a data directory, auto-pair (when a readable
  service `control.token` is supplied), or manual `HDX1:` pairing; relative
  paths resolve from the caller's working directory and cargo's exit code is
  propagated. See section 2.1 and `TEST_RESULTS.md` sections 10.21-10.22.
- Root `install.sh` — safe local POSIX developer helper: runs fmt, clippy, tests,
  and `cargo build --release -p hyperdrive-service`, then prints Windows
  installation instructions. It downloads nothing and changes no system files.
  It does not install the Windows service or driver.

## 7. Quarantine note

The root `install.sh` in this repository before 2026-12-18 was a 61,586-byte
unrelated Polygate Linux installer (SHA-256
`6A970DF5417C0ABFF624380BBA8C1D1E2577028ED7B1FB811278CBC2CB7DF8DA`). It was
never executed by this work. It is preserved for audit only as
`installer/quarantine/foreign-polygate-install.sh.txt` and must not be executed.
See `installer/quarantine/README.md`.

## 8. What is verified vs not

Verified on this host: see `TEST_RESULTS.md` (fmt, clippy, 367 tests as of
2026-12-20 including 72 `hdp`, 16 `secure-transport`, 20 `encryption`, 7
`control-api`, 5 `windows/connection`, 61 `windows/iscsi`, 36 service, 55
`android/storage-engine`, 13 `android/transport`, and 9 `android/jni` tests;
later-pass note 2026-12-21: **375 passed**, with `windows/service` 42
(including the 6 pre-existing `src/main.rs` SCM-argument tests omitted from
the earlier total) and `android/transport` 15 after the paired-client
re-pairing routing fix; legacy `KeyHierarchy`/`Vault`/HKDF helpers are isolated in
`hyperdrive_encryption::legacy` and synthetic `Service` in
`hyperdrive_service::legacy`). Release build dated 2026-12-20:
`hyperdrive-service.exe` 2,899,968 bytes, SHA-256
`9E880B82930BE22358E6A4E04BEA1A1FC91B05817964DF0556774B02593D5666`;
`hyperdrive-desktop.exe` 7,499,776 bytes, SHA-256
`171BCF4F2695C09A20A0E7C91029538BEF3AD07B12BC4A97C0F0D1B53329B130`; local
host JNI cdylib `hyperdrive_android.dll` 2,217,984 bytes, SHA-256
`BBBD92770123321452AE3E03657D2B9522F051FF5EAEE6F4D5149D2CC08D27B3`, not an
Android NDK `.so`; service
`--console` smoke with file creation and clean exit, iSCSI-enabled console smoke
printing the listener banner on an ephemeral loopback port without persisting
`iscsi_enabled`, default disabled smoke, earlier driver-bridge missing-device
smoke, desktop window launch/close smoke, PowerShell parse + non-admin guards,
stub-header C syntax compile). The console/desktop smokes ran on the earlier
2,840,576-byte service build; the HDP-hardening, 2026-12-20 secret-hygiene/HKDF,
heartbeat/reconnect, control-server hardening, Android transport/JNI,
format-v2 anchor/rekey/legacy-isolation, and Android format-v2 JNI wiring
rebuilds passed
fmt/clippy/tests/release build and their smokes were not repeated. Heartbeat
detection and lazy `SESSION_RESET` reconnect are loopback-tested only; real
disconnect recovery remains unverified. Control-server loopback-bind rejection,
connection cap, and invalid-token limits are loopback-tested; real multi-user
service-session behavior and per-user authorization remain unverified/open.

Not verified here: in-house loopback tests of the iSCSI target and
`ServiceIscsiBackend` cover correctness only. The user-reported field run on
2026-12-19 supplies `service.log` + diagnostics showing the **real Microsoft
iSCSI Initiator (`iscsicli`/`iscsicpl`) login/logout, one active 1 GiB session,
41,326 SCSI commands, reads/writes/2 flushes, and zero protocol errors over ADB
forwarding**, and the user reports **Disk Management online/GPT, NTFS
format/mount, and Counter-Strike 1.6 installed and launched from the disk**.
Not supplied/reproduced here: raw `iscsicli`/Disk Management/`Get-Disk`/
`Get-Volume`/NTFS output, TRIM/UNMAP through NTFS (`unmaps=0`), read-only
export, disconnect/reconnect mid-volume, output after logout/target-off,
Wi-Fi/USB tethering, SCM-installed service, and any iSCSI performance
benchmark (the reported "106+ FPS" is not a storage measurement). Also
unverified: WDK driver build/link/Inf2Cat/signing, driver install/bind, any
SCSI or IOCTL exchange, Disk Management/NTFS through the driver, elevated
`install.ps1` or child installer scripts, SCM install/start as LocalSystem,
DPAPI under the service account, reproduction of the desktop↔service↔phone
session here, Android build logs on this host, real network sessions,
performance, and independent security review. Later-pass note (2026-12-21):
test-signed driver install/start succeeded on the disposable VM
(`TEST_RESULTS.md` section 10.14), and `install-service.ps1 -DriverBridge`
registered `HyperDriveXService` as LocalSystem, but service start failed on
the SCM `argv[0]` parser bug fixed locally; re-verification and runtime tests
remain pending (section 10.15). Third later-pass note (2026-12-21): after
`b9d8b84`, `install-service.ps1 -DriverBridge` started `HyperDriveXService` as
LocalSystem and `service.log` shows the bridge opening `ROOT\HYPERDRIVEVMD`
with `GET_VERSION` ABI v1/driver 0.3.0/max 256 blocks/64 in flight/capabilities
`0xF` (`TEST_RESULTS.md` section 10.16). Still unverified: control-API status,
live pending/state IOCTL polls, restart/DPAPI persistence, effective ACL
capture, phone pair/connect and `CONFIGURE_DEVICE`, SCSI/disk appearance/I/O,
Driver Verifier, uninstall/reinstall, and benchmarks. Fourth later-pass note
(2026-12-21): control-API `status` and restart/DPAPI persistence are now
VM-verified (`TEST_RESULTS.md` section 10.17), and ACLs were captured;
installer post-start ACL tightening was then VM-verified: `control.token` =
Administrators/SYSTEM `(F)` + Users `(R)` and `identity.dpapi` =
Administrators/SYSTEM `(F)` only, no inherited ACEs (`vault.key.dpapi` absent,
branch unverified; section 10.18). Still unverified: phone pair/connect and
`CONFIGURE_DEVICE`, steady-state bridge polling with an active disk, SCSI/disk
appearance/I/O/flush/UNMAP, Driver Verifier, uninstall/reinstall, and
benchmarks. Fifth later-pass note (2026-12-21): the deployed `glow` desktop app
exited before opening a window on the VM (`egui_glow requires opengl 2.0+.`,
OpenGL 1.1 RDP/Hyper-V adapters); the local `wgpu`/DirectX 12 build passes
build/tests/window smoke, and VM redeploy/launch, then phone pairing/connect,
SCSI/disk I/O, Driver Verifier, and uninstall/reinstall remain pending
(`TEST_RESULTS.md` section 10.19). Eighth later-pass note (2026-12-22): local
`cargo fmt --all -- --check` and `cargo clippy --workspace --all-targets -- -D
warnings` pass, and `cargo test --workspace` passes **383 tests** after adding
the test-only `tools/virtual-phone` crate (8 integration tests) and
`scripts/virtual-phone.ps1`; local loopback release smokes verified console
service auto-pair/connect, FUA write/flush/readback/UNMAP verification, restart
persistence, and wrapper relative-path/manual/exit-code behavior
(`TEST_RESULTS.md` section 10.21). The simulator's plain-file identity/key
custody is test-only (not Keystore/DPAPI) and these are local loopback results
only; VM pairing/connect/`CONFIGURE_DEVICE`/SCSI/I/O/flush/UNMAP, Driver
Verifier, real Android device/Keystore tests, benchmarks, production signing,
and independent review remain pending. Ninth later-pass note (2026-12-22): on
the disposable VM, the test-only simulator auto-paired/connected to the already
installed `HyperDriveXService` on `127.0.0.1:47610` (`ACTIVE`, session
`4077812123131524211`, paired client fingerprint `6ebf82bb...`) and
`--verify-io` passed FUA write + flush + readback and UNMAP-to-zero at LBA
`2621439` (`TEST_RESULTS.md` section 10.22). This is same-VM loopback
control-API/simulator evidence only; desktop UI/cross-machine pairing,
real-phone/APK/Keystore, `CONFIGURE_DEVICE`/driver-bridge/SCSI/I/O/Driver
Verifier, benchmarks, production signing, and independent review remain
pending.

Tenth later-pass note (2026-12-30, disposable VM only): `Windows desktop`
gained two sections (now eight: adds Phone Resources and Game Optimizer/frame
lab), 30 desktop tests, and the last full workspace run was **415 passed, 0
failed, 0 ignored**; the server-built desktop (`FD8AEE47...EE8F9C`) launched on
the VM and showed the LocalSystem service ETW FPS monitor `RUNNING` with live
readings (`msedge.exe 32.17 FPS`, `dwm.exe 26.45 FPS`), while positive presents
for `msedge.exe`, `dwm.exe`, `hyperdrive-desktop.exe`, and
`WindowsTerminal.exe` had `malformed=0`, clean stop/no leaked session, and no
auto-start after service restart; Start/Stop/tab-leave cleanup was verified
(`running=False`, `etw=ABSENT`; `TEST_RESULTS.md` section 10.25). Real
`HyperDriveVmd` 0.3.1 (test-signed only, WDK `10.0.26100.0`) loaded after a
clean reboot via `oem14.inf`, served a persistent 10 GiB GPT/NTFS `E:`
(`HDXTest`) across which an existing file hash survived, passed
`Optimize-Volume -ReTrim` (100%; bridge `failed_requests=0`; backend
allocation `17968 -> 9777` blocks after reconnect), post-trim 4 MiB
write/flush/read hash check, `chkdsk E: /scan`, and a 16-file `robocopy /MT:8`
hash check against the test-only simulator (`TEST_RESULTS.md` sections
10.26-10.27). Targeted local tests after the 0.3.1 change passed
(`hyperdrive-windows-abi` 8/8; `hyperdrive-service --test runtime` 12/12), but
the full workspace suite was not rerun after that change. Still pending or
unverified: full `install.ps1` elevated end-to-end, Driver Verifier, hard
power-cut durability (clean reboot only), mid-I/O disconnect/cancel/saturation,
uninstall/reinstall cleanup (old `oem12.inf` remains), production signing/
attestation/HLK, real Android phone/APK/Keystore/JNI, real Microsoft iSCSI
Initiator raw output/benchmarks, any storage/transport/iSCSI benchmark,
GitHub-hosted CI runs, real-game FPS/overhead measurements, and independent
security review. Test signing and the plain-file simulator are disposable-VM
test-only and must never be used on a primary machine.
