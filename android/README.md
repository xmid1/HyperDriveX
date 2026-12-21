# HyperDrive Mobile (Android)

Status: **PARTIAL**. The Rust block-store core (including the format-v2 AES-256-GCM at-rest core, optional external monotonic rollback-anchor APIs with reference `AnchorFile`, and whole-store rekey), HDP adapter, server host, TLS
transport/pairing runtime, JNI boundary, and a Compose
app/foreground-service scaffold with Keystore-wrapped identity and volume key,
pairing UI, and encrypted format-v2 store creation for new stores
exist. The native library cross-compiles for `arm64-v8a`, `armeabi-v7a`, and
`x86_64`, and a debug APK builds on Linux (historical run; this Windows host has
no Android SDK/NDK, while OpenJDK 17.0.19 and the checked-in Gradle wrapper
9.8.2 ran the standalone `protocol/jvm-conformance` harness locally; 28 vectors
PASS). The user reports building the latest APK in GitHub
Codespaces and running it on a physical phone (raw Gradle/APK log and device
screenshots not supplied; not reproduced here). The `jni` boundary now exposes
format-v2 encrypted create/open (`nativeOpenServerEncrypted`) plus encrypted/
key-epoch/format-version status getters (38 exports total), and the app uses
them for new stores with an Android Keystore-wrapped random volume key
(`VolumeKeyStore`; Kotlin/Java uncompiled and device-untested here). Existing
legacy plaintext v1 stores still open unencrypted with no automatic migration or
mode fallback; anchors and rekey remain tested in `storage-engine` but are **not
wired into** `jni`, `server`, or the Android app. No Android device or
emulator run is reproduced on this host, and SAF picker, QR/scanner pairing
flow, discovery, USB mass-storage emulation, or per-computer permissions UI
do not exist yet; the proposed HDP AUTH profile awaits independent security
review.

Implemented modules:

- `storage-engine/`: journaled sparse block-store core (plaintext v1 and hardened
  AES-256-GCM v2, optional external monotonic rollback-anchor APIs with
  reference `AnchorFile`, whole-store key-epoch rekey, creation/rekey cleanup,
  test-only write/sync fault injection) and HDP adapter (Rust; 55 tests).
- `server/`: HDP server host wired to the storage service (Rust).
- `transport/`: authoritative TLS 1.3 TCP listener, bounded concurrent
  workers (cap 16), dual-stack wildcard binding, one-time pairing offers,
  paired-client fingerprints, exporter-bound HDP AUTH, monotonic offer/host
  clocks, cancellable TLS/pairing reads, and session cleanup (Rust; 13 tests
  as of 2026-12-20: 3 unit + 10 loopback; later-pass note 2026-12-21: 15 tests,
  3 unit + 12 loopback after the paired-client re-pairing `HDXP`/`HDPX` prefix
  routing fix, see `../docs/TEST_RESULTS.md` section 10.20).
- `jni/`: `hyperdrive-android-jni` crate producing `libhyperdrive_android.so`;
  exposes `NativeHost`, identity generation, transport lifecycle/pairing,
  format-v2 encrypted open (`NativeHost::open_encrypted`,
  `nativeOpenServerEncrypted` with trailing `byte[] volumeKey`, exact-32-byte
  validation before touching the path, JNI copy held in `Zeroizing<Vec<u8>>`,
  no key bytes in errors), `nativeEncrypted`/`nativeKeyEpoch`/
  `nativeStoreFormatVersion` status getters, and
  `com.hyperdrive.mobile.NativeBridge` (mirrors all 38 exports; source audit
  only, not JVM-tested here). All 38 JNI exports (21 host + 17 transport) are
  wrapped in panic containment (`guard_jni` → Java `IllegalStateException`),
  host close removes transports atomically under a lifecycle lock, and the
  crate mirrors workspace lints with `unsafe_code = "deny"` plus wrapper-only
  `#[allow(unsafe_code)]` (required for `#[no_mangle]` on rustc 1.97.1);
  9 tests (3 unit + 6 host).
- `app/`: Material 3 Compose control screen with custom storage sizing
  (1 MB–16 TB in MB/GB/TB, 10/30/64/128 GB presets, default 10 GB), dark/light
  theme, `connectedDevice` foreground service, persistent notification with
  stop action, confirmed local-store erase (deletes store, clears wrapped
  volume key, rotates disk UUID), pairing card (advertised address,
  copyable one-time code/expiry, paired fingerprints, forget-all), Keystore
  AES-GCM wrapping of the device identity bundle and of the new-store volume
  key (`VolumeKeyStore`), and native status counters including store format
  and key epoch.

