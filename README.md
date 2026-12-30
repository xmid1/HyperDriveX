# HyperDrive X

Cross-platform virtual block storage: an Android phone as the storage authority,
a Windows computer as the virtual disk host.

> **Status (2026-12-20): all layers implemented and locally tested on
> Windows; a user field run reports the loopback iSCSI disk working on real
> Windows (not reproduced here), while the kernel driver path and the
> remaining field evidence stay unverified.**
> The repository contains:
>
> - the HDP v1 protocol specification, Rust codec, sans-I/O session engines,
>   golden vectors, Kotlin/JVM conformance harness, and fuzz targets;
> - a journaled sparse block store with **plaintext format v1** and
>   **AES-256-GCM encrypted format v2** (data blocks, journal payloads, and
>   encrypted checkpoints, plus HMAC-SHA256-authenticated superblocks with a
>   persisted monotonic nonce allocator), HDP adapter, Rust server host, JNI
>   boundary, Android TLS transport/pairing runtime, and a Compose Android app
>   scaffold (user reports the latest APK built in GitHub Codespaces and ran on
>   a physical phone; not compiled or run on a device on this host, and raw
>   build logs were not supplied);
> - a production-style Windows service crate (`windows/service`) with a real
>   `hyperdrive-service.exe` binary: SCM host + `--console` mode, current-user
>   DPAPI-protected identity, paired-server registry, pinned TLS 1.3 HDP
>   connection with heartbeat maintenance and lazy `SESSION_RESET` reconnect,
>   authenticated loopback control API (server-side loopback bind check,
>   bounded concurrent connections, invalid-token rate limits), encrypted
>   format-v2 local
>   vault (Argon2id password or DPAPI-wrapped random key), an optional
>   driver-bridge loop with live diagnostics, a persisted **Gaming Mode**
>   setting (a low-latency driver-bridge polling hint that requests a 1 ms
>   cooperative idle sleep instead of 5 ms; no busy CPU core), a service-side
>   **ETW present-cadence FPS monitor** (explicitly started from Game
>   Optimizer; no FPS claims for Gaming Mode), and an optional **loopback
>   iSCSI target** (`windows/iscsi` +
>   service backend) that exports the paired phone's disk to the in-box Windows
>   iSCSI Initiator without installing a kernel driver or test-signing;
> - a redesigned Windows desktop app (`windows/desktop`, `eframe`/`egui` 0.38
>   with the `wgpu` renderer, DirectX 12 on Windows, replacing the original
>   `glow` backend) with an eight-section sidebar (Dashboard, Pair & Connect,
>   Remote Disk, Encrypted Vault, Phone Resources, Game Optimizer, iSCSI
>   Target, Logs), explicit PC-side phone-cache/file tasks, an experimental
>   PC-local frame-interpolation lab, light/dark palette, confirmation dialogs
>   for destructive actions, and zeroized secrets;
> - the versioned Windows IOCTL ABI (`shared/windows-abi`,
>   `driver/interfaces/hyperdrive_ioctl.h`), the **0.3.1 multi-queue** (64-slot
>   FIFO) Storport virtual miniport C source (`driver/virtual_disk`), including
>   SCSI VPD page `0xB2` / `READ CAPACITY(16)` LBPME+LBPRZ UNMAP advertising,
>   INF/project files, build/install/uninstall/test-signing scripts, and a
>   disposable-VM test plan;
> - PowerShell installers (`install.ps1` + `installer/*.ps1`) for the service,
>   desktop app, and optional driver package.
>
> **What is not verified here:** the kernel driver has never been compiled or
> linked against a real WDK/`storport.lib`, signed, installed, or VM-tested; the
> service/driver bridge has never talked to a real `HyperDriveVmd` device; the
> service has not been installed into the SCM or started as LocalSystem; the
> installer scripts have only been syntax-checked and non-admin-guard-tested;
> no Android device/emulator or network session was available on this host. The
> GitHub Actions workflow (`.github/workflows/ci.yml`, added 2026-12-20) has
> **not run on GitHub-hosted runners yet** (no workflow run/artifact; local
> actionlint/YAML/vector-drift checks and a local standalone JVM-conformance
> run only), and the Android app's Kotlin/Compose code remains uncompiled here.
> For
> the iSCSI path, a user-reported field run on 2026-12-19 (console-mode
> service, ADB forwarding to `127.0.0.1:41443`) supplied `service.log` and
> diagnostics showing the real Microsoft iSCSI Initiator logging in/out
> (`logins=3`, `logouts=2`, one active session), 41,326 SCSI commands, reads,
> writes, 2 flushes, and zero protocol errors; the user reports Disk
> Management/GPT/NTFS, installing Counter-Strike 1.6 on the disk, and running
> it at "106+ FPS". Raw Disk Management/NTFS/`iscsicli` output, TRIM/UNMAP
> (`unmaps=0`), read-only export, disconnect/reconnect, Wi-Fi/USB tethering,
> SCM installation, and any storage benchmark remain unverified (the FPS
> figure is not a storage benchmark). See
> [docs/ISCSI_TARGET.md](docs/ISCSI_TARGET.md),
> [docs/KNOWN_LIMITATIONS.md](docs/KNOWN_LIMITATIONS.md),
> [docs/BUILD_STATUS.md](docs/BUILD_STATUS.md), and
> [docs/TEST_RESULTS.md](docs/TEST_RESULTS.md).
>
> **Later-pass status (2026-12-21):** on a disposable Azure-hosted Windows 11
> test VM with test-only driver signing, the WDK-built `HyperDriveVmd` was
> test-signed, installed, and started as `ROOT\HYPERDRIVEVMD\0000`; after
> `b9d8b84`, `installer\install-service.ps1 -DriverBridge` started
> `HyperDriveXService` as LocalSystem, and `service.log` shows the bridge
> opening the real driver with `GET_VERSION` (ABI v1, driver 0.3.0, max 256
> blocks, 64 in flight, capabilities `0xF`). This is non-production test-only
> evidence; control-API `status` and restart/DPAPI persistence then succeeded
> on the VM (identical identity/fingerprint, bridge reopened the driver), while
> effective ACLs showed inherited `Users:(I)(RX)` on `control.token` and
> `identity.dpapi`; the installer's post-start ACL tightening then verified on
> the VM (`control.token`: Administrators/SYSTEM `F` + Users `R`;
> `identity.dpapi`: Administrators/SYSTEM `F` only, no inherited ACEs;
> `vault.key.dpapi` absent so that branch remains unverified). Steady-state
> pending/state polling, phone pairing/`CONFIGURE_DEVICE`, SCSI/disk appearance,
> I/O/flush/UNMAP, Driver Verifier, uninstall/reinstall, and benchmarks remain
> unverified (`docs/TEST_RESULTS.md` sections 10.14-10.18).
>
> A later VM run (2026-12-21) confirmed the deployed `glow` desktop binary
> exited on the VM with `Error: OpenGL(PainterError("egui_glow requires opengl
> 2.0+. "))` because the RDP/Hyper-V display adapters expose only OpenGL 1.1;
> the desktop crate was switched to `eframe`'s `wgpu` feature restricted to
> DirectX 12 (WARP fallback) on Windows and the local build (14,295,552 bytes,
> SHA-256 `B48EB22B9B5670CA0EB7F582D22039045126301C6FBC0A8E8798BE228E4E9721`)
> passes check/fmt/clippy/11 desktop + 367 workspace tests and a local normal
> window launch/close smoke, but the rebuilt binary has not yet been
> redeployed/launched on the VM (`docs/TEST_RESULTS.md` section 10.19). VM
> desktop launch, post-rerun `status` identity capture, the `vault.key.dpapi`
> ACL branch, phone pairing/`CONFIGURE_DEVICE`, SCSI/I/O/flush/UNMAP, Driver
> Verifier, uninstall/reinstall, and benchmarks remain unverified.
>
> **Later-pass status (2026-12-22):** a **test-only** host-side virtual phone
> simulator (`tools/virtual-phone`, `hyperdrive-virtual-phone`) and
> `scripts/virtual-phone.ps1` wrapper now allow local pairing/connect and
> remote-I/O tests against the Windows service without an Android phone or
> emulator. It reuses `hyperdrive-android-transport`, `hyperdrive-server`,
> `hyperdrive-storage`, `hyperdrive-secure-transport`, and
> `hyperdrive-control-api` over a data directory with persistent identity,
> volume key, store, and paired fingerprints. Local fmt/clippy/workspace tests
> pass (**383 passed, 0 failed, 0 ignored**; 8 simulator tests), and local
> loopback release smokes proved console-service auto-pair/connect, FUA
> write/flush/readback/UNMAP verification, restart persistence, and wrapper
> relative-path/manual/exit-code behavior. **Test-only custody:** its
> `identity.bundle` and `volume.key` are plain files, not Android
> Keystore/DPAPI protected; do not use real data or treat it as a substitute
> for real-phone/APK verification. VM pairing/`CONFIGURE_DEVICE`/SCSI/I/O/
> flush/UNMAP, Driver Verifier, real Android device/Keystore tests, benchmarks,
> production signing, and independent review remain pending
> (`docs/TEST_RESULTS.md` section 10.21).
>
> **VM later-pass (2026-12-22):** on the disposable Windows 11 test VM, the
> test-only simulator (`.\scripts\virtual-phone.ps1 -VerifyIo -RunSeconds 15`)
> auto-paired/connected to the already installed `HyperDriveXService` listening
> on `127.0.0.1:47610` (`ACTIVE`, session `4077812123131524211`, remote disk
> `2621440` × `4096`-byte blocks, max request `256`, read-write + TRIM, saved
> paired-client fingerprint `6ebf82bb...`). FUA write + flush + readback at LBA
> `2621439` and UNMAP-to-zero readback passed. This is same-VM loopback
> control-API/simulator evidence only, not desktop-UI/cross-machine pairing,
> real phone/APK/Keystore, or `CONFIGURE_DEVICE`/driver/SCSI/disk/I/O/Driver
> Verifier evidence; the installed service binary was not confirmed rebuilt
> from `82caf31` in this run, and the pending items remain pending
> (`docs/TEST_RESULTS.md` section 10.22).
>
> **Later-pass status (2026-12-30):** the desktop app now has **eight sections**
> with the new **Phone Resources** section and **Game Optimizer** section
> (`Gaming Mode` is now the latency preset inside `Game Optimizer`):
>
> - **Phone Resources (explicit PC-side tasks):** copy files between a
>   user-selected mounted phone folder/disk and this PC, run PC-side gzip
>   compression/decompression, browse/create-folder/delete (delete requires a
>   confirmation modal; folders and symlinks are never deleted), and maintain
>   an app-managed `HyperDriveX-Cache` subfolder with a bounded quota
>   (1..=1,048,576 MiB) and oldest-first eviction. All phone paths are relative
>   to the selected root; traversal, absolute paths, symlinks/reparse points,
>   special files, stale `.hdx-part` staging files, and silent overwrites
>   outside the cache are rejected. Writes stage in `.hdx-part`, flush/sync,
>   then rename; a single worker thread serializes tasks and folder listings
>   are capped at 500 entries. This is **not** a transparent Windows cache,
>   does not offload compression to the phone, and uses this PC's CPU/`flate2`
>   for gzip. Local UI smoke ran against temporary folders on this PC; no real
>   phone disk, USB/Wi-Fi path, or phone-side protocol was tested.
> - **Game Optimizer / Frame Generation Lab:** preserves the Gaming Mode
>   latency preset and adds an experimental PC-local lab that runs disconnected
>   from the service. It renders a procedural 320x180 scene in its own egui
>   canvas, schedules output slots at `source FPS * factor` (10-60 source FPS,
>   2x/3x/4x), generates linearly alpha-blended intermediates on the PC CPU,
>   and reports lab-side displayed FPS (canvas frames actually presented),
>   generated FPS (intermediates actually computed), cumulative presented/
>   generated/source counts, skipped output slots, and average interpolation
>   compute time. It does not capture, hook, or inject into external games,
>   perform anti-cheat/DRM bypass, use motion vectors/AI/GPU, or run compute on
>   the phone, and it is not a game FPS guarantee. On a 60 Hz display, the
>   3x/90 FPS target can skip most slots; skipped slots are not counted as
>   generated.
> - **Theme fix:** `apply_theme` now writes the custom palette into both egui
>   theme slots (`set_visuals_of` Dark/Light) and pins the explicit theme with
>   `set_theme`, fixing standard widgets reverting to default light visuals
>   under an OS light theme.
>
> Local validation (2026-12-30, primary Windows host): `cargo fmt --all --
> --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and
> `cargo test --workspace` pass with **398 passed, 0 failed, 0 ignored**
> (desktop 26: `frame_lab` 5, `phone_resources` 8, main 13). `cargo build
> --release -p hyperdrive-desktop` rebuilt
> `target/release/hyperdrive-desktop.exe` = 14,751,232 bytes, SHA-256
> `9EAAE3EB883450BB5A132580D8EC65066049944E46748AF3C10BD791CAB2D689`;
> service binaries were not rebuilt. Local UI smoke covered the dark/light
> theme toggle, Game Optimizer and the frame lab at 2x (displayed `60.0 FPS`,
> generated `30.0-30.2 FPS`, `6` skipped slots, `347 us` average over 947
> generated frames) and 3x (target 90 FPS; displayed `60.0 FPS`, generated
> `60.5 FPS`, `232` skipped slots), and Phone Resources browse/compress/
> decompress/cache/select/delete-confirm on temporary folders. These are local
> host desktop results only; real phone pairing/APK/Keystore/phone-side
> compression, a mounted phone disk, VM rerun, external-game frame generation,
> production signing, and independent security review remain unverified
> (`docs/TEST_RESULTS.md` section 10.23).
>
> **Later-pass status (2026-12-30, FPS monitor and Game Optimizer resource
> pass):**
>
> - **Game FPS Monitor (ETW present cadence):** Game Optimizer now exposes a
>   real, service-side **Game FPS Monitor (ETW present cadence)** card. The
>   service owns an explicit real-time ETW session `HyperDriveXFpsMonitor`
>   (started only when the user presses `Start FPS monitor`) that consumes
>   only event-ID-filtered `Microsoft-Windows-DXGI` `Present_Start` /
>   `PresentMultiplaneOverlay_Start` events and `Microsoft-Windows-D3D9`
>   `Present_Start`, ignores `DXGI_PRESENT_TEST`, and aggregates real Present
>   calls per PID over a rolling 2000 ms window (average FPS, average frame
>   interval, and 1% low from the slowest 1% of Present intervals; metrics
>   appear only with at least 2 samples in the window). The desktop never
>   calls ETW and never estimates FPS: it talks over the loopback control API
>   (`start_fps_monitor`, `stop_fps_monitor`, `fps_monitor_status`), polls
>   about once per second only while the Game Optimizer tab is visible, the
>   service is connected, the monitor is running, and no request is in
>   flight, and stops the monitor on Stop, tab leave, disconnect, window
>   close, or service shutdown. Limits: this is Present-call cadence, not GPU
>   frame time, rendering throughput, or monitor scanout; only DXGI
>   (D3D10/11/12) and D3D9 Present paths are visible (Vulkan, OpenGL, captured/
>   overlay content, and some exclusive/protected paths can be missing or
>   undercounted); it uses no injection, hooking, frame generation, or
>   anti-cheat bypass. All tracked state is bounded (max 256 processes, 4096
>   timestamps per process, stale prune 10 s, rolling 2000 ms window). ETW
>   real-time sessions require the `LocalSystem` service account or an
>   elevated administrator; other platforms or failures return an honest
>   `fps_monitor_unavailable` error and the UI shows the error instead of
>   inventing numbers.
> - **Game Optimizer resource fix:** Gaming Mode no longer calls
>   `thread::yield_now()` in a tight loop. The driver bridge now uses a
>   cooperative `thread::sleep` request of 1 ms (instead of the normal 5 ms)
>   only when Gaming Mode is enabled and a phone is connected; there is no
>   busy CPU core. It changes no bandwidth, GPU, encryption, or anti-cheat
>   behavior, the latency/CPU benefit remains unmeasured, and actual wake
>   granularity depends on Windows timer resolution; UI copy was updated
>   accordingly.
> - **Desktop wakeups and lifecycle:** the unconditional 150 ms repaint loop
>   was removed. The desktop now schedules wakes only for due auto-refresh,
>   FPS status polling/retry, FrameLab's own repaint, and worker/Phone
>   Resources events; disconnect/window close sends a best-effort
>   `StopFpsMonitor` with a bounded wait before worker shutdown.
> - **Local validation (2026-12-30):** `cargo fmt --all -- --check`, `cargo
>   clippy --workspace --all-targets -- -D warnings`, and `cargo test
>   --workspace` pass with **415 passed, 0 failed, 0 ignored** (desktop 30:
>   `fps_monitor` 4, `frame_lab` 5, `phone_resources` 8, main 13; service lib
>   30 incl. `present_monitor` 11 and the Gaming Mode sleep test; runtime
>   integration 12). `cargo build --release -p hyperdrive-service -p
>   hyperdrive-desktop` produced `target/release/hyperdrive-service.exe` =
>   2,980,352 bytes, SHA-256
>   `5DA6BE7625BEFAA0325D26CC94D904A6584662BFB598F22EAD18986C789A32F7`, and
>   `target/release/hyperdrive-desktop.exe` = 14,846,464 bytes, SHA-256
>   `26BA0E05748ABF757E420A87D2CC6C05706E37433785E2F59A19DED51411F8B0`.
>   Non-elevated console control-API smoke on an isolated temp data dir
>   confirmed initial stopped/empty status, controlled
>   `fps_monitor_unavailable` (`access denied (error 5)`) on
>   `start_fps_monitor`, `last_error` reporting, idempotent stop, no leaked
>   ETW session (`logman query -ets HyperDriveXFpsMonitor` found none), and
>   exit 0; release desktop UI smoke against that console service rendered
>   the `Game FPS Monitor (ETW present cadence)` card with `IDLE` and
>   disabled Start without status and no panic. **Unverified:** the positive
>   elevated/`LocalSystem` ETW capture path with a real DXGI/D3D9 presenting
>   app or game, real-game FPS comparison, and ETW CPU/memory overhead (no
>   elevated service or presenting app was run here); all prior pending
>   real-phone/APK/Keystore, mounted-disk, VM/driver/iSCSI, production
>   signing/HLK, and independent-review items remain pending
>   (`docs/TEST_RESULTS.md` section 10.24).
>
> **Later-pass status (2026-12-30, disposable Windows 11 VM):**
>
> - **ETW FPS monitor positive VM path:** server-built `hyperdrive-service.exe`
>   (SHA-256 `7DF4E10D008797BD0216CB22230BE0A9B9B591A19369B510B9AB6B726F0FBE09`)
>   and `hyperdrive-desktop.exe` (SHA-256
>   `FD8AEE470A49714F06321437FCDF84ABAA99C2483C2FEA859B63929876EE8F9C`) were
>   exercised on the disposable VM. As LocalSystem, the service ETW session
>   reported positive real presents for `msedge.exe`, `dwm.exe`,
>   `hyperdrive-desktop.exe`, and `WindowsTerminal.exe` (`malformed=0`), stopped
>   with no leaked session, and did not auto-start after service restart. The
>   VM desktop showed `RUNNING` with live process readings (for example
>   `msedge.exe 32.17 FPS`, `dwm.exe 26.45 FPS`); UI Start/Stop and tab leave
>   reached `running=False`, `etw=ABSENT`. These are Present-call cadence
>   readings on a test VM, not real-game FPS, GPU frame time, or an overhead
>   benchmark.
> - **Real `HyperDriveVmd` 0.3.1 stack and TRIM:** with disposable-VM
>   test-only signing (certificate thumbprint
>   `76DF2EA267FA305341397C93C45F47F2EB91272D`, not production signing), the
>   WDK-built 0.3.1 driver loaded as `ROOT\HYPERDRIVEVMD\0000` (`oem14.inf`)
>   after a clean reboot and served a 10 GiB GPT disk (`HDX-a248446ec0a5`) with
>   NTFS `E:` (`HDXTest`). Existing file data persisted across the reboot/driver
>   replacement, `Optimize-Volume -ReTrim` completed 100%, driver-bridge
>   UNMAP requests completed with `failed_requests=0`, backend allocation
>   dropped `17968 -> 9777` blocks after reconnect, `chkdsk E: /scan` was clean,
>   and a 16-file `robocopy /MT:8` hash check passed. `0.3.0` failed TRIM with
>   `StorageWMI 43022`; `10749dd` fixed it by adding VPD page `0xB2` and
>   `LBPME/LBPRZ`.
> - **Still pending/limits:** the disk backend was the test-only
>   `hyperdrive-virtual-phone` simulator with plain-file custody, not a real
>   phone/APK/Keystore; the reboot was clean, not a hard power cut; Driver
>   Verifier, mid-I/O disconnect/cancel/saturation, uninstall/reinstall cleanup
>   (old `oem12.inf` is still staged), production signing/attestation/HLK,
>   real iSCSI Initiator raw evidence/benchmarks, and independent security review
>   remain pending. No throughput benchmark was run
>   (`docs/TEST_RESULTS.md` sections 10.25-10.27).

## What exists

- `protocol/hdp`: HDP v1 header, payloads, framing, validation, incremental
  stream decoder, sans-I/O client/server session engines (handshake with
  `ERROR`/request-ID checks, retries, bounded pinned duplicate cache,
  `BlockWrite + BUSY` retry semantics, cancellation, heartbeat, close/reset
  only from `SUSPENDED` after suspension, proposed AUTH with feature/replay
  validation and zeroizing non-`Copy` key types, bounded PARTIAL reassembly
  within negotiated `max_payload`), 28 golden vectors, fuzz targets, and JVM
  conformance (72 tests in the crate).
- `android/storage-engine`: journaled sparse 4 KiB block store with dual
  superblocks, alternating checkpoints, WAL recovery, TRIM, exclusive locking,
  and hardened format v2 authenticated encryption (AES-256-GCM for data slots,
  journal payloads, and checkpoints; Argon2id password KDF; key verifier;
  HMAC-SHA256-authenticated superblocks; persistent monotonic nonce allocator
  reserved in synced 65,536-sequence batches), optional external monotonic
  rollback-anchor APIs with reference `AnchorFile`, whole-store key-epoch
  rekey, creation/rekey cleanup, and test-only write/sync fault injection. The
  v1 and v2 layouts are
  documented in [docs/BLOCK_STORE_FORMAT.md](docs/BLOCK_STORE_FORMAT.md).
- `android/server`, `android/transport`, `android/jni`: HDP server host, pinned
  TLS 1.3 listener with one-time pairing offers and exporter-bound AUTH, and the
  Rust JNI boundary used by the Android app. The JNI boundary now exposes
  format-v2 encrypted create/open (`nativeOpenServerEncrypted`) plus encrypted/
  key-epoch/format-version status getters (38 exports total, all panic-guarded).
  Rollback anchors and rekey are implemented in the storage engine and Windows
  vault but are **not yet wired into the Android JNI/app/server path**.
- `android/app`: Compose UI (edge-to-edge with `safeDrawingPadding`, custom
  light/dark palette, read-only enforces TRIM off in both UI and native call,
  worker-thread polling/actions, sensitive clipboard flag on API 33+),
  `connectedDevice` foreground service, pairing card, Gaming Mode guidance
  card, Keystore-wrapped identity, and a Keystore-wrapped volume key for new
  format-v2 encrypted stores (existing legacy plaintext v1 stores still open
  unencrypted with no automatic migration). A debug APK was built in an earlier
  Linux environment; the user reports building the latest APK via GitHub
  Codespaces and running it on a physical phone (raw build log not supplied).
  The latest Kotlin edits are **not compiled on this host**.
- `windows/translator`: sans-I/O HDP client/translator (geometry bootstrap,
  chunking, FUA, ordered flush, TRIM, error mapping).
- `windows/connection`: blocking TCP + pinned TLS 1.3 + exporter-bound HDP AUTH
  client runtime driving the translator (one in-flight operation), with
  heartbeat maintenance and lazy `SESSION_RESET` reconnect that preserves the
  HDP session and re-runs bootstrap.
- `windows/transport`: sans-I/O adaptive bearer scoring, chunk sizing, and
  migration/failover state machine (not yet wired to the service).
- `windows/bridge`: platform-neutral bridge contract (sans-I/O); the actual
  Windows driver bridge lives in `windows/service/src/driver_bridge.rs` over
  `shared/windows-abi`.
- `windows/cache`: bounded read cache and write-back cache with durable-only
  eviction (`WriteBackFull` when full of unflushed writes), LBA-range overflow
  checks, and read-cache invalidation on overlapping writes.
- `windows/encryption`: AES-256-GCM core (AAD binds disk UUID, LBA, length, key
  epoch, format version), nonce derivation, Argon2id wrapping, key hierarchy,
  vault, and toggle/rotation migration controller.
- `windows/dpapi`: current-user DPAPI protect/unprotect wrapper (no
  `CRYPTPROTECT_LOCAL_MACHINE`).
- `shared/control-api`: newline-delimited JSON control protocol, bearer-token
  handshake, bounded line sizes, secret-redacted `Debug`, and a client that
  **rejects non-loopback endpoints** before dialing. Includes `set_iscsi`,
  `IscsiStatus`, and `IscsiMetrics` (default-compatible serde).
- `windows/iscsi` (`hyperdrive-iscsi`): zero-dependency, `forbid(unsafe_code)`
  iSCSI target crate (RFC 7143 subset): CRC32C header/data digests, login and
  operational key negotiation, 128-wide CmdSN window, immediate data and
  R2T/Data-Out writes, deferred SCSI commands, Text/SendTargets, NOP, TMF,
  Logout, Reject handling, the SCSI command set needed by Windows (INQUIRY +
  VPD, READ CAPACITY, READ/WRITE 6/10/16, MODE SENSE/SELECT, REPORT LUNS,
  SYNCHRONIZE CACHE, UNMAP, WRITE SAME, VERIFY), unit attentions, and metrics.
  See [docs/ISCSI_TARGET.md](docs/ISCSI_TARGET.md).
- `shared/windows-abi`: IOCTL envelope, request/completion packet headers,
  device configuration/state structures, version info, validation with overflow
  checks (including `HDX_OP_WRITE`), and IOCTL code constants.
- `shared/secure-transport`, `shared/hdp-io`: shared TLS 1.3 pairing/pinning
  stack and bounded frame I/O.
- `windows/service`: both the legacy synthetic `Service` API and the production
  `Runtime`/`ControlServer`/`VaultManager`/driver bridge, hosted by
  `hyperdrive-service.exe`. The bridge reuses one request buffer, throttles
  device-state polls to 250 ms while idle, retries a missing device once per
  second, reports live driver diagnostics (`driver_bridge` in `StatusReport`),
  completes salvageable malformed packets with `INVALID_REQUEST`, and requests
  a cooperative 1 ms idle sleep (instead of the normal 5 ms) only while Gaming
  Mode is on and a phone is connected (no busy CPU core; actual granularity
  depends on Windows timer resolution). It also hosts the service-side ETW
  present-cadence FPS monitor (`present_monitor.rs`, explicit real-time session
  `HyperDriveXFpsMonitor`, bounded per-PID aggregation, honest
  `fps_monitor_unavailable` outside Windows/elevated contexts) and the optional
  loopback iSCSI target: `ServiceConfig` fields
  `iscsi_enabled` (default `false`), `iscsi_bind_addr` (default
  `127.0.0.1:3260`), `iscsi_target_name` (default
  `iqn.2026-01.local.hyperdrive:disk0`), and `iscsi_read_only` (default
  `false`); `Runtime::{iscsi_status, set_iscsi, shutdown_iscsi}`; CLI
  `--iscsi` / `--iscsi-bind` (in-memory override, never persisted); and
  `ServiceIscsiBackend`, which splits remote I/O at phone/HDP limits and maps
  errors to SCSI sense. Disconnected phones make SCSI media commands return
  NOT READY (`02/04/02`); reconnect queues a medium-changed unit attention
  (`06/28/00`).
- `windows/desktop`: `hyperdrive-desktop.exe` redesigned egui app with eight
  sections (Dashboard, Pair & Connect, Remote Disk, Encrypted Vault, Phone
  Resources, Game Optimizer, iSCSI Target, Logs), live iSCSI status/metrics,
  toggle, copyable elevated Windows attach commands, explicit PC-side Phone
  Resources copy/compress/decompress/browse/delete/cache tasks (`flate2` gzip),
  and Game Optimizer with the service-side `Game FPS Monitor (ETW present
  cadence)` card, the Gaming Mode latency preset, and the PC-local
  experimental Frame Generation Lab. 30 unit tests; local UI smoke evidence is
  in `docs/TEST_RESULTS.md` sections 10.23-10.24.
- `tools/virtual-phone`: **test-only** file-backed virtual phone
  (`hyperdrive-virtual-phone`) for local pairing/connect/remote-I/O tests with
  the Windows service, plus `scripts/virtual-phone.ps1`. Plain-file
  identity/volume-key custody is not Android Keystore/DPAPI and does not
  replace real-phone verification.
- `driver/`: `HyperDriveVmd` Storport virtual miniport source, INF, WDK project
  files, scripts, and VM test plan. See [driver/README.md](driver/README.md).
- `installer/` and root `install.ps1`: elevated Windows installation scripts.
  `installer/quarantine/` holds a foreign third-party script that was mistakenly
  present as the root `install.sh`; it is never executed and is kept as `.txt`
  only for audit traceability.

## Verified on this Windows host

Host: Windows, PowerShell 5.1, Rust/Cargo 1.97.1, OpenJDK 17.0.19 +
checked-in Gradle wrapper 9.8.2 (standalone `protocol/jvm-conformance`),
non-administrator account; no WDK kernel headers, no admin rights, no Android
SDK/NDK or device/emulator on this host. A CI workflow
(`.github/workflows/ci.yml`, added 2026-12-20) is defined for Rust
lint/tests/release builds (Ubuntu/Windows), JVM conformance, and Android debug
tests/debug APK artifacts, but it has **not run on GitHub-hosted runners yet**;
see `docs/TEST_RESULTS.md` §9.

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --workspace --release
```

