# HyperDrive X — Loopback iSCSI Target

Status (2026-12-20): **implemented and verified against in-house loopback
initiator harnesses on this host; real Windows initiator use is reported
working in a user field run, not reproduced here.** The zero-dependency target
crate (`windows/iscsi`), its service backend, the control API toggle/status,
and the desktop tab pass their tests on this Windows host. In a user-reported
field run on 2026-12-19 (console-mode service, ADB forwarding to
`127.0.0.1:41443`), the supplied `service.log` and diagnostics show the target
listening on `127.0.0.1:3260`, Windows iSCSI initiator login/logout cycles
(`logins=3`, `logouts=2`, one active session), 41,326 SCSI commands, and zero
protocol errors; the user reports Disk Management/GPT/NTFS, installing
Counter-Strike 1.6 on the disk, and launching it. Raw Disk Management / NTFS
output, TRIM (`unmaps=0`), reconnect behaviour, and any performance benchmark
were not supplied. No throughput or latency numbers exist. See
[Verified vs unverified](#9-verified-vs-unverified) and
[Limitations](#8-limitations).

The iSCSI path exists so a paired Android phone's HDP block device can appear
to Windows as an ordinary SCSI disk through the in-box iSCSI Initiator **without
installing `HyperDriveVmd`, without test-signing, and without disabling Secure
Boot or driver signature enforcement**. The separate Storport driver path
(`driver/`, [DRIVER_DESIGN.md](DRIVER_DESIGN.md)) remains separate and is not
needed for iSCSI.

Later-pass status (2026-12-30, disposable VM only): the separate
`HyperDriveVmd` driver path reached 0.3.1 and passed functional GPT/NTFS
persistence, TRIM/UNMAP, post-trim I/O, `chkdsk`, and concurrent-copy hash
checks against the test-only simulator on a disposable test-signed VM
(`TEST_RESULTS.md` sections 10.25-10.27); this does not change iSCSI's
user-reported-only field evidence, raw-output gaps, or performance limits
below. The desktop sidebar now has eight sections (adds Phone Resources and
Game Optimizer/frame lab; `TEST_RESULTS.md` sections 10.23-10.24). Production
signing/HLK, Driver Verifier, hard power-cut, real phone/Keystore, real
Microsoft iSCSI Initiator raw evidence, and any benchmark remain pending.

## 1. Data path

```text
Windows apps / NTFS
        |
Windows disk class driver + Microsoft iSCSI Initiator (in-box, MSiSCSI)
        |  iSCSI over TCP, loopback only (default 127.0.0.1:3260)
        v
hyperdrive-service.exe
  windows/iscsi  (hyperdrive-iscsi)  §2–§4
    login / text / CRC32C framing / SCSI target state machine
    |
  windows/service/src/iscsi.rs  ServiceIscsiBackend  §5
    |  shared connection mutex; remote I/O split at phone/HDP limits
    v
Pinned TLS 1.3 + HDP AUTH connection -> paired Android phone's HDP server
        |
Android journaled sparse block store
```

The iSCSI traffic never leaves the machine. The service continues to talk to
the phone over the existing pinned TLS 1.3 + HDP connection, so pairing,
certificate pinning, HDP AUTH, and the phone's read-only/TRIM policy are
unchanged.

Why iSCSI instead of only a custom kernel driver: Windows ships a signed,
supported iSCSI initiator and full disk stack. The user-mode target is ordinary
Rust code (no `unsafe`, no kernel dependency), so it can be built, tested, and
iterated on a normal developer machine and needs no test-signing or Secure Boot
changes.

## 2. Crate layout (`windows/iscsi`, package `hyperdrive-iscsi`)

Zero external dependencies; inherits workspace lints (`unsafe_code = "forbid"`,
`clippy::unwrap_used = "deny"`, `missing_debug_implementations = "warn"`).

| Module | Responsibility |
| --- | --- |
| `crc32c.rs` | Reflected CRC-32C (Castagnoli, polynomial `0x82F63B78`); 4-byte digest transmitted little-endian |
| `pdu.rs` | 48-byte BHS + optional AHS + data segment framing, header/data digest encode/verify, PDU builders and field constants |
| `text.rs` | NUL-terminated `key=value` text parsing/building |
| `login.rs` | Login Phase state machine and operational key negotiation |
| `scsi.rs` | SCSI device model (`ScsiDevice`), sense/unit-attention logic, CDB planning, `BlockBackend` trait and `Geometry` |
| `server.rs` | `IscsiServer`: accept loop, per-connection threads, Full Feature Phase dispatch, R2T/Data-Out writes, deferred commands, metrics, shutdown |

Public API highlights:

- `ServerConfig { bind_addr, target_name, max_connections }` — defaults
  `127.0.0.1:3260`, `iqn.2026-01.local.hyperdrive:disk0`, `max_connections = 32`.
  Validation requires a loopback IP, `max_connections >= 1`, and an ASCII IQN
  of 5–223 characters starting with `iqn.`.
- `IscsiServer::start(config, Arc<dyn BlockBackend>)`, `local_addr()`,
  `metrics() -> MetricsSnapshot`, idempotent `shutdown()`, `Drop`.
- `BlockBackend: Send + Sync` with `geometry()`, `read`, `write(lba, blocks,
  data, fua)`, `flush()`, `unmap(lba, blocks)`; errors map to SCSI sense
  (`NotConnected`, `OutOfRange`, `ReadOnly`, `TrimNotAllowed`, `Timeout`,
  `Unsupported`, `Busy`, `MediumError`, `Internal`).
- The server accepts multiple simultaneous TCP connections (bounded by
  `max_connections`); each connection runs Login + Full Feature Phase on its own
  thread. SCSI command execution is sequential per connection against the
  shared backend. The negotiated session parameters (`MaxConnections=1`) match
  a single-connection session, which is what the loopback setup uses.

## 3. iSCSI protocol scope (RFC 7143 subset)

### 3.1 Framing and digests

- Basic Header Segment is 48 bytes; data segment length comes from BHS bytes
  5–7. PDUs with AHS padding are parsed; the target never emits AHS.
- `HeaderDigest` and `DataDigest` each negotiate `None` or `CRC32C` (first
  supported offer wins; an unsupported-only offer gets `key=Reject`). The CRC-32C
  value is transmitted little-endian. The header digest covers BHS + AHS
  including padding; the data digest covers the data segment padded to a
  4-byte boundary when the data segment is non-empty. Login PDUs are never
  digested (RFC 7143 §11).
- Header digest mismatch closes the TCP connection and records a protocol
  error. A data digest mismatch sends Reject `0x02` (Data Digest Error) with the
  offending BHS, discards the PDU, and—if it was Data-Out for the active R2T—
  issues a recovery R2T.
- Reserved/oversized data segments are rejected or close the connection with a
  recorded protocol error.

### 3.2 Login Phase

- Single connection per session. Nonzero TSIH is rejected `020a`. The TSIH is
  returned nonzero (`SESSION_TSIH=1`) only in the final Login Response.
- Login stages: security `0`, operational `1`, full feature `3`. Supported
  transitions: `0 -> 1 -> 3`, `0 -> 3`, and direct `1 -> 3`. `C=1` continues the
  current stage; a `C=1` request receives an empty non-transit (`T=0`) Login
  Response with `CSG` echoed and `NSG=0`; only a `T=1` request with `NSG=3` is
  final. Login errors use class 2 (`0200`, `0201`, `0203`, `0205`, `0207`,
  `0209`, `020a`, `020b`) in an empty non-transit response, then the connection
  is closed.
- Required keys: `InitiatorName` always (missing/empty `0207`, malformed `0200`);
  `TargetName` for Normal sessions, which must match the configured IQN
  case-insensitively (missing `0207`, mismatch `0203`). Discovery sessions may
  omit `TargetName`; if present it must match. `SessionType` is `Normal` or
  `Discovery` (else `0209`), and cannot change mid-login (`020b`).
- Version: max/active version 0; `version-min > 0` or `min > max` is rejected
  `0205`.
- `AuthMethod=None` is the only supported method (also accepted when the key is
  absent). A present `AuthMethod` list without `None` is rejected `0201`; there
  is no CHAP.
- `TargetPortalGroupTag=1` and `MaxRecvDataSegmentLength=65536` are returned
  once in the first successful response. ITT, ISID, and CID must stay constant
  across login PDUs (`020b`). At most 32 login requests / 64 KiB text.
- Operational negotiation:
  - `InitialR2T=Yes`, `DataPDUInOrder=Yes`, `DataSequenceInOrder=Yes`,
    `MaxOutstandingR2T=1`, `ErrorRecoveryLevel=0`, `MaxConnections=1`.
  - `ImmediateData=Yes` unless the initiator offers `No`.
  - `MaxBurstLength = min(offer, 262144)`; `FirstBurstLength = min(offer, 65536,
    negotiated MaxBurstLength)`; valid range 512..=16777215, invalid values get
    `key=Reject`.
  - `DefaultTime2Wait = max(offer, 2)`; `DefaultTime2Retain = min(offer, 20)`
    (valid up to 3600).
  - `TaskReporting` selects `RFC3720` from the offered list; `iSCSIProtocolLevel`
    accepts only `1`; unofferable values get `key=Reject`.
  - `IFMarker`/`OFMarker`/`IFMarkInt`/`OFMarkInt` get `Reject`;
    `CHAP_*` keys get `Irrelevant` while auth is `None`; unknown keys get
    `NotUnderstood`.
  - Declarative keys (`InitiatorName`, `TargetName`, `SessionType`,
    `MaxRecvDataSegmentLength`, `X#NodeArchitecture`) draw no reply; the
    initiator's `MaxRecvDataSegmentLength` is honoured (512..=16777215, default
    8192) when sending Data-In/Text/NOP-In payloads.
- The leading Login Request's `CmdSN` sets `ExpCmdSN`; `MaxCmdSN = ExpCmdSN +
  127` (128-wide window). The first Full Feature Phase non-immediate command
  reuses the Login `CmdSN`, as RFC 7143 requires.

### 3.3 Sequence numbers and command window

- `StatSN` starts at 0 in the first Login Response and increments per Login
  Response. In Full Feature Phase it advances on SCSI Response, final Data-In
  (`S=1`), Text Response, Logout Response, TMF Response, NOP-In, and Reject.
  R2T carries the current `StatSN` without advancing it.
- Non-immediate commands (SCSI Command, Text, TMF, Logout, NOP-Out) are accepted
  only inside `[ExpCmdSN, MaxCmdSN]`; accepted commands advance `ExpCmdSN`.
  Stale/out-of-window commands are silently ignored and counted as protocol
  errors. Immediate commands bypass the window and never advance it. NOP-Out
  with ITT `0xffffffff` ignores `CmdSN`.
- Commands rejected for malformed fields do not advance `CmdSN`.

### 3.4 Full Feature Phase dispatch

- One thread per TCP connection reads PDUs and dispatches:
  - **SCSI Command** — validation (reserved byte-1 bits, attributes, nonzero
    ITT, R/W flag rules, EDTL rules, immediate-data rules) then execution.
    Duplicate ITT while active or deferred gets Reject `0x07` (Task in
    Progress).
  - **SCSI Data-Out** — only accepted for the active write's current R2T (ITT,
    LUN, TTT, DataSN, offset, length, F bit, bounds all validated). Any mismatch
    gets Reject `0x04` (Protocol Error).
  - **R2T write flow** — `InitialR2T=Yes`: a write that is not fully satisfied
    by immediate data allocates a fresh TTT, sends an R2T for the next range
    (bounded by negotiated `MaxBurstLength`), waits for Data-Out, and repeats
    until the full expected length arrives. Immediate data (when negotiated) is
    copied at offset 0 of the transfer buffer.
  - **Deferred SCSI commands** — while an active write waits for R2T data, other
    SCSI Command PDUs are validated (CmdSN window, ITT uniqueness) and queued
    raw, up to 16 MiB (`48 + data.len()` each; overflow → Reject `0x04`). The
    queue drains in order when the write completes or is aborted. NOP, TMF,
    Text, Logout, and Data-Out are handled immediately during a write.
  - **Text** — `SendTargets` discovery and target discovery per §3.5;
    continuation (`F=0`) and chunked output (`C=1`, TTT) are supported up to
    64 KiB accumulated input. Malformed flags/TTT get Reject `0x09`.
  - **NOP-Out** — ITT `0xffffffff` with `I=1` gets no reply (keep-alive, ITT
    reserved); TTT other than `0xffffffff` is a reply to a target NOP-In and gets
    no reply. A normal ping gets NOP-In echoing ITT with TTT `0xffffffff` and
    ping data truncated to the initiator's MRDSL.
  - **TMF** — functions 1–7 (`ABORT TASK`, `ABORT TASK SET`, `CLEAR ACA`,
    `CLEAR TASK SET`, `LOGICAL UNIT RESET`, `TARGET WARM RESET`, `TARGET COLD
    RESET`) clear the relevant active/deferred tasks and return Response 0.
    `ABORT TASK` for an unknown ITT returns 0 only if the referenced CmdSN is
    still within the window (`ref_cmd_sn` ahead of `ExpCmdSN` by 1..=128), else
    Task Not Found (1). Nonzero LUN for functions 1–5 returns LUN Not Found (2).
    `TASK REASSIGN` and unsupported functions return Not Supported (5). TMF
    responses are sent immediately even while a write awaits data; aborted
    writes produce no SCSI completion.
  - **Logout** — reasons 0/1 (`Close the session` / `Close the connection`)
    best-effort flush, answer Response 0, and close the TCP connection; reason
    2 with `ErrorRecoveryLevel=0` answers "connection recovery not supported" (2)
    and keeps the connection; invalid reason answers 3. Non-empty data or
    invalid ITT is rejected correctly.
  - **Discovery sessions** — only Text (`SendTargets`), Logout, and NOP are
    tolerated; SCSI Command gets Reject `0x05` without executing or counting a
    SCSI command.
  - Unknown initiator opcodes → Reject `0x05`. SNACK (`0x10`) → Reject `0x03`.
    Login Request during Full Feature Phase → Reject `0x04`.
- Reject PDUs carry the complete 48-byte bad BHS in the data segment (with data
  segment length patched where needed), set bytes 16–19 to `0xffffffff`, and
  carry StatSN / ExpCmdSN / MaxCmdSN; StatSN advances after a Reject.
  Documented reject reasons used: `0x02` data digest error, `0x03` SNACK reject,
  `0x04` protocol error, `0x05` command not supported, `0x07` task in progress,
  `0x09` invalid PDU field.

### 3.5 Text requests and `SendTargets`

- Discovery session: `SendTargets=All` or a target IQN matching the configured
  target returns:
  `TargetName=<iqn>\0TargetAddress=<ip>:<port>,1\0`.
  Empty, nonmatching, or invalid target values return an empty response. Other
  text keys get `<key>=NotUnderstood`.
- Normal session: `SendTargets` empty or equal to the configured target returns
  that target entry; `SendTargets=All` returns `SendTargets=Reject`; other keys
  get `NotUnderstood`.
- Text responses larger than the initiator's MRDSL are chunked across multiple
  Text Responses with the negotiated `MaxRecvDataSegmentLength`.

### 3.6 Data-In and SCSI completion

- Successful reads return Data-In PDUs. Each burst sequence is at most the
  negotiated `MaxBurstLength`; each PDU's data is at most the initiator's MRDSL.
  `F=1` marks the last PDU of each burst sequence; `S=1`, `Status`, `StatSN`,
  and residual count appear only on the final PDU. Non-final Data-In PDUs carry
  `StatSN=0`, `Status=0`, and zero residual fields. The target does not set
  `A` (acknowledge) at `ErrorRecoveryLevel=0`.
- Data-In is sent only for `GOOD` status with a non-empty payload. Check
  conditions and good-status zero-data commands use SCSI Response. A SCSI
  Response carries `ExpDataSN = 0` because no Data-In was sent for that command
  (and, in general, the number of Data-In PDUs sent during the command).
- Residual flags: `O` (overflow, `0x04`) and `U` (underflow, `0x02`) are set
  on SCSI Response and on the final Data-In PDU according to the difference
  between the transferred byte count (`SPDTL`) and the expected transfer length
  (`EDTL`); non-final Data-In PDUs carry zero residual fields.
- Sense data is returned as fixed-format 18-byte sense inside SCSI Response
  data (descriptor header `0x70`/`0xF0`, length 18).

## 4. SCSI command set and media behaviour

| Command | Opcode | Notes |
| --- | --- | --- |
| TEST UNIT READY | `0x00` | GOOD when connected, else CHECK CONDITION `02/04/02` |
| REQUEST SENSE | `0x03` | Returns and clears the stored fixed sense; UA-exempt |
| INQUIRY | `0x12` | Standard 36 bytes: vendor `HYPERDRV`, product `X Mobile Disk   `, revision `0100`; VPD `0x00`, `0x80` (serial `HYPERDRV-ISCSI-0001`), `0x83`; UA-exempt |
| MODE SENSE(6/10) | `0x1A`/`0x5A` | Pages `0x08` (caching, WCE=0), `0x0A`, `0x1C`, `0x3F`; device-specific byte carries the write-protect bit `0x80` when read-only; other pages `05/24/00` |
| MODE SELECT(6/10) | `0x15`/`0x55` | Data consumed, no-op |
| START STOP UNIT / PREVENT ALLOW | `0x1B`/`0x1E` | No-op GOOD |
| READ CAPACITY(10) | `0x25` | 8 bytes: last LBA (`total_blocks - 1`, capped at `u32::MAX`) and block size, big-endian |
| READ CAPACITY(16) | `0x9E/0x10` | 32-byte parameter data for large disks |
| REPORT LUNS | `0xA0` | 16-byte list containing LUN 0; select report > 2 → `05/24/00`; UA-exempt |
| READ(6/10/16) | `0x08`/`0x28`/`0x88` | READ(6) block count 0 means 256; chunked at backend limits |
| WRITE(6/10/16) | `0x0A`/`0x2A`/`0x8A` | FUA bit supported on WRITE(10/16); immediate data and R2T flow |
| SYNCHRONIZE CACHE(10/16) | `0x35`/`0x91` | Calls backend `flush()` |
| UNMAP | `0x42` | 8-byte UNMAP parameter list header followed by one or more 16-byte block descriptors (LBA u64, blocks u32); `param_len = 0` returns GOOD without a backend call; unmaps in chunks of ≤1024 blocks; an incomplete trailing descriptor is ignored |
| WRITE SAME(10/16) | `0x41`/`0x93` | `UNMAP` bit 3, `NDOB` bit 0; replicated-pattern write in ≤1 MiB chunks; UNMAP+NDOB unmaps immediately; UNMAP without trim permission falls back to writing the pattern; read-only → `07/27/00` |
| VERIFY(10/16) | `0x2F`/`0x8F` | `BYTCHK=0` reads and discards; `BYTCHK=1` receives data and compares → mismatch `0E/1D/00`; other BYTCHK values `05/24/00` |

Media and error behaviour:

- `Geometry { block_size, total_blocks, read_only, trim_allowed, connected }`.
  Block size comes from the paired phone's negotiated geometry (4 KiB in the
  test suite). While disconnected the export reports no usable capacity:
  commands that need media complete with CHECK CONDITION NOT READY `02/04/02`.
  INQUIRY, REPORT LUNS, and REQUEST SENSE still answer.
- **Unit attentions** (fixed sense queued in order; INQUIRY, REPORT LUNS, and
  REQUEST SENSE are exempt and pop nothing):
  - `06/29/00` (POWER ON, RESET, OR BUS NOT CHANGED) at the first login;
  - `06/28/00` (NOT READY TO READY CHANGE, MEDIUM MAY HAVE CHANGED) when the
    phone goes from disconnected to connected, or on reconnect;
  - `06/2A/09` (CAPACITY DATA HAS CHANGED) when capacity/block size changes
    while connected (identical queued entries are deduplicated);
  - nothing is queued when the phone disconnects.
- Every CHECK CONDITION is stored as `last_sense` and returned by REQUEST SENSE
  until it is cleared. Sense mappings: OutOfRange → `05/21/00`, ReadOnly →
  `07/27/00`, TrimNotAllowed → `05/20/00`, Busy → status `0x08` (BUSY), Timeout
  → `0B/00/00`, MediumError → `03/11/00` (read) / `03/0C/00` (write), Internal →
  `04/44/00`, Unsupported → `05/24/00`.
- Unknown/unsupported opcode with a valid CDB group code → `05/20/00`; invalid
  CDB group code or bad CDB field → `05/24/00`; nonzero LUN → `05/25/00`
  (LUN NOT SUPPORTED) except where noted above.
- The Linux-style `READ(10)`/`WRITE(10)`/UNMAP/MODE SENSE flows Windows uses
  for a basic volume are covered by tests. Persistent reservations, COMPARE
  AND WRITE, XCOPY, security commands, and other optional SCSI features are not
  implemented.

## 5. Service integration (`windows/service`)

### 5.1 Configuration

`ServiceConfig` (in `%ProgramData%\HyperDriveX\config.json` or `--data-dir`):

| Field | Default | Meaning |
| --- | --- | --- |
| `iscsi_enabled` | `false` | Start the target at service startup and remember the toggle |
| `iscsi_bind_addr` | `"127.0.0.1:3260"` | Loopback listen address (`ip:port`; port 0 picks an ephemeral port) |
| `iscsi_target_name` | `"iqn.2026-01.local.hyperdrive:disk0"` | Exported IQN |
| `iscsi_read_only` | `false` | Force the exported disk read-only regardless of the phone |

Validation: `iscsi_bind_addr` must parse as a socket address and be loopback;
it must not equal the control API `bind_addr` when the control port is nonzero;
the IQN must be ASCII graphic, start with `iqn.`, and be 5–223 characters. New
fields are `#[serde(default)]` so older `config.json` files load unchanged.

### 5.2 Runtime lifecycle

- On boot (`Runtime::new`), if `iscsi_enabled` is true, the listener starts
  best-effort. A start failure does **not** fail service startup; it is logged
  and exposed as `IscsiStatus { enabled: true, running: false, error: Some("iSCSI
  target failed to start: ...") }`.
- `Runtime::iscsi_status()` returns `IscsiStatus` with live metrics, or
  zero-valued default metrics while stopped. `iscsi_enabled()` returns the
  desired flag.
- `Runtime::set_iscsi(enabled)`:
  - `true`: starts the listener if not running. On bind/start failure it leaves
    the persisted flag unchanged, records the error in status, and returns
    `ServiceError::Internal` (bind/IO) or `ServiceError::Config` (invalid
    config) with the `iSCSI target failed to start: ...` message. On success it
    persists `iscsi_enabled = true`; if persistence fails it shuts the listener
    down and returns the error. Calling it while already running is idempotent;
    retrying after a failed start is supported.
  - `false`: stops the listener (if any), persists `iscsi_enabled = false`; the
    status error is cleared.
- `Runtime::shutdown_iscsi()` stops the listener during service shutdown
  without changing `iscsi_enabled`.
- Service CLI: `--iscsi` enables the target for that run and `--iscsi-bind
  <ADDR>` overrides the loopback address **in memory only**; neither rewrites
  `config.json`. The console banner prints `iSCSI target listening on <addr>
  (target <iqn>)` or `iSCSI target not running: <error>`.

### 5.3 `ServiceIscsiBackend`

`windows/service/src/iscsi.rs` implements `BlockBackend` over the runtime's
shared `Arc<Mutex<Option<ActiveConnection>>>` and transaction counter.

- Every backend operation holds the connection mutex for its whole duration,
  serialising iSCSI I/O with control-API remote I/O and the driver bridge.
- Before using the active session, `with_active` calls `ensure_ready()`: a
  suspended connection lazily reconnects with `SESSION_RESET` + bootstrap and
  keeps the same session; a terminal failure drops it and returns
  `BackendError::NotConnected` (as does a rejected reset).
- Geometry is the active session's negotiated geometry:
  `read_only = phone_read_only || iscsi_read_only`;
  `trim_allowed = phone_trim_allowed && !phone_read_only && !iscsi_read_only`;
  disconnected when there is no session, the session is not `ACTIVE`, or ready
  geometry is absent.
- Large READ/WRITE/flush/unmap requests are split into remote HDP requests of
  at most `min(1024 blocks, phone max_request_blocks, HDP MAX_PAYLOAD_LEN /
  block_size)` (4 MiB payload cap; typically limited to a few blocks by the
  phone's `max_request_blocks`). A multi-chunk write that fails part-way may
  have persisted earlier chunks; the SCSI command still completes with an error
  sense.
- Connection/HDP errors map to `BackendError` and then to SCSI sense (§4):
  closed/TLS/handshake/session/reset-rejected errors → `NotConnected`; IO/frame/remote
  `IO_ERROR`/`INTEGRITY_ERROR` → `MediumError`; remote
  `INVALID_LBA`/`OUT_OF_RANGE`/`CAPACITY_EXCEEDED` → `OutOfRange`;
  `BUSY`/`JOURNAL_FULL` → `Busy`; `CANCELLED`/`TIMEOUT` → `Timeout`; and so on.
  Unsupported/unknown remote codes become `Internal`.

### 5.4 Control API (`shared/control-api`)

- Request envelope: `ControlRequest { id, command }` serializes as
  `{"id":<n>,"command":{...}}` with the internally tagged command nested;
  e.g. `{"id":1,"command":{"command":"status"}}` or
  `{"id":2,"command":{"command":"set_iscsi","enabled":true}}`. The command
  payload shown below is the inner object.
- Command: `ControlCommand::SetIscsi { enabled }` →
  `{"command":"set_iscsi","enabled":true}`; result `IscsiToggleResult { enabled }`.
- `StatusReport.iscsi: IscsiStatus` (`#[serde(default)]` for compatibility):
  `enabled`, `running`, `bind_addr`, `listen_addr`, `target_name`, `read_only`,
  `metrics: IscsiMetrics`, `error`.
- `IscsiMetrics` (all `#[serde(default)]`, zero while stopped):
  - connection/session gauges: `active_connections`, `active_sessions`,
    `normal_sessions`, `discovery_sessions`;
  - counters: `commands_total` (FEP commands received: SCSI Command, Data-Out,
    NOP-Out, Text, TMF, Logout), `scsi_commands` (commands that reached SCSI
    planning), `reads`, `writes`, `flushes`, `unmaps`, `bytes_read`,
    `bytes_written`, `logins`, `logouts`, `rejected_logins`, `protocol_errors`;
  - diagnostics: `last_error`, `last_error_unix_ms`.
- Metric semantics: `reads`/`writes` count completed READ/WRITE-class commands
  even when the SCSI status is CHECK CONDITION (for example a rejected write on
  a read-only export increments `writes` but not `bytes_written`).
  `bytes_read`/`bytes_written` count only GOOD completions. `unmaps` counts GOOD
  UNMAP completions (including `param_len = 0`); WRITE SAME UNMAP is not added to
  `unmaps`. Every `send_reject` records a protocol error as
  `reject 0x{reason:02x}: {message}`.

### 5.5 Desktop UI (`windows/desktop`)

The sidebar now has eight sections: Dashboard, Pair & Connect, Remote Disk,
Encrypted Vault, Phone Resources, Game Optimizer, **iSCSI Target**, and Logs
(originally seven before Phone Resources and Game Optimizer were added on
2026-12-30).

- The **iSCSI Target** tab shows the LISTENING / NOT RUNNING / DISABLED badge, an
  on/off button (disabled while disconnected from the service or busy), status
  and target details, live metrics, elevated Windows attach steps, a
  copy-to-clipboard command block generated from the actual listen address and
  target IQN, and a warning that real Windows Initiator/NTFS use is unverified
  by the local build environment.
- The Dashboard shows an iSCSI summary card (enabled/running, listen address,
  target IQN, or last error) and diagnostics included in `build_diagnostics`
  (`iscsi.enabled`, `iscsi.running`, `iscsi.listen_addr`, `iscsi.target`,
  `iscsi.read_only`, `iscsi.metrics.*`).

## 6. Attaching from Windows (elevated; user-reported working, not reproduced here)

These are the intended steps. They have **not** been executed on this host. In
the user's 2026-12-19 field run the target listened on `127.0.0.1:3260` from a
console-mode service and Windows' real iSCSI Initiator logged in; the supplied
`service.log` + diagnostics show an active session, reads/writes/flushes, and
zero protocol errors (see §9.1). The user reports that Disk Management brought
the disk online, GPT/NTFS was created, and Counter-Strike 1.6 was installed on
it and launched. Raw Disk Management / NTFS command output and TRIM
verification were not supplied. They require no kernel driver build, no
test-signing, and no Secure Boot changes.

Prerequisite: the HyperDrive service is running, the target is enabled
(desktop **iSCSI Target -> Turn iSCSI target on**, or `SetIscsi` over the control
API), and a paired phone is connected with session state `ACTIVE` on the
Dashboard. The default listener is `127.0.0.1:3260` and the default target is
`iqn.2026-01.local.hyperdrive:disk0`. If the listener is running, the desktop's
**Copy commands** button generates the exact commands for the current address
and IQN.

Open an **elevated Command Prompt** (or elevated PowerShell) on the Windows
machine and run:

```bat
iscsicli QAddTargetPortal 127.0.0.1 3260
iscsicli QAddTarget iqn.2026-01.local.hyperdrive:disk0
iscsicli QLoginTarget iqn.2026-01.local.hyperdrive:disk0
```

Then open Disk Management (`diskmgmt.msc` or `diskmgmt`):

1. Locate the new disk (vendor `HYPERDRV`, product `X Mobile Disk`). If it is
   offline, bring it **Online**.
2. Initialize the disk as **GPT** (this destroys any previous partition table
   on the exported phone image; do it only on a phone store you intend to use
   for this disk).
3. Create a new **NTFS** volume on the unallocated space and assign a drive
   letter.
4. The drive letter then behaves as a normal Windows volume while the phone
   stays connected and HyperDrive Mobile keeps serving.

To detach:

```bat
iscsicli SessionList
iscsicli LogoutTarget <SessionId>
```

(or log out / detach from the iSCSI Initiator control panel or Disk
Management), **before** turning the iSCSI target off or disconnecting the
phone. `SessionList` prints the numeric session ID to pass to
`LogoutTarget`. If the phone disconnects while the volume is mounted, Windows
I/O fails with NOT READY until the phone reconnects; the target queues a
medium-changed unit attention on reconnect.

Troubleshooting notes:

- If the service is installed via `install.ps1`, the service name is
  `HyperDriveXService`; make sure it is running (`Start-Service
  HyperDriveXService` in an elevated PowerShell, or the desktop UI must show it
  connected). The in-box iSCSI Initiator service (`MSiSCSI`) must be available;
  Windows starts it on demand.
- `SetIscsi` persists `iscsi_enabled = true`, but the `--iscsi` command-line
  flag only enables the target for that console run and does not rewrite
  `config.json`.
- If the listener failed to bind (for example port 3260 is already in use), the
  status and desktop tab show the last error; change `iscsi_bind_addr` and
  restart the service, or retry the toggle after freeing the port.
- Because the target is loopback-only, Windows Firewall configuration is not
  expected to be needed; this is unverified.
- No CHAP authentication is offered. Leave the target disabled when not in use
  (see [Security](#7-security-and-trust-boundary)).

Field-run notes (2026-12-19 user run, from the supplied log/diagnostics):

- `allocated_blocks=0` in diagnostics is a **connect-time snapshot**, not live
  allocation. `ServiceRuntime` reports `ready.allocated_blocks` captured once
  from the HDP bootstrap `Capacity` response at connect
  (`windows/translator` `ReadyInfo`); it is not refreshed as the phone
  allocates blocks. With ~1.46 GB written in the run, the value is stale until
  reconnect (or a code change to refresh capacity); `bytes_written` and the
  user's installed game show writes did occur.
- The two `control authentication rejected` warnings at 12:09:07–08 UTC were
  control-API token rejections before the desktop connected at 12:12 UTC, not
  iSCSI logins (`rejected_logins=0`).
- The run used ADB forwarding to `127.0.0.1:41443` (not Wi-Fi or USB
  tethering), a 1 GiB store (`262144` × 4096-byte blocks), and a console-mode
  service, not an SCM-installed service. The reported "106+ FPS" in
  Counter-Strike 1.6 is anecdotal game-runtime evidence, not a storage
  benchmark.

## 7. Security and trust boundary

- **Loopback only.** Both config validation and `IscsiServer` reject a
  non-loopback bind address. The listener is reachable only from this machine.
- **No iSCSI authentication.** `AuthMethod=None` is the only accepted method;
  CHAP is not implemented. Any local process or user that can open
  `127.0.0.1:3260` while the target is enabled can log in and issue SCSI
  commands, subject to the phone's policy and `iscsi_read_only`. Treat enabling
  the target as granting local-machine access to the paired phone's disk; turn
  it off when not needed and use `iscsi_read_only: true` for read-only sharing.
- **Digests are integrity, not security.** CRC-32C header/data digests catch
  corruption; they are not authentication. Loopback TCP plus the Windows
  initiator's own session handling is the transport.
- **Authority stays with the phone.** The service only bridges SCSI commands to
  the HDP connection: the phone remains authoritative for capacity, read-only,
  and TRIM. `iscsi_read_only` can only restrict further.
- **Input validation.** Malformed PDUs, bad digests, wrong sequence numbers,
  oversized buffers, duplicate ITTs, and invalid SCSI CDBs are rejected or
  close the connection and are reflected in `protocol_errors` / `last_error`.
  Resource bounds: 32 connections by default, 64 KiB text accumulation per
  request (32 login PDUs / 64 KiB login text), 16 MiB deferred command queue,
  4 MiB maximum remote HDP payload.
- **No persistent reservations, no MPIO, no iSER, no boot.** The export has no
  SCSI-3 persistent reservation support, no multipath, no iSER/RDMA, and cannot
  be used as an iSCSI boot disk.

## 8. Limitations

- **Real-initiator coverage is field-reported, not reproduced here, and
  incomplete.** All local evidence comes from the in-house initiator harness
  over loopback TCP against a mock backend (crate tests) and against the real
  service + a loopback HDP phone harness (service tests). The 2026-12-19 user
  field run supplies `service.log` + diagnostics (real Windows initiator
  login/logout cycles, one active 1 GiB session, 41,326 SCSI commands,
  reads/writes/flushes, zero protocol errors) and a user report of Disk
  Management/GPT/NTFS and Counter-Strike 1.6 use, but not raw Disk Management /
  `Get-Disk`/`Get-Volume` / NTFS output, TRIM (`unmaps=0`), read-only export,
  reconnect, or Wi-Fi/USB tethering behaviour. Windows may exercise additional
  commands or timing behaviour that the tests do not cover.
- **No performance measurements.** No throughput, IOPS, or latency benchmarks
  exist for the iSCSI path. The service executes SCSI commands sequentially per
  connection while holding the shared HDP connection mutex, and the underlying
  HDP connection performs one in-flight operation at a time; performance over
  real Wi-Fi/USB tethering is expected to be modest and is unmeasured. The
  user's reported "106+ FPS" in Counter-Strike 1.6 is anecdotal game-runtime
  evidence (the game mostly runs from RAM/GPU after loading and `fps_max`/
  config affect the figure), not a storage measurement.
- **Single-session target model.** Each iSCSI session negotiates
  `MaxConnections=1`; the target server accepts multiple TCP connections up to
  `max_connections`, but the intended use is one Windows loopback session on the
  service's single paired-phone connection. There is no MPIO/failover.
- **No CHAP or other iSCSI authentication**; see [Security](#7-security-and-trust-boundary).
- **No persistent reservations, no SCSI task management beyond the tested
  TMF subset, no ERL > 0 recovery, no iSCSI boot, no iSER.**
- **No write-back cache in the target.** Reads/writes go through the phone's
  HDP store; `SYNCHRONIZE CACHE` calls the backend flush. A multi-chunk write
  that fails part-way can leave earlier chunks persisted even though the SCSI
  command returns CHECK CONDITION.
- **Allocation figures in connection diagnostics are connect-time snapshots.**
  `allocated_blocks` comes from the HDP bootstrap `Capacity` response captured
  in `ReadyInfo` and is not refreshed while connected; the field run still
  reported `0` after ~1.46 GB of writes. Reconnect (or read the phone's
  counters) for a current figure.
- **No elevated Windows run on this host.** The service was not installed
  through the SCM here, the desktop "Copy commands" text was not run in an
  elevated prompt here, and no disk was initialized or formatted here. The
  user field run used a console-mode service and elevated Windows steps;
  SCM/LocalSystem installation remains unverified. Do not install the
  test-signed `HyperDriveVmd` driver on a primary machine and do not disable
  Secure Boot or driver signature enforcement; the iSCSI path does not need
  it.
- The desktop app's iSCSI tab and the rest of the desktop UI have no automated
  UI integration tests (helper logic is unit-tested; process launch/close smoke
  only). Later-pass note (2026-12-21): the original `glow` build failed to open
  on the disposable RDP/Hyper-V VM (`egui_glow requires opengl 2.0+.`); the
  desktop now uses `wgpu`/DirectX 12 locally and VM launch is pending
  (`TEST_RESULTS.md` section 10.19).

## 9. Verified vs unverified

Verified on this Windows host (2026-12-19):

> Note: this section records the iSCSI-pass verification with its build. The
> later 2026-12-19 HDP-hardening pass raised the workspace total to **313 tests**
> (`hdp` 71) and rebuilt the service binary to 2,845,184 bytes. The 2026-12-20
> secret-hygiene/HKDF pass raised the total to **324 tests** (`hdp` 72,
> `secure-transport` 16, `control-api` 7, `encryption` 20) and rebuilt
> `hyperdrive-service.exe` (2,847,232 bytes) and `hyperdrive-desktop.exe`
> (7,499,776 bytes); iSCSI-specific results below are unchanged, and the
> console/iSCSI smokes were not repeated on the newest binaries.
>
> Later 2026-12-20 heartbeat/reconnect pass: workspace total **330 tests**
> (`android/transport` 5, `windows/connection` 5, `windows/service` 28 incl.
> 8 runtime tests), service binary 2,874,880 bytes (SHA-256
> `51ED04AC5B94F7852E14989176209DF7575C91207DDBD9F6A03B5CE5E0071F16`),
> desktop unchanged at 7,499,776 bytes. The service runtime test covers
> transport-loss suspension and lazy `SESSION_RESET` reconnect preserving the
> session ID (including the driver-packet path); `ServiceIscsiBackend` now lazily
> reconnects a suspended connection and maps reset rejection to
> `NotConnected` (15-case mapping table). iSCSI-specific results below are
> otherwise unchanged; smokes were not repeated on this rebuild, and real
> mid-mount reconnect remains unverified.
>
> Later 2026-12-20 control-server hardening pass: workspace total **338 tests**
> (`windows/service` 36: unit 19 incl. 5 control-server tests, `iscsi` 5, runtime
> 11, legacy 1; unit tests now cover loopback-only bind validation and limiter
> windows/pruning, runtime tests cover non-loopback rejection, 2-connection
> saturation/recovery, and invalid-token limiting/recovery), service binary
> 2,895,872 bytes (SHA-256
> `CBE8DB54F427DB6FA5980306F0B3FCE9D9CBEE560591B18ADFB8BEAB57E3C2FE`),
> desktop unchanged at 7,499,776 bytes. iSCSI-specific results below are
> unchanged; smokes were not repeated on this rebuild, and real mid-mount
> reconnect/per-user control authorization remain unverified/open.
>
> Later 2026-12-20 Android transport/JNI hardening pass: workspace total
> **348 tests** (`android/transport` 13: 3 unit + 10 loopback; `android/jni` 6:
> 2 unit + 4 host; other crates unchanged), service binary 2,895,872 bytes
> (SHA-256
> `0F4FCDF00592A309A5084CC3847EEA49C457000997116BC9A42042AF3C3ED643`),
> desktop unchanged at 7,499,776 bytes, local host JNI cdylib 2,185,216 bytes
> (SHA-256 `10D67D0213A6CF13E1E3548DB8011AF17D7B55E1D829B08AA617F9435B768147`,
> not an NDK `.so`). iSCSI-specific results below are unchanged; smokes were
> not repeated on this rebuild, and no Android JVM/device run exists here.
>
> Later 2026-12-20 format-v2 anchor/rekey/fault-injection and legacy-isolation
> pass: workspace total **364 tests** (`android/storage-engine` 55: unit 13
> incl. 2 anchor + 2 crypto + 1 format + 8 store fault-injection/cleanup,
> `service` 4, store 38 incl. 6 anchored/rekey integration tests; other iSCSI
> crates unchanged: `hyperdrive-iscsi` 61, `hyperdrive-service` 36,
> `hyperdrive-desktop` 11, `hyperdrive-control-api` 7), service binary
> 2,899,968 bytes (SHA-256
> `9E880B82930BE22358E6A4E04BEA1A1FC91B05817964DF0556774B02593D5666`),
> desktop rebuilt at 7,499,776 bytes (SHA-256
> `171BCF4F2695C09A20A0E7C91029538BEF3AD07B12BC4A97C0F0D1B53329B130`), local
> host JNI cdylib `hyperdrive_android.dll` 2,188,288 bytes (SHA-256
> `79C56E810750C7EE143CA760A1C4BCFEF4033CF6D7B72534E4506A7C0BA49FFD`, not an
> NDK `.so`). Legacy `KeyHierarchy`/`Vault`/HKDF moved to
> `hyperdrive_encryption::legacy` and synthetic `Service` to
> `hyperdrive_service::legacy` (exports only via `legacy` modules; iSCSI/test
> counts unchanged). Smokes were not repeated on this rebuild; real Microsoft
> Initiator/NTFS/reconnect/TRIM/benchmarks remain unverified here.
>
> Later 2026-12-20 Android format-v2 JNI wiring and volume-key-flow pass:
> workspace total **367 tests** (`android/jni` 9: unit 3 + host 6 incl.
> encrypted open/status and bad-key tests; other iSCSI crates unchanged:
> `hyperdrive-iscsi` 61, `hyperdrive-service` 36, `hyperdrive-desktop` 11,
> `hyperdrive-control-api` 7), service/desktop hashes unchanged (2,899,968 and
> 7,499,776 bytes), local host JNI cdylib `hyperdrive_android.dll` 2,217,984
> bytes (SHA-256
> `BBBD92770123321452AE3E03657D2B9522F051FF5EAEE6F4D5149D2CC08D27B3`, not an
> NDK `.so`). Smokes were not repeated on this rebuild; Android Kotlin/Java is
> uncompiled and the 38 JNI exports have not been run via a real JVM/device.
> iSCSI-specific results below are unchanged, and real Microsoft
> Initiator/NTFS/reconnect/TRIM/benchmarks remain unverified here.
>
> Later 2026-12-20 CI/JVM-validation pass: workspace total remains **367
> tests** (no Rust source change; fmt/clippy/release re-run), service/desktop
> hashes unchanged (2,899,968 and 7,499,776 bytes). The standalone
> `protocol/jvm-conformance` harness ran locally with OpenJDK 17.0.19 and the
> checked-in Gradle wrapper 9.8.2 (28 vectors PASS; not the Android app), and
> `.github/workflows/ci.yml` was added and locally validated with
> actionlint/YAML/golden-vector checks but has not run on GitHub-hosted runners
> yet. iSCSI-specific results below remain unchanged.
>
> Later 2026-12-21 desktop renderer note: the deployed `glow` desktop app
> exited before opening a window on the disposable VM with
> `egui_glow requires opengl 2.0+.` (RDP/Hyper-V adapters expose OpenGL 1.1).
> Locally the desktop crate switched to `eframe`'s `wgpu` feature restricted to
> DirectX 12 (WARP fallback) on Windows and passes release build/11 desktop +
> 367 workspace tests/local normal window smoke (new desktop binary 14,295,552
> bytes, SHA-256
> `B48EB22B9B5670CA0EB7F582D22039045126301C6FBC0A8E8798BE228E4E9721`); VM
> redeploy/launch remains pending (`TEST_RESULTS.md` section 10.19).
> iSCSI-specific results below are unchanged.

- `cargo fmt --all -- --check`: clean (rerun after the last code edit; docs-only
  changes after that do not affect Rust formatting).
- `cargo clippy --workspace --all-targets -- -D warnings`: clean (rerun after
  the last code edit).
- `cargo test --workspace`: **296 passed, 0 failed, 0 ignored** (log:
  `cargo-test-workspace.log` in the session temp directory). iSCSI-related
  tests: `hyperdrive-iscsi` **61** (45 unit + 16 loopback), `hyperdrive-service`
  **27** (14 unit incl. 4 backend tests, 5 `tests/iscsi.rs`, 7 `tests/runtime.rs`,
  1 legacy `tests/service.rs`), `hyperdrive-control-api` **6** (includes
  `set_iscsi` wire format and `IscsiStatus`/`IscsiMetrics` round-trip and
  compatibility), `hyperdrive-desktop` **11** (includes
  `iscsi_setup_commands_use_listen_endpoint_and_target`).
- In-house loopback tests cover: login negotiation and errors, CRC32C
  header/data digests, reject reasons, SNACK, reserved fields, PDU size limits,
  read/inquiry/request-sense/report-luns/read-capacity/mode-sense, write flows
  with immediate data and multiple R2Ts, deferred commands, Data-Out validation,
  data-digest recovery R2T, TMF (abort task/task set, LUN reset, warm/cold
  reset), Text continuations, NOP-Out, Logout, read-only export (`07/27/00` and
  MODE SENSE WP bit), and metrics.
- Service tests (`windows/service/tests/iscsi.rs`, 5 tests): control API
  defaults/toggle persistence and listener start/stop/idempotency/restart; boot
  failure reported without failing runtime and retry after port release;
  end-to-end service backend I/O over a real loopback HDP phone harness with
  4 KiB blocks, `MaxRecvDataSegmentLength=4096`, `MaxBurstLength=8192`,
  `FirstBurstLength=4096`, CRC32C both directions, 6-block FUA write with R2T
  layout `(4096, 8192), (12288, 8192), (20480, 4096)`, 6 Data-In PDUs with
  `F` every second PDU and `S` only on the last, SYNC CACHE, 24-byte UNMAP,
  metrics, logout, and verification that the phone store holds the writes and
  unmaps; disconnected/reconnected media (`02/04/02`, `06/28/00`, no UA on
  disconnect, restore on reconnect); read-only export.
- Release build: `cargo build --workspace --release` succeeded
  (`target/release/hyperdrive-service.exe` 2,840,576 bytes,
  `target/release/hyperdrive-desktop.exe` 7,499,776 bytes).
- Console smokes (fresh release): `--console --data-dir <temp> --bind-addr
  127.0.0.1:0 --iscsi --iscsi-bind 127.0.0.1:0 --run-seconds 2` printed the
  iSCSI listening banner, logged listening + listener stopped, exited 0, and
  left `config.json` with `iscsi_enabled = false` (CLI override is in-memory
  only). Default disabled smoke printed no iSCSI line, exited 0, and kept
  `iscsi_enabled = false`, `iscsi_bind_addr = 127.0.0.1:3260`,
  `iscsi_target_name = iqn.2026-01.local.hyperdrive:disk0`.

### 9.1 User-reported field run (2026-12-19, not reproduced on this host)

The user supplied `service.log` and Desktop diagnostics from a console-mode run
(service v0.1.0, data dir `C:\Users\kabah\AppData\Local\HyperDriveX-Dev`,
control API `127.0.0.1:47610`). Directly present in those files:

- The service started with a freshly generated, DPAPI-protected identity; two
  `control authentication rejected` warnings occurred at 12:09:07–08 UTC
  before the desktop connected successfully (control-API token rejections, not
  iSCSI logins).
- Pairing `xmidleg` at `127.0.0.1:41443` (ADB forwarding), then `connected to
  HyperDrive Mobile` session `12287393318736183931`: `262144` blocks × 4096
  bytes = 1 GiB, state `ACTIVE`, `read_only=false`, `trim_allowed=true`,
  `max_request_blocks=256`, `max_inflight=16`, `allocated_blocks=0` (the
  connect-time snapshot noted in §6).
- `iSCSI target enabled and listening on 127.0.0.1:3260` with target
  `iqn.2026-01.local.hyperdrive:disk0`, `iscsi.read_only=false`.
- iSCSI metrics: `active_connections=1`, `active_sessions=1`,
  `normal_sessions=1`, `discovery_sessions=0`, `commands=57110`,
  `scsi_commands=41326`, `reads=27721`, `writes=13222`, `flushes=2`,
  `unmaps=0`, `bytes_read=1472245760`, `bytes_written=1466130432`,
  `logins=3`, `logouts=2`, `rejected_logins=0`, `protocol_errors=0`.
- `vault.exists=false`, `gaming_mode=false`, `driver_bridge_configured=false`,
  `driver_bridge_active=false`, `paired_servers=1`.

User-reported outcomes (not independently reproduced; no raw command output
supplied): the APK was built in GitHub Codespaces and installed on a physical
phone; Disk Management saw the disk, it was initialized GPT, an NTFS volume was
created/mounted, Counter-Strike 1.6 was installed on it and launched, and the
game displayed "106+ FPS". The FPS figure is anecdotal game-runtime behaviour,
not a storage benchmark. The bytes written exceed the 1 GiB nominal capacity
(consistent with formatting/overwrites/reinstall), and `allocated_blocks=0` is
the stale connect-time snapshot, so neither contradicts the writes. The log
shows Windows initiator login/logout cycles (`logins=3`, `logouts=2`,
`active_sessions=1`) with zero rejected logins and zero protocol errors.

Still unverified (do not claim as verified on this host):

- Reproduction of the user field run here, and raw Microsoft `iscsicli`,
  Disk Management, `Get-Disk`/`Get-Volume`, and NTFS outputs (the field run
  supplied only `service.log` + diagnostics).
- UNMAP/TRIM through NTFS (`unmaps=0`; only in-house UNMAP tests exist, and
  the user's reported Disk Management/NTFS formatting has no raw output here),
  read-only export, and Windows behaviour when the phone disconnects
  mid-volume, reconnects, or capacity changes (only in-house NOT READY /
  unit-attention tests exist).
- Throughput, IOPS, latency, CPU/memory cost, `diskspd`, and behaviour under
  large or concurrent Windows I/O. The reported "106+ FPS" is not a storage
  benchmark.
- SCM-installed `HyperDriveXService` + desktop UI flow on an elevated machine,
  LocalSystem DPAPI, Windows iSCSI service (`MSiSCSI`) startup outside this
  field run, and firewall behaviour.
- Wi-Fi, USB tethering, or any bearer other than ADB forwarding to
  `127.0.0.1:41443`; the field run used ADB forwarding.
- Vault, Gaming Mode, and driver-bridge paths, which were disabled/unused in
  the field run (`vault.exists=false`, `gaming_mode=false`,
  `driver_bridge_configured=false`).
- Any Windows version other than the tested code path and the user's field-run
  host (Windows 10/11 were not exercised with the built-in initiator here).
- The separate `HyperDriveVmd` kernel driver path remained unverified on this
  host and in the field run; later-pass 2026-12-30 disposable-VM test-signed
  0.3.1 functional checks against the test-only simulator passed
  (`TEST_RESULTS.md` sections 10.26-10.27), while production signing, Driver
  Verifier, hard power-cut, and benchmark coverage remain pending. The iSCSI
  path still does not require that driver.

## 10. Reproducing the local checks

```powershell
# Workspace checks (from the repository root)
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# iSCSI-focused subsets
cargo test -p hyperdrive-iscsi
cargo test -p hyperdrive-service --test iscsi
cargo test -p hyperdrive-control-api
cargo test -p hyperdrive-desktop

# Service console smoke with an ephemeral loopback iSCSI port
$dir = Join-Path $env:TEMP ("hdx-iscsi-smoke-" + [guid]::NewGuid().ToString("N").Substring(0,8))
.\target\release\hyperdrive-service.exe --console --data-dir $dir --bind-addr 127.0.0.1:0 --iscsi --iscsi-bind 127.0.0.1:0 --run-seconds 2
```

See also: [ARCHITECTURE.md](ARCHITECTURE.md), [INSTALLATION_GUIDE.md](INSTALLATION_GUIDE.md),
[SECURITY_MODEL.md](SECURITY_MODEL.md), [KNOWN_LIMITATIONS.md](KNOWN_LIMITATIONS.md),
[TEST_RESULTS.md](TEST_RESULTS.md).
