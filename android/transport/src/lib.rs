//! Pinned TLS 1.3 server transport for HyperDrive Mobile.
//!
//! The runtime owns a TCP listener, a persistent-capable device identity, the
//! paired-client pin set, one-time pairing offers, and an HDP server session
//! lifecycle layered over `ServerHost`. HDP AUTH is enabled with the proposed
//! TLS-exporter binding whenever `require_auth` is set; the client must derive
//! the same exporter value from the TLS 1.3 connection.

#![forbid(unsafe_code)]

use std::fmt;
use std::io::{self, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use hdp::session::{ServerAuth, SessionState, AUTH_TLS_EXPORTER_LABEL};
use hdp::MessageType;
use hyperdrive_hdp_io::{write_frames, FrameIoError, FrameReader};
use hyperdrive_secure_transport::{
    accept_pairing_connection, DeviceIdentity, PairingAcceptance, PairingError, PairingOffer,
    PairingServer, ServerStream, TlsError, TlsServer,
};
use hyperdrive_server::{HostError, ServerHost};
use subtle::ConstantTimeEq;

const ACCEPT_IDLE_SLEEP: Duration = Duration::from_millis(20);
const SESSION_READ_TIMEOUT: Duration = Duration::from_millis(200);
const SESSION_WRITE_TIMEOUT: Duration = Duration::from_secs(10);
const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(5);

/// A computer identity retained in the server pin set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PairedClient {
    pub fingerprint: [u8; 32],
    pub paired_at_ms: u64,
}

/// Listener configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransportConfig {
    pub bind_addr: SocketAddr,
    pub require_auth: bool,
    pub paired_clients: Vec<PairedClient>,
}

impl Default for TransportConfig {
    fn default() -> Self {
        Self {
            bind_addr: SocketAddr::from(([0, 0, 0, 0], 0)),
            require_auth: true,
            paired_clients: Vec::new(),
        }
    }
}

/// Observable listener/session counters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransportSnapshot {
    pub running: bool,
    pub port: u16,
    pub auth_required: bool,
    pub paired_clients: usize,
    pub pairing_active: bool,
    pub active_sessions: u32,
    pub total_connections: u64,
    pub total_sessions: u64,
    pub total_pairings: u64,
    pub failed_connections: u64,
    pub last_error: Option<String>,
}

/// Transport setup, locking, and runtime errors.
#[derive(Debug)]
pub enum TransportError {
    Io(io::Error),
    Tls(TlsError),
    Pairing(PairingError),
    Host(HostError),
    Frame(FrameIoError),
    RandomFailure,
    InvalidConfiguration(&'static str),
    LockPoisoned,
    ThreadPanicked,
}

impl fmt::Display for TransportError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "transport I/O error: {error}"),
            Self::Tls(error) => write!(formatter, "TLS error: {error}"),
            Self::Pairing(error) => write!(formatter, "pairing error: {error}"),
            Self::Host(error) => write!(formatter, "server host error: {error}"),
            Self::Frame(error) => write!(formatter, "HDP frame error: {error}"),
            Self::RandomFailure => formatter.write_str("system randomness unavailable"),
            Self::InvalidConfiguration(reason) => {
                write!(formatter, "invalid transport configuration: {reason}")
            }
            Self::LockPoisoned => formatter.write_str("transport lock is poisoned"),
            Self::ThreadPanicked => formatter.write_str("transport thread panicked"),
        }
    }
}