Still planned:

- `security/` as a separate Kotlin module; current pairing/Keystore code lives
  in `app`.
- Discovery, QR/scanner pairing, USB tethering/ADB-forwarding UX, adaptive
  transport selection, per-computer permissions/revocation, active-session
  controls, and a hardware-backed non-exportable Keystore identity key.
- `ui/`: full product screens (security, computers, diagnostics, recovery).
- SAF location support and full at-rest store encryption coverage: new stores
  use format-v2 AES-256-GCM via the Keystore-wrapped volume key, while optional
  anchored rollback detection (`RollbackAnchor`/reference `AnchorFile`),
  whole-store rekey, a hardware-backed monotonic anchor, rekey UI, explicit
  v1→v2 migration, and legacy plaintext-store conversion remain planned.

## Build

Prerequisites on Linux:

- Rust and Cargo, plus Rust Android targets:
  ```bash
  rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
  ```
- Android SDK with platform 36, build-tools 36.x, platform-tools, and NDK
  27.2.12479018 (or a compatible pinned NDK).
- `cargo-ndk` 4.1.2:
  ```bash
  cargo install cargo-ndk --version 4.1.2 --locked
  ```
- Java 17+ and Gradle wrapper 9.8.2 (the wrapper is checked in).

Set the SDK path. In the current container the temporary SDK is at
`/tmp/opencode/android-sdk` with NDK
`/tmp/opencode/android-sdk/ndk/27.2.12479018`; `/tmp` may be cleared by the
environment.

```bash
export ANDROID_HOME=/path/to/android-sdk
export ANDROID_NDK_HOME=/path/to/android-sdk/ndk/27.2.12479018

cd android
./build-native.sh
./gradlew --no-daemon testDebugUnitTest assembleDebug
```

The native build writes JNI libraries to `../target/jniLibs` (ignored by Git);
the app source set packages them from there. Output APK:

```text
android/app/build/outputs/apk/debug/app-debug.apk
```

Pinned build baseline: AGP 9.5.3, Gradle 9.8.2, Kotlin 2.5.0 built-in Kotlin
plus Compose compiler plugin, Compose BOM 2025.12.01, activity-compose 1.12.4,
compileSdk/targetSdk 36, minSdk 26, Java bytecode target 17, NDK 27.2.12479018.

CI: `.github/workflows/ci.yml` (added 2026-12-20) has an `android-debug-apk`
job on `ubuntu-latest` (Temurin Java 17) that installs the three Rust Android
targets and `cargo-ndk`, ensures SDK platform 36/build-tools 36.0.0 and an NDK,
runs `android/build-native.sh`, `testDebugUnitTest`, and `assembleDebug`, and
uploads `hyperdrive-debug-apk-testonly` (14-day retention). That job has **not
run on GitHub-hosted runners yet**; the APK it produces is debug-signed and
test-only. The workflow file was validated locally with actionlint 1.7.12 and
Python YAML parsing only.

## What the app does

- Stores the block image under app-specific external files storage
  (`Android/data/com.hyperdrive.mobile/files/storage/hyperdrive.hdx`), falling
  back to app-internal files if external storage is unavailable.
- Persists a random nonzero disk UUID in app-private preferences, creates
  encrypted format-v2 stores for new stores with a random 256-bit volume key
  wrapped by an Android Keystore AES-256-GCM key (`hyperdrive_volume_wrapping_key`;
  Base64 blob in `hyperdrive_secrets`/`wrapped_volume_key`, 62 bytes version 1
  with 12-byte IV and 32+16-byte ciphertext, AAD `HDX-VOLUME-KEY-V1`), and
  generates a fresh random server nonce and session ID for each host open.
  Existing stores with no wrapped key use the legacy plaintext-v1 path (no
  automatic migration or encrypted/plaintext fallback). The raw volume key is
  passed to `nativeOpenServerEncrypted` and zeroed in the service's `finally`.
- Starts/stops the Rust HDP host inside a foreground service with a
  `connectedDevice` notification and stop action.
