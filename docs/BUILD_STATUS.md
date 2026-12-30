# HyperDrive X — Build Status

Updated: 2026-12-20

Legend: PLANNED, IN_PROGRESS, IMPLEMENTED (source written), TESTED (automated
tests pass in this workspace), VERIFIED (reproducible evidence on the target
platform). Levels are per item; a component can be TESTED for its Rust logic on
this host while its kernel/platform integration stays unverified.

This status reflects work done on a **Windows 10/11 x64 host** (PowerShell 5.1,
Rust/Cargo 1.97.1, non-administrator) without WDK kernel headers, without admin
rights, and without an Android device/emulator, Android SDK/NDK, or Android app
Gradle build on this host (OpenJDK 17.0.19 and the checked-in Gradle 9.8.2
wrapper did run the standalone `protocol/jvm-conformance` harness; see section
3). It also
records a user-reported field run from 2026-12-19 that was not reproduced here
(evidence: supplied `service.log` + Desktop diagnostics; raw Disk Management /
NTFS / build outputs were not supplied).

## 1. Overall status

**All planned layers now have source code, and the Rust workspace plus the
Windows service/desktop binaries are tested on Windows. End-to-end Windows disk
mounting is user-reported working through the loopback iSCSI target (not
reproduced here); the kernel driver path, SCM installation, Wi-Fi/tethering,
TRIM/UNMAP, real mid-mount reconnect, and real performance remain unverified.
Heartbeat detection and `SESSION_RESET` reconnect are now implemented and
loopback-tested in the Windows connection/service runtime and Android transport.
Loopback validation, bounded concurrent connections, and invalid-token rate
limits are also implemented and loopback-tested in `windows/service`'s
`ControlServer`. Android transport now has bounded concurrent workers,
dual-stack wildcard binding, monotonic clocks, and cancellable TLS/pairing reads;
`android/jni` wraps all 38 JNI exports in panic containment, serializes
host close against transport start, and exposes format-v2 encrypted create/open
plus status getters that the app now uses for new stores with a
Keystore-wrapped volume key; legacy plaintext-v1 stores still open unencrypted
with no automatic migration (loopback/Rust-host-tested only; no Android app
JVM/device run, Kotlin/Java uncompiled here).** A GitHub Actions workflow
(`.github/workflows/ci.yml`) now covers Linux lint/vector drift, Ubuntu/Windows
tests + release builds, JVM conformance, and Android debug unit tests/APK with
artifacts, but **it has not run on GitHub-hosted runners yet**; local workflow
validation and a local JVM-conformance run are recorded in section 3.

Later-pass note (2026-12-21): on the disposable Azure-hosted Windows 11 test VM
with disposable test-only signing, the WDK-built `HyperDriveVmd` was installed
and started as `ROOT\HYPERDRIVEVMD\0000`, then after `b9d8b84`
`installer\install-service.ps1 -DriverBridge` left `HyperDriveXService`
`Running`/`Automatic` as LocalSystem and `service.log` shows the bridge opening
the real driver with `GET_VERSION` (ABI v1, driver 0.3.0, max 256 blocks, 64 in
flight, capabilities `0xF`; `TEST_RESULTS.md` sections 10.14 and 10.16). This
is not production signing; steady-state pending/state IOCTL and SCSI runtime,
Driver Verifier, uninstall/reinstall, and benchmarks remain unverified.

Second later-pass note (2026-12-21): the LocalSystem service's control API
`status` returned `driver_bridge_active: true` (driver 0.3.0, ABI 1,
max_inflight/queue_depth 64, zero completed/failed/`last_error` at idle), and
after a service restart the DPAPI identity/fingerprint were unchanged, no new
identity was generated, `service-error.log` was absent, and the bridge reopened
`ROOT\HYPERDRIVEVMD`/`GET_VERSION` (`TEST_RESULTS.md` section 10.17). Effective
ACLs showed the first-start-created `control.token` and `identity.dpapi`
inherited `Users:(I)(RX)`; a local installer follow-up now re-applies explicit
post-start ACLs (Users `R` on token; SYSTEM/Administrators only on identity and
vault key). Third later-pass note (2026-12-21): after rerunning the installer
on the VM, `HyperDriveXService` stayed `Running`/`Automatic` and `icacls`
confirmed `control.token` has Administrators/SYSTEM `(F)` + Users `(R)` and
`identity.dpapi` has Administrators/SYSTEM `(F)` only, both without inherited
ACEs (`vault.key.dpapi` absent; `TEST_RESULTS.md` section 10.18). Steady-state
phone-driven IOCTL/SCSI runtime, `CONFIGURE_DEVICE`, disk appearance/I/O/flush/
UNMAP, Driver Verifier, uninstall/reinstall, and benchmarks remain unverified.

Fourth later-pass note (2026-12-21): the deployed `glow` desktop app exited
before opening a window on the VM with `egui_glow requires opengl 2.0+.` (the
Hyper-V/RDP display adapters expose OpenGL 1.1 only). Locally `windows/desktop`
was switched to `eframe`'s `wgpu` feature restricted to DirectX 12 (WARP
fallback) on Windows; the release build (14,295,552 bytes, SHA-256
`B48EB22B9B5670CA0EB7F582D22039045126301C6FBC0A8E8798BE228E4E9721`) passes
check/fmt/clippy/11 desktop + 367 workspace tests and a local normal
launch/close smoke; VM rebuild/redeploy/launch remains pending
(`TEST_RESULTS.md` section 10.19).

Fifth later-pass note (2026-12-22): added the test-only `tools/virtual-phone`
workspace member (`hyperdrive-virtual-phone`, making 20 Rust crates) and
`scripts/virtual-phone.ps1` wrapper for local pairing/connect/remote-I/O tests
without an Android phone or emulator. Local `cargo fmt --all -- --check` and
`cargo clippy --workspace --all-targets -- -D warnings` pass, and
`cargo test --workspace` reports **383 passed, 0 failed, 0 ignored** (8 new
simulator tests); local loopback release smokes verified console-service
auto-pair/connect, `ACTIVE` session, FUA write/flush/readback/UNMAP
verification, encrypted format-v2 store + identity/volume-key/paired-client
persistence across restart, and wrapper relative-path/manual/exit-code
behavior. Its `identity.bundle`/`volume.key` are plain test-only files, not
Android Keystore/DPAPI custody, and these are local loopback results only; VM
pairing/`CONFIGURE_DEVICE`/SCSI/I/O/flush/UNMAP, Driver Verifier, real Android
device/Keystore tests, benchmarks, production signing, and independent review
remain pending (`TEST_RESULTS.md` section 10.21).

Sixth later-pass note (2026-12-22): on the disposable Azure-hosted Windows 11
test VM, `HyperDriveXService` was `Running`/`Automatic` and listening on
`127.0.0.1:47610` (PID `3412`). `.\scripts\virtual-phone.ps1 -VerifyIo
-RunSeconds 15` built the test-only simulator release binary on the VM
(`1m 09s`) and auto-paired/connected through the loopback control API (`ACTIVE`,
session `4077812123131524211`, remote disk `2621440` × `4096`-byte blocks, max
request `256`, read-write + TRIM; paired client fingerprint `6ebf82bb...`
saved). `--verify-io` passed FUA write + flush + readback at LBA `2621439`
(committed sequence `1`) and UNMAP-to-zero readback (`TEST_RESULTS.md` section
10.22). This is same-VM control-API/simulator evidence only, not desktop-UI/
cross-machine pairing, real phone/APK/Keystore/JNI, `CONFIGURE_DEVICE`,
driver-bridge/SCSI/Disk Management/NTFS/IOCTL/I/O/Driver Verifier, VM restart
recovery, or benchmarks; the installed service binary was not confirmed rebuilt
from `82caf31` in this run, and the remaining pending items stay pending.

Seventh later-pass note (2026-12-30): the desktop app now has **eight sections**
with the new **Phone Resources** section (explicit PC-side copy, gzip compress/
decompress via `flate2`, browse/create-folder, confirmed file-only delete, and
an app-managed `HyperDriveX-Cache` quota with oldest-first eviction over a
user-selected mounted phone root; one serialized worker; relative-path/
symlink/traversal checks; `.hdx-part` staging + rename) and **Game Optimizer**
(honest Gaming Mode latency preset plus the service-independent PC-local
experimental Frame Generation Lab with linear alpha-blended intermediates,
2x-4x scheduling, displayed/generated/skipped lab metrics, and compute time).
The theme setup now writes the custom palette into both egui theme slots and
pins the explicit theme. Local `cargo fmt --all -- --check`, workspace clippy
with `-D warnings`, and `cargo test --workspace` pass (**398 passed, 0 failed,
0 ignored**; desktop 26); `cargo build --release -p hyperdrive-desktop` produced
`target/release/hyperdrive-desktop.exe` = 14,751,232 bytes, SHA-256
`9EAAE3EB883450BB5A132580D8EC65066049944E46748AF3C10BD791CAB2D689` (service
binaries were not rebuilt). Local UI smoke verified the dark/light palette,
lab canvas metrics, and Phone Resources tasks on temporary folders on this
host. This is local desktop evidence only: no real phone disk/pairing/APK/
Keystore, phone-side compression/cache protocol, live service/VM rerun,
external-game frame generation/injection, production signing, or independent
review was added (`TEST_RESULTS.md` section 10.23); prior pending items remain
pending.

Eighth later-pass note (2026-12-30, FPS monitor and Game Optimizer resource
pass): the service now hosts a real, explicitly started ETW present-cadence FPS
monitor (`windows/service/src/present_monitor.rs`; session
`HyperDriveXFpsMonitor`; DXGI `Present_Start`/`PresentMultiplaneOverlay_Start`
and D3D9 `Present_Start`; ignores `DXGI_PRESENT_TEST`; rolling 2000 ms per-PID
aggregation with bounded processes/timestamps and >=2-sample metrics) exposed
via `StartFpsMonitor`/`StopFpsMonitor`/`FpsMonitorStatus`, with honest
`fps_monitor_unavailable` on non-Windows/start failure and automatic stop on
service shutdown. Desktop Game Optimizer adds the `Game FPS Monitor (ETW
present cadence)` card that never calls ETW/estimates FPS, polls ~1 s only on
the active connected running tab without in-flight requests, and stops on
Stop/tab leave/disconnect/window close. Gaming Mode now uses a cooperative
1 ms sleep instead of 5 ms when connected (replacing the old `yield_now`
busy-spin, so no busy CPU core); desktop removed its unconditional 150 ms
repaint loop and uses scheduled wakes. Local fmt/clippy/workspace tests pass
(**415 passed, 0 failed, 0 ignored**; desktop 30 incl. `fps_monitor` 4; service
lib 30 incl. 11 `present_monitor` tests; runtime integration 12);
`cargo build --release -p hyperdrive-service -p hyperdrive-desktop` produced
`target/release/hyperdrive-service.exe` = 2,980,352 bytes (SHA-256
`5DA6BE7625BEFAA0325D26CC94D904A6584662BFB598F22EAD18986C789A32F7`) and
`target/release/hyperdrive-desktop.exe` = 14,846,464 bytes (SHA-256
`26BA0E05748ABF757E420A87D2CC6C05706E37433785E2F59A19DED51411F8B0`). Local
smokes verified non-elevated `fps_monitor_unavailable` (`access denied (error
5)`), idempotent stop, no leaked ETW session, and the disconnected release UI
card; elevated/LocalSystem positive capture with a real DXGI/D3D9
app/game, real-game FPS comparison, ETW resource overhead, and all prior
phone/APK/Keystore, mounted-disk, VM/driver/SCSI/iSCSI/benchmark, production
signing/HLK/update, and independent security-review items remain pending
(`TEST_RESULTS.md` section 10.24).

