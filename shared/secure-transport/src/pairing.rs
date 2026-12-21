//! One-time pairing offer (QR text) and pairing exchange messages.
//!
//! The primary pairing flow binds the QR offer to the server certificate
//! fingerprint, connects with a TLS 1.3 pin, and sends a random 256-bit
//! single-use token. This module does not implement the SAS fallback or
//! low-entropy PIN KDF.

use std::collections::HashMap;
use std::fmt;
use std::net::IpAddr;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

use crate::certificate_fingerprint;

pub const PAIRING_PROTOCOL_VERSION: u8 = 1;
pub const PAIRING_TTL_MS: u64 = 120_000;
const QR_PREFIX: &str = "HDX1:";
const OFFER_MAGIC: &[u8; 8] = b"HDXPAIR1";
/// First four bytes of every pairing request/response payload.
pub const PAIRING_MAGIC: &[u8; 4] = b"HDXP";
const REQUEST_LEN: usize = 37;
const RESPONSE_LEN: usize = 6;
const MAX_ENDPOINT_LEN: usize = 255;
const MAX_FAILED_ATTEMPTS: u8 = 5;
const MAX_TRACKED_IPS: usize = 64;
const FAILURE_WINDOW_MS: u64 = 30_000;

/// Pairing protocol or offer validation error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PairingError {
    RandomFailure,
    TtlTooLong,
    TtlZero,
    EmptyEndpoint,
    EndpointTooLong,
    InvalidEndpoint,
    InvalidEncoding,
    UnsupportedVersion,
    InvalidFingerprint,
    InvalidToken,
    Expired,
    NoActiveOffer,
    TooManyAttempts,
    SelfPairing,
}

impl fmt::Display for PairingError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RandomFailure => formatter.write_str("system randomness unavailable"),
            Self::TtlTooLong => formatter.write_str("pairing offer TTL exceeds two minutes"),
            Self::TtlZero => formatter.write_str("pairing offer TTL must be nonzero"),
            Self::EmptyEndpoint => formatter.write_str("pairing endpoint is empty"),
            Self::EndpointTooLong => formatter.write_str("pairing endpoint exceeds 255 bytes"),
            Self::InvalidEndpoint => formatter.write_str("pairing endpoint contains invalid bytes"),
            Self::InvalidEncoding => formatter.write_str("pairing offer encoding is invalid"),
            Self::UnsupportedVersion => formatter.write_str("unsupported pairing protocol version"),
            Self::InvalidFingerprint => formatter.write_str("certificate fingerprint is invalid"),
            Self::InvalidToken => formatter.write_str("pairing token is invalid"),
            Self::Expired => formatter.write_str("pairing offer has expired"),
            Self::NoActiveOffer => formatter.write_str("no active pairing offer"),
            Self::TooManyAttempts => formatter.write_str("too many failed pairing attempts"),
            Self::SelfPairing => formatter.write_str("client identity matches the pairing server"),
        }
    }
}

impl std::error::Error for PairingError {}

/// Short-lived QR/manual pairing offer.
pub struct PairingOffer {
    endpoint: String,
    server_fingerprint: [u8; 32],
    token: Zeroizing<[u8; 32]>,
    expires_at_ms: u64,
}

impl fmt::Debug for PairingOffer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PairingOffer")
            .field("endpoint", &self.endpoint)
            .field("server_fingerprint", &self.server_fingerprint)
            .field("token", &"<redacted>")
            .field("expires_at_ms", &self.expires_at_ms)
            .finish()
    }
}

impl PairingOffer {
    /// Creates a single-use offer with a random 256-bit token and default
    /// two-minute TTL.
    pub fn new(
        endpoint: impl Into<String>,
        server_fingerprint: [u8; 32],
        now_ms: u64,
    ) -> Result<Self, PairingError> {
        Self::with_ttl(endpoint, server_fingerprint, now_ms, PAIRING_TTL_MS)
    }

