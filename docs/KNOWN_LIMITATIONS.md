# HyperDrive X — Known Limitations

Updated: 2026-12-30 (later-pass notes added; original 2026-12-20 text retained)

This file is deliberately blunt. A limitation is removed only when test evidence
exists.

Later-pass status (2026-12-30, disposable Windows 11 VM only): real
`HyperDriveVmd` 0.3.1 (test-signed only, never production-signed) built cleanly
with WDK `10.0.26100.0` and, against the test-only file-backed simulator
backend, served a persistent 10 GiB GPT/NTFS disk across a clean reboot/driver
replacement, passed `Optimize-Volume -ReTrim` (100%; bridge `failed_requests=0`;
backend allocation `17968 -> 9777` blocks after reconnect), post-trim 4 MiB
write/flush/read hash check, `chkdsk E: /scan`, and a 16-file `robocopy /MT:8`
hash check. Earlier 0.3.0 failed TRIM (`StorageWMI 43022`); commit `10749dd`
added VPD page `0xB2` and `READ CAPACITY(16)` LBPME/LBPRZ. The LocalSystem ETW
FPS monitor also produced positive real presents (`malformed=0`, clean stop, no
auto-start after restart) and the VM desktop showed live readings
(`msedge.exe 32.17 FPS`, `dwm.exe 26.45 FPS`) with Start/Stop/tab-leave cleanup
(`TEST_RESULTS.md` sections 10.25-10.27). These remain disposable-VM,
test-only-simulator results: no real phone/APK/Keystore, no hard power-cut
test, no Driver Verifier, no uninstall/reinstall cleanup (old `oem12.inf`
remains), no production signing/HLK, no throughput benchmark, and no real-game
FPS/overhead measurement. The limitations below remain in force.

## 1. Product-level

- **HyperDrive X is field-reported as a usable mounted Windows disk via
  loopback iSCSI, but that run is not reproduced or independently verified
  here.** All layers have source code (including the Storport miniport, the
  loopback iSCSI target, and installers), and the Rust workspace plus
  service/desktop binaries are tested on Windows. Two Windows-facing paths
  exist: the `HyperDriveVmd` driver had never been built against a real WDK,
  signed, installed, or VM-tested as of the original review (2026-12-30
  later-pass: test-signed 0.3.1 was built with WDK `10.0.26100.0`, installed on
  a disposable VM, and functionally tested against the test-only simulator as
  summarized at the top; production signing, Driver Verifier, hard power-cut,
  and the remaining limits below still apply). The loopback iSCSI target is verified
  locally only with in-house loopback initiators; a user field run on
  2026-12-19 (console-mode service, ADB forwarding to `127.0.0.1:41443`)
  supplied `service.log` + diagnostics showing the real Windows iSCSI
  Initiator logging in/out (one active 1 GiB session, 41,326 SCSI commands,
  27,721 reads, 13,222 writes, 2 flushes, zero rejected logins, zero protocol
  errors), and the user reports Disk Management/GPT/NTFS, installing
  Counter-Strike 1.6 on the disk, and launching it at "106+ FPS". Raw Disk
  Management/NTFS output, TRIM/UNMAP (`unmaps=0`), read-only export,
  disconnect/reconnect, Wi-Fi/tethering, SCM installation, and any benchmark
  remain unverified. No NTFS volume had been verified by this host on either
  path as of that pass (2026-12-30 later-pass: NTFS `E:` was exercised on the
  disposable VM via test-signed `HyperDriveVmd` 0.3.1 and the test-only
  simulator, not via real-phone/iSCSI; `TEST_RESULTS.md` sections 10.26-10.27).
- **No end-to-end product run has been reproduced on this host:** SCM service
  installation/start as LocalSystem, elevated installer execution, real
  Microsoft iSCSI Initiator login and Disk Management/NTFS use, a real
  desktop↔service↔phone session, and Android device runtime are all
  unverified here (the user-reported field run supplies the iSCSI + phone
  evidence summarized above; see `ISCSI_TARGET.md` §9.1).
- The HDP AUTH profile and the TLS pairing design have not been independently
  reviewed.
- No game, launcher, anti-cheat, or DRM compatibility has been tested by this
  host. A user reports Counter-Strike 1.6 installed and launched via the
  iSCSI-mounted disk; that is a single report, not a compatibility guarantee.
  Some software rejects virtual/remote storage; no bypass is planned.
- **Gaming Mode is deliberately narrow and honest:** it is a persisted toggle
  (service `config.json` + control API + desktop tab) that only shortens the
  driver bridge's idle wait from a requested 5 ms sleep to a cooperative
  requested 1 ms sleep when a phone is connected, and adds a UI
  checklist/guidance. (2026-12-30 later pass: the earlier
  `thread::yield_now()` busy loop was replaced by `thread::sleep` so Gaming
  Mode no longer occupies a busy CPU core; actual wake granularity depends on
  Windows timer resolution and both latency benefit and CPU cost remain
  unmeasured.) It does **not** change GPU scheduling, network bandwidth,
  encryption cost, game settings, or anti-cheat behavior and makes no FPS or
  compatibility claim. The user reports Counter-Strike 1.6 installed and
  launched from the loopback-iSCSI-mounted disk; this is a single user report
  (not a benchmark or compatibility guarantee), and the kernel-driver disk
  path remained unverified at that point (2026-12-30 later-pass: disposable-VM
  functional checks of test-signed 0.3.1 passed against the test-only
  simulator; see top and section 4). The field run had `gaming_mode=false`, so
  it does not validate Gaming Mode.
- **Phone Resources (2026-12-30) is explicit PC-side file handling only.** The
  desktop tab operates on a user-selected, already-mounted phone folder/disk
  path using this PC's filesystem and PC CPU: copy files to/from the path,
  gzip compress/decompress with `flate2`, browse/create/delete files (delete
  asks for confirmation and never removes folders or symlinks), and maintain
  an app-managed `HyperDriveX-Cache` subfolder with a bounded quota
  (1..=1,048,576 MiB) and oldest-first eviction. It is **not** a transparent
  Windows cache, does not run compression, caching, or helper code on the
  phone, and has no phone-side protocol/APK changes. Phone-relative paths only:
  absolute paths, `..` traversal, symlinks/reparse points, special files, and
  overwrites outside the cache are rejected; stale `.hdx-part` staging files
  are cleaned/rejected rather than resumed. Tasks run serially on one worker
  thread and folder listings stop at 500 entries. Local UI smoke used temporary
  folders on this PC; no real phone disk, USB/Wi-Fi mount, Windows file
  sharing/locking behavior, throughput, or corruption/power-loss behavior was
  verified on a phone.
- **Game Optimizer / Frame Generation Lab (2026-12-30) is an internal lab
  only and makes no game FPS claim.** It keeps the narrow Gaming Mode latency
  preset and adds an egui-canvas experiment that renders its own procedural
  320x180 scene, schedules output slots at `source FPS * factor` (10-60 source
  FPS, 2x/3x/4x), and computes linear alpha-blended intermediate frames on
  this PC's CPU, reporting lab-side displayed/generated rates, cumulative
  presented/generated/source counts, skipped slots, and average compute time.
  It does **not** capture, hook, overlay, or inject into external games, does
  not read game frame buffers or motion vectors, has no AI/GPU/phone compute,
  and does not bypass anti-cheat/DRM; it is not compatible with, or a
  performance guarantee for, any game. Blending causes ghosting. Presentation
  is capped by UI/display/vsync cadence, and skipped output slots are not
  counted as generated; on the local 60 Hz display the 3x/90 FPS target skipped
  232 slots and reported displayed `60.0 FPS` with generated `60.5 FPS` as
  measured lab output, not 90 displayed FPS. Only a local Windows host smoke
  exists; other hardware/VM measurements are pending (`TEST_RESULTS.md` section
  10.23).
- **Game FPS Monitor (2026-12-30) measures real Present-call cadence only, not
  GPU frame time or display scanout.** The service-owned ETW real-time session
  `HyperDriveXFpsMonitor` consumes event-ID-filtered `Microsoft-Windows-DXGI`
  (`Present_Start`, `PresentMultiplaneOverlay_Start`) and
  `Microsoft-Windows-D3D9` (`Present_Start`) events, ignores
  `DXGI_PRESENT_TEST`, and aggregates per-PID Present timestamps over a rolling
  2000 ms window (max 256 processes, max 4096 timestamps per process, stale
  prune 10 s; average FPS, average frame interval, and 1% low from the slowest
  1% of intervals require at least 2 samples). It starts only on explicit
  `Start FPS monitor`, polls about once per second only while the Game
  Optimizer tab is active/connected/running without an in-flight request, and
  stops on Stop, tab leave, disconnect, window close, or service shutdown. Only
  applications presenting through DXGI (D3D10/11/12) or D3D9 are visible;
  Vulkan, OpenGL, captured/overlay content, and some exclusive/protected paths
  can be missing or undercounted. There is no injection, hooking, frame
  generation, or anti-cheat bypass, and no FPS value is invented (missing data
  is shown as `measuring`). ETW real-time sessions require the LocalSystem
  service account or an elevated administrator; non-Windows platforms and
  failed starts return an honest `fps_monitor_unavailable` error. The primary
  host verified non-elevated failure behavior (`access denied (error 5)`), the
  no-session/no-leak cleanup, unit-tested aggregation, and the desktop card
  smoke (`TEST_RESULTS.md` section 10.24). Later-pass 2026-12-30: the disposable
  VM verified the LocalSystem positive path (real presents for four processes,
  `malformed=0`, clean stop/no leaked session, no auto-start after service
  restart) and the VM desktop showed live process readings with UI Start/Stop
  and tab-leave cleanup (`TEST_RESULTS.md` section 10.25). Still unverified or
  unmeasured: a real game's FPS, PresentMon comparison, ETW CPU/memory
  overhead, and Vulkan/OpenGL/protected/overlay paths; Present-call cadence is
  not GPU frame time or display scanout.