Ninth later-pass note (2026-12-30, disposable Windows 11 VM real-driver pass):
the LocalSystem service's ETW FPS monitor produced positive real presents for
`msedge.exe`, `dwm.exe`, `hyperdrive-desktop.exe`, and `WindowsTerminal.exe`
(`malformed=0`), stopped without leaking `HyperDriveXFpsMonitor`, and did not
auto-start after a service restart; the VM desktop showed `RUNNING` and live
per-process readings (`msedge.exe 32.17 FPS`, `dwm.exe 26.45 FPS`), with UI
Start/Stop and tab-leave reaching `running=False`/`etw=ABSENT` (server-built
service SHA-256 `7DF4E10D...FBE09`; desktop SHA-256 `FD8AEE47...EE8F9C`;
`TEST_RESULTS.md` section 10.25). This is test-VM Present-cadence evidence,
not a real-game FPS or overhead benchmark. Separately, `HyperDriveVmd` 0.3.0
failed real TRIM with `StorageWMI 43022`; commit `10749dd` added SCSI VPD page
`0xB2` and `READ CAPACITY(16)` `LBPME/LBPRZ` and bumped the driver/ABI/INF to
`0.3.1` (`cargo test -p hyperdrive-windows-abi --offline` 8/8;
`cargo test -p hyperdrive-service --test runtime --offline` 12/12). The
disposable-VM WDK `10.0.26100.0` Release|x64 build was clean, test-signed only
(thumbprint `76DF2EA267FA305341397C93C45F47F2EB91272D`), and after `pnputil`
timed out (`481`) and a clean reboot loaded as `ROOT\HYPERDRIVEVMD\0000` via
`oem14.inf` (`Status=OK`, `ProblemCode=0`, driver `0.3.1.0`; old `oem12.inf`
still staged). The service bridge opened driver 0.3.1, configured 2,621,440
blocks read-write, and served a 10 GiB GPT disk (`HDX-a248446ec0a5`) with NTFS
`E:` (`HDXTest`); the pre-existing 8 MiB file/SHA-256 survived the clean
reboot/driver replacement (`TEST_RESULTS.md` section 10.26). `Optimize-Volume
-ReTrim` completed 100% (`Allocations trimmed = 8`, `Total space trimmed =
7.96 GB`), bridge counters rose `89 -> 1190` with `failed_requests=0`, backend
allocation dropped `17968 -> 9777` blocks after reconnect (`trim_allowed=true`),
post-trim 4 MiB write/flush/read hash matched, `chkdsk E: /scan` was clean, and
a 16-file `robocopy /MT:8` copy matched all hashes (`TEST_RESULTS.md` section
10.27). Scope limits: test-signed disposable VM only; test-only simulator with
plain-file custody, not a real phone/APK/Keystore; clean reboot is not a
hard-power-cut test; the `robocopy` elapsed time is not a benchmark; Driver
Verifier, mid-I/O disconnect/cancel/saturation, uninstall/reinstall cleanup,
production signing/attestation/HLK/updates, real iSCSI Initiator raw evidence/
benchmarks, and independent security review remain pending.

- **User-reported field run (2026-12-19, not reproduced here):** console-mode
  service (`%LOCALAPPDATA%\HyperDriveX-Dev`), 1 GiB phone store
  (`262144 × 4096`-byte blocks) paired over ADB forwarding
  (`127.0.0.1:41443`), iSCSI target listening on `127.0.0.1:3260`. Diagnostics
  show `active_sessions=1`, `logins=3`, `logouts=2`, `commands=57110`,
  `scsi_commands=41326`, `reads=27721`, `writes=13222`, `flushes=2`,
  `unmaps=0`, `bytes_read=1472245760`, `bytes_written=1466130432`,
  `rejected_logins=0`, `protocol_errors=0`. The user reports Disk
  Management/GPT/NTFS, installing Counter-Strike 1.6 on the disk, and running
  it at "106+ FPS" (not a storage benchmark). Still unverified from that run:
  raw `iscsicli`/Disk Management/`Get-Disk`/`Get-Volume`/NTFS output,
  TRIM/UNMAP, read-only export, reconnect, Wi-Fi/tethering, SCM install, and
  any throughput/IOPS/latency measurement. `allocated_blocks=0` is a
  connect-time bootstrap snapshot; `vault`, Gaming Mode, and driver bridge were
  unused (`false`).

- **Rust workspace:** 19 crates; `cargo fmt --all -- --check`, `cargo clippy
  --workspace --all-targets -- -D warnings`, and `cargo test --workspace` pass
  with **375 tests, 0 failures** (as of 2026-12-21; earlier passes recorded 367;
  breakdown in section 3 and its later-pass note). The 2026-12-21 pass adds the
  Android paired-client re-pairing prefix-routing fix (2 new loopback tests) and
  restores the 6 pre-existing `windows/service/src/main.rs` tests omitted from
  the prior 367 table. The latest 2026-12-20 pass wires Android format-v2 create/open and status into
  `android/jni` (38 exports total), adds encrypted/legacy host tests in
  `android/jni` (6→9 tests), and adds the app-side Keystore-wrapped volume-key
  flow (Kotlin/Java uncompiled here); earlier in the same date the workspace
  gained format-v2 external rollback-anchor APIs, whole-store rekey,
  creation/rekey cleanup, ordered write/sync fault-injection tests in
  `android/storage-engine`, and moved legacy `KeyHierarchy`/`Vault`/synthetic
  `Service` helpers into `legacy` modules without changing live paths.
- **Windows binaries:** `target/release/hyperdrive-service.exe` (2,899,968
  bytes, SHA-256 `9E880B82930BE22358E6A4E04BEA1A1FC91B05817964DF0556774B02593D5666`)
  and `target/release/hyperdrive-desktop.exe` (7,499,776 bytes, SHA-256
  `171BCF4F2695C09A20A0E7C91029538BEF3AD07B12BC4A97C0F0D1B53329B130`) were rebuilt
  for the 2026-12-20 Android format-v2 JNI wiring pass (their hashes are
  unchanged from the anchor/rekey pass) and both build
  in release mode on this host. The local host cdylib
  `target/release/hyperdrive_android.dll` (2,217,984 bytes, SHA-256
  `BBBD92770123321452AE3E03657D2B9522F051FF5EAEE6F4D5149D2CC08D27B3`) is a
  Windows artifact, not an Android NDK `.so`; no Android app Gradle/APK build or
  device run was performed (later on 2026-12-20 the standalone
  `protocol/jvm-conformance` harness did run locally; see section 3). The
  binary smokes in section 4 used an earlier 2,840,576-byte service build; the
  HDP-hardening, 2026-12-20 secret-hygiene, heartbeat/reconnect,
  control-server hardening, Android transport/JNI, format-v2 anchor/rekey, and
  Android format-v2 JNI wiring rebuilds passed fmt/clippy/workspace
  tests/release build but their smokes were not repeated. Local binaries are
  unsigned and unpublished.
- **Windows service:** real `HyperDriveXService` SCM host + `--console` mode,
  DPAPI-protected identity, paired-server registry, pinned TLS 1.3 + HDP AUTH
  client, authenticated loopback control API, encrypted format-v2 local vault,
  optional driver-bridge loop with live diagnostics (`StatusReport.driver_bridge`
  / `driver_bridge_active`), malformed-packet salvage (`INVALID_REQUEST`), a
  persisted **Gaming Mode** toggle (`SetGamingMode` / `set_gaming_mode`) that
  requests a cooperative 1 ms idle bridge sleep instead of 5 ms when connected
  (later-pass note 2026-12-30: replaces the earlier `yield_now()` busy-spin;
  no busy CPU core, actual timer granularity depends on Windows; no
  FPS/anti-cheat claims), an explicit service-side ETW FPS monitor
  (`present_monitor.rs`; honest `fps_monitor_unavailable`, no auto-start), and
  an optional **loopback iSCSI target** (`iscsi_enabled`,
  `iscsi_bind_addr`, `iscsi_target_name`, `iscsi_read_only`, `SetIscsi`,
  `IscsiStatus`, `--iscsi`/`--iscsi-bind` console overrides). The service
  enables HDP heartbeats (`Timeouts::default()`, 2 s interval / 10 s timeout)
  and polls `Runtime::maintain_connection()` from the console/service loop
  (non-blocking `try_lock`); transport loss or heartbeat timeout leaves the
  connection suspended, and the next I/O lazily reconnects with `SESSION_RESET`
  + bootstrap preserving the HDP session. In-flight failures are returned
  honestly without hidden resubmission; rejected resets are terminal.
  The loopback `ControlServer` rejects non-loopback bind addresses itself,
  bounds concurrent connections/handler threads (default 16; saturated clients
  receive a busy `AuthResponse` and close), and applies bounded invalid-token
  rate limits per peer IP and globally (defaults 5 per peer and 32 global per
  60 s fixed window, 64 tracked peers). Valid tokens always pass without
  resetting failure windows; there is no per-user authorization yet.
  SCM install/start not tested (needs admin).
- **Loopback iSCSI target:** new zero-dependency `windows/iscsi` crate
  (`hyperdrive-iscsi`) implementing an RFC 7143 subset target (CRC32C digests,
  login/operational negotiation, 128-wide CmdSN window, immediate data + R2T
  writes, deferred SCSI commands, Text/SendTargets, NOP, TMF, Logout, Reject)
  and the SCSI command set needed by a Windows disk (INQUIRY + VPD, READ
  CAPACITY 10/16, READ/WRITE 6/10/16 with FUA, MODE SENSE/SELECT, REPORT LUNS,
  SYNCHRONIZE CACHE, UNMAP, WRITE SAME, VERIFY). Locally verified against
  in-house loopback initiator harnesses only (61 crate + 5 service tests); the
  2026-12-19 user field run supplies `service.log` + diagnostics showing real
  Windows iSCSI Initiator login/logout cycles (active 1 GiB session, 41,326
  SCSI commands, reads/writes/2 flushes, zero protocol errors) and the user
  reports Disk Management/GPT/NTFS + Counter-Strike 1.6 installed and launched.
  Raw Disk Management/NTFS output, TRIM (`unmaps=0`), reconnect, read-only,
  Wi-Fi/tethering, SCM install, and iSCSI performance remain unverified; no
  iSCSI benchmark numbers exist. The path needs no kernel driver, test-signing,
  or Secure Boot change.
- **Windows desktop app:** originally a redesigned `eframe`/`egui` 0.38 UI
  (`wgpu` renderer, DirectX 12 on Windows) with a seven-section sidebar
  (Dashboard, Pair & Connect, Remote Disk, Encrypted Vault, Gaming Mode,
  iSCSI Target, Logs), custom light/dark palette, confirmation dialogs for
  destructive actions, negotiated-geometry validation, block-size pattern
  builder capped at 16 MiB, UTC timestamps, zeroized secrets, clipboard
  exports, live iSCSI status/metrics with copyable elevated attach commands,
  and 11 unit tests. Launch smoke passed locally (wgpu/DX12 build; 367
  workspace tests); no automated UI integration tests. Later-pass notes: on
  2026-12-21 the deployed `glow` build failed on the disposable VM
  (`egui_glow requires opengl 2.0+.`; RDP/Hyper-V adapters expose OpenGL 1.1
  only). On 2026-12-30 the desktop gained two sections (now eight: adds Phone
  Resources and Game Optimizer/frame lab), 30 desktop tests (last full
  workspace run 415 passed), and the server-built wgpu/DX12 desktop launched on
  the disposable VM and displayed live LocalSystem ETW FPS readings with
  verified Start/Stop/tab-leave cleanup (`docs/TEST_RESULTS.md` sections
  10.19 and 10.23-10.25); real phone/mounted-disk UI and external-game frame
  generation remain unverified.
- **IOCTL ABI + Storport driver:** ABI v1 header and Rust mirror with tests;
  originally driver **0.3.0** multi-queue C miniport source (`driver.c`,
  `scsi.c`, `service.c`; 64-slot FIFO queue, `MultipleRequestPerLu`, queue
  depth 64), INF (`DriverVer=12/18/2026,0.3.0.0`), WDK project files,
  build/sign/install/uninstall scripts, and VM test plan. The C sources passed
  an MSVC `/W4 /WX` syntax check against hand-written stub headers and a
  host-side state-machine harness (**327 checks, 0 failures**). Later-pass
  2026-12-30: driver/ABI/INF are **0.3.1** (commit `10749dd` added SCSI VPD
  page `0xB2` and `READ CAPACITY(16)` LBPME/LBPRZ after 0.3.0 failed TRIM with
  `StorageWMI 43022`); clean WDK `10.0.26100.0` Release|x64 build, test-only
  signing with disposable cert `76DF2EA267FA305341397C93C45F47F2EB91272D`
  (not production), load as `ROOT\HYPERDRIVEVMD\0000` via `oem14.inf` after a
  `pnputil` timeout/reboot, and GPT/NTFS persistence, ReTrim/UNMAP, post-trim
  I/O, `chkdsk`, and concurrent-copy hash checks passed against the test-only
  simulator (`docs/TEST_RESULTS.md` sections 10.14, 10.26-10.27); Driver
  Verifier, hard power-cut, mid-I/O disconnect/cancel/saturation,
  uninstall/reinstall cleanup (old `oem12.inf` remains), and production
  signing/HLK remain unverified.
- **Installer:** `install.ps1` + `installer/*.ps1` for service, desktop, and
  optional driver deployment. PowerShell syntax and non-admin guard checks pass;
  elevated end-to-end execution is unverified. The installer does not need to
  install any kernel driver for the iSCSI path. Later-pass 2026-12-30: child
  service/driver scripts ran on the disposable VM, but full `install.ps1`,
  uninstall/reinstall cleanup, and production signing remain unverified.
