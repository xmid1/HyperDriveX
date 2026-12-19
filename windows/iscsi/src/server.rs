//! Multi-connection iSCSI target server (RFC 7143 Full Feature Phase).
//!
//! Each TCP connection runs the Login Phase and then enters the Full Feature
//! Phase on its own thread. SCSI commands execute sequentially per connection
//! against a shared [`BlockBackend`]; commands that arrive while a write is
//! waiting for R2T data are deferred (raw) and replayed in order once the
//! active write completes or is aborted.

use std::collections::VecDeque;
use std::fmt;
use std::io::{self, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::login::{
    LoginState, SessionParams, SessionType, CMD_WINDOW, TARGET_MRDSL, TARGET_PORTAL_GROUP_TAG,
};
use crate::pdu::*;
use crate::scsi::{BlockBackend, CommandPlan, DataOutPlan, ScsiCompletion, ScsiDevice};
use crate::text::{encode_owned_pairs, parse_text_pairs, TextPair};

/// Maximum bytes of deferred SCSI Command PDUs (BHS plus immediate data).
const MAX_DEFERRED_BYTES: usize = 16 * 1024 * 1024;
/// Maximum accumulated Text Request payload (64 KiB).
const MAX_TEXT_PAYLOAD: usize = 64 * 1024;
/// Read polling interval so shutdown is noticed promptly.
const READ_POLL_INTERVAL: Duration = Duration::from_millis(100);
/// Accept polling interval so shutdown is noticed promptly.
const ACCEPT_POLL_INTERVAL: Duration = Duration::from_millis(25);
/// Socket write timeout for slow peers.
const WRITE_TIMEOUT: Duration = Duration::from_secs(30);

const SCSI_READ_6: u8 = 0x08;
const SCSI_WRITE_6: u8 = 0x0A;
const SCSI_READ_10: u8 = 0x28;
const SCSI_WRITE_10: u8 = 0x2A;
const SCSI_SYNC_CACHE_10: u8 = 0x35;
const SCSI_WRITE_SAME_10: u8 = 0x41;
const SCSI_UNMAP: u8 = 0x42;
const SCSI_READ_16: u8 = 0x88;
const SCSI_WRITE_16: u8 = 0x8A;
const SCSI_SYNC_CACHE_16: u8 = 0x91;
const SCSI_WRITE_SAME_16: u8 = 0x93;

/// Configuration for an [`IscsiServer`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerConfig {
    /// Loopback TCP address to listen on (port 0 selects an ephemeral port).
    pub bind_addr: SocketAddr,
    /// IQN of the single exported target.
    pub target_name: String,
    /// Maximum number of simultaneous TCP connections.
    pub max_connections: usize,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            bind_addr: SocketAddr::from(([127, 0, 0, 1], 3260)),
            target_name: "iqn.2026-01.local.hyperdrive:disk0".to_owned(),
            max_connections: 32,
        }
    }
}

impl ServerConfig {
    /// Sets the listen address.
    #[must_use]
    pub fn with_bind_addr(mut self, bind_addr: SocketAddr) -> Self {
        self.bind_addr = bind_addr;
        self
    }

    /// Sets the maximum number of simultaneous connections.
    #[must_use]
    pub fn with_max_connections(mut self, max_connections: usize) -> Self {
        self.max_connections = max_connections;
        self
    }

    fn validate(&self) -> Result<(), ServerError> {
        if !self.bind_addr.ip().is_loopback() {
            return Err(ServerError::InvalidConfig(format!(
                "bind address {} is not a loopback address",
                self.bind_addr
            )));
        }
        if self.max_connections == 0 {
            return Err(ServerError::InvalidConfig(
                "max_connections must be at least 1".to_owned(),
            ));
        }
        let valid_name = (5..=223).contains(&self.target_name.len())
            && self.target_name.starts_with("iqn.")
            && self.target_name.bytes().all(|byte| byte.is_ascii_graphic());
        if !valid_name {
            return Err(ServerError::InvalidConfig(format!(
                "target name {:?} must be an ASCII IQN of 5..=223 characters starting with \"iqn.\"",
                self.target_name
            )));
        }
        Ok(())
    }
}

/// Errors returned when starting an [`IscsiServer`].
#[derive(Debug)]
pub enum ServerError {
    /// The supplied configuration is invalid.
    InvalidConfig(String),
    /// Binding the listen socket failed.
    Bind {
        /// Address that could not be bound.
        addr: SocketAddr,
        /// Underlying socket error.
        source: io::Error,
    },
    /// Another socket setup step failed.
    Io(io::Error),
}

impl fmt::Display for ServerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig(message) => {
                write!(formatter, "invalid iSCSI configuration: {message}")
            }
            Self::Bind { addr, source } => {
                write!(
                    formatter,
                    "failed to bind iSCSI listener on {addr}: {source}"
                )
            }
            Self::Io(error) => write!(formatter, "iSCSI server I/O error: {error}"),
        }
    }
}

impl std::error::Error for ServerError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InvalidConfig(_) => None,
            Self::Bind { source, .. } => Some(source),
            Self::Io(error) => Some(error),
        }
    }
}

impl From<io::Error> for ServerError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Point-in-time copy of server metrics.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MetricsSnapshot {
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
    pub last_error: Option<String>,
    pub last_error_unix_ms: Option<u64>,
}

#[derive(Debug, Default)]
struct MetricsInner {
    active_connections: usize,
    active_sessions: usize,
    normal_sessions: usize,
    discovery_sessions: usize,
    commands_total: u64,
    scsi_commands: u64,
    reads: u64,
    writes: u64,
    flushes: u64,
    unmaps: u64,
    bytes_read: u64,
    bytes_written: u64,
    logins: u64,
    logouts: u64,
    rejected_logins: u64,
    protocol_errors: u64,
    last_error: Option<String>,
    last_error_unix_ms: Option<u64>,
}

impl MetricsInner {
    fn snapshot(&self) -> MetricsSnapshot {
        MetricsSnapshot {
            active_connections: self.active_connections,
            active_sessions: self.active_sessions,
            normal_sessions: self.normal_sessions,
            discovery_sessions: self.discovery_sessions,
            commands_total: self.commands_total,
            scsi_commands: self.scsi_commands,
            reads: self.reads,
            writes: self.writes,
            flushes: self.flushes,
            unmaps: self.unmaps,
            bytes_read: self.bytes_read,
            bytes_written: self.bytes_written,
            logins: self.logins,
            logouts: self.logouts,
            rejected_logins: self.rejected_logins,
            protocol_errors: self.protocol_errors,
            last_error: self.last_error.clone(),
            last_error_unix_ms: self.last_error_unix_ms,
        }
    }

    fn set_error(&mut self, message: String) {
        self.last_error = Some(message);
        self.last_error_unix_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX));
    }
}

#[derive(Debug, Default)]
struct Metrics {
    inner: Mutex<MetricsInner>,
}

