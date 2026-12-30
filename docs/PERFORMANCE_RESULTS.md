# HyperDrive X — Performance Results

Status: **NO STORAGE OR TRANSPORT BENCHMARKS EXIST YET — INCLUDING NO iSCSI
BENCHMARKS.** This document records the measurement plan and only the available
build/test evidence after the Phase 2 session-layer, Phase 3
block-store/server-host and Android JNI/app-build, Phase 4 translator and
Windows connection runtime, Phase 5 adaptive-transport control, Phase 7
platform-neutral bridge contract, secure TLS/pairing transport, Phase 8 Windows
cache, encryption, toggle-migration, and synthetic service-integration work,
and the loopback iSCSI target work. The 2026-12-19 user field run reports
Counter-Strike 1.6 displaying "106+ FPS" while running from the iSCSI-mounted
phone disk; that is anecdotal game-runtime evidence (the game mostly runs from
RAM/GPU after loading, and `fps_max`/config affect the figure), not a storage
benchmark. It must not be used to claim disk, game, iSCSI, transport, or
Android runtime performance.

Date: 2026-12-20

## 1. Session-layer evidence

Environment (historical Linux run, 2026-12-18): Ubuntu 24.04 Linux container,
4 vCPU, 15 GiB RAM, x86_64, Rust 1.100.1 stable, Java 25, Gradle 9.8.2, Android
SDK platform 36/build-tools 36.1.0/NDK 27.2.12479018 installed temporarily at
`/tmp/opencode/android-sdk`, `cargo-ndk 4.1.2`. Neither the Linux container nor
the current Windows host is a Windows/Android storage benchmark environment; no
throughput/latency numbers exist.

