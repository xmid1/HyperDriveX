# HyperDrive Protocol — HDP v1 Specification

Status: wire format, payload codecs, and the sans-I/O client/server session state
machines are **IMPLEMENTED and TESTED** in `protocol/hdp` with shared golden
vectors and a Kotlin/JVM conformance harness. A standalone secure-transport core
implements TLS 1.3 pinning and pairing; the Android transport and the Windows
connection runtime (and the Windows service's pairing/connection path) exercise
pinned TLS/TCP with the proposed TLS-exporter AUTH method in loopback/host
tests. The Windows service, desktop app, local encrypted vault, and IOCTL ABI
are implemented and host-tested; the Storport miniport has source/INF/scripts
only and is **UNVERIFIED**. The Windows client enables heartbeat maintenance and
lazily resumes a suspended session with `SESSION_RESET` + bootstrap; the Android
transport accepts a matching first-frame `SESSION_RESET` for a suspended session
without a new session open/AUTH. These paths are loopback-tested, not verified on
a real device or field disconnect. Discovery, adaptive failover, multi-bearer
migration, and broader recovery execution remain **PLANNED**, and the proposed
AUTH transcript still awaits independent security review (`Date: 2026-12-20`).

Later-pass note (2026-12-30, disposable VM only): test-signed `HyperDriveVmd`
0.3.1 built with WDK `10.0.26100.0` and passed functional GPT/NTFS
persistence, TRIM/UNMAP, post-trim I/O, `chkdsk`, and concurrent-copy hash
checks against the test-only simulator; production signing, Driver Verifier,
hard power-cut, mid-I/O disconnect/cancel/saturation, and broader compatibility
remain unverified (`TEST_RESULTS.md` sections 10.26-10.27).

Normative reference implementation: `protocol/hdp/`.
Shared vectors: `protocol/test_vectors/hdp_v1_vectors.json`.
Machine-readable registry: `protocol/schemas/hdp_v1_messages.json`.

The key words MUST, MUST NOT, SHOULD, SHOULD NOT, and MAY are used as described
in RFC 2119.

## 1. Scope

HDP is a block-storage protocol. It carries capacity discovery, block reads,
block writes, deallocation, flush, cancellation, health, session, and recovery
messages. It does not define a filesystem, a TCP replacement, or a cryptographic
primitive.

HDP v1 assumes a reliable, ordered, byte-stream transport (TLS/TCP) or a
transport that preserves frame boundaries and ordering. Datagram binding is not
part of v1.

## 2. Conventions

- All multi-byte integer fields are **little-endian**.
- `u8`, `u16`, `u32`, `u64` are unsigned integers of exactly those widths.
- Fixed-size arrays are written in order with no padding.
- All reserved fields MUST be transmitted as zero and MUST be rejected when
  nonzero.
- Unknown protocol versions, message types, flag bits, and reserved-field bits
  MUST be rejected in v1. Extensibility is provided by a future negotiated
  version, not by guessing semantics.
- String fields are UTF-8 with a `u16` byte length. Lengths are byte lengths,
  not character counts. Invalid UTF-8 is a protocol error.
- All length arithmetic MUST be checked for overflow.
- CRC32C means CRC-32C (Castagnoli), reflected polynomial `0x82F63B78`,
  init `0xFFFFFFFF`, final XOR `0xFFFFFFFF` (the standard CRC-32C used by
  storage and networking).

## 3. Frame format

Every HDP v1 frame consists of a fixed **64-byte header** followed by exactly
`payload_len` payload bytes. There is no padding.

| Offset | Size | Field | Meaning |
| --- | --- | --- | --- |
| 0 | 4 | `magic` | ASCII `HDPX` (`48 44 50 58`) |
| 4 | 1 | `protocol_version` | `0x01` for HDP v1 |
| 5 | 1 | `message_type` | See section 4 |
| 6 | 2 | `flags` | See section 5 |
| 8 | 2 | `header_len` | `64` for v1 |
| 10 | 2 | `reserved0` | MUST be zero |
| 12 | 4 | `payload_len` | 0..=4,194,304 (4 MiB) |
| 16 | 8 | `request_id` | Nonzero request/response correlation ID |
| 24 | 8 | `session_id` | Zero before session establishment; assigned ID afterward |
| 32 | 8 | `sequence` | Per-direction monotonically increasing frame sequence |
| 40 | 4 | `payload_crc32c` | CRC32C over exactly the payload bytes |
| 44 | 4 | `header_crc32c` | CRC32C over bytes 0..64 with bytes 44..48 zeroed |
| 48 | 16 | `reserved1` | MUST be zero |

Limits:

- `MAX_PAYLOAD_LEN` = 4,194,304 bytes.
- `MAX_FRAME_LEN` = 4,194,368 bytes (64 + max payload).
- A negotiated payload limit MAY be smaller, but MUST be at least 512 bytes.
- The HELLO/HELLO_ACK exchange establishes the effective limit as the smaller of
  the two advertised values and any transport limit.
- A frame larger than the negotiated limit MUST be rejected before reading its
  payload.
- The negotiated limit bounds both each individual frame payload and the
  reassembled logical payload of a fragmented operation. A sender MUST NOT split
  an oversized logical payload into smaller `PARTIAL` frames to bypass the
  limit; a receiver MUST reject a reassembled payload above the negotiated limit.

### 3.1 Header CRC

```text
copy header bytes 0..64 to temp
zero temp[44..48]
expected = CRC32C(temp)
if expected != header_crc32c: reject
```

### 3.2 Payload CRC

The payload CRC is computed over exactly `payload_len` bytes. For a zero-length
payload the CRC32C is `0x00000000`. `payload_crc32c` MUST match; otherwise the
frame is rejected.

**Security note:** CRC32C is not a MAC. It detects corruption. TLS provides
confidentiality, integrity, and authentication for the connection. HDP does not
claim that CRC32C prevents deliberate tampering.

## 4. Message types

| Value | Name | Direction | Purpose |
| --- | --- | --- | --- |
| `0x01` | `HELLO` | request | Version, payload, feature, nonce proposal |
| `0x02` | `HELLO_ACK` | response | Selection and server nonce |
| `0x03` | `AUTH_CHALLENGE` | response | Optional application unlock challenge |
| `0x04` | `AUTH_RESPONSE` | request | Optional challenge proof |
| `0x05` | `SESSION_OPEN` | request | Request an authorized storage session |
| `0x06` | `SESSION_OPEN_ACK` | response | Session ID, limits, flags |
| `0x10` | `DEVICE_INFO` | request | Query identity and geometry |
| `0x11` | `DEVICE_INFO_RESPONSE` | response | Identity and geometry response |
| `0x12` | `GET_CAPACITY` | request | Query capacity |
| `0x13` | `CAPACITY` | response | Capacity response |
| `0x20` | `BLOCK_READ` | request | Read logical blocks |
| `0x21` | `BLOCK_READ_RESPONSE` | response | Read result |
| `0x22` | `BLOCK_WRITE` | request | Write logical blocks |
| `0x23` | `BLOCK_WRITE_RESPONSE` | response | Write result and journal sequence |
| `0x24` | `BLOCK_DEALLOCATE` | request | TRIM/deallocate a range |
| `0x25` | `BLOCK_DEALLOCATE_RESPONSE` | response | Deallocate result |
| `0x30` | `FLUSH` | request | Commit and checkpoint through a transaction |
| `0x31` | `FLUSH_RESPONSE` | response | Committed sequence |
| `0x40` | `HEARTBEAT` | request | Liveness and queue depth |
| `0x41` | `HEARTBEAT_ACK` | response | Echo, health flags |
| `0x50` | `ERROR` | either | Application/protocol error |
| `0x52` | `CANCEL` | request | Cancel a pending request |
| `0x53` | `CANCEL_ACK` | response | Cancel outcome |
| `0x60` | `SESSION_CLOSE` | request | Graceful session close |
| `0x61` | `SESSION_CLOSE_ACK` | response | Close acknowledgement |
| `0x62` | `SESSION_RESET` | request | Reset/recover after transport loss |
| `0x63` | `SESSION_RESET_ACK` | response | Recovery/session state |
| `0x70` | `RECOVERY_QUERY` | request | Query journal recovery state |
| `0x71` | `RECOVERY_STATUS` | response | Recovery state |
| `0x72` | `RECOVERY_COMPLETE` | response | Recovery result |
| `0x7f` | `DISCONNECT` | either | Abrupt or policy-driven disconnect notice |

`ERROR` and `DISCONNECT` may be sent by either endpoint. Every other type has a
fixed direction and MUST carry the matching direction flag.

## 5. Flags

| Bit | Name | Meaning |
| --- | --- | --- |
| `0x0001` | `REQUEST` | This frame initiates an operation |
| `0x0002` | `RESPONSE` | This frame answers a request |
| `0x0004` | `RETRANSMIT` | A retry of an earlier request (request only) |
| `0x0008` | `URGENT` | Latency-sensitive hint (request only) |
| `0x0010` | `PARTIAL` | More fragments for this logical operation follow |

Rules enforced by the reference codec:

1. Exactly one of `REQUEST` or `RESPONSE` MUST be set.
2. `RETRANSMIT` MUST NOT be set on a response.
3. `URGENT` MUST NOT be set on a response.
4. The direction flag MUST match the message type direction; `ERROR` and
   `DISCONNECT` accept either.
5. All other bits are reserved and MUST be rejected.

`PARTIAL` is defined at the session layer. A logical operation that spans several
frames uses the same `request_id`; all but the last frame set `PARTIAL`. Every
frame and the complete reassembled logical payload MUST obey the negotiated
payload limit; a sender MUST NOT split an oversized logical payload to bypass
that limit. The receiver MUST bound the number of fragments and total bytes, and
MUST NOT execute a write transaction until it has the complete operation or can
safely commit a declared fragment. The reference implementation bounds
reassembly at 8192 total frames, supports concurrent operations, discards an
incomplete operation after 10 seconds (reporting its request ID as timed out),
and fails the session when fragment metadata (message type, flags, request ID,
or session ID) conflicts with the in-progress logical operation. A partial
transfer that never completes is discarded and reported as a timeout.
Implementations MAY avoid fragmentation by issuing multiple independent requests
instead.

## 6. Common session rules

### 6.1 Request identifiers

- Every request has a nonzero `request_id`, allocated by the initiator.
- A response MUST carry the same `request_id` as its request.
- Server-initiated notifications use a fresh nonzero ID.
- IDs MUST NOT be reused in a session until the server's duplicate window has
  expired.

### 6.2 Session identifiers

- Before SESSION_OPEN_ACK, `session_id` MUST be zero.
- After SESSION_OPEN_ACK, every frame in that logical session MUST carry the
  assigned nonzero session ID.
- Receivers MUST validate `session_id` (zero before SESSION_OPEN_ACK, the
  assigned ID afterward) before validating `sequence`; a mismatch fails the
  session.
- Frames received in a terminal state (`CLOSED` or `FAILED`) MUST be rejected.
- A transport reconnect does not automatically create a new logical session. If
  migration cannot be verified, `SESSION_RESET` or a new `SESSION_OPEN` is
  required.

### 6.3 Sequence numbers

- Each direction maintains an independent outbound `sequence`, starting at 1 and
  increasing by exactly 1 for every transmitted frame.
- A frame in an established session with `sequence == 0`, or whose observed
  sequence would overflow the `u64` counter, MUST fail the session and clear
  pending work (checked after `session_id` validation).
- A RETRANSMIT is a new frame with a new sequence number and the same request ID.
- Sequence gaps and replays are transport/protocol health events. They are
  reported as anomalies and do not reorder request execution or fail the session
  by themselves; responses are correlated by `request_id`.
- After a successful `SESSION_RESET`, sequence counters restart for the new
  transport association. Recovery state must be verified first.

### 6.4 Timeouts and retries

Suggested defaults; profiles may tune them but MUST remain bounded:

| Operation | Timeout |
| --- | --- |
| HELLO / HELLO_ACK | 5 s |
| AUTH exchange | 10 s |
| SESSION_OPEN | 5 s |
| BLOCK_READ / BLOCK_WRITE | 30 s |
| FLUSH | 60 s |
| HEARTBEAT interval / timeout | 2 s / 10 s |
| Idle session expiration | configured by Android user, default 15 min |

Retry rules:

- `BLOCK_READ`, `FLUSH`, `BLOCK_DEALLOCATE`, `CANCEL`, `HEARTBEAT`, and query
  messages are idempotent and may be retried with the same request ID.
- `BLOCK_WRITE` MUST NOT be blindly retried. It may be retried only when the
  server supports duplicate detection and the request is resent with the same
  `request_id` and identical parameters/data.
- A server MUST cache the response and a digest of the operation for completed
  requests for the negotiated duplicate window, bounded by the negotiated count
  and byte capacity. Reusing an ID with different parameters is an error
  (`INVALID_REQUEST`).
- The reference server pins complete write responses. Large non-write responses
  may be cached without their payload; a duplicate may then be re-executed safely.
  A duplicate write whose outcome is no longer cached MUST be reported as
  ambiguous (`INVALID_REQUEST`), never silently re-executed.
- After the window expires, an ambiguous write MUST be reported to the caller,
  not silently retried.
- Maximum retries: 3, with exponential backoff and jitter. Session resets are
  outside this count.

### 6.5 Cancellation and backpressure

- `CANCEL` targets a pending `request_id` and carries a reason.
- Cancellation is advisory. The server may already have committed a write.
  `CANCEL_ACK` reports whether the request was cancelled, completed, or unknown.
  A late response for a cancelled target is reported as late and cannot complete
  the operation.
- New I/O is bounded by the negotiated `max_inflight`. When queues are full,
  the client applies backpressure upstream (driver queues SRBs or returns busy)
  rather than allocating without bound.
- When the server is temporarily unable to accept work it returns `ERROR` with
  `BUSY`/`NOT_READY` and an optional retry delay. It must not pretend to have
  completed storage work. A retryable error consumes a retry attempt and respects
  `retry_after_ms`.
- Transient `ERROR` responses (`NOT_READY`, `BUSY`, `TIMEOUT`,
  `TRANSPORT_ERROR`) are never cached as completed responses. An idempotent
  request, or a write protected by duplicate detection, may be retried with the
  same `request_id` after `retry_after_ms`; a retried write whose transient error
  was not cached is re-executed by the server within the duplicate window
  instead of being answered from a cached error.
- Heartbeats are not retransmitted. An unanswered heartbeat suspends the client
  session; it does not certify that pending writes failed.
- The Windows client sends heartbeats from `PinnedConnection::maintain()` using
  the configured interval/timeout (defaults 2 s / 10 s) and the service loop
  polls maintenance while idle. A transport loss or timeout moves the session to
  `SUSPENDED`; the next operation/maintenance pass opens a fresh pinned TLS 1.3
  stream and sends `SESSION_RESET` with the last committed sequence, then
  re-runs bootstrap (`DEVICE_INFO` + `GET_CAPACITY`) before new I/O. An operation
  already in flight when the transport fails is failed to its caller rather
  than reconnected and resubmitted; a reset rejection is terminal. Recovery is
  lazy, not a background dialer.

### 6.6 Implemented session profile

The reference implementation is sans-I/O: callers supply validated frames,
monotonic `now_ms`, cryptographically random nonces/session IDs/challenges, and
storage results. It never reads a clock or performs I/O. The optional proposed
AUTH profile performs HMAC proof generation/verification with caller-supplied
key material.

- Client states: `NEW`, `HELLO_SENT`, `AUTH_PENDING`, `OPEN_SENT`, `ACTIVE`,
  `SUSPENDED`, `RESET_SENT`, `CLOSE_SENT`, `CLOSED`, `FAILED`.
- Server states: `NEW`, `HELLO_RECEIVED`, `AUTH_SENT`, `ACTIVE`, `SUSPENDED`,
  `CLOSED`, `FAILED`.
- The server automatically answers HELLO, SESSION_OPEN, HEARTBEAT, CANCEL,
  SESSION_CLOSE, and SESSION_RESET (validating AUTH_RESPONSE without a response
  on success). SESSION_RESET is accepted only from `SUSPENDED`; receiving it in
  `ACTIVE` fails the session. Storage requests are surfaced to the application,
  which must answer with a validated response payload or an error. The server
  emits at most one frame per response/poll (`next_frames` rejects a response
  payload above the negotiated limit with
  `LimitExceeded { field: "logical payload" }` and leaves the pending request in
  place).
- Duplicate HELLO/SESSION_OPEN retransmissions replay the original handshake
  response. Storage duplicate IDs are checked by operation digest before any
  replay or re-execution.
- Sequence anomalies are emitted as health events and do not by themselves
  reorder execution or fail the session. Session-ID validation precedes
  sequence validation; zero or overflowing sequences fail the session.
- Unsolicited responses, wrong session IDs, wrong request IDs, zero IDs, invalid
  state transitions, frames in terminal states, and payload/identity mismatches
  fail the session. Response-flagged `DISCONNECT` frames and client-originated
  response-flagged `ERROR` frames are rejected.
- The optional proposed AUTH profile is implemented for both AUTH methods:
  feature advertisement, challenge/response, constant-time proof verification,
  challenge replay, `UNAUTHENTICATED` rejection, and AUTH timeouts. It is not
  enabled unless the caller supplies client/server AUTH configuration. AUTH
  feature bits MUST come from that configuration: setting them directly in
  `ClientConfig.features` or `ServerConfig.server_features` is rejected as
  invalid configuration. A server requiring AUTH rejects a HELLO lacking the
  matching feature bit with a single handshake `ERROR` (`UNAUTHENTICATED`,
  HELLO request ID) and fails the session. Implementation hygiene (2026-12-20):
  `AuthKey`, `ClientAuth`, and `ServerAuth` implement `Zeroize`/`ZeroizeOnDrop`,
  `ClientAuth`/`ServerAuth` no longer derive `Copy`, and the client/server
  engines borrow configured AUTH keys for proof/transcript work. The wire
  format and transcript are unchanged; zeroization is best-effort memory
  hygiene.
- Handshake `ERROR` responses are matched to the outstanding HELLO, AUTH_RESPONSE,
  or SESSION_OPEN request ID. The client fails on zero or mismatched request IDs
  (`UnexpectedRequestId`) and emits `HandshakeRejected` in `HELLO_SENT` /
  `AUTH_PENDING`, `AuthFailed` for an AUTH_RESPONSE error in `OPEN_SENT`, or
  `OpenRejected` for a SESSION_OPEN error in `OPEN_SENT`. An `AUTH_CHALLENGE`
  MUST use the HELLO request ID; when replayed in `OPEN_SENT` it MUST be
  identical and the client resends the stored `AUTH_RESPONSE` and `SESSION_OPEN`
  with their original request IDs/payloads and `REQUEST | RETRANSMIT` flags. A
  changed challenge fails with `PayloadMismatch`.
- PARTIAL fragmentation is implemented by the session engines. A logical
  operation may span multiple frames that share its request ID; all but the
  last frame set `PARTIAL`. Each frame AND the reassembled logical payload MUST
  obey the negotiated max payload; a sender must not split an oversized logical
  payload to bypass the limit, and receivers reject a reassembled payload above
  the negotiated limit. Reassembly is bounded by 8192 total frames and a 4 MiB
  reassembly buffer, supports concurrent operations, fails the session on
  conflicting fragment metadata, and discards an incomplete operation after
  10 seconds, reporting its request ID as timed out.
- The server sends DISCONNECT (request direction) on handshake or idle timeout.
  The client suspends after heartbeat timeout or transport loss; it resumes only
  after a successful SESSION_RESET reconciliation.
- Android transport association dispatch (2026-12-20): the first frame on a new
  TLS association selects the lifecycle. A fresh `HELLO` starts a new
  `ServerHost` session and increments `total_sessions`; a first-frame
  `SESSION_RESET` is accepted only when the existing host session is
  `SUSPENDED` and the frame's session ID matches, in which case it resumes the
  same logical session without a new session ID, `total_sessions` increment, or
  AUTH challenge. A stray/mismatched reset is rejected and the association
  closes. Because AUTH is part of session open, it is not repeated on reset;
  the resumed association relies on the already-pinned mutual TLS 1.3 client
  certificate.

### 6.7 Durability

HDP defines acknowledgment semantics independent of cache design:

- A successful `BLOCK_WRITE_RESPONSE` for a write without `FUA` means the data
  is at least journal-durable under the server's configured policy. It MUST NOT
  be lost by cache eviction or a process crash after acknowledgment.
- A write with `WRITE_FLAG_FUA` MUST be durable (data and metadata) before the
  response is sent.
- A successful `FLUSH_RESPONSE` means all writes accepted before the flush are
  durable and the returned `committed_sequence` is stable.
- A server MAY choose stricter semantics (for example, always data-durable).
  It MUST NOT choose weaker semantics than the negotiated policy.

## 7. Payload formats

Unless stated otherwise, all shown lengths are exact and no trailing bytes are
permitted. Reserved fields MUST be zero. Implementations MUST validate field
relationships in addition to the frame CRC.

### 7.1 HELLO (`0x01`, request)

| Offset | Size | Field |
| --- | --- | --- |
| 0 | 2 | `min_version` (>= 1) |
| 2 | 2 | `max_version` (>= min_version) |
| 4 | 4 | `max_payload` (512..=4,194,304) |
| 8 | 4 | `features` (bit 0 = pairing HMAC AUTH, bit 1 = TLS exporter AUTH; other bits zero) |
| 12 | 16 | `client_nonce` |
| 28 | 16 | reserved |
| 44 | 2 | `name_len` (0..=256) |
| 46 | name_len | `device_name` UTF-8 |

Client nonces MUST be generated by a cryptographically secure random source and
MUST NOT repeat across pairing attempts. The codec validates structure; the
session layer validates nonce uniqueness.

AUTH feature bits MUST be advertised only through explicit AUTH configuration.
Supplying an AUTH feature bit in configured `features`/`server_features` without
enabling AUTH is invalid configuration. When a server enables AUTH, its
`HELLO_ACK.server_features` MUST include the selected method's bit, and it MUST
reject a HELLO whose `features` lacks that bit with `ERROR` `UNAUTHENTICATED`
(HELLO request ID) and fail the session.

### 7.2 HELLO_ACK (`0x02`, response)

| Offset | Size | Field |
| --- | --- | --- |
| 0 | 2 | `selected_version` (v1 = 1) |
| 2 | 2 | `status` (0 = success in this profile) |
| 4 | 4 | `server_features` (bit 0 = pairing HMAC AUTH, bit 1 = TLS exporter AUTH; other bits zero) |
| 8 | 4 | `max_payload` (512..=4,194,304) |
| 12 | 16 | `server_nonce` |
| 28 | 16 | reserved |
| 44 | 2 | `name_len` (0..=256) |
| 46 | name_len | `device_name` UTF-8 |

The effective payload limit is `min(client.max_payload, server.max_payload)`.
It applies to each frame payload and to any reassembled logical payload.

### 7.3 AUTH_CHALLENGE (`0x03`, response) / AUTH_RESPONSE (`0x04`, request)

Both payloads are 33 bytes:

| Offset | Size | Field |
| --- | --- | --- |
| 0 | 1 | `method` (1 = pairing HMAC-SHA-256, 2 = TLS exporter binding) |
| 1 | 32 | `challenge` or `proof` |

The baseline v1 profile uses mutual TLS 1.3 client certificates and does not
require HDP AUTH. The optional profile below is implemented as a **proposed,
unreviewed** transcript. The HDP crate defines the transcript only; TLS
exporter acquisition, identity wrapping, paired-fingerprint persistence, and
transport integration live in the secure-transport and platform transport
crates. The TLS-exporter method is used by the Android transport and Windows
connection runtime; the pairing-key HMAC method remains session-engine-only.
Implementation note (2026-12-20): `AuthKey`, `ClientAuth`, and `ServerAuth`
zeroize on drop, `ClientAuth`/`ServerAuth` are non-`Copy`, and session engines
borrow configured keys instead of moving them (unit 8 in `protocol/hdp` asserts
the `ZeroizeOnDrop` bounds). This is key-handling hygiene only; it does not
change the transcript or satisfy the independent review requirement.

Feature advertisement:

| Bit | Value | Meaning |
| --- | --- | --- |
| 0 | `0x00000001` | Pairing-key HMAC-SHA-256 AUTH |
| 1 | `0x00000002` | TLS exporter HMAC-SHA-256 AUTH |

A server that requires AUTH sets the corresponding bit in `HELLO_ACK.server_features`
and sends `AUTH_CHALLENGE` immediately after `HELLO_ACK`. A client configured for
AUTH MUST require the matching bit. If the server advertises AUTH and the client
is not configured for it, the client MUST fail the handshake.

Exchange:

1. Server sends `AUTH_CHALLENGE` as a response with `request_id` equal to the
   HELLO request ID and a fresh 32-byte random challenge. The client MUST reject
   an `AUTH_CHALLENGE` whose request ID differs from the HELLO request ID.
2. Client sends `AUTH_RESPONSE` as a request with a fresh request ID, then sends
   `SESSION_OPEN`. The server MUST verify the proof before processing
   `SESSION_OPEN`, and MUST also reject a HELLO or `AUTH_RESPONSE` missing the
   negotiated AUTH method's feature bit.
3. If the proof or method is invalid, the server sends `ERROR` with
   `UNAUTHENTICATED` for the AUTH_RESPONSE request ID and fails the session.
4. If the server receives `SESSION_OPEN` before a valid `AUTH_RESPONSE`, it MAY
   replay `AUTH_CHALLENGE` using the HELLO request ID; the client MUST resend
   `AUTH_RESPONSE` and `SESSION_OPEN`. When `AUTH_CHALLENGE` is replayed after
   the client has sent `AUTH_RESPONSE` (`OPEN_SENT`), the challenge MUST be
   identical; the client resends the stored `AUTH_RESPONSE` and `SESSION_OPEN`
   with their original request IDs and payloads and the `REQUEST | RETRANSMIT`
   flags, using new sequence numbers. A changed challenge fails the session
   (`PayloadMismatch`).
5. Handshake `ERROR` responses MUST use the request ID of the HELLO,
   AUTH_RESPONSE, or SESSION_OPEN request they reject. A client MUST fail the
   session on zero or mismatched request IDs (`UnexpectedRequestId`), emit
   `HandshakeRejected` for a HELLO-phase error, `AuthFailed` for an AUTH_RESPONSE
   error, and `OpenRejected` for a SESSION_OPEN error.
6. The AUTH exchange timeout is 10 seconds.

Proof:

```text
transcript =
  len16(domain)
  || method (u8)
  || protocol_version (u16 BE)
  || hello_request_id (u64 BE)
  || auth_request_id (u64 BE)
  || client_nonce (16 bytes)
  || server_nonce (16 bytes)
  || negotiated_max_payload (u32 BE)
  || client_features (u32 BE)
  || server_features (u32 BE)
  || len16(client_device_name UTF-8)
  || len16(server_device_name UTF-8)

proof = HMAC-SHA-256(K, transcript || challenge)
```

`len16` is a two-byte big-endian length. The transcript domain for method 1 is
`HDX-HDP-AUTH-PAIRING-HMAC-SHA256-V1` and for method 2 is
`HDX-HDP-AUTH-TLS-EXPORTER-TRANSCRIPT-V1`. For method 2, the TLS exporter uses
the distinct label `HDX-HDP-AUTH-TLS-EXPORTER-V1`, empty context, and 32 bytes of
output; the exporter label is domain-separated from the transcript domain.
`K` is the 32-byte pairing key for method 1 and that 32-byte TLS exporter output
for method 2. Proof comparison MUST be constant-time. The transcript binds both
nonces, both device names, the negotiated payload limit, the feature sets, and
both request IDs.

This profile has not been independently reviewed. It MUST NOT be represented as
production authentication until the transcript, key custody, and platform
integration are reviewed and tested end-to-end.

### 7.4 SESSION_OPEN (`0x05`, request)

| Offset | Size | Field |
| --- | --- | --- |
| 0 | 4 | `flags` (session flags) |
| 4 | 8 | `client_id` |
| 12 | 2 | `name_len` (0..=256) |
| 14 | name_len | `client_name` UTF-8 |
| 14+name_len | 2 | reserved |

Session flags: `0x0001` read-only request, `0x0002` allow TRIM, `0x0004`
recovery-mode inspection. Unknown bits are rejected. The server is authoritative
and may reduce permissions (for example, force read-only) in the acknowledgment.

### 7.5 SESSION_OPEN_ACK (`0x06`, response)

32 bytes:

| Offset | Size | Field |
| --- | --- | --- |
| 0 | 4 | `status` (0 = success) |
| 4 | 4 | `session_flags` |
| 8 | 8 | `assigned_session_id` (nonzero on success) |
| 16 | 4 | `max_payload` |
| 20 | 4 | `max_inflight` (1..=4096) |
| 24 | 4 | `max_request_blocks` (1..=8192) |
| 28 | 4 | `block_size` (power of two, 512..=65536) |

On nonzero status the remaining fields are not interpreted as a usable session.
Errors are normally reported with `ERROR`; a nonzero status is reserved for
session-policy refusals.

### 7.6 DEVICE_INFO (`0x10`, request)

Empty payload. The response is `DEVICE_INFO_RESPONSE`.

### 7.7 DEVICE_INFO_RESPONSE (`0x11`, response)

Fixed part (32 bytes):

| Offset | Size | Field |
| --- | --- | --- |
| 0 | 2 | `info_version` (1) |
| 2 | 2 | reserved |
| 4 | 4 | `block_size` |
| 8 | 8 | `total_blocks` (nonzero) |
| 16 | 4 | `max_request_blocks` |
| 20 | 4 | `capabilities` |
| 24 | 1 | `read_only` (0 or 1) |
| 25 | 7 | reserved |

Then four strings, each `u16` byte length + bytes, maximum 128 bytes:
`vendor`, `model`, `serial`, `firmware`.

Capabilities: `0x0001` TRIM, `0x0002` FLUSH, `0x0004` read-only,
`0x0008` encrypted at rest, `0x0010` journaling. Unknown bits are rejected.

### 7.8 GET_CAPACITY (`0x12`, request) / CAPACITY (`0x13`, response)

Request payload is empty. Response is 32 bytes:

| Offset | Size | Field |
| --- | --- | --- |
| 0 | 8 | `total_blocks` |
| 8 | 8 | `allocated_blocks` (<= total) |
| 16 | 4 | `block_size` |
| 20 | 4 | `max_request_blocks` |
| 24 | 4 | `capabilities` |
| 28 | 4 | reserved |

### 7.9 BLOCK_READ (`0x20`, request)

16 bytes:

| Offset | Size | Field |
| --- | --- | --- |
| 0 | 8 | `lba` |
| 8 | 4 | `block_count` (1..=max_request_blocks) |
| 12 | 4 | `flags` (`0x1` sequential, `0x2` urgent) |

The session layer MUST validate `lba + block_count` against capacity.

### 7.10 BLOCK_READ_RESPONSE (`0x21`, response)

28-byte header + data:

| Offset | Size | Field |
| --- | --- | --- |
| 0 | 8 | `lba` |
| 8 | 4 | `block_count` |
| 12 | 4 | `data_len` |
| 16 | 4 | `data_crc32c` |
| 20 | 4 | `status` (0 = OK) |
| 24 | 4 | reserved |
| 28 | data_len | `data` |

For a successful complete operation, `data_len` MUST equal
`block_count * block_size`. `data_crc32c` covers only the data bytes and is
validated independently of the frame CRC. A nonzero status carries no data and
expects the caller to consult the corresponding `ERROR` or retry policy.

### 7.11 BLOCK_WRITE (`0x22`, request)

24-byte header + data:

| Offset | Size | Field |
| --- | --- | --- |
| 0 | 8 | `lba` |
| 8 | 4 | `block_count` |
| 12 | 4 | `data_len` |
| 16 | 4 | `data_crc32c` |
| 20 | 4 | `flags` (`0x1` FUA, `0x2` sequential, `0x4` urgent) |
| 24 | data_len | `data` |

`data_len` MUST equal `block_count * block_size` and the range MUST be within
capacity. The server MUST verify `data_crc32c` before applying the write. The
data size limit is 4 MiB minus frame overhead.

### 7.12 BLOCK_WRITE_RESPONSE (`0x23`, response)

24 bytes:

| Offset | Size | Field |
| --- | --- | --- |
| 0 | 8 | `lba` |
| 8 | 4 | `block_count` |
| 12 | 4 | `status` (0 = OK) |
| 16 | 8 | `journal_sequence` (0 if not journaled) |

### 7.13 BLOCK_DEALLOCATE (`0x24`, request)

24 bytes:

| Offset | Size | Field |
| --- | --- | --- |
| 0 | 8 | `lba` |
| 8 | 8 | `block_count` (nonzero) |
| 16 | 4 | `flags` (MUST be 0 in v1) |
| 20 | 4 | reserved |

The operation is idempotent. It may be advisory; a server that does not support
TRIM reports `UNSUPPORTED_MESSAGE` or reflects that in capabilities. Deallocate
MUST NOT cause data outside the range to change.

### 7.14 BLOCK_DEALLOCATE_RESPONSE (`0x25`, response)

24 bytes: `lba` (u64), `block_count` (u64), `status` (u32), reserved (u32).

### 7.15 FLUSH (`0x30`, request) / FLUSH_RESPONSE (`0x31`, response)

Request (16 bytes): `transaction_id` (u64), `flags` (u32, zero), reserved (u32,
zero).

Response (24 bytes): `transaction_id` (u64), `status` (u32), reserved (u32),
`committed_sequence` (u64).

Flush commits all accepted writes in the session and returns a stable sequence.
A success response MUST NOT be sent before durability is achieved.

### 7.16 HEARTBEAT (`0x40`) / HEARTBEAT_ACK (`0x41`)

Request (16 bytes): `monotonic_ms` (u64), `queue_depth` (u32), reserved (u32).

Response (24 bytes): `echoed_ms` (u64), `server_queue_depth` (u32),
`health_flags` (u32), `server_monotonic_ms` (u64).

Health flags: `0x1` degraded, `0x2` recovery/replay active, `0x4` read-only,
`0x8` journal pressure. Unknown bits are rejected.

Timestamps are monotonic milliseconds with no cross-device clock guarantee. They
are for RTT and health estimation only.

### 7.17 ERROR (`0x50`, either)

20-byte header + UTF-8 message:

| Offset | Size | Field |
| --- | --- | --- |
| 0 | 4 | `code` |
| 4 | 2 | `severity` (1 info, 2 recoverable, 3 transient, 4 fatal) |
| 6 | 2 | `flags` (zero in v1) |
| 8 | 4 | `retry_after_ms` (0 if none) |
| 12 | 4 | `detail` (operation-specific) |
| 16 | 2 | `message_len` (0..=512) |
| 18 | 2 | reserved |
| 20 | message_len | `message` UTF-8 |

Error codes:

| Code | Name | Transient |
| --- | --- | --- |
| 0 | OK (not sent in ERROR) | n/a |
| 100 | INVALID_REQUEST | no |
| 101 | UNSUPPORTED_VERSION | no |
| 102 | UNSUPPORTED_MESSAGE | no |
| 103 | MALFORMED_PAYLOAD | no |
| 104 | INVALID_LBA | no |
| 105 | OUT_OF_RANGE | no |
| 106 | READ_ONLY | no |
| 120 | UNAUTHENTICATED | no |
| 121 | FORBIDDEN | no |
| 122 | SESSION_EXPIRED | no |
| 140 | NOT_READY | yes |
| 141 | BUSY | yes |
| 142 | CANCELLED | no |
| 143 | TIMEOUT | yes |
| 160 | IO_ERROR | no |
| 161 | INTEGRITY_ERROR | no |
| 162 | JOURNAL_FULL | no (backpressure) |
| 163 | CAPACITY_EXCEEDED | no |
| 164 | TRANSPORT_ERROR | yes |
| 180 | INTERNAL | no |

"Transient" does not make a non-idempotent operation safe to retry without
duplicate protection. Transient errors are not cached as completed responses; a
transient error for a write is recorded as retryable so that a retried write is
re-executed under duplicate detection. `ERROR` is sent with `RESPONSE` when
answering a pending request and with `REQUEST` for unsolicited errors; the
server rejects a response-flagged `ERROR` from the client.

### 7.18 CANCEL (`0x52`) / CANCEL_ACK (`0x53`)

Request (16 bytes): `target_request_id` (u64, nonzero), `reason` (u32), reserved
(u32).

Response (16 bytes): `target_request_id` (u64), `status` (u32), reserved (u32).
Status uses HDP error codes; 0 means cancellation succeeded, `CANCELLED` means
already cancelled, `INVALID_REQUEST`/`TIMEOUT` may indicate the operation was
unknown or already completed.

### 7.19 SESSION_CLOSE (`0x60`) / ACK (`0x61`)

Each is 8 bytes. Request: `reason` (u32), reserved. Response: `status` (u32),
reserved. A close must be preceded by a flush if the caller expects outstanding
writes to persist. On close, the server releases session resources only after
committed state is identified.

### 7.20 SESSION_RESET (`0x62`) / ACK (`0x63`)

Request (16 bytes): `last_committed_sequence` (u64), `flags` (u32, zero),
reserved (u32). Response (16 bytes): `status` (u32), reserved (u32),
`last_committed_sequence` (u64).

Reset is used after an unverified transport break. The server MUST accept
SESSION_RESET only in `SUSPENDED`; receiving SESSION_RESET in `ACTIVE` (or any
other state) fails the session. The client states the last sequence it observed
as committed; the server compares with its journal and returns its authoritative
committed sequence. If they cannot be reconciled, the session is terminated and
the platform recovery flow runs.

### 7.21 RECOVERY_QUERY (`0x70`), RECOVERY_STATUS (`0x71`),
RECOVERY_COMPLETE (`0x72`)

Query payload is empty.

Status (32 bytes): `state` (u32: 0 clean, 1 required, 2 running, 3 complete),
`journal_entries` (u32), `last_committed_sequence` (u64), `replay_start_lba`
(u64), `replay_block_count` (u64).

Complete (16 bytes): `status` (u32), `recovered_transactions` (u32),
`last_committed_sequence` (u64).

Recovery messages describe journal replay. They do not give the client authority
to modify recovery metadata.

### 7.22 DISCONNECT (`0x7f`)

8 bytes: `reason` (u32), reserved (u32). This is a notification, not a
replacement for closing a session. The receiver must treat it as an immediate
transport termination and must not assume pending writes completed. DISCONNECT
is sent in the `REQUEST` direction only; the session engines reject a
response-flagged DISCONNECT (the client with `InvalidFlags`, the server as an
unexpected message).

## 8. Handshake and session state machine

```text
CLOSED
  -> transport established (TLS 1.3, pinned/verified peer)
  -> HELLO / HELLO_ACK (version, payload limit, nonces)
  -> [optional AUTH exchange, if the profile requires it]
  -> SESSION_OPEN / SESSION_OPEN_ACK
  -> DEVICE_INFO / GET_CAPACITY
  -> ACTIVE (data + heartbeats)
  -> draining FLUSH; SESSION_CLOSE / ACK
  -> CLOSED

Transport loss while ACTIVE:
  -> SUSPENDED (bounded wait; no new I/O)
  -> reconnect and transport security verification
  -> SESSION_RESET / ACK, plus recovery checks
  -> ACTIVE, or session failure and platform recovery flow
```

Invariants:

- No block operation may be sent before SESSION_OPEN_ACK.
- No operation may exceed the negotiated limits; a fragmented logical payload is
  subject to the same negotiated payload limit as a single frame.
- Session ID, sequence, fragment reassembly, and logical payload limits are
  validated before dispatch; terminal sessions (`CLOSED`, `FAILED`) reject all
  frames. A zero or overflowing sequence fails the session.
- Handshake failures are identified by the request ID of the failed HELLO,
  AUTH_RESPONSE, or SESSION_OPEN request; AUTH_CHALLENGE replay must be
  byte-identical and use the HELLO request ID.
- The Windows client MUST NOT issue writes after it has decided the session is
  lost. It must fail or queue bounded upstream work, never invent completion.
- The Android server MUST reject operations with a session ID that is not active
  or not authorized, including stale IDs from a previous transport.
- A close request with outstanding non-heartbeat operations is rejected with
  `BUSY`; the caller must drain or cancel them.
- SESSION_RESET is accepted only from `SUSPENDED`. The server returns its
  authoritative committed sequence; if the client claims a later committed
  sequence, reset is rejected and both sides fail.
- After a successful reset, both directions restart frame sequencing at 1 while
  request IDs continue to be unique for the logical session.

## 9. Protocol errors and session policy

A malformed frame is rejected and counted. Repeated structural violations SHOULD
terminate the session. An implementation MUST NOT attempt to resynchronize by
scanning for `HDPX` inside a stream; frame boundaries are authoritative.

Error responses use the request ID of the failed request when one exists. A
server MUST NOT include sensitive data in `message` (no keys, passwords, file
contents, or full paths). Diagnostics may include safe codes and counters.
Handshake `ERROR` responses MUST carry the request ID of the rejected HELLO,
AUTH_RESPONSE, or SESSION_OPEN request; a client MUST fail the session on a zero
or mismatched handshake error request ID. Transient `ERROR` responses
(`NOT_READY`, `BUSY`, `TIMEOUT`, `TRANSPORT_ERROR`) are not cached as completed
operations.

## 10. Windows status mapping

Windows maps HDP/connection outcomes to ABI and SCSI statuses in two stages:

1. `windows/service` `driver_bridge.rs` maps each HDP operation result to an
   `HDX_STATUS_*` value in the completion packet (`OUT_OF_RANGE`,
   `NOT_CONNECTED`, `UNSUPPORTED`, `IO_ERROR`, `TIMEOUT`, `BUSY`, `CANCELLED`,
   `INVALID_REQUEST`, `INTERNAL`, `BUFFER_TOO_SMALL`). Pure executor tests cover
   the mapping; live exchange with the driver was **unverified** at the time of
   writing. Later-pass 2026-12-30 (disposable VM, test-signed 0.3.1, test-only
   simulator): normal-path driver exchange was exercised through GPT/NTFS,
   flush, UNMAP, post-trim I/O, `chkdsk`, and concurrent-copy hash checks with
   bridge `failed_requests=0` (`TEST_RESULTS.md` sections 10.26-10.27);
   error-injection/hostile completion and Driver Verifier paths remain
   unverified.
2. `HyperDriveVmd` (`driver/virtual_disk/service.c`) maps `HDX_STATUS_*` to
   fixed-format SCSI sense data (see `DRIVER_DESIGN.md` section 6.1):
   `OUT_OF_RANGE` -> ILLEGAL REQUEST / `0x21`; `NOT_CONNECTED` -> NOT READY /
   `0x3A`; `UNSUPPORTED` -> ILLEGAL REQUEST / `0x20`; `IO_ERROR` -> MEDIUM ERROR /
   `0x11`; `TIMEOUT` -> ABORTED COMMAND / `0x08`; `BUSY`/`CANCELLED` -> ABORTED
   COMMAND / `0x00`; `INVALID_REQUEST` -> ILLEGAL REQUEST / `0x24`; `INTERNAL`
   and others -> HARDWARE ERROR / `0x44`.

The driver source also maps unsupported CDBs and invalid ranges/read-only
writes directly to CHECK CONDITION sense data. Exact NTSTATUS/SRB behavior has
not been observed as an exhaustive matrix on a real Windows storage stack;
treat the full mapping/error matrix as design-verified by code inspection and
unit tests only, never as a broad compatibility claim. Later-pass 2026-12-30:
normal GPT/NTFS disk I/O, flush, UNMAP, post-trim I/O, `chkdsk`, and
concurrent-copy hashes worked through test-signed 0.3.1 on a disposable VM
with the test-only simulator (`TEST_RESULTS.md` sections 10.26-10.27);
hostile/error-path exact NTSTATUS/SRB behavior remains unverified.

| HDP condition | User-mode ABI/connection result (implemented, tested in pure logic) |
| --- | --- |
| success | `HDX_STATUS_SUCCESS` / SRB success |
| INVALID_REQUEST, MALFORMED_PAYLOAD | `HDX_STATUS_INVALID_REQUEST` (ILLEGAL REQUEST / `0x24`) |
| INVALID_LBA, OUT_OF_RANGE | `HDX_STATUS_OUT_OF_RANGE` (ILLEGAL REQUEST / `0x21`) |
| READ_ONLY | rejected in the bridge/driver as `HDX_STATUS_UNSUPPORTED` (ILLEGAL REQUEST / `0x20`) |
| NOT_READY, disconnected session | `HDX_STATUS_NOT_CONNECTED` (NOT READY / `0x3A`) |
| BUSY | `HDX_STATUS_BUSY` (ABORTED COMMAND / `0x00`) |
| TIMEOUT | `HDX_STATUS_TIMEOUT` (ABORTED COMMAND / `0x08`) |
| TRANSPORT_ERROR, DISCONNECT | `HDX_STATUS_NOT_CONNECTED` or `HDX_STATUS_IO_ERROR` |
| INTEGRITY_ERROR | `HDX_STATUS_IO_ERROR` (MEDIUM ERROR / `0x11`; never silently repaired) |
| CANCELLED | `HDX_STATUS_CANCELLED` |
| IO_ERROR, INTERNAL, other | `HDX_STATUS_IO_ERROR` / `HDX_STATUS_INTERNAL` (HARDWARE ERROR / `0x44`) |

Unmapped errors become a generic media/device error, never success. The older
NTSTATUS draft is superseded by this ABI/SCSI mapping.

## 11. Conformance

A v1 implementation conforms to the wire layer if it:

1. Parses every checked-in vector byte-for-byte and re-encodes it identically.
2. Rejects all truncations, unknown versions/types/flags, nonzero reserved
   fields, header/payload CRC mismatches, oversized frames, and trailing bytes.
3. Applies all payload field limits and relationships in this document.
4. Never panics, reads out of bounds, or allocates based on an unvalidated
   length when processing hostile input.
5. Implements the session state machine and durability rules before claiming
   storage compatibility.

Rust reference tests: `cargo test --workspace`.
Kotlin/JVM vector conformance: `cd protocol/jvm-conformance && gradle -q run`.
Fuzz smoke targets: `FUZZ_SECONDS=5 ./scripts/fuzz.sh`.
Vector generation: `cargo run -p hdp --example gen_vectors`.

## 12. Test vectors

`protocol/test_vectors/hdp_v1_vectors.json` contains complete frame images for
handshake, capacity, read/write, flush, deallocate, error, cancel, close, reset,
recovery, and disconnect messages. Android and Windows implementations must use
the same vectors. The JSON records message type, request ID, session ID,
sequence, and full frame hex.

## 13. Not yet specified or implemented

- Independent review of the proposed AUTH transcript and pairing/TLS profile.
  The session engine implements both methods; Android transport and Windows
  connection wire the TLS-exporter method with pinned TLS 1.3 and paired-record
  storage, while pairing-key custody/HMAC remains unimplemented in the
  transport path.
- Cross-device validation, QR/scanner pairing, per-computer permissions, and
  discovery/selection/failover integration beyond the single pinned TCP path.
- Transport discovery wire format (mDNS/QR/manual); discovery is out of band to
  HDP frames.
- Bluetooth control framing (planned as a small HDP control profile).
- Multi-path simultaneous data transmission; v1 migration is sequential.
- At-rest encryption metadata and key rotation records.
- Journal/storage on-disk format: outside HDP; see `BLOCK_STORE_FORMAT.md`.
- Driver IOCTL ABI details (Phase 6/7).