Results on 2026-12-20 (latest: Android format-v2 JNI wiring and
Keystore-wrapped volume-key app flow; earlier format-v2 anchor/rekey/
fault-injection, control-server, Android transport/JNI, heartbeat/reconnect,
and HDP/iSCSI/HKDF results remain):

- `cargo fmt --all -- --check`: PASS.
- `cargo clippy --workspace --all-targets -- -D warnings`: PASS.
- `protocol/jvm-conformance` (OpenJDK 17.0.19, checked-in Gradle wrapper 9.8.2):
  PASS — `28 HDP v1 vectors decoded and re-encoded with the JVM CRC32C
  implementation` (`BUILD SUCCESSFUL in 2m 17s`); the Android app's
  Kotlin/Compose code is still uncompiled here.
- `.github/workflows/ci.yml` local validation only: actionlint 1.7.12 and Python
  YAML parse pass; golden-vector drift check byte-identical. No GitHub Actions
  run or artifact exists yet.
- `cargo test --workspace`: **367 passed, 0 failed, 0 ignored** (all Rust tests
  in the workspace: HDP 72; shared crates 33; Android Rust crates 82; Windows
  crates 180 including `windows/iscsi` 61, `windows/service` 36,
  `windows/connection` 5, `windows/encryption` 20, `windows/desktop` 11,
  `control-api` 7, `secure-transport` 16). The latest Android pass adds 3
  tests (`android/jni` 6→9: bad volume-key length rejected before touching the
  path, encrypted host handshake/write/flush/reopen/status, wrong-key and
  mode-mismatch errors, and create-on-existing leaving the store intact) and
  carries the earlier 16 storage/anchor/rekey/fault inject tests plus legacy
  helper isolation in `hyperdrive_encryption::legacy` and
  `hyperdrive_service::legacy`.