## 2. Windows service, desktop, and installer

- Installer ACL design: the data directory grants local `Users` read/execute and
  `control.token` is readable by `Users` so the desktop app (running as the
  logged-in user) can connect. Any local user who can read that token can issue
  control commands to the service, including I/O on an unlocked vault or the
  active remote connection. There is still no per-user authorization, but the
  control server now rejects non-loopback bind addresses itself, bounds
  concurrent connections (default 16; saturated clients get a busy
  `AuthResponse` and close), and rate-limits invalid tokens per peer and
  globally (default 5 per peer/60 s and 32 global/60 s, tracking at most 64
  peers). Valid tokens always bypass the limiter, loopback peers all share
  `127.0.0.1`, and a leaked valid token is not rate-limited; treat the control
  API as same-machine trusted, not multi-user safe. (2026-12-21 later pass: the
  disposable VM confirmed fresh service-created `control.token` and
  `identity.dpapi` inherited `Users:(I)(RX)` from the data directory; the
  installer now re-applies explicit post-start ACLs so the token is
  `Users:R` and the DPAPI files are `SYSTEM`/`Administrators` only, verified on
  the VM: `control.token` = Administrators/SYSTEM `(F)` + Users `(R)` and
  `identity.dpapi` = Administrators/SYSTEM `(F)` only, no inherited ACEs
  (`vault.key.dpapi` absent, branch unverified; `TEST_RESULTS.md` sections
  10.17-10.18).)
- `HyperDriveXService` has only been run with `--console` as the current
  non-admin user; SCM installation/start, LocalSystem DPAPI custody, and service
  ACLs are unverified. Current-user DPAPI data is not portable to another user
  or machine; a service installed later as LocalSystem cannot decrypt files
  protected by a regular user and vice versa. (2026-12-21 later pass: on the
  disposable test VM, `install-service.ps1 -DriverBridge` registered
  `HyperDriveXService` as LocalSystem auto-start, but the first `Start-Service`
  failed with `1066`/`1`/event `7024` before any runtime file was written
  because `Options::parse` rejected the SCM-supplied service-name `argv[0]`.
  The parser fix and `service-error.log`/Event Log diagnostics are local and
  pending VM re-verification; LocalSystem DPAPI custody and service start/ACL
  behavior remain unverified. `TEST_RESULTS.md` section 10.15.) Later-pass
  update (2026-12-21): after `b9d8b84`, `installer\install-service.ps1
  -DriverBridge` left `HyperDriveXService` `Running`/`Automatic` as LocalSystem
  on the disposable VM; `service.log` records runtime init, a new DPAPI
  identity `9cbdca2a93a71cafa011079dd88db167`, control API
  `127.0.0.1:47610`, bridge loop start, and `opened driver
  ROOT\HYPERDRIVEVMD` (ABI v1, driver 0.3.0, max 256 blocks, 64 in flight,
  capabilities `0xF`). Still unverified: control-API status/bridge counters,
  live pending/state polls, DPAPI unprotect/identity persistence across service
  restart, effective service/data-directory ACLs, SCSI/disk operations, Driver
  Verifier, and uninstall/reinstall (`TEST_RESULTS.md` section 10.16;
  disposable-VM test-only signing). Second later-pass update (2026-12-21): on
  the same disposable VM, control-API `status` succeeded (`driver_bridge_active:
  True`, driver 0.3.0, ABI 1, max_inflight/queue_depth 64, no `last_error`) and
  a service restart kept the same DPAPI identity/fingerprint with no new
  identity line while reopening the driver (`TEST_RESULTS.md` section 10.17).
  Effective ACL capture found `control.token` and `identity.dpapi` inherited
  `Users:(I)(RX)` from the data directory; the installer now re-applies explicit
  post-start ACLs, and a VM rerun confirmed Administrators/SYSTEM `(F)` +
  Users `(R)` on `control.token` and Administrators/SYSTEM `(F)` only on
  `identity.dpapi`, no inherited ACEs (`vault.key.dpapi` absent, branch
  unverified; `TEST_RESULTS.md` section 10.18). Steady-state phone-driven
  IOCTL/SCSI runtime, `CONFIGURE_DEVICE`, disk appearance/I/O/flush/UNMAP,
  Driver Verifier, uninstall/reinstall, and benchmarks remain unverified.
- Not yet hardened or complete in the service/runtime (from the audit):
  - Heartbeats are enabled in the live client (`Timeouts::default()`: 2 s
    interval / 10 s timeout) and the service loop calls `maintain_connection()`
    each tick. On transport loss or heartbeat timeout the connection stays
    registered as suspended; the next operation/maintenance lazily opens pinned
    TLS 1.3 and resumes the same HDP session with `SESSION_RESET` + bootstrap.
    An operation already in flight when the transport fails returns an honest
    error without hidden resubmission; a rejected reset is terminal and dropped.
    Reconnect remains lazy (no background dialer), still single in-flight, and
    is covered only by loopback tests on this host, not a real phone/field
    disconnect. Each maintenance pass reads with a 5 ms timeout; idle overhead
    over long periods is unmeasured.
  - Control-server limits are process-level and loopback-tested only:
    `ControlServer::start`/`start_with_config` reject non-loopback bind
    addresses before binding, cap concurrent connections/threads (default 16;
    a saturated connection receives `AuthResponse { ok: false, error: "control
    server busy: too many concurrent connections" }` and closes), and limit
    invalid tokens per peer IP and globally (defaults 5 per peer and 32 global
    per 60 s, 64 tracked peer buckets, fixed window). Valid tokens are accepted
    first and never reset/extend failure windows; malformed auth JSON is not
    counted. All loopback clients appear as `127.0.0.1`, so the per-peer budget
    is effectively host-wide; there is no per-user authorization or protection
    for a leaked valid token, and limiter state is in-memory (reset on service
    restart).
  - The driver bridge had never exchanged an IOCTL with a real driver before
    the 2026-12-21 VM pass (only pure tests, the host C harness, and a
    missing-device smoke). It now exposes
    live diagnostics through `StatusReport.driver_bridge` /
    `driver_bridge_active` and completes salvageable truncated packets
    (first 16 bytes present with a nonzero request ID) with `INVALID_REQUEST`;
    packets shorter than 16 bytes or with request ID 0 are logged and dropped
    because no driver queue slot can be resolved. (2026-12-21 later pass: on
    the disposable VM the service opened `ROOT\HYPERDRIVEVMD` and completed
    `GET_VERSION` (ABI v1, driver 0.3.0, max 256 blocks, 64 in flight,
    capabilities `0xF`); steady-state `GET_PENDING_REQUEST`/
    `QUERY_DEVICE_STATE`, `CONFIGURE_DEVICE`, completion, and SCSI runtime
    remain unverified; `TEST_RESULTS.md` section 10.16.) Later-pass update
    (2026-12-21): control-API `status` reported `driver_bridge_active: true`
    with driver 0.3.0/ABI 1/limits 64, and a service restart kept the same
    DPAPI identity/fingerprint while reopening the driver (`TEST_RESULTS.md`
    section 10.17); active phone-driven polling, `CONFIGURE_DEVICE`, completion,
    and SCSI runtime remain unverified. Later-pass update (2026-12-21): the VM
    rerun of the installer's post-start ACL step confirmed `control.token` =
    Administrators/SYSTEM `(F)` + Users `(R)` and `identity.dpapi` =
    Administrators/SYSTEM `(F)` only, no inherited ACEs (`vault.key.dpapi`
    absent; section 10.18); steady-state phone-driven polling,
    `CONFIGURE_DEVICE`, completion, and SCSI runtime remained unverified then.
    Later-pass update (2026-12-30): on the disposable VM the bridge opened
    driver 0.3.1, configured 2,621,440 blocks read-write, completed real SCSI
    I/O and UNMAP with `failed_requests=0` against the test-only simulator, and
    passed GPT/NTFS persistence, ReTrim, `chkdsk`, and concurrent-copy hash
    checks (`TEST_RESULTS.md` sections 10.26-10.27); Driver Verifier, hard
    power-cut, mid-I/O disconnect/cancel/saturation, uninstall/reinstall
    cleanup, and hostile-completion paths remain unverified.
  - Vault creation with `password: None` and `use_dpapi: false` needs validation
    review (falls back to DPAPI mode instead of returning a parameter error);
    the desktop UI always selects a mode explicitly.
  - `ready.total_blocks.max(1)` in runtime status handling can mask a zero
    capacity error.
