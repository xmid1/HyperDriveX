# HyperDrive Desktop (Windows)

Status: **IMPLEMENTED on Windows; partially verified.** The Rust workspace
builds on Windows and all 367 workspace tests passed on the Windows host on
2026-12-20 (see `../docs/TEST_RESULTS.md`), including 72 `hdp` tests, 16
`secure-transport`, 20 `encryption`, 7 `control-api`, 5 connection runtime, 61
tests for the in-house loopback iSCSI target, 55 for `android/storage-engine`
(incl. format-v2 anchors/rekey/fault injection), 9 for `android/jni`, and 36
for the service. Later-pass note (2026-12-21): **375 tests pass** after the
paired-client re-pairing routing fix (`android/transport` 15) and restoring
the 6 pre-existing `windows/service/src/main.rs` tests omitted from the 367
summary; phone/VM pairing verification remains pending (`../docs/TEST_RESULTS.md`
section 10.20). Release binaries
`hyperdrive-service.exe` and `hyperdrive-desktop.exe` were built and
smoke-tested (the latest 2026-12-20 Android format-v2 JNI wiring rebuild passed
tests/release build with unchanged service/desktop binaries; the
console/iSCSI smokes were run on the earlier 2,840,576-byte build; later
rebuilds were not smoke-tested). The kernel driver package
and installer/SCM path remain unverified. The loopback iSCSI target is verified
locally only with in-house loopback initiators; in a user field run on
2026-12-19 (console-mode service, ADB forwarding to `127.0.0.1:41443`), the
supplied `service.log` + diagnostics show the real Windows iSCSI Initiator
logging in/out (one active 1 GiB session, 41,326 SCSI commands,
reads/writes/2 flushes, zero protocol errors), and the user reports Disk
Management/GPT/NTFS plus installing and launching Counter-Strike 1.6 from the
disk. Raw Disk Management/NTFS output, TRIM (`unmaps=0`), real field reconnect, SCM
install, Wi-Fi/tethering, and iSCSI benchmarks remain unverified and not
reproduced here — see below.

Later-pass note (2026-12-21): on the disposable Azure-hosted test VM with
test-only signing, the WDK-built `HyperDriveVmd` was installed and started as
`ROOT\HYPERDRIVEVMD\0000` (`Status: OK`, `Started`, `oem12.inf`;
`../docs/TEST_RESULTS.md` section 10.14), then
`installer\install-service.ps1 -DriverBridge` started `HyperDriveXService` as
LocalSystem and `service.log` records the bridge opening the real adapter and
completing `GET_VERSION` (ABI v1, driver 0.3.0, max 256 blocks, 64 in flight,
capabilities `0xF`; section 10.16). This is test-only, non-production signing;
steady-state pending/state IOCTL polling, restart/DPAPI persistence, SCSI disk
appearance/I/O, Driver Verifier, uninstall/reinstall, and production signing
remain unverified.

Further later-pass note (2026-12-21): the LocalSystem service's loopback
control API `status` returned `driver_bridge_active: true` (driver 0.3.0, ABI
1, max_inflight/queue_depth 64, no `last_error`), and after restarting
`HyperDriveXService` the DPAPI identity/fingerprint stayed unchanged with no
new identity line while the bridge reopened the driver (`../docs/TEST_RESULTS.md`
section 10.17). Effective ACLs showed fresh `control.token`/`identity.dpapi`
inherited `Users:(I)(RX)`; after the installer's post-start ACL step was rerun,
`icacls` confirmed `control.token` = Administrators/SYSTEM `(F)` + Users `(R)`
and `identity.dpapi` = Administrators/SYSTEM `(F)` only, both without inherited
ACEs (`vault.key.dpapi` absent, branch unverified; `../docs/TEST_RESULTS.md`
section 10.18). Steady-state phone-driven IOCTL/SCSI runtime, disk appearance/
I/O/flush/UNMAP, Driver Verifier, uninstall/reinstall, and production signing
remain unverified.