- Displays native state, capacity, allocated blocks, committed sequence,
  pending requests, recovery counters, generation, journal bytes, policy,
  store format, and key epoch.
- Lets the user enter any capacity from 1 MB to 16 TB with decimal values and
  MB/GB/TB units, plus quick 10 GB, 30 GB, 64 GB, and 128 GB presets. New
  stores default to 10 GB. Capacity is logical/sparse and grows as data is
  written.
- Shows existing-store state (including whether it is encrypted v2 or legacy
  plaintext v1) and offers a confirmation dialog to erase the local store so it
  can be recreated at a different size; erasing also clears any wrapped volume
  key and rotates the disk UUID. Existing store geometry and format are
  otherwise fixed, and legacy v1 stores are not migrated in place.
- Starts a pinned TLS 1.3 listener on `0.0.0.0:0` with `require_auth = true`
  when the local host is started, creates/cancels 120-second one-time pairing
  codes (`HDX1:<base64url>`), persists paired-client certificate fingerprints,
  and can forget all paired computers. The listener advertises only the
  user-entered phone address and port; there is no discovery protocol.
- Generates the device identity through the Rust secure-transport crate and
  stores its bundle encrypted with an Android Keystore AES-256-GCM wrapping key
  in app-private preferences. The Rust identity key is loaded into process
  memory for TLS; it is not a non-exportable Keystore TLS key.
- Declares `INTERNET`, `ACCESS_NETWORK_STATE`, `FOREGROUND_SERVICE`,
  `FOREGROUND_SERVICE_CONNECTED_DEVICE`, `POST_NOTIFICATIONS`, and
  `CHANGE_NETWORK_STATE`/`CHANGE_WIFI_STATE` (the latter two satisfy the
  Android 14+ `connectedDevice` runtime prerequisite). It detects a site-local
  IPv4 address for the pairing offer UI but does not modify network state. It
  does not request `MANAGE_EXTERNAL_STORAGE`.

## Not implemented yet

- No QR code display/scanner or SAS confirmation; pairing is a copyable manual
  code. No mDNS/Bluetooth discovery, no USB tethering/ADB-forwarding UI, no
  adaptive transport selection, and no per-computer permission/revocation
  controls beyond forgetting all paired fingerprints. Active sessions are
  counted but not individually listed or revoked from the UI.
- Format-v2 at-rest encryption is implemented and tested in `storage-engine`
  (AES-256-GCM data slots and journal payloads, encrypted checkpoints, keyed
  HMAC-SHA256 superblocks, persisted monotonic nonce sequence batches; Argon2id
  or raw key), together with optional external rollback-anchor APIs
  (`RollbackAnchor`/reference `AnchorFile`, which is a checksummed file and not
  a hardware root of trust) and whole-store `rekey_with_key`/
  `rekey_with_password` (epoch+1, fresh salt/verifier, temp file + atomic
  rename). New Android stores now use unanchored format-v2 encryption through
  JNI with the Keystore-wrapped volume key, and the UI shows store format/key
  epoch. Still missing: anchor integration, rekey UI/wiring, a hardware-backed
  monotonic anchor, explicit v1→v2 migration, and device verification. Legacy
  plaintext-v1 stores still open unencrypted without automatic migration.
  Keystore may be software-backed, and an unwrapped volume key lives in process
  memory while the store is open.
- No SAF location picker, backups, multi-store management, or complete product
  UI.
- No foreground-service or UI runtime test on a device/emulator is reproduced
  here, and no screenshots or raw build logs were supplied; a user reports the
  latest APK running on a physical phone, and the 2026-12-19 field-run
  `service.log` shows pairing + an `ACTIVE` HDP session over ADB forwarding. No
  Keystore test or Android power-cut/crash test exists. Transport logic is
  tested only by Rust loopback tests and a host-JVM JNI smoke.
- A normal Android app cannot emulate USB mass storage; IP bearers and
  Bluetooth-as-control-only remain the documented path.

## Validation evidence

