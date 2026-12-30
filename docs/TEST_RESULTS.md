# HyperDrive X — Test Results

Date: 2026-12-20

Status: **Windows host Rust workspace, release binaries, driver stub/harness
checks, service/desktop smoke tests, and in-house loopback iSCSI tests pass.
The latest local pass (2026-12-20: Android format-v2 JNI wiring —
`nativeOpenServerEncrypted` and status exports — plus the Android app's
Keystore-wrapped volume-key flow, legacy plaintext storage, and Kotlin/UI
updates) passes fmt/clippy/**367 tests** and rebuilds the release binaries:
`hyperdrive-service.exe` 2,899,968 bytes (SHA-256
`9E880B82930BE22358E6A4E04BEA1A1FC91B05817964DF0556774B02593D5666`),
`hyperdrive-desktop.exe` 7,499,776 bytes (SHA-256
`171BCF4F2695C09A20A0E7C91029538BEF3AD07B12BC4A97C0F0D1B53329B130`), and the
local host JNI cdylib `hyperdrive_android.dll` 2,217,984 bytes (SHA-256
`BBBD92770123321452AE3E03657D2B9522F051FF5EAEE6F4D5149D2CC08D27B3`).
The console/iSCSI/desktop smokes were last run on an earlier 2,840,576-byte
service build and were not repeated on this rebuild. No Android
NDK `.so` or APK was rebuilt here, the Android app's Kotlin/Compose code was
not compiled here, and the 38 JNI exports were not invoked through a real JVM
or device; separately, the standalone `protocol/jvm-conformance` Kotlin/JVM
harness ran on this host with Java 17 and the checked-in Gradle wrapper
(Gradle 9.8.2, 28 vectors PASS; see section 9). A GitHub Actions CI workflow
was added on 2026-12-20 but has **not been executed on GitHub-hosted runners
yet** (local actionlint/YAML validation and JVM conformance only; section 9).
A user-reported field run (2026-12-19, console-mode service, ADB forwarding)
supplies `service.log` + diagnostics showing real Windows iSCSI Initiator
login/logout cycles, an active 1 GiB session, 41,326 SCSI commands, and zero
protocol errors; the user reports Disk Management/GPT/NTFS and running
Counter-Strike 1.6 from the disk, but raw Disk Management/NTFS output and
benchmarks were not supplied. Kernel driver real build/install/VM tests, SCM
service install, elevated installer execution, field-run reproduction here,
TRIM/unmaps, reconnect, Wi-Fi/USB tethering, Android app build logs here, and
storage benchmarks remain unverified.**

Later-pass note (2026-12-21): on the disposable Azure-hosted Windows 11 test
VM, the WDK driver built, was signed with a disposable test-only certificate,
installed, and started as `ROOT\HYPERDRIVEVMD\0000` (`Status: OK`/`Started`,
`oem12.inf`; section 10.14). This is test-only signing, not production. SCM
service install, driver-bridge/SCSI runtime tests, Driver Verifier,
uninstall/reinstall, Android build/device tests, and benchmarks remain
unverified.

Second later-pass note (2026-12-21): the first SCM installation of
`HyperDriveXService` as LocalSystem succeeded in registering and staging the
service with `-DriverBridge`, but `Start-Service`/`sc start` failed
(`1066`/`1`, event 7024) before the runtime wrote `service.log`. The cause was
the SCM-supplied service-name `argv[0]` being rejected by the CLI parser; the
fix and new failure diagnostics are recorded in section 10.15 but have not yet
been rerun on the VM. Service start/bridge/runtime, DPAPI under LocalSystem,
Driver Verifier, and uninstall/reinstall remain unverified.

Third later-pass note (2026-12-21): after pulling `b9d8b84` and rebuilding on
the disposable VM, `installer\install-service.ps1 -DriverBridge` started
`HyperDriveXService` as LocalSystem (`Status: Running`, `StartType:
Automatic`); `service.log` records runtime init, a new DPAPI-protected
LocalSystem identity, control API `127.0.0.1:47610`, `driver bridge loop
starting`, and `opened driver ROOT\HYPERDRIVEVMD` (ABI v1, driver 0.3.0, max
256 blocks, 64 in flight, capabilities `0xF`; section 10.16). Control-API
status/diagnostics, live pending/state polls, DPAPI identity persistence
across restart, SCSI/disk appearance, I/O/flush/unmap, Driver Verifier, and
uninstall/reinstall remain unverified; this is disposable-VM test-only
signing.

Fourth later-pass note (2026-12-21): on the same disposable VM, the loopback
control API `status` command returned `service_version 0.1.0`, identity
`9cbdca2a93a71cafa011079dd88db167`, fingerprint
`6ebf82bbffee9dd3a30d25ba0687a1c7ca5a4629fb396ac72eb0c0e9bcb8f9d5`,
`driver_bridge_configured: true`, `driver_bridge_active: true`, driver 0.3.0,
ABI 1, `max_inflight: 64`, `queue_depth: 64`, zero in-flight/completed/failed
requests, and no `last_error`. After `Restart-Service HyperDriveXService`, the
identity/fingerprint were unchanged, no new DPAPI identity line was written,
the service reopened `ROOT\HYPERDRIVEVMD` and completed `GET_VERSION` again,
and `service-error.log` was absent (section 10.17). Effective ACLs captured on
the VM showed `control.token` and `identity.dpapi` inheriting `Users:(I)(RX)`
from the data directory because the service creates them on first start; a
local installer follow-up now re-applies explicit post-start ACLs (Users `R`
on `control.token`; `SYSTEM`/`Administrators` full control only on
`identity.dpapi` and `vault.key.dpapi`), verified on the VM in section 10.18
(`control.token`: Administrators/SYSTEM `(F)` + Users `(R)`;
`identity.dpapi`: Administrators/SYSTEM `(F)` only, no inherited ACEs;
`vault.key.dpapi` absent so that branch remains unverified).

Fifth later-pass note (2026-12-21): after rerunning
`installer\install-service.ps1 -DriverBridge` elevated on the VM,
`HyperDriveXService` remained `Running`/`Automatic` and `icacls` confirmed the
explicit post-start ACLs above with no inherited `(I)` entries (section 10.18).
Still unverified: `status`/identity capture immediately after this rerun, the
`vault.key.dpapi` ACL branch, steady-state phone-driven `GET_PENDING_REQUEST`/
`QUERY_DEVICE_STATE` polling, phone pairing/connection and `CONFIGURE_DEVICE`,
SCSI disk appearance/I/O/flush/UNMAP, Driver Verifier, uninstall/reinstall,
benchmarks, and production signing. This is still disposable-VM test-only
evidence, not production signing.

Sixth later-pass note (2026-12-21): launching the deployed desktop app on the
disposable VM exited before showing a window with
`Error: OpenGL(PainterError("egui_glow requires opengl 2.0+. "))` because the
VM's `Microsoft Hyper-V Video`/`Microsoft Remote Display Adapter` expose only
OpenGL 1.1 while the `glow` backend requires OpenGL 2.0+. The desktop crate was
switched to `eframe`'s `wgpu` feature and, on Windows, restricted to the
DirectX 12 backend (WARP fallback) to avoid OpenGL and a local Intel Vulkan
driver crash. The local release build passes check/fmt/clippy/11 desktop
tests/367 workspace tests and a normal local window launch/close smoke, but the
new build has not yet been rebuilt, redeployed, or launched on the VM
(section 10.19). Still unverified: VM desktop launch, post-rerun `status`
identity/fingerprint capture, the `vault.key.dpapi` ACL branch, phone
pairing/connection and `CONFIGURE_DEVICE`, steady-state phone-driven
`GET_PENDING_REQUEST`/`QUERY_DEVICE_STATE` polling, SCSI disk appearance/I/O/
flush/UNMAP, Driver Verifier, uninstall/reinstall, benchmarks, and production
signing.

Seventh later-pass note (2026-12-21): the operator reported a VM phone-pairing
failure ending in `Pair failed: pairing error: pairing exchange: transport I/O
error: peer closed connection without sending TLS close_notify: ...
(pairing_failed)`. The Android transport routed any already-pinned client
certificate to an HDP session before checking whether an active pairing offer
was present, so re-pairing a previously paired Windows identity misread its
`HDXP` pairing request as a malformed `HDPX` frame and closed the socket without
a pairing response. The transport now reads and replays the first four
decrypted bytes to dispatch `HDXP` to pairing even for an already-paired client
while leaving paired HDP reconnects intact (`android/transport` 15 tests: unit
3 + loopback 12; `shared/secure-transport` 16). Local `cargo fmt`, targeted
clippy, targeted tests, and full `cargo test --workspace` pass (**375 tests**;
the 2026-12-20 367 tables below are retained but omitted 6 pre-existing
`windows/service/src/main.rs` tests and these 2 new loopback tests). VM
root-cause confirmation (`Paired computers` count, `service.log`,
`paired_servers.json`), phone APK rebuild/reinstall, and VM pairing remain
pending (section 10.20).

Eighth later-pass note (2026-12-22): added a **test-only** host-side virtual
phone simulator (`tools/virtual-phone`, binary `hyperdrive-virtual-phone`) and
`scripts/virtual-phone.ps1` wrapper. It runs the real
`hyperdrive-android-transport`/`hyperdrive-server`/`hyperdrive-storage`/
`hyperdrive-secure-transport` crates over a persistent data directory (pinned
TLS 1.3, one-time `HDX1:` pairing offers, HDP server host, format-v1/v2 block
store) and pairs/connects through the Windows service control API. Local
format/clippy/workspace tests pass (**383 passed, 0 failed, 0 ignored**; 8 new
simulator tests), and local loopback release smokes proved console service
auto-pair/connect, FUA write + flush + readback + UNMAP verification, restart
persistence, and wrapper relative-path/manual/exit-code behavior. Its
`identity.bundle` and `volume.key` are plain files (not Android Keystore/DPAPI
custody), so it is for local development/tests only and does not replace
real-phone/APK verification. VM pairing/`CONFIGURE_DEVICE`/SCSI/I/O/flush/UNMAP,
Driver Verifier, real Android device/Keystore tests, benchmarks, production
signing, and independent review remain pending (section 10.21).

Ninth later-pass note (2026-12-22): on the disposable Azure-hosted Windows 11
test VM (`C:\HyperDriveX`, user `xmidleg`), after pulling `82caf31`,
`Get-NetTCPConnection -LocalPort 47610 -State Listen` showed the installed
`hyperdrive-service` (PID `3412`) listening on `127.0.0.1:47610`, and
`HyperDriveXService` was `Running`/`Automatic`. Because that port is owned by
the installed service, this run used it directly rather than starting a second
console service. `.\scripts\virtual-phone.ps1 -VerifyIo -RunSeconds 15` built
the test-only simulator release binary on the VM (`1m 09s`) and auto-paired/
connected through the loopback control API: session `4077812123131524211`,
state `ACTIVE`, remote disk `2621440 blocks of 4096 bytes (0 allocated), max
request 256 blocks`, read-write/TRIM enabled, with the service's paired-client
fingerprint `6ebf82bbffee9dd3a30d25ba0687a1c7ca5a4629fb396ac72eb0c0e9bcb8f9d5`
saved by the simulator. `--verify-io` passed at LBA `2621439` (FUA write +
flush, committed sequence `1`) and the UNMAP readback was all zeros
(section 10.22). This is same-VM loopback control-API/simulator evidence
against the installed service, not desktop-UI/cross-machine pairing, real
phone/APK/Keystore/JNI, `CONFIGURE_DEVICE`, driver-bridge/SCSI/Disk
Management/NTFS/IOCTL/I/O/Driver Verifier, persistence recovery on the VM, or
performance evidence; the installed service binary was not confirmed rebuilt
from `82caf31` during this run, and the remaining pending items below are
unchanged.

This file separates what was actually executed here, what a user reported
from an external field run (with the supplied log/diagnostics), historical
results from other environments, and what remains unverified. Local tests
alone do not prove a HyperDrive disk can be mounted on Windows; the field-run
claims below are limited to the stated evidence and are not reproduced here.

## 1. Environment

| Item | Value |
| --- | --- |
| Host | Windows x64, PowerShell 5.1, non-administrator account |
| Rust | rustc / cargo 1.97.1 |
| Workspace | 19 Rust crates (`Cargo.toml` workspace members) |
| Build tools present | MSVC 14.44 (`cl.exe`), VS 2022 Build Tools MSBuild, `signtool.exe`, Windows Kits 10.0.22621.0 (no kernel-mode WDK headers), OpenJDK 17.0.19 + checked-in Gradle wrapper (9.8.2; ran `protocol/jvm-conformance`) |
| Not present | Administrator rights, WDK kernel headers / WDK Visual Studio extension, Windows 11 test VM, Android SDK/NDK on this host, Android device/emulator, Android app Kotlin/Compose compile or Gradle Android build, network access to a real phone |

## 2. Commands run on this host (2026-12-20)

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --workspace --release
```

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | PASS (exit 0) |
| `cargo clippy --workspace --all-targets -- -D warnings` | PASS (exit 0) |
| `cargo test --workspace` | PASS — **367 passed, 0 failed, 0 ignored** across 43 test harness invocations (34 test binaries with tests + 9 empty unit/test targets) and 18 doc-test suites (0 doc tests) |
| `cargo build --workspace --release` | PASS (exit 0) |

Additional 2026-12-20 checks for the CI workflow and standalone JVM harness:

| Command | Result |
| --- | --- |
| `actionlint .github/workflows/ci.yml` (v1.7.12 in temp) | PASS (no findings) |
| Python 3.13 `yaml.safe_load` on `.github/workflows/ci.yml` | PASS (4 jobs parsed) |
| `cargo run -q -p hdp --example gen_vectors` compared with `protocol/test_vectors/hdp_v1_vectors.json` | PASS (byte-identical) |
| `android\gradlew.bat -p protocol\jvm-conformance --no-daemon --console=plain run` (OpenJDK 17.0.19, wrapper Gradle 9.8.2) | PASS — `BUILD SUCCESSFUL in 2m 17s`; `PASS: 28 HDP v1 vectors decoded and re-encoded with the JVM CRC32C implementation` |

The latest full workspace test log is kept at
`$env:TEMP\opencode\test-workspace-sub6.log` (34,408 bytes, 61 result lines);
the JVM conformance log is at `$env:TEMP\opencode\jvm-conformance-sub6.log`;
earlier logs remain in the session temp directory.

Release artifacts (`target/release/`, 2026-12-20 local for the Android
format-v2 JNI wiring/volume-key-flow pass):

| Binary | Size (bytes) | SHA-256 |
| --- | ---: | --- |
| `hyperdrive-service.exe` | 2,899,968 | `9E880B82930BE22358E6A4E04BEA1A1FC91B05817964DF0556774B02593D5666` |
| `hyperdrive-desktop.exe` | 7,499,776 | `171BCF4F2695C09A20A0E7C91029538BEF3AD07B12BC4A97C0F0D1B53329B130` |

The local host build also produced `target/release/hyperdrive_android.dll`
(2,217,984 bytes, SHA-256
`BBBD92770123321452AE3E03657D2B9522F051FF5EAEE6F4D5149D2CC08D27B3`); this is a
Windows cdylib artifact of `android/jni`, **not** an Android NDK `.so`, and no
Android app/Kotlin/Java compile or device execution was performed here (the
standalone `protocol/jvm-conformance` harness did run locally with Java 17 and
the checked-in Gradle wrapper — section 9 — but the 38 JNI exports were not
invoked through a real JVM).

Earlier local builds (now superseded): the format-v2 anchor/rekey/
legacy-isolation pass produced local host cdylib `hyperdrive_android.dll`
2,188,288 bytes
(`79C56E810750C7EE143CA760A1C4BCFEF4033CF6D7B72534E4506A7C0BA49FFD`); the
Android transport/JNI hardening pass
produced `hyperdrive-service.exe` 2,895,872 bytes
(`0F4FCDF00592A309A5084CC3847EEA49C457000997116BC9A42042AF3C3ED643`) and local
host cdylib `hyperdrive_android.dll` 2,185,216 bytes
(`10D67D0213A6CF13E1E3548DB8011AF17D7B55E1D829B08AA617F9435B768147`); the
control-server hardening pass produced `hyperdrive-service.exe` 2,895,872 bytes
(`CBE8DB54F427DB6FA5980306F0B3FCE9D9CBEE560591B18ADFB8BEAB57E3C2FE`); the
heartbeat/reconnect pass produced `hyperdrive-service.exe` 2,874,880 bytes
(`51ED04AC5B94F7852E14989176209DF7575C91207DDBD9F6A03B5CE5E0071F16`);
the secret-hygiene/HKDF pass produced `hyperdrive-service.exe` 2,847,232 bytes
(`07CAE38550BF50DC43CC71EB77A606B0854B541732D2560E91AEDAA5C747AA03`);
HDP-hardening `hyperdrive-service.exe`
2,845,184 bytes (`80131AF913884F137AC6D47AE9D75CFE89056D482167E4CB8940F313043C8B20`)
and `hyperdrive-desktop.exe` 7,499,776 bytes
(`1155BA90674760AA50730CDABA6CFDFB3A039889B82F4538FA2263998BC7F015`).

These local binaries are unsigned and have not been published; the assets on
release `v0.1.0-test.1` (id `489124813`, prerelease, tag `e5734c9`) predate
the later hardening passes.

## 3. Rust test breakdown (367 passed)

| Crate | Test target(s) | Tests |
| --- | --- | ---: |
| `protocol/hdp` | unit 8, `malformed` 8, `protocol` 7, `session` 48, `vectors` 1 | 72 |
| `android/jni` | unit 3, `host` 6 | 9 |
| `android/storage-engine` | unit 13 (anchor 2, crypto 2, format 1, store 8), `service` 4, `store` 38 | 55 |
| `android/transport` | unit 3, `transport` (loopback) 10 | 13 |
| `android/server` | `host` | 5 |
| `windows/translator` | `translator` (mock server) | 8 |
| `windows/transport` | `transport` | 11 |
| `windows/connection` | `connection` (loopback TLS/HDP) | 5 |
| `windows/bridge` | `adapter` 8, `bridge` 11 | 19 |
| `windows/cache` | `cache` | 7 |
| `windows/dpapi` | unit (Windows) | 2 |
| `windows/encryption` | unit 4, `encryption` 12, `migration` 4 | 20 |
| `windows/iscsi` | unit 45, `loopback` 16 | 61 |
| `windows/service` | unit 19 (incl. 4 `ServiceIscsiBackend` + 5 control-server), `iscsi` 5, `runtime` 11, `service` 1 | 36 |
| `windows/desktop` | unit | 11 |
| `shared/control-api` | unit | 7 |
| `shared/secure-transport` | `transport` | 16 |
| `shared/hdp-io` | `io` | 2 |
| `shared/windows-abi` | unit | 8 |
| **Total** | | **367** |

Later-pass note (2026-12-21): current breakdown updates two rows:
`android/transport` is 15 (unit 3 + loopback 12) after the paired-client
re-pairing routing tests, and `windows/service` is 42 (unit 19 +
`src/main.rs` 6 + `iscsi` 5 + `runtime` 11 + `service` 1); the 6 SCM-argument
tests in `src/main.rs` pre-dated this table but were omitted from its 367
total. Current workspace total is **375 passed, 0 failed** (section 10.20).

Later-pass note (2026-12-22): adding the `tools/virtual-phone` workspace member
(`hyperdrive-virtual-phone`) brings the workspace to 20 crates and adds 8
integration tests (`tools/virtual-phone/tests/simulator.rs`); the full
`cargo test --workspace` run now reports **383 passed, 0 failed, 0 ignored**.
All earlier 367/375 rows and per-crate counts above remain historical and are
unchanged; the virtual-phone tests cover encrypted/plaintext store persistence,
fingerprint persistence, offer refresh/clear, malformed paired-client
rejection, control-API auto-pair/connect, remote I/O verification, and control
token validation (section 10.21).

### 3.1 Coverage added in the 2026-12-19 loopback iSCSI pass

- **`windows/iscsi` (61 tests: 45 unit + 16 loopback):**
  - PDU framing, CRC32C header/data digests, reject reasons, reserved fields
    and PDU size limits.
  - Login negotiation and error classes (`0200`..`020b`), operational key
    clamping/rejection, `AuthMethod=None`, TSIH/portal-group-tag/MRDSL,
    CmdSN window (`128` wide), `StatSN` progression.
  - INQUIRY with VPD pages, REQUEST SENSE, REPORT LUNS, READ CAPACITY(10/16),
    MODE SENSE/SELECT, READ/WRITE(6/10/16) incl. FUA.
  - Write flows with immediate data and multiple R2Ts, R2T/Data-Out
    validation, data-digest recovery R2T, deferred SCSI commands during an
    active write, Data-In flags and residual handling.
  - Text/SendTargets (discovery and normal sessions, continuations,
    chunking), NOP-Out, TMF subset (abort task/task set, clear ACA/task set,
    LUN reset, warm/cold reset, Task Reassign → Response 5), Logout reasons,
    SNACK, read-only export (`07/27/00`, MODE SENSE WP bit), unit attentions,
    UNMAP/WRITE SAME/VERIFY, and metrics.
- **Service (`windows/service`):**
  - 4 unit tests for `ServiceIscsiBackend` error/geometry mapping and config
    validation for the iSCSI fields.
  - `tests/iscsi.rs` (5 tests): control API toggle persistence and listener
    lifecycle (idempotent start/stop, restart); boot failure reported in
    `iscsi.error` without failing the runtime and retry after the port is
    released; end-to-end 6-block FUA write over a loopback HDP phone harness
    with 4 KiB blocks, `MaxRecvDataSegmentLength=4096`, `MaxBurstLength=8192`,
    `FirstBurstLength=4096`, CRC32C both ways, R2T layout `(4096, 8192)`,
    `(12288, 8192)`, `(20480, 4096)`, 6 Data-In PDUs (`F` every second PDU,
    `S` last only), SYNC CACHE, 24-byte UNMAP, metrics, logout, and
    verification that the phone store holds the writes and unmaps; disconnected
    NOT READY `02/04/02`, reconnect UA `06/28/00`, no UA on disconnect, restore
    on reconnect; read-only export (`07/27/00`, phone store untouched).
- **Control API (`shared/control-api`, 6 unit tests then; 7 now):** adds `set_iscsi` wire
  format (`{"command":"set_iscsi","enabled":true}`), `IscsiStatus` /
  `IscsiMetrics` round-trip, older `StatusReport` payload defaulting, and
  partial metrics tolerance.
- **Desktop (`windows/desktop`, 11 unit tests):** adds
  `iscsi_setup_commands_use_listen_endpoint_and_target` (copyable elevated
  `iscsicli` commands use the live listen address/target IQN) and iSCSI lines
  in diagnostics.

### 3.2 Coverage from the earlier audit-fix and upgrade passes (still present)

- **HDP session fixes (audit #2/#3):**
  `busy_write_response_retry_is_accepted_not_rejected_as_expired` proves a
  `BlockWrite` rejected with `BUSY`/`NOT_READY` does not advance
  `highest_request_id`, so a retry with the same request ID is accepted.
  `pinned_duplicate_cache_enforces_count_limit_and_backpressures_writes` (and
  companion tests) prove pinned duplicate-cache entries are bounded by hard
  count/byte limits with `BUSY` backpressure instead of growing without bound.
- **Format v2 hardening (audit #4/#5, `android/storage-engine`, then 32 store
  tests; now 38):**
  `encrypted_superblock_mac_rejects_forgery_and_falls_back_to_backup`,
  `encrypted_checkpoints_are_authenticated_and_hide_mapping`,
  `encrypted_checkpoint_header_tamper_and_relocation_are_rejected`,
  `forged_checkpoint_header_cannot_raise_recovered_high_water`,
  `encrypted_nonce_sequences_are_monotonic_across_reopens_crashes_and_checkpoints`,
  `encrypted_rollback_recovery_advances_watermark_from_journal_and_checkpoint_slots`,
  and `encrypted_store_uses_backup_superblock_and_replays_after_rollback` cover
  the keyed superblock MAC, encrypted/AAD-bound checkpoints, durable 65,536
  sequence reservations, and high-water recovery.
- **Service/control/ABI:** service tests cover `gaming_mode` config default and
  round-trip (missing field defaults to `false`), Gaming Mode runtime toggle
  and persistence, driver-bridge status/telemetry, bridge malformed-packet
  salvage (`INVALID_REQUEST` completion for truncated packets exposing a
  nonzero request ID), and bridge environment handling. `control-api` adds a
  wire-format test for `{"command":"set_gaming_mode","enabled":true}` and
  `DriverBridgeStatus`/`StatusReport` default-compatible decoding.
  `windows-abi` adds version-info round-trip/validation checks and 0.3.0
  capabilities.
- **Desktop (11 unit tests):** UTC timestamp formatting, civil-date leap-year
  and epoch edges, remote I/O geometry validation, vault validation,
  capacity parsing bounds, block-size pattern builder cap, diagnostics content
  (Gaming Mode, bridge, connection, iSCSI), display helpers, bounded hex
  preview, explicit confirmation text for irreversible actions, and iSCSI
  setup commands.
- **Earlier audit fixes kept:** control-api non-loopback dial rejection
  (`connect_rejects_non_loopback_endpoints_before_dialing`),
  `HDX_OP_WRITE` LBA overflow assertions, storage `decode_txn` op-count
  allocation bound, and cache durable-only eviction/`WriteBackFull`/read
  invalidation tests.

The `windows/service` legacy `Service` API and `windows/service/tests/service.rs`
were intentionally left unchanged; all previous tests still pass. (Later
2026-12-20 legacy-isolation pass: the synthetic `Service` moved to
`windows/service/src/legacy.rs` and is exported as
`hyperdrive_service::legacy::Service`; the test file imports that path and
`hyperdrive_encryption::legacy::{KeyHierarchy, Vault}`. Live service runtime,
vault, and test counts are unchanged.)

### 3.3 Coverage added in the 2026-12-19 HDP hardening pass

- **`hdp` session tests (48; +15):** handshake `ERROR` in `HELLO_SENT` emits
  `HandshakeRejected`; wrong handshake error request ID fails; SESSION_OPEN
  error emits `OpenRejected`; AUTH challenge wrong request ID fails; AUTH
  feature bits rejected in configuration; zero/overflow sequences fail and
  clear pending; wrong session ID rejected before sequence; terminal sessions
  reject frames; reassembled request/response above negotiated max rejected;
  `SESSION_RESET` in `ACTIVE` rejected; transient `TIMEOUT`/`TRANSPORT_ERROR`
  errors are not cached and read/write retries execute again; response-flagged
  `DISCONNECT`/`ERROR` rejected by server and client.
- **`hdp` unit tests (7; +2):** TLS exporter label vs transcript domain
  separation test plus unit coverage in `server.rs`.
- **Translator:** `HandshakeRejected` is mapped to `SessionUnavailable` (existing
  8 translator tests pass).

### 3.4 Coverage added in the 2026-12-20 secret-hygiene/HKDF/secure-transport pass

- **`protocol/hdp` (unit 8, +1):** `auth_types_zeroize_on_drop` asserts
  `AuthKey`, `ClientAuth`, and `ServerAuth` implement `ZeroizeOnDrop`;
  `ClientAuth`/`ServerAuth` no longer implement `Copy`, and the client/server
  engines borrow configured auth keys for transcript/proof work instead of
  moving them. Existing 48 session tests still pass.
- **`windows/encryption` (20 total: unit 4, `encryption` 12, `migration` 4):**
  `hkdf_sha256_matches_rfc5869_test_case_1` checks the RFC 5869 Case 1 PRK
  (`07770936…2b3e5`) and 42-byte OKM (`3cb25f25…b887185865`);
  `derive_data_key_uses_hkdf_sha256_and_epoch_info` pins the epoch 1/2 outputs
  (`9da4aa25…7a8f` / `851398a1…244e6`) and asserts epochs differ;
  `secret_types_zeroize_on_drop` covers `EncryptionEngine`, `KeyHierarchy`, and
  `Vault`; `key_hierarchy_debug_redacts_key_material` verifies `REDACTED`
  output without key bytes. (Later 2026-12-20 legacy-isolation pass:
  `KeyHierarchy`/`Vault`/HKDF helpers moved to
  `hyperdrive_encryption::legacy` with imports updated; `EncryptionEngine` and
  format-v2 helpers remain at the crate root and the 20-test count is
  unchanged.)
- **`shared/control-api` (7 unit tests, +1):**
  `read_result_debug_output_redacts_data` verifies both `RemoteReadResult` and
  `VaultReadResult` print `data: "<redacted>"` while keeping metadata fields.
- **`shared/secure-transport` (`transport`, 16 tests; net +5):**
  `identity_import_rejects_mismatched_private_key` covers `from_der`
  certificate/key mismatch, malformed certificate (`InvalidCertificate`), and
  malformed key (`InvalidPrivateKey`); `pairing_request_roundtrip_and_debug_redaction`
  checks private accessors and `<redacted>` Debug output for offers/requests;
  `pairing_server_is_single_use_and_rate_limited_per_ip` covers single-use
  consumption, per-IP 5-failure blocking that cannot consume the offer, blocked
  address recovery, distinct-IP global invalidation, and self-pairing/invalid
  fingerprint counting; `pairing_server_blocked_address_recovers_after_failure_window`
  verifies the 30-second failure-window reset without letting one address count
  twice globally; `pairing_malformed_requests_are_rate_limited_over_tls` and
  `pairing_unsupported_version_is_reported_over_tls` exercise malformed and
  unsupported-version requests over pinned TLS and check returned statuses.

### 3.5 Coverage added in the 2026-12-20 heartbeat/reconnect pass

- **`windows/connection` (`connection`, 5 tests; net +3):**
  `connects_with_auth_reads_writes_flushes_unmaps_and_reconnects` exercises
  pinned TLS 1.3 + exporter AUTH, read/write/FUA/flush/unmap, and reconnect;
  `connect_fails_when_server_pin_is_wrong` rejects a mismatched server pin;
  `heartbeat_maintenance_detects_timeout_and_resumes_with_session_reset` drives
  heartbeat timeouts through `maintain()` and resumes the same HDP session via
  `SESSION_RESET` + bootstrap; `in_flight_failure_is_honest_and_next_read_reconnects`
  verifies an operation in flight during transport loss fails without hidden
  retry/resubmission while the next read reconnects; and
  `rejected_session_reset_is_terminal_and_reported` surfaces
  `ConnectionError::ResetRejected(status)` and keeps the session terminal.
  The pinned client/endpoint/fingerprint live inside `PinnedConnection`; old
  streams are dropped before reconnect, and the TLS-exporter AUTH key is derived
  into `Zeroizing<[u8; 32]>`.
- **`windows/service` (`tests/runtime.rs`, 8 tests; +1):**
  `service_suspends_on_transport_loss_and_reconnects_with_session_reset` pairs
  through a real loopback phone harness, routes the persisted endpoint through
  a controllable loopback `TcpProxy`, writes/flushes/reads, cuts the proxy, and
  polls `Runtime::maintain_connection()` until the connection is suspended
  (status connection, bridge geometry, and driver config all become `None`).
  The next `remote_read` lazily reconnects with `SESSION_RESET` and preserves
  the original session ID and data while the phone still reports
  `total_sessions == 1`; a second cut validates the same lazy reconnect path
  from `execute_driver_packet`. `Connect` now enables `Timeouts::default()`
  heartbeats (2 s interval / 10 s timeout), and the console loop calls
  `maintain_connection()` each tick.
- **`android/transport` (`transport`, 5 tests; +2):**
  `session_reset_resumes_suspended_hdp_session_without_new_session_id` reconnects
  with first-frame `SESSION_RESET` and resumes the existing suspended
  `ServerHost` session without incrementing `total_sessions` or opening a new
  session; `stray_session_reset_without_suspended_session_is_rejected` rejects
  a reset that does not match a suspended session. Fresh `HELLO` still starts a
  new session (and counts it), while AUTH is performed only on that fresh
  session open, not repeated on `SESSION_RESET` (reconnect relies on the pinned
  mutual TLS 1.3 transport).

### 3.6 Coverage added in the 2026-12-20 control-server hardening pass

- **`windows/service` unit (19 tests; net +5):**
  `validate_bind_addr_accepts_only_loopback` checks IPv4/IPv6 loopback
  acceptance and rejects unspecified, private, and documentation addresses
  with `ServiceError::Config`; `config_validation_rejects_zero_limits` verifies
  zero connection, per-peer, global, window, or tracked-peer settings fail
  before bind; `peer_failures_are_rate_limited_and_recover_after_window`,
  `global_failure_limit_is_shared_across_peers_and_recovers`, and
  `tracked_peers_are_bounded_and_expired_entries_pruned` exercise the
  fixed-window limiter, window reset, global budget, pruning/oldest eviction,
  and the 64-peer tracking bound.
- **`windows/service` `tests/runtime.rs` (11 tests; net +3):**
  `control_server_rejects_non_loopback_bind_address` checks the public
  `ControlServer::start` path returns `ServiceError::Config` before binding;
  `control_server_bounds_concurrent_connections_and_recovers` saturates a
  two-connection cap, verifies the third client gets an authentication
  rejection containing `too many concurrent connections`, then confirms a slot
  is released after an idle client drops;
  `control_server_rate_limits_invalid_tokens_and_recovers` verifies three
  invalid tokens are counted, the next gets `too many failed authentication
  attempts`, a valid token is still accepted without resetting the window, and
  the invalid-token budget resets after the configured window.
- **Behavior and limits:** `ControlServerConfig` defaults to 16 concurrent
  connections, 5 invalid-token failures per peer IP and 32 globally per
  60-second fixed window, and 64 tracked peer buckets. Non-loopback binds are
  rejected inside `start_with_config` (which `start` delegates to) before any
  bind or thread spawn; saturated connections get an `AuthResponse` with
  `ok: false` and a 100 ms write timeout then close; a `ConnectionPermit` is
  moved into each handler closure so capacity is released on every exit path,
  including spawn failure. Valid tokens are checked first and always accepted
  without touching failure windows; malformed auth JSON is not counted; peer
  failures use a per-address bucket plus a global bucket and neither extends
  the window when already limited. Remaining gaps: all loopback clients appear
  as `127.0.0.1` (so the per-peer budget is effectively host-wide), there is no
  per-user authorization, a valid token bypasses the limiter, and limiter state
  is in-memory only.

### 3.7 Coverage added in the 2026-12-20 Android transport/JNI hardening pass

- **`android/transport` (13 tests: unit 3 + `transport` loopback 10; net +8):**
  - Unit 3: `offer_clock_maps_monotonic_elapsed_to_offer_epoch` (elapsed-time
    mapping/saturation), `offer_clock_expires_pairing_offer_by_monotonic_elapsed`
    (expiry after `PAIRING_TTL_MS` independent of wall clock), and
    `wake_addr_targets_loopback_for_unspecified_bind_addresses` (IPv4/IPv6
    unspecified listeners wake via loopback; explicit addresses unchanged).
  - Loopback new 5: `stalled_tls_handshake_does_not_block_pairing_or_shutdown`
    (a TCP peer that never completes TLS does not block another client's
    pairing, and `shutdown()` finishes promptly); `stalled_pairing_request_does_not_block_concurrent_pairing`
    (post-TLS client that sends no pairing request does not block another
    pairing or prompt shutdown); `active_hdp_session_does_not_block_another_client_pairing`
    (a paired client holds an `ACTIVE` HDP session doing reads while a second
    client pairs; `total_sessions` stays 1); `unspecified_bind_serves_ipv4_and_ipv6_pairing`
    (`0.0.0.0:0` and `[::]:0` assign a port and accept IPv4/IPv6 pairing,
    skipping IPv6 probes if loopback IPv6 bind is unavailable);
    `connection_cap_rejects_cleanly_and_recovers_after_stalled_clients_close`
    (saturating `MAX_CONCURRENT_CONNECTIONS = 16` rejects an extra connection
    cleanly with `connection limit reached` counted in `failed_connections`
    and a closed socket, then accepts pairing again after stalled clients
    close).
- **`android/jni` (6 tests: unit 2 + `host` 4; net +2):**
  `catch_panic_formats_payloads_and_preserves_normal_values` checks
  `&'static str`, owned `String`, boxed `String`, and non-string panic payloads
  map to `"native panic: ..."`/`"native panic: non-string panic payload"` while
  normal returns pass through; `close_blocks_on_lifecycle_and_removes_transports_inserted_during_race`
  deterministically blocks close on the host lifecycle lock, verifies the host
  is absent from the registry while blocked, inserts a transport for that host,
  and confirms close removes and shuts that transport down too and later
  transport starts reject the closed host. Existing 4 host tests still pass.
- **Shared secure transport:** `shared/secure-transport` exports the split
  pairing functions (`read_pairing_request`, `evaluate_pairing_request`,
  `write_pairing_response`, `PairingRequestRead`) and cancellation-aware
  `TlsServer::accept_cancellable` / `read_pairing_request_cancellable` while
  preserving existing `accept_pairing_connection`/`read_pairing_request`
  behavior. Its 16 existing tests remain unchanged.
- **Behavior and limits:** Android transport now accepts on IPv6 wildcard
  first (with IPv4 on the same port when possible) or falls back to IPv4
  wildcard; uses a bounded per-connection worker pool capped at 16 with RAII
  connection slots/stream registry entries and prompt shutdown wake/joins;
  maps offer expiry/failure windows and host timestamps to monotonic `Instant`
  time; performs pairing request I/O outside the pairing lock with cancellable
  100 ms polling slices under the 10 s overall I/O timeout; and still allows
  only one active HDP session at a time via `session_gate` (extra paired
  clients wait and occupy connection slots). Every root/transport JNI
  `extern "system"` wrapper (34 total) catches unwinds via `guard_jni` and
  throws Java `IllegalStateException` with a safe default return; host close
  removes transports atomically under the host lifecycle lock. `android/jni`
  mirrors workspace lints with `unsafe_code = "deny"` and explicit
  `#[allow(unsafe_code)]` only on the 34 JNI wrappers because rustc 1.97.1
  rejects `#[no_mangle]` under `forbid(unsafe_code)`. Residual gaps: JNI exports
  are not invoked through a real JVM/device, no NDK/APK rebuild here, and the
  Android app still opens plaintext v1 stores. (Later 2026-12-20 format-v2 JNI
  wiring pass: exports grew to 38, new stores use encrypted v2 with a
  Keystore-wrapped volume key, and legacy v1 stores still open unencrypted;
  see section 3.9.)

### 3.8 Coverage added in the 2026-12-20 format-v2 anchor/rekey/fault-injection and legacy-isolation pass

- **`android/storage-engine` (55 tests: unit 13, `service` 4, store 38; net
  +16):**
  - `anchor` unit 2: `anchor_record_roundtrip_and_detects_tamper` (84-byte
    `HDXANCH1` encoding/decoding plus checksum, magic, length, zero-UUID, and
    zero-generation validation) and
    `anchor_file_roundtrips_replaces_and_rejects_corruption` (atomic
    temp+rename replacement, single record file, no temp leftovers, corrupt
    length).
  - Store unit 8 using thread-local `file_io` fault injection:
    `creation_failure_cleans_partial_file_and_leaves_anchor_absent` (failed
    `sync_data`, failed `sync_all`, and failing anchor store each abort
    creation, remove the partial store file, and leave no anchor record);
    `torn_journal_commit_error_is_reported_without_applying` and
    `torn_journal_commit_without_error_is_discarded_on_reopen` (torn commit
    write error returns `Io` with no in-memory apply; a torn write that reports
    success is discarded on reopen with `journal_tail_discarded`);
    `checkpoint_superblock_a_failure_falls_back_to_backup_with_journal` and
    `checkpoint_superblock_b_failure_leaves_primary_checkpoint_durable`;
    `nonce_reservation_failure_keeps_existing_reservation_usable`,
    `failed_reservation_sync_recovers_conservative_high_water` (reopen advances
    to `2 * NONCE_RESERVATION_BATCH`), and
    `torn_superblock_a_falls_back_to_backup_after_reservation`.
  - `tests/store.rs` +6:
    `anchored_plaintext_store_advances_anchor_and_detects_rollback` (anchor
    advances on writes/checkpoints; restoring the older coherent generation-2
    snapshot is rejected with `RollbackDetected` while the same snapshot still
    opens unanchored), `anchored_encrypted_store_tracks_high_water_and_detects_rollback`,
    `anchored_open_rejects_missing_or_foreign_anchor_and_updates_stale_anchor_forward`
    (missing/foreign UUID `AnchorMismatch`, pre-existing anchor rejected before
    creating the file, stale anchor forward-updated on open),
    `rekey_with_key_rotates_epoch_rewrites_dirty_overlay_and_rejects_old_key`
    (epoch 2, generation increment, dirty overlay preserved, invalid short key
    rejected before mutation, old key `WrongKey`, no temp leftovers, subsequent
    writes work), `rekey_with_password_rotates_credentials_preserves_trims_and_updates_anchor`
    (overwrite overlay, trim, overlay-only LBA, anchor update, old password
    rejected), and `rekey_rejects_plaintext_and_invalid_keys_without_corrupting_store`.
  - `service.rs` maps `StoreError::RollbackDetected` and
    `StoreError::AnchorMismatch` to `codes::INTEGRITY_ERROR` with message
    `"block store encryption, key, or rollback verification failed"` (service
    test count unchanged at 4).
- **Legacy helper isolation (test counts unchanged):**
  - `windows/encryption` stays 20 tests (unit 4, `encryption` 12, `migration`
    4). `KeyHierarchy`, `Vault`, `KeyHierarchyError`, `derive_data_key`, and
    the RFC 5869 HKDF helpers moved to `windows/encryption/src/legacy.rs` and
    are exported only through `pub mod legacy`
    (`hyperdrive_encryption::legacy::...`, no top-level re-export);
    `EncryptionEngine` and format-v2 helpers remain live in `lib.rs`. The HKDF
    change alters derived epoch keys; these in-memory/legacy helpers have no
    persisted derivation compatibility to preserve.
  - `windows/service` stays 36 tests (unit 19, `iscsi` 5, `runtime` 11,
    `service` 1). The synthetic `Service` moved to
    `windows/service/src/legacy.rs`, exported only through `pub mod legacy`
    (`hyperdrive_service::legacy::Service`); live runtime/vault/control-server
    modules are untouched. Test imports were updated to the legacy paths.
- **Limits:** fault injection is test-only (`#[cfg(test)]`, thread-local
  write/sync hooks) and simulates failed/torn writes and sync errors, not real
  power loss. Anchored rollback detection requires the anchor state to remain
  outside the store's rollback domain; `AnchorFile` is a reference file, not a
  hardware root of trust. Rekey/anchor temp-file cleanup and atomic rename were
  exercised on this Windows host only, not on Android devices/filesystems.

### 3.9 Coverage added in the 2026-12-20 Android format-v2 JNI wiring and volume-key-flow pass

- **`android/jni` (9 tests: unit 3, `host` 6; net +3):**
  - Unit: `encrypted_open_rejects_bad_key_length_before_touching_path`
    rejects empty, 31-byte, and 33-byte keys with
    `NativeError::InvalidArgument("volume key must be 32 bytes")`, verifies the
    exact error message contains no key bytes, and confirms the target path was
    not created or touched.
  - Host: `encrypted_host_roundtrip_queries_and_mode_errors` creates an
    encrypted store with a 32-byte key, checks `is_encrypted()`,
    `key_epoch() == 1`, and `format_version() == 2`, runs an FUA write, flush,
    and reopen/read match, then checks a wrong key returns
    `NativeError::Store(StoreError::WrongKey)`, a legacy open of the encrypted
    store returns `StoreError::Encrypted`, an encrypted open of a legacy
    store returns `StoreError::NotEncrypted`, and a legacy store reports
    `is_encrypted() == false`, epoch `0`, format `1`.
  - Host: `encrypted_create_refuses_existing_file_without_corrupting_store`
    verifies create-on-existing fails with `AlreadyExists`, leaves the file
    bytes unchanged, and the store still opens and reads with the right key.
- **`android/jni` API surface (38 `extern "system"` exports: 21 host + 17
  transport; net +4):** additive exports
  `nativeOpenServerEncrypted` (the existing 12 parameters plus a trailing
  `byte[] volumeKey`), `nativeEncrypted(handle) -> boolean`,
  `nativeKeyEpoch(handle) -> long` (`0` for legacy/unavailable), and
  `nativeStoreFormatVersion(handle) -> long` (`1`/`2`, `0` on error). All 38
  are wrapped in `guard_jni` panic containment and `#[allow(unsafe_code)]`.
  `NativeHost::open_encrypted` validates an exact 32-byte key before any
  filesystem access; `open_inner` copies the JNI byte array into
  `Zeroizing<Vec<u8>>` (new `zeroize = "1.9"` dependency) and errors never
  include key bytes. Existing `NativeHost::open`, `NativeOpenConfig`,
  `NativeError`, and the previous 34 exports keep their behavior.
  `NativeBridge.java` mirrors all 38 native names and descriptors (source
  audit only; Java/Kotlin are uncompiled on this host).
- **Kotlin/app flow (uncompiled on this host):**
  - New `VolumeKeyStore.kt` wraps a random 256-bit volume key with an
    Android Keystore AES-256-GCM key (alias `hyperdrive_volume_wrapping_key`,
    prefs `hyperdrive_secrets` / `wrapped_volume_key`, Base64 of a 62-byte
    blob `[version=1, iv_len=12, iv(12), ciphertext(32+16)]`, AAD
    `HDX-VOLUME-KEY-V1`) with strict version/IV/length/ciphertext checks,
    nonzero key generation, refusal to overwrite an existing wrapped key, and
    zeroing of invalid-length plaintext/failed keys.
  - `HyperDriveService.openHost` loads an existing wrapped key and calls
    `nativeOpenServerEncrypted`; a new store creates a wrapped key first;
    an existing store with no wrapped key uses the legacy plaintext
    `nativeOpenServer` path (no silent migration or encrypted/plaintext
    fallback); the Java raw key array is zeroed in `finally`.
  - `StorageFiles` adds `encrypted`/`keyEpoch`/`storeFormatVersion` snapshot
    fields and checked-commit `rotateDiskUuid`. `eraseStore` deletes the store
    file, clears any wrapped key, and rotates the disk UUID.
  - `MainActivity` shows active store format and key epoch, and documents
    encrypted-v2 new stores, existing legacy plaintext-v1 behavior, and that
    rollback anchors/rekey UI/device verification are not wired yet.
- **Limits:** the new JNI exports were not invoked through a real JVM or
  device; no NDK `.so` or APK was rebuilt here; Kotlin/Java sources were not
  compiled or run here; Android Keystore behavior and power-cut recovery were
  not tested on a device, and Keystore may be software-backed. The raw volume
  key is unwrapped into app/native process memory while the store is open, and
  raw `[u8; 32]` copies inside `storage-engine` are not yet explicitly
  zeroized. Rollback anchors and rekey remain unwired on Android, and legacy
  plaintext v1 stores are not migrated.

## 4. Smoke tests and script checks on this host

| Check | Result |
| --- | --- |
| iSCSI console smoke (fresh release, 2026-12-19): `hyperdrive-service.exe --console --data-dir <temp> --bind-addr 127.0.0.1:0 --iscsi --iscsi-bind 127.0.0.1:0 --run-seconds 2` | PASS — exited 0, printed `iSCSI target listening on 127.0.0.1:<port> (target iqn.2026-01.local.hyperdrive:disk0)`, logged listener start and stop, and left `config.json` with `iscsi_enabled = false` (the `--iscsi` / `--iscsi-bind` overrides are in-memory only) |
| Default disabled console smoke (fresh release, 2026-12-19): `hyperdrive-service.exe --console --data-dir <temp> --bind-addr 127.0.0.1:0 --run-seconds 2` | PASS — exited 0, no iSCSI banner line, and `config.json` kept `iscsi_enabled = false`, `iscsi_bind_addr = 127.0.0.1:3260`, `iscsi_target_name = iqn.2026-01.local.hyperdrive:disk0` |
| `hyperdrive-service.exe --console --data-dir <temp> --bind-addr 127.0.0.1:0 --run-seconds 2` (2026-12-18) | PASS — printed `HyperDrive X service 0.1.0 ready (control API 127.0.0.1:61661, data dir ...)`, created `vault/`, `config.json` (204 bytes), `control.token` (64 bytes), `identity.dpapi` (910 bytes), `service.log` (367 bytes); log lines: runtime starting, generated and DPAPI-protected identity `0cf5128d7edfac3216082ce753e338dd`, control API listening, stopping, stopped; exit 0 |
| Driver-bridge smoke (fresh release build: `--console --driver-bridge ... --run-seconds 3`) | PASS for missing-device path — logged bridge loop starting, `driver device ROOT\HYPERDRIVEVMD unavailable: Windows IOCTL error 2; will retry`, service stopping, bridge loop stopped, service stopped; exit 0. This only proves the polling loop tolerates an absent driver; it does not exercise the IOCTL protocol. |
| `hyperdrive-desktop.exe` launch smoke | PASS — process stayed alive for 4 s, `MainWindowTitle = 'HyperDrive X'`, `Responding = True`, closed via `CloseMainWindow` with exit code 0 |
| PowerShell parser check on `install.ps1`, `installer/*.ps1`, `driver/*.ps1` | PASS (syntax valid under PowerShell 5.1) |
| Non-admin/preflight runs of install scripts | PASS as guards — exit code 1 with a clear elevation/preflight message; no system changes |
| Driver C sources compile check | `cl.exe /nologo /c /W4 /WX /D_AMD64_` on `driver/virtual_disk/driver.c`, `scsi.c`, `service.c` against **hand-written stub WDK headers** in a temporary directory: clean. **This is a C syntax/warning check only, not a WDK build and not a link.** |
| Driver host-side state-machine harness | PASS — the same three `.c` files compiled with MSVC against stub Storport primitives and exercised **327 checks, 0 failures**: DriverEntry flags, version/config/state IOCTL framing, 64-slot FIFO queue and delivery states, concurrent delivery rejection, write payload copy, cancel/abort/reset handling, completion matching and stale acks, and service-IRP completion paths. Host simulation only; Storport concurrency and real hardware/VM behaviour are unverified. |

After the smokes, temporary data directories were removed, no `hyperdrive*`
process remained running, and `dev-data/` was not touched. The service/desktop
smoke rows above used the earlier 2,840,576-byte service build; the HDP
hardening rebuild (2,845,184 bytes), the secret-hygiene/HKDF/
secure-transport rebuild (2,847,232 bytes, 2026-12-20), the
heartbeat/reconnect rebuild (2,874,880 bytes, 2026-12-20), the
control-server hardening rebuild (2,895,872 bytes, 2026-12-20), the
Android transport/JNI hardening rebuild (2,895,872 bytes, SHA-256
`0F4FCDF00592A309A5084CC3847EEA49C457000997116BC9A42042AF3C3ED643`,
2026-12-20), the format-v2 anchor/rekey/legacy-isolation rebuild
(2,899,968 bytes, SHA-256
`9E880B82930BE22358E6A4E04BEA1A1FC91B05817964DF0556774B02593D5666`,
2026-12-20), and the Android format-v2 JNI wiring/volume-key-flow rebuild
(same service/desktop hashes, local cdylib 2,217,984 bytes, SHA-256
`BBBD92770123321452AE3E03657D2B9522F051FF5EAEE6F4D5149D2CC08D27B3`,
2026-12-20) passed fmt/clippy/workspace tests and `cargo build --release`, but
the console/iSCSI/desktop smokes were not repeated on those rebuilt binaries.

## 5. What this does NOT prove

- **Real Microsoft iSCSI Initiator / Disk Management / NTFS use is
  user-reported, not reproduced on this host.** Locally, all iSCSI evidence
  comes from in-house loopback harnesses (crate tests against a mock backend
  and service tests against a loopback HDP phone harness). The 2026-12-19 user
  field run supplies `service.log` + diagnostics showing real Windows
  initiator login/logout cycles (`logins=3`, `logouts=2`), one active session,
  41,326 SCSI commands, 27,721 reads, 13,222 writes, 2 flushes, ~1.47 GB read
  and ~1.47 GB written, zero rejected logins, and zero protocol errors; the
  user reports Disk Management/GPT/NTFS, installing Counter-Strike 1.6 on the
  disk, and launching it. Raw `iscsicli`/Disk Management/`Get-Disk`/
  `Get-Volume`/NTFS output, TRIM (`unmaps=0`), read-only export, mid-mount
  disconnect/reconnect, SCM installation, Wi-Fi/tethering, and benchmarks
  remain unverified. Windows may exercise additional commands or timing that
  the tests do not cover.
- **No iSCSI performance measurements exist.** No throughput, IOPS, latency,
  or CPU/memory numbers were taken; SCSI commands execute sequentially per
  connection and every backend operation holds the shared HDP connection mutex
  while the underlying connection performs one in-flight operation at a time.
  The user's reported "106+ FPS" in Counter-Strike 1.6 is anecdotal
  game-runtime behaviour (the game mostly runs from RAM/GPU after loading, and
  `fps_max`/config affect it), not a storage measurement.
- **The Storport driver does not have a verified build.** No real WDK headers,
  no `storport.lib` link, no `.sys`, no DevPortal/attestation signing, no
  `HyperDriveVmd.cat` from Inf2Cat. A real WDK build may surface missing
  includes, calling-convention or structure differences, or linker errors. The
  327-check harness uses stub Storport primitives, not the real driver stack.
- **The driver has never been installed or run.** No root device creation, no
  SCSI command handling on a real stack, no Disk Management entry, no MBR/GPT
  partition, no NTFS format or mount, no I/O, flush, UNMAP, timeout, abort,
  reset, surprise removal, power transition, Driver Verifier, or HLK result.
- **The driver bridge has never spoken to the driver.** Only the pure executor
  tests, host C harness, and a missing-device smoke run exist.
- **The service has never been installed in the SCM** or run as LocalSystem.
  DPAPI identity custody was only exercised as the current interactive test user.
  `install.ps1` / `installer/*.ps1` were never run elevated end-to-end, and the
  service has not been exercised through SCM start/stop. (Later-pass note
  2026-12-21: first SCM registration and failed start are recorded in section
  10.15; SCM start/stop remains unverified.)
- **The desktop app has unit tests and launch/close smoke only.** There is no
  automated UI/integration test against a live service and phone; the desktop
  UI (sidebar, dialogs, Gaming Mode tab, iSCSI Target tab, clipboard export) is
  covered at the helper logic level plus the process launch smoke.
- **The latest Android app Kotlin UI/APK build was not run on this host.** This
  host has no Android SDK/NDK or Android app Gradle build; no device/emulator
  is attached. Locally the standalone `protocol/jvm-conformance` harness ran
  via the checked-in Gradle wrapper with OpenJDK 17.0.19 (28 vectors PASS;
  section 9), but that does not compile or run the Android app. The user
  reports building the latest APK in GitHub Codespaces and running it on a
  physical phone, and the field-run service log shows a pairing + `ACTIVE` HDP
  connection through ADB forwarding; raw Gradle/APK output and device
  screenshots were not supplied. Locally, `android/jni`, `android/transport`,
  `android/server`, `windows/connection`, `shared/secure-transport`, and the
  service runtime use loopback/in-process tests, and the iSCSI end-to-end
  tests use a local loopback HDP server rather than a phone. Earlier Android
  app Gradle/JVM checks and debug APK builds were performed in an earlier Linux
  environment; see section 6.
- **Control-server hardening is locally loopback-tested only.** The busy
  rejection, permit release, and invalid-token window recovery tests use
  local TCP clients. They do not prove real desktop/multi-user behavior,
  per-user authorization, protection for a leaked valid token, or behavior
  across service restarts (the limiter is in-memory); all loopback peers share
  `127.0.0.1` for the per-peer limit.
- **No persistent at-rest correctness test on a device.** The v2 format tests
  simulate corruption/torn writes and inject write/sync failures in the Rust
  test suite; there is no Android power-cut or filesystem test.
- **External rollback anchors and rekey are host-only core evidence.** Anchored
  tests use `AnchorFile` or a failing test anchor; `AnchorFile` is a reference
  checksummed file whose `sync_all`+rename path was exercised on this Windows
  host, not a hardware root of trust, and nothing prevents an attacker from
  rolling back the store and anchor together if both are in the same domain.
  Rekey tests cover key/password rotation, dirty overlay, trims, and atomic
  temp-file rename on Windows; they do not cover real power loss, Android
  filesystems, or integration with the Windows vault/desktop/Android app (none
  of which wire anchors or rekey yet).
- **Android format-v2 JNI wiring and Keystore-wrapped volume key are host
  Rust tests plus source-level Java/Kotlin changes only.** The 38 JNI exports
  were not invoked through a real JVM or device, Kotlin/Java was not compiled
  here, no NDK `.so` or APK was rebuilt, no Android Keystore or power-cut test
  exists, and Keystore may be software-backed. The unwrapped volume key and
  native storage-engine key copies live in process memory while a store is
  open. Legacy plaintext v1 stores stay unencrypted with no automatic
  migration.
- **No performance, soak, fault-injection (network drop/power loss), or
  sustained fuzzing results** exist. Gaming Mode's idle-CPU/yield tradeoff and
  all iSCSI timings are unmeasured.
- The hand-written stub-header compile does not test ABI compatibility with a
  real WDK `storport.h`/`ntddk.h`/`ntddscsi.h`.

### 5.1 User-reported field run (2026-12-19; not reproduced on this host)

The user supplied `service.log` and Desktop diagnostics from a console-mode
service run (v0.1.0, data dir `C:\Users\kabah\AppData\Local\HyperDriveX-Dev`,
control API `127.0.0.1:47610`). Evidence in those files:

- Fresh DPAPI-protected identity generated; two `control authentication
  rejected` warnings at 12:09:07–08 UTC before the desktop connected later
  (control-API token rejections, not iSCSI logins).
- Pairing `xmidleg` at `127.0.0.1:41443` (ADB forwarding); connected to
  `HyperDrive Mobile`, session `12287393318736183931`, 262,144 blocks × 4,096
  bytes = 1 GiB, state `ACTIVE`, `read_only=false`, `trim_allowed=true`,
  `max_request_blocks=256`, `max_inflight=16`, `allocated_blocks=0`
  (connect-time bootstrap snapshot, not refreshed while connected).
- iSCSI target enabled and listening on `127.0.0.1:3260`, target
  `iqn.2026-01.local.hyperdrive:disk0`, `iscsi.read_only=false`.
- Metrics: `active_connections=1`, `active_sessions=1`, `normal_sessions=1`,
  `commands=57110`, `scsi_commands=41326`, `reads=27721`, `writes=13222`,
  `flushes=2`, `unmaps=0`, `bytes_read=1472245760`, `bytes_written=1466130432`,
  `logins=3`, `logouts=2`, `rejected_logins=0`, `protocol_errors=0`.
- `vault.exists=false`, `gaming_mode=false`, `driver_bridge_configured=false`,
  `paired_servers=1`.

User-reported outcomes (no raw command output supplied): the APK was built in
GitHub Codespaces and run on a physical phone; Disk Management/GPT/NTFS worked
on the 1 GiB disk; Counter-Strike 1.6 was installed on it and launched at
"106+ FPS". The FPS figure is not a storage benchmark. Bytes written exceed
the nominal 1 GiB capacity (overwrites/reinstall are expected), and
`allocated_blocks=0` is the stale snapshot rather than a contradiction. Still
unverified from this run: raw `iscsicli`/Disk Management/`Get-Disk`/
`Get-Volume`/NTFS output, TRIM/UNMAP (`unmaps=0`), read-only export,
disconnect/reconnect, SCM install, Wi-Fi/tethering, and any performance
metric.

## 6. Historical results from other environments (not reproduced here)

Recorded in `AUDIT_AND_ROADMAP.md` from earlier work; kept for provenance and
**not re-verified on this host**:

- Linux container (Ubuntu 24.04, Rust 1.100.1, Java 25, Gradle 9.8.2, Android
  SDK platform 36 / build-tools 36.1.0 / NDK 27.2.12479018, `cargo-ndk 4.1.2`):
  workspace tests (older count 157 at the time), Kotlin/JVM conformance harness
  (28 vectors), 7 Android JUnit tests (5 capacity parser + 2 pairing fingerprint
  formatting), native `.so` cross-builds for `arm64-v8a`/`armeabi-v7a`/`x86_64`,
  JNI symbol/descriptor check, debug APK build, host-JVM JNI smoke, and short
  fuzz smoke runs. (2026-12-20 local update: the Kotlin/JVM conformance harness
  was re-run on this Windows host with OpenJDK 17.0.19 and the checked-in
  Gradle 9.8.2 wrapper — all 28 vectors passed, see section 9. Android app
  Kotlin/Compose compile, unit tests, native `.so` cross-builds, debug APK,
  host-JVM JNI smoke, and fuzz smoke remain historical and are not reproduced
  here.)
- A real Android device test using `adb forward tcp:38541 tcp:38541`: TLS 1.3
  pinned pairing + HDP AUTH reached `ACTIVE`, 1 GiB sparse store
  (`262144 × 4096` blocks), write → read matched 4096 bytes, flush reported
  committed 1 transaction. That was a manual smoke on another setup and is not
  reproducible in this environment; treat as historical only.

## 7. Reproducing the checks on Windows

```powershell
# Rust workspace (run from the repository root)
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --workspace --release

# Service console smoke (creates a throwaway data directory)
$dir = Join-Path $env:TEMP ("hdx-smoke-" + [guid]::NewGuid().ToString("N").Substring(0,8))
.\target\release\hyperdrive-service.exe --console --data-dir $dir --bind-addr 127.0.0.1:0 --run-seconds 2

# Service console smoke with the loopback iSCSI target on ephemeral ports
.\target\release\hyperdrive-service.exe --console --data-dir $dir --bind-addr 127.0.0.1:0 --iscsi --iscsi-bind 127.0.0.1:0 --run-seconds 2

# Service with optional driver bridge (logs missing device when driver absent)
.\target\release\hyperdrive-service.exe --console --data-dir $dir --bind-addr 127.0.0.1:0 --driver-bridge --run-seconds 3

# Desktop smoke (close the window afterwards)
.\target\release\hyperdrive-desktop.exe
```

Focused test subsets:

```powershell
cargo test -p hyperdrive-iscsi
cargo test -p hyperdrive-service
cargo test -p hyperdrive-service --test iscsi
cargo test -p hyperdrive-control-api
cargo test -p hyperdrive-windows-abi
cargo test -p hyperdrive-storage
cargo test -p hyperdrive-cache
cargo test -p hyperdrive-encryption
cargo test -p hyperdrive-dpapi
cargo test -p hdp
cargo test -p hyperdrive-encryption
cargo test -p hyperdrive-secure-transport
cargo test -p hyperdrive-android-transport
cargo test -p hyperdrive-android-jni
cargo test -p hyperdrive-desktop
```

Installer/driver scripts are elevated operations and are **not** run as part of
routine tests. The iSCSI attach flow from an elevated prompt is described in
`ISCSI_TARGET.md` §6; it was not executed on this host, while a user reports
running it in the 2026-12-19 field run (section 5.1). On a disposable Windows
11 VM, follow `driver/vm-test-plan.md` and `INSTALLATION_GUIDE.md`. Never
install the unsigned/test-signed driver on a primary machine.

## 8. Next test milestones (not executed here)

> Historical baseline (2026-12-20): later passes executed parts of items 2-4 on
> the disposable Windows 11 VM (test-signed `HyperDriveVmd` 0.3.1 WDK build/load,
> persistent GPT/NTFS disk, TRIM/UNMAP, post-trim I/O, `chkdsk`, concurrent-copy
> hashes, and desktop/ETW lifecycle; sections 10.25-10.27). The remaining
> milestones, including Driver Verifier, hard power-cut, mid-I/O
> disconnect/cancel/saturation, uninstall/reinstall cleanup, production
> signing/HLK, real phone/iSCSI evidence, and benchmarks, stay pending.

1. Complete iSCSI evidence collection around the user-reported field run:
   capture raw `iscsicli SessionList`/Disk Management/`Get-Disk`/`Get-Volume`,
   copy+hash timing, `Write-VolumeCache`, run `Optimize-Volume -ReTrim` and
   confirm `unmaps` increases, test read-only export and phone disconnect/
   reconnect mid-mount, logout/target-off, Wi-Fi/USB tethering, an SCM-installed
   service, and `diskspd` benchmarks before claiming performance. The field
   run already reports GPT/NTFS + Counter-Strike 1.6 over ADB forwarding and
   shows an active session, 41,326 SCSI commands, reads/writes/flushes, and
   zero protocol errors in `service.log` + diagnostics.
2. WDK build + Inf2Cat + signing + VM install of `HyperDriveVmd` 0.3.0 (later
   pass: 0.3.1, sections 10.26-10.27); capture `build-driver.ps1`,
   `sign-driver-test.ps1`, `install-driver.ps1` output.
3. Disposable-VM storage matrix: Disk Management discovery, MBR/GPT, NTFS
   format/mount, sequential/random I/O, queue depth up to 64, flush power-loss
   test, UNMAP, timeout, abort/reset, surprise removal, S3/S4 power transitions,
   Driver Verifier (standard + low resources), storage traces for MODE SENSE/VPD
   coverage.
4. Elevated VM install of `install.ps1` (service + desktop + optional driver
   bridge), SCM start as LocalSystem, DPAPI behavior under service account,
   ACL checks, uninstall/residue checks.
5. Real desktop↔service↔phone session reproduction over Wi-Fi/USB
   tethering (the 2026-12-19 user field run reported ADB forwarding with
   pairing + an `ACTIVE` session in the supplied log), reconnect/timeout,
   certificate pin mismatch, SCM-installed service, and raw Disk
   Management/NTFS/`iscsicli` output collection.
6. Android device/emulator tests: compile the updated Kotlin UI and build the
   APK here or in CI, Keystore, foreground service lifecycle, JNI panic/lifecycle
   hardening and all 38 JNI exports through a real JVM, format-v2 encrypted
   store create/open/status, Keystore-wrapped volume-key create/load/erase,
   legacy plaintext-v1 compatibility, anchors/rekey wiring, power-cut recovery.
7. Fault injection (link drop mid-write, process kill, storage full, journal
   full), sustained fuzzing (HDP sessions/AUTH/PARTIAL, storage metadata,
   windows-abi, iSCSI PDUs), benchmarks (`diskspd`/`fio`/`iperf3`), Gaming Mode
   idle-CPU measurement, independent security review.

CI note (2026-12-20): `.github/workflows/ci.yml` now defines the Rust/JVM/Android
compile-and-APK steps above, but it has not run on GitHub-hosted runners yet
(section 9); this host still has no Android SDK/NDK, APK build, or
device/emulator tests.

## 9. CI workflow and local validation (2026-12-20)

`.github/workflows/ci.yml` was added as the repository's first GitHub Actions
workflow. Triggers are pushes to `main`, pull requests, and manual dispatch;
the workflow requests `contents: read` only and cancels superseded runs per
ref. Jobs:

- `rust-lint` (`ubuntu-latest`): installs the stable toolchain with rustfmt and
  clippy, caches Cargo builds, runs `cargo fmt --all -- --check`,
  `cargo clippy --workspace --all-targets -- -D warnings`, and a golden HDP
  vector drift check (`cargo run -q -p hdp --example gen_vectors` compared
  with `protocol/test_vectors/hdp_v1_vectors.json`).
- `rust-test` (`ubuntu-latest` and `windows-latest`, `fail-fast: false`): runs
  `cargo test --workspace --exclude hyperdrive-service` on Ubuntu (the Windows
  service runtime tests are backed by Windows DPAPI, so that crate's tests are
  skipped there; the crate still builds, is clippy-checked, and is built in
  release mode) and full `cargo test --workspace` (367 tests expected) plus a
  Windows-only clippy pass on `windows-latest`. Both matrix jobs run
  `cargo build --workspace --release`; the Windows job uploads
  `hyperdrive-windows-unsigned-testbuild` (`hyperdrive-service.exe`,
  `hyperdrive-desktop.exe`; 7-day retention, unsigned test-only binaries).
- `jvm-conformance` (`ubuntu-latest`, Temurin Java 17): caches Gradle and runs
  `bash android/gradlew -p protocol/jvm-conformance --no-daemon --console=plain
  run` (the wrapper script is not tracked executable, so it is invoked through
  bash).
- `android-debug-apk` (`ubuntu-latest`, Temurin Java 17): installs the three
  Rust Android targets and `cargo-ndk --locked`, accepts SDK licenses and
  installs `platforms;android-36` / `build-tools;36.0.0` (with an sdkmanager
  fallback NDK install if no NDK is present), runs `bash android/build-native.sh`
  for `arm64-v8a`/`armeabi-v7a`/`x86_64`, runs `testDebugUnitTest` then
  `assembleDebug` via `bash ./gradlew`, and uploads
  `hyperdrive-debug-apk-testonly` (`android/app/build/outputs/apk/debug/*.apk`;
  14-day retention). The APK is debug-signed and test-only, not a production
  release.

Local validation on this Windows host (not a GitHub-hosted run):

- `actionlint` v1.7.12 (temporary download, not committed) reports no issues
  for `.github/workflows/ci.yml`.
- Python 3.13 `yaml.safe_load` parses the workflow (4 jobs).
- The golden-vector generation matches `protocol/test_vectors/hdp_v1_vectors.json`
  byte-for-byte.
- `android\gradlew.bat -p protocol\jvm-conformance --no-daemon
  --console=plain run` downloaded Gradle 9.8.2 through the checked-in wrapper
  and ran with OpenJDK 17.0.19: `PASS: 28 HDP v1 vectors decoded and
  re-encoded with the JVM CRC32C implementation`, `BUILD SUCCESSFUL in 2m 17s`
  (log `$env:TEMP\opencode\jvm-conformance-sub6.log`).
- The Rust workspace checks above were re-run unchanged (no Rust source edits
  in this pass): 367 tests, 0 failed.

Not verified yet (do not claim as CI evidence):

- No GitHub-hosted workflow run, status check, or uploaded artifact exists
  yet; the Ubuntu test branch and the Android SDK/NDK/Gradle job have not been
  executed anywhere in this pass.
- Android app Kotlin/Compose (`VolumeKeyStore.kt`, `MainActivity.kt`,
  `HyperDriveService.kt`, `StorageFiles.kt`, `NativeBridge.java`) remains
  uncompiled here; no `.so`, APK, JVM invocation of the 38 JNI exports,
  Keystore, device/emulator, or power-cut test ran.
- The workflow has no WDK/driver-build job, device/emulator tests, code
  signing, dependency/secret scanning, SBOM, fuzzing, benchmark, or security
  review step. `rust-lint` Clippy on Ubuntu does not see `#[cfg(windows)]`
  modules; the Windows job's clippy step covers those paths.

## 10. Disposable-VM WDK build attempt (2026-12-20, in progress)

A user-provided Windows 11 Enterprise multi-session VM
(`10.0.22631`, 4 vCPU, 15.9 GB RAM, `SecureBoot=True`) was provisioned to make
the first real WDK build of `HyperDriveVmd`. The repository was cloned to
`C:\HyperDriveX` at `a6b8ed0`. Installed and verified on the VM:

- Git `2.56.1.windows.2`; Rust/Cargo `1.100.1`.
- Visual Studio 2022 Build Tools `17.14.38010.16` with MSVC `14.44.35207`,
  the `WindowsKernelModeDriver10.0` toolset, and Spectre-mitigated x86/x64
  libraries (`...\VC\Tools\MSVC\14.44.35207\lib\spectre`).
- Windows SDK `10.0.26100.0` and WDK `10.1.26100.6584`; matching
  `Include\10.0.26100.0\km\storport.h`, `Lib\10.0.26100.0\km\x64\storport.lib`,
  `build\10.0.26100.0\WindowsDriver.common.targets`, and `Inf2Cat.exe` exist.

`.\driver\build-driver.ps1 -Configuration Release -Platform x64` reached the
MSVC compile step but failed before producing any driver binary:

```text
driver.c
C:\HyperDriveX\driver\virtual_disk\hyperdrive_vmd.h(29,10): error C1083:
Cannot open include file: 'ntddk.h': No such file or directory
```

Setting `$env:WDKContentRoot` in the PowerShell session did not fix it.
MSBuild `/getProperty` diagnostics showed:

```text
WDKContentRoot = C:\Program Files (x86)\Windows Kits\10\
WDKBuildFolder = 10.0
WDKKitVersion = 10.0
MicrosoftKitRoot =
KM_IncludePath =
IncludePath = MSVC/SDK paths only (no WDK km path)
```

The installed WDK build folder is `10.0.26100.0`, and the toolset's
`Toolset.props`/`Toolset.targets` import
`$(WDKContentRoot)\build\$(WDKBuildFolder)\...`. Because `WDKBuildFolder`
defaulted to `10.0`, those imports were silently skipped (the common targets
import is conditional on `Exists(...)`), leaving `ntddk.h` off the include
path.

`driver/build-driver.ps1` now discovers the `build\<version>` directory that
contains `WindowsDriver.common.targets`, matches it against the installed
Storport header version, and passes both `/p:WDKContentRoot=...` and
`/p:WDKBuildFolder=...` to MSBuild.

### 10.1 Second VM build attempt and trailing-slash fix (2026-12-20)

After pulling `04c4f65`, the VM reran
`.\driver\build-driver.ps1 -Configuration Release -Platform x64`. Preflight
found `storport.h` (1 version), `storport.lib`, `WDK build folder:
10.0.26100.0`, and the `WindowsKernelModeDriver10.0` toolset. The `ntddk.h`
include error did not recur; the build instead failed in the WDK targets
before compiling any source file:

```text
C:\Program Files (x86)\Windows Kits\10\build\10.0.26100.0\WindowsDriver.common.targets(185,26): error MSB4086: A numeric comparison was attempted on "$(TargetPlatformVersion_CO)" that evaluates to "" instead of a number, in condition "'$(WindowsTargetPlatformVersion)' > '$(TargetPlatformVersion_CO)' and '$(DriverCFlagAddOn)' != ''". [C:\HyperDriveX\driver\HyperDriveVmd.vcxproj]
```

Diagnosis: `/p:` properties are MSBuild global properties and cannot be
reassigned or normalized by the toolset props. The script passed
`WDKContentRoot` without a trailing backslash, and PowerShell 5.1's
native-argument quoting dropped the final backslash. Local PowerShell 5.1 +
MSBuild probes confirmed that `/p:WDKContentRoot=C:\...\Windows Kits\10\`
reaches MSBuild without a trailing slash, while a doubled backslash reaches
it with exactly one. Without that trailing slash,
`Exists('$(WDKContentRoot)build\...\WindowsDriver.Default.props')` evaluated
false, so the official WDK props were skipped and `TargetPlatformVersion_CO`
stayed empty; `WindowsDriver.common.targets` still loaded through its own
explicit build path and evaluated the empty property, producing `MSB4086`.
The extracted official WDK NuGet `microsoft.windows.wdk.x64` `10.0.26100.6584`
confirms `TargetPlatformVersion_CO` is defined in
`build\10.0.26100.0\WindowsDriver.Default.props` (line 23).

`driver/build-driver.ps1` now passes
`"/p:WDKContentRoot=$kitsRoot\\"` in the MSBuild argument array (the doubled
backslash in the PowerShell string becomes one trailing backslash at
MSBuild). This was validated locally with PowerShell parser checks and the
MSBuild argument probe; the local host has no installed WDK toolset, so no
full local driver build was possible. The VM has not yet rerun the corrected
script, so there is still no `.sys`, `.inf`, or `.cat` artifact from a real
WDK build. Secure Boot remains enabled, test signing is not enabled, and no
driver has been signed, installed, or run. This section will be updated with
the full build output, artifact sizes, SHA-256 hashes, and
`dumpbin /imports` results after the rerun.

### 10.2 Third VM build attempt and WindowsTargetPlatformVersion fix (2026-12-20)

After pulling `d916fab`, the VM reran the same command. The
`WindowsDriver.Default.props` import now succeeded (no `MSB4086`), and the
build failed later in `ValidateDriverProperties`:

```text
C:\Program Files (x86)\Windows Kits\10\build\10.0.26100.0\WindowsDriver.common.targets(259,5): error : A WDK corresponding to target version '10.0.26100.0' was not found. Please install this WDK version before building. [C:\HyperDriveX\driver\HyperDriveVmd.vcxproj]
```

Root cause: `driver/HyperDriveVmd.vcxproj` set the shorthand
`<WindowsTargetPlatformVersion>10.0</WindowsTargetPlatformVersion>`. In the
imported WDK `WindowsDriver.Default.props`, that value is copied to
`TargetPlatformVersion` (`10.0`) before `MatchingWdkPresent` is evaluated via
`Exists('$(WDKContentRoot)\Include\$(TargetPlatformVersion)\km\ntddk.h')`,
which checks the nonexistent `Include\10.0\km\ntddk.h` and leaves
`MatchingWdkPresent` empty. Later, `Microsoft.Cpp.WindowsSDK.props` expands
`WindowsTargetPlatformVersion=10.0` into the latest installed SDK version
(`10.0.26100.0`) for `TargetPlatformVersion`, so the error names
`10.0.26100.0` even though the WDK is installed. Local MSBuild probes with the
extracted official WDK `10.0.26100.0` props reproduced the ordering:

- With `WindowsTargetPlatformVersion=10.0`, `TargetPlatformVersion` was `10.0`
  and `MatchingWdkPresent` was empty at the check, then became `10.0.26100.0`
  after the VC WindowsSDK normalization.
- With `WindowsTargetPlatformVersion` unset, WDK `Default.props` selected the
  full installed SDK version (`10.0.22621.0` on this host) and set
  `MatchingWdkPresent` to true when a temporary probe header was present at
  that path.

Microsoft's WDK sample `.vcxproj` files omit `WindowsTargetPlatformVersion`.
The stale `10.0` setting was removed from `driver/HyperDriveVmd.vcxproj`
(Globals) so WDK `Default.props` resolves the full installed SDK/WDK pair
before its matching checks. The VM has not yet rerun the build with this fix,
so no `.sys`, `.inf`, or `.cat` artifact exists yet; Secure Boot remains
enabled, test signing is not enabled, and no driver has been signed,
installed, or run. The next rerun output will be recorded here with artifact
sizes, SHA-256 hashes, and `dumpbin /imports`.

### 10.3 Fourth VM build attempt, compiled artifacts, and packaging fixes (2026-12-20)

After pulling `0b03d3a`, the VM ran
`.\driver\build-driver.ps1 -Configuration Release -Platform x64`. Preflight
found `storport.h` (1 version), `storport.lib`, `WDK build folder:
10.0.26100.0`, and the `WindowsKernelModeDriver10.0` toolset. MSBuild resolved
to the 32-bit `...\MSBuild\Current\Bin\MSBuild.exe`. This run compiled all
three sources, linked the driver, and generated and stamped a catalog, but the
script exited 1:

```text
C:\Program Files (x86)\Windows Kits\10\build\10.0.26100.0\WindowsDriver.common.targets(698,5): error : INF verification exception: Unable to load DLL 'x86\InfVerif.dll': The specified module could not be found. (Exception from HRESULT: 0x8007007E) [C:\HyperDriveX\driver\HyperDriveVmd.vcxproj]
  driver.c
  scsi.c
  service.c
  Generating Code...
  HyperDriveVmd.vcxproj -> C:\HyperDriveX\artifacts\driver\Release\x64\HyperDriveVmd.sys
  Signability test complete.
  Errors:
  None
  Warnings:
  None
  Catalog generation complete.
  C:\HyperDriveX\artifacts\driver\Release\x64\HyperDriveVmd\hyperdrivevmd.cat
  Set catalog attribute.
  WdkVersion: 10.0.26100.0
  Set catalog attribute.
  WdkAssemblyVersion: 10.0.26100.6584

==> Checking driver package artifacts
Catalog not produced by MSBuild; running Inf2Cat directly...
Operating systems parameter invalid.

BUILD PRECONDITION FAILED:
Inf2Cat failed with exit code -1.
```

Three separate issues caused that script failure:

1. **INF verifier DLL architecture mismatch (with MSBuild exiting 0).**
   `WindowsDriver.common.targets(698,5)` is the `DPVerifierTask` backed by
   `build\10.0.26100.0\bin\Microsoft.DriverKit.Build.Tasks.PackageVerifier.17.0.dll`.
   That task references `x64\InfVerif.dll`, `x86\InfVerif.dll`, and
   `arm64\InfVerif.dll`; the official WDK NuGet `microsoft.windows.wdk.x64`
   `10.0.26100.6584` ships only `build\10.0.26100.0\bin\x64\infverif.dll` and
   `bin\arm64\infverif.dll` (no x86 copy). The 32-bit MSBuild process therefore
   looked for the missing `x86\InfVerif.dll`. MSBuild still returned exit code 0
   despite logging the error, so the script's exit-code check did not stop.
2. **Catalog/package directory mismatch.** WDK
   `WindowsDriver.Common.targets` defines
   `PackageDir = $(OutDir)$(ProjectName)\` and defaults `Inf2CatSource` and
   `CatalogSource` to it. `DriverPackageTarget` copies the linked `.sys` and
   the stamped INF there, so Inf2Cat/DrvCat wrote the catalog to
   `artifacts\driver\Release\x64\HyperDriveVmd\hyperdrivevmd.cat`. The script
   expected flat artifacts in `artifacts\driver\Release\x64\`, searched only
   `artifacts\obj\driver\...` for an existing catalog, and then ran the
   fallback against `$outDir` after overwriting the stamped INF with the raw
   source INF.
3. **Invalid direct Inf2Cat `/os` list.** The fallback passed
   `/os:10_X64,10_ARM64`, which Inf2Cat rejected with `Operating systems
   parameter invalid.`. WDK `WindowsDriver.OS.Props` defaults for
   `TargetVersion=Windows10` are `10_x64` for x64 and `Server10_arm64` for
   ARM64 (not `10_ARM64`).

Fixes applied to `driver/build-driver.ps1`: it now prefers Visual Studio's
amd64 `MSBuild.exe` (`vswhere -find MSBuild\**\Bin\amd64\MSBuild.exe`) so the
PackageVerifier task loads `x64\InfVerif.dll`, warns if only a non-amd64
MSBuild is available, writes `/flp:LogFile=...;Verbosity=minimal` to the build
log and fails if the log contains `INF verification exception` even when
MSBuild exits 0; it no longer copies the raw INF over the stamped package INF,
verifies `HyperDriveVmd.sys/.inf/.cat` in the WDK package folder
`artifacts\driver\<Configuration>\<Platform>\HyperDriveVmd\`, hashes exactly
those three artifacts, prefers x64 `Inf2Cat.exe`, and uses `/os:10_x64` (x64)
or `/os:Server10_arm64` (ARM64) if the direct fallback is needed.
`install-driver.ps1`, `sign-driver-test.ps1`, and `install.ps1` now discover
only complete packages (sibling `.sys`/`.cat` present) so the stamped INF at
the top of `artifacts\driver\Release\x64\` is not selected without a catalog.
Docs and `vm-test-plan.md` paths were updated to the package folder.

Local validation of the fixes: PowerShell AST parser reported no errors in the
four edited scripts; an amd64 MSBuild probe accepted the `/flp:LogFile=...`
argument and wrote the log; a local PowerShell dry run selected
`...\BuildTools\MSBuild\Current\Bin\amd64\MSBuild.exe` and stopped at the
expected missing-WDK preflight (this host has no installed WDK). A local
candidate-selection probe picked only the complete package folder. The
corrected scripts have **not** been rerun on the VM yet; no artifact sizes,
SHA-256 hashes, or `dumpbin /imports` output have been captured. Secure Boot
remains enabled, test signing is not enabled, and no driver has been signed,
installed, or run. The next VM rerun output will be recorded here with full
artifact hashes and import-table inspection.

### 10.4 Fifth VM build attempt: clean unsigned package build (2026-12-20)

After pulling `90d749d`, the VM ran
`.\driver\build-driver.ps1 -Configuration Release -Platform x64`. The script
selected
`C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\MSBuild\Current\Bin\amd64\MSBuild.exe`,
found `storport.h` under `Include\10.0.26100.0\km`, found `storport.lib`, the
WDK build folder `10.0.26100.0`, and the `WindowsKernelModeDriver10.0`
toolset. The script exited 0 and reported:

```text
==> Building HyperDriveVmd (Release|x64)

  Building 'HyperDriveVmd' with toolset 'WindowsKernelModeDriver10.0' and the 'Desktop' target platform.
  Stamping C:\HyperDriveX\driver\..\artifacts\obj\driver\Release\x64\HyperDriveVmd\HyperDriveVmd.inf
  driver.c
  scsi.c
  service.c
  Generating Code...
  HyperDriveVmd.vcxproj -> C:\HyperDriveX\artifacts\driver\Release\x64\HyperDriveVmd.sys
  ........................
  Signability test complete.

  Errors:
  None

  Warnings:
  None

  Catalog generation complete.
  C:\HyperDriveX\artifacts\driver\Release\x64\HyperDriveVmd\hyperdrivevmd.cat
  Set catalog attribute.
  WdkVersion: 10.0.26100.0
  Set catalog attribute.
  WdkAssemblyVersion: 10.0.26100.6584

==> Checking driver package artifacts

==> Build complete (UNSIGNED package)
Package directory: C:\HyperDriveX\artifacts\driver\Release\x64\HyperDriveVmd
  HyperDriveVmd.sys           22528 bytes  SHA256 077425E07B53D39548BC6A92541C50689CA07B84FE0B262E969DC7DD1D88FEE2
  HyperDriveVmd.inf            2413 bytes  SHA256 FCA49D89859275169A1BAD6C9CE8B35816F63D6086E6E336D657DD542CA3B494
  HyperDriveVmd.cat            1322 bytes  SHA256 0B5460D27A33261A40A370A383C7C1F43BB1394AD8DCFA5FAAE8689FC19AA952
```

The MSBuild log did not contain `INF verification exception`, so the amd64
MSBuild loader and INF verification completed without the previous
`x86\InfVerif.dll` error. Compiled/linked artifacts are recorded as:

| Artifact | Bytes | SHA-256 |
| --- | ---: | --- |
| `HyperDriveVmd.sys` | 22528 | `077425E07B53D39548BC6A92541C50689CA07B84FE0B262E969DC7DD1D88FEE2` |
| `HyperDriveVmd.inf` | 2413 | `FCA49D89859275169A1BAD6C9CE8B35816F63D6086E6E336D657DD542CA3B494` |
| `HyperDriveVmd.cat` | 1322 | `0B5460D27A33261A40A370A383C7C1F43BB1394AD8DCFA5FAAE8689FC19AA952` |

The preflight toolset probe in `90d749d` printed the ARM64 toolset directory
because it selected the first recursive `WindowsKernelModeDriver10.0` match;
MSBuild still built the x64 project using the x64 platform toolset import. A
local follow-up to `build-driver.ps1` now prefers
`Platforms\<Platform>\PlatformToolsets\WindowsKernelModeDriver10.0` for the
preflight output (syntax/dry-run validated locally, not yet rerun on the VM).

This is an **unsigned** package (`SignMode=Off`): no catalog signing, test
signing, Secure Boot change, driver installation, Driver Verifier run, or
runtime test has been performed. Secure Boot remains enabled and test signing
is not enabled. Next evidence to capture: `dumpbin /headers` and
`/imports` on the `.sys` (confirm x64 machine and kernel/storport-only
imports), then a VM snapshot before any test-signing/installation step.

### 10.5 Binary headers, imports, and Authenticode inspection (2026-12-20)

After `git pull --ff-only` to `a815276`, the VM ran inspection commands only
against the same package artifacts recorded in section 10.4. No rebuild was
performed after pulling `a815276`, so the section 10.4 sizes and SHA-256
hashes still apply. The inspection commands were:

```powershell
$dumpbin = Get-ChildItem "${env:ProgramFiles(x86)}\Microsoft Visual Studio\2022\BuildTools\VC\Tools\MSVC" -Recurse -Filter dumpbin.exe -ErrorAction SilentlyContinue |
    Where-Object { $_.FullName -match '\\Hostx64\\x64\\dumpbin\.exe$' } |
    Sort-Object FullName -Descending | Select-Object -First 1
& $dumpbin.FullName /headers .\artifacts\driver\Release\x64\HyperDriveVmd\HyperDriveVmd.sys | Select-String -Pattern 'machine|subsystem|operating system|image version'
& $dumpbin.FullName /imports .\artifacts\driver\Release\x64\HyperDriveVmd\HyperDriveVmd.sys
Get-AuthenticodeSignature .\artifacts\driver\Release\x64\HyperDriveVmd\HyperDriveVmd.sys, .\artifacts\driver\Release\x64\HyperDriveVmd\HyperDriveVmd.cat | Format-List Path,Status,StatusMessage,SignerCertificate
```

`dumpbin` resolved to
`C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Tools\MSVC\14.44.35207\bin\Hostx64\x64\dumpbin.exe`
(COFF/PE Dumper `14.44.35230.0`). The selected `/headers` lines were:

```text
            8664 machine (x64)
           10.00 operating system version
           10.00 image version
           10.00 subsystem version
               1 subsystem (Native)
File Type: EXECUTABLE IMAGE
```

`/imports` listed exactly two imported modules, `storport.sys` and
`ntoskrnl.exe`, with no NDIS, WDF, WinSock, or TLS imports. The full output
was:

```text
Dump of file .\artifacts\driver\Release\x64\HyperDriveVmd\HyperDriveVmd.sys

File Type: EXECUTABLE IMAGE

  Section contains the following imports:

    storport.sys
             140005020 Import Address Table
             1400081B8 Import Name Table
                     0 time date stamp
                     0 Index of first forwarder reference

                          16 StorPortInitialize
                          19 StorPortNotification
                           B StorPortExtendedFunction
                          31 StorPortSetDeviceQueueDepth

    ntoskrnl.exe
             140005000 Import Address Table
             140008198 Import Name Table
                     0 time date stamp
                     0 Index of first forwarder reference

                         563 KeReleaseSpinLock
                         49D KeAcquireSpinLockRaiseToDpc
                         4FC KeInitializeSpinLock

  Summary

        1000 .data
        1000 .pdata
        1000 .rdata
        1000 .reloc
        4000 .text
        1000 INIT
```

`Get-AuthenticodeSignature` returned `Status: NotSigned` with an empty
`SignerCertificate` for both `HyperDriveVmd.sys` and
`HyperDriveVmd.cat`. Its `StatusMessage` repeated generic PowerShell
execution-policy boilerplate ("... is not digitally signed. You cannot run
this script on the current system..."); that text is not a signature finding
beyond the unsigned status.

This confirms the built `.sys` is an x64 native kernel image whose captured
static import surface is limited to Storport and kernel spin-lock primitives.
It does **not** prove runtime correctness or safety: the package remains
unsigned, and no catalog signing, test signing, Secure Boot change, driver
installation, Driver Verifier run, or runtime test has been performed. Secure
Boot remains enabled and test signing is not enabled. Next step: snapshot the
disposable VM and confirm its Secure Boot/test-signing state before any
signing or installation change.

### 10.6 Pre-change VM boot state check (2026-12-20)

After pulling `1f66671`, the VM operator ran:

```powershell
Set-Location C:\HyperDriveX
git pull --ff-only
git rev-parse --short HEAD
Confirm-SecureBootUEFI
bcdedit /enum "{current}"
```

`git rev-parse --short HEAD` printed `1f66671`.
`Confirm-SecureBootUEFI` returned `True`. `bcdedit /enum "{current}"`
printed:

```text
Windows Boot Loader
-------------------
identifier              {current}
device                  partition=C:
path                    \Windows\system32\winload.efi
description             Windows 11
locale                  en-US
inherit                 {bootloadersettings}
recoverysequence        {65d80d18-de86-11f1-aef6-7ced8de138dc}
displaymessageoverride  Recovery
recoveryenabled         No
isolatedcontext         Yes
allowedinmemorysettings 0x15000075
osdevice                partition=C:
systemroot              \Windows
resumeobject            {65d80d14-de86-11f1-aef6-7ced8de138dc}
nx                      OptIn
bootmenupolicy          Standard
bootstatuspolicy        IgnoreAllFailures
ems                     Yes
```

No `testsigning` entry is present, so test signing remains off, and Secure
Boot remains enabled. The operator had not yet reported snapshot completion
or the hypervisor/platform type when this check was recorded. No Secure Boot
change, test signing, catalog signing, driver installation, or Driver
Verifier step has been performed; those steps wait for snapshot confirmation.

### 10.7 Environment clarification: Azure-hosted VM, no snapshot (2026-12-20)

The VM operator later clarified that the Windows 11 system is an Azure-hosted
VM, not a locally controlled hypervisor VM, and stated that no snapshot was
taken. The Azure resource group, VM security type (Trusted Launch or
Standard), platform Secure Boot/vTPM settings, and any restore point or
managed-disk snapshot were not supplied.

The snapshot safety gate therefore remains unmet and no Secure Boot,
test-signing, catalog-signing, installation, or Driver Verifier step has been
executed. Azure manages Secure Boot through the VM security profile; Microsoft
documents that enabling Trusted Launch on an existing Gen2 VM requires the VM
to be deallocated and that rolling back Trusted Launch to the Standard security
type is a one-way operation on the same VM
(`https://learn.microsoft.com/en-us/azure/virtual-machines/trusted-launch-existing-vm`).
Confirm Azure control-plane access, whether the VM is dedicated/disposable,
its current security profile, and a restore-point/snapshot or rebuild path
before changing firmware or boot security settings.

### 10.8 Azure VM security profile captured from portal screenshot (2026-12-20)

The operator supplied an Azure portal screenshot for the VM showing:

| Setting | Value |
| --- | --- |
| `Availability zone` | `1` |
| `Zone Resiliency (Preview)` | `Disabled` |
| `Security type` | `Trusted launch` |
| `Enable secure boot` | `Enabled` |
| `Enable vTPM` | `Enabled` |
| `Integrity monitoring` | `Disabled` |
| `Health monitoring` | `Not enabled` |

This confirms Azure portal visibility of the VM configuration but does not
supply a resource group/VM name, a restore point or managed-disk snapshot, or
confirmation that the VM is dedicated and disposable. No Azure security
profile, Secure Boot, test-signing, signing, installation, or Driver Verifier
change has been made. When proceeding, the intended minimal platform change is
to keep `Security type` as `Trusted launch` and disable only `Enable secure
boot` (not switch to the one-way `Standard` security type), after confirming a
restore/snapshot path and disposable-VM status.

Later on 2026-12-20 the operator confirmed the VM is a testing VM and asked
whether to stop the VM and disable Secure Boot. A completed restore point or
snapshot was still not confirmed, and no Azure or guest change has been made.

On 2026-12-21 the operator reported creating a restore point and disabling
Secure Boot. Neither the restore point details nor the resulting in-guest
Secure Boot state have been captured yet. The next evidence is
`Confirm-SecureBootUEFI` returning `False` and `bcdedit` still showing no
`testsigning` entry before test signing is enabled.

### 10.9 Test signing enabled; certificate trust import blocked (2026-12-21)

The Azure portal screenshot now shows `Security type: Trusted launch`,
`Enable secure boot: Disabled`, `Enable vTPM: Enabled`, and
`Integrity monitoring: Disabled`. Inside the VM, `bcdedit /enum "{current}"`
showed `testsigning Yes`, and `Confirm-SecureBootUEFI` returned `False`.

The operator then ran:

```powershell
.\driver\sign-driver-test.ps1 -CatPath .\artifacts\driver\Release\x64\HyperDriveVmd\HyperDriveVmd.cat
```

The script found `signtool.exe` at
`C:\Program Files (x86)\Windows Kits\10\bin\10.0.26100.0\x64\signtool.exe`,
confirmed test signing was enabled, created a disposable code-signing
certificate with thumbprint
`0AEC2127BB27A98D83E0C6E5331FCD755CDBB712`, exported its public certificate,
completed the Root-store import (line 145) without error, and then failed at
line 146 while importing that certificate into the machine TrustedPublisher
store:

```text
Import-Certificate : Access is denied. (Exception from HRESULT: 0x80070005 (E_ACCESSDENIED))
At C:\HyperDriveX\driver\sign-driver-test.ps1:146 char:1
+ Import-Certificate -FilePath $cerPath -CertStoreLocation "Cert:\Local ...
```

The certificate exists in `Cert:\LocalMachine\My`; the `Root` import
completed before the line 146 failure, while `TrustedPublisher` trust is
missing. The catalog has not been signed, `signtool verify` has not run, and
no driver installation or Driver Verifier step has been attempted. Next:
confirm the session is elevated/high-integrity, verify the certificate in the
Root store, inspect the `TrustedPublisher` store policy/ACL, and retry the
`TrustedPublisher` import with `certutil -addstore -f` in an elevated shell.
If policy blocks machine TrustedPublisher writes, this VM cannot complete
test signing without changing that policy or using a test VM where
administrators can write that store.

### 10.10 Test-signed catalog and signature verification (2026-12-21)

After pulling `68120dc`, the operator re-ran the hardened test-signing script
from an elevated PowerShell:

```powershell
.\driver\sign-driver-test.ps1 -CatPath .\artifacts\driver\Release\x64\HyperDriveVmd\HyperDriveVmd.cat
```

The script found `signtool.exe` at
`C:\Program Files (x86)\Windows Kits\10\bin\10.0.26100.0\x64\signtool.exe`,
confirmed test signing was enabled, created a disposable code-signing
certificate, imported it into the machine `Root` and `TrustedPublisher` stores
with `certutil -addstore -f`, and successfully signed and verified the
catalog:

- Certificate subject/issuer: `HyperDrive X Test Driver (DISPOSABLE VM)`
- Certificate thumbprint: `6757CFE95F9512E6A6348F3A19DA8F1EEC489F78`
- Expires: `Mon Jan 04 13:21:35 2027`
- Sign result: `Successfully signed: C:\HyperDriveX\artifacts\driver\Release\x64\HyperDriveVmd\hyperdrivevmd.cat`; 1 file signed, 0 warnings, 0 errors.
- Verify result: `Successfully verified: C:\HyperDriveX\artifacts\driver\Release\x64\HyperDriveVmd\hyperdrivevmd.cat`; 1 file verified, 0 warnings, 0 errors; `Catalog signature verified.`
- Signed catalog SHA-256 reported by `signtool verify`: `89F37D28A25A6065A20F33144754125D25A46EA890D103C96DADCFBC89788FCB`
- `File is not timestamped.` was reported (expected for this ephemeral self-signed test certificate).

Follow-up diagnostics confirmed `xmidleg\xmidleg`, `IsInRole Administrator =
True`, high mandatory level (`S-1-16-12288`) and `BUILTIN\Administrators`
(`S-1-5-32-544`). `certutil -addstore -f TrustedPublisher` reported the
certificate was present in the store and completed successfully; the
`TrustedPublisher` registry ACL grants `BUILTIN\Administrators` `FullControl`.
The earlier `Import-Certificate` access-denied failure did not recur on the
`certutil` path.

The package is now **test-signed for this disposable VM only**. The original
unsigned catalog hash remains recorded in section 10.4; the signing script
modified only the catalog, so `.sys`/`.inf` were not rewritten and should keep
their section 10.4 hashes (re-confirm during the next capture). This is not
Microsoft production signing or attestation. Driver installation, Driver
Verifier, and runtime tests have not yet been performed. Next:
`driver\install-driver.ps1` on this disposable VM.

Post-signing artifact capture before installation (2026-12-21): `Get-FileHash`
and `Get-AuthenticodeSignature` on the signed package reported:

| Artifact | Bytes | SHA-256 (`Get-FileHash`) |
| --- | ---: | --- |
| `HyperDriveVmd.sys` | 22528 | `077425E07B53D39548BC6A92541C50689CA07B84FE0B262E969DC7DD1D88FEE2` |
| `HyperDriveVmd.inf` | 2413 | `FCA49D89859275169A1BAD6C9CE8B35816F63D6086E6E336D657DD542CA3B494` |
| `HyperDriveVmd.cat` (signed) | 2664 | `DAAB26B1B0EA89F0C9F1183807037973060CFD4197BA3B392840616C54A3D20C` |

`Get-AuthenticodeSignature` for `HyperDriveVmd.cat` returned `Status: Valid`,
`StatusMessage: Signature verified.`, subject
`CN=HyperDrive X Test Driver (DISPOSABLE VM)`, thumbprint
`6757CFE95F9512E6A6348F3A19DA8F1EEC489F78`. The raw file SHA-256 of the signed
catalog is `DAAB26B1...A3D20C`; the `89F37D28...788FCB` value that `signtool
verify` printed on its `Hash of file (sha256)` line is not the raw
`Get-FileHash` value, so it must not be cited as the signed `.cat` file hash.
The `.sys` and `.inf` hashes are unchanged from section 10.4.

The pasted transcript after signing contains no `install-driver.ps1`
invocation, and both `Get-PnpDevice` and `pnputil /enum-drivers` returned no
`HyperDriveVmd` entry, so installation has not yet been demonstrated. Next:
run the install script and capture its output and device status.

### 10.11 Test-signed install attempt: package staged, binding failed with 0xE000020B (2026-12-21)

After pulling `bc5091a`, the operator ran the installer from an elevated
PowerShell on the disposable VM:

```powershell
.\driver\install-driver.ps1 -InfPath .\artifacts\driver\Release\x64\HyperDriveVmd\HyperDriveVmd.inf
```

The script found the signed package, reported `Test signing is enabled
(disposable test VM only).`, and `pnputil /add-driver ... /install` staged it
successfully:

```text
Adding driver package:  HyperDriveVmd.inf
Driver package added successfully.
Published Name:         oem12.inf
Total driver packages:  1
Added driver packages:  1
```

The script then failed while calling `UpdateDriverForPlugAndPlayDevicesW`:

```text
DRIVER INSTALL FAILED:
UpdateDriverForPlugAndPlayDevicesW failed for ROOT\HYPERDRIVEVMD.
Win32 error -536870389: Unknown error (0xe000020b)
```

No `Get-PnpDevice` verification output or `Get-PnpDevice` device entry was
captured in this run because the script stopped at the failed binding call.
The error code itself identifies the root cause: Windows SDK
`um\setupapi.h` defines
`ERROR_NO_SUCH_DEVINST (APPLICATION_ERROR_MASK|ERROR_SEVERITY_ERROR|0x20B)`,
which is `0xE000020B` (`-536870389`). `UpdateDriverForPlugAndPlayDevicesW`
only updates an existing device matching the hardware ID; it returns this
error when no device matches `ROOT\HYPERDRIVEVMD` and does not create a
root-enumerated devnode. Microsoft's `devcon install` creates the root node
first with `SetupDiCreateDeviceInfoList`, `SetupDiCreateDeviceInfo`,
`SPDRP_HARDWAREID`, and `SetupDiCallClassInstaller(DIF_REGISTERDEVICE)`,
then calls `UpdateDriverForPlugAndPlayDevicesW`. The prior
`install-driver.ps1` skipped node creation, so the failed call was not a
signature/trust error; staging had already succeeded. The VM
`setupapi.dev.log` has not yet been captured for this pass.

Installer fix in this pass: `driver\install-driver.ps1` now uses a
self-contained `HyperDriveDeviceApi` C# helper that calls
`UpdateDriverForPlugAndPlayDevicesW`; when it returns `0xE000020B`
(`ERROR_NO_SUCH_DEVINST`), the script creates the root-enumerated device
node with `SetupDiCreateDeviceInfoList` / `SetupDiCreateDeviceInfoW` /
`SPDRP_HARDWAREID` / `SetupDiCallClassInstaller(DIF_REGISTERDEVICE)`, then
retries `UpdateDriverForPlugAndPlayDevicesW`. Errors are formatted in hex and
the `ERROR_NO_SUCH_DEVINST` hint is decoded explicitly. Local checks parsed
the script and compiled the C# helper with no errors; the fixed installer has
**not yet been rerun on the VM**. Next: pull this commit, rerun
`driver\install-driver.ps1 -InfPath ...`, and capture the full output plus
`Get-PnpDevice` / `pnputil /enum-devices` and the final device status. If it
still fails, capture `C:\Windows\INF\setupapi.dev.log` tail.

### 10.12 Fixed installer created a misnamed root node; expected ROOT\HYPERDRIVEVMD instance absent (2026-12-21)

After pulling `831c20d`, the operator re-ran:

```powershell
.\driver\install-driver.ps1 -InfPath .\artifacts\driver\Release\x64\HyperDriveVmd\HyperDriveVmd.inf
```

`pnputil /add-driver` reported the package already existed as `oem12.inf`.
The script printed `No existing device matches ROOT\HYPERDRIVEVMD
(0xE000020B); creating a root-enumerated device node.`, then
`Root-enumerated device node created; binding the driver package.` The binding
call returned success and execution reached `Verifying the PnP device`, then
stopped with:

```text
DRIVER INSTALL FAILED:
The install call returned success but no ROOT\HYPERDRIVEVMD device is present.
```

`Get-PnpDevice | Where-Object InstanceId -like 'ROOT\HYPERDRIVEVMD*'` produced
no output. `pnputil /enum-drivers` still showed the staged test-signed package:

```text
Published Name:     oem12.inf
Original Name:      hyperdrivevmd.inf
Provider Name:      HyperDrive X Project
Class Name:         SCSIAdapter
Class GUID:         {4d36e97b-e325-11ce-bfc1-08002be10318}
Driver Version:     12/18/2026 0.3.0.0
Signer Name:        HyperDrive X Test Driver (DISPOSABLE VM)
```

Root cause: `SetupDiCreateDeviceInfoW` with `DICD_GENERATE_ID` requires
`DeviceName` to be the root-enumerated device ID without the `ROOT\` prefix
and instance suffix (for this driver, `HYPERDRIVEVMD`), from which Windows
generates `ROOT\HYPERDRIVEVMD\0000`. The revised script instead passed the
INF class name `SCSIAdapter` as `DeviceName`, so the created instance was
root-enumerated under a name based on `SCSIAdapter`, not
`ROOT\HYPERDRIVEVMD\0000`. Because the `SPDRP_HARDWAREID` property was still
set to `ROOT\HYPERDRIVEVMD`, `UpdateDriverForPlugAndPlayDevicesW` found and
bound that node and returned success, while the script's expected-instance
filter found nothing. This was not a signature/trust failure. The actual
generated instance ID, device status, and `setupapi.dev.log` were not pasted
in this pass; they remain to be captured on the next run.

Installer fix in this pass: `driver\install-driver.ps1` now derives the root
device ID `HYPERDRIVEVMD` by stripping `ROOT\` from the hardware ID before
calling `SetupDiCreateDeviceInfoW`, and adds
`FindPresentInstancesByHardwareId` to enumerate present devices whose
`SPDRP_HARDWAREID` matches `ROOT\HYPERDRIVEVMD`. Any matching instance outside
`ROOT\HYPERDRIVEVMD\*` is removed (`pnputil /remove-device <id> /force`, with
`Remove-PnpDevice` fallback) before binding so the leftover misnamed node is
cleaned up automatically. Local checks parsed the script, compiled the C#
helper, and successfully ran the read-only hardware-ID enumeration on the
host (0 matches as expected). The fixed installer has **not yet been rerun on
the VM**. Next: pull this commit, rerun `install-driver.ps1`, and capture the
full installer output plus the `Get-PnpDevice` and `pnputil` verification
commands. If status is not `OK`, also capture
`Get-Content C:\Windows\INF\setupapi.dev.log -Tail 250`.

### 10.13 Third fixed-installer rerun: misnamed ROOT\SCSIADAPTER\0000 confirmed started; stale in-session C# helper blocked cleanup (2026-12-21)

After pulling `ec905ab`, the operator re-ran the installer in the same elevated
PowerShell session used for the earlier attempts:

```powershell
.\driver\install-driver.ps1 -InfPath .\artifacts\driver\Release\x64\HyperDriveVmd\HyperDriveVmd.inf
```

`pnputil /add-driver` reported the package already existed as `oem12.inf`,
printed `Driver package is up-to-date on device: ROOT\SCSIADAPTER\0000`, and
returned exit code 259 (the script treats a nonzero staging exit code as a
warning). The script then stopped at:

```text
C:\HyperDriveX\driver\install-driver.ps1 : Method invocation failed because
[HyperDriveDeviceApi] does not contain a method named
'FindPresentInstancesByHardwareId'.
```

Root cause of this pass's error: the earlier script versions loaded
`HyperDriveDeviceApi` into that PowerShell session via `Add-Type`, and the
`if (-not ("HyperDriveDeviceApi" -as [type]))` guard skipped compiling the
updated helper. PowerShell cannot replace an already-loaded .NET type in the
same session, so the new `FindPresentInstancesByHardwareId` method was missing.

Follow-up inspection produced the first concrete evidence of the misnamed
node. `Get-PnpDevice | Where-Object InstanceId -like 'ROOT\HYPERDRIVEVMD*'`
returned nothing, while `pnputil /enum-devices /class SCSIAdapter` showed:

```text
Instance ID:                ROOT\SCSIADAPTER\0000
Device Description:         HyperDrive X Virtual Disk Adapter
Class Name:                 SCSIAdapter
Class GUID:                 {4d36e97b-e325-11ce-bfc1-08002be10318}
Manufacturer Name:          HyperDrive X Project
Status:                     Started
Driver Name:                oem12.inf
```

This confirms the previous installer created a misnamed root node from the
`SCSIAdapter` class name, the test-signed `oem12.inf` package bound to it, and
the device reached `Started` under the wrong instance ID. The service still
cannot use it because it locates `ROOT\HYPERDRIVEVMD` by hardware ID; the node
was not removed during this run because the cleanup helper could not execute.

Installer fix: renamed the inline C# helper class to `HyperDriveDeviceApiV2`
(including its compiled-type guard and references) so a newly pulled script
compiles a fresh helper even in a PowerShell session that still holds the old
type. Local parse, C# compile, and read-only enumeration checks passed. Next:
pull this commit and rerun the same installer command in the existing or a new
elevated PowerShell session; the script should remove `ROOT\SCSIADAPTER\0000`,
create `ROOT\HYPERDRIVEVMD\0000`, bind, and report `Status=OK`. Capture the full
script output plus `Get-PnpDevice` for `ROOT\HYPERDRIVEVMD*` and
`pnputil /enum-devices /class SCSIAdapter`.

### 10.14 Test-signed driver installed and started as ROOT\HYPERDRIVEVMD\0000 (2026-12-21)

After pulling `3cbff38`, the operator reran the installer in elevated
PowerShell on the disposable VM:

```powershell
.\driver\install-driver.ps1 -InfPath .\artifacts\driver\Release\x64\HyperDriveVmd\HyperDriveVmd.inf
```

`pnputil /add-driver` still reported the package already existed as `oem12.inf`
and was up-to-date on `ROOT\SCSIADAPTER\0000`, returning exit code 259
(warning only). The fixed installer then removed the misnamed node:

```text
==> Creating/binding the root-enumerated adapter (ROOT\HYPERDRIVEVMD)
Removing mis-enumerated device node ROOT\SCSIADAPTER\0000 (hardware ID ROOT\HYPERDRIVEVMD, expected instance ID under ROOT\HYPERDRIVEVMD\).
Microsoft PnP Utility

Removing device:          ROOT\SCSIADAPTER\0000
Device removed successfully.

No existing device matches ROOT\HYPERDRIVEVMD (0xE000020B); creating a root-enumerated device node.
Root-enumerated device node created; binding the driver package.

==> Verifying the PnP device
  ROOT\HYPERDRIVEVMD\0000  status=OK  class=SCSIAdapter  name=HyperDrive X Virtual Disk Adapter

HyperDriveVmd adapter installed and started.
```

`Get-PnpDevice` confirmed the expected instance:

```text
InstanceId   : ROOT\HYPERDRIVEVMD\0000
FriendlyName : HyperDrive X Virtual Disk Adapter
Class        : SCSIAdapter
Status       : OK
Problem      : CM_PROB_NONE
```

`pnputil /enum-devices /class SCSIAdapter` listed only the four Microsoft SCSI
adapters plus the new device (the misnamed `ROOT\SCSIADAPTER\0000` entry was
gone):

```text
Instance ID:                ROOT\HYPERDRIVEVMD\0000
Device Description:         HyperDrive X Virtual Disk Adapter
Class Name:                 SCSIAdapter
Class GUID:                 {4d36e97b-e325-11ce-bfc1-08002be10318}
Manufacturer Name:          HyperDrive X Project
Status:                     Started
Driver Name:                oem12.inf
```

This is the first VM evidence that the test-signed `HyperDriveVmd` package
installs, binds, and starts under the expected root-enumerated instance ID. It
uses disposable-VM test signing only, not production signing. Still unverified:
SCSI INQUIRY/READ CAPACITY/disk appearance, SCM service install with
`-DriverBridge`, driver-open/IOCTL exchange, I/O, flush/unmap, Driver Verifier,
surprise removal, and uninstall/reinstall. Next: run
`installer\install-service.ps1 -DriverBridge` and capture the service log
showing `opened driver ROOT\HYPERDRIVEVMD`.

### 10.15 First SCM service install/start on VM: LocalSystem registration succeeded, start failed before runtime init due to SCM `argv[0]` (2026-12-21)

After pulling `a769619` and building the release binaries on the VM
(`cargo build --release -p hyperdrive-service -p hyperdrive-desktop`,
4m55s), the operator ran in elevated PowerShell:

```powershell
.\installer\install-service.ps1 -DriverBridge
```

The installer prepared `C:\ProgramData\HyperDriveX`, wrote the driver-bridge
`config.json`, copied `hyperdrive-service.exe` to
`C:\Program Files\HyperDriveX\hyperdrive-service.exe` (SHA-256
`DE41911ACF089D654C7A16965D0953A46F39A7F9C8C173060FE5F54490FBCFFF`), and
registered `HyperDriveXService` (`sc.exe qc` reported `TYPE : 10
WIN32_OWN_PROCESS`, `START_TYPE : 2 AUTO_START`, `ERROR_CONTROL : 1 NORMAL`,
`BINARY_PATH_NAME : C:\Program Files\HyperDriveX\hyperdrive-service.exe`,
`DISPLAY_NAME : HyperDrive X Service`, `SERVICE_START_NAME : LocalSystem`).
System event `7045` recorded the service installation at 1:50:45 PM. The
installer's `Start-Service` call then failed:

```text
Start-Service failed: Failed to start service 'HyperDrive X Service (HyperDriveXService)'.
```

`Get-Service` reported `Status: Stopped`, `StartType: Automatic`; `sc.exe
start` returned state `3 STOP_PENDING`, `WIN32_EXIT_CODE : 1066 (0x42a)`,
`SERVICE_EXIT_CODE : 1 (0x1)`, and `PID : 10224`. System SCM events showed
`7036` entered running, `7036` entered stopped, and `7024` terminated with
service-specific error "Incorrect function" at 1:50:46 PM. `service.log` did
not exist; `C:\ProgramData\HyperDriveX` contained only `config.json`
(194 bytes, written at 1:50:44 PM) with ACL
`BUILTIN\Users:(OI)(CI)(RX)`, `BUILTIN\Administrators:(OI)(CI)(F)`, and
`NT AUTHORITY\SYSTEM:(OI)(CI)(F)`. The config content was:

```json
{
    "bind_addr":  "127.0.0.1:47610",
    "vault_name":  "HyperDrive Vault",
    "client_device_name":  "XMidleg",
    "client_name":  "HyperDrive Desktop",
    "driver_bridge":  true
}
```

The installed binary itself ran correctly in console mode with a temporary
data directory (not `ProgramData`):

```powershell
$tmp = Join-Path $env:TEMP 'hdx-svc-diag'
& 'C:\Program Files\HyperDriveX\hyperdrive-service.exe' --console --data-dir $tmp --bind-addr 127.0.0.1:0 --run-seconds 2
```

It printed the ready banner for control API `127.0.0.1:50676`, exited 0, and
created `vault\`, `config.json` (350 bytes), `control.token` (64 bytes),
`identity.dpapi` (910 bytes), and `service.log` (363 bytes). The log showed
runtime starting, generated DPAPI-protected identity
`b4a0606dc9cedd6ed155c679c9c77a10`, control API listening, stopping, and
stopped. Locally (non-admin host, BOM-less UTF-8 config in a temp directory),
the release binary printed the ready banner, logged `driver bridge loop
starting` and `driver device ROOT\HYPERDRIVEVMD unavailable: Windows IOCTL
error 2; will retry` (expected without a local driver), then stopped cleanly.
An earlier local repro failure came from PowerShell 5.1 `Set-Content` adding a
UTF-8 BOM; the installer writes BOM-less UTF-8 and the VM config parsed fine.

Root cause: the Windows SCM always supplies at least one `ServiceMain`
argument, with `lpServiceArgVectors[0]` equal to the service name.
`windows-service` 0.8.1's `define_windows_service!` forwards all arguments
from `parse_service_arguments(0..argc)`, and `run_service` passed them
directly to `Options::parse`, which rejected `HyperDriveXService` with
`unknown argument: HyperDriveXService` before runtime creation, config
loading, or logging. `run_service` mapped the failure to
`ServiceSpecific(1)`, reported by SCM as Win32 `1066`
(`ERROR_SERVICE_SPECIFIC_ERROR`) and event `7024` "Incorrect function";
because the code set status to `Running` before parsing, events `7036`
running/stopped also appeared. Console mode has no service-name argument, so
the same installed binary succeeded. This matches the failure occurring before
any `vault/`, `identity.dpapi`, `service.log`, or `control.token` was written.

Fix in this pass (local only; not yet VM-verified):

- `windows/service/src/main.rs`: `scm_cli_arguments()` drops
  `lpServiceArgVectors[0]` before `Options::parse` while preserving any
  `StartService` arguments after it; service mode also carries the process
  command-line options (`PROCESS_OPTIONS`/`parse_service_options()`) so a
  custom `--data-dir` placed in the SCM `binPath` is no longer lost, with
  `StartService` arguments overriding binPath values. Six new binary tests
  cover the service-name-only case, extra args, an empty argument list, a
  genuinely unknown argument, binPath option retention, and `StartService`
  override. `start_runtime` directory-creation errors now include the data
  directory path.
- Startup/runtime failure diagnostics: `report_service_error` appends a
  timestamped error plus environment/cwd context to
  `%ProgramData%\HyperDriveX\service-error.log` (TEMP fallback) and makes a
  best-effort Application Event Log report (event ID `1001`, source
  `HyperDriveXService`) via `RegisterEventSourceW`/`ReportEventW`;
  `windows/service/Cargo.toml` enables `windows-sys` features
  `Win32_Security` and `Win32_System_EventLog`.
- `installer/install-service.ps1` prints the tail of `service-error.log` when
  present and names it in failure guidance.
- Local validation: `cargo fmt --all -- --check`, `cargo clippy -p
  hyperdrive-service --all-targets -- -D warnings`, `cargo test -p
  hyperdrive-service` (19 lib + 6 bin + 5 iSCSI + 11 runtime + 1 service = 42
  passed), and PowerShell parse check passed. Local release build produced
  `hyperdrive-service.exe` 2,905,088 bytes, SHA-256
  `41DE22D17B22E143791F106CB38B899CF210211AF2CD8AC478C758B4BCC71F0D`.

Still unverified: pulling this commit and rebuilding on the VM, rerunning
`installer\install-service.ps1 -DriverBridge`, confirming `HyperDriveXService`
stays running and `service.log` logs `driver bridge loop starting` and `opened
driver ROOT\HYPERDRIVEVMD ...`; LocalSystem DPAPI custody, service ACLs,
driver IOCTL/SCSI runtime, Driver Verifier, uninstall/reinstall, and
benchmarks.

### 10.16 SCM service started as LocalSystem and driver bridge opened the real HyperDriveVmd (2026-12-21)

After pulling `b9d8b84` and building the release binaries on the disposable VM
(`cargo build --release -p hyperdrive-service -p hyperdrive-desktop`,
13.24s), the operator ran in elevated PowerShell:

```powershell
.\installer\install-service.ps1 -DriverBridge
```

The installer prepared `C:\ProgramData\HyperDriveX`, set
`driver_bridge = True` in `config.json`, copied
`C:\HyperDriveX\target\release\hyperdrive-service.exe` to
`C:\Program Files\HyperDriveX\hyperdrive-service.exe` (SHA-256
`2CF01CAD6FB2C93E9F4D1F816D9AE624A4600C432D3EF73AFFE5481D9520D8C8`), and
registered `HyperDriveXService` with
`binPath: "C:\Program Files\HyperDriveX\hyperdrive-service.exe"` and
`[SC] ChangeServiceConfig SUCCESS`. The installer then reported
`HyperDriveXService is running.` The VM-built binary hash differs from the
local release build hash in section 10.15
(`41DE22D17B22E143791F106CB38B899CF210211AF2CD8AC478C758B4BCC71F0D`); both
are recorded as built in their own environment, not claimed byte-identical.

`Get-Service HyperDriveXService | Format-List Name,Status,StartType` reported:

```text
Name      : HyperDriveXService
Status    : Running
StartType : Automatic
```

`config.json` in `C:\ProgramData\HyperDriveX` contained:

```json
{
    "bind_addr":  "127.0.0.1:47610",
    "vault_name":  "HyperDrive Vault",
    "client_device_name":  "XMidleg",
    "client_name":  "HyperDrive Desktop",
    "driver_bridge":  true
}
```

`Get-Content "$env:ProgramData\HyperDriveX\service.log" -Tail 80` contained
five lines:

```text
1797861888833 1 info service runtime starting (version 0.1.0, data dir C:\ProgramData\HyperDriveX)
1797861888833 2 info generated and DPAPI-protected new service identity 9cbdca2a93a71cafa011079dd88db167
1797861888842 3 info control API listening on 127.0.0.1:47610
1797861888842 4 info driver bridge loop starting
1797861888847 5 info opened driver ROOT\HYPERDRIVEVMD (ABI v1, driver 0.3.0, max 256 blocks, 64 in flight, capabilities 0xF)
```

This is the first VM evidence that `HyperDriveXService` starts through the SCM
as LocalSystem after the `argv[0]` fix, initializes its runtime and log under
`C:\ProgramData\HyperDriveX`, binds the loopback control API, starts the driver
bridge loop, opens `ROOT\HYPERDRIVEVMD`, and gets a valid `GET_VERSION` reply
(ABI v1, driver 0.3.0, max 256 blocks, 64 in flight, capabilities `0xF`). No
`service-error.log` output appeared in the transcript, and these five lines
contain no bridge or runtime warnings; the new LocalSystem DPAPI identity is
`9cbdca2a93a71cafa011079dd88db167`.

Still unverified in this pass: the control API `status` response (including
`driver_bridge_active` and `driver_bridge` counters), whether the bridge's
ongoing `GET_PENDING_REQUEST` and `QUERY_DEVICE_STATE` polls succeed, DPAPI
unprotect and identity persistence across a service restart as LocalSystem, the
effective service/data-directory ACLs, phone pairing/connection, the
`configured driver`/`CONFIGURE_DEVICE` exchange, SCSI INQUIRY/READ CAPACITY/disk
appearance, Disk Management/NTFS/I/O/flush/UNMAP through the driver, Driver
Verifier, uninstall/reinstall, and benchmarks. This remains disposable-VM
test-signed, non-production driver evidence.

Next: query the control API `status` over loopback with `control.token` and
restart `HyperDriveXService` to confirm the runtime reopens the driver and keeps
the same DPAPI identity without a new "generated and DPAPI-protected" line.

### 10.17 Control API status, LocalSystem restart/DPAPI persistence, and ACL capture (2026-12-21)

On the same disposable Azure-hosted Windows 11 test VM (test-only signing,
`HyperDriveXService` running as LocalSystem), the operator first sent an
authenticated control request with the flat shape
`{"id":1,"command":"status"}`. The service parsed authentication successfully
and replied:

```text
{"code":"invalid_request","message":"malformed control request: invalid type: string \"status\", expected internally tagged enum ControlCommand at line 1 column 26"}
```

`ControlRequest` wraps `ControlCommand`, which is internally tagged with
`"command"`, so the wire request is nested. A documentation/assertion-only
follow-up (`0f3a140`) documented the envelope and added round-trip/negative
assertions inside the existing `control-api` wire test (still 7 tests). The
operator then resent:

```json
{"id":1,"command":{"command":"status"}}
```

The request succeeded and returned:

```text
service_version          : 0.1.0
identity_device_id       : 9cbdca2a93a71cafa011079dd88db167
identity_fingerprint     : 6ebf82bbffee9dd3a30d25ba0687a1c7ca5a4629fb396ac72eb0c0e9bcb8f9d5
driver_bridge_configured : True
driver_bridge_active     : True
driver_version           : 0.3.0
abi_version              : 1
max_inflight             : 64
queue_depth              : 64
in_flight                : 0
completed_requests       : 0
failed_requests          : 0
last_error               :
last_error_unix_ms       :
```

Raw `driver_bridge` JSON was:

```json
{
    "abi_version":  1,
    "active":  true,
    "completed_requests":  0,
    "driver_version":  "0.3.0",
    "failed_requests":  0,
    "in_flight":  0,
    "max_inflight":  64,
    "queue_depth":  64
}
```

This is the first VM evidence that the control API is reachable with the
LocalSystem-owned token and that `StatusReport.driver_bridge` reports the live
driver and bridge state (`active`, ABI 1, driver 0.3.0, queue/in-flight limits
64 and 64) with no error while idle. The bridge counters were zero at this idle
point because no phone/disk request had been submitted yet; this does not yet
prove steady-state `GET_PENDING_REQUEST`/`QUERY_DEVICE_STATE` behavior.

Next, in elevated PowerShell, the operator captured `control.token` status and
`service.log` line count, ran `Restart-Service -Name HyperDriveXService -Force`,
and polled until the service was `Running` and the control API answered again.
The comparison reported:

```text
service_status                : Running
start_type                    : Automatic
identity_device_id_before     : 9cbdca2a93a71cafa011079dd88db167
identity_device_id_after      : 9cbdca2a93a71cafa011079dd88db167
identity_fingerprint_before   : 6ebf82bbffee9dd3a30d25ba0687a1c7ca5a4629fb396ac72eb0c0e9bcb8f9d5
identity_fingerprint_after    : 6ebf82bbffee9dd3a30d25ba0687a1c7ca5a4629fb396ac72eb0c0e9bcb8f9d5
identity_unchanged            : True
identity_created_lines_before : 1
identity_created_lines_after  : 1
driver_bridge_configured      : True
driver_bridge_active          : True
driver_version                : 0.3.0
abi_version                   : 1
max_inflight                  : 64
queue_depth                   : 64
in_flight                     : 0
completed_requests            : 0
failed_requests               : 0
last_error                    :
```

`service.log` lines appended since the restart were:

```text
1797862646922 6 info service stopping
1797862646922 7 info driver bridge loop stopped
1797862646934 8 info service stopped
1797862647178 1 info service runtime starting (version 0.1.0, data dir C:\ProgramData\HyperDriveX)
1797862647181 2 info control API listening on 127.0.0.1:47610
1797862647182 3 info driver bridge loop starting
1797862647188 4 info opened driver ROOT\HYPERDRIVEVMD (ABI v1, driver 0.3.0, max 256 blocks, 64 in flight, capabilities 0xF)
```

The sequence numbers reset to 1 in the new process, and the new start logged no
`generated and DPAPI-protected new service identity` line; the identity-created
line count stayed at 1. `service-error.log` was reported `not present`. This
confirms LocalSystem DPAPI unprotection of `identity.dpapi` across a service
restart, identity/fingerprint persistence, clean SCM stop/start, and reopening
of the real test-signed driver with another valid `GET_VERSION` on the
disposable VM.

Effective ACL capture from the same session:

```text
C:\ProgramData\HyperDriveX BUILTIN\Users:(OI)(CI)(RX)
                           BUILTIN\Administrators:(OI)(CI)(F)
                           NT AUTHORITY\SYSTEM:(OI)(CI)(F)

C:\ProgramData\HyperDriveX\control.token BUILTIN\Users:(I)(RX)
                                         BUILTIN\Administrators:(I)(F)
                                         NT AUTHORITY\SYSTEM:(I)(F)

C:\ProgramData\HyperDriveX\identity.dpapi BUILTIN\Users:(I)(RX)
                                          BUILTIN\Administrators:(I)(F)
                                          NT AUTHORITY\SYSTEM:(I)(F)
```

Observed ACL finding: both `control.token` and `identity.dpapi` were created by
the service on first start and inherited `Users:(I)(RX)` from the data
directory; the installer's pre-start `Users:R` grant on `control.token` only
runs when the token already exists, and it did not tighten `identity.dpapi`.
`Users` read on `control.token` is intentional for the desktop, while `RX` vs
`R` and `Users` read on the DPAPI blob were not tightened. Local follow-up in
this pass adds a post-start `icacls` step to `installer\install-service.ps1`
that removes inheritance and re-applies explicit ACLs: `SYSTEM`/`Administrators`
full control plus `Users:R` on `control.token`, and `SYSTEM`/`Administrators`
full control only on `identity.dpapi` and `vault.key.dpapi` when present. That
script change passed a PowerShell parser check but has not yet been rerun on
the VM; the DPAPI blob remains user-account-bound under LocalSystem.

Still unverified after this section: steady-state driver-bridge IOCTL polling
with an active phone/disk, phone pairing/connection and `CONFIGURE_DEVICE`,
SCSI INQUIRY/READ CAPACITY/disk appearance in Disk Management, NTFS/I/O/flush/
UNMAP, the post-start ACL tightening on the VM, Driver Verifier,
uninstall/reinstall, benchmarks, production signing, and independent review.
This remains disposable-VM test-only, non-production evidence.

### 10.18 Post-start ACL tightening verified on VM (2026-12-21)

After pulling `a679098` (post-start ACL step in `installer\install-service.ps1`)
and rerunning it elevated with `-DriverBridge`, the operator captured the
service state and effective ACLs on the same disposable Azure-hosted Windows
11 test VM (test-only signing, `HyperDriveXService` as LocalSystem):

```text
Name      : HyperDriveXService
Status    : Running
StartType : Automatic

C:\ProgramData\HyperDriveX\control.token BUILTIN\Administrators:(F)
                                         NT AUTHORITY\SYSTEM:(F)
                                         BUILTIN\Users:(R)

C:\ProgramData\HyperDriveX\identity.dpapi BUILTIN\Administrators:(F)
                                          NT AUTHORITY\SYSTEM:(F)
```

`Test-Path "$env:ProgramData\HyperDriveX\vault\vault.key.dpapi"` returned false
(no DPAPI-mode vault key exists yet on this VM), so the installer's
`vault.key.dpapi` ACL branch was not exercised by this capture.

The installer's post-start `icacls` step now re-applies explicit ACLs with
`/inheritance:r` after the service creates the token/identity:
`control.token` grants full control to `Administrators` and `SYSTEM` plus
read-only to `Users`; `identity.dpapi` grants full control only to
`Administrators` and `SYSTEM`. Both outputs show no inherited `(I)` entries,
closing the 10.17 finding where fresh files inherited `Users:(I)(RX)` from the
data directory. The service stayed `Running`/`Automatic` after the installer
rerun; the next step is to confirm the LocalSystem DPAPI identity/fingerprint
and `driver_bridge_active` again via `status` (or include it with the phone
pairing/connect run) and exercise the `vault.key.dpapi` ACL branch once a
DPAPI-mode vault is created.

Still unverified after this section: ID/status output immediately after this
installer rerun, the `vault.key.dpapi` ACL branch, steady-state driver-bridge
IOCTL polling with an active phone/disk, phone pairing/connection and
`CONFIGURE_DEVICE`, SCSI INQUIRY/READ CAPACITY/disk appearance in Disk
Management, NTFS/I/O/flush/UNMAP, Driver Verifier, uninstall/reinstall,
benchmarks, production signing, and independent review. This remains
disposable-VM test-only, non-production evidence.

### 10.19 VM desktop launch failure (OpenGL 1.1) and local wgpu/DirectX 12 fix (2026-12-21)

On the same disposable Azure-hosted Windows 11 test VM (test-only signing),
the deployed `C:\Program Files\HyperDriveX\hyperdrive-desktop.exe` was
7,511,040 bytes, SHA-256
`E5DEE391D2E2B850F0D02F6020DD18F15C7D7EBABBC76DA1D90D0A69EC11A8B9` (the old
`glow` build). Launching it from an RDP PowerShell with stdout/stderr redirected
showed the process had already exited with no window and empty stdout, and
stderr contained:

```text
Error: OpenGL(PainterError("egui_glow requires opengl 2.0+. "))
```

The VM reported both display adapters:

```text
Name          : Microsoft Hyper-V Video
DriverVersion : 10.0.22621.1
Status        : OK

Name          : Microsoft Remote Display Adapter
DriverVersion : 10.0.22621.7649
Status        : OK
```

Root cause: those RDP/Hyper-V display adapters expose only OpenGL 1.1, while
`eframe`'s `egui_glow` backend requires OpenGL 2.0+.

Local fix (not yet VM-verified):

- `windows/desktop/Cargo.toml`: `eframe` features changed from
  `["clipboard", "default_fonts", "glow"]` to
  `["clipboard", "default_fonts", "wgpu"]`.
- `windows/desktop/src/main.rs`: `native_options()` sets
  `create_new.instance_descriptor.backends = eframe::wgpu::Backends::DX12`
  under `#[cfg(target_os = "windows")]`, so Windows uses DirectX 12 (with the
  Windows WARP software-adapter fallback) instead of OpenGL or Vulkan.
- Rationale for restricting to DX12: an unrestricted local wgpu build first
  crashed in the local host's Intel Vulkan driver `igvk64.dll` with exception
  `0xC0000005` (process exit code `-1073741819`), while the DX12-only build
  launched normally; a smoke that redirected stdout/stderr exited early with
  no diagnostics, so the successful local smoke used a normal `Start-Process`.
- `Cargo.lock` updated for the added `wgpu`/`egui-wgpu`/`windows` crates.

Local validation of the fix on this host:

- `cargo check -p hyperdrive-desktop`: PASS.
- `cargo fmt --all -- --check`: PASS.
- `cargo clippy -p hyperdrive-desktop --all-targets -- -D warnings`: PASS.
- `cargo test -p hyperdrive-desktop`: PASS (11 passed).
- `cargo test --workspace`: PASS (367 passed).
- `cargo build --release -p hyperdrive-desktop`: PASS; new
  `target/release/hyperdrive-desktop.exe` is 14,295,552 bytes, SHA-256
  `B48EB22B9B5670CA0EB7F582D22039045126301C6FBC0A8E8798BE228E4E9721`.
- Normal local launch smoke: the wgpu/DX12 process stayed alive after 5 s with
  window title `HyperDrive X`, `Responding=True`, and closed cleanly.

Not yet verified on the VM: rebuilding after `git pull` and `cargo build
--release -p hyperdrive-desktop`, redeploying with
`installer\deploy-desktop.ps1`, and launching the new binary over RDP. After
the desktop opens on the VM, the remaining matrix is still pending: post-rerun
control-API `status` identity/fingerprint confirmation, phone
pairing/connection and `CONFIGURE_DEVICE`, steady-state driver-bridge polling,
SCSI disk appearance/I/O/flush/UNMAP, the `vault.key.dpapi` ACL branch, Driver
Verifier, uninstall/reinstall, benchmarks, production signing, and independent
security review. This remains disposable-VM test-only, non-production evidence.

### 10.20 Paired-client re-pairing routing fix (2026-12-21; local only, VM verification pending)

The operator reported this desktop error while attempting phone pairing against
the service on the disposable Azure-hosted Windows 11 test VM (test-only
signing):

```text
Pair failed: pairing error: pairing exchange: transport I/O error: peer closed connection without sending TLS close_notify: https://docs.rs/rustls/latest/rustls/manual/_03_howto/index.html#unexpected-eof (pairing_failed)
```

Code inspection found a routing defect in `android/transport/src/lib.rs`
(`handle_connection`): after the TLS 1.3 handshake completed, any peer whose
certificate fingerprint was already in Android's paired-client set was routed
to `serve_hdp_session` before checking whether the connection carried a pairing
request. When a pairing offer was active and a previously paired Windows
computer tried to pair again (for example after desktop state loss/re-pairing),
its 37-byte `HDXP` pairing request was read as an HDP frame, rejected as bad
`HDPX` magic, and the socket closed without a pairing response. The Windows
client then failed while reading the 6-byte pairing response with the reported
unexpected-EOF error. A fresh Windows identity not yet in Android's paired set
was routed to `handle_pairing` and did not hit this branch; if the phone's
`Paired computers` count is `0`, another cause (phone host stopped/cancelled,
connection/network loss, or app killed during the exchange) must be checked
from `service.log` and phone state.

Local fix:

- `shared/secure-transport/src/pairing.rs` / `lib.rs`: exported
  `PAIRING_MAGIC` (`HDXP`).
- `shared/secure-transport/src/tls.rs`: added a small replay buffer to
  `ServerStream` and `ServerStream::read_prefix_cancellable`, which reads the
  first decrypted bytes with the existing 10 s timeout and 100 ms cancellation
  polling, then replays them to subsequent reads unchanged.
- `android/transport/src/lib.rs`: with an active pairing offer, an
  already-paired certificate now has its first four decrypted bytes inspected:
  `HDXP` routes to `handle_pairing`, anything else continues to
  `serve_hdp_session`. Unpaired peers during an active offer still go directly
  to `handle_pairing`, and connections with no active offer keep the previous
  pinned-handshake/session routing.
- `android/transport/tests/transport.rs`: added two loopback regression tests:
  `paired_client_can_pair_again_while_offer_is_active` (already-paired client
  completes `pair_as_client` with `Accepted`, paired count stays 1, pairing
  count increments) and
  `paired_client_hdp_session_opens_during_active_pairing_offer` (already-paired
  client still completes AUTH and reaches `ACTIVE` while a pairing offer is
  active, exercising prefix replay on the HDP path).

Local validation on this Windows host (2026-12-21):

- `cargo fmt --all -- --check`: PASS.
- `cargo clippy -p hyperdrive-secure-transport -p hyperdrive-android-transport --all-targets -- -D warnings`: PASS.
- `cargo test -p hyperdrive-secure-transport -p hyperdrive-android-transport`: PASS (`shared/secure-transport` 16 tests; `android/transport` 3 unit + 12 loopback tests).
- `cargo test --workspace`: PASS (**375 passed, 0 failed, 0 ignored**; includes the 6 pre-existing `windows/service/src/main.rs` tests omitted from the earlier 367 table).

Not yet verified: rebuilding the Android native library/APK with this commit
(no Android SDK/NDK or device on this host), installing it on the phone, and
retrying pairing against the VM service. The VM may still show the old
behavior until the phone APK is rebuilt or the paired set is cleared. For the
next VM attempt, record: phone `Paired computers` count and `Forget all` usage;
exact `Advertised phone address` (a Tailscale `100.x.y.z` address must be typed
manually because the app only lists site-local IPv4 addresses) and
`Listening on port`; `Test-NetConnection <phone-ip> -Port <port>` from the VM;
`Get-Content C:\ProgramData\HyperDriveX\service.log -Tail 30`; and
`Get-Content C:\ProgramData\HyperDriveX\paired_servers.json`. This is
disposable-VM test-only, non-production evidence; Driver Verifier,
uninstall/reinstall, benchmarks, production signing, and independent review
remain pending.

### 10.21 Test-only file-backed virtual phone simulator and local service E2E smoke (2026-12-22; local loopback only, VM/phone verification pending)

To test the Windows service pairing/connection/remote-I/O path without an
Android phone or emulator, this pass added a host-side Rust workspace member
`tools/virtual-phone` (package/binary `hyperdrive-virtual-phone`) and the
PowerShell wrapper `scripts/virtual-phone.ps1`. It is a **test-only tool**, not
a third user-facing product and not an Android runtime. It uses the same
`hyperdrive-android-transport`, `hyperdrive-server`, `hyperdrive-storage`,
`hyperdrive-secure-transport`, and `hyperdrive-control-api` crates as the
product: a pinned TLS 1.3 listener with one-time `HDX1:` pairing offers and exact
certificate pinning, the HDP server host, the journaled v1/v2 block store, and
the real control-API client.

**Test-only custody warning:** the simulator stores its device identity
`identity.bundle` and, in encrypted mode, its random 32-byte `volume.key` as
plain files in its data directory (default
`%LOCALAPPDATA%\HyperDriveX-VirtualPhone`, otherwise a temp directory). They
are not protected by Android Keystore or Windows DPAPI, are not platform
keystores, and do not replace real-phone/APK/Keystore verification. Do not put
real user data in a simulator directory, do not commit or share one, and treat
it as disposable test state. `paired_clients.txt` and the active
`pairing_offer.txt` are also plain files without special ACL hardening.

Data-directory layout:

```text
<DataDir>/
  storage/hyperdrive.hdx    journaled block store (encrypted format v2 by default)
  identity.bundle           test-only TLS identity/certificate bundle
  disk.uuid                 32 lowercase hex chars + newline, nonzero
  volume.key                32 raw random bytes (encrypted mode only)
  paired_clients.txt        one 64-char lowercase hex fingerprint per line
  pairing_offer.txt         active single-line HDX1:... offer (when offering)
```

- Defaults mirror the Android phone: encrypted **format v2** store (key epoch
  1), 10 GiB (`2621440` blocks of 4096 bytes), 4 MiB journal, 4 MiB checkpoint,
  `MAX_REQUEST_BLOCKS = 256`, device name `HyperDrive Mobile`, read-write,
  TRIM/UNMAP enabled. `--plaintext` uses format v1 with no `volume.key`;
  `--capacity-mib`, `--journal-bytes`, `--checkpoint-bytes`, `--read-only`,
  `--no-trim`, `--device-name`, `--pair-name`, `--bind-addr`, `--port`, and
  `--advertise-host` override defaults for newly created stores or advertising.
- Existing store files are never silently regenerated: a missing
  `identity.bundle`, `disk.uuid`, or `volume.key` beside an existing
  `storage/hyperdrive.hdx` is refused with a `--plaintext` hint, and
  encrypted/plaintext mode mismatches map to errors that mention `--plaintext`.
  `paired_clients.txt` is parsed (strict 64-char lowercase hex, nonzero,
  duplicates deduped, blank lines skipped) **before** any directory/file is
  created; malformed content is rejected without touching the data directory.
- Startup removes a stale `pairing_offer.txt` only after the store/listener is
  ready, writes each active offer atomically, refreshes it before the
  ~120-second expiry, and removes it after pairing is accepted, on cancel, or
  on shutdown.
- **Same-machine auto-pair:** when a readable `control.token` is available via
  `--service-data-dir <DIR>` (default `%ProgramData%\HyperDriveX` or
  `HYPERDRIVEX_DATA_DIR`) or `--control-token-file <PATH>`, the simulator talks
  to `--control-addr` (default `127.0.0.1:47610`), submits the pairing offer
  once via `ControlCommand::Pair`, then retries `ControlCommand::Connect` until
  `--auto-pair-wait-secs` (default 5). Successful output includes the paired
  server, `ACTIVE` connection, remote disk geometry, and policy. Missing token
  or failed auto-pair falls back to the manual instructions; if pairing was
  accepted but connect did not finish, it prints `Click "Connect"` instead of
  reusing the consumed offer. (The control client rejects non-loopback
  endpoints, so auto-pair is a same-machine flow.)
- **Cross-machine/manual pairing:** `--no-auto-pair` (wrapper `-ManualPair`) or
  an unavailable token prints a manual `HDX1:` offer saved in
  `pairing_offer.txt` and the exact desktop labels `Pair & Connect` ->
  `Pair a phone` -> `Pair phone` -> `Connect`. For a Windows desktop on another
  host, advertise a reachable address with `--advertise-host <HOST>` (for
  example a Tailscale `100.x.y.z` address entered manually) and ensure the
  listener/port is reachable (default bind is `0.0.0.0:0`; `--port` fixes the
  port).
- **`--verify-io`:** after a connection is observed, reads control `status`
  and requires an active connection with read-write policy and TRIM enabled,
  writes a deterministic nonzero pattern to the last LBA with `fua: true`,
  flushes (`Some(1)`), reads and compares it, sends `RemoteUnmap`, and requires
  the readback to be all zeros. `--verify-io` with `--read-only` or `--no-trim`
  is rejected at CLI validation with `error: --verify-io requires TRIM; remove
  --read-only and/or --no-trim` (exit 2). In manual mode the CLI polls status
  when a token is readable and exits 1 if verification was requested but no
  active connection was ever observed.
- Interactive stdin commands `stop`, `quit`, or `exit` (and `--run-seconds`)
  stop the listener cleanly, persist paired-client changes, and remove the
  active offer; `--run-seconds N` exits after N seconds.

Wrapper usage from the repository root (or any working directory; relative
paths resolve against the caller's location, and the wrapper forwards to
`cargo run --release -p hyperdrive-virtual-phone -- ...`, returning cargo's exit
code):

```powershell
.\scripts\virtual-phone.ps1 -ServiceDataDir .\dev-data\service -ControlAddr 127.0.0.1:47610 -VerifyIo -RunSeconds 15
.\scripts\virtual-phone.ps1 -ManualPair -AdvertiseHost 100.64.1.20 -VerifyIo
```

The direct binary `target\release\hyperdrive-virtual-phone.exe` accepts the same
long flags shown by `--help`.

Local validation on this Windows host (2026-12-22):

- `cargo fmt --all -- --check`: PASS.
- `cargo clippy --workspace --all-targets -- -D warnings`: PASS.
- `cargo test --workspace`: PASS (**383 passed, 0 failed, 0 ignored**; 8 new
  tests in `tools/virtual-phone/tests/simulator.rs`: encrypted persistence and
  refusal to regenerate missing identity/key/UUID, plaintext v1 without
  `volume.key`, paired-client fingerprint persistence, offer refresh/clear,
  malformed/zero paired-client rejection before file creation, control-API
  auto-pair/connect, `verify_remote_io` roundtrip, and control-token
  validation/resolution).
- `cargo build --release -p hyperdrive-service -p hyperdrive-virtual-phone`:
  PASS. (Only these two packages were rebuilt in release for this pass; a full
  `cargo build --workspace --release` and Linux/cross-platform CI run were not
  performed.)
- PowerShell 5.1 parser check on `scripts\virtual-phone.ps1`: PASS.
- CLI smokes: `--help` exit 0; `"stop" | hyperdrive-virtual-phone.exe
  --no-auto-pair ...` exit 0 with the manual pairing steps;
  `--verify-io --read-only` exits 2 with the TRIM error above.

Direct local loopback release smoke (console service `--console --data-dir
<temp>\service --bind-addr 127.0.0.1:62624`, simulator `--data-dir
<temp>\phone --service-data-dir <temp>\service --control-addr
127.0.0.1:62624 --verify-io --run-seconds 3`):

- Run 1: created `format v2 (encrypted, key epoch 1)`, `2621440` blocks
  (`10240 MiB`), `4096`-byte blocks. Auto-pair connected with state `ACTIVE`;
  service paired client fingerprint
  `bc13015dcf7b4be7a82c70e7d6a2fdcfc918af9250d15063060206ac65219cce` was
  saved. Remote verification passed at LBA `2621439` (committed sequence `1`)
  and the post-UNMAP readback was all zeros.
- Run 2 (same phone and service directories): reloaded `Paired clients : 1
  loaded (1 persisted)`, same device identity/fingerprint
  (`0483405d98fb0d56baef860fe06d9364476a3f8e5b3377944b576edbbd07cb35`), recovery
  reported `generation 2, recovered transactions 1, replayed 248 bytes, tail
  discarded true`, auto-pair connected `ACTIVE`, and verification passed with
  committed sequence `3`.
- Persistence check: identity hash equal, volume key equal, paired-client file
  equal with 1 line, `pairing_offer.txt` absent, files present
  `disk.uuid`, `identity.bundle`, `paired_clients.txt`,
  `storage\hyperdrive.hdx`, `volume.key`; store head magic `HDB1` with format
  version 2 and file size `10812923904` bytes; service stopped gracefully with
  exit 0.

Wrapper end-to-end smoke from a different working directory with relative
`-DataDir .\phone -ServiceDataDir .\service` against a console service on port
`62662`:

- Auto-pair with `-CapacityMiB 2 -JournalBytes 65536 -CheckpointBytes 4096
  -VerifyIo -RunSeconds 2 -AutoPairWaitSecs 2`: exit 0, connected `ACTIVE`,
  verification passed at LBA `511`, committed sequence `1`.
- `-ManualPair -RunSeconds 1`: exit 0 and printed `Auto-pair disabled
  (--no-auto-pair).` plus the exact desktop manual-step labels.
- `-ReadOnly -VerifyIo -RunSeconds 1`: propagated exit code `2` and `error:
  --verify-io requires TRIM; remove --read-only and/or --no-trim`; service
  stopped with exit 0.

What this does **not** verify: this is local loopback evidence only. It does
not exercise a real phone, Android app/APK, Android Keystore, JVM/NDK build,
Windows iSCSI Initiator, Disk Management/NTFS, SCSI/disk I/O or driver path,
VM service pairing/`CONFIGURE_DEVICE`, Driver Verifier, mid-mount reconnect, or
performance; `--verify-io` covers one LBA's FUA write/flush/read/UNMAP semantics
through the service control API, not filesystem behavior or power-loss
durability. Running the simulator on the disposable VM (for example to test the
desktop-to-service pairing/connect UI without the physical phone) also remains
pending. File-backed identity/volume key custody is test-only and does not
change the production security model.

### 10.22 VM simulator auto-pair/connect and remote verification against installed service (2026-12-22; same-VM control-API/simulator evidence only)

On the disposable Azure-hosted Windows 11 test VM (`C:\HyperDriveX`, user
`xmidleg`), after pulling `82caf31`, the pre-check confirmed the installed
service was already listening on the loopback control port:

```text
Address    Port  PID Process
-------    ----  --- -------
127.0.0.1 47610 3412 hyperdrive-service

Name                Status StartType
----                ------ ---------
HyperDriveXService Running Automatic
```

Because the installed `HyperDriveXService` owns `127.0.0.1:47610`, a second
console service must not be started on that port; this run used the running
installed service directly. Command:

```powershell
.\scripts\virtual-phone.ps1 -VerifyIo -RunSeconds 15
```

- The wrapper built the test-only simulator in release mode on the VM
  (`Finished 'release' profile [optimized] target(s) in 1m 09s`) and ran
  `target\release\hyperdrive-virtual-phone.exe --data-dir
  C:\Users\xmidleg\AppData\Local\HyperDriveX-VirtualPhone --verify-io
  --run-seconds 15`.
- Simulator startup printed the test-only custody warning, opened/created its
  default data directory as encrypted `format v2 (encrypted, key epoch 1)`,
  `2621440` blocks (`10240 MiB` of `4096`-byte blocks), journal/checkpoint
  `4194304` bytes, max request `256` blocks, device `HyperDrive Mobile` (serial
  `959005e8300939f05d81bce76799a901`), identity device id
  `2d2e264aa42064d671ca2ee1b62832a1` / fingerprint
  `a248446ec0a5a2a25ce7005fb3bbe3903b7e0091e2cccf38953431e5ad1ce029`, listener
  `0.0.0.0:0` advertised as `127.0.0.1:51205`, policy `read-write, TRIM
  enabled`, `Paired clients : 0 loaded (0 persisted)`, and recovery
  `generation 1, recovered transactions 0, replayed 0 bytes, tail discarded
  false`.
- It created a one-time `HDX1:` pairing offer (saved to `pairing_offer.txt`,
  endpoint `127.0.0.1:51205`) and auto-paired with the Windows service at
  `127.0.0.1:47610` through the loopback control API. Output reported
  `Pairing and connection established.`, paired server `HyperDrive Virtual
  Phone (a248446e...)`, connection `session 4077812123131524211, state ACTIVE,
  endpoint 127.0.0.1:51205`, remote disk `2621440 blocks of 4096 bytes (0
  allocated), max request 256 blocks`, and policy `read-write, TRIM enabled`.
- The simulator saved paired client fingerprint
  `6ebf82bbffee9dd3a30d25ba0687a1c7ca5a4629fb396ac72eb0c0e9bcb8f9d5` (the
  installed service's identity fingerprint observed in section 10.17).
- `--verify-io` passed at LBA `2621439` with `4096`-byte blocks: write/readback
  matched after FUA write + flush (`committed sequence 1`), then 1 block was
  UNMAPped and the readback returned all zeros. The run ended with `Virtual
  phone stopped.`

Scope and limits: this is same-VM loopback control-API/simulator evidence
against the installed `HyperDriveXService`, not desktop-UI pairing,
cross-machine/Tailscale networking, a real Android phone/APK/JNI/Keystore, or
`CONFIGURE_DEVICE`/driver-bridge/SCSI/Disk Management/NTFS/IOCTL/I/O/Driver
Verifier behavior. The installed service binary was already running (PID
`3412`) and was not confirmed rebuilt from `82caf31` during this run; the VM
simulator store was not restarted/reopened for a persistence-recovery check in
this run; and no VM desktop rebuild/launch, full workspace release build,
Linux/cross-platform CI run, uninstall/reinstall, benchmark, or power-loss test
was performed. The simulator's plain-file identity/volume-key custody remains
test-only and does not change the production security model; section 10.21 and
the remaining pending items are unchanged.

### 10.23 Phone Resources, Game Optimizer frame lab, theme fix, and release desktop UI smoke (2026-12-30; local host only, real phone/VM pending)

On the primary Windows development host (non-administrator; no real Android
phone, Android SDK/NDK, or VM session used), the desktop app gained two new
modules and an eight-section layout:

- `windows/desktop/src/phone_resources.rs` (new; `flate2` gzip dependency):
  explicit PC-side copy/compress/decompress/browse/create-folder/file-delete
  and an app-managed cache on a user-selected mounted root. The worker is one
  serialized thread with request/event channels; phone-relative paths reject
  absolute/`..`/`.`/root/prefix components, symlinks/reparse points, special
  files, and canonical paths escaping the root. Writes use a `create_new`
  `.hdx-part` staging file, flush/`sync_all`, and rename into place; stale
  staging files are rejected, existing destinations are refused outside the
  cache, and failure removes the staging file. Cache quota parsing accepts
  1..=1,048,576 MiB; oldest-modified regular files are evicted until the new
  file fits; sources inside the cache are refused; same-name regular cache
  entries may be replaced. Delete is regular-file-only and requires the UI
  confirmation modal; folders/links are never deleted. Folder listings skip
  non-file/non-directory entries and cap at 500 entries. No Android/protocol,
  driver, iSCSI, or service-control changes were made.
- `windows/desktop/src/frame_lab.rs` (new): a service-independent PC-local
  experimental frame-interpolation canvas. It renders a procedural 320x180
  scene in software, schedules output slots at `source FPS * factor` (source
  10-60 FPS; factors 2x/3x/4x), maps slot `n` to source index `n / factor` and
  sub-phase `n % factor`, computes linear alpha-blended intermediates on the
  PC CPU for non-zero sub-phases, and uploads presented canvas frames to an
  egui texture. The rate window reports displayed FPS (canvas frames actually
  presented), generated FPS (intermediates actually computed), cumulative
  presented/generated/source counts, skipped output slots (latest-due-slot
  scheduling; skipped slots are not counted as generated), and average
  interpolation compute time.
- `windows/desktop/src/main.rs`: eight sections (Dashboard, Pair & Connect,
  Remote Disk, Encrypted Vault, Phone Resources, Game Optimizer, iSCSI Target,
  Logs); Gaming Mode is now the latency preset inside Game Optimizer;
  Dashboard label is `Open Game Optimizer`. `apply_theme` was fixed to call
  `set_visuals_of(Theme::Dark, ...)` and `set_visuals_of(Theme::Light, ...)`
  and then pin `set_theme(...)`, fixing egui standard widgets reverting to
  default light visuals under an OS light theme. A unit test
  (`apply_theme_pins_custom_visuals_to_both_theme_slots`) checks both slots
  and pinned theme preference.

Commands run locally (2026-12-30):

- `cargo fmt --all -- --check`: PASS.
- `cargo clippy --workspace --all-targets -- -D warnings`: PASS.
- `cargo test --workspace`: PASS, **398 passed, 0 failed, 0 ignored**.
  `hyperdrive-desktop` has **26** tests: `frame_lab` 5 (slot timing/interpolation
  plan, endpoint/midpoint interpolation and errors, deterministic opaque
  moving procedural frames, rate-window measurement, lab-step intermediates and
  skipped-slot accounting), `phone_resources` 8 (relative-path validation,
  copy/compress/decompress/restore roundtrip, directory listing/create/delete
  bounds, cache quota/eviction, staging collisions/file ancestors, quota
  bounds, runner finished/failed events, ordered browse/cache requests), and
  main 13 (existing helper tests plus the new theme test).
- `cargo build --release -p hyperdrive-desktop`: PASS.
  `target/release/hyperdrive-desktop.exe` = **14,751,232 bytes**, SHA-256
  `9EAAE3EB883450BB5A132580D8EC65066049944E46748AF3C10BD791CAB2D689`.
  Service binaries were not rebuilt in this pass.

Local desktop UI smoke (release build; physical 1920x1080 display at 125% DPI;
automation moved the window to `(60,40)` size `1720x980`, client origin about
`69,67`, and used DPI-aware mouse/keyboard input; app closed afterward):

- Dark theme confirmed on Dashboard and the Game Optimizer card; placeholder
  and lab canvas rendered dark; warning text amber. Toggling the theme button
  showed consistent custom light colors across the window, then toggling back
  restored dark; standard widgets no longer reverted to default light styling.
- Game Optimizer showed the Frame Generation Lab card and the Gaming Mode
  latency preset/checklist; the disconnected card appeared without a service
  connection.
- Frame lab 2x (source cadence 30 FPS, target 60 FPS): first sample showed
  `60.0 FPS` displayed, `30.0 FPS` generated, cumulative presented/generated/
  source `881 / 441 / 440`, `6` skipped slots, and `347 us` average over 441
  generated frames; a later sample showed `60.0 FPS` displayed, `30.2 FPS`
  generated, cumulative `1893 / 947 / 946`, `6` skipped, `347 us` average over
  947 generated frames. Blended/ghosted frames were visible in the canvas.
  `Stop frame lab` returned to `IDLE`; `Reset frame lab` cleared the
  placeholder.
- Frame lab 3x (source 30 FPS, target 90 FPS) on the same 60 Hz display:
  after about 7 s it showed `60.0 FPS` displayed and `60.5 FPS` generated,
  cumulative presented/generated/source `464 / 463 / 1`, `232` skipped slots,
  `344 us` average over 463 generated frames, with a UI warning that 232
  scheduled slots were skipped by the UI/renderer and not counted as
  generated. Latest-due-slot scheduling phase-locked onto intermediate
  sub-phases at this ratio; the scheduler behavior was kept as implemented and
  is documented rather than presented as 90 displayed FPS.
- Phone Resources on temporary PC fixtures (`...\opencode\v2_phone_root`,
  `v2_phone_src`, `v2_phone_out`): mount path entry and `Browse phone` worked;
  `Compress to phone (.gz)` from `v2_phone_src\sample.bin` (4096 bytes) created
  `v2_phone_root\sample.bin.gz` (327 bytes); `Decompress from phone (.gz)` of
  `sample.bin.gz` into `v2_phone_out` created `sample.bin` (4096 bytes) whose
  SHA-256 matched the source; `Refresh folder` listed `sample.bin.gz` (327 B);
  `Select` filled the phone-file field; `Delete...` opened the `Delete phone
  file?` modal explaining the action cannot be undone and that folders/symlinks
  are never deleted; `Delete file` removed it and the root was empty.
- Earlier smoke on the same temp-fixture setup covered `Put in cache` +
  `Refresh cache`: local `sample.txt` (6120 bytes) produced
  `HyperDriveX-Cache\sample.txt.gz` (104 bytes) and cache stats reported 1
  file / 6.0 KiB.

Scope and limits: this section is local Windows desktop evidence only. It does
not verify a real phone pairing/APK/JNI/Keystore, phone-side compression/cache
protocol (none was implemented), a mounted phone disk over USB/Wi-Fi, Windows
sharing/locking/error behavior on such a disk, desktop UI against a live
service plus real phone, VM rebuild/redeploy/launch, Android SDK/NDK/Gradle
builds, the kernel driver/Driver Verifier/`CONFIGURE_DEVICE`, real Microsoft
iSCSI Initiator/disk/NTFS/I/O/flush/UNMAP evidence, storage benchmarks,
production signing/attestation/HLK/updates, or independent security review.
Phone Resources is explicit PC-side filesystem/gzip work (PC CPU) on a selected
path, not a transparent Windows cache and not phone CPU/GPU offload. The frame
lab is an internal procedural canvas experiment: no external-game capture,
hook, overlay, injection, motion vectors, AI, GPU/phone compute, or
anti-cheat/DRM bypass exists or was tested, and its measurements are lab-side
canvas rates (with visible ghosting and 60 Hz presentation caps), not game FPS
or a game-compatibility/performance guarantee. All previously pending items in
sections 10.14-10.22 remain pending.

### 10.24 Service-side ETW FPS monitor, Gaming Mode idle-sleep fix, and desktop wake scheduling (2026-12-30; local host only, elevated positive ETW path unverified)

On the primary Windows development host (non-administrator Medium-integrity
shell; no installed/running `HyperDriveXService`; no elevated session and no
running DXGI/D3D9 game), the service and desktop gained the following:

- `shared/control-api/src/lib.rs`: new constants/commands/types
  `DEFAULT_FPS_MONITOR_SESSION_NAME` (`HyperDriveXFpsMonitor`),
  `DEFAULT_FPS_MONITOR_WINDOW_MS` (`2000`), `StartFpsMonitor`,
  `StopFpsMonitor`, `FpsMonitorStatus`, `ProcessFpsSummary`, and
  `FpsMonitorStatus` (default-compatible serde). Tests include the nested
  control wire format `{"id":1,"command":{"command":"status"}}` and rejection
  of flat payloads, plus FPS status serialization/round-trip.
- `windows/service/src/present_monitor.rs` (new; scoped `unsafe` only in the
  `#[cfg(windows)]` ETW backend): service-owned explicit real-time ETW session
  `HyperDriveXFpsMonitor` created only on start, event-ID-filtered
  `Microsoft-Windows-DXGI`
  `{CA11C036-0102-4A2D-A6AD-F03CFED5D3C9}` IDs 42/55
  (`Present_Start`, `PresentMultiplaneOverlay_Start`) and
  `Microsoft-Windows-D3D9` `{783ACA0A-790E-4D7F-8451-AA850511C6B9}` ID 1
  (`Present_Start`), `FilterIn=1` event-id filter words, and real-time buffer
  settings `Wnode.ClientContext=1`, `BufferSize=64`, `MinimumBuffers=32`,
  `MaximumBuffers=1024`, `FlushTimer=1`. The pure aggregator ignores
  `DXGI_PRESENT_TEST` (`Flags & 1` at the pointer-sized payload offset),
  aggregates real Present timestamps per PID over a rolling 2000 ms window,
  caps tracking at 256 processes and 4096 timestamps per process, prunes stale
  entries after 10 s, and computes average FPS, average frame interval, and 1%
  low from the slowest 1% of intervals only when at least 2 samples exist in
  the window. Stop order disables providers, calls
  `ControlTraceW(..., STOP)`, closes the trace handle, and joins the consumer
  thread. Non-Windows platforms return an honest `FpsMonitorUnavailable`
  (code `fps_monitor_unavailable`); ETW start failures surface the OS error,
  including the non-elevated `access denied (error 5)` explanation. No
  injection, hooking, frame generation, or anti-cheat interaction exists.
- `windows/service/src/{runtime.rs,error.rs,main.rs,lib.rs}` and
  `windows/service/Cargo.toml`: runtime owns a `PresentMonitor`, exposes
  `fps_monitor_status`, `start_fps_monitor`, `stop_fps_monitor`, handles the
  new control commands, and stops the monitor on service shutdown. The monitor
  is never auto-started. `windows/service/tests/runtime.rs` adds
  `fps_monitor_is_not_auto_started_and_reports_honest_status`.
- `windows/service/src/driver_ioctl.rs`: the old Gaming Mode
  `thread::yield_now()` busy spin was replaced by `idle_poll_interval`, which
  returns a cooperative `thread::sleep` request of 1 ms only when Gaming Mode
  is enabled and a phone is connected, and 5 ms otherwise. Unit test
  `gaming_mode_shortens_idle_sleep_only_when_connected` asserts 5/5/5/1 ms and
  that the Gaming interval is greater than zero. Actual sleep granularity
  depends on Windows timer resolution; no busy CPU core remains. Gaming Mode
  logs and UI copy were updated to match.
- `windows/desktop/src/fps_monitor.rs` (new; desktop crate remains
  `#![forbid(unsafe_code)]`): display-only client state, formatting helpers
  that never invent values (missing/non-finite render as `measuring`),
  FPS-descending/name/PID sorting, top-process selection/pruning, and UI for
  the `Game FPS Monitor (ETW present cadence)` card with an explanation and
  explicit limits. The desktop never calls ETW and never estimates FPS.
- `windows/desktop/src/main.rs`: Game Optimizer renders the FPS monitor card;
  `Start FPS monitor` sends `StartFpsMonitor`, `Stop FPS monitor` sends
  `StopFpsMonitor`, and initial/periodic status polling (~1 s) occurs only
  while the Game Optimizer tab is active, the service is connected, the
  monitor is running, and no control request is in flight. The monitor is
  stopped on Stop, leaving the tab, disconnect, window close, and service
  shutdown; disconnect/window close sends a best-effort `StopFpsMonitor`
  through `WorkerCommand::Shutdown { final_command, done }` with a bounded
  500 ms ack wait before the worker exits. The unconditional 150 ms repaint
  loop was removed; repaints are scheduled only for auto-refresh due time,
  FPS polling/retry, FrameLab's own repaint, and worker/Phone Resources
  events. Gaming Mode UI copy now says 1 ms cooperative sleep / no busy CPU
  core and notes Windows timer-resolution dependence.

Commands run locally (2026-12-30):

- `cargo fmt --all -- --check`: PASS.
- `cargo clippy --workspace --all-targets -- -D warnings`: PASS.
- `cargo test --workspace`: PASS, **415 passed, 0 failed, 0 ignored**.
  `hyperdrive-desktop` has **30** tests: `fps_monitor` 4 (formatting helpers,
  process sorting, status application/selection pruning, start/failure flags),
  `frame_lab` 5, `phone_resources` 8, and main 13. Service library tests are
  30 (including 11 `present_monitor` tests covering filter words,
  classification/malformed events, rolling-window aggregation, 1% low,
  out-of-order/eviction/name handling, initial status/idempotent stop, and
  non-Windows honest failure; plus the Gaming Mode idle-sleep unit test) and
  service runtime integration tests are 12.
- `cargo build --release -p hyperdrive-service -p hyperdrive-desktop`: PASS.
  `target/release/hyperdrive-service.exe` = **2,980,352 bytes**, SHA-256
  `5DA6BE7625BEFAA0325D26CC94D904A6584662BFB598F22EAD18986C789A32F7`;
  `target/release/hyperdrive-desktop.exe` = **14,846,464 bytes**, SHA-256
  `26BA0E05748ABF757E420A87D2CC6C05706E37433785E2F59A19DED51411F8B0`.

Non-elevated console control-API smoke (isolated temporary `--data-dir` outside
the repo, `--bind-addr 127.0.0.1:47613`, release service):

- `fps_monitor_status` initial result: `running:false`, `supported:true`,
  `session_name:"HyperDriveXFpsMonitor"`, `window_ms:2000`, `processes:[]`,
  zero counters.
- `start_fps_monitor` returned an error with code `fps_monitor_unavailable`
  and message ``FPS monitor unavailable: could not start ETW session
  `HyperDriveXFpsMonitor` (access denied (error 5): ETW real-time sessions
  require the LocalSystem service account or an elevated administrator)``.
- Subsequent `fps_monitor_status` reported `running:false` with `last_error`
  set to that reason and zero counters; `stop_fps_monitor` succeeded
  idempotently (also after stop).
- `logman query -ets HyperDriveXFpsMonitor` found no session after the failed
  start/stop, confirming no leaked ETW session; `logs` showed the controlled
  failure path; the service exited with code 0 on `stop`.

Release desktop UI smoke (connected to that console service on an isolated
temporary data dir, physical display automation, processes/temp state cleaned
up afterward):

- Game Optimizer rendered the new `Game FPS Monitor (ETW present cadence)`
  card with the `IDLE` badge, explanation and limitations text, and disabled
  `Start FPS monitor` when disconnected/no status was available. No panic
  occurred. Real per-process FPS rows could not be captured because the host
  is non-elevated and no presenting game was run.

Scope and limits: this is local unit/integration/API/UI-card evidence plus the
honest non-elevated ETW failure path only. The elevated or `LocalSystem` ETW
real-time positive capture path with a real DXGI/D3D9 presenting application
or game was **not** verified; Present-call cadence was not compared with
PresentMon or a game counter; ETW CPU/memory overhead was not measured; no
real-game FPS capture exists. Present-call cadence is not GPU frame time,
rendering throughput, or display scanout, and Vulkan/OpenGL/overlay/captured/
protected paths can be missing or undercounted. Gaming Mode's 1 ms sleep
latency/CPU/battery benefit remains unmeasured. All prior pending items in
sections 10.14-10.23 remain pending: real phone pairing/APK/Keystore/JNI/
`CONFIGURE_DEVICE`, SCSI/disk/NTFS/Driver Verifier, raw VM diagnostics, real
Microsoft iSCSI Initiator evidence/benchmarks, production
signing/attestation/HLK/updates, Linux/cross-platform CI rerun, and independent
security review.

### 10.25 Server VM ETW FPS monitor service and desktop UI evidence (2026-12-30; disposable VM test-only, no game benchmark)

On the disposable Windows 11 test VM, the server-built binaries (not the
primary-host local release artifacts) were exercised as the LocalSystem
`HyperDriveXService` and the deployed desktop UI:

- `hyperdrive-service.exe`: 2,983,424 bytes, SHA-256
  `7DF4E10D008797BD0216CB22230BE0A9B9B591A19369B510B9AB6B726F0FBE09`.
- `hyperdrive-desktop.exe`: 14,882,816 bytes, SHA-256
  `FD8AEE470A49714F06321437FCDF84ABAA99C2483C2FEA859B63929876EE8F9C`.

Service-side ETW path (LocalSystem account):

- The service-owned real-time session `HyperDriveXFpsMonitor` produced positive
  real Present-call samples for `msedge.exe`, `dwm.exe`,
  `hyperdrive-desktop.exe`, and `WindowsTerminal.exe` with `malformed=0`.
- Stopping the monitor removed the ETW session (`logman query -ets
  HyperDriveXFpsMonitor` found no session afterward).
- Restarting `HyperDriveXService` logged `fps monitor stopped during service
  shutdown` and did not auto-start the monitor after restart.

Desktop UI on the VM:

- Game Optimizer showed `Game FPS Monitor (ETW present cadence)` as `RUNNING`
  with live per-process readings, including `msedge.exe 32.17 FPS` and
  `dwm.exe 26.45 FPS`.
- UI Start logged `[UI-START 15:47:00.283] running=True ... etw=RUNNING`.
- UI Start/Stop and leaving the Game Optimizer tab were verified: `running=False`,
  `etw=ABSENT`, and the service log recorded `fps monitor stopped`.

Scope and limits: this is disposable-VM, test-only evidence for the
LocalSystem ETW path and the desktop monitor lifecycle. No real game was
captured; these are Present-call cadence readings, not GPU frame time,
rendering throughput, or display scanout. PresentMon comparison, ETW CPU/memory
overhead, Vulkan/OpenGL/protected/overlay paths, real-game FPS comparison, and
any performance benefit from Gaming Mode remain unverified/unmeasured. All
prior pending real-phone/APK/Keystore/JNI, mounted-disk, production
signing/attestation/HLK/updates, real Microsoft iSCSI Initiator, and
independent-security-review items remain pending.

### 10.26 Real HyperDriveVmd 0.3.1 build, test-signed replacement, and NTFS persistence (2026-12-30; disposable VM test-only)

Initial real-stack testing with `HyperDriveVmd` 0.3.0 exposed a TRIM defect:
Windows did not issue usable UNMAP/TRIM, and `Optimize-Volume -ReTrim` failed
with `StorageWMI 43022`. The 0.3.0 driver advertised neither the SCSI logical
block provisioning VPD page nor the corresponding `READ CAPACITY(16)` feature
bits required by Windows for thin-provisioned UNMAP devices.

Fix in commit `10749dd` (`Advertise SCSI UNMAP capability in HyperDriveVmd`):

- `driver/virtual_disk/scsi.c` now returns VPD page `0xB2` (logical block
  provisioning) and lists supported pages as `[0x00, 0x80, 0xB0, 0xB2]`; the
  `0xB2` response is `00 B2 0004 00 84 02 00` (LBPU + LBPRZ + thin
  provisioning type). `READ CAPACITY(16)` byte 14 is `0xC0` (LBPME + LBPRZ).
- Version bumped `0.3.0` -> `0.3.1` in
  `driver/interfaces/hyperdrive_ioctl.h`, `shared/windows-abi/src/lib.rs` and
  its test, `windows/service/tests/runtime.rs`, and
  `driver/HyperDriveVmd.inf` (`DriverVer=12/30/2026,0.3.1.0`).
- Local targeted validation after the change:
  `cargo test -p hyperdrive-windows-abi --offline` passed 8/8 and
  `cargo test -p hyperdrive-service --test runtime --offline` passed 12/12.
  The full workspace suite was not rerun in this post-fix pass.

Disposable-VM driver build and install (test-only signing, not production):

- WDK `10.0.26100.0` Release|x64 build succeeded cleanly with zero warnings and
  zero errors.
- Test-signed with disposable certificate thumbprint
  `76DF2EA267FA305341397C93C45F47F2EB91272D` (expires 2027-01-13); this is
  disposable-VM test signing only, not Microsoft attestation/HLK.
- Artifact hashes:
  - `HyperDriveVmd.sys`: 23,040 bytes, SHA-256
    `1F514178B39D5AFFCC9A3A81D213780C7434B238DF221AAFDCE1E2B945853E51`.
  - `HyperDriveVmd.inf`: SHA-256
    `562D060ECBA1B7E86A0B4AC654108365DB49FDF9186D7EDD42C6192253BDD506`.
  - signed `HyperDriveVmd.cat`: SHA-256
    `A184931FFE86153F699A5D1BC1F0917F88909BFA08027BC5C481ECEF9E70FE6A`.
- `pnputil /add-driver /install` returned `481` (operation timed out during
  driver replacement and required a reboot); the running service then reported
  `Windows IOCTL error 433`. After a clean VM reboot, PnP loaded the new package
  as `oem14.inf`: `ROOT\HYPERDRIVEVMD\0000` had `Status=OK`,
  `ProblemCode=0`, `DEVPKEY_Device_DriverVersion=0.3.1.0`. The previous
  `oem12.inf` (0.3.0.0) remained present in the driver store; uninstall/reinstall
  cleanup is still pending.

Real SCSI/Disk/NTFS stack evidence after reboot:

- `service.log` recorded `opened driver ROOT\HYPERDRIVEVMD (ABI v1, driver
  0.3.1, ...)`, followed by the test-only simulator auto-pair/connect and
  `configured driver: 2621440 blocks, read_only=false`.
- Disk `2` returned as `HyperDrv X Virtual Disk`, serial
  `HDX-a248446ec0a5`, size `10,737,418,240` bytes, GPT, observed BusType
  `Fibre Channel`; partition 1 was `Reserved` MSR (offset `24576`, size
  `16,752,640`) and partition 2 was `E:` NTFS labeled `HDXTest` (offset
  `16,777,216`, size `10,719,592,448`; volume size `10,719,588,352`).
- The pre-existing `E:\hdx-test.bin` (8,388,608 bytes, SHA-256
  `9E67CA0155F6D57B215659455368F607ED17CD0A19A45A34168787A4768C9E62`)
  survived the driver replacement and clean reboot, proving GPT/NTFS/disk
  identity persistence across that clean restart.
- After reconnect the disk briefly appeared offline and was brought online with
  `Set-Disk -IsOffline $false`; this is not a surprise-removal test.

Scope and limits: disposable-VM test-signed driver 0.3.1 against the test-only
file-backed `hyperdrive-virtual-phone` simulator. A clean reboot is not a hard
power-cut durability test. No real phone/APK/Keystore, production signing/HLK,
Driver Verifier, uninstall/reinstall cleanup, or performance benchmark is
established by this section; those remain pending.

### 10.27 Real UNMAP/TRIM validation, post-trim I/O, and concurrent copy stress (2026-12-30; same-VM simulator backend, not a benchmark)

On the same disposable VM with test-signed `HyperDriveVmd` 0.3.1 and the
test-only simulator backend:

- **TRIM/UNMAP passed:** `Optimize-Volume -DriveLetter E -ReTrim -Verbose`
  succeeded with `Retrim: 100% complete`, `Backed allocations = 10`,
  `Allocations trimmed = 8`, and `Total space trimmed = 7.96 GB`. The driver
  bridge's `completed_requests` rose from `89` to `1190` (+1101) with
  `failed_requests = 0` and `in_flight = 0`; the existing
  `E:\hdx-test.bin` hash was unchanged.
- **Backend allocation proof:** after restarting/reconnecting the simulator,
  its `READY_INFO` reported `allocated` blocks falling from `17968` to `9777`
  (-8191 blocks, about 32 MiB freed). The service `status` after reconnect
  reported `connection.allocated_blocks = 9777`, `trim_allowed = true`, session
  `16815098198198595142`, endpoint `127.0.0.1:49927`, and bridge counters
  `completed_requests = 9388`, `failed_requests = 0`. Store recovery reported
  generation `30`, `8159` recovered transactions, `2,023,432` bytes replayed,
  and tail discarded `true`. The frontend's cached `allocated_blocks` refreshes
  on reconnect, which is why the allocation decrease was captured after the
  simulator restart/reconnect.
- **Post-trim I/O:** a 4 MiB random write completed in `51 ms`,
  `Write-VolumeCache` in `1211 ms`, and the readback in `43 ms` with
  `hash_match=True` (SHA-256
  `3779D0F32E0D14BC7BA9776F6B1FA9FDAA911267C14BEECAD8C5C3D725744E5E`).
  The test file was removed; bridge counters then read `9399` completed and
  `failed_requests = 0`, and the existing `hdx-test.bin` hash remained
  unchanged.
- **NTFS health:** `chkdsk E: /scan` found no problems (`256` file records,
  `11` data files, `0` bad sectors, `43.93 ms`); `fsutil dirty query E:`
  returned `NOT Dirty`.
- **Concurrent copy stress (partial T12):** `robocopy /MT:8` copied 16 random
  4 MiB files (`67,108,864` bytes total) to `E:\hdx-mt` in `1911 ms`
  (exit code `1`, success-copied). After `Write-VolumeCache`, all 16 SHA-256
  hashes matched, the test files were removed, and the volume/disk remained
  `Healthy`/`Online`. Bridge counters after this stress were not captured
  (the helper function was unavailable in that shell session). The elapsed
  copy time is only an observed test duration, not a storage benchmark.

Scope and limits: real SCSI UNMAP/TRIM through the installed test-signed driver
and Windows storage stack is now exercised on the disposable VM against the
test-only simulator backend. Still pending: Driver Verifier; hard power-cut
durability (clean reboot only was tested); mid-I/O disconnect/timeout,
cancel/abort, and service stop/restart under load; in-flight/queue-saturation
observation for T12; uninstall/reinstall cleanup; real Android phone/APK/
Keystore/JNI and real `CONFIGURE_DEVICE` custody; production
signing/attestation/HLK/updates; real Microsoft iSCSI Initiator raw evidence;
storage benchmarks; independent security review. The simulator's plain-file
identity/volume-key custody remains test-only.