    pub fn with_ttl(
        endpoint: impl Into<String>,
        server_fingerprint: [u8; 32],
        now_ms: u64,
        ttl_ms: u64,
    ) -> Result<Self, PairingError> {
        let endpoint = endpoint.into();
        validate_endpoint(&endpoint)?;
        validate_fingerprint(&server_fingerprint)?;
        if ttl_ms == 0 {
            return Err(PairingError::TtlZero);
        }
        if ttl_ms > PAIRING_TTL_MS {
            return Err(PairingError::TtlTooLong);
        }
        let expires_at_ms = now_ms.checked_add(ttl_ms).ok_or(PairingError::TtlTooLong)?;
        let mut token = [0_u8; 32];
        loop {
            getrandom::fill(&mut token).map_err(|_| PairingError::RandomFailure)?;
            if token.iter().any(|byte| *byte != 0) {
                break;
            }
        }
        Ok(Self {
            endpoint,
            server_fingerprint,
            token: Zeroizing::new(token),
            expires_at_ms,
        })
    }

    #[must_use]
    pub fn token(&self) -> &[u8; 32] {
        &self.token
    }

    /// The pairing endpoint advertised in the QR/manual offer.
    #[must_use]
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    /// The pinned server certificate fingerprint.
    #[must_use]
    pub const fn server_fingerprint(&self) -> &[u8; 32] {
        &self.server_fingerprint
    }

    /// Unix timestamp (milliseconds) when the server considers the offer
    /// expired.
    #[must_use]
    pub const fn expires_at_ms(&self) -> u64 {
        self.expires_at_ms
    }

    /// Encodes the offer as `HDX1:<base64url>` for QR display.
    #[must_use]
    pub fn encode(&self) -> String {
        let mut bytes = Vec::with_capacity(8 + 2 + self.endpoint.len() + 32 + 32 + 8);
        bytes.extend_from_slice(OFFER_MAGIC);
        bytes.push(PAIRING_PROTOCOL_VERSION);
        let endpoint_len = u16::try_from(self.endpoint.len()).unwrap_or(u16::MAX);
        bytes.extend_from_slice(&endpoint_len.to_le_bytes());
        bytes.extend_from_slice(self.endpoint.as_bytes());
        bytes.extend_from_slice(&self.server_fingerprint);
        bytes.extend_from_slice(self.token.as_ref());
        bytes.extend_from_slice(&self.expires_at_ms.to_le_bytes());
        format!("{QR_PREFIX}{}", URL_SAFE_NO_PAD.encode(bytes))
    }

    /// Decodes and validates the framing of a QR/manual offer. Expiry is
    /// checked separately with [`PairingOffer::ensure_active`].
    pub fn decode(text: &str) -> Result<Self, PairingError> {
        let encoded = text
            .strip_prefix(QR_PREFIX)
            .ok_or(PairingError::InvalidEncoding)?;
        let bytes = URL_SAFE_NO_PAD
            .decode(encoded.as_bytes())
            .map_err(|_| PairingError::InvalidEncoding)?;
        if bytes.len() < 8 + 1 + 2 + 32 + 32 + 8 || &bytes[..8] != OFFER_MAGIC {
            return Err(PairingError::InvalidEncoding);
        }
        let version = bytes[8];
        if version != PAIRING_PROTOCOL_VERSION {
            return Err(PairingError::UnsupportedVersion);
        }
        let endpoint_len = usize::from(u16::from_le_bytes(
            bytes[9..11]
                .try_into()
                .map_err(|_| PairingError::InvalidEncoding)?,
        ));
        let expected_len = 11 + endpoint_len + 32 + 32 + 8;
        if bytes.len() != expected_len {
            return Err(PairingError::InvalidEncoding);
        }
        let endpoint = std::str::from_utf8(&bytes[11..11 + endpoint_len])
            .map_err(|_| PairingError::InvalidEncoding)?
            .to_owned();
        validate_endpoint(&endpoint)?;
        let fingerprint_start = 11 + endpoint_len;
        let mut server_fingerprint = [0_u8; 32];
        server_fingerprint.copy_from_slice(&bytes[fingerprint_start..fingerprint_start + 32]);
        validate_fingerprint(&server_fingerprint)?;
        let mut token = [0_u8; 32];
        token.copy_from_slice(&bytes[fingerprint_start + 32..fingerprint_start + 64]);
        if token.iter().all(|byte| *byte == 0) {
            return Err(PairingError::InvalidToken);
        }
        let mut expiry = [0_u8; 8];
        expiry.copy_from_slice(&bytes[fingerprint_start + 64..]);
        let expires_at_ms = u64::from_le_bytes(expiry);
        if expires_at_ms == 0 {
            return Err(PairingError::InvalidEncoding);
        }
        Ok(Self {
            endpoint,
            server_fingerprint,
            token: Zeroizing::new(token),
            expires_at_ms,
        })
    }

