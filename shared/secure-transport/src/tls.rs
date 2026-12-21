//! TLS 1.3-only TCP transport with certificate pinning and pairing exchange.

use std::fmt;
use std::io::{self, Read, Write};
use std::net::{IpAddr, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{verify_tls13_signature, CryptoProvider, WebPkiSupportedAlgorithms};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{
    ClientConfig, ClientConnection, DigitallySignedStruct, DistinguishedName, Error as RustlsError,
    ServerConfig, ServerConnection, SignatureScheme, StreamOwned,
};
use subtle::ConstantTimeEq;

use crate::identity::{certificate_fingerprint, DeviceIdentity, IdentityError};
use crate::pairing::{
    decode_pairing_request, decode_pairing_response, encode_pairing_request,
    encode_pairing_response, PairedDevice, PairingError, PairingRequest, PairingResponse,
    PairingServer, PairingStatus, PAIRING_PROTOCOL_VERSION,
};

pub const ALPN_HDP_V1: &[u8] = b"hdp/1";
const SERVER_NAME: &str = "hyperdrive.local";
const IO_TIMEOUT: Duration = Duration::from_secs(10);
const CANCEL_POLL_INTERVAL: Duration = Duration::from_millis(100);

/// Transport setup, TLS, and pairing I/O errors.
#[derive(Debug)]
pub enum TlsError {
    Io(io::Error),
    Rustls(RustlsError),
    Identity(IdentityError),
    Pairing(PairingError),
    InvalidServerName,
    MissingPeerCertificate,
    CertificateMismatch,
    AlpnMismatch,
    MissingClientCertificate,
    NoPinnedClients,
}

impl fmt::Display for TlsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "transport I/O error: {error}"),
            Self::Rustls(error) => write!(formatter, "TLS error: {error}"),
            Self::Identity(error) => write!(formatter, "identity error: {error}"),
            Self::Pairing(error) => write!(formatter, "pairing error: {error}"),
            Self::InvalidServerName => formatter.write_str("invalid TLS server name"),
            Self::MissingPeerCertificate => {
                formatter.write_str("peer did not present a certificate")
            }
            Self::CertificateMismatch => {
                formatter.write_str("peer certificate fingerprint mismatch")
            }
            Self::AlpnMismatch => formatter.write_str("peer did not negotiate hdp/1 over ALPN"),
            Self::MissingClientCertificate => formatter.write_str("client certificate is required"),
            Self::NoPinnedClients => formatter.write_str("at least one pinned client is required"),
        }
    }
}

impl std::error::Error for TlsError {}

impl From<io::Error> for TlsError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<RustlsError> for TlsError {
    fn from(error: RustlsError) -> Self {
        Self::Rustls(error)
    }
}

impl From<IdentityError> for TlsError {
    fn from(error: IdentityError) -> Self {
        Self::Identity(error)
    }
}

impl From<PairingError> for TlsError {
    fn from(error: PairingError) -> Self {
        Self::Pairing(error)
    }
}

#[allow(deprecated)]
fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

#[derive(Debug)]
struct PinnedVerifier {
    expected: Vec<[u8; 32]>,
    algorithms: WebPkiSupportedAlgorithms,
}

impl PinnedVerifier {
    fn new(expected: [u8; 32]) -> Self {
        Self::new_many(&[expected])
    }

    fn new_many(expected: &[[u8; 32]]) -> Self {
        let algorithms = provider().signature_verification_algorithms;
        Self {
            expected: expected.to_vec(),
            algorithms,
        }
    }

    fn verify_pin(&self, certificate: &CertificateDer<'_>) -> Result<(), RustlsError> {
        let fingerprint = certificate_fingerprint(certificate.as_ref());
        let mut matched = 0_u8;
        for expected in &self.expected {
            matched |= fingerprint.ct_eq(expected).unwrap_u8();
        }
        if matched == 1 {
            Ok(())
        } else {
            Err(RustlsError::InvalidCertificate(
                rustls::CertificateError::ApplicationVerificationFailure,
            ))
        }
    }

    fn verify_tls12_unsupported(&self) -> Result<HandshakeSignatureValid, RustlsError> {
        Err(RustlsError::PeerIncompatible(
            rustls::PeerIncompatible::Tls12NotOffered,
        ))
    }

    fn verify_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        verify_tls13_signature(message, certificate, signature, &self.algorithms)
    }

    fn supported_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms
            .mapping
            .iter()
            .map(|mapping| mapping.0)
            .collect()
    }
}

