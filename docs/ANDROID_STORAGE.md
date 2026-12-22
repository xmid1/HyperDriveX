# HyperDrive Mobile — Android Storage Design

Status: **PARTIAL**. The Rust block-store core (v1 plaintext and format v2 AES-256-GCM at-rest encryption), HDP adapter, TLS
transport/pairing runtime, and JNI host boundary are implemented and tested, and
the v1 on-disk format is frozen. A Compose app/foreground-service
scaffold exists with a pairing card, Android Keystore AES-256-GCM wrapping of
the device identity bundle, and a Keystore-wrapped volume key for new
format-v2 stores; the native library cross-compiles for `arm64-v8a`,
`armeabi-v7a`, and `x86_64`, and a debug APK builds on Linux (historical run;
the current Windows host has no Android SDK/NDK, app Gradle build, or device,
while OpenJDK 17.0.19 and the checked-in Gradle wrapper 9.8.2 ran the standalone
`protocol/jvm-conformance` harness locally — 28 vectors PASS). The user
reports building the latest APK in GitHub Codespaces and running it on a
physical phone, and the 2026-12-19 field-run `service.log` shows pairing + an
`ACTIVE` HDP session over ADB forwarding (raw Gradle/APK log and device
screenshots not supplied; not reproduced here). No Android device or emulator
run is reproduced on this host, and QR/scanner pairing, discovery,
per-computer permissions, or SAF picker does not exist yet. The 2026-12-20
Android transport/JNI hardening pass (bounded concurrent workers, dual-stack
binding, monotonic clocks, cancellable TLS/pairing reads, `guard_jni` panic
containment, atomic close-vs-start lifecycle, workspace-mirrored lints with
wrapper-only `unsafe_code` allowance) is covered only by Rust host/loopback
tests here. The later 2026-12-20 Android format-v2 JNI wiring pass exposes
encrypted create/open (`nativeOpenServerEncrypted`) plus encrypted/key-epoch/
format-version status getters (38 exports total, all `guard_jni`-wrapped) and
wires the app to create/open format-v2 encrypted stores with an Android
Keystore-wrapped volume key (`VolumeKeyStore`). Existing legacy plaintext-v1
stores still open unencrypted with no automatic migration or mode fallback.
This Kotlin/Java work is uncompiled on this host and the new exports were not
invoked via a real JVM or device. Rollback anchors, rekey UI, and v1→v2
migration remain unimplemented in the app, and no device Keystore or power-cut
verification exists. The Android SDK/NDK used for the earlier build
was installed temporarily under `/tmp/opencode/android-sdk` and may be cleared.

Date: 2026-12-20

## 1. Role of the Android application

HyperDrive Mobile is the storage authority. It owns:

- the block image and its journal;
- the safe capacity limit;
- encryption policy and keys;
- pairing, device authorization, and session approval;
- read-only/read-write policy;
- the HDP server endpoint and transport preference;
- recovery state on the phone;
- all user-visible management of storage, sessions, and access history.

Windows is a client. It must not be able to override Android policy. Rejecting a
session, forcing read-only, deauthorizing a computer, revoking a key, or stopping
the service must take effect on the server side.

## 2. Android platform reality

### 2.1 USB mass storage

A normal Android application **cannot** make the phone enumerate as a USB mass
storage device. USB gadget/function configuration requires root, system
privileges, or a custom system image. The MSD project, for example, is installed
as a Magisk/KernelSU module and requires configfs and kernel mass-storage gadget
support. Android's public USB host APIs let an app act as a USB *host*; they do
not expose device-mode mass-storage emulation.

Consequences:

- HyperDrive Mobile does not claim USB mass-storage emulation.
- USB data paths are IP bearers: USB tethering (RNDIS/NCM, user-enabled) or ADB
  port forwarding in developer mode.
- Bluetooth is a control/fallback channel, not a bulk-storage transport.
- The UI must explain this limitation rather than implying a plug-and-play USB
  disk.