- **Android:** storage engine (v1 + hardened v2 encryption, optional external
  rollback-anchor APIs with reference `AnchorFile`, whole-store rekey,
  creation/rekey cleanup and fault-injection tests), server host, pinned
  TLS 1.3 transport/pairing, JNI boundary, and Compose app exist. Format-v2
  encrypted create/open (`nativeOpenServerEncrypted`) and encrypted/key-epoch/
  format-version status getters are now wired into `android/jni` and the app:
  new stores use encrypted v2 with a Keystore-wrapped random volume key
  (`VolumeKeyStore`), erase clears the wrapped key and rotates the disk UUID,
  and existing legacy plaintext-v1 stores still open unencrypted with no
  automatic migration or mode fallback. Anchors and rekey remain implemented
  and tested in the storage engine (and v2 is used by the Windows vault) but
  are **not wired into** `android/jni`, `android/server`, or the Android app.
  The transport serves bounded
  concurrent connections
  (cap 16), dual-stack wildcard binds, monotonic offer/host clocks, and
  cancellable TLS/pairing reads; all 38 JNI exports catch Rust panics and host
  close removes transports atomically under the lifecycle lock. The debug APK
  was built in an earlier Linux environment and
  the user reports building the latest APK in GitHub Codespaces and running it
  on a physical phone (raw Gradle log not supplied); this host has no Android
  SDK/NDK or device, so the Android app Gradle/APK steps were not reproduced
  here, the latest Kotlin/Java edits including `VolumeKeyStore.kt` are
  **uncompiled here**, and the Android/JNI changes were not rebuilt as an NDK
  `.so` or tested through a JVM/device. Separately, the standalone
  `protocol/jvm-conformance` harness ran locally with OpenJDK 17.0.19 and the
  checked-in Gradle wrapper 9.8.2 (28 vectors PASS). `.github/workflows/ci.yml`
  (added 2026-12-20) defines local-equivalent Rust lint/tests/release, JVM
  conformance, and Android debug unit tests/debug-APK jobs, but has not run on
  GitHub-hosted runners yet (no workflow run or artifact exists).
- **Foreign script quarantine:** the root `install.sh` was a 61,586-byte
  unrelated Polygate Linux installer (SHA-256
  `6A970DF5417C0ABFF624380BBA8C1D1E2577028ED7B1FB811278CBC2CB7DF8DA`). It was
  never executed. It is preserved as `.txt` only in
  `installer/quarantine/foreign-polygate-install.sh.txt`; the root `install.sh`
  is now a safe local POSIX build/test helper.

## 2. Component status

| Component | Status | Evidence / gaps |
| --- | --- | --- |
| HDP v1 wire codec, payloads, framing | TESTED | 72 tests in `protocol/hdp` (unit 8, malformed 8, protocol 7, session 48, vectors 1); AUTH key/config types zeroize on drop |
| HDP session engine (sans-I/O) | TESTED | Handshake including `ERROR`/request-ID checks (`HandshakeRejected`/`AuthFailed`/`OpenRejected`), retries/dedup with bounded pinned cache + `BUSY` backpressure, `BlockWrite + BUSY` retry acceptance, cancel, close/reset (reset only in `SUSPENDED`), heartbeat, proposed AUTH with feature-bit enforcement and challenge replay, bounded `PARTIAL` reassembly with negotiated `max_payload` on logical payloads, transient errors uncached, response-flagged `DISCONNECT`/client `ERROR` rejection; AUTH key material (`AuthKey`/`ClientAuth`/`ServerAuth`) zeroizes on drop and is borrowed for proof work; independent AUTH review remains. Live reconnect resumes a suspended session with `SESSION_RESET` + bootstrap; AUTH runs only on a fresh session open (not repeated on reset; reconnect relies on pinned mutual TLS 1.3) |
| Kotlin/JVM vector conformance + fuzz targets | TESTED (harness); fuzz not re-run | `protocol/jvm-conformance` re-ran locally on 2026-12-20 with OpenJDK 17.0.19 and the checked-in Gradle wrapper 9.8.2: 28 HDP v1 vectors decoded/re-encoded PASS (`TEST_RESULTS.md` §9); fuzz crate/targets exist but sustained fuzzing was not re-run on this host; Android app Kotlin/Compose remains uncompiled |
| Block store v1 (plaintext) | TESTED | 55 storage-engine tests total; Linux/Windows Rust tests only, no device power-cut test |
| Block store v2 (AES-256-GCM) | TESTED (core) | 55 storage-engine tests total; encrypted data slots, journal payloads, and checkpoints; keyed HMAC-SHA256 superblocks; persisted monotonic nonce allocator with 65,536-sequence synced reservations and high-water recovery; Argon2id password KDF or raw/DPAPI key; optional external rollback-anchor APIs (`RollbackAnchor` / reference `AnchorFile`) and whole-store key-epoch `rekey_with_key`/`rekey_with_password`; `PendingFile` creation/rekey cleanup and ordered write/sync fault injection; used by Windows vault; encrypted create/open plus status wired to Android JNI/app (new stores) with a Keystore-wrapped volume key, legacy v1 stores still open unencrypted; anchors/rekey still not wired to Android; whole-file rollback residual risk |
| Android HDP server host + storage adapter | TESTED (host) | 5 server tests, 8 adapter tests; device runtime unverified |
| Android TLS 1.3 transport + pairing | TESTED (loopback) | 15 tests (unit 3 + loopback 12); bounded concurrent workers (cap 16), dual-stack wildcard bind (IPv6 preferred, IPv4 same port, IPv4 fallback), monotonic offer/host clocks, cancellable TLS/pairing reads with prompt shutdown, `session_gate` for one active HDP session; first-frame dispatch: fresh `HELLO` starts a new session (counts `total_sessions`), matching `SESSION_RESET` resumes a suspended `ServerHost` session without a new session/AUTH; stray reset rejected; with an active pairing offer an already-paired client's first four decrypted bytes are replayed for `HDXP`/`HDPX` dispatch so paired re-pairing and paired HDP reconnects both work; not tested on device |
| Android JNI boundary | TESTED (host) | 9 tests (unit 3 + host 6); all 38 `extern "system"` exports (21 host + 17 transport) wrapped in `guard_jni` panic containment (`IllegalStateException`, `native panic: ...`), host close atomic against transport start/registration, format-v2 `nativeOpenServerEncrypted` (trailing `byte[] volumeKey`, exact-32-byte validation before touching path, key copied into `Zeroizing<Vec<u8>>`, errors never include key bytes) and `nativeEncrypted`/`nativeKeyEpoch`/`nativeStoreFormatVersion` status getters, lints mirrored with `unsafe_code = "deny"` + wrapper-only `#[allow(unsafe_code)]`; no `Java_*` device/JVM tests, Android app Kotlin/Java uncompiled here |
| Android Compose app / foreground service | IMPLEMENTED (user-reported build/run; uncompiled here) | MainActivity redesigned (edge-to-edge/`safeDrawingPadding`, custom palette, read-only forces TRIM off, worker-thread polling/actions, sensitive clipboard on API 33+, Gaming guidance card, store-format/key-epoch rows and honest encryption/migration copy), `HyperDriveService` uses `allowTrim && !readOnly` and opens new stores encrypted v2 with a Keystore-wrapped volume key (`VolumeKeyStore`: AES-256-GCM alias `hyperdrive_volume_wrapping_key`, 62-byte blob + AAD `HDX-VOLUME-KEY-V1`), zeroes Java key in `finally`, legacy stores without a wrapped key still open plaintext v1 with no migration, erase clears key and rotates disk UUID; manifest `adjustResize`; user reports APK built in GitHub Codespaces and run on a physical phone (field-run log shows pairing + ACTIVE HDP connection over ADB forwarding; raw Gradle log/screenshots not supplied); no Android app Gradle/Kotlin compile on this host, no device Keystore/power-cut test |
| Shared secure transport | TESTED | 16 tests: TLS 1.3 pinning, identity import key-match verification and zeroizing bundle, pairing offers/requests with private fields and redacted `Debug`, per-IP/global pairing failure limiter, malformed/unsupported-version TLS pairing accounting, exporter AUTH |
| Shared frame I/O | TESTED | 2 tests |
| Shared control API | TESTED | 7 tests; `set_gaming_mode` and `set_iscsi` wire formats, `DriverBridgeStatus`/`IscsiStatus`/`IscsiMetrics`/`StatusReport` fields (default-compatible), rejects non-loopback endpoints before dialing; token handshake; redacted `Debug` for secrets and `RemoteReadResult`/`VaultReadResult` block data |
| Shared Windows ABI | TESTED | 8 tests; IOCTL code `0x0004D038`, envelope/packet/config/state/version layouts, overflow checks incl. `HDX_OP_WRITE`, 0.3.1 version/capabilities (later-pass 2026-12-30: `10749dd` bumped the ABI mirror/test from 0.3.0 to 0.3.1; targeted ABI test 8/8 passed) |
| Loopback iSCSI target (`windows/iscsi`) | TESTED (in-house loopback) + user-reported field run | 61 tests (45 unit + 16 loopback): framing/CRC32C, login/negotiation, CmdSN window, R2T/Data-Out, deferred commands, SCSI command set, unit attentions, Text/NOP/TMF/Logout/Reject, metrics. User field run (2026-12-19, `service.log` + diagnostics) shows real Windows iSCSI Initiator login/logout cycles, active 1 GiB session, 41,326 SCSI commands, reads/writes/2 flushes, zero protocol errors over ADB forwarding, and reports Disk Management/GPT/NTFS + CS 1.6; raw Disk Management/NTFS output, UNMAP/TRIM (`unmaps=0`), reconnect, Wi-Fi/tethering, and benchmarks unverified |
| Windows translator | TESTED | 8 tests against mock HDP server |
| Windows connection runtime | TESTED (loopback) | 5 tests: pinned TLS 1.3 + exporter AUTH, read/write/FUA/flush/unmap, wrong-pin rejection, heartbeat maintenance timeout, lazy `SESSION_RESET` reconnect with preserved session, honest in-flight failure, terminal reset rejection; single in-flight operation, no pipelining |
| Windows adaptive transport control | TESTED (core) | 11 tests; not wired to service |
| Windows bridge contract | TESTED (core) | 19 tests; separate from live driver bridge |
| Windows read/write-back cache | TESTED | 7 tests; durable-only eviction, `WriteBackFull`, LBA overflow checks, read invalidation |
| Windows encryption core | TESTED | 20 tests (unit 4, encryption 12, migration 4); live `EncryptionEngine`/format-v2 helpers remain at crate root; legacy `KeyHierarchy`/`Vault`/HKDF helpers moved to `windows/encryption/src/legacy.rs` (`hyperdrive_encryption::legacy`, no top-level re-export), implement `ZeroizeOnDrop`, and derive epoch keys with RFC 5869 HKDF-SHA256 (`HDX-DATA-KEY-SALT-V1` / `HDX-DATA-KEY-V1 || epoch_le`; changed vs earlier SHA-256 builds; in-memory/legacy helpers with no persisted derivation compatibility); migration controller not used by live vault |
| Windows DPAPI wrapper | TESTED | 2 tests on Windows; current-user DPAPI only |
| Windows service runtime + binaries | TESTED (host smoke) + user-reported field run | 36 tests (19 unit incl. 4 iSCSI backend + 5 control-server tests, 5 `iscsi`, 11 runtime, 1 legacy exported as `hyperdrive_service::legacy::Service`); control server enforces loopback binds, a 16-connection default cap, and per-peer/global invalid-token limits; runtime includes transport-loss suspension and lazy `SESSION_RESET` reconnect through a cuttable loopback proxy, plus driver-bridge reconnect; `--console`, iSCSI listener, and driver-bridge missing-device smokes pass. User field run used console mode (`127.0.0.1:47610` control API, ADB-forwarded phone, iSCSI active); SCM install/start, LocalSystem DPAPI/ACLs, real IOCTL exchange, and reproduction of real Initiator/NTFS use here not run. Later-pass note (2026-12-21): 42 service tests pass locally after the SCM `argv[0]` fix (`b9d8b84`), and on the disposable VM `HyperDriveXService` started as LocalSystem and the bridge opened the test-signed driver/`GET_VERSION` (ABI v1, 0.3.0); steady-state IOCTL/SCSI runtime, restart/DPAPI persistence, ACL capture, Driver Verifier, uninstall/reinstall, and production signing remain unverified (`TEST_RESULTS.md` sections 10.15-10.16). Second later-pass note (2026-12-21): control API `status` and restart/DPAPI persistence are now VM-verified (`9cbdca2a93a71cafa011079dd88db167`, same fingerprint, bridge active and reopened; section 10.17); effective ACLs showed inherited `Users:(I)(RX)` on `control.token`/`identity.dpapi`, and after the installer's post-start ACL tightening was rerun, `icacls` confirmed explicit Administrators/SYSTEM `(F)` + Users `(R)` on `control.token` and Administrators/SYSTEM `(F)` only on `identity.dpapi`, no inherited ACEs (`vault.key.dpapi` absent; section 10.18). Later-pass 2026-12-30: on the disposable VM the LocalSystem service served the test-only simulator, configured real driver 0.3.1 (2,621,440 blocks, read-write), completed real SCSI I/O/UNMAP through the bridge (`failed_requests=0`), and ran the positive ETW FPS monitor path (positive presents, clean stop, no auto-start; `TEST_RESULTS.md` sections 10.25-10.27). Production signing, Driver Verifier, hard power-cut, disconnect/cancel/saturation, uninstall/reinstall, real phone, and benchmarks remain unverified |
| Windows desktop app | TESTED (unit/UI smoke; VM launch verified) | Original row kept as historical: 11 unit tests, seven-section sidebar (incl. iSCSI Target with copied `iscsicli` commands), `wgpu`/DirectX 12 renderer, local launch smoke passes with window `HyperDrive X`, responsive, closes cleanly (367 workspace tests at the time), no automated UI integration tests, VM launch pending then (`TEST_RESULTS.md` section 10.19). Later-pass 2026-12-30: eight sections (adds Phone Resources and Game Optimizer/frame lab), 30 desktop tests (last full workspace run 415 passed), and the server-built desktop launched on the disposable VM and displayed live ETW FPS readings with Start/Stop/tab-leave cleanup (`TEST_RESULTS.md` sections 10.23-10.25). Real phone/mounted-disk UI path and external-game frame generation remain unverified |
| Test-only virtual phone simulator (`tools/virtual-phone`) | TESTED (host loopback + same-VM installed service) | 8 integration tests; host-side file-backed phone reusing `hyperdrive-android-transport`, `hyperdrive-server`, `hyperdrive-storage`, `hyperdrive-secure-transport`, and `hyperdrive-control-api`; auto-pair/connect via control API plus manual `HDX1:` offer, FUA write/flush/readback/UNMAP `--verify-io`, persistent v1/v2 store and paired fingerprints, PowerShell wrapper. Local loopback service smokes pass (`TEST_RESULTS.md` section 10.21). Later-pass note: on the disposable Windows 11 test VM, the simulator auto-paired/connected to the installed `HyperDriveXService` on `127.0.0.1:47610` (`ACTIVE`, session `4077812123131524211`) and `--verify-io` passed at LBA `2621439` (FUA write + flush, UNMAP readback all zeros; section 10.22). That is same-VM loopback control-API/simulator evidence only; installed service build revision was not confirmed. **Test-only custody:** plain-file identity/volume key, not Keystore/DPAPI; does not replace real-phone/APK/desktop-UI/SCSI verification |
| IOCTL ABI header | TESTED (mirror) | C header layout matches Rust sizes asserted in `shared/windows-abi` tests; driver minor 3 / ABI v1 unchanged |
| Storport miniport C source | TESTED (test-signed disposable VM) | Original 0.3.0 64-slot FIFO multi-queue source had MSVC stub compile + 327-check host harness. Later-pass notes: WDK build, test-only signing, install/start as `ROOT\HYPERDRIVEVMD\0000`, and service bridge open/`GET_VERSION` succeeded (2026-12-21; `TEST_RESULTS.md` sections 10.14 and 10.16). 2026-12-30 later pass: 0.3.1 adds VPD page `0xB2` + `READ CAPACITY(16)` LBPME/LBPRZ after real 0.3.0 TRIM failed (`StorageWMI 43022`); clean WDK `10.0.26100.0` Release|x64 build, test-signed install via `oem14.inf` after clean reboot, real GPT/NTFS disk persistence, ReTrim/UNMAP, post-trim I/O, chkdsk, and concurrent-copy hash checks passed (`TEST_RESULTS.md` sections 10.26-10.27). Driver Verifier, hard power-cut, disconnect/cancel/saturation, uninstall/reinstall cleanup, and production signing remain unverified |
| Driver INF / vcxproj / scripts / VM plan | TESTED (disposable VM, test-signed) | Original 0.3.0.0 INF checked by parser/non-admin guards. Later-pass notes: driver build/sign/install scripts and `install-service.ps1 -DriverBridge` ran elevated on the disposable VM (2026-12-21); 2026-12-30: `DriverVer=12/30/2026,0.3.1.0`, clean WDK build and test-signed `oem14.inf` install after timeout/reboot; old `oem12.inf` still staged. Full VM test matrix, full `install.ps1`, and uninstall/reinstall cleanup remain unverified |
| Installer scripts | IMPLEMENTED; UNVERIFIED | Parse + non-admin guard checked; never executed elevated. Later-pass note (2026-12-21): `installer\install-service.ps1 -DriverBridge` ran elevated and started the service on the disposable VM; full `install.ps1`, desktop deployment, and uninstall remain unverified. Second later-pass note (2026-12-21): VM ACL capture showed service-created `control.token`/`identity.dpapi` inherited `Users:(I)(RX)`; `install-service.ps1` now re-applies explicit post-start ACLs after startup, and a rerun on the VM confirmed Administrators/SYSTEM `(F)` + Users `(R)` on `control.token` and Administrators/SYSTEM `(F)` only on `identity.dpapi`, with no inherited ACEs (`vault.key.dpapi` absent; `TEST_RESULTS.md` section 10.18) |
| `.gitignore` | UPDATED | Ignores `/artifacts/` and `*.sys` |
| CI workflow | IMPLEMENTED; NOT YET RUN ON GITHUB | `.github/workflows/ci.yml`: `rust-lint` (Ubuntu fmt/clippy/golden-vector drift), `rust-test` matrix (Ubuntu tests exclude DPAPI-bound `hyperdrive-service`; Windows full 367 tests + Windows-only clippy + release build; both build release, Windows uploads unsigned test binaries for 7 days), `jvm-conformance` (Java 17 + Gradle wrapper), `android-debug-apk` (SDK 36/NDK fallback, cargo-ndk, 3 ABIs, `testDebugUnitTest` + `assembleDebug`, debug-signed `hyperdrive-debug-apk-testonly` artifact for 14 days). Locally: actionlint 1.7.12 + PyYAML parse pass, golden vectors byte-identical, standalone JVM conformance 28 vectors PASS; no GitHub-hosted run/artifact yet |