| Metric | Result | Notes |
| --- | --- | --- |
| HDP release library build | 1.05 s | Phase 1 cached build; not re-benchmarked |
| Workspace test runtime | not benchmarked | Historical Linux run: 157 Rust tests (51 HDP + 22 block store + 8 translator + 5 server host + 11 adaptive transport control + 19 bridge contract + 5 cache + 13 encryption/migration + 1 service + 4 Android JNI host + 11 secure transport + 2 HDP frame I/O + 3 Android TLS transport + 2 Windows connection), debug profile. Later Windows host runs: **222 Rust tests, 0 failed** (2026-12-18) and **296 Rust tests, 0 failed** (2026-12-19, adds `windows/iscsi` 61 and service `iscsi` 5 + 4 backend unit, control-api 6, desktop 11), and **313 Rust tests, 0 failed** (2026-12-19 HDP hardening pass: `hdp` 54→71, session 33→48), **324 Rust tests, 0 failed** (2026-12-20 secret-hygiene/HKDF pass: `hdp` 71→72, `encryption` 16→20, `control-api` 6→7, `secure-transport` 11→16), and **330 Rust tests, 0 failed** (2026-12-20 heartbeat/reconnect pass: Android transport 3→5, Windows connection 2→5, service runtime 7→8), and **338 Rust tests, 0 failed** (2026-12-20 control-server hardening pass: service unit 14→19 incl. 5 control-server tests, runtime 8→11), and **348 Rust tests, 0 failed** (2026-12-20 Android transport/JNI hardening pass: `android/transport` 5→13, `android/jni` 4→6), and **364 Rust tests, 0 failed** (2026-12-20 format-v2 anchor/rekey/fault-injection/legacy-isolation pass: `android/storage-engine` 39→55; `windows/encryption` 20 and `windows/service` 36 unchanged; legacy helpers isolated in `::legacy` modules), and **367 Rust tests, 0 failed** (2026-12-20 Android format-v2 JNI wiring/volume-key-flow pass: `android/jni` 6→9 via encrypted open/status host tests and bad-key-length unit test; Kotlin/Java uncompiled; unchanged 367 re-verified later on 2026-12-20 in the CI/JVM-validation pass with no Rust source edits); not timed. The service maintenance pass can spend up to 5 ms reading an idle connection each loop tick; idle CPU/latency impact is unmeasured |
| Android native cross-build | about 1.5 min | Release `.so` for `arm64-v8a`, `armeabi-v7a`, `x86_64`; debug APK builds (21,939,540 bytes), no device run in that historical build; user reports a 2026-12-19 Codespaces build and physical-phone run (not reproduced here; raw build log/screenshots not supplied) — no storage benchmark |
| HDP test vectors | 28 | Complete frames, byte-for-byte re-encode |
| Kotlin/JVM conformance | PASS | 28 vectors, independent JVM CRC32C; re-ran locally 2026-12-20 via checked-in Gradle wrapper 9.8.2 + OpenJDK 17.0.19 (28 vectors PASS; standalone harness, not the Android app and not a GitHub-hosted run) |
| HDP runtime dependencies | 4 (`crc32c`, `sha2`, `hmac`, `zeroize`) | HDP core uses no async runtime; the standalone secure-transport core adds rustls/rcgen for TLS 1.3/pairing |
| Codec throughput | not measured | No benchmark harness yet |
| Windows virtual disk throughput | not measured | No throughput/IOPS/latency benchmark exists. Later-pass 2026-12-30: driver 0.3.1 (64-slot FIFO queue; test-signed disposable VM only) built/loaded and passed functional GPT/NTFS persistence, TRIM/UNMAP, post-trim I/O, `chkdsk`, and concurrent-copy hash checks against the test-only file-backed simulator, but no storage benchmark was run (`TEST_RESULTS.md` sections 10.26-10.27). Service bridge buffer reuse, 250 ms idle state poll, and Gaming Mode's 1 ms cooperative idle sleep (formerly a `yield_now` busy loop) are implemented but unmeasured |
| Transport throughput/latency | not measured | Loopback TCP + Rustls/TLS transport tests only; no benchmark or real-network/device run; adaptive selection remains sans-I/O |
| Loopback iSCSI target throughput/latency | not measured | **No iSCSI benchmarks exist.** In-house loopback tests cover correctness only; a user field run on 2026-12-19 supplies `service.log` + diagnostics (active 1 GiB session, 41,326 SCSI commands, reads/writes/2 flushes, zero protocol errors over ADB forwarding) and reports Counter-Strike 1.6 launched at "106+ FPS", which is not a storage measurement. Raw Disk Management/NTFS output, TRIM (`unmaps=0`), reconnect, and copy/`diskspd` timing remain unverified. Each TCP connection executes SCSI commands sequentially, every `ServiceIscsiBackend` operation holds the shared HDP connection mutex, and the underlying connection performs one in-flight operation at a time; large transfers are split into remote requests at phone/HDP limits |
| Block-store recovery time | not measured | Journal replay exists; no benchmark |
| Block-store throughput | not measured | Sparse-file Linux tests only |
| Android storage throughput | not measured | No storage benchmark exists; JNI host tests and earlier debug APK build locally, and a 2026-12-19 user field run reports a physical phone pairing/streaming over ADB forwarding with a game launched from the iSCSI disk — not reproduced here, raw build/device logs not supplied, and the reported "106+ FPS" is not a storage measurement |

The small build/test numbers are not performance claims for storage or protocol
processing. Cargo's output was cached and the workload is trivial.

The 0.3.1 driver (introduced as 0.3.0) adds a 64-slot FIFO queue and the
service bridge reuses one request buffer and polls device state at most every
250 ms while idle, but the
live connection still performs one in-flight operation at a time. Earlier
builds had **Gaming Mode** switch the connected idle bridge wait from 5 ms to
`thread::yield_now()`, trading one busy CPU core while idle for lower wake-up
latency; a 2026-12-30 later pass replaced that busy spin with a cooperative
1 ms idle sleep request (normal 5 ms), so it no longer occupies a CPU core,
while actual wake granularity depends on Windows timer resolution. Neither the
latency benefit nor the CPU/battery cost has been measured; no performance
claim is made. The **loopback iSCSI target** (`windows/iscsi`) adds a second, user-mode data
path to the same HDP connection; its in-house tests are correctness-only, and
the 2026-12-19 user field run reports a game running from the mounted disk but
supplies no copy timing, `diskspd`, throughput, IOPS, latency, or CPU/memory
numbers. The reported "106+ FPS" is game-runtime behaviour, not a storage
benchmark, and is not used here as a performance claim. No throughput, latency,
or efficiency claim is made for any path until the benchmark matrix below is
executed.