### 2.2 Scoped storage

Default storage location: the app-specific external files directory. This
provides direct file access within the app's authorized area without
`MANAGE_EXTERNAL_STORAGE`. A user-selected SAF tree may be offered as an
alternative only if random-access behavior and throughput are acceptable.

Do not request broad all-files access by default. Do not claim access to every
Android directory. The storage engine stays inside app-authorized storage unless
the user explicitly selects a supported location through the system picker.

### 2.3 Foreground service

Sharing is a user-started, ongoing operation and runs in a foreground service with
a persistent notification and a stop action.

Android 14+ requires a declared foreground service type and corresponding
permissions. The scaffold declares `connectedDevice`, because the service
interacts with an external computer over network/USB/Bluetooth. The manifest
declares `INTERNET`, `ACCESS_NETWORK_STATE`, `FOREGROUND_SERVICE`,
`FOREGROUND_SERVICE_CONNECTED_DEVICE`, `POST_NOTIFICATIONS`, and the platform
prerequisites `CHANGE_NETWORK_STATE` and `CHANGE_WIFI_STATE` for the
`connectedDevice` type. The app now starts a pinned TLS 1.3 listener on an
ephemeral TCP port when the host starts and uses a site-local IPv4 address as a
pairing hint; it does not modify network state or implement discovery. Android
15/16 foreground-service duration and start restrictions have not been validated
on a device. If `connectedDevice` proves unsuitable for a
Wi-Fi-only configuration, a documented alternative such as `specialUse`
(subject to Play policy review) may be used rather than hiding the service or
abusing an unrelated type.

`dataSync` is not assumed to permit indefinite always-on sharing; newer Android
releases impose time limits. No unverified claim is made here.

## 3. Application module plan

Implemented and planned modules:

```text
android/
  app/            Compose control UI, foreground service, pairing card, Keystore-wrapped identity and volume key, NativeBridge Java class (implemented scaffold)
  jni/            Rust JNI boundary around ServerHost/StorageService and TLS transport (implemented)
  storage-engine/ Rust block-store core and HDP adapter (implemented)
  server/         Rust HDP server host (implemented)
  transport/      Implemented TLS listener, pairing offers, exporter AUTH, session cleanup
  security/       Planned separate Kotlin module; pairing/Keystore wrapping currently in app
  ui/             Planned full screens, design system, status presentation
```

Pinned build baseline: AGP 9.5.3, Gradle 9.8.2, Kotlin 2.5.0 built-in Kotlin plus
Compose compiler plugin, Compose BOM 2025.12.01, activity-compose 1.12.4,
compileSdk/targetSdk 36, minSdk 26, Java bytecode target 17 (built on JDK 25),
and NDK 27.2.12479018. Dependencies remain small: AndroidX/Compose,
activity-compose, and the project's own Rust library. Full device compatibility
is not claimed until device/emulator tests run.

## 4. Rust/Kotlin split

The HDP codec and the block store are performance- and safety-sensitive and have
shared logic with the Windows side. Current split:

- **Kotlin/Java app:** Compose UI, permissions, foreground service lifecycle,
  notifications, local store configuration, pairing card/offer state, Keystore
  AES-256-GCM wrapping of the device identity bundle and of the format-v2
  volume key (`VolumeKeyStore`), paired-fingerprint persistence, store-format/
  key-epoch status, and the `NativeBridge` Java class. Discovery, QR/scanner
  pairing, per-computer permissions, active-session controls, SAF, rollback-
  anchor integration, rekey UI, and v1→v2 migration remain planned.