Further later-pass note (2026-12-21): the deployed `glow` desktop app exited
before opening a window on the VM with
`Error: OpenGL(PainterError("egui_glow requires opengl 2.0+. "))` because the
VM's Hyper-V/RDP display adapters expose only OpenGL 1.1. Locally
`windows/desktop` switched to `eframe`'s `wgpu` feature and restricts the
Windows backend to DirectX 12 (WARP fallback) after an unrestricted build
crashed in a local Intel Vulkan driver; the local release build (14,295,552
bytes, SHA-256
`B48EB22B9B5670CA0EB7F582D22039045126301C6FBC0A8E8798BE228E4E9721`) passes
fmt/clippy/11 desktop + 367 workspace tests and a normal launch/close smoke,
while VM rebuild/redeploy/launch remains pending (`../docs/TEST_RESULTS.md`
section 10.19).

Later-pass note (2026-12-30, disposable Windows 11 VM only): the last full
workspace run was **415 passed, 0 failed, 0 ignored** (desktop 30), including the
new Phone Resources and Game Optimizer sections; after the 0.3.1 driver fix,
targeted local tests passed (`cargo test -p hyperdrive-windows-abi --offline`
8/8; `cargo test -p hyperdrive-service --test runtime --offline` 12/12) and the
full workspace suite was not rerun. The server-built `wgpu`/DirectX 12 desktop
(`FD8AEE47...EE8F9C`) launched on the VM and displayed live LocalSystem ETW FPS
readings (`msedge.exe 32.17 FPS`, `dwm.exe 26.45 FPS`) with verified
Start/Stop/tab-leave cleanup (`running=False`, `etw=ABSENT`); the service's
explicit user-started `HyperDriveXFpsMonitor` session captured positive presents
for `msedge.exe`, `dwm.exe`, `hyperdrive-desktop.exe`, and `WindowsTerminal.exe`
with `malformed=0`, stopped cleanly with no leaked session, and did not
auto-start after service restart (`../docs/TEST_RESULTS.md` section 10.25). On
the same VM, test-signed `HyperDriveVmd` **0.3.1** (WDK `10.0.26100.0`; commit
`10749dd` added SCSI VPD page `0xB2` and `READ CAPACITY(16)` LBPME/LBPRZ after
0.3.0 failed TRIM with `StorageWMI 43022`) loaded after a clean reboot via
`oem14.inf` as `ROOT\HYPERDRIVEVMD\0000`; the LocalSystem service opened the
driver, configured 2,621,440 blocks read-write, and served a persistent 10 GiB
GPT disk (`HDX-a248446ec0a5`) with NTFS `E:` (`HDXTest`) against the **test-only**
`hyperdrive-virtual-phone` simulator (plain-file custody, not a real phone or
Android Keystore). An existing 8 MiB file hash survived the clean reboot/driver
replacement; `Optimize-Volume -ReTrim` completed 100% (bridge
`failed_requests=0`, backend allocation `17968 -> 9777` blocks after simulator
restart/reconnect), post-trim 4 MiB write/flush/read matched SHA-256, `chkdsk
E: /scan` was clean, and a 16-file `robocopy /MT:8` copy matched all hashes
(`../docs/TEST_RESULTS.md` sections 10.26-10.27; those timings are not
benchmarks). Still pending/unverified: full `install.ps1` elevated
end-to-end, uninstall/reinstall cleanup (old `oem12.inf` remains staged),
Driver Verifier, hard power-cut durability (clean reboot only), mid-I/O
disconnect/cancel/saturation, production signing/attestation/HLK, broader
Windows builds, real phone/APK/Keystore/JNI, real Microsoft iSCSI Initiator raw
evidence/benchmarks, any storage/transport benchmark, GitHub-hosted CI runs,
real-game FPS/CPU/memory measurements, and independent security review.

## Crates and binaries

- `translator/` (`hyperdrive-translator`): sans-I/O HDP client/translator.
  Bootstraps geometry, validates Windows operations against negotiated policy,
  splits I/O at the negotiated limit, preserves FUA, orders flushes, reassembles
  reads, maps errors, handles transport loss/reset. Tested against a mock HDP
  server (8 tests).
- `connection/` (`hyperdrive-windows-connection`): blocking TCP + pinned TLS 1.3
  connection runtime with exporter-bound HDP AUTH driving the translator.
  Single in-flight operation (no pipelining); heartbeats are maintained by
  `maintain()` and a suspended session is lazily reconnected with pinned TLS +
  `SESSION_RESET` + bootstrap, preserving the HDP session. In-flight failures
  are returned honestly without hidden resubmission; rejected resets are
  terminal. 5 loopback tests.