Later-pass note (2026-12-30): the Gaming Mode idle wait is now a cooperative
1 ms `thread::sleep` request instead of `thread::yield_now()` (only when
Gaming Mode is enabled and a phone is connected; 5 ms otherwise), eliminating
the busy CPU core; its latency/CPU/battery effect is still unmeasured. The
desktop no longer runs an unconditional 150 ms repaint loop (it schedules
wakes for auto-refresh, FPS polling/retry, FrameLab repaint, and worker
events), and the new service-side ETW FPS monitor (`HyperDriveXFpsMonitor`)
runs only after explicit `Start FPS monitor` with bounded state/buffers. ETW
CPU/memory cost and real-game Present-cadence accuracy have not been measured
or benchmarked, and the elevated/LocalSystem positive ETW path was unverified
locally. Later-pass note (2026-12-30, disposable Windows 11 VM): the LocalSystem
service's ETW path produced positive real presents for `msedge.exe`, `dwm.exe`,
`hyperdrive-desktop.exe`, and `WindowsTerminal.exe` (`malformed=0`), stopped
without leaking the session, and did not auto-start after restart; the VM
desktop displayed live readings (`msedge.exe 32.17 FPS`, `dwm.exe 26.45 FPS`)
and verified Start/Stop/tab-leave cleanup (`TEST_RESULTS.md` section 10.25).
Those are Present-call cadence readings observed on a test VM, not a benchmark:
no real-game FPS comparison, PresentMon correlation, or ETW CPU/memory overhead
measurement exists. Functional `HyperDriveVmd` 0.3.1 disk/TRIM/I/O checks on
the same VM (section 10.26-10.27) likewise provide no throughput, IOPS, latency,
or Gaming Mode comparison numbers. No storage, transport, iSCSI, or game FPS
benchmark was added.

## 2. Measurement principles

1. Report data integrity and error behavior alongside speed.
2. Never benchmark with cache flushes disabled unless the benchmark explicitly
   measures cache behavior.
3. Record CPU, RAM, transport, storage hardware, filesystem, and Windows/Android
   versions.
4. Report median, mean, p95, p99 latency; IOPS; sequential and random throughput;
   queue depth; CPU and memory.
5. Use identical data-set sizes and a preconditioned device where appropriate.
6. Distinguish transport-limited, protocol-limited, Android-storage-limited, and
   Windows-stack-limited results.
7. Publish failures and regressions, not only best runs.
8. No benchmark setting is declared "optimal" without repeated measurements on
   multiple hardware classes.

## 3. Planned benchmark matrix

### 3.1 Windows virtual disk

Tools: `diskspd.exe`, `fio` where applicable, Windows Performance Recorder/ETW,
Task Manager/PerfMon, and the HyperDrive Diagnostics counters.

| Workload | Parameters |
| --- | --- |
| Sequential read | 1 MiB and 4 KiB blocks, queue depth 1/8/32 |
| Sequential write | 1 MiB and 4 KiB blocks, write-through and write-back |
| Random read | 4 KiB, 70/30 and 100% read mixes |
| Random write | 4 KiB, 100% write; 70/30 mix |
| Flush-heavy | Small writes followed by explicit flush |
| Large files | Multi-GiB copy, install, verify hashes |
| Concurrent | Mixed read/write, multiple processes |
| Soak | 1-24 h, bounded caches, memory leak and latency drift checks |
| Recovery | Kill/disconnect injection, measure replay time and data outcome |

The same workloads apply to the loopback iSCSI path. A 2026-12-19 user field
run reports the target attached through Microsoft's iSCSI Initiator over ADB
forwarding with Disk Management/GPT/NTFS and Counter-Strike 1.6 running from
the disk, but no iSCSI benchmark has been run and raw Disk Management/NTFS
output, TRIM (`unmaps=0`), reconnect, and Wi-Fi/tethering remain unverified
(use a dedicated phone store to initialize/format when benchmarking).