    pub fn ensure_active(&self, now_ms: u64) -> Result<(), PairingError> {
        if now_ms > self.expires_at_ms {
            Err(PairingError::Expired)
        } else {
            Ok(())
        }
    }
}

fn validate_endpoint(endpoint: &str) -> Result<(), PairingError> {
    if endpoint.is_empty() {
        return Err(PairingError::EmptyEndpoint);
    }
    if endpoint.len() > MAX_ENDPOINT_LEN {
        return Err(PairingError::EndpointTooLong);
    }
    if !endpoint
        .bytes()
        .all(|byte| byte.is_ascii_graphic() || byte == b' ')
    {
        return Err(PairingError::InvalidEndpoint);
    }
    Ok(())
}

fn validate_fingerprint(fingerprint: &[u8; 32]) -> Result<(), PairingError> {
    if fingerprint.iter().all(|byte| *byte == 0) {
        Err(PairingError::InvalidFingerprint)
    } else {
        Ok(())
    }
}

/// Pairing request payload sent inside the TLS 1.3 channel.
#[derive(Clone, PartialEq, Eq)]
pub struct PairingRequest {
    protocol_version: u8,
    token: Zeroizing<[u8; 32]>,
}

impl fmt::Debug for PairingRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PairingRequest")
            .field("protocol_version", &self.protocol_version)
            .field("token", &"<redacted>")
            .finish()
    }
}

impl PairingRequest {
    pub fn new(token: [u8; 32]) -> Result<Self, PairingError> {
        if token.iter().all(|byte| *byte == 0) {
            return Err(PairingError::InvalidToken);
        }
        Ok(Self {
            protocol_version: PAIRING_PROTOCOL_VERSION,
            token: Zeroizing::new(token),
        })
    }

    /// The request protocol version.
    #[must_use]
    pub const fn protocol_version(&self) -> u8 {
        self.protocol_version
    }

    /// The one-time pairing token.
    #[must_use]
    pub fn token(&self) -> &[u8; 32] {
        &self.token
    }
}

pub fn encode_pairing_request(request: &PairingRequest) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(REQUEST_LEN);
    bytes.extend_from_slice(PAIRING_MAGIC);
    bytes.push(request.protocol_version);
    bytes.extend_from_slice(request.token.as_slice());
    bytes
}

pub fn decode_pairing_request(bytes: &[u8]) -> Result<PairingRequest, PairingError> {
    if bytes.len() != REQUEST_LEN || &bytes[..4] != PAIRING_MAGIC {
        return Err(PairingError::InvalidEncoding);
    }
    if bytes[4] != PAIRING_PROTOCOL_VERSION {
        return Err(PairingError::UnsupportedVersion);
    }
    let mut token = [0_u8; 32];
    token.copy_from_slice(&bytes[5..]);
    if token.iter().all(|byte| *byte == 0) {
        return Err(PairingError::InvalidToken);
    }
    Ok(PairingRequest {
        protocol_version: PAIRING_PROTOCOL_VERSION,
        token: Zeroizing::new(token),
    })
}

/// Outcome code returned by the pairing server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum PairingStatus {
    Accepted = 0,
    NoActiveOffer = 1,
    Expired = 2,
    InvalidToken = 3,
    TooManyAttempts = 4,
    UnsupportedVersion = 5,
}

impl PairingStatus {
    fn from_u8(value: u8) -> Result<Self, PairingError> {
        match value {
            0 => Ok(Self::Accepted),
            1 => Ok(Self::NoActiveOffer),
            2 => Ok(Self::Expired),
            3 => Ok(Self::InvalidToken),
            4 => Ok(Self::TooManyAttempts),
            5 => Ok(Self::UnsupportedVersion),
            _ => Err(PairingError::InvalidEncoding),
        }
    }
}

