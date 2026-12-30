//! Local loopback control protocol shared by `hyperdrive-service` and
//! `hyperdrive-desktop`.
//!
//! The service listens on loopback TCP only. After connecting, a client sends
//! an [`AuthRequest`] JSON line carrying the 64-character hex control token.
//! The service replies with [`AuthResponse`]. Authenticated connections then
//! exchange [`ControlRequest`] / [`ControlResponse`] JSON lines.
//!
//! Messages are newline-delimited JSON bounded by [`MAX_CONTROL_LINE_BYTES`].
//! Secret-bearing fields (tokens, pairing offers, passwords, and block data)
//! are redacted from `Debug` output.

#![forbid(unsafe_code)]

use std::fmt;
use std::io::{self, BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Default loopback address used by the service control listener.
pub const DEFAULT_CONTROL_ADDR: &str = "127.0.0.1:47610";
/// Default loopback address used by the service iSCSI target listener.
pub const DEFAULT_ISCSI_BIND_ADDR: &str = "127.0.0.1:3260";
/// Default IQN exported by the service iSCSI target.
pub const DEFAULT_ISCSI_TARGET_NAME: &str = "iqn.2026-01.local.hyperdrive:disk0";
/// ETW real-time session name used by the service's FPS present monitor.
pub const DEFAULT_FPS_MONITOR_SESSION_NAME: &str = "HyperDriveXFpsMonitor";
/// Rolling aggregation window for FPS metrics, in milliseconds.
pub const DEFAULT_FPS_MONITOR_WINDOW_MS: u64 = 2000;
/// Maximum size of the initial authentication line.
pub const MAX_AUTH_LINE_BYTES: usize = 4096;
/// Maximum size of a control request or response line (block payloads are
/// base64-encoded, so 4 MiB of block data is about 5.6 MiB of JSON).
pub const MAX_CONTROL_LINE_BYTES: usize = 32 * 1024 * 1024;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const IO_TIMEOUT: Duration = Duration::from_secs(60);

/// Returns the default service data directory.
///
/// `HYPERDRIVEX_DATA_DIR` overrides the platform default so development
/// builds and tests never touch a real ProgramData installation.
#[must_use]
pub fn default_data_dir() -> PathBuf {
    if let Some(overridden) = std::env::var_os("HYPERDRIVEX_DATA_DIR") {
        if !overridden.is_empty() {
            return PathBuf::from(overridden);
        }
    }
    if cfg!(windows) {
        if let Some(program_data) = std::env::var_os("ProgramData") {
            if !program_data.is_empty() {
                return PathBuf::from(program_data).join("HyperDriveX");
            }
        }
    }
    std::env::temp_dir().join("hyperdrivex")
}

/// Returns the control token file path under `data_dir`.
#[must_use]
pub fn control_token_path(data_dir: &Path) -> PathBuf {
    data_dir.join("control.token")
}

/// A structured API error returned by the service.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiError {
    pub code: String,
    pub message: String,
}

impl ApiError {
    #[must_use]
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for ApiError {}

/// Initial authentication message sent by a control client.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AuthRequest {
    pub token: String,
}

impl fmt::Debug for AuthRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AuthRequest")
            .field("token", &"<redacted>")
            .finish()
    }
}

/// Service response to the initial authentication message.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AuthResponse {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// One authenticated control command.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum ControlCommand {
    Ping,
    Status,
    Logs {
        #[serde(default)]
        limit: Option<usize>,
    },
    Pair {
        offer: String,
        #[serde(default)]
        name: Option<String>,
    },
    ListPaired,
    ForgetPaired {
        server_id: String,
    },
    Connect {
        server_id: String,
    },
    Disconnect,
    RemoteRead {
        lba: u64,
        block_count: u32,
    },
    RemoteWrite {
        lba: u64,
        data: String,
        #[serde(default)]
        fua: bool,
    },
    RemoteFlush {
        #[serde(default)]
        transaction_id: Option<u64>,
    },
    RemoteUnmap {
        lba: u64,
        block_count: u32,
    },
    VaultCreate {
        capacity_bytes: u64,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        password: Option<String>,
        #[serde(default)]
        use_dpapi: bool,
        #[serde(default)]
        journal_bytes: Option<u64>,
        #[serde(default)]
        checkpoint_bytes: Option<u64>,
    },
    VaultUnlock {
        #[serde(default)]
        password: Option<String>,
    },
    VaultLock,
    VaultStatus,
    VaultRead {
        lba: u64,
        block_count: u32,
    },
    VaultWrite {
        lba: u64,
        data: String,
        #[serde(default)]
        durability: Option<String>,
        #[serde(default)]
        fua: bool,
    },
    VaultFlush,
    VaultTrim {
        lba: u64,
        block_count: u32,
    },
    /// Enables or disables Gaming Mode (latency-oriented driver bridge
    /// polling). Persisted in `config.json`.
    SetGamingMode {
        enabled: bool,
    },
    /// Enables or disables the loopback iSCSI target that exports the paired
    /// phone's HDP block device to Windows' built-in iSCSI Initiator.
    /// Persisted in `config.json` only when the listener starts/stops
    /// successfully.
    SetIscsi {
        enabled: bool,
    },
    /// Starts the service-side ETW FPS monitor (application Present-call
    /// cadence). The session runs only until `StopFpsMonitor`, service
    /// shutdown, or an explicit desktop stop; it is never auto-started.
    StartFpsMonitor,
    /// Stops the ETW FPS monitor if it is running and returns its final
    /// status snapshot. Idempotent when already stopped.
    StopFpsMonitor,
    /// Returns the current FPS monitor state, counters, and process metrics.
    FpsMonitorStatus,
}