### 3.2 Transport

Tools: `iperf3` for the bearer baseline, HDP heartbeat for RTT, packet loss and
retransmit counters, Wi-Fi signal/link rate, USB negotiated speed, Ethernet link
speed.

| Transport | Baseline |
| --- | --- |
| Wi-Fi 5/6 | iperf3 TCP single/multi stream, RTT, loss, roaming |
| Gigabit Ethernet | iperf3 TCP, CPU per stream |
| USB 2.0 tethering | iperf3 over RNDIS/NCM, negotiated speed |
| USB 3.x tethering | iperf3 over NCM where available |
| ADB forwarding | iperf3 through tunnel; developer path |
| Bluetooth RFCOMM | control-message latency only; never bulk throughput |

### 3.3 Android storage engine

Measure the block image on UFS/eMMC with direct file I/O, no phone-side mount:

- 4 KiB random read/write IOPS at queue depths 1..32;
- 1 MiB sequential read/write;
- journal append and checkpoint cost;
- sparse allocation and punch-hole behavior;
- cache hit/miss ratios and eviction;
- CPU and memory of the service;
- crash recovery replay time versus journal size.

## 4. Proposed acceptance gates (not measured, not promised)

These are engineering gates to evaluate in Phase 10. They are not product
guarantees and may change after baseline measurements.

| Gate | Proposed criterion |
| --- | --- |
| Integrity | Zero acknowledged-write losses in the defined fault-injection suite |
| Regression | No >10% throughput regression without explicit review |
| Latency | p99 block latency bounded by transport timeout policy; no unbounded stalls |
| Memory | Service and app use bounded, configurable caches; no growth over soak |
| CPU | No busy-wait; idle CPU near platform idle with service active |
| Backup/install | Large-file copy hash-verifies; application install/launch tested where compatible |
| Recovery | Recovery completes without manual intervention for tested crash points and reports what was lost |

Absolute throughput targets depend on the bearer. For example, a Gigabit Ethernet
link has a theoretical 125 MB/s raw rate and a lower usable TCP rate; a USB 2.0
High-Speed link has a theoretical 60 MB/s raw signaling rate and much lower usable
bulk throughput. The project will publish measured percentages of the measured
bearer baseline, not theoretical-link claims.

## 5. Performance risks

1. Per-I/O user-mode round trips can dominate small random I/O; batching,
   pipelining, and cache design must be measured.
2. Kernel-to-user copies and HDP frame copies may limit throughput before the
   transport does.
3. Wi-Fi latency and loss can make NTFS behave poorly; TCP head-of-line blocking
   and retries must be bounded.
4. Journal fsync cost on Android can cap write throughput; batching and
   checkpoints need careful durability rules.
5. Encryption adds CPU cost; hardware AES acceleration must be used where
   available and measured.
6. 512-byte logical-sector emulation would add read-modify-write cost; default
   4096 avoids it but may affect compatibility.
7. Transport migration can cause latency spikes even when data-safe; measure
   p95/p99 impact, not only throughput.
8. The iSCSI path adds loopback TCP + CRC32C digest + PDU/SCSI parsing on top
   of loopback HDP-tunnelled I/O; sequential SCSI-per-connection execution,
   the shared HDP mutex, single in-flight HDP operations, and splitting large
   SCSI transfers at `max_request_blocks`/HDP payload limits can all cap
   throughput or raise latency. Measure before claiming any benefit over the
   driver path (or any usable speed at all).

## 6. Reporting template (to fill in Phase 10)

```text
Date:
Commit:
Windows version/build:
Android device/API:
Transport (negotiated speed):
Android storage:
Image size / allocation:
Cache settings:
Test tool/version:
Workload:
Throughput (MiB/s), IOPS:
Latency avg/p50/p95/p99 (ms):
CPU (service/driver):
RAM (service/driver):
Errors/recovery:
Artifacts (logs/hashes):
```

No result may be marked VERIFIED without a reproducible command, configuration,
and raw output artifact.