Later-pass note (2026-12-21): after adding the paired-client re-pairing
routing fix and its 2 `android/transport` loopback tests, `cargo test
--workspace` passes **375 tests, 0 failed, 0 ignored** (`android/transport` is
now 15: unit 3 + loopback 12; `windows/service` is 42 including 6 pre-existing
`src/main.rs` SCM-argument tests omitted from the 367 total above). Targeted
fmt/clippy/tests passed; no release rebuild or Android APK build was performed
for this fix, and VM pairing/`CONFIGURE_DEVICE`/SCSI evidence remains pending
(`docs/TEST_RESULTS.md` section 10.20).

Later-pass note (2026-12-22): adding the `tools/virtual-phone` member (20
workspace crates) and its 8 integration tests brings `cargo test --workspace`
to **383 passed, 0 failed, 0 ignored**; `cargo fmt --all -- --check` and
`cargo clippy --workspace --all-targets -- -D warnings` pass, and
`cargo build --release -p hyperdrive-service -p hyperdrive-virtual-phone`
succeeds. Local loopback release smokes verified the console service with the
simulator end-to-end: auto-pair -> `ACTIVE`, FUA write/flush/readback/UNMAP
verification, encrypted format-v2 store + plain-file identity/volume-key/paired
fingerprint persistence across restart (recovery replayed 1 transaction on run
2), and the PowerShell wrapper with relative paths, manual fallback, and exit
code propagation. Only loopback on this host was exercised; no VM, real phone,
APK/Keystore, SCSI/disk/NTFS, or benchmark evidence was added
(`docs/TEST_RESULTS.md` section 10.21).

