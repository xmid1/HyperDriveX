# HyperDrive X — Security Model

Status: **PARTIAL IMPLEMENTATION**. Implemented pieces: TLS 1.3 (Rustls 0.23 +
ring) with exact certificate pinning, mutual certificates, one-time `HDX1:`
pairing offers, TLS-exporter HDP AUTH with zeroizing AUTH key types; Android
Keystore AES-256-GCM wrapping of the device identity bundle and of the random
volume key for new format-v2 stores (app flow uncompiled/device-untested here,
with legacy plaintext-v1 stores still opening unencrypted and no automatic
migration); Windows
current-user DPAPI identity custody and DPAPI-wrapped vault keys; format-v2
AES-256-GCM at-rest encryption of data slots, journal payloads, and checkpoint
run lists (Argon2id password KDF or raw/DPAPI key, key verifier,
domain-separated nonces/AAD) with a persisted, HMAC-SHA256-authenticated
monotonic nonce allocator and authenticated superblocks, optional external
monotonic rollback-anchor APIs (`RollbackAnchor`/reference `AnchorFile`) and
whole-store rekey in `android/storage-engine`; RFC 5869 HKDF-SHA256
epoch key derivation and zeroizing key helpers isolated in
`windows/encryption::legacy`;
identity import key-match validation, zeroizing identity bundles, private
pairing fields with redacted `Debug`, and per-IP/global pairing failure
limits; loopback-only token-authenticated control API with redacted `Debug`,
in-server loopback bind validation, bounded concurrent connections, and
per-peer/global invalid-token rate limits;
versioned IOCTL ABI with validation; Android transport bounded concurrent
workers (cap 16), dual-stack wildcard binding, monotonic clocks, cancellable
TLS/pairing reads, and JNI `guard_jni` panic containment/lifecycle-atomic close,
with encrypted format-v2 create/open and status getters (38 exports total) wired
for new Android app stores using a Keystore-wrapped volume key (Kotlin/Java
uncompiled and device-untested here; legacy plaintext-v1 stores still open
unencrypted with no migration); optional loopback-only,
unauthenticated (`AuthMethod=None`) iSCSI target whose in-house loopback tests
pass and which a user reports using with the real Windows iSCSI Initiator in a
2026-12-19 field run over ADB forwarding (`service.log` + diagnostics supplied;
raw Disk Management/NTFS output, TRIM, reconnect, and benchmarks unverified and
not reproduced here). Not implemented or unverified:
independent review of HDP AUTH/TLS pairing, a hardware-rooted default external
anchor or vault/Android wiring of rollback anchors (`AnchorFile` is only a
reference file, not a hardware root of trust), rekey UI/vault/Android wiring
(whole-store rekey exists only in the storage core), non-exportable
Keystore/CNG TLS keys, per-computer permissions and individual
revocation, per-user control authorization or protection for a leaked valid
control token, QR/SAS pairing, discovery, hardening of the driver device ACL,
iSCSI authentication (no CHAP), and the kernel
driver itself (written but never
built against the real WDK or run). The HDP CRC fields are not security
features; iSCSI CRC-32C digests are integrity checks, not authentication.

Later-pass note (2026-12-21): on the disposable Azure-hosted test VM with
disposable test-only signing, the WDK-built `HyperDriveVmd` was installed and
started as `ROOT\HYPERDRIVEVMD\0000`, and `HyperDriveXService` started as
LocalSystem and opened the real driver via the bridge (`GET_VERSION` ABI v1,
driver 0.3.0; `TEST_RESULTS.md` sections 10.14 and 10.16). This is not
production signing; production attestation/HLK, SCSI/I/O runtime, DPAPI
restart persistence, and the driver device ACL remain unverified.

Second later-pass note (2026-12-21): on the disposable VM, the LocalSystem
service's loopback control API `status` returned bridge active with driver
0.3.0/ABI 1/queue limits 64; after `Restart-Service HyperDriveXService` the
DPAPI identity/fingerprint persisted unchanged, no new identity was generated,
and the bridge reopened the driver (`TEST_RESULTS.md` section 10.17). Effective
ACLs showed fresh `control.token`/`identity.dpapi` inherited `Users:(I)(RX)`;
after the installer's post-start ACL step was rerun on the VM, `icacls`
confirmed `control.token` = Administrators/SYSTEM `(F)` + Users `(R)` and
`identity.dpapi` = Administrators/SYSTEM `(F)` only, both without inherited
ACEs (`vault.key.dpapi` absent, branch unverified; `TEST_RESULTS.md` section
10.18). Steady-state phone-driven SCSI/IOCTL runtime, the driver device ACL,
production attestation/HLK, and independent review remain unverified.

Third later-pass note (2026-12-22): added a **test-only** host-side virtual
phone simulator (`tools/virtual-phone`, `scripts/virtual-phone.ps1`) for local
service/desktop development and loopback tests. It deliberately stores device
identity (`identity.bundle`), encrypted-store `volume.key`, paired-client
fingerprints, and the active pairing offer as plain files in its data directory
(no Android Keystore, Windows DPAPI, or dedicated ACL hardening). Anyone who
can read that directory can steal the simulator identity/volume key or active
one-time `HDX1:` code; use disposable local test directories only, never real
data, and never commit/share them. This tool does not alter the production
Android/Windows custody model and does not replace real phone/APK/Keystore
verification; local loopback smokes (auto-pair/connect and FUA write/flush/
read/UNMAP through the service control API) are host-side evidence only
(`TEST_RESULTS.md` section 10.21). VM pairing/SCSI evidence, real device
Keystore tests, production signing, and independent review remain pending.

Fourth later-pass note (2026-12-22, VM): on the disposable Windows 11 test VM,
the test-only simulator auto-paired/connected through the loopback control API
to the already-installed `HyperDriveXService` on `127.0.0.1:47610` (`ACTIVE`,
session `4077812123131524211`, paired client fingerprint `6ebf82bb...`) and
passed FUA write + flush + readback plus UNMAP-to-zero verification at LBA
`2621439` (`TEST_RESULTS.md` section 10.22). This confirms the simulator and
installed service's control-API pairing/remote-I/O path in a same-VM loopback
setup only; it does not change the plain-file custody warning, and desktop-UI/
cross-machine pairing, real phone/APK/Keystore/JNI, `CONFIGURE_DEVICE`,
driver-bridge/SCSI/disk/NTFS/IOCTL/I/O/Driver Verifier, production signing,
and independent review remain pending. The installed service binary was not
confirmed rebuilt from `82caf31` during that run.

Fifth later-pass note (2026-12-30, disposable VM only): with the test-only
`hyperdrive-virtual-phone` backend (plain-file custody, not Android Keystore),
the real test-signed `HyperDriveVmd` 0.3.1 path was exercised on the disposable
VM: clean WDK `10.0.26100.0` Release|x64 build; test-signed only (disposable
certificate thumbprint `76DF2EA267FA305341397C93C45F47F2EB91272D`); loaded after
a clean reboot via `oem14.inf` as `ROOT\HYPERDRIVEVMD\0000`; a persistent 10 GiB
GPT/NTFS disk survived the reboot/driver replacement. `HyperDriveVmd` 0.3.0 had
failed TRIM with `StorageWMI 43022`; commit `10749dd` added SCSI VPD page `0xB2`
and `READ CAPACITY(16)` LBPME/LBPRZ and bumped to 0.3.1. `Optimize-Volume
-ReTrim` completed 100%, bridge requests completed with `failed_requests=0`,
backend allocation fell `17968 -> 9777` blocks after simulator restart/reconnect
(`trim_allowed=true`), post-trim 4 MiB write/flush/read matched SHA-256,
`chkdsk E: /scan` was clean, and 16 concurrent `robocopy /MT:8` files matched
all hashes (`TEST_RESULTS.md` sections 10.26-10.27). The LocalSystem service's
explicit user-started ETW present-cadence FPS monitor produced positive real
presents for `msedge.exe`, `dwm.exe`, `hyperdrive-desktop.exe`, and
`WindowsTerminal.exe` (`malformed=0`), stopped cleanly without leaking
`HyperDriveXFpsMonitor`, and did not auto-start after service restart; the VM
desktop showed live readings and verified Start/Stop/tab-leave cleanup
(`TEST_RESULTS.md` section 10.25). No ETW injection/hook/overlay exists, and
Present-call cadence is not GPU frame time or display scanout. Still open:
driver device ACL, Driver Verifier, hard power-cut durability (clean reboot
only), mid-I/O disconnect/cancel/saturation, uninstall/reinstall cleanup,
production signing/attestation/HLK, real phone/APK/Keystore/JNI, real-game FPS
or ETW CPU/memory overhead measurements, storage/transport benchmarks, and
independent security review.

Date: 2026-12-20

## 1. Security goals

1. Only authorized Windows computers can connect to an Android storage service.
2. All network/USB-IP traffic is confidential, integrity-protected, and
   authenticated in transit.
3. A network attacker cannot read or modify block data, replay old sessions, or
   impersonate either endpoint.