impl fmt::Debug for ControlCommand {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Pair { name, .. } => formatter
                .debug_struct("Pair")
                .field("offer", &"<redacted>")
                .field("name", name)
                .finish(),
            Self::VaultCreate {
                capacity_bytes,
                name,
                use_dpapi,
                journal_bytes,
                checkpoint_bytes,
                ..
            } => formatter
                .debug_struct("VaultCreate")
                .field("capacity_bytes", capacity_bytes)
                .field("name", name)
                .field("password", &"<redacted>")
                .field("use_dpapi", use_dpapi)
                .field("journal_bytes", journal_bytes)
                .field("checkpoint_bytes", checkpoint_bytes)
                .finish(),
            Self::VaultUnlock { .. } => formatter
                .debug_struct("VaultUnlock")
                .field("password", &"<redacted>")
                .finish(),
            Self::RemoteWrite { lba, fua, .. } => formatter
                .debug_struct("RemoteWrite")
                .field("lba", lba)
                .field("data", &"<redacted>")
                .field("fua", fua)
                .finish(),
            Self::VaultWrite {
                lba,
                durability,
                fua,
                ..
            } => formatter
                .debug_struct("VaultWrite")
                .field("lba", lba)
                .field("data", &"<redacted>")
                .field("durability", durability)
                .field("fua", fua)
                .finish(),
            other => write!(formatter, "{other:?}"),
        }
    }
}

/// One authenticated request envelope.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ControlRequest {
    pub id: u64,
    pub command: ControlCommand,
}

/// One response envelope.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ControlResponse {
    pub id: u64,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ApiError>,
}

/// Summary of a paired HyperDrive phone/server.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairedServerSummary {
    pub server_id: String,
    pub name: String,
    pub endpoint: String,
    pub fingerprint: String,
    pub paired_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_connected_ms: Option<u64>,
}

/// Summary of the active remote HDP connection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionSummary {
    pub server_id: String,
    pub endpoint: String,
    pub session_id: u64,
    pub server_name: String,
    pub block_size: u32,
    pub total_blocks: u64,
    pub allocated_blocks: u64,
    pub max_request_blocks: u32,
    pub max_inflight: u32,
    pub read_only: bool,
    pub trim_allowed: bool,
    pub session_state: String,
}

/// Status of the encrypted local vault.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultStatus {
    pub exists: bool,
    pub unlocked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capacity_blocks: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capacity_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allocated_blocks: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mapped_blocks: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format_version: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_epoch: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_committed_sequence: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub journal_bytes_used: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vault_path: Option<String>,
}

/// Result of toggling Gaming Mode.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GamingModeResult {
    pub enabled: bool,
}

/// Result of toggling the loopback iSCSI target.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IscsiToggleResult {
    /// Whether the target is enabled after the toggle.
    pub enabled: bool,
}

/// Point-in-time counters for the running iSCSI target.
///
/// All values are zero while the listener is stopped. `reads`/`writes`
/// count completed SCSI READ/WRITE commands (including zero-block ones);
/// `bytes_read`/`bytes_written` count successfully transferred payload bytes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct IscsiMetrics {
    pub active_connections: usize,
    pub active_sessions: usize,
    pub normal_sessions: usize,
    pub discovery_sessions: usize,
    pub commands_total: u64,
    pub scsi_commands: u64,
    pub reads: u64,
    pub writes: u64,
    pub flushes: u64,
    pub unmaps: u64,
    pub bytes_read: u64,
    pub bytes_written: u64,
    pub logins: u64,
    pub logouts: u64,
    pub rejected_logins: u64,
    pub protocol_errors: u64,
    /// Most recent protocol/connection/login error recorded by the target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    /// Unix timestamp (milliseconds) when `last_error` was recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error_unix_ms: Option<u64>,
}

