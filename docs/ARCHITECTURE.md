# HyperDrive X — Architecture

Status (2026-12-20): **all layers have source code; host-side Rust and Windows
binaries are tested on Windows; a user-reported field run (not reproduced
here) shows real Windows iSCSI Initiator login/logout and SCSI I/O over ADB
forwarding and reports Disk Management/GPT/NTFS plus Counter-Strike 1.6
installed and launched from the disk; kernel driver, SCM service install,
elevated installer, Android device runtime reproduction here,
Wi-Fi/USB-tethering sessions, TRIM/UNMAP, real mid-mount reconnect, raw Disk
Management/NTFS output, and performance remain unverified.**
Implemented and tested in the Rust workspace (375 tests on this
Windows host as of 2026-12-21; earlier passes recorded 367): HDP v1 wire codec and sans-I/O session engines (bounded pinned
duplicate cache, `BlockWrite + BUSY` retry, handshake `ERROR`/request-ID checks,
AUTH feature/replay validation, negotiated `max_payload` on reassembled
`PARTIAL` payloads, reset only from `SUSPENDED`, zeroizing non-`Copy` AUTH key
types), journaled sparse block store with
plaintext v1 and hardened AES-256-GCM format v2 (encrypted checkpoints, keyed
superblock MAC, persisted monotonic nonce high-water, optional external
rollback-anchor APIs with reference `AnchorFile`, whole-store format-v2 rekey,
RAII creation/rekey cleanup, and test-only ordered write/sync fault injection),
HDP server host, Android
TLS 1.3 transport/pairing runtime (bounded concurrent workers, dual-stack
wildcard binding, monotonic clocks, cancellable TLS/pairing reads), JNI boundary
with panic containment, lifecycle/close race handling, and format-v2 encrypted
create/open plus encrypted/key-epoch/format-version status exports (38 guarded
exports), shared secure transport and
frame I/O (key-match identity validation, zeroizing identity bundles, private
redacted pairing values, per-IP/global pairing failure limits), Windows storage
translator, blocking pinned-TLS connection runtime with heartbeat maintenance
and lazy `SESSION_RESET` reconnect, adaptive transport control
core, platform-neutral bridge contract, read/write-back cache, live
encryption/migration core plus legacy `KeyHierarchy`/`Vault` helpers isolated in
`windows/encryption::legacy` (RFC 5869 HKDF-SHA256 epoch derivation and
zeroizing on drop), DPAPI wrapper, control API (incl. `set_gaming_mode`,
`set_iscsi`, bridge diagnostics, and redacted read-result `Debug`), Windows
IOCTL ABI
types (0.3.0 capabilities), the zero-dependency loopback **iSCSI target**
(`windows/iscsi`) with its service backend/CLI/lifecycle, and Windows service
runtime/control server/vault/driver bridge with a persisted Gaming Mode
idle-polling hint; the control server enforces loopback-only binds, bounded
concurrent connections, and invalid-token rate limits. Also written: the `HyperDriveVmd`
0.3.0 64-slot multi-queue Storport miniport C source, INF, WDK project files,
installer scripts, the redesigned `eframe`/`egui` desktop app (seven-section
sidebar incl. iSCSI Target, 11 unit tests), and updated Android Compose UI
source (uncompiled here). User-reported field run (2026-12-19, evidence =
`service.log` + diagnostics): real Windows initiator login/logout cycles, one
active 1 GiB session, 41,326 SCSI commands, reads/writes/2 flushes, zero
protocol errors; user reports GPT/NTFS and Counter-Strike 1.6 on the disk.
Unverified: reproduction of the field run, raw Disk Management/NTFS output,
TRIM (`unmaps=0`), read-only/real field reconnect, driver
build/sign/install/VM behavior,
real IOCTL exchange, SCM service install, elevated installers, real network
sessions over Wi-Fi/tethering, performance (the reported "106+ FPS" is not a
storage benchmark), and an independent security review.

Later-pass note (2026-12-21): on a disposable Azure-hosted Windows 11 test VM
with test-only driver signing, the WDK-built `HyperDriveVmd` catalog was
test-signed, installed, and started as `ROOT\HYPERDRIVEVMD\0000`; after
`b9d8b84`, `installer\install-service.ps1 -DriverBridge` started
`HyperDriveXService` as LocalSystem and `service.log` shows the bridge opening
the real driver and completing `GET_VERSION` (ABI v1, driver 0.3.0, max 256
blocks, 64 in flight, capabilities `0xF`). This is disposable-VM test-only
evidence, not production signing. Second later-pass note (2026-12-21): the
loopback control API `status` returned `driver_bridge_active: true` with the
same driver limits, and after `Restart-Service HyperDriveXService` the
LocalSystem DPAPI identity/fingerprint were unchanged, no new identity was
generated, and the bridge reopened the test-signed driver (`TEST_RESULTS.md`
section 10.17). Captured ACLs showed fresh service-created `control.token` and
`identity.dpapi` inherited `Users:(I)(RX)` from the data directory; after
rerunning the installer with post-start ACL tightening, VM `icacls` showed
`control.token` as Administrators/SYSTEM `(F)` + Users `(R)` and
`identity.dpapi` as Administrators/SYSTEM `(F)` only, with no inherited ACEs
(`vault.key.dpapi` absent, so that branch is unverified; `TEST_RESULTS.md`
section 10.18). Steady-state pending/state polling with a phone, SCSI/disk
appearance, I/O/flush/UNMAP, Driver Verifier, uninstall/reinstall, benchmarks,
and production signing remain unverified (`TEST_RESULTS.md` sections
10.14-10.18). Third later-pass note (2026-12-21): the deployed `glow` desktop
app exited before opening a window on the VM with
`Error: OpenGL(PainterError("egui_glow requires opengl 2.0+. "))` because the
VM's Hyper-V/RDP display adapters expose only OpenGL 1.1. Locally the desktop
crate switched to `eframe`'s `wgpu` feature and restricts wgpu to the DirectX
12 backend (WARP fallback) on Windows after an unrestricted build crashed in a
local Intel Vulkan driver; the local release build (14,295,552 bytes, SHA-256
`B48EB22B9B5670CA0EB7F582D22039045126301C6FBC0A8E8798BE228E4E9721`) passes
check/fmt/clippy/11 desktop tests/367 workspace tests and a normal local
window launch/close smoke, but VM rebuild/redeploy/launch is pending
(`TEST_RESULTS.md` section 10.19). Fourth later-pass note (2026-12-22): added a
test-only host-side virtual phone simulator (`tools/virtual-phone`, workspace
crate `hyperdrive-virtual-phone`, plus `scripts/virtual-phone.ps1`). It reuses
the real Android transport/server/storage crates and the Windows control API
client for local pairing/connect/remote-I/O testing over a persistent data
directory; local fmt/clippy/workspace tests pass (**383 tests**, 8 simulator
tests), and local loopback release smokes verified console service
auto-pair/connect, FUA write/flush/readback/UNMAP verification, restart
persistence, and wrapper behavior. Its plain-file identity/volume-key custody is
test-only (not Android Keystore/DPAPI), and VM/phone/APK/SCSI/benchmark
verification remains pending (`TEST_RESULTS.md` section 10.21). Fifth
later-pass note (2026-12-22, VM): on the disposable Windows 11 test VM, the
simulator auto-paired/connected through the loopback control API to the
already-installed `HyperDriveXService` on `127.0.0.1:47610` (`ACTIVE`, session
`4077812123131524211`, paired client fingerprint `6ebf82bb...`) and passed FUA
write + flush + readback plus UNMAP-to-zero at LBA `2621439`
(`TEST_RESULTS.md` section 10.22). This is same-VM control-API/simulator
evidence only; desktop-UI/cross-machine pairing, real phone/APK/Keystore/JNI,
`CONFIGURE_DEVICE`/driver-bridge/SCSI/I/O/Driver Verifier, and benchmarks
remain pending, and the installed service binary was not confirmed rebuilt
from `82caf31` in that run. Sixth later-pass note (2026-12-30): the desktop app
now has eight sections (`Phone Resources` and `Game Optimizer`; the Gaming
Mode latency preset lives inside `Game Optimizer`) and `apply_theme` writes the
custom palette into both egui theme slots plus an explicit theme pin. `Phone
Resources` (`windows/desktop/src/phone_resources.rs`, `flate2` gzip) runs
explicit PC-side copy/compress/decompress/browse/create-folder/delete/cache
tasks on a user-selected mounted root through one serialized worker, using
`.hdx-part` staging plus rename and an app-managed `HyperDriveX-Cache` quota;
it is not a transparent Windows cache and does not offload work to the phone.
`Game Optimizer` includes a service-independent PC-local Frame Generation Lab
(`windows/desktop/src/frame_lab.rs`) that schedules `source FPS * factor`
output slots, generates linear alpha-blended intermediates on the PC CPU, and
reports lab-canvas displayed/generated rates and skipped slots; it does not
capture or inject into external games. Local fmt/clippy/workspace tests pass
(**398 passed**, 0 failed, 0 ignored; desktop 26), and `cargo build --release
-p hyperdrive-desktop` produced 14,751,232 bytes (SHA-256
`9EAAE3EB883450BB5A132580D8EC65066049944E46748AF3C10BD791CAB2D689`); service
binaries were not rebuilt. Local UI smoke on this host covered the dark/light
palette, lab metrics (2x: displayed 60.0 FPS, generated 30.0-30.2 FPS; 3x on a
60 Hz display: displayed 60.0 FPS, generated 60.5 FPS, 232 skipped slots), and
Phone Resources temporary-folder tasks. Real phone pairing/APK/Keystore/phone
disk, phone-side compression, VM rerun, external-game frame generation,
production signing, and independent security review remain unverified
(`TEST_RESULTS.md` section 10.23). Seventh later-pass note (2026-12-30): the
service now hosts an explicit, user-started ETW present-cadence FPS monitor
(`windows/service/src/present_monitor.rs`; session `HyperDriveXFpsMonitor`,
DXGI/D3D9 Present events only, rolling 2000 ms per-PID aggregation, bounded
state, honest `fps_monitor_unavailable` on failure/non-Windows) and exposes
`StartFpsMonitor`/`StopFpsMonitor`/`FpsMonitorStatus` over the loopback API;
the desktop gains a `Game FPS Monitor (ETW present cadence)` card that polls
only on the active connected tab while running, never calls ETW itself, and
never estimates FPS. Gaming Mode now requests a cooperative 1 ms idle sleep
instead of 5 ms (no busy CPU core), and the desktop's unconditional 150 ms
repaint loop was replaced with scheduled wakes. Local fmt/clippy/workspace
tests pass (**415 passed**, 0 failed, 0 ignored; desktop 30, service lib 30,
runtime 12); release binaries are `hyperdrive-service.exe` = 2,980,352 bytes
(SHA-256
`5DA6BE7625BEFAA0325D26CC94D904A6584662BFB598F22EAD18986C789A32F7`) and
`hyperdrive-desktop.exe` = 14,846,464 bytes (SHA-256
`26BA0E05748ABF757E420A87D2CC6C05706E37433785E2F59A19DED51411F8B0`). The
elevated/LocalSystem positive ETW capture path with a real presenting game/app,
real-game FPS comparison, and ETW CPU/memory cost remain unverified (local
smoke covered only the honest non-elevated failure, no leaked session, and
the disconnected UI card); all prior pending real-phone/APK/Keystore,
mounted-disk, VM/driver/iSCSI, production signing/HLK, and independent-review
items remain pending (`TEST_RESULTS.md` section 10.24).