- Desktop app (`eframe`/`egui` 0.38, redesigned, `wgpu`/DirectX 12 on Windows):
  - Has 11 unit tests plus launch/close smoke; there is no automated UI
    integration test against a live service/phone, and the rendered appearance
    of the new light/dark palette and layout in a real window is not verified
    beyond launching successfully. (2026-12-30 later pass: 26 desktop unit
    tests — 5 `frame_lab`, 8 `phone_resources`, 13 main — and local automated
    UI smoke confirmed the dark/light custom palette and theme toggle, Game
    Optimizer/Frame Lab rendering and metrics, and Phone Resources browse/
    compress/decompress/cache/select/delete-confirm on temporary PC folders.
    `apply_theme` now writes the custom visuals to both egui theme slots and
    pins the explicit theme, fixing standard widgets reverting to default
    light visuals under an OS light theme. There is still no automated UI
    integration test against a live service or real phone, and the smoke
    covered this host only; `TEST_RESULTS.md` section 10.23.)
  - On Windows the wgpu instance is restricted to DirectX 12 (with WARP
    software fallback) to avoid OpenGL and Vulkan driver issues; the earlier
    `glow` build failed on the disposable RDP/Hyper-V VM with
    `egui_glow requires opengl 2.0+.` (VM display adapters expose OpenGL 1.1
    only), while an unrestricted wgpu build crashed in a local Intel Vulkan
    driver (`igvk64.dll`). The wgpu/DX12 build passed local build/tests and a
    launch/close smoke; launching it on the VM is still pending
    (`TEST_RESULTS.md` section 10.19).
  - The iSCSI Target tab and the generated `iscsicli` attach commands are
    unit-tested as text/state helpers only; they have not been executed in an
    elevated prompt here, and the tab warns that real Windows Initiator/NTFS
    use is unverified by this build environment.
  - The Gaming Mode tab's does/does-not list and install/play checklist are
    guidance only; they cannot make the unverified driver work and are not a
    performance guarantee. (2026-12-30 later pass: Gaming Mode is now the
    latency preset inside the Game Optimizer section, alongside the
    PC-local experimental Frame Generation Lab; see §1 for both features'
    limits.)
  - Phone Resources runs PC-side copy/gzip/cache/delete operations against an
    explicitly selected path and requires a valid path relative to that root;
    it does not integrate with the driver, iSCSI, or phone app protocol and
    has not been exercised on a mounted phone disk. Frame Generation Lab uses
    its own canvas only, works disconnected from the service, and is not a
    game-overlay or external-game feature (`TEST_RESULTS.md` section 10.23).
  - Later-pass note (2026-12-30): desktop now has 30 unit tests (adds
    `fps_monitor` 4 and updates the Game Optimizer card/wake lifecycle; 415
    workspace tests pass). Local release UI smoke against a non-elevated
    console service rendered the `Game FPS Monitor (ETW present cadence)` card
    with `IDLE` and disabled Start when no status was available; no live
    positive FPS rows were verified. The unconditional 150 ms repaint loop was
    removed in favor of scheduled wakes (auto-refresh, FPS polling/retry,
    FrameLab repaint, worker/Phone Resources events), and disconnect/window
    close performs a best-effort monitor stop with a 500 ms wait before worker
    exit. No live-service/real-game desktop FPS integration test exists
    (`TEST_RESULTS.md` section 10.24).
  - Secrets are zeroized on clear/drop/token auth, but diagnostic/log clipboard
    exports intentionally contain service logs and status and should be shared
    with care.
- `windows/connection` handles one in-flight operation per connection (no
  pipelining) and reconnect is lazy on the next operation/maintenance pass; the
  TLS exporter AUTH key is derived into `Zeroizing<[u8; 32]>` and the pinned
  client/endpoint/fingerprint are owned by `PinnedConnection` for reset
  reconnect. `windows/transport` adaptive bearer selection/migration is a
  tested sans-I/O core but is not wired into the service.
- The legacy `Service` API (`hyperdrive_service::legacy::Service` in
  `windows/service/src/legacy.rs`) and `hyperdrive-bridge` contract crate are
  kept for compatibility/tests but are not the live service path.
- Installer scripts (`install.ps1`, `installer/*.ps1`) are only parser- and
  non-admin-guard-checked. Installer binaries are not code-signed; there is no
  update mechanism, no production signing, and no rollback story. (2026-12-21
  later pass: `driver\install-driver.ps1` and
  `installer\install-service.ps1` were executed elevated on the disposable
  test VM; driver install succeeded, while service registration succeeded and
  first start failed on the SCM `argv[0]` parser bug now fixed locally. Full
  `install.ps1` end-to-end execution and re-verification remain pending;
  `TEST_RESULTS.md` sections 10.14-10.15.)
- The root `install.sh` is now a safe POSIX local build/test helper only; it
  does not install anything on Windows or Linux. The foreign Polygate script
  that previously occupied that path is quarantined as `.txt` and must not be
  run (`installer/quarantine/README.md`).

## 3. Loopback iSCSI target (`windows/iscsi` + service/desktop integration)

- **Real-initiator coverage is user-reported, not reproduced here.** Locally
  all evidence comes from in-house loopback initiator harnesses: 61 crate tests
  against a mock backend and 5 service integration tests against a loopback HDP
  phone harness. A user field run on 2026-12-19 supplied `service.log` +
  diagnostics showing the real Windows iSCSI Initiator logging in/out over ADB
  forwarding (active 1 GiB session, `logins=3`, `logouts=2`, 41,326 SCSI
  commands, 27,721 reads, 13,222 writes, 2 flushes, zero rejected logins, zero
  protocol errors) and reports Disk Management/GPT/NTFS plus installing and
  launching Counter-Strike 1.6 from the disk. Raw Disk Management/`Get-Disk`/
  NTFS output, TRIM/UNMAP (`unmaps=0`), read-only export, disconnect/reconnect
  mid-volume, Wi-Fi/USB tethering, SCM installation, and any storage benchmark
  remain unverified. The reported "106+ FPS" is anecdotal game-runtime
  evidence, not a throughput/IOPS/latency measurement. Windows may issue SCSI
  commands or timing patterns the tests do not cover.
- **`allocated_blocks` in diagnostics is a connect-time snapshot.**
  `windows/translator` captures `allocated_blocks` from the HDP bootstrap
  `Capacity` response into `ReadyInfo`, and the service reports that cached
  value; it is not refreshed while connected. The field run still showed
  `allocated_blocks=0` after ~1.46 GB written. Treat it as a connect-time
  snapshot (reconnect or read phone counters for current allocation), not live
  usage.
- **No authentication; loopback-only trust boundary.** Only `AuthMethod=None`
  is accepted — there is no CHAP. While the target is enabled, any local
  process/user that can reach `127.0.0.1:3260` can log in and issue SCSI
  commands (subject to the phone's read-only/TRIM policy and the optional
  `iscsi_read_only`). CRC-32C header/data digests are integrity checks, not
  authentication. Keep the target disabled when not in use.
- **Single-session, sequential model; no performance claims.** Each session
  negotiates `MaxConnections=1` and the intended use is one Windows loopback
  session on the service's single paired-phone connection. SCSI commands
  execute sequentially per connection, and every backend operation holds the
  shared HDP connection mutex while the underlying `windows/connection` does
  one in-flight operation. No MPIO/failover, no iSER/RDMA, no iSCSI boot, no
  persistent reservations, no ERL > 0 recovery, and no write-back cache in the
  target (reads/writes go straight through; `SYNCHRONIZE CACHE` flushes).
  Throughput, IOPS, latency, and CPU/memory cost are unmeasured.
- **Partial-write risk.** Large SCSI writes are split into remote HDP requests
  at phone/HDP limits; a multi-chunk write that fails part-way can leave
  earlier chunks persisted even though the SCSI command returns CHECK
  CONDITION.
- **CLI overrides are not persisted.** `--iscsi` and `--iscsi-bind` only affect
  the current console run; persisting `iscsi_enabled` requires the control API
  (`SetIscsi`) or editing `config.json`. If boot-time listener start fails, the
  service still starts and reports the error in `iscsi.error` /
  `IscsiStatus.error`.