impl ServerCertVerifier for PinnedVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, RustlsError> {
        self.verify_pin(end_entity)?;
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        self.verify_tls12_unsupported()
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        self.verify_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.supported_schemes()
    }
}

impl ClientCertVerifier for PinnedVerifier {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, RustlsError> {
        self.verify_pin(end_entity)?;
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        self.verify_tls12_unsupported()
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        self.verify_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.supported_schemes()
    }
}

/// Accepts any client certificate during the pairing-only handshake. The
/// connection must complete the one-time-token pairing exchange before it can
/// carry HDP traffic; established connections use [`PinnedVerifier`].
#[derive(Debug)]
struct PairingClientVerifier {
    algorithms: WebPkiSupportedAlgorithms,
}

impl PairingClientVerifier {
    fn new() -> Self {
        Self {
            algorithms: provider().signature_verification_algorithms,
        }
    }
}

impl ClientCertVerifier for PairingClientVerifier {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, RustlsError> {
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        Err(RustlsError::PeerIncompatible(
            rustls::PeerIncompatible::Tls12NotOffered,
        ))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms
            .mapping
            .iter()
            .map(|mapping| mapping.0)
            .collect()
    }
}

/// TLS 1.3 server configuration factory.
#[derive(Debug)]
pub struct TlsServer {
    config: Arc<ServerConfig>,
}

impl TlsServer {
    /// Creates a server that accepts only the paired client's exact certificate
    /// fingerprint.
    pub fn new_pinned(
        identity: &DeviceIdentity,
        client_fingerprint: [u8; 32],
    ) -> Result<Self, TlsError> {
        Self::new_pinned_many(identity, &[client_fingerprint])
    }

    /// Creates a server that accepts any of the paired clients' exact
    /// certificate fingerprints.
    pub fn new_pinned_many(
        identity: &DeviceIdentity,
        client_fingerprints: &[[u8; 32]],
    ) -> Result<Self, TlsError> {
        if client_fingerprints.is_empty() {
            return Err(TlsError::NoPinnedClients);
        }
        Self::build(
            identity,
            Arc::new(PinnedVerifier::new_many(client_fingerprints)),
        )
    }

    /// Creates a pairing-only server that requires a client certificate but
    /// does not pin it until the token exchange succeeds.
    pub fn new_pairing(identity: &DeviceIdentity) -> Result<Self, TlsError> {
        Self::build(identity, Arc::new(PairingClientVerifier::new()))
    }

    fn build(
        identity: &DeviceIdentity,
        verifier: Arc<dyn ClientCertVerifier>,
    ) -> Result<Self, TlsError> {
        let mut config = ServerConfig::builder_with_provider(provider())
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_client_cert_verifier(verifier)
            .with_single_cert(identity.certificate_chain(), identity.private_key()?)?;
        config.alpn_protocols = vec![ALPN_HDP_V1.to_vec()];
        Ok(Self {
            config: Arc::new(config),
        })
    }

    /// Completes the TLS 1.3 handshake on an accepted TCP stream.
    pub fn accept(&self, stream: TcpStream) -> Result<ServerStream, TlsError> {
        self.accept_cancellable(stream, || false)
    }

    /// Completes the TLS 1.3 handshake on an accepted TCP stream while polling
    /// `should_stop` between short socket-read slices. The overall handshake
    /// deadline remains `IO_TIMEOUT`; cancellation returns an `Interrupted`
    /// I/O error.
    pub fn accept_cancellable(
        &self,
        mut stream: TcpStream,
        should_stop: impl Fn() -> bool,
    ) -> Result<ServerStream, TlsError> {
        let deadline = Instant::now() + IO_TIMEOUT;
        stream.set_write_timeout(Some(IO_TIMEOUT))?;
        let mut connection = ServerConnection::new(Arc::clone(&self.config))?;
        loop {
            if should_stop() {
                return Err(cancelled_error("TLS handshake cancelled"));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(timed_out_error("TLS handshake timed out"));
            }
            stream.set_read_timeout(Some(remaining.min(CANCEL_POLL_INTERVAL)))?;
            match connection.complete_io(&mut stream) {
                Ok(_) => break,
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock
                            | io::ErrorKind::TimedOut
                            | io::ErrorKind::Interrupted
                    ) =>
                {
                    continue;
                }
                Err(error) => return Err(TlsError::Io(error)),
            }
        }
        if connection.is_handshaking() {
            return Err(TlsError::Io(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "TLS handshake did not complete",
            )));
        }
        if connection.alpn_protocol() != Some(ALPN_HDP_V1) {
            return Err(TlsError::AlpnMismatch);
        }
        let peer_fingerprint = peer_fingerprint(
            connection
                .peer_certificates()
                .ok_or(TlsError::MissingClientCertificate)?,
        )?;
        stream.set_read_timeout(None)?;
        stream.set_write_timeout(None)?;
        Ok(ServerStream {
            inner: StreamOwned::new(connection, stream),
            peer_fingerprint,
            replay: Vec::new(),
            replay_offset: 0,
        })
    }
}

