//! Loopback TCP control server for the desktop app and diagnostics.
//!
//! Each connection authenticates with the 64-character hex token stored in
//! `control.token` (constant-time comparison) before exchanging bounded
//! newline-delimited JSON [`ControlRequest`] / [`ControlResponse`] messages.
//! The listener only binds loopback addresses, bounds concurrent connection
//! handler threads, and rate-limits invalid tokens per peer IP and globally.

use std::collections::HashMap;
use std::fmt;
use std::io::{BufReader, BufWriter, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use hyperdrive_control_api::{
    read_json_line, read_json_message, write_json_line, ApiError, AuthRequest, AuthResponse,
    ControlRequest, ControlResponse, FramingError, MAX_AUTH_LINE_BYTES, MAX_CONTROL_LINE_BYTES,
};
use subtle::ConstantTimeEq;

use crate::error::ServiceError;
use crate::runtime::Runtime;

const ACCEPT_POLL_INTERVAL: Duration = Duration::from_millis(40);
const AUTH_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECTION_TIMEOUT: Duration = Duration::from_secs(120);
const REJECT_WRITE_TIMEOUT: Duration = Duration::from_millis(100);
const SERVICE_NAME: &str = "hyperdrive-service";

/// Default concurrent control connection limit (each connection owns one
/// handler thread).
pub const DEFAULT_MAX_CONTROL_CONNECTIONS: usize = 16;
/// Default invalid-token attempt budget per peer IP per failure window.
pub const DEFAULT_AUTH_FAILURE_LIMIT: u32 = 5;
/// Default invalid-token attempt budget across all peers per failure window.
pub const DEFAULT_GLOBAL_AUTH_FAILURE_LIMIT: u32 = 32;
/// Default invalid-token failure window.
pub const DEFAULT_AUTH_FAILURE_WINDOW: Duration = Duration::from_secs(60);
/// Default maximum peer buckets retained by the invalid-token limiter.
pub const DEFAULT_MAX_TRACKED_AUTH_PEERS: usize = 64;

/// Tunable limits for [`ControlServer`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControlServerConfig {
    /// Maximum concurrent control connections (and handler threads).
    pub max_connections: usize,
    /// Invalid-token failures allowed per peer IP within `auth_failure_window`.
    pub auth_failure_limit: u32,
    /// Invalid-token failures allowed across all peers within the window.
    pub global_auth_failure_limit: u32,
    /// Fixed window after the first failure before the budget resets.
    pub auth_failure_window: Duration,
    /// Maximum number of peer failure buckets kept in memory.
    pub max_tracked_auth_peers: usize,
}

impl Default for ControlServerConfig {
    fn default() -> Self {
        Self {
            max_connections: DEFAULT_MAX_CONTROL_CONNECTIONS,
            auth_failure_limit: DEFAULT_AUTH_FAILURE_LIMIT,
            global_auth_failure_limit: DEFAULT_GLOBAL_AUTH_FAILURE_LIMIT,
            auth_failure_window: DEFAULT_AUTH_FAILURE_WINDOW,
            max_tracked_auth_peers: DEFAULT_MAX_TRACKED_AUTH_PEERS,
        }
    }
}

impl ControlServerConfig {
    fn validate(&self) -> Result<(), ServiceError> {
        if self.max_connections == 0 {
            return Err(ServiceError::Config(
                "control max_connections must be at least 1".to_owned(),
            ));
        }
        if self.auth_failure_limit == 0 {
            return Err(ServiceError::Config(
                "control auth_failure_limit must be at least 1".to_owned(),
            ));
        }
        if self.global_auth_failure_limit == 0 {
            return Err(ServiceError::Config(
                "control global_auth_failure_limit must be at least 1".to_owned(),
            ));
        }
        if self.auth_failure_window.is_zero() {
            return Err(ServiceError::Config(
                "control auth_failure_window must be greater than zero".to_owned(),
            ));
        }
        if self.max_tracked_auth_peers == 0 {
            return Err(ServiceError::Config(
                "control max_tracked_auth_peers must be at least 1".to_owned(),
            ));
        }
        Ok(())
    }
}

/// Running control listener.
pub struct ControlServer {
    bound_addr: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl fmt::Debug for ControlServer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ControlServer")
            .field("bound_addr", &self.bound_addr)
            .finish_non_exhaustive()
    }
}