- **Rust native library:** HDP session state machine, block storage engine,
  allocator, journal, checksums/integrity, format-v2 at-rest AEAD using a data
  key (password-derived via Argon2id or raw 32-byte key; the Android app
  unwraps the Keystore-wrapped volume key and passes it to
  `nativeOpenServerEncrypted`, with the JNI copy held in `Zeroizing<Vec<u8>>`),
  optional external rollback-anchor APIs and v2 rekey in the core (not yet
  exposed through JNI),
  request deduplication, TLS 1.3
  listener/pairing, pinned-client verification, TLS-exporter HDP AUTH, and
  session cleanup. The block-store core lives in `android/storage-engine`;
  `StorageService` maps `ServerRequest` values to store operations and HDP
  response/error values without performing transport I/O. It enforces range and read-only/TRIM policy
  and maps store failures to HDP error codes: locked to `BUSY` (retryable), I/O
  to `IO_ERROR`, corruption to `INTEGRITY_ERROR`, journal exhaustion to
  `JOURNAL_FULL`, metadata/physical exhaustion to `CAPACITY_EXCEEDED`, and
  invalid requests to `INVALID_REQUEST`. `RECOVERY_QUERY` reports clean or
  recovered-complete state from the open-time report.
- **JNI boundary (implemented):** `android/jni` builds
  `libhyperdrive_android.so` with package `hyperdrive-android-jni`. The Java
  class `com.hyperdrive.mobile.NativeBridge` exposes open/close, feed/poll,
  transport-loss/disconnect, policy/counter queries, identity generation, and
  transport start/stop/port/pairing-offer/paired-fingerprint/status operations.
  Inputs are validated (including 16-byte disk UUID/nonce, nonzero UUID, nonzero
  session ID, and whole nonzero 32-byte paired records), and byte arrays are
  copied at the boundary. `NativeHost::feed` accepts arbitrary byte chunks and
  returns concatenated encoded HDP frames. Handle registries are process-local;
  removing a host stops its transports. All 38 `extern "system"` exports (21
  host + 17 transport) are wrapped in `guard_jni`, converting Rust panics into
  Java `IllegalStateException` (`native panic: ...`) with safe default returns,
  and host close is serialized against transport start/registration under the
  host lifecycle lock so matching transports are removed and shut down
  atomically. The format-v2-wired exports are `nativeOpenServerEncrypted` (the
  12 existing open parameters plus a trailing `byte[] volumeKey`),
  `nativeEncrypted(handle) -> boolean`, `nativeKeyEpoch(handle) -> long`
  (`0` for legacy/unavailable), and `nativeStoreFormatVersion(handle) -> long`
  (`1`/`2`, `0` on error). `NativeHost::open_encrypted` rejects keys that are
  not exactly 32 bytes before touching the path and never includes key bytes in
  errors; `open_inner` copies the JNI key into `Zeroizing<Vec<u8>>`.
  `NativeBridge.java` mirrors all 38 names/descriptors (source audit only; not
  compiled or invoked via a real JVM here). `android/jni` mirrors workspace
  lints with `unsafe_code = "deny"` and `#[allow(unsafe_code)]` on those 38 JNI
  wrappers only (rustc 1.97.1 rejects `#[no_mangle]` under
  `forbid(unsafe_code)`).
- **TLS termination (implemented in Rust):** the Android app calls into the Rust
  transport crate, which uses Rustls 1.3 with mutual certificate pinning and
  exposes authenticated HDP frames to the server host. The listener uses bounded
  concurrent per-connection workers (cap 16), prefers a dual-stack IPv6 wildcard
  bind with IPv4 on the same port or IPv4 fallback, maps offer/host timing to
  monotonic `Instant` time, and uses cancellable TLS/pairing reads (100 ms
  polling slices, 10 s overall I/O timeout). A `session_gate` still serves one
  active HDP session at a time; first-frame `HELLO` starts a fresh session (with
  AUTH when required) while a matching `SESSION_RESET` resumes a suspended
  session without a new ID/AUTH. The device identity bundle
  is generated in Rust and encrypted at rest by Kotlin using Android Keystore
  AES-256-GCM, then loaded into Rust for TLS. This is not a non-exportable
  Keystore TLS key and has not been runtime-tested on a device on this host
  (the user reports the APK running and pairing on a physical phone in the
  2026-12-19 field run; raw build/device logs not supplied here); the
  TLS/pairing profile awaits independent security review.