Later-pass note (2026-12-22, VM): `HyperDriveXService` was already
`Running`/`Automatic` and listening on `127.0.0.1:47610` (PID `3412`) on the
disposable Windows 11 test VM, so the simulator used that installed service
rather than starting a second console service. `.\scripts\virtual-phone.ps1
-VerifyIo -RunSeconds 15` built the release simulator on the VM, auto-paired/
connected (`ACTIVE`, session `4077812123131524211`, paired client fingerprint
`6ebf82bb...`), and passed FUA write + flush + readback (committed sequence
`1`) plus UNMAP-to-zero at LBA `2621439`. This is same-VM loopback control-API/
simulator evidence only; it does not cover desktop-UI/cross-machine pairing,
real phone/APK/Keystore/JNI, `CONFIGURE_DEVICE`, driver/SCSI/Disk Management/
NTFS/I/O/Driver Verifier, persistence recovery on the VM, or benchmarks, and
the installed service binary was not confirmed rebuilt from `82caf31` in this
run (`docs/TEST_RESULTS.md` section 10.22).

- `cargo build --workspace --release`: PASS; release binaries
  `target/release/hyperdrive-service.exe` (2,899,968 bytes, SHA-256
  `9E880B82930BE22358E6A4E04BEA1A1FC91B05817964DF0556774B02593D5666`) and
  `target/release/hyperdrive-desktop.exe` (7,499,776 bytes, SHA-256
  `171BCF4F2695C09A20A0E7C91029538BEF3AD07B12BC4A97C0F0D1B53329B130`). The
  local host cdylib `target/release/hyperdrive_android.dll` is 2,217,984 bytes
  (SHA-256 `BBBD92770123321452AE3E03657D2B9522F051FF5EAEE6F4D5149D2CC08D27B3`);
  it is a Windows artifact, not an Android NDK `.so`. The iSCSI-pass
  console/iSCSI smokes
  below were run on the earlier 2,840,576-byte service build; the
  HDP-hardening, secret-hygiene/HKDF, heartbeat/reconnect, control-server
  hardening, Android transport/JNI, format-v2 anchor/rekey, and Android
  format-v2 JNI wiring rebuilds were
  verified by fmt/clippy/tests/release build and the
  smokes were not repeated.