impl Metrics {
    fn lock(&self) -> MutexGuard<'_, MetricsInner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn snapshot(&self) -> MetricsSnapshot {
        self.lock().snapshot()
    }

    fn begin_connection(&self) {
        let mut inner = self.lock();
        inner.active_connections = inner.active_connections.saturating_add(1);
    }

    fn end_connection(&self) {
        let mut inner = self.lock();
        inner.active_connections = inner.active_connections.saturating_sub(1);
    }

    fn note_login(&self, discovery: bool) {
        let mut inner = self.lock();
        inner.logins = inner.logins.saturating_add(1);
        inner.active_sessions = inner.active_sessions.saturating_add(1);
        if discovery {
            inner.discovery_sessions = inner.discovery_sessions.saturating_add(1);
        } else {
            inner.normal_sessions = inner.normal_sessions.saturating_add(1);
        }
    }

    fn note_session_end(&self, discovery: bool) {
        let mut inner = self.lock();
        inner.active_sessions = inner.active_sessions.saturating_sub(1);
        if discovery {
            inner.discovery_sessions = inner.discovery_sessions.saturating_sub(1);
        } else {
            inner.normal_sessions = inner.normal_sessions.saturating_sub(1);
        }
    }

    fn note_logout(&self, discovery: bool) {
        {
            let mut inner = self.lock();
            inner.logouts = inner.logouts.saturating_add(1);
        }
        self.note_session_end(discovery);
    }

    fn note_login_rejected(&self, message: String) {
        let mut inner = self.lock();
        inner.rejected_logins = inner.rejected_logins.saturating_add(1);
        inner.set_error(message);
    }

    fn note_command(&self) {
        let mut inner = self.lock();
        inner.commands_total = inner.commands_total.saturating_add(1);
    }

    fn note_scsi_command(&self) {
        let mut inner = self.lock();
        inner.scsi_commands = inner.scsi_commands.saturating_add(1);
    }

    fn record_protocol_error(&self, message: String) {
        let mut inner = self.lock();
        inner.protocol_errors = inner.protocol_errors.saturating_add(1);
        inner.set_error(message);
    }

    fn record_error(&self, message: String) {
        let mut inner = self.lock();
        inner.set_error(message);
    }

    fn record_completion_metrics(&self, opcode: u8, transferred: u32, completion: &ScsiCompletion) {
        let mut inner = self.lock();
        match opcode {
            SCSI_READ_6 | SCSI_READ_10 | SCSI_READ_16 => {
                inner.reads = inner.reads.saturating_add(1);
                if completion.is_good() {
                    inner.bytes_read = inner
                        .bytes_read
                        .saturating_add(completion.data_in.len() as u64);
                }
            }
            SCSI_WRITE_6 | SCSI_WRITE_10 | SCSI_WRITE_16 | SCSI_WRITE_SAME_10
            | SCSI_WRITE_SAME_16 => {
                inner.writes = inner.writes.saturating_add(1);
                if completion.is_good() {
                    inner.bytes_written =
                        inner.bytes_written.saturating_add(u64::from(transferred));
                }
            }
            SCSI_SYNC_CACHE_10 | SCSI_SYNC_CACHE_16 => {
                inner.flushes = inner.flushes.saturating_add(1);
            }
            SCSI_UNMAP if completion.is_good() => {
                inner.unmaps = inner.unmaps.saturating_add(1);
            }
            _ => {}
        }
    }
}

/// Running iSCSI target server.
pub struct IscsiServer {
    local_addr: SocketAddr,
    stop: Arc<AtomicBool>,
    metrics: Arc<Metrics>,
    accept_handle: Mutex<Option<JoinHandle<()>>>,
    connections: Arc<Mutex<Vec<JoinHandle<()>>>>,
}

impl fmt::Debug for IscsiServer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("IscsiServer")
            .field("local_addr", &self.local_addr)
            .field("metrics", &self.metrics.snapshot())
            .finish_non_exhaustive()
    }
}

impl IscsiServer {
    /// Binds the listener and starts the accept thread.
    pub fn start(
        config: ServerConfig,
        backend: Arc<dyn BlockBackend>,
    ) -> Result<Self, ServerError> {
        config.validate()?;
        let listener = TcpListener::bind(config.bind_addr).map_err(|source| ServerError::Bind {
            addr: config.bind_addr,
            source,
        })?;
        listener.set_nonblocking(true)?;
        let local_addr = listener.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let metrics = Arc::new(Metrics::default());
        let connections: Arc<Mutex<Vec<JoinHandle<()>>>> = Arc::new(Mutex::new(Vec::new()));

        let accept_stop = Arc::clone(&stop);
        let accept_metrics = Arc::clone(&metrics);
        let accept_connections = Arc::clone(&connections);
        let accept_handle = thread::Builder::new()
            .name("hd-iscsi-accept".to_owned())
            .spawn(move || {
                accept_loop(
                    listener,
                    config,
                    local_addr,
                    backend,
                    accept_metrics,
                    accept_stop,
                    accept_connections,
                );
            })?;

        Ok(Self {
            local_addr,
            stop,
            metrics,
            accept_handle: Mutex::new(Some(accept_handle)),
            connections,
        })
    }

    /// Returns the actual bound listen address.
    #[must_use]
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// Returns a point-in-time copy of the server metrics.
    #[must_use]
    pub fn metrics(&self) -> MetricsSnapshot {
        self.metrics.snapshot()
    }

    /// Stops accepting connections, asks all sessions to finish, and joins
    /// every server thread. Calling this more than once is harmless.
    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::Release);
        let accept = self
            .accept_handle
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(handle) = accept {
            if handle.thread().id() != thread::current().id() {
                let _ = handle.join();
            }
        }
        let handles: Vec<JoinHandle<()>> = {
            let mut list = self
                .connections
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            list.drain(..).collect()
        };
        for handle in handles {
            if handle.thread().id() != thread::current().id() {
                let _ = handle.join();
            }
        }
    }
}

