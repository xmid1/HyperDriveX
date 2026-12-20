//! Proposed HDP AUTH profile.
//!
//! This implements a domain-separated HMAC-SHA-256 proof over the HELLO and
//! AUTH exchange. It is a proposal for review, not a claim of independent
//! security review or of compatibility with any external implementation.

use std::fmt;

use hmac::{Hmac, Mac};
use sha2::Sha256;
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::payload::{AUTH_METHOD_PAIRING_HMAC_SHA256, AUTH_METHOD_TLS_EXPORTER};
use crate::session::SessionError;

type HmacSha256 = Hmac<Sha256>;

/// Feature bit advertising the pairing-key HMAC-SHA-256 AUTH method.
pub const FEATURE_AUTH_PAIRING_HMAC_SHA256: u32 = 0x0000_0001;
/// Feature bit advertising the TLS exporter AUTH method.
pub const FEATURE_AUTH_TLS_EXPORTER: u32 = 0x0000_0002;
/// Mask of all defined AUTH feature bits.
pub const AUTH_FEATURE_MASK: u32 = FEATURE_AUTH_PAIRING_HMAC_SHA256 | FEATURE_AUTH_TLS_EXPORTER;

/// TLS exporter label for the proposed TLS-exporter AUTH method. The exporter
/// is called with no context and 32 bytes of output.
pub const AUTH_TLS_EXPORTER_LABEL: &[u8] = b"HDX-HDP-AUTH-TLS-EXPORTER-V1";

const AUTH_DOMAIN_PAIRING_HMAC_SHA256: &[u8] = b"HDX-HDP-AUTH-PAIRING-HMAC-SHA256-V1";
const AUTH_DOMAIN_TLS_EXPORTER: &[u8] = b"HDX-HDP-AUTH-TLS-EXPORTER-TRANSCRIPT-V1";

#[derive(Clone, PartialEq, Eq)]
struct AuthKey([u8; 32]);

impl AuthKey {
    const fn new(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl Zeroize for AuthKey {
    fn zeroize(&mut self) {
        self.0.zeroize();
    }
}

impl Drop for AuthKey {
    fn drop(&mut self) {
        self.zeroize();
    }
}

impl ZeroizeOnDrop for AuthKey {}

impl fmt::Debug for AuthKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AuthKey([REDACTED])")
    }
}

/// Client-side AUTH configuration.
#[derive(Clone, PartialEq, Eq)]
pub struct ClientAuth {
    method: u8,
    key: AuthKey,
}

impl ClientAuth {
    /// Uses a 32-byte pairing key with HMAC-SHA-256.
    #[must_use]
    pub const fn pairing_hmac(key: [u8; 32]) -> Self {
        Self {
            method: AUTH_METHOD_PAIRING_HMAC_SHA256,
            key: AuthKey::new(key),
        }
    }

    /// Uses a 32-byte TLS exporter value with HMAC-SHA-256.
    #[must_use]
    pub const fn tls_exporter(key: [u8; 32]) -> Self {
        Self {
            method: AUTH_METHOD_TLS_EXPORTER,
            key: AuthKey::new(key),
        }
    }

    /// The advertised AUTH method byte.
    #[must_use]
    pub const fn method(&self) -> u8 {
        self.method
    }

    const fn key(&self) -> &AuthKey {
        &self.key
    }
}

impl Zeroize for ClientAuth {
    fn zeroize(&mut self) {
        self.key.zeroize();
    }
}

impl ZeroizeOnDrop for ClientAuth {}

impl fmt::Debug for ClientAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClientAuth")
            .field("method", &self.method)
            .field("key", &"[REDACTED]")
            .finish()
    }
}

/// Server-side AUTH configuration.
///
/// `challenge` must come from a cryptographically secure random source and be
/// fresh for every transport association.
#[derive(Clone, PartialEq, Eq)]
pub struct ServerAuth {
    method: u8,
    key: AuthKey,
    challenge: [u8; 32],
}

impl ServerAuth {
    /// Uses a 32-byte pairing key with HMAC-SHA-256.
    #[must_use]
    pub const fn pairing_hmac(key: [u8; 32], challenge: [u8; 32]) -> Self {
        Self {
            method: AUTH_METHOD_PAIRING_HMAC_SHA256,
            key: AuthKey::new(key),
            challenge,
        }
    }

    /// Uses a 32-byte TLS exporter value with HMAC-SHA-256.
    #[must_use]
    pub const fn tls_exporter(key: [u8; 32], challenge: [u8; 32]) -> Self {
        Self {
            method: AUTH_METHOD_TLS_EXPORTER,
            key: AuthKey::new(key),
            challenge,
        }
    }

    /// The advertised AUTH method byte.
    #[must_use]
    pub const fn method(&self) -> u8 {
        self.method
    }

    /// The challenge sent to the client.
    #[must_use]
    pub const fn challenge(&self) -> [u8; 32] {
        self.challenge
    }