impl From<PairingError> for PairingStatus {
    fn from(error: PairingError) -> Self {
        match error {
            PairingError::Expired => Self::Expired,
            PairingError::InvalidToken => Self::InvalidToken,
            PairingError::TooManyAttempts => Self::TooManyAttempts,
            PairingError::UnsupportedVersion => Self::UnsupportedVersion,
            // Framing, fingerprint, and self-pairing failures are reported as
            // an invalid token instead of the misleading `NoActiveOffer`.
            PairingError::InvalidEncoding
            | PairingError::InvalidFingerprint
            | PairingError::SelfPairing => Self::InvalidToken,
            _ => Self::NoActiveOffer,
        }
    }
}

/// Pairing response payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairingResponse {
    pub protocol_version: u8,
    pub status: PairingStatus,
}

pub fn encode_pairing_response(response: &PairingResponse) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(RESPONSE_LEN);
    bytes.extend_from_slice(PAIRING_MAGIC);
    bytes.push(response.protocol_version);
    bytes.push(response.status as u8);
    bytes
}

pub fn decode_pairing_response(bytes: &[u8]) -> Result<PairingResponse, PairingError> {
    if bytes.len() != RESPONSE_LEN || &bytes[..4] != PAIRING_MAGIC {
        return Err(PairingError::InvalidEncoding);
    }
    if bytes[4] != PAIRING_PROTOCOL_VERSION {
        return Err(PairingError::UnsupportedVersion);
    }
    let status = PairingStatus::from_u8(bytes[5])?;
    Ok(PairingResponse {
        protocol_version: PAIRING_PROTOCOL_VERSION,
        status,
    })
}

/// A computer identity recorded after successful pairing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairedDevice {
    pub computer_fingerprint: [u8; 32],
    pub paired_at_ms: u64,
}

/// Single-use pairing server state. The offer is consumed on success and
/// invalidated after expiry, after failures from five distinct peer addresses,
/// or after five failed attempts from one peer address (that address alone is
/// then blocked for the offer's failure window).
#[derive(Debug, Default)]
pub struct PairingServer {
    active: Option<ActiveOffer>,
    failed_attempts: u8,
    ip_failures: HashMap<IpAddr, IpFailure>,
}

#[derive(Debug)]
struct ActiveOffer {
    token: Zeroizing<[u8; 32]>,
    server_fingerprint: [u8; 32],
    expires_at_ms: u64,
}

#[derive(Debug)]
struct IpFailure {
    failures: u8,
    window_start_ms: u64,
    counted_global: bool,
}

impl PairingServer {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Installs a fresh offer, replacing any previous pending one.
    pub fn register_offer(&mut self, offer: &PairingOffer) {
        self.active = Some(ActiveOffer {
            token: Zeroizing::new(*offer.token()),
            server_fingerprint: *offer.server_fingerprint(),
            expires_at_ms: offer.expires_at_ms(),
        });
        self.reset_failures();
    }

    #[must_use]
    pub fn has_active_offer(&self, now_ms: u64) -> bool {
        self.active
            .as_ref()
            .is_some_and(|offer| now_ms <= offer.expires_at_ms)
    }

    /// Consumes the active offer if the token matches and the peer is distinct
    /// from the pairing server identity.
    ///
    /// Failures are tracked per peer address. An address is blocked after five
    /// failures in the failure window; the offer remains usable by other
    /// addresses. The offer is invalidated only after failures from five
    /// distinct addresses, limiting single-host denial of service.
    pub fn accept(
        &mut self,
        peer_ip: IpAddr,
        token: &[u8; 32],
        peer_fingerprint: [u8; 32],
        now_ms: u64,
    ) -> Result<PairedDevice, PairingError> {
        let Some((token_matches, server_fingerprint, expires_at_ms)) =
            self.active.as_ref().map(|offer| {
                (
                    token.ct_eq(offer.token.as_ref()).unwrap_u8() == 1,
                    offer.server_fingerprint,
                    offer.expires_at_ms,
                )
            })
        else {
            return Err(PairingError::NoActiveOffer);
        };
        if now_ms > expires_at_ms {
            self.active = None;
            self.reset_failures();
            return Err(PairingError::Expired);
        }
        if self.ip_blocked(peer_ip, now_ms) {
            return Err(PairingError::TooManyAttempts);
        }
        if !token_matches {
            return Err(self.note_failure(peer_ip, now_ms, PairingError::InvalidToken));
        }
        if peer_fingerprint.iter().all(|byte| *byte == 0) {
            return Err(self.note_failure(peer_ip, now_ms, PairingError::InvalidFingerprint));
        }
        if peer_fingerprint.ct_eq(&server_fingerprint).unwrap_u8() == 1 {
            return Err(self.note_failure(peer_ip, now_ms, PairingError::SelfPairing));
        }
        self.active = None;
        self.reset_failures();
        Ok(PairedDevice {
            computer_fingerprint: peer_fingerprint,
            paired_at_ms: now_ms,
        })
    }

