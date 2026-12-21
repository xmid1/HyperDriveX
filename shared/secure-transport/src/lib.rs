//! Secure transport foundation for HyperDrive X.
//!
//! This crate implements TLS 1.3-only TCP transport with mutual certificate
//! authentication, SHA-256 certificate pinning, and the one-time-token pairing
//! profile. It does not implement platform private-key storage: callers must
//! supply an identity whose private key is protected by Android Keystore or
//! Windows DPAPI/CNG.

#![forbid(unsafe_code)]

pub mod identity;
pub mod pairing;
pub mod tls;

pub use identity::{certificate_fingerprint, DeviceIdentity, IdentityError};
pub use pairing::{
    decode_pairing_request, decode_pairing_response, encode_pairing_request,
    encode_pairing_response, PairedDevice, PairingError, PairingOffer, PairingRequest,
    PairingResponse, PairingServer, PairingStatus, PAIRING_MAGIC, PAIRING_TTL_MS,
};
pub use tls::{
    accept_pairing_connection, accept_server, connect_client, evaluate_pairing_request,
    pair_as_client, read_pairing_request, read_pairing_request_cancellable, write_pairing_response,
    ClientStream, PairingAcceptance, PairingRequestRead, ServerStream, TlsClient, TlsError,
    TlsServer, ALPN_HDP_V1,
};