Per-chunk JNI overhead for the original host API has not been benchmarked.
Transport framing and TLS stay in Rust so per-chunk JNI copies are avoided on the
session path. The project will not maintain two independent HDP codec
implementations in production; shared test vectors bind the chosen
implementation.

## 5. On-disk block store

The image is a sparse file inside app-authorized storage. Conceptually:

```text
Superblock A (primary, checksummed)
Metadata region (extent map, allocation, generation)
Journal (bounded WAL, checksummed records)
Checkpoint region
Sparse data extents (4 KiB allocation units)
Superblock B (backup)
```

The versioned v1 format is documented in
[BLOCK_STORE_FORMAT.md](BLOCK_STORE_FORMAT.md). Its requirements:

1. **Fixed 4 KiB allocation blocks.** Logical block size exposed to Windows is
   negotiated separately and defaults to 4096. If 512-byte logical sectors are
   supported later, the engine does read-modify-write internally with full-block
   integrity updates.
2. **Sparse allocation.** Unwritten blocks read as zero. Allocated extents are
   tracked in a checksummed map. Physical space is reserved lazily but the
   configured disk capacity must always be logically representable.
3. **Capacity safety margin.** Effective capacity is at most the configured
   limit, and the Android free-space reserve (default 5% or a fixed minimum) must
   remain available for journal growth and filesystem metadata. The app refuses
   to grow the disk beyond safe backing capacity. Exposed capacity is not a
   promise that every byte is physically preallocated.
4. **No silent overwrite.** Creating a store uses exclusive creation. The app
   never writes into an existing unrelated file just because its path was
   selected. A user-selected location is validated and opened without truncation.
5. **Write-ahead journaling.** A write acknowledgment without FUA means the
   write is journal-durable. Journal records are checksummed (BLAKE3 or an
   equivalent audited hash) and contain transaction IDs, target ranges, and
   enough data to replay safely. A commit record makes a transaction durable.
   Checkpointing moves committed data into extents and advances a generation
   only after ordered writes and metadata checksums are durable.
6. **Bounded journal and backpressure.** The journal is bounded. When it cannot
   grow safely, the server returns BUSY/JOURNAL_FULL/backpressure and stops
   acknowledging new writes. It never evicts uncheckpointed committed records.
7. **Metadata integrity.** Primary and backup superblocks carry generation
   numbers and checksums. On open, choose the newest valid superblock, verify the
   checkpoint root, then replay. If neither superblock is valid, the store is
   reported as unrecoverable; the app must not silently reformat.
8. **TRIM.** Deallocate frees extents only after the operation is committed. It
   is idempotent and may be disabled by policy. Physical hole punching is used
   only where supported and verified.
9. **No filesystem parsing on Android.** Android does not mount the NTFS volume
   and does not attempt to repair NTFS structures. It stores blocks. Recovery on
   the phone is block-store recovery; NTFS recovery belongs on Windows and must
   be user-visible.