## 3. Tests on this host

`cargo test --workspace` on 2026-12-20: **367 passed, 0 failed** (43 test
harness invocations: 34 test binaries with tests + 9 empty unit/test targets,
and 18 doc-test suites; 0 ignored; 0 doc tests).

| Suite | Tests |
| --- | ---: |
| `hdp` (unit 8, malformed 8, protocol 7, session 48, vectors 1) | 72 |
| `hyperdrive-android` (unit 3 + JNI host 6) | 9 |
| `hyperdrive-android-transport` (unit 3 + loopback 10) | 13 |
| `hyperdrive-storage` (unit 13 + service 4 + store 38) | 55 |
| `hyperdrive-server` | 5 |
| `hyperdrive-bridge` (adapter + bridge) | 19 |
| `hyperdrive-cache` | 7 |
| `hyperdrive-control-api` | 7 |
| `hyperdrive-dpapi` | 2 |
| `hyperdrive-encryption` (unit 4 + encryption 12 + migration 4) | 20 |
| `hyperdrive-hdp-io` | 2 |
| `hyperdrive-iscsi` (unit 45 + loopback 16) | 61 |
| `hyperdrive-secure-transport` | 16 |
| `hyperdrive-service` (unit 19 + iscsi 5 + runtime 11 + legacy 1) | 36 |
| `hyperdrive-translator` | 8 |
| `hyperdrive-transport` | 11 |
| `hyperdrive-windows-abi` | 8 |
| `hyperdrive-windows-connection` | 5 |
| `hyperdrive-desktop` | 11 |
| **Total** | **367** |

Later-pass note (2026-12-21): `cargo test --workspace` now reports **375 passed,
0 failed** after adding two paired-client routing tests (`android/transport` now
15: unit 3 + loopback 12) and counting the 6 pre-existing
`windows/service/src/main.rs` tests omitted from the table above (service now
42: unit 19 + `src/main.rs` 6 + `iscsi` 5 + `runtime` 11 + `service` 1).
Targeted clippy for `hyperdrive-secure-transport` and
`hyperdrive-android-transport`, `cargo fmt --all -- --check`, and the full
workspace run passed; see `TEST_RESULTS.md` section 10.20. No release rebuild,
Android APK/device test, or VM rerun was done for this routing fix.

Later-pass note (2026-12-22): adding `tools/virtual-phone` (8 integration
tests, workspace now 20 crates) brings `cargo test --workspace` to **383
passed, 0 failed, 0 ignored**. `cargo fmt --all -- --check`, full workspace
clippy with `-D warnings`, and `cargo build --release -p hyperdrive-service -p
hyperdrive-virtual-phone` pass. Local loopback release smokes with the console
service and simulator verified auto-pair/connect `ACTIVE`, FUA
write/flush/readback/UNMAP verification, restart persistence/recovery, and the
wrapper's relative-path/manual/exit-code handling (`TEST_RESULTS.md` section
10.21). This adds host-side local evidence only; VM/phone/APK/SCSI/benchmark
items remain pending.

Later-pass note (2026-12-22, VM): on the disposable Windows 11 test VM, the
simulator's wrapper built the release binary (`1m 09s`) and auto-paired/
connected to the already-running installed `HyperDriveXService`
(`127.0.0.1:47610`, PID `3412`): state `ACTIVE`, session
`4077812123131524211`, remote disk `2621440` blocks of `4096` bytes, max request
`256`, read-write + TRIM, paired client fingerprint `6ebf82bb...` saved.
`--verify-io` passed at LBA `2621439` (FUA write + flush, committed sequence
`1`; UNMAP readback all zeros; `TEST_RESULTS.md` section 10.22). Same-VM
loopback control-API/simulator evidence only: no desktop UI/cross-machine
pairing, real phone/APK/Keystore/JNI, driver/SCSI/disk/NTFS/I/O/Driver Verifier,
VM restart recovery, or benchmarks, and the service binary was not confirmed
rebuilt from `82caf31` in this run.

Later-pass note (2026-12-30): adding `flate2` for PC-side gzip and the desktop
`phone_resources`/`frame_lab` modules brings the local workspace total to
**398 passed, 0 failed, 0 ignored**. `hyperdrive-desktop` has **26** unit tests:
`frame_lab` 5 (slot/interpolation planning, rate accumulation, skip accounting,
procedural source/format), `phone_resources` 8 (quota parsing, relative-path/
escape rejection, staging/collision handling, directory listing/create/delete
bounds, cache quota/eviction, copy/compress/decompress roundtrip, worker event
ordering/failures), and main 13 (including
`apply_theme_pins_custom_visuals_to_both_theme_slots`). `cargo fmt --all --
--check`, `cargo clippy --workspace --all-targets -- -D warnings`, and
`cargo test --workspace` pass. `cargo build --release -p hyperdrive-desktop`
produced `target/release/hyperdrive-desktop.exe` = 14,751,232 bytes, SHA-256
`9EAAE3EB883450BB5A132580D8EC65066049944E46748AF3C10BD791CAB2D689`;
service binaries were not rebuilt. Local UI smoke verified the dark/light
theme toggle, Game Optimizer frame lab at 2x/3x, and Phone Resources on
temporary PC folders; no real phone disk, live service, VM, Android build, or
external-game test was performed (`TEST_RESULTS.md` section 10.23).