- **Unverified Windows environment behaviour.** Firewall/loopback interaction,
  `MSiSCSI` service startup policy, SCM-installed service behaviour, Wi-Fi/USB
  tethering, and behaviour while the phone disconnects mid-mount are unverified
  outside the field run and in-house NOT READY / unit-attention tests. The
  field run used a console-mode service over ADB forwarding, not an
  SCM-installed service or Wi-Fi/tethering. The separate `HyperDriveVmd` driver
  path remains unverified; the iSCSI path needs no test-signed driver and no
  Secure Boot change.

## 4. Windows kernel driver (`HyperDriveVmd`)

- **Unverified build (original audit state; see later-pass updates below):**
  C sources (`driver.c`, `scsi.c`, `service.c`) were only compiled with MSVC
  `/c /W4 /WX` against hand-written stub WDK headers. At that point real WDK
  headers, `storport.lib` linking, Inf2Cat, and signing had never run. Later
  passes built 0.3.0/0.3.1 with WDK `10.0.26100.0` and test-signed the package
  on a disposable VM (never production-signed).
- **2026-12-20 VM update (still unverified):** a disposable Windows 11 VM now
  has VS 2022 Build Tools, Windows SDK `10.0.26100.0`, WDK `10.1.26100.6584`,
  the `WindowsKernelModeDriver10.0` toolset, and Spectre-mitigated runtimes.
  The first `build-driver.ps1` run reached MSVC but failed with
  `C1083: ntddk.h`; MSBuild evaluated `WDKBuildFolder=10.0` while the WDK
  targets are installed under `build\10.0.26100.0`, so the WDK imports were
  skipped. `build-driver.ps1` was updated to discover the installed build
  folder and pass `WDKContentRoot`/`WDKBuildFolder` to MSBuild. A second VM run
  (`04c4f65`) got past the include failure but failed in
  `WindowsDriver.common.targets` with `MSB4086` on empty
  `TargetPlatformVersion_CO`: PowerShell 5.1 stripped the trailing backslash
  from the passed `WDKContentRoot`, so `WindowsDriver.Default.props` was
  skipped. The script now passes a doubled trailing backslash (verified only
  with a local PowerShell 5.1 + MSBuild argument probe, not a full build). A
  third VM run after `d916fab` imported the WDK props but failed in
  `ValidateDriverProperties` claiming no WDK for target version `10.0.26100.0`,
  because the project's shorthand `WindowsTargetPlatformVersion=10.0` made the
  `MatchingWdkPresent` header check look under `Include\10.0\km\` before VS
  expanded the version. The stale property was removed from
  `HyperDriveVmd.vcxproj` so the WDK resolves the full installed SDK/WDK pair
  (ordering verified only with local MSBuild probes of the official WDK props),
  and the corrected project has not been rerun on the VM. At that point there
  was still no real WDK-linked `.sys`, no Inf2Cat `.cat`, and no install/test
  evidence. A fourth VM run after `0b03d3a` compiled and linked
  `HyperDriveVmd.sys`, and WDK Inf2Cat/DrvCat generated and stamped
  `HyperDriveVmd.cat` under `artifacts\driver\Release\x64\HyperDriveVmd\`, but
  `build-driver.ps1` exited 1 before verifying the package: 32-bit MSBuild
  logged `Unable to load DLL 'x86\InfVerif.dll'` (while returning 0), the
  script looked for the catalog outside the WDK `PackageDir`, and its direct
  Inf2Cat fallback used invalid `/os:10_X64,10_ARM64`. The script now prefers
  amd64 MSBuild, fails on INF verification exceptions in its MSBuild file log,
  verifies/hashes the WDK package folder, stops overwriting the stamped INF,
  and uses `10_x64`/`Server10_arm64`; install/sign discovery requires complete
  packages with sibling `.sys`/`.cat`. The corrected scripts have not been
  rerun on the VM, so clean build exit, recorded artifact hashes, signing,
  installation, and runtime tests remain unverified (`TEST_RESULTS.md` section
  10.3). A fifth VM run after `90d749d` completed the unsigned Release|x64
  build with exit 0: amd64 MSBuild logged no `INF verification exception`,
  Inf2Cat reported `Signability test complete. Errors: None Warnings: None`,
  and the package under `artifacts\driver\Release\x64\HyperDriveVmd\` was
  `HyperDriveVmd.sys` 22528 bytes SHA256
  `077425E07B53D39548BC6A92541C50689CA07B84FE0B262E969DC7DD1D88FEE2`,
  stamped `HyperDriveVmd.inf` 2413 bytes SHA256
  `FCA49D89859275169A1BAD6C9CE8B35816F63D6086E6E336D657DD542CA3B494`,
  `HyperDriveVmd.cat` 1322 bytes SHA256
  `0B5460D27A33261A40A370A383C7C1F43BB1394AD8DCFA5FAAE8689FC19AA952`.
  The package is unsigned; `dumpbin /imports`/headers capture, test signing,
  Secure Boot changes, installation, Driver Verifier, and runtime tests remain
  unverified (`TEST_RESULTS.md` section 10.4).
- **Later-pass binary inspection (2026-12-20):** the same unchanged VM package
  (`HyperDriveVmd.sys` SHA-256
  `077425E07B53D39548BC6A92541C50689CA07B84FE0B262E969DC7DD1D88FEE2`,
  inspected after pulling `a815276` without rebuilding) is `8664 machine (x64)`
  with `10.00` OS/image/subsystem versions and native subsystem.
  `dumpbin /imports` listed only `storport.sys` (`StorPortInitialize`,
  `StorPortNotification`, `StorPortExtendedFunction`,
  `StorPortSetDeviceQueueDepth`) and `ntoskrnl.exe` (`KeReleaseSpinLock`,
  `KeAcquireSpinLockRaiseToDpc`, `KeInitializeSpinLock`); no NDIS, WDF,
  WinSock, or TLS imports appeared. `Get-AuthenticodeSignature` reported
  `Status: NotSigned` with an empty `SignerCertificate` for both `.sys` and
  `.cat`. These are static binary facts only: signing, VM snapshot/Secure Boot
  changes, test signing, installation, Driver Verifier, and runtime behavior
  remain unverified (`TEST_RESULTS.md` section 10.5).
- **Test-signed catalog in disposable VM (2026-12-21):** the operator disabled
  Secure Boot in Azure and enabled test signing (`testsigning Yes`,
  `Confirm-SecureBootUEFI` `False`), then `sign-driver-test.ps1` created a
  disposable test certificate (thumbprint
  `6757CFE95F9512E6A6348F3A19DA8F1EEC489F78`), trusted it in machine `Root`
  and `TrustedPublisher` via `certutil`, and signed the catalog.
  `signtool verify /pa /v` reported `Successfully verified` (0 warnings, 0
  errors) for the signed catalog (2664 bytes, raw file SHA-256
  `DAAB26B1B0EA89F0C9F1183807037973060CFD4197BA3B392840616C54A3D20C`;
  `Get-AuthenticodeSignature` `Valid`; `signtool`'s `Hash of file (sha256)`
  line is a different value, not the raw file hash).
  This is **test-only, non-production signing** for a disposable VM; driver
  installation, Driver Verifier, and runtime behavior remain unverified
  (`TEST_RESULTS.md` sections 10.9 and 10.10).
- **Install attempt and installer fix (2026-12-21 later pass):** the elevated
  VM run staged `HyperDriveVmd.inf` as `oem12.inf` successfully, but
  `UpdateDriverForPlugAndPlayDevicesW` failed for `ROOT\HYPERDRIVEVMD` with
  `-536870389` (`0xE000020B`, `ERROR_NO_SUCH_DEVINST` from `setupapi.h`).
  The old installer did not create the root-enumerated devnode before binding.
  `install-driver.ps1` was updated to create it with
  `SetupDiCreateDeviceInfo` + `DIF_REGISTERDEVICE` when the update API reports
  no such device, then retry. Local parse and C# compilation succeeded; rerun
  on the disposable VM is still pending (`TEST_RESULTS.md` section 10.11).
- **Misnamed root node (2026-12-21 later pass):** the first fixed rerun
  created a node under a `SCSIAdapter`-based root ID because the class name was
  passed as `DeviceName` instead of root device ID `HYPERDRIVEVMD`; binding
  succeeded on the hardware-ID match, but no `ROOT\HYPERDRIVEVMD\0000`
  instance was present. The installer now uses `HYPERDRIVEVMD`, removes
  mis-enumerated instances matching the hardware ID, then binds. VM rerun is
  pending (`TEST_RESULTS.md` section 10.12).
- **Stale in-session helper and misnamed node evidence (2026-12-21 later
  pass):** the next rerun failed before cleanup because the same PowerShell
  session still held the older `HyperDriveDeviceApi` type and lacked
  `FindPresentInstancesByHardwareId`. `pnputil /enum-devices /class
  SCSIAdapter` then confirmed the misnamed node `ROOT\SCSIADAPTER\0000`
  (`HyperDrive X Virtual Disk Adapter`, `Status: Started`, driver `oem12.inf`),
  while no `ROOT\HYPERDRIVEVMD*` device existed. The helper class was renamed
  `HyperDriveDeviceApiV2` so a newly pulled script compiles fresh in an old
  session. VM rerun is pending (`TEST_RESULTS.md` section 10.13).
- **Test-signed driver installed and started (2026-12-21 later pass):** the
  following rerun removed misnamed `ROOT\SCSIADAPTER\0000`, created
  `ROOT\HYPERDRIVEVMD\0000`, bound the test-signed `oem12.inf` package, and
  reported `status=OK` / `Status: Started` with `Driver Name: oem12.inf`.
  `Get-PnpDevice` showed `Problem: CM_PROB_NONE` (`TEST_RESULTS.md` section
  10.14). Disposable-VM test signing only; service install/bridge, SCSI/IOCTL
  runtime, Driver Verifier, and uninstall/reinstall remain unverified.
- **Runtime still unverified at that point (driver is installed/bound/started
  per the bullet above, but SCSI/IOCTL behavior was then untested):** SCSI
  behaviour, IOCTL exchange, PnP/power handling, surprise removal,
  timeout/abort/reset, and Driver Verifier/HLK results were unknown. Exact MODE
  SENSE/VPD coverage required by Windows 10/11 was unconfirmed. Later-pass
  update (2026-12-21): the service has now opened the installed adapter and
  completed `GET_VERSION` over the real bridge IOCTL (`TEST_RESULTS.md` section
  10.16); the remaining SCSI/IOCTL runtime items were still unverified at that
  point. Later-pass update (2026-12-30): the normal path passed GPT/NTFS
  persistence, TRIM/UNMAP, post-trim I/O, `chkdsk`, and concurrent-copy hash
  checks against the test-only simulator on the disposable VM
  (`TEST_RESULTS.md` sections 10.26-10.27); PnP/power handling, surprise
  removal, timeout/abort/reset, Driver Verifier, and HLK remain unverified.
- Design limits of the driver: 64-slot FIFO queue (no shared-memory ring, tagged
  queuing, or per-CPU queues), 4096-byte logical sectors only (no 512-byte
  mode), no power-policy queue handling beyond completing flush/power SRBs, and a
  semantically invalid completion fails the SRB with ABORTED COMMAND while the
  service only logs the IRP failure. The 64-slot state machine has only been
  exercised by a host-side stub harness (327 checks); Storport concurrency,
  cancel/reset races, and Driver Verifier behaviour remain unverified.
- No Microsoft-signed driver package exists. Test signing is restricted to a
  disposable VM; users must never disable Secure Boot or driver signature
  enforcement on a primary machine.
- As of the earlier audit, `driver/build-driver.ps1`, `install-driver.ps1`,
  `sign-driver-test.ps1`, and `uninstall-driver.ps1` had never run elevated
  with a WDK installed. Later-pass update (2026-12-21): on the disposable VM,
  build, test signing, and `pnputil` staging have now run elevated; binding
  failed with `0xE000020B` because the root-enumerated devnode was not created,
  and the installer fix awaits VM rerun. Runtime verification and uninstall
  remain unverified (`TEST_RESULTS.md` section 10.11). Later-pass update
  (2026-12-21): the test-signed package did install and start as
  `ROOT\HYPERDRIVEVMD\0000` (`TEST_RESULTS.md` section 10.14); SCSI/IOCTL
  runtime, Driver Verifier, and uninstall/reinstall remain unverified.
  Another later-pass update (2026-12-21): `installer\install-service.ps1
  -DriverBridge` started `HyperDriveXService` as LocalSystem and its bridge
  opened the driver/`GET_VERSION` (`TEST_RESULTS.md` section 10.16); full
  elevated `install.ps1`, runtime SCSI/I/O, Driver Verifier, and uninstall/
  reinstall remain unverified. Another later-pass update (2026-12-21):
  control-API `status` returned bridge active/driver 0.3.0/ABI 1/limits 64,
  and a service restart kept the same LocalSystem DPAPI identity/fingerprint
  while reopening the driver; VM ACL capture showed inherited `Users:(I)(RX)`
  on fresh `control.token`/`identity.dpapi`, with installer post-start ACL
  tightening then verified on the VM: Administrators/SYSTEM `(F)` + Users `(R)`
  on `control.token` and Administrators/SYSTEM `(F)` only on `identity.dpapi`,
  no inherited ACEs (`vault.key.dpapi` absent; `TEST_RESULTS.md` section 10.18).
- **2026-12-30 later-pass (disposable VM, test-signed 0.3.1 only):** the real
  Windows storage stack now works for the tested path: WDK `10.0.26100.0`
  Release|x64 build clean, test-only signing with disposable certificate
  `76DF2EA267FA305341397C93C45F47F2EB91272D`, install as `oem14.inf` after a
  `pnputil` timeout (`481`) and clean reboot (`ROOT\HYPERDRIVEVMD\0000`,
  `Status=OK`, `ProblemCode=0`), 10 GiB GPT/NTFS `E:` (`HDXTest`), persistent
  pre-existing file hash across the clean reboot/driver replacement, and real
  `Optimize-Volume -ReTrim` (100%; bridge `failed_requests=0`; backend
  allocation `17968 -> 9777` blocks after simulator restart/reconnect;
  `TEST_RESULTS.md` sections 10.26-10.27). `HyperDriveVmd` 0.3.0 had failed TRIM
  with `StorageWMI 43022`; commit `10749dd` added SCSI VPD page `0xB2` and
  `READ CAPACITY(16)` LBPME/LBPRZ and bumped to 0.3.1. **Remaining driver
  limitations/unverified items:** Driver Verifier; hard power-cut durability
  (only a clean reboot was tested); mid-I/O disconnect/timeout, cancel/abort,
  service stop/restart under load, and queue saturation/in-flight observation;
  surprise removal and PnP power transitions; T1/T6-T11 uninstall/reinstall
  cleanup (old `oem12.inf` is still staged); production signing/attestation/
  HLK; real phone/APK/Keystore custody (backend was the test-only simulator
  with plain-file keys); and any throughput/latency benchmark. The driver
  device ACL is still unverified, and the driver is not production-ready.

## 5. Android

- A normal Android app cannot emulate USB mass storage. HyperDrive does not
  claim otherwise. Supported data paths are IP-based (Wi-Fi/Ethernet, USB
  tethering, ADB forwarding); Bluetooth remains control-only/planned.
- This Windows host has no Android SDK/NDK, Android app Gradle build, or
  attached device/emulator evidence. The earlier debug APK build, 7 JUnit tests,
  and host-JVM JNI smoke were done on Linux and are not reproduced here; on
  2026-12-20 the standalone `protocol/jvm-conformance` Kotlin/JVM harness did
  run locally with OpenJDK 17.0.19 and the checked-in Gradle wrapper 9.8.2
  (28 vectors PASS; `TEST_RESULTS.md` §9). A CI workflow
  (`.github/workflows/ci.yml`, added 2026-12-20) defines JVM-conformance and
  Android debug unit tests/debug-APK jobs, but has not run on GitHub-hosted
  runners yet. The user reports building the latest APK in GitHub Codespaces
  and running it on a physical phone; the field-run `service.log` shows pairing
  and an `ACTIVE` HDP connection via ADB forwarding, but no raw Gradle/APK log
  or device screenshots were supplied. The latest Kotlin UI edits are
  therefore still uncompiled on this host.
- Format-v2 at-rest encryption is implemented and tested in
  `android/storage-engine` (including optional external rollback-anchor APIs
  and whole-store rekey in the core). The `android/jni` boundary now exposes
  encrypted create/open (`nativeOpenServerEncrypted`) plus encrypted/key-epoch/
  format-version status getters, and the app creates/opens new format-v2 stores
  with a Keystore-wrapped random volume key (`VolumeKeyStore`). This Kotlin/Java
  wiring is uncompiled and device-untested here. Existing legacy plaintext-v1
  stores still open unencrypted with no automatic migration or mode fallback;
  anchor integration, rekey UI, and migration remain absent.
- Android gaps remaining in the source (the 2026-12-20 transport/JNI pass
  closed the serial-thread/IPv4-only/`SystemTime` and JNI panic/race/lint
  items; the later format-v2 JNI wiring pass added encrypted open/status and
  the volume-key flow):
  - **The latest Kotlin/Java edits are uncompiled on this host** (no
    Kotlin/Gradle/Android SDK): `MainActivity.kt` (edge-to-edge +
    `safeDrawingPadding`, custom light/dark palette, read-only forcing TRIM off,
    `StatusPill` transport errors, worker-thread polling/actions, sensitive
    clipboard on API 33+, Gaming guidance card, store-format/key-epoch rows and
    encryption/migration copy), `HyperDriveService.kt` (`effectiveAllowTrim =
    allowTrim && !readOnly`, encrypted open path, key zeroing in `finally`,
    erase key-clear/UUID rotation), `StorageFiles.kt` (format fields,
    checked-commit `rotateDiskUuid`), new `VolumeKeyStore.kt`, `NativeBridge.java`
    (38 native declarations), and `AndroidManifest.xml` (`adjustResize`). Treat
    them as written-but-unverified until Gradle builds and device tests pass.
  - `android/transport` now uses bounded concurrent per-connection workers
    (`MAX_CONCURRENT_CONNECTIONS = 16`), dual-stack wildcard binding (IPv6
    preferred, IPv4 same port when available, else IPv4 fallback), monotonic
    offer/host clocks, cancellable TLS/pairing reads, and prompt shutdown
    wake/join. Residual: only one active HDP session is served at a time
    (`session_gate`); additional paired clients wait and occupy connection
    slots. All evidence is loopback only (13 Rust tests); no phone/network
    validation exists here. (Later-pass note 2026-12-21: paired-client
    re-pairing prefix dispatch raised this to 15 tests: unit 3 + loopback 12;
    still loopback only, phone APK/VM verification pending.)
  - `android/jni` wraps all 38 `extern "system"` exports (21 host + 17
    transport) in `guard_jni`, converts Rust panics to Java
    `IllegalStateException` (`native panic: ...`) with safe defaults, and
    serializes host close against transport start/registration via the host
    lifecycle lock (transport entries are removed and shut down atomically).
    `nativeOpenServerEncrypted` validates an exact 32-byte volume key before
    touching the path, copies the JNI key into `Zeroizing<Vec<u8>>`, and never
    includes key bytes in errors; `nativeEncrypted`, `nativeKeyEpoch`, and
    `nativeStoreFormatVersion` read store status.
    `android/jni` mirrors workspace lints with `unsafe_code = "deny"` and
    explicit `#[allow(unsafe_code)]` on those 38 JNI wrappers only (rustc
    1.97.1 rejects `#[no_mangle]` under `forbid(unsafe_code)`). Residual: no
    real JVM/device invocation of any export, no NDK `.so`/APK rebuild here,
    no device Keystore/power-cut test, and panic containment covers Rust
    unwinds only (not aborts/UB/FFI misuse).
  - `HyperDriveService.kt` still performs some native calls on the main thread
    (`onStartCommand`/`openHost` path); the start button stays disabled when the
    capacity field is invalid even if an existing store could be opened;
    `PairingStore` drops
    `paired_at_ms` to 0; `StorageFiles` silently falls back to internal storage
    when external storage is unavailable (risking a second image with the same
    disk UUID); there is no `dataExtractionRules`, release build, R8/ProGuard,
    or signing config.
  - `IdentityStore` does not validate IV length/AAD binding or handle
    `KeyPermanentlyInvalidatedException`; the runtime path is untested on
    devices. `VolumeKeyStore` uses explicit version/IV/length checks and AAD
    binding, but is likewise uncompiled and untested on a device; its wrapped
    key can be lost if the Keystore key is invalidated, and the raw volume key
    is in app/native process memory while the store is open (raw `[u8; 32]`
    copies in `storage-engine` are not yet explicitly zeroized).