- `transport/` (`hyperdrive-transport`): sans-I/O adaptive bearer scoring,
  hysteresis, chunk sizing, and migration/failover state machine. Not wired to
  the service; no discovery or multi-bearer I/O (11 tests).
- `bridge/` (`hyperdrive-bridge`): platform-neutral version 1 bridge contract
  with request/result validation, in-flight limits, job transitions, and
  bridge-to-translator mapping. The live kernel bridge in `windows/service`
  uses `driver_bridge.rs` + `shared/windows-abi`, not this crate (19 tests).
- `cache/` (`hyperdrive-cache`): read cache and write-back cache. Write
  insertion rejects wrapping LBA ranges, evicts only `durable == true` entries,
  returns `CacheError::WriteBackFull` when capacity is full of unflushed writes,
  and invalidates overlapping cached reads on every write (7 tests).
- `encryption/` (`hyperdrive-encryption`): AES-256-GCM block engine with AAD
  binding (disk UUID, LBA, block length, key epoch, format version),
  domain-separated nonce derivation, journal nonce domain separation, Argon2id
  password key derivation, key verifier (constant-time), and a toggle/rotation
  migration controller. Legacy in-memory `KeyHierarchy`/`Vault`/HKDF helpers
  moved to `windows/encryption/src/legacy.rs` and are exported only through
  `hyperdrive_encryption::legacy::{KeyHierarchy, KeyHierarchyError, Vault}`
  (no top-level re-export); `EncryptionEngine` and live format-v2 helpers
  remain at the crate root. The legacy helpers derive epoch keys with RFC 5869
  HKDF-SHA256 (fixed salt `HDX-DATA-KEY-SALT-V1`, info
  `HDX-DATA-KEY-V1 || epoch_le`) and implement `ZeroizeOnDrop`; this changes
  helper-derived epoch keys versus earlier SHA-256 builds, and they are
  in-memory/legacy with no persisted derivation compatibility to preserve.
  (20 tests: unit 4 in the legacy module + 12 encryption + 4 migration.)
- `dpapi/` (`hyperdrive-dpapi`): Windows current-user DPAPI `protect`/
  `unprotect` wrapper. 2 tests (Windows only).
- `iscsi/` (`hyperdrive-iscsi`): zero-dependency, `forbid(unsafe_code)`
  in-house iSCSI target (RFC 7143 subset) exposing a `BlockBackend` to Windows'
  built-in iSCSI Initiator over loopback TCP without any kernel driver,
  test-signing, or Secure Boot change. Covers PDU framing + CRC32C
  header/data digests, Login Phase (Normal/Discovery, `AuthMethod=None`,
  operational key negotiation, class-2 errors), 128-wide CmdSN window, Full
  Feature Phase dispatch, immediate-data + R2T/Data-Out writes with deferred
  SCSI commands, Text/SendTargets, NOP, TMF subset, Logout, Reject handling,
  and the SCSI command set Windows uses (INQUIRY + VPD, REQUEST SENSE, REPORT
  LUNS, READ CAPACITY 10/16, MODE SENSE/SELECT, READ/WRITE 6/10/16 with FUA,
  SYNCHRONIZE CACHE, UNMAP, WRITE SAME, VERIFY, unit attentions) plus metrics.
  61 tests (45 unit + 16 loopback); see `../docs/ISCSI_TARGET.md`.