10. **Encryption at rest.** Format v2 implements AES-256-GCM for data slots,
    journal payloads, and checkpoints with domain-separated nonces and AAD
    binding the disk UUID, logical address/index, key epoch, and format version
    (byte-level layout in `BLOCK_STORE_FORMAT.md`). Keys are derived with
    Argon2id from a password or supplied as a raw 32-byte key; the Windows
    service vault wraps a random key with DPAPI, and the Android app wraps a
    random volume key with an Android Keystore AES-256-GCM key
    (`hyperdrive_volume_wrapping_key`; Base64 blob in `hyperdrive_secrets`/
    `wrapped_volume_key`, 62 bytes `[version=1, iv_len=12, iv(12),
    ciphertext(32+16)]`, AAD `HDX-VOLUME-KEY-V1`). Superblocks are authenticated
    with a keyed HMAC-SHA256 and carry a persisted monotonic 64-bit nonce
    sequence high-water mark reserved in synced 65,536-sequence batches before
    use; checkpoints are encrypted and AAD-bound, and recovery advances the
    allocator from the maximum sequence seen across authenticated superblocks,
    authenticated checkpoints, and decrypted journal payloads. The Android app's
    `HyperDriveService.openHost` creates or loads a wrapped volume key for new
    stores and opens them through `nativeOpenServerEncrypted`; an existing store
    with no wrapped key uses the legacy plaintext path (no encrypted/plaintext
    fallback or silent migration); erasing deletes the store, clears any
    wrapped key, and rotates the disk UUID. This Kotlin/Java code is uncompiled
    on this host and has not been device-tested; Keystore may be software-backed
    and the raw key is in process memory while the store is open. Residual v2
    risks:
    whole-file rollback to an older coherent snapshot (or replaying a leftover
    older-generation journal after a superblock rollback) is not detectable
    without an external monotonic anchor. The core now exposes `RollbackAnchor`
    and the `AnchorFile` reference via `create_with_anchor` /
    `open_with_anchor` and encrypted `*_with_anchor` variants: recovery rejects
    a missing/foreign anchor (`AnchorMismatch`) or a recovered
    `generation`/`last_txn`/`nonce_high_water` below the anchored tuple
    (`RollbackDetected`), and forward-updates the anchor when ahead. `AnchorFile`
    is a checksummed file, not a hardware root of trust, and only helps when the
    anchor state is outside the attacker's rollback domain; no Android
    Keystore/secure-hardware anchor is integrated and the Android app does not
    call the anchored APIs. Rekey/key-epoch rotation is implemented in the core
    as `rekey_with_key`/`rekey_with_password`: it rewrites all mapped blocks
    (including dirty overlay data and trim state) plus a checkpoint into a
    same-directory temp file under epoch+1 with a fresh salt/verifier and new
    nonce reservation above the old high-water mark, then atomically renames it
    over the store (`PendingFile` cleans the temp file on failure). It is not
    wired to JNI or the app; format migration from v1 to v2 remains
    unimplemented in storage (the sans-I/O state-machine core in
    `windows/encryption::migration` is separate and not wired to v2 files or
    Android); it is never silent.

Version 1 uses a per-LBA in-memory physical map, a checkpoint run list in two
alternating fixed-size slots, dual superblocks, and a bounded DATA/COMMIT
journal. The checkpoint slot is a deliberate metadata bound: a highly fragmented
map that does not fit returns `MetadataFull` while preserving uncheckpointed
journal data. Version 2 keeps that structure with 4120-byte encrypted data slots
and encrypted journal payloads (`JOURNAL_FLAG_ENCRYPTED`). Extent-tree, bitmap,
and compaction formats would require another new format version.

## 6. Recovery model

- On service start, open the image read-write only after exclusive lock.
- Verify the newest valid superblock and checkpoint.
- Replay committed journal transactions in sequence order.
- Discard an incomplete tail record with a bad/absent commit marker.
- Verify referenced extents are allocated and in range.
- If opened with an external rollback anchor, require the anchor record
  (`AnchorMismatch` when absent or for a different disk UUID), reject a
  recovered `generation`, `last_txn`, or `nonce_high_water` lower than the
  anchored tuple (`RollbackDetected`), and forward-update the anchor when the
  recovered state is ahead. The Android app/JNI does not yet use this API.
- Record recovery outcome (clean, recovered N transactions, failed) in status.
- Keep the volume read-only if integrity cannot be established.
- Expose recovery status to the UI and to an authorized Windows session via
  RECOVERY_QUERY, but never let Windows rewrite journal metadata directly.
- On safe shutdown: stop admitting writes, flush/checkpoint, close the session,
  close the image, stop the foreground service, release the wake lock, remove the
  notification.