impl ControlServer {
    /// Binds `addr` and starts the accept loop with the default limits.
    ///
    /// `addr` must be a loopback socket address; non-loopback addresses are
    /// rejected with [`ServiceError::Config`] before any bind is attempted.
    /// The `stop` flag is shared with the caller; setting it to `true` makes
    /// the server stop accepting within about one poll interval.
    pub fn start(
        runtime: Arc<Runtime>,
        addr: SocketAddr,
        stop: Arc<AtomicBool>,
    ) -> Result<Self, ServiceError> {
        Self::start_with_config(runtime, addr, stop, ControlServerConfig::default())
    }

    /// Binds `addr` and starts the accept loop with explicit limits.
    ///
    /// `addr` must be a loopback socket address and `config` must pass
    /// validation; both checks happen before any socket bind or thread spawn.
    pub fn start_with_config(
        runtime: Arc<Runtime>,
        addr: SocketAddr,
        stop: Arc<AtomicBool>,
        config: ControlServerConfig,
    ) -> Result<Self, ServiceError> {
        validate_bind_addr(addr)?;
        config.validate()?;
        let listener = TcpListener::bind(addr)?;
        listener.set_nonblocking(true)?;
        let bound_addr = listener.local_addr()?;
        runtime.set_control_addr(bound_addr.to_string());
        let thread_stop = Arc::clone(&stop);
        let thread_runtime = Arc::clone(&runtime);
        let auth_limiter = Arc::new(AuthRateLimiter::new(&config));
        let max_connections = config.max_connections;
        let thread = thread::Builder::new()
            .name("hyperdrive-control".to_owned())
            .spawn(move || {
                accept_loop(
                    listener,
                    thread_runtime,
                    thread_stop,
                    max_connections,
                    auth_limiter,
                );
            })
            .map_err(|error| ServiceError::Internal(format!("spawn control thread: {error}")))?;
        runtime
            .logger()
            .info(format!("control API listening on {bound_addr}"));
        Ok(Self {
            bound_addr,
            stop,
            thread: Some(thread),
        })
    }

    #[must_use]
    pub fn bound_addr(&self) -> SocketAddr {
        self.bound_addr
    }

    /// Signals the accept loop to stop and waits for it to finish. Active
    /// client handler threads exit on their next read timeout or request.
    pub fn shutdown(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for ControlServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn validate_bind_addr(addr: SocketAddr) -> Result<(), ServiceError> {
    if !addr.ip().is_loopback() {
        return Err(ServiceError::Config(format!(
            "control bind address {addr} must be a loopback address"
        )));
    }
    Ok(())
}

fn accept_loop(
    listener: TcpListener,
    runtime: Arc<Runtime>,
    stop: Arc<AtomicBool>,
    max_connections: usize,
    auth_limiter: Arc<AuthRateLimiter>,
) {
    let active_connections = Arc::new(AtomicUsize::new(0));
    while !stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, peer)) => {
                // On Windows, sockets accepted from a non-blocking listener
                // inherit non-blocking mode; each client handler uses blocking
                // I/O with explicit timeouts.
                if let Err(error) = stream.set_nonblocking(false) {
                    runtime
                        .logger()
                        .warn(format!("control client {peer} setup failed: {error}"));
                    continue;
                }
                let Some(permit) =
                    ConnectionPermit::try_acquire(Arc::clone(&active_connections), max_connections)
                else {
                    reject_saturated(stream);
                    continue;
                };
                let client_runtime = Arc::clone(&runtime);
                let client_stop = Arc::clone(&stop);
                let client_limiter = Arc::clone(&auth_limiter);
                let spawned = thread::Builder::new()
                    .name("hyperdrive-control-client".to_owned())
                    .spawn(move || {
                        let _permit = permit;
                        handle_connection(
                            stream,
                            peer,
                            client_runtime,
                            client_stop,
                            client_limiter,
                        );
                    });
                if let Err(error) = spawned {
                    runtime.logger().warn(format!(
                        "could not spawn handler for control client {peer}: {error}"
                    ));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(ACCEPT_POLL_INTERVAL);
            }
            Err(error) => {
                runtime
                    .logger()
                    .warn(format!("control accept error: {error}"));
                thread::sleep(ACCEPT_POLL_INTERVAL);
            }
        }
    }
}

fn reject_saturated(mut stream: TcpStream) {
    let _ = stream.set_write_timeout(Some(REJECT_WRITE_TIMEOUT));
    let response = AuthResponse {
        ok: false,
        service: None,
        version: None,
        error: Some("control server busy: too many concurrent connections".to_owned()),
    };
    let mut writer = BufWriter::new(&mut stream);
    let _ = write_json_line(&mut writer, &response);
}

struct ConnectionPermit {
    active: Arc<AtomicUsize>,
}