impl std::error::Error for TransportError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Tls(error) => Some(error),
            Self::Pairing(error) => Some(error),
            Self::Host(error) => Some(error),
            Self::Frame(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for TransportError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<TlsError> for TransportError {
    fn from(error: TlsError) -> Self {
        Self::Tls(error)
    }
}

impl From<PairingError> for TransportError {
    fn from(error: PairingError) -> Self {
        Self::Pairing(error)
    }
}

impl From<HostError> for TransportError {
    fn from(error: HostError) -> Self {
        Self::Host(error)
    }
}

impl From<FrameIoError> for TransportError {
    fn from(error: FrameIoError) -> Self {
        Self::Frame(error)
    }
}

#[derive(Debug)]
struct PairingState {
    paired: Vec<PairedClient>,
    server: PairingServer,
    active_offer_until_ms: Option<u64>,
}

#[derive(Debug)]
struct Shared {
    identity: Arc<DeviceIdentity>,
    host: Arc<Mutex<ServerHost>>,
    require_auth: bool,
    port: u16,
    stop: AtomicBool,
    running: AtomicBool,
    pairing: Mutex<PairingState>,
    active_sessions: AtomicU32,
    total_connections: AtomicU64,
    total_sessions: AtomicU64,
    total_pairings: AtomicU64,
    failed_connections: AtomicU64,
    last_error: Mutex<Option<String>>,
}

/// Running listener and its accept/session thread.
#[derive(Debug)]
pub struct TransportServer {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl TransportServer {
    /// Binds the listener and starts accepting connections on a background
    /// thread. Only one paired HDP session is served at a time to preserve the
    /// single-writer storage policy.
    pub fn start(
        identity: DeviceIdentity,
        host: Arc<Mutex<ServerHost>>,
        config: TransportConfig,
    ) -> Result<Self, TransportError> {
        let listener = TcpListener::bind(config.bind_addr)?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let shared = Arc::new(Shared {
            identity: Arc::new(identity),
            host,
            require_auth: config.require_auth,
            port,
            stop: AtomicBool::new(false),
            running: AtomicBool::new(true),
            pairing: Mutex::new(PairingState {
                paired: config.paired_clients,
                server: PairingServer::new(),
                active_offer_until_ms: None,
            }),
            active_sessions: AtomicU32::new(0),
            total_connections: AtomicU64::new(0),
            total_sessions: AtomicU64::new(0),
            total_pairings: AtomicU64::new(0),
            failed_connections: AtomicU64::new(0),
            last_error: Mutex::new(None),
        });
        let thread_shared = Arc::clone(&shared);
        let thread = thread::Builder::new()
            .name("hyperdrive-transport".to_owned())
            .spawn(move || accept_loop(listener, thread_shared))?;
        Ok(Self {
            shared,
            thread: Some(thread),
        })
    }

    #[must_use]
    pub fn port(&self) -> u16 {
        self.shared.port
    }

    /// Creates and registers a single-use pairing offer for this listener's
    /// endpoint. `advertised_host` is the address the peer should dial.
    pub fn create_pairing_offer(
        &self,
        advertised_host: &str,
        now_ms: u64,
    ) -> Result<String, TransportError> {
        let endpoint = format_endpoint(advertised_host, self.shared.port);
        let offer = PairingOffer::new(endpoint, *self.shared.identity.fingerprint(), now_ms)?;
        let encoded = offer.encode();
        let expires_at_ms = offer.expires_at_ms();
        let mut state = self
            .shared
            .pairing
            .lock()
            .map_err(|_| TransportError::LockPoisoned)?;
        state.server.register_offer(&offer);
        state.active_offer_until_ms = Some(expires_at_ms);
        Ok(encoded)
    }

    pub fn cancel_pairing_offer(&self) -> Result<(), TransportError> {
        let mut state = self
            .shared
            .pairing
            .lock()
            .map_err(|_| TransportError::LockPoisoned)?;
        state.server = PairingServer::new();
        state.active_offer_until_ms = None;
        Ok(())
    }

    #[must_use]
    pub fn paired_clients(&self) -> Vec<PairedClient> {
        self.shared
            .pairing
            .lock()
            .map(|state| state.paired.clone())
            .unwrap_or_default()
    }

    #[must_use]
    pub fn snapshot(&self) -> TransportSnapshot {
        let now = unix_ms();
        let (paired_clients, pairing_active) = self
            .shared
            .pairing
            .lock()
            .map(|state| {
                (
                    state.paired.len(),
                    state.server.has_active_offer(now)
                        && state
                            .active_offer_until_ms
                            .is_some_and(|until| now <= until),
                )
            })
            .unwrap_or((0, false));
        let last_error = self
            .shared
            .last_error
            .lock()
            .map(|error| error.clone())
            .unwrap_or_else(|_| Some("transport error lock is poisoned".to_owned()));
        TransportSnapshot {
            running: self.shared.running.load(Ordering::Acquire),
            port: self.shared.port,
            auth_required: self.shared.require_auth,
            paired_clients,
            pairing_active,
            active_sessions: self.shared.active_sessions.load(Ordering::Acquire),
            total_connections: self.shared.total_connections.load(Ordering::Acquire),
            total_sessions: self.shared.total_sessions.load(Ordering::Acquire),
            total_pairings: self.shared.total_pairings.load(Ordering::Acquire),
            failed_connections: self.shared.failed_connections.load(Ordering::Acquire),
            last_error,
        }
    }

    pub fn shutdown(&mut self) -> Result<(), TransportError> {
        self.shared.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            if thread.join().is_err() {
                self.shared.running.store(false, Ordering::Release);
                return Err(TransportError::ThreadPanicked);
            }
        }
        self.shared.running.store(false, Ordering::Release);
        Ok(())
    }
}

impl Drop for TransportServer {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

fn accept_loop(listener: TcpListener, shared: Arc<Shared>) {
    while !shared.stop.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((stream, _peer)) => {
                shared.total_connections.fetch_add(1, Ordering::AcqRel);
                // On Windows, sockets accepted from a non-blocking listener
                // inherit non-blocking mode. Session and pairing handlers use
                // blocking I/O with explicit timeouts.
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_nodelay(true);
                if let Err(error) = handle_connection(stream, &shared) {
                    record_error(&shared, error.to_string());
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(ACCEPT_IDLE_SLEEP);
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => {
                record_error(&shared, format!("accept failed: {error}"));
                thread::sleep(ACCEPT_IDLE_SLEEP);
            }
        }
    }
    shared.running.store(false, Ordering::Release);
}

fn handle_connection(stream: TcpStream, shared: &Arc<Shared>) -> Result<(), TransportError> {
    let now = unix_ms();
    let (paired, pairing_active) = {
        let state = shared
            .pairing
            .lock()
            .map_err(|_| TransportError::LockPoisoned)?;
        (state.paired.clone(), state.server.has_active_offer(now))
    };
    let tls_server = if pairing_active {
        TlsServer::new_pairing(&shared.identity)?
    } else if paired.is_empty() {
        shared.failed_connections.fetch_add(1, Ordering::AcqRel);
        record_error(
            shared,
            "no paired computers and no active pairing offer".to_owned(),
        );
        return Ok(());
    } else {
        let pins: Vec<[u8; 32]> = paired.iter().map(|client| client.fingerprint).collect();
        TlsServer::new_pinned_many(&shared.identity, &pins)?
    };
    let mut stream = match tls_server.accept(stream) {
        Ok(stream) => stream,
        Err(error) => {
            shared.failed_connections.fetch_add(1, Ordering::AcqRel);
            return Err(error.into());
        }
    };
    if find_paired(&paired, stream.peer_fingerprint()).is_some() {
        serve_hdp_session(&mut stream, shared)
    } else if pairing_active {
        handle_pairing(&mut stream, shared)
    } else {
        shared.failed_connections.fetch_add(1, Ordering::AcqRel);
        record_error(shared, "unpaired client certificate rejected".to_owned());
        Ok(())
    }
}

fn handle_pairing(stream: &mut ServerStream, shared: &Arc<Shared>) -> Result<(), TransportError> {
    let now = unix_ms();
    let mut state = shared
        .pairing
        .lock()
        .map_err(|_| TransportError::LockPoisoned)?;
    match accept_pairing_connection(stream, &mut state.server, now)? {
        PairingAcceptance::Accepted(device) => {
            if find_paired(&state.paired, &device.computer_fingerprint).is_none() {
                state.paired.push(PairedClient {
                    fingerprint: device.computer_fingerprint,
                    paired_at_ms: device.paired_at_ms,
                });
            }
            state.active_offer_until_ms = None;
            shared.total_pairings.fetch_add(1, Ordering::AcqRel);
        }
        PairingAcceptance::Rejected(status) => {
            shared.failed_connections.fetch_add(1, Ordering::AcqRel);
            if !state.server.has_active_offer(now) {
                state.active_offer_until_ms = None;
            }
            record_error(shared, format!("pairing rejected: {status:?}"));
        }
    }
    Ok(())
}

fn serve_hdp_session(
    stream: &mut ServerStream,
    shared: &Arc<Shared>,
) -> Result<(), TransportError> {
    let _guard = ActiveSessionGuard::enter(shared);
    let result = run_hdp_session(stream, shared);
    if let Ok(mut host) = shared.host.lock() {
        if !host.state().is_terminal() {
            let _ = host.on_transport_lost(unix_ms());
        }
    }
    result
}

fn run_hdp_session(stream: &mut ServerStream, shared: &Arc<Shared>) -> Result<(), TransportError> {
    stream.set_read_timeout(Some(SESSION_READ_TIMEOUT))?;
    stream.set_write_timeout(Some(SESSION_WRITE_TIMEOUT))?;
    let mut reader = FrameReader::new();

    // The first frame selects the association lifecycle. A fresh HELLO starts
    // a new ServerSession (with its own TLS-exporter AUTH challenge); a
    // SESSION_RESET is only accepted when ServerHost already holds a suspended
    // session, so a reconnecting client resumes the existing HDP session and
    // storage state without consuming a new session ID.
    let first = {
        let deadline = Instant::now() + FIRST_FRAME_TIMEOUT;
        loop {
            if shared.stop.load(Ordering::Acquire) {
                return Ok(());
            }
            match reader.read_frame(stream) {
                Ok(Some(frame)) => break frame,
                Ok(None) => return Ok(()),
                Err(FrameIoError::Io(error)) if is_session_read_timeout(&error) => {
                    if Instant::now() >= deadline {
                        record_error(shared, "timed out waiting for first HDP frame".to_owned());
                        return Ok(());
                    }
                    continue;
                }
                Err(error) => {
                    record_error(shared, error.to_string());
                    return Ok(());
                }
            }
        }
    };

    match first.header.message_type {
        MessageType::Hello => {
            let auth = if shared.require_auth {
                let mut key = [0_u8; 32];
                stream.export_keying_material(&mut key, AUTH_TLS_EXPORTER_LABEL, None)?;
                let challenge = random_nonzero_32()?;
                Some(ServerAuth::tls_exporter(key, challenge))
            } else {
                None
            };
            let server_nonce = random_nonzero_16()?;
            let session_id = random_nonzero_u64()?;
            {
                let mut host = shared
                    .host
                    .lock()
                    .map_err(|_| TransportError::LockPoisoned)?;
                host.reset_session(server_nonce, session_id, auth)?;
            }
            shared.total_sessions.fetch_add(1, Ordering::AcqRel);
        }
        MessageType::SessionReset => {
            let resumable = {
                let host = shared
                    .host
                    .lock()
                    .map_err(|_| TransportError::LockPoisoned)?;
                host.state() == SessionState::Suspended
                    && host.session_id() == first.header.session_id
            };
            if !resumable {
                record_error(
                    shared,
                    "SESSION_RESET rejected: no matching suspended HDP session".to_owned(),
                );
                return Ok(());
            }
        }
        other => {
            record_error(shared, format!("unexpected first HDP frame: {other:?}"));
            return Ok(());
        }
    }

    let mut pending_first = Some(first);
    while !shared.stop.load(Ordering::Acquire) {
        let frame = if let Some(frame) = pending_first.take() {
            frame
        } else {
            match reader.read_frame(stream) {
                Ok(Some(frame)) => frame,
                Ok(None) => break,
                Err(FrameIoError::Io(error)) if is_session_read_timeout(&error) => {
                    let (output, state) = {
                        let mut host = shared
                            .host
                            .lock()
                            .map_err(|_| TransportError::LockPoisoned)?;
                        let output = host.poll(unix_ms())?;
                        (output, host.state())
                    };
                    if !output.frames.is_empty() {
                        write_frames(stream, &output.frames)?;
                        stream.flush()?;
                    }
                    if state.is_terminal() {
                        break;
                    }
                    continue;
                }
                Err(error) => {
                    record_error(shared, error.to_string());
                    break;
                }
            }
        };
        let (output, state) = {
            let mut host = shared
                .host
                .lock()
                .map_err(|_| TransportError::LockPoisoned)?;
            match host.on_frame(frame, unix_ms()) {
                Ok(output) => {
                    let state = host.state();
                    (output, state)
                }
                Err(error) => {
                    record_error(shared, error.to_string());
                    break;
                }
            }
        };
        write_frames(stream, &output.frames)?;
        stream.flush()?;
        if state.is_terminal() {
            break;
        }
    }
    Ok(())
}

fn is_session_read_timeout(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}

fn find_paired(paired: &[PairedClient], fingerprint: &[u8; 32]) -> Option<PairedClient> {
    let mut found = None;
    for client in paired {
        if client.fingerprint.ct_eq(fingerprint).unwrap_u8() == 1 {
            found = Some(*client);
        }
    }
    found
}

fn format_endpoint(host: &str, port: u16) -> String {
    let host = host.trim();
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

fn record_error(shared: &Shared, message: String) {
    if let Ok(mut last_error) = shared.last_error.lock() {
        *last_error = Some(message);
    }
}

fn random_nonzero_16() -> Result<[u8; 16], TransportError> {
    random_nonzero::<16>()
}

fn random_nonzero_32() -> Result<[u8; 32], TransportError> {
    random_nonzero::<32>()
}

fn random_nonzero<const N: usize>() -> Result<[u8; N], TransportError> {
    let mut bytes = [0_u8; N];
    loop {
        getrandom::fill(&mut bytes).map_err(|_| TransportError::RandomFailure)?;
        if bytes.iter().any(|byte| *byte != 0) {
            return Ok(bytes);
        }
    }
}

fn random_nonzero_u64() -> Result<u64, TransportError> {
    loop {
        let mut bytes = [0_u8; 8];
        getrandom::fill(&mut bytes).map_err(|_| TransportError::RandomFailure)?;
        let value = u64::from_le_bytes(bytes);
        if value != 0 {
            return Ok(value);
        }
    }
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

struct ActiveSessionGuard {
    shared: Arc<Shared>,
}

impl ActiveSessionGuard {
    fn enter(shared: &Arc<Shared>) -> Self {
        shared.active_sessions.fetch_add(1, Ordering::AcqRel);
        Self {
            shared: Arc::clone(shared),
        }
    }
}

impl Drop for ActiveSessionGuard {
    fn drop(&mut self) {
        self.shared.active_sessions.fetch_sub(1, Ordering::AcqRel);
    }
}