    /// Accounts for a request that failed before token comparison (malformed
    /// framing or an unsupported version) and returns the status to answer.
    pub fn record_rejected_request(
        &mut self,
        peer_ip: IpAddr,
        now_ms: u64,
        error: &PairingError,
    ) -> PairingStatus {
        let Some(expires_at_ms) = self.active.as_ref().map(|offer| offer.expires_at_ms) else {
            return PairingStatus::NoActiveOffer;
        };
        if now_ms > expires_at_ms {
            self.active = None;
            self.reset_failures();
            return PairingStatus::Expired;
        }
        if self.ip_blocked(peer_ip, now_ms) {
            return PairingStatus::TooManyAttempts;
        }
        let base_error = match error {
            PairingError::UnsupportedVersion => PairingError::UnsupportedVersion,
            _ => PairingError::InvalidToken,
        };
        PairingStatus::from(self.note_failure(peer_ip, now_ms, base_error))
    }

    fn ip_blocked(&self, peer_ip: IpAddr, now_ms: u64) -> bool {
        self.ip_failures.get(&peer_ip).is_some_and(|failure| {
            now_ms.saturating_sub(failure.window_start_ms) <= FAILURE_WINDOW_MS
                && failure.failures >= MAX_FAILED_ATTEMPTS
        })
    }

    fn note_failure(
        &mut self,
        peer_ip: IpAddr,
        now_ms: u64,
        base_error: PairingError,
    ) -> PairingError {
        if !self.ip_failures.contains_key(&peer_ip) && self.ip_failures.len() >= MAX_TRACKED_IPS {
            self.prune_ip_failures(now_ms);
            if self.ip_failures.len() >= MAX_TRACKED_IPS {
                if let Some(oldest_ip) = self
                    .ip_failures
                    .iter()
                    .min_by_key(|(_, failure)| failure.window_start_ms)
                    .map(|(ip, _)| *ip)
                {
                    self.ip_failures.remove(&oldest_ip);
                }
            }
        }
        let entry = self.ip_failures.entry(peer_ip).or_insert(IpFailure {
            failures: 0,
            window_start_ms: now_ms,
            counted_global: false,
        });
        if now_ms.saturating_sub(entry.window_start_ms) > FAILURE_WINDOW_MS {
            entry.failures = 0;
            entry.window_start_ms = now_ms;
        }
        let first_failure_in_window = entry.failures == 0;
        entry.failures = entry.failures.saturating_add(1);
        if first_failure_in_window && !entry.counted_global {
            // Count each distinct address once per offer so a single host
            // cannot burn the offer for everyone else.
            entry.counted_global = true;
            self.failed_attempts = self.failed_attempts.saturating_add(1);
        }
        if entry.failures >= MAX_FAILED_ATTEMPTS {
            return PairingError::TooManyAttempts;
        }
        if self.failed_attempts >= MAX_FAILED_ATTEMPTS {
            self.active = None;
            self.reset_failures();
            return PairingError::TooManyAttempts;
        }
        base_error
    }

    fn prune_ip_failures(&mut self, now_ms: u64) {
        self.ip_failures.retain(|_, failure| {
            now_ms.saturating_sub(failure.window_start_ms) <= FAILURE_WINDOW_MS
        });
    }

    fn reset_failures(&mut self) {
        self.failed_attempts = 0;
        self.ip_failures.clear();
    }
}

/// Computes a fingerprint for a peer certificate helper used by callers.
#[must_use]
pub fn fingerprint_of(certificate_der: &[u8]) -> [u8; 32] {
    certificate_fingerprint(certificate_der)
}