/// TLS 1.3 client configuration factory.
#[derive(Debug)]
pub struct TlsClient {
    config: Arc<ClientConfig>,
    server_name: ServerName<'static>,
}

impl TlsClient {
    /// Creates a client that authenticates the server by exact certificate
    /// fingerprint and presents the supplied client identity.
    pub fn new_pinned(
        identity: &DeviceIdentity,
        server_fingerprint: [u8; 32],
    ) -> Result<Self, TlsError> {
        let verifier = Arc::new(PinnedVerifier::new(server_fingerprint));
        let mut config = ClientConfig::builder_with_provider(provider())
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .dangerous()
            .with_custom_certificate_verifier(verifier)
            .with_client_auth_cert(identity.certificate_chain(), identity.private_key()?)?;
        config.alpn_protocols = vec![ALPN_HDP_V1.to_vec()];
        let server_name =
            ServerName::try_from(SERVER_NAME).map_err(|_| TlsError::InvalidServerName)?;
        Ok(Self {
            config: Arc::new(config),
            server_name,
        })
    }

    /// Connects TCP and completes the pinned TLS 1.3 mutual-auth handshake.
    pub fn connect(&self, mut stream: TcpStream) -> Result<ClientStream, TlsError> {
        stream.set_read_timeout(Some(IO_TIMEOUT))?;
        stream.set_write_timeout(Some(IO_TIMEOUT))?;
        let mut connection =
            ClientConnection::new(Arc::clone(&self.config), self.server_name.clone())?;
        connection.complete_io(&mut stream)?;
        if connection.alpn_protocol() != Some(ALPN_HDP_V1) {
            return Err(TlsError::AlpnMismatch);
        }
        let peer_fingerprint = peer_fingerprint(
            connection
                .peer_certificates()
                .ok_or(TlsError::MissingPeerCertificate)?,
        )?;
        stream.set_read_timeout(None)?;
        stream.set_write_timeout(None)?;
        Ok(ClientStream {
            inner: StreamOwned::new(connection, stream),
            peer_fingerprint,
        })
    }
}

/// Wrapper that connects a client and returns the negotiated stream.
pub fn connect_client(server: &TlsClient, stream: TcpStream) -> Result<ClientStream, TlsError> {
    server.connect(stream)
}

/// Wrapper that accepts a server connection and returns the negotiated stream.
pub fn accept_server(server: &TlsServer, stream: TcpStream) -> Result<ServerStream, TlsError> {
    server.accept(stream)
}

/// TLS 1.3 server stream with the pinned client's certificate fingerprint.
#[derive(Debug)]
pub struct ServerStream {
    inner: StreamOwned<ServerConnection, TcpStream>,
    peer_fingerprint: [u8; 32],
    replay: Vec<u8>,
    replay_offset: usize,
}

impl ServerStream {
    #[must_use]
    pub const fn peer_fingerprint(&self) -> &[u8; 32] {
        &self.peer_fingerprint
    }

    #[must_use]
    pub fn negotiated_tls13(&self) -> bool {
        self.inner.conn.protocol_version() == Some(rustls::ProtocolVersion::TLSv1_3)
    }