- `service/` (`hyperdrive-service`): see below.
- `desktop/` (`hyperdrive-desktop`): `eframe`/`egui` 0.38 desktop UI (`wgpu`
  renderer, DirectX 12 on Windows; replaced `glow` after the VM's RDP/Hyper-V
  OpenGL 1.1 adapters failed `egui_glow`'s OpenGL 2.0+ requirement) with an
  eight-section sidebar: Dashboard, Pair & Connect, Remote Disk, Encrypted
  Vault, Phone Resources, Game Optimizer, **iSCSI Target**, and Logs (originally
  seven before Phone Resources and Game Optimizer were added on 2026-12-30). A
  worker thread owns the blocking `ControlClient`; the UI supports auto
  refresh, base64 block read/write, hex previews, masked secrets, confirmation
  dialogs, copyable diagnostics, and an iSCSI status/toggle/metrics tab with
  copyable elevated `iscsicli` attach commands. 30 unit tests (last full
  workspace run 415 passed); local launch smoke-tested with the wgpu/DX12 build
  (window `HyperDrive X`, responsive, clean close) and, on 2026-12-30, the
  server-built desktop launched on the disposable VM with live ETW FPS readings
  and Start/Stop/tab-leave cleanup (`../docs/TEST_RESULTS.md` section 10.25);
  no automated UI integration tests.

## `hyperdrive-service`

Binary: `target\release\hyperdrive-service.exe` (`windows/service/src/main.rs`).
It runs as the `HyperDriveXService` Windows service via `windows-service 0.8`
(SCM dispatcher) or in the foreground with `--console`.

CLI flags:

```text
--console             Run in the foreground instead of as a Windows service
--data-dir <PATH>     Override the data directory (default: %ProgramData%\HyperDriveX)
--bind-addr <ADDR>    Override the loopback control API address
--driver-bridge       Enable the optional kernel driver IOCTL bridge loop
--iscsi               Enable the loopback iSCSI target for this run
--iscsi-bind <ADDR>   Override the loopback iSCSI listen address (default 127.0.0.1:3260)
--run-seconds <N>     Diagnostic: stop automatically after N seconds
--version             Print version
--help                Print this help
```

`--iscsi` and `--iscsi-bind` are in-memory overrides for the current run only;
they never rewrite `config.json`. Persisting the target state uses the control
API `set_iscsi` command (or editing `config.json`).

Data directory contents:

- `config.json`: `bind_addr` (loopback only), `vault_name`,
  `client_device_name`, `client_name`, `driver_bridge` (default `false`),
  `gaming_mode` (default `false`), and the iSCSI fields `iscsi_enabled`
  (default `false`), `iscsi_bind_addr` (default `"127.0.0.1:3260"`),
  `iscsi_target_name` (default `"iqn.2026-01.local.hyperdrive:disk0"`), and
  `iscsi_read_only` (default `false`).
- `identity.dpapi`: service device identity bundle protected with current-user
  DPAPI. When hosted as `HyperDriveXService` under LocalSystem, DPAPI is bound
  to the service account/profile; a LocalSystem start created a new identity on
  the test VM, while unprotect/identity persistence across restart remains
  unverified (`../docs/TEST_RESULTS.md` section 10.16). Later-pass note
  (2026-12-21): a service restart on the VM unprotected the same
  identity/fingerprint without a new identity line, and `service-error.log`
  stayed absent, while ACL capture showed inherited `Users:(I)(RX)`; the
  installer now re-applies explicit post-start ACLs after startup, and a VM
  rerun confirmed `identity.dpapi` = Administrators/SYSTEM `(F)` only, no
  inherited ACEs (section 10.18).
- `control.token`: 64 hex characters; compared in constant time by the control
  server. Later-pass note (2026-12-21): on the VM it inherited
  `Users:(I)(RX)` because the service creates it on first start; the installer
  now re-applies explicit ACLs after startup, and a VM rerun confirmed
  `control.token` = Administrators/SYSTEM `(F)` + Users `(R)` with no
  inherited ACEs (`../docs/TEST_RESULTS.md` section 10.18).
- `paired_servers.json`: paired phone records (fingerprints, endpoints, names,
  timestamps).
- `vault/`: `vault.hdx` (format-v2 encrypted store), `vault.meta.json`, and
  optional `vault.key.dpapi` for DPAPI-mode vaults.
- `service.log`: local service log.
- `service-error.log`: appended by the service host on startup/runtime failure
  (or `%TEMP%\HyperDriveX-service-error.log` fallback) when no `service.log`
  could be opened; also attempted as Application Event Log event ID `1001`,
  source `HyperDriveXService`.

Control API (`shared/control-api`): newline-delimited JSON over loopback TCP
after an `AuthRequest` token handshake. Requests use the envelope
`{"id":<n>,"command":{...}}` where the inner object is the internally tagged
`ControlCommand`; for example `{"id":1,"command":{"command":"status"}}` and
`{"id":2,"command":{"command":"set_iscsi","enabled":true}}`. Command snippets
below are the inner payload. Commands: `ping`, `status`, `logs`,
`pair`, `list_paired`, `forget_paired`, `connect`, `disconnect`, `remote_read`,
`remote_write`, `remote_flush`, `remote_unmap`, `vault_create`, `vault_unlock`,
`vault_lock`, `vault_status`, `vault_read`, `vault_write`, `vault_flush`,
`vault_trim`, `set_gaming_mode`, and `set_iscsi`
(`{"command":"set_iscsi","enabled":true}` → `IscsiToggleResult { enabled }`).
`StatusReport` carries bridge/Gaming Mode fields plus `iscsi: IscsiStatus`
(`enabled`, `running`, `bind_addr`, `listen_addr`, `target_name`, `read_only`,
`metrics: IscsiMetrics`, `error`); new fields are `#[serde(default)]`. Secrets
and block data are redacted from `Debug`. The server rejects non-loopback bind
addresses itself, caps concurrent connections/threads (default 16; saturated
clients receive a busy `AuthResponse` and close), and rate-limits invalid
tokens per peer/global (defaults 5 per peer and 32 global per 60 s, 64 tracked
peers); valid tokens always pass, and no per-user authorization exists yet.

Vault: single local format-v2 encrypted store; key from Argon2id password or a
random 32-byte key wrapped with current-user DPAPI. Limits: 1 TiB max, 1024
blocks per control I/O, default journal 4 MiB, default checkpoint slot 1 MiB.
The storage core also exposes optional external rollback-anchor APIs
(`RollbackAnchor`/reference `AnchorFile`) and whole-store rekey, but the vault
does not wire them yet; whole-file rollback without a trusted external anchor
remains a residual limitation.

Driver bridge (`driver_bridge.rs` + `driver_ioctl.rs`): enabled with
`--driver-bridge` or `config.json` `"driver_bridge": true`. In `--console` mode
the flag overrides config for that run. The bridge opens the root-enumerated
adapter `ROOT\HYPERDRIVEVMD` via `\\?\GLOBALROOT` + `SPDRP_PHYSICAL_DEVICE_OBJECT_NAME`
and sends `IOCTL_MINIPORT_PROCESS_SERVICE_IRP` (`0x0004D038`) envelopes from
`shared/windows-abi`: `GET_VERSION`, `GET_PENDING_REQUEST`, `COMPLETE_REQUEST`,
`QUERY_DEVICE_STATE`, `CONFIGURE_DEVICE`. Pure conversion/lifecycle logic is
covered by tests; the real IOCTL loop was initially smoke-tested only against
a missing device (logs error 2 and retries). Later-pass VM status
(2026-12-21): `HyperDriveXService` running as LocalSystem opened
`ROOT\HYPERDRIVEVMD` and logged `GET_VERSION` (ABI v1, driver 0.3.0, max 256
blocks, 64 in flight, capabilities `0xF`), so the bridge has now talked to a
real `HyperDriveVmd` device. Steady-state `GET_PENDING_REQUEST`/
`QUERY_DEVICE_STATE` polling, `CONFIGURE_DEVICE`, completions, SCSI disk
appearance, and I/O remain unverified (`../docs/TEST_RESULTS.md` section
10.16). Further later-pass note (2026-12-21): control-API `status` returned
`driver_bridge_active: true` (driver 0.3.0, ABI 1, max_inflight/queue_depth
64) and a service restart kept the same DPAPI identity/fingerprint while
reopening the driver (`../docs/TEST_RESULTS.md` section 10.17); the installer's
post-start ACL step was then VM-verified (`control.token` = Administrators/
SYSTEM `(F)` + Users `(R)`; `identity.dpapi` = Administrators/SYSTEM `(F)`
only, no inherited ACEs; `vault.key.dpapi` absent, branch unverified; section
10.18). Active phone-driven polling, `CONFIGURE_DEVICE`, disk appearance, and
I/O remain unverified. Later-pass 2026-12-30 (disposable VM, test-signed 0.3.1,
**test-only** virtual-phone simulator backend): the LocalSystem bridge opened
driver 0.3.1, configured 2,621,440 blocks read-write, completed real SCSI
I/O/UNMAP (`failed_requests=0`), and served a persistent 10 GiB GPT/NTFS disk
through TRIM, post-trim I/O, `chkdsk`, and concurrent-copy hash checks
(`../docs/TEST_RESULTS.md` sections 10.26-10.27). Real-phone-driven
`CONFIGURE_DEVICE`, Driver Verifier, hard power-cut, mid-I/O
disconnect/cancel/saturation, uninstall/reinstall cleanup, and hostile/error
paths remain unverified.

Loopback iSCSI target (`windows/iscsi` + `windows/service/src/iscsi.rs`): when
`iscsi_enabled` is true the runtime starts the target at boot (best-effort: a
bind/start failure is recorded in `iscsi.error` and does not fail startup).
`Runtime::set_iscsi(enabled)` starts/stops the listener, persists
`iscsi_enabled` (shutting the listener down if persistence fails), retries
after failure, and is idempotent; `shutdown_iscsi()` stops it during service
shutdown. Config validation requires a loopback `iscsi_bind_addr` that does not
collide with a nonzero control port and an ASCII `iqn.` target name of 5–223
characters. `ServiceIscsiBackend` implements the target's `BlockBackend` over
the shared active HDP connection: every operation holds the connection mutex,
geometry is the phone's negotiated geometry with `read_only` forced by
`iscsi_read_only`, and remote I/O is split at
`min(1024 blocks, phone max_request_blocks, 4 MiB / block_size)`. A multi-chunk
write that fails part-way can leave earlier chunks persisted. With no active
session, media commands return NOT READY `02/04/02`; reconnect queues a
medium-changed unit attention `06/28/00`. The target is loopback-only and
unauthenticated (`AuthMethod=None`, no CHAP): any local process can log in
while it is enabled. Locally it has only been exercised by in-house loopback
harnesses. The 2026-12-19 user field run (`service.log` + diagnostics) shows
the real Windows iSCSI Initiator logging in/out, an active 1 GiB session,
`scsi_commands=41326`, reads/writes/2 flushes, zero rejected logins, and zero
protocol errors over ADB forwarding, and the user reports
Disk Management/GPT/NTFS + Counter-Strike 1.6 running from the disk. Raw Disk
Management/NTFS output, TRIM (`unmaps=0`), reconnect, SCM install, and any
iSCSI performance numbers remain unverified. Note: `allocated_blocks` in
connection diagnostics is the connect-time bootstrap snapshot, not live
allocation (the field run showed 0 after ~1.46 GB written). See
`../docs/ISCSI_TARGET.md`.

Legacy API: `Service` moved to `windows/service/src/legacy.rs` and is exported
only as `hyperdrive_service::legacy::Service`; it still combines the cache core
with the legacy in-memory `hyperdrive_encryption::legacy::Vault` and is kept
for API/test compatibility (`tests/service.rs` imports the legacy paths; live
runtime/vault/control-server modules are unchanged).

## Verified on this host

- `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D
  warnings`, `cargo test --workspace`: PASS (367 tests, including 72 `hdp`, 16
  `secure-transport`, 20 `encryption`, 7 `control-api`, 5 connection, 61
  `hyperdrive-iscsi`, 55 `hyperdrive-storage` incl. 13 unit + 4 service + 38
  store tests, 9 `android/jni`, 36 service, 11 desktop; legacy helpers isolated
  in `hyperdrive_encryption::legacy` and `hyperdrive_service::legacy` with
  counts unchanged). Later-pass note (2026-12-21): `cargo test --workspace`
  now passes **375 tests** (`android/transport` 15: unit 3 + loopback 12;
  `windows/service` 42 including 6 pre-existing `src/main.rs` SCM-argument
  tests omitted above); targeted fmt/clippy passed on the routing fix, no
  release rebuild or VM rerun yet. Later-pass note (2026-12-30): the last full
  `cargo test --workspace` run was **415 passed, 0 failed, 0 ignored** (desktop
  30); after the 0.3.1 VPD/version change, targeted tests passed
  (`cargo test -p hyperdrive-windows-abi --offline` 8/8;
  `cargo test -p hyperdrive-service --test runtime --offline` 12/12) and the
  full workspace suite was not rerun after that change. The server-built
  service/desktop (`7DF4E10D...FBE09` / `FD8AEE47...EE8F9C`) were exercised on
  the disposable VM (`../docs/TEST_RESULTS.md` sections 10.25-10.27).
- Release build of service and desktop (2026-12-20 Android format-v2 JNI
  wiring pass): PASS (`hyperdrive-service.exe`
  2,899,968 bytes, SHA-256
  `9E880B82930BE22358E6A4E04BEA1A1FC91B05817964DF0556774B02593D5666`;
  `hyperdrive-desktop.exe` 7,499,776 bytes, SHA-256
  `171BCF4F2695C09A20A0E7C91029538BEF3AD07B12BC4A97C0F0D1B53329B130`; local host
  JNI cdylib `target/release/hyperdrive_android.dll` 2,217,984 bytes, SHA-256
  `BBBD92770123321452AE3E03657D2B9522F051FF5EAEE6F4D5149D2CC08D27B3`, not an
  Android NDK `.so`). The
  console/iSCSI smoke rows below were run on the earlier 2,840,576-byte
  service build; the HDP-hardening, secret-hygiene/HKDF, heartbeat/reconnect,
  control-server hardening, Android transport/JNI, format-v2
  anchor/rekey/legacy-isolation, and Android format-v2 JNI wiring rebuilds
  passed fmt/clippy/tests/release build
  and their smokes were not repeated.
- Service integration tests (`tests/runtime.rs`, 11 tests): transport-loss
  suspension and lazy `SESSION_RESET` reconnect preserving the session ID
  (including the driver-packet path), plus non-loopback bind rejection,
  two-connection saturation/busy rejection/permit release, and invalid-token
  limit/window recovery with valid-token acceptance.
- Service `--version`, `--help`, foreground `--console` smoke (ready banner,
  files created, clean stop), iSCSI console smoke (`--iscsi --iscsi-bind
  127.0.0.1:0`: listening banner printed, listener start/stop logged, exit 0,
  `iscsi_enabled` left `false` in `config.json`), default disabled smoke,
  `--driver-bridge` smoke (missing driver logged, retry loop stops cleanly),
  desktop window launch/close smoke.
- Service integration tests (`tests/iscsi.rs`): control API toggle persistence
  and listener lifecycle, failed-start reporting and retry, end-to-end SCSI I/O
  over a loopback HDP phone harness, disconnected/reconnected medium states,
  and read-only export.
- Installer PowerShell scripts parse cleanly and fail with a clear message when
  run without elevation; they were not executed elevated.

## Not verified

- Reproduction here of the user-reported 2026-12-19 field run, and raw
  `iscsicli`/Disk Management/`Get-Disk`/`Get-Volume`/NTFS output, TRIM/UNMAP
  (`unmaps=0`), read-only export, real field disconnect/reconnect (local
  loopback proxy/transport tests cover lazy reconnect only), Wi-Fi/USB tethering,
  copy/`diskspd` timing, and any storage benchmark. The supplied
  `service.log` + diagnostics show real Windows iSCSI Initiator login/logout,
  one active 1 GiB session, 41,326 SCSI commands, 27,721 reads, 13,222 writes,
  2 flushes, zero rejected logins, and zero protocol errors over ADB forwarding
  (`127.0.0.1:41443`); the user reports Counter-Strike 1.6 installed and
  launched from the disk at "106+ FPS" (not a storage benchmark). The field
  run used console mode, no vault, no Gaming Mode, and no driver bridge.
- Installing/starting the service through the Windows Service Control Manager
  as `LocalSystem` (requires an elevated host). (2026-12-21 later pass:
  `installer\install-service.ps1 -DriverBridge` started it as LocalSystem on
  the disposable VM and `service.log` shows the driver bridge open/GET_VERSION;
  full `install.ps1` elevated end-to-end, restart/DPAPI persistence, actual
  ACL capture, and steady-state SCSI/IOCTL runtime remain unverified;
  `../docs/TEST_RESULTS.md` section 10.16.) Further later-pass update
  (2026-12-21): control API `status` and restart/DPAPI persistence succeeded
  on the VM (`status` showed bridge active/driver 0.3.0/ABI 1/limits 64;
  restart kept the same identity/fingerprint and reopened the driver), and
  ACLs were captured (`control.token`/`identity.dpapi` inherited
  `Users:(I)(RX)`); the installer's post-start ACL tightening was then verified
  on the VM (`control.token` = Administrators/SYSTEM `(F)` + Users `(R)` and
  `identity.dpapi` = Administrators/SYSTEM `(F)` only, no inherited ACEs;
  `vault.key.dpapi` absent, branch unverified), while full `install.ps1`
  elevated end-to-end, desktop deployment, uninstall, and phone-driven SCSI/I/O
  remain unverified (`../docs/TEST_RESULTS.md` sections 10.17-10.18).
  Later-pass 2026-12-30: the bridge configured 2,621,440 blocks read-write and
  completed real SCSI I/O/UNMAP with `failed_requests=0` on the disposable VM,
  but full `install.ps1`, uninstall/reinstall cleanup, Driver Verifier, hard
  power-cut, and real-phone `CONFIGURE_DEVICE` remain unverified
  (`../docs/TEST_RESULTS.md` sections 10.26-10.27).
- Installer scripts end-to-end (service install, ACLs, config patch, shortcuts,
  uninstall). (2026-12-21 later pass: `driver\install-driver.ps1` and
  `installer\install-service.ps1 -DriverBridge` ran elevated on the VM,
  including the verified post-start secret ACL step; desktop deployment, full
  `install.ps1`, and uninstall remain unverified.) Later-pass 2026-12-30:
  child scripts ran again on the VM, but full `install.ps1` elevated
  end-to-end, uninstall/reinstall cleanup (old `oem12.inf` remains staged),
  and production signing remain unverified.
- Reproduction of a real control-API/phone session here (loopback tests exist;
  the field log shows control API + pairing + HDP connection working, with two
  control-token rejections before the desktop connected). Later-pass 2026-12-30:
  same-VM pairing/connection/remote I/O was exercised with the **test-only**
  plain-file virtual-phone simulator (not a real phone/APK/Keystore), including
  as backend for the driver GPT/NTFS/TRIM tests (`../docs/TEST_RESULTS.md`
  sections 10.21-10.27).
- `HyperDriveVmd` driver compile/link (needs real WDK), signing, install, and
  any SCSI/IOCTL traffic. (2026-12-21 later pass: WDK build, test-only signing,
  install/start as `ROOT\HYPERDRIVEVMD\0000`, and the service bridge's
  open/`GET_VERSION` succeeded on the disposable VM; SCSI traffic,
  `CONFIGURE_DEVICE`, disk appearance, and I/O remain unverified;
  `../docs/TEST_RESULTS.md` sections 10.14 and 10.16.) Later-pass 2026-12-30:
  WDK `10.0.26100.0` Release|x64 test-signed **0.3.1** loaded via `oem14.inf`
  after a clean reboot and served a persistent 10 GiB GPT/NTFS disk; TRIM/UNMAP,
  post-trim I/O, `chkdsk`, and concurrent-copy hash checks passed against the
  test-only simulator (`../docs/TEST_RESULTS.md` sections 10.26-10.27).
  Driver Verifier, hard power-cut, mid-I/O disconnect/cancel/saturation,
  uninstall/reinstall cleanup, production signing/attestation/HLK, and broader
  Windows builds remain unverified.
- Any NTFS format, mount, or real disk I/O through the `HyperDriveVmd` disk
  path (the iSCSI path is user-reported in the field run above). Later-pass
  2026-12-30: NTFS `E:` (`HDXTest`) was formatted/mounted and exercised on the
  disposable VM through test-signed 0.3.1 with the test-only simulator,
  including persistence across clean reboot/driver replacement, TRIM,
  post-trim I/O, `chkdsk`, and concurrent-copy hashes
  (`../docs/TEST_RESULTS.md` sections 10.26-10.27); real-phone NTFS, hard
  power-cut, and Driver Verifier remain unverified.

See [../docs/ISCSI_TARGET.md](../docs/ISCSI_TARGET.md),
[../docs/DRIVER_DESIGN.md](../docs/DRIVER_DESIGN.md),
[../docs/INSTALLATION_GUIDE.md](../docs/INSTALLATION_GUIDE.md), and
[../docs/ARCHITECTURE.md](../docs/ARCHITECTURE.md).