/// State of the optional loopback iSCSI target.
///
/// The target exports the paired phone's HDP block device over iSCSI so the
/// built-in Windows iSCSI Initiator can attach it as a normal SCSI disk
/// without any kernel driver or test-signing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct IscsiStatus {
    /// Whether the target is enabled (persisted `iscsi_enabled`).
    pub enabled: bool,
    /// Whether the loopback iSCSI listener is currently running.
    pub running: bool,
    /// Configured loopback listen address (`iscsi_bind_addr`).
    pub bind_addr: String,
    /// Actual bound listener address while running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listen_addr: Option<String>,
    /// Exported iSCSI target IQN.
    pub target_name: String,
    /// True when the service forces the exported disk read-only. The paired
    /// phone can additionally report its own read-only session.
    pub read_only: bool,
    /// Counters from the running target (default/zero while stopped).
    pub metrics: IscsiMetrics,
    /// Last start or bind failure, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl Default for IscsiStatus {
    fn default() -> Self {
        Self {
            enabled: false,
            running: false,
            bind_addr: DEFAULT_ISCSI_BIND_ADDR.to_owned(),
            listen_addr: None,
            target_name: DEFAULT_ISCSI_TARGET_NAME.to_owned(),
            read_only: false,
            metrics: IscsiMetrics::default(),
            error: None,
        }
    }
}

/// Live state of the optional Windows kernel driver bridge.
///
/// These values are diagnostic only: they reflect the last version query,
/// throttled device-state poll, or error observed by the bridge thread.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriverBridgeStatus {
    /// True while the service holds an open adapter handle and is polling it.
    pub active: bool,
    /// Driver package version reported by `HDX_CMD_GET_VERSION` (for example
    /// `0.3.0`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub driver_version: Option<String>,
    /// Driver control ABI version reported by `HDX_CMD_GET_VERSION`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub abi_version: Option<u32>,
    /// Maximum concurrent requests advertised by the driver.
    #[serde(default)]
    pub max_inflight: u32,
    /// Queue depth reported by `HDX_CMD_QUERY_DEVICE_STATE`.
    #[serde(default)]
    pub queue_depth: u32,
    /// Requests currently queued or delivered in the driver.
    #[serde(default)]
    pub in_flight: u32,
    /// Completed SCSI requests reported by the driver (successes and failures).
    #[serde(default)]
    pub completed_requests: u64,
    /// Failed SCSI requests reported by the driver.
    #[serde(default)]
    pub failed_requests: u64,
    /// Most recent open/IOCTL drift or protocol error, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    /// Unix timestamp (milliseconds) when `last_error` was recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error_unix_ms: Option<u64>,
}

/// Per-process present-cadence summary from the ETW FPS monitor.
///
/// `presented_fps` is the application's Present-call cadence over the rolling
/// window, not a scanout/GPU-measured display rate. Metrics that need at least
/// two presents in the window are `None` until enough samples exist.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProcessFpsSummary {
    /// Windows process id that called Present.
    pub pid: u32,
    /// Resolved executable base name, or `PID <pid>` when unavailable.
    pub name: String,
    /// Present-call cadence over the rolling window, in frames per second.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presented_fps: Option<f64>,
    /// Average interval between presents in the rolling window, in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_frame_time_ms: Option<f64>,
    /// 1% low FPS from the slowest 1% of present intervals in the window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub low_1pct_fps: Option<f64>,
    /// Number of present samples inside the rolling window.
    pub samples_in_window: u32,
    /// Cumulative present events counted for this process since monitor start.
    pub presents_total: u64,
    /// Age of the most recent counted present, in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_present_age_ms: Option<u64>,
}

/// Live status of the service-side ETW FPS monitor.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FpsMonitorStatus {
    /// True while the ETW real-time session and consumer thread are running.
    pub running: bool,
    /// True when this platform/service build supports the ETW monitor.
    pub supported: bool,
    /// ETW real-time session name owned by the service.
    pub session_name: String,
    /// Rolling aggregation window, in milliseconds.
    pub window_ms: u64,
    /// Total ETW events received from the monitored providers.
    pub events_seen: u64,
    /// Present events counted toward FPS metrics.
    pub presents_seen: u64,
    /// DXGI test presents (`DXGI_PRESENT_TEST`) ignored by the monitor.
    pub test_presents_ignored: u64,
    /// Events that matched a provider but had a truncated/invalid payload.
    pub malformed_events: u64,
    /// Processes currently tracked (including recently inactive ones).
    pub tracked_processes: u32,
    /// Processes with at least one present inside the rolling window.
    pub active_processes: u32,
    /// Unix timestamp (milliseconds) when the current/last session started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_unix_ms: Option<u64>,
    /// Last start/consumer failure, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    /// Per-process summaries, sorted by FPS descending (None last), then name/pid.
    pub processes: Vec<ProcessFpsSummary>,
}