Crash tests must kill the process and power-cycle the test device/emulator at
controlled points: after data write but before commit, after commit but before
checkpoint, during checkpoint metadata update, during journal wrap, and during
recovery itself.

## 7. Security and policy

- Target pairing records (planned beyond current implementation): computer
  identity, public key/certificate fingerprint, display name, permissions
  (read-only/read-write/TRIM), created/last-used timestamps. Currently only
  32-byte certificate fingerprints are persisted, the UI can forget all paired
  computers, and active sessions are not individually listed or revoked.
- Android user can revoke a computer; target behavior terminates active sessions
  (not yet implemented per computer).
- Read-only mode is enforced by the server, not only by the client UI.
- Session IDs and nonces are random; expired sessions are rejected.
- Keys: Android Keystore wraps the device identity bundle and, for new
  format-v2 stores, the random volume key (not the store data-encryption key
  directly); legacy plaintext stores have no wrapped volume key. User
  authentication requirements are configurable only where Android supports
  them. The app uses Keystore AES-GCM wrapping keys rather than a
  non-exportable Keystore TLS private key, and Keystore backing may be
  software-only on some devices. The raw unwrapped volume key lives in app/
  native process memory while the store is open.
- Logs never contain keys, passwords, block contents, or full sensitive paths.
  Session logs may contain counters, error codes, transport type, and timestamps.
- Authorization history is local and user-clearable.

## 8. User interface plan

Sections map directly to the product requirements:

1. **Storage control:** capacity limit, configured location, used/available,
   service start/stop, safe disconnect, store creation warning.
2. **Performance:** mode presets, cache/journal budget, queue and chunk settings,
   transport preference, live throughput/latency, guarded by validation.
3. **Security:** encryption toggle/migration, pairing management, authorized
   computers, read-only/read-write, key protection status.
4. **Recovery:** journal status, last recovery result, integrity check, safe
   shutdown, incomplete transaction visibility, exportable diagnostic report
   without secrets.
5. **Computers:** paired devices, connected client details, permissions, active
   sessions, disconnect, access history.
6. **Diagnostics:** transport quality, HDP errors, storage health; no fake or
   decorative graphs. Values must come from real counters.

The initial Material 3 Compose control screen exists and shows real native
counters and config controls. Implemented: start/stop the local host through the
foreground service; custom capacity entry from 1 MB to 16 TB (decimal values,
MB/GB/TB units, quick 10/30/64/128 GB presets, default 10 GB, logical/sparse
allocation); read-only and TRIM toggles; a confirmed "Erase local store"
action so a stopped store can be recreated at a new size (also clearing any
wrapped volume key and rotating the disk UUID); and status counters
(state, capacity, allocated blocks, committed sequence, pending requests,
recovery counters, generation, journal bytes, policy, store filename, store
format, and key epoch) plus
capacity/allocation tiles and a visual allocation bar. The UI notes that new
stores use encrypted format v2 with a Keystore-wrapped key, legacy plaintext v1
stores open unencrypted without automatic migration, and anchors/rekey UI are
not wired. Each store uses a
persisted random disk UUID and fresh random server nonce/session ID per open.
The app uses custom light/dark Material color schemes and matching window
backgrounds. Implemented transport/pairing UI: TLS listener status/port,
advertised-address entry with detected local IPv4 chips, one-time `HDX1:` code
display/copy with expiry countdown, create/cancel offer actions, paired
fingerprint list, forget-all confirmation, and connection/session/pairing/failure
counters. Not implemented: per-computer permissions/revocation, active-session
list/kill, discovery/QR/scanner flow, performance presets, recovery tools,
rollback anchors, rekey UI, v1→v2 migration, per-store encryption modes beyond
new-store default, access history, diagnostics screens, notifications
permission rationale flow
beyond the runtime request on start, and full product navigation. The debug
APK was not run on a device or emulator on this host, and no screenshots are
provided here; the user reports building the latest APK in GitHub Codespaces
and using it on a physical phone in the 2026-12-19 field run (the field-run
`service.log` shows pairing + `ACTIVE` HDP connection over ADB forwarding, but
no raw Gradle log/screenshots were supplied). Values shown in the UI come from
native counters or configuration; no decorative graphs exist.