Later-pass note (2026-12-30, FPS monitor and resource pass): the local
workspace total is **415 passed, 0 failed, 0 ignored**. `hyperdrive-desktop`
has **30** unit tests: `fps_monitor` 4 (formatting without inventing numbers,
sorting, status application/selection pruning, start/failure flags),
`frame_lab` 5, `phone_resources` 8, and main 13. Service library tests are 30
(incl. 11 `present_monitor` tests and `gaming_mode_shortens_idle_sleep_only_when_connected`)
and runtime integration tests are 12 (incl.
`fps_monitor_is_not_auto_started_and_reports_honest_status`). `cargo fmt --all
-- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and
`cargo test --workspace` pass; `cargo build --release -p hyperdrive-service -p
hyperdrive-desktop` produced service 2,980,352 bytes (SHA-256
`5DA6BE7625BEFAA0325D26CC94D904A6584662BFB598F22EAD18986C789A32F7`) and
desktop 14,846,464 bytes (SHA-256
`26BA0E05748ABF757E420A87D2CC6C05706E37433785E2F59A19DED51411F8B0`). Local
non-elevated console API smoke confirmed `fps_monitor_unavailable` (`access
denied (error 5)`), `last_error` surfacing, idempotent stop, no
`HyperDriveXFpsMonitor` ETW session left behind, and clean exit; local release
UI smoke showed the `Game FPS Monitor (ETW present cadence)` card, explanation/
limits, and disabled Start without status. The elevated/LocalSystem positive
ETW capture path, real-game FPS capture, and ETW resource cost remain
unverified (`TEST_RESULTS.md` section 10.24).

Additional 2026-12-20 CI/JVM validation:

- `protocol/jvm-conformance` ran locally through the checked-in Android Gradle
  wrapper (Gradle 9.8.2 downloaded) with OpenJDK 17.0.19:
  `PASS: 28 HDP v1 vectors decoded and re-encoded with the JVM CRC32C
  implementation`, `BUILD SUCCESSFUL in 2m 17s` (log
  `$env:TEMP\opencode\jvm-conformance-sub6.log`). This is the standalone
  Kotlin/JVM harness, not the Android app and not a GitHub-hosted run.
- `.github/workflows/ci.yml` passed `actionlint` v1.7.12 (temporary download)
  and Python 3.13 `yaml.safe_load`; the golden-vector check
  (`cargo run -q -p hdp --example gen_vectors`) matches
  `protocol/test_vectors/hdp_v1_vectors.json` byte-for-byte.
- No GitHub Actions run or artifact exists yet; Android SDK/NDK, app
  Kotlin/Compose compilation, Gradle Android tests, `.so`/APK build, and device
  tests remain unrun here.

Coverage added in the 2026-12-20 Android format-v2 JNI wiring and volume-key-flow
pass:

- `android/jni` 9 (+3): unit `encrypted_open_rejects_bad_key_length_before_touching_path`
  (empty/31/33-byte keys rejected with exact `NativeError::InvalidArgument`
  message, no key bytes in error, path untouched); host
  `encrypted_host_roundtrip_queries_and_mode_errors` (encrypted create/open,
  `is_encrypted`/epoch 1/format 2, FUA write + flush + reopen read, wrong-key
  `WrongKey`, legacy-open `Encrypted`, encrypted-open `NotEncrypted`, legacy
  status false/0/1) and `encrypted_create_refuses_existing_file_without_corrupting_store`
  (`AlreadyExists`, file bytes unchanged, store still readable).
- JNI exports 34→38: `nativeOpenServerEncrypted` (existing 12 args + trailing
  `byte[] volumeKey`), `nativeEncrypted`, `nativeKeyEpoch`,
  `nativeStoreFormatVersion`; `NativeBridge.java` mirrors all 38 names/
  descriptors (source audit only); `NativeHost::open_encrypted` added while
  `open`/`NativeOpenConfig`/`NativeError` behavior is preserved; `zeroize = "1.9"`
  added to `android/jni`.
- App flow (uncompiled here): `VolumeKeyStore.kt` Keystore AES-256-GCM volume-key
  wrapping (alias `hyperdrive_volume_wrapping_key`, prefs `hyperdrive_secrets`/
  `wrapped_volume_key`, 62-byte Base64 blob version 1 with 12-byte IV and
  32+16-byte ciphertext, AAD `HDX-VOLUME-KEY-V1`); `HyperDriveService.openHost`
  creates/loads wrapped key and calls `nativeOpenServerEncrypted`, zeroes the
  Java key in `finally`, and keeps legacy plaintext stores on the legacy path;
  `eraseStore` clears the wrapped key and rotates the disk UUID;
  `StorageFiles` adds `encrypted`/`keyEpoch`/`storeFormatVersion` fields and
  checked-commit UUID persistence; `MainActivity` adds store-format/key-epoch
  rows and honest copy.
- Limits: no Kotlin/Java compile, APK/NDK `.so` rebuild, JVM invocation of the
  38 exports, device Keystore/power-cut test, anchors/rekey UI, or v1→v2
  migration; Keystore may be software-backed and raw key material stays in
  process memory while open.

Coverage added in the 2026-12-20 format-v2 anchor/rekey/fault-injection and
legacy-isolation pass:

- `android/storage-engine` 55 (+16): unit 13 (+10: 2 anchor record/file tests +
  8 store tests using thread-local `file_io` write/sync fault injection for
  creation cleanup, torn/failed journal commit, checkpoint superblock A/B
  fallback, nonce reservation failure, conservative high-water recovery, and
  torn superblock A fallback); `tests/store.rs` 38 (+6: anchored plaintext and
  encrypted advance/rollback detection, missing/foreign/stale anchor
  rejection/forward-update, rekey key/password rotation with dirty overlay,
  trim, overlay-only LBA, epoch+1/salt/verifier/high-water continuation, old
  key rejection, and no-temp leftovers, plus plaintext/invalid-key rekey
  rejection without mutation). `service.rs` maps `RollbackDetected` /
  `AnchorMismatch` to `INTEGRITY_ERROR` (4 service tests unchanged).
  `AnchorFile` is a checksummed 84-byte `HDXANCH1` record with atomic
  temp+`sync_all`+rename replacement, not a hardware root of trust.
- `windows/encryption` 20 (unchanged): `KeyHierarchy`, `Vault`,
  `KeyHierarchyError`, `derive_data_key`, RFC 5869 HKDF helpers, and 4 unit
  tests moved to `windows/encryption/src/legacy.rs`, exported only through
  `hyperdrive_encryption::legacy` (no top-level re-export); live
  `EncryptionEngine`/format-v2 helpers stay in `lib.rs`.
- `windows/service` 36 (unchanged): synthetic `Service` moved to
  `windows/service/src/legacy.rs`, exported only through
  `hyperdrive_service::legacy::Service`; live runtime/vault/control-server
  modules untouched; `tests/service.rs` import updated.

Coverage added in the 2026-12-20 Android transport/JNI hardening pass:

- `android/transport` 13 (+8): 3 unit tests (monotonic offer epoch mapping and
  saturation, monotonic offer expiry under `PAIRING_TTL_MS`, loopback wake
  address mapping for unspecified IPv4/IPv6); 5 loopback tests (stalled TLS
  handshake does not block pairing/shutdown, stalled post-TLS pairing request
  does not block concurrent pairing/shutdown, active HDP session read while a
  second client pairs, `0.0.0.0:0` and `[::]:0` wildcard IPv4/IPv6 pairing
  probes, 16-connection cap saturation/rejection and recovery after stalled
  clients close).
- `android/jni` 6 (+2): panic payload formatting/`guard_jni` helper
  (`&'static str`, `String`, boxed payload, non-string fallback, normal
  passthrough) and deterministic host-close vs transport-start lifecycle race
  (close blocked on lifecycle lock while host is hidden, transport inserted
  during race removed/shut down by close, closed host rejects later starts).
  Existing 4 host tests unchanged.
- `shared/secure-transport` exports split pairing read/evaluate/write and
  cancellation-aware TLS/pairing reads; existing 16 tests unchanged.
- Behavior: bounded concurrent workers cap 16, IPv6-first dual-stack wildcard
  bind with IPv4 same-port/fallback, loopback self-connect shutdown wake,
  cancellable 100 ms polling slices under the 10 s I/O timeout, monotonic
  `OfferClock` anchored to caller `now_ms` plus monotonic host elapsed since
  start, pairing I/O outside the pair-lock, one active HDP session via
  `session_gate`; AUTH only on fresh `HELLO` (not `SESSION_RESET`). JNI
  `unsafe_code = "deny"` deviates from workspace `forbid` only by wrapper
  `#[allow(unsafe_code)]` required for `#[no_mangle]` on rustc 1.97.1.

Coverage added in the 2026-12-20 control-server hardening pass:

- `windows/service` unit 19 (+5): loopback-only bind validation, zero-limit
  config rejection, per-peer fixed-window limiting and recovery, shared global
  failure budget/recovery, and bounded tracked-peer pruning/oldest eviction.
- `windows/service` `tests/runtime.rs` 11 (+3): non-loopback rejection through
  `ControlServer::start`, two-connection saturation with busy response and
  permit release/recovery after a client drops, and invalid-token limiting with
  valid-token bypass and recovery after a short window.
- `ControlServerConfig` (exported from `hyperdrive-service`) defaults to 16
  connections, 5 failures per peer IP and 32 globally per 60 s, and 64 tracked
  peers; `start` keeps its existing signature and delegates to
  `start_with_config`. Validation and bind-address rejection happen before any
  bind/thread spawn. Malformed auth JSON is not counted; valid tokens are
  accepted first and never reset/extend failure windows. Loopback peers share
  `127.0.0.1`, so per-peer limiting is effectively host-wide, and no per-user
  authorization or leaked-valid-token protection exists.

Coverage added in the 2026-12-20 heartbeat/reconnect pass:

- `windows/connection` 5 (+3): auth/read/write/flush/unmap/reconnect, wrong-pin
  rejection, heartbeat-maintenance timeout + `SESSION_RESET` resume, honest
  in-flight failure with next-read reconnect, and terminal `ResetRejected`.
- `windows/service` runtime 8 (+1): proxy-cut transport loss suspends
  (`status`/`geometry`/`driver_config` unavailable), lazy `remote_read`
  reconnects with `SESSION_RESET`, preserves session ID and phone
  `total_sessions == 1`, and a second cut validates driver-packet lazy
  reconnect.
- `android/transport` 5 (+2): first-frame `HELLO` vs matching `SESSION_RESET`
  dispatch resumes the suspended `ServerHost` without a new session/AUTH;
  stray reset rejected.
- AUTH is per fresh session open; `SESSION_RESET` relies on pinned mutual TLS
  1.3. Reconnect is lazy (on next I/O/maintenance) and the service loop polls
  active heartbeats each tick; only loopback host tests cover this, not a real
  phone/field reconnect.

Coverage added in the 2026-12-20 secret-hygiene/HKDF/secure-transport pass:

- `hdp` unit 8: `auth_types_zeroize_on_drop`; `ClientAuth`/`ServerAuth` are no
  longer `Copy` and engines borrow configured keys; existing 48 session tests
  pass.
- `windows/encryption` 20 (+4 unit): RFC 5869 Case 1 HKDF-SHA256 PRK/OKM vectors,
  epoch-bound `derive_data_key` vectors for epochs 1 and 2, `ZeroizeOnDrop` for
  `EncryptionEngine`/`KeyHierarchy`/`Vault`, and key-hierarchy Debug redaction.
  (Later 2026-12-20 legacy-isolation pass: `KeyHierarchy`/`Vault`/HKDF helpers
  moved to `windows/encryption/src/legacy.rs` / `hyperdrive_encryption::legacy`;
  `EncryptionEngine` stays at the crate root; counts unchanged.)
- `shared/control-api` 7 (+1): `RemoteReadResult`/`VaultReadResult` `Debug`
  output prints `data: "<redacted>"`.
- `shared/secure-transport` 16 (net +5): `DeviceIdentity::from_der` rejects
  certificate/key mismatch and bad encodings; `PairingRequest`/`PairingOffer`
  private accessors and redacted `Debug`; per-IP 5-failure/30-second limiter
  (blocked address cannot consume offer, distinct-IP global limit of five,
  recovery after window); malformed and unsupported-version requests over TLS
  are counted and answered with the corresponding status.

Coverage added in the 2026-12-19 HDP hardening pass (71 `hdp` tests, 48
session):

- Handshake `ERROR` handling in `HELLO_SENT` (`HandshakeRejected`) and wrong
  request-ID failure; SESSION_OPEN error (`OpenRejected`); AUTH challenge
  wrong-request-ID failure.
- AUTH feature-bit rejection in client/server configuration and HELLO/AUTH
  feature enforcement; exporter label vs transcript domain unit test.
- Zero/overflow sequence failure with pending cleanup; wrong session ID
  rejected before sequence check; terminal-state frame rejection.
- Reassembled request/response above negotiated `max_payload` rejected on both
  sides; `SESSION_RESET` rejected in `ACTIVE`.
- Transient `TIMEOUT`/`TRANSPORT_ERROR` errors not cached, read and write
  retries re-executed; response-flagged `DISCONNECT`/`ERROR` rejected by server
  and `DISCONNECT` rejected by client.

Coverage added in the 2026-12-19 iSCSI pass:

- `windows/iscsi` (61 tests): login negotiation and error classes, CRC32C
  header/data digests and reject reasons, reserved fields and PDU limits,
  INQUIRY/VPD/REQUEST SENSE/REPORT LUNS/READ CAPACITY/MODE SENSE, read/write
  flows with immediate data and multiple R2Ts, Data-In flags and residual
  handling, deferred commands during an active write, Data-Out validation,
  data-digest recovery R2T, Text continuations and SendTargets, NOP-Out,
  TMF subset, Logout, read-only sense mapping, and metrics.
- Service (`tests/iscsi.rs`, 5 tests): control API toggle/persistence and
  listener lifecycle; boot failure reported without failing runtime and retry
  after the port is released; end-to-end 6-block FUA write over a loopback HDP
  phone harness with 4 KiB blocks, 4 KiB initiator MRDSL, 8 KiB MaxBurst,
  4 KiB FirstBurst, CRC32C both ways, R2T layout `(4096,8192)`, `(12288,8192)`,
  `(20480,4096)`, 6 Data-In PDUs (`F` every second, `S` last only), SYNC CACHE,
  24-byte UNMAP, metrics, logout, and phone-store verification; disconnected
  NOT READY `02/04/02`, reconnect UA `06/28/00`, no UA on disconnect; read-only
  export (`07/27/00`, MODE SENSE WP bit, phone store untouched).
- Control API (6 tests then; 7 now with read-result `Debug` redaction):
  `set_iscsi` wire format, `IscsiStatus`/`IscsiMetrics`
  round-trip, older status payload defaults, partial metrics tolerance.
- Desktop (11 tests): adds `iscsi_setup_commands_use_listen_endpoint_and_target`
  and iSCSI diagnostics lines.

Coverage added in the earlier upgrade pass (still present):