    /// Derives keying material from the TLS 1.3 connection secrets.
    pub fn export_keying_material(
        &self,
        output: &mut [u8],
        label: &[u8],
        context: Option<&[u8]>,
    ) -> Result<(), TlsError> {
        self.inner
            .conn
            .export_keying_material(output, label, context)?;
        Ok(())
    }

    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.inner.sock.set_read_timeout(timeout)
    }

    pub fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.inner.sock.set_write_timeout(timeout)
    }

    /// Reads exactly `prefix.len()` decrypted bytes while polling `should_stop`
    /// between short socket-read slices, then stages those bytes so subsequent
    /// reads observe them before any later stream data. Used to route an
    /// accepted connection by its first protocol bytes.
    pub fn read_prefix_cancellable(
        &mut self,
        prefix: &mut [u8],
        should_stop: impl Fn() -> bool,
    ) -> Result<(), TlsError> {
        if !self.replay.is_empty() {
            return Err(TlsError::Io(io::Error::new(
                io::ErrorKind::InvalidInput,
                "stream prefix already staged",
            )));
        }
        set_pair_timeout(self)?;
        let deadline = Instant::now() + IO_TIMEOUT;
        let mut filled = 0;
        while filled < prefix.len() {
            if should_stop() {
                return Err(cancelled_error("stream prefix read cancelled"));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(timed_out_error("stream prefix read timed out"));
            }
            self.set_read_timeout(Some(remaining.min(CANCEL_POLL_INTERVAL)))?;
            match self.inner.read(&mut prefix[filled..]) {
                Ok(0) => {
                    return Err(TlsError::Io(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "connection closed while reading protocol prefix",
                    )));
                }
                Ok(count) => filled += count,
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock
                            | io::ErrorKind::TimedOut
                            | io::ErrorKind::Interrupted
                    ) => {}
                Err(error) => return Err(TlsError::Io(error)),
            }
        }
        self.replay.clear();
        self.replay.extend_from_slice(prefix);
        self.replay_offset = 0;
        Ok(())
    }
}

impl Read for ServerStream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.replay_offset < self.replay.len() {
            let remaining = &self.replay[self.replay_offset..];
            let count = remaining.len().min(buffer.len());
            buffer[..count].copy_from_slice(&remaining[..count]);
            self.replay_offset += count;
            if self.replay_offset == self.replay.len() {
                self.replay.clear();
                self.replay_offset = 0;
            }
            return Ok(count);
        }
        self.inner.read(buffer)
    }
}

impl Write for ServerStream {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.inner.write(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// TLS 1.3 client stream with the pinned server's certificate fingerprint.
#[derive(Debug)]
pub struct ClientStream {
    inner: StreamOwned<ClientConnection, TcpStream>,
    peer_fingerprint: [u8; 32],
}

impl ClientStream {
    #[must_use]
    pub const fn peer_fingerprint(&self) -> &[u8; 32] {
        &self.peer_fingerprint
    }

    #[must_use]
    pub fn negotiated_tls13(&self) -> bool {
        self.inner.conn.protocol_version() == Some(rustls::ProtocolVersion::TLSv1_3)
    }

    /// Derives keying material from the TLS 1.3 connection secrets.
    pub fn export_keying_material(
        &self,
        output: &mut [u8],
        label: &[u8],
        context: Option<&[u8]>,
    ) -> Result<(), TlsError> {
        self.inner
            .conn
            .export_keying_material(output, label, context)?;
        Ok(())
    }

    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.inner.sock.set_read_timeout(timeout)
    }

    pub fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.inner.sock.set_write_timeout(timeout)
    }
}

impl Read for ClientStream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.inner.read(buffer)
    }
}