- Service console smoke with iSCSI enabled
  (`--console --data-dir <temp> --bind-addr 127.0.0.1:0 --iscsi --iscsi-bind
  127.0.0.1:0 --run-seconds 2`): exited 0, printed `iSCSI target listening on
  127.0.0.1:<port> (target iqn.2026-01.local.hyperdrive:disk0)`, logged the
  listener start and stop, and left `config.json` with `iscsi_enabled=false`
  (CLI override is in-memory only). Default disabled smoke exited 0 with
  `iscsi_enabled=false`, `iscsi_bind_addr=127.0.0.1:3260`, and the default IQN.
- Service integration tests (`windows/service/tests/iscsi.rs`, 5 tests):
  toggle persistence and listener lifecycle, failed-start reporting/retry,
  end-to-end SCSI I/O over a loopback HDP phone harness (including R2T data
  layout, Data-In flags, UNMAP, phone-store verification, metrics), NOT READY /
  reconnect unit attentions, and read-only export (`07/27/00`).

User-reported field run outside this host (2026-12-19; not reproduced here):
the user supplied `service.log` + Desktop diagnostics from a console-mode
service (`%LOCALAPPDATA%\HyperDriveX-Dev`, control API `127.0.0.1:47610`) with
a 1 GiB phone store (`262144 × 4096` blocks) paired over ADB forwarding
(`127.0.0.1:41443`). The log shows the real Windows iSCSI initiator active on
`127.0.0.1:3260` (`iqn.2026-01.local.hyperdrive:disk0`): `active_sessions=1`,
`logins=3`, `logouts=2`, `scsi_commands=41326`, `reads=27721`,
`writes=13222`, `flushes=2`, `unmaps=0`, `bytes_read=1472245760`,
`bytes_written=1466130432`, `rejected_logins=0`, `protocol_errors=0`. The user
reports Disk Management/GPT/NTFS, installing Counter-Strike 1.6 on the disk,
and launching it at "106+ FPS" (anecdotal game-runtime evidence, not a storage
benchmark). Still missing/unverified there: raw Disk Management/NTFS/`iscsicli`
output, TRIM/UNMAP, read-only export, reconnect, Wi-Fi/tethering, SCM install,
and any throughput/IOPS/latency measurement. `allocated_blocks=0` in the
diagnostics is the connect-time bootstrap snapshot, not live allocation.