## 9. Permissions plan

Request only what is used, at the moment it is needed. The current scaffold
manifest declares:

- `INTERNET` and `ACCESS_NETWORK_STATE` for the TLS listener and local IPv4
  address hint used in pairing offers.
- `FOREGROUND_SERVICE`, `FOREGROUND_SERVICE_CONNECTED_DEVICE`, and
  `POST_NOTIFICATIONS` for the foreground service and its persistent
  notification; `POST_NOTIFICATIONS` is requested on Android 13+ when the user
  starts the host.
- `CHANGE_NETWORK_STATE` and `CHANGE_WIFI_STATE` because Android 14+
  requires at least one such declaration as a prerequisite for the
  `connectedDevice` foreground-service type. The app does not modify network
  state.
- No `MANAGE_EXTERNAL_STORAGE`, Bluetooth, NFC, or location permissions yet. Add
  Bluetooth permissions only when that control channel is implemented; use
  `NEARBY_WIFI_DEVICES` only where required on newer APIs.
- No root, accessibility, overlay abuse, SAF picker, or wakelock yet. Hold a wake
  lock only while sharing once implemented, with user-visible state and battery
  impact.

## 10. Testing plan

- JVM unit tests for Kotlin policy, pairing state, path validation.
- Rust unit/property tests for storage engine, journal replay, allocation, and
  HDP session behavior.
- Instrumented device tests for foreground service, Keystore, SAF, and TLS.
- Crash/power-cut fault injection at journal boundaries.
- Capacity exhaustion, journal-full, read-only, deauthorization mid-session.
- Transport tests: Wi-Fi drop, network change, USB tethering loss, ADB tunnel
  loss, Bluetooth control loss.
- Long-duration soak with concurrent reads/writes and enforced memory bounds.
- No claim of Android compatibility until tests run on named device models and
  API levels.