impl Drop for IscsiServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[allow(clippy::too_many_arguments)]
fn accept_loop(
    listener: TcpListener,
    config: ServerConfig,
    local_addr: SocketAddr,
    backend: Arc<dyn BlockBackend>,
    metrics: Arc<Metrics>,
    stop: Arc<AtomicBool>,
    connections: Arc<Mutex<Vec<JoinHandle<()>>>>,
) {
    while !stop.load(Ordering::Acquire) {
        {
            let mut list = connections.lock().unwrap_or_else(PoisonError::into_inner);
            list.retain(|handle| !handle.is_finished());
        }
        match listener.accept() {
            Ok((stream, peer)) => {
                let at_limit = {
                    let list = connections.lock().unwrap_or_else(PoisonError::into_inner);
                    list.len() >= config.max_connections
                };
                if at_limit {
                    metrics.record_error(format!(
                        "connection from {peer} rejected: connection limit {} reached",
                        config.max_connections
                    ));
                    drop(stream);
                    continue;
                }
                if let Err(error) = stream.set_nonblocking(false) {
                    metrics.record_error(format!(
                        "failed to configure connection from {peer}: {error}"
                    ));
                    continue;
                }
                let _ = stream.set_nodelay(true);
                let thread_backend = Arc::clone(&backend);
                let thread_metrics = Arc::clone(&metrics);
                let thread_stop = Arc::clone(&stop);
                let thread_config = config.clone();
                match thread::Builder::new()
                    .name(format!("hd-iscsi-{peer}"))
                    .spawn(move || {
                        handle_connection(
                            stream,
                            local_addr,
                            thread_config,
                            thread_backend,
                            thread_metrics,
                            thread_stop,
                        );
                    }) {
                    Ok(handle) => {
                        let mut list = connections.lock().unwrap_or_else(PoisonError::into_inner);
                        list.push(handle);
                    }
                    Err(error) => {
                        metrics.record_error(format!("failed to spawn connection thread: {error}"));
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(ACCEPT_POLL_INTERVAL);
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => {
                metrics.record_error(format!("accept failed: {error}"));
                thread::sleep(ACCEPT_POLL_INTERVAL);
            }
        }
    }
}

struct ConnectionGuard {
    metrics: Arc<Metrics>,
}

impl ConnectionGuard {
    fn new(metrics: Arc<Metrics>) -> Self {
        metrics.begin_connection();
        Self { metrics }
    }
}

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        self.metrics.end_connection();
    }
}

struct SessionGuard {
    metrics: Arc<Metrics>,
    discovery: bool,
    ended: bool,
}

impl SessionGuard {
    fn new(metrics: Arc<Metrics>, discovery: bool) -> Self {
        Self {
            metrics,
            discovery,
            ended: false,
        }
    }

    fn mark_logout(&mut self) {
        if !self.ended {
            self.metrics.note_logout(self.discovery);
            self.ended = true;
        }
    }
}

impl Drop for SessionGuard {
    fn drop(&mut self) {
        if !self.ended {
            self.metrics.note_session_end(self.discovery);
            self.ended = true;
        }
    }
}

struct PollReader {
    stream: TcpStream,
    stop: Arc<AtomicBool>,
}

impl PollReader {
    fn new(stream: TcpStream, stop: Arc<AtomicBool>) -> Self {
        Self { stream, stop }
    }

    fn stopping(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }
}

impl Read for PollReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            if self.stopping() {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "iSCSI server is stopping",
                ));
            }
            match self.stream.read(buf) {
                Ok(count) => return Ok(count),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    if self.stopping() {
                        return Err(io::Error::new(
                            io::ErrorKind::ConnectionAborted,
                            "iSCSI server is stopping",
                        ));
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
    }
}

enum ReadOutcome {
    Pdu(Pdu),
    DataDigestMismatch([u8; BHS_LEN]),
    Eof,
    Stopped,
    ProtocolError(String),
    IoError(String),
}

fn map_io_error(error: &io::Error, stopping: bool) -> ReadOutcome {
    if stopping {
        return ReadOutcome::Stopped;
    }
    match error.kind() {
        io::ErrorKind::UnexpectedEof
        | io::ErrorKind::ConnectionReset
        | io::ErrorKind::ConnectionAborted
        | io::ErrorKind::BrokenPipe => ReadOutcome::Eof,
        _ => ReadOutcome::IoError(format!("iSCSI transport read failed: {error}")),
    }
}

fn read_pdu_timeout(
    reader: &mut PollReader,
    header_digest: bool,
    data_digest: bool,
    max_data: usize,
) -> ReadOutcome {
    match read_pdu(reader, header_digest, data_digest, max_data) {
        Ok(pdu) => ReadOutcome::Pdu(pdu),
        Err(PduReadError::DataDigestMismatch { bhs }) => ReadOutcome::DataDigestMismatch(bhs),
        Err(PduReadError::HeaderDigestMismatch) => {
            ReadOutcome::ProtocolError("iSCSI header digest mismatch".to_owned())
        }
        Err(PduReadError::DataSegmentTooLarge { length, limit }) => ReadOutcome::ProtocolError(
            format!("iSCSI data segment length {length} exceeds limit {limit}"),
        ),
        Err(PduReadError::Io(error)) => {
            let stopping = reader.stopping();
            map_io_error(&error, stopping)
        }
    }
}

fn handle_connection(
    stream: TcpStream,
    local_addr: SocketAddr,
    config: ServerConfig,
    backend: Arc<dyn BlockBackend>,
    metrics: Arc<Metrics>,
    stop: Arc<AtomicBool>,
) {
    let _connection_guard = ConnectionGuard::new(Arc::clone(&metrics));
    if let Err(error) = stream.set_read_timeout(Some(READ_POLL_INTERVAL)) {
        metrics.record_error(format!("failed to set read timeout: {error}"));
        return;
    }
    if let Err(error) = stream.set_write_timeout(Some(WRITE_TIMEOUT)) {
        metrics.record_error(format!("failed to set write timeout: {error}"));
        return;
    }
    let mut writer = match stream.try_clone() {
        Ok(clone) => clone,
        Err(error) => {
            metrics.record_error(format!("failed to clone connection socket: {error}"));
            return;
        }
    };
    let mut reader = PollReader::new(stream, Arc::clone(&stop));
    let mut login = LoginState::new(config.target_name.clone());

    loop {
        match read_pdu_timeout(&mut reader, false, false, TARGET_MRDSL as usize) {
            ReadOutcome::Pdu(pdu) => {
                if pdu.opcode() != OP_LOGIN_REQUEST {
                    metrics.record_protocol_error(format!(
                        "unexpected opcode 0x{:02x} during login phase",
                        pdu.opcode()
                    ));
                    return;
                }
                let reply = login.handle(&pdu);
                if let Err(error) = writer.write_all(&reply.pdu.encode(false, false)) {
                    if !stop.load(Ordering::Acquire) {
                        metrics.record_error(format!("login response write failed: {error}"));
                    }
                    return;
                }
                if reply.close {
                    let status_class = reply.pdu.bhs[36];
                    let status_detail = reply.pdu.bhs[37];
                    metrics.note_login_rejected(format!(
                        "login rejected: 0x{status_class:02x}{status_detail:02x}"
                    ));
                    return;
                }
                if reply.complete {
                    let Some(params) = reply.params else {
                        metrics.note_login_rejected(
                            "login completed without negotiated parameters".to_owned(),
                        );
                        return;
                    };
                    let discovery = params.session_type == SessionType::Discovery;
                    metrics.note_login(discovery);
                    let mut guard = SessionGuard::new(Arc::clone(&metrics), discovery);
                    let mut session = Session::new(
                        Arc::clone(&backend),
                        Arc::clone(&metrics),
                        params,
                        local_addr,
                        config.target_name.clone(),
                        login.next_stat_sn(),
                        login.login_cmd_sn(),
                    );
                    if session.run(&mut reader, &mut writer) {
                        guard.mark_logout();
                    }
                    return;
                }
            }
            ReadOutcome::DataDigestMismatch(_) => {
                metrics
                    .record_protocol_error("unexpected data digest error during login".to_owned());
                return;
            }
            ReadOutcome::Eof | ReadOutcome::Stopped => return,
            ReadOutcome::ProtocolError(message) => {
                metrics.record_protocol_error(message);
                return;
            }
            ReadOutcome::IoError(message) => {
                if !stop.load(Ordering::Acquire) {
                    metrics.record_error(message);
                }
                return;
            }
        }
    }
}

struct OutstandingR2t {
    ttt: u32,
    offset: u32,
    length: u32,
    received: u32,
    expected_data_sn: u32,
}

struct ActiveWrite {
    itt: u32,
    lun: u64,
    edtl: u32,
    opcode: u8,
    plan: DataOutPlan,
    buffer: Vec<u8>,
    received: u32,
    r2tsn: u32,
    outstanding: OutstandingR2t,
}