4. The Android device remains the policy authority; Windows cannot escalate
   permissions.
5. At-rest encryption, when enabled, protects block data and journal contents if
   storage is copied without the keys.
6. A disconnected or failed session never causes silent data corruption or false
   durability reports.
7. Driver and service input validation treats the peer and its responses as
   untrusted.
8. Secrets are not logged and are kept in platform-protected storage.

## 2. Non-goals and honest limitations

- HyperDrive cannot protect data after a fully compromised Android OS with
  unlocked keys, a compromised Windows kernel, or physical attackers who can
  extract hardware keys.
- HDP CRC32C is not authentication; it detects accidental corruption.
- The project does not invent encryption algorithms, hide encryption details, or
  claim formal verification.
- A virtual/remote disk does not defeat anti-cheat, DRM, or launchers that
  deliberately reject non-local storage.
- Traffic analysis (connection timing, approximate volume) may still be possible
  even with TLS.
- The phone cannot be a USB mass-storage device without root/system privileges.

## 3. Assets

| Asset | Protection today | Gaps / notes |
| --- | --- | --- |
| Block data and journal in transit | TLS 1.3 with mutual certificates, client certificate fingerprint allow-list on Android, HDP AUTH over TLS exporter; AUTH key types zeroize on drop and engines borrow configured keys | AUTH profile unreviewed; no device/two-machine verification here; AUTH runs only on a fresh session open, while `SESSION_RESET` reconnect relies on pinned mutual TLS 1.3 |
| Block data and journal at rest | Format v2 AES-256-GCM for data slots, journal payloads, and checkpoints; HMAC-SHA256-authenticated superblocks with a persisted monotonic nonce allocator; optional external rollback-anchor APIs (`RollbackAnchor`/reference `AnchorFile`) and whole-store `rekey_with_key`/`rekey_with_password` in the storage core. Windows vault uses format v2; the Android JNI boundary now exposes encrypted v2 create/open plus status getters, and the app creates/opens new stores as encrypted v2 with a Keystore-wrapped volume key while existing legacy plaintext-v1 stores still open unencrypted (Kotlin/Java uncompiled and device-untested here) | Whole-file rollback to an older coherent snapshot is not detectable without trusted external state; `AnchorFile` is a reference checksummed file, not a hardware root of trust; anchors/rekey are not wired into the vault, JNI, or Android app; rekey is a host-tested whole-file temp+rename rewrite; no Android v1→v2 migration or encrypted/plaintext fallback |
| Android device identity bundle | AES-256-GCM wrapped by Android Keystore key in app-private preferences; `to_bundle()` returns `Zeroizing<Vec<u8>>` and `from_der` verifies the private key matches the certificate | Key is not a non-exportable Keystore TLS key; untested on device; Keystore not always hardware-backed |
| Android volume key | Random 256-bit volume key wrapped by an Android Keystore AES-256-GCM key (`hyperdrive_volume_wrapping_key`; Base64 blob in `hyperdrive_secrets`/`wrapped_volume_key`, 62 bytes, version 1, 12-byte IV, 32-byte ciphertext + 16-byte tag, AAD `HDX-VOLUME-KEY-V1`); used for new format-v2 stores; cleared on erase; app passes it only to `nativeOpenServerEncrypted` and zeroes the Java array in `finally`, while JNI holds its copy in `Zeroizing<Vec<u8>>` | Kotlin/Java code uncompiled and device-untested here; Keystore may be software-backed on some devices; raw unwrapped key lives in app/native process memory while the store is open and raw `[u8; 32]` copies inside `storage-engine` are not yet explicitly zeroized; legacy plaintext-v1 stores have no wrapped key and are not migrated; no anchors/rekey UI |
| Test-only virtual phone state (`tools/virtual-phone`) | Simulator-only data directory for local tests: `identity.bundle`, `volume.key` (encrypted mode), `paired_clients.txt`, and active `pairing_offer.txt` are plain files with normal filesystem permissions; optional service `control.token` is read only for same-machine control-API auto-pair | **Not production custody:** no Android Keystore, DPAPI, or dedicated ACL protection; anyone reading the data directory can copy the identity/volume key or active one-time pairing code. Use disposable directories only, never real user data, never commit/share; does not replace real Android device/APK/Keystore verification |
| Windows service identity | `identity.dpapi` protected with current-user DPAPI (no `CRYPTPROTECT_LOCAL_MACHINE`); identity bundle zeroized in memory and key-match validated on import | Under LocalSystem, DPAPI is machine/service-account bound; not portable between accounts. Later-pass note (2026-12-21): `HyperDriveXService` ran as LocalSystem on the disposable VM, generated DPAPI identity `9cbdca2a93a71cafa011079dd88db167`, and after a service restart unprotected it with the same identity/fingerprint without generating a new one (`TEST_RESULTS.md` section 10.17); observed `Users:(I)(RX)` inheritance on the blob was fixed by installer post-start ACL tightening, verified on the VM (`identity.dpapi` = Administrators/SYSTEM `(F)` only, no inherited ACEs; section 10.18) |
| Windows control token | `control.token` (64 hex), compared in constant time; server rejects non-loopback binds inside `start_with_config`; caps concurrent connections (default 16) and rate-limits invalid tokens per peer/global (defaults 5 per 60 s and 32 global, up to 64 tracked peer buckets); client rejects non-loopback addresses before dialing | Installer grants local `Users` read on the token so the desktop app can connect; any local user who reads it can command the service. A valid token always bypasses the invalid-token limiter, loopback peers share `127.0.0.1` (so the per-peer budget is effectively host-wide), and there is no per-user authorization or protection for a leaked valid token. Later-pass note (2026-12-21): on the disposable VM fresh `control.token` inherited `Users:(I)(RX)` (not explicit `R`) because the service creates it after the installer's pre-start grant; the installer now re-applies `/inheritance:r` with explicit `Users:R` after startup, verified on the VM (`control.token` = Administrators/SYSTEM `(F)` + Users `(R)`, no inherited ACEs; `TEST_RESULTS.md` sections 10.17-10.18) |
| Windows vault key | Argon2id password-derived 32-byte key, or random 32-byte key stored as DPAPI blob (`vault.key.dpapi`); `KeyHierarchy`/`Vault` helpers are isolated in `hyperdrive_encryption::legacy`, use RFC 5869 HKDF-SHA256 epoch derivation, and implement `ZeroizeOnDrop` | Wrong-key/corrupt data returns error; losing key/password is unrecoverable; helper epoch keys changed vs older SHA-256 builds and helpers are in-memory/legacy with no persisted derivation compatibility to preserve; vault does not expose rekey/anchor wiring |
| Paired records (Android/Wnd) | Android: in app-private preferences; Windows: `paired_servers.json` (fingerprints, endpoints, names, timestamps) | No integrity binding or per-computer permissions |
| Session state | Memory only; random IDs; expiration on Android session engine; Windows heartbeats enabled (2 s / 10 s) and lazy reconnect resumes the same suspended session with `SESSION_RESET` + bootstrap | Reconnect relies on pinned mutual TLS 1.3 (AUTH is not repeated on reset); in-flight operation errors are not retried silently; reset rejection is terminal; loopback-tested only, not field/device verified |
| HDP traffic | TLS 1.3 confidentiality/integrity | — |
| Driver control interface | Kernel IOCTL validation in `service.c`; device accessible only through Storport-owned device object | No restrictive custom security descriptor; default device ACL not verified. Later-pass note (2026-12-21): the test-signed driver installed/started as `ROOT\HYPERDRIVEVMD\0000` on the disposable VM and the service opened it/`GET_VERSION` (`TEST_RESULTS.md` sections 10.14 and 10.16); SCSI/IOCTL runtime and device ACL remained unverified. Later-pass 2026-12-30: test-signed 0.3.1 served a persistent 10 GiB GPT/NTFS disk and passed TRIM/UNMAP, post-trim I/O, `chkdsk`, and concurrent-copy hash checks on the disposable VM with the test-only simulator (`TEST_RESULTS.md` sections 10.26-10.27); device ACL, Driver Verifier, hostile-completion paths, hard power-cut, and production signing remain unverified |
| Loopback iSCSI target (`windows/iscsi`) | Bound to loopback only (config validation + server validation); off by default (`iscsi_enabled=false`); optional forced `iscsi_read_only`; CRC-32C header/data digests; bounded connections/logins/text/deferred bytes/remote payload; malformed PDUs rejected or connection closed; SCSI commands still gated by the phone's negotiated policy over the pinned HDP connection | **No iSCSI authentication (`AuthMethod=None`, no CHAP):** any local process/user that can connect to `127.0.0.1:3260` while enabled can log in and issue SCSI commands within phone/read-only policy. CRC-32C is not authentication. No persistent reservations/MPIO/iSER/boot; real Microsoft iSCSI Initiator behavior is user-reported in one 2026-12-19 field run (not reproduced here; raw Disk Management/NTFS output, TRIM/`unmaps=0`, reconnect, and benchmarks unverified); keep disabled when not in use |
| Driver bridge diagnostics / Gaming Mode | Read-only bridge diagnostics in `StatusReport.driver_bridge`; Gaming Mode toggle (`set_gaming_mode`) requires the same bearer-token control auth and is persisted in `config.json`; bridge completes salvageable truncated packets with `INVALID_REQUEST` | Earlier diagnostics reflected host-harness/stub behavior; later-pass note (2026-12-21): the service bridge opened the real test-signed driver and logged `GET_VERSION` on the disposable VM, but control-API diagnostics, steady-state polling/SCSI runtime, and Gaming Mode performance remain unverified (`TEST_RESULTS.md` section 10.16). Further later-pass note (2026-12-21): control-API `status` now reports `driver_bridge_active: true` with driver 0.3.0/ABI 1/limits 64, and a service restart kept identity/fingerprint and reopened the driver (`TEST_RESULTS.md` section 10.17). Later-pass 2026-12-30: with driver 0.3.1 and the test-only simulator, the bridge configured 2,621,440 blocks read-write, completed real SCSI I/O/UNMAP with `failed_requests=0`, and recovered after clean reboot/reconnect (`TEST_RESULTS.md` sections 10.26-10.27); Gaming Mode now requests a cooperative 1 ms idle sleep instead of the earlier `yield_now()` busy loop (no busy CPU core; wake granularity depends on Windows timer resolution), and its CPU/latency benefit remains unmeasured. Driver Verifier, mid-I/O disconnect/cancel/saturation, and benchmarks remain unverified; no anti-cheat/performance guarantee |
| Service ETW FPS monitor (`HyperDriveXFpsMonitor`) | Disabled by default; explicit user Start only; LocalSystem/elevated session reads `Microsoft-Windows-DXGI`/`Microsoft-Windows-D3D9` `Present_Start`/`PresentMultiplaneOverlay_Start` events per process ID via bounded rolling 2000 ms aggregation; desktop never talks to ETW and polls the control API about once per second only while the card/tab is active with no request in flight; stops on Stop/tab-leave/disconnect/window-close/service-stop; non-elevated/non-Windows returns `fps_monitor_unavailable`; `DXGI_PRESENT_TEST` ignored; `malformed=0` on the 2026-12-30 VM run with positive presents for four processes (`TEST_RESULTS.md` section 10.25) | Present-call cadence only, not GPU frame time or display scanout; no injection/hook/overlay/anti-cheat bypass; Vulkan/OpenGL/protected/overlay content may be invisible; real-game accuracy, PresentMon correlation, and ETW CPU/memory overhead unmeasured; session start requires LocalSystem/elevated admin (that privilege could start ETW anyway) |
| Pairing codes | Single-use 32-byte token, 120-second TTL, exact server certificate pin; Android expiry checked with its own clock; Windows pairing client only decodes framing and does not locally judge expiry; private fields with accessors, `Zeroizing` token, redacted `Debug`; per-IP failures (5 in 30 s block that IP; up to 64 IPs tracked) and five distinct IPs invalidate the offer | Manual copy only; no QR/SAS; five addresses can still burn an offer (single host cannot alone); does not prevent distributed abuse; independent review pending |