- No QR/SAS pairing, discovery, per-computer permissions, individual revocation
  UI, or active-session list. Pairing is a manual copyable `HDX1:` code with a
  120-second one-time token; the UI can only forget all paired fingerprints or
  stop the host. There is no free-space reserve enforcement (`StatFs`), SAF
  picker, or on-device power-cut test; a sparse capacity larger than free space
  can fail later when physical storage fills.
- The Android Keystore wraps the device identity bundle and, for new format-v2
  stores, the random volume key with AES-256-GCM; neither is a non-exportable
  Keystore TLS key, and Keystore may be software-backed on some devices. Legacy
  plaintext-v1 stores have no wrapped volume key.
- **Test-only virtual phone simulator (`tools/virtual-phone` /
  `hyperdrive-virtual-phone` and `scripts/virtual-phone.ps1`) is not Android.**
  It reuses the host-side Rust crates for local pairing/connect/remote-I/O
  testing and stores `identity.bundle` and `volume.key` as plain files in its
  data directory with no Android Keystore or Windows DPAPI protection and no
  special ACL hardening. Use disposable test directories only, never real user
  data, and do not treat it as a replacement for the Android app/APK, device
  Keystore, foreground-service, JNI/JVM/NDK, power-cut, or real-network tests.
  Auto-pair goes through the loopback control API and therefore requires a
  same-machine readable `control.token` (default `%ProgramData%\HyperDriveX`,
  `HYPERDRIVEX_DATA_DIR`, or explicit flags); cross-machine pairing is the
  manual `HDX1:` flow and must advertise a reachable `--advertise-host`/port.
  `--verify-io` checks one last-LBA FUA write, flush, readback, and UNMAP
  round-trip through the service control API (read-write + TRIM required), not
  NTFS, SCSI, driver, VM, reconnect, or performance behavior. The simulator and
  wrapper have only local loopback smoke evidence on this host
  (`TEST_RESULTS.md` section 10.21); on the disposable VM, a later same-VM
  loopback control-API run against the installed service established
  auto-pair/connect (`ACTIVE`) and one-LBA FUA write/flush/readback/UNMAP
  verification (section 10.22), but did not exercise the desktop UI or
  cross-machine pairing, real phone/APK/Keystore/JNI, `CONFIGURE_DEVICE`,
  driver/SCSI/disk/NTFS/I/O/Driver Verifier, VM restart recovery, or
  benchmarks, and the installed service binary was not confirmed rebuilt in
  that run. Using the simulator as Android CI/device or driver/SCSI evidence
  remains invalid.