Historical Linux run (2026-12-18, earlier environment): workspace validation
passed 157 Rust tests at the time (before the additional storage-engine
format-v2, Windows service/control-api/Windows-ABI/DPAPI, desktop, and iSCSI
tests were added), including 4 Android JNI host tests and 3 Android transport
loopback tests, with earlier
`./gradlew --no-daemon testDebugUnitTest` passed 7 Android unit tests (5
capacity parser + 2 pairing fingerprint formatting); release native builds
succeeded for three ABIs; all 34 JNI symbol names and Java descriptors matched;
and `./gradlew --no-daemon assembleDebug` produced a debug APK containing all
three ABI libraries. A host-JVM smoke test loaded the Linux `.so` and verified
host open/close, identity generation, transport start/port/auth state, pairing
offer create/cancel, bad-identity rejection, and transport stop. On this
Windows host (2026-12-20) there is still no Android SDK/NDK or device, so the
historical Android app Gradle/APK/JNI-smoke steps above are not reproduced
here; separately, the standalone `protocol/jvm-conformance` harness ran locally
with OpenJDK 17.0.19 and the checked-in Gradle wrapper 9.8.2 (`PASS: 28 HDP v1
vectors decoded and re-encoded with the JVM CRC32C implementation`), and
`.github/workflows/ci.yml` now defines `jvm-conformance` and `android-debug-apk`
jobs on `ubuntu-latest` — but no GitHub-hosted run or artifact exists yet. The
user reports building the latest APK in GitHub Codespaces and running it on a
physical phone; the 2026-12-19 field-run `service.log` shows pairing and an
`ACTIVE` HDP connection over ADB forwarding, but raw Gradle/APK output and
device screenshots were not supplied. As of 2026-12-20 the Rust workspace
passed **367 tests** on Windows (`docs/TEST_RESULTS.md`), including **82
Android Rust tests**:
storage-engine 55 (unit 13: 2 anchor + 2 crypto + 1 format + 8 store
fault-injection/cleanup tests; service 4; store 38: 32 earlier + 6
anchor/rollback/rekey integration tests), server host 5, JNI 9
(3 unit + 6 host, including encrypted create/open/status, wrong-key/mode
errors, create-on-existing protection, and bad-key-length rejection), and
transport 13 (3 unit + 10 loopback, including
first-frame `SESSION_RESET` resumption of a suspended session without a new
session/AUTH, stray-reset rejection, stalled TLS/pairing concurrency, active
session pairing, wildcard IPv4/IPv6 probing, and the 16-connection cap).

Later-pass note (2026-12-21): the workspace now passes **375 tests** (0
failed), with `android/transport` at 15 tests (3 unit + 12 loopback) after
adding paired-client `HDXP`/`HDPX` prefix routing with replay for re-pairing
during an active offer, and `windows/service` at 42 including the 6
pre-existing `src/main.rs` SCM-argument tests omitted from the earlier 367
summary. The 2026-12-20 passes updated Android transport/JNI sources for the private pairing
accessors, `Zeroizing` identity bundle, heartbeat/reconnect session resumption,
concurrent bounded workers, dual-stack binding, monotonic clocks, cancellable
reads, JNI panic/lifecycle hardening, format-v2 storage-core anchor/rekey/cleanup
APIs, and (latest) encrypted JNI create/open + status getters with the
Keystore-wrapped volume-key app flow (new `VolumeKeyStore.kt`, changes to
`HyperDriveService.kt`, `StorageFiles.kt`, `MainActivity.kt`, and
`NativeBridge.java`); they were not rebuilt as an NDK `.so` or run through a
JVM/device here. The latest Kotlin/Java edits are **uncompiled on this host**;
user-reported Codespaces build is not independently logged here. See
[../docs/TEST_RESULTS.md](../docs/TEST_RESULTS.md) and
[../docs/KNOWN_LIMITATIONS.md](../docs/KNOWN_LIMITATIONS.md).

Important platform facts:

- A normal Android app cannot emulate USB mass storage. USB gadget configuration
  needs root/system privileges. USB data paths will use IP bearers (tethering or
  ADB forwarding); Bluetooth is control-only.
- Storage defaults to app-specific external files storage without broad
  `MANAGE_EXTERNAL_STORAGE`; SAF is optional and performance must be validated.
- Sharing requires a foreground service and a persistent notification. The
  foreground service type and duration policies must be tested on target API
  levels and named devices.

See [../docs/BLOCK_STORE_FORMAT.md](../docs/BLOCK_STORE_FORMAT.md),
[../docs/ANDROID_STORAGE.md](../docs/ANDROID_STORAGE.md),
[../docs/ARCHITECTURE.md](../docs/ARCHITECTURE.md), and
[../docs/SECURITY_MODEL.md](../docs/SECURITY_MODEL.md).