impl ConnectionPermit {
    fn try_acquire(active: Arc<AtomicUsize>, limit: usize) -> Option<Self> {
        let mut current = active.load(Ordering::Acquire);
        loop {
            if current >= limit {
                return None;
            }
            match active.compare_exchange_weak(
                current,
                current.saturating_add(1),
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Some(Self { active }),
                Err(actual) => current = actual,
            }
        }
    }
}

impl Drop for ConnectionPermit {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FailureOutcome {
    /// The failure was recorded within the current window budget.
    Recorded,
    /// The peer or global failure budget for the current window is exhausted;
    /// this attempt was not counted and the window was not extended.
    RateLimited,
}

#[derive(Clone, Copy, Debug, Default)]
struct FailureWindow {
    failures: u32,
    window_start: Option<Instant>,
}

impl FailureWindow {
    fn is_limited(&self, limit: u32, now: Instant, window: Duration) -> bool {
        self.window_start.is_some_and(|start| {
            now.saturating_duration_since(start) < window && self.failures >= limit
        })
    }

    fn is_expired(&self, now: Instant, window: Duration) -> bool {
        self.window_start
            .is_none_or(|start| now.saturating_duration_since(start) >= window)
    }

    fn record(&mut self, now: Instant, window: Duration) {
        if self
            .window_start
            .is_some_and(|start| now.saturating_duration_since(start) < window)
        {
            self.failures = self.failures.saturating_add(1);
        } else {
            self.window_start = Some(now);
            self.failures = 1;
        }
    }
}

#[derive(Debug, Default)]
struct AuthLimiterState {
    peers: HashMap<IpAddr, FailureWindow>,
    global: FailureWindow,
}

impl AuthLimiterState {
    fn evict_oldest(&mut self) {
        let oldest = self
            .peers
            .iter()
            .min_by_key(|(_, bucket)| bucket.window_start)
            .map(|(peer, _)| *peer);
        if let Some(peer) = oldest {
            self.peers.remove(&peer);
        }
    }
}

#[derive(Debug)]
struct AuthRateLimiter {
    peer_limit: u32,
    global_limit: u32,
    window: Duration,
    max_tracked_peers: usize,
    state: Mutex<AuthLimiterState>,
}

impl AuthRateLimiter {
    fn new(config: &ControlServerConfig) -> Self {
        Self {
            peer_limit: config.auth_failure_limit,
            global_limit: config.global_auth_failure_limit,
            window: config.auth_failure_window,
            max_tracked_peers: config.max_tracked_auth_peers,
            state: Mutex::new(AuthLimiterState::default()),
        }
    }

    fn lock_state(&self) -> MutexGuard<'_, AuthLimiterState> {
        match self.state.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    fn record_failure(&self, peer: IpAddr, now: Instant) -> FailureOutcome {
        let mut state = self.lock_state();
        let peer_limited = state
            .peers
            .get(&peer)
            .is_some_and(|bucket| bucket.is_limited(self.peer_limit, now, self.window));
        let global_limited = state.global.is_limited(self.global_limit, now, self.window);
        if peer_limited || global_limited {
            return FailureOutcome::RateLimited;
        }

        state
            .peers
            .retain(|_, bucket| !bucket.is_expired(now, self.window));
        if let Some(bucket) = state.peers.get_mut(&peer) {
            bucket.record(now, self.window);
        } else {
            if state.peers.len() >= self.max_tracked_peers {
                state.evict_oldest();
            }
            let mut bucket = FailureWindow::default();
            bucket.record(now, self.window);
            state.peers.insert(peer, bucket);
        }
        state.global.record(now, self.window);
        FailureOutcome::Recorded
    }
}

fn handle_connection(
    stream: TcpStream,
    peer: SocketAddr,
    runtime: Arc<Runtime>,
    stop: Arc<AtomicBool>,
    auth_limiter: Arc<AuthRateLimiter>,
) {
    if let Err(error) = serve_connection(stream, peer, &runtime, &stop, &auth_limiter) {
        match error {
            FramingError::ConnectionClosed => {}
            other => runtime
                .logger()
                .warn(format!("control client error: {other}")),
        }
    }
}

fn serve_connection(
    stream: TcpStream,
    peer: SocketAddr,
    runtime: &Runtime,
    stop: &AtomicBool,
    auth_limiter: &AuthRateLimiter,
) -> Result<(), FramingError> {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(AUTH_TIMEOUT));
    let _ = stream.set_write_timeout(Some(AUTH_TIMEOUT));
    let mut writer = BufWriter::new(stream.try_clone()?);
    let mut reader = BufReader::new(stream);