impl Default for FpsMonitorStatus {
    fn default() -> Self {
        Self {
            running: false,
            supported: false,
            session_name: DEFAULT_FPS_MONITOR_SESSION_NAME.to_owned(),
            window_ms: DEFAULT_FPS_MONITOR_WINDOW_MS,
            events_seen: 0,
            presents_seen: 0,
            test_presents_ignored: 0,
            malformed_events: 0,
            tracked_processes: 0,
            active_processes: 0,
            started_unix_ms: None,
            last_error: None,
            processes: Vec::new(),
        }
    }
}

/// Top-level service status report.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusReport {
    pub service_version: String,
    pub abi_version: u32,
    pub data_dir: String,
    pub control_addr: String,
    pub identity_fingerprint: String,
    pub identity_device_id: String,
    pub paired_servers: Vec<PairedServerSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection: Option<ConnectionSummary>,
    pub vault: VaultStatus,
    pub driver_bridge_configured: bool,
    /// True while the driver bridge loop is actively polling an open adapter.
    #[serde(default)]
    pub driver_bridge_active: bool,
    /// Driver bridge diagnostics (defaults until the bridge reports state).
    #[serde(default)]
    pub driver_bridge: DriverBridgeStatus,
    /// Whether Gaming Mode is currently enabled and persisted.
    #[serde(default)]
    pub gaming_mode: bool,
    /// Loopback iSCSI target state and metrics.
    #[serde(default)]
    pub iscsi: IscsiStatus,
}

/// Result of a pairing attempt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairResult {
    pub server: PairedServerSummary,
}

/// Result of a successful connect.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectResult {
    pub connection: ConnectionSummary,
}

/// Result of a disconnect request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisconnectResult {
    pub was_connected: bool,
}

/// Result of a remote HDP read.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteReadResult {
    pub lba: u64,
    pub block_count: u32,
    /// Base64-encoded block data.
    pub data: String,
    pub byte_len: usize,
}

impl fmt::Debug for RemoteReadResult {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteReadResult")
            .field("lba", &self.lba)
            .field("block_count", &self.block_count)
            .field("data", &"<redacted>")
            .field("byte_len", &self.byte_len)
            .finish()
    }
}

/// Result of a remote HDP write.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteWriteResult {
    pub lba: u64,
    pub block_count: u32,
    pub fua: bool,
}

/// Result of a remote flush.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteFlushResult {
    pub committed_sequence: u64,
}

/// Result of a remote unmap.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteUnmapResult {
    pub lba: u64,
    pub block_count: u32,
    pub unmapped_blocks: u64,
}

/// Result of an encrypted-vault read.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultReadResult {
    pub lba: u64,
    pub block_count: u32,
    /// Base64-encoded plaintext block data.
    pub data: String,
    pub byte_len: usize,
}

impl fmt::Debug for VaultReadResult {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("VaultReadResult")
            .field("lba", &self.lba)
            .field("block_count", &self.block_count)
            .field("data", &"<redacted>")
            .field("byte_len", &self.byte_len)
            .finish()
    }
}

/// Result of an encrypted-vault write.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultWriteResult {
    pub lba: u64,
    pub block_count: u32,
    pub transaction_id: u64,
    pub durability: String,
    pub flushed_sequence: Option<u64>,
}

/// Result of an encrypted-vault flush.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultFlushResult {
    pub committed_sequence: u64,
    pub generation: u64,
}

/// Result of an encrypted-vault trim.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultTrimResult {
    pub lba: u64,
    pub block_count: u32,
    pub transaction_id: u64,
}

/// One service log entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogEntry {
    pub seq: u64,
    pub timestamp_ms: u64,
    pub level: String,
    pub message: String,
}

/// Result of `Ping`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PingResult {
    pub service: String,
    pub version: String,
}

/// Framing errors for newline-delimited JSON messages.
#[derive(Debug)]
pub enum FramingError {
    Io(io::Error),
    Json(serde_json::Error),
    LineTooLarge(usize),
    ConnectionClosed,
}

impl fmt::Display for FramingError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "control I/O error: {error}"),
            Self::Json(error) => write!(formatter, "control JSON error: {error}"),
            Self::LineTooLarge(limit) => {
                write!(formatter, "control message exceeds {limit} bytes")
            }
            Self::ConnectionClosed => formatter.write_str("control connection closed"),
        }
    }
}

impl std::error::Error for FramingError {}

impl From<io::Error> for FramingError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for FramingError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

/// Serializes `value` as a single JSON line and flushes `writer`.
pub fn write_json_line<W: Write, T: Serialize>(
    writer: &mut W,
    value: &T,
) -> Result<(), FramingError> {
    let mut bytes = serde_json::to_vec(value)?;
    bytes.push(b'\n');
    writer.write_all(&bytes)?;
    writer.flush()?;
    Ok(())
}