## 4. Threat model

### 4.1 Adversaries considered

1. **Network attacker** on the same Wi-Fi/LAN: passive capture, ARP/DNS
   spoofing, TCP injection, replay, downgrade attempts.
2. **Malicious/compromised Windows client** with valid user access: attempts to
   read unauthorized blocks, bypass read-only, replay writes, exhaust resources,
   or exploit the driver/service boundary.
3. **Malicious Android app** on the same device: tries to read keys, connect to
   the service, or alter the image outside its sandbox.
4. **Stolen phone or storage copy** without keys: offline data exposure.
5. **Malicious peer responses** to the Windows driver/service: malformed
   lengths, short reads, forged success, request-ID confusion.
6. **Local unprivileged Windows process** trying to open the driver device or
   control API, impersonate the service, or connect to the loopback iSCSI
   target while it is enabled.
7. **Supply-chain attacker** in dependencies, installers, or update channels.
8. **Resource-exhaustion attacker** causing journal growth, queue exhaustion, or
   battery drain.

### 4.2 Out of scope

- A fully compromised Android kernel/OS or Windows kernel.
- Physical bus attacks on the phone hardware.
- Coercion and legal threats.
- Side channels not required by the product (e.g., power analysis).
- Protecting data after the user intentionally exports it unencrypted.

## 5. Transport and pairing security

### 5.1 Protocol

TLS 1.3 is mandatory for data and control bearers. The shared implementation in
`shared/secure-transport` uses Rustls 0.23 with the `ring` provider, TLS 1.3
only, ALPN `hdp/1`, mutual certificates, exact SHA-256 certificate pinning, and
a pairing server with one-time 32-byte tokens, rate limiting, and a 120-second
offer TTL. Both Android transport and the Windows connection runtime/service use
this stack; neither uses Conscrypt/Schannel today. The stack and its
configuration require independent security review before production claims.
Pairing offers carry a `Zeroizing` token and private fields with redacted
`Debug`, and the pairing server applies per-IP and global failure limits.

No custom cipher or MAC is invented. Nonce derivation for block/journal
encryption and key-verifier derivation use project-defined domain-separated
SHA-256 (section 7); that is not a standard KDF/DRBG construction and requires
review. Per-epoch data keys in the `windows/encryption::legacy`
`KeyHierarchy`/`Vault` helpers now use RFC 5869
HKDF-SHA256 (fixed salt `HDX-DATA-KEY-SALT-V1`, info
`HDX-DATA-KEY-V1 || epoch_le`) built on `hmac` + `sha2`; that changes helper
derived epoch keys compared with earlier SHA-256 builds (no persisted
derivation compatibility exists for these in-memory/legacy helpers).

### 5.2 Peer authentication

- Each endpoint has a self-signed certificate bound to a random device ID.
  Fingerprints are pinned exactly.
- Android stores its identity bundle encrypted with Android Keystore AES-256-GCM
  in app-private preferences. The Rust identity key is loaded into process
  memory for TLS; it is not a non-exportable Keystore TLS key, and runtime
  behavior is untested on a device.
- The Windows service generates its identity on first start and stores it in
  `identity.dpapi` using current-user DPAPI (`CryptProtectData`, no
  `CRYPTPROTECT_LOCAL_MACHINE`). The desktop never handles the TLS private key;
  pairing and connections happen in the service.
- Android persists paired client certificate fingerprints and rejects all-zero or
  partial records at the JNI boundary.
- Certificate rotation, per-computer key custody, and revocation beyond
  forgetting all paired fingerprints are not implemented.
- `DeviceIdentity::from_der` now verifies that the private key parses and
  matches the certificate public key using `CertifiedKey::keys_match`;
  malformed certificates map to `InvalidCertificate`, malformed/unknown keys
  or mismatches to `InvalidPrivateKey`. `to_bundle()` returns
  `Zeroizing<Vec<u8>>`, `from_bundle` wraps extracted private-key bytes in
  `Zeroizing`, and parsing borrows the DER slice without an extra key copy.
  `private_key()` still returns an owned DER copy required by rustls; its
  comment documents that the ring provider wraps it in `Zeroizing`. Zeroization
  is best-effort memory hygiene. Identity keys remain exportable software keys
  (not non-exportable Keystore/CNG TLS keys).

### 5.3 Pairing

1. On a started Android host the user creates an `HDX1:<base64url>` offer with
   the advertised endpoint, server certificate fingerprint, one-time random
   token, and a 120-second expiration. Only one offer is active at a time.
2. The user copies the code to Windows out of band. The Windows service decodes
   the `HDX1:` framing and connects with exact pinning to the server
   fingerprint; it does **not** evaluate the expiry locally — the Android server
   validates expiry with its own clock and single-use store.
3. The client sends the pairing request (including its own certificate
   fingerprint/identity as required by the protocol) over TLS and the service
   records `paired_servers.json` on success.
4. The Android transport validates the token, tracks failures per peer IP (and
   globally), and persists the Windows client fingerprint. `PairingOffer` and
   `PairingRequest` fields are private with accessors; tokens are `Zeroizing`
   and `Debug` prints `token: "<redacted>"`. Malformed, unsupported-version,
   self-pairing, and invalid-fingerprint requests are counted and answered with
   `InvalidToken`/`UnsupportedVersion` instead of `NoActiveOffer`.
   `PairingServer::accept` blocks an address after five failures within 30
   seconds without consuming the offer; the offer is invalidated after failures
   from five distinct addresses (each address counted once per offer via
   `counted_global`, up to 64 tracked addresses, so one address cannot burn the
   offer alone). Window expiry resets an address's local count without
   re-enabling its global count. A distributed attacker with five addresses can
   still burn an offer, and the 64-address table can evict the oldest entry.

   Later-pass note (2026-12-21): when a pairing offer is active, an
   already-pinned client certificate is routed by the first four decrypted
   bytes of the TLS stream (`HDXP` to the pairing exchange, any other prefix to
   HDP session handling) using a replay buffer in `ServerStream`. This lets a
   previously paired Windows identity re-pair after desktop state loss without
   breaking paired HDP reconnects during an active offer. Local loopback tests
   were added; phone/VM verification remains pending.

