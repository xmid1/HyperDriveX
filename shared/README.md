# Shared crates

Shared, platform-neutral building blocks used by the Android and Windows
components. All four crates are implemented and covered by tests in the
workspace (367 Rust tests total on the Windows host as of 2026-12-20;
later-pass note 2026-12-21: **375 tests** after adding 2 `android/transport`
paired-client re-pairing routing tests and counting 6 pre-existing
`windows/service/src/main.rs` tests omitted from the earlier 367 total; the
shared crates still total 33 tests: 16 `secure-transport` + 2 `hdp-io` + 7
`control-api` + 8 `windows-abi`).

| Crate | Purpose | Tests |
| --- | --- | --- |
| `secure-transport/` (`hyperdrive-secure-transport`) | TLS 1.3 via Rustls/ring with `hdp/1` ALPN, mutual certificate pinning, device identity bundles (key-match validation on import, `Zeroizing` bundles), `HDX1:` one-time pairing offers and pairing server (private fields, `Zeroizing` tokens, redacted `Debug`, per-IP/global failure limits), TLS exporter material, pinned reconnect | 16 integration tests |
| `hdp-io/` (`hyperdrive-hdp-io`) | Bounded blocking HDP frame reader/writer with timeout-preserving incremental decode | 2 integration tests |
| `control-api/` (`hyperdrive-control-api`) | Loopback-token-authenticated, newline-delimited JSON control protocol shared by service and desktop app; client rejects non-loopback endpoints before connecting; redacted `Debug` (read-result `data` printed as `"<redacted>"`); bounded line sizes; requests use `{"id":<n>,"command":{...}}` with a nested internally tagged `ControlCommand`; `set_gaming_mode`, `set_iscsi` command, and `IscsiStatus`/`IscsiMetrics` status types (default-compatible serde) | 7 unit tests |
| `windows-abi/` (`hyperdrive-windows-abi`) | Versioned IOCTL envelope, driver request/completion headers (64 bytes), device config (112 bytes) and state (64 bytes), version info, IOCTL code `0x0004D038`, request validation with 64-bit range overflow checks on READ/WRITE/UNMAP, response framing | 8 unit tests |

The control protocol/client stay platform-neutral; server-side loopback-bind
validation, connection caps, and invalid-token rate limits are enforced by
`windows/service` (`ControlServerConfig`).

Protocol golden vectors live in `../protocol/test_vectors/`; the HDP wire
crate lives in `../protocol/hdp`.

The proposed HDP AUTH HMAC-SHA-256 profile and TLS pairing design have not been
independently reviewed. See [../docs/SECURITY_MODEL.md](../docs/SECURITY_MODEL.md).