    let auth_bytes = read_json_line(&mut reader, MAX_AUTH_LINE_BYTES)?;
    let auth: AuthRequest = match serde_json::from_slice(&auth_bytes) {
        Ok(auth) => auth,
        Err(_) => {
            let response = AuthResponse {
                ok: false,
                service: None,
                version: None,
                error: Some("malformed authentication request".to_owned()),
            };
            let _ = write_json_line(&mut writer, &response);
            return Ok(());
        }
    };
    if !tokens_match(&auth.token, runtime.control_token()) {
        let outcome = auth_limiter.record_failure(peer.ip(), Instant::now());
        let message = match outcome {
            FailureOutcome::Recorded => {
                runtime.logger().warn("control authentication rejected");
                "invalid control token"
            }
            FailureOutcome::RateLimited => "too many failed authentication attempts; retry later",
        };
        let response = AuthResponse {
            ok: false,
            service: None,
            version: None,
            error: Some(message.to_owned()),
        };
        let _ = write_json_line(&mut writer, &response);
        return Ok(());
    }
    let accepted = AuthResponse {
        ok: true,
        service: Some(SERVICE_NAME.to_owned()),
        version: Some(env!("CARGO_PKG_VERSION").to_owned()),
        error: None,
    };
    write_json_line(&mut writer, &accepted)?;

    let _ = reader.get_ref().set_read_timeout(Some(CONNECTION_TIMEOUT));
    let _ = writer.get_ref().set_write_timeout(Some(CONNECTION_TIMEOUT));

    while !stop.load(Ordering::SeqCst) {
        let line = match read_json_line(&mut reader, MAX_CONTROL_LINE_BYTES) {
            Ok(line) => line,
            Err(FramingError::ConnectionClosed) => return Ok(()),
            Err(FramingError::LineTooLarge(limit)) => {
                let response = ControlResponse {
                    id: 0,
                    ok: false,
                    result: None,
                    error: Some(ApiError::new(
                        "invalid_request",
                        format!("control request exceeds {limit} bytes"),
                    )),
                };
                let _ = write_json_line(&mut writer, &response);
                return Ok(());
            }
            Err(other) => return Err(other),
        };
        let request: ControlRequest = match serde_json::from_slice(&line) {
            Ok(request) => request,
            Err(error) => {
                let response = ControlResponse {
                    id: 0,
                    ok: false,
                    result: None,
                    error: Some(ApiError::new(
                        "invalid_request",
                        format!("malformed control request: {error}"),
                    )),
                };
                write_json_line(&mut writer, &response)?;
                continue;
            }
        };
        let response = match runtime.execute_command(request.command) {
            Ok(result) => ControlResponse {
                id: request.id,
                ok: true,
                result: Some(result),
                error: None,
            },
            Err(error) => {
                if error.code() != "wrong_credentials" && error.code() != "invalid_request" {
                    runtime
                        .logger()
                        .warn(format!("control command failed: {}", error.code()));
                }
                ControlResponse {
                    id: request.id,
                    ok: false,
                    result: None,
                    error: Some(error.to_api_error()),
                }
            }
        };
        write_json_line(&mut writer, &response)?;
        writer.flush()?;
    }
    Ok(())
}

fn tokens_match(provided: &str, expected: &str) -> bool {
    let provided = provided.trim().as_bytes();
    let expected = expected.as_bytes();
    if provided.len() != expected.len() {
        return false;
    }
    bool::from(provided.ct_eq(expected))
}