/// Reads one bounded newline-terminated message and returns its bytes without
/// the trailing newline. An empty line is treated as a protocol message and
/// will fail JSON parsing at the caller.
pub fn read_json_line<R: BufRead>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Vec<u8>, FramingError> {
    let mut buffer = Vec::new();
    let read = {
        let mut limited = std::io::Read::take(&mut *reader, (max_bytes as u64).saturating_add(1));
        limited.read_until(b'\n', &mut buffer)?
    };
    if read == 0 {
        return Err(FramingError::ConnectionClosed);
    }
    if buffer.len() > max_bytes || !buffer.ends_with(b"\n") {
        return Err(FramingError::LineTooLarge(max_bytes));
    }
    while matches!(buffer.last(), Some(b'\n' | b'\r')) {
        buffer.pop();
    }
    Ok(buffer)
}

/// Parses a bounded JSON line into `T`.
pub fn read_json_message<R: BufRead, T: DeserializeOwned>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<T, FramingError> {
    let bytes = read_json_line(reader, max_bytes)?;
    Ok(serde_json::from_slice(&bytes)?)
}

/// Client-side errors for the local control API.
#[derive(Debug)]
pub enum ControlClientError {
    Io(io::Error),
    Json(serde_json::Error),
    Framing(FramingError),
    InvalidAddress(String),
    Unauthorized(String),
    Remote(ApiError),
    Protocol(String),
}

impl fmt::Display for ControlClientError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "control connection error: {error}"),
            Self::Json(error) => write!(formatter, "control JSON error: {error}"),
            Self::Framing(error) => write!(formatter, "control framing error: {error}"),
            Self::InvalidAddress(address) => {
                write!(formatter, "invalid control address {address}")
            }
            Self::Unauthorized(reason) => {
                write!(formatter, "control authentication failed: {reason}")
            }
            Self::Remote(error) => write!(formatter, "service error: {error}"),
            Self::Protocol(reason) => write!(formatter, "control protocol error: {reason}"),
        }
    }
}

impl std::error::Error for ControlClientError {}

impl From<io::Error> for ControlClientError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for ControlClientError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

impl From<FramingError> for ControlClientError {
    fn from(error: FramingError) -> Self {
        match error {
            FramingError::Io(io) => Self::Io(io),
            FramingError::Json(json) => Self::Json(json),
            other => Self::Framing(other),
        }
    }
}

/// Blocking loopback control client used by the desktop app and diagnostics.
pub struct ControlClient {
    reader: BufReader<TcpStream>,
    next_id: u64,
}

impl fmt::Debug for ControlClient {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ControlClient")
            .field("next_id", &self.next_id)
            .finish_non_exhaustive()
    }
}

impl ControlClient {
    /// Connects to `addr` and performs the control-token handshake.
    pub fn connect(addr: &str, token: &str) -> Result<Self, ControlClientError> {
        let stream = connect_loopback(addr)?;
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(IO_TIMEOUT))?;
        stream.set_write_timeout(Some(IO_TIMEOUT))?;
        let mut reader = BufReader::new(stream);
        let request = AuthRequest {
            token: token.trim().to_owned(),
        };
        write_json_line(reader.get_mut(), &request)?;
        let response: AuthResponse = read_json_message(&mut reader, MAX_AUTH_LINE_BYTES)?;
        if !response.ok {
            return Err(ControlClientError::Unauthorized(
                response
                    .error
                    .unwrap_or_else(|| "service rejected token".to_owned()),
            ));
        }
        Ok(Self { reader, next_id: 1 })
    }

    /// Sends one command and returns the raw JSON result.
    pub fn call_value(&mut self, command: ControlCommand) -> Result<Value, ControlClientError> {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let request = ControlRequest { id, command };
        write_json_line(self.reader.get_mut(), &request)?;
        let response: ControlResponse =
            read_json_message(&mut self.reader, MAX_CONTROL_LINE_BYTES)?;
        if response.id != id {
            return Err(ControlClientError::Protocol(format!(
                "response id {} does not match request id {id}",
                response.id
            )));
        }
        if !response.ok {
            return Err(ControlClientError::Remote(response.error.unwrap_or_else(
                || ApiError::new("unknown", "service returned an error"),
            )));
        }
        response.result.ok_or_else(|| {
            ControlClientError::Protocol("successful response had no result".to_owned())
        })
    }

    /// Sends one command and deserializes its typed result.
    pub fn call<T: DeserializeOwned>(
        &mut self,
        command: ControlCommand,
    ) -> Result<T, ControlClientError> {
        let value = self.call_value(command)?;
        serde_json::from_value(value).map_err(ControlClientError::Json)
    }

    /// Convenience helper for `Ping`.
    pub fn ping(&mut self) -> Result<PingResult, ControlClientError> {
        self.call(ControlCommand::Ping)
    }

    /// Convenience helper for `Status`.
    pub fn status(&mut self) -> Result<StatusReport, ControlClientError> {
        self.call(ControlCommand::Status)
    }
}