Eighth later-pass note (2026-12-30, disposable Windows 11 VM): the
LocalSystem service's ETW monitor produced positive real presents for
`msedge.exe`, `dwm.exe`, `hyperdrive-desktop.exe`, and `WindowsTerminal.exe`
(`malformed=0`), stopped without leaking the session, and did not auto-start
after service restart; the VM desktop displayed `RUNNING` with live readings
(`msedge.exe 32.17 FPS`, `dwm.exe 26.45 FPS`) and verified Start/Stop/tab-leave
cleanup (`running=False`, `etw=ABSENT`; `TEST_RESULTS.md` section 10.25).
`HyperDriveVmd` 0.3.0 failed real TRIM (`StorageWMI 43022`); commit `10749dd`
added SCSI VPD page `0xB2` and `READ CAPACITY(16)` LBPME/LBPRZ and bumped to
0.3.1. A clean WDK `10.0.26100.0` Release|x64 build was test-signed only
(thumbprint `76DF2EA267FA305341397C93C45F47F2EB91272D`) and loaded after a clean
reboot as `ROOT\HYPERDRIVEVMD\0000` via `oem14.inf`; it served a 10 GiB GPT/NTFS
disk across which an existing file hash persisted. `Optimize-Volume -ReTrim`
passed (100%, 8 allocations trimmed, 7.96 GB), bridge UNMAP requests completed
with `failed_requests=0`, backend allocation dropped `17968 -> 9777` blocks
after reconnect, post-trim 4 MiB write/flush/read matched, `chkdsk E: /scan`
was clean, and 16 concurrent `robocopy /MT:8` files matched hashes
(`TEST_RESULTS.md` sections 10.26-10.27). Remaining limits: test-only file-backed
simulator (plain-file custody, not real phone/APK/Keystore), disposable-VM
test signing (not production), clean reboot (not hard power cut), no
throughput benchmark; Driver Verifier, mid-I/O disconnect/cancel/saturation,
uninstall/reinstall cleanup, real Microsoft iSCSI raw evidence, production
signing/HLK, GitHub-hosted CI, independent security review, and real-game FPS
comparisons remain pending.

Date: 2026-12-20

## 1. Product boundary

HyperDrive X consists of exactly two user-facing applications:

- **HyperDrive Mobile** (Android): storage authority, session authority,
  pairing authority, and block server.