- HDP audit #2/#3: bounded pinned duplicate cache with `BUSY` backpressure and
  `BlockWrite + BUSY/NOT_READY` retry keeping the same request ID.
- Storage audit #4/#5: keyed superblock MAC with backup fallback, encrypted and
  AAD-bound checkpoints, durable nonce reservation/high-water recovery across
  superblocks/checkpoints/journal.
- Service/control/ABI: Gaming Mode config default/persistence and runtime
  toggle, driver-bridge diagnostics, malformed-packet `INVALID_REQUEST` salvage,
  `set_gaming_mode` wire format and default-compatible status decoding, version
  0.3.0/capability checks.
- Desktop: 10 helper-logic unit tests (timestamps, geometry validation, pattern
  builder cap, diagnostics, confirmations).
- Earlier low-risk fixes kept: control-api loopback-only dialing, `HDX_OP_WRITE`
  LBA overflow, Android `decode_txn` op-count allocation bound, cache
  durable-only eviction + `WriteBackFull` + invalidation.

## 4. Verified vs unverified (short form)

Verified on this host:

- `cargo fmt --all -- --check` clean.
- `cargo clippy --workspace --all-targets -- -D warnings` clean.
- `cargo test --workspace`: 367 passed, 0 failed (2026-12-20); later-pass
  note (2026-12-21): 375 passed, 0 failed after the paired-client routing fix
  (includes 6 pre-existing `windows/service/src/main.rs` tests omitted from the
  earlier summary; `TEST_RESULTS.md` section 10.20). Later-pass note
  (2026-12-22): **383 passed, 0 failed, 0 ignored** after adding the 8
  `tools/virtual-phone` integration tests (`TEST_RESULTS.md` section 10.21).
  Local loopback release smokes verified console service auto-pair/connect,
  FUA write/flush/readback/UNMAP verification, restart persistence, and wrapper
  manual/relative-path/exit-code behavior; test-only plain-file identity/key
  custody, not Keystore/DPAPI, and no VM/phone/APK/SCSI evidence. Later-pass
  note (2026-12-22, VM): on the disposable VM, the same simulator auto-paired/
  connected to the installed `HyperDriveXService` on `127.0.0.1:47610`
  (`ACTIVE`, session `4077812123131524211`) and passed FUA write + flush +
  readback and UNMAP-to-zero at LBA `2621439` (`TEST_RESULTS.md` section
  10.22). This is same-VM control-API/simulator evidence only, not desktop-UI/
  cross-machine pairing, real phone/APK/Keystore/JNI, driver/SCSI/Disk
  Management/NTFS/IOCTL/I/O/Driver Verifier, or benchmark evidence; the
  installed service binary revision was not confirmed.
- `cargo build --workspace --release` succeeds (service 2,899,968 bytes,
  SHA-256 `9E880B82930BE22358E6A4E04BEA1A1FC91B05817964DF0556774B02593D5666`;
  desktop 7,499,776 bytes, SHA-256
  `171BCF4F2695C09A20A0E7C91029538BEF3AD07B12BC4A97C0F0D1B53329B130`; local
  host JNI cdylib `hyperdrive_android.dll` 2,217,984 bytes, SHA-256
  `BBBD92770123321452AE3E03657D2B9522F051FF5EAEE6F4D5149D2CC08D27B3`, not an
  Android NDK `.so`).
- Binary smokes below (iSCSI console, default console, driver-bridge missing
  device, desktop launch) were run on the earlier 2,840,576-byte service build;
  they were not repeated on the HDP-hardening (2,845,184-byte), secret-hygiene
  (2,847,232-byte), heartbeat/reconnect (2,874,880-byte), control-server
  hardening (2,895,872-byte, SHA-256 `CBE8...`), Android transport/JNI
  hardening (2,895,872-byte, SHA-256 `0F4F...`), format-v2
  anchor/rekey/legacy-isolation (2,899,968-byte, SHA-256 `9E88...`), or
  Android format-v2 JNI wiring (service/desktop unchanged hashes; local cdylib
  2,217,984 bytes, SHA-256 `BBBD...`) rebuilds.
- Service iSCSI console smoke (`--console --data-dir <temp> --bind-addr
  127.0.0.1:0 --iscsi --iscsi-bind 127.0.0.1:0 --run-seconds 2`): exits 0,
  prints iSCSI listening banner, logs listener start/stop, keeps
  `iscsi_enabled=false` in `config.json`; default disabled smoke exits 0 with
  no iSCSI line.
- Service `--console --data-dir <temp> --bind-addr 127.0.0.1:0 --run-seconds 2`
  (2026-12-18): ready banner, creates `vault/`, `config.json`, `control.token`,
  `identity.dpapi`, `service.log`, exits 0.
- Fresh driver-bridge smoke: missing `ROOT\HYPERDRIVEVMD` logged (Windows IOCTL
  error 2), retry loop starts/stops cleanly, exit 0.
- Desktop launch smoke: alive after 4 s, window title `HyperDrive X`,
  responsive, clean close, exit code 0.
- PowerShell install/driver scripts: parser pass, non-admin guard exits 1.
- Driver C files (0.3.0): MSVC `/c /W4 /WX /D_AMD64_` syntax/warning check
  against hand-written stub WDK headers, plus host-side state-machine harness
  327 checks / 0 failures.
- CI workflow: `.github/workflows/ci.yml` passes actionlint 1.7.12 and Python
  YAML parsing; golden vector drift check is byte-identical; the standalone
  `protocol/jvm-conformance` harness passes all 28 vectors locally with
  OpenJDK 17.0.19 and Gradle wrapper 9.8.2. No GitHub-hosted run or uploaded
  artifact exists yet.
- 2026-12-30 later pass: `cargo fmt --all -- --check`, workspace clippy with
  `-D warnings`, and `cargo test --workspace` pass (**398 passed, 0 failed, 0
  ignored**; desktop 26), and `cargo build --release -p hyperdrive-desktop`
  produced `target/release/hyperdrive-desktop.exe` = 14,751,232 bytes
  (SHA-256
  `9EAAE3EB883450BB5A132580D8EC65066049944E46748AF3C10BD791CAB2D689`);
  service binaries were not rebuilt. Local automated UI smoke confirmed the
  dark/light palette and toggle, Game Optimizer/Frame Lab rendering and lab
  metrics (2x: displayed `60.0 FPS`, generated `30.0-30.2 FPS`, `6` skipped,
  `347 us` average; 3x on 60 Hz: displayed `60.0 FPS`, generated `60.5 FPS`,
  `232` skipped), and Phone Resources browse/compress/decompress/cache/select/
  delete-confirm on temporary PC folders. This does not verify a real phone
  disk, phone-side compression/cache protocol, USB/Wi-Fi phone path, live
  service integration, external-game frame generation, VM behavior, or
  production signing (`TEST_RESULTS.md` section 10.23).
- 2026-12-30 later pass (FPS monitor / resource): `cargo fmt --all -- --check`,
  workspace clippy with `-D warnings`, and `cargo test --workspace` pass
  (**415 passed, 0 failed, 0 ignored**; desktop 30). `cargo build --release -p
  hyperdrive-service -p hyperdrive-desktop` produced
  `target/release/hyperdrive-service.exe` = 2,980,352 bytes (SHA-256
  `5DA6BE7625BEFAA0325D26CC94D904A6584662BFB598F22EAD18986C789A32F7`) and
  `target/release/hyperdrive-desktop.exe` = 14,846,464 bytes (SHA-256
  `26BA0E05748ABF757E420A87D2CC6C05706E37433785E2F59A19DED51411F8B0`).
  Non-elevated console API smoke on an isolated temp data dir confirmed
  stopped/zero initial status, controlled `fps_monitor_unavailable` on start
  (`access denied (error 5): ETW real-time sessions require the LocalSystem
  service account or an elevated administrator`), `last_error` in subsequent
  status, idempotent stop, `logman query -ets HyperDriveXFpsMonitor` finding
  no session, and service exit 0. Release desktop UI smoke connected to that
  console service, opened Game Optimizer, and displayed the `Game FPS Monitor
  (ETW present cadence)` card with `IDLE`, explanation/limitations, and
  disabled Start when no status was available, without panic. This does not
  verify elevated/LocalSystem positive ETW capture, a real presenting game/app,
  real-game FPS comparison, ETW CPU/memory overhead, or any previously pending
  real-phone/APK/Keystore, mounted-disk, VM/driver/iSCSI/benchmark, production
  signing/HLK, or independent-review item (`TEST_RESULTS.md` section 10.24).
- 2026-12-30 later pass (disposable Windows 11 VM): the server-built
  LocalSystem service completed positive ETW captures for `msedge.exe`,
  `dwm.exe`, `hyperdrive-desktop.exe`, and `WindowsTerminal.exe`
  (`malformed=0`), stopped cleanly without leaking the session, and did not
  auto-start it after service restart; the VM desktop showed `RUNNING` with
  live readings (`msedge.exe 32.17 FPS`, `dwm.exe 26.45 FPS`) and verified
  Start/Stop/tab-leave cleanup (`TEST_RESULTS.md` section 10.25). `HyperDriveVmd`
  0.3.1 (commit `10749dd`: VPD page `0xB2` + `READ CAPACITY(16)` LBPME/LBPRZ)
  built cleanly with WDK `10.0.26100.0`, was test-signed (disposable cert
  `76DF2EA267FA305341397C93C45F47F2EB91272D` only), loaded as `oem14.inf` after
  a clean reboot, served a 10 GiB GPT disk with NTFS `E:` and preserved an
  existing file hash across the reboot/driver replacement
  (`TEST_RESULTS.md` section 10.26). `Optimize-Volume -ReTrim` completed 100%
  (`Allocations trimmed = 8`, `7.96 GB`), bridge requests completed with
  `failed_requests=0`, backend allocation fell `17968 -> 9777` blocks after
  reconnect, post-trim 4 MiB write/flush/read matched, `chkdsk E: /scan` was
  clean, and a 16-file `robocopy /MT:8` hash check passed
  (`TEST_RESULTS.md` section 10.27). Framework limits: test-only simulator
  backend (plain-file custody), test-signed disposable VM only, clean reboot
  not hard power cut, no throughput benchmark; Driver Verifier, mid-I/O
  disconnect/cancel/saturation, uninstall/reinstall cleanup, production
  signing/HLK, real phone, real iSCSI raw evidence/benchmarks, and independent
  security review remain pending.

User-reported field run (2026-12-19; not reproduced here, evidence =
supplied `service.log` + diagnostics):

- Console-mode service, 1 GiB phone store (`262144 × 4096`), ADB forwarding to
  `127.0.0.1:41443`, iSCSI target `127.0.0.1:3260`
  (`iqn.2026-01.local.hyperdrive:disk0`), `active_sessions=1`, `logins=3`,
  `logouts=2`, `commands=57110`, `scsi_commands=41326`, `reads=27721`,
  `writes=13222`, `flushes=2`, `unmaps=0`, `bytes_read=1472245760`,
  `bytes_written=1466130432`, `rejected_logins=0`, `protocol_errors=0`.
  `allocated_blocks=0` is the connect-time bootstrap snapshot.
- User reports Disk Management/GPT/NTFS, installing Counter-Strike 1.6 on the
  disk, and launching it at "106+ FPS" (anecdotal game runtime, not a storage
  benchmark). Raw Disk Management/NTFS/`iscsicli` output, TRIM (`unmaps=0`),
  read-only export, reconnect, Wi-Fi/tethering, SCM install, and any benchmark
  were not supplied. Vault, Gaming Mode, and driver bridge were unused.

Unverified (must not be claimed as verified on this host; this 2026-12-20 list is
retained as historical, with later-pass notes appended inline and above):

- Reproduction of the field run here and raw Microsoft `iscsicli`
  (`QAddTargetPortal`/`QAddTarget`/`QLoginTarget`/`SessionList`/`LogoutTarget`),
  Disk Management online/GPT, `Get-Disk`/`Get-Volume`, NTFS format/mount, and
  drive-letter I/O output.
- UNMAP/TRIM through NTFS (`unmaps=0`), read-only export, disconnect/reconnect
  mid-mount, and any iSCSI benchmark (copy timing, `diskspd`, IOPS/latency).
- Real WDK compile/link, Inf2Cat, signing, `pnputil`/`UpdateDriverForPlugAndPlayDevicesW`
  install, device bind, or any SCSI/IOCTL exchange with `HyperDriveVmd`.
- SCM installation/start of `HyperDriveXService` as LocalSystem, service ACLs,
  installer scripts elevated end-to-end. (Later-pass note 2026-12-21: SCM
  registration as LocalSystem succeeded on the disposable VM, but start failed
  on SCM `argv[0]`; fix is local-only and VM re-verification is pending;
  `TEST_RESULTS.md` section 10.15.) Later-pass update (2026-12-21): after
  `b9d8b84`, `install-service.ps1 -DriverBridge` started the service as
  LocalSystem on the VM (`Running`/`Automatic`), and `service.log` shows
  runtime init, control API listening, bridge loop start, and `opened driver
  ROOT\HYPERDRIVEVMD` with ABI v1/driver 0.3.0/max 256 blocks/64 in
  flight/capabilities `0xF` (`TEST_RESULTS.md` section 10.16). Control-API
  status, live pending/state polls, restart/DPAPI persistence, actual ACL
  capture, SCSI/IOCTL runtime, Driver Verifier, and uninstall/reinstall remain
  unverified.