Results on 2026-12-18 (earlier passes, still present):

- `cargo test --workspace`: 222 passed, 0 failed at that point (HDP session
  regressions, format-v2 nonce/checkpoint hardening, service Gaming Mode/bridge
  telemetry, control-api wire format, desktop unit tests, windows-abi, DPAPI).
- Service smoke (`--console --data-dir <temp> --bind-addr 127.0.0.1:0
  --run-seconds 2`): printed the ready banner, created `vault/`,
  `config.json`, `control.token`, `identity.dpapi`, `service.log`, exited 0.
- Driver-bridge smoke (`--driver-bridge --run-seconds 3`, fresh release build):
  logged the bridge loop start, `driver device ROOT\HYPERDRIVEVMD unavailable:
  Windows IOCTL error 2; will retry`, clean stop, exited 0. This only proves the
  loop tolerates an absent driver; it never exchanged an IOCTL with a driver.
  Later passes (2026-12-21 and 2026-12-30, disposable VM only): the bridge
  opened the test-signed driver and exchanged `GET_VERSION`/`CONFIGURE_DEVICE`
  and SCSI I/O/UNMAP packets; see `docs/TEST_RESULTS.md` sections 10.16 and
  10.26-10.27.
- Desktop launch smoke: process stayed alive, main window title `HyperDrive X`,
  responsive, closed cleanly with exit code 0.