impl Write for ClientStream {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.inner.write(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Server-side outcome of reading and answering a pairing request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PairingAcceptance {
    Accepted(PairedDevice),
    Rejected(PairingStatus),
}

/// Result of reading one fixed-size pairing request from a TLS stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PairingRequestRead {
    Request(PairingRequest),
    Rejected(PairingError),
}

fn peer_fingerprint(certificates: &[CertificateDer<'_>]) -> Result<[u8; 32], TlsError> {
    let leaf = certificates
        .first()
        .ok_or(TlsError::MissingPeerCertificate)?;
    Ok(certificate_fingerprint(leaf.as_ref()))
}

fn set_pair_timeout(stream: &mut ServerStream) -> io::Result<()> {
    stream.inner.sock.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.inner.sock.set_write_timeout(Some(IO_TIMEOUT))
}

fn set_pair_timeout_client(stream: &mut ClientStream) -> io::Result<()> {
    stream.inner.sock.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.inner.sock.set_write_timeout(Some(IO_TIMEOUT))
}

/// Client side of the one-time-token pairing exchange. The stream must already
/// be pinned to the server fingerprint from the QR offer.
pub fn pair_as_client(
    stream: &mut ClientStream,
    token: &[u8; 32],
) -> Result<PairingStatus, TlsError> {
    set_pair_timeout_client(stream)?;
    let request = PairingRequest::new(*token)?;
    let request_bytes = encode_pairing_request(&request);
    stream.write_all(&request_bytes)?;
    stream.flush()?;
    let mut response_bytes = [0_u8; 6];
    stream.read_exact(&mut response_bytes)?;
    let response = decode_pairing_response(&response_bytes)?;
    stream.inner.sock.set_read_timeout(None)?;
    stream.inner.sock.set_write_timeout(None)?;
    if response.protocol_version != PAIRING_PROTOCOL_VERSION {
        return Ok(PairingStatus::UnsupportedVersion);
    }
    Ok(response.status)
}

/// Reads the pairing request bytes without touching server pairing state.
/// Callers that share state behind a lock can perform this network I/O before
/// acquiring the lock and then call [`evaluate_pairing_request`] and
/// [`write_pairing_response`].
pub fn read_pairing_request(stream: &mut ServerStream) -> Result<PairingRequestRead, TlsError> {
    read_pairing_request_cancellable(stream, || false)
}

/// Reads the fixed-size pairing request while polling `should_stop` between
/// short socket-read slices. The overall read deadline remains `IO_TIMEOUT`;
/// cancellation returns an `Interrupted` I/O error.
pub fn read_pairing_request_cancellable(
    stream: &mut ServerStream,
    should_stop: impl Fn() -> bool,
) -> Result<PairingRequestRead, TlsError> {
    set_pair_timeout(stream)?;
    let deadline = Instant::now() + IO_TIMEOUT;
    let mut request_bytes = [0_u8; 37];
    let mut filled = 0;
    while filled < request_bytes.len() {
        if should_stop() {
            return Err(cancelled_error("pairing request read cancelled"));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(timed_out_error("pairing request timed out"));
        }
        stream.set_read_timeout(Some(remaining.min(CANCEL_POLL_INTERVAL)))?;
        match stream.read(&mut request_bytes[filled..]) {
            Ok(0) => {
                return Err(TlsError::Io(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "connection closed during pairing request",
                )));
            }
            Ok(count) => filled += count,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) =>
            {
                continue;
            }
            Err(error) => return Err(TlsError::Io(error)),
        }
    }
    Ok(match decode_pairing_request(&request_bytes) {
        Ok(request) => PairingRequestRead::Request(request),
        Err(error) => PairingRequestRead::Rejected(error),
    })
}

/// Applies a decoded pairing request to the server state and returns the
/// response status to send. This operation does no network I/O.
pub fn evaluate_pairing_request(
    server_state: &mut PairingServer,
    peer_ip: IpAddr,
    peer_fingerprint: [u8; 32],
    now_ms: u64,
    request: PairingRequestRead,
) -> PairingAcceptance {
    match request {
        PairingRequestRead::Request(request) => {
            match server_state.accept(peer_ip, request.token(), peer_fingerprint, now_ms) {
                Ok(device) => PairingAcceptance::Accepted(device),
                Err(error) => PairingAcceptance::Rejected(PairingStatus::from(error)),
            }
        }
        PairingRequestRead::Rejected(error) => PairingAcceptance::Rejected(
            server_state.record_rejected_request(peer_ip, now_ms, &error),
        ),
    }
}

/// Sends the six-byte pairing response for a previously evaluated request.
pub fn write_pairing_response(
    stream: &mut ServerStream,
    acceptance: &PairingAcceptance,
) -> Result<(), TlsError> {
    let status = match acceptance {
        PairingAcceptance::Accepted(_) => PairingStatus::Accepted,
        PairingAcceptance::Rejected(status) => *status,
    };
    send_pairing_status(stream, status)
}

/// Server side of the one-time-token pairing exchange. The peer certificate
/// fingerprint is recorded only on success.
pub fn accept_pairing_connection(
    stream: &mut ServerStream,
    server_state: &mut PairingServer,
    now_ms: u64,
) -> Result<PairingAcceptance, TlsError> {
    let peer_ip = stream.inner.sock.peer_addr()?.ip();
    let request = read_pairing_request(stream)?;
    let acceptance = evaluate_pairing_request(
        server_state,
        peer_ip,
        *stream.peer_fingerprint(),
        now_ms,
        request,
    );
    write_pairing_response(stream, &acceptance)?;
    Ok(acceptance)
}

fn send_pairing_status(stream: &mut ServerStream, status: PairingStatus) -> Result<(), TlsError> {
    let response = PairingResponse {
        protocol_version: PAIRING_PROTOCOL_VERSION,
        status,
    };
    stream.write_all(&encode_pairing_response(&response))?;
    stream.flush()?;
    stream.inner.sock.set_read_timeout(None)?;
    stream.inner.sock.set_write_timeout(None)?;
    Ok(())
}

fn cancelled_error(message: &'static str) -> TlsError {
    TlsError::Io(io::Error::new(io::ErrorKind::Interrupted, message))
}

fn timed_out_error(message: &'static str) -> TlsError {
    TlsError::Io(io::Error::new(io::ErrorKind::TimedOut, message))
}
