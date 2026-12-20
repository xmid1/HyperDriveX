//! Blocking Windows-side connection runtime for HyperDrive X.
//!
//! This layer owns a pinned TLS 1.3 client stream, derives the proposed HDP
//! TLS-exporter AUTH key, feeds frames through [`Translator`], and pumps the
//! connection until the current logical operation completes. It is transport
//! and OS-interface agnostic so the same runtime can be called from the
//! Windows service, tests, and future virtual-disk integration.
//!
//! Heartbeats are driven by [`PinnedConnection::maintain`] (and lazily polled
//! before new I/O). When the transport is lost or a heartbeat times out, the
//! HDP session becomes `Suspended` and a later [`PinnedConnection::ensure_ready`]
//! performs a fresh pinned TLS 1.3 connection followed by `SESSION_RESET` and
//! bootstrap (`DEVICE_INFO` + `GET_CAPACITY`). An operation already in flight
//! when the transport fails is failed honestly instead of being reconnected and
//! resubmitted.

#![forbid(unsafe_code)]

use std::fmt;
use std::io::{self, Write as _};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use hdp::session::{
    ClientAuth, ClientConfig, ClientEvent, SessionState, AUTH_TLS_EXPORTER_LABEL,
    REASON_SESSION_CLOSED,
};
use hyperdrive_hdp_io::{write_frame, FrameIoError, FrameReader};
use hyperdrive_secure_transport::{ClientStream, DeviceIdentity, TlsClient, TlsError};
use hyperdrive_translator::{
    OperationResult, ReadyInfo, Translator, TranslatorConfig, TranslatorError, TranslatorEvent,
    TranslatorOutput, WindowsOperation,
};
use zeroize::Zeroizing;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const HANDSHAKE_IO_TIMEOUT: Duration = Duration::from_secs(5);
const SESSION_READ_POLL: Duration = Duration::from_millis(100);
const MAINTAIN_READ_TIMEOUT: Duration = Duration::from_millis(5);
const SESSION_WRITE_TIMEOUT: Duration = Duration::from_secs(10);

/// Configuration for one connection attempt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectionConfig {
    pub translator: TranslatorConfig,
    pub require_auth: bool,
}

impl ConnectionConfig {
    #[must_use]
    pub fn new(client: ClientConfig) -> Self {
        Self {
            translator: TranslatorConfig {
                client,
                max_queued_operations: 16,
            },
            require_auth: true,
        }
    }
}

/// Blocking connection errors.
#[derive(Debug)]
pub enum ConnectionError {
    Io(io::Error),
    InvalidEndpoint,
    Tls(TlsError),
    Frame(FrameIoError),
    Translator(TranslatorError),
    InvalidResponse(&'static str),
    InvalidRequest(&'static str),
    RandomFailure,
    ConnectionClosed,
    HandshakeFailed(TranslatorError),
    ResetRejected(u32),
}

impl fmt::Display for ConnectionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "connection I/O error: {error}"),
            Self::InvalidEndpoint => formatter.write_str("connection endpoint did not resolve"),
            Self::Tls(error) => write!(formatter, "TLS error: {error}"),
            Self::Frame(error) => write!(formatter, "HDP frame error: {error}"),
            Self::Translator(error) => write!(formatter, "translator error: {error}"),
            Self::InvalidResponse(reason) => {
                write!(formatter, "invalid server response: {reason}")
            }
            Self::InvalidRequest(reason) => write!(formatter, "invalid request: {reason}"),
            Self::RandomFailure => formatter.write_str("system randomness unavailable"),
            Self::ConnectionClosed => formatter.write_str("connection closed before completion"),
            Self::HandshakeFailed(error) => {
                write!(formatter, "connection bootstrap failed: {error}")
            }
            Self::ResetRejected(status) => {
                write!(formatter, "SESSION_RESET rejected with status {status}")
            }
        }
    }
}

