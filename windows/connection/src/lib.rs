//! Blocking Windows-side connection runtime for HyperDrive X.
//!
//! This layer owns a pinned TLS 1.3 client stream, derives the proposed HDP
//! TLS-exporter AUTH key, feeds frames through [`Translator`], and pumps the
//! connection until the current logical operation completes. It is transport
//! and OS-interface agnostic so the same runtime can be called from the
//! Windows service, tests, and future virtual-disk integration.

#![forbid(unsafe_code)]

use std::fmt;
use std::io;
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use hdp::session::{ClientAuth, ClientConfig, SessionState, AUTH_TLS_EXPORTER_LABEL};
use hyperdrive_hdp_io::{write_frame, FrameIoError, FrameReader};
use hyperdrive_secure_transport::{ClientStream, DeviceIdentity, TlsClient, TlsError};
use hyperdrive_translator::{
    OperationResult, ReadyInfo, Translator, TranslatorConfig, TranslatorError, TranslatorEvent,
    TranslatorOutput, WindowsOperation,
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const HANDSHAKE_IO_TIMEOUT: Duration = Duration::from_secs(5);
const SESSION_READ_POLL: Duration = Duration::from_millis(100);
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
    stream: ClientStream,
    reader: FrameReader,
    translator: Translator,
    clock: Clock,
    ready: ReadyInfo,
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
        let tcp = connect_tcp(endpoint)?;
        tcp.set_nodelay(true)?;
        tcp.set_read_timeout(Some(HANDSHAKE_IO_TIMEOUT))?;
        tcp.set_write_timeout(Some(HANDSHAKE_IO_TIMEOUT))?;
        let mut stream = tls_client.connect(tcp)?;
        if !stream.negotiated_tls13() || stream.peer_fingerprint() != &server_fingerprint {
            return Err(ConnectionError::InvalidResponse(
                "pinned TLS 1.3 peer mismatch",
            ));
        }
        stream.set_read_timeout(Some(SESSION_READ_POLL))?;
        stream.set_write_timeout(Some(SESSION_WRITE_TIMEOUT))?;

        let auth = if config.require_auth {
            let mut key = [0_u8; 32];
            stream.export_keying_material(&mut key, AUTH_TLS_EXPORTER_LABEL, None)?;
            Some(ClientAuth::tls_exporter(key))
        } else {
            None
        };
        let mut translator = Translator::new_with_auth(config.translator, auth)?;
        let clock = Clock::new();
        let nonce = random_nonce()?;
        let mut reader = FrameReader::new();
        let mut events = Vec::new();
        let started = translator.start(nonce, clock.now_ms())?;
        write_output(&mut stream, started, &mut events)?;

        let ready = loop {
            if let Some(ready) = events.iter().find_map(|event| match event {
                TranslatorEvent::Ready(ready) => Some(ready.clone()),
                _ => None,
            }) {
                break ready;
            }
            if let Some(error) = events.iter().find_map(|event| match event {
                TranslatorEvent::BootstrapFailed(error) => Some(error.clone()),
                _ => None,
            }) {
                return Err(ConnectionError::HandshakeFailed(error));
            }
            if translator.session_state().is_terminal() {
                return Err(ConnectionError::ConnectionClosed);
            }
            let output = match reader.read_frame(&mut stream) {
                Ok(Some(frame)) => translator.on_frame(frame, clock.now_ms())?,
                Ok(None) => {
                    fail_transport(&mut translator, clock.now_ms());
                    return Err(ConnectionError::ConnectionClosed);
                }
                Err(FrameIoError::Io(error)) if is_timeout(&error) => {
                    translator.poll(clock.now_ms())?
                }
                Err(error) => {
                    fail_transport(&mut translator, clock.now_ms());
                    return Err(error.into());
                }
            };
            write_output(&mut stream, output, &mut events)?;
        };

        Ok(Self {
            stream,
            reader,
            translator,
            clock,
            ready,
        })
    }

    #[must_use]
    pub fn ready_info(&self) -> &ReadyInfo {
        &self.ready
    }

    #[must_use]
    pub fn session_state(&self) -> SessionState {
        self.translator.session_state()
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
        let block_size = usize::try_from(self.ready.block_size)
            .map_err(|_| ConnectionError::InvalidRequest("block size overflow"))?;
        if block_size == 0 || !data.len().is_multiple_of(block_size) {
            return Err(ConnectionError::InvalidRequest(
                "write data must contain a whole number of blocks",
            ));
        }
        let block_count = u64::try_from(data.len() / block_size)
            .map_err(|_| ConnectionError::InvalidRequest("block count overflow"))?;
        match self.submit_and_wait(WindowsOperation::Write {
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
        let submitted = self.translator.submit(operation, self.clock.now_ms())?;
        let operation_id = submitted.operation_id;
        let mut events = Vec::new();
        write_output(&mut self.stream, submitted.output, &mut events)?;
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
            if self.translator.session_state().is_terminal() {
                return Err(ConnectionError::ConnectionClosed);
            }
            let output = match self.reader.read_frame(&mut self.stream) {
                Ok(Some(frame)) => self.translator.on_frame(frame, self.clock.now_ms())?,
                Ok(None) => {
                    fail_transport(&mut self.translator, self.clock.now_ms());
                    return Err(ConnectionError::ConnectionClosed);
                }
                Err(FrameIoError::Io(error)) if is_timeout(&error) => {
                    self.translator.poll(self.clock.now_ms())?
                }
                Err(error) => {
                    fail_transport(&mut self.translator, self.clock.now_ms());
                    return Err(error.into());
                }
            };
            write_output(&mut self.stream, output, &mut events)?;
        }
    }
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

fn write_output(
    stream: &mut ClientStream,
    output: TranslatorOutput,
    events: &mut Vec<TranslatorEvent>,
) -> Result<(), ConnectionError> {
    if !output.frames.is_empty() {
        for frame in &output.frames {
            write_frame(stream, frame)?;
        }
        use std::io::Write as _;
        stream.flush()?;
    }
    events.extend(output.events);
    Ok(())
}

fn fail_transport(translator: &mut Translator, now_ms: u64) {
    let _ = translator.on_transport_lost(now_ms);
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
