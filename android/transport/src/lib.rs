//! Pinned TLS 1.3 server transport for HyperDrive Mobile.
//!
//! The runtime owns a TCP listener, a persistent-capable device identity, the
//! paired-client pin set, one-time pairing offers, and an HDP server session
//! lifecycle layered over `ServerHost`. HDP AUTH is enabled with the proposed
//! TLS-exporter binding whenever `require_auth` is set; the client must derive
//! the same exporter value from the TLS 1.3 connection.
//!
//! Connections are handled by bounded per-connection workers so a stalled TLS
//! handshake, pairing request, or active HDP session cannot stop another peer
//! from pairing or connecting. A session gate still permits only one active HDP
//! session at a time over the single-writer storage host. Pairing offer
//! deadlines and host liveness clocks are based on monotonic `Instant` time.
//! On an unspecified bind address the transport prefers a dual-stack IPv6
//! listener and also binds IPv4 on the same port when available.

#![forbid(unsafe_code)]

use std::fmt;
use std::io::{self, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use hdp::session::{ServerAuth, SessionState, AUTH_TLS_EXPORTER_LABEL};
use hdp::MessageType;
use hyperdrive_hdp_io::{write_frames, FrameIoError, FrameReader};
use hyperdrive_secure_transport::{
    evaluate_pairing_request, read_pairing_request_cancellable, write_pairing_response,
    DeviceIdentity, PairingAcceptance, PairingError, PairingOffer, PairingServer, ServerStream,
    TlsError, TlsServer, PAIRING_MAGIC,
};
use hyperdrive_server::{HostError, ServerHost};
use subtle::ConstantTimeEq;

/// Maximum number of accepted TCP connections handled concurrently.
pub const MAX_CONCURRENT_CONNECTIONS: u32 = 16;
const SESSION_READ_TIMEOUT: Duration = Duration::from_millis(200);
const SESSION_WRITE_TIMEOUT: Duration = Duration::from_secs(10);
const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(5);
const ACCEPT_ERROR_BACKOFF: Duration = Duration::from_millis(20);
const WAKE_CONNECT_TIMEOUT: Duration = Duration::from_millis(500);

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
    pub active_connections: u32,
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

/// Maps monotonic elapsed time onto the caller-supplied epoch used by pairing
/// offers. Wall-clock changes after an offer is registered cannot shorten or
/// extend its lifetime.
#[derive(Clone, Copy, Debug)]
struct OfferClock {
    epoch_ms: u64,
    started_at: Instant,
}

impl OfferClock {
    fn new(epoch_ms: u64) -> Self {
        Self {
            epoch_ms,
            started_at: Instant::now(),
        }
    }

    fn now_ms(&self) -> u64 {
        self.now_at(Instant::now())
    }

    fn now_at(&self, now: Instant) -> u64 {
        let elapsed = now.saturating_duration_since(self.started_at);
        self.epoch_ms.saturating_add(duration_ms(elapsed))
    }
}

#[derive(Debug)]
struct PairingState {
    paired: Vec<PairedClient>,
    server: PairingServer,
    active_offer_until_ms: Option<u64>,
    clock: OfferClock,
}

impl PairingState {
    fn new(paired: Vec<PairedClient>) -> Self {
        Self {
            paired,
            server: PairingServer::new(),
            active_offer_until_ms: None,
            clock: OfferClock::new(0),
        }
    }

    fn now_ms(&self) -> u64 {
        self.clock.now_ms()
    }

    fn pairing_active(&self, now_ms: u64) -> bool {
        self.active_offer_until_ms
            .is_some_and(|until| now_ms <= until)
            && self.server.has_active_offer(now_ms)
    }
}

#[derive(Debug, Default)]
struct ConnectionRegistry {
    streams: std::collections::HashMap<u64, TcpStream>,
    workers: std::collections::HashMap<u64, JoinHandle<()>>,
}

#[derive(Debug)]
struct Shared {
    identity: Arc<DeviceIdentity>,
    host: Arc<Mutex<ServerHost>>,
    require_auth: bool,
    port: u16,
    listener_addrs: Vec<SocketAddr>,
    started_at: Instant,
    stop: AtomicBool,
    running: AtomicBool,
    pairing: Mutex<PairingState>,
    session_gate: Mutex<()>,
    active_connections: AtomicU32,
    next_connection_id: AtomicU64,
    connections: Mutex<ConnectionRegistry>,
    active_sessions: AtomicU32,
    total_connections: AtomicU64,
    total_sessions: AtomicU64,
    total_pairings: AtomicU64,
    failed_connections: AtomicU64,
    last_error: Mutex<Option<String>>,
}

impl Shared {
    fn host_now_ms(&self) -> u64 {
        duration_ms(self.started_at.elapsed())
    }
}

#[derive(Debug)]
struct BoundListeners {
    listeners: Vec<TcpListener>,
    addrs: Vec<SocketAddr>,
    port: u16,
}

/// Running listener and its accept/connection threads.
#[derive(Debug)]
pub struct TransportServer {
    shared: Arc<Shared>,
    accept_threads: Vec<JoinHandle<()>>,
}

impl TransportServer {
    /// Binds the listener and starts accepting connections on background
    /// threads. Only one paired HDP session is served at a time to preserve the
    /// single-writer storage policy, while TLS handshakes and pairing remain
    /// concurrent within the connection cap.
    pub fn start(
        identity: DeviceIdentity,
        host: Arc<Mutex<ServerHost>>,
        config: TransportConfig,
    ) -> Result<Self, TransportError> {
        let BoundListeners {
            listeners,
            addrs: listener_addrs,
            port,
        } = bind_listeners(config.bind_addr)?;
        let shared = Arc::new(Shared {
            identity: Arc::new(identity),
            host,
            require_auth: config.require_auth,
            port,
            listener_addrs,
            started_at: Instant::now(),
            stop: AtomicBool::new(false),
            running: AtomicBool::new(true),
            pairing: Mutex::new(PairingState::new(config.paired_clients)),
            session_gate: Mutex::new(()),
            active_connections: AtomicU32::new(0),
            next_connection_id: AtomicU64::new(1),
            connections: Mutex::new(ConnectionRegistry::default()),
            active_sessions: AtomicU32::new(0),
            total_connections: AtomicU64::new(0),
            total_sessions: AtomicU64::new(0),
            total_pairings: AtomicU64::new(0),
            failed_connections: AtomicU64::new(0),
            last_error: Mutex::new(None),
        });
        let mut accept_threads = Vec::with_capacity(listeners.len());
        for (index, listener) in listeners.into_iter().enumerate() {
            let thread_shared = Arc::clone(&shared);
            let spawned = thread::Builder::new()
                .name(format!("hyperdrive-transport-{index}"))
                .spawn(move || accept_loop(listener, thread_shared));
            match spawned {
                Ok(handle) => accept_threads.push(handle),
                Err(error) => {
                    shared.stop.store(true, Ordering::Release);
                    wake_acceptors(&shared);
                    for handle in accept_threads.drain(..) {
                        let _ = handle.join();
                    }
                    shared.running.store(false, Ordering::Release);
                    return Err(error.into());
                }
            }
        }
        Ok(Self {
            shared,
            accept_threads,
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
        state.clock = OfferClock::new(now_ms);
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
        let (paired_clients, pairing_active) = self
            .shared
            .pairing
            .lock()
            .map(|state| {
                let now_ms = state.now_ms();
                (state.paired.len(), state.pairing_active(now_ms))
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
            active_connections: self.shared.active_connections.load(Ordering::Acquire),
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
        wake_acceptors(&self.shared);
        let mut panicked = false;
        for handle in self.accept_threads.drain(..) {
            if handle.join().is_err() {
                panicked = true;
            }
        }
        shutdown_connections(&self.shared);
        if join_workers(&self.shared) {
            panicked = true;
        }
        self.shared.running.store(false, Ordering::Release);
        if panicked {
            Err(TransportError::ThreadPanicked)
        } else {
            Ok(())
        }
    }
}

impl Drop for TransportServer {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

fn duration_ms(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

fn bind_listeners(bind_addr: SocketAddr) -> io::Result<BoundListeners> {
    if bind_addr.ip().is_unspecified() {
        return bind_wildcard(bind_addr.port());
    }
    let listener = TcpListener::bind(bind_addr)?;
    let local = listener.local_addr()?;
    Ok(BoundListeners {
        port: local.port(),
        addrs: vec![local],
        listeners: vec![listener],
    })
}

fn bind_wildcard(requested_port: u16) -> io::Result<BoundListeners> {
    let v6_addr = SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), requested_port);
    let Ok(v6_listener) = TcpListener::bind(v6_addr) else {
        let v4_listener = TcpListener::bind(SocketAddr::new(
            IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            requested_port,
        ))?;
        let local = v4_listener.local_addr()?;
        return Ok(BoundListeners {
            port: local.port(),
            addrs: vec![local],
            listeners: vec![v4_listener],
        });
    };
    let v6_local = v6_listener.local_addr()?;
    let port = v6_local.port();
    let mut listeners = vec![v6_listener];
    let mut addrs = vec![v6_local];
    if let Ok(v4_listener) =
        TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port))
    {
        if let Ok(v4_local) = v4_listener.local_addr() {
            addrs.push(v4_local);
            listeners.push(v4_listener);
        }
    }
    Ok(BoundListeners {
        listeners,
        addrs,
        port,
    })
}

fn wake_addr(listener_addr: SocketAddr) -> SocketAddr {
    let ip = match listener_addr.ip() {
        IpAddr::V4(ip) if ip.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(ip) if ip.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
        other => other,
    };
    SocketAddr::new(ip, listener_addr.port())
}

fn wake_listener(listener_addr: SocketAddr) {
    let target = wake_addr(listener_addr);
    let _ = TcpStream::connect_timeout(&target, WAKE_CONNECT_TIMEOUT);
}

fn wake_acceptors(shared: &Shared) {
    for addr in &shared.listener_addrs {
        wake_listener(*addr);
    }
}

fn accept_loop(listener: TcpListener, shared: Arc<Shared>) {
    while !shared.stop.load(Ordering::Acquire) {
        prune_finished_workers(&shared);
        match listener.accept() {
            Ok((stream, peer)) => {
                if shared.stop.load(Ordering::Acquire) {
                    let _ = stream.shutdown(Shutdown::Both);
                    break;
                }
                shared.total_connections.fetch_add(1, Ordering::AcqRel);
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_nodelay(true);
                if !reserve_connection_slot(&shared) {
                    shared.failed_connections.fetch_add(1, Ordering::AcqRel);
                    record_error(
                        &shared,
                        "connection limit reached; rejecting connection".to_owned(),
                    );
                    let _ = stream.shutdown(Shutdown::Both);
                    continue;
                }
                let connection_id = shared.next_connection_id.fetch_add(1, Ordering::Relaxed);
                let watcher = match stream.try_clone() {
                    Ok(watcher) => watcher,
                    Err(error) => {
                        release_connection_slot(&shared);
                        shared.failed_connections.fetch_add(1, Ordering::AcqRel);
                        record_error(&shared, format!("connection setup failed: {error}"));
                        let _ = stream.shutdown(Shutdown::Both);
                        continue;
                    }
                };
                let registered = match shared.connections.lock() {
                    Ok(mut connections) => {
                        connections.streams.insert(connection_id, watcher);
                        true
                    }
                    Err(_) => false,
                };
                if !registered {
                    release_connection_slot(&shared);
                    shared.failed_connections.fetch_add(1, Ordering::AcqRel);
                    record_error(&shared, "connection registry lock is poisoned".to_owned());
                    let _ = stream.shutdown(Shutdown::Both);
                    continue;
                }
                let worker_shared = Arc::clone(&shared);
                let spawned = thread::Builder::new()
                    .name(format!("hyperdrive-conn-{connection_id}"))
                    .spawn(move || run_connection(stream, peer, worker_shared, connection_id));
                match spawned {
                    Ok(worker) => {
                        let stored = match shared.connections.lock() {
                            Ok(mut connections) => {
                                connections.workers.insert(connection_id, worker);
                                Ok(())
                            }
                            Err(_) => Err(worker),
                        };
                        if let Err(worker) = stored {
                            record_error(
                                &shared,
                                "connection registry lock is poisoned".to_owned(),
                            );
                            let _ = worker.join();
                        }
                    }
                    Err(error) => {
                        if let Ok(mut connections) = shared.connections.lock() {
                            connections.streams.remove(&connection_id);
                        }
                        release_connection_slot(&shared);
                        shared.failed_connections.fetch_add(1, Ordering::AcqRel);
                        record_error(&shared, format!("connection worker spawn failed: {error}"));
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => {
                if shared.stop.load(Ordering::Acquire) {
                    break;
                }
                record_error(&shared, format!("accept failed: {error}"));
                thread::sleep(ACCEPT_ERROR_BACKOFF);
            }
        }
    }
}

fn reserve_connection_slot(shared: &Shared) -> bool {
    let mut current = shared.active_connections.load(Ordering::Acquire);
    loop {
        if current >= MAX_CONCURRENT_CONNECTIONS {
            return false;
        }
        match shared.active_connections.compare_exchange_weak(
            current,
            current + 1,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => return true,
            Err(actual) => current = actual,
        }
    }
}

fn release_connection_slot(shared: &Shared) {
    shared.active_connections.fetch_sub(1, Ordering::AcqRel);
}

fn prune_finished_workers(shared: &Shared) {
    let finished: Vec<JoinHandle<()>> = match shared.connections.lock() {
        Ok(mut connections) => {
            let mut ready = Vec::new();
            for (id, handle) in &connections.workers {
                if handle.is_finished() {
                    ready.push(*id);
                }
            }
            ready
                .into_iter()
                .filter_map(|id| connections.workers.remove(&id))
                .collect()
        }
        Err(_) => Vec::new(),
    };
    for worker in finished {
        if worker.join().is_err() {
            record_error(shared, "connection worker panicked".to_owned());
        }
    }
}

fn shutdown_connections(shared: &Shared) {
    if let Ok(connections) = shared.connections.lock() {
        for stream in connections.streams.values() {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}

fn join_workers(shared: &Shared) -> bool {
    let workers: Vec<JoinHandle<()>> = match shared.connections.lock() {
        Ok(mut connections) => connections
            .workers
            .drain()
            .map(|(_, handle)| handle)
            .collect(),
        Err(_) => Vec::new(),
    };
    let mut panicked = false;
    for worker in workers {
        if worker.join().is_err() {
            panicked = true;
        }
    }
    panicked
}

fn run_connection(stream: TcpStream, peer: SocketAddr, shared: Arc<Shared>, connection_id: u64) {
    let _guard = ConnectionGuard::new(Arc::clone(&shared), connection_id);
    if let Err(error) = handle_connection(stream, peer, &shared) {
        if !shared.stop.load(Ordering::Acquire) {
            record_error(&shared, error.to_string());
        }
    }
}

fn handle_connection(
    stream: TcpStream,
    peer: SocketAddr,
    shared: &Arc<Shared>,
) -> Result<(), TransportError> {
    let (paired, pairing_active) = {
        let state = shared
            .pairing
            .lock()
            .map_err(|_| TransportError::LockPoisoned)?;
        let now_ms = state.now_ms();
        (state.paired.clone(), state.pairing_active(now_ms))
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
    let mut stream =
        match tls_server.accept_cancellable(stream, || shared.stop.load(Ordering::Acquire)) {
            Ok(stream) => stream,
            Err(error) => {
                if !shared.stop.load(Ordering::Acquire) {
                    shared.failed_connections.fetch_add(1, Ordering::AcqRel);
                }
                return Err(error.into());
            }
        };
    let peer_fingerprint = *stream.peer_fingerprint();
    let peer_paired = find_paired(&paired, &peer_fingerprint).is_some();
    if pairing_active {
        if peer_paired {
            // A computer that is already paired may still have a pairing offer
            // created for it after reinstall/re-pair. Inspect the first
            // decrypted bytes instead of assuming every paired certificate is
            // an HDP session; otherwise its pairing request is misread as a
            // bad HDP frame and the socket closes without a pairing response.
            let mut prefix = [0_u8; 4];
            stream.read_prefix_cancellable(&mut prefix, || shared.stop.load(Ordering::Acquire))?;
            if &prefix == PAIRING_MAGIC {
                handle_pairing(&mut stream, peer, shared)
            } else {
                serve_hdp_session(&mut stream, shared)
            }
        } else {
            handle_pairing(&mut stream, peer, shared)
        }
    } else if peer_paired {
        serve_hdp_session(&mut stream, shared)
    } else {
        shared.failed_connections.fetch_add(1, Ordering::AcqRel);
        record_error(shared, "unpaired client certificate rejected".to_owned());
        Ok(())
    }
}

fn handle_pairing(
    stream: &mut ServerStream,
    peer: SocketAddr,
    shared: &Arc<Shared>,
) -> Result<(), TransportError> {
    // Read the request outside the pairing lock so a stalled peer cannot block
    // another pairing attempt or status snapshot.
    let request = read_pairing_request_cancellable(stream, || shared.stop.load(Ordering::Acquire))?;
    let peer_fingerprint = *stream.peer_fingerprint();
    let acceptance = {
        let mut state = shared
            .pairing
            .lock()
            .map_err(|_| TransportError::LockPoisoned)?;
        let now_ms = state.now_ms();
        let acceptance = evaluate_pairing_request(
            &mut state.server,
            peer.ip(),
            peer_fingerprint,
            now_ms,
            request,
        );
        match &acceptance {
            PairingAcceptance::Accepted(device) => {
                if find_paired(&state.paired, &device.computer_fingerprint).is_none() {
                    state.paired.push(PairedClient {
                        fingerprint: device.computer_fingerprint,
                        paired_at_ms: device.paired_at_ms,
                    });
                }
                state.active_offer_until_ms = None;
            }
            PairingAcceptance::Rejected(_) => {
                if !state.server.has_active_offer(now_ms) {
                    state.active_offer_until_ms = None;
                }
            }
        }
        acceptance
    };
    match &acceptance {
        PairingAcceptance::Accepted(_) => {
            shared.total_pairings.fetch_add(1, Ordering::AcqRel);
        }
        PairingAcceptance::Rejected(status) => {
            shared.failed_connections.fetch_add(1, Ordering::AcqRel);
            record_error(shared, format!("pairing rejected: {status:?}"));
        }
    }
    write_pairing_response(stream, &acceptance)?;
    Ok(())
}

fn serve_hdp_session(
    stream: &mut ServerStream,
    shared: &Arc<Shared>,
) -> Result<(), TransportError> {
    let _session_gate = shared
        .session_gate
        .lock()
        .map_err(|_| TransportError::LockPoisoned)?;
    if shared.stop.load(Ordering::Acquire) {
        return Ok(());
    }
    let _guard = ActiveSessionGuard::enter(shared);
    let result = run_hdp_session(stream, shared);
    if let Ok(mut host) = shared.host.lock() {
        if !host.state().is_terminal() {
            let _ = host.on_transport_lost(shared.host_now_ms());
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
                        let output = host.poll(shared.host_now_ms())?;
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
            match host.on_frame(frame, shared.host_now_ms()) {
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

#[derive(Debug)]
struct ConnectionGuard {
    shared: Arc<Shared>,
    connection_id: u64,
}

impl ConnectionGuard {
    fn new(shared: Arc<Shared>, connection_id: u64) -> Self {
        Self {
            shared,
            connection_id,
        }
    }
}

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        if let Ok(mut connections) = self.shared.connections.lock() {
            connections.streams.remove(&self.connection_id);
        }
        release_connection_slot(&self.shared);
    }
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

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

    use hyperdrive_secure_transport::PAIRING_TTL_MS;

    use super::*;

    #[test]
    fn offer_clock_maps_monotonic_elapsed_to_offer_epoch() {
        let base = Instant::now();
        let clock = OfferClock {
            epoch_ms: 1_700_000_000_000,
            started_at: base,
        };
        assert_eq!(clock.now_at(base), 1_700_000_000_000);
        assert_eq!(
            clock.now_at(base + Duration::from_millis(1234)),
            1_700_000_001_234
        );
        let saturated = OfferClock {
            epoch_ms: u64::MAX - 1,
            started_at: base,
        };
        assert_eq!(saturated.now_at(base + Duration::from_millis(10)), u64::MAX);
    }

    #[test]
    fn offer_clock_expires_pairing_offer_by_monotonic_elapsed() {
        let anchor_ms = 2_000_000_u64;
        let offer = PairingOffer::new("127.0.0.1:9", [0x44; 32], anchor_ms).expect("offer");
        let expires_at_ms = offer.expires_at_ms();
        let base = Instant::now();
        let clock = OfferClock {
            epoch_ms: anchor_ms,
            started_at: base,
        };
        let mut server = PairingServer::new();
        server.register_offer(&offer);
        let before = clock.now_at(base + Duration::from_millis(PAIRING_TTL_MS - 1));
        assert!(server.has_active_offer(before));
        let after = clock.now_at(base + Duration::from_millis(PAIRING_TTL_MS + 1));
        assert_eq!(after, expires_at_ms + 1);
        assert!(!server.has_active_offer(after));
        let result = server.accept(
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            offer.token(),
            [0x55; 32],
            after,
        );
        assert!(matches!(result, Err(PairingError::Expired)));
    }

    #[test]
    fn wake_addr_targets_loopback_for_unspecified_bind_addresses() {
        assert_eq!(
            wake_addr(SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 4000)),
            SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 4000)
        );
        assert_eq!(
            wake_addr(SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 4001)),
            SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), 4001)
        );
        let explicit = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 10)), 4002);
        assert_eq!(wake_addr(explicit), explicit);
    }
}