- **HyperDrive Desktop** (Windows): storage client, virtual disk host, user-mode
  storage engine, diagnostics, recovery, vault, and management UI. The Windows
  service `HyperDriveXService` is the background component of HyperDrive Desktop,
  and two alternative Windows disk paths exist: the `HyperDriveVmd` kernel
  virtual-disk driver (0.3.1 real-stack tested only on a disposable test-signed
  VM; no production signing) and the optional loopback
  **iSCSI target** in the service (user mode, tested only with in-house
  initiators, attachable in principle via Windows' in-box iSCSI Initiator).
  Neither is a separate third product. A test-only host-side virtual phone
  simulator (`tools/virtual-phone`) exists for local development/tests and is
  not a user-facing product or an Android replacement.

The Android application is authoritative. A Windows client cannot enlarge the
disk, bypass read-only mode, bypass authorization, or change server-side
encryption policy. Windows may only read the negotiated capacity and perform
operations permitted by the active session.

## 2. End-to-end data path

```text
Windows application
        |
Windows filesystem (NTFS)
        |
Windows volume manager / disk class driver
        |
        +-----------------------------------------------+
        |                                               |
Path A: HyperDriveVmd.sys (Storport miniport)     Path B: Microsoft iSCSI Initiator (in-box, MSiSCSI)
single LUN, 0.3.1 64-slot FIFO [test-signed VM only]     | iSCSI over loopback TCP (default 127.0.0.1:3260)
        |  IOCTL_MINIPORT_PROCESS_SERVICE_IRP /          | [USER-REPORTED field run 2026-12-19: real Windows
        |  HDX_IOCTL_ENVELOPE                            |  Initiator login/logout + SCSI I/O active; GPT/NTFS
        |                                               |  reported; not reproduced here; raw Disk Management/
        |                                               |  NTFS output, TRIM (unmaps=0), reconnect, benchmarks
        |                                               |  unverified]
        |                                               |
        |                                 windows/iscsi (in-house RFC 7143 subset target,
        |                                 CRC32C, Login/FFP, R2T/Data-Out, SCSI command set)
        |                                               |
        |                                 ServiceIscsiBackend (shared connection mutex,
        |                                 remote I/O split at phone/HDP limits)
        +-----------------------+-----------------------+
                                |
hyperdrive-service.exe (user mode)                            [built + smoke-tested]
  driver_bridge.rs / iscsi.rs -> validate/map to HDP backend
  translator / connection / cache / vault / control server / SCM host
        |
HDP translator and single-in-flight HDP client                [implemented + tested on mock/loopback]
        |
Windows cache + integrity + local vault (separate format-v2 store)
        |
TLS 1.3 record stream (Rustls 0.23 + ring, mutual pinning, HDP AUTH)
        |
Wi-Fi / Ethernet / USB tethering / ADB-forwarded TCP          [loopback-tested; real bearer tests pending]
        |
Android transport listener (pinned TLS 1.3, pairing, allow-list)
        |
HDP server session (sans-I/O engine: AUTH, dedup, retry, cancel)
        |
Block storage engine + journal + sparse allocator            [v1/v2 core tested]
        |
Sparse image extents in Android app-authorized storage        [device untested]
```

The protocol boundary is a byte stream of HDP v1 frames. TLS 1.3 is the
transport security layer. HDP CRC32C fields detect accidental corruption and
implementation bugs; they are not authentication and must never be described as
such.

## 3. Authority and session model

1. Android starts a foreground service and opens a listening endpoint only when
   the user starts sharing.
2. The Windows client pairs with a one-time `HDX1:` offer (endpoint, server
   certificate fingerprint, 32-byte token, 120-second TTL) and pins the server
   certificate; Android stores the client certificate fingerprint on success.
   Later-pass note (2026-12-21): while a pairing offer is active, an
   already-pinned client's first four decrypted bytes are inspected and
   replayed (`HDXP` routes to the pairing exchange; other prefixes continue as
   an HDP session), so a previously paired Windows identity can re-pair without
   breaking HDP reconnections during an active offer.
3. Windows performs mutual certificate authentication, HDP AUTH over the TLS
   exporter, version negotiation, and session open. The Android device issues a
   random nonzero session identifier.
4. The session receives negotiated limits: payload size, block size, maximum
   request blocks, maximum in-flight requests, read-only flag, TRIM permission,
   and encryption policy.
5. Every block operation uses a nonzero request identifier. Write deduplication
   is server-side and bounded.
6. A transport migration would create a new transport connection and preserve
   the logical HDP session only after both peers verify sequence and commit
   state. The adaptive migration controller is currently a sans-I/O core; the
   live service connection is a single pinned TLS/TCP connection that resets on
   loss.

Multiple Windows computers may be paired. Only sessions explicitly authorized
by the user may open. The current design permits one read-write session per
virtual disk; discovery, per-computer permissions, and individual revocation are
not implemented yet.

## 4. Component responsibilities

| Component | Responsibility | Status |
| --- | --- | --- |
| HDP wire codec | Header, payloads, framing, validation, test vectors | Implemented, tested (72 tests in `protocol/hdp`: unit 8, malformed 8, protocol 7, session 48, vectors 1) |
| HDP session engine | Handshake, requests, retry/dedup, cancellation, close/reset, health, proposed AUTH, bounded PARTIAL reassembly | Sans-I/O, implemented/tested; pinned duplicate cache bounded with `BUSY` backpressure and `BlockWrite + BUSY` retry fixed (audit #2/#3); 2026-12-19 HDP pass adds handshake `ERROR`/request-ID handling, AUTH feature/replay validation, `session_id`/sequence/terminal-state checks, negotiated `max_payload` on logical PARTIAL payloads, transient-error non-caching, and SUSPENDED-only reset; 2026-12-20 pass adds `ZeroizeOnDrop` non-`Copy` AUTH key types and borrowed auth key use; independent AUTH review remains |
| Kotlin/JVM conformance | Independent vector parse/re-encode with JVM CRC32C | Implemented; 28 vectors PASS locally on 2026-12-20 via OpenJDK 17.0.19 + checked-in Gradle wrapper 9.8.2 (`TEST_RESULTS.md` §9); CI workflow added but not yet run on GitHub |
| Android HDP server host | Serve authorized sessions over the storage adapter | Rust server host tested (5 tests); JNI boundary tested (9 tests: unit 3 + host 6, guarded 38 exports/lifecycle/encrypted open/status, no JVM/device run) and TLS loopback-tested; device pending |
| Android storage engine | Sparse 4 KiB block mapping, journal, checksums, v1 plaintext and hardened v2 AES-256-GCM | Core implemented/tested (55 tests: unit 13 incl. 2 anchor + 8 fault-injection/cleanup + 2 crypto + 1 format, `service` 4, store 38 incl. optional external rollback-anchor create/open/rollback/forward-update, whole-store key-epoch rekey, dirty-overlay/trim rotation); unanchored v2 encrypted create/open/status wired to Android JNI/app for new stores with a Keystore-wrapped volume key (uncompiled/device-untested here); legacy v1 stores still open unencrypted; anchors/rekey not wired to Android; device/power-cut pending |
| Block-store HDP adapter | Maps server requests to store operations, policy, error codes | Implemented/tested (8 tests); wired to server host/JNI |
| Shared secure transport | TLS 1.3 mutual pinning, device identity, pairing offers, exporter material | Implemented/tested (16 tests); key-match import validation, zeroizing identity bundles, private/redacted pairing values with per-IP/global failure limits; used by Android transport and Windows connection |
| Shared frame I/O | Bounded blocking frame read/write over byte streams | Implemented/tested (2 tests) |
| Android TLS transport | Listener, pairing server, paired fingerprints, exporter AUTH, session cleanup, first-frame `HELLO`/`SESSION_RESET` dispatch, first-four-byte `HDXP`/`HDPX` prefix routing with replay for already-paired re-pairing during an active offer | Implemented/loopback-tested (15 tests: unit 3 + loopback 12); bounded concurrent workers (cap 16), dual-stack wildcard bind, monotonic offer/host clocks, cancellable TLS/pairing reads, one active HDP session gate; discovery/device runtime pending |
| Windows connection runtime | TCP + pinned TLS 1.3 + HDP AUTH client driving the translator, heartbeat maintenance, lazy `SESSION_RESET` reconnect | Implemented/loopback-tested (5 tests); one in-flight operation, no pipelining; reconnect is lazy on next I/O/maintenance and reset rejection is terminal |
| HDP translator | Windows storage operation to HDP and back | Implemented/tested against mock server (8 tests); wired into service connection |
| Adaptive transport control | Weighted bearer selection, hysteresis, chunk sizing, migration state machine | Sans-I/O core tested (11 tests); not wired to service; single pinned TLS/TCP path used instead |
| Platform-neutral bridge contract | Version 1 request/result model, validation, job transitions, translator mapping | Sans-I/O core tested (19 tests); separate from live driver bridge |
| Windows cache | Bounded read cache and write-back cache | Tested (7 tests): durable-only eviction, `WriteBackFull`, read invalidation, overflow checks; not wired into live service I/O path |
| Windows encryption core | AES-256-GCM with AAD binding, domain-separated nonces, Argon2id, key verifier, toggle/rotation migration controller; legacy HKDF-SHA256 epoch-key helpers | Tested (20 tests: unit 4, encryption 12, migration 4); live `EncryptionEngine`/format-v2 helpers remain at crate root; `KeyHierarchy`/`Vault`/HKDF helpers isolated in `hyperdrive_encryption::legacy` (no top-level re-export), implement `ZeroizeOnDrop`, and derive epoch keys with RFC 5869 HKDF-SHA256 (changed vs earlier SHA-256 builds; in-memory/legacy helpers with no persisted derivation compatibility); migration controller not used by live vault |
| Windows DPAPI wrapper | Current-user DPAPI protect/unprotect | Tested on Windows (2 tests) |
| Control API | Newline-delimited JSON over loopback TCP, bearer token handshake, redacted `Debug` | Tested (7 tests); client rejects non-loopback endpoints before dialing; includes `set_gaming_mode`, `set_iscsi`, and `StatusReport` bridge/Gaming Mode/iSCSI fields (`IscsiStatus`, `IscsiMetrics`); `RemoteReadResult`/`VaultReadResult` redact `data` in `Debug`. Later-pass note (2026-12-21): requests use the nested envelope `{"id":<n>,"command":{...}}` (internally tagged `ControlCommand`; see section 5.4), documented and asserted inside the existing wire test (still 7 tests); on the disposable VM the LocalSystem service answered `status` with bridge active/driver 0.3.0/ABI 1/limits 64 (`TEST_RESULTS.md` section 10.17) |
| Loopback iSCSI target | Zero-dependency in-house RFC 7143 subset target (PDU/CRC32C, Login, FFP, Text/SendTargets, NOP, TMF, Logout, Reject, R2T/Data-Out writes, deferred commands, SCSI command set, unit attentions, metrics) + `ServiceIscsiBackend` | Locally implemented/tested against in-house loopback initiators (61 crate tests + 5 service integration tests); a 2026-12-19 user field run supplies `service.log` + diagnostics showing real Windows Initiator login/logout cycles, one active 1 GiB session, 41,326 SCSI commands, and zero protocol errors over ADB forwarding, and reports GPT/NTFS + CS 1.6; raw Disk Management/NTFS output, TRIM (`unmaps=0`), reconnect, Wi-Fi/tethering, SCM install, and performance unverified |
| Windows IOCTL ABI | Envelope, request/completion headers, device config/state, version info, validation, IOCTL code `0x0004D038` | Rust mirror tested (8 tests); C header layout matches asserted sizes; driver 0.3.1 capabilities (`HDX_CAP_MULTI_QUEUE`, max in-flight 64; 2026-12-30 later pass bumped from 0.3.0 in `10749dd`, targeted ABI test 8/8) |
| Windows service runtime | SCM host + `--console`, identity, pairing, paired registry, remote I/O with heartbeat maintenance/lazy reconnect, local encrypted vault, logs, driver bridge loop, Gaming Mode, loopback iSCSI target lifecycle + backend + `--iscsi`/`--iscsi-bind`, and hardened `ControlServer`; legacy synthetic `Service` isolated in `hyperdrive_service::legacy` | Implemented/tested (36 tests: 19 unit incl. 5 control-server, 5 `iscsi`, 11 runtime, 1 legacy) + console/bridge/iSCSI smokes; control server rejects non-loopback binds, caps connections/threads (default 16), and rate-limits invalid tokens per peer/global (5/32 per 60 s, 64 tracked peers); runtime test cuts a loopback proxy, verifies suspension, and reconnects with `SESSION_RESET` preserving session ID (including driver-packet path); user field run used console mode, 127.0.0.1:47610 control API, ADB-forwarded phone, iSCSI active; SCM/LocalSystem install and reproduction of real Initiator/NTFS/reconnect here unverified. Later-pass note (2026-12-21): 42 service tests pass locally (`b9d8b84`), and on the disposable VM `HyperDriveXService` started as LocalSystem and opened the test-signed driver (`GET_VERSION` ABI v1/driver 0.3.0); steady-state IOCTL/SCSI runtime, restart/DPAPI persistence, and production signing remain unverified (`TEST_RESULTS.md` sections 10.15-10.16). Second later-pass note (2026-12-21): on the disposable VM, control API `status` returned `driver_bridge_active: true` with driver 0.3.0/ABI 1/queue and in-flight limits 64, and a service restart kept the same DPAPI identity/fingerprint without a new identity line while reopening the real driver; ACL capture showed inherited `Users:(I)(RX)` on fresh `control.token`/`identity.dpapi`, and after the installer's post-start ACL tightening was rerun, VM `icacls` confirmed explicit Administrators/SYSTEM `(F)` + Users `(R)` on `control.token` and Administrators/SYSTEM `(F)` only on `identity.dpapi` with no inherited ACEs (`vault.key.dpapi` absent; `TEST_RESULTS.md` sections 10.17-10.18); steady-state phone-driven IOCTL/SCSI runtime, `CONFIGURE_DEVICE`, disk I/O, Driver Verifier, and production signing remained unverified. Third later-pass note (2026-12-30): on the disposable VM the LocalSystem service opened driver 0.3.1, configured 2,621,440 blocks read-write against the test-only simulator, completed real SCSI I/O and UNMAP (`failed_requests=0`), and ran the positive LocalSystem ETW monitor path (`TEST_RESULTS.md` sections 10.25-10.27). Clean-reboot persistence, TRIM, `chkdsk`, and concurrent copy hashes passed; hard power-cut, disconnect/cancel/saturation, Driver Verifier, uninstall/reinstall, real phone, production signing, and benchmarks remain pending |
| Windows desktop app | `eframe`/`egui` 0.38 (`wgpu` renderer, DirectX 12 on Windows; replaced `glow` after the VM RDP/Hyper-V OpenGL 1.1 failure); original seven-section sidebar retained as history | Built + 11 unit tests + local wgpu/DX12 launch smoke at that time. Later-pass 2026-12-30: eight sections (adds Phone Resources and Game Optimizer/frame lab), 30 desktop tests (last full workspace run 415 passed), eight-section UI smoke locally, and VM launch showing live ETW FPS readings plus Start/Stop/tab-leave cleanup (`TEST_RESULTS.md` sections 10.23-10.25); no automated UI integration tests; real phone/mounted-disk UI and external-game frame generation remain unverified |
| Storport virtual miniport | Expose a real block device to Windows | Original 0.3.0 source/INF/project/scripts (64-slot FIFO, queue depth 64) had stub compile + 327-check host harness only. Later-pass 2026-12-21: WDK build, test-only signing, install/start as `ROOT\HYPERDRIVEVMD\0000`, and bridge open/`GET_VERSION` succeeded. Later-pass 2026-12-30: 0.3.1 adds VPD `0xB2` + LBPME/LBPRZ, clean WDK build, test-signed `oem14.inf` install after clean reboot, GPT/NTFS disk and persistence, ReTrim/UNMAP, post-trim I/O, chkdsk, and concurrent copy hashes passed against test-only simulator (`TEST_RESULTS.md` sections 10.14, 10.16, 10.26-10.27). Driver Verifier, hard power-cut, disconnect/cancel/saturation, uninstall/reinstall cleanup, and production signing remain unverified |
| Installer | Service, desktop, optional driver install/uninstall | Scripts written; parser + non-admin guard checked; elevated run unverified. Later-pass note (2026-12-21): `driver\install-driver.ps1` and `installer\install-service.ps1 -DriverBridge` ran elevated on the disposable VM; full `install.ps1`, desktop deployment, and uninstall remain unverified. Second later-pass note (2026-12-21): VM ACL capture showed service-created `control.token`/`identity.dpapi` inherited `Users:(I)(RX)`; `install-service.ps1` now re-applies explicit post-start ACLs (token `Users:R`; identity/vault key SYSTEM/Administrators only), and a rerun on the VM confirmed explicit Administrators/SYSTEM `(F)` + Users `(R)` on `control.token` and Administrators/SYSTEM `(F)` only on `identity.dpapi` with no inherited ACEs (`vault.key.dpapi` absent; `TEST_RESULTS.md` sections 10.17-10.18) |
| Android Compose app | Foreground service, native host, counters, configuration, pairing/transport UI | Redesigned source (edge-to-edge/`safeDrawingPadding`, palette, read-only forces TRIM off, worker-thread polling/actions, sensitive clipboard, Gaming guidance, store-format/key-epoch rows, Keystore-wrapped volume key `VolumeKeyStore` for new encrypted v2 stores, erase clears wrapped key/rotates disk UUID, legacy v1 opens unencrypted without migration); latest Kotlin/Java edits uncompiled here; debug APK built earlier on Linux; user reports latest APK built in GitHub Codespaces and run on a physical phone (raw Gradle log/screenshots not supplied; field-run `service.log` shows pairing + ACTIVE session via ADB forwarding) |

## 5. Windows architecture

### 5.1 Driver and control channel

**Selected design:** a Storport virtual miniport (VMiniport) with a deliberately
small kernel component, plus the Rust user-mode service. The miniport registers
a single-LUN virtual adapter (`ROOT\HYPERDRIVEVMD`, INF service/binary
`HyperDriveVmd`), reports 4096-byte sectors and configured capacity, translates
medium-touching SCSI commands into ABI request packets queued in a 64-slot FIFO
table, and completes SRBs asynchronously from the service IRP path. It never
performs network I/O, TLS, encryption, journaling, or file access.

There is no custom control device. The service opens the root-enumerated adapter
through `\\?\GLOBALROOT` + `SPDRP_PHYSICAL_DEVICE_OBJECT_NAME` and sends
`IOCTL_MINIPORT_PROCESS_SERVICE_IRP` (`0x0004D038`). Storport forwards it to
`HwProcessServiceRequest`; the miniport handles one `HDX_IOCTL_ENVELOPE`
synchronously and calls `StorPortCompleteServiceIrp`. Commands v1:
`GET_VERSION`, `GET_PENDING_REQUEST`, `COMPLETE_REQUEST`, `QUERY_DEVICE_STATE`,
`CONFIGURE_DEVICE`. See `DRIVER_DESIGN.md` for the full command, validation, and
sense-mapping specification and `driver/vm-test-plan.md` for the VM matrix.

Rejected for shipping as the kernel component: WinFsp (not a block device),
direct kernel network/TLS (expands attack surface), filter drivers over
physical disks (forbidden), and a kernel-space iSCSI initiator. Production
kernel drivers must be Microsoft-signed; development is restricted to a
disposable Windows VM with test signing enabled and Secure Boot disabled; never
install the test driver on a primary machine.

**Alternative user-mode disk path (no kernel driver, no test-signing):** the
service can run an in-house loopback iSCSI target (`windows/iscsi`) that
Windows' built-in iSCSI Initiator can attach as an ordinary SCSI disk. The
target is ordinary safe Rust, bound to loopback only, unauthenticated
(`AuthMethod=None`, no CHAP), and negotiates a single-connection session
(`MaxConnections=1`, `ErrorRecoveryLevel=0`). It needs no test-signed driver
and no Secure Boot change. As of 2026-12-19 it is verified locally against
in-house loopback initiator harnesses and a loopback HDP phone harness; a
user-reported field run (console-mode service over ADB forwarding, not
reproduced here) supplies `service.log` + diagnostics showing real Windows
iSCSI Initiator login/logout cycles, one active 1 GiB session, 41,326 SCSI
commands, reads/writes/2 flushes, and zero protocol errors, and the user
reports Disk Management/GPT/NTFS plus running Counter-Strike 1.6 from the
disk. Raw Disk Management/NTFS output, TRIM (`unmaps=0`), reconnect,
Wi-Fi/tethering, SCM install, and performance remain unverified. See
`ISCSI_TARGET.md` for the protocol scope, SCSI command table, security
boundary, and limitations.

### 5.2 Service runtime

`hyperdrive-service.exe` (`windows/service`) runs as `HyperDriveXService` via
`windows-service 0.8` or in the foreground with `--console`. Data directory
defaults to `%ProgramData%\HyperDriveX` (override with `--data-dir` or
`HYPERDRIVEX_DATA_DIR`). Files: `config.json` (loopback control `bind_addr`,
vault name, client names, `driver_bridge`, persisted `gaming_mode` defaulting
to `false`, and iSCSI fields `iscsi_enabled=false`, `iscsi_bind_addr="127.0.0.1:3260"`,
`iscsi_target_name="iqn.2026-01.local.hyperdrive:disk0"`, `iscsi_read_only=false`),
`identity.dpapi` (current-user DPAPI-protected
device identity), `control.token` (64 hex token compared in constant time),
`paired_servers.json`, `vault/` (`vault.hdx`, `vault.meta.json`, optional
`vault.key.dpapi`), and `service.log`.

The service pairs with a phone by decoding an `HDX1:` offer, connecting with
exact server-certificate pinning (`TlsClient::new_pinned`), and running
`pair_as_client`; it stores the paired server record for later pinned
connections. Pairing offers/requests keep tokens private with redacted `Debug`;
the shared pairing server enforces per-IP failure limits (5 failures in 30 s
block that IP without consuming the offer; up to 64 tracked IPs; 5 distinct IPs
invalidate the offer). `DeviceIdentity` import verifies the private key matches
the certificate, and identity bundles are zeroized in memory. The live remote
backend is a single `PinnedConnection` HDP AUTH session. The client enables
heartbeats (`Timeouts::default()`: 2 s interval / 10 s timeout), and the console
and service loops call `Runtime::maintain_connection()` each tick (non-blocking
`try_lock`). Transport loss or heartbeat timeout leaves the connection
registered as suspended; the next operation lazily opens a fresh pinned TLS 1.3
stream and resumes the same HDP session with `SESSION_RESET` + bootstrap
(`DEVICE_INFO` + `GET_CAPACITY`). An in-flight operation fails honestly without
hidden resubmission, and a rejected reset is terminal and dropped. AUTH is not
repeated on reset; resumption relies on the pinned mutual TLS 1.3 client
certificate. This is loopback-tested, not verified against a real phone
disconnect.

The local vault is a single format-v2 encrypted store (AES-256-GCM data slots,
journal payloads, and encrypted checkpoints, Argon2id password key or
DPAPI-wrapped random 32-byte key; keyed HMAC-SHA256 superblocks and a persisted
monotonic nonce allocator reserved in synced 65,536-sequence batches), max 1
TiB, 1024 blocks per control I/O, default 4 MiB journal / 1 MiB checkpoint
slots. It is independent of the remote Android disk and is managed through the
control API. Whole-file rollback of the store to an older coherent snapshot
remains undetectable without an external monotonic anchor; the storage core
exposes optional `RollbackAnchor` (with reference `AnchorFile`) and whole-store
`rekey_with_key`/`rekey_with_password`, but neither the vault nor the Android
JNI/app wires them yet. Separate in-memory `KeyHierarchy`/`Vault` helpers moved
to `windows/encryption/src/legacy.rs` (exported as
`hyperdrive_encryption::legacy`), derive epoch keys with RFC 5869 HKDF-SHA256
(derived keys differ from earlier SHA-256 builds; no persisted derivation
compatibility for these legacy helpers), and zeroize on drop.

The driver bridge loop (`driver_bridge.rs` pure logic + `driver_ioctl.rs` Win32
transport) is off by default (`config.json` `"driver_bridge": true` or
`--driver-bridge` in console mode). It reuses one `HDX_GET_REQUEST_BUFFER_SIZE`
buffer across polls, copies write payloads at `GET_PENDING`, executes completed
ABI requests against the active remote connection (or returns `NOT_CONNECTED`),
completes them, polls device state at most every 250 ms while idle, retries a
missing/closed adapter once per second, and publishes diagnostics into
`StatusReport.driver_bridge` (driver version, ABI, max in-flight, queue depth,
in-flight count, completed/failed counters, last error + timestamp).
Truncated packets that still expose a nonzero request ID are completed with
`INVALID_REQUEST` so the driver slot is resolved; shorter packets or request ID
0 are logged and dropped. **Gaming Mode** (`gaming_mode` in `config.json`,
`SetGamingMode` / `set_gaming_mode` over the control API, shown in
`StatusReport.gaming_mode`) is a persisted low-latency polling hint: when
enabled and a phone is connected, the idle bridge wait requests a cooperative
`thread::sleep` of 1 ms instead of the normal 5 ms (later-pass note
2026-12-30: the earlier `thread::yield_now()` busy spin was removed, so there
is no busy CPU core). It makes no FPS, bandwidth, GPU, or anti-cheat claim,
actual wake granularity depends on Windows timer resolution, and it has not
been benchmarked. Only `driver_ioctl.rs`, `main.rs`, and the scoped Windows ETW
backend in `present_monitor.rs` contain `unsafe`; the rest of the service is
`forbid(unsafe_code)`.

The **FPS monitor** (`present_monitor.rs` + `runtime.rs`; control commands
`StartFpsMonitor`, `StopFpsMonitor`, `FpsMonitorStatus`) is a service-owned
real-time ETW consumer. It creates session `HyperDriveXFpsMonitor` only on an
explicit start request, enables event-ID-filtered `Microsoft-Windows-DXGI`
(`Present_Start` 42, `PresentMultiplaneOverlay_Start` 55) and
`Microsoft-Windows-D3D9` (`Present_Start` 1) providers (`FilterIn=1`, count,
ids filter layout), and consumes those events on a dedicated thread with a
bounded real-time buffer configuration (`Wnode.ClientContext=1`,
`BufferSize=64`, `MinimumBuffers=32`, `MaximumBuffers=1024`, `FlushTimer=1`).
The pure aggregator ignores `DXGI_PRESENT_TEST` (`Flags & 1`), records present
timestamps per PID over a rolling 2000 ms window, caps tracking at 256
processes and 4096 timestamps per process, prunes stale entries after 10 s,
and computes average FPS, average frame interval, and 1% low from the slowest
1% of intervals once at least 2 samples exist in the window. Process display
names resolve lazily outside the aggregation lock through a small bounded
cache. Stop/shutdown disables providers, stops the trace, closes the handle,
and joins the consumer; the monitor is also stopped on runtime shutdown. On
non-Windows or on ETW start failure the runtime returns `FpsMonitorUnavailable`
(code `fps_monitor_unavailable`) and records `last_error`; it never fabricates
FPS. Local verification is unit/integration tests plus a non-elevated
`access denied (error 5)` smoke; later-pass 2026-12-30 verified the
LocalSystem positive capture path and stop/restart lifecycle on the disposable
VM (`TEST_RESULTS.md` section 10.25), while real-game FPS comparison and
monitor CPU/memory overhead remain unmeasured.

The **iSCSI target** (`windows/iscsi` + `windows/service/src/iscsi.rs`) is
wired into the runtime and CLI. `--iscsi` enables the target for the current
run and `--iscsi-bind <ADDR>` overrides the loopback listen address in memory
only (never persisted). Config validation requires a loopback bind address
that does not collide with a nonzero control port, plus an ASCII `iqn.` target
name of 5–223 characters. At boot the listener starts best-effort if
`iscsi_enabled` is true; a bind/start failure is recorded in `iscsi.error` and
does not fail service startup. `Runtime::set_iscsi(bool)` starts/stops the
listener and persists `iscsi_enabled` (rolling back the listener if
persistence fails, supporting retry after failure, idempotent while running);
`shutdown_iscsi()` stops it on shutdown. `ServiceIscsiBackend` implements
`hyperdrive_iscsi::BlockBackend` over the shared active HDP connection: every
operation holds the connection mutex, geometry derives from the phone's
negotiated values plus the forced `iscsi_read_only` flag, and large transfers
are split at `min(1024 blocks, phone max_request_blocks, 4 MiB / block_size)`.
A multi-chunk write that fails part-way may leave earlier chunks persisted.
When no active session exists, media commands return NOT READY `02/04/02`;
reconnect queues a medium-changed unit attention `06/28/00`. The console
banner prints `iSCSI target listening on <addr> (target <iqn>)` or the start
error. Details in `ISCSI_TARGET.md`.

### 5.3 Desktop app

`hyperdrive-desktop.exe` (`windows/desktop`) is an `eframe`/`egui` 0.38
(`clipboard`, `default_fonts`, `wgpu`, `flate2`) app with a sidebar and eight
sections: Dashboard, Pair & Connect, Remote Disk, Encrypted Vault, **Phone
Resources**, **Game Optimizer** (containing the Gaming Mode latency preset and
the PC-local Frame Generation Lab), **iSCSI Target**, and Logs, plus a top
connection bar, summary cards, custom light/dark palette, and modal
confirmation dialogs for Forget phone, Remote UNMAP, Vault Trim, and Phone
Resources file deletion. A worker
thread owns the blocking `ControlClient`; the UI auto-refreshes, validates
remote/vault I/O against negotiated and stored geometry, builds block-size test
patterns capped at 16 MiB, shows hex previews, formats timestamps in UTC, and
exports diagnostics/logs/Gaming checklist to the clipboard. Secrets are redacted
in control API `Debug` output and zeroized on clear/drop/token auth. The Game
Optimizer section shows the honest Gaming Mode does/does-not list and
driver-bridge diagnostics alongside the frame lab. The
iSCSI Target tab shows LISTENING / NOT RUNNING / DISABLED status, an on/off
toggle, target address/IQN/read-only details, live metrics, elevated Windows
attach steps, a copyable `iscsicli` command block generated from the live
listen address and target IQN (`iscsi_setup_commands`), and an explicit warning
that real Microsoft Initiator/NTFS use is unverified by the local build
environment; the Dashboard adds an iSCSI summary card, diagnostics lines, and
an `Open Game Optimizer` action. The app has 30 unit tests plus local UI smoke
(2026-12-30 later pass adds `fps_monitor` 4 tests and the FPS monitor card);
there is still no automated UI integration test against a live service/phone.

The **Game FPS Monitor** view (`windows/desktop/src/fps_monitor.rs`) is a
display-only client of the service ETW monitor: the desktop `#![forbid(unsafe_code)]`
crate never calls ETW and never estimates FPS. On entering Game Optimizer it
fetches `fps_monitor_status`; `Start FPS monitor`/`Stop FPS monitor` send the
corresponding control commands, and polling runs at ~1 s only while the tab is
visible, the service is connected, the monitor is running, and no control
request is in flight. Rows sort by presented FPS descending (unmeasured rows
last), then case-insensitive name/exact name/PID, and missing values render as
`measuring`. Leaving the tab, disconnecting, window close, or service shutdown
stops the monitor; disconnect/window close uses a best-effort `StopFpsMonitor`
with a bounded 500 ms ack wait through the worker's shutdown command. Desktop
wakeups are scheduled only for auto-refresh due time, FPS status polling/retry,
FrameLab repaint, and worker/Phone Resources events (the old unconditional
150 ms repaint loop was removed).

`apply_theme` writes the custom palette into both egui theme slots with
`set_visuals_of(Theme::Dark/Light)` and pins the explicit choice with
`set_theme`. Earlier, a single `set_visuals` call only changed whichever theme
was active, so standard widgets could revert to default light visuals under
an OS light theme; a unit test asserts both slots and the pinned theme.

**Phone Resources** (`windows/desktop/src/phone_resources.rs`) is explicit
PC-side file handling over a user-selected mounted phone root, not a
transparent Windows cache and not phone compute. One worker thread serializes
requests and events: folder browse (regular files/folders only, capped at 500
entries), cache stats, create folder, copy to/from phone, gzip compress/
decompress with `flate2`, put-in-cache, and file delete. Phone paths must be
non-empty relative paths with no `.`/`..`/root/prefix components; directory
components must be real directories, symbolic links/reparse points and
special files are rejected, and canonicalized paths must stay under the
canonical phone root. Writes stream through a `.hdx-part` staging file opened
with `create_new`, flush and `sync_all`, then rename into place; existing
destinations are rejected outside the cache (with a source==destination
check), stale staging files are rejected rather than resumed, and failures
remove the staging file. The app-managed cache subfolder (default
`HyperDriveX-Cache`) parses a quota of 1..=1,048,576 MiB, refuses a source
inside the cache, rejects a non-regular/symlink target, replaces an existing
regular same-name entry, and evicts oldest-modified regular files until the
new file fits. Delete is file-only and requires confirmation in the UI; folders
and links are never deleted. These operations have no service/driver/Android
protocol involvement.

**Game Optimizer / Frame Generation Lab** (`windows/desktop/src/frame_lab.rs`)
works without a service connection. The lab renders a procedural 320x180
scene in software, schedules output slots at `source FPS * factor`
(10-60 source FPS; factor 2x/3x/4x), and generates linear alpha-blended
intermediates on the PC CPU. Output slot `n` maps to source index
`n / factor` and sub-phase `n % factor`; sub-phase 0 reuses the source frame
and other sub-phases blend the bracketing source frames. When the UI misses
slots, the scheduler advances to the latest due slot and accumulates skipped
slots, which are not counted as generated. Presented frames are uploaded to an
egui texture; displayed FPS counts canvas frames actually presented, generated
FPS counts intermediates actually computed, and the UI also shows cumulative
presented/generated/source counts, skipped slots, and average interpolation
compute time. Presentation is capped by UI/display/vsync cadence (a local
60 Hz run at the 3x/90 FPS target phase-locked onto intermediate sub-phases,
skipped 232 slots, and showed displayed `60.0 FPS` with generated `60.5 FPS`),
blending causes ghosting, and there is no external-game capture/injection,
motion-vector/AI/GPU/phone compute, or anti-cheat bypass. Lab readings are not
game FPS or storage benchmarks.

On Windows the wgpu instance is restricted to `Backends::DX12` (DirectX 12,
which can fall back to the Windows WARP software adapter) rather than OpenGL
or Vulkan. This replaced the original `glow` backend after the deployed app on
the disposable RDP/Hyper-V VM exited with `egui_glow requires opengl 2.0+.`
(the VM display adapters expose OpenGL 1.1 only); an unrestricted wgpu build
crashed in a local Intel Vulkan driver (`igvk64.dll`), which is why the backend
is DX12-only. The wgpu/DX12 build passes the 11 unit tests, full workspace
tests (367), and a local normal window launch/close smoke; VM launch of the
rebuilt binary is still pending (`TEST_RESULTS.md` section 10.19).

### 5.4 Control API

Loopback TCP, newline-delimited JSON, bearer-token handshake from
`control.token`. Each authenticated request is a `ControlRequest` envelope
`{"id":<n>,"command":{...}}`; the inner object is the internally tagged
`ControlCommand` (tag `"command"`), so examples are
`{"id":1,"command":{"command":"status"}}` and
`{"id":2,"command":{"command":"set_iscsi","enabled":true}}` (not
`{"id":1,"command":"status"}`). The command snippets below show the inner
`ControlCommand` payload; wrap them in the request envelope with an `id`.
Commands: `ping`, `status`, `logs`, `pair`, `list_paired`,
`forget_paired`, `connect`, `disconnect`, `remote_read`, `remote_write`,
`remote_flush`, `remote_unmap`, `vault_create`, `vault_unlock`, `vault_lock`,
`vault_status`, `vault_read`, `vault_write`, `vault_flush`, `vault_trim`,
`set_gaming_mode` (`{"command":"set_gaming_mode","enabled":true}` →
`{"enabled":true}`), and `set_iscsi`
(`{"command":"set_iscsi","enabled":true}` → `IscsiToggleResult { enabled }`).
`StatusReport` includes `driver_bridge_configured`,
`driver_bridge_active`, `driver_bridge` (`DriverBridgeStatus` diagnostics),
`gaming_mode`, and `iscsi` (`IscsiStatus { enabled, running, bind_addr,
listen_addr, target_name, read_only, metrics, error }`); new fields are
`#[serde(default)]` for compatibility with older status payloads. `IscsiMetrics`
counts connections/sessions, commands, SCSI commands, reads/writes/bytes,
flushes/unmaps, logins/logouts, rejected logins, protocol errors, and the last
error/timestamp (all zero while stopped). Line sizes are bounded;
`ControlClient` filters resolved addresses to loopback only before dialing.
`RemoteReadResult`/`VaultReadResult` `Debug` output redacts `data` as
`"<redacted>"`. The server (`ControlServer::start`/`start_with_config`)
rejects non-loopback bind addresses before binding, bounds concurrent
connections/threads (default 16; `ControlServerConfig` overrides via
`start_with_config`, with saturated clients receiving `AuthResponse { ok:
false, error: "control server busy: too many concurrent connections" }` and
closing), and rate-limits invalid tokens per peer IP and globally in a
60-second fixed window (defaults 5 per peer and 32 global, at most 64 tracked
peer buckets). Valid tokens are always accepted first and do not reset or
extend failure windows; malformed auth JSON is not counted. All loopback peers
appear as `127.0.0.1`, so the per-peer budget is effectively host-wide; there
is no per-user authorization, and a valid token holder bypasses the limiter.

## 6. Android USB reality and transport decision

A normal Android application cannot make the phone enumerate as a USB mass
storage device. USB gadget/function configuration requires root, a privileged
system app, or a custom system image. HyperDrive does **not** promise USB
mass-storage emulation.

| Bearer | How HDP runs | Intended use | Status |
| --- | --- | --- | --- |
| Wi-Fi LAN | TLS/TCP over local network | Primary untethered path | Implemented TLS/TCP only; loopback-tested; no discovery |
| Ethernet | TLS/TCP via USB-Ethernet adapter or Windows ICS | High stability path | Same TLS/TCP path; untested over real adapters |
| USB tethering | TLS/TCP over the RNDIS/NCM USB network | Best-effort wired path | TCP/TLS can use the interface; no setup/UI or real tests |
| ADB port forwarding | TLS/TCP over an `adb forward`/`reverse` tunnel | Developer/recovery path | Works with the same TLS/TCP listener; earlier manual smoke recorded in audit; no app helper |
| Bluetooth | RFCOMM small-frame control channel | Wake, discovery, control only | Planned |

Bluetooth is not a storage transport. Adaptive selection uses measured
throughput/RTT/loss/stability with hysteresis (sans-I/O core in
`windows/transport`), but is not yet wired to the service. Until fault-injection
tests pass, migration is not described as seamless.

## 7. Android storage design

The block store is a single sparse image file in application-authorized storage
(default recommendation: app-specific external files directory, with optional
SAF only if random-access performance is proven). Exact layout in
`BLOCK_STORE_FORMAT.md`:

```text
offset 0                      Superblock A (4096 bytes)
4096                          Superblock B (4096 bytes)
8192                          Journal (J bytes, bounded WAL)
align_4k(8192 + J)            Checkpoint slot A (C bytes)
checkpoint_a + C              Checkpoint slot B (C bytes)
align_4k(checkpoint_b + C)    Data region (N * stride bytes; stride 4096 for v1, 4120 for v2)
```

Rules:

- Internal block size is 4096 bytes. The driver currently exposes only 4096-byte
  logical sectors; 512-byte mode is not implemented.
- Exposed capacity comes from a user-configured limit and must be safely
  backed; sparse capacity is not preallocation. Free-space reserve enforcement
  is not implemented in the app yet.
- Existing files are never overwritten silently; create uses exclusive-create
  semantics.
- Metadata updates are checksummed and ordered through the journal. Data blocks
  are written before the commit record becomes durable.
- A write is acknowledged when the configured persistence rule is met:
  journal-durable for cached writes, data-durable for FUA/flush (checkpoint).
- Duplicate detection lives in the HDP server session layer (request ID +
  payload digest); it is not yet connected to the block store's own idempotency.
- TRIM/deallocate is idempotent, journal-durable, and frees logical mapping;
  physical hole-punching is not implemented.
- Recovery replays committed journal transactions, discards incomplete tails,
  and verifies checksums. It never claims to restore data that was not
  persisted.
- Format v2 encrypts data slots, journal payloads, and checkpoints with
  AES-256-GCM; superblocks are authenticated with keyed HMAC-SHA256 and carry a
  persisted monotonic nonce high-water mark reserved in synced batches.
  Optional anchored create/open APIs (`RollbackAnchor`; reference `AnchorFile`
  checksummed 84-byte record) reject a missing/foreign anchor
  (`AnchorMismatch`) or recovered `generation`/`last_txn`/`nonce_high_water`
  below the anchor (`RollbackDetected`) and forward-update when ahead. Whole-
  store `rekey_with_key`/`rekey_with_password` rotate to epoch+1 with fresh
  salt/verifier and a nonce reservation above the old high-water, rewriting all
  mapped blocks (incl. dirty overlay) and a checkpoint into a same-directory
  temp file then atomically renaming it. Creation/rekey use a `PendingFile`
  guard to close and remove partial/temp files on pre-commit failure; ordered
  writes/syncs are covered by test-only fault injection. Whole-file rollback
  without an external anchor kept outside the rollback domain (and replay of
  leftover older-generation journal after a superblock rollback) remains a
  documented residual limitation; `AnchorFile` is not a hardware root of trust,
  and none of the anchored/rekey APIs are wired to Android JNI/app or the
  Windows vault. Android's JNI/app wiring covers unanchored format-v2 encrypted
  create/open and status only; legacy plaintext-v1 stores stay unencrypted with
  no automatic migration.

Android does not mount the block image on the phone; non-root Android cannot
mount an arbitrary image. File-level browsing while serving is not promised.

## 8. Caching and durability

Windows and Android each have bounded caches, but durability semantics are
defined by HDP, not by cache implementation details.

- Windows read cache: bounded, evictable, never authoritative. A write
  invalidates overlapping cached read ranges.
- Windows write-back cache: only entries already durable (`durable == true`) may
  be evicted; if the cache is full of unflushed writes, insertion fails with
  `WriteBackFull` (backpressure) instead of dropping data.
- FUA writes are not acknowledged until durable.
- Flush/SYNCHRONIZE CACHE must drain the Windows cache, send FLUSH, wait for the
  committed sequence, and only then complete the Windows flush. On the current
  live path the vault and remote connection call the store/connection flush
  directly; the `windows/cache` core is not yet wired into that I/O path.
- Android write-back uses a durable journal; journal-full handling checkpoints
  if possible or returns `MetadataFull`, never silent loss.

## 9. Security boundaries

`HDP` frames are carried only inside an authenticated TLS 1.3 channel (Rustls
0.23 + ring, ALPN `hdp/1`, mutual certificates, exact SHA-256 certificate
pinning, manual out-of-band `HDX1:` 120-second one-time pairing offer, exporter-
bound HDP AUTH). Android wraps its device identity bundle and, for new
format-v2 stores, its random volume key with Android Keystore AES-256-GCM keys
(Keystore may be software-backed) and persists paired fingerprints; Windows
stores its service identity with current-user DPAPI and stores paired-server
fingerprints in `paired_servers.json`. Discovery, QR/SAS, per-computer
permissions, and
non-exportable hardware-backed TLS keys are not implemented. The proposed AUTH
profile (and the pairing-key HMAC variant, which is session-engine-only) awaits
independent review. Current secret-handling measures: `AuthKey`/`ClientAuth`/
`ServerAuth` zeroize on drop and are non-`Copy` for client/server config;
`DeviceIdentity` bundles are zeroizing with key/certificate match validation on
import; pairing fields are private with zeroizing tokens and redacted `Debug`;
pairing failures are tracked per IP and globally (5 failures/30 s per address
blocks that address; 5 distinct addresses invalidate the offer; up to 64
tracked addresses); control read results redact `data` in `Debug`. Zeroization
is best-effort memory hygiene.

At rest, two consumers exist:

- **Windows service local vault:** format-v2 block store with AES-256-GCM for
  data blocks, journal payloads, and checkpoints, Argon2id password KDF or
  DPAPI-wrapped random key, constant-time key verifier, keyed superblock MAC,
  and a persisted monotonic nonce allocator. Known gaps: whole-file rollback to
  an older coherent snapshot is undetectable without external monotonic state;
  the core now has optional anchor and rekey APIs (section 7) but the vault
  does not wire them, and there is no format migration path. Legacy in-memory
  `KeyHierarchy`/`Vault` helpers live in `windows/encryption/src/legacy.rs`
  (`hyperdrive_encryption::legacy`), implement `ZeroizeOnDrop`, and use RFC 5869
  HKDF-SHA256 for epoch keys (derived keys changed vs earlier SHA-256 builds;
  no persisted derivation compatibility for these helpers).
- **Android block store:** hardened v2 implementation (plus optional anchor and
  rekey APIs and fault-injection/cleanup coverage) exists in the storage
  engine and is tested. The Android JNI boundary exposes unanchored format-v2
  encrypted create/open plus status getters, and the app wraps a random volume
  key with an Android Keystore AES-256-GCM key for new stores (`VolumeKeyStore`;
  uncompiled/device-untested here, Keystore may be software-backed, raw key in process
  memory while open). Existing legacy plaintext-v1 stores still open
  unencrypted with no automatic migration or fallback; anchors and rekey remain
  unwired; no device power-cut test exists.

The control API is loopback-only with a bearer token; the desktop and service
run on the same machine. The server validates the bind address, caps
connections, and rate-limits invalid tokens, but there is still no per-user
authorization and a leaked valid token always authenticates. The driver control channel relies on the kernel-
provided device ACL and IOCTL validation; a custom restrictive security
descriptor has not been added or tested. HDP CRC32C is corruption detection only.

The optional **iSCSI target** is a separate local trust boundary: it listens on
loopback only (enforced in config validation and in `IscsiServer`), accepts
only `AuthMethod=None` (no CHAP), and while enabled is reachable by any local
process/user that can connect to `127.0.0.1:3260`. CRC-32C header/data digests
are integrity checks, not authentication. SCSI commands still pass through the
service's pinned HDP connection, so the phone remains authoritative for
capacity, read-only, and TRIM; `iscsi_read_only` can restrict further. The
target has bounds on connections (default 32), login requests/text, deferred
command bytes (16 MiB), and remote payload size (4 MiB), and rejects malformed
PDUs/digests/CDBs. It has no persistent reservations, MPIO, iSER, or iSCSI boot
support. Real Microsoft Initiator behaviour is user-reported in one 2026-12-19
field run (`service.log` + diagnostics supplied; raw Disk Management/NTFS
output, TRIM/`unmaps=0`, reconnect, and performance unverified) and not
reproduced on this host; keep the target disabled when not in use.

See `SECURITY_MODEL.md`.

## 10. Failure model

| Failure | Required behavior | Current state |
| --- | --- | --- |
| Wi-Fi interruption | Stop new I/O; retry idempotent requests; fail outstanding I/O; fail flush rather than lie | Single-in-flight connection returns an honest error when an in-flight operation fails; heartbeats/maintenance now detect idle loss and lazy `SESSION_RESET` reconnect resumes the session on the next operation. Loopback-tested only; no field Wi-Fi validation |
| USB tethering loss | Same as network loss; no kernel wait | Bridge loop reports NOT_CONNECTED for pending requests when no connection; lazy HDP reconnect exists; kernel path unverified |
| Android service kill | Journal replay on restart; Windows session reset | Store recovery implemented/tested; Android transport resumes only a matching suspended session with `SESSION_RESET`; a killed/restarted Android process has no suspended session, so the Windows client must start a fresh session and reset/reconnect behavior for that case is not automated |
| Windows service crash | Driver queues/fails I/O; restart recovers or resets disk; NTFS sees errors | Driver 64-slot queue returns BUSY when full; crash-recovery behavior unverified |
| Corrupted frame | Drop/reject, count error, close or reset session | Codec/session validation tested |
| Duplicate write | Deduplicated by request ID and payload digest | Implemented in HDP session layer; pinned cache bounded with `BUSY` backpressure and `BlockWrite + BUSY` retries keep their request ID (audit #2/#3 fixed and tested) |
| Out-of-order response | Matched by request ID; sequence for framing health | Implemented/tested in session/connection |
| Power loss on Android | Replay committed records, discard incomplete tail, verify checksums | Rust tests simulate torn records; no device power-cut test |
| Driver removal while mounted | Refuse unsafe surprise removal; pause I/O; require dismount before removal | VM test plan covers; unverified |
| Phone disconnects while an iSCSI volume is mounted | Media commands fail with NOT READY `02/04/02`; reconnect queues medium-changed UA `06/28/00`; no silent success | In-house loopback tests cover sense/UA; not exercised in the 2026-12-19 field run; real Windows/NTFS disconnect/reconnect behavior unverified |
| Malformed/digest-bad iSCSI PDU | Reject with RFC reason or close TCP; count protocol error; never execute malformed SCSI | Tested in `windows/iscsi` loopback/unit tests; field run reported `protocol_errors=0` |
| iSCSI listener bind failure at boot | Service still starts; error exposed in `iscsi.error` / status; toggle can be retried | Tested in `tests/iscsi.rs` |
| Multi-chunk SCSI write fails mid-way | Command returns CHECK CONDITION; earlier persisted chunks may remain | Documented limitation; not rollback-protected |

No component may return success for an operation whose durability requirement
was not satisfied.

## 11. Performance architecture

Priority order: integrity, latency, sequential throughput, random I/O, CPU,
memory, long-run stability. Bounded queues and backpressure are mandatory. The
driver queues up to 64 requests in FIFO order, the service bridge reuses one
request buffer and polls device state at most every 250 ms while idle, while
the connection still handles one in-flight operation at a time; large
operations are split at negotiated limits. Gaming Mode's idle wait requests a
cooperative 1 ms sleep instead of 5 ms while connected (no busy CPU core; wake
granularity depends on Windows timer resolution; unmeasured). The desktop
schedules repaints only when needed instead of a fixed 150 ms loop, and the
ETW FPS monitor's consumer thread runs only after explicit user start with
bounded buffers/state; its CPU/memory cost has not been measured. The iSCSI
path adds loopback TCP,
CRC-32C digests, PDU/SCSI parsing, sequential SCSI execution per connection,
and the shared HDP connection mutex on top of the same single-in-flight HDP
connection; large SCSI transfers are split at phone/HDP limits. No performance
measurements exist for any storage/transport path, including iSCSI; benchmarks
must report hardware and transport context. The only measured rates are the
2026-12-30 Frame Generation Lab's own local canvas numbers on this Windows
host: 2x (30 source FPS, target 60 FPS) reported displayed `60.0 FPS`,
generated `30.0-30.2 FPS`, `6` skipped slots, and `347 us` average PC-CPU
interpolation over 947 generated frames; 3x (target 90 FPS on a 60 Hz display)
reported displayed `60.0 FPS`, generated `60.5 FPS`, and `232` skipped slots.
Those are lab-only canvas measurements, not external-game frame generation,
phone-GPU-offload, storage throughput, or latency evidence, and support no
general performance claim.

## 12. Repository layout

```text
android/          storage-engine (v1/v2, anchors, rekey, fault-injection tests), server host, TLS transport, JNI boundary, Compose app scaffold
windows/          translator, connection, adaptive transport control, bridge contract, cache, encryption (+ legacy module), dpapi, iscsi (loopback iSCSI target), service (+ legacy module), desktop
driver/           HyperDriveVmd Storport miniport source, ABI header, INF, WDK project, scripts, VM test plan
installer/        install/uninstall scripts + quarantine of foreign script
protocol/hdp/     HDP v1 codec, session engines, vectors; fuzz crate in protocol/hdp/fuzz
protocol/jvm-conformance/  Kotlin/JVM vector conformance harness
protocol/specification/    Protocol index and conformance notes
protocol/schemas/ Machine-readable header/message registry
protocol/test_vectors/     Shared golden frames
shared/secure-transport/   TLS 1.3 pinning, identity, pairing offers, exporter material
shared/hdp-io/             Bounded blocking frame reader/writer
shared/control-api/        Loopback control protocol and client
shared/windows-abi/        Versioned IOCTL/driver ABI types and validation
docs/             Architecture, security, driver design, format, status, tests, audit
scripts/          Environment check, test helper, vector generation, fuzz helper, virtual-phone wrapper
tools/virtual-phone/  Test-only host-side file-backed virtual phone simulator
tests/            Reserved for integration/fault-injection/benchmarks (none yet)
```

## 13. Phase status

The original phase table is retained as history; later-pass evidence and
remaining gaps are appended below it.

| Phase | Description | Status |
| --- | --- | --- |
| 1 | Architecture, repo, HDP v1 spec, codec tests | Implemented and tested |
| 2 | Session/auth/retry state machine, cross-language HDP tests | Session layer implemented/tested incl. bounded pinned dedup + `BlockWrite + BUSY` retry fixes (audit #2/#3), handshake `ERROR`/AUTH/PARTIAL hardening, and zeroizing non-`Copy` AUTH key types (`hdp` 72 tests); JVM vectors/fuzz smoke run earlier on Linux; independent AUTH review pending |
| 3 | Android block storage engine + app | v1/v2 hardened core (55 tests, incl. anchored create/open/rollback/forward-update, whole-store rekey, creation/rekey cleanup, ordered write/sync fault injection), adapter, server host, JNI boundary (9 tests: panic containment/lifecycle/lints/encrypted open/status, 38 exports), TLS transport/pairing (15 tests: unit 3 + loopback 12 covering bounded concurrency/dual-stack/monotonic/cancellation and paired-client re-pairing `HDXP`/`HDPX` prefix routing) implemented and loopback/host tested; unanchored format-v2 encrypted create/open/status wired to JNI/app for new stores with a Keystore-wrapped volume key (Kotlin/Java uncompiled here); legacy plaintext-v1 stores still open unencrypted with no migration; anchors/rekey not wired to JNI/app; user reports debug APK built in GitHub Codespaces and run on a physical phone (field log shows pairing + active HDP connection; raw Gradle log not supplied); device power-cut, Keystore, and JVM verification pending |
| 4 | Windows client, translator, service, desktop | Translator, connection, service runtime (Gaming Mode/bridge telemetry, loopback iSCSI target + backend, hardened control server), control API (`set_iscsi`), hardened v2 vault, driver bridge, redesigned desktop (seven sections incl. iSCSI Target, 11 unit tests), and binaries built/tested on Windows; user-reported field run shows real Windows iSCSI Initiator login/logout + SCSI I/O over ADB forwarding and reports GPT/NTFS + CS 1.6 (not reproduced here). SCM install, real driver bridge exchange, raw Disk Management/NTFS output, TRIM, reconnect, Wi-Fi/tethering, and reproduction remain pending. Later-pass 2026-12-30: desktop is eight sections/30 tests and launched on the VM with live ETW readings; the LocalSystem service bridge opened test-signed driver 0.3.1, configured 2,621,440 blocks read-write, and completed real SCSI I/O/UNMAP against the test-only simulator; SCM install/restart/ACLs passed on the VM, while raw iSCSI/field evidence, real phone, Driver Verifier, hard power-cut, disconnect/cancel/saturation, production signing, and benchmarks remain pending (`TEST_RESULTS.md` sections 10.25-10.27) |
| 5 | Adaptive transports and failover | Sans-I/O control core tested; single pinned TLS/TCP path in use; discovery/multi-bearer/failover integration pending |
| 6 | Windows driver in isolated VM | Later-pass 2026-12-30: 0.3.1 (VPD `0xB2`/LBPME/LBPRZ UNMAP fix) built cleanly with WDK `10.0.26100.0`, test-signed installer-only, loaded after clean reboot, and passed real GPT/NTFS persistence, ReTrim/UNMAP, post-trim I/O, chkdsk, and concurrent-copy hash checks on the disposable VM against the test-only simulator (`TEST_RESULTS.md` sections 10.26-10.27). Driver Verifier, hard power-cut, disconnect/cancel/saturation, uninstall/reinstall cleanup, and production signing remain open |
| 7 | Driver/user-mode integration | Later-pass 2026-12-30: service bridge opened real driver 0.3.1, configured 2,621,440 blocks read-write, streamed real SCSI I/O and UNMAP with `failed_requests=0`, and kept diagnostics active across clean reboot/reconnect (`TEST_RESULTS.md` sections 10.25-10.27). Host harness + earlier missing-device smoke remain historical; real hard-power-cut, disconnect/cancel/saturation, and benchmark coverage remain open |
| 8 | Cache, encryption, integrity, recovery | Cache core (7 tests), live encryption/migration core (20 tests: unit 4, encryption 12, migration 4; `KeyHierarchy`/`Vault`/HKDF isolated in `windows/encryption::legacy`), format-v2 storage with monotonic nonce/authenticated checkpoints/HMAC superblocks, optional external rollback-anchor APIs with `AnchorFile` reference, whole-store rekey, RAII creation/rekey cleanup and ordered write/sync fault injection (tested in storage core), DPAPI (2 tests), Windows vault integrated; vault/JNI/app wiring of anchors/rekey, hardware-rooted anchor, whole-file rollback without external state, and format migration remain open |
| 9 | Full applications and UX | Desktop redesigned (7 sections incl. iSCSI Target, palette, confirmations, zeroize, Gaming tab, 11 tests + launch smoke); Android UI/service source updated (uncompiled here) incl. read-only TRIM fix, worker-thread actions, sensitive clipboard, Gaming guidance, store-format/key-epoch rows, encrypted-v2 new-store flow with Keystore-wrapped volume key, legacy-plaintext/no-migration guidance; user reports Codespaces APK build + phone use in field run; device tests pending. Later-pass 2026-12-30: desktop is eight sections (adds Phone Resources and Game Optimizer/frame lab), 30 tests, launched on the disposable VM with live ETW readings and Start/Stop/tab-leave cleanup; real-phone/mounted-disk UI, external-game frame generation, and device tests remain pending (`TEST_RESULTS.md` sections 10.23-10.25) |
| 10 | Compatibility, performance, fault injection | Not started for benchmarks (Gaming Mode idle-CPU tradeoff, driver queue, and iSCSI path unmeasured; a 2026-12-19 user field run reports CS 1.6 on the iSCSI disk but supplies no storage benchmark) |

Later-pass note (2026-12-22): a test-only host-side virtual phone simulator
(`tools/virtual-phone` + `scripts/virtual-phone.ps1`) now supports local
host-side service pairing/connect/remote-I/O tests without an Android device
(8 tests; local loopback smokes in `TEST_RESULTS.md` section 10.21). It is
development/test tooling only, uses plain-file identity/volume-key custody (not
Keystore/DPAPI), and does not replace real-phone/APK, VM/SCSI, or benchmark
verification. Later-pass note (2026-12-22, VM): a same-VM loopback control-API
run against the installed `HyperDriveXService` established `ACTIVE`
pair/connect and FUA write + flush + readback plus UNMAP-to-zero remote
verification (`TEST_RESULTS.md` section 10.22); it is simulator/control-API
evidence only and does not replace real-phone/APK, desktop-UI/cross-machine
pairing, driver/SCSI/I/O, or benchmark verification. Later-pass note
(2026-12-30): the desktop app is now an eight-section UI with explicit
PC-side Phone Resources (copy/gzip/cache/browse/delete on a selected root,
no phone compute or protocol change) and Game Optimizer with the PC-local
experimental Frame Generation Lab (internal procedural canvas only, lab-side
rates, no external-game capture/injection); desktop 26 / workspace **398**
tests pass, and local UI smoke was limited to this host
(`TEST_RESULTS.md` section 10.23). Real-phone/APK/mounted-disk verification,
VM rerun, external-game frame generation, and benchmarks remain open.
Later-pass note (2026-12-30): the service-side ETW present-cadence FPS monitor
(explicitly started, DXGI/D3D9 only, bounded rolling aggregation, honest
`fps_monitor_unavailable`) and Gaming Mode's cooperative 1 ms sleep are
implemented; desktop 30 / workspace **415** tests pass, and local smoke
covered non-elevated ETW start failure (no leaked session) plus the
disconnected FPS card (`TEST_RESULTS.md` section 10.24). The elevated/
LocalSystem positive ETW path with a real presenting app/game, real-game FPS
comparison, ETW resource overhead, real-phone/APK/mounted-disk verification,
VM rerun, external-game frame generation, storage/transport benchmarks, and
all prior pending driver/signing/security-review items remain open.
Eighth later-pass note (2026-12-30, disposable VM): the LocalSystem ETW FPS
monitor positive path and VM desktop lifecycle were verified (four processes
with real presents, `malformed=0`, clean stop/no leak, no auto-start after
restart; `msedge.exe 32.17 FPS`, `dwm.exe 26.45 FPS`; `TEST_RESULTS.md` section
10.25). Real `HyperDriveVmd` 0.3.1 (test-signed only, WDK `10.0.26100.0`) built
cleanly, loaded as `oem14.inf` after a clean reboot, served a persistent 10 GiB
GPT/NTFS disk, and passed real ReTrim/UNMAP (100%; bridge `failed_requests=0`;
backend allocation `17968 -> 9777` blocks after reconnect), post-trim 4 MiB
write/flush/read hash check, `chkdsk E: /scan`, and 16-file `robocopy /MT:8`
hash check against the test-only simulator (`TEST_RESULTS.md` sections
10.26-10.27). Still open: Driver Verifier, hard power cut, mid-I/O disconnect/
timeout/cancel/saturation, driver uninstall/reinstall cleanup (old `oem12.inf`
remains staged), real phone/APK/Keystore, real Microsoft iSCSI Initiator raw
evidence, storage/transport benchmarks, production signing/attestation/HLK/
updates, GitHub-hosted CI, real-game FPS/overhead, and independent security
review.

## 14. Principal risks

1. **Kernel driver complexity and signing.** Storport VMiniport has subtle PnP,
   timeout, and memory-lifetime rules. (2026-12-30 later-pass: it now builds
   against the real WDK and passed clean-reboot GPT/NTFS/TRIM/I/O checks on a
   disposable test-signed VM, but Driver Verifier, hard power-cut, disconnect/
   cancel/saturation, uninstall cleanup, and production signing remain open.)
   Mitigation: smallest possible driver, VM-only development, no
   network in kernel, VM test matrix with Driver Verifier.
2. **Format-v2 rollback and crypto metadata.** Superblocks are now keyed,
   checkpoints encrypted/AAD-bound, and the nonce high-water persisted, closing
   the original nonce-reuse/tamper gaps. Optional anchored APIs with the
   `AnchorFile` reference and whole-store rekey now exist in the storage core
   (host-tested); however, whole-file rollback detection requires a hardware-
   rooted anchor kept outside the rollback domain (or replaying a leftover
   older-generation journal after a superblock rollback), `AnchorFile` is not
   such a root of trust, neither the vault nor Android wires anchors/rekey, and
   format migration is still absent. Mitigation: document the residual risk,
   keep the anchor outside the attacker's rollback domain (TPM/secure-element
   /remote monotonic state) before relying on it, wire and independently
   review before real data.
3. **Android USB cannot be mass storage without privileges.** Mitigation:
   explicit IP bearers, honest UI.
4. **Scoped storage and foreground-service restrictions.** Mitigation: app
   directory default, SAF optional, foreground service type verified on devices.
5. **NTFS and application consistency over a remote block device.** Mitigation:
   strict durability, flush ordering, timeout behavior, disconnect tests, no
   fabricated success.
6. **Performance over Wi-Fi/USB tethering with a single in-flight connection
   operation.** Mitigation: measurements before optimization, later
   pipelining/adaptive transport.
7. **Crypto and pairing mistakes.** Mitigation: TLS 1.3 with standard libraries,
   standard AEAD/KDF primitives, threat-model review, independent review.
8. **Anti-cheat/DRM/game compatibility.** Some software rejects remote or virtual
   disks; no spoofing or bypass.
9. **iSCSI target protocol coverage and local trust.** Although a user field
   run reports real Windows Initiator + Disk Management/NTFS/CS 1.6 working,
   that run is not reproduced here and raw Disk Management/NTFS output, TRIM
   (`unmaps=0`), reconnect, and performance are unverified; the target has no
   CHAP so any local process can use it while enabled. Mitigation: loopback-only
   bind, off by default, `iscsi_read_only` option, bounded input validation,
   explicit separation of user-reported vs locally verified evidence, and
   remaining field evidence collection before claiming full verification. The
   iSCSI path avoids the unsigned-driver/Secure Boot risk of the kernel path
   but does not replace it.