struct TextInput {
    itt: u32,
    ttt: u32,
    data: Vec<u8>,
}

struct TextOutput {
    itt: u32,
    ttt: u32,
    data: Vec<u8>,
    offset: usize,
}

enum Flow {
    Continue,
    Logout,
}

struct Session {
    backend: Arc<dyn BlockBackend>,
    metrics: Arc<Metrics>,
    params: SessionParams,
    local_addr: SocketAddr,
    target_name: String,
    discovery: bool,
    scsi: ScsiDevice,
    stat_sn: u32,
    exp_cmd_sn: u32,
    max_cmd_sn: u32,
    active_write: Option<ActiveWrite>,
    deferred: VecDeque<Pdu>,
    deferred_bytes: usize,
    next_ttt: u32,
    text_input: Option<TextInput>,
    text_output: Option<TextOutput>,
}

impl Session {
    #[allow(clippy::too_many_arguments)]
    fn new(
        backend: Arc<dyn BlockBackend>,
        metrics: Arc<Metrics>,
        params: SessionParams,
        local_addr: SocketAddr,
        target_name: String,
        stat_sn: u32,
        login_cmd_sn: u32,
    ) -> Self {
        let discovery = params.session_type == SessionType::Discovery;
        let scsi = ScsiDevice::new(backend.geometry());
        Self {
            backend,
            metrics,
            params,
            local_addr,
            target_name,
            discovery,
            scsi,
            stat_sn,
            exp_cmd_sn: login_cmd_sn,
            max_cmd_sn: login_cmd_sn.wrapping_add(CMD_WINDOW - 1),
            active_write: None,
            deferred: VecDeque::new(),
            deferred_bytes: 0,
            next_ttt: 1,
            text_input: None,
            text_output: None,
        }
    }

    /// Runs the Full Feature Phase. Returns `true` when the session ended
    /// with a successful Logout Request (close session/connection).
    fn run(&mut self, reader: &mut PollReader, writer: &mut TcpStream) -> bool {
        loop {
            match read_pdu_timeout(
                reader,
                self.params.header_digest,
                self.params.data_digest,
                TARGET_MRDSL as usize,
            ) {
                ReadOutcome::Pdu(pdu) => match self.dispatch(&pdu, writer) {
                    Ok(Flow::Continue) => {}
                    Ok(Flow::Logout) => return true,
                    Err(error) => {
                        self.metrics
                            .record_error(format!("iSCSI response write failed: {error}"));
                        return false;
                    }
                },
                ReadOutcome::DataDigestMismatch(bhs) => {
                    if let Err(error) = self.handle_data_digest_error(&bhs, writer) {
                        self.metrics
                            .record_error(format!("iSCSI response write failed: {error}"));
                        return false;
                    }
                }
                ReadOutcome::Eof | ReadOutcome::Stopped => return false,
                ReadOutcome::ProtocolError(message) => {
                    self.metrics.record_protocol_error(message);
                    return false;
                }
                ReadOutcome::IoError(message) => {
                    self.metrics.record_error(message);
                    return false;
                }
            }
        }
    }

    fn dispatch(&mut self, pdu: &Pdu, writer: &mut TcpStream) -> io::Result<Flow> {
        match pdu.opcode() {
            OP_SCSI_COMMAND => {
                self.metrics.note_command();
                self.handle_scsi_command(pdu, writer, false)?;
            }
            OP_SCSI_DATA_OUT => {
                self.metrics.note_command();
                self.handle_data_out(pdu, writer)?;
            }
            OP_NOP_OUT => {
                self.metrics.note_command();
                self.handle_nop_out(pdu, writer)?;
            }
            OP_TEXT_REQUEST => {
                self.metrics.note_command();
                self.handle_text_request(pdu, writer)?;
            }
            OP_TMF_REQUEST => {
                self.metrics.note_command();
                self.handle_tmf(pdu, writer)?;
            }
            OP_LOGOUT_REQUEST => {
                self.metrics.note_command();
                return self.handle_logout(pdu, writer);
            }
            OP_LOGIN_REQUEST => {
                self.send_reject(
                    pdu,
                    REJECT_PROTOCOL_ERROR,
                    "Login Request received in full feature phase",
                    writer,
                )?;
            }
            OP_SNACK => {
                self.send_reject(pdu, REJECT_SNACK_REJECT, "SNACK is not supported", writer)?;
            }
            _ => {
                self.send_reject(
                    pdu,
                    REJECT_COMMAND_NOT_SUPPORTED,
                    "unsupported iSCSI opcode",
                    writer,
                )?;
            }
        }
        Ok(Flow::Continue)
    }

    fn write_pdu(&self, writer: &mut TcpStream, pdu: &Pdu) -> io::Result<()> {
        writer.write_all(&pdu.encode(self.params.header_digest, self.params.data_digest))
    }

    fn take_stat_sn(&mut self) -> u32 {
        let value = self.stat_sn;
        self.stat_sn = self.stat_sn.wrapping_add(1);
        value
    }

    fn accept_cmd_sn(&mut self, pdu: &Pdu) -> bool {
        if pdu.immediate() {
            return true;
        }
        let cmd_sn = get_u32(&pdu.bhs, 24);
        if cmd_sn.wrapping_sub(self.exp_cmd_sn) < CMD_WINDOW {
            self.exp_cmd_sn = cmd_sn.wrapping_add(1);
            self.max_cmd_sn = self.exp_cmd_sn.wrapping_add(CMD_WINDOW - 1);
            true
        } else {
            self.metrics.record_protocol_error(format!(
                "non-immediate opcode 0x{:02x} CmdSN {cmd_sn} outside window [ExpCmdSN {}, MaxCmdSN {}]",
                pdu.opcode(),
                self.exp_cmd_sn,
                self.max_cmd_sn
            ));
            false
        }
    }

    fn send_reject(
        &mut self,
        pdu: &Pdu,
        reason: u8,
        message: &str,
        writer: &mut TcpStream,
    ) -> io::Result<()> {
        self.send_reject_bhs(&pdu.bhs, reason, message, writer)
    }

    fn send_reject_bhs(
        &mut self,
        bad_bhs: &[u8; BHS_LEN],
        reason: u8,
        message: &str,
        writer: &mut TcpStream,
    ) -> io::Result<()> {
        self.metrics
            .record_protocol_error(format!("reject 0x{reason:02x}: {message}"));
        let stat_sn = self.take_stat_sn();
        let response = reject(stat_sn, self.exp_cmd_sn, self.max_cmd_sn, reason, bad_bhs);
        self.write_pdu(writer, &response)
    }

    fn itt_in_use(&self, itt: u32) -> bool {
        if self
            .active_write
            .as_ref()
            .is_some_and(|active| active.itt == itt)
        {
            return true;
        }
        self.deferred.iter().any(|pdu| get_u32(&pdu.bhs, 16) == itt)
    }