## 6. Storage, encryption, and data safety

- Block store v1/v2 is tested only in Rust on host filesystems. No Android
  device power-cut, process-kill, or storage-full test exists.
- **Format v2 hardened nonce/checkpoint design (audit items #4/#5 fixed and
  tested in `android/storage-engine` tests):** nonces come from one monotonic
  store-wide sequence allocator reserved in 65,536-sequence batches and
  persisted/signed (HMAC-SHA256) in both superblocks before use; checkpoints
  are AES-256-GCM encrypted and AAD-bound to UUID/epoch/generation/txn/capacity/
  length/sequence; recovery takes the maximum high-water mark across
  authenticated superblocks, authenticated checkpoint slots, and decrypted
  journal payloads (including discarded tails).
- **External rollback anchor and rekey (implemented in `android/storage-engine`
  core, host-tested only):**
  - Optional anchored constructors (`create_with_anchor`/`open_with_anchor` and
    encrypted `*_with_anchor` variants) take a `RollbackAnchor`. Recovery
    requires the anchor record (`AnchorMismatch` when missing or for a foreign
    disk UUID), rejects a recovered `generation`, `last_txn`, or
    `nonce_high_water` lower than the anchored tuple (`RollbackDetected`), and
    forward-updates the anchor when the store is ahead. The service maps both
    errors to `INTEGRITY_ERROR`.
  - `AnchorFile` is a reference checksummed 84-byte `HDXANCH1` file with atomic
    temp+`sync_all`+rename replacement. It is **not a hardware root of trust**:
    it only helps while the anchor file is outside the attacker's rollback
    domain, and rolling back the store and anchor together is undetected. No
    Android Keystore/secure-element/TPM/remote anchor is integrated; the
    Windows vault, desktop app, and Android JNI/app do not use anchored APIs.
  - `rekey_with_key` / `rekey_with_password` rewrite all mapped blocks
    (including dirty overlay data and trim state) and a checkpoint into a
    same-directory temp file under epoch+1 with a fresh random salt/verifier
    and nonce reservation above the old persisted high-water mark, then
    atomically rename over the store; `PendingFile` removes the temp file on
    pre-rename failure; plaintext stores return `NotEncrypted` and invalid keys
    `Encryption` before mutation. This is a whole-file rewrite (requires free
    space in the same directory, no in-place rotation log), is not wired to the
    Windows vault/UI or Android, and has not been power-loss tested on a device.
  - **Residual rollback limitation:** whole-file rollback to an older coherent
    snapshot (both superblocks, checkpoints, and journal together) remains
    undetectable without an external trusted monotonic state; rolling
    superblocks back can also replay leftover records from an older generation's
    journal still on disk. Format migration (v1→v2) remains unimplemented;
    Android creates/opens encrypted v2 for new stores through JNI with a
    Keystore-wrapped volume key (uncompiled/device-untested here), while legacy
    plaintext-v1 stores still open unencrypted without automatic migration.