    const fn key(&self) -> &AuthKey {
        &self.key
    }
}

impl Zeroize for ServerAuth {
    fn zeroize(&mut self) {
        self.key.zeroize();
        self.challenge.zeroize();
    }
}

impl Drop for ServerAuth {
    fn drop(&mut self) {
        self.zeroize();
    }
}

impl ZeroizeOnDrop for ServerAuth {}

impl fmt::Debug for ServerAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServerAuth")
            .field("method", &self.method)
            .field("key", &"[REDACTED]")
            .field("challenge", &"[REDACTED]")
            .finish()
    }
}

pub(crate) const fn auth_feature(method: u8) -> u32 {
    match method {
        AUTH_METHOD_PAIRING_HMAC_SHA256 => FEATURE_AUTH_PAIRING_HMAC_SHA256,
        AUTH_METHOD_TLS_EXPORTER => FEATURE_AUTH_TLS_EXPORTER,
        _ => 0,
    }
}

pub(crate) struct AuthTranscript<'a> {
    pub method: u8,
    pub hello_request_id: u64,
    pub auth_request_id: u64,
    pub client_nonce: [u8; 16],
    pub server_nonce: [u8; 16],
    pub negotiated_max_payload: u32,
    pub client_features: u32,
    pub server_features: u32,
    pub client_device_name: &'a str,
    pub server_name: &'a str,
}

pub(crate) fn auth_transcript(input: &AuthTranscript<'_>) -> Result<Vec<u8>, SessionError> {
    let domain = match input.method {
        AUTH_METHOD_PAIRING_HMAC_SHA256 => AUTH_DOMAIN_PAIRING_HMAC_SHA256,
        AUTH_METHOD_TLS_EXPORTER => AUTH_DOMAIN_TLS_EXPORTER,
        _ => {
            return Err(SessionError::AuthenticationFailed(
                "unsupported AUTH method",
            ))
        }
    };
    let mut out = Vec::new();
    push_bytes(&mut out, domain)?;
    out.push(input.method);
    out.extend_from_slice(&u16::from(crate::PROTOCOL_VERSION).to_be_bytes());
    out.extend_from_slice(&input.hello_request_id.to_be_bytes());
    out.extend_from_slice(&input.auth_request_id.to_be_bytes());
    out.extend_from_slice(&input.client_nonce);
    out.extend_from_slice(&input.server_nonce);
    out.extend_from_slice(&input.negotiated_max_payload.to_be_bytes());
    out.extend_from_slice(&input.client_features.to_be_bytes());
    out.extend_from_slice(&input.server_features.to_be_bytes());
    push_bytes(&mut out, input.client_device_name.as_bytes())?;
    push_bytes(&mut out, input.server_name.as_bytes())?;
    Ok(out)
}

fn push_bytes(out: &mut Vec<u8>, bytes: &[u8]) -> Result<(), SessionError> {
    let len = u16::try_from(bytes.len())
        .map_err(|_| SessionError::AuthenticationFailed("AUTH transcript field is too long"))?;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(bytes);
    Ok(())
}

pub(crate) fn compute_proof(
    key: &[u8; 32],
    transcript: &[u8],
    challenge: &[u8; 32],
) -> Result<[u8; 32], SessionError> {
    let mut mac = HmacSha256::new_from_slice(key)
        .map_err(|_| SessionError::AuthenticationFailed("invalid AUTH key"))?;
    mac.update(transcript);
    mac.update(challenge);
    Ok(mac.finalize().into_bytes().into())
}

pub(crate) fn verify_proof(
    key: &[u8; 32],
    transcript: &[u8],
    challenge: &[u8; 32],
    proof: &[u8; 32],
) -> bool {
    let Ok(mut mac) = HmacSha256::new_from_slice(key) else {
        return false;
    };
    mac.update(transcript);
    mac.update(challenge);
    mac.verify_slice(proof).is_ok()
}

pub(crate) fn client_auth_key(auth: &ClientAuth) -> &[u8; 32] {
    auth.key().as_bytes()
}

pub(crate) fn server_auth_key(auth: &ServerAuth) -> &[u8; 32] {
    auth.key().as_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tls_exporter_domain_is_separated_from_exporter_label() {
        assert_ne!(AUTH_DOMAIN_TLS_EXPORTER, AUTH_TLS_EXPORTER_LABEL);
        assert_ne!(AUTH_DOMAIN_TLS_EXPORTER, AUTH_DOMAIN_PAIRING_HMAC_SHA256);
        assert_ne!(AUTH_DOMAIN_PAIRING_HMAC_SHA256, AUTH_TLS_EXPORTER_LABEL);
    }

    fn assert_zeroize_on_drop<T: ZeroizeOnDrop>() {}

    #[test]
    fn auth_types_zeroize_on_drop() {
        assert_zeroize_on_drop::<AuthKey>();
        assert_zeroize_on_drop::<ClientAuth>();
        assert_zeroize_on_drop::<ServerAuth>();
    }
}