There is no QR code, SAS/PIN flow, per-computer permission dialog, individual
revocation, or active-session kill UI. Paired fingerprints live in app-private
preferences on Android without separate integrity binding. Pairing is not
production-ready until device testing and independent review complete.

### 5.4 HDP-level authentication

Baseline v1 relies on TLS client certificates. A proposed profile is implemented
in the sans-I/O session engine:

- Method 1: 32-byte pairing key with HMAC-SHA-256.
- Method 2: 32-byte TLS exporter value with HMAC-SHA-256.
- The proof binds both nonces, both device names, the negotiated payload limit,
  both feature sets, the HELLO request ID, and the AUTH request ID.
- Domain strings: `HDX-HDP-AUTH-PAIRING-HMAC-SHA256-V1` for method 1, and
  `HDX-HDP-AUTH-TLS-EXPORTER-TRANSCRIPT-V1` for method 2; the TLS exporter label
  is the distinct string `HDX-HDP-AUTH-TLS-EXPORTER-V1` (label and transcript
  domain are separated).
- Proof is `HMAC-SHA-256(K, transcript || challenge)` and compared in
  constant-time.
- Validation hardened in the 2026-12-19 HDP pass: AUTH feature bits can only
  come from AUTH configuration (setting them in `features`/`server_features` is
  rejected), a server with AUTH enabled rejects a HELLO lacking the matching bit
  with one `ERROR UNAUTHENTICATED` (and also checks `AUTH_RESPONSE`), challenge
  and handshake-ERROR request IDs are checked against the HELLO/AUTH_RESPONSE/
  SESSION_OPEN IDs, and a replayed challenge must be identical (the client
  resends stored frames with `REQUEST | RETRANSMIT`).

The TLS-exporter method is wired into the Android transport and Windows
connection/service. The pairing-key HMAC method has no transport custody path.
AUTH is performed when a fresh HDP session is opened after `HELLO`; a transport
reconnect that resumes the same suspended session with `SESSION_RESET` does not
repeat the AUTH exchange and instead relies on the pinned mutual TLS 1.3
transport (the Android server accepts a reset only from the already-pinned
client certificate and a matching suspended session ID).

The Android transport handles TLS handshakes, pairing requests, and active
sessions in bounded per-connection workers (`MAX_CONCURRENT_CONNECTIONS = 16`)
so a stalled peer cannot block the listener indefinitely; `session_gate` still
allows one active HDP session at a time, with additional paired clients waiting
and occupying connection slots. TLS and pairing reads are cancellable in 100 ms
polling slices under the 10 s I/O timeout so shutdown joins workers promptly.
Offer expiry, pairing failure windows, and `ServerHost` timestamps use
monotonic `Instant` elapsed time anchored to the caller-supplied offer epoch,
not wall-clock `SystemTime`. Every JNI `extern "system"` entry point (38 total:
21 host + 17 transport) runs inside `guard_jni`/`catch_unwind` and converts Rust
panics into Java `IllegalStateException` (`native panic: ...`) with safe default
returns; host close is serialized against transport start/registration and
removes matching transports atomically. `nativeOpenServerEncrypted` (existing
12 open parameters plus a trailing `byte[] volumeKey`) validates an exact
32-byte key before touching the path and never includes key bytes in errors;
`nativeEncrypted`, `nativeKeyEpoch`, and `nativeStoreFormatVersion` expose
store status. `NativeHost::open`/`NativeOpenConfig`/`NativeError` keep their
existing behavior, and `NativeBridge.java` mirrors the 38 native
names/descriptors (source audit only). Panic containment covers Rust unwinds
only (not aborts, UB, or FFI misuse), and none of the 38 exports has been
invoked through a real JVM or device here. `android/jni` uses
`unsafe_code = "deny"` with `#[allow(unsafe_code)]` only on the 38 JNI wrappers
because rustc 1.97.1 rejects `#[no_mangle]` under `forbid(unsafe_code)`.
`AuthKey`, `ClientAuth`, and `ServerAuth` implement `Zeroize`/`ZeroizeOnDrop`;
`ClientAuth`/`ServerAuth` are no longer `Copy`, and the session engines borrow
configured keys instead of moving or copying them. Because the wire format and
transcript are unchanged, existing transcript tests still pin the bytes.
The transport and transcript remain untrusted until independently reviewed and
tested end-to-end on target devices.

## 6. Session security

- Session IDs are random, nonzero, and valid for one logical session.
- Every frame carries a session ID after establishment; the server validates it.
- Sequence numbers start at 1 per direction; zero or overflowing sequences fail
  the session after session-ID validation. Gaps and replays are health anomalies,
  terminal sessions reject further frames, and TLS plus duplicate-write
  protection prevent replay effects.