- `decode_txn` op-count allocation bomb is fixed and tested.
- `windows/encryption` `KeyHierarchy`/`Vault`/HKDF helpers moved to
  `windows/encryption/src/legacy.rs` and are exported only as
  `hyperdrive_encryption::legacy::{KeyHierarchy, Vault, KeyHierarchyError}`
  (no top-level re-export); `EncryptionEngine` and format-v2 helpers remain
  live at the crate root. The legacy helpers still implement `ZeroizeOnDrop`,
  and epoch keys are derived with RFC 5869 HKDF-SHA256 (fixed salt
  `HDX-DATA-KEY-SALT-V1`, info `HDX-DATA-KEY-V1 || epoch_le`). **This changes
  derived epoch keys compared with earlier SHA-256 builds**; these are
  in-memory/legacy helpers with no persisted derivation compatibility to
  preserve. `AuthKey`/`ClientAuth`/`ServerAuth`, identity bundles, and pairing
  offers/requests now zeroize key/token copies and redact them from `Debug`;
  `RemoteReadResult`/`VaultReadResult` redact `data`. Zeroization is
  best-effort memory hygiene (no guarantee against core dumps/swap or provider
  copies); `DeviceIdentity::private_key()` still returns an owned DER copy
  required by rustls, documented as wiped by the ring provider.
- Checkpoint slots are fixed size; heavy fragmentation returns `MetadataFull`
  while preserving journal data. The per-block in-memory map and linear
  allocation scan are not production-scale for large/full stores. TRIM does not
  hole-punch freed physical slots. Sparse capacity is not preallocation.
- Failed creation/rekey cleanup and write ordering: creation uses a
  `PendingFile` RAII guard that closes the file handle (needed on Windows) and
  removes a partial file on error before the durable commit; v2 creation writes
  checkpoint slot + `sync_data`, superblock A + `sync_data`, superblock B +
  `sync_all`, then stores the anchor (for anchored creation) before disarming
  the guard. Rekey uses the same guard for its temp file. Test-only
  fault-injection hooks (`file_io.rs`) cover failed/torn writes and failed
  syncs; they do not simulate real power loss. The server host still does not
  expose or run `flush()`/`checkpoint()` on shutdown/disconnect.
- Windows service vault defaults: 1 TiB max, 4 MiB journal, 1 MiB checkpoint
  slots, 1024 blocks per control I/O. The vault meta and `vault.hdx` live in
  `%ProgramData%\HyperDriveX\vault`; DPAPI-keyed vaults are bound to the
  protecting Windows account. Losing the key/password makes the vault
  unrecoverable, and checkpoint tampering limitations above apply.

## 7. Protocol

- Fixed and tested: `BlockWrite + BUSY`/`NOT_READY` no longer advances
  `highest_request_id` before storage accepts a write, so valid retries with the
  same request ID are accepted; pinned duplicate-cache entries are bounded by
  hard count/byte limits with `BUSY` backpressure (audit items #2/#3, covered by
  new session tests in `protocol/hdp/tests/session.rs`).
- Fixed in the 2026-12-19 HDP hardening pass (`protocol/hdp` 71 tests, 48
  session): handshake `ERROR` handling (`HandshakeRejected`, `AuthFailed`,
  `OpenRejected`, request-ID checks), AUTH challenge request-ID/replay checks,
  AUTH feature-bit config rejection and server HELLO/AUTH_RESPONSE checks,
  distinct exporter label vs transcript domain, `session_id`/zero/overflow
  sequence checks and terminal-state rejection, negotiated `max_payload`
  enforcement on reassembled `PARTIAL` logical payloads in both directions,
  `SESSION_RESET` accepted only in `SUSPENDED`, transient errors not cached
  (write retries re-execute under duplicate detection), and response-flagged
  `DISCONNECT`/client `ERROR` rejection.
- Fixed in the 2026-12-20 secret-hygiene pass (`protocol/hdp` 72 tests, unit 8):
  `AuthKey`/`ClientAuth`/`ServerAuth` implement `ZeroizeOnDrop`, `Copy` was
  removed from `ClientAuth`/`ServerAuth`, and client/server engines borrow
  configured keys for transcript/proof work. HDP wire format is unchanged.
- Residual protocol limits: the proposed AUTH transcript/design still awaits
  independent security review; `KeyHierarchy`/`Vault` remain separate
  in-memory/legacy helpers; no recovery execution, no discovery, no
  mDNS/Bluetooth, no multi-bearer migration; adaptive transport logic is
  sans-I/O only. Windows heartbeats are enabled and lazy `SESSION_RESET`
  reconnect is implemented/tested in loopback; AUTH runs only on a fresh
  session open, not repeated on reset. Pairing rate limiting
  is per-IP for the current offer: five failures from one address in 30 seconds
  block that address only (up to 64 tracked addresses), and five distinct
  addresses still invalidate the offer. Malformed, unsupported-version, and
  self-pairing requests now count as failures and are answered with their
  mapped status instead of `NoActiveOffer`; a distributed attacker with five
  addresses can still burn an offer. Independent review of the pairing design
  remains pending.
- Coverage-guided fuzz targets exist but only short smoke runs were done
  earlier; no sustained campaigns or session-sequence fuzzing. Kotlin/JVM
  conformance was run earlier on Linux and re-ran locally on 2026-12-20 via
  the checked-in Gradle wrapper 9.8.2 + OpenJDK 17.0.19 (28 vectors PASS;
  `TEST_RESULTS.md` §9). This is the standalone harness, not the uncompiled
  Android app; `.github/workflows/ci.yml` defines CI jobs for it but has not
  run on GitHub-hosted runners yet.
- HDP CRC32C is corruption detection only, not authentication.

## 8. Performance

- There are no throughput, IOPS, latency, CPU, RAM, battery, or recovery-time
  measurements for storage or transport on this build, and none for the
  loopback iSCSI target. The user's reported "106+ FPS" in Counter-Strike 1.6
  is anecdotal game-runtime evidence, not a storage benchmark. Later-pass
  2026-12-30: functional TRIM/I/O/chkdsk/concurrent-copy tests passed on the
  disposable VM with the test-signed driver and test-only simulator, but the
  individual operation timings and `robocopy` elapsed time are not benchmarks
  (`TEST_RESULTS.md` section 10.27).
- Wi-Fi/USB tethering/ADB add latency and failure modes; NTFS and applications
  may behave differently from a local disk. Windows behind the in-box iSCSI
  Initiator adds its own session layer and SCSI stack whose overhead is
  unmeasured.
- Queue depth in the driver is now a 64-slot FIFO (0.3.1; introduced in 0.3.0),
  and the iSCSI target
  accepts multiple connections, but the live service still drains one request
  at a time and `windows/connection` handles a single in-flight operation with
  no pipelining; iSCSI backend operations additionally serialize on the shared
  HDP connection mutex. Performance is expected to be modest; no optimization
  should be claimed without benchmarks. Cache/queue defaults and the service's
  reused request buffer / 250 ms idle state poll are unmeasured.
- Earlier Gaming Mode builds used a `thread::yield_now()` idle loop that kept
  one CPU core busy while enabled, connected, and idle. Later-pass note
  (2026-12-30): the bridge now requests a cooperative `thread::sleep(1 ms)`
  instead of 5 ms when Gaming Mode is enabled and a phone is connected, so
  there is no busy core; actual sleep granularity depends on Windows timer
  resolution. The latency benefit and CPU/battery cost are still unmeasured
  and must be benchmarked before any performance claim. The desktop's
  unconditional 150 ms repaint loop was also removed; scheduled wakes remain
  for auto-refresh/FPS polling/FrameLab/worker events.
- The 2026-12-30 Frame Generation Lab numbers are local lab-canvas
  measurements only: on this Windows host at 2x (30 source FPS, target 60 FPS)
  the lab reported displayed `60.0 FPS`, generated `30.0-30.2 FPS`, `6`
  skipped slots, and `347 us` average PC-CPU interpolation time over 947
  generated frames; at 3x (target 90 FPS on a 60 Hz display) it reported
  displayed `60.0 FPS`, generated `60.5 FPS`, and `232` skipped slots
  (latest-due-slot scheduling phase-locked onto intermediate sub-phases).
  These are not game FPS, not external-game frame generation, and not
  storage/transport/phone-GPU benchmarks; no general performance claim follows.
- The ETW FPS monitor's own CPU/memory cost while running is unmeasured and it
  runs only when explicitly started; there is no benchmark comparing its
  Present-call cadence readings with PresentMon or a game's built-in counter,
  and no evidenced performance claim is made from it.

## 9. Build and test environment