    fn handle_scsi_command(
        &mut self,
        pdu: &Pdu,
        writer: &mut TcpStream,
        deferred_replay: bool,
    ) -> io::Result<()> {
        if !deferred_replay && !self.accept_cmd_sn(pdu) {
            return Ok(());
        }
        if self.discovery {
            return self.send_reject(
                pdu,
                REJECT_COMMAND_NOT_SUPPORTED,
                "SCSI commands are not allowed in a discovery session",
                writer,
            );
        }
        let itt = get_u32(&pdu.bhs, 16);
        if itt == RESERVED_TAG {
            return self.send_reject(
                pdu,
                REJECT_INVALID_PDU_FIELD,
                "SCSI Command with reserved Initiator Task Tag",
                writer,
            );
        }
        if !deferred_replay {
            if self.itt_in_use(itt) {
                return self.send_reject(
                    pdu,
                    REJECT_TASK_IN_PROGRESS,
                    "SCSI Command uses an Initiator Task Tag already in use",
                    writer,
                );
            }
            if self.active_write.is_some() {
                let size = BHS_LEN + pdu.data.len();
                if self.deferred_bytes.saturating_add(size) > MAX_DEFERRED_BYTES {
                    return self.send_reject(
                        pdu,
                        REJECT_PROTOCOL_ERROR,
                        "deferred command queue limit exceeded",
                        writer,
                    );
                }
                self.deferred_bytes += size;
                self.deferred.push_back(pdu.clone());
                return Ok(());
            }
        }

        let flags = pdu.bhs[1];
        let attribute = flags & CMD_ATTR_MASK;
        let final_flag = flags & CMD_F != 0;
        let read = flags & CMD_R != 0;
        let write = flags & CMD_W != 0;
        let lun = get_u64(&pdu.bhs, 8);
        let edtl = get_u32(&pdu.bhs, 20);
        if flags & 0x18 != 0 || attribute > 4 {
            return self.send_reject(
                pdu,
                REJECT_INVALID_PDU_FIELD,
                "invalid SCSI Command flags or task attribute",
                writer,
            );
        }
        if !final_flag && !write {
            return self.send_reject(
                pdu,
                REJECT_INVALID_PDU_FIELD,
                "SCSI Command without F or W bit",
                writer,
            );
        }
        if read && write {
            return self.send_reject(
                pdu,
                REJECT_INVALID_PDU_FIELD,
                "bidirectional SCSI commands are not supported",
                writer,
            );
        }
        if edtl > 0 && !read && !write {
            return self.send_reject(
                pdu,
                REJECT_INVALID_PDU_FIELD,
                "SCSI Command with EDTL but without R or W bit",
                writer,
            );
        }
        if !final_flag && write {
            return self.send_reject(
                pdu,
                REJECT_PROTOCOL_ERROR,
                "unsolicited SCSI Data-Out is not allowed with InitialR2T=Yes",
                writer,
            );
        }
        if !pdu.data.is_empty() && !write {
            return self.send_reject(
                pdu,
                REJECT_PROTOCOL_ERROR,
                "immediate data on a non-write SCSI Command",
                writer,
            );
        }

        let mut cdb = [0_u8; 16];
        cdb.copy_from_slice(&pdu.bhs[32..48]);
        let opcode = cdb[0];
        self.metrics.note_scsi_command();
        match self
            .scsi
            .plan_command(self.backend.as_ref(), lun, edtl, &cdb)
        {
            CommandPlan::Complete(completion) => {
                if !pdu.data.is_empty() {
                    return self.send_reject(
                        pdu,
                        REJECT_PROTOCOL_ERROR,
                        "immediate data for a command that needs no data-out transfer",
                        writer,
                    );
                }
                self.metrics
                    .record_completion_metrics(opcode, 0, &completion);
                self.send_completion(itt, completion, writer)
            }
            CommandPlan::NeedData(plan) => {
                let limit = self
                    .params
                    .first_burst_length
                    .min(edtl)
                    .min(TARGET_MRDSL)
                    .min(plan.expected_len);
                if !pdu.data.is_empty()
                    && (!self.params.immediate_data || pdu.data.len() as u32 > limit)
                {
                    return self.send_reject(
                        pdu,
                        REJECT_PROTOCOL_ERROR,
                        "immediate write data exceeds the negotiated immediate-data limit",
                        writer,
                    );
                }
                self.start_active_write(pdu, opcode, plan, writer)
            }
        }
    }

    fn start_active_write(
        &mut self,
        pdu: &Pdu,
        opcode: u8,
        plan: DataOutPlan,
        writer: &mut TcpStream,
    ) -> io::Result<()> {
        let itt = get_u32(&pdu.bhs, 16);
        let lun = get_u64(&pdu.bhs, 8);
        let edtl = get_u32(&pdu.bhs, 20);
        let expected_len = plan.expected_len;
        let mut buffer = vec![0_u8; expected_len as usize];
        let Some(destination) = buffer.get_mut(..pdu.data.len()) else {
            return self.send_reject(
                pdu,
                REJECT_PROTOCOL_ERROR,
                "immediate data exceeds expected transfer length",
                writer,
            );
        };
        destination.copy_from_slice(&pdu.data);
        let received = pdu.data.len() as u32;
        self.active_write = Some(ActiveWrite {
            itt,
            lun,
            edtl,
            opcode,
            plan,
            buffer,
            received,
            r2tsn: 0,
            outstanding: OutstandingR2t {
                ttt: RESERVED_TAG,
                offset: 0,
                length: 0,
                received: 0,
                expected_data_sn: 0,
            },
        });
        if received == expected_len {
            self.complete_active_write(writer)
        } else {
            self.issue_next_r2t(writer)
        }
    }

    fn alloc_ttt(&mut self) -> u32 {
        let tag = self.next_ttt;
        let mut next = tag.wrapping_add(1);
        if next == 0 || next == RESERVED_TAG {
            next = 1;
        }
        self.next_ttt = next;
        tag
    }

    fn issue_next_r2t(&mut self, writer: &mut TcpStream) -> io::Result<()> {
        if self.active_write.is_none() {
            return Ok(());
        }
        let max_burst = self.params.max_burst_length.max(512);
        let stat_sn = self.stat_sn;
        let exp_cmd_sn = self.exp_cmd_sn;
        let max_cmd_sn = self.max_cmd_sn;
        let ttt = self.alloc_ttt();
        let Some(active) = self.active_write.as_mut() else {
            return Ok(());
        };
        let remaining = active.plan.expected_len.saturating_sub(active.received);
        let desired = remaining.min(max_burst);
        let r2tsn = active.r2tsn;
        active.r2tsn = active.r2tsn.wrapping_add(1);
        let offset = active.received;
        active.outstanding = OutstandingR2t {
            ttt,
            offset,
            length: desired,
            received: 0,
            expected_data_sn: 0,
        };
        let pdu = r2t(
            active.itt, ttt, stat_sn, exp_cmd_sn, max_cmd_sn, r2tsn, offset, desired, active.lun,
        );
        self.write_pdu(writer, &pdu)
    }

    fn complete_active_write(&mut self, writer: &mut TcpStream) -> io::Result<()> {
        let Some(active) = self.active_write.take() else {
            return Ok(());
        };
        let completion = self.scsi.complete_data_out(
            self.backend.as_ref(),
            active.plan,
            &active.buffer,
            active.edtl,
        );
        self.metrics.record_completion_metrics(
            active.opcode,
            active.plan.expected_len,
            &completion,
        );
        self.send_completion(active.itt, completion, writer)?;
        self.drain_deferred(writer)
    }