// Keep `read_json_message` referenced for typed framing in tests/diagnostics.
#[allow(dead_code)]
fn _assert_typed_reader<R: std::io::BufRead, T: serde::de::DeserializeOwned>(
    reader: &mut R,
) -> Result<T, FramingError> {
    read_json_message(reader, MAX_AUTH_LINE_BYTES)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use std::net::Ipv4Addr;

    fn peer(last: u8) -> IpAddr {
        IpAddr::V4(Ipv4Addr::new(127, 0, 0, last))
    }

    #[test]
    fn validate_bind_addr_accepts_only_loopback() {
        for addr in ["127.0.0.1:47610", "127.8.9.10:1", "[::1]:47610"] {
            let parsed: SocketAddr = addr.parse().unwrap();
            validate_bind_addr(parsed).unwrap();
        }
        for addr in [
            "0.0.0.0:47610",
            "[::]:47610",
            "192.168.1.10:47610",
            "[2001:db8::1]:47610",
        ] {
            let parsed: SocketAddr = addr.parse().unwrap();
            let error = validate_bind_addr(parsed).unwrap_err();
            assert!(matches!(error, ServiceError::Config(_)));
            assert_eq!(error.code(), "config_error");
            assert!(error.to_string().contains("loopback"));
        }
    }

    #[test]
    fn config_validation_rejects_zero_limits() {
        let invalid = [
            ControlServerConfig {
                max_connections: 0,
                ..ControlServerConfig::default()
            },
            ControlServerConfig {
                auth_failure_limit: 0,
                ..ControlServerConfig::default()
            },
            ControlServerConfig {
                global_auth_failure_limit: 0,
                ..ControlServerConfig::default()
            },
            ControlServerConfig {
                auth_failure_window: Duration::ZERO,
                ..ControlServerConfig::default()
            },
            ControlServerConfig {
                max_tracked_auth_peers: 0,
                ..ControlServerConfig::default()
            },
        ];
        for config in invalid {
            assert!(matches!(config.validate(), Err(ServiceError::Config(_))));
        }
        assert!(ControlServerConfig::default().validate().is_ok());
    }

    #[test]
    fn peer_failures_are_rate_limited_and_recover_after_window() {
        let limiter = AuthRateLimiter::new(&ControlServerConfig {
            auth_failure_limit: 3,
            global_auth_failure_limit: 100,
            auth_failure_window: Duration::from_secs(60),
            max_tracked_auth_peers: 8,
            ..ControlServerConfig::default()
        });
        let start = Instant::now();
        let blocked = peer(1);
        let other = peer(2);
        assert_eq!(
            limiter.record_failure(blocked, start),
            FailureOutcome::Recorded
        );
        assert_eq!(
            limiter.record_failure(blocked, start + Duration::from_secs(1)),
            FailureOutcome::Recorded
        );
        assert_eq!(
            limiter.record_failure(blocked, start + Duration::from_secs(2)),
            FailureOutcome::Recorded
        );
        assert_eq!(
            limiter.record_failure(blocked, start + Duration::from_secs(3)),
            FailureOutcome::RateLimited
        );
        // Other peers keep their own budget while this peer is limited.
        assert_eq!(
            limiter.record_failure(other, start + Duration::from_secs(3)),
            FailureOutcome::Recorded
        );
        assert_eq!(
            limiter.record_failure(blocked, start + Duration::from_secs(59)),
            FailureOutcome::RateLimited
        );
        // Exactly one window after the first failure the budget resets.
        assert_eq!(
            limiter.record_failure(blocked, start + Duration::from_secs(60)),
            FailureOutcome::Recorded
        );
        assert_eq!(
            limiter.record_failure(blocked, start + Duration::from_secs(61)),
            FailureOutcome::Recorded
        );
    }

    #[test]
    fn global_failure_limit_is_shared_across_peers_and_recovers() {
        let limiter = AuthRateLimiter::new(&ControlServerConfig {
            auth_failure_limit: 5,
            global_auth_failure_limit: 3,
            auth_failure_window: Duration::from_secs(30),
            max_tracked_auth_peers: 8,
            ..ControlServerConfig::default()
        });
        let start = Instant::now();
        for offset in 0..3 {
            assert_eq!(
                limiter.record_failure(peer(1), start + Duration::from_secs(offset)),
                FailureOutcome::Recorded
            );
        }
        assert_eq!(
            limiter.record_failure(peer(2), start + Duration::from_secs(3)),
            FailureOutcome::RateLimited
        );
        assert_eq!(
            limiter.record_failure(peer(3), start + Duration::from_secs(4)),
            FailureOutcome::RateLimited
        );
        assert_eq!(
            limiter.record_failure(peer(2), start + Duration::from_secs(30)),
            FailureOutcome::Recorded
        );
    }

    #[test]
    fn tracked_peers_are_bounded_and_expired_entries_pruned() {
        let limiter = AuthRateLimiter::new(&ControlServerConfig {
            auth_failure_limit: 5,
            global_auth_failure_limit: 100,
            auth_failure_window: Duration::from_secs(10),
            max_tracked_auth_peers: 2,
            ..ControlServerConfig::default()
        });
        let start = Instant::now();
        for index in 1..=5 {
            assert_eq!(
                limiter
                    .record_failure(peer(index), start + Duration::from_millis(u64::from(index))),
                FailureOutcome::Recorded
            );
            assert!(limiter.lock_state().peers.len() <= 2);
        }
        assert_eq!(
            limiter.record_failure(peer(9), start + Duration::from_secs(11)),
            FailureOutcome::Recorded
        );
        let state = limiter.lock_state();
        assert_eq!(state.peers.len(), 1);
        assert!(state.peers.contains_key(&peer(9)));
    }
}