Current evidence: on the Windows host (2026-12-20) the Rust workspace passes
**367 tests** (0 failed), including **82 Android Rust tests**: 55
`hyperdrive-storage` tests (unit 13: 2 anchor record/file, 2 crypto, 1 format,
8 store creation-cleanup/torn-journal/sync-ordering/fault-injection tests; 4
service tests; 38 integration tests covering v1 plaintext, format-v2
encryption/checkpoint/superblock/nonce hardening, external anchor
create/open/rollback/forward-update, and rekey key/password/overlay/trim
rotation), 9 JNI boundary tests (3 unit panic/lifecycle race/encrypted key
length + 6 host including encrypted handshake/write/flush/reopen/status,
wrong-key/mode errors, and create-on-existing), 5 server-host tests, and 13
Android TLS transport tests (3 unit monotonic/offer/wake + 10 loopback including
stalled-handshake/pairing concurrency, active-session pairing, wildcard
IPv4/IPv6 probes, 16-slot connection cap, and first-frame `SESSION_RESET`
resumption of a suspended session). Later-pass note (2026-12-21): the same
suite now passes **375 tests** (0 failed), with `android/transport` at 15 tests
(unit 3 + loopback 12) after paired-client `HDXP`/`HDPX` prefix routing with
replay, and `windows/service` at 42 including the 6 pre-existing `src/main.rs`
tests omitted from the earlier 367 summary; no phone/VM rerun yet, see
`TEST_RESULTS.md` section 10.20. The other tests cover HDP (72, including the
session-hardening and secret-hygiene passes), shared crates, and Windows
crates (including the loopback iSCSI target, connection reconnect tests,
control-server limit/rate-limit tests, and service/desktop integration).
Later-pass note (2026-12-22): workspace total is now **383 passed, 0 failed,
0 ignored** with the test-only `tools/virtual-phone` simulator's 8 integration
tests; the simulator reuses `android/transport`, `android/server`, and
`android/storage-engine` from the host for local loopback service tests, but it
does not exercise the Android app/Keystore/JNI/JVM/NDK path and does not change
device verification status (`TEST_RESULTS.md` section 10.21). Later-pass note
(2026-12-22, VM): the same test-only simulator auto-paired/connected through
the loopback control API to the installed `HyperDriveXService` on the
disposable Windows 11 test VM (`ACTIVE`, session `4077812123131524211`) and
passed one-LBA FUA write + flush + readback plus UNMAP-to-zero verification
(`TEST_RESULTS.md` section 10.22). This is same-VM simulator/control-API
evidence only; it does not exercise Android Keystore/JNI/JVM/NDK, the Android
app, or device power-cut behavior, and device verification status is unchanged.
Earlier on Linux (2026-12-18, before the additional v2/Windows/iSCSI tests were
added) 157 Rust tests passed, 7 Android JVM
unit tests passed (5 capacity + 2 pairing fingerprint formatting), native
libraries built for three ABIs, the debug APK built with all three ABIs, and a
host-JVM smoke test loaded the Linux library and exercised the
transport/pairing lifecycle. This Windows host has no Android SDK/NDK or
device, so the Android app Gradle/APK steps are historical and not reproduced
here; separately, the standalone `protocol/jvm-conformance` harness ran
locally with OpenJDK 17.0.19 and the checked-in Gradle 9.8.2 wrapper (28 HDP
vectors PASS, `TEST_RESULTS.md` §9). A CI workflow (`.github/workflows/ci.yml`,
added 2026-12-20) now defines JVM conformance and Android debug unit
tests/debug-APK jobs, but it has not run on GitHub-hosted runners yet. The
latest Kotlin/Java edits (`MainActivity.kt`, `HyperDriveService.kt`,
`StorageFiles.kt`, `VolumeKeyStore.kt`, `NativeBridge.java`) are uncompiled;
the 38 JNI exports were not invoked through a real JVM or device. The
storage engine accepts up to
`MAX_CAPACITY_BLOCKS = 1 << 32` (16 TiB); the app validates 1 MB–16 TB in UI
units and converts to 4 KiB blocks. Still required: instrumented/device tests
for app startup, foreground service start/stop and notification action, JNI
library loading, Compose UI, pairing card, TLS listener/pairing, Keystore runtime
(identity and volume key), encrypted format-v2 store create/open/reopen/read,
legacy plaintext-v1 open/no-migration behavior, erase wrapping-key/UUID
cleanup, custom-capacity store creation, SAF, capacity reserves, power-cut
recovery, journal-full, and process kill. No Android runtime behavior is
verified yet.

## 11. Open questions

1. Exact minimum/target SDK: the scaffold currently pins minSdk 26 and
   compile/target SDK 36; final values await device coverage and
   foreground-service policy validation.
2. Rust TLS transport versus a platform-TLS backend: transport/TLS now runs in
   Rust with a Keystore-wrapped identity bundle; platform TLS/Conscrypt with
   hardware-backed non-exportable keys remains an option if review or device
   constraints require it. Per-chunk JNI cost for the original host API is not
   measured.
3. Extent index and journal format after prototype benchmarks.
4. Support for user-selected SAF locations; likely limited to direct-file
   providers with acceptable random access.
5. Encryption migration UX, Android Keystore volume-key wrapping (implemented
   for new format-v2 stores; uncompiled/device-untested here), JNI wiring of
   format v2 (implemented for encrypted create/open and status getters),
   rollback-anchor selection/integration, rekey UI, and v1→v2 migration remain
   absent or unverified; whether encryption is default-on for existing stores
   requires an explicit migration path.
6. Whether the phone exposes one virtual disk or multiple disks in v1.
7. Android 15/16 foreground-service duration and wake-lock constraints on named
   OEM builds.