impl std::error::Error for ConnectionError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Tls(error) => Some(error),
            Self::Frame(error) => Some(error),
            Self::Translator(error) | Self::HandshakeFailed(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for ConnectionError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<TlsError> for ConnectionError {
    fn from(error: TlsError) -> Self {
        Self::Tls(error)
    }
}

impl From<FrameIoError> for ConnectionError {
    fn from(error: FrameIoError) -> Self {
        Self::Frame(error)
    }
}

impl From<TranslatorError> for ConnectionError {
    fn from(error: TranslatorError) -> Self {
        Self::Translator(error)
    }
}

/// Result of one non-blocking maintenance pass over a pinned connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaintenanceOutcome {
    /// Session is active and usable.
    Active,
    /// Transport was lost or a heartbeat timed out; the session can be resumed.
    Suspended,
    /// Session reached a terminal state and cannot be recovered.
    Terminal,
}

#[derive(Debug)]
struct Clock {
    start: Instant,
}

impl Clock {
    fn new() -> Self {
        Self {
            start: Instant::now(),
        }
    }

    fn now_ms(&self) -> u64 {
        u64::try_from(self.start.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}

/// An authenticated, bootstrapped connection to a HyperDrive phone.
#[derive(Debug)]
pub struct PinnedConnection {
    tls_client: TlsClient,
    endpoint: String,
    server_fingerprint: [u8; 32],
    stream: Option<ClientStream>,
    reader: FrameReader,
    translator: Translator,
    clock: Clock,
    last_reset_rejection: Option<u32>,
}

impl PinnedConnection {
    /// Connects to a paired phone, verifies the pinned server certificate,
    /// derives the TLS-exporter AUTH key, and completes HDP bootstrap. The
    /// function returns only after `DEVICE_INFO` and `GET_CAPACITY` are
    /// validated and the translator reports ready.
    pub fn connect(
        identity: &DeviceIdentity,
        server_fingerprint: [u8; 32],
        endpoint: &str,
        config: ConnectionConfig,
    ) -> Result<Self, ConnectionError> {
        let tls_client = TlsClient::new_pinned(identity, server_fingerprint)?;
        let stream = open_pinned_stream(&tls_client, endpoint, server_fingerprint)?;
        let auth = if config.require_auth {
            let mut key = Zeroizing::new([0_u8; 32]);
            stream.export_keying_material(&mut key[..], AUTH_TLS_EXPORTER_LABEL, None)?;
            Some(ClientAuth::tls_exporter(*key))
        } else {
            None
        };
        let translator = Translator::new_with_auth(config.translator, auth)?;
        let clock = Clock::new();
        let mut connection = Self {
            tls_client,
            endpoint: endpoint.to_owned(),
            server_fingerprint,
            stream: Some(stream),
            reader: FrameReader::new(),
            translator,
            clock,
            last_reset_rejection: None,
        };
        let nonce = random_nonce()?;
        let started = match connection
            .translator
            .start(nonce, connection.clock.now_ms())
        {
            Ok(started) => started,
            Err(error) => {
                connection.invalidate_session();
                return Err(error.into());
            }
        };
        let mut events = Vec::new();
        if let Err(error) = connection.handle_output(started, &mut events) {
            connection.invalidate_session();
            return Err(error);
        }
        if let Err(error) = connection.pump_until_ready(&mut events) {
            connection.invalidate_session();
            return Err(error);
        }
        Ok(connection)
    }

    #[must_use]
    pub fn ready_info(&self) -> Option<&ReadyInfo> {
        self.translator.ready_info()
    }

    #[must_use]
    pub fn session_state(&self) -> SessionState {
        self.translator.session_state()
    }

    /// Performs one non-blocking maintenance pass: polls timers (sending
    /// heartbeats when due), reads at most one pending frame with a short
    /// timeout, and reports the resulting lifecycle state. It never reconnects;
    /// suspended connections are resumed lazily by [`Self::ensure_ready`].
    pub fn maintain(&mut self) -> MaintenanceOutcome {
        match self.translator.session_state() {
            SessionState::Active => {
                let now_ms = self.clock.now_ms();
                let mut events = Vec::new();
                match self.translator.poll(now_ms) {
                    Ok(output) => {
                        if self.handle_output(output, &mut events).is_err() {
                            return self.maintenance_outcome();
                        }
                    }
                    Err(_) => {
                        self.handle_transport_lost();
                        return self.maintenance_outcome();
                    }
                }
                if self.translator.session_state() != SessionState::Active {
                    self.drop_stream_if_detached();
                    return self.maintenance_outcome();
                }
                let timeout_set = match self.stream.as_ref() {
                    Some(stream) => stream.set_read_timeout(Some(MAINTAIN_READ_TIMEOUT)).is_ok(),
                    None => false,
                };
                if !timeout_set {
                    self.handle_transport_lost();
                    return self.maintenance_outcome();
                }
                let read_result = self.read_frame_once();
                match read_result {
                    Ok(Some(frame)) => {
                        let _ = self.restore_poll_timeout();
                        let now_ms = self.clock.now_ms();
                        match self.translator.on_frame(frame, now_ms) {
                            Ok(output) => {
                                if self.handle_output(output, &mut events).is_err() {
                                    return self.maintenance_outcome();
                                }
                            }
                            Err(_) => {
                                self.handle_transport_lost();
                            }
                        }
                    }
                    Ok(None) => {
                        self.handle_transport_lost();
                    }
                    Err(FrameIoError::Io(error)) if is_timeout(&error) => {
                        let _ = self.restore_poll_timeout();
                    }
                    Err(_) => {
                        self.handle_transport_lost();
                    }
                }
                self.maintenance_outcome()
            }
            SessionState::Suspended => {
                self.drop_stream_if_detached();
                MaintenanceOutcome::Suspended
            }
            state if state.is_terminal() => {
                self.drop_stream();
                MaintenanceOutcome::Terminal
            }
            _ => MaintenanceOutcome::Suspended,
        }
    }

    /// Ensures the connection has an active, bootstrapped HDP session before
    /// issuing new I/O. An active session polls idle timers first; a suspended
    /// session performs one lazy TCP/TLS reconnect and `SESSION_RESET`
    /// bootstrap. Terminal failures are reported without attempting recovery.
    pub fn ensure_ready(&mut self) -> Result<(), ConnectionError> {
        if self.translator.session_state() == SessionState::Active
            && self.translator.ready_info().is_some()
        {
            if self.stream.is_none() {
                self.invalidate_session();
                return Err(ConnectionError::ConnectionClosed);
            }
            let now_ms = self.clock.now_ms();
            let mut events = Vec::new();
            let output = match self.translator.poll(now_ms) {
                Ok(output) => output,
                Err(error) => {
                    self.invalidate_session();
                    return Err(error.into());
                }
            };
            let write_result = self.handle_output(output, &mut events);
            if self.translator.session_state() == SessionState::Active
                && self.translator.ready_info().is_some()
            {
                write_result?;
                return Ok(());
            }
            if let Err(error) = write_result {
                if self.translator.session_state() != SessionState::Suspended {
                    return Err(error);
                }
            }
        }
        match self.translator.session_state() {
            SessionState::Suspended => self.reconnect_reset(),
            SessionState::Active => {
                self.invalidate_session();
                Err(ConnectionError::ConnectionClosed)
            }
            state if state.is_terminal() => {
                self.drop_stream();
                Err(self.terminal_error())
            }
            _ => {
                self.invalidate_session();
                Err(ConnectionError::ConnectionClosed)
            }
        }
    }

    /// Reads `block_count` blocks starting at `lba`.
    pub fn read(&mut self, lba: u64, block_count: u64) -> Result<Vec<u8>, ConnectionError> {
        match self.submit_and_wait(WindowsOperation::Read { lba, block_count })? {
            OperationResult::Read(data) => Ok(data),
            _ => Err(ConnectionError::InvalidResponse("unexpected read result")),
        }
    }

    /// Writes `data` starting at `lba`. Data must contain whole blocks.
    pub fn write(&mut self, lba: u64, data: Vec<u8>, fua: bool) -> Result<u64, ConnectionError> {
        self.ensure_ready()?;
        let block_size = self
            .ready_info()
            .map(|ready| ready.block_size)
            .ok_or(ConnectionError::ConnectionClosed)?;
        let block_size = usize::try_from(block_size)
            .map_err(|_| ConnectionError::InvalidRequest("block size overflow"))?;
        if block_size == 0 || !data.len().is_multiple_of(block_size) {
            return Err(ConnectionError::InvalidRequest(
                "write data must contain a whole number of blocks",
            ));
        }
        let block_count = u64::try_from(data.len() / block_size)
            .map_err(|_| ConnectionError::InvalidRequest("block count overflow"))?;
        match self.submit_ready_and_wait(WindowsOperation::Write {
            lba,
            block_count,
            fua,
            data,
        })? {
            OperationResult::Write { block_count } => Ok(block_count),
            _ => Err(ConnectionError::InvalidResponse("unexpected write result")),
        }
    }

    /// Flushes prior writes and returns the server's committed sequence.
    pub fn flush(&mut self, transaction_id: u64) -> Result<u64, ConnectionError> {
        match self.submit_and_wait(WindowsOperation::Flush { transaction_id })? {
            OperationResult::Flush { committed_sequence } => Ok(committed_sequence),
            _ => Err(ConnectionError::InvalidResponse("unexpected flush result")),
        }
    }

    /// Deallocates `block_count` blocks starting at `lba`.
    pub fn unmap(&mut self, lba: u64, block_count: u64) -> Result<u64, ConnectionError> {
        match self.submit_and_wait(WindowsOperation::Unmap { lba, block_count })? {
            OperationResult::Unmap { block_count } => Ok(block_count),
            _ => Err(ConnectionError::InvalidResponse("unexpected unmap result")),
        }
    }

    /// Submits one operation and pumps the connection until it completes.
    pub fn submit_and_wait(
        &mut self,
        operation: WindowsOperation,
    ) -> Result<OperationResult, ConnectionError> {
        self.ensure_ready()?;
        self.submit_ready_and_wait(operation)
    }

    fn submit_ready_and_wait(
        &mut self,
        operation: WindowsOperation,
    ) -> Result<OperationResult, ConnectionError> {
        let submitted = self.translator.submit(operation, self.clock.now_ms())?;
        let operation_id = submitted.operation_id;
        let mut events = Vec::new();
        self.handle_output(submitted.output, &mut events)?;
        loop {
            if let Some(completion) = events.iter().find_map(|event| match event {
                TranslatorEvent::Completed(completion)
                    if completion.operation_id == operation_id =>
                {
                    Some(completion.result.clone())
                }
                _ => None,
            }) {
                return match completion {
                    Ok(result) => Ok(result),
                    Err(error) => Err(ConnectionError::Translator(error)),
                };
            }
            if let Some(error) = events.iter().find_map(|event| match event {
                TranslatorEvent::BootstrapFailed(error) => Some(error.clone()),
                _ => None,
            }) {
                return Err(ConnectionError::HandshakeFailed(error));
            }
            match self.translator.session_state() {
                SessionState::Suspended => {
                    self.drop_stream_if_detached();
                    return Err(ConnectionError::Translator(
                        TranslatorError::SessionUnavailable,
                    ));
                }
                state if state.is_terminal() => return Err(self.terminal_error()),
                _ => {}
            }
            let read_result = self.read_frame_once();
            let output = match read_result {
                Ok(Some(frame)) => {
                    let now_ms = self.clock.now_ms();
                    match self.translator.on_frame(frame, now_ms) {
                        Ok(output) => output,
                        Err(error) => {
                            let lost = self.handle_transport_lost();
                            return Err(operation_lost_error(operation_id, &lost, error.into()));
                        }
                    }
                }
                Ok(None) => {
                    let lost = self.handle_transport_lost();
                    return Err(operation_lost_error(
                        operation_id,
                        &lost,
                        ConnectionError::ConnectionClosed,
                    ));
                }
                Err(FrameIoError::Io(error)) if is_timeout(&error) => {
                    let now_ms = self.clock.now_ms();
                    match self.translator.poll(now_ms) {
                        Ok(output) => output,
                        Err(error) => {
                            let lost = self.handle_transport_lost();
                            return Err(operation_lost_error(operation_id, &lost, error.into()));
                        }
                    }
                }
                Err(error) => {
                    let lost = self.handle_transport_lost();
                    return Err(operation_lost_error(operation_id, &lost, error.into()));
                }
            };
            self.handle_output(output, &mut events)?;
        }
    }

    fn reconnect_reset(&mut self) -> Result<(), ConnectionError> {
        match self.translator.session_state() {
            SessionState::Suspended => {}
            state if state.is_terminal() => return Err(self.terminal_error()),
            _ => return Err(ConnectionError::ConnectionClosed),
        }
        self.drop_stream();
        self.last_reset_rejection = None;
        let stream = open_pinned_stream(&self.tls_client, &self.endpoint, self.server_fingerprint)?;
        self.stream = Some(stream);
        self.reader = FrameReader::new();
        let result = self.perform_reset();
        if let Err(error) = result {
            self.invalidate_session();
            return Err(error);
        }
        Ok(())
    }

    fn perform_reset(&mut self) -> Result<(), ConnectionError> {
        let begin = self.translator.begin_reset(self.clock.now_ms())?;
        let mut events = Vec::new();
        self.handle_output(begin, &mut events)?;
        self.pump_until_ready(&mut events)
    }

    fn pump_until_ready(
        &mut self,
        events: &mut Vec<TranslatorEvent>,
    ) -> Result<(), ConnectionError> {
        loop {
            if events
                .iter()
                .any(|event| matches!(event, TranslatorEvent::Ready(_)))
            {
                return Ok(());
            }
            if let Some(error) = events.iter().find_map(|event| match event {
                TranslatorEvent::BootstrapFailed(error) => Some(error.clone()),
                _ => None,
            }) {
                return Err(ConnectionError::HandshakeFailed(error));
            }
            match self.translator.session_state() {
                SessionState::Suspended => {
                    return Err(ConnectionError::HandshakeFailed(
                        TranslatorError::SessionUnavailable,
                    ));
                }
                state if state.is_terminal() => return Err(self.terminal_error()),
                _ => {}
            }
            let output = match self.read_frame_once() {
                Ok(Some(frame)) => {
                    let now_ms = self.clock.now_ms();
                    match self.translator.on_frame(frame, now_ms) {
                        Ok(output) => output,
                        Err(error) => {
                            self.handle_transport_lost();
                            return Err(error.into());
                        }
                    }
                }
                Ok(None) => {
                    self.handle_transport_lost();
                    return Err(ConnectionError::ConnectionClosed);
                }
                Err(FrameIoError::Io(error)) if is_timeout(&error) => {
                    let now_ms = self.clock.now_ms();
                    match self.translator.poll(now_ms) {
                        Ok(output) => output,
                        Err(error) => {
                            self.handle_transport_lost();
                            return Err(error.into());
                        }
                    }
                }
                Err(error) => {
                    self.handle_transport_lost();
                    return Err(error.into());
                }
            };
            self.handle_output(output, events)?;
        }
    }

    fn handle_output(
        &mut self,
        output: TranslatorOutput,
        events: &mut Vec<TranslatorEvent>,
    ) -> Result<(), ConnectionError> {
        for event in &output.client_events {
            if let ClientEvent::ResetRejected { status } = event {
                self.last_reset_rejection = Some(*status);
            }
        }
        events.extend(output.events);
        let write_result = if output.frames.is_empty() {
            Ok(())
        } else if let Some(stream) = self.stream.as_mut() {
            let mut result = Ok(());
            for frame in &output.frames {
                if let Err(error) = write_frame(stream, frame) {
                    result = Err(ConnectionError::Frame(error));
                    break;
                }
            }
            if result.is_ok() {
                if let Err(error) = stream.flush() {
                    result = Err(ConnectionError::Io(error));
                }
            }
            result
        } else {
            Err(ConnectionError::ConnectionClosed)
        };
        if let Err(error) = write_result {
            self.handle_transport_lost();
            return Err(error);
        }
        self.drop_stream_if_detached();
        Ok(())
    }

    fn handle_transport_lost(&mut self) -> TranslatorOutput {
        self.drop_stream();
        let now_ms = self.clock.now_ms();
        self.translator
            .on_transport_lost(now_ms)
            .unwrap_or_default()
    }

    fn invalidate_session(&mut self) {
        self.drop_stream();
        let _ = self
            .translator
            .disconnect(REASON_SESSION_CLOSED, self.clock.now_ms());
    }

    fn drop_stream(&mut self) {
        self.stream = None;
        self.reader = FrameReader::new();
    }

    fn drop_stream_if_detached(&mut self) {
        if matches!(
            self.translator.session_state(),
            SessionState::Suspended | SessionState::Failed | SessionState::Closed
        ) {
            self.drop_stream();
        }
    }

    fn read_frame_once(&mut self) -> Result<Option<hdp::Frame>, FrameIoError> {
        match self.stream.as_mut() {
            Some(stream) => self.reader.read_frame(stream),
            None => Err(FrameIoError::Io(io::Error::new(
                io::ErrorKind::NotConnected,
                "connection stream is closed",
            ))),
        }
    }

    fn restore_poll_timeout(&self) -> io::Result<()> {
        match self.stream.as_ref() {
            Some(stream) => stream.set_read_timeout(Some(SESSION_READ_POLL)),
            None => Ok(()),
        }
    }

    fn maintenance_outcome(&self) -> MaintenanceOutcome {
        match self.translator.session_state() {
            SessionState::Active => MaintenanceOutcome::Active,
            SessionState::Suspended => MaintenanceOutcome::Suspended,
            state if state.is_terminal() => MaintenanceOutcome::Terminal,
            _ => MaintenanceOutcome::Suspended,
        }
    }

    fn terminal_error(&self) -> ConnectionError {
        match self.last_reset_rejection {
            Some(status) => ConnectionError::ResetRejected(status),
            None => ConnectionError::ConnectionClosed,
        }
    }
}

fn operation_lost_error(
    operation_id: u64,
    output: &TranslatorOutput,
    fallback: ConnectionError,
) -> ConnectionError {
    for event in &output.events {
        if let TranslatorEvent::Completed(completion) = event {
            if completion.operation_id == operation_id {
                if let Err(error) = &completion.result {
                    return ConnectionError::Translator(error.clone());
                }
            }
        }
    }
    fallback
}

fn open_pinned_stream(
    tls_client: &TlsClient,
    endpoint: &str,
    server_fingerprint: [u8; 32],
) -> Result<ClientStream, ConnectionError> {
    let tcp = connect_tcp(endpoint)?;
    tcp.set_nodelay(true)?;
    tcp.set_read_timeout(Some(HANDSHAKE_IO_TIMEOUT))?;
    tcp.set_write_timeout(Some(HANDSHAKE_IO_TIMEOUT))?;
    let stream = tls_client.connect(tcp)?;
    if !stream.negotiated_tls13() || stream.peer_fingerprint() != &server_fingerprint {
        return Err(ConnectionError::InvalidResponse(
            "pinned TLS 1.3 peer mismatch",
        ));
    }
    stream.set_read_timeout(Some(SESSION_READ_POLL))?;
    stream.set_write_timeout(Some(SESSION_WRITE_TIMEOUT))?;
    Ok(stream)
}

fn connect_tcp(endpoint: &str) -> Result<TcpStream, ConnectionError> {
    let addresses: Vec<SocketAddr> = endpoint
        .to_socket_addrs()
        .map_err(ConnectionError::Io)?
        .collect();
    if addresses.is_empty() {
        return Err(ConnectionError::InvalidEndpoint);
    }
    let mut last_error = None;
    for address in addresses {
        match TcpStream::connect_timeout(&address, CONNECT_TIMEOUT) {
            Ok(stream) => return Ok(stream),
            Err(error) => last_error = Some(error),
        }
    }
    Err(ConnectionError::Io(last_error.unwrap_or_else(|| {
        io::Error::new(io::ErrorKind::NotFound, "no endpoint address")
    })))
}

fn is_timeout(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}

fn random_nonce() -> Result<[u8; 16], ConnectionError> {
    let mut nonce = [0_u8; 16];
    loop {
        getrandom::fill(&mut nonce).map_err(|_| ConnectionError::RandomFailure)?;
        if nonce.iter().any(|byte| *byte != 0) {
            return Ok(nonce);
        }
    }
}