- No admin rights, WDK kernel headers, or Windows 11 VM on this host; no Android
  SDK/NDK or installed `gradle` command on this host (OpenJDK 17.0.19 and the
  checked-in Gradle wrapper 9.8.2 ran the standalone `protocol/jvm-conformance`
  harness — 28 vectors PASS — but not the Android app). `cargo fmt`, `clippy`,
  workspace tests, release
  build, service/desktop/iSCSI console smoke, driver stub compile and the
  327-check host harness are the verified local evidence (**375 Rust tests** as
  of 2026-12-21, including 72 `hdp`, 20 `encryption`, 16 `secure-transport`,
  7 `control-api`, 61 `windows/iscsi`, 5 `windows/connection`, 42 service, 55
  `android/storage-engine`, 15 `android/transport`, and 9 `android/jni`
  tests; the prior 367 summary's `windows/service` row omitted 6 pre-existing
  `src/main.rs` SCM-argument unit tests, and the 2 new `android/transport`
  loopback tests cover paired-client re-pairing during an active offer). The
  2026-12-20 Android format-v2 JNI wiring rebuild (service/desktop
  unchanged: `hyperdrive-service.exe` 2,899,968 bytes, SHA-256
  `9E880B82930BE22358E6A4E04BEA1A1FC91B05817964DF0556774B02593D5666`;
  `hyperdrive-desktop.exe` 7,499,776 bytes, SHA-256
  `171BCF4F2695C09A20A0E7C91029538BEF3AD07B12BC4A97C0F0D1B53329B130`; local
  host cdylib `target/release/hyperdrive_android.dll` 2,217,984 bytes, SHA-256
  `BBBD92770123321452AE3E03657D2B9522F051FF5EAEE6F4D5149D2CC08D27B3`, not an
  Android NDK `.so`) passed
  fmt/clippy/tests/release,
  but the console/iSCSI/desktop smokes were last run on the earlier
  2,840,576-byte service build and were not repeated on the later rebuilds.
  Real Microsoft iSCSI Initiator login and Disk Management/NTFS use require an
  elevated machine and were not reproduced on this host; a user-reported field
  run on 2026-12-19 supplied `service.log` + diagnostics and reports them working
  (see `ISCSI_TARGET.md` §9.1). The latest Android Kotlin/Java edits including
  `VolumeKeyStore.kt` and the new JNI exports have not been compiled or invoked
  via a JVM/device here.
- PowerShell scripts are only syntax- and guard-checked.
- CI workflow exists (`.github/workflows/ci.yml`, added 2026-12-20) for Rust
  fmt/clippy/vector drift, workspace tests + release builds on Ubuntu/Windows,
  JVM conformance, and Android debug unit tests + debug APK artifacts, but it
  has **not run on GitHub-hosted runners yet** — no workflow run, status, or
  uploaded artifact trail exists, the Ubuntu test branch (which excludes the
  DPAPI-bound `hyperdrive-service` tests) and Android SDK/NDK job are
  unexecuted, and the workflow has no WDK/driver, device/emulator, signing,
  dependency/secret-scan, fuzzing, or benchmark jobs.
- No code signing for service/desktop binaries; the driver package is unsigned.
- Later-pass note (2026-12-21): the desktop release binary rebuilt with
  `wgpu`/DirectX 12 is 14,295,552 bytes (SHA-256
  `B48EB22B9B5670CA0EB7F582D22039045126301C6FBC0A8E8798BE228E4E9721`) and
  passes 11 desktop + 367 workspace tests and a local launch smoke; VM launch
  is pending (`TEST_RESULTS.md` section 10.19). The driver package is
  test-only signed on the disposable VM, not production signed.
- Later-pass note (2026-12-21): the paired-client re-pairing routing fix added
  2 `android/transport` loopback tests (now 15: unit 3 + loopback 12), and the
  current workspace total is **375 passed** (also counting the 6 pre-existing
  `windows/service/src/main.rs` tests omitted from the earlier 367 summary).
  This is loopback evidence only; phone APK rebuild/device and VM pairing
  remain unverified (`TEST_RESULTS.md` section 10.20). No benchmark or fault-injection data exists.
- Later-pass note (2026-12-22): adding the test-only `tools/virtual-phone`
  member (workspace now 20 crates) and its 8 integration tests brings the
  local workspace total to **383 passed, 0 failed, 0 ignored**; fmt and full
  workspace clippy pass, and local loopback release smokes verified the console
  service with the simulator (auto-pair/connect `ACTIVE`, FUA write/flush/
  readback/UNMAP verification, encrypted format-v2 persistence and recovery on
  restart, and PowerShell wrapper relative-path/manual/exit-code behavior;
  `TEST_RESULTS.md` section 10.21). This is local host-loopback tooling
  evidence only: the simulator's file-backed identity/volume key are test-only
  custody (not Keystore/DPAPI), and VM pairing/`CONFIGURE_DEVICE`/SCSI/I/O/
  flush/UNMAP, Driver Verifier, real Android APK/device/Keystore tests,
  benchmarks, production signing, HLK/update work, and independent review
  remain unverified. No full workspace release build or Linux/cross-platform CI
  run was performed for this pass.
- Later-pass note (2026-12-22, VM): on the disposable Windows 11 test VM, the
  test-only simulator's wrapper built the release binary (`1m 09s`) and
  auto-paired/connected to the already-running installed `HyperDriveXService`
  on `127.0.0.1:47610` (PID `3412`, `Running`/`Automatic`): `ACTIVE` session
  `4077812123131524211`, remote disk `2621440` blocks of `4096` bytes (`0`
  allocated, max request `256`), read-write + TRIM, paired client fingerprint
  `6ebf82bb...`; `--verify-io` passed at LBA `2621439` after FUA write + flush
  (`committed sequence 1`) and UNMAP readback was all zeros
  (`TEST_RESULTS.md` section 10.22). This is same-VM loopback control-API/
  simulator evidence only, not desktop-UI/cross-machine pairing, real
  Android/Keystore/APK/JNI, `CONFIGURE_DEVICE`/driver/SCSI/Disk Management/
  NTFS/I/O/Driver Verifier, VM restart recovery, or benchmark evidence; the
  installed service binary was not confirmed rebuilt from `82caf31` in that
  run. No full workspace release build or Linux/cross-platform CI run was
  performed on the VM for this pass.
- Later-pass note (2026-12-30): adding `flate2` for PC-side gzip plus the
  desktop `phone_resources` and `frame_lab` modules brings the local workspace
  total to **398 passed, 0 failed, 0 ignored** (desktop 26: `frame_lab` 5,
  `phone_resources` 8, main 13); `cargo fmt --all -- --check`, workspace clippy
  with `-D warnings`, and workspace tests pass. `cargo build --release -p
  hyperdrive-desktop` produced `target/release/hyperdrive-desktop.exe` =
  14,751,232 bytes (SHA-256
  `9EAAE3EB883450BB5A132580D8EC65066049944E46748AF3C10BD791CAB2D689`);
  service binaries were not rebuilt. Local UI smoke covered Phone Resources on
  temporary PC folders and the frame lab, not a real phone disk, live service
  backend, external game, VM, Android build, or production signing
  (`TEST_RESULTS.md` section 10.23).
- Later-pass note (2026-12-30): adding the service ETW FPS monitor
  (`windows/service/src/present_monitor.rs`, `windows-sys` ETW APIs) and the
  desktop `fps_monitor` view plus Gaming Mode 1 ms sleep change brings the
  local workspace total to **415 passed, 0 failed, 0 ignored** (desktop 30:
  `fps_monitor` 4, `frame_lab` 5, `phone_resources` 8, main 13; service lib 30
  incl. 11 `present_monitor` tests and the Gaming Mode idle-sleep test; runtime
  integration 12). `cargo fmt --all -- --check`, workspace clippy with
  `-D warnings`, and workspace tests pass. `cargo build --release -p
  hyperdrive-service -p hyperdrive-desktop` produced
  `target/release/hyperdrive-service.exe` = 2,980,352 bytes (SHA-256
  `5DA6BE7625BEFAA0325D26CC94D904A6584662BFB598F22EAD18986C789A32F7`) and
  `target/release/hyperdrive-desktop.exe` = 14,846,464 bytes (SHA-256
  `26BA0E05748ABF757E420A87D2CC6C05706E37433785E2F59A19DED51411F8B0`).
  Non-elevated console API smoke returned `fps_monitor_unavailable` (`access
  denied (error 5)`) and left no ETW session; local release UI smoke rendered
  the FPS card while disconnected. The elevated/LocalSystem positive ETW path
  with a real DXGI/D3D9 presenting app/game, real-game FPS capture, and ETW
  resource overhead remain unverified locally, as do all prior real-phone/APK/
  Keystore, mounted-disk, VM/driver/SCSI/I/O, Microsoft iSCSI Initiator raw
  evidence/benchmarks, production signing/HLK/update, and independent review
  items (`TEST_RESULTS.md` section 10.24).
- Later-pass note (2026-12-30, disposable VM): the LocalSystem ETW positive path
  and VM desktop lifecycle are now verified (`TEST_RESULTS.md` section 10.25),
  and the real test-signed `HyperDriveVmd` 0.3.1 built/loaded on the VM passed
  GPT/NTFS persistence, TRIM/UNMAP, post-trim I/O, `chkdsk`, and concurrent-copy
  hash checks against the test-only simulator (`TEST_RESULTS.md` sections
  10.26-10.27). Targeted local tests after the 0.3.1 version/VPD change passed
  (`hyperdrive-windows-abi` 8/8; `hyperdrive-service --test runtime` 12/12); the
  last full workspace run remained 415 passed. Driver Verifier, hard power-cut,
  disconnect/cancel/saturation, uninstall/reinstall cleanup, production signing,
  real phone/Keystore, real-game FPS/overhead, storage benchmarks, and
  independent security review remain pending/unverified.