    fn drain_deferred(&mut self, writer: &mut TcpStream) -> io::Result<()> {
        while self.active_write.is_none() {
            let Some(pdu) = self.deferred.pop_front() else {
                break;
            };
            self.deferred_bytes = self.deferred_bytes.saturating_sub(BHS_LEN + pdu.data.len());
            self.handle_scsi_command(&pdu, writer, true)?;
        }
        Ok(())
    }

    fn clear_tasks(&mut self) {
        self.active_write = None;
        self.deferred.clear();
        self.deferred_bytes = 0;
    }

    fn remove_deferred(&mut self, itt: u32) -> bool {
        let Some(index) = self
            .deferred
            .iter()
            .position(|pdu| get_u32(&pdu.bhs, 16) == itt)
        else {
            return false;
        };
        if let Some(removed) = self.deferred.remove(index) {
            self.deferred_bytes = self
                .deferred_bytes
                .saturating_sub(BHS_LEN + removed.data.len());
        }
        true
    }

    fn handle_data_out(&mut self, pdu: &Pdu, writer: &mut TcpStream) -> io::Result<()> {
        let flags = pdu.bhs[1];
        let itt = get_u32(&pdu.bhs, 16);
        let ttt = get_u32(&pdu.bhs, 20);
        let lun = get_u64(&pdu.bhs, 8);
        let data_sn = get_u32(&pdu.bhs, 36);
        let buffer_offset = get_u32(&pdu.bhs, 40);
        let final_flag = flags & DATA_OUT_F != 0;
        let data_len = pdu.data.len();

        if pdu.immediate() {
            return self.send_reject(
                pdu,
                REJECT_PROTOCOL_ERROR,
                "Immediate bit set on SCSI Data-Out",
                writer,
            );
        }
        if flags & !DATA_OUT_F != 0 {
            return self.send_reject(
                pdu,
                REJECT_PROTOCOL_ERROR,
                "reserved flags set on SCSI Data-Out",
                writer,
            );
        }
        if data_len == 0 {
            return self.send_reject(
                pdu,
                REJECT_PROTOCOL_ERROR,
                "empty SCSI Data-Out data segment",
                writer,
            );
        }
        let checked: Result<(usize, u32, bool), &'static str> = (|| {
            let Some(active) = self.active_write.as_ref() else {
                return Err("SCSI Data-Out without an active write");
            };
            if active.itt != itt || active.lun != lun {
                return Err("SCSI Data-Out ITT or LUN mismatch");
            }
            let outstanding = &active.outstanding;
            if outstanding.ttt != ttt || outstanding.expected_data_sn != data_sn {
                return Err("SCSI Data-Out TTT or DataSN mismatch");
            }
            let expected_offset = outstanding
                .offset
                .checked_add(outstanding.received)
                .ok_or("SCSI Data-Out offset overflow")?;
            if buffer_offset != expected_offset {
                return Err("SCSI Data-Out BufferOffset mismatch");
            }
            let outstanding_received = outstanding
                .received
                .checked_add(data_len as u32)
                .ok_or("SCSI Data-Out length overflow")?;
            if outstanding_received > outstanding.length {
                return Err("SCSI Data-Out exceeds the R2T desired data length");
            }
            if final_flag && outstanding_received != outstanding.length {
                return Err("final SCSI Data-Out does not complete the R2T");
            }
            if !final_flag && outstanding_received == outstanding.length {
                return Err("non-final SCSI Data-Out completes the R2T");
            }
            let total_received = outstanding
                .offset
                .checked_add(outstanding_received)
                .ok_or("SCSI Data-Out length overflow")?;
            let start = usize::try_from(buffer_offset)
                .map_err(|_| "SCSI Data-Out BufferOffset exceeds the transfer buffer")?;
            let end = start
                .checked_add(data_len)
                .ok_or("SCSI Data-Out BufferOffset exceeds the transfer buffer")?;
            if end > active.buffer.len() {
                return Err("SCSI Data-Out BufferOffset exceeds the transfer buffer");
            }
            let complete = final_flag && total_received == active.plan.expected_len;
            Ok((start, total_received, complete))
        })();
        let (start, total_received, complete) = match checked {
            Ok(values) => values,
            Err(message) => return self.send_reject(pdu, REJECT_PROTOCOL_ERROR, message, writer),
        };

        let Some(active) = self.active_write.as_mut() else {
            return Ok(());
        };
        active.buffer[start..start + data_len].copy_from_slice(&pdu.data);
        active.received = total_received;
        active.outstanding.received = total_received - active.outstanding.offset;
        active.outstanding.expected_data_sn = active.outstanding.expected_data_sn.wrapping_add(1);
        if complete {
            self.complete_active_write(writer)
        } else if final_flag {
            self.issue_next_r2t(writer)
        } else {
            Ok(())
        }
    }

    fn handle_data_digest_error(
        &mut self,
        bhs: &[u8; BHS_LEN],
        writer: &mut TcpStream,
    ) -> io::Result<()> {
        self.send_reject_bhs(
            bhs,
            REJECT_DATA_DIGEST_ERROR,
            "data digest mismatch",
            writer,
        )?;
        if bhs[0] & 0x3F == OP_SCSI_DATA_OUT {
            let itt = get_u32(bhs, 16);
            let ttt = get_u32(bhs, 20);
            let matches = self
                .active_write
                .as_ref()
                .is_some_and(|active| active.itt == itt && active.outstanding.ttt == ttt);
            if matches {
                self.issue_next_r2t(writer)?;
            }
        }
        Ok(())
    }

    fn handle_nop_out(&mut self, pdu: &Pdu, writer: &mut TcpStream) -> io::Result<()> {
        let itt = get_u32(&pdu.bhs, 16);
        let ttt = get_u32(&pdu.bhs, 20);
        if itt == RESERVED_TAG {
            if !pdu.immediate() {
                return self.send_reject(
                    pdu,
                    REJECT_INVALID_PDU_FIELD,
                    "NOP-Out with reserved ITT requires the Immediate bit",
                    writer,
                );
            }
            return Ok(());
        }
        if !self.accept_cmd_sn(pdu) {
            return Ok(());
        }
        if ttt != RESERVED_TAG {
            // Reply to a target-initiated NOP-In: no response is sent.
            return Ok(());
        }
        let lun = get_u64(&pdu.bhs, 8);
        let max_len = self.params.initiator_mrdsl as usize;
        let echo = if pdu.data.len() > max_len {
            &pdu.data[..max_len]
        } else {
            &pdu.data[..]
        };
        let stat_sn = self.take_stat_sn();
        let response = nop_in(
            itt,
            RESERVED_TAG,
            lun,
            stat_sn,
            self.exp_cmd_sn,
            self.max_cmd_sn,
            echo,
        );
        self.write_pdu(writer, &response)
    }

    fn handle_text_request(&mut self, pdu: &Pdu, writer: &mut TcpStream) -> io::Result<()> {
        if !self.accept_cmd_sn(pdu) {
            return Ok(());
        }
        let flags = pdu.bhs[1];
        let final_flag = flags & FLAG_FINAL != 0;
        let continue_flag = flags & FLAG_CONTINUE != 0;
        let lun = get_u64(&pdu.bhs, 8);
        let itt = get_u32(&pdu.bhs, 16);
        let ttt = get_u32(&pdu.bhs, 20);
        if flags & !(FLAG_FINAL | FLAG_CONTINUE) != 0 || lun != 0 || (final_flag && continue_flag) {
            return self.send_reject(
                pdu,
                REJECT_INVALID_PDU_FIELD,
                "invalid Text Request flags or LUN",
                writer,
            );
        }

        if !final_flag {
            let current_len = self.text_input.as_ref().map_or(0, |input| input.data.len());
            if current_len.saturating_add(pdu.data.len()) > MAX_TEXT_PAYLOAD {
                return self.send_reject(
                    pdu,
                    REJECT_PROTOCOL_ERROR,
                    "accumulated Text Request data exceeds 64 KiB",
                    writer,
                );
            }
            let tag = if let Some(input) = self.text_input.as_ref() {
                if input.itt != itt || (ttt != RESERVED_TAG && ttt != input.ttt) {
                    return self.send_reject(
                        pdu,
                        REJECT_INVALID_PDU_FIELD,
                        "Text Request continuation tag mismatch",
                        writer,
                    );
                }
                let tag = input.ttt;
                if let Some(input) = self.text_input.as_mut() {
                    input.data.extend_from_slice(&pdu.data);
                }
                tag
            } else {
                if ttt != RESERVED_TAG {
                    return self.send_reject(
                        pdu,
                        REJECT_INVALID_PDU_FIELD,
                        "Text Request with unknown Target Transfer Tag",
                        writer,
                    );
                }
                let tag = self.alloc_ttt();
                self.text_input = Some(TextInput {
                    itt,
                    ttt: tag,
                    data: pdu.data.clone(),
                });
                tag
            };
            let stat_sn = self.take_stat_sn();
            let response = text_response(
                itt,
                tag,
                stat_sn,
                self.exp_cmd_sn,
                self.max_cmd_sn,
                false,
                false,
                &[],
            );
            return self.write_pdu(writer, &response);
        }

        let complete_data: Vec<u8>;
        if ttt == RESERVED_TAG {
            self.text_input = None;
            self.text_output = None;
            if pdu.data.len() > MAX_TEXT_PAYLOAD {
                return self.send_reject(
                    pdu,
                    REJECT_PROTOCOL_ERROR,
                    "Text Request data exceeds 64 KiB",
                    writer,
                );
            }
            complete_data = pdu.data.clone();
        } else if self
            .text_output
            .as_ref()
            .is_some_and(|output| output.ttt == ttt)
        {
            if !pdu.data.is_empty() {
                return self.send_reject(
                    pdu,
                    REJECT_INVALID_PDU_FIELD,
                    "Text Request that pulls response data must be empty",
                    writer,
                );
            }
            return self.send_next_text_chunk(writer);
        } else if self
            .text_input
            .as_ref()
            .is_some_and(|input| input.ttt == ttt)
        {
            let Some(mut input) = self.text_input.take() else {
                return Ok(());
            };
            if input.itt != itt {
                return self.send_reject(
                    pdu,
                    REJECT_INVALID_PDU_FIELD,
                    "Text Request continuation Initiator Task Tag mismatch",
                    writer,
                );
            }
            if input.data.len().saturating_add(pdu.data.len()) > MAX_TEXT_PAYLOAD {
                return self.send_reject(
                    pdu,
                    REJECT_PROTOCOL_ERROR,
                    "accumulated Text Request data exceeds 64 KiB",
                    writer,
                );
            }
            input.data.extend_from_slice(&pdu.data);
            complete_data = input.data;
        } else {
            return self.send_reject(
                pdu,
                REJECT_INVALID_PDU_FIELD,
                "Text Request with mismatched Target Transfer Tag",
                writer,
            );
        }

        let pairs = match parse_text_pairs(&complete_data, true) {
            Ok(pairs) => pairs,
            Err(_) => {
                return self.send_reject(
                    pdu,
                    REJECT_INVALID_PDU_FIELD,
                    "malformed Text Request key=value pairs",
                    writer,
                );
            }
        };
        let response_data = self.build_text_response_data(&pairs);
        self.send_text_response_chunks(itt, response_data, writer)
    }

    fn target_address(&self) -> String {
        let port = self.local_addr.port();
        match self.local_addr.ip() {
            IpAddr::V4(ip) => format!("{ip}:{port},{TARGET_PORTAL_GROUP_TAG}"),
            IpAddr::V6(ip) => format!("[{ip}]:{port},{TARGET_PORTAL_GROUP_TAG}"),
        }
    }

    fn build_text_response_data(&self, pairs: &[TextPair]) -> Vec<u8> {
        let mut response: Vec<(String, String)> = Vec::new();
        let target_address = self.target_address();
        for pair in pairs {
            if pair.key.eq_ignore_ascii_case("SendTargets") {
                let value = pair.value.as_str();
                let matches_target = value.eq_ignore_ascii_case(&self.target_name);
                let send_entry = if self.discovery {
                    value.eq_ignore_ascii_case("All") || matches_target
                } else if value.is_empty() || matches_target {
                    true
                } else {
                    if value.eq_ignore_ascii_case("All") && !self.discovery {
                        response.push(("SendTargets".to_owned(), "Reject".to_owned()));
                    }
                    false
                };
                if send_entry {
                    response.push(("TargetName".to_owned(), self.target_name.clone()));
                    response.push(("TargetAddress".to_owned(), target_address.clone()));
                }
            } else {
                response.push((pair.key.clone(), "NotUnderstood".to_owned()));
            }
        }
        encode_owned_pairs(&response)
    }

    fn send_text_response_chunks(
        &mut self,
        itt: u32,
        data: Vec<u8>,
        writer: &mut TcpStream,
    ) -> io::Result<()> {
        let mrdsl = self.params.initiator_mrdsl.max(512) as usize;
        if data.len() <= mrdsl {
            let stat_sn = self.take_stat_sn();
            let response = text_response(
                itt,
                RESERVED_TAG,
                stat_sn,
                self.exp_cmd_sn,
                self.max_cmd_sn,
                true,
                false,
                &data,
            );
            return self.write_pdu(writer, &response);
        }
        let tag = self.alloc_ttt();
        let chunk = data[..mrdsl].to_vec();
        self.text_output = Some(TextOutput {
            itt,
            ttt: tag,
            data,
            offset: mrdsl,
        });
        let stat_sn = self.take_stat_sn();
        let response = text_response(
            itt,
            tag,
            stat_sn,
            self.exp_cmd_sn,
            self.max_cmd_sn,
            false,
            false,
            &chunk,
        );
        self.write_pdu(writer, &response)
    }

    fn send_next_text_chunk(&mut self, writer: &mut TcpStream) -> io::Result<()> {
        let mrdsl = self.params.initiator_mrdsl.max(512) as usize;
        let (itt, ttt, chunk, final_chunk) = {
            let Some(output) = self.text_output.as_mut() else {
                return Ok(());
            };
            let start = output.offset;
            let end = start.saturating_add(mrdsl).min(output.data.len());
            let chunk = output.data[start..end].to_vec();
            let final_chunk = end >= output.data.len();
            if !final_chunk {
                output.offset = end;
            }
            (output.itt, output.ttt, chunk, final_chunk)
        };
        if final_chunk {
            self.text_output = None;
        }
        let stat_sn = self.take_stat_sn();
        let response = if final_chunk {
            text_response(
                itt,
                RESERVED_TAG,
                stat_sn,
                self.exp_cmd_sn,
                self.max_cmd_sn,
                true,
                false,
                &chunk,
            )
        } else {
            text_response(
                itt,
                ttt,
                stat_sn,
                self.exp_cmd_sn,
                self.max_cmd_sn,
                false,
                false,
                &chunk,
            )
        };
        self.write_pdu(writer, &response)
    }

    fn handle_tmf(&mut self, pdu: &Pdu, writer: &mut TcpStream) -> io::Result<()> {
        if !pdu.data.is_empty() {
            return self.send_reject(
                pdu,
                REJECT_INVALID_PDU_FIELD,
                "Task Management Function Request with a data segment",
                writer,
            );
        }
        if !self.accept_cmd_sn(pdu) {
            return Ok(());
        }
        let itt = get_u32(&pdu.bhs, 16);
        if itt == RESERVED_TAG {
            return self.send_reject(
                pdu,
                REJECT_INVALID_PDU_FIELD,
                "Task Management Function Request with reserved ITT",
                writer,
            );
        }
        let function = pdu.bhs[1] & 0x7F;
        let lun = get_u64(&pdu.bhs, 8);
        let referenced_task_tag = get_u32(&pdu.bhs, 20);
        let ref_cmd_sn = get_u32(&pdu.bhs, 32);
        let mut drain_after = false;
        let response = if (1..=5).contains(&function) && lun != 0 {
            TMF_RESP_LUN_NOT_FOUND
        } else {
            match function {
                TMF_ABORT_TASK => {
                    if self
                        .active_write
                        .as_ref()
                        .is_some_and(|active| active.itt == referenced_task_tag)
                    {
                        self.active_write = None;
                        drain_after = true;
                        TMF_RESP_COMPLETE
                    } else if self.remove_deferred(referenced_task_tag) {
                        TMF_RESP_COMPLETE
                    } else {
                        let lag = self.exp_cmd_sn.wrapping_sub(ref_cmd_sn);
                        if (1..=128).contains(&lag) {
                            TMF_RESP_COMPLETE
                        } else {
                            TMF_RESP_TASK_NOT_FOUND
                        }
                    }
                }
                TMF_ABORT_TASK_SET
                | TMF_CLEAR_TASK_SET
                | TMF_LOGICAL_UNIT_RESET
                | TMF_TARGET_WARM_RESET
                | TMF_TARGET_COLD_RESET => {
                    self.clear_tasks();
                    TMF_RESP_COMPLETE
                }
                TMF_CLEAR_ACA => TMF_RESP_COMPLETE,
                TMF_TASK_REASSIGN => TMF_RESP_NOT_SUPPORTED,
                _ => TMF_RESP_NOT_SUPPORTED,
            }
        };
        let stat_sn = self.take_stat_sn();
        let response_pdu = tmf_response(itt, stat_sn, self.exp_cmd_sn, self.max_cmd_sn, response);
        self.write_pdu(writer, &response_pdu)?;
        if drain_after {
            self.drain_deferred(writer)?;
        }
        Ok(())
    }

    fn handle_logout(&mut self, pdu: &Pdu, writer: &mut TcpStream) -> io::Result<Flow> {
        if !pdu.data.is_empty() {
            self.send_reject(
                pdu,
                REJECT_INVALID_PDU_FIELD,
                "Logout Request with a data segment",
                writer,
            )?;
            return Ok(Flow::Continue);
        }
        if !self.accept_cmd_sn(pdu) {
            return Ok(Flow::Continue);
        }
        let itt = get_u32(&pdu.bhs, 16);
        let reason = pdu.bhs[1] & 0x7F;
        let (response, close, time2wait, time2retain) = match reason {
            LOGOUT_CLOSE_SESSION | LOGOUT_CLOSE_CONNECTION => {
                let _ = self.backend.flush();
                (LOGOUT_RESP_SUCCESS, true, 0, 0)
            }
            LOGOUT_REMOVE_FOR_RECOVERY => (
                LOGOUT_RESP_RECOVERY_NOT_SUPPORTED,
                false,
                self.params.default_time2wait,
                self.params.default_time2retain,
            ),
            _ => (LOGOUT_RESP_CLEANUP_FAILED, false, 0, 0),
        };
        let stat_sn = self.take_stat_sn();
        let response_pdu = logout_response(
            itt,
            stat_sn,
            self.exp_cmd_sn,
            self.max_cmd_sn,
            response,
            time2wait,
            time2retain,
        );
        self.write_pdu(writer, &response_pdu)?;
        Ok(if close { Flow::Logout } else { Flow::Continue })
    }

    fn send_completion(
        &mut self,
        itt: u32,
        completion: ScsiCompletion,
        writer: &mut TcpStream,
    ) -> io::Result<()> {
        if completion.is_good() && !completion.data_in.is_empty() {
            let mrdsl = self.params.initiator_mrdsl.max(512) as usize;
            let max_burst = self.params.max_burst_length.max(512) as usize;
            let data = completion.data_in;
            let total = data.len();
            let mut offset = 0_usize;
            let mut data_sn = 0_u32;
            while offset < total {
                let sequence_end = offset.saturating_add(max_burst).min(total);
                while offset < sequence_end {
                    let chunk_end = offset.saturating_add(mrdsl).min(sequence_end);
                    let final_sequence_pdu = chunk_end == sequence_end;
                    let final_pdu = chunk_end == total;
                    let mut byte1 = 0_u8;
                    let mut stat_sn = 0_u32;
                    let mut status = 0_u8;
                    let mut residual_flags = 0_u8;
                    let mut residual_count = 0_u32;
                    if final_sequence_pdu {
                        byte1 |= DATA_IN_F;
                    }
                    if final_pdu {
                        residual_flags =
                            completion.residual_flags & (DATA_IN_OVERFLOW | DATA_IN_UNDERFLOW);
                        byte1 |= DATA_IN_STATUS | residual_flags;
                        stat_sn = self.take_stat_sn();
                        status = completion.status;
                        residual_count = completion.residual;
                    }
                    let header = DataInHeader {
                        itt,
                        ttt: RESERVED_TAG,
                        stat_sn,
                        exp_cmd_sn: self.exp_cmd_sn,
                        max_cmd_sn: self.max_cmd_sn,
                        data_sn,
                        buffer_offset: offset as u32,
                        residual_flags,
                        residual_count,
                        status,
                        byte1,
                    };
                    let pdu = scsi_data_in(header, &data[offset..chunk_end]);
                    self.write_pdu(writer, &pdu)?;
                    data_sn = data_sn.wrapping_add(1);
                    offset = chunk_end;
                }
            }
            return Ok(());
        }
        let stat_sn = self.take_stat_sn();
        let sense = completion.sense.as_ref().map(|sense| sense.as_slice());
        let response = scsi_response(
            itt,
            stat_sn,
            self.exp_cmd_sn,
            self.max_cmd_sn,
            0,
            completion.status,
            completion.residual_flags,
            completion.residual,
            0,
            sense,
        );
        self.write_pdu(writer, &response)
    }
}