- Idle sessions expire (default 15 minutes on Android).
- Read-only enforcement is server-side; the Windows UI is advisory.
- Fixed and covered by regression tests (audit items #2/#3): pinned duplicate
  cache entries (`BlockWrite`, `SessionClose`, `SessionReset`) are now bounded
  by hard count/byte limits with `BUSY` backpressure instead of growing without
  bound during the dedup window; `BlockWrite` rejected with `BUSY`/`NOT_READY`
  no longer advances `highest_request_id`, so retrying the same request ID is
  accepted.
- Fixed in the 2026-12-19 HDP pass: negotiated `max_payload` bounds each frame
  and the reassembled `PARTIAL` logical payload; `SESSION_RESET` is accepted only
  from `SUSPENDED`; transient `ERROR` responses (`NOT_READY`, `BUSY`, `TIMEOUT`,
  `TRANSPORT_ERROR`) are not cached and retryable writes re-execute under
  duplicate detection; handshake `ERROR` and AUTH request-ID/replay validation
  are enforced. AUTH key types now zeroize on drop and configured keys are
  borrowed; independent AUTH transcript review remains open.
- On Windows, the live client enables heartbeats (`Timeouts::default()`: 2 s
  interval / 10 s timeout) and the service loop calls
  `Runtime::maintain_connection()` on each tick. Transport loss or heartbeat
  timeout sets the HDP session to `SUSPENDED`; the next operation or maintenance
  pass opens a fresh pinned TLS 1.3 stream and performs `SESSION_RESET` +
  bootstrap (`DEVICE_INFO` + `GET_CAPACITY`) before permitting new I/O. The
  reconnect reuses the same HDP session ID and is not a new session open, so
  HDP AUTH is not repeated there; it relies on the pinned mutual TLS 1.3
  transport. An operation already in flight during failure returns an honest
  error without hidden resubmission; a server-rejected reset
  (`ConnectionError::ResetRejected`) is terminal and reported as disconnected.
  Loopback tests cover these paths; real field/device reconnect remains
  unverified.

## 7. At-rest encryption

### 7.1 Format v2 implementation (tested core)

Implemented in `windows/encryption` and `android/storage-engine`
(`docs/BLOCK_STORE_FORMAT.md` has byte-level details):

- Primitive: AES-256-GCM via `aes-gcm` 0.10 (`ring`-free RustCrypto provider in
  the engine; Argon2id via `argon2` 0.5; HMAC-SHA256 via `hmac` 0.12 + `sha2`;
  constant-time compare via `subtle`).
- Data slots are 4120 bytes: nonzero monotonic `u64` sequence + 4096-byte
  ciphertext + 16-byte tag. Journal DATA and COMMIT payloads are each encrypted
  with a fresh monotonic `u64` sequence and flagged `JOURNAL_FLAG_ENCRYPTED`.
- Checkpoints (version 2) are a 128-byte metadata header followed by the
  AES-256-GCM ciphertext+tag of the run list; the run list is never written in
  plaintext. Header identity/metadata fields are bound as GCM AAD.
- Nonces (12 bytes) are derived with SHA-256 over a domain
  (`HDX-BLOCK-NONCE-V1`, `HDX-JOURNAL-NONCE-V1`, or `HDX-CHECKPOINT-NONCE-V1`),
  length-prefixed store prefix/disk UUID, block/record index where applicable,
  key epoch, and the monotonic sequence, truncated to 12 bytes.
- AAD binds data identity: `HDX-BLOCK-AAD-V1` || disk UUID || LBA || block length
  || key epoch || format version (2) || sequence; journal AAD binds
  `HDX-JOURNAL-AAD-V1` || disk UUID || kind || generation || txn id || key epoch
  || sequence; checkpoint AAD binds `HDX-CHECKPOINT-AAD-V1` || disk UUID ||
  key epoch || generation || last txn || capacity || plaintext length ||
  sequence.
- One store-wide monotonic sequence allocator is reserved in durable batches of
  65,536. A reservation is signed into both superblocks with HMAC-SHA256
  (`HDX-SUPERBLOCK-MAC-V1` over bytes `0..228`, including `nonce_high_water` at
  offset 220) and synced before any sequence in the range encrypts data. The
  in-memory allocator fails closed outside the persisted range.
- Recovery sorts superblock candidates by generation then high-water mark,
  checks the constant-time key verifier, verifies the keyed superblock MAC
  (falling back to the other superblock; failure yields
  `Corrupt("superblock authentication failed")`), and resumes the allocator
  above the maximum sequence observed in any authenticated superblock, any
  authenticated checkpoint slot, and any successfully decrypted journal payload
  (including discarded tails). Create reserves 65,536 before the seed checkpoint
  (which consumes sequence 1); a write reserves 2 sequences before encrypting
  DATA/COMMIT; a checkpoint reserves overlay-blocks + 1 and encrypts the
  checkpoint last so it carries the generation's highest sequence.
- Password mode derives the AES-256 key directly with Argon2id and a random
  32-byte per-store salt; raw-key mode takes a caller 32-byte key (the Windows
  vault wraps a random key with current-user DPAPI and stores it in
  `vault.key.dpapi`).
- Key verifier in the v2 superblock: SHA-256 of `"HDX-KEY-VERIFIER-V1" || key ||
  disk_uuid || salt || key_epoch_le`, compared in constant time; mismatch returns
  `WrongKey` before journal/data decryption. It detects a wrong key early and is
  not a substitute for GCM/MAC authentication.
- Wrong/corrupt ciphertext is rejected, never silently zero-filled. The Windows
  vault meta file stores display name, key mode, disk UUID, capacity, sizes, and
  creation time (not the key).
- Optional anchored create/open constructors persist an
  `AnchorRecord { disk_uuid, generation, last_txn, nonce_high_water }` through a
  `RollbackAnchor`. Open requires the record (`AnchorMismatch` when missing or
  for a foreign disk UUID), rejects any recovered field lower than the anchor
  (`RollbackDetected`), and forward-updates the anchor when ahead. `AnchorFile`
  is an 84-byte checksummed `HDXANCH1` file written via temp + `sync_all` +
  rename; it is a reference implementation, not hardware-backed anti-rollback.
- `rekey_with_key` / `rekey_with_password` rotate an encrypted store to
  `key_epoch + 1` with a fresh salt/verifier and a nonce reservation above the
  old persisted high-water mark, rewrite every mapped block (including dirty
  overlay data) and a checkpoint into a same-directory temp file, sync, and
  atomically rename it over the store. Plaintext stores return `NotEncrypted`;
  invalid keys return `Encryption` before mutation. The service maps
  `RollbackDetected`/`AnchorMismatch` to `INTEGRITY_ERROR`.

### 7.2 Residual risks in format v2

1. **Whole-file rollback needs an external anchor kept outside the rollback
   domain.** Superblock HMAC, encrypted/authenticated checkpoints and records
   prevent forging a newer superblock, altering mapped runs, or raising the
   nonce high-water mark. Optional anchored APIs detect restoring the store to
   an older generation/last_txn/high-water tuple when the anchor record remains
   ahead. However, `AnchorFile` is only a checksummed file (not a hardware root
   of trust): an attacker who can roll back the store and the anchor file
   together is undetected, and rolling superblocks back to generation `G` while
   an older generation-`G` journal remains on disk can still replay leftover
   records from that generation. Neither the Windows vault nor Android
   JNI/app/UI wires anchors; TPM/secure-element/remote monotonic custody is
   pending.
2. **Rekey exists only as a host-tested whole-store rewrite; migration is
   absent.** `rekey_with_key`/`rekey_with_password` require free space in the
   same directory and exclusive ownership, rewrite the whole image through a
   temp file and atomic rename, and are not wired to the Windows
   vault/desktop/Android app or power-loss tested on a device. There is still no
   in-place key-rotation log or format migration (v1→v2) in storage.
   `KeyHierarchy`/`Vault` moved to `hyperdrive_encryption::legacy`; the live
   format-v2 path uses `EncryptionEngine` and persisted key epochs directly.
   Those legacy helpers derive epoch keys with RFC 5869 HKDF-SHA256 (changing
   helper-derived epoch keys compared with earlier SHA-256 builds, with no
   persisted derivation compatibility to preserve), and the sans-I/O
   toggle/rotation migration state machine is not used by the live vault.
3. **Android integration is partial:** the JNI boundary and app now expose
   unanchored format-v2 encrypted create/open plus status getters for new
   stores and wrap the random volume key with an Android Keystore AES-256-GCM
   key (Kotlin/Java uncompiled here, no device/Keystore/power-cut verification).
   Existing legacy plaintext-v1 stores still open unencrypted with no automatic
   migration or encrypted/plaintext fallback; anchor integration and rekey UI
   do not exist. Format v2 is used in production code by the Windows service
   local vault and by new Android app stores (unverified on device here).
4. **Creation/rekey cleanup is process-level, not crash recovery:** a
   `PendingFile` RAII guard closes the handle (required on Windows) and removes
   a partial store or rekey temp file when creation/rekey fails before the
   durable commit/rename, and creation writes/syncs are ordered (checkpoint
   `sync_data`, superblock A `sync_data`, superblock B `sync_all`, then anchor
   store). Test-only fault injection covers failed/torn writes and syncs; real
   device power loss is untested.

### 7.3 Windows service secrets and vault

- The service identity is DPAPI-protected (current user; no machine scope). The
  service account's DPAPI keys protect it at rest. (2026-12-21 later-pass
  note: `HyperDriveXService` generated a DPAPI-protected identity while running
  as LocalSystem on the disposable VM; a subsequent service restart unprotected
  the same identity/fingerprint without generating a new identity
  (`TEST_RESULTS.md` section 10.17); a subsequent VM rerun of the installer's
  post-start ACL step confirmed `control.token` = Administrators/SYSTEM `(F)` +
  Users `(R)` and `identity.dpapi` = Administrators/SYSTEM `(F)` only, both
  without inherited ACEs (`vault.key.dpapi` absent, branch unverified;
  `TEST_RESULTS.md` section 10.18; `HyperDriveXService` stayed
  `Running`/`Automatic`).
- The local vault is a separate encrypted store under `vault/`. Password mode
  requires the password on each unlock; DPAPI mode creates a random 32-byte key
  wrapped with current-user DPAPI in `vault.key.dpapi`. `VaultCreateParams`
  debug output redacts the password; vault data and key buffers are zeroized on
  lock/drop where implemented, including the legacy `KeyHierarchy`/`Vault`
  helpers' `ZeroizeOnDrop` implementation in `windows/encryption/src/legacy.rs`
  (best-effort memory hygiene, not a guarantee against core dumps/swap).
- Installer ACLs: data directory `SYSTEM`/`Administrators` full control, local
  `Users` read/execute, `control.token` readable by `Users` (and `config.json`
  read/execute) so the desktop app running as the logged-in user can connect.
  Later-pass note (2026-12-21): the first VM capture showed service-created
  `control.token` and `identity.dpapi` inherited `Users:(I)(RX)`; the installer
  now re-applies explicit post-start ACLs (token `SYSTEM`/`Administrators` full
  control + `Users:R`; identity and `vault.key.dpapi` `SYSTEM`/`Administrators`
  full control only), and a VM rerun confirmed `control.token` =
  Administrators/SYSTEM `(F)` + Users `(R)` and `identity.dpapi` =
  Administrators/SYSTEM `(F)` only, both without inherited ACEs
  (`vault.key.dpapi` absent, branch unverified; `TEST_RESULTS.md` section
  10.18).
  **Consequence:** the control API authenticates possession of a token that any
  local user can read. Any local user can issue control commands (including
  reading/writing an unlocked vault or using paired remote connections through
  the service). There is still no per-user authorization. The server now
  rejects non-loopback bind addresses itself before binding, caps concurrent
  connections/threads (default 16; saturated connections receive
  `AuthResponse { ok: false, error: "control server busy: too many concurrent
  connections" }` and close), and rate-limits invalid tokens per peer IP and
  globally (defaults 5 per peer and 32 global per 60-second fixed window, at
  most 64 tracked peer buckets; expired buckets are pruned and the oldest is
  evicted at the bound). Valid tokens are checked first and always accepted
  without resetting/extending failure windows; malformed auth JSON is not
  counted. All local peers appear as `127.0.0.1`, so the per-peer limit is
  effectively host-wide; a leaked valid token is not rate-limited; limiter
  state is in-memory and resets on service restart. Until the IPC is per-user
  authenticated or the desktop is split per session, the control API must be
  treated as same-machine-user-trusted, not multi-user safe.
- Known service audit gaps: `password: None, use_dpapi: false` falls back to
  DPAPI instead of returning a validation error; control-server protections are
  loopback-tested only (no real multi-user/service-session test). Heartbeat/
  reconnect is implemented (lazy on next I/O/maintenance; single in-flight;
  services still not field-tested for disconnect recovery).
- **Gaming Mode:** a runtime setting persisted in `config.json` and toggled via
  the token-authenticated `set_gaming_mode` control command (reported as
  `StatusReport.gaming_mode`). It has no effect on authentication, encryption,
  authorization, or which I/O is allowed; when enabled, connected, and idle it
  makes the driver-bridge loop request a cooperative `thread::sleep` of 1 ms
  instead of the normal 5 ms (2026-12-30 later pass replacing an earlier
  `thread::yield_now()` busy loop), so it does not intentionally burn a CPU
  core and wake granularity depends on Windows timer resolution. Its
  CPU/latency benefit remains unmeasured. The bridge's diagnostics
  (`driver_bridge_configured`, `driver_bridge_active`, `driver_bridge`) are
  exposed read-only in `StatusReport`; on the 2026-12-30 disposable VM run with
  driver 0.3.1 and the test-only simulator, the bridge was active and completed
  real SCSI I/O/UNMAP with `failed_requests=0` (`TEST_RESULTS.md` sections
  10.25-10.27).

### 7.4 Loopback iSCSI target

- **Trust boundary.** When enabled (`iscsi_enabled=true` via `config.json`, the
  `set_iscsi` control command, or `--iscsi` for one console run), the service
  listens on a loopback address only (default `127.0.0.1:3260`; config
  validation and `IscsiServer` both reject non-loopback binds, and the bind
  address may not collide with a nonzero control port). The target accepts only
  `AuthMethod=None`; CHAP and other methods are rejected with login status
  `0201`. **Any local process or user that can reach the loopback port can log
  in and issue SCSI commands** subject to the phone's negotiated capacity,
  read-only, and TRIM policy and the optional `iscsi_read_only` flag. This is
  comparable to the control-token exposure: same-machine local trust, not
  multi-user isolation. Leave the target disabled when not in use and enable
  `iscsi_read_only` for read-only sharing.
- **Integrity only.** Optional `HeaderDigest`/`DataDigest=CRC32C` catches
  corruption on loopback TCP; it is not authentication and does not protect
  against a local process talking to the port.
- **Authority.** The iSCSI target never adds capacity or loosens policy. Every
  SCSI read/write/flush/unmap is bridged through the service's pinned TLS 1.3 +
  HDP AUTH connection to the Android phone, which stays authoritative.
  `iscsi_read_only=true` can only restrict writes further (and disables TRIM).
- **Input validation and bounds.** Malformed PDUs, bad header digests
  (connection closed), bad data digests (Reject `0x02` + recovery R2T), bad
  sequence numbers, duplicate ITTs, invalid CDBs, and unsupported opcodes are
  rejected or close the connection and counted in `protocol_errors` /
  `last_error`. Resource bounds: `max_connections` default 32, at most 32 login
  requests / 64 KiB login text, 64 KiB accumulated Text input, 16 MiB deferred
  command queue, 4 MiB maximum remote HDP payload, 64 KiB target
  `MaxRecvDataSegmentLength`.
- **No persistent reservations, MPIO, iSER, or iSCSI boot.** The export is
  intended for one loopback Windows session (`MaxConnections=1`,
  `ErrorRecoveryLevel=0`) on the service's single paired-phone connection.
- **Real-initiator behavior is field-reported, not independently verified.**
  Local tests use in-house loopback initiators only. A 2026-12-19 user field
  run supplied `service.log` + diagnostics showing the real Windows iSCSI
  Initiator logging in/out over ADB forwarding (one active 1 GiB session,
  `logins=3`, `logouts=2`, 41,326 SCSI commands, 27,721 reads, 13,222 writes,
  2 flushes, zero rejected logins, zero protocol errors) and the user reports
  Disk Management/GPT/NTFS plus installing and launching Counter-Strike 1.6
  from the disk. Raw Microsoft `iscsicli` / Disk Management / NTFS output,
  TRIM/UNMAP (`unmaps=0`), read-only export, disconnect/reconnect mid-mount,
  Wi-Fi/tethering, SCM installation, and any storage benchmark remain
  unverified; the target still has no CHAP and remains loopback-only, so the
  local trust boundary above is unchanged.

### 7.5 Test-only virtual phone simulator (`tools/virtual-phone`)

- **Purpose and non-production status.** The host-side simulator exists to
  exercise the real Android transport/server/storage crates and the Windows
  service control API locally without an Android phone or emulator. It is
  test-only tooling, not a third user-facing app and not an Android runtime;
  local loopback smokes do not replace real-phone/APK/Keystore or VM/SCSI
  verification.
- **Plain-file custody risk.** `identity.bundle` (private key + certificate)
  and, for encrypted stores, the raw 32-byte `volume.key` are stored unencrypted
  as ordinary files in the simulator data directory (default
  `%LOCALAPPDATA%\HyperDriveX-VirtualPhone`); `paired_clients.txt` and the
  active one-time `HDX1:` code in `pairing_offer.txt` are also plain files.
  There is no Android Keystore/Windows DPAPI wrapping and no dedicated ACL
  tightening. Because format-v2 at-rest encryption uses a separately generated
  Windows service vault key, a copied simulator directory does not expose the
  service vault, but it does expose the fake phone's TLS identity, volume key,
  paired-client list, and any live pairing code. Treat simulator directories as
  disposable local test state: do not place real data there, do not commit or
  sync them, delete them when finished, and do not reuse simulator identities
  as production credentials.
- **Control-token access.** Same-machine auto-pair reads the service's
  `control.token` (from `--service-data-dir`, `--control-token-file`, or the
  default data directory) and uses its existing local-user trust exposure to
  issue `Pair`/`Connect`/remote-I/O verification commands. `--verify-io`
  performs a write/FUA/flush/read/UNMAP round-trip through the service control
  API, so point it only at a disposable service/phone store. Manual
  cross-machine pairing (`--no-auto-pair`) avoids giving the simulator the
  service token and uses only the one-time `HDX1:` offer pasted into the
  desktop app; the advertised host/port must still be reachable by the desktop.
- **VM evidence (2026-12-22 later pass).** On the disposable Windows 11 test
  VM, the simulator ran in the same loopback control-API flow against the
  already-installed `HyperDriveXService` on `127.0.0.1:47610` (`--verify-io`,
  session `4077812123131524211`, `ACTIVE`, paired client fingerprint
  `6ebf82bb...`); it passed FUA write + flush + readback and UNMAP-to-zero
  verification at LBA `2621439` (`TEST_RESULTS.md` section 10.22). This is
  same-VM loopback control-API/simulator evidence only: the plain-file custody
  risk above is unchanged, and it is not desktop-UI/cross-machine pairing,
  real Android/Keystore/APK/JNI, or driver/SCSI/disk/NTFS/I/O/Driver Verifier
  evidence. Later-pass 2026-12-30: the simulator served as backend for the
  real test-signed `HyperDriveVmd` 0.3.1 GPT/NTFS/TRIM/I/O tests on the
  disposable VM (`TEST_RESULTS.md` sections 10.26-10.27); custody remains
  plain-file test-only, not real Android/Keystore/APK/JNI evidence.

## 8. Kernel interface security (design and current state)

The Windows peer and Android device are untrusted from the kernel's point of
view. In the written driver:

- `HwStartIo` validates path/target/LUN, CDB length/direction, transfer length,
  LBA range overflow, alignment, read-only state, and configured geometry
  before queueing. Only 4 KiB blocks and at most 256 blocks per request.
- The driver never parses HDP or TLS and never trusts a phone-provided capacity
  beyond the value user mode configures; user-mode configuration is validated
  for ABI version, sizes, block size, flags, nonzero capacity/serial, and ranges.
- Completions are validated for envelope/packet framing, request ID claim
  (stale/mismatched IDs are acknowledged without touching the current SRB),
  payload length semantics, and READ buffer availability before completing the
  SRB. Bad semantic payloads fail the SRB with ABORTED COMMAND.
- Sense data is generated in-kernel per mapped status; error statuses never
  complete an SRB as success.
- The driver does not expose a custom control device; only Storport's service
  IRP path is used.

Not yet done/unverified (original list, updated with later-pass status):

- Real WDK build and disposable-VM load now succeeded with test-signed
  `HyperDriveVmd` 0.3.1 (WDK `10.0.26100.0`, `oem14.inf`,
  `ROOT\HYPERDRIVEVMD\0000`). Driver Verifier has not been run, so memory
  lifetime, IRQL rules, timeout/cancel races, hostile-completion handling,
  surprise removal, and PnP power transitions remain unproven.
- No custom restrictive security descriptor on the adapter device; the default
  root-enumerated device ACL and who can send `HDX_IOCTL_ENVELOPE` have not been
  verified. Assume any local user might be able to open the device until tested
  and locked down.
- The service bridge completes truncated packets that still carry a nonzero
  request ID (first 16 bytes) with `HDX_STATUS_INVALID_REQUEST` so the driver
  slot can be resolved; packets shorter than 16 bytes or with request ID 0
  cannot be matched to a slot, so they are logged and dropped (reset/abort
  clears the slot). The 2026-12-30 disposable-VM run exercised the normal path
  through the real driver (open/`GET_VERSION`, `CONFIGURE_DEVICE`, GPT/NTFS
  disk, SCSI I/O, flush, UNMAP, post-trim I/O, `chkdsk`, concurrent-copy
  hashes; bridge `failed_requests=0`; `TEST_RESULTS.md` sections 10.26-10.27),
  but hostile/truncated completions, duplicate/stale request IDs, and
  error-injection paths against the real driver remain unverified (they were
  covered only by pure tests, the 327-check host harness, and the earlier
  missing-device smoke).
- Test signing is for isolated VMs only; no Microsoft-signed production driver
  exists. Production attestation/HLK, broader Windows builds, and independent
  security review remain pending.

## 9. Logging and privacy

Never log passwords, PINs, pairing tokens, KEKs/DEKs, TLS secrets, block
contents, file contents, or raw HDP payloads with user data. The service log file
records events, component names, and error messages; the control API logs
response is for diagnostics. Control API request/response models redact secrets
and block data in `Debug` (`RemoteReadResult` and `VaultReadResult` print
`data: "<redacted>"`; pair requests and vault create params redact secrets).
Pairing offers/requests redact tokens, identity bundle APIs return `Zeroizing`,
and AUTH/encryption key types implement zeroization where noted above.
Zeroization is best-effort and cannot erase copies made by third-party
libraries or captured in crash dumps. Logs are local; there is no telemetry.
Diagnostic bundles and scrubbing do not exist yet.

## 10. Supply chain and updates

- Pin dependency versions and commit the lockfile. The repository has a `.git`
  history and GitHub `origin/main`. `.github/workflows/ci.yml` (added
  2026-12-20) requests `contents: read` and defines CI jobs for Rust
  lint/tests/release builds (Ubuntu/Windows), JVM vector conformance, and
  Android debug unit tests + a debug-signed test-only APK artifact; it has
  **not run on GitHub-hosted runners yet** (local actionlint/YAML checks and a
  local JVM-conformance run only). Dependency/secret scanning, SBOM, and signed
  builds are not configured.
- Service/desktop binaries and installer scripts are not code-signed; no update
  mechanism or update signing exists.
- The kernel driver requires Microsoft attestation/HLK signing for distribution;
  no signed package exists and users must never disable Secure Boot or driver
  signature enforcement on a primary machine.
- The previously misplaced root `install.sh` was an unrelated 61,586-byte
  Polygate Linux installer (SHA-256 `6A970DF5417C0ABFF624380BBA8C1D1E2577028ED7B1FB811278CBC2CB7DF8DA`).
  It was never executed, is quarantined as `.txt` under `installer/quarantine/`
  for audit, and the root `install.sh` is now a safe local build/test helper.

## 11. Verification plan

- Threat-model review at each phase; update this document when design changes.
- Protocol fuzzing and malformed-packet tests (short fuzz smoke runs were done
  earlier; sustained campaigns and session-sequence fuzzing are pending).
- TLS configuration tests: version/cipher policy, pin mismatch, expired cert,
  wrong identity, replayed token, concurrent pairing attempts.
- Pairing tests: token reuse, expiry, rate limiting, revocation, certificate
  rotation; QR/SAS once implemented. Loopback tests now cover single-use
  consumption, per-IP blocking and recovery after the 30-second window,
  distinct-IP offer invalidation, malformed/unsupported/self-pairing requests
  over TLS, private fields/accessors, and redacted `Debug`. Revocation and
  QR/SAS remain pending.
- Secret-hygiene tests: RFC 5869 HKDF-SHA256 vectors (Case 1 PRK/OKM plus
  epoch-bound `derive_data_key` vectors for the legacy helpers in
  `windows/encryption::legacy`), `ZeroizeOnDrop` assertions for AUTH
  and encryption types, identity key/certificate mismatch rejection, and
  redaction tests for read results and pairing values.
- Storage tests: tampered ciphertext, nonce reuse regression (`windows/encryption`
  has a distinct-sequence regression test), rollback/forgery of superblocks,
  checkpoints and journal records (tested in `android/storage-engine`, 38 store
  tests / 55 storage tests total: nonce reservation, checkpoint tamper,
  high-water recovery, anchored create/open/rollback/forward-update, rekey
  key/password/overlay/trim rotation, creation cleanup and torn-write/sync
  fault injection), journal corruption, key loss, interrupted migration, and
  Android integration tests for v2 encryption. Whole-file rollback without an
  external anchor kept outside the rollback domain remains a documented
  residual risk; `AnchorFile` is only a reference file, and the vault/Android
  app do not wire anchors or rekey yet.
- Reconnect tests: heartbeat timeout detection, suspension on transport loss,
  `SESSION_RESET` resumption preserving session ID and bootstrap geometry,
  honest in-flight failure without resubmission, terminal reset rejection, and
  Android first-frame `HELLO` vs `SESSION_RESET` dispatch are covered by
  loopback host tests. A real phone/field disconnect/reconnect (including
  Wi-Fi/tethering and mid-mount Windows behavior) remains pending.
- Android transport/JNI hardening tests: 13 `android/transport` tests (3 unit:
  monotonic offer epoch mapping/saturation, monotonic expiry, loopback wake
  mapping; 10 loopback: stalled TLS handshake and stalled pairing request do not
  block pairing or prompt shutdown, concurrent pairing during an active HDP
  session, wildcard IPv4/IPv6 pair probes, 16-slot connection cap rejection and
  recovery, plus the existing reset/resumption/bad-proof cases) and 6
  `android/jni` tests (2 unit: panic payload formatting and deterministic
  close-vs-transport-start lifecycle race avoiding use-after-close; 4 host JNI
  boundary tests). These are Rust host/loopback tests only — no real JVM
  invocation, NDK build, APK, or device run. Later-pass note (2026-12-21): two
  loopback tests were added for paired-client re-pairing and paired HDP
  connection during an active pairing offer (`android/transport` is now 15
  tests: unit 3 + loopback 12), including first-four-byte `HDXP`/`HDPX` prefix
  dispatch with replay; still host/loopback only, no device run.
- Windows driver tests under Driver Verifier with hostile user-mode responses,
  short reads, duplicate completions, stale request IDs, timeout/cancel races,
  surprise removal, and power transitions — all still pending. Later-pass
  2026-12-30: the real WDK build/load and functional GPT/NTFS persistence,
  TRIM/UNMAP, post-trim I/O, `chkdsk`, and concurrent-copy hash checks passed on
  the disposable VM with test-signed 0.3.1 and the test-only simulator
  (`TEST_RESULTS.md` sections 10.26-10.27); hard power-cut, mid-I/O
  disconnect/cancel/saturation, Driver Verifier, and uninstall/reinstall
  cleanup remain pending.
- ETW FPS monitor (`HyperDriveXFpsMonitor`): unit tests cover aggregation and
  lifecycle, and the primary host verified non-elevated failure
  (`access denied (error 5)`), no-session/no-leak cleanup, and desktop card
  smoke (`TEST_RESULTS.md` section 10.24). Later-pass 2026-12-30: on the
  disposable VM the LocalSystem positive path captured real presents for
  `msedge.exe`, `dwm.exe`, `hyperdrive-desktop.exe`, and `WindowsTerminal.exe`
  (`malformed=0`), stopped cleanly without leaking the session, and did not
  auto-start after service restart; the VM desktop showed `RUNNING` with live
  readings and verified Start/Stop/tab-leave cleanup (`TEST_RESULTS.md` section
  10.25). Real-game FPS comparison, PresentMon correlation, ETW CPU/memory
  overhead, and Vulkan/OpenGL/protected/overlay behavior remain unverified/
  unmeasured.
- Control API tests: non-loopback rejection in both client (done) and
  `ControlServer::start`/`start_with_config` (done), connection-cap saturation
  and permit release (done), per-peer/global invalid-token limits with window
  recovery and bounded peer tracking (done), and valid-token acceptance without
  resetting failure windows (done); per-user authorization and protection
  against a leaked valid token remain pending.
- iSCSI target tests: in-house loopback tests cover login negotiation/errors,
  CRC32C header/data digests, Reject reasons, CmdSN window, R2T/Data-Out,
  deferred commands, SCSI command set, unit attentions, Text/NOP/TMF/Logout,
  read-only policy, and metrics (61 crate tests + 5 service integration tests).
  A 2026-12-19 user field run (`service.log` + diagnostics) shows real Windows
  iSCSI Initiator login/logout, one active session, 41,326 SCSI commands, and
  zero protocol errors; still pending: raw Disk Management/NTFS/`iscsicli`
  output, TRIM verification (`unmaps=0`), reconnect/read-only tests, iSCSI PDU
  fuzzing, and any authentication design if non-loopback or multi-user use is
  ever considered.
- Test-only virtual phone simulator (`tools/virtual-phone`): 8 host/loopback
  integration tests cover encrypted/plaintext persistence, paired-client
  fingerprint persistence and strict parsing, offer refresh/clear, control-API
  auto-pair/connect, remote I/O verification, and control-token validation.
  Local loopback release smokes additionally verified the console service with
  the simulator (auto-pair/connect, FUA write/flush/readback/UNMAP, restart
  persistence/recovery, and PowerShell wrapper behavior; `TEST_RESULTS.md`
  section 10.21). Later-pass note (2026-12-22, VM): a same-VM loopback
  control-API run against the installed `HyperDriveXService` also verified
  auto-pair/connect (`ACTIVE`, session `4077812123131524211`) and FUA write +
  flush + readback plus UNMAP-to-zero at LBA `2621439` (`TEST_RESULTS.md`
  section 10.22). These remain simulator tests only; plain-file key custody is
  explicitly test-only, and real Android/Keystore/APK/JNI, desktop-UI/
  cross-machine pairing, and driver/SCSI/IO/Driver Verifier verification remain
  pending (the installed service binary was not confirmed rebuilt in that VM
  run). Later-pass 2026-12-30: the simulator served as the backend for the
  real test-signed `HyperDriveVmd` 0.3.1 GPT/NTFS/TRIM/I/O tests on the
  disposable VM (`TEST_RESULTS.md` sections 10.26-10.27); still plain-file
  test-only custody, not real Android/Keystore/APK/JNI evidence.
- Dependency/secret scans in CI; not configured yet (the 2026-12-20 workflow
  has no audit/secret-scan job); no secrets in repository.
- CI workflow coverage limits: the workflow runs fmt/clippy/tests/release on
  GitHub-hosted Ubuntu/Windows runners (Ubuntu excludes DPAPI-bound
  `hyperdrive-service` tests), JVM conformance, and Android debug unit
  tests/debug APK, but it has not run on GitHub yet and has no device/emulator,
  WDK driver, code-signing, benchmark, or dependency/secret-scan jobs; CI
  artifacts are unsigned test binaries and a debug-signed test-only APK.
- Independent review before any production security claim.

## 12. Residual risks

1. Format-v2 whole-file rollback to an older coherent snapshot (or replaying a
   leftover older-generation journal after a superblock rollback) is only
   detectable with an external monotonic anchor kept outside the rollback
   domain; optional `RollbackAnchor` APIs and the `AnchorFile` reference exist,
   but `AnchorFile` is not a hardware root of trust, and neither the vault nor
   Android wires anchors. Whole-store rekey exists in the storage core but is
   not wired to the vault/UI/Android and has no device power-loss test; format
   migration is absent.
2. Unreviewed AUTH/pairing design. Secret-hygiene items (HKDF-SHA256 epoch
   keys, AUTH/encryption zeroization, identity bundle zeroization and
   key-match validation, pairing token redaction and private fields, read-data
   `Debug` redaction) are implemented, and per-IP pairing limits exist, but the
   limiter tracks at most 64 addresses and five distinct addresses can still
   invalidate an offer; format-v2 nonce/verifier KDFs remain project-defined
   SHA-256; zeroization is best-effort.
3. Control token readable by local Users by installer design; no per-user control
   authorization; a leaked valid token bypasses the invalid-token limiter.
   Connection caps, loopback bind enforcement, and bad-token rate limits are
   implemented and loopback-tested only.
4. Driver `HyperDriveVmd` 0.3.1 (test-signed only) built cleanly and passed
   disposable-VM functional GPT/NTFS persistence, TRIM/UNMAP, post-trim I/O,
   `chkdsk`, and concurrent-copy hash checks against the test-only simulator
   (`TEST_RESULTS.md` sections 10.26-10.27), but the device ACL, Driver
   Verifier, hard power-cut durability, mid-I/O disconnect/cancel/saturation,
   PnP power transitions/surprise removal, and uninstall/reinstall cleanup
   remain unverified. Service/desktop binaries are not production-signed and
   no Microsoft production signing/attestation/HLK package exists; production
   distribution requires that signing, and users must never disable Secure Boot
   or driver signature enforcement on a primary machine.
5. Android OEM storage/Keystore variability and foreground-service restrictions;
   encrypted format-v2 store creation/open and Keystore-wrapped volume keys are
   wired into the app for new stores but uncompiled and device-untested here;
   legacy plaintext-v1 stores still open unencrypted with no automatic
   migration; device runtime not reproduced here (the user reports building
   the latest APK in Codespaces and running it on a phone, and the 2026-12-19
   field-run `service.log` shows pairing + an `ACTIVE` HDP session over ADB
   forwarding; raw Gradle/device logs and screenshots were not supplied).
6. Android Keystore custody under an actual app/device remains unverified
   (Keystore may be software-backed), and unwrapped volume-key material is in
   process memory while a store is open. Windows service DPAPI identity under
   LocalSystem was created on the disposable test VM and persisted unchanged
   across a service restart (`TEST_RESULTS.md` sections 10.16-10.17); the
   `vault.key.dpapi` branch, real user-profile installs, and portable/exported
   identity behavior remain unverified.
7. Remote block storage exposes NTFS to latency/disconnects; data integrity
   depends on strict flush and failure semantics. On the 2026-12-30 disposable
   VM, a clean reboot preserved an existing file hash across driver
   replacement, and `Write-VolumeCache`, post-trim 4 MiB write/flush/read hash
   match, `chkdsk /scan`, and concurrent-copy hash checks passed with
   test-signed driver 0.3.1 against the test-only simulator; a hard power cut
   and mid-I/O disconnect/timeout/cancel/saturation remain untested
   (`TEST_RESULTS.md` sections 10.26-10.27).
8. Users can misconfigure capacity or choose DPAPI/password modes they cannot
   recover; the UI must be clear about unrecoverable key loss.
9. Gaming Mode reduces the connected idle polling sleep from 5 ms to 1 ms
   (replacing the earlier `yield_now()` busy loop, so it no longer
   intentionally burns a CPU core; actual wake granularity depends on Windows
   timer resolution). Its latency/CPU tradeoff is opt-in, unmeasured, and must
   not be marketed as a game-performance or anti-cheat feature.
10. The loopback iSCSI target is unauthenticated by design (`AuthMethod=None`);
    while enabled, any local process/user can reach the exported disk within
    phone policy. It is off by default and bound to loopback only, but it
    widens the local attack surface (PDU/SCSI parser). Its real Microsoft
    Initiator behavior is user-reported in one 2026-12-19 field run with
    supplied `service.log` + diagnostics (not reproduced here; raw Disk
    Management/NTFS output, TRIM/`unmaps=0`, reconnect, and benchmarks
    unverified).
11. Users may mistakenly expect disk-level encryption from the iSCSI target:
    the target adds no at-rest encryption itself; the phone's store policy
    governs the exported image (new Android stores use encrypted v2 while
    legacy plaintext-v1 stores stay plaintext until erased/recreated). The
    Windows vault is separate from the exported phone disk.
12. Android transport/JNI hardening is loopback/host-tested only: the 38 JNI
    exports have not run through a real JVM/device, new stores use encrypted v2
    with a Keystore-wrapped key while legacy plaintext-v1 stores still open
    unencrypted (no migration), anchors/rekey UI are absent, and panic
    containment catches Rust unwinds only.
    `session_gate` serves one active HDP session at a time (extra paired clients
    wait and occupy connection slots), and loopback peers share `127.0.0.1`.
13. The test-only virtual phone simulator (`tools/virtual-phone`) stores its
    fake identity, volume key, paired-client list, and active offer in plain
    files without Keystore/DPAPI/ACL hardening and can read the service
    `control.token` for same-machine auto-pair. This is local development/
    test-only tooling; using it with real data, sharing its directory, or
    treating its loopback or same-VM control-API/simulator evidence as Android
    or driver/SCSI verification would be a misuse. Later-pass 2026-12-30: the
    simulator also backed the real test-signed `HyperDriveVmd` 0.3.1
    GPT/NTFS/TRIM/I/O tests on the disposable VM (`TEST_RESULTS.md` sections
    10.26-10.27); that is still test-only simulator evidence, not real
    phone/APK/Keystore/JNI or production signing. Driver Verifier, hard
    power-cut durability, mid-I/O disconnect/cancel/saturation, uninstall/
    reinstall cleanup, and independent security review remain pending.
14. The service ETW FPS monitor (`HyperDriveXFpsMonitor`, LocalSystem/elevated
    admin only, disabled by default) reads Present-call cadence, not GPU frame
    time or display scanout, and offers no injection/hook/overlay or anti-cheat
    bypass. Positive capture, clean stop/no leak, no auto-start after service
    restart, and desktop Start/Stop/tab-leave cleanup were verified only on the
    disposable VM; real-game FPS accuracy, PresentMon correlation, ETW CPU/
    memory overhead, and Vulkan/OpenGL/protected/overlay coverage remain
    unverified/unmeasured (`TEST_RESULTS.md` sections 10.24-10.25).