- Driver C sources (`driver.c`, `scsi.c`, `service.c`) were compiled with MSVC
  `cl.exe /c /W4 /WX /D_AMD64_` against hand-written stub WDK headers only, and
  the same three files passed a host-side state-machine harness with **327
  checks, 0 failures** (64-slot queue, completions, cancel/abort/reset, IOCTL
  framing). This is **not** a real WDK build, link, or VM run. Later-pass
  (2026-12-30): the WDK `10.0.26100.0` Release|x64 build, test-only signing,
  and disposable-VM load passed for 0.3.1; see `docs/TEST_RESULTS.md` section
  10.26.

Not reproduced on this host: Android app Gradle build/unit tests and Kotlin
app compile (the standalone `protocol/jvm-conformance` harness did run; the
latest Android app Kotlin/UI edits are uncompiled here), GitHub-hosted CI
runs/artifacts, fuzzing, ARM64
driver build, local Service Control Manager install, elevated installer run,
real Microsoft iSCSI Initiator login / Disk Management / NTFS formatting via
iSCSI (user-reported in the field run summarized above), and any iSCSI
performance benchmark. The complete breakdown is in
[docs/TEST_RESULTS.md](docs/TEST_RESULTS.md).

## Install on Windows (elevated PowerShell)

Build the release binaries first (requires Rust), then from the repository root:

```powershell
cargo build --release -p hyperdrive-service -p hyperdrive-desktop
.\install.ps1                    # installs service + desktop, starts service
.\install.ps1 -SkipDesktop       # service only
.\install.ps1 -WithDriver        # also installs artifacts\driver package and enables driver bridge
```

The driver package must first be built on a WDK-equipped machine; see
[driver/vm-test-plan.md](driver/vm-test-plan.md). Driver installation is for
**disposable test VMs only** until a Microsoft-signed package exists. The
service and desktop app work without the kernel driver (pairing, remote disk
I/O, encrypted vault, and the optional loopback iSCSI export). Uninstall with
`.\installer\uninstall-service.ps1` (service) and `driver\uninstall-driver.ps1`
(driver, elevated).

To test pairing/connect and remote I/O locally without an Android phone, run the
**test-only** virtual phone simulator. Start the service first (console or
installed), then in another PowerShell:

```powershell
# Same-machine auto-pair through the service control API (readable control.token)
.\scripts\virtual-phone.ps1 -ServiceDataDir .\dev-data\service -ControlAddr 127.0.0.1:47610 -VerifyIo -RunSeconds 15

# Cross-machine/manual pairing: paste the printed HDX1:... code in desktop
# "Pair & Connect" -> "Pair a phone" -> "Pair phone", then click "Connect"
.\scripts\virtual-phone.ps1 -ManualPair -AdvertiseHost 100.64.1.20 -VerifyIo
```

The simulator stores its identity and volume key as plain files in its data
directory (default `%LOCALAPPDATA%\HyperDriveX-VirtualPhone`), not under
Android Keystore or Windows DPAPI; use it only for disposable local tests and
not with real user data. `--verify-io` writes/flushes/reads/UNMAPs the last LBA
through the service control API and requires a read-write store with TRIM
enabled. If the installed `HyperDriveXService` is already listening on
`127.0.0.1:47610`, use it (do not start a second service on the same port) or
run a console service on another control port with a fresh data directory.
Details, local loopback smoke evidence, and the same-VM run against the
installed service are in [docs/TEST_RESULTS.md](docs/TEST_RESULTS.md) sections
10.21-10.22.

To try the iSCSI path (elevated, after the service is installed and a phone is
connected), enable **iSCSI Target** in the desktop app and follow
[docs/ISCSI_TARGET.md](docs/ISCSI_TARGET.md). The intended elevated commands
are `iscsicli QAddTargetPortal 127.0.0.1 3260`, `iscsicli QAddTarget
iqn.2026-01.local.hyperdrive:disk0`, `iscsicli QLoginTarget
iqn.2026-01.local.hyperdrive:disk0`, then Disk Management (`diskmgmt.msc`) to
bring the disk online, initialize GPT, and create an NTFS volume. A
user-reported field run on 2026-12-19 attached the disk this way over ADB
forwarding (console-mode service) and reports Disk Management/GPT/NTFS plus
Counter-Strike 1.6 installed and launched from it; this has **not** been
reproduced on this host, and raw Disk Management/NTFS output, TRIM, reconnect,
and any benchmark remain unverified. It needs no test-signed driver and no
Secure Boot changes.

Details: [docs/INSTALLATION_GUIDE.md](docs/INSTALLATION_GUIDE.md).
Full end-to-end walkthrough (Arabic, Codespaces Android build → phone → Windows → iSCSI/NTFS → reporting results): [HOW_TO_USE.md](HOW_TO_USE.md).

## Architecture in one paragraph

Android owns a sparse, journaled, checksummed 4 KiB block image in
app-authorized storage and serves only authorized sessions over pinned TLS 1.3
with HDP AUTH. Windows exposes that image either through the optional loopback
iSCSI target (user mode only; Windows' in-box iSCSI Initiator attaches it as a
normal disk) or, once verified, through a small Storport virtual miniport; all
protocol, transport, cache, encryption, vault, and recovery logic stays in the
Rust user-mode service. The service talks to the miniport through
`IOCTL_MINIPORT_PROCESS_SERVICE_IRP` on the root-enumerated adapter device and
to the desktop UI through a token-authenticated loopback TCP control API.
Bluetooth remains a control channel, not a storage transport. A normal Android
app cannot emulate USB mass storage; IP bearers (Wi-Fi/Ethernet, USB tethering,
ADB forwarding) are the supported data paths.