fn connect_loopback(addr: &str) -> Result<TcpStream, ControlClientError> {
    // Resolve the endpoint and keep only loopback addresses. A non-loopback
    // endpoint must never be contacted with the control token even if the
    // caller supplied a hostname that also resolves to a remote address.
    let addresses: Vec<SocketAddr> = addr
        .to_socket_addrs()
        .map_err(|_| ControlClientError::InvalidAddress(addr.to_owned()))?
        .filter(|candidate| candidate.ip().is_loopback())
        .collect();
    if addresses.is_empty() {
        return Err(ControlClientError::InvalidAddress(addr.to_owned()));
    }
    let mut last_error = None;
    for address in addresses {
        match TcpStream::connect_timeout(&address, CONNECT_TIMEOUT) {
            Ok(stream) => return Ok(stream),
            Err(error) => last_error = Some(error),
        }
    }
    Err(ControlClientError::Io(last_error.unwrap_or_else(|| {
        io::Error::new(io::ErrorKind::NotFound, "no address for control endpoint")
    })))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn command_debug_redacts_secrets() {
        let command = ControlCommand::Pair {
            offer: "HDX1:secret-offer-token".to_owned(),
            name: Some("Phone".to_owned()),
        };
        let text = format!("{command:?}");
        assert!(!text.contains("secret-offer-token"));
        assert!(text.contains("Phone"));

        let unlock = ControlCommand::VaultUnlock {
            password: Some("hunter2".to_owned()),
        };
        let text = format!("{unlock:?}");
        assert!(!text.contains("hunter2"));

        let auth = AuthRequest {
            token: "deadbeef".to_owned(),
        };
        let text = format!("{auth:?}");
        assert!(!text.contains("deadbeef"));
    }

    #[test]
    fn json_line_roundtrip_and_size_limit() {
        let mut buffer = Vec::new();
        let command = ControlCommand::RemoteRead {
            lba: 7,
            block_count: 2,
        };
        write_json_line(&mut buffer, &command).unwrap();
        let mut reader = BufReader::new(buffer.as_slice());
        let decoded: ControlCommand = read_json_message(&mut reader, MAX_AUTH_LINE_BYTES).unwrap();
        assert_eq!(decoded, command);

        let oversized = format!("{}\n", "a".repeat(MAX_AUTH_LINE_BYTES + 10));
        let mut reader = BufReader::new(oversized.as_bytes());
        assert!(matches!(
            read_json_line(&mut reader, MAX_AUTH_LINE_BYTES),
            Err(FramingError::LineTooLarge(_))
        ));
        let mut empty = BufReader::new(&b""[..]);
        assert!(matches!(
            read_json_line(&mut empty, MAX_AUTH_LINE_BYTES),
            Err(FramingError::ConnectionClosed)
        ));
    }

    #[test]
    fn connect_rejects_non_loopback_endpoints_before_dialing() {
        for address in ["192.0.2.10:47610", "[2001:db8::1]:47610", "8.8.8.8:53"] {
            let error = ControlClient::connect(address, "00").unwrap_err();
            assert!(
                matches!(error, ControlClientError::InvalidAddress(_)),
                "expected InvalidAddress for {address}, got {error:?}"
            );
        }
    }

    #[test]
    fn default_paths_are_consistent() {
        let dir = default_data_dir();
        assert!(dir.ends_with("HyperDriveX") || dir.ends_with("hyperdrivex"));
        assert_eq!(control_token_path(&dir), dir.join("control.token"));
    }

    #[test]
    fn gaming_mode_command_and_driver_status_wire_format() {
        let command = ControlCommand::SetGamingMode { enabled: true };
        let line = serde_json::to_string(&command).unwrap();
        assert_eq!(line, r#"{"command":"set_gaming_mode","enabled":true}"#);
        assert_eq!(
            serde_json::from_str::<ControlCommand>(&line).unwrap(),
            command
        );
        let result = GamingModeResult { enabled: true };
        assert_eq!(
            serde_json::from_str::<GamingModeResult>(&serde_json::to_string(&result).unwrap())
                .unwrap(),
            result
        );

        let status = DriverBridgeStatus {
            active: true,
            driver_version: Some("0.3.0".to_owned()),
            abi_version: Some(1),
            max_inflight: 64,
            queue_depth: 64,
            in_flight: 3,
            completed_requests: 10,
            failed_requests: 1,
            last_error: Some("open failed".to_owned()),
            last_error_unix_ms: Some(1_700_000_000_000),
        };
        let report = StatusReport {
            driver_bridge_configured: true,
            driver_bridge_active: true,
            driver_bridge: status.clone(),
            gaming_mode: true,
            ..StatusReport::default()
        };
        let roundtrip: StatusReport =
            serde_json::from_str(&serde_json::to_string(&report).unwrap()).unwrap();
        assert_eq!(roundtrip, report);

        // Older status payloads without the new fields still decode.
        let legacy = r#"{
            "service_version": "0.1.0",
            "abi_version": 1,
            "data_dir": "C:\\ProgramData\\HyperDriveX",
            "control_addr": "127.0.0.1:47610",
            "identity_fingerprint": "aa",
            "identity_device_id": "bb",
            "paired_servers": [],
            "vault": {"exists": false, "unlocked": false},
            "driver_bridge_configured": true
        }"#;
        let decoded: StatusReport = serde_json::from_str(legacy).unwrap();
        assert!(decoded.driver_bridge_configured);
        assert!(!decoded.driver_bridge_active);
        assert_eq!(decoded.driver_bridge, DriverBridgeStatus::default());
        assert!(!decoded.gaming_mode);
        assert_eq!(decoded.iscsi, IscsiStatus::default());
        assert!(!decoded.iscsi.enabled);
        assert!(!decoded.iscsi.running);
        assert_eq!(decoded.iscsi.bind_addr, DEFAULT_ISCSI_BIND_ADDR);
        assert_eq!(decoded.iscsi.target_name, DEFAULT_ISCSI_TARGET_NAME);
    }

    #[test]
    fn iscsi_command_and_status_wire_format() {
        let status_request = ControlRequest {
            id: 1,
            command: ControlCommand::Status,
        };
        let request_line = serde_json::to_string(&status_request).unwrap();
        assert_eq!(request_line, r#"{"id":1,"command":{"command":"status"}}"#);
        assert_eq!(
            serde_json::from_str::<ControlRequest>(&request_line).unwrap(),
            status_request
        );
        // The command tag is nested inside the envelope; a flat "command"
        // string does not decode as a ControlRequest.
        assert!(serde_json::from_str::<ControlRequest>(r#"{"id":1,"command":"status"}"#).is_err());

        let iscsi_request = ControlRequest {
            id: 2,
            command: ControlCommand::SetIscsi { enabled: true },
        };
        let request_line = serde_json::to_string(&iscsi_request).unwrap();
        assert_eq!(
            request_line,
            r#"{"id":2,"command":{"command":"set_iscsi","enabled":true}}"#
        );
        assert_eq!(
            serde_json::from_str::<ControlRequest>(&request_line).unwrap(),
            iscsi_request
        );

        let command = ControlCommand::SetIscsi { enabled: true };
        let line = serde_json::to_string(&command).unwrap();
        assert_eq!(line, r#"{"command":"set_iscsi","enabled":true}"#);
        assert_eq!(
            serde_json::from_str::<ControlCommand>(&line).unwrap(),
            command
        );
        assert_eq!(
            serde_json::to_string(&ControlCommand::SetIscsi { enabled: false }).unwrap(),
            r#"{"command":"set_iscsi","enabled":false}"#
        );
        let result = IscsiToggleResult { enabled: true };
        assert_eq!(
            serde_json::from_str::<IscsiToggleResult>(&serde_json::to_string(&result).unwrap())
                .unwrap(),
            result
        );

        let status = IscsiStatus {
            enabled: true,
            running: true,
            bind_addr: "127.0.0.1:3260".to_owned(),
            listen_addr: Some("127.0.0.1:3260".to_owned()),
            target_name: DEFAULT_ISCSI_TARGET_NAME.to_owned(),
            read_only: true,
            metrics: IscsiMetrics {
                active_connections: 1,
                active_sessions: 1,
                normal_sessions: 1,
                discovery_sessions: 0,
                commands_total: 9,
                scsi_commands: 7,
                reads: 2,
                writes: 3,
                flushes: 1,
                unmaps: 1,
                bytes_read: 8192,
                bytes_written: 12288,
                logins: 1,
                logouts: 0,
                rejected_logins: 0,
                protocol_errors: 0,
                last_error: None,
                last_error_unix_ms: None,
            },
            error: None,
        };
        let report = StatusReport {
            iscsi: status.clone(),
            ..StatusReport::default()
        };
        let wire = serde_json::to_string(&report).unwrap();
        let roundtrip: StatusReport = serde_json::from_str(&wire).unwrap();
        assert_eq!(roundtrip, report);
        assert_eq!(roundtrip.iscsi, status);

        // Older status payloads without the iscsi field decode to defaults
        // that still advertise the standard loopback target setup.
        let legacy = r#"{
            "service_version": "0.1.0",
            "abi_version": 1,
            "data_dir": "C:\\ProgramData\\HyperDriveX",
            "control_addr": "127.0.0.1:47610",
            "identity_fingerprint": "aa",
            "identity_device_id": "bb",
            "paired_servers": [],
            "vault": {"exists": false, "unlocked": false},
            "driver_bridge_configured": false
        }"#;
        let decoded: StatusReport = serde_json::from_str(legacy).unwrap();
        assert_eq!(decoded.iscsi, IscsiStatus::default());
        // IscsiMetrics tolerates partial objects from newer/older peers.
        let partial: IscsiMetrics = serde_json::from_str(r#"{"reads":3}"#).unwrap();
        assert_eq!(partial.reads, 3);
        assert_eq!(partial.writes, 0);
        assert_eq!(partial.last_error, None);
    }

    #[test]
    fn fps_monitor_command_and_status_wire_format() {
        for (command, expected) in [
            (
                ControlCommand::StartFpsMonitor,
                r#"{"command":"start_fps_monitor"}"#,
            ),
            (
                ControlCommand::StopFpsMonitor,
                r#"{"command":"stop_fps_monitor"}"#,
            ),
            (
                ControlCommand::FpsMonitorStatus,
                r#"{"command":"fps_monitor_status"}"#,
            ),
        ] {
            let line = serde_json::to_string(&command).unwrap();
            assert_eq!(line, expected);
            assert_eq!(
                serde_json::from_str::<ControlCommand>(&line).unwrap(),
                command
            );
        }
        let request = ControlRequest {
            id: 9,
            command: ControlCommand::StartFpsMonitor,
        };
        let request_line = serde_json::to_string(&request).unwrap();
        assert_eq!(
            request_line,
            r#"{"id":9,"command":{"command":"start_fps_monitor"}}"#
        );
        assert_eq!(
            serde_json::from_str::<ControlRequest>(&request_line).unwrap(),
            request
        );
        assert!(serde_json::from_str::<ControlRequest>(
            r#"{"id":9,"command":"start_fps_monitor"}"#
        )
        .is_err());

        let status = FpsMonitorStatus {
            running: true,
            supported: true,
            session_name: DEFAULT_FPS_MONITOR_SESSION_NAME.to_owned(),
            window_ms: DEFAULT_FPS_MONITOR_WINDOW_MS,
            events_seen: 1200,
            presents_seen: 1180,
            test_presents_ignored: 12,
            malformed_events: 8,
            tracked_processes: 1,
            active_processes: 1,
            started_unix_ms: Some(1_700_000_000_000),
            last_error: None,
            processes: vec![ProcessFpsSummary {
                pid: 4242,
                name: "game.exe".to_owned(),
                presented_fps: Some(59.9),
                avg_frame_time_ms: Some(16.69),
                low_1pct_fps: Some(54.2),
                samples_in_window: 120,
                presents_total: 5000,
                last_present_age_ms: Some(4),
            }],
        };
        let wire = serde_json::to_string(&status).unwrap();
        let roundtrip: FpsMonitorStatus = serde_json::from_str(&wire).unwrap();
        assert_eq!(roundtrip, status);

        // Sparse/older payloads decode with honest defaults.
        let sparse: FpsMonitorStatus = serde_json::from_str(r#"{"running":true}"#).unwrap();
        assert!(sparse.running);
        assert!(!sparse.supported);
        assert_eq!(
            sparse.session_name,
            DEFAULT_FPS_MONITOR_SESSION_NAME.to_owned()
        );
        assert_eq!(sparse.window_ms, DEFAULT_FPS_MONITOR_WINDOW_MS);
        assert_eq!(sparse.processes, Vec::new());
        let default = FpsMonitorStatus::default();
        assert!(!default.running);
        assert!(!default.supported);
        assert_eq!(default.started_unix_ms, None);

        let partial_process: ProcessFpsSummary =
            serde_json::from_str(r#"{"pid":7,"name":"app.exe"}"#).unwrap();
        assert_eq!(partial_process.pid, 7);
        assert_eq!(partial_process.presented_fps, None);
        assert_eq!(partial_process.samples_in_window, 0);
    }

    #[test]
    fn read_result_debug_output_redacts_data() {
        let remote = RemoteReadResult {
            lba: 7,
            block_count: 2,
            data: "c2VjcmV0LXBsYWludGV4dA==".to_owned(),
            byte_len: 21,
        };
        let debug = format!("{remote:?}");
        assert!(debug.contains("RemoteReadResult"));
        assert!(debug.contains("data: \"<redacted>\""));
        assert!(!debug.contains("c2VjcmV0"));
        assert!(debug.contains("lba: 7"));

        let vault = VaultReadResult {
            lba: 9,
            block_count: 1,
            data: "YW5vdGhlci1zZWNyZXQ=".to_owned(),
            byte_len: 14,
        };
        let debug = format!("{vault:?}");
        assert!(debug.contains("VaultReadResult"));
        assert!(debug.contains("data: \"<redacted>\""));
        assert!(!debug.contains("YW5vdGhlci1zZWNyZXQ"));
        assert!(debug.contains("lba: 9"));
    }
}