- Reproduction of a real control-API session from desktop against running
  service + phone on this host (loopback tests exist; field log shows the pair/
  connect + control API working, with two token rejections before success).
- Android app Kotlin/Compose compile, Gradle Android unit tests, and APK build
  on this host (latest Kotlin/Java edits including `VolumeKeyStore.kt`,
  `MainActivity.kt`, `HyperDriveService.kt`, and `NativeBridge.java` are
  uncompiled here; the standalone `protocol/jvm-conformance` harness did run,
  see section 3), Android build logs, device screenshots, Keystore (identity
  and volume-key wrapping), foreground-service lifecycle, legacy plaintext-v1
  compatibility, power-cut behavior, and real JVM/device invocation of the 38
  JNI exports.
- GitHub-hosted CI runs, status checks, or workflow artifacts (the workflow
  file exists and is locally validated only).
- Real two-device network sessions over Wi-Fi/tethering; the field run used ADB
  forwarding. Locally only Rust loopback tests and an earlier historical
  real-device run recorded in the audit exist.
- Gaming Mode/driver/queue performance, timeout/reset/surprise removal through
  the driver, Driver Verifier, HLK, sustained fuzzing, independent security
  review.
- ARM64 driver build; Microsoft production signing.
- Real WDK build progress (2026-12-20): a disposable Windows 11 VM now has VS
  2022 Build Tools, Windows SDK `10.0.26100.0`, WDK `10.1.26100.6584`, the
  `WindowsKernelModeDriver10.0` toolset, and Spectre-mitigated runtimes. The
  first `build-driver.ps1` run reached MSVC but failed with
  `C1083: ntddk.h` because `WDKBuildFolder` evaluated to `10.0` while the WDK
  targets live under `build\10.0.26100.0`; the script now discovers that
  folder and passes `WDKContentRoot`/`WDKBuildFolder` to MSBuild. A second VM
  run (`04c4f65`) got past the include failure but stopped in
  `WindowsDriver.common.targets` with `MSB4086` because
  `TargetPlatformVersion_CO` was empty: PowerShell 5.1 dropped the trailing
  backslash from `WDKContentRoot`, so `WindowsDriver.Default.props` was not
  imported. The script now doubles the trailing backslash in the PowerShell
  argument so MSBuild receives one; locally validated only with PowerShell
  parser checks and an MSBuild argument probe (no local WDK toolset). The
  corrected script has not been rerun on the VM yet, so no
  `.sys`/`.inf`/`.cat` exists and the driver build remains unverified (details
  in `TEST_RESULTS.md` section 10.1). A third VM run (after `d916fab`) passed
  the props import but failed in `ValidateDriverProperties` with "A WDK
  corresponding to target version '10.0.26100.0' was not found" because the
  project's shorthand `WindowsTargetPlatformVersion=10.0` made the WDK
  `MatchingWdkPresent` check look for `Include\10.0\km\ntddk.h` before VS
  expanded the version to `10.0.26100.0`. The stale property was removed from
  `HyperDriveVmd.vcxproj` so the WDK resolves the full installed SDK/WDK pair
  (local MSBuild probes of the ordering only). The corrected project had not
  been rebuilt on the VM yet, so at that point there were still no driver
  artifacts, signing, install, or runtime evidence (`TEST_RESULTS.md` section
  10.2). A fourth VM run after `0b03d3a` compiled `driver.c`/`scsi.c`/
  `service.c`, linked `artifacts\driver\Release\x64\HyperDriveVmd.sys`, and
  WDK Inf2Cat reported `Signability test complete. Errors: None Warnings:
  None` with `Catalog generation complete.` at
  `artifacts\driver\Release\x64\HyperDriveVmd\hyperdrivevmd.cat`; DrvCat set
  `WdkVersion: 10.0.26100.0` and `WdkAssemblyVersion: 10.0.26100.6584`. The
  script still exited 1 because (a) 32-bit MSBuild made `DPVerifierTask` log
  `Unable to load DLL 'x86\InfVerif.dll'` while MSBuild returned 0 (the WDK
  package ships x64/arm64 `InfVerif.dll` only), (b) the script checked/search
  the flat OutDir/obj while WDK `PackageDir` is `OutDir\HyperDriveVmd\`, and
  (c) its direct Inf2Cat fallback passed `/os:10_X64,10_ARM64`, which Inf2Cat
  rejected (`Operating systems parameter invalid.`). `build-driver.ps1` now
  prefers Visual Studio's amd64 `MSBuild.exe`, checks the MSBuild file log for
  `INF verification exception`, verifies/hashes the WDK package folder's
  `.sys`/`.inf`/`.cat`, stops overwriting the stamped INF with the raw source
  INF, and uses `10_x64`/`Server10_arm64` for a direct Inf2Cat fallback;
  install/sign discovery now requires complete packages with sibling
  `.sys`/`.cat`. Locally only PowerShell AST checks, an MSBuild file-logger
  probe, and a missing-WDK dry run passed; the corrected scripts have not been
  rerun on the VM. There is still no clean script exit, recorded artifact
  sizes/SHA-256, or `dumpbin /imports` evidence, and no signing, install, or
  runtime evidence; Secure Boot remains enabled and test signing is not
  enabled (`TEST_RESULTS.md` section 10.3). A fifth VM run after `90d749d`
  completed the documented unsigned Release|x64 build cleanly (exit 0): amd64
  MSBuild logged no `INF verification exception`, compiled and linked the
  driver, Inf2Cat reported `Signability test complete. Errors: None Warnings:
  None` and generated the catalog, and the script verified and hashed the
  package files under `artifacts\driver\Release\x64\HyperDriveVmd\`:
  `HyperDriveVmd.sys` 22528 bytes SHA256
  `077425E07B53D39548BC6A92541C50689CA07B84FE0B262E969DC7DD1D88FEE2`,
  `HyperDriveVmd.inf` 2413 bytes SHA256
  `FCA49D89859275169A1BAD6C9CE8B35816F63D6086E6E336D657DD542CA3B494`,
  `HyperDriveVmd.cat` 1322 bytes SHA256
  `0B5460D27A33261A40A370A383C7C1F43BB1394AD8DCFA5FAAE8689FC19AA952`.
  The toolset preflight probe was then tightened locally to prefer the active
  Platform's toolset directory. Still unverified: `dumpbin /imports` and
  headers capture, test-signing the catalog, disabling Secure Boot/enabling
  test signing, driver installation, Driver Verifier, and runtime behavior
  (`TEST_RESULTS.md` section 10.4). The artifacts are unsigned; Secure Boot
  remains enabled and test signing is not enabled.
- **Driver binary inspection (2026-12-20 later pass, after pulling
  `a815276`):** on the same VM, inspection of the unchanged section 10.4
  package artifacts (`HyperDriveVmd.sys` SHA-256
  `077425E07B53D39548BC6A92541C50689CA07B84FE0B262E969DC7DD1D88FEE2`; no
  rebuild) reported `8664 machine (x64)`, OS/image/subsystem version `10.00`,
  and native subsystem. `dumpbin /imports` listed only `storport.sys`
  (`StorPortInitialize`, `StorPortNotification`, `StorPortExtendedFunction`,
  `StorPortSetDeviceQueueDepth`) and `ntoskrnl.exe` (`KeReleaseSpinLock`,
  `KeAcquireSpinLockRaiseToDpc`, `KeInitializeSpinLock`), with no NDIS, WDF,
  WinSock, or TLS imports. `Get-AuthenticodeSignature` returned
  `Status: NotSigned` and an empty `SignerCertificate` for both `.sys` and
  `.cat`. Catalog signing, test signing, Secure Boot changes, installation,
  Driver Verifier, and runtime tests remain unverified (`TEST_RESULTS.md`
  section 10.5); Secure Boot remains enabled and test signing is not enabled.
- **Test signing and test catalog signature (2026-12-21 later pass):** in the
  disposable Azure-hosted Windows 11 VM, Secure Boot was disabled (Azure
  security type remains `Trusted launch`), `bcdedit` reports `testsigning Yes`
  (`Confirm-SecureBootUEFI` returned `False`), and
  `driver\sign-driver-test.ps1` (hardened to use `certutil -addstore -f` and
  `signtool /sm /s My`) test-signed `HyperDriveVmd.cat` with disposable
  certificate thumbprint `6757CFE95F9512E6A6348F3A19DA8F1EEC489F78`.
  `signtool verify /pa /v` reported `Successfully verified` with 0 warnings
  and 0 errors. The signed catalog is 2664 bytes with raw file SHA-256
  `DAAB26B1B0EA89F0C9F1183807037973060CFD4197BA3B392840616C54A3D20C`
  (`Get-FileHash`; `Get-AuthenticodeSignature` `Valid`); `signtool`'s
  `Hash of file (sha256)` line (`89F37D...`) is not the raw file hash. This is
  a test-only self-signed catalog, not Microsoft production signing. Driver
  installation, Driver Verifier, and runtime tests remain unverified
  (`TEST_RESULTS.md` sections 10.9 and 10.10).
- **Test-signed install attempt (2026-12-21 later pass):** `install-driver.ps1`
  staged the signed package as `oem12.inf` (`pnputil /add-driver` succeeded),
  then failed in `UpdateDriverForPlugAndPlayDevicesW` for
  `ROOT\HYPERDRIVEVMD` with Win32 error `-536870389` (`0xE000020B`). That code
  is Windows SDK `setupapi.h` `ERROR_NO_SUCH_DEVINST`: no existing device
  matched the hardware ID, because the old installer never created the
  root-enumerated devnode before calling the update API. The installer was
  fixed to create the node with `SetupDiCreateDeviceInfo` +
  `DIF_REGISTERDEVICE` and retry binding; local parse/C# compile passed, but
  the fixed installer has not yet been rerun on the VM. Driver installation,
  Driver Verifier, and runtime tests remain unverified (`TEST_RESULTS.md`
  sections 10.10 and 10.11).
- **Misnamed root node fix (2026-12-21 later pass):** the rerun created a root
  node with class name `SCSIAdapter` as its device ID instead of
  `HYPERDRIVEVMD`, so `UpdateDriverForPlugAndPlayDevicesW` succeeded on the
  hardware-ID match but no `ROOT\HYPERDRIVEVMD\0000` instance appeared.
  `install-driver.ps1` now passes `HYPERDRIVEVMD` as `DeviceName` and removes
  any present instance whose hardware ID matches `ROOT\HYPERDRIVEVMD` but
  whose instance ID is outside `ROOT\HYPERDRIVEVMD\*` before binding. Local
  parse/compile/enumeration passed; VM rerun is pending (`TEST_RESULTS.md`
  section 10.12). Driver installation, Driver Verifier, and runtime tests
  remain unverified.
- **Misnamed node confirmed started; stale helper fixed (2026-12-21 later
  pass):** the next rerun hit a stale `HyperDriveDeviceApi` type already loaded
  in the same PowerShell session, so `FindPresentInstancesByHardwareId` was
  missing and cleanup did not run. `pnputil /enum-devices /class SCSIAdapter`
  confirmed `ROOT\SCSIADAPTER\0000` exists with description `HyperDrive X
  Virtual Disk Adapter`, `Status: Started`, and `Driver Name: oem12.inf`; it is
  the misnamed node and cannot be opened as `ROOT\HYPERDRIVEVMD`. The inline
  helper class is now `HyperDriveDeviceApiV2` so a pulled script compiles a
  fresh type even in an old session. Local parse/compile/enumeration passed;
  VM rerun is pending (`TEST_RESULTS.md` section 10.13). Driver installation,
  Driver Verifier, and runtime tests remain unverified.
- **Test-signed driver installed and started (2026-12-21 later pass):** after
  pulling `3cbff38`, `install-driver.ps1` removed misnamed
  `ROOT\SCSIADAPTER\0000`, created `ROOT\HYPERDRIVEVMD\0000` with root device
  ID `HYPERDRIVEVMD`, bound the staged test-signed `oem12.inf` package, and
  verified `status=OK class=SCSIAdapter name=HyperDrive X Virtual Disk
  Adapter`. `Get-PnpDevice` reported `Status: OK`, `Problem: CM_PROB_NONE`;
  `pnputil /enum-devices /class SCSIAdapter` reported `Status: Started`,
  `Driver Name: oem12.inf`, and no misnamed node. This is disposable-VM
  test-signed install evidence only, not production signing. Service install
  with `-DriverBridge`, driver-open verification, SCSI/IOCTL/runtime tests,
  Driver Verifier, and uninstall/reinstall remain pending (`TEST_RESULTS.md`
  section 10.14).
- **First SCM service install on VM; startup failed on SCM `argv[0]` (2026-12-21
  later pass):** after pulling `a769619` and building release binaries on the
  disposable VM, `installer\install-service.ps1 -DriverBridge` prepared the
  ProgramData config/ACL, copied `hyperdrive-service.exe`
  (`DE41911A...90FBCFFF`), and registered `HyperDriveXService` as LocalSystem
  auto-start (`sc.exe qc`, event `7045`). `Start-Service`/`sc start` then
  failed with state `STOP_PENDING`, `WIN32_EXIT_CODE 1066`,
  `SERVICE_EXIT_CODE 1`, SCM events `7036` running/stopped and `7024`
  "Incorrect function"; no `service.log` or vault/identity files were created
  and `C:\ProgramData\HyperDriveX` contained only `config.json`. The same
  installed binary succeeded in `--console` mode with a temp data directory
  (control API `127.0.0.1:50676`, `vault/`, `control.token`, `identity.dpapi`,
  `service.log`, exit 0). Cause: SCM passes the service name as
  `ServiceMain` `argv[0]`, and `Options::parse` rejected
  `HyperDriveXService` as an unknown CLI argument before runtime init. Locally
  `scm_cli_arguments()` now drops that first SCM argument while preserving
  later args and carries binPath process options (such as custom `--data-dir`)
  into service mode, startup errors append to `service-error.log` +
  best-effort Application Event Log `1001`, and `install-service.ps1` prints
  `service-error.log` on failure. 6 new bin tests (42 service tests total),
  fmt, clippy, PowerShell parse, and local release build
  (`41DE22D1...C71F0D`, 2,905,088 bytes) passed. VM
  rebuild/reinstall/start and bridge runtime verification remain pending
  (`TEST_RESULTS.md` section 10.15).
- **SCM service running as LocalSystem; real driver opened (2026-12-21 later
  pass):** after pulling `b9d8b84` and rebuilding `hyperdrive-service` and
  `hyperdrive-desktop` on the disposable VM (~13.24s),
  `installer\install-service.ps1 -DriverBridge` copied the VM-built binary to
  `C:\Program Files\HyperDriveX\hyperdrive-service.exe` (SHA-256
  `2CF01CAD6FB2C93E9F4D1F816D9AE624A4600C432D3EF73AFFE5481D9520D8C8`;
  different from the local release hash, not claimed byte-identical),
  configured `driver_bridge: true` in `C:\ProgramData\HyperDriveX\config.json`,
  and left `HyperDriveXService` `Running`/`Automatic`. `service.log` showed
  runtime starting (0.1.0), a generated and DPAPI-protected new identity
  `9cbdca2a93a71cafa011079dd88db167`, control API listening on
  `127.0.0.1:47610`, `driver bridge loop starting`, and `opened driver
  ROOT\HYPERDRIVEVMD (ABI v1, driver 0.3.0, max 256 blocks, 64 in flight,
  capabilities 0xF)`. No `service-error.log` output appeared and the five
  logged lines had no bridge/runtime warnings. Still unverified: control API
  `status`/`driver_bridge` counters, steady-state
  `GET_PENDING_REQUEST`/`QUERY_DEVICE_STATE` polling, DPAPI identity
  unprotect/persistence across service restart, actual ACL capture, phone
  pairing/connection and `CONFIGURE_DEVICE`, SCSI disk appearance/I/O/flush/
  UNMAP, Driver Verifier, uninstall/reinstall, and benchmarks
  (`TEST_RESULTS.md` section 10.16).

## 5. Remaining high-priority work

1. Complete iSCSI evidence collection: capture raw `iscsicli SessionList` /
   Disk Management / `Get-Disk` / `Get-Volume`, copy + SHA-256 timing,
   `Write-VolumeCache`, `Optimize-Volume -ReTrim` and confirm `unmaps` increases,
   read-only export, phone disconnect/reconnect mid-mount, logout/target-off,
   Wi-Fi/USB tethering, SCM-installed service, and `diskspd` benchmarks. The
   2026-12-19 user field run already reports Disk Management/GPT/NTFS + CS 1.6
   over ADB forwarding and shows an active session, 41,326 SCSI commands,
   reads/writes/2 flushes, and zero protocol errors in `service.log` +
   diagnostics. No test-signed driver or Secure Boot change is involved.
2. Build/sign/install/VM-test `HyperDriveVmd` 0.3.1 in a disposable Windows 11
   VM (WDK + Driver Verifier) and verify Disk Management / partition / NTFS /
   flush / unmap / queue depth 64 / timeout / reset / surprise removal.
   (2026-12-30 later pass: 0.3.1 built with WDK `10.0.26100.0`, was test-signed
   and loaded via `oem14.inf` after a clean reboot, and functional GPT/NTFS
   persistence, TRIM/UNMAP, post-trim I/O, `chkdsk`, and concurrent-copy hash
   checks passed against the test-only simulator; Driver Verifier, hard power
   cut, mid-I/O disconnect/cancel/saturation, uninstall/reinstall cleanup, and
   production signing remain pending; `TEST_RESULTS.md` sections 10.26-10.27.)
3. Install the service via `install.ps1` on an elevated test VM, verify SCM
   start as LocalSystem, DPAPI custody under the service account, ACLs, and
   desktop-to-service control round-trip; verify the driver bridge against the
   real driver (IOCTL exchange) and benchmark Gaming Mode's yield tradeoff.
   (2026-12-21 later pass: `install-service.ps1 -DriverBridge` started
   `HyperDriveXService` as LocalSystem on the VM and the bridge opened the real
   driver/returned `GET_VERSION`; the full `install.ps1` elevated run, DPAPI
   restart persistence, ACL capture, steady-state IOCTL/SCSI exchange,
   desktop-to-service round-trip, and Gaming Mode benchmark remain pending;
   `TEST_RESULTS.md` section 10.16.) Second later-pass update (2026-12-21):
   control-API `status` and restart/DPAPI persistence succeeded on the VM
   (identical identity/fingerprint, bridge reopened, `service-error.log`
   absent), and effective ACLs were captured (`Users:(I)(RX)` on fresh
   `control.token`/`identity.dpapi`); after the installer's post-start ACL
   tightening was rerun, `icacls` confirmed explicit Administrators/SYSTEM
   `(F)` + Users `(R)` on `control.token` and Administrators/SYSTEM `(F)` only
   on `identity.dpapi` with no inherited ACEs (`vault.key.dpapi` absent,
   unverified), while full `install.ps1`, steady-state phone-driven IOCTL/SCSI
   exchange, desktop-to-service UI round-trip, and Gaming Mode benchmark remain
   pending (`TEST_RESULTS.md` sections 10.17-10.18). Latest later-pass
   (2026-12-30): the full `install.ps1` still was not run end-to-end; the
   bridge served real SCSI I/O/UNMAP with `failed_requests=0` and the VM
   desktop/ETW path was verified, while Gaming Mode CPU/latency remains
   unmeasured (`TEST_RESULTS.md` sections 10.25-10.27).
4. Fix remaining open audit risks: remaining Android app
   lifecycle/start-button/`PairingStore` issues, uncompiled Kotlin/Java,
   encrypted-store device behavior, and device tests; independent AUTH/pairing
   review.
   Per-user control authorization and protection for a leaked valid token
   remain open (with loopback peers sharing `127.0.0.1`, the per-peer limit is
   effectively host-wide). (The 2026-12-20 Android format-v2 JNI wiring pass
   added encrypted create/open and status exports, host tests, and the
   Keystore-wrapped volume-key app flow for new stores while keeping legacy v1
   stores unencrypted. Earlier passes added format-v2 anchored rollback APIs
   with reference `AnchorFile`, whole-store `rekey_with_key`/`rekey_with_password`,
   `PendingFile` cleanup, ordered write/sync fault-injection tests, legacy
   helper isolation, Android transport/JNI hardening, heartbeat/reconnect,
   secret hygiene/HKDF, and control-server limits.)
5. Wire anchored rollback detection and rekey into Android JNI/UI with a
   hardware-backed monotonic anchor (e.g. Keystore/secure element), implement
   explicit v1→v2 migration, compile the updated Kotlin/Java with Gradle, and
   test encrypted stores on devices.
6. Run Android device/emulator tests, real two-machine tests, fault injection,
   benchmarks (`diskspd`/`fio`/`iperf3`), sustained fuzzing, and an independent
   security review.
7. Complete the first GitHub Actions run of `.github/workflows/ci.yml` on
   GitHub-hosted runners and record job/artifact evidence; fix any
   environment-specific failures (SDK/NDK/Gradle/Linux test exclusion). Only
   then add dependency/secret scanning and signing jobs. Do not present the
   debug APK or unsigned workflow binaries as production releases.

Later-pass note (2026-12-22): the new **test-only** virtual phone simulator
(`tools/virtual-phone` + `scripts/virtual-phone.ps1`) provides local host-side
service pairing/connect/remote-I/O coverage (383 workspace tests; local
loopback smokes in `TEST_RESULTS.md` section 10.21), but it does not close the
real Android app/Keystore/APK, VM pairing/`CONFIGURE_DEVICE`/SCSI/NTFS, Driver
Verifier, real iSCSI Initiator, benchmark, production signing, HLK/update, or
independent security-review items above. Its file-backed identity and volume
key are explicitly test-only custody. Later-pass note (2026-12-22, VM): a
same-VM simulator run against the installed `HyperDriveXService` on
`127.0.0.1:47610` established `ACTIVE` control-API pair/connect and passed
FUA write + flush + readback plus UNMAP-to-zero remote verification
(`TEST_RESULTS.md` section 10.22); it is control-API/simulator evidence only
and does not close any real-phone/APK/Keystore/JNI, desktop-UI/cross-machine,
driver-bridge/SCSI/NTFS/I/O/Driver Verifier, benchmark, production signing,
HLK/update, or independent-review item above. Later-pass note (2026-12-30):
Phone Resources and the Game Optimizer frame lab are local desktop features
only; still pending are validation of Phone Resources on a real mounted phone
disk over USB/Wi-Fi (Windows sharing/locking, I/O errors, power loss, and
performance), any phone-side compression/cache protocol or Android APK work
(not implemented), frame-lab measurements on other hardware/VM, real-service/
real-phone desktop tests, and all previously listed phone/APK/Keystore,
VM/driver/SCSI/IOCTL, real Microsoft iSCSI Initiator/benchmark, production
signing/HLK/update, and independent security-review items. External-game
frame generation, capture/injection, and anti-cheat bypass remain out of scope
and must not be claimed (`TEST_RESULTS.md` section 10.23). Later-pass note
(2026-12-30): the service-side ETW FPS monitor and Gaming Mode 1 ms cooperative
sleep are implemented and locally tested at the unit/API/non-elevated-failure
level (`TEST_RESULTS.md` section 10.24); still pending are elevated/LocalSystem
positive ETW capture with a real DXGI/D3D9 presenting app/game, real-game FPS
comparison, ETW CPU/memory overhead, and all previously listed phone/APK/
Keystore, mounted-disk, VM/driver/SCSI/I/O/Driver Verifier, real Microsoft
iSCSI Initiator/benchmark, production signing/HLK/update, and independent
security-review items. No fake FPS, frame generation, GPU/phone offload, or
anti-cheat bypass was added. Latest later-pass note (2026-12-30, disposable VM):
real `HyperDriveVmd` 0.3.1 (test-signed only) built cleanly, loaded via
`oem14.inf` after a clean reboot, exposed a GPT/NTFS disk that retained an
existing file across the reboot/driver replacement, and passed
`Optimize-Volume -ReTrim` (100%; bridge `failed_requests=0`; backend allocation
`17968 -> 9777` blocks after reconnect), post-trim 4 MiB write/flush/read hash
check, `chkdsk E: /scan`, and 16-file `robocopy /MT:8` hash check against the
test-only simulator backend (`TEST_RESULTS.md` sections 10.26-10.27). The
LocalSystem ETW FPS monitor's positive service path (real presents for four
processes, `malformed=0`, clean stop, no auto-start after restart) and VM
desktop card/lifecycle were also verified (`TEST_RESULTS.md` section 10.25).
Still pending: Driver Verifier, hard power-cut durability, mid-I/O disconnect/
timeout/cancel/queue-saturation observation, driver uninstall/reinstall cleanup
(old `oem12.inf` remains), real Android phone/APK/Keystore/JNI, real Microsoft
iSCSI Initiator raw evidence, any storage/transport benchmark, production
signing/attestation/HLK/updates, GitHub-hosted CI runs, independent security
review, and all real-game FPS/overhead claims. No fake FPS, frame generation,
GPU/phone offload, throughput, or anti-cheat bypass claim is added.

See `TEST_RESULTS.md` for command evidence, `KNOWN_LIMITATIONS.md` for limits,
`AUDIT_AND_ROADMAP.md` for the full Arabic audit, and `DRIVER_DESIGN.md` +
`driver/vm-test-plan.md` for the driver plan.