## Repository layout

```text
protocol/hdp/            HDP v1 Rust crate, session engines, vectors, fuzz crate
android/storage-engine/  Block store v1/v2 + HDP adapter
android/server/          HDP server host
android/transport/       Pinned TLS 1.3 listener, pairing, exporter AUTH
android/jni/             Rust JNI boundary (libhyperdrive_android.so)
android/app/             Compose UI, foreground service, Keystore identity wrapper
windows/translator/      Sans-I/O HDP client/translator
windows/connection/      Blocking TCP + pinned TLS + HDP AUTH client
windows/transport/       Adaptive transport control (sans-I/O)
windows/bridge/          Platform-neutral bridge contract (sans-I/O)
windows/cache/           Read/write-back cache
windows/encryption/      AES-256-GCM core, key hierarchy, vault, migration
windows/dpapi/           Windows DPAPI wrapper
windows/iscsi/           Loopback iSCSI target + SCSI backend trait
windows/service/         HyperDriveXService runtime + hyperdrive-service binary
windows/desktop/         HyperDrive Desktop egui app
shared/secure-transport/ TLS 1.3 pinning, identity, pairing offers, exporter
shared/hdp-io/           Bounded blocking frame I/O
shared/control-api/      Loopback control protocol and client
shared/windows-abi/      Versioned IOCTL/driver ABI types and validation
driver/                  HyperDriveVmd Storport miniport source, INF, scripts
installer/               Windows install/uninstall scripts and quarantine
tools/virtual-phone/     Test-only file-backed virtual phone simulator
docs/                    Architecture, protocol, format, security, status, tests
scripts/                 Environment check, test, vector helpers, virtual-phone wrapper
```

## Documentation

- [How to use — دليل الاستخدام الكامل خطوة بخطوة (Arabic)](HOW_TO_USE.md)
- [Architecture](docs/ARCHITECTURE.md)
- [HDP v1 specification](docs/HDP_SPECIFICATION.md)
- [Block store format (v1 + v2)](docs/BLOCK_STORE_FORMAT.md)
- [Driver design and implemented ABI](docs/DRIVER_DESIGN.md)
- [Loopback iSCSI target](docs/ISCSI_TARGET.md)
- [Driver VM test plan](driver/vm-test-plan.md)
- [Android storage design](docs/ANDROID_STORAGE.md)
- [Security model](docs/SECURITY_MODEL.md)
- [Installation and build guide](docs/INSTALLATION_GUIDE.md)
- [Test results](docs/TEST_RESULTS.md)
- [Build status](docs/BUILD_STATUS.md)
- [Known limitations](docs/KNOWN_LIMITATIONS.md)
- [Performance results](docs/PERFORMANCE_RESULTS.md)
- [Audit report and roadmap (Arabic)](docs/AUDIT_AND_ROADMAP.md)

## Non-negotiable constraints

- Exactly two user-facing apps: HyperDrive Mobile and HyperDrive Desktop.
- Android is authoritative; Windows is the client.
- No Android root. No Android mass-storage gadget claims.
- No writes to the user's existing Windows disks during development.
- No invented cryptography; TLS 1.3 and standard AEAD/KDF primitives only.
- Data integrity before benchmark numbers.
- Destructive operations require explicit confirmation.
- Unimplemented or unverified features are never presented as complete.

## Next

1. Finish collecting evidence from the iSCSI path: the user field run already
   reports Disk Management/GPT/NTFS and Counter-Strike 1.6 over ADB forwarding
   (see above). Still capture raw `iscsicli`/Disk Management/`Get-Disk`/
   `Get-Volume`/NTFS output, verify TRIM/UNMAP (field run had `unmaps=0`),
   read-only export, phone-disconnect/reconnect mid-volume, logout/target-off,
   Wi-Fi/USB tethering, SCM-installed service, copy+hash timing / `diskspd`
   benchmarks, and a repeated reproduction before claiming full or performance
   verification. No test-signed driver or Secure Boot change is needed for
   this.
2. Build, sign, install, and exercise `HyperDriveVmd` 0.3.1 in a disposable
   Windows 11 VM with WDK + Driver Verifier, following
   `driver/vm-test-plan.md`; verify the service driver bridge against the real
   driver (IOCTL exchange) and Disk Management / NTFS behavior. Later-pass
   (2026-12-30): test-signed 0.3.1 built with WDK `10.0.26100.0` and passed
   disposable-VM functional GPT/NTFS persistence, TRIM/UNMAP, post-trim I/O,
   `chkdsk`, and concurrent-copy hash checks against the test-only simulator,
   while Driver Verifier, hard power-cut, mid-I/O disconnect/cancel/saturation,
   uninstall/reinstall cleanup, and production signing remain pending
   (`docs/TEST_RESULTS.md` sections 10.26-10.27).
3. Build/test the Android app on an SDK/NDK host or in the first CI run
   (compile updated Kotlin/Compose, Gradle unit tests, three-ABI `.so` + debug
   APK), supply Gradle/APK logs and device screenshots, and test real-device
   pairing/Keystore/power-cut behavior. Format-v2 encrypted create/open and
   Keystore-wrapped volume keys are now wired in source but uncompiled/
   device-untested; anchors/rekey wiring and v1→v2 migration stay open.
4. Close the remaining audit items in `docs/AUDIT_AND_ROADMAP.md`
   (per-user control authorization/leaked-valid-token protection, remaining
   pairing-limiter/zeroization residuals, anchors/rekey wiring and v1→v2
   migration) and commission an independent security review of AUTH/pairing
   and secret handling. Heartbeat/reconnect, control-server
   loopback/connection/bad-token limits, Android transport/JNI hardening, and
   format-v2 JNI/Keystore volume-key wiring are implemented and locally tested
   to the extent documented; real field disconnect recovery and multi-user
   control authorization remain unverified/open.
5. Complete the first GitHub Actions run of `.github/workflows/ci.yml` and
   record remote job/artifact evidence (currently added and locally validated
   only); fix any environment-specific failures before adding dependency/secret
   scanning and signing jobs. The uploaded Windows binaries are unsigned test
   builds and the APK is debug-signed test-only, not production releases.
6. Validate Phone Resources on a real mounted phone disk over USB/Wi-Fi and
   measure copy/gzip/cache behavior under Windows sharing/locking; phone-side
   compression or cache protocol changes would require separate APK/protocol
   work and are not implemented. Record Frame Generation Lab numbers on other
   hardware (and the VM) as lab-canvas measurements only; external-game
   capture/injection and anti-cheat bypass remain out of scope.
